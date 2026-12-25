//! One Prowl per display (decision 0026): the first one holds a lock and listens on a socket, the
//! next ones hand it their files, bring its window to the front and end.
//!
//! A message is `wait` or nothing, then the absolute paths, a NUL before each. The answer is one
//! byte; the connection then stays open for as long as `--wait` has to wait.

use std::{
    ffi::OsStr,
    fs::{File, TryLockError},
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{
        ffi::OsStrExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};

pub enum Role {
    First(First),
    /// Another Prowl took the files. The stream ends when the last of them is closed.
    Handed(UnixStream),
}

pub struct First {
    listener: UnixListener,
    /// Held while Prowl runs; the kernel lets go of it even after a crash.
    lock: File,
}

/// Where the lock and the socket of this display are (without their extension).
pub fn place() -> Option<PathBuf> {
    let var = |n| std::env::var_os(n).filter(|v| !v.is_empty());
    let display = var("WAYLAND_DISPLAY").or_else(|| var("DISPLAY"))?;
    Some(PathBuf::from(var("XDG_RUNTIME_DIR")?).join(format!("prowl-{}", display.to_string_lossy().replace(['/', '.'], "_"))))
}

/// Becomes the one Prowl at `place`, or hands `files` to the one there is.
pub fn claim(place: &Path, files: &[PathBuf], wait: bool) -> io::Result<Role> {
    let socket = place.with_extension("sock");
    let lock = File::create(place.with_extension("lock"))?;
    // Again while the other one is only starting or already quitting.
    for _ in 0..60 {
        match lock.try_lock() {
            Ok(()) => {
                let _ = std::fs::remove_file(&socket); // a crashed one's
                return Ok(Role::First(First { listener: UnixListener::bind(&socket)?, lock }));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e),
        }
        match hand_over(&socket, files, wait) {
            Ok(s) => return Ok(Role::Handed(s)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break, // it hangs
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    Err(io::Error::other("the running Prowl does not answer"))
}

fn hand_over(socket: &Path, files: &[PathBuf], wait: bool) -> io::Result<UnixStream> {
    let mut message = if wait { b"wait".to_vec() } else { Vec::new() };
    for f in files {
        message.push(0);
        message.extend(std::path::absolute(f)?.as_os_str().as_bytes());
    }
    let mut s = UnixStream::connect(socket)?;
    s.write_all(&message)?;
    s.shutdown(Shutdown::Write)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.read_exact(&mut [0])?;
    s.set_read_timeout(None)?;
    Ok(s)
}

impl First {
    /// Gives `open` the files each later Prowl hands over, and with `--wait` the stream to keep
    /// until they are closed. `open` returns false when it is too late: Prowl is quitting.
    pub fn listen(self, open: impl Fn(Vec<PathBuf>, Option<UnixStream>) -> bool + Send + 'static) {
        std::thread::spawn(move || {
            let First { listener, lock: _lock } = self;
            for s in listener.incoming().flatten() {
                let _ = receive(s, &open); // one that broke off is its own problem
            }
        });
    }
}

fn receive(mut s: UnixStream, open: &impl Fn(Vec<PathBuf>, Option<UnixStream>) -> bool) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut message = Vec::new();
    s.read_to_end(&mut message)?;
    let mut parts = message.split(|b| *b == 0);
    let wait = parts.next() == Some(b"wait");
    let files = parts.map(|p| PathBuf::from(OsStr::from_bytes(p))).collect();
    if open(files, if wait { Some(s.try_clone()?) } else { None }) {
        s.write_all(b"1")?;
    }
    Ok(())
}

/// Brings the running Prowl's window to the front, as a taskbar does. winit cannot on Wayland, and
/// a compositor may refuse a window that asks for itself. Without the protocol nothing happens.
/// shortcut: any window of Prowl's, so with `--new` ones open it may be another; tell them apart by title when it matters.
pub fn raise() -> Option<()> {
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Windows>(&conn).ok()?;
    let seat: WlSeat = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    let _manager: Manager = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    let mut windows = Windows(None);
    queue.roundtrip(&mut windows).ok()?;
    windows.0.take()?.activate(&seat);
    queue.roundtrip(&mut windows).ok()?;
    Some(())
}

/// Prowl's window, once the compositor named it.
struct Windows(Option<Handle>);

impl Dispatch<Handle, ()> for Windows {
    fn event(this: &mut Self, h: &Handle, e: handle::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(e, handle::Event::AppId { app_id } if app_id == "prowl") {
            this.0 = Some(h.clone());
        }
    }
}

impl Dispatch<Manager, ()> for Windows {
    fn event(_: &mut Self, _: &Manager, _: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    event_created_child!(Windows, Manager, [manager::EVT_TOPLEVEL_OPCODE => (Handle, ())]);
}

impl Dispatch<WlSeat, ()> for Windows {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlRegistry, GlobalListContents> for Windows {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn the_second_one_hands_its_files_over() {
        let dir = std::env::temp_dir().join(format!("prowl-single-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let place = dir.join("prowl-test");
        std::fs::write(place.with_extension("sock"), "").unwrap(); // left by a crash
        let Role::First(first) = claim(&place, &[], false).unwrap() else { panic!("nobody else is there") };
        let (tx, rx) = mpsc::channel();
        first.listen(move |files, wait| tx.send((files, wait)).is_ok());

        let Role::Handed(mut s) = claim(&place, &["/a b/ż.rs".into(), "rel.rs".into()], false).unwrap() else { panic!("a second one") };
        let (files, wait) = rx.recv().unwrap();
        assert_eq!(files, [PathBuf::from("/a b/ż.rs"), std::env::current_dir().unwrap().join("rel.rs")]);
        assert!(wait.is_none());
        assert_eq!(s.read(&mut [0]).unwrap(), 0, "nothing to wait for");

        let Role::Handed(mut s) = claim(&place, &["/a".into()], true).unwrap() else { panic!("a second one") };
        let (_, wait) = rx.recv().unwrap();
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert!(s.read(&mut [0]).is_err(), "still open");
        drop(wait);
        assert_eq!(s.read(&mut [0]).unwrap(), 0, "closed");

        let Role::Handed(_) = claim(&place, &[], false).unwrap() else { panic!("a second one") };
        assert!(rx.recv().unwrap().0.is_empty(), "only to bring it to the front");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
