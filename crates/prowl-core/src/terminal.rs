//! Terminal buffers (spec 3.2): a shell on a PTY, emulated by `alacritty_terminal` on its own
//! thread (decision 0008). Prowl draws the grid (prowl-render) and turns keys into the bytes a
//! terminal sends. Keys go to the shell until Esc, which leaves them to Prowl (scrollback, the
//! leader, window keys); `i` or Enter gives them back.

use std::{
    borrow::Cow,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub use alacritty_terminal as alacritty;
use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{self, Term, TermMode, color::Colors, test::TermSize},
    tty,
    vte::ansi::{self, Color},
};

use crate::{editor::Editor, modal::Mode, theme::Rgb};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the emulator thread tells the UI.
#[derive(Default)]
struct Shared {
    /// Set once the event loop exists: replies the emulator writes back (cursor reports).
    tx: OnceLock<EventLoopSender>,
    title: Mutex<Option<String>>,
    dirty: AtomicBool,
    exited: AtomicBool,
    /// Text a program copied (OSC 52), for the UI to put on the clipboard.
    copied: Mutex<Option<String>>,
    /// The theme's 16 colors, text, background and cursor, and the grid's size, to answer
    /// programs that ask for them (vim's background detection asks for the background).
    palette: Mutex<([Rgb; 16], Rgb, Rgb, Rgb)>,
    size: Mutex<Option<WindowSize>>,
}

impl Shared {
    fn reply(&self, text: String) {
        if let Some(tx) = self.tx.get() {
            let _ = tx.send(Msg::Input(text.into_bytes().into()));
        }
    }
}

#[derive(Clone)]
pub struct Listener {
    wake: Option<Wake>,
    shared: Arc<Shared>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let s = &self.shared;
        match event {
            Event::Wakeup => s.dirty.store(true, Ordering::Relaxed),
            Event::PtyWrite(text) => return s.reply(text),
            Event::ColorRequest(i, format) => {
                let (ansi, fg, bg, cursor) = *s.palette.lock().unwrap();
                let c = if i == 258 { cursor } else { index_color(i, &Colors::default(), &ansi, fg, bg) };
                return s.reply(format(ansi::Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }));
            }
            Event::TextAreaSizeRequest(format) => {
                if let Some(size) = *s.size.lock().unwrap() {
                    s.reply(format(size));
                }
                return;
            }
            Event::ClipboardStore(_, text) => *s.copied.lock().unwrap() = Some(text),
            Event::Title(t) => *s.title.lock().unwrap() = Some(t),
            Event::ResetTitle => *s.title.lock().unwrap() = None,
            Event::ChildExit(_) | Event::Exit => s.exited.store(true, Ordering::Relaxed),
            _ => return,
        }
        if let Some(w) = &self.wake {
            w();
        }
    }
}

pub struct Terminal {
    pub term: Arc<FairMutex<Term<Listener>>>,
    tx: EventLoopSender,
    shared: Arc<Shared>,
    /// Keys go to the shell; false after Esc, when Prowl's keys scroll and the leader works.
    pub input: bool,
    /// Columns and rows of the grid, set by the renderer from its pane.
    size: (u16, u16),
    /// An agent's terminal (ai.rs): its program and the directory it runs in.
    pub agent: Option<(&'static str, PathBuf)>,
    /// The compile pane's (compile.rs): it stays, showing the output, when its script ends.
    pub compile: bool,
}

impl Terminal {
    /// Starts the user's shell (or `program` with its arguments) in `cwd` (None: Prowl's own directory).
    pub fn spawn(cwd: Option<PathBuf>, program: Option<(String, Vec<String>)>, wake: Option<Wake>) -> std::io::Result<Self> {
        let (cols, rows) = (80, 24);
        let shared = Arc::new(Shared::default());
        let listener = Listener { wake, shared: shared.clone() };
        let term = Arc::new(FairMutex::new(Term::new(term::Config::default(), &TermSize::new(cols as usize, rows as usize), listener.clone())));
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        let options = tty::Options { working_directory: cwd, env, shell: program.map(|(p, a)| tty::Shell::new(p, a)), ..Default::default() };
        let pty = tty::new(&options, WindowSize { num_lines: rows, num_cols: cols, cell_width: 1, cell_height: 1 }, 0)?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let tx = event_loop.channel();
        let _ = shared.tx.set(tx.clone());
        event_loop.spawn();
        Ok(Self { term, tx, shared, input: true, size: (cols, rows), agent: None, compile: false })
    }

