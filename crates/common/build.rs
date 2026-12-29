//! Build-Skript für `ferrum-common`:
//! 1. Leitet Git-Höhe und kurzen Commit-Hash zur Compile-Zeit ab
//!    (`<major>.<minor>.<height>+<hash>`).
//! 2. Bettet den aktiven 32-Byte-Ed25519-Public-Key für die `FRLZ4K v2`-
//!    Kernel-Signaturprüfung als `EMBEDDED_KERNEL_SIGNING_PUBKEY` ein.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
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

fn git_path(rel: &str) -> Option<PathBuf> {
    let raw = git_output(&["rev-parse", "--git-path", rel])?;
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        Some(p)
    } else {
        env::current_dir().ok().map(|cwd| cwd.join(p))
    }
}

fn register_git_rerun_hints() {
    // Worktree-sicher (`git rev-parse --git-path` löst `.git`-Dateien in `.worktrees/*` exakt auf).
    let Some(head_path) = git_path("HEAD") else {
        return;
    };
    if !head_path.exists() {
        return;
    }
    println!("cargo:rerun-if-changed={}", head_path.display());

    if let Ok(head) = fs::read_to_string(&head_path) {
        if let Some(git_ref) = head.trim().strip_prefix("ref: ") {
            if let Some(ref_path) = git_path(git_ref) {
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
    }
    if let Some(packed_refs) = git_path("packed-refs") {
        if packed_refs.exists() {
            println!("cargo:rerun-if-changed={}", packed_refs.display());
        }
    }
}

fn parse_hex_32(text: &str) -> Result<[u8; 32], String> {
    let trimmed = text.trim();
    if trimmed.len() != 64 {
        return Err(format!(
            "Erwartet 64 Hex-Zeichen für Ed25519-Public-Key, gefunden: {}",
            trimmed.len()
        ));
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("Ungültiges Hex-Byte an Position {i}: {e}"))?;
    }
    Ok(out)
}

fn read_pubkey_file(path: &Path) -> [u8; 32] {
    let raw = fs::read(path)
        .unwrap_or_else(|e| panic!("Public-Key-Datei {} nicht lesbar: {e}", path.display()));
    if raw.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        return out;
    }
    let text = String::from_utf8(raw).unwrap_or_else(|e| {
        panic!(
            "Public-Key-Datei {} ist weder 32 B raw noch ASCII-Hex: {e}",
            path.display()
        )
    });
    parse_hex_32(&text)
        .unwrap_or_else(|e| panic!("Ungültiger Public Key in {}: {e}", path.display()))
}

fn resolve_kernel_signing_pubkey(repo_root: &Path) -> [u8; 32] {
    println!("cargo:rerun-if-env-changed=FERRUM_SIGNING_PUBKEY");
    println!("cargo:rerun-if-env-changed=FERRUM_SIGNING_KEY");

    if let Ok(pub_env) = env::var("FERRUM_SIGNING_PUBKEY") {
        let trimmed = pub_env.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let abs = if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            };
            println!("cargo:rerun-if-changed={}", abs.display());
            return read_pubkey_file(&abs);
        }
    }

    let script = repo_root.join("scripts/gen-dev-signing-key.py");
    println!("cargo:rerun-if-changed={}", script.display());

    if let Ok(key_env) = env::var("FERRUM_SIGNING_KEY") {
        let trimmed = key_env.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let abs = if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            };
            println!("cargo:rerun-if-changed={}", abs.display());
            let out = Command::new("python3")
                .arg(&script)
                .arg("--derive-pub")
                .arg(&abs)
                .output()
                .expect("python3 --derive-pub konnte nicht gestartet werden");
            assert!(
                out.status.success(),
                "Public-Key-Ableitung aus {} fehlgeschlagen: {}",
                abs.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            let hex = String::from_utf8(out.stdout).expect("derive-pub lieferte kein UTF-8");
            return parse_hex_32(&hex).expect("derive-pub lieferte keinen gültigen 32-Byte-Key");
        }
    }

    let repo_pub = repo_root.join("config/kernel-signing.pub");
    println!("cargo:rerun-if-changed={}", repo_pub.display());
    read_pubkey_file(&repo_pub)
}

fn resolve_user_elf_signing_pubkey(repo_root: &Path, kernel_pubkey: [u8; 32]) -> [u8; 32] {
    println!("cargo:rerun-if-env-changed=FERRUM_USER_ELF_PUBKEY");

    // In Release-Builds (FERRUM_SIGNING_PUBKEY / FERRUM_SIGNING_KEY gesetzt) gilt derselbe
    // Release-Key wie für den Kernel (`config/kernel-signing.pub`).
    if env::var("FERRUM_SIGNING_PUBKEY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || env::var("FERRUM_SIGNING_KEY")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    {
        return kernel_pubkey;
    }

    if let Ok(pub_env) = env::var("FERRUM_USER_ELF_PUBKEY") {
        let trimmed = pub_env.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let abs = if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            };
            println!("cargo:rerun-if-changed={}", abs.display());
            if abs.is_file() {
                return read_pubkey_file(&abs);
            }
        }
    }

    kernel_pubkey
}

fn write_embedded_pubkey(repo_root: &Path) {
    let pubkey = resolve_kernel_signing_pubkey(repo_root);
    let user_pubkey = resolve_user_elf_signing_pubkey(repo_root, pubkey);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR fehlt"));
    let dst = out_dir.join("kernel_signing_pubkey.rs");

    let mut content = String::from(
        "/// Eingebetteter 32-Byte-Ed25519-Public-Key für `FRLZ4K v2`-Kernel-Images.\n\
         pub const EMBEDDED_KERNEL_SIGNING_PUBKEY: [u8; 32] = [\n    ",
    );
    for (i, b) in pubkey.iter().enumerate() {
        if i > 0 && i % 8 == 0 {
            content.push_str("\n    ");
        }
        content.push_str(&format!("0x{b:02X}, "));
    }
    content.push_str(
        "\n];\n\n\
         /// Eingebetteter 32-Byte-Ed25519-Public-Key für signierte Ring-3-User-`ELF64` (`SIG1`).\n\
         pub const EMBEDDED_USER_ELF_SIGNING_PUBKEY: [u8; 32] = [\n    ",
    );
    for (i, b) in user_pubkey.iter().enumerate() {
        if i > 0 && i % 8 == 0 {
            content.push_str("\n    ");
        }
        content.push_str(&format!("0x{b:02X}, "));
    }
    content.push_str("\n];\n");
    fs::write(&dst, content).expect("kernel_signing_pubkey.rs konnte nicht geschrieben werden");
}

fn main() {
    register_git_rerun_hints();

    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR fehlt"));
    let repo_root = manifest_dir
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| manifest_dir.join("../.."));
    println!(
        "cargo:rerun-if-changed={}",
        repo_root.join("Cargo.toml").display()
    );
    write_embedded_pubkey(&repo_root);

    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".to_owned());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_owned());
    let height = git_output(&["rev-list", "--count", "HEAD"]).unwrap_or_else(|| "0".to_owned());
    let hash =
        git_output(&["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());

    println!("cargo:rustc-env=FERRUM_GIT_HEIGHT={height}");
    println!("cargo:rustc-env=FERRUM_GIT_HASH={hash}");
    println!("cargo:rustc-env=FERRUM_VERSION={major}.{minor}.{height}+{hash}");
}
