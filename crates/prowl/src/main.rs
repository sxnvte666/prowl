//! Prowl: `prowl [options] [files...]` (cli.rs). Owns the winit event loop; the text view is drawn by prowl-render,
//! the status line by egui (prowl-ui).
//!
//! Config dir: $XDG_CONFIG_HOME/prowl or ~/.config/prowl. init.lua there sets keys and the theme;
//! The state dir's grammars/<lang>.so are tree-sitter grammars (the syntax.update_grammars command builds them).
//! Theme: themes/dark.lua, then the active theme by name (built-in dark-legacy or light, or themes/<name>.lua in the
//! config dir), then theme.lua (or $PROWL_THEME) as overrides. All of them reload when they change.
//! Timing (stderr on exit): key-to-present latency, CPU frame time, frame interval while animating.
//! Env: PROWL_PRESENT=fifo|mailbox|immediate, PROWL_FRAME_LATENCY=<n>, PROWL_BENCH_KEYS=<n> (exit after n keys),
//! PROWL_KEYLOG=1 (print every key event and what the editor made of it, for keyboard bugs).

mod bench;
mod cli;
mod single;

use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::pin,
    sync::{Arc, mpsc},
    task::{Context, Poll, Waker},
    time::{Duration, Instant, SystemTime},
};

use prowl_core::{
    anim::Smooth,
    buffer::Buffer,
    terminal::Mouse,
    editor::{Clipboard, Editor},
    keymap::{Keymaps, LAYERS},
    language::Spec,
    latency::Samples,
    layout::Rect,
    motion::line_col,
    syntax,
    theme::{Theme, Tokens},
};
use prowl_render::TextRenderer;
use prowl_ui::{Overlays, Popups, Status, StatusBar, winit};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{Key, ModifiersState},
    platform::wayland::WindowAttributesExtWayland,
    raw_window_handle::HasDisplayHandle,
    window::{CursorIcon, Window, WindowId},
};

const DEFAULT_THEME: &str = include_str!("../../../themes/dark.lua");
const BUILTIN_THEMES: [(&str, &str); 3] = [("dark", DEFAULT_THEME), ("dark-legacy", include_str!("../../../themes/dark-legacy.lua")), ("light", include_str!("../../../themes/light.lua"))];
/// How long the mouse rests on text before its hover opens.
const HOVER_DELAY: Duration = Duration::from_millis(500);
/// Two presses on one cell closer than this are a double click (terminal word selection).
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// After idle, time since the last frame is not animation time: cap it so the first step stays one frame long.
const MAX_DT: f32 = 1.0 / 30.0;

/// wgpu's native futures resolve without a reactor; this avoids an executor dependency.
fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

fn env<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

fn config_dir() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    Some(config.join("prowl"))
}

fn user_theme_path() -> Option<PathBuf> {
    // Opening a project changes the working directory.
    std::env::var_os("PROWL_THEME").and_then(|p| std::path::absolute(p).ok()).or_else(|| Some(config_dir()?.join("theme.lua")))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The dark theme (which defines every token), the named theme over it, the user's overrides on top.
fn load_theme(name: &str, user: Option<&Path>) -> Result<Theme, String> {
    let mut tokens = Tokens::new();
    prowl_lua::load_theme(DEFAULT_THEME, "themes/dark.lua", &mut tokens)?;
    match BUILTIN_THEMES.iter().find(|(n, _)| *n == name) {
        Some(("dark", _)) => {}
        Some((_, src)) => prowl_lua::load_theme(src, &format!("themes/{name}.lua"), &mut tokens)?,
        None => {
            let path = config_dir().map(|d| d.join("themes").join(format!("{name}.lua"))).filter(|p| p.exists()).ok_or(format!("no theme named {name:?}"))?;
            prowl_lua::load_theme(&read(&path)?, &path.display().to_string(), &mut tokens)?;
        }
    }
    if let Some(path) = user.filter(|p| p.exists()) {
        prowl_lua::load_theme(&read(path)?, &path.display().to_string(), &mut tokens)?;
    }
    Theme::from_tokens(&tokens)
}

/// Built-in theme names, then the user's themes/*.lua.
fn theme_names() -> Vec<String> {
    let mut names: Vec<String> = BUILTIN_THEMES.iter().map(|(n, _)| n.to_string()).collect();
    if let Some(Ok(dir)) = config_dir().map(|d| std::fs::read_dir(d.join("themes"))) {
        let mut user: Vec<String> = dir.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".lua").map(String::from)).filter(|n| !names.contains(n)).collect();
        user.sort();
        names.extend(user);
    }
    names
}

/// Where Prowl keeps what it remembers: $XDG_STATE_HOME/prowl or ~/.local/state/prowl.
fn state_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("prowl"))
}

/// Where the built grammars are: `grammars` in the state dir. Those an older Prowl put in the config dir move there.
fn grammar_dir() -> Option<PathBuf> {
    let dir = state_dir()?.join("grammars");
    if let Some(old) = config_dir().map(|c| c.join("grammars")).filter(|o| o.is_dir() && !dir.exists()) {
        // One that cannot move is built again: opening a file says so.
        let _ = std::fs::create_dir_all(dir.parent()?).and_then(|_| std::fs::rename(old, &dir));
    }
    Some(dir)
}

/// What init.lua set, and the Lua state it ran in.
fn read_config(path: Option<&Path>) -> Result<(prowl_lua::Config, prowl_lua::Lua), String> {
    match path.filter(|p| p.exists()) {
        Some(p) => prowl_lua::load_init(&read(p)?, &p.display().to_string(), state_dir().as_deref()),
        None => prowl_lua::load_init("", "init.lua", None),
    }
}

/// Default keymaps and options with the plugins' and then init.lua's applied to the editor; bad ones
/// are skipped and reported.
fn apply_config(init: &prowl_lua::Config, plugins: &prowl_lua::Plugins, editor: &mut Editor) -> Option<String> {
    let registry = &editor.registry;
    let mut keymaps = Keymaps::default();
    let mut errors = Vec::new();
    // A script's commands `doctor.…` come with the key layer `doctor`.
    registry.names().filter(|n| registry.get(n).is_none()).filter_map(|n| n.split_once('.')).for_each(|(domain, _)| keymaps.add_layer(domain));
    let sleeping = plugins.sleeping();
    let look = editor.search.opts.files_look;
    editor.search.opts = Default::default();
    editor.compile.commands.clear();
    let mut languages = Vec::new();
    for (who, config) in plugins.configs().chain([("init.lua", init)]) {
        let n = errors.len();
        editor.compile.commands.extend(config.compile.iter().cloned());
        languages.extend(config.languages.iter().cloned());
        for (name, value) in &config.options {
            if let Err(e) = editor.search.opts.set(name, value) {
                errors.push(e);
            }
        }
        for (layer, keys, cmd) in &config.binds {
            // Keys for a plugin that is switched off wait for it.
            let domain = cmd.as_deref().filter(|c| !registry.has(c)).and_then(|c| c.split_once('.'));
            if sleeping.iter().any(|p| domain.is_some_and(|(d, _)| d == p) || p == layer && !LAYERS.contains(&p.as_str())) {
                continue;
            }
            if let Some(c) = cmd.as_deref().filter(|c| !registry.has(c)) {
                errors.push(format!("{keys:?}: unknown command {c:?}"));
            } else if let Err(e) = keymaps.set(layer, keys, cmd.as_deref()) {
                errors.push(e);
            }
        }
        if let Some(first) = errors.get_mut(n) {
            *first = format!("{who}: {first}");
        }
    }
    // Only when the options changed: another edit of init.lua keeps what the file manager's keys chose.
    if editor.search.opts.files_look != look {
        editor.files_look(prowl_core::fm::Look { max: editor.file_look.max, ..editor.search.opts.files_look });
    }
    editor.keymaps = keymaps;
    errors.extend(editor.set_languages(languages));
    (!errors.is_empty()).then(|| errors.join("; "))
}

/// Polls the config files' mtimes and wakes the event loop when any changes: one stat per file
/// every 300 ms. The directories (themes, plugins) are listed each time, so new files count too.
fn watch(files: Vec<PathBuf>, dirs: Vec<PathBuf>, proxy: EventLoopProxy<Wake>) {
    std::thread::spawn(move || {
        let stamp = || {
            let mut paths = files.clone();
            for dir in dirs.iter().flat_map(std::fs::read_dir) {
                paths.extend(dir.flatten().map(|e| e.path()));
            }
            paths.sort();
            paths.into_iter().map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).ok(), p)).collect::<Vec<(Option<SystemTime>, PathBuf)>>()
        };
        let mut last = stamp();
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let now = stamp();
            if now != last {
                last = now;
                if proxy.send_event(Wake::Files).is_err() {
                    return;
                }
            }
        }
    });
}

/// Why a background thread woke the event loop.
enum Wake {
    /// A config or theme file changed.
    Files,
    /// The grammar build has news.
    Grammars,
    /// A language server, the picker's `rg` or a terminal's shell sent something.
    Lsp,
    /// Another `prowl` handed its files over; the stream is the one that waits for them (`--wait`).
    Open(Vec<PathBuf>, Option<std::os::unix::net::UnixStream>),
}