    pub fn title(&self) -> String {
        self.shared.title.lock().unwrap().clone().unwrap_or_else(|| "terminal".into())
    }

    /// True once since the last call when the shell printed something.
    pub fn take_dirty(&self) -> bool {
        self.shared.dirty.swap(false, Ordering::Relaxed)
    }

    /// The first row shown, rows shown, and rows with the scrollback.
    pub fn scrolled(&self) -> [f32; 3] {
        let term = self.term.lock();
        let (history, rows) = (term.history_size(), term.screen_lines());
        [(history - term.grid().display_offset()) as f32, rows as f32, (history + rows) as f32]
    }

    /// Scrolls so that row `at` (as `scrolled` counts them) is the first one shown.
    pub fn scroll_to(&self, at: f32) {
        let [now, ..] = self.scrolled();
        self.scroll(Scroll::Delta((now - at).round() as i32));
    }

    pub fn exited(&self) -> bool {
        self.shared.exited.load(Ordering::Relaxed)
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.tx.send(Msg::Input(bytes.into()));
    }

    /// Fits the grid to `cols` × `rows` cells of `cell` pixels; the shell gets SIGWINCH.
    pub fn resize(&mut self, cols: u16, rows: u16, cell: [u16; 2]) {
        if self.size != (cols, rows) {
            self.size = (cols, rows);
            self.term.lock().resize(TermSize::new(cols as usize, rows as usize));
            let size = WindowSize { num_lines: rows, num_cols: cols, cell_width: cell[0], cell_height: cell[1] };
            *self.shared.size.lock().unwrap() = Some(size);
            let _ = self.tx.send(Msg::Resize(size));
        }
    }

    /// The theme's colors, for programs that ask (the renderer sets them each frame).
    pub fn set_palette(&self, ansi: [Rgb; 16], fg: Rgb, bg: Rgb, cursor: Rgb) {
        *self.shared.palette.lock().unwrap() = (ansi, fg, bg, cursor);
    }

    /// A key press, as the bytes a terminal sends; the view jumps back to the prompt and the
    /// selection goes.
    fn key(&self, key: &str, text: Option<&str>) {
        let mut term = self.term.lock();
        if let Some(bytes) = encode(key, text, term.mode().contains(TermMode::APP_CURSOR)) {
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
            drop(term);
            self.write(bytes);
        }
    }

