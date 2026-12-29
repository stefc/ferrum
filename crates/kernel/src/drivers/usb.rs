//! Schlanker, `0`-HAL-Ring-0-Client-Proxy für den Ring-3-USB-Treiber-Server `usb-drv.elf`.
//!
//! Sämtliche USB-Host-Controller (`xHCI -> EHCI -> OHCI`), Multi-Tier-Hubs, HID-Keyboards und
//! USB-BOT-Bulk-Transfers laufen isoliert in `usb-drv.elf` (`VT-d` `Domain 2`).
//! Diese Datei besitzt **`0` Imports aus `ferrum_hal::usb`**!

use alloc::string::String;
use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    UsbBotDevWire, UsbCtrlSpecWire, UsbDiagSnapshot, UsbHidTransitionWire, MAX_USB_BOT_DEVICES,
    MAX_USB_DRV_CONTROLLERS, MAX_USB_HID_BATCH, OP_USB_ACK_IRQ, OP_USB_BOOT_SUMMARY,
    OP_USB_BOT_LIST, OP_USB_BOT_SCSI_CMD, OP_USB_CHECK_HOTPLUG, OP_USB_DIAG_SNAPSHOT,
    OP_USB_FORMAT_INFO, OP_USB_INIT_CONTROLLERS, OP_USB_POLL_HID, OP_USB_RESCAN,
};
use ferrum_common::uabi::DRV_XFER_SHMEM_BYTES;
use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::HybridPciBus;
use ferrum_hal::bus::pci_scan::PciDeviceInfo;

use crate::arch::acpi::AcpiInfo;
use crate::arch::pci_irq::{self, PciIrqMode};
use crate::ipc::driver_rpc::{call_service_rpc, call_service_words};
use crate::ipc::pci_cap::encode_bdf;
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{HandleEntry, RIGHT_READ, RIGHT_WRITE};
use crate::proc::supervisor::{
    register_post_respawn_hook, spawn_and_start_service, ServiceId, SUPERVISOR,
};

const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PROGIF_OHCI: u8 = 0x10;
const PROGIF_EHCI: u8 = 0x20;
const PROGIF_XHCI: u8 = 0x30;

/// Gespeicherte USB-Controller-Spezifikationen für automatisches Re-Init nach `drvkill usb`!
static SAVED_USB_SPECS: IrqSpinLock<Vec<UsbCtrlSpecWire>> = IrqSpinLock::new(Vec::new());

/// Schlanker Ring-0-Proxy-Zustand des USB-Subsystems (`0` HAL-Typen!).
pub struct UsbSubsystem {
    pub controller_count: usize,
    pub device_count: usize,
    pub keyboard_count: usize,
    pub diag: UsbDiagSnapshot,
    pub boot_summary: String,
    pub irq_vectors: Vec<(u8, bool)>,
}

impl UsbSubsystem {
    pub const fn empty() -> Self {
        Self {
            controller_count: 0,
            device_count: 0,
            keyboard_count: 0,
            diag: UsbDiagSnapshot {
                controller_count: 0,
                device_count: 0,
                keyboard_count: 0,
                bind_fail_count: 0,
                last_bind_err_code: 0,
                kbd_report_count: 0,
                ctrl_kinds: [0; 4],
                ctrl_devs: [0; 4],
                ctrl_ports: [0; 4],
            },
            boot_summary: String::new(),
            irq_vectors: Vec::new(),
        }
    }

    pub fn total_devices(&self) -> usize {
        self.device_count
    }

    pub fn keyboard_count(&self) -> usize {
        self.keyboard_count
    }

    pub fn diag_snapshot(&self) -> UsbDiagSnapshot {
        self.diag
    }

    /// Fragt die vollständige `usb` / `usb --ports` Ausgabe live bei `usb-drv.elf` ab.
    pub fn format_cli_info(&self, ports_only: bool) -> String {
        let mut buf = alloc::vec![0u8; 8192];
        match call_service_rpc(
            ServiceId::Usb,
            OP_USB_FORMAT_INFO,
            [u64::from(ports_only), 0, 0, 0, 0],
            &[],
            Some(&mut buf),
        ) {
            Ok(rep) if rep.status == 0 => {
                let len = (rep.words[0] as usize).min(buf.len());
                String::from(core::str::from_utf8(&buf[..len]).unwrap_or("[USB] invalid utf8\n"))
            }
            _ => String::from("[USB] usb-drv.elf nicht erreichbar\n"),
        }
    }

