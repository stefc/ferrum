//! Kernel-USB-Treiber-Orchestrierung (`xHCI` -> `EHCI` -> `OHCI`).
//!
//! Die Initialisierungsreihenfolge ist hardwarekritisch:
//! 1. `xHCI` (`ProgIF 0x30`): Unabhängige USB-3.0/2.0-Controller (`A1278`, `A1425`, `A1502`, QEMU).
//! 2. `EHCI` (`ProgIF 0x20`): **Vor** `OHCI`, damit Nicht-High-Speed-Ports per
//!    `PORTSC.PortOwner = 1` sauber an den Companion-Controller übergeben werden (`A1181`).
//! 3. `OHCI` (`ProgIF 0x10`): Übernimmt alle von `EHCI` freigegebenen Full-/Low-Speed-Ports.

use alloc::boxed::Box;
use alloc::vec::Vec;

use ferrum_common::HalPlatform;
#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_common::PciConfigBus;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, HybridPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
use ferrum_hal::usb::ch9::{InterfaceClass, UsbConfigSummary};
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
use ferrum_hal::usb::ehci::EhciController;
use ferrum_hal::usb::enum_core::{enumerate_root_ports_into, UsbBusInventory};
use ferrum_hal::usb::hid::{
    hid_set_idle, hid_set_protocol, hid_set_report_leds, HidBootKeyboard, HidKeyTransition,
};
#[cfg(feature = "target-a1181")]
use ferrum_hal::usb::ohci::OhciController;
#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
use ferrum_hal::usb::xhci::XhciController;
use ferrum_hal::usb::{
    UsbControllerKind, UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbRouteInfo,
    UsbSpeed,
};

use crate::arch::acpi::AcpiInfo;
use crate::arch::pci_irq::{self, PciIrqBinding};

/// PCI-Class für Serial Bus / USB.
const PCI_CLASS_SERIAL_BUS: u8 = 0x0C;
const PCI_SUBCLASS_USB: u8 = 0x03;
const PROGIF_OHCI: u8 = 0x10;
const PROGIF_EHCI: u8 = 0x20;
const PROGIF_XHCI: u8 = 0x30;

/// Konkreter, feature-ge-gateter USB-Host-Controller des Kernels.
pub enum ActiveUsbController {
    #[cfg(any(
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    Xhci(Box<XhciController>),
    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425"
    ))]
    Ehci(Box<EhciController>),
    #[cfg(feature = "target-a1181")]
    Ohci(OhciController),
}

impl ActiveUsbController {
    /// Gibt eine `&mut dyn UsbHostController`-Referenz für Enumeration/Rescans zurück.
    pub fn as_controller_mut(&mut self) -> &mut dyn UsbHostController {
        match self {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            Self::Xhci(c) => c.as_mut(),
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            Self::Ehci(c) => c.as_mut(),
            #[cfg(feature = "target-a1181")]
            Self::Ohci(c) => c,
        }
    }

    /// Gibt eine `&dyn UsbHostController`-Referenz für Read-Only-Statusabfragen zurück.
    pub fn as_controller(&self) -> &dyn UsbHostController {
        match self {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            Self::Xhci(c) => c.as_ref(),
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            Self::Ehci(c) => c.as_ref(),
            #[cfg(feature = "target-a1181")]
            Self::Ohci(c) => c,
        }
    }
}

/// Aktive, per `Interrupt-IN`-Pipe gebundene USB-HID-Boot-Tastatur.
pub struct ActiveUsbKeyboard {
    pub controller_idx: usize,
    pub dev_addr: u8,
    pub route: UsbRouteInfo,
    pub speed: UsbSpeed,
    pub max_packet0: u16,
    pub vendor_id: u16,
    pub product_id: u16,
    pub iface_num: u8,
    pub ep_addr: u8,
    pub max_packet: u16,
    pub interval_ms: u8,
    pub pipe: UsbPipeHandle,
    pub state: HidBootKeyboard,
    pub led_mask: u8,
    pub report_count: u64,
}

