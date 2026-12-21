//! Build-Skript für `ferrum-common`: leitet Git-Höhe und kurzen Commit-Hash
//! zur Compile-Zeit ab, damit Bootloader, Kernel und Logs eine gemeinsame
//! Versionszeichenkette (`<major>.<minor>.<height>+<hash>`) nutzen.

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn git_output(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn register_git_rerun_hints() {
    let git_dir = Path::new("../../.git");
    let head_path = git_dir.join("HEAD");
    if !head_path.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head_path.display());

    if let Ok(head) = fs::read_to_string(&head_path) {
        if let Some(git_ref) = head.trim().strip_prefix("ref: ") {
            let ref_path = git_dir.join(git_ref);
            if ref_path.exists() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            } else {
                let packed_refs = git_dir.join("packed-refs");
                if packed_refs.exists() {
                    println!("cargo:rerun-if-changed={}", packed_refs.display());
                }
            }
        }
    }
}

fn main() {
    register_git_rerun_hints();

    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".to_owned());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_owned());
    let height = git_output(&["rev-list", "--count", "HEAD"]).unwrap_or_else(|| "0".to_owned());
    let hash =
        git_output(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=FERRUM_GIT_HEIGHT={height}");
    println!("cargo:rustc-env=FERRUM_GIT_HASH={hash}");
    println!("cargo:rustc-env=FERRUM_VERSION={major}.{minor}.{height}+{hash}");
}
