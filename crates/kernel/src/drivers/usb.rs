//! Schlanker, `0`-HAL-Ring-0-Client-Proxy für den Ring-3-USB-Treiber-Server `usb-drv.elf`.
//!
//! Sämtliche USB-Host-Controller (`xHCI -> EHCI -> OHCI`), Multi-Tier-Hubs, HID-Keyboards und
//! USB-BOT-Bulk-Transfers laufen isoliert in `usb-drv.elf` (`VT-d` `Domain 2`).
//! Diese Datei besitzt **`0` Imports aus `ferrum_hal::usb`**!

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering};

use ferrum_common::drv_ipc::{
    UsbCtrlSpecWire, UsbDiagSnapshot, UsbHidTransitionWire, MAX_USB_DRV_CONTROLLERS,
    MAX_USB_HID_BATCH, OP_USB_ACK_IRQ, OP_USB_BOOT_SUMMARY, OP_USB_CHECK_HOTPLUG,
    OP_USB_DIAG_SNAPSHOT, OP_USB_FORMAT_INFO, OP_USB_INIT_CONTROLLERS, OP_USB_POLL_HID,
    OP_USB_RESCAN,
};
use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::HybridPciBus;
use ferrum_hal::bus::pci_scan::PciDeviceInfo;

use crate::arch::acpi::AcpiInfo;
use crate::arch::pci_irq::{self, PciIrqMode};
use crate::ipc::driver_rpc::{call_service_rpc, call_service_words};
use crate::ipc::pci_cap::encode_bdf;
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{HandleEntry, RIGHT_READ, RIGHT_WRITE};
use crate::proc::supervisor::{spawn_and_start_service, ServiceId, SUPERVISOR};

const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PROGIF_OHCI: u8 = 0x10;
const PROGIF_EHCI: u8 = 0x20;
const PROGIF_XHCI: u8 = 0x30;

/// Gespeicherte USB-Controller-Spezifikationen für automatisches Re-Init nach `drvkill usb`!
static SAVED_USB_SPECS: IrqSpinLock<Vec<UsbCtrlSpecWire>> = IrqSpinLock::new(Vec::new());

const fn empty_diag_snapshot() -> UsbDiagSnapshot {
    UsbDiagSnapshot {
        controller_count: 0,
        device_count: 0,
        keyboard_count: 0,
        bind_fail_count: 0,
        last_bind_err_code: 0,
        _pad: 0,
        kbd_report_count: 0,
        ctrl_kinds: [0; 4],
        ctrl_devs: [0; 4],
        ctrl_ports: [0; 4],
        _pad2: 0,
    }
}

/// Zwischengespeicherter Treiberzustand nach einem `drvkill usb`-Respawn für die asynchrone
/// Übernahme in [`UsbSubsystem`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingUsbRespawnCache {
    controller_count: usize,
    device_count: usize,
    keyboard_count: usize,
    diag: UsbDiagSnapshot,
    boot_summary: String,
}

impl PendingUsbRespawnCache {
    const fn zeroed() -> Self {
        Self {
            controller_count: 0,
            device_count: 0,
            keyboard_count: 0,
            diag: empty_diag_snapshot(),
            boot_summary: String::new(),
        }
    }
}

/// Lock-freier Fastpath für Tick- und IRQ-Polling (`true` nur direkt nach `drvkill usb`-Respawn).
static RESPAWN_CACHE_PENDING: AtomicBool = AtomicBool::new(false);
static PENDING_RESPAWN_CACHE: IrqSpinLock<Option<PendingUsbRespawnCache>> = IrqSpinLock::new(None);

/// Schlanker Ring-0-Proxy-Zustand des USB-Subsystems (`0` HAL-Typen!).
pub struct UsbSubsystem {
    pub controller_count: usize,
    pub device_count: usize,
    pub keyboard_count: usize,
    pub diag: UsbDiagSnapshot,
    pub boot_summary: String,
    pub irq_vectors: Vec<(u8, bool)>,
    pub empty_level_irq_streak: [u8; 16],
}

