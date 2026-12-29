//! Ed25519-signierter, komplett hardwarefreier Ring-3-Dateisystem-Server (`vfs-server.elf`).
//!
//! Besitzt `0` MMIO-/DMA-/IRQ-/PCI-Capabilities und bedient `/boot/efi` (`FAT32` RO) sowie
//! `/mnt/data` (`exFAT` RW) ausschließlich über IPC mit `storage-drv.elf`.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use ferrum_user_rt::syscall::{sys_call_words, sys_exit, sys_recv, sys_reply, sys_yield};
use ferrum_vfs_server::VfsMountState;

/// Endpoint-Handle zu `storage-drv.elf` (einzige externe Capability neben `ClockPage`).
const CAP_STORAGE_ENDPOINT: u32 = 16;

const OP_BLK_FLUSH: u16 = 0x0004;
const OP_VFS_PING: u16 = 0x0001;
const OP_VFS_SYNC_ALL: u16 = 0x0002;
const OP_DRV_INJECT_FAULT: u16 = 0x00FF;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[no_mangle]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[no_mangle]
pub extern "C" fn drv_main() -> ! {
    let efi_mount = VfsMountState::new(true);
    let data_mount = VfsMountState::new(false);
    let mut syncs: u64 = 0;

    loop {
        let msg = sys_recv(0, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        match msg.op_code {
            OP_VFS_PING => {
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        0x5646_5333,
                        u64::from(efi_mount.read_only),
                        u64::from(data_mount.read_only),
                        syncs,
                        0,
                    ],
                );
            }
            OP_VFS_SYNC_ALL => {
                let _ = sys_call_words(CAP_STORAGE_ENDPOINT, OP_BLK_FLUSH, [0; 5]);
                syncs = syncs.wrapping_add(1);
                let _ = sys_reply(msg.reply_cap, 0, [syncs, 0, 0, 0, 0]);
            }
            OP_DRV_INJECT_FAULT => {
                unsafe {
                    let _ = core::ptr::read_volatile(0usize as *const u64);
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(-1)
}
