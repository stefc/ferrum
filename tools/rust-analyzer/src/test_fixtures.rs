//! Synthetischer Ferrum-Test-Workspace für Unit-Tests und `--self-test`.

use std::fs;
use std::path::{Path, PathBuf};

/// Entfernt ein temporäres Testverzeichnis automatisch beim Verlassen des Scopes.
pub struct TempDirGuard(PathBuf);

impl TempDirGuard {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Erzeugt einen kompakten, synthetischen Workspace mit `#[cfg]`, `#[repr(C)]`, `unsafe fn`,
/// `global_asm!`, `alloc_zeroed`, `static mut` und Kommentar-/String-Ködern.
pub fn write_selftest_workspace(root: &Path) -> Result<(), String> {
    let kernel_src = root.join("crates/kernel/src");
    let hal_src = root.join("crates/hal-demo/src");
    fs::create_dir_all(&kernel_src).map_err(|e| format!("mkdir kernel failed: {e}"))?;
    fs::create_dir_all(&hal_src).map_err(|e| format!("mkdir hal failed: {e}"))?;

    fs::write(
        root.join("Cargo.toml"),
        r#"[workspace]
members = ["crates/kernel", "crates/hal-demo"]
"#,
    )
    .map_err(|e| format!("write root Cargo.toml failed: {e}"))?;

    fs::write(
        root.join("crates/kernel/Cargo.toml"),
        r#"[package]
name = "ferrum-kernel"
version = "0.1.0"
edition = "2021"

[dependencies]
ferrum-hal-demo = { path = "../hal-demo" }
"#,
    )
    .map_err(|e| format!("write kernel Cargo.toml failed: {e}"))?;

    fs::write(
        root.join("crates/hal-demo/Cargo.toml"),
        r#"[package]
name = "ferrum-hal-demo"
version = "0.1.0"
edition = "2021"
"#,
    )
    .map_err(|e| format!("write hal Cargo.toml failed: {e}"))?;

    fs::write(
        kernel_src.join("lib.rs"),
        r#"//! Synthetischer Kernel-Fixture-Quelltext für `--self-test` (mit Umlauten: äöüß).

/// ABI-Struktur für den Boot-Übergang.
#[repr(C)]
#[cfg(target_os = "none")]
pub struct DemoBootInfo {
    pub magic: u64,
    pub flags: u32,
}

pub enum ManyVariants {
    V01, V02, V03, V04, V05, V06, V07, V08, V09, V10,
    V11, V12, V13, V14, V15, V16, V17, V18, V19, V20,
    V21, V22,
}

static mut GLOBAL_STATE: u32 = 0;

/// Nur ein Kommentar mit route_irq — darf bei rust_find_usages nicht erscheinen.
pub unsafe fn route_irq(vec: u8) -> u8 {
    let _msg = "String-Literal mit route_irq darf nicht erscheinen";
    core::arch::global_asm!("nop");
    let _ = alloc_zeroed();
    vec
}

fn private_helper() -> u8 {
    0
}

pub fn caller() -> u8 {
    unsafe { route_irq(0x40) }
}
"#,
    )
    .map_err(|e| format!("write kernel lib.rs failed: {e}"))?;

    fs::write(
        hal_src.join("lib.rs"),
        r#"pub fn hal_ping() -> u32 {
    42
}
"#,
    )
    .map_err(|e| format!("write hal lib.rs failed: {e}"))?;

    Ok(())
}