    /// Listet alle im Ring-3-`usb-drv.elf` geöffneten USB-Mass-Storage-BOT-Geräte auf.
    pub fn list_bot_devices(&self) -> Vec<UsbBotDevWire> {
        let mut buf = alloc::vec![0u8; MAX_USB_BOT_DEVICES * UsbBotDevWire::SIZE];
        let mut out = Vec::new();
        if let Ok(rep) = call_service_rpc(
            ServiceId::Usb,
            OP_USB_BOT_LIST,
            [0, 0, 0, 0, 0],
            &[],
            Some(&mut buf),
        ) {
            if rep.status == 0 {
                let cnt = (rep.words[0] as usize).min(MAX_USB_BOT_DEVICES);
                for i in 0..cnt {
                    let off = i * UsbBotDevWire::SIZE;
                    if let Some(d) = UsbBotDevWire::from_le_bytes(&buf[off..]) {
                        out.push(d);
                    }
                }
            }
        }
        out
    }

    /// Führt ein SCSI-BOT-Kommando (bis `64 KiB`) über `usb-drv.elf` in Ring 3 aus.
    pub fn execute_bot_scsi_cmd(
        &mut self,
        bot_idx: u16,
        cdb: &[u8],
        data: &mut [u8],
        dir_in: bool,
    ) -> Result<(), (u8, u32)> {
        if data.len() > DRV_XFER_SHMEM_BYTES || cdb.len() > 16 {
            return Err((0xFF, 0));
        }
        let mut cdb_pad = [0u8; 16];
        cdb_pad[..cdb.len()].copy_from_slice(cdb);
        let cdb_lo = u64::from_le_bytes([
            cdb_pad[0], cdb_pad[1], cdb_pad[2], cdb_pad[3], cdb_pad[4], cdb_pad[5], cdb_pad[6],
            cdb_pad[7],
        ]);
        let cdb_hi = u64::from_le_bytes([
            cdb_pad[8],
            cdb_pad[9],
            cdb_pad[10],
            cdb_pad[11],
            cdb_pad[12],
            cdb_pad[13],
            cdb_pad[14],
            cdb_pad[15],
        ]);
        let w0 = (bot_idx as u64) | ((u64::from(dir_in)) << 16);
        let words = [w0, data.len() as u64, cdb_lo, cdb_hi, cdb.len() as u64];

        let res = if dir_in {
            call_service_rpc(ServiceId::Usb, OP_USB_BOT_SCSI_CMD, words, &[], Some(data))
        } else {
            call_service_rpc(ServiceId::Usb, OP_USB_BOT_SCSI_CMD, words, data, None)
        };
        match res {
            Ok(rep) if rep.status == 0 => Ok(()),
            Ok(rep) => Err((rep.words[0] as u8, rep.words[1] as u32)),
            Err(_) => Err((0xFE, 0)),
        }
    }
}

/// Filtert alle PCI-USB-Host-Controller (`Class 0x0C / Subclass 0x03`) und sortiert
/// sie strikt in der hardwarekritischen Reihenfolge `xHCI -> EHCI -> OHCI`.
pub(crate) fn sort_usb_controllers(devices: &[PciDeviceInfo]) -> Vec<&PciDeviceInfo> {
    let mut usb_devs: Vec<&PciDeviceInfo> = devices
        .iter()
        .filter(|d| d.class == PCI_CLASS_SERIAL_BUS && d.subclass == PCI_SUBCLASS_USB)
        .collect();
    usb_devs.sort_unstable_by_key(|d| match d.prog_if {
        PROGIF_XHCI => 0u8,
        PROGIF_EHCI => 1u8,
        PROGIF_OHCI => 2u8,
        _ => 3u8,
    });
    usb_devs
}