    /// A mouse button event at a cell: `button` 0 left, 1 middle, 2 right; `line` counts from the
    /// top of the screen (negative: into the scrollback), `right` is the cell's right half;
    /// `clicks` is 1, 2 or 3 for a single, double or triple click; `mods` are Shift, Alt, Ctrl.
    /// A program that asks for the mouse gets it, unless Shift is held; otherwise the left button
    /// selects text (a double click a word, a triple click whole lines) and the others do nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn mouse(&self, ev: Mouse, button: u8, clicks: u8, line: i32, col: usize, right: bool, mods: [bool; 3]) {
        let mut term = self.term.lock();
        let mode = *term.mode();
        let col = col.min(term.columns() - 1);
        if mode.intersects(TermMode::MOUSE_MODE) && !mods[0] {
            if ev != Mouse::Drag || mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                let line = (line + term.grid().display_offset() as i32).clamp(0, term.screen_lines() as i32 - 1);
                drop(term);
                self.report(mode, button, ev, line as usize, col, mods);
            }
            return;
        }
        if button != 0 {
            return;
        }
        let point = Point::new(Line(line.clamp(-(term.history_size() as i32), term.screen_lines() as i32 - 1)), Column(col));
        let side = if right { Side::Right } else { Side::Left };
        match ev {
            Mouse::Press => {
                let ty = match clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                term.selection = Some(Selection::new(ty, point, side));
            }
            Mouse::Drag => {
                if let Some(s) = &mut term.selection {
                    s.update(point, side);
                }
            }
            // A word or line selection is never empty, even released where it started.
            Mouse::Release if clicks == 1 && term.selection.as_ref().is_some_and(Selection::is_empty) => term.selection = None,
            Mouse::Release => {}
        }
    }

    /// Sends a mouse event the xterm way: SGR (`CSI < b;x;y M`) when the program asked for it,
    /// else the old bytes (cells past 223 cannot be sent that way).
    fn report(&self, mode: TermMode, button: u8, ev: Mouse, line: usize, col: usize, mods: [bool; 3]) {
        let mods = 4 * mods[0] as u8 + 8 * mods[1] as u8 + 16 * mods[2] as u8;
        let b = button + mods + if ev == Mouse::Drag { 32 } else { 0 };
        if mode.contains(TermMode::SGR_MOUSE) {
            let end = if ev == Mouse::Release { 'm' } else { 'M' };
            self.write(format!("[<{b};{};{}{end}", col + 1, line + 1).into_bytes());
        } else if col < 223 && line < 223 {
            let b = if ev == Mouse::Release { 3 + mods } else { b };
            self.write(vec![0x1b, b'[', b'M', 32 + b, 33 + col as u8, 33 + line as u8]);
        }
    }

    /// The selected text, if any.
    pub fn selection(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    pub(crate) fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        // An Esc inside the text would end bracketed paste early.
        let text = if bracketed { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")) } else { text.replace("\r\n", "\r").replace('\n', "\r") };
        self.term.lock().scroll_display(Scroll::Bottom);
        self.write(text.into_bytes());
    }

    fn scroll(&self, s: Scroll) {
        self.term.lock().scroll_display(s);
    }

    /// The mouse wheel, `lines` up (negative: down) over the cell `line`, `col` (as `mouse`): to a
    /// program that asks for the mouse, arrow keys to a full-screen one that asks for those (less),
    /// else the scrollback.
    pub fn wheel(&self, lines: i32, line: i32, col: usize, mods: [bool; 3]) {
        let term = self.term.lock();
        let mode = *term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let line = (line + term.grid().display_offset() as i32).clamp(0, term.screen_lines() as i32 - 1) as usize;
            let col = col.min(term.columns() - 1);
            drop(term);
            for _ in 0..lines.unsigned_abs() {
                self.report(mode, if lines > 0 { 64 } else { 65 }, Mouse::Press, line, col, mods);
            }
            return;
        }
        drop(term);
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { "up" } else { "down" };
            for _ in 0..lines.unsigned_abs() {
                self.key(key, None);
            }
        } else {
            self.scroll(Scroll::Delta(lines));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mouse {
    Press,
    Drag,
    Release,
}

impl Drop for Terminal {
    /// Ends the emulator thread; dropping the PTY then hangs up the shell.
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
    }
}

