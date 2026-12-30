//! Ed25519-signierter hardwarefreier Ring-3-Dateisystem-Server `vfs-server.elf` (Microkernel `Phase B`).
//!
//! Besitzt **`0` Hardware-Capabilities** (kein `DmaPool`, kein `DeviceMmio`, kein `PciDevice`,
//! kein `IrqControl`) und spricht ausschließlich per Ring-3-IPC (`CAP_DRV_PEER_EP` +
//! `CAP_DRV_PEER_SHMEM`) mit `storage-drv.elf`.
//!
//! Betreibt die echten `ferrum-hal-fs`-Dateisysteme:
//! - `FAT32`: strikt Read-Only (`/boot/efi`), `64-KiB`-Extent-Bursts.
//! - `exFAT`: Read/Write (`/mnt/data` / `/mnt/*`), inkl. `FLUSH`-Kette bei `umount`/`sync_all`.

#![no_std]
#![no_main]

extern crate alloc;

mod mount;
mod path;
mod rpc;
mod state;
mod storage_io;

use core::panic::PanicInfo;

use ferrum_user_rt::syscall::sys_exit;
use rpc::drv_main;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[unsafe(no_mangle)]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(1)
}
