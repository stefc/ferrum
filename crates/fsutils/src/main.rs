//! Ed25519-signiertes Multi-Entry-Ring-3-Binary `fsutils.elf` (`A1181`..`A1502`, SSE2-Basis-ISA).
//!
//! Exportiert per `__discover` alle 15 Dateisystem-Befehle direkt ohne `run`:
//! `pwd`, `cd`, `ls`, `cat`, `cp`, `mv`, `stat`, `mount`, `umount`, `df`,
//! `mkdir`, `touch`, `write`, `rm`, `rmdir`.
//!
//! Sämtliche Zugriffe laufen über die capability-getrennten `Phase-A`-Gateways
//! `VfsGateway` (`RO`/`RW` unter `WriteProtectPolicy`), `VfsChdir` (exklusiv `cd`)
//! und `VfsAdmin` (exklusiv `mount`/`umount`).
//!
//! Konvention: Jedes Applet liegt in einer eigenen Quelldatei unter `src/applets/<name>.rs`.

#![no_std]
#![no_main]

mod applets;
mod common;
mod discovery;

use core::panic::PanicInfo;

use applets::{
    applet_cat, applet_cd, applet_cp, applet_df, applet_ls, applet_mkdir, applet_mkfs_exfat,
    applet_mount, applet_mv, applet_pwd, applet_rm, applet_rmdir, applet_stat, applet_touch,
    applet_umount, applet_write,
};
use discovery::applet_discover;
use ferrum_user_rt::syscall::sys_exit;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(101)
}

#[used]
#[link_section = ".rodata.applets_keep"]
static APPLET_ENTRY_KEEP: [extern "C" fn() -> !; 17] = [
    applet_discover,
    applet_pwd,
    applet_cd,
    applet_ls,
    applet_cat,
    applet_stat,
    applet_df,
    applet_mount,
    applet_umount,
    applet_cp,
    applet_mv,
    applet_mkdir,
    applet_touch,
    applet_write,
    applet_rm,
    applet_rmdir,
    applet_mkfs_exfat,
];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    applet_discover()
}
