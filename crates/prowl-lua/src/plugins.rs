//! Plugins: Lua scripts with commands, events and timers (decision 0010). Each has a Lua state
//! of its own, so one that fails or is switched off takes nothing else with it. The built-in
//! ones are the repository's plugins/*.lua; the user's are <config>/plugins/*.lua, and replace
//! a built-in one of the same name. init.lua can do all of it too.

use std::{
    cell::Cell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use mlua::{Function, HookTriggers, IntoLuaMulti, Lua, MultiValue, Table, Value, VmState};
use prowl_core::{editor::Editor, language::FIELDS, palette::Kind, plugin::{Call, EVENTS, Plugin}};

use crate::{Config, PRELUDE, recorded};

const BUILTIN: [(&str, &str); 2] = [("doctor", include_str!("../../../plugins/doctor.lua")), ("playtime", include_str!("../../../plugins/playtime.lua"))];
pub(crate) const API: &str = include_str!("api.lua");
const INIT: &str = "init.lua";
/// A script that runs longer than this at once is stopped: the editor waits for it.
const LIMIT: Duration = Duration::from_secs(2);
/// Scripts may run each other's commands; this many in a row is a loop.
const MAX_CALLS: usize = 1000;

/// The first line of an error, without mlua's own words.
fn message(e: &mlua::Error) -> String {
    match e {
        mlua::Error::CallbackError { cause, .. } => message(cause),
        e => e.to_string().lines().next().unwrap_or_default().trim_start_matches("runtime error: ").trim_start_matches("syntax error: ").to_string(),
    }
}

/// A Lua state with the `prowl` table; `prowl.store` keeps its files in `state`/store.
pub(crate) fn new_state(state: Option<&Path>) -> mlua::Result<Lua> {
    let lua = Lua::new();
    lua.globals().set("_fields", FIELDS.map(|(name, kind)| [name, kind]))?;
    lua.load(PRELUDE).exec()?;
    let prowl: Table = lua.globals().get("prowl")?;
    let dir = state.map(|d| d.join("store"));
    let file = move |name: &str| -> Result<PathBuf, String> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(format!("{name:?}: letters, digits, _ and - only"));
        }
        Ok(dir.as_ref().ok_or("no state directory")?.join(format!("{name}.lua")))
    };
    let read_file = file.clone();
    prowl.set("_read", lua.create_function(move |_, name: String| {
        Ok(match read_file(&name).map(std::fs::read_to_string) {
            Ok(Ok(text)) => (true, Some(text)),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (true, None),
            Ok(Err(e)) => (false, Some(format!("{name}: {e}"))),
            Err(e) => (false, Some(e)),
        })
    })?)?;
    prowl.set("_write", lua.create_function(move |_, (name, text): (String, Option<String>)| {
        let write = |path: PathBuf| match &text {
            // Written beside it and renamed over it, so a crash never leaves half a file.
            Some(text) => {
                let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
                std::fs::create_dir_all(path.parent().expect("in store/")).and_then(|_| std::fs::write(&tmp, text)).and_then(|_| std::fs::rename(&tmp, &path))
            }
            None => std::fs::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
        };
        Ok(match file(&name).and_then(|p| write(p).map_err(|e| format!("{name}: {e}"))) {
            Ok(()) => (true, None),
            Err(e) => (false, Some(e)),
        })
    })?)?;
    prowl.set("_events", EVENTS.map(|e| e.0))?;
    lua.load(API).set_name("=prowl").exec()?;
    Ok(lua)
}