/// The bytes an xterm sends for a key (keymap key string, see keymap.rs) or its typed text.
/// None: the key sends nothing.
pub fn encode(key: &str, text: Option<&str>, app_cursor: bool) -> Option<Vec<u8>> {
    if let Some(t) = text {
        return Some(t.as_bytes().to_vec());
    }
    let strip = |k: &'_ str, p: &str| k.strip_prefix(p).map_or((false, k.to_string()), |r| (true, r.to_string()));
    let (ctrl, k) = strip(key, "C-");
    let (alt, k) = strip(&k, "A-");
    let (shift, k) = strip(&k, "S-");
    // xterm's modifier parameter: 1 + Shift + 2·Alt + 4·Ctrl.
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let tilde = |n: u8| if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") };
    let (seq, alt_done) = match k.as_str() {
        "up" | "down" | "right" | "left" | "home" | "end" => {
            let f = match k.as_str() {
                "up" => 'A',
                "down" => 'B',
                "right" => 'C',
                "left" => 'D',
                "home" => 'H',
                _ => 'F',
            };
            (if m > 1 { format!("\x1b[1;{m}{f}") } else if app_cursor { format!("\x1bO{f}") } else { format!("\x1b[{f}") }, true)
        }
        "insert" => (tilde(2), true),
        "delete" => (tilde(3), true),
        "pageup" => (tilde(5), true),
        "pagedown" => (tilde(6), true),
        "enter" => ("\r".into(), false),
        "tab" if shift => ("\x1b[Z".into(), false),
        "tab" => ("\t".into(), false),
        "backspace" if ctrl => ("\x08".into(), false),
        "backspace" => ("\x7f".into(), false),
        "escape" => ("\x1b".into(), false),
        "space" if ctrl => ("\0".into(), false),
        "space" => (" ".into(), false),
        f if f.len() >= 2 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => {
            let n: u8 = f[1..].parse().ok()?;
            match n {
                1..=4 => {
                    let c = (b'P' + n - 1) as char;
                    (if m > 1 { format!("\x1b[1;{m}{c}") } else { format!("\x1bO{c}") }, true)
                }
                // F5 is 15, then a gap at 16 and 22 (VT220 numbering).
                5..=12 => (tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]), true),
                _ => return None,
            }
        }
        c if c.chars().count() == 1 => {
            let ch = c.chars().next()?;
            match ctrl {
                true => (char::from(ctrl_byte(ch)?).to_string(), false),
                false => (c.to_string(), false),
            }
        }
        _ => return None,
    };
    let mut out = if alt && !alt_done { vec![0x1b] } else { Vec::new() };
    out.extend(seq.into_bytes());
    Some(out)
}