/// Builds every grammar on a thread, reporting each step; the last message is marked finished.
fn build_grammars(specs: Vec<Arc<Spec>>, out: PathBuf, proxy: EventLoopProxy<Wake>) -> mpsc::Receiver<(String, bool)> {
    let (tx, rx) = mpsc::channel();
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
    std::thread::spawn(move || {
        let send = |msg: String, done: bool| {
            let _ = tx.send((msg, done));
            let _ = proxy.send_event(Wake::Grammars);
        };
        let Some(cache) = cache.map(|c| c.join("prowl/grammars")) else { return send("no cache dir (HOME unset)".into(), true) };
        let n = specs.len();
        let mut failed = Vec::new();
        for (i, spec) in specs.iter().enumerate() {
            let name = &spec.name;
            send(format!("building {name} grammar ({}/{n})", i + 1), false);
            if let Err(e) = syntax::build_grammar(spec, &out, &cache) {
                failed.push(format!("{name}: {e}"));
            }
        }
        send(if failed.is_empty() { format!("{n} grammars built") } else { format!("grammar build failed: {}", failed.join("; ")) }, true);
    });
    rx
}

struct SystemClipboard(prowl_ui::Clipboard);

impl Clipboard for SystemClipboard {
    fn get(&mut self) -> Option<String> {
        self.0.get()
    }
    fn set(&mut self, text: String) {
        self.0.set_text(text);
    }
}

/// Key string as used by keymaps (see prowl_core::keymap). Shift is spelled out only for named keys.
fn key_string(key: &Key, mods: ModifiersState) -> Option<String> {
    use winit::keyboard::NamedKey::*;
    let name = match key {
        // A modifier alone is not a key press: it would cancel a pending `di`, `f` or `"a`.
        Key::Named(Shift | Control | Alt | AltGraph | Super | Meta | Hyper | CapsLock | NumLock | Fn | FnLock) => return None,
        Key::Named(n) => {
            let n = format!("{n:?}").to_lowercase();
            let n = n.strip_prefix("arrow").map(String::from).unwrap_or(n);
            if mods.shift_key() { format!("S-{n}") } else { n }
        }
        Key::Character(c) => c.to_string(),
        _ => return None,
    };
    let alt = if mods.alt_key() { "A-" } else { "" };
    Some(format!("{}{alt}{name}", if mods.control_key() { "C-" } else { "" }))
}

struct State {
    // Editor first: its clipboard must drop before the window.
    editor: Editor,
    renderer: TextRenderer,
    status: StatusBar,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    window: Arc<Window>,
    /// The (code, UI) font families the chrome was given.
    fonts: (String, String, String, String),
}

/// Gives the chrome the theme's fonts when they changed.
fn apply_fonts(st: &mut State, theme: &Theme) {
    let families = (theme.font_family.clone(), theme.ui_font_family.clone(), theme.icon_font.clone(), theme.emoji_font.clone());
    if st.fonts != families {
        let r = &st.renderer;
        // Bold and italic of the chrome's font, else of the code font, which the chrome falls back to.
        let face = |bold, italic| r.font_file_styled(&families.1, bold, italic).or_else(|| r.font_file_styled(&families.0, bold, italic));
        st.status.set_fonts(r.font_file(&families.0), r.font_file(&families.1), r.font_file_like(&families.2), face(true, false), face(false, true), r.font_file_like(&families.3));
        st.fonts = families;
    }
}

struct App {
    files: Vec<PathBuf>,
    theme: Theme,
    theme_name: String,
    theme_path: Option<PathBuf>,
    theme_error: Option<String>,
    init_path: Option<PathBuf>,
    /// The theme init.lua asked for when it last loaded; a palette choice stands until it changes.
    init_theme: Option<String>,
    config: prowl_lua::Config,
    /// init.lua's Lua state until the editor is there to take it.
    init_lua: Option<prowl_lua::Lua>,
    plugins: prowl_lua::Plugins,
    config_error: Option<String>,
    st: Option<State>,
    proxy: EventLoopProxy<Wake>,
    /// Progress of a running grammar build: (message, finished).
    grammar_job: Option<mpsc::Receiver<(String, bool)>>,
    mods: ModifiersState,
    pointer: (f32, f32),
    dragging: bool,
    /// The button went down on a bar of the color picker: its knob follows the pointer.
    color_drag: bool,
    /// The last terminal press (when, button, cell), the click count it made, and the button held.
    last_click: Option<(Instant, u8, i32, usize)>,
    clicks: u8,
    term_button: u8,
    /// When the resting mouse asks for a hover, and where it was when it did.
    hover_due: Option<Instant>,
    hover_pointer: [f32; 2],
    /// The scroll bar: its view, until when it stays after the wheel, whether the pointer is on
    /// it, where on its thumb it is held while dragged, and its fade and highlight.
    bar_view: usize,
    bar_due: Option<Instant>,
    bar_over: bool,
    bar_drag: Option<f32>,
    bar_fade: Smooth,
    bar_lit: Smooth,
    /// Ctrl+wheel: how much of a notch is not yet a step of the font size.
    zoom_rest: f32,
    /// The pointer shows a hand (over a Ctrl link).
    hand: bool,
    panes: Vec<(usize, Rect)>,
    /// Each pane's tab strip, and every buffer's name and dirty flag.
    tab_panes: Vec<prowl_ui::TabPane>,
    /// Every pane with its tabs, and whether it is dimmed.
    pane_dims: Vec<([f32; 4], bool)>,
    tab_names: Vec<prowl_ui::TabName>,
    tab_bufs: Vec<usize>,
    /// Each split's divider (gap, split number, side by side, the rect it divides), and the one
    /// being dragged; the pointer shows a resize arrow over one.
    dividers: Vec<(Rect, usize, bool, Rect)>,
    resizing: Option<(usize, bool, Rect)>,
    resize_cursor: bool,
    /// The tab under the pointer (view, buffer).
    hover_tab: Option<(usize, usize)>,
    /// What the pointer is on in a pane the chrome draws (buffer, link): it becomes a hand.
    on_link: Option<(usize, usize)>,
    /// Each Markdown preview pane this frame: its buffer, rect, its source's cursor line and its view.
    preview_panes: Vec<(usize, [f32; 4], Option<usize>, usize)>,
    /// The preview and its link the left button went down on.
    pressed_link: Option<(usize, usize)>,
    position: String,
    /// The mouse is at the bottom edge, or on the pill that brought up; when the pill changes by itself.
    pill_edge: bool,
    pill_due: Option<Instant>,
    last_frame: Instant,
    was_animating: bool,
    key_at: Option<Instant>,
    key_to_present: Samples,
    frame_cpu: Samples,
    frame_interval: Samples,
    bench_keys: Option<usize>,
    /// `--bench` was given, and is running.
    benching: bool,
    bench: Option<bench::Bench>,
    /// Exit with an error.
    failed: bool,
    keylog: bool,
}

impl App {
    fn report(&self) {
        let present = self.st.as_ref().map(|s| format!("{:?}", s.config.present_mode)).unwrap_or_default();
        eprintln!("[{present}] key->present {}", self.key_to_present.summary());
        eprintln!("[{present}] frame cpu    {}", self.frame_cpu.summary());
        eprintln!("[{present}] frame intvl  {}", self.frame_interval.summary());
    }

    /// A key pressed: what winit made of it, `text` what it types.
    fn press(&mut self, key: Option<String>, text: Option<&str>) {
        let Some(st) = self.st.as_mut() else { return };
        self.key_at.get_or_insert_with(Instant::now);
        st.editor.key(key.as_deref().unwrap_or_default(), text);
        if self.keylog {
            eprintln!("  -> key={key:?} text={text:?} mode={} pending={:?}", st.editor.mode_name(), st.editor.vim.pending);
        }
        self.run_plugins(); // before the next key: a command may change where it goes
        let st = self.st.as_mut().unwrap();
        if st.editor.reload_theme {
            st.editor.reload_theme = false;
            self.reload_config();
            self.reload_theme();
        }
        let st = self.st.as_mut().unwrap();
        if let Some(name) = st.editor.theme_request.take() {
            self.set_theme(name);
        }
        let st = self.st.as_mut().unwrap();
        if std::mem::take(&mut st.editor.update_grammars) {
            match (&self.grammar_job, st.editor.languages.grammars.clone()) {
                (Some(_), _) => st.editor.message = "grammars are already being built".into(),
                (None, None) => st.editor.message = "no state dir for grammars".into(),
                (None, Some(dir)) => {
                    let specs = st.editor.languages.specs.iter().filter(|s| s.grammar.is_some()).cloned().collect();
                    self.grammar_job = Some(build_grammars(specs, dir, self.proxy.clone()));
                }
            }
        }
        let Some(st) = self.st.as_mut() else { return };
        st.window.request_redraw();
    }