/// Sendet die gespeicherten Controller-Spezifikationen per `OP_USB_INIT_CONTROLLERS` an `usb-drv.elf`.
fn send_init_controllers_rpc(specs: &[UsbCtrlSpecWire]) -> Option<(usize, usize, usize)> {
    let count = specs.len().min(MAX_USB_DRV_CONTROLLERS);
    let mut payload = Vec::with_capacity(count * UsbCtrlSpecWire::SIZE);
    for sp in specs.iter().take(count) {
        payload.extend_from_slice(&sp.to_le_bytes());
    }
    let rep = call_service_rpc(
        ServiceId::Usb,
        OP_USB_INIT_CONTROLLERS,
        [count as u64, 0, 0, 0, 0],
        &payload,
        None,
    )
    .ok()?;
    if rep.status != 0 {
        return None;
    }
    Some((
        rep.words[0] as usize,
        rep.words[1] as usize,
        rep.words[2] as usize,
    ))
}

/// Automatischer Post-Respawn-Hook für `drvkill usb`: re-initialisiert alle delegierten
/// USB-Controller sofort im frisch gestarteten `usb-drv.elf`!
pub fn on_service_respawned(svc: ServiceId) {
    if svc == ServiceId::Usb {
        let specs = SAVED_USB_SPECS.lock().clone();
        if !specs.is_empty() {
            let _ = send_init_controllers_rpc(&specs);
        }
    }
}