/// Laufzeit-Eintrag eines initialisierten USB-Host-Controllers inkl. letztem Port-Inventar.
pub struct UsbControllerEntry {
    pub bdf: PciBdf,
    pub vendor_id: u16,
    pub device_id: u16,
    pub kind: UsbControllerKind,
    pub mmio_base: u64,
    pub irq: PciIrqBinding,
    pub controller: ActiveUsbController,
    pub inventory: Box<UsbBusInventory>,
    /// Bitmaske zuletzt beobachteter Root-Port-Verbindungen (Ports `1..=32`) für Hotplug-Erkennung.
    pub last_root_conn_mask: u32,
}

/// Gesamtzustand aller aktiven USB-Host-Controller des Kernels (liegt im Heap).
pub struct UsbSubsystem {
    pub controllers: Vec<UsbControllerEntry>,
    pub keyboards: Vec<ActiveUsbKeyboard>,
    pub next_usb_addr: u8,
    pub bind_fail_count: u8,
    pub last_bind_err: Option<ferrum_hal::usb::UsbError>,
}

impl UsbSubsystem {
    /// Erzeugt einen leeren USB-Zustand ohne aktive Controller.
    pub const fn empty() -> Self {
        Self {
            controllers: Vec::new(),
            keyboards: Vec::new(),
            next_usb_addr: 1,
            bind_fail_count: 0,
            last_bind_err: None,
        }
    }

    /// Gesamtanzahl enumerierter USB-Geräte über alle aktiven Controller hinweg.
    pub fn total_devices(&self) -> usize {
        self.controllers.iter().map(|c| c.inventory.count).sum()
    }

    /// Prüft, ob ein Gerät auf Controller `hc_idx` mit Adresse `dev_addr` als HID-Tastatur gebunden ist.
    pub fn is_bound_keyboard(&self, hc_idx: usize, dev_addr: u8) -> bool {
        self.keyboards
            .iter()
            .any(|k| k.controller_idx == hc_idx && k.dev_addr == dev_addr)
    }
}

/// Formatiert einen `UsbRouteInfo`-Pfad kompakt als `P1` (Root) bzw. `P1.3.2` (hinter Hubs).
pub fn format_route_path(route: UsbRouteInfo, buf: &mut [u8; 24]) -> &str {
    use core::fmt::Write;
    struct Fixed<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for Fixed<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let bytes = s.as_bytes();
            let avail = self.b.len().saturating_sub(self.n);
            let k = bytes.len().min(avail);
            self.b[self.n..self.n + k].copy_from_slice(&bytes[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut f = Fixed { b: buf, n: 0 };
    let _ = write!(f, "P{}", route.root_port);
    for tier in 0..route.depth.min(4) {
        let port = ((route.route_string >> (tier * 4)) & 0xF) as u8;
        if port != 0 {
            let _ = write!(f, ".{}", port);
        }
    }
    let written = f.n;
    core::str::from_utf8(&buf[..written]).unwrap_or("P?")
}

/// Aktiviert `PCI_COMMAND.MSE | BME` (`Bits 1..=2`) für MMIO- & Bus-Master-DMA.
fn enable_pci_mmio_and_bme(pci: &mut HybridPciBus, bdf: PciBdf) {
    let cmd = pci_read_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04);
    let want = cmd | 0x0006;
    if want != cmd {
        pci_write_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04, want);
    }
}

/// Filtert alle PCI-USB-Host-Controller (`Class 0x0C / Subclass 0x03`) und sortiert
/// sie strikt in der hardwarekritischen Reihenfolge `xHCI -> EHCI -> OHCI`.
pub(crate) fn sort_usb_controllers(devices: &[PciDeviceInfo]) -> Vec<&PciDeviceInfo> {
    let mut usb_devs: Vec<&PciDeviceInfo> = devices
        .iter()
        .filter(|d| d.class == PCI_CLASS_SERIAL_BUS && d.subclass == PCI_SUBCLASS_USB)
        .collect();

    // Strikte Sortierung: xHCI (0), EHCI (1), OHCI (2) — OHCI MUSS nach EHCI starten!
    usb_devs.sort_unstable_by_key(|d| match d.prog_if {
        PROGIF_XHCI => 0u8,
        PROGIF_EHCI => 1u8,
        PROGIF_OHCI => 2u8,
        _ => 3u8,
    });
    usb_devs
}