/// What `prowl.<name>(args)` does to the editor; `script` is who asks.
fn act(lua: &Lua, e: &mut Editor, script: &str, name: &str, args: MultiValue) -> mlua::Result<Value> {
    let text = |i: usize| lua.coerce_string(args.get(i).cloned().unwrap_or(Value::Nil)).map(|s| s.map(|s| s.to_string_lossy()).unwrap_or_default());
    let give = |s: Option<String>| s.map_or(Ok(Value::Nil), |s| lua.create_string(s).map(Value::String));
    match name {
        "command.run" => {
            let cmd = text(0)?;
            if !e.run_name(&cmd) {
                return Err(mlua::Error::runtime(format!("command.run: no command {cmd}")));
            }
        }
        "buffer.new" => e.new_named_buffer(&text(0)?, &text(1)?),
        "buffer.open" => e.open_path(&text(0)?),
        "buffer.path" => return give(e.buf().path.as_deref().map(|p| prowl_core::lsp::abs(p).to_string_lossy().into_owned())),
        "buffer.text" => return give(Some(e.buf().rope.to_string())),
        "buffer.append" => e.append_text(&text(0)?).map_err(|m| mlua::Error::runtime(format!("buffer.append: {m}")))?,
        "palette.open" => {
            let items = args.get(1).and_then(Value::as_table).cloned();
            let items = items.map_or(Ok(Vec::new()), |t| t.sequence_values::<String>().collect::<mlua::Result<_>>()).map_err(|_| mlua::Error::runtime("palette.open: items must be a list of strings"))?;
            e.open_list(script, &text(0)?, items);
        }
        "status.set" => {
            let key = (script.to_string(), text(0)?);
            match text(1)?.replace('\n', " ") {
                t if t.is_empty() => e.script_status.remove(&key),
                t => e.script_status.insert(key, t),
            };
        }
        "message.show" => e.message = text(0)?.replace('\n', " "),
        "editor.idle" => return Ok(Value::Number(e.last_input.elapsed().as_secs_f64())),
        "editor.focused" => return Ok(Value::Boolean(e.focused)),
        _ => return Err(mlua::Error::runtime(format!("{name}: not there"))),
    }
    Ok(Value::Nil)
}

struct Script {
    name: String,
    src: String,
    lua: Lua,
    config: Config,
    /// Each timer's period and when it is due; None once it failed.
    timers: Vec<(Duration, Option<Instant>)>,
    /// When the running call is stopped.
    deadline: Rc<Cell<Instant>>,
}

impl Script {
    fn new(name: &str, src: &str, lua: Lua) -> mlua::Result<Self> {
        let deadline = Rc::new(Cell::new(Instant::now() + LIMIT));
        let d = deadline.clone();
        lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |_, _| {
            if Instant::now() > d.get() { Err(mlua::Error::runtime("stopped: it ran for too long")) } else { Ok(VmState::Continue) }
        })?;
        Ok(Self { name: name.into(), src: src.into(), lua, config: Config::default(), timers: Vec::new(), deadline })
    }

    /// Loads a plugin: its file runs, with the editor at hand.
    fn load(name: &str, src: &str, state: Option<&Path>, e: &mut Editor) -> Result<Self, String> {
        let mut s = new_state(state).and_then(|lua| Self::new(name, src, lua)).map_err(|e| message(&e))?;
        let chunk = s.lua.load(src).set_name(format!("={name}")).into_function().map_err(|e| message(&e))?;
        s.call(e, chunk, ())?;
        s.config = recorded(&s.lua)?;
        if s.config.theme.is_some() {
            return Err("theme.set: the theme is init.lua's to set".into());
        }
        s.loaded().map_err(|e| message(&e))?;
        if let Some(c) = s.commands().iter().find(|c| e.registry.get(c).is_some()) {
            return Err(format!("command.set: {c} is Prowl's own command"));
        }
        Ok(s)
    }

    /// Its file ran: its timers start, and what it set up is settled.
    fn loaded(&mut self) -> mlua::Result<()> {
        for t in self.api("timer")?.get::<Table>("_fns")?.sequence_values::<Table>() {
            let every = Duration::from_secs_f64(t?.get(1)?);
            self.timers.push((every, Some(Instant::now() + every)));
        }
        self.lua.globals().get::<Table>("prowl")?.get::<Function>("_loaded")?.call(())
    }

    fn api(&self, domain: &str) -> mlua::Result<Table> {
        self.lua.globals().get::<Table>("prowl")?.get(domain)
    }

    fn commands(&self) -> Vec<String> {
        let fns = self.api("command").and_then(|t| t.get::<Table>("_fns"));
        fns.map(|t| t.pairs::<String, Value>().flatten().map(|p| p.0).collect()).unwrap_or_default()
    }

    /// Calls `f` with `prowl._call` acting on the editor meanwhile.
    fn call(&self, e: &mut Editor, f: Function, args: impl IntoLuaMulti) -> Result<(), String> {
        self.deadline.set(Instant::now() + LIMIT);
        let prowl: Table = self.lua.globals().get("prowl").map_err(|e| message(&e))?;
        let before: Value = prowl.get("_call").map_err(|e| message(&e))?;
        let result = self.lua.scope(|scope| {
            let act = scope.create_function_mut(|lua, (name, args): (String, MultiValue)| {
                Ok(match act(lua, e, &self.name, &name, args) {
                    Ok(v) => (true, v),
                    Err(e) => (false, Value::String(lua.create_string(message(&e))?)),
                })
            })?;
            prowl.set("_call", act)?;
            f.call::<()>(args)
        });
        let _ = prowl.set("_call", before);
        result.map_err(|e| message(&e))
    }
}