impl UsbSubsystem {
    pub const fn empty() -> Self {
        Self {
            controller_count: 0,
            device_count: 0,
            keyboard_count: 0,
            diag: empty_diag_snapshot(),
            boot_summary: String::new(),
            irq_vectors: Vec::new(),
            empty_level_irq_streak: [0; 16],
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

/// Fragt den aktuellen USB-Diagnose-Snapshot per IPC bei `usb-drv.elf` ab.
fn fetch_diag_snapshot_rpc() -> Option<UsbDiagSnapshot> {
    let mut diag_buf = [0u8; UsbDiagSnapshot::SIZE];
    let rep = call_service_rpc(
        ServiceId::Usb,
        OP_USB_DIAG_SNAPSHOT,
        [0; 5],
        &[],
        Some(&mut diag_buf),
    )
    .ok()?;
    if rep.status != 0 {
        return None;
    }
    UsbDiagSnapshot::from_le_bytes(&diag_buf)
}

/// Fragt Boot-Summary und Diagnose-Snapshot einmalig vom aktiven `usb-drv.elf` ab.
#[inline(never)]
fn fetch_boot_summary_and_diag() -> (String, UsbDiagSnapshot) {
    let mut boot_summary = String::new();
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
                boot_summary = String::from(s);
            }
        }
    }
    let diag = fetch_diag_snapshot_rpc().unwrap_or_else(empty_diag_snapshot);
    (boot_summary, diag)
}

fn build_respawn_cache_with<FInit, FFetch>(
    specs: &[UsbCtrlSpecWire],
    init_fn: FInit,
    fetch_fn: FFetch,
) -> PendingUsbRespawnCache
where
    FInit: FnOnce(&[UsbCtrlSpecWire]) -> Option<(usize, usize, usize)>,
    FFetch: FnOnce() -> (String, UsbDiagSnapshot),
{
    if specs.is_empty() {
        return PendingUsbRespawnCache::zeroed();
    }
    match init_fn(specs) {
        Some((hc_cnt, dev_cnt, kbd_cnt)) => {
            let (boot_summary, diag) = fetch_fn();
            PendingUsbRespawnCache {
                controller_count: hc_cnt,
                device_count: dev_cnt,
                keyboard_count: kbd_cnt,
                diag,
                boot_summary,
            }
        }
        None => PendingUsbRespawnCache::zeroed(),
    }
}

fn store_pending_respawn_cache(cache: PendingUsbRespawnCache) {
    let mut guard = PENDING_RESPAWN_CACHE.lock();
    *guard = Some(cache);
    RESPAWN_CACHE_PENDING.store(true, Ordering::Release);
}

fn clear_pending_respawn_cache() {
    let mut guard = PENDING_RESPAWN_CACHE.lock();
    RESPAWN_CACHE_PENDING.store(false, Ordering::Release);
    *guard = None;
}

/// Übernimmt einen ausstehenden Respawn-Cache lock-frei geprüft in [`UsbSubsystem`] und setzt
/// `empty_level_irq_streak` sowie veraltete Fehlerzustände zurück.
#[inline]
pub fn apply_pending_respawn_cache(sub: &mut UsbSubsystem) {
    if !RESPAWN_CACHE_PENDING.load(Ordering::Acquire) {
        return;
    }
    apply_pending_respawn_cache_slow(sub);
}

#[cold]
#[inline(never)]
fn apply_pending_respawn_cache_slow(sub: &mut UsbSubsystem) {
    let pending = {
        let mut guard = PENDING_RESPAWN_CACHE.lock();
        RESPAWN_CACHE_PENDING.store(false, Ordering::Release);
        guard.take()
    };
    if let Some(cache) = pending {
        sub.controller_count = cache.controller_count;
        sub.device_count = cache.device_count;
        sub.keyboard_count = cache.keyboard_count;
        sub.diag = cache.diag;
        sub.boot_summary = cache.boot_summary;
        sub.empty_level_irq_streak = [0; 16];
    }
}

/// Re-initialisiert alle delegierten USB-Controller im frisch gestarteten `usb-drv.elf` (`drvkill usb`)
/// und puffert den aktualisierten Zustand für die sichere Übernahme in [`UsbSubsystem`].
pub fn reinit_after_respawn() {
    let specs = SAVED_USB_SPECS.lock().clone();
    let cache = build_respawn_cache_with(
        &specs,
        send_init_controllers_rpc,
        fetch_boot_summary_and_diag,
    );
    store_pending_respawn_cache(cache);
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
    crate::drivers::register_driver_respawn_hooks();
    clear_pending_respawn_cache();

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
            let bar0_off = bar0 & 0xFFF;
            let bar0_len = dev.bars[0].size_u64().clamp(0x4000, 0x10_0000);
            let bar0_pages = ((bar0_len.saturating_add(bar0_off)) as usize).div_ceil(4096) as u32;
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
    let (boot_summary, diag) = fetch_boot_summary_and_diag();
    sub.boot_summary = boot_summary;
    sub.diag = diag;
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
    apply_pending_respawn_cache(sub);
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
        _ => {
            apply_pending_respawn_cache(sub);
            return 0;
        }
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
    apply_pending_respawn_cache(sub);
    if sub.controller_count == 0 {
        return false;
    }
    match call_service_words(ServiceId::Usb, OP_USB_CHECK_HOTPLUG, [0; 5]) {
        Ok(rep) if rep.status == 0 => rep.words[0] != 0,
        _ => {
            apply_pending_respawn_cache(sub);
            false
        }
    }
}