/// Initialisiert einen `XhciController` in einem eigenen Stack-Frame (verhindert,
/// dass das große Controller-Temporary den Stack-Frame von `init_all` aufbläht).
#[cfg(any(
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[inline(never)]
unsafe fn init_xhci_boxed(
    bar0: u64,
    bar0_len: u64,
    plat: &mut dyn HalPlatform,
) -> Option<ActiveUsbController> {
    let layout = core::alloc::Layout::new::<XhciController>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut XhciController };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    match unsafe { XhciController::init_in_place(raw, bar0, bar0_len, plat) } {
        Ok(()) => Some(ActiveUsbController::Xhci(unsafe { Box::from_raw(raw) })),
        Err(_) => {
            unsafe { alloc::alloc::dealloc(raw as *mut u8, layout) };
            None
        }
    }
}

/// Enumeriert alle Root-Ports und Hubs für einen einzelnen Controller in einem eigenen Stack-Frame.
#[inline(never)]
fn enumerate_controller_ports(
    controller: &mut dyn UsbHostController,
    next_addr: &mut u8,
    plat: &mut dyn HalPlatform,
    inventory: &mut UsbBusInventory,
) {
    enumerate_root_ports_into(controller, next_addr, plat, inventory);
}

/// Initialisiert den PCIe-/PCI-USB-Controller-Stack in der Reihenfolge `xHCI -> EHCI -> OHCI`.
#[inline(never)]
pub fn init_all<P: HalPlatform, F: FnMut()>(
    devices: &[PciDeviceInfo],
    acpi: &AcpiInfo,
    pci_bus: &crate::mm::sync::IrqSpinLock<HybridPciBus>,
    plat: &mut P,
    mut pump_audio: F,
) -> UsbSubsystem {
    let mut sub = UsbSubsystem::empty();

    let usb_devs = sort_usb_controllers(devices);

    for dev in usb_devs {
        let supported = match dev.prog_if {
            PROGIF_XHCI => {
                cfg!(any(
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))
            }
            PROGIF_EHCI => {
                cfg!(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425"
                ))
            }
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

        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }

        if !crate::mm::map_mmio_uc(bar0, bar0_len) {
            continue;
        }
        let bar0_virt = plat.mmio_virt(bar0) as u64;

        let active = match dev.prog_if {
            #[cfg(any(
                feature = "target-a1278",
                feature = "target-a1425",
                feature = "target-a1502"
            ))]
            PROGIF_XHCI => {
                // Intel Panther Point (8086:1E31): USB3-SuperSpeed (0xD0/0xD4) & USB2-Routing (0xD8/0xDC) aktivieren.
                if dev.vendor_id == 0x8086 && dev.device_id == 0x1E31 {
                    let mut pci = pci_bus.lock();
                    let mask3 = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD4);
                    let cur3 = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD0);
                    if mask3 != 0 && (cur3 & mask3) != mask3 {
                        pci.write_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD0, cur3 | mask3);
                    }
                    let mask = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xDC);
                    let cur = pci.read_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD8);
                    if mask != 0 && (cur & mask) != mask {
                        pci.write_u32(dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0xD8, cur | mask);
                    }
                }
                unsafe { init_xhci_boxed(bar0_virt, bar0_len, plat) }
            }
            #[cfg(any(
                feature = "target-a1181",
                feature = "target-a1278",
                feature = "target-a1425"
            ))]
            PROGIF_EHCI => {
                // EECP/USBLEGSUP BIOS-to-OS-Handoff VOR dem Reset (zwingend auf Intel Panther Point & MCP79!).
                let hccparams =
                    unsafe { core::ptr::read_volatile((bar0_virt + 0x08) as *const u32) };
                let eecp = ((hccparams >> 8) & 0xFF) as u8;
                let (legsup_after, pci_cmd_after) = {
                    let mut pci = pci_bus.lock();
                    let ls = ferrum_hal::usb::ehci::handoff_bios_legacy(
                        &mut *pci,
                        dev.bdf.bus,
                        dev.bdf.dev,
                        dev.bdf.func,
                        eecp,
                        plat,
                    );
                    let cmd = pci_read_u16(&*pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func, 0x04);
                    (ls, cmd)
                };
                unsafe { EhciController::init(bar0_virt, plat) }
                    .ok()
                    .map(|mut ehci| {
                        ehci.set_boot_diag(legsup_after, pci_cmd_after);
                        ActiveUsbController::Ehci(Box::new(ehci))
                    })
            }
            #[cfg(feature = "target-a1181")]
            PROGIF_OHCI => unsafe { OhciController::init(bar0_virt, plat) }
                .ok()
                .map(ActiveUsbController::Ohci),
            _ => None,
        };

        let Some(mut controller) = active else {
            continue;
        };

        // Interrupt-Routing (MSI für xHCI bevorzugt, Legacy INTx -> I/O-APIC für EHCI/OHCI).
        let irq = {
            let mut pci = pci_bus.lock();
            unsafe {
                pci_irq::route_device_irq(&mut *pci, dev, acpi, crate::arch::apic::lapic_id())
            }
        };

        pump_audio();
        let kind = controller.as_controller().kind();
        let mut inventory = {
            let layout = core::alloc::Layout::new::<UsbBusInventory>();
            let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut UsbBusInventory };
            if raw.is_null() {
                alloc::alloc::handle_alloc_error(layout);
            }
            let mut b = unsafe { Box::from_raw(raw) };
            b.reset(kind);
            b
        };
        let mut next_addr = sub.next_usb_addr.clamp(1, 127);
        enumerate_controller_ports(
            controller.as_controller_mut(),
            &mut next_addr,
            plat,
            &mut inventory,
        );
        sub.next_usb_addr = next_addr;

        // Nach dem Poll anhängige Interrupt-Flags quittieren & Level-INTx ggf. demaskieren.
        let _ = controller.as_controller_mut().ack_interrupts();
        if let pci_irq::PciIrqMode::IoApicGsi { vector, .. } = irq.mode {
            pci_irq::unmask_after_ack(vector);
        }

        let mut last_root_conn_mask = 0u32;
        let pc = controller.as_controller().port_count().min(32);
        for p in 1..=pc {
            if controller.as_controller().port_status(p).connected {
                last_root_conn_mask |= 1u32 << (p - 1);
            }
        }

        sub.controllers.push(UsbControllerEntry {
            bdf: dev.bdf,
            vendor_id: dev.vendor_id,
            device_id: dev.device_id,
            kind,
            mmio_base: bar0,
            irq,
            controller,
            inventory,
            last_root_conn_mask,
        });
        pump_audio();
    }

    pump_audio();
    bind_hid_keyboards(&mut sub, plat);
    pump_audio();
    sub
}

