# 0026: One Prowl

2026-12-25, owner's request.

- **One per display.** The first Prowl holds a lock (`$XDG_RUNTIME_DIR/prowl-<display>.lock`) and listens on a socket
  next to it. A later `prowl file` hands over the paths and ends; the first of them is shown. The kernel frees the lock
  after a crash, so nothing stale can keep Prowl from starting (`crates/prowl/src/single.rs`).
- **The later one raises the window,** through `wlr-foreign-toplevel-management`, as a taskbar does: winit cannot on
  Wayland, and Mrrp ignores a window that asks for itself. Where a compositor lacks it, the files still open.
- **`--wait`** is for programs that wait for their editor (`git commit`, `$VISUAL`): it ends when the files are closed.
  Each buffer holds the connection, so closing it any way lets go. `:q` and `:wq` close such a file, not Prowl.
- **`--new`** starts another one, for trying a build while the installed Prowl runs. `--bench` implies it.
- **A handed over file does not ask about its project,** unlike one Prowl is started with: that would take the keys.