/// Delegiert alle unterstützten PCI-USB-Controller (`xHCI -> EHCI -> OHCI`) an `usb-drv.elf`,
/// startet den Ring-3-Server und lässt die komplette USB-Enumeration & HID-/BOT-Bindung in Ring 3 laufen.
#[inline(never)]
pub fn init_all<P: HalPlatform, F: FnMut()>(
    devices: &[PciDeviceInfo],
    acpi: &AcpiInfo,
    pci_bus: &IrqSpinLock<HybridPciBus>,
    _plat: &mut P,
    mut pump_audio: F,
) -> UsbSubsystem {
    register_post_respawn_hook(on_service_respawned);

    let mut sub = UsbSubsystem::empty();
    let usb_devs = sort_usb_controllers(devices);

    let mut specs = Vec::new();
    {
        let mut supv = SUPERVISOR.lock();
        supv.clear_hw_caps(ServiceId::Usb);

        for dev in usb_devs {
            if specs.len() >= MAX_USB_DRV_CONTROLLERS {
                break;
            }
            let supported = match dev.prog_if {
                PROGIF_XHCI => cfg!(any(
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                )),
                PROGIF_EHCI => cfg!(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425"
                )),
                PROGIF_OHCI => cfg!(feature = "target-a1181"),
                _ => false,
            };
            if !supported {
                continue;
            }
            let bar0 = dev.bars[0].base_u64();
            if bar0 == 0 {
                continue;
            }
            let bar0_len = dev.bars[0].size_u64().clamp(0x4000, 0x10_0000);
            let bar0_pages = (bar0_len as usize).div_ceil(4096) as u32;
            let bdf = encode_bdf(dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            let class_code =
                ((dev.class as u32) << 16) | ((dev.subclass as u32) << 8) | (dev.prog_if as u32);

            let irq = {
                let mut pci = pci_bus.lock();
                unsafe {
                    pci_irq::route_device_irq(&mut *pci, dev, acpi, crate::arch::apic::lapic_id())
                }
            };
            let (irq_mode_tag, irq_vector, irq_gsi, is_level) = match irq.mode {
                PciIrqMode::Msi { vector } => (2u8, vector, 0u8, false),
                PciIrqMode::MsiX { vector } => (3u8, vector, 0u8, false),
                PciIrqMode::IoApicGsi { gsi, vector, .. } => (4u8, vector, gsi as u8, true),
                PciIrqMode::PolledFallback => (1u8, 0u8, 0u8, false),
                PciIrqMode::None => (0u8, 0u8, 0u8, false),
            };

            let Some(pci_slot) = supv.push_hw_cap(
                ServiceId::Usb,
                HandleEntry::PciDevice {
                    bdf,
                    class_code,
                    allowed_bars_mask: 0x01,
                    rights: RIGHT_READ | RIGHT_WRITE,
                },
            ) else {
                break;
            };
            let Some(mmio_slot) = supv.push_hw_cap(
                ServiceId::Usb,
                HandleEntry::DeviceMmio {
                    bdf,
                    bar_idx: 0,
                    cache_wc: false,
                    base_phys: bar0 & !0xFFF,
                    page_count: bar0_pages,
                    rights: RIGHT_READ | RIGHT_WRITE,
                },
            ) else {
                break;
            };
            let irq_slot = if irq_vector != 0 {
                sub.irq_vectors.push((irq_vector, is_level));
                supv.push_hw_cap(
                    ServiceId::Usb,
                    HandleEntry::IrqControl {
                        vector: irq_vector,
                        bdf,
                        level_triggered: is_level,
                        rights: RIGHT_READ | RIGHT_WRITE,
                    },
                )
                .unwrap_or(u8::MAX as u32)
            } else {
                u8::MAX as u32
            };

            specs.push(UsbCtrlSpecWire {
                bdf,
                vendor_id: dev.vendor_id,
                device_id: dev.device_id,
                prog_if: dev.prog_if,
                irq_mode_tag,
                irq_vector,
                irq_gsi,
                pci_cap_slot: pci_slot as u8,
                mmio_cap_slot: mmio_slot as u8,
                irq_cap_slot: irq_slot as u8,
                _pad: [0; 3],
                bar0_phys: bar0,
                bar0_len,
            });
        }
    }

    *SAVED_USB_SPECS.lock() = specs.clone();
    pump_audio();

    if spawn_and_start_service(ServiceId::Usb).is_none() {
        return sub;
    }
    pump_audio();

    if let Some((hc_cnt, dev_cnt, kbd_cnt)) = send_init_controllers_rpc(&specs) {
        sub.controller_count = hc_cnt;
        sub.device_count = dev_cnt;
        sub.keyboard_count = kbd_cnt;
    }
    pump_audio();

    // Boot-Summary und Diagnostik-Snapshot einmalig vom Ring-3-Treiber abholen.
    let mut sum_buf = alloc::vec![0u8; 4096];
    if let Ok(rep) = call_service_rpc(
        ServiceId::Usb,
        OP_USB_BOOT_SUMMARY,
        [0; 5],
        &[],
        Some(&mut sum_buf),
    ) {
        if rep.status == 0 {
            let n = (rep.words[0] as usize).min(sum_buf.len());
            if let Ok(s) = core::str::from_utf8(&sum_buf[..n]) {
                sub.boot_summary = String::from(s);
            }
        }
    }
    let mut diag_buf = [0u8; core::mem::size_of::<UsbDiagSnapshot>()];
    if let Ok(rep) = call_service_rpc(
        ServiceId::Usb,
        OP_USB_DIAG_SNAPSHOT,
        [0; 5],
        &[],
        Some(&mut diag_buf),
    ) {
        if rep.status == 0 {
            sub.diag =
                unsafe { core::ptr::read_unaligned(diag_buf.as_ptr() as *const UsbDiagSnapshot) };
        }
    }
    pump_audio();
    sub
}

/// Pollt alle USB-HID-Tastaturen über `usb-drv.elf` und speist erkannte Key-Transitions
/// in das Ring-0-`InputSubsystem` ein.
#[inline(never)]
pub fn poll_hid_keyboards(
    sub: &mut UsbSubsystem,
    input_sys: &mut crate::input::InputSubsystem,
    now_ms: u64,
    _plat: &mut dyn HalPlatform,
) -> usize {
    if sub.keyboard_count == 0 {
        return 0;
    }
    let mut buf = [0u8; MAX_USB_HID_BATCH * UsbHidTransitionWire::SIZE];
    let rep = match call_service_rpc(
        ServiceId::Usb,
        OP_USB_POLL_HID,
        [input_sys.led_mask as u64, 1, 0, 0, 0],
        &[],
        Some(&mut buf),
    ) {
        Ok(r) if r.status == 0 => r,
        _ => return 0,
    };
    let count = (rep.words[0] as usize).min(MAX_USB_HID_BATCH);
    sub.diag.kbd_report_count = rep.words[1];
    sub.keyboard_count = rep.words[2] as usize;
    for i in 0..count {
        let off = i * UsbHidTransitionWire::SIZE;
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&buf[off..off + 8]);
        let tr = UsbHidTransitionWire::from_le_bytes(raw);
        let _ = input_sys.handle_transition_with_fn(
            tr.usage,
            tr.pressed != 0,
            tr.modifiers,
            tr.is_apple != 0,
            tr.apple_fn != 0,
            now_ms,
        );
    }
    count
}