/// Sucht in allen enumerierten USB-Geräten nach `HID Boot Keyboard`-Interfaces (`03:01:01`),
/// konfiguriert `SET_PROTOCOL(0)`, `SET_IDLE(0)` und `SET_REPORT(LEDs)` und öffnet jeweils
/// eine nicht-blockierende `Interrupt-IN`-Pipe.
#[inline(never)]
pub fn bind_hid_keyboards(sub: &mut UsbSubsystem, plat: &mut dyn HalPlatform) -> usize {
    for old in sub.keyboards.drain(..) {
        if let Some(entry) = sub.controllers.get_mut(old.controller_idx) {
            entry
                .controller
                .as_controller_mut()
                .close_interrupt_pipe(old.pipe);
        }
    }

    sub.bind_fail_count = 0;
    sub.last_bind_err = None;
    let mut bound = 0usize;
    for ci in 0..sub.controllers.len() {
        let dev_count = sub.controllers[ci].inventory.count;
        for di in 0..dev_count {
            let dev = sub.controllers[ci].inventory.as_slice()[di];
            if dev.address == 0 {
                continue;
            }
            let summary = UsbConfigSummary {
                total_length: 0,
                configuration_value: dev.config_value,
                num_interfaces: dev.interface_count,
                num_endpoints: 0,
                iface_class: dev.interfaces[0].iface_class,
                iface_subclass: dev.interfaces[0].iface_subclass,
                iface_protocol: dev.interfaces[0].iface_protocol,
                class_kind: dev.iface_class,
                interfaces: dev.interfaces,
                interface_count: dev.interface_count,
            };
            let kbd_iface = summary
                .find_hid_keyboard_interface(dev.vendor_id)
                .or_else(|| {
                    if dev.iface_class == InterfaceClass::HidKeyboard && dev.interface_count > 0 {
                        Some(dev.interfaces[0])
                    } else {
                        None
                    }
                });
            let Some(iface) = kbd_iface else {
                continue;
            };
            let Some(ep) = iface.interrupt_in_ep else {
                continue;
            };
            let max_pkt = ep.max_packet_size.clamp(1, 64);
            let iface_num = iface.interface_number;
            let hc = sub.controllers[ci].controller.as_controller_mut();

            let mut empty_buf = [0u8; 0];
            let _ = hc.control_transfer_routed(
                dev.route,
                dev.address,
                dev.speed,
                dev.max_packet0,
                hid_set_protocol(iface_num, true),
                &mut empty_buf,
                false,
                plat,
            );
            let _ = hc.control_transfer_routed(
                dev.route,
                dev.address,
                dev.speed,
                dev.max_packet0,
                hid_set_idle(iface_num, 0, 0),
                &mut empty_buf,
                false,
                plat,
            );
            let mut led_buf = [0u8; 1];
            let _ = hc.control_transfer_routed(
                dev.route,
                dev.address,
                dev.speed,
                dev.max_packet0,
                hid_set_report_leds(iface_num),
                &mut led_buf,
                false,
                plat,
            );

            let cfg = UsbInterruptPipeConfig {
                dev_addr: dev.address,
                route: dev.route,
                speed: dev.speed,
                ep_num: ep.number(),
                max_packet_size: max_pkt,
                interval_raw: ep.interval,
            };
            let pipe = match hc.open_interrupt_in(cfg, plat) {
                Ok(p) => p,
                Err(e) => {
                    sub.bind_fail_count = sub.bind_fail_count.saturating_add(1);
                    sub.last_bind_err = Some(e);
                    continue;
                }
            };
            let is_apple = dev.vendor_id == 0x05AC;
            sub.keyboards.push(ActiveUsbKeyboard {
                controller_idx: ci,
                dev_addr: dev.address,
                route: dev.route,
                speed: dev.speed,
                max_packet0: dev.max_packet0,
                vendor_id: dev.vendor_id,
                product_id: dev.product_id,
                iface_num,
                ep_addr: ep.address,
                max_packet: max_pkt,
                interval_ms: ep.interval.max(1),
                pipe,
                state: HidBootKeyboard::new(is_apple),
                led_mask: 0,
                report_count: 0,
            });
            bound += 1;
        }
    }
    bound
}