#[derive(Default)]
pub struct Plugins {
    /// The config directory (its plugins/) and the state directory (store/, plugins_off).
    config: Option<PathBuf>,
    state: Option<PathBuf>,
    /// The running ones by name, init.lua among them.
    scripts: BTreeMap<String, Script>,
    /// Why a plugin does not run.
    errors: BTreeMap<String, String>,
    /// The scripts' keys or options changed: the app applies the configuration again.
    pub changed: bool,
}

impl Plugins {
    pub fn new(config: Option<PathBuf>, state: Option<PathBuf>) -> Self {
        Self { config, state, ..Default::default() }
    }

    /// Every plugin there is, as (name, source), by name.
    fn files(&self) -> BTreeMap<String, Result<String, String>> {
        let mut all: BTreeMap<_, _> = BUILTIN.iter().map(|(n, s)| (n.to_string(), Ok(s.to_string()))).collect();
        let dir = self.config.as_ref().and_then(|c| std::fs::read_dir(c.join("plugins")).ok());
        for path in dir.into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "lua")) {
            if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
                all.insert(name.into(), std::fs::read_to_string(&path).map_err(|e| e.to_string()));
            }
        }
        all
    }

    fn off(&self) -> Vec<String> {
        let list = self.state.as_ref().and_then(|s| std::fs::read_to_string(s.join("plugins_off")).ok());
        list.unwrap_or_default().lines().map(String::from).collect()
    }

    /// The domains of plugins that are there but do not run: a key of theirs in init.lua is no mistake.
    pub fn sleeping(&self) -> Vec<String> {
        self.files().into_keys().filter(|n| !self.scripts.contains_key(n)).collect()
    }

    /// What the plugins set, by name; init.lua's own is the app's to apply, after these.
    pub fn configs(&self) -> impl Iterator<Item = (&str, &Config)> {
        self.scripts.values().filter(|s| s.name != INIT).map(|s| (s.name.as_str(), &s.config))
    }

    /// Starts new and changed plugins, stops the ones that are gone or off. An unchanged one
    /// runs on undisturbed.
    pub fn refresh(&mut self, e: &mut Editor) {
        let (files, off) = (self.files(), self.off());
        let gone: Vec<String> = self.scripts.values().filter(|s| s.name != INIT && (off.contains(&s.name) || !matches!(files.get(&s.name), Some(Ok(src)) if *src == s.src))).map(|s| s.name.clone()).collect();
        for name in gone {
            self.stop(e, &name);
        }
        self.errors.clear();
        for (name, src) in &files {
            if off.contains(name) || self.scripts.contains_key(name) {
                continue;
            }
            self.changed = true;
            match src.clone().and_then(|src| Script::load(name, &src, self.state.as_deref(), e)).and_then(|s| self.start(s)) {
                Ok(()) => {}
                Err(m) => {
                    e.script_status.retain(|k, _| k.0 != *name);
                    self.errors.insert(name.clone(), m);
                }
            }
        }
        self.names(e);
        e.plugins = files
            .iter()
            .map(|(name, src)| Plugin {
                name: name.clone(),
                about: src.as_deref().ok().and_then(|s| s.lines().next()?.strip_prefix("--")).unwrap_or_default().trim().into(),
                state: if off.contains(name) { "off" } else if self.errors.contains_key(name) { "error" } else { "on" },
            })
            .collect();
        if let Some((name, m)) = self.errors.iter().next() {
            e.message = said(name, m);
        }
    }

    /// Adds a loaded script, unless one of its commands is another's.
    fn start(&mut self, s: Script) -> Result<(), String> {
        for c in s.commands() {
            if let Some(other) = self.scripts.values().find(|o| o.commands().contains(&c)) {
                return Err(format!("command.set: {} has {c} already", other.name));
            }
        }
        self.scripts.insert(s.name.clone(), s);
        Ok(())
    }

    /// Runs a script's `editor.quit` and drops it.
    fn stop(&mut self, e: &mut Editor, name: &str) {
        self.event(e, "editor.quit", Some(name));
        self.scripts.remove(name);
        e.script_status.retain(|k, _| k.0 != name);
        self.changed = true;
    }

    /// init.lua ran in `lua` (`load_init`): its commands, events and timers join in.
    pub fn set_init(&mut self, e: &mut Editor, lua: Lua) -> Result<(), String> {
        if self.scripts.contains_key(INIT) {
            self.stop(e, INIT);
        }
        let mut s = Script::new(INIT, "", lua).map_err(|e| message(&e))?;
        s.loaded().map_err(|e| message(&e))?;
        let own = s.commands().into_iter().find(|c| e.registry.get(c).is_some());
        let done = match own {
            Some(c) => Err(format!("command.set: {c} is Prowl's own command")),
            None => self.start(s),
        };
        self.names(e);
        done
    }

    fn names(&self, e: &mut Editor) {
        let mut names: Vec<String> = self.scripts.values().flat_map(Script::commands).collect();
        names.sort();
        e.registry.set_scripts(names);
    }

    /// Does what waits in `Editor::calls`; true when there was anything.
    pub fn run(&mut self, e: &mut Editor) -> bool {
        let mut done = 0;
        while !e.calls.is_empty() {
            for call in std::mem::take(&mut e.calls) {
                done += 1;
                if done > MAX_CALLS {
                    e.calls.clear();
                    e.message = "plugins: commands run each other in a loop, stopped".into();
                    return true;
                }
                match call {
                    Call::Command(name) => {
                        if let Some((s, f)) = self.scripts.values().find_map(|s| Some((s, s.api("command").ok()?.get::<Table>("_fns").ok()?.get::<Function>(name.as_str()).ok()?))) {
                            self.report(e, s, f, ());
                        }
                    }
                    Call::Pick(script, item, i) => {
                        if let Some(s) = self.scripts.get(&script)
                            && let Ok(f) = s.api("palette").and_then(|t| t.get::<Function>("_fn"))
                        {
                            self.report(e, s, f, (item, i));
                        }
                    }
                    Call::Event(name) => self.event(e, name, None),
                    Call::Toggle(name) => self.toggle(e, &name),
                }
            }
        }
        done > 0
    }

    fn report(&self, e: &mut Editor, s: &Script, f: Function, args: impl IntoLuaMulti) -> bool {
        let r = s.call(e, f, args);
        if let Err(m) = &r {
            e.message = said(&s.name, m);
        }
        r.is_ok()
    }

    /// Runs what listens to `name`, in script `only` or in all of them.
    fn event(&self, e: &mut Editor, name: &str, only: Option<&str>) {
        debug_assert!(EVENTS.iter().any(|e| e.0 == name), "{name} is not in EVENTS");
        for s in self.scripts.values().filter(|s| only.is_none_or(|o| o == s.name)) {
            let fns = s.api("event").and_then(|t| t.get::<Table>("_fns")).and_then(|t| t.get::<Table>(name));
            for f in fns.map(|t| t.sequence_values::<Function>().flatten().collect::<Vec<_>>()).unwrap_or_default() {
                self.report(e, s, f, ());
            }
        }
    }

    /// Prowl closes.
    pub fn quit(&mut self, e: &mut Editor) {
        self.event(e, "editor.quit", None);
    }

    /// When the next timer is due.
    pub fn due(&self) -> Option<Instant> {
        self.scripts.values().flat_map(|s| s.timers.iter().filter_map(|t| t.1)).min()
    }

    /// Runs the timers that are due; true when there were any. One that fails stops, so it does
    /// not fail again every few seconds.
    pub fn tick(&mut self, e: &mut Editor) -> bool {
        let now = Instant::now();
        let due: Vec<(String, usize)> = self.scripts.values().flat_map(|s| s.timers.iter().enumerate().filter(|(_, t)| t.1.is_some_and(|d| d <= now)).map(|(i, _)| (s.name.clone(), i))).collect();
        for (name, i) in &due {
            let s = &self.scripts[name];
            let f = s.api("timer").and_then(|t| t.get::<Table>("_fns")?.get::<Table>(i + 1)?.get::<Function>(2));
            let ok = f.is_ok_and(|f| self.report(e, s, f, ()));
            let t = &mut self.scripts.get_mut(name).expect("just ran").timers[*i];
            t.1 = ok.then(|| Instant::now() + t.0);
        }
        !due.is_empty()
    }

    /// Switches a plugin on or off and remembers it; the plugin palette stays open.
    fn toggle(&mut self, e: &mut Editor, name: &str) {
        let mut off = self.off();
        let n = off.len();
        // One that failed is on: Enter switches it off, again tries it again.
        off.retain(|o| o != name);
        if off.len() == n {
            off.push(name.into());
        }
        let text: String = off.iter().map(|o| format!("{o}\n")).collect();
        let saved = self.state.as_ref().ok_or("no state directory".to_string()).and_then(|s| std::fs::create_dir_all(s).and_then(|_| std::fs::write(s.join("plugins_off"), text)).map_err(|e| e.to_string()));
        match saved {
            Ok(()) => self.refresh(e),
            Err(m) => e.message = format!("plugins: {m}"),
        }
        if !e.palette.as_ref().is_some_and(|p| p.kind != Kind::Plugins) {
            e.open_plugins(e.plugins.iter().position(|p| p.name == name).unwrap_or(0));
        }
    }
}

