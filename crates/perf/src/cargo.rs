//! Building the programs a run needs, one package at a time (no feature
//! unification across packages: a server built with `nettest` would carry the
//! client's Bevy features).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

/// One binary to build.
#[derive(Clone, Debug)]
pub struct Build {
    pub package: &'static str,
    pub bin: &'static str,
    /// Cargo profile: `release` (as shipped) or `profiling` (release plus
    /// debug info, for samply).
    pub profile: &'static str,
    pub features: Vec<String>,
}

impl Build {
    pub fn release(package: &'static str, bin: &'static str) -> Self {
        Self {
            package,
            bin,
            profile: "release",
            features: Vec::new(),
        }
    }

    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "build".into(),
            "--locked".into(),
            "-p".into(),
            self.package.into(),
            "--bin".into(),
            self.bin.into(),
            "--profile".into(),
            self.profile.into(),
        ];
        if !self.features.is_empty() {
            args.push("--features".into());
            args.push(self.features.join(","));
        }
        args
    }

    /// The command as it would be typed, for the manifest.
    pub fn command(&self) -> String {
        format!("cargo {}", self.args().join(" "))
    }
}

/// Build `build` in `root` and return the path of its executable. Cargo's
/// progress and errors go to this process's stderr.
pub fn build(root: &Path, build: &Build) -> Result<PathBuf, String> {
    let output = Command::new("cargo")
        .args(build.args())
        .arg("--message-format=json-render-diagnostics")
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    if !output.status.success() {
        return Err(format!("{} failed ({})", build.command(), output.status));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|msg| msg["reason"] == "compiler-artifact" && msg["target"]["name"] == build.bin)
        .find_map(|msg| msg["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| format!("{}: no executable reported", build.command()))
}
