//! `prowl --bench`: keys sent from inside, so it needs no compositor tool and no other window can
//! get them. They take the path of real ones from where winit hands them over.

use std::time::{Duration, Instant};

/// What it measures: keys sent, the pause between them, the keys in turn.
const RUNS: [(&str, usize, u64, &[&str]); 3] = [
    ("typing, a key every 50 ms", 200, 50, &["j"]),
    ("typing from idle, a key every 500 ms", 20, 500, &["j"]),
    ("paging, a key every 250 ms", 40, 250, &["pagedown", "pagedown", "pagedown", "pagedown", "pagedown", "pageup", "pageup", "pageup", "pageup", "pageup"]),
];
/// A key not on screen by then never gets there: a hidden window is not drawn.
const STUCK: Duration = Duration::from_secs(3);

pub struct Bench {
    run: usize,
    sent: usize,
    pub due: Instant,
}

pub enum Step {
    Wait,
    /// Keys that only change the mode, before a run: not measured.
    Setup(&'static str),
    Key(&'static str),
    /// A run is over: its name.
    Done(&'static str),
    Stuck,
    End,
}

impl Bench {
    /// Starts after the first frames, the grammar's first parse among them.
    pub fn new() -> Self {
        Self { run: 0, sent: 0, due: Instant::now() + Duration::from_secs(2) }
    }

    /// What to do at `now`; `waiting`: since when a key is on its way to the screen.
    pub fn step(&mut self, now: Instant, waiting: Option<Instant>) -> Step {
        if waiting.is_some_and(|k| now - k > STUCK) {
            return Step::Stuck;
        }
        if now < self.due {
            return Step::Wait;
        }
        let Some(&(name, n, gap, keys)) = RUNS.get(self.run) else { return Step::End };
        self.due = now + Duration::from_millis(gap);
        self.sent += 1;
        match self.sent - 1 {
            0 => Step::Setup(if self.run == 0 { "i" } else if keys.len() > 1 { "escape" } else { "" }),
            i if i <= n => Step::Key(keys[(i - 1) % keys.len()]),
            _ if waiting.is_some() => Step::Wait,
            _ => {
                (self.run, self.sent) = (self.run + 1, 0);
                Step::Done(name)
            }
        }
    }
}

/// The text it runs in when no file is given: the same in every version, so results compare.
pub fn sample() -> String {
    (0..200).map(|i| format!("/// Adds up what is left of part {i}.\npub fn part_{i}(items: &[Item], limit: usize) -> Result<usize, String> {{\n    let mut total = {i};\n    for item in items.iter().take(limit) {{\n        match item.kind {{\n            Kind::Plain => total += item.size * 2,\n            Kind::Named(ref name) if name.len() > 3 => total -= 1,\n            _ => return Err(format!(\"part {{}} of {i}: {{total}}\", item.size)),\n        }}\n    }}\n    Ok(total) // TODO: round\n}}\n\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_every_key_then_ends_and_notices_a_hidden_window() {
        let mut b = Bench::new();
        let (mut now, mut keys, mut done) = (b.due, 0, 0);
        loop {
            match b.step(now, None) {
                Step::Key(_) => keys += 1,
                Step::Done(_) => done += 1,
                Step::End => break,
                Step::Stuck => panic!("nothing is waiting"),
                Step::Wait | Step::Setup(_) => {}
            }
            now = b.due;
        }
        assert_eq!((keys, done), (260, 3));
        assert!(matches!(b.step(now + STUCK * 2, Some(now)), Step::Stuck));
    }
}
