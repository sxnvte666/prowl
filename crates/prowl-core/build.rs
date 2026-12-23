//! The branch, commit and build date `help.about` shows.
use std::process::Command;

fn main() {
    let run = |cmd: &str, args: &[&str]| Command::new(cmd).args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let mut commit = run("git", &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into());
    if run("git", &["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty()) {
        commit.push_str("-dirty");
    }
    let branch = run("git", &["branch", "--show-current"]).map_or("unknown".into(), |b| if b.is_empty() { "none (detached)".into() } else { b });
    println!("cargo:rustc-env=PROWL_BRANCH={branch}");
    println!("cargo:rustc-env=PROWL_COMMIT={commit}");
    println!("cargo:rustc-env=PROWL_BUILT={}", run("date", &["+%Y-%m-%d %H:%M"]).unwrap_or_else(|| "unknown".into()));
    // shortcut: reruns only on a commit or checkout (else prowl-core rebuilds every time), so the date and `-dirty` are the first build's after it; rerun always if that misleads.
    println!("cargo:rerun-if-changed=../../.git/logs/HEAD");
}
