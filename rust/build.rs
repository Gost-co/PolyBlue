//! Captures the rustc version used to build the binary so the diagnostics
//! snapshot can report it (the `nodeVersion` wire field). Best-effort: any
//! failure just yields "unknown".

use std::process::Command;

fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let version = Command::new(&rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.split_whitespace().nth(1).map(|v| v.to_string()))
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=POLYBLUE_RUSTC_VERSION={}", version);
    println!("cargo:rerun-if-changed=build.rs");
}