/// Ctrl plus a char: letters and `@[\]^_?` (and the digits xterm maps to them).
fn ctrl_byte(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '-' | '7' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

/// A cell's color: what the program set (OSC 4/10/11), else the theme's 16 colors, foreground
/// and background, else xterm's 256-color cube and grey ramp, or the program's own RGB.
pub fn color(c: Color, colors: &Colors, ansi: &[Rgb; 16], fg: Rgb, bg: Rgb) -> Rgb {
    let i = match c {
        Color::Spec(c) => return (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32,
        Color::Named(n) => n as usize,
        Color::Indexed(i) => i as usize,
    };
    index_color(i, colors, ansi, fg, bg)
}

/// Color number `i` (0–255, then foreground, background, cursor, the dim ones), as `color`.
fn index_color(i: usize, colors: &Colors, ansi: &[Rgb; 16], fg: Rgb, bg: Rgb) -> Rgb {
    if let Some(c) = colors[i] {
        return (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32;
    }
    let level = |x: usize| if x == 0 { 0 } else { 55 + 40 * x as u32 };
    match i {
        0..16 => ansi[i],
        16..232 => {
            let i = i - 16;
            level(i / 36) << 16 | level(i / 6 % 6) << 8 | level(i % 6)
        }
        232..256 => {
            let g = 8 + 10 * (i as u32 - 232);
            g << 16 | g << 8 | g
        }
        256 => fg,
        257 => bg,
        259..=266 => dim(ansi[i - 259], bg),
        268 => dim(fg, bg),
        _ => fg, // 258 cursor, 267 bright foreground
    }
}

/// Faint text (SGR 2): a third of the way to the background.
pub fn dim(fg: Rgb, bg: Rgb) -> Rgb {
    mix(fg, bg, 1.0 / 3.0)
}

/// `a` moved the fraction `t` of the way to `b`.
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// WCAG contrast ratio of two colors, 1 (same) to 21 (black on white).
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let lum = |c: Rgb| {
        let [r, g, b, _] = crate::theme::linear(c);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `fg`, or when its contrast with `bg` is under `min`, `fg` moved toward whichever of `fg2` and
/// `bg2` (the theme's text and background) stands out more from `bg` until it reaches `min`: a
/// prompt colored for dark terminals stays readable in a light theme.
pub fn readable(fg: Rgb, bg: Rgb, fg2: Rgb, bg2: Rgb, min: f32) -> Rgb {
    if contrast(fg, bg) >= min {
        return fg;
    }
    let to = if contrast(fg2, bg) >= contrast(bg2, bg) { fg2 } else { bg2 };
    (1..=10).map(|i| mix(fg, to, i as f32 / 10.0)).find(|&c| contrast(c, bg) >= min).unwrap_or(to)
}

impl Editor {
    fn term(&self) -> Option<&Terminal> {
        self.buf().term.as_deref()
    }

    /// A key while the focused terminal takes keys: the `terminal` layer's commands (Esc), else to the shell.
    /// shortcut: single keys only, no sequences like Vim's Ctrl+\ Ctrl+N; add a pending sequence if one gets bound.
    pub(crate) fn terminal_key(&mut self, key: &str, text: Option<&str>) {
        let cmd = match self.keymaps.lookup(&["terminal"], key) {
            crate::keymap::Lookup::Command(name) => Some(self.registry.get(name).ok_or(name.to_string())),
            _ => None,
        };
        match cmd {
            Some(Ok(c)) => self.run(c),
            Some(Err(name)) if self.registry.has(&name) => self.call_command(&name),
            Some(Err(name)) => self.message = format!("unknown command {name}"),
            None => {
                if let Some(t) = self.term() {
                    t.key(key, text);
                }
            }
        }
    }

    /// Wakes from the emulator threads: true when a terminal has new output. A terminal whose
    /// shell ended closes.
    pub fn terminal_poll(&mut self) -> bool {
        let mut redraw = false;
        while let Some(i) = self.buffers.iter().position(|b| b.term.as_ref().is_some_and(|t| t.exited() && !t.compile)) {
            let name = self.buffers[i].name();
            if self.buffers[i].term.as_ref().is_some_and(|t| t.agent.is_some()) {
                self.close_panes(i); // an agent's pane goes with it
            }
            self.remove_buffer(i);
            self.message = if name == "terminal" { "shell exited".into() } else { format!("{name} exited") };
            redraw = true;
        }
        let mut output = false;
        for t in self.buffers.iter().filter_map(|b| b.term.as_ref()) {
            output |= t.take_dirty();
            if let Some(text) = t.shared.copied.lock().unwrap().take() {
                self.clipboard.set(text);
            }
        }
        // What runs in a terminal (an agent, git, a formatter) may have changed open files.
        if output {
            self.check_disk();
        }
        redraw | output
    }

    fn open_terminal(&mut self, new: bool) {
        let existing = self.buffers.iter().position(|b| b.term.as_ref().is_some_and(|t| t.agent.is_none() && !t.compile)).filter(|_| !new);
        let i = match existing {
            Some(i) => i,
            None => match Terminal::spawn(None, None, self.lsp.wake.clone()) {
                Ok(t) => {
                    let mut b = crate::buffer::Buffer::new("", None);
                    b.term = Some(Box::new(t));
                    self.buffers.push(b);
                    self.buffers.len() - 1
                }
                Err(e) => return self.message = format!("terminal: {e}"),
            },
        };
        if self.views[self.focus].buf != i {
            self.show_buffer(i);
        }
        self.set_input(true);
    }

    fn set_input(&mut self, on: bool) {
        let bi = self.views[self.focus].buf;
        if let Some(t) = self.buffers[bi].term.as_deref_mut() {
            t.input = on;
            if on {
                t.scroll(Scroll::Bottom);
            }
            self.vim.mode = Mode::Normal; // nothing types into the (empty) text of a terminal buffer
        }
    }

    /// `g s`: the Visual selection, or the cursor's line, pasted at the terminal's prompt (one
    /// shown in a pane first), not run: Enter there runs it.
    fn send_to_terminal(&mut self) {
        let visual = matches!(self.vim.mode, Mode::Visual | Mode::VisualLine);
        let rope = &self.buf().rope;
        let text: String = if visual { rope.slice(self.sel_range(self.focus)).into() } else { rope.line(rope.char_to_line(self.view().sel.head)).into() };
        let shown = self.views.iter().map(|v| v.buf).find(|&b| self.buffers[b].term.is_some());
        let Some(t) = shown.or_else(|| self.buffers.iter().position(|b| b.term.is_some())).and_then(|b| self.buffers[b].term.as_deref()) else {
            self.message = "no terminal (SPC t opens one)".into();
            return;
        };
        t.paste(text.trim_end_matches(['\n', '\r']));
        if visual && let Some(normal) = self.registry.get("mode.normal") {
            normal(self);
        }
        self.message = "sent to the terminal".into();
    }

    fn terminal_scroll(&mut self, s: impl Fn(i32) -> Scroll) {
        let half = (self.view().rows / 2).max(1) as i32;
        if let Some(t) = self.term() {
            t.scroll(s(half));
        }
    }
}

pub(crate) fn commands(m: &mut std::collections::HashMap<&'static str, crate::editor::Command>) {
    let cmds: &[(&'static str, crate::editor::Command)] = &[
        ("terminal.open", |e| e.open_terminal(false)),
        ("terminal.new", |e| e.open_terminal(true)),
        ("terminal.normal", |e| e.set_input(false)),
        ("terminal.send", Editor::send_to_terminal),
        ("terminal.input", |e| e.set_input(true)),
        ("terminal.send_escape", |e| {
            if let Some(t) = e.term() {
                t.write(&b"\x1b"[..]);
            }
            e.set_input(true);
        }),
        ("terminal.copy", |e| match e.term().and_then(Terminal::selection) {
            Some(text) => {
                e.clipboard.set(text.clone());
                let lines = text.ends_with('\n');
                e.store(crate::modal::Op::Yank, text, lines); // so `p` in a code buffer has it too
                e.message = "copied".into();
            }
            None => e.message = "nothing selected (drag with the mouse to select)".into(),
        }),
        ("terminal.paste", |e| {
            if let Some(text) = e.clipboard.get()
                && let Some(t) = e.term()
            {
                t.paste(&text);
            }
        }),
        ("terminal.paste_yank", |e| {
            // The clipboard until something is yanked.
            if let Some(text) = e.vim.registers.get(&'"').map(|r| r.text.clone()).or_else(|| e.clipboard.get())
                && let Some(t) = e.term()
            {
                t.paste(&text);
            }
        }),
        ("terminal.scroll_up", |e| e.terminal_scroll(|_| Scroll::Delta(1))),
        ("terminal.scroll_down", |e| e.terminal_scroll(|_| Scroll::Delta(-1))),
        ("terminal.half_page_up", |e| e.terminal_scroll(Scroll::Delta)),
        ("terminal.half_page_down", |e| e.terminal_scroll(|h| Scroll::Delta(-h))),
        ("terminal.page_up", |e| e.terminal_scroll(|_| Scroll::PageUp)),
        ("terminal.page_down", |e| e.terminal_scroll(|_| Scroll::PageDown)),
        ("terminal.scroll_top", |e| e.terminal_scroll(|_| Scroll::Top)),
        ("terminal.scroll_bottom", |e| e.terminal_scroll(|_| Scroll::Bottom)),
    ];
    m.extend(cmds.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: &str) -> String {
        String::from_utf8(encode(key, None, false).unwrap()).unwrap()
    }

    #[test]
    fn keys_encode_as_xterm() {
        assert_eq!(encode("x", Some("é"), false).unwrap(), "é".as_bytes());
        assert_eq!(enc("C-c"), "\x03");
        assert_eq!(enc("C-C"), "\x03", "Ctrl+Shift+C is Ctrl+C");
        assert_eq!(enc("A-b"), "\x1bb");
        assert_eq!(enc("C-A-x"), "\x1b\x18");
        assert_eq!(enc("enter"), "\r");
        assert_eq!(enc("S-tab"), "\x1b[Z");
        assert_eq!(enc("backspace"), "\x7f");
        assert_eq!(enc("up"), "\x1b[A");
        assert_eq!(String::from_utf8(encode("up", None, true).unwrap()).unwrap(), "\x1bOA", "application cursor keys");
        assert_eq!(enc("C-left"), "\x1b[1;5D");
        assert_eq!(enc("S-home"), "\x1b[1;2H");
        assert_eq!(enc("pagedown"), "\x1b[6~");
        assert_eq!(enc("C-delete"), "\x1b[3;5~");
        assert_eq!(enc("f1"), "\x1bOP");
        assert_eq!(enc("f5"), "\x1b[15~");
        assert_eq!(enc("f12"), "\x1b[24~");
        assert_eq!(enc("C-space"), "\0");
        assert_eq!(encode("C-é", None, false), None);
        assert_eq!(encode("printscreen", None, false), None);
    }

    #[test]
    fn colors_resolve() {
        let ansi: [Rgb; 16] = std::array::from_fn(|i| i as Rgb);
        let none = Colors::default();
        let color = |c, colors: &Colors| color(c, colors, &ansi, 0xaaaaaa, 0);
        use alacritty_terminal::vte::ansi::{NamedColor, Rgb as C};
        assert_eq!(color(Color::Named(NamedColor::Red), &none), 1);
        assert_eq!(color(Color::Indexed(9), &none), 9);
        assert_eq!(color(Color::Named(NamedColor::Foreground), &none), 0xaaaaaa);
        assert_eq!(color(Color::Indexed(16), &none), 0x000000);
        assert_eq!(color(Color::Indexed(231), &none), 0xffffff);
        assert_eq!(color(Color::Indexed(196), &none), 0xff0000);
        assert_eq!(color(Color::Indexed(232), &none), 0x080808);
        assert_eq!(color(Color::Spec(C { r: 1, g: 2, b: 3 }), &none), 0x010203);
        let mut set = Colors::default();
        set[1] = Some(C { r: 0xff, g: 0, b: 0 });
        assert_eq!(color(Color::Named(NamedColor::Red), &set), 0xff0000, "a program's OSC 4 wins");
        assert_eq!(dim(0x999999, 0), 0x666666);
    }

    #[test]
    fn unreadable_text_is_pushed_to_contrast() {
        let (light_bg, dark_text) = (0xf7f5f0, 0x2a2930);
        assert!(contrast(0, 0xffffff) > 20.9 && contrast(0x777777, 0x777777) == 1.0);
        let near_white = 0xf6f8ef; // a starship prompt made for dark terminals
        let fixed = readable(near_white, light_bg, dark_text, light_bg, 3.0);
        assert!(contrast(fixed, light_bg) >= 3.0 && fixed != dark_text, "moved only as far as needed");
        assert_eq!(readable(dark_text, light_bg, dark_text, light_bg, 3.0), dark_text, "readable text stays");
        assert_eq!(readable(near_white, light_bg, dark_text, light_bg, 1.0), near_white, "1 turns it off");
    }
}
