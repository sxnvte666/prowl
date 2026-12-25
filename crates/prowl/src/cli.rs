//! The command line: `prowl [options] [files...]`.

use std::{ffi::OsString, path::PathBuf};

pub const HELP: &str = "\
Usage: prowl [options] [files...]

Without files Prowl opens its start page. With a Prowl already running, the files open in that one
and its window comes to the front.

Options:
  -w, --wait     return only when the files are closed again (for $EDITOR, git commit)
  --new          start another Prowl even when one is running
  --bench        measure how fast keys reach the screen, print it and exit (about 30 s;
                 keep the window visible). Files given are used as the text, never saved
  -h, --help     show this
  -V, --version  show the version
  --             what follows are files, also when they start with a dash";

#[derive(Debug, Default, PartialEq)]
pub struct Cli {
    pub files: Vec<PathBuf>,
    pub bench: bool,
    /// Return when the files are closed, not when the running Prowl has them.
    pub wait: bool,
    /// Start another one.
    pub new: bool,
    /// Printed instead of starting.
    pub print: Option<String>,
}

pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut options = true;
    for a in args {
        match a.to_str().filter(|s| options && s.len() > 1 && s.starts_with('-')) {
            None => cli.files.push(a.into()),
            Some("--") => options = false,
            Some("--bench") => cli.bench = true,
            Some("-w" | "--wait") => cli.wait = true,
            Some("--new") => cli.new = true,
            Some("-h" | "--help") => cli.print = Some(HELP.into()),
            Some("-V" | "--version") => cli.print = Some(format!("prowl {}", prowl_core::VERSION)),
            // Not in the help on purpose, see poke.rs.
            Some("--meow") => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as usize);
                cli.print = Some(prowl_core::poke::meow(now, std::io::IsTerminal::is_terminal(&std::io::stdout())));
            }
            Some(o) if let Some(said) = o.strip_prefix("--").and_then(prowl_core::poke::reply) => cli.print = Some(said.into()),
            Some(o) => return Err(format!("unknown option {o} (prowl --help lists them; a file named that goes after --)")),
        }
    }
    Ok(cli)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_files() {
        let cli = |a: &[&str]| parse(a.iter().map(OsString::from));
        assert_eq!(cli(&["a.rs", "--bench", "b.rs"]), Ok(Cli { files: vec!["a.rs".into(), "b.rs".into()], bench: true, ..Default::default() }));
        assert_eq!(cli(&["--", "--bench", "-x"]).unwrap().files, [PathBuf::from("--bench"), PathBuf::from("-x")]);
        assert!(matches!(cli(&["-w", "--new"]), Ok(Cli { wait: true, new: true, .. })));
        assert_eq!(cli(&["-"]).unwrap().files, [PathBuf::from("-")]);
        assert!(cli(&["-V"]).unwrap().print.unwrap().starts_with("prowl "));
        assert!(cli(&["--nope"]).unwrap_err().contains("--nope"));
    }
}