/// Pollt alle aktiven USB-HID-Tastaturen strikt nicht-blockierend und übersetzt
/// neue 8-/9-Byte-Boot-Reports über [`crate::input::InputSubsystem`].
#[inline(never)]
pub fn poll_hid_keyboards(
    sub: &mut UsbSubsystem,
    input_sys: &mut crate::input::InputSubsystem,
    now_ms: u64,
    plat: &mut dyn HalPlatform,
) -> usize {
    let mut events_emitted = 0usize;
    let mut led_sync_needed = false;
    let mut report = [0u8; 64];
    let mut transitions = [HidKeyTransition {
        usage: 0,
        pressed: false,
        modifiers: 0,
        is_apple: false,
        apple_fn: false,
    }; 16];

    for kbd in &mut sub.keyboards {
        let Some(entry) = sub.controllers.get_mut(kbd.controller_idx) else {
            continue;
        };
        let hc = entry.controller.as_controller_mut();
        let read_len = (kbd.max_packet as usize).clamp(8, report.len());
        match hc.poll_interrupt_in(kbd.pipe, &mut report[..read_len], plat) {
            Ok(Some(n)) if n >= 8 => {
                kbd.report_count = kbd.report_count.saturating_add(1);
                let count = kbd.state.diff_report(&report[..n], &mut transitions);
                for tr in &transitions[..count] {
                    if input_sys.handle_transition_with_fn(
                        tr.usage,
                        tr.pressed,
                        tr.modifiers,
                        tr.is_apple,
                        tr.apple_fn,
                        now_ms,
                    ) {
                        led_sync_needed = true;
                    }
                    events_emitted += 1;
                }
            }
            Ok(Some(_)) | Ok(None) | Err(_) => {}
        }
    }

    if led_sync_needed {
        let target_led = input_sys.led_mask;
        for kbd in &mut sub.keyboards {
            if kbd.led_mask == target_led {
                continue;
            }
            if let Some(entry) = sub.controllers.get_mut(kbd.controller_idx) {
                let mut led_buf = [target_led];
                let _ = entry
                    .controller
                    .as_controller_mut()
                    .control_transfer_routed(
                        kbd.route,
                        kbd.dev_addr,
                        kbd.speed,
                        kbd.max_packet0,
                        hid_set_report_leds(kbd.iface_num),
                        &mut led_buf,
                        false,
                        plat,
                    );
                kbd.led_mask = target_led;
            }
        }
    }

    events_emitted
}

