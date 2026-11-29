//! Bakes the git commit into `CITRONAD_GIT_SHA`: `GIT_SHA` from the environment
//! (container builds, which have no `.git`), else `git rev-parse`, else
//! `unknown`.
#![allow(clippy::print_stdout)] // cargo reads build directives from stdout

use std::path::Path;
use std::process::Command;

/// Characters of the sha kept (what `git log --oneline` shows, a bit longer).
const SHA_LEN: usize = 12;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn main() {
    println!("cargo:rerun-if-env-changed=GIT_SHA");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_owned());
    let dir = Path::new(&dir);
    // A commit or checkout rewrites this worktree's HEAD reflog.
    for path in ["HEAD", "logs/HEAD"] {
        if let Some(found) = git(dir, &["rev-parse", "--git-path", path]) {
            println!("cargo:rerun-if-changed={}", dir.join(found).display());
        }
    }
    let sha = std::env::var("GIT_SHA")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| git(dir, &["rev-parse", "HEAD"]))
        .map_or_else(
            || "unknown".to_owned(),
            |s| s.chars().take(SHA_LEN).collect(),
        );
    println!("cargo:rustc-env=CITRONAD_GIT_SHA={sha}");
}