/// Führt einen Live-Rescan aller Root-Ports im Ring-3-`usb-drv.elf` aus (`usb --rescan`).
#[inline(never)]
pub fn rescan_ports(sub: &mut UsbSubsystem, _plat: &mut dyn HalPlatform) -> usize {
    apply_pending_respawn_cache(sub);
    if let Ok(rep) = call_service_words(ServiceId::Usb, OP_USB_RESCAN, [0; 5]) {
        if rep.status == 0 {
            sub.device_count = rep.words[0] as usize;
            sub.keyboard_count = rep.words[1] as usize;
        }
    } else {
        apply_pending_respawn_cache(sub);
    }
    if let Some(diag) = fetch_diag_snapshot_rpc() {
        sub.diag = diag;
    }
    sub.device_count
}

/// Quittiert ausstehende PCI-USB-IRQs (`0x40..=0x4F`) über `usb-drv.elf` und demaskiert
/// Level-getriggerte I/O-APIC-GSIs anschließend sauber.
pub fn poll_pending_irqs(sub: &mut UsbSubsystem) -> u32 {
    apply_pending_respawn_cache(sub);
    let mut pending = crate::arch::irq::take_pci_irq_pending();
    if pending == 0 {
        return 0;
    }
    let mut handled = 0u32;
    while pending != 0 {
        let slot = pending.trailing_zeros() as u8;
        pending &= pending - 1;
        let vector = crate::arch::irq::VEC_PCI_BASE.wrapping_add(slot);
        let any_sts =
            call_service_words(ServiceId::Usb, OP_USB_ACK_IRQ, [vector as u64, 0, 0, 0, 0])
                .map(|r| r.words[1])
                .unwrap_or(0);
        if sub.irq_vectors.iter().any(|&(v, lvl)| v == vector && lvl) {
            let s_idx = (slot as usize).min(15);
            if any_sts != 0 {
                sub.empty_level_irq_streak[s_idx] = 0;
                pci_irq::unmask_after_ack(vector);
            } else {
                // Scream-Guard für Shared-Level-GSIs (z. B. A1278 EHCI GSI 16/23 mit `OP_USBINTR=0`):
                // Wenn ein anderes PCI-Gerät auf derselben Leitung permanent LOW hält, nach 4 leeren
                // Auslösungen maskiert lassen (verhindert `PCI_IRQ_PENDING`-Dauer-Breakout / `999 fps`).
                sub.empty_level_irq_streak[s_idx] =
                    sub.empty_level_irq_streak[s_idx].saturating_add(1);
                if sub.empty_level_irq_streak[s_idx] < 4 {
                    pci_irq::unmask_after_ack(vector);
                }
            }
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

    #[test]
    fn diag_snapshot_empty_wire_roundtrip() {
        let sub = UsbSubsystem::empty();
        let snap = sub.diag_snapshot();
        assert_eq!(UsbDiagSnapshot::SIZE, 32);
        let bytes = snap.to_le_bytes();
        assert_eq!(UsbDiagSnapshot::from_le_bytes(&bytes), Some(snap));
    }

    static RESPAWN_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn dummy_spec() -> UsbCtrlSpecWire {
        UsbCtrlSpecWire {
            bdf: 0x00A0,
            vendor_id: 0x8086,
            device_id: 0x1E31,
            prog_if: PROGIF_XHCI,
            irq_mode_tag: 2,
            irq_vector: 0x40,
            irq_gsi: 0,
            pci_cap_slot: 10,
            mmio_cap_slot: 11,
            irq_cap_slot: 12,
            _pad: [0; 3],
            bar0_phys: 0xFEA0_0000,
            bar0_len: 0x1_0000,
        }
    }

    fn make_stale_subsystem() -> UsbSubsystem {
        let mut sub = UsbSubsystem::empty();
        sub.controller_count = 3;
        sub.device_count = 7;
        sub.keyboard_count = 2;
        sub.boot_summary = String::from("stale-boot-summary");
        sub.empty_level_irq_streak = [4; 16];
        sub.diag = UsbDiagSnapshot {
            controller_count: 3,
            device_count: 7,
            keyboard_count: 2,
            bind_fail_count: 5,
            last_bind_err_code: 2,
            _pad: 0,
            kbd_report_count: 999,
            ctrl_kinds: [1, 2, 3, 0],
            ctrl_devs: [4, 2, 1, 0],
            ctrl_ports: [8, 4, 2, 0],
            _pad2: 0,
        };
        sub
    }

    #[test]
    fn respawn_cache_updates_counts_summary_diag_and_resets_irq_streak() {
        let _guard = RESPAWN_TEST_LOCK.lock().unwrap();
        clear_pending_respawn_cache();

        let specs = [dummy_spec()];
        let fresh_diag = UsbDiagSnapshot {
            controller_count: 1,
            device_count: 2,
            keyboard_count: 1,
            bind_fail_count: 0,
            last_bind_err_code: 0,
            _pad: 0,
            kbd_report_count: 0,
            ctrl_kinds: [1, 0, 0, 0],
            ctrl_devs: [2, 0, 0, 0],
            ctrl_ports: [4, 0, 0, 0],
            _pad2: 0,
        };

        let cache = build_respawn_cache_with(
            &specs,
            |_| Some((1, 2, 1)),
            || {
                (
                    String::from("[USB] 1 controller(s) active (Ring 3)\n"),
                    fresh_diag,
                )
            },
        );
        store_pending_respawn_cache(cache);
        assert!(RESPAWN_CACHE_PENDING.load(Ordering::Acquire));

        let mut sub = make_stale_subsystem();
        apply_pending_respawn_cache(&mut sub);

        assert!(!RESPAWN_CACHE_PENDING.load(Ordering::Acquire));
        assert_eq!(sub.controller_count, 1);
        assert_eq!(sub.device_count, 2);
        assert_eq!(sub.keyboard_count, 1);
        assert_eq!(sub.boot_summary, "[USB] 1 controller(s) active (Ring 3)\n");
        assert_eq!(sub.diag, fresh_diag);
        assert_eq!(sub.empty_level_irq_streak, [0; 16]);

        // Zweiter Aufruf läuft ohne PENDING als No-Op und überschreibt keine späteren Felder.
        sub.empty_level_irq_streak[0] = 2;
        apply_pending_respawn_cache(&mut sub);
        assert_eq!(sub.empty_level_irq_streak[0], 2);
    }

    #[test]
    fn reinit_after_respawn_zeroes_stale_cache_on_none_and_syncs_via_poll_entry_points() {
        let _guard = RESPAWN_TEST_LOCK.lock().unwrap();
        clear_pending_respawn_cache();

        // Realer `reinit_after_respawn()`-Aufruf ohne laufenden Ring-3-Server (`None`-Fall)
        // muss einen genullten Cache hinterlegen und Altlasten komplett zurücksetzen.
        *SAVED_USB_SPECS.lock() = alloc::vec![dummy_spec()];
        reinit_after_respawn();
        assert!(RESPAWN_CACHE_PENDING.load(Ordering::Acquire));

        let mut sub = make_stale_subsystem();
        // `check_root_hotplug_nonblocking` wendet den Cache sofort vor dem Early-Return an.
        assert!(!check_root_hotplug_nonblocking(&mut sub));
        assert!(!RESPAWN_CACHE_PENDING.load(Ordering::Acquire));
        assert_eq!(sub.controller_count, 0);
        assert_eq!(sub.device_count, 0);
        assert_eq!(sub.keyboard_count, 0);
        assert_eq!(sub.boot_summary, "");
        assert_eq!(sub.diag, empty_diag_snapshot());
        assert_eq!(sub.empty_level_irq_streak, [0; 16]);

        // Auch `poll_pending_irqs` synchronisiert einen ausstehenden Cache vor `pending == 0`.
        let cache = build_respawn_cache_with(
            &[dummy_spec()],
            |_| None,
            || (String::from("unused"), empty_diag_snapshot()),
        );
        store_pending_respawn_cache(cache);
        let mut sub2 = make_stale_subsystem();
        assert_eq!(poll_pending_irqs(&mut sub2), 0);
        assert!(!RESPAWN_CACHE_PENDING.load(Ordering::Acquire));
        assert_eq!(sub2.controller_count, 0);
        assert_eq!(sub2.empty_level_irq_streak, [0; 16]);

        *SAVED_USB_SPECS.lock() = Vec::new();
    }
}