/// `m` with the script's name in front, unless Lua put it there (`playtime:12: …`).
fn said(name: &str, m: &str) -> String {
    if m.starts_with(name) { m.into() } else { format!("{name}: {m}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prowl_core::{buffer::Buffer, keymap::Keymaps, modal::Mode};

    struct NoClip;
    impl prowl_core::editor::Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: String) {}
    }

    struct Env {
        dir: PathBuf,
        e: Editor,
        p: Plugins,
    }

    impl Env {
        /// An editor with the built-in plugins and `own`, (name, source).
        fn new(test: &str, own: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("prowl-plugins-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("config/plugins")).unwrap();
            let p = Plugins::new(Some(dir.join("config")), Some(dir.join("state")));
            let mut env = Self { dir, e: Editor::new(vec![Buffer::new("", None)], Box::new(NoClip)), p };
            own.iter().for_each(|(n, s)| env.write(n, s));
            env.refresh();
            env
        }
        fn write(&self, name: &str, src: &str) {
            std::fs::write(self.dir.join(format!("config/plugins/{name}.lua")), src).unwrap();
        }
        /// As the app does: the plugins, then their keys.
        fn refresh(&mut self) {
            self.p.refresh(&mut self.e);
            self.keys();
        }
        fn keys(&mut self) {
            let mut k = Keymaps::default();
            self.e.registry.names().filter(|n| self.e.registry.get(n).is_none()).for_each(|n| k.add_layer(n.split_once('.').unwrap().0));
            for (_, c) in self.p.configs() {
                c.binds.iter().for_each(|(l, keys, cmd)| k.set(l, keys, cmd.as_deref()).unwrap());
            }
            self.e.keymaps = k;
        }
        fn run(&mut self, name: &str) {
            assert!(self.e.run_name(name), "no command {name}");
            self.p.run(&mut self.e);
        }
        fn type_(&mut self, text: &str) {
            for c in text.chars() {
                let typed = c.to_string();
                match c {
                    '\n' => self.e.key("enter", None),
                    ' ' => self.e.key("space", Some(" ")),
                    _ => self.e.key(&typed, Some(&typed)),
                }
                self.p.run(&mut self.e);
            }
        }
        fn state(&self, name: &str) -> &'static str {
            self.e.plugins.iter().find(|p| p.name == name).unwrap().state
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_plugin_uses_the_whole_api() {
        let mut t = Env::new("api", &[("mine", r#"-- Mine: a test
            prowl.store.set("mine", { n = 1, list = { "a\nb", true }, half = 0.5 })
            prowl.keymap.set("mine", "x y", "mine.keyed")
            prowl.command.set("mine.open", function()
              prowl.buffer.new("mine", "one")
              prowl.buffer.append(" two")
              local s = prowl.store.get("mine")
              prowl.status.set("mine", prowl.buffer.text() .. "|" .. s.list[1] .. "|" .. s.half + s.n)
              prowl.palette.open("pick", { "first", "second" }, function(item, i) prowl.message.show(item .. i) end)
            end)
            prowl.command.set("mine.keyed", function() prowl.command.run("mine.after"); prowl.buffer.append("!") end)
            prowl.command.set("mine.after", function() prowl.buffer.append("?") end)
            prowl.event.on("buffer.save", function() prowl.message.show("saw " .. prowl.buffer.path()) end)
            assert(prowl.store.get("nothing") == nil and prowl.editor.focused() and prowl.editor.idle() < 60)
        "#)]);
        assert_eq!((t.state("mine"), t.e.message.as_str()), ("on", ""));
        assert_eq!(t.e.plugins.iter().find(|p| p.name == "mine").unwrap().about, "Mine: a test");
        t.run("mine.open");
        assert_eq!(t.e.script_status[&("mine".to_string(), "mine".to_string())], "one two|a b|1.5", "{}", t.e.message);
        t.e.key("down", None);
        t.e.key("enter", None);
        t.p.run(&mut t.e);
        assert_eq!(t.e.message, "second2");

        // The buffer has its own key layer, and closes without asking.
        assert_eq!((t.e.buf().name().as_str(), t.e.buf().dirty()), ("mine", false));
        t.type_("xy");
        assert_eq!(t.e.buf().rope.to_string(), "one two!?", "a script's command runs after the one that called it");
        let file = t.dir.join("saved.txt");
        assert!(t.e.run_name("command.line"));
        t.type_(&format!("w {}\n", file.display()));
        assert_eq!(t.e.message, format!("saw {}", file.display()));
        assert!(t.e.buf().name() == "saved.txt" && file.exists());
    }

    #[test]
    fn a_bad_plugin_says_so_and_harms_nothing() {
        let mut t = Env::new("bad", &[
            ("syntax", "prowl.command.set("),
            ("thief", "prowl.command.set('buffer.save', function() end)"),
            ("wrong", "prowl.command.set('wrong.args', function() prowl.buffer.append() end)\nprowl.command.set('wrong.loop', function() while true do end end)\nprowl.command.set('wrong.self', function() prowl.command.run('wrong.self') end)\nprowl.command.set('wrong.late', function() prowl.keymap.set('text', 'x', 'buffer.save') end)\nprowl.command.set('wrong.none', function() prowl.command.run('no.such') end)"),
            ("late", "prowl.timer.every(0.1, function() error('oh no') end)"),
        ]);
        assert_eq!(["syntax", "thief", "wrong", "doctor", "playtime"].map(|n| t.state(n)), ["error", "error", "on", "on", "on"]);
        assert!(t.p.errors["thief"].contains("buffer.save is Prowl's own command"), "{:?}", t.p.errors);
        assert!(t.p.errors["syntax"].starts_with("syntax:1:"), "{:?}", t.p.errors);
        for (cmd, says) in [("wrong.args", "wrong:1: usage: prowl.buffer.append(text)"), ("wrong.loop", "ran for too long"), ("wrong.self", "in a loop"), ("wrong.late", "only while the script loads"), ("wrong.none", "wrong:5: command.run: no command no.such")] {
            t.run(cmd);
            assert!(t.e.message.contains(says), "{cmd}: {}", t.e.message);
        }
        // A failing timer says it once and stops.
        std::thread::sleep(Duration::from_millis(120));
        assert!(t.p.tick(&mut t.e) && t.e.message == "late:1: oh no", "{}", t.e.message);
        assert_eq!(t.p.scripts["late"].timers[0].1, None);
    }

    #[test]
    fn switching_editing_and_replacing_plugins() {
        let mut t = Env::new("switch", &[("mine", "prowl.command.set('mine.a', function() end)\nprowl.event.on('editor.quit', function() prowl.store.set('mine', 'bye') end)\nprowl.status.set('x', 'shown')")]);
        assert!(t.e.registry.has("mine.a") && t.e.script_status.values().any(|s| s == "shown"));
        let row = t.e.plugins.iter().position(|p| p.name == "mine").unwrap();
        t.run("plugin.list");
        for _ in 0..row {
            t.e.key("down", None);
        }
        t.e.key("enter", None);
        t.p.run(&mut t.e);
        assert_eq!((t.state("mine"), t.e.palette.as_ref().unwrap().kind, t.e.palette.as_ref().unwrap().selected), ("off", Kind::Plugins, row), "the palette stays");
        assert!(!t.e.registry.has("mine.a") && !t.e.script_status.values().any(|s| s == "shown"));
        assert!(std::fs::read_to_string(t.dir.join("state/store/mine.lua")).unwrap().contains("bye"), "it could save first");
        // Still off for the next Prowl; on again by the same key.
        let mut next = Plugins::new(t.p.config.clone(), t.p.state.clone());
        next.refresh(&mut t.e);
        assert_eq!(t.state("mine"), "off");
        t.e.key("enter", None);
        t.p.run(&mut t.e);
        assert!(t.state("mine") == "on" && t.e.registry.has("mine.a"));

        // A saved change is taken up; a file called doctor replaces the built-in one.
        t.write("mine", "prowl.command.set('mine.b', function() end)");
        t.write("doctor", "prowl.command.set('doctor.mine', function() end)");
        t.refresh();
        assert_eq!(["mine.a", "mine.b", "doctor.open", "doctor.mine"].map(|c| t.e.registry.has(c)), [false, true, false, true]);
    }

    #[test]
    fn init_lua_can_do_it_too() {
        let mut t = Env::new("init", &[]);
        let (c, lua) = crate::load_init("prowl.command.set('my.hi', function() prowl.message.show('hi') end)\nprowl.keymap.set('text.normal', 'Q', 'my.hi')", "init.lua", None).unwrap();
        assert_eq!(c.binds.len(), 1);
        t.p.set_init(&mut t.e, lua).unwrap();
        t.run("my.hi");
        assert_eq!(t.e.message, "hi");
        let e = crate::load_init("prowl.message.show('x')", "init.lua", None).err().unwrap();
        assert!(e.contains("not while init.lua loads"), "{e}");
    }

    #[test]
    fn doctor_listens_and_answers() {
        let mut t = Env::new("doctor", &[]);
        t.run("doctor.open");
        assert!(t.e.buf().name() == "doctor" && t.e.vim.mode == Mode::Insert, "{}", t.e.message);
        let mut ask = |said: &str| {
            let before = t.e.buf().rope.len_chars();
            t.type_(&format!("{said}\n"));
            let text = t.e.buf().rope.slice(before..).to_string();
            assert!(text.starts_with(&format!("{said}\n\n")) && text.ends_with("\n\n") && t.e.message.is_empty(), "{text:?} {}", t.e.message);
            text[said.len()..].trim().to_string()
        };
        // What Emacs's own doctor answers to the same lines (no chance in these).
        for (line, answer) in [
            ("Hello", "How do you do?  What brings you to see me?"),
            ("I hate my compiler.", "Why do you hate your compiler?"),
            ("i am very depressed", "Are you depressed often?"),
            ("because my mother does not love me", "Is it because your mother does not love you that you came to me?"),
            ("i want to", "To what ?"), // the next line is the word
            ("sleep", "Why do you say you might want sleep?"),
            ("i want a new car", "How does it feel to want?"),
            ("why are you asking me this", "What do you think?"),
            ("my computer is too slow", "You have your mind on computers, it seems."),
            ("i am afraid of the dark", "What makes you believe you are afraid of the dark?"),
            ("", "Can you elaborate on that?"),
        ] {
            assert_eq!(ask(line), answer);
        }
    }

    #[test]
    fn playtime_counts_saves_and_adds_up() {
        let mut t = Env::new("playtime", &[]);
        let file = t.dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        t.e.open_path(&file.to_string_lossy());
        t.p.run(&mut t.e);
        let status = |t: &Env| t.e.script_status.values().next().cloned().unwrap_or_default();
        assert_eq!(status(&t), "0s · Σ 0s");
        // Another Prowl saved an hour meanwhile: it stays.
        let store = t.dir.join("state/store/playtime.lua");
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, "{ total = 3600, since = 0, days = {}, files = { ['/x'] = { 3600, 0 } } }").unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        t.p.quit(&mut t.e);
        let saved = std::fs::read_to_string(&store).unwrap();
        assert!(saved.contains("[\"total\"] = 3601") || saved.contains("[\"total\"] = 3602"), "{saved}");
        assert!(saved.contains("a.txt") && saved.contains("[\"/x\"]"));
        t.run("playtime.report");
        let p = t.e.palette.as_ref().unwrap();
        assert!(p.item(0).ends_with("/x") && p.item(0).contains("1h 00m") && p.item(1).ends_with("a.txt"));
        t.e.palette = None;

        // Without the focus nothing counts. A damaged file is said, and never written over.
        t.e.focused = false;
        std::thread::sleep(Duration::from_millis(1100));
        t.p.quit(&mut t.e);
        assert_eq!(std::fs::read_to_string(&store).unwrap(), saved);
        std::fs::write(&store, "{ total = ").unwrap();
        let mut next = Plugins::new(t.p.config.clone(), t.p.state.clone());
        next.refresh(&mut t.e);
        assert!(t.state("playtime") == "error" && t.e.message.contains("is damaged"), "{}", t.e.message);
        assert_eq!(std::fs::read_to_string(&store).unwrap(), "{ total = ");
    }
}
