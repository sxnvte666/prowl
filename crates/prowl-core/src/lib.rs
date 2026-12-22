//! Editor core: buffers, views, layout, commands, keymaps, theme. No GPU or windowing here.

/// `0.8.0 (2c7199c, built 2026-12-20 15:00)`
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("PROWL_COMMIT"), ", built ", env!("PROWL_BUILT"), ")");

pub mod ai;
pub mod anim;
pub mod api;
pub mod buffer;
pub mod build;
pub mod cloc;
pub mod cmdline;
pub mod color;
pub mod comment;
pub mod compile;
pub mod dashboard;
pub mod debug;
pub mod docs;
pub mod editor;
pub mod export;
pub mod find;
pub mod fm;
pub mod fold;
pub mod git;
pub mod keymap;
pub mod latency;
pub mod language;
pub mod layout;
pub mod lsp;
pub mod man;
pub mod markdown;
pub mod mc;
pub mod modal;
pub mod motion;
pub mod palette;
pub mod picture;
pub mod plugin;
pub mod poke;
pub mod project;
pub mod search;
pub mod snippet;
pub mod syntax;
pub mod terminal;
pub mod theme;
pub mod titles;
pub mod vcs;
pub mod vimregex;
pub mod wrap;
