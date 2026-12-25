<div align="center">

<img src="packaging/prowl.svg" width="120" alt="Prowl's icon: an orange cat peeking over a terminal prompt">

# Prowl

**A quiet, fast, endlessly tweakable code editor.**
Modal like Neovim · smooth like Neovide · rich like Emacs · light like Focus

[![License: WTFPL](https://img.shields.io/badge/license-WTFPL-brightgreen.svg)](LICENSE)
![Rust](https://img.shields.io/badge/written%20in-Rust-orange.svg)
![Platform](https://img.shields.io/badge/platform-Linux-blue.svg)
![Status](https://img.shields.io/badge/status-pre--alpha-yellow.svg)
![Vibecoded](https://img.shields.io/badge/vibecoded-98%25-ff69b4.svg)

[Why](#-why-create-yet-another-code-editor) ·
[Features](#-features) ·
[Config](#-what-the-config-looks-like) ·
[Architecture](#-how-it-fits-together) ·
[Roadmap](#-roadmap) ·
[Vibecoded](#-98-vibecoded) ·
[Building](#-building)

<img src="docs/images/code.png" width="900" alt="Rust code in Prowl, with a documentation card open over it">

</div>

---

> [!NOTE]
> **This is my editor, not a product.** Prowl is what you get when you take my Neovim config, my Emacs config, my habits and my taste in colors, and melt them down into one program. I made it so I could stop hopping between editors and never have to pick one again. Every key, default and odd little feature is here because *I* wanted it, usually because I already had it in one of those configs and was tired of keeping them all alive.
>
> So it isn't trying to be for everyone. It is public because why not: look around, steal ideas, fork it. I use it every day, it is still pre-alpha, and things change whenever I feel like it.

## ✨ What is it?

Prowl is a native GUI code editor written in Rust, with its own GPU text renderer and Lua for configuration and plugins.

| | |
|---|---|
| 🎹 **Modal where it matters** | Vim-style motions, operators, text objects and regex in code. Everywhere else you get plain, sane shortcuts. No Emacs pinky. |
| ⌨️ **Everything is a command** | One registry of named commands. Keys, the palette, the `:` line and Lua all call the same thing. |
| 🧩 **Everything is a buffer** | Code, images, git, terminal, debugger, builds. Each type has its own look and its own keys. Open a picture in the editor with no terminal graphics hacks. |
| ⚡ **Fast and smooth** | Low input latency (about 8 ms from key to screen on my machine), animated cursor, smooth scrolling. Parsing and language servers wait until your keypress is on the screen. |
| 🎨 **Rice everything** | No hardcoded colors, ever. Themes are plain token files, and fonts, sizes, corners and animations are all in there, with live reload. |
| 🔧 **Real tooling** | Tree-sitter, a proper LSP client, a debugger, and a git UI that is part lazygit, part magit. |

<table>
<tr>
<td width="50%"><img src="docs/images/start.png" alt="The start page: recent files and big buttons"></td>
<td width="50%"><img src="docs/images/git.png" alt="The git buffer: files, branches and commits on the left, a diff on the right"></td>
</tr>
<tr>
<td align="center">The start page. Yes, the cat is the icon.</td>
<td align="center">Git. Stage files, hunks or single lines.</td>
</tr>
</table>

## 🤔 Why create yet another code editor?

Because I used every editor that Prowl is inspired by, for real, for a long time. Every single one had something great in it, and every single one had something that drove me up the wall.

| Editor | What's great | What got on my nerves |
|---|---|---|
| **Neovim** | The best way of editing text there is: modal, composable, regex everywhere, tree-sitter | It lives in a terminal, and a terminal can only do so much |
| **Neovide** | Makes Neovim feel wonderfully smooth | Under the hood it is still Neovim, with all of its limits |
| **Emacs** | A GUI that can do practically anything, even show images. Magit is great | Default keybindings are a pinky workout, and Elisp and I did not become friends |
| **Focus** | Proof that an editor can be small, fast and get out of your way | Written in Jai, which I cannot even compile |

So I thought: *screw it, I'll combine them all.*

Editing from Neovim. Smoothness from Neovide. The GUI and the "everything is a buffer" idea from Emacs. Minimalism and speed from Focus. Add a command palette, because I love command palettes, and make the whole thing rice-able down to the last pixel.

Is it better than any of them? Probably not for you. It is made to fit exactly one person's hands, and that person is me. If it fits yours too, great.

## 🧰 Features

<table>
<tr>
<td valign="top" width="50%">

**Editing**
- Motions, operators, text objects, registers, macros, `.` repeat
- Vim-flavored regex search and `:s`
- Multiple cursors
- Code folding
- Completion of file paths, in any file

**Language tooling**
- Tree-sitter highlighting, folding, text objects and indentation
- LSP: diagnostics, completion, go to definition, rename, hover, code actions, format on save
- Debugger (LLDB or GDB)
- Meson and CMake builds, or just "compile this file and run it"
- Rust, C, C++, Lua and Markdown out of the box; [anything else](#-what-the-config-looks-like) in a few lines of Lua

</td>
<td valign="top" width="50%">

**Buffers**
- Code and text (modal)
- Images, Markdown preview, terminal
- Git: lazygit-style panels with magit-style key hints
- Claude Code or Codex in a side pane

**Getting around**
- Command palette, file finder, grep, recent files, projects
- A file manager with previews
- Splits, with tabs in each one
- The mouse works too: hover docs, Ctrl+click, drag the dividers

**Customization**
- Themes as token files with live reload
- Configuration and plugins in Lua
- Two plugins built in: hours played, Steam-style, and a psychotherapist (you may need one)

</td>
</tr>
</table>

Every key, option and Lua function is in [`docs/README.LLM.md`](docs/README.LLM.md). It is written for robots, but humans may look. Or press `SPC k m` in Prowl to see the keys.

## 🛠 What the config looks like

> Prowl's API should be dead simple and self-explanatory — you're configuring a damn text editor, not programming the software for a nuclear reactor.

`~/.config/prowl/init.lua`, applied the moment you save it:

```lua
prowl.theme.set("light")
prowl.keymap.set("text.normal", "space w", "buffer.save")
prowl.cc.set("cpp", "clang++", "-Wall -O0 -g")   -- SPC c c compiles the file and runs it (edit the line first if you like)

-- A language Prowl has never heard of
prowl.language.set("python", {
  ext     = { "py", "pyi" },
  grammar = "tree-sitter/tree-sitter-python",
  commit  = "26855eabccb19c6abf499fbc5b8dc7cc9ab8bc64",
  server  = "pyright-langserver --stdio",
})

-- A command of your own
prowl.command.set("hello.say", function() prowl.message.show("hello from Lua") end)
prowl.keymap.set("text.normal", "space h", "hello.say")
```

Colors, fonts and sizes go in `~/.config/prowl/theme.lua`, on top of whichever theme you picked:

```lua
return { accent = "#f0a45d", font = { size = 15 }, ui = { radius = 10 } }
```

Plugins are Lua files in `~/.config/prowl/plugins/`. No package manager, no build step, no ceremony.

## 🧱 How it fits together

```mermaid
flowchart LR
    Keys[Keys / Palette / Command line] --> Reg[Command registry]
    Lua[Lua config and plugins] --> Reg
    Reg --> Buffers[Buffers: code, image, git, terminal, debugger]
    Buffers --> Render[GPU renderer, wgpu]
    Theme[Theme tokens] --> Render
    LSP[LSP client] --> Buffers
    TS[Tree-sitter] --> Buffers
```

The Rust core does everything heavy and time-critical. Lua only configures things and adds light plugins.

## 🗺 Roadmap

- [x] **M0**: skeleton, window, text rendering, UI toolkit spike
- [x] **M1**: basic editing, themes, buffers and splits
- [x] **M2**: modal editing and the command palette
- [x] **M3**: tree-sitter
- [x] **M4**: LSP
- [x] **M5**: search and file manager
- [x] **M6**: git, terminal, images, debugger and the rest
- [x] **M7**: start page, projects, plugins, polish
- [x] **M8**: languages from Lua
- [ ] **M9**: leftovers: snippets, semantic tokens, offline docs, and whatever annoys me by then

The full plan lives in [`PROWL-SPEC.md`](PROWL-SPEC.md).

## 🤖 98% vibecoded

> [!IMPORTANT]
> Roughly **98% of this project is vibecoded**. I write the spec and make the decisions, and an AI coding agent ([Claude Code](https://claude.com/product/claude-code)) writes nearly all of the code. I steer, test and review, but I am not hand-crafting every line.

What that means for you:

- Expect rough edges, odd architecture choices and the occasional "why is it like this".
- The spec and the decision log in [`docs/decisions/`](docs/decisions/) are the source of truth, and they are meant to be readable by humans and agents alike.
- If that is not your cup of tea, no hard feelings. See the license below.

## 📦 Building

You need Linux with Wayland and a recent stable Rust. Then, in a clone of this repository:

```sh
cargo run --release -p prowl    # try it (add `-- --new` when a Prowl is already open)
make install                    # or put it in ~/.local, with a menu entry
```

On the first start, press `Ctrl+P` and run **Update Tree-sitter Grammars**, or your code will be very monochrome. That needs `git`, a C compiler and the `tree-sitter` CLI.

Nice to have: `rg` (file finder and grep), `gio`, `fd`, `fzf` and `7z` (the file manager's trash, searches and archives), a Nerd Font (the icons), and a language server for whatever you write. Prowl does not install servers for you; it only complains once when one is missing.


## 🤝 Contributing

Thanks, but this is a personal project built to fit one person's workflow. Feel free to fork it and bend it however you like.

## 📜 License

[WTFPL](LICENSE): do what the f*** you want to. I only use this for myself, so I do not care what anyone does with the code.

The small print, because some of it is not mine:

- [`plugins/doctor.lua`](plugins/doctor.lua) is a port of Emacs's doctor and stays GPL-3.0-or-later. It is built into the binary, so if you hand out binaries, the GPL comes along.
- The tree-sitter queries in [`queries/`](queries/) come from the grammars (MIT) and from nvim-treesitter (Apache-2.0). Each file says which.
- The full texts of those licenses are in [`LICENSES/`](LICENSES/).

## 🙏 Inspired by

[Neovim](https://neovim.io) · [Neovide](https://neovide.dev) · [Emacs](https://www.gnu.org/software/emacs/) · [Focus](https://github.com/focus-editor/focus) · [lazygit](https://github.com/jesseduffield/lazygit) · [Magit](https://magit.vc) · [yazi](https://yazi-rs.github.io)