/// Prüft alle Root-Ports nicht-blockierend auf Verbindungsänderungen (Hotplug).
pub fn check_root_hotplug_nonblocking(sub: &mut UsbSubsystem) -> bool {
    let mut changed = false;
    for entry in &mut sub.controllers {
        let c = entry.controller.as_controller();
        let pc = c.port_count().min(32);
        let mut mask = 0u32;
        for p in 1..=pc {
            if c.port_status(p).connected {
                mask |= 1u32 << (p - 1);
            }
        }
        if mask != entry.last_root_conn_mask {
            entry.last_root_conn_mask = mask;
            changed = true;
        }
    }
    changed
}

/// Führt einen Live-Rescan aller Root-Ports über alle aktiven Controller aus (`usb --rescan`).
#[inline(never)]
pub fn rescan_ports(sub: &mut UsbSubsystem, plat: &mut dyn HalPlatform) -> usize {
    for old in sub.keyboards.drain(..) {
        if let Some(entry) = sub.controllers.get_mut(old.controller_idx) {
            entry
                .controller
                .as_controller_mut()
                .close_interrupt_pipe(old.pipe);
        }
    }
    let mut next_addr = 1u8;
    for entry in &mut sub.controllers {
        enumerate_root_ports_into(
            entry.controller.as_controller_mut(),
            &mut next_addr,
            plat,
            &mut entry.inventory,
        );
        let mut mask = 0u32;
        let pc = entry.controller.as_controller().port_count().min(32);
        for p in 1..=pc {
            if entry.controller.as_controller().port_status(p).connected {
                mask |= 1u32 << (p - 1);
            }
        }
        entry.last_root_conn_mask = mask;
        let _ = entry.controller.as_controller_mut().ack_interrupts();
        if let pci_irq::PciIrqMode::IoApicGsi { vector, .. } = entry.irq.mode {
            pci_irq::unmask_after_ack(vector);
        }
    }
    sub.next_usb_addr = next_addr;
    let _ = bind_hid_keyboards(sub, plat);
    sub.total_devices()
}

/// Übernimmt ausstehende PCI-Interrupt-Flags (`PCI_IRQ_PENDING`), quittiert alle
/// betroffenen USB-Host-Controller via `ack_interrupts()` und demaskiert Level-getriggerte
/// I/O-APIC-GSIs erst anschließend per [`pci_irq::unmask_after_ack`].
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
        let mut is_level_gsi = false;
        for entry in &mut sub.controllers {
            let matches = match entry.irq.mode {
                pci_irq::PciIrqMode::Msi { vector: v }
                | pci_irq::PciIrqMode::MsiX { vector: v } => v == vector,
                pci_irq::PciIrqMode::IoApicGsi { vector: v, .. } => {
                    if v == vector {
                        is_level_gsi = true;
                        true
                    } else {
                        false
                    }
                }
                pci_irq::PciIrqMode::None | pci_irq::PciIrqMode::PolledFallback => false,
            };
            if matches {
                let _ = entry.controller.as_controller_mut().ack_interrupts();
            }
        }
        if is_level_gsi {
            pci_irq::unmask_after_ack(vector);
        }
        handled += 1;
    }
    handled
}

#[cfg(test)]
mod tests {
    use super::*;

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
            mk_dev(0x02, 0x03, 0x00, 0x00), // GPU (kein USB)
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
