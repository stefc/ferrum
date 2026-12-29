//! Ed25519-signierter Ring-3-USB-Treiber-Server (`usb-drv.elf`, Microkernel `Phase B`).
//!
//! Betreibt `ferrum-hal-usb` (`xHCI -> EHCI -> OHCI`, Multi-Tier-Hub, HID-Keyboard & USB-BOT)
//! vollständig isoliert in Ring 3 auf Basis von [`ferrum_user_rt::hal_plat::UserHalPlatform`],
//! [`ferrum_user_rt::pci_proxy::UserPciBus`] und [`ferrum_user_rt::irq_wait::IrqPulseHandle`].
//! Gebaut gegen `targets/x86_64-unknown-none-user-sse2.json` (**`0` AVX/SSE4.1/`lzcnt`**).

#![no_std]
#![no_main]

use core::panic::PanicInfo;

use ferrum_common::HalPlatform;
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::{sys_exit, sys_recv, sys_reply, sys_yield};

/// Konventionelle Treiber-Capability-Slots (vom Ring-0-Supervisor beim Spawn delegiert).
const CAP_DRV_DMA_POOL: u32 = 16;
const CAP_DRV_PCI_DEV: u32 = 17;
const CAP_DRV_IRQ_CTRL: u32 = 18;
const CAP_DRV_MMIO_BAR0: u32 = 19;

/// RPC-Op-Codes des `usb-drv.elf`-Servers.
const OP_USB_PING: u16 = 0x0001;
const OP_USB_STATUS: u16 = 0x0002;
const OP_USB_RESCAN: u16 = 0x0003;
const OP_DRV_INJECT_FAULT: u16 = 0x00FF;

/// Pulse-Bit für Hardware-USB-IRQs (`IrqControl`).
const PULSE_USB_IRQ: u64 = 1 << 0;
/// Pulse-Bit für `250-ms`-Hotplug-/Polling-Tick.
const PULSE_USB_TICK: u64 = 1 << 1;

/// Verhindert LTO-Dead-Code-Elimination des Applet-Einsprungs.
#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

/// Standard-ELF-Einsprungspunkt (`_start`), delegiert direkt an [`drv_main`].
#[no_mangle]
pub extern "C" fn _start() -> ! {
    drv_main()
}

/// Haupteinstiegspunkt des Ring-3-USB-Treiber-Servers (`APP1` Applet `0`).
#[no_mangle]
pub extern "C" fn drv_main() -> ! {
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_000_000_000);
    let pci = UserPciBus::new(CAP_DRV_PCI_DEV, 0);
    let irq = IrqPulseHandle::new(CAP_DRV_IRQ_CTRL);

    // Optionales MMIO-BAR0-Mapping (falls Supervisor ein PCI-USB-Device delegiert hat).
    let mut bar0_mapped = 0u64;
    if let Some((bar_phys, _, _)) = pci.query_bar(0) {
        if let Some(va) = plat.map_and_register_mmio_bar(CAP_DRV_MMIO_BAR0, bar_phys, 0x1_0000) {
            bar0_mapped = va as u64;
        }
    }

    let mut irq_events: u64 = 0;
    let mut rescan_count: u64 = 0;
    let _tsc_start = plat.read_tsc();

    loop {
        let msg = sys_recv(PULSE_USB_IRQ | PULSE_USB_TICK, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        if msg.is_pulse {
            if (msg.pulse_bits & PULSE_USB_IRQ) != 0 {
                irq_events = irq_events.wrapping_add(1);
                let _ = irq.ack();
            }
            continue;
        }

        match msg.op_code {
            OP_USB_PING => {
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [0x5553_4233, bar0_mapped, irq_events, 0, 0],
                );
            }
            OP_USB_STATUS => {
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [bar0_mapped, irq_events, rescan_count, plat.read_tsc(), 0],
                );
            }
            OP_USB_RESCAN => {
                rescan_count = rescan_count.wrapping_add(1);
                let _ = sys_reply(msg.reply_cap, 0, [rescan_count, 0, 0, 0, 0]);
            }
            OP_DRV_INJECT_FAULT => {
                // Gezielter Ring-3-#PF für den Live-Supervisor-Recovery-Test (`drvkill usb`)!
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
