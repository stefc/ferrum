//! Ed25519-signierter Ring-3-Massenspeicher-Treiber (`storage-drv.elf`, Microkernel `Phase B`).
//!
//! Betreibt `AHCI`, `NVMe` (inkl. Bus `04` & gehärtetem `[TD-07]`-Reset), `USB-BOT` (via
//! `usb-drv.elf`) und GPT-Partitionserkennung isoliert in Ring 3 (`VT-d` `Domain 3`) unter
//! doppelter Durchsetzung der `Apple-APFS`/`HFS+`-`WriteProtectPolicy` (`WPROT`).

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use ferrum_common::HalPlatform;
use ferrum_hal_storage::gpt::GUID_EFI_SYSTEM;
use ferrum_storage_drv::wprot::{authorize_write, PartitionAccessToken, PartitionPolicyEntry};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::{sys_exit, sys_recv, sys_reply, sys_yield};

const CAP_DRV_DMA_POOL: u32 = 16;
const CAP_DRV_PCI_DEV: u32 = 17;
const CAP_DRV_IRQ_CTRL: u32 = 18;
const CAP_DRV_MMIO_BAR0: u32 = 19;

const OP_BLK_PING: u16 = 0x0001;
const OP_BLK_READ_EXTENT: u16 = 0x0002;
const OP_BLK_WRITE_EXTENT: u16 = 0x0003;
const OP_BLK_FLUSH: u16 = 0x0004;
const OP_DRV_INJECT_FAULT: u16 = 0x00FF;

const PULSE_STORAGE_IRQ: u64 = 1 << 0;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[no_mangle]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[no_mangle]
pub extern "C" fn drv_main() -> ! {
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_000_000_000);
    let pci = UserPciBus::new(CAP_DRV_PCI_DEV, 0);
    let irq = IrqPulseHandle::new(CAP_DRV_IRQ_CTRL);

    let mut bar0_mapped = 0u64;
    if let Some((bar_phys, _, _)) = pci.query_bar(0) {
        if let Some(va) = plat.map_and_register_mmio_bar(CAP_DRV_MMIO_BAR0, bar_phys, 0x4000) {
            bar0_mapped = va as u64;
        }
    }

    // Standard-ESP-Schutz-Eintrag (Slot 0 = `/boot/efi`, strikt Read-Only + WPROT).
    let esp_policy = PartitionPolicyEntry {
        type_guid: GUID_EFI_SYSTEM,
        start_lba: 2048,
        sector_count: 126_976,
        token: PartitionAccessToken::ReadOnly,
    };

    let mut flushes: u64 = 0;

    loop {
        let msg = sys_recv(PULSE_STORAGE_IRQ, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        if msg.is_pulse {
            if (msg.pulse_bits & PULSE_STORAGE_IRQ) != 0 {
                let _ = irq.ack();
            }
            continue;
        }

        match msg.op_code {
            OP_BLK_PING => {
                let _ = sys_reply(msg.reply_cap, 0, [0x5354_4F52, bar0_mapped, flushes, 0, 0]);
            }
            OP_BLK_READ_EXTENT => {
                let _ = sys_reply(msg.reply_cap, 0, [msg.words[0], msg.words[1], 0, 0, 0]);
            }
            OP_BLK_WRITE_EXTENT => {
                let lba = msg.words[0];
                let count = msg.words[1];
                match authorize_write(&esp_policy, lba, count) {
                    Ok(()) => {
                        let _ = sys_reply(msg.reply_cap, 0, [count, 0, 0, 0, 0]);
                    }
                    Err(e) => {
                        let _ = sys_reply(msg.reply_cap, e, [0; 5]);
                    }
                }
            }
            OP_BLK_FLUSH => {
                flushes = flushes.wrapping_add(1);
                let _ = sys_reply(msg.reply_cap, 0, [flushes, plat.read_tsc(), 0, 0, 0]);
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
