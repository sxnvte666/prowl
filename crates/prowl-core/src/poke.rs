//! Undocumented on purpose (owner): keep it out of the docs.

use std::time::{Duration, Instant};

/// How often the date is clicked before someone wakes up.
const AWAKE: usize = 7;
const FACE: Duration = Duration::from_millis(1200);

/// Who sleeps behind `help.about`.
#[derive(Default)]
pub struct Poke {
    pokes: usize,
    /// The face pulled last (1 to 3), and when.
    face: Option<(usize, Instant)>,
}

impl Poke {
    /// A click on the build date.
    pub fn poke(&mut self) {
        self.pokes = (self.pokes + 1).min(AWAKE);
    }

    /// A click on the one who woke up: the next face.
    pub fn pet(&mut self) {
        self.face = Some((self.face.map_or(0, |f| f.0) % 3 + 1, Instant::now()));
    }

    pub fn awake(&self) -> bool {
        self.pokes == AWAKE
    }

    /// 1 purring, 2 winking, 3 wondering; 0 just looking.
    pub fn face(&self) -> usize {
        self.face.filter(|f| f.1.elapsed() < FACE).map_or(0, |f| f.0)
    }

    /// What the date's row says instead of the date.
    pub fn says(&self) -> Option<&'static str> {
        match (self.face(), self.pokes) {
            (0, 0..3) => None,
            (0, n) => Some(["…", "something moved", "stop poking it", "it's awake", "it's awake"][n - 3]),
            (f, _) => Some(["purrr", "mlem", "mrrp?"][f - 1]),
        }
    }
}

/// The answer to another editor's name on the `:` line.
pub(crate) fn reply(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "emacs" => "a fine operating system. this is the editor.",
        "vim" | "vi" => "how to exit? try exiting it now ;)",
        "nvim" => "you are already home.",
        "nano" => "^X to leave. oh wait.",
        "code" => "starting 14 Electron processes… just kidding.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_pokes_wake_it_and_it_pulls_faces() {
        let mut p = Poke::default();
        p.poke();
        p.poke();
        assert_eq!((p.says(), p.awake()), (None, false));
        for _ in 0..9 {
            p.poke();
            assert!(p.says().is_some());
        }
        assert_eq!((p.says(), p.awake(), p.face()), (Some("it's awake"), true, 0));
        let faces: Vec<_> = (0..4).map(|_| { p.pet(); p.face() }).collect();
        assert_eq!((faces, p.says()), (vec![1, 2, 3, 1], Some("purrr")));
        p.face = Some((1, Instant::now() - FACE));
        assert_eq!(p.says(), Some("it's awake"), "a face does not stay");
    }
}
