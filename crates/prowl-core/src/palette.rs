//! The palette buffer type (spec 3.1, 3.2): an input line over a fuzzy-filtered list, with
//! ordinary keys and no modes. Commands, themes, file open and the `:` command line all use it.

use std::path::PathBuf;

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Commands,
    Themes,
    /// Lists the directory typed so far and filters it by the rest of the input.
    Open,
    /// The `:` command line: no list.
    Ex,
    /// The `/` and `?` search prompts: no list.
    Search,
    SearchBack,
    /// The new name for `lsp.rename`: no list.
    Rename,
    CodeActions,
    /// The completion menu's filter (not shown as a palette).
    Completion,
}

pub struct Palette {
    pub kind: Kind,
    pub input: String,
    items: Vec<String>,
    /// Item index and matched char positions, best match first.
    pub matches: Vec<(usize, Vec<u32>)>,
    pub selected: usize,
    matcher: Matcher,
    /// Kind::Open: the directory part of the input that `items` lists.
    listed: Option<String>,
}

/// `~/x` to `$HOME/x`; anything else as typed (relative to the working directory).
pub fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/").or((path == "~").then_some("")), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

impl Palette {
    pub fn new(kind: Kind, items: Vec<String>, input: String) -> Self {
        let config = if kind == Kind::Open { Config::DEFAULT.match_paths() } else { Config::DEFAULT };
        let mut p = Self { kind, input, items, matches: Vec::new(), selected: 0, matcher: Matcher::new(config), listed: None };
        p.refresh();
        p
    }

    pub fn prompt(&self) -> &'static str {
        match self.kind {
            Kind::Commands => "command",
            Kind::Themes => "theme",
            Kind::Open => "open",
            Kind::Ex => ":",
            Kind::Search => "/",
            Kind::SearchBack => "?",
            Kind::Rename => "rename to",
            Kind::CodeActions => "code action",
            Kind::Completion => "",
        }
    }

    pub fn item(&self, i: usize) -> &str {
        &self.items[i]
    }

    pub fn selected_item(&self) -> Option<&str> {
        self.matches.get(self.selected).map(|(i, _)| self.items[*i].as_str())
    }

    /// Kind::Open: the input up to and including its last '/'.
    pub fn dir_part(&self) -> &str {
        &self.input[..self.input.rfind('/').map_or(0, |i| i + 1)]
    }

    pub fn step(&mut self, forward: bool) {
        let n = self.matches.len().max(1);
        self.selected = if forward { (self.selected + 1) % n } else { (self.selected + n - 1) % n };
    }

    /// Re-filters after the input changed.
    pub fn refresh(&mut self) {
        let mut needle = self.input.as_str();
        if self.kind == Kind::Open {
            let dir = self.dir_part().to_string();
            needle = &self.input[dir.len()..];
            if self.listed.as_deref() != Some(&dir) {
                let path = if dir.is_empty() { PathBuf::from(".") } else { expand(&dir) };
                self.items = std::fs::read_dir(path)
                    .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned() + if e.path().is_dir() { "/" } else { "" }).collect())
                    .unwrap_or_default();
                self.items.sort();
                self.listed = Some(dir);
            }
        }
        self.matches.clear();
        self.selected = 0;
        if needle.is_empty() {
            self.matches.extend((0..self.items.len()).map(|i| (i, Vec::new())));
            return;
        }
        let pattern = Pattern::parse(needle, CaseMatching::Smart, Normalization::Smart);
        let mut buf = Vec::new();
        let mut scored = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            let mut idx = Vec::new();
            if let Some(score) = pattern.indices(Utf32Str::new(item, &mut buf), &mut self.matcher, &mut idx) {
                idx.sort_unstable();
                idx.dedup();
                scored.push((score, i, idx));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        self.matches.extend(scored.into_iter().map(|(_, i, idx)| (i, idx)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_filters_and_ranks() {
        let items = ["buffer.save", "window.split_right", "editor.quit", "buffer.close"].map(String::from).to_vec();
        let mut p = Palette::new(Kind::Commands, items, String::new());
        assert_eq!(p.matches.len(), 4);
        p.input = "bsav".into();
        p.refresh();
        assert_eq!(p.selected_item(), Some("buffer.save"));
        assert_eq!(p.matches[0].1, vec![0, 7, 8, 9]);
        p.input = "zzz".into();
        p.refresh();
        assert_eq!(p.selected_item(), None);
    }

    #[test]
    fn open_lists_the_typed_directory() {
        let dir = std::env::temp_dir().join(format!("prowl-pal-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("main.rs"), "").unwrap();
        let mut p = Palette::new(Kind::Open, Vec::new(), format!("{}/", dir.display()));
        assert_eq!((0..p.matches.len()).map(|i| p.item(p.matches[i].0)).collect::<Vec<_>>(), ["main.rs", "sub/"]);
        p.input.push_str("su");
        p.refresh();
        assert_eq!(p.selected_item(), Some("sub/"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