/// Prüft alle Root-Ports nicht-blockierend über `usb-drv.elf` auf Hotplug-Änderungen.
pub fn check_root_hotplug_nonblocking(sub: &mut UsbSubsystem) -> bool {
    if sub.controller_count == 0 {
        return false;
    }
    match call_service_words(ServiceId::Usb, OP_USB_CHECK_HOTPLUG, [0; 5]) {
        Ok(rep) if rep.status == 0 => rep.words[0] != 0,
        _ => false,
    }
}

/// Führt einen Live-Rescan aller Root-Ports im Ring-3-`usb-drv.elf` aus (`usb --rescan`).
#[inline(never)]
pub fn rescan_ports(sub: &mut UsbSubsystem, _plat: &mut dyn HalPlatform) -> usize {
    if let Ok(rep) = call_service_words(ServiceId::Usb, OP_USB_RESCAN, [0; 5]) {
        if rep.status == 0 {
            sub.device_count = rep.words[0] as usize;
            sub.keyboard_count = rep.words[1] as usize;
        }
    }
    let mut diag_buf = [0u8; core::mem::size_of::<UsbDiagSnapshot>()];
    if let Ok(rep) = call_service_rpc(
        ServiceId::Usb,
        OP_USB_DIAG_SNAPSHOT,
        [0; 5],
        &[],
        Some(&mut diag_buf),
    ) {
        if rep.status == 0 {
            sub.diag =
                unsafe { core::ptr::read_unaligned(diag_buf.as_ptr() as *const UsbDiagSnapshot) };
        }
    }
    sub.device_count
}

/// Quittiert ausstehende PCI-USB-IRQs (`0x40..=0x4F`) über `usb-drv.elf` und demaskiert
/// Level-getriggerte I/O-APIC-GSIs anschließend sauber.
pub fn poll_pending_irqs(sub: &mut UsbSubsystem) -> u32 {
    let mut pending = crate::arch::irq::take_pci_irq_pending();
    if pending == 0 {
        return 0;
    }
    let mut handled = 0u32;
    while pending != 0 {
        let slot = pending.trailing_zeros() as u8;
        pending &= pending - 1;
        let vector = crate::arch::irq::VEC_PCI_BASE.wrapping_add(slot);
        let _ = call_service_words(ServiceId::Usb, OP_USB_ACK_IRQ, [vector as u64, 0, 0, 0, 0]);
        if sub.irq_vectors.iter().any(|&(v, lvl)| v == vector && lvl) {
            pci_irq::unmask_after_ack(vector);
        }
        handled += 1;
    }
    handled
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal::bus::pci_scan::PciBdf;

    fn mk_dev(dev: u8, class: u8, subclass: u8, prog_if: u8) -> PciDeviceInfo {
        let mut d = PciDeviceInfo::default();
        d.bdf = PciBdf::new(0, 0, dev, 0);
        d.class = class;
        d.subclass = subclass;
        d.prog_if = prog_if;
        d
    }

    #[test]
    fn usb_controller_sort_order_is_xhci_ehci_ohci() {
        let devices = [
            mk_dev(0x04, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_OHCI),
            mk_dev(0x02, 0x03, 0x00, 0x00),
            mk_dev(0x1D, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_EHCI),
            mk_dev(0x14, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_XHCI),
            mk_dev(0x06, PCI_CLASS_SERIAL_BUS, PCI_SUBCLASS_USB, PROGIF_OHCI),
        ];
        let sorted = sort_usb_controllers(&devices);
        assert_eq!(sorted.len(), 4);
        assert_eq!(sorted[0].prog_if, PROGIF_XHCI);
        assert_eq!(sorted[1].prog_if, PROGIF_EHCI);
        assert_eq!(sorted[2].prog_if, PROGIF_OHCI);
        assert_eq!(sorted[3].prog_if, PROGIF_OHCI);
    }
}