    /// `--bench`: the next key when it is due, the numbers after each run.
    fn bench_step(&mut self, el: &ActiveEventLoop) {
        let (Some(b), Some(st)) = (&mut self.bench, &mut self.st) else { return };
        match b.step(Instant::now(), self.key_at) {
            bench::Step::Wait => {}
            bench::Step::Setup(k) => {
                if k == "i" {
                    // The first run: by now the window has its size and its monitor.
                    let hz = st.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).map_or(String::new(), |m| format!(", {:.0} Hz: a frame every {:.1} ms", m as f32 / 1000.0, 1e6 / m as f32));
                    println!("prowl {}\n{} at {}x{}, {:?}{hz}", prowl_core::VERSION, st.editor.buf().name(), st.config.width, st.config.height, st.config.present_mode);
                }
                if !k.is_empty() {
                    st.editor.key(k, Some(k).filter(|k| k.len() == 1));
                }
                st.window.request_redraw();
                self.frame_cpu = Samples::default();
                self.frame_interval = Samples::default();
            }
            bench::Step::Key(k) => self.press(Some(k.into()), Some(k).filter(|k| k.len() == 1)),
            bench::Step::Done(name) => {
                println!("\n{name}");
                for (what, s) in [("key to screen", &mut self.key_to_present), ("frame cpu", &mut self.frame_cpu), ("between frames", &mut self.frame_interval)] {
                    println!("  {what:<15} {}", std::mem::take(s).summary());
                }
            }
            bench::Step::Stuck => {
                eprintln!("prowl: the window was hidden or covered, so nothing was drawn: keep it visible");
                self.failed = true;
                el.exit();
            }
            bench::Step::End => el.exit(),
        }
    }

    fn reload_theme(&mut self) {
        match load_theme(&self.theme_name, self.theme_path.as_deref()) {
            Ok(t) => {
                self.theme = t;
                self.theme_error = None;
                if let Some(st) = &mut self.st {
                    st.renderer.set_theme(&self.theme, st.window.scale_factor() as f32);
                    apply_fonts(st, &self.theme);
                    (st.editor.theme_name, st.editor.theme_tokens) = (self.theme_name.clone(), self.theme.tokens.clone());
                    st.window.request_redraw();
                }
            }
            Err(e) => {
                self.theme_error = Some(format!("theme: {e}"));
                if let Some(st) = &self.st {
                    st.window.request_redraw();
                }
            }
        }
    }

    /// `theme.set`: a theme that fails to load leaves the current one active.
    fn set_theme(&mut self, name: String) {
        match load_theme(&name, self.theme_path.as_deref()) {
            Ok(_) => {
                self.theme_name = name;
                self.reload_theme();
            }
            Err(e) => {
                if let Some(st) = &mut self.st {
                    st.editor.message = format!("theme: {e}");
                }
            }
        }
    }

    /// Re-reads init.lua. A file that fails to run keeps the previous keys.
    fn reload_config(&mut self) {
        match read_config(self.init_path.as_deref()) {
            Ok((c, lua)) => {
                if c.theme != self.init_theme {
                    self.init_theme.clone_from(&c.theme);
                    if let Some(t) = &c.theme {
                        self.theme_name.clone_from(t);
                    }
                }
                self.config = c;
                self.config_error = None;
                if let Some(st) = &mut self.st {
                    let init = self.plugins.set_init(&mut st.editor, lua);
                    self.plugins.refresh(&mut st.editor);
                    self.plugins.changed = false;
                    self.config_error = apply_config(&self.config, &self.plugins, &mut st.editor).or(init.err().map(|e| format!("init.lua: {e}")));
                    st.editor.themes = theme_names();
                }
            }
            Err(e) => self.config_error = Some(e),
        }
    }

    /// Runs what keys, clicks and timers left for the plugins.
    fn run_plugins(&mut self) {
        let Some(st) = self.st.as_mut() else { return };
        if self.plugins.run(&mut st.editor) | self.plugins.tick(&mut st.editor) {
            // Their keys changed with them.
            if std::mem::take(&mut self.plugins.changed) {
                self.config_error = apply_config(&self.config, &self.plugins, &mut st.editor);
            }
            st.window.request_redraw();
        }
    }

    /// Shift, Alt, Ctrl, as terminal mouse reports carry them.
    fn mods3(&self) -> [bool; 3] {
        [self.mods.shift_key(), self.mods.alt_key(), self.mods.control_key()]
    }

    /// A mouse button event over the focused terminal (when it shows one), at the pointer. A
    /// press on the cell of the last one, soon after it, counts as a double (then triple) click.
    fn term_mouse(&mut self, ev: Mouse, button: u8) -> bool {
        let mods = self.mods3();
        let (x, y) = self.pointer;
        let Some(st) = self.st.as_mut() else { return false };
        let vi = st.editor.focus;
        let Some(&(_, r)) = self.panes.iter().find(|(v, _)| *v == vi) else { return false };
        let Some(t) = &st.editor.buffers[st.editor.views[vi].buf].term else { return false };
        let (line, col, right) = st.renderer.term_cell(&st.editor, vi, r, x, y);
        if ev == Mouse::Press {
            let again = self.last_click.is_some_and(|(at, b, l, c)| at.elapsed() < DOUBLE_CLICK && (b, l, c) == (button, line, col));
            self.clicks = if again { self.clicks % 3 + 1 } else { 1 };
            self.last_click = Some((Instant::now(), button, line, col));
            self.term_button = button;
        }
        t.mouse(ev, self.term_button, self.clicks, line, col, right, mods);
        st.window.request_redraw();
        true
    }

    /// The divider under the physical point, grabbed a few pixels either side of its thin gap.
    fn divider_at(&self, x: f32, y: f32) -> Option<(usize, bool, Rect)> {
        let st = self.st.as_ref().filter(|s| s.editor.maximized.is_none())?;
        let grab = 4.0 * st.window.scale_factor() as f32;
        self.dividers.iter().find(|(d, ..)| Rect { x: d.x - grab, y: d.y - grab, w: d.w + 2.0 * grab, h: d.h + 2.0 * grab }.contains(x, y)).map(|&(_, i, v, r)| (i, v, r))
    }

    /// Shows view `vi`'s scroll bar for a while.
    fn show_bar(&mut self, vi: usize) {
        if self.bar_view != vi {
            (self.bar_view, self.bar_fade, self.bar_lit) = (vi, Smooth::default(), Smooth::default());
        }
        self.bar_due = Some(Instant::now() + Duration::from_secs_f32(self.theme.scrollbar_ms / 1000.0));
    }

    /// The scroll bar of view `vi`: its thumb, the track's top, and how far the thumb can move
    /// (physical pixels). None when the pane has nothing to scroll, or the theme no bar.
    fn scroll_thumb(&self, vi: usize) -> Option<(Rect, f32, f32)> {
        let st = self.st.as_ref()?;
        let &(_, r) = self.panes.iter().find(|p| p.0 == vi)?;
        let bw = self.theme.scrollbar_width * st.window.scale_factor() as f32;
        let [at, page, all] = st.editor.scroll_span(vi).filter(|_| bw > 0.0)?;
        let (top, track) = (r.y + bw / 2.0, (r.h - bw).max(0.0));
        // In a long file still long enough to see and grab.
        let h = (track * page / all).max(4.0 * bw).min(track);
        let room = track - h;
        Some((Rect { x: r.x + r.w - 1.5 * bw, y: top + room * at / (all - page), w: bw, h }, top, room))
    }

    /// The view whose scroll bar is under the point: anywhere from a little left of it to the
    /// pane's edge, with no overlay open.
    fn bar_at(&self, x: f32, y: f32) -> Option<usize> {
        let e = &self.st.as_ref()?.editor;
        if e.palette.is_some() || e.files.is_some() || e.menu.is_some() || self.divider_at(x, y).is_some() {
            return None;
        }
        let (vi, _) = self.pane_at(x, y)?;
        let (thumb, ..) = self.scroll_thumb(vi)?;
        (x >= thumb.x - thumb.w).then_some(vi)
    }

    /// The dragged thumb follows the pointer, held where it was grabbed.
    fn drag_bar(&mut self) {
        let (Some(grab), Some((_, top, room))) = (self.bar_drag, self.scroll_thumb(self.bar_view)) else { return };
        let Some(st) = self.st.as_mut() else { return };
        if let Some([_, page, all]) = st.editor.scroll_span(self.bar_view) {
            st.editor.scroll_to(self.bar_view, (self.pointer.1 - grab - top) / room.max(1.0) * (all - page));
            st.window.request_redraw();
        }
    }

    fn pane_at(&self, x: f32, y: f32) -> Option<(usize, Rect)> {
        self.panes.iter().copied().find(|(_, r)| r.contains(x, y))
    }

    /// The (buffer, char) whose glyph is under the pointer, not counting what the hover card covers.
    fn text_at_pointer(&mut self) -> Option<(usize, usize)> {
        let (x, y) = self.pointer;
        let (vi, r) = self.pane_at(x, y)?;
        let st = self.st.as_mut()?;
        if st.status.over_hover(x, y) || st.status.over_overlay(x, y) {
            return None;
        }
        st.renderer.hit_text(&st.editor, vi, r, x, y).map(|c| (st.editor.views[vi].buf, c))
    }

    /// The mouse moved without a button: a mouse hover closes once the pointer is off both its
    /// text and its card, and the rest timer starts again over text.
    fn mouse_moved(&mut self) {
        let over = self.text_at_pointer();
        let (x, y) = self.pointer;
        let Some(st) = self.st.as_mut() else { return };
        let near = st.status.near_hover(x, y);
        if let Some(h) = &st.editor.lsp.hover
            && h.mouse
            && !near
            && !over.is_some_and(|(b, c)| b == h.range.0 && (h.range.1..h.range.2).contains(&c))
        {
            st.editor.lsp.hover = None;
            st.window.request_redraw();
        }
        // On the way to an open card, other text does not start a new hover.
        self.hover_due = over.filter(|_| !near || st.editor.lsp.hover.is_none()).map(|_| Instant::now() + HOVER_DELAY);
        self.update_link();
    }

    /// With Ctrl held, the text under the pointer becomes a link when it has a definition.
    fn update_link(&mut self) {
        let at = if self.mods.control_key() { self.text_at_pointer() } else { None };
        let Some(st) = self.st.as_mut() else { return };
        let had = st.editor.lsp.link;
        match at {
            Some((buf, c)) => st.editor.link_at(buf, c),
            None if had.is_some() => st.editor.clear_link(),
            None => {}
        }
        if had != st.editor.lsp.link {
            st.window.request_redraw();
        }
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.st.is_some() {
            return;
        }
        let window = Arc::new(el.create_window(Window::default_attributes().with_title("prowl").with_name("prowl", "prowl")).unwrap());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(Box::new(el.owned_display_handle())));
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), ..Default::default() })).unwrap();
        let (device, queue) = block_on(adapter.request_device(&Default::default())).unwrap();
        let size = window.inner_size();
        let mut config = surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).unwrap();
        config.format = surface.get_capabilities(&adapter).formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(config.format);
        config.present_mode = match std::env::var("PROWL_PRESENT").as_deref() {
            Ok("mailbox") => wgpu::PresentMode::Mailbox,
            Ok("immediate") => wgpu::PresentMode::Immediate,
            _ => wgpu::PresentMode::Fifo,
        };
        config.desired_maximum_frame_latency = env("PROWL_FRAME_LATENCY").unwrap_or(config.desired_maximum_frame_latency);
        // egui blends in gamma space: on an sRGB target anything see-through comes out too dark.
        let ui_format = config.format.remove_srgb_suffix();
        config.view_formats.push(ui_format);
        surface.configure(&device, &config);

        // Safe: the display outlives the clipboard, which is dropped with the editor before the window.
        let clipboard = unsafe { prowl_ui::Clipboard::new(window.display_handle().ok().map(|h| h.as_raw())) };
        let mut errors = Vec::new();
        let mut buffers: Vec<Buffer> = self.files.iter().filter_map(|p| Buffer::open(p).map_err(|e| errors.push(format!("{}: {e}", p.display()))).ok()).collect();
        if self.benching && buffers.is_empty() {
            buffers.push(Buffer::new(&bench::sample(), Some("bench.rs".into()))); // never saved
        }
        let mut editor = Editor::new(buffers, Box::new(SystemClipboard(clipboard)));
        editor.languages.dir = config_dir();
        editor.languages.grammars = grammar_dir();
        editor.recent_file = state_dir().map(|d| d.join("recent"));
        editor.api = prowl_lua::functions();
        for p in self.files.iter().filter(|p| p.exists()) {
            editor.remember(p);
        }
        let proxy = self.proxy.clone();
        editor.lsp.wake = Some(Arc::new(move || {
            let _ = proxy.send_event(Wake::Lsp);
        }));
        editor.git_file_refresh(editor.view().buf);
        if !errors.is_empty() {
            editor.message = errors.join("; ");
        }
        editor.themes = theme_names();
        (editor.theme_name, editor.theme_tokens) = (self.theme_name.clone(), self.theme.tokens.clone());
        if !self.files.is_empty() {
            editor.calls.push(prowl_core::plugin::Call::Event("buffer.open"));
        }
        let init = self.init_lua.take().map_or(Ok(()), |lua| self.plugins.set_init(&mut editor, lua));
        self.plugins.refresh(&mut editor);
        self.plugins.changed = false;
        self.config_error = apply_config(&self.config, &self.plugins, &mut editor).or(init.err().map(|e| format!("init.lua: {e}"))).or(self.config_error.take());
        // After init.lua, which may declare their languages. An earlier message matters more.
        let said = std::mem::take(&mut editor.message);
        for i in 0..editor.buffers.len() {
            if editor.buffers[i].syntax.is_none() {
                editor.attach_syntax(i);
            }
            if editor.buffers[i].lsp.is_none() && !(self.benching && self.files.is_empty()) {
                editor.attach_lsp(i);
            }
        }
        if !said.is_empty() {
            editor.message = said;
        }
        if self.files.is_empty() && !self.benching && editor.search.opts.startup_dashboard {
            editor.start_dashboard(); // after init.lua: it shows the keys in effect
        }
        if !self.benching {
            editor.start_project(); // it may ask, and take the keys
        }
        let renderer = TextRenderer::new(&device, &queue, config.format, &self.theme, window.scale_factor() as f32);
        let status = StatusBar::new(&window, &device, ui_format);
        let files = [&self.theme_path, &self.init_path].into_iter().flatten().cloned().collect();
        watch(files, config_dir().into_iter().flat_map(|d| [d.join("themes"), d.join("plugins")]).collect(), self.proxy.clone());
        let mut st = State { editor, renderer, status, surface, device, queue, config, window, fonts: Default::default() };
        apply_fonts(&mut st, &self.theme);
        if self.benching {
            self.bench = Some(bench::Bench::new());
        }
        self.st = Some(st);
    }

    fn user_event(&mut self, _: &ActiveEventLoop, wake: Wake) {
        match wake {
            Wake::Files => {
                self.reload_config();
                self.reload_theme();
            }
            Wake::Grammars => {
                let Some(st) = &mut self.st else { return };
                while let Some((msg, done)) = self.grammar_job.as_ref().and_then(|rx| rx.try_recv().ok()) {
                    if done {
                        self.grammar_job = None;
                        st.editor.grammars_built(msg);
                    } else {
                        st.editor.message = msg;
                    }
                }
                st.window.request_redraw();
            }
            Wake::Open(files, wait) => {
                let Some(st) = &mut self.st else { return };
                st.editor.open_handed(&files, wait);
                st.window.request_redraw();
            }
            Wake::Lsp => {
                let Some(st) = &mut self.st else { return };
                if st.editor.lsp_poll() | st.editor.picker_poll() | st.editor.terminal_poll() | st.editor.refresh_builds() | st.editor.git_poll() | st.editor.debug_poll() | st.editor.docs_poll() | st.editor.man_poll() | st.editor.cloc_poll() | st.editor.files_poll() {
                    st.window.request_redraw();
                }
            }
        }
    }

    /// The timers: a resting pointer asks for a hover, a scroll bar starts to fade out.
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.run_plugins();
        self.bench_step(el);
        let due = |d: Option<Instant>| d.is_some_and(|d| Instant::now() >= d);
        if due(self.hover_due) {
            self.hover_due = None;
            if let Some((buf, c)) = self.text_at_pointer()
                && let Some(st) = self.st.as_mut()
            {
                if st.editor.lsp.hover.is_none() {
                    self.hover_pointer = [self.pointer.0, self.pointer.1];
                }
                st.editor.hover_at(buf, c);
            }
        }
        if due(self.bar_due) {
            self.bar_due = None;
            if let Some(st) = &self.st {
                st.window.request_redraw(); // it fades out
            }
        }
        if due(self.pill_due) {
            self.pill_due = None;
            if let Some(st) = &self.st {
                st.window.request_redraw();
            }
        }
        el.set_control_flow([self.hover_due, self.bar_due, self.pill_due, self.plugins.due(), self.bench.as_ref().map(|b| b.due)].into_iter().flatten().min().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(st) = self.st.as_mut() else { return };
        st.status.on_window_event(&st.window, &event);
        if self.keylog && let WindowEvent::KeyboardInput { event: k, .. } = &event {
            eprintln!("{:?} {:?} repeat={} text={:?} mods={:?}", k.state, k.logical_key, k.repeat, k.text, self.mods);
        }
        match &event {
            WindowEvent::Focused(on) => st.editor.focused = *on,
            WindowEvent::KeyboardInput { event: KeyEvent { state: ElementState::Pressed, .. }, .. } | WindowEvent::MouseInput { state: ElementState::Pressed, .. } | WindowEvent::MouseWheel { .. } => st.editor.last_input = Instant::now(),
            _ => {}
        }
        match event {
            // The bench has the keys, and nothing in it is worth asking about.
            WindowEvent::KeyboardInput { .. } if self.benching => {}
            WindowEvent::CloseRequested if self.benching => {
                self.failed = true;
                el.exit();
            }
            WindowEvent::CloseRequested => {
                st.editor.run(Editor::request_quit);
                st.window.request_redraw();
            }
            WindowEvent::Resized(size) => {
                st.config.width = size.width.max(1);
                st.config.height = size.height.max(1);
                st.surface.configure(&st.device, &st.config);
                st.window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                st.renderer.set_theme(&self.theme, scale_factor as f32);
                st.window.request_redraw();
            }
            // The keymap and About popups close when the window loses focus.
            WindowEvent::Focused(false) if st.editor.palette.as_ref().is_some_and(|p| matches!(p.kind, prowl_core::palette::Kind::Keymap | prowl_core::palette::Kind::About)) => {
                if let Some(c) = st.editor.registry.get("palette.close") {
                    st.editor.run(c);
                }
                st.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(m) => {
                let ctrl = self.mods.control_key();
                self.mods = m.state();
                if self.mods.control_key() != ctrl {
                    self.update_link();
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let key = key_string(&event.logical_key, self.mods);
                let typed = !self.mods.control_key() && !self.mods.alt_key() && !self.mods.super_key();
                let text = event.text.as_deref().filter(|t| typed && !t.chars().any(char::is_control));
                if key.is_none() && text.is_none() {
                    return;
                }
                self.press(key, text);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let last = self.pointer;
                self.pointer = (position.x as f32, position.y as f32);
                let low = self.pointer.1 >= st.config.height as f32 - self.theme.padding * st.window.scale_factor() as f32;
                let edge = !self.dragging && (low || self.pill_edge && st.status.on_pill(self.pointer.0, self.pointer.1));
                if edge != self.pill_edge {
                    self.pill_edge = edge;
                    st.window.request_redraw();
                }
                if self.bar_drag.is_some() {
                    return self.drag_bar();
                }
                // Dragging a color picker knob; past the bar's ends it stays at them.
                if self.color_drag {
                    if let (Some(f), Some(p)) = (st.status.color_bar(self.pointer.0), &mut st.editor.palette)
                        && let Some(c) = &mut p.pick
                    {
                        c.set_fraction(p.selected, f);
                        p.color_rows();
                        st.window.request_redraw();
                    }
                    return;
                }
                // The menu item under the pointer is the selected one.
                if let Some(m) = &mut st.editor.menu
                    && let (Some(i), _) = st.status.menu_item(self.pointer.0, self.pointer.1)
                    && i < m.items.len()
                    && i != m.selected
                {
                    m.selected = i;
                    st.window.request_redraw();
                }
                // The tab under the pointer shows its close button: draw when that changes.
                let on_link = st.status.link_at(self.pointer.0, self.pointer.1);
                if on_link != self.on_link {
                    self.on_link = on_link;
                    // The start page's file under the pointer is the selected one.
                    if let Some((b, row)) = on_link
                        && st.editor.palette.is_none()
                        && st.editor.files.is_none()
                        && let Some(d) = st.editor.buffers[b].dashboard.as_deref_mut().filter(|d| row < d.recent.len())
                    {
                        d.selected = row;
                    }
                    st.window.request_redraw();
                }
                let tab = st.status.tab_at(self.pointer.0, self.pointer.1);
                if tab != self.hover_tab {
                    self.hover_tab = tab;
                    st.window.request_redraw();
                }
                // Dragging a divider resizes the panes on both sides of it.
                if let Some((i, vertical, r)) = self.resizing {
                    let to = if vertical { (self.pointer.0 - r.x) / r.w } else { (self.pointer.1 - r.y) / r.h };
                    st.editor.layout.set_ratio(i, to);
                    st.window.request_redraw();
                    return;
                }
                // Dragging an image pans it.
                let bi = st.editor.view().buf;
                if self.dragging && let Some(p) = st.editor.buffers[bi].picture.as_deref_mut() {
                    p.pan([self.pointer.0 - last.0, self.pointer.1 - last.1]);
                    st.window.request_redraw();
                } else if self.dragging && st.editor.buffers[bi].term.is_some() {
                    self.term_mouse(Mouse::Drag, self.term_button);
                } else if self.dragging && st.editor.buffers[bi].md.is_some() {
                    // Selects from where the button went down, once the pointer is on another char.
                    if let Some(at) = st.status.text_at(bi, self.pointer.0, self.pointer.1) {
                        st.editor.preview_click(st.editor.focus, at, true);
                        st.window.request_redraw();
                    }
                } else if self.dragging && let Some((vi, r)) = self.panes.iter().copied().find(|(v, _)| *v == st.editor.focus) {
                    let at = st.renderer.hit(&st.editor, vi, r, self.pointer.0, self.pointer.1);
                    st.editor.click(vi, at, true);
                    st.window.request_redraw();
                } else if !self.dragging {
                    let over = self.divider_at(self.pointer.0, self.pointer.1);
                    if over.is_some() != self.resize_cursor || over.is_some() {
                        let st = self.st.as_mut().unwrap();
                        self.resize_cursor = over.is_some();
                        st.window.set_cursor(match over {
                            Some((_, true, _)) => CursorIcon::ColResize,
                            Some(_) => CursorIcon::RowResize,
                            None if self.hand => CursorIcon::Pointer,
                            None => CursorIcon::Default,
                        });
                    }
                    // On the scroll bar it stays; off it, it goes after a while.
                    let over = self.bar_at(self.pointer.0, self.pointer.1);
                    if let Some(vi) = over.or(self.bar_over.then_some(self.bar_view)) {
                        self.show_bar(vi);
                        self.st.as_ref().unwrap().window.request_redraw();
                    }
                    self.bar_over = over.is_some();
                    self.mouse_moved();
                    if self.bar_over {
                        self.hover_due = None;
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.hover_due = None;
                if std::mem::take(&mut self.bar_over) {
                    st.window.request_redraw();
                }
                self.pointer = (-1.0, -1.0); // over no pane, so Ctrl alone lights no link
                if std::mem::take(&mut self.pill_edge) {
                    st.window.request_redraw();
                }
                if self.hover_tab.take().is_some() | self.on_link.take().is_some() {
                    st.window.request_redraw(); // the close button or highlight fades out
                }
                self.update_link();
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                let pressed = state == ElementState::Pressed;
                let (x, y) = self.pointer;
                self.hover_due = None;
                if !pressed && self.bar_drag.take().is_some() {
                    self.bar_over = self.bar_at(x, y).is_some();
                    self.show_bar(self.bar_view);
                    self.st.as_ref().unwrap().window.request_redraw();
                    return;
                }
                if !pressed && std::mem::take(&mut self.color_drag) {
                    return;
                }
                if pressed && st.status.over_hover(x, y) && st.status.button_at(x, y).is_none() {
                    return; // the card is not text: the cursor under it stays
                }
                if self.keylog && pressed {
                    eprintln!("click ({x}, {y}) menu={:?} button={:?} palette_row={:?} files={:?} overlay={}", st.status.menu_item(x, y), st.status.button_at(x, y), st.status.palette_row(x, y), st.status.files_hit(x, y), st.status.over_overlay(x, y));
                }
                // An open menu takes the click: an item runs, anywhere else closes it.
                if pressed && let Some(m) = &mut st.editor.menu {
                    let (item, on) = st.status.menu_item(x, y);
                    let cmd = match item.filter(|i| *i < m.items.len()) {
                        Some(i) => {
                            m.selected = i;
                            Some("menu.accept")
                        }
                        None if !on => Some("menu.close"),
                        None => None,
                    };
                    if let Some(c) = cmd.and_then(|c| st.editor.registry.get(c)) {
                        st.editor.run(c);
                    }
                    st.window.request_redraw();
                    return;
                }
                // Key hints, filter chips and the Buffer/Project switch run their command.
                if pressed && let Some(c) = st.status.button_at(x, y).and_then(|c| st.editor.registry.get(c)) {
                    st.editor.run(c);
                    st.window.request_redraw();
                    return;
                }
                if pressed && st.status.on_pill(x, y) {
                    return; // the text under it takes no click
                }
                // The color picker: a row is selected, a press on its bar (or just beside it) takes the knob there.
                if pressed
                    && let Some(i) = st.status.palette_row(x, y)
                    && let Some(p) = st.editor.palette.as_mut().filter(|p| p.kind == prowl_core::palette::Kind::Color && i < p.matches.len())
                {
                    p.selected = i;
                    if let (Some(f), Some(c)) = (st.status.color_bar(x).filter(|f| (-0.02..=1.02).contains(f)), p.pick.as_mut()) {
                        c.set_fraction(i, f);
                        self.color_drag = true;
                    }
                    p.color_rows();
                    st.window.request_redraw();
                    return;
                }
                // `help.about`: its date, and who sleeps behind it.
                if pressed
                    && let Some(p) = st.editor.palette.as_mut().filter(|p| p.kind == prowl_core::palette::Kind::About)
                {
                    let date = st.status.palette_row(x, y).and_then(|i| p.matches.get(i)).is_some_and(|m| p.dated(m.0));
                    let poked = p.poke.awake() && st.status.on_poked(x, y);
                    if poked {
                        p.poke.pet();
                    } else if date {
                        p.poke.poke();
                    }
                    if poked || date {
                        st.window.request_redraw();
                        return;
                    }
                }
                // A palette row opens it; the file manager selects or opens what was clicked.
                if pressed && let Some(i) = st.status.palette_row(x, y) {
                    if let Some(p) = st.editor.palette.as_mut().filter(|p| i < p.matches.len()) {
                        p.selected = i;
                        // A click on a row of a list to confirm is no yes.
                        if p.kind != prowl_core::palette::Kind::FileNames
                            && let Some(cmd) = st.editor.registry.get("palette.accept") {
                            st.editor.run(cmd);
                        }
                    }
                    st.window.request_redraw();
                    return;
                }
                if pressed && let Some((col, row)) = st.status.files_hit(x, y) {
                    st.editor.files_click(col, row);
                    st.window.request_redraw();
                    return;
                }
                if pressed && st.status.over_overlay(x, y) {
                    return;
                }
                // A click outside an open palette or file manager closes it (and does nothing else).
                if pressed && (st.editor.palette.is_some() || st.editor.files.is_some()) {
                    match st.editor.palette.is_some() {
                        true => {
                            if let Some(c) = st.editor.registry.get("palette.close") {
                                st.editor.run(c);
                            }
                        }
                        false => st.editor.files_closing = st.editor.files.take(),
                    }
                    st.window.request_redraw();
                    return;
                }
                if pressed && let Some((vi, buf)) = st.status.tab_close_at(x, y) {
                    st.editor.close_tab(vi, buf);
                    st.window.request_redraw();
                    return;
                }
                if pressed && let Some(vi) = st.status.more_tabs_at(x, y) {
                    st.editor.focus = vi;
                    if let Some(c) = st.editor.registry.get("buffer.list") {
                        st.editor.run(c);
                    }
                    st.window.request_redraw();
                    return;
                }
                if pressed && let Some((vi, buf)) = st.status.tab_at(x, y) {
                    st.editor.click_tab(vi, buf);
                    st.window.request_redraw();
                    return;
                }
                if pressed && let Some(i) = st.status.menu_row(x, y) {
                    if let Some(c) = &mut st.editor.lsp.completion {
                        c.menu.selected = i;
                    }
                    if let Some(cmd) = st.editor.registry.get("completion.accept") {
                        st.editor.run(cmd);
                    }
                    st.window.request_redraw();
                    return;
                }
                if !pressed && self.resizing.take().is_some() {
                    return;
                }
                if pressed && let Some(d) = self.divider_at(x, y) {
                    self.resizing = Some(d);
                    return;
                }
                // The scroll bar: the thumb is dragged from where it was grabbed; a press beside it
                // brings its middle there first.
                if pressed
                    && let Some(vi) = self.bar_at(x, y)
                    && let Some((thumb, ..)) = self.scroll_thumb(vi)
                {
                    self.show_bar(vi);
                    let on = (thumb.y..thumb.y + thumb.h).contains(&y);
                    self.bar_drag = Some(if on { y - thumb.y } else { thumb.h / 2.0 });
                    if !on {
                        self.drag_bar();
                    }
                    self.st.as_ref().unwrap().window.request_redraw();
                    return;
                }
                if !pressed && self.dragging && self.term_mouse(Mouse::Release, 0) {
                    self.dragging = false;
                    return;
                }
                self.dragging = pressed;
                if let Some((buf, link)) = self.pressed_link.take().filter(|_| !pressed) {
                    let st = self.st.as_mut().unwrap();
                    if buf == st.editor.view().buf && st.editor.view().sel.range().is_empty() {
                        st.editor.open_link(buf, link);
                        st.window.request_redraw();
                    }
                    return;
                }
                if pressed && let Some((vi, r)) = self.pane_at(x, y) {
                    let st = self.st.as_mut().unwrap();
                    let b = &st.editor.buffers[st.editor.views[vi].buf];
                    if b.term.is_some() {
                        st.editor.focus = vi; // and the drag selects, or goes to the program
                        self.term_mouse(Mouse::Press, 0);
                        return;
                    }
                    if b.md.is_some() {
                        // The drag selects; a link opens when the button goes up without one.
                        st.editor.focus = vi;
                        let buf = st.editor.views[vi].buf;
                        self.pressed_link = st.status.link_at(x, y);
                        if let Some(at) = st.status.text_at(buf, x, y) {
                            st.editor.preview_click(vi, at, self.mods.shift_key());
                        }
                        st.window.request_redraw();
                        return;
                    }
                    if b.build.is_some() || b.git.is_some() || b.debug.is_some() || b.dashboard.is_some() {
                        st.editor.focus = vi;
                        if let Some((pb, link)) = st.status.link_at(x, y) {
                            let b = &st.editor.buffers[pb];
                            match (b.build.is_some(), b.debug.is_some()) {
                                (true, _) => st.editor.build_click(pb, link),
                                (_, true) => st.editor.debug_click(link),
                                _ if b.dashboard.is_some() => st.editor.dashboard_click(link),
                                _ => st.editor.git_click(pb, link),
                            }
                        }
                        self.dragging = false;
                        st.window.request_redraw();
                        return;
                    }
                    if b.picture.is_some() {
                        st.editor.focus = vi; // and the drag pans it
                        st.window.request_redraw();
                        return;
                    }
                    let at = st.renderer.hit(&st.editor, vi, r, x, y);
                    if self.mods.alt_key() {
                        st.editor.mc_click(vi, at);
                        self.dragging = false;
                        st.window.request_redraw();
                        return;
                    }
                    st.editor.click(vi, at, self.mods.shift_key());
                    // Ctrl+click: go to the definition of what was clicked.
                    if self.mods.control_key() && let Some(cmd) = st.editor.registry.get("lsp.definition") {
                        self.dragging = false;
                        st.editor.run(cmd);
                        st.editor.clear_link();
                    }
                    st.window.request_redraw();
                }
            }
            // Middle and right buttons over a terminal go to a program that asks for the mouse.
            WindowEvent::MouseInput { state, button: button @ (MouseButton::Middle | MouseButton::Right), .. }
                if st.editor.files.is_none()
                    && st.editor.palette.is_none()
                    // A release anywhere ends a press that started over a terminal.
                    && (state == ElementState::Released && self.dragging && self.term_button != 0
                        || self.panes.iter().find(|(_, r)| r.contains(self.pointer.0, self.pointer.1)).is_some_and(|&(vi, _)| st.editor.buffers[st.editor.views[vi].buf].term.is_some())) =>
            {
                let pressed = state == ElementState::Pressed;
                if pressed {
                    st.editor.focus = self.panes.iter().find(|(_, r)| r.contains(self.pointer.0, self.pointer.1)).map_or(st.editor.focus, |&(vi, _)| vi);
                }
                self.dragging = pressed;
                let b = if button == MouseButton::Middle { 1 } else { 2 };
                self.term_mouse(if pressed { Mouse::Press } else { Mouse::Release }, b);
            }
            // Right click: the file manager's context menu, at the entry under the pointer.
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Right, .. } => {
                let (x, y) = self.pointer;
                st.editor.menu_closing = st.editor.menu.take();
                if let Some((col, row)) = st.status.files_hit(x, y) {
                    if let (1, Some(i)) = (col, row) {
                        st.editor.files_select(i);
                    }
                    st.editor.files_menu(x, y);
                }
                st.window.request_redraw();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0 * st.renderer.line_h,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                if st.status.scroll_hover(self.pointer.0, self.pointer.1, dy) {
                    st.window.request_redraw();
                    return;
                }
                // The wheel over a palette or the file manager moves its selection, over a preview scrolls it.
                if st.status.over_overlay(self.pointer.0, self.pointer.1) {
                    let down = dy < 0.0;
                    let cmd = match (st.editor.palette.is_some(), down) {
                        (true, true) => "palette.next",
                        (true, false) => "palette.prev",
                        _ if matches!(st.status.files_hit(self.pointer.0, self.pointer.1), Some((2, _))) => if down { "files.preview_down" } else { "files.preview_up" },
                        (false, true) => "files.down",
                        (false, false) => "files.up",
                    };
                    // shortcut: one row per wheel event; scale by the delta if touchpads feel slow.
                    if dy != 0.0 && let Some(c) = st.editor.registry.get(cmd) {
                        st.editor.run(c);
                        st.window.request_redraw();
                    }
                    return;
                }
                if let Some((vi, r)) = self.pane_at(self.pointer.0, self.pointer.1) {
                    let st = self.st.as_mut().unwrap();
                    // With Ctrl it sizes the code font, a step a notch; over an image it zooms that instead.
                    if self.mods.control_key() && st.editor.buffers[st.editor.views[vi].buf].picture.is_none() {
                        self.zoom_rest += match delta {
                            MouseScrollDelta::LineDelta(_, y) => y,
                            MouseScrollDelta::PixelDelta(d) => d.y as f32 / 100.0, // a touchpad's small ones add up
                        };
                        let steps = self.zoom_rest.trunc();
                        self.zoom_rest -= steps;
                        if let Some(c) = st.editor.registry.get(if steps > 0.0 { "font.bigger" } else { "font.smaller" }) {
                            (0..steps.abs() as usize).for_each(|_| st.editor.run(c));
                            st.window.request_redraw();
                        }
                        return;
                    }
                    if dy != 0.0 {
                        self.show_bar(vi);
                    }
                    let st = self.st.as_mut().unwrap();
                    // The wheel over an image zooms it around the pointer.
                    let bi = st.editor.views[vi].buf;
                    if let Some(p) = st.editor.buffers[bi].picture.as_deref_mut() {
                        let steps = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y,
                            MouseScrollDelta::PixelDelta(d) => d.y as f32 / 100.0,
                        };
                        p.zoom_at(1.25f32.powf(steps), [self.pointer.0 - (r.x + r.w / 2.0), self.pointer.1 - (r.y + r.h / 2.0)]);
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a preview scrolls it (its line and scroll are in points).
                    if let Some(p) = st.editor.buffers[bi].md.as_deref_mut() {
                        let lines = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                            MouseScrollDelta::PixelDelta(d) => d.y as f32 / (p.line * st.window.scale_factor() as f32).max(1.0),
                        };
                        p.scroll.target = (p.scroll.target - lines * p.line).clamp(0.0, (p.height - p.page).max(0.0));
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a start page too tall for its pane scrolls it.
                    if let Some(d) = st.editor.buffers[bi].dashboard.as_deref_mut() {
                        let points = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y * 3.0 * self.theme.row_height,
                            MouseScrollDelta::PixelDelta(p) => p.y as f32 / st.window.scale_factor() as f32,
                        };
                        d.scroll.target = (d.scroll.target - points).clamp(0.0, d.max);
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a build buffer scrolls its output (while it scrolled up, new output does not pull it down).
                    if let Some(b) = st.editor.buffers[bi].build.as_deref_mut() {
                        let lines = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                            MouseScrollDelta::PixelDelta(d) => d.y as f32 / (b.line * st.window.scale_factor() as f32).max(1.0),
                        };
                        let max = (b.height - b.page).max(0.0);
                        b.scroll.target = (b.scroll.target - lines * b.line).clamp(0.0, max);
                        b.follow = b.scroll.target >= max - 1.0;
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a row of a git or debugger panel moves that panel's selection.
                    // shortcut: one row per wheel event, as in the palette; scale by the delta if touchpads feel slow.
                    if dy != 0.0
                        && let Some((pb, link)) = st.status.link_at(self.pointer.0, self.pointer.1)
                        && (st.editor.buffers[pb].git.is_some() || st.editor.buffers[pb].debug.is_some())
                    {
                        self.bar_due = None; // nothing scrolls
                        if st.editor.buffers[pb].git.is_some() {
                            st.editor.git_wheel(pb, link, dy < 0.0);
                        } else {
                            st.editor.debug_wheel(link, dy < 0.0);
                        }
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over the debug console scrolls it.
                    if let Some(d) = st.editor.buffers[bi].debug.as_deref_mut().filter(|d| d.console) {
                        let lines = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                            MouseScrollDelta::PixelDelta(p) => p.y as f32 / (d.line * st.window.scale_factor() as f32).max(1.0),
                        };
                        d.scroll_by(-lines * d.line);
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a git buffer scrolls its diff.
                    if let Some(g) = st.editor.buffers[bi].git.as_deref_mut() {
                        let lines = match delta {
                            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                            MouseScrollDelta::PixelDelta(d) => d.y as f32 / (g.line * st.window.scale_factor() as f32).max(1.0),
                        };
                        g.scroll.target = (g.scroll.target - lines * g.line).clamp(0.0, (g.height - g.page).max(0.0));
                        st.window.request_redraw();
                        return;
                    }
                    // The wheel over a terminal scrolls its scrollback (or sends arrows to less, vim).
                    if let Some(t) = &st.editor.buffers[bi].term {
                        // shortcut: a touchpad's small pixel deltas round to no line; sum them if touchpad scrolling feels dead.
                        let lines = match delta {
                            MouseScrollDelta::LineDelta(_, y) => (y * 3.0).round(),
                            MouseScrollDelta::PixelDelta(p) => (p.y as f32 / st.renderer.line_h).round(),
                        };
                        let (line, col, _) = st.renderer.term_cell(&st.editor, vi, r, self.pointer.0, self.pointer.1);
                        t.wheel(lines as i32, line, col, [self.mods.shift_key(), self.mods.alt_key(), self.mods.control_key()]);
                        st.window.request_redraw();
                        return;
                    }
                    st.editor.lsp.hover = None; // it would float over other text
                    let (dx, dy) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (x * 3.0 * st.renderer.cell_w, y * 3.0),
                        MouseScrollDelta::PixelDelta(p) => (p.x as f32, p.y as f32 / st.renderer.line_h),
                    };
                    let v = &mut st.editor.views[vi];
                    let b = &st.editor.buffers[v.buf];
                    let last = b.rope.len_lines().saturating_sub(1);
                    let max = (b.srow_of(last) + b.line_rows(last) - 1) as f32;
                    v.scroll_y.target = (v.scroll_y.target - dy).clamp(0.0, max);
                    v.scroll_x.target = (v.scroll_x.target - dx).max(0.0);
                    st.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                let start = Instant::now();
                let dt = (start - self.last_frame).as_secs_f32().min(MAX_DT);
                if self.was_animating {
                    self.frame_interval.0.push(dt * 1000.0);
                }
                self.last_frame = start;
                let frame = match st.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                    _ => {
                        st.surface.configure(&st.device, &st.config);
                        st.window.request_redraw();
                        return;
                    }
                };
                let work = Instant::now();
                st.editor.move_marks(); // edits made outside a command (a server's, a reload) too
                let target = frame.texture.create_view(&Default::default());
                let ui_target = frame.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(st.config.format.remove_srgb_suffix()), ..Default::default() });
                let scale = st.window.scale_factor() as f32;
                let (w, h) = (st.config.width as f32, st.config.height as f32);
                let area = Rect { x: 0.0, y: 0.0, w, h };
                self.panes.clear();
                let resizing = st.editor.step_panes(dt, self.theme.popup_anim_ms, area, (self.theme.border_width * scale).round(), &mut self.panes);
                // The tab bar takes the top of each pane with more than one tab, sliding in and out.
                let th = (self.theme.tabbar_height * scale).round();
                self.tab_panes.clear();
                self.tab_names.clear();
                self.tab_bufs.clear();
                self.dividers.clear();
                st.editor.layout.dividers(area, (self.theme.border_width * scale).round(), &mut self.dividers);
                self.pane_dims.clear();
                self.pane_dims.extend(self.panes.iter().map(|&(vi, r)| ([r.x, r.y, r.w, r.h], st.editor.dimmed(vi))));
                if th > 0.0 {
                    for (vi, r) in &mut self.panes {
                        let v = &st.editor.views[*vi];
                        let th = (th * v.bar.value).round();
                        let b = &st.editor.buffers[v.buf];
                        let start = self.tab_bufs.len();
                        self.tab_bufs.extend(&v.tabs);
                        self.tab_panes.push((*vi, v.buf, [r.x, r.y, r.w, th.min(r.h)], start..self.tab_bufs.len(), if b.special() { 0.0 } else { st.renderer.text_x(&b.rope) }));
                        (r.y, r.h) = (r.y + th, (r.h - th).max(0.0));
                    }
                    self.tab_names.extend(st.editor.buffers.iter().enumerate().map(|(i, b)| (st.editor.tab_name(i), b.dirty(), b.icon())));
                }
                // `font.bigger` and the like: the code font only (shapes again, so only on a change).
                let zoom = 1.0 + 0.1 * st.editor.font_zoom as f32;
                if zoom != st.renderer.zoom {
                    st.renderer.zoom = zoom;
                    st.renderer.set_theme(&self.theme, st.window.scale_factor() as f32);
                }
                let animating = st.renderer.render(&st.device, &st.queue, &target, [w, h], &mut st.editor, &self.panes, &self.theme, dt);
                // Each preview in the pane with the focus, else the first one showing it, with the line of its source's cursor (the focused view's, else the first one showing it).
                self.preview_panes.clear();
                let focus = st.editor.focus;
                for &(vi, r) in self.panes.iter().filter(|p| p.0 == focus).chain(&self.panes) {
                    let bi = st.editor.views[vi].buf;
                    let b = &st.editor.buffers[bi];
                    if b.md.is_none() && b.build.is_none() && b.git.is_none() && b.debug.is_none() && b.dashboard.is_none() || self.preview_panes.iter().any(|q| q.0 == bi) {
                        continue;
                    }
                    let e = &st.editor;
                    let view = b.md.as_ref().and_then(|p| p.source).and_then(|s| std::iter::once(e.focus).chain(0..e.views.len()).find(|&v| e.views[v].buf == s));
                    let line = view.map(|v| e.buffers[e.views[v].buf].rope.char_to_line(e.views[v].sel.head));
                    self.preview_panes.push((bi, [r.x, r.y, r.w, r.h], line, vi));
                }

                st.editor.prepare_overlays();
                let (line, col) = line_col(&st.editor.buf().rope, st.editor.view().sel.head);
                self.position.clear();
                use std::fmt::Write;
                match &st.editor.buf().picture {
                    Some(p) => p.describe(&mut self.position),
                    None if let Some(t) = &st.editor.buf().term => {
                        // A shell's title is often its whole path: a third of the window, its end kept.
                        // shortcut: counts letters as half as wide as high; measure them if a wide UI font takes more.
                        let (title, fit) = (t.title(), (w / scale / 3.0 / (self.theme.ui_font_size / 2.0)) as usize);
                        let over = (title.chars().count() + 1).saturating_sub(fit);
                        if over > 1 {
                            self.position.push('…');
                        }
                        self.position.extend(title.chars().skip(if over > 1 { over } else { 0 }));
                    }
                    None if let Some(p) = &st.editor.buf().md => {
                        let _ = write!(self.position, "{:.0}%", 100.0 * p.scroll.target / (p.height - p.page).max(1.0));
                    }
                    None if let Some(b) = &st.editor.buf().build => {
                        self.position.push_str(b.system.name());
                    }
                    None if let Some(g) = &st.editor.buf().git => {
                        self.position.push_str(&g.branch);
                    }
                    None if st.editor.buf().debug.is_some() => {
                        self.position.push_str(st.editor.debug.session.as_ref().map_or("no session", |s| s.adapter));
                    }
                    None if st.editor.buf().dashboard.is_some() => {}
                    None => {
                        let _ = write!(self.position, "{}:{}", line + 1, col + 1);
                    }
                }
                let held = self.bar_over || self.bar_drag.is_some();
                self.bar_lit.target = held as u8 as f32;
                self.bar_fade.target = (held || self.bar_due.is_some()) as u8 as f32;
                let bar_moving = self.bar_fade.step(dt, self.theme.popup_anim_ms) | self.bar_lit.step(dt, self.theme.popup_anim_ms);
                let opacity = self.theme.scrollbar_opacity;
                let opacity = self.bar_fade.value * (opacity + (1.0 - opacity) * 0.6 * self.bar_lit.value);
                let thumb = if opacity > 0.0 { self.scroll_thumb(self.bar_view) } else { None };
                let scrollbar = thumb.map(|(t, ..)| ([t.x, t.y, t.w, t.h], opacity));
                let st = self.st.as_mut().unwrap();
                let keys = st.editor.key_menu().or_else(|| st.editor.files_keys());
                let error = self.theme_error.as_deref().or(self.config_error.as_deref());
                let hold = Duration::from_secs_f32(self.theme.status_ms.max(0.0) / 1000.0);
                let (pill, due) = st.editor.pill(Instant::now(), self.pill_edge, error, &self.position, hold);
                self.pill_due = due;
                let text = !st.editor.buf().special() || st.editor.buf().term.is_some();
                // The word starts where the cursor is going, less what is typed of it (a cell each).
                let c = &st.editor.view().cursor_x;
                let typed = st.editor.completion_len();
                let word = st.renderer.cursor[0] + c.target - c.value - typed.unwrap_or(0) as f32 * st.renderer.cell_w;
                let popups = Popups { word, completion: st.editor.lsp.completion.as_ref().filter(|_| typed.is_some()), hover: st.editor.lsp.hover.as_ref(), cursor: st.renderer.cursor, line_h: st.renderer.line_h, pointer: Some(self.hover_pointer) };
                let status = Status { pill: pill.as_ref(), keys: keys.as_ref(), errors: st.editor.diagnostic_counts()[0] > 0, cursor: text, scrollbar, tabs: prowl_ui::Tabs { names: &self.tab_names, panes: &self.tab_panes, bufs: &self.tab_bufs, pointer: [self.pointer.0, self.pointer.1] }, panes: &self.pane_dims, dividers: (&self.dividers, 1.0 - st.editor.max.value) };
                let overlays = Overlays { palette: st.editor.palette.as_ref(), closing: st.editor.closing.as_ref(), files: st.editor.files.as_ref(), files_closing: st.editor.files_closing.as_ref(), menu: st.editor.menu.as_ref(), menu_closing: st.editor.menu_closing.as_ref() };
                let panes = &self.preview_panes;
                // Field by field: the chrome borrows other parts of the editor meanwhile.
                let debug = &st.editor.debug;
                // What is selected in each preview.
                let e = &st.editor;
                let sels: std::collections::HashMap<usize, _> = panes.iter().filter(|q| e.buffers[q.0].md.is_some()).map(|q| (q.3, (e.sel_range(q.3), e.views[q.3].sel.head))).filter(|(_, s)| !s.0.is_empty()).collect();
                let mut previews: Vec<prowl_ui::PreviewPane> = st
                    .editor
                    .buffers
                    .iter_mut()
                    .enumerate()
                    .filter_map(|(bi, b)| {
                        let &(_, rect, cursor, vi) = panes.iter().find(|q| q.0 == bi)?;
                        if let Some(d) = b.dashboard.as_deref_mut() {
                            return Some(prowl_ui::PreviewPane { buf: bi, rect, kind: prowl_ui::PaneKind::Dashboard(d), cursor, sel: None });
                        }
                        let kind = match (b.md.as_deref_mut(), b.build.as_deref_mut(), b.git.as_deref_mut(), b.debug.as_deref_mut()) {
                            (Some(p), ..) => prowl_ui::PaneKind::Preview(p),
                            (_, Some(x), ..) => prowl_ui::PaneKind::Build(x),
                            (_, _, Some(g), _) => prowl_ui::PaneKind::Git(g),
                            (.., Some(d)) => prowl_ui::PaneKind::Debug(debug, d),
                            _ => return None,
                        };
                        Some(prowl_ui::PreviewPane { buf: bi, rect, kind, cursor, sel: sels.get(&vi).cloned() })
                    })
                    .collect();
                let fading = st.status.draw(&st.window, &st.device, &st.queue, &ui_target, [st.config.width, st.config.height], &self.theme, &status, &overlays, &popups, &mut previews, dt);
                drop(previews);
                if st.editor.palette.is_some() || !st.status.palette_visible() {
                    st.editor.closing = None; // faded out, or another palette took its place
                }
                if let (Some(fm), Some(rows)) = (&mut st.editor.files, st.status.files_rows()) {
                    fm.rows = rows;
                }
                if st.editor.files.is_some() || !st.status.files_visible() {
                    st.editor.files_closing = None;
                }
                if st.editor.menu.is_some() || !st.status.menu_visible() {
                    st.editor.menu_closing = None;
                }

                st.window.pre_present_notify();
                st.queue.present(frame);
                let now = Instant::now();
                self.frame_cpu.0.push((now - work).as_secs_f32() * 1000.0);
                if let Some(k) = self.key_at.take() {
                    self.key_to_present.0.push((now - k).as_secs_f32() * 1000.0);
                }
                self.was_animating = animating;
                let reparsed = st.editor.parse_syntax(); // after present: off the key-to-screen path
                let synced = st.editor.sync_lsp();
                let previewed = st.editor.refresh_previews();
                if (st.editor.lsp.link.is_some() || self.on_link.is_some()) != self.hand {
                    self.hand = !self.hand;
                    st.window.set_cursor(if self.hand { CursorIcon::Pointer } else { CursorIcon::Default });
                }
                if animating || bar_moving || reparsed || synced || fading || previewed || resizing {
                    st.window.request_redraw();
                }
                if self.bench_keys.is_some_and(|n| self.key_to_present.0.len() >= n) || st.editor.quit {
                    if let Some(st) = self.st.as_mut() {
                        self.plugins.quit(&mut st.editor);
                    }
                    self.report();
                    el.exit();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let cli = cli::parse(std::env::args_os().skip(1)).unwrap_or_else(|e| {
        eprintln!("prowl: {e}");
        std::process::exit(2);
    });
    if let Some(text) = cli.print {
        println!("{text}");
        return;
    }
    let role = single::place().filter(|_| !cli.new && !cli.bench).map(|p| single::claim(&p, &cli.files, cli.wait)).transpose().unwrap_or_else(|e| {
        eprintln!("prowl: {e} (prowl --new starts another one)");
        std::process::exit(1);
    });
    let event_loop = || EventLoop::<Wake>::with_user_event().build().unwrap();
    let event_loop = match role {
        Some(single::Role::Handed(mut open)) => {
            single::raise();
            let _ = std::io::Read::read(&mut open, &mut [0]); // ends at once without --wait
            return;
        }
        Some(single::Role::First(first)) => {
            let el = event_loop();
            let proxy = el.create_proxy();
            first.listen(move |files, wait| proxy.send_event(Wake::Open(files, wait)).is_ok());
            el
        }
        None => event_loop(),
    };
    let theme_path = user_theme_path();
    let init_path = config_dir().map(|d| d.join("init.lua"));
    let (config, init_lua, config_error) = match read_config(init_path.as_deref()) {
        Ok((c, lua)) => (c, Some(lua), None),
        Err(e) => (Default::default(), None, Some(e)),
    };
    let theme_name = config.theme.clone().unwrap_or_else(|| "dark".into());
    let (theme, theme_error) = match load_theme(&theme_name, theme_path.as_deref()) {
        Ok(t) => (t, None),
        // The built-in theme always loads; only the user's files can fail.
        Err(e) => (load_theme("dark", None).expect("built-in theme"), Some(format!("theme: {e}"))),
    };
    let mut app = App {
        files: cli.files,
        benching: cli.bench,
        theme,
        theme_name,
        theme_path,
        theme_error,
        init_path,
        init_theme: config.theme.clone(),
        config,
        init_lua,
        plugins: prowl_lua::Plugins::new(config_dir(), state_dir()),
        config_error,
        st: None,
        proxy: event_loop.create_proxy(),
        grammar_job: None,
        mods: ModifiersState::empty(),
        pointer: (0.0, 0.0),
        dragging: false,
        color_drag: false,
        last_click: None,
        clicks: 1,
        term_button: 0,
        hover_due: None,
        hover_pointer: [0.0; 2],
        bar_view: 0,
        bar_due: None,
        bar_over: false,
        bar_drag: None,
        bar_fade: Smooth::default(),
        bar_lit: Smooth::default(),
        zoom_rest: 0.0,
        hand: false,
        panes: Vec::new(),
        tab_panes: Vec::new(),
        pane_dims: Vec::new(),
        tab_names: Vec::new(),
        tab_bufs: Vec::new(),
        dividers: Vec::new(),
        resizing: None,
        resize_cursor: false,
        hover_tab: None,
        on_link: None,
        preview_panes: Vec::new(),
        pressed_link: None,
        position: String::new(),
        pill_edge: false,
        pill_due: None,
        last_frame: Instant::now(),
        was_animating: false,
        key_at: None,
        key_to_present: Samples::default(),
        frame_cpu: Samples::default(),
        frame_interval: Samples::default(),
        bench_keys: env("PROWL_BENCH_KEYS"),
        bench: None,
        failed: false,
        keylog: std::env::var_os("PROWL_KEYLOG").is_some(),
    };
    event_loop.run_app(&mut app).unwrap();
    if app.failed {
        drop(app); // ends the language servers
        std::process::exit(1);
    }
}
