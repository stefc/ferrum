//! Controllerunabhängiger USB-`EP0`-Enumerator (heap-frei).
//!
//! Führt für jeden verbundenen Root-Port die Standard-Sequenz aus:
//! `Port-Reset` -> `GET_DESCRIPTOR(Device, 8 B)` -> `SET_ADDRESS` (bzw. xHCI-Slot)
//! -> `update_ep0_max_packet` -> `GET_DESCRIPTOR(Device, 18 B)`
//! -> `GET_DESCRIPTOR(Configuration)` -> `GET_DESCRIPTOR(String)`.

use crate::ch9::{
    decode_usb_string_ascii, parse_first_langid, InterfaceClass, SetupPacket, UsbConfigSummary,
    UsbDeviceDescriptor, UsbInterfaceInfo, LANGID_EN_US, MAX_PARSED_INTERFACES,
};
use crate::{
    UsbControllerKind, UsbError, UsbHostController, UsbRouteInfo, UsbSpeed, MAX_HUB_DEPTH,
};
use ferrum_common::HalPlatform;

/// Maximale Anzahl enumerierter Geräte pro Host-Controller-Inventar.
pub const MAX_USB_DEVICES: usize = 32;
/// Maximale Länge eines dekodierten ASCII-Geräte-/Herstellernamens.
pub const MAX_USB_NAME_LEN: usize = 32;

/// Zusammenfassung eines erfolgreich enumerierten USB-Geräts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbDeviceSummary {
    /// 1-basierter Root-Hub-Port.
    pub port: u8,
    /// Zugewiesene USB-Adresse (`1..=127`).
    pub address: u8,
    /// Ausgehandelte Verbindungsgeschwindigkeit.
    pub speed: UsbSpeed,
    /// Hersteller-ID (`VID`).
    pub vendor_id: u16,
    /// Produkt-ID (`PID`/`DID`).
    pub product_id: u16,
    /// Geräteklasse aus Device-Descriptor.
    pub device_class: u8,
    /// Gerätesubklasse aus Device-Descriptor.
    pub device_subclass: u8,
    /// Geräteprotokoll aus Device-Descriptor.
    pub device_protocol: u8,
    /// Ermittelte maximale `EP0`-Paketgröße.
    pub max_packet0: u16,
    /// Aktiver Konfigurationswert (`bConfigurationValue`).
    pub config_value: u8,
    /// Klassifizierte Interface-0-Art.
    pub iface_class: InterfaceClass,
    /// Rohe Interface-0-Klasse.
    pub raw_iface_class: u8,
    /// Rohe Interface-0-Subklasse.
    pub raw_iface_subclass: u8,
    /// Rohes Interface-0-Protokoll.
    pub raw_iface_protocol: u8,
    /// Anzahl Endpoints an Interface 0.
    pub num_endpoints: u8,
    /// Dekodierter Herstellername (ASCII).
    pub manufacturer: [u8; MAX_USB_NAME_LEN],
    /// Länge von [`Self::manufacturer`].
    pub manufacturer_len: usize,
    /// Produktname (ASCII).
    pub product: [u8; MAX_USB_NAME_LEN],
    /// Länge von [`Self::product`].
    pub product_len: usize,
    /// Physischer Pfad (Root-Port, Tiefe, xHCI-Route-String, TT-Hub/Port).
    pub route: UsbRouteInfo,
    /// Alle geparsten Standard-Interfaces (`0..interface_count`).
    pub interfaces: [UsbInterfaceInfo; MAX_PARSED_INTERFACES],
    /// Anzahl gültiger Einträge in [`Self::interfaces`].
    pub interface_count: u8,
    /// Anzahl Downstream-Ports (falls dieses Gerät ein Hub ist).
    pub hub_ports: u8,
}

impl UsbDeviceSummary {
    /// Leerer Platzhalter-Eintrag für statische Arrays.
    pub const fn empty() -> Self {
        Self {
            port: 0,
            address: 0,
            speed: UsbSpeed::Full,
            vendor_id: 0,
            product_id: 0,
            device_class: 0,
            device_subclass: 0,
            device_protocol: 0,
            max_packet0: 8,
            config_value: 0,
            iface_class: InterfaceClass::Other(0),
            raw_iface_class: 0,
            raw_iface_subclass: 0,
            raw_iface_protocol: 0,
            num_endpoints: 0,
            manufacturer: [0; MAX_USB_NAME_LEN],
            manufacturer_len: 0,
            product: [0; MAX_USB_NAME_LEN],
            product_len: 0,
            route: UsbRouteInfo::from_root_port(0),
            interfaces: [UsbInterfaceInfo::empty(); MAX_PARSED_INTERFACES],
            interface_count: 0,
            hub_ports: 0,
        }
    }

    /// Herstellername als `&str` (nur druckbares ASCII garantiert).
    pub fn manufacturer_str(&self) -> &str {
        core::str::from_utf8(&self.manufacturer[..self.manufacturer_len]).unwrap_or("")
    }

    /// Produktname als `&str` (nur druckbares ASCII garantiert).
    pub fn product_str(&self) -> &str {
        core::str::from_utf8(&self.product[..self.product_len]).unwrap_or("")
    }
}

/// Heap-freies Ergebnis einer Root-Port-Enumeration.
#[derive(Debug, Clone, Copy)]
pub struct UsbBusInventory {
    /// Bauart des zugehörigen Host-Controllers.
    pub controller_kind: UsbControllerKind,
    /// Gefundene Geräte (`0..count`).
    devices: [UsbDeviceSummary; MAX_USB_DEVICES],
    /// Anzahl gültiger Einträge in `devices`.
    pub count: usize,
    /// Anzahl Ports, die an einen Companion-Controller übergeben wurden.
    pub companion_handoffs: u8,
    /// Anzahl Ports, bei denen die Enumeration nach Retries fehlschlug.
    pub failed_ports: u8,
    /// Schritt des ersten fehlgeschlagenen Root-Ports (`"rst"` oder `"ep0"`).
    pub last_fail_step: &'static str,
    /// Fehlercode des ersten fehlgeschlagenen Root-Ports.
    pub last_fail_err: Option<UsbError>,
}

impl UsbBusInventory {
    /// Erzeugt ein leeres Inventar für den angegebenen Controller-Typ.
    pub const fn new(controller_kind: UsbControllerKind) -> Self {
        Self {
            controller_kind,
            devices: [UsbDeviceSummary::empty(); MAX_USB_DEVICES],
            count: 0,
            companion_handoffs: 0,
            failed_ports: 0,
            last_fail_step: "",
            last_fail_err: None,
        }
    }

    /// Leert das Inventar in-place ohne großes Stack-Temporary (`UsbBusInventory::new`).
    #[inline]
    pub fn reset(&mut self, controller_kind: UsbControllerKind) {
        self.controller_kind = controller_kind;
        self.count = 0;
        self.companion_handoffs = 0;
        self.failed_ports = 0;
        self.last_fail_step = "";
        self.last_fail_err = None;
    }

    /// Liefert die enumerierten Geräte als Slice.
    pub fn as_slice(&self) -> &[UsbDeviceSummary] {
        &self.devices[..self.count]
    }

    /// Fügt ein Gerät hinzu, solange Platz im Inventar ist.
    pub fn push(&mut self, dev: UsbDeviceSummary) -> bool {
        if self.count >= MAX_USB_DEVICES {
            return false;
        }
        self.devices[self.count] = dev;
        self.count += 1;
        true
    }
}

/// Validiert eine gelesene `EP0`-MaxPacketSize und fällt sonst auf den Speed-Default zurück.
fn sanitize_ep0_max_packet(speed: UsbSpeed, raw: u16) -> u16 {
    match raw {
        8 | 16 | 32 | 64 | 512 => raw,
        _ => speed.default_ep0_max_packet(),
    }
}

/// Wächter für USB-Adresse-`0`-Exklusivität auf klassischen Bussen (`EHCI`/`OHCI`):
/// maximal ein frisch aktivierter Port darf gleichzeitig unadressiert auf Adresse `0`
/// antworten (`[PERF-01]`).
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultAddressZeroGuard {
    active_port: Option<u8>,
}

impl DefaultAddressZeroGuard {
    pub const fn new() -> Self {
        Self { active_port: None }
    }

    /// Reserviert Default-Adresse `0` exklusiv für `port`.
    pub fn acquire(&mut self, port: u8) -> bool {
        if self.active_port.is_some() {
            return false;
        }
        self.active_port = Some(port);
        true
    }

    /// Gibt Default-Adresse `0` nach erfolgreichem `SET_ADDRESS` (oder Fehler) wieder frei.
    pub fn release(&mut self, port: u8) {
        if self.active_port == Some(port) {
            self.active_port = None;
        }
    }

    #[inline]
    pub fn is_busy(&self) -> bool {
        self.active_port.is_some()
    }
}

/// Enumeriert alle verbundenen Root-Ports eines Host-Controllers sowie dahinter
/// liegende USB-Hubs bis [`MAX_HUB_DEPTH`] **strikt iterativ per Breitensuche (BFS)**
/// direkt in `inv` (konstanter Stack-Frame ohne Rekursion).
///
/// Bei `supports_parallel_port_reset()` (`xHCI`) werden verbundene Root-Ports vorab
/// gemeinsam in den Reset geschickt; auf klassischen Controllern (`EHCI`/`OHCI`)
/// schützt [`DefaultAddressZeroGuard`] strikt vor überlappenden Adresse-`0`-Zuständen.
pub fn enumerate_root_ports_into(
    hc: &mut dyn UsbHostController,
    next_addr: &mut u8,
    plat: &mut dyn HalPlatform,
    inv: &mut UsbBusInventory,
) {
    inv.reset(hc.kind());
    if *next_addr > 127 {
        return;
    }
    let ports = hc.port_count().min(32);
    let parallel_reset = hc.supports_parallel_port_reset();
    let mut reset_started = [false; 32];
    let mut connected_mask = 0u32;

    // 0. Alle verbundenen Root-Ports erfassen; auf xHCI Resets parallel anstoßen.
    for port in 1..=ports {
        let status = hc.port_status(port);
        if status.owner_companion {
            inv.companion_handoffs = inv.companion_handoffs.saturating_add(1);
            continue;
        }
        if !status.connected {
            continue;
        }
        connected_mask |= 1u32 << (port - 1);
        if parallel_reset {
            if let Ok(true) = hc.begin_port_reset(port, plat) {
                reset_started[(port - 1) as usize] = true;
            }
        }
    }

    // Kurze gemeinsame Reset-Überlappungsphase (50 ms USB-Spec-Mindestdauer).
    if parallel_reset && reset_started.iter().any(|&s| s) {
        plat.stall_us(50_000);
    }

    let mut addr0_guard = DefaultAddressZeroGuard::new();

    // 1. Alle verbundenen Root-Ports (Depth 0).
    for port in 1..=ports {
        if (connected_mask & (1u32 << (port - 1))) == 0 {
            continue;
        }
        if *next_addr > 127 {
            break;
        }

        let desired_addr = (*next_addr).max(1);
        let mut first_err: Option<(UsbError, &'static str)> = None;
        let mut last_err = UsbError::Timeout;
        let mut enumerated = None;
        let started_async = reset_started[(port - 1) as usize];

        for attempt in 0..2 {
            let acquired = if parallel_reset {
                true
            } else {
                addr0_guard.acquire(port)
            };
            if !acquired {
                last_err = UsbError::TransactionError;
                break;
            }
            let res = enumerate_single_port_diag(
                hc,
                port,
                desired_addr,
                started_async && attempt == 0,
                plat,
            );
            if !parallel_reset {
                addr0_guard.release(port);
            }
            match res {
                Ok(dev) => {
                    enumerated = Some(dev);
                    break;
                }
                Err((UsbError::HandedOffToCompanion, _)) => {
                    inv.companion_handoffs = inv.companion_handoffs.saturating_add(1);
                    last_err = UsbError::HandedOffToCompanion;
                    break;
                }
                Err((err, step)) => {
                    // First-Error-Freeze: Niemals die Primärursache aus Versuch 0 durch einen
                    // Folgefehler verdecken!
                    if first_err.is_none() {
                        first_err = Some((err, step));
                    }
                    last_err = err;
                    plat.stall_us(10_000);
                }
            }
        }

        if let Some(dev) = enumerated {
            if dev.address == desired_addr {
                // Nach Vergabe von Adresse `127` auf Sentinel `128` erhöhen, damit kein
                // nachfolgendes Gerät still erneut Adresse `127` erhält.
                *next_addr = desired_addr.saturating_add(1);
            }
            let _ = inv.push(dev);
        } else if last_err != UsbError::HandedOffToCompanion {
            if inv.last_fail_err.is_none() {
                let (ferr, fstep) = first_err.unwrap_or((last_err, "rst"));
                inv.last_fail_err = Some(ferr);
                inv.last_fail_step = fstep;
            }
            inv.failed_ports = inv.failed_ports.saturating_add(1);
        }
    }

    // 2. Iterative BFS über gefundene Hubs in `inv.devices`.
    let mut scan_idx = 0usize;
    while scan_idx < inv.count && inv.count < MAX_USB_DEVICES && *next_addr <= 127 {
        let (hub_route, hub_addr, hub_speed, hub_mps, is_hub) = {
            let d = &inv.devices[scan_idx];
            (
                d.route,
                d.address,
                d.speed,
                d.max_packet0,
                d.device_class == 0x09 || d.iface_class == InterfaceClass::Hub,
            )
        };
        let hub_slot = if hc.kind() == UsbControllerKind::Xhci {
            hub_addr
        } else {
            0
        };
        let cur_idx = scan_idx;
        scan_idx += 1;

        if !is_hub || hub_route.depth >= MAX_HUB_DEPTH {
            continue;
        }

        let Ok(hub_desc) =
            crate::hub::init_hub_and_power_ports(hc, hub_route, hub_addr, hub_speed, hub_mps, plat)
        else {
            continue;
        };

        let port_limit = hub_desc.num_ports.min(15);
        inv.devices[cur_idx].hub_ports = port_limit;

        for hub_port in 1..=port_limit {
            if inv.count >= MAX_USB_DEVICES || *next_addr > 127 {
                break;
            }
            let Ok(Some(child_speed)) = crate::hub::reset_hub_port_if_connected(
                hc, hub_route, hub_addr, hub_speed, hub_mps, hub_port, plat,
            ) else {
                continue;
            };
            let Some(child_route) =
                hub_route.child_route(hub_addr, hub_slot, hub_speed, hub_port, child_speed)
            else {
                continue;
            };

            let desired_addr = (*next_addr).max(1);
            let mut enumerated = None;
            for _attempt in 0..2 {
                match enumerate_device_at_route(hc, child_route, child_speed, desired_addr, plat) {
                    Ok(dev) => {
                        enumerated = Some(dev);
                        break;
                    }
                    Err(_) => {
                        plat.stall_us(10_000);
                    }
                }
            }

            if let Some(dev) = enumerated {
                if dev.address == desired_addr {
                    *next_addr = desired_addr.saturating_add(1);
                }
                let _ = inv.push(dev);
            } else {
                inv.failed_ports = inv.failed_ports.saturating_add(1);
            }
        }
    }
}

/// Enumeriert alle verbundenen Root-Ports eines Host-Controllers.
///
/// `next_addr` wird über mehrere Controller hinweg im Bereich `1..=127` hochgezählt;
/// nach Vergabe von Adresse `127` steigt er auf den Sentinel `128`, woraufhin weitere
/// Port- und Hub-Enumerationen ohne Adress-Kollision sauber abbrechen.
pub fn enumerate_root_ports(
    hc: &mut dyn UsbHostController,
    next_addr: &mut u8,
    plat: &mut dyn HalPlatform,
) -> UsbBusInventory {
    let mut inv = UsbBusInventory::new(hc.kind());
    enumerate_root_ports_into(hc, next_addr, plat, &mut inv);
    inv
}

fn enumerate_single_port_diag(
    hc: &mut dyn UsbHostController,
    port: u8,
    desired_addr: u8,
    reset_already_started: bool,
    plat: &mut dyn HalPlatform,
) -> Result<UsbDeviceSummary, (UsbError, &'static str)> {
    let speed = if reset_already_started {
        hc.complete_port_reset(port, plat)
    } else {
        hc.reset_and_enable_port(port, plat)
    }
    .map_err(|e| (e, "rst"))?;
    let route = UsbRouteInfo::from_root_port(port);
    enumerate_device_at_route(hc, route, speed, desired_addr, plat).map_err(|e| (e, "ep0"))
}

#[inline(never)]
fn enumerate_device_at_route(
    hc: &mut dyn UsbHostController,
    route: UsbRouteInfo,
    speed: UsbSpeed,
    desired_addr: u8,
    plat: &mut dyn HalPlatform,
) -> Result<UsbDeviceSummary, UsbError> {
    let mut max_packet0 = speed.default_ep0_max_packet();

    // Bei xHCI wird die Adresse über Enable Slot + Address Device bereits vor dem
    // ersten Descriptor-Transfer vergeben; bei EHCI/OHCI liefert der Hook `None`.
    let hw_assigned =
        hc.assign_hardware_address_routed(route, speed, desired_addr, max_packet0, plat)?;
    let mut dev_addr = hw_assigned.unwrap_or(0);

    // 1. Erste 8 Bytes des Device-Descriptors lesen, um `bMaxPacketSize0` zu bestimmen.
    let mut buf8 = [0u8; 8];
    let n8 = hc.control_transfer_routed(
        route,
        dev_addr,
        speed,
        max_packet0,
        SetupPacket::get_device_descriptor(8),
        &mut buf8,
        true,
        plat,
    )?;
    if n8 < 8 {
        return Err(UsbError::ProtocolError);
    }
    if let Some(parsed_mps) = UsbDeviceDescriptor::parse_max_packet0(&buf8) {
        max_packet0 = sanitize_ep0_max_packet(speed, parsed_mps);
    }

    // 2. Klassische Controller (EHCI/OHCI): jetzt per SET_ADDRESS umschalten + 2 ms Settle.
    if hw_assigned.is_none() {
        let mut empty = [];
        hc.control_transfer_routed(
            route,
            0,
            speed,
            max_packet0,
            SetupPacket::set_address(desired_addr),
            &mut empty,
            false,
            plat,
        )?;
        plat.stall_us(2_000);
        dev_addr = desired_addr;
    }

    // 3. Echte EP0-MaxPacketSize beim Controller aktualisieren (bei xHCI: Evaluate Context).
    hc.update_ep0_max_packet(dev_addr, max_packet0, plat)?;

    // 4. Vollständigen 18-Byte-Device-Descriptor lesen.
    let mut buf18 = [0u8; 18];
    let n18 = hc.control_transfer_routed(
        route,
        dev_addr,
        speed,
        max_packet0,
        SetupPacket::get_device_descriptor(18),
        &mut buf18,
        true,
        plat,
    )?;
    let dev_desc = UsbDeviceDescriptor::parse(&buf18[..n18]).ok_or(UsbError::ProtocolError)?;
    max_packet0 = sanitize_ep0_max_packet(speed, dev_desc.max_packet0);

    let mut summary = UsbDeviceSummary::empty();
    summary.port = route.root_port;
    summary.route = route;
    summary.address = dev_addr;
    summary.speed = speed;
    summary.vendor_id = dev_desc.vendor_id;
    summary.product_id = dev_desc.product_id;
    summary.device_class = dev_desc.device_class;
    summary.device_subclass = dev_desc.device_subclass;
    summary.device_protocol = dev_desc.device_protocol;
    summary.max_packet0 = max_packet0;

    // 5. Configuration-Descriptor lesen (zuerst 9-Byte-Header, dann wTotalLength bis 255 B).
    let mut cfg_buf = [0u8; 255];
    if let Ok(n_hdr) = hc.control_transfer_routed(
        route,
        dev_addr,
        speed,
        max_packet0,
        SetupPacket::get_config_descriptor(0, 9),
        &mut cfg_buf[..9],
        true,
        plat,
    ) {
        if let Some(hdr) = UsbConfigSummary::parse(&cfg_buf[..n_hdr]) {
            let fetch_len = (hdr.total_length as usize).clamp(9, cfg_buf.len());
            let parsed = if fetch_len > 9 {
                match hc.control_transfer_routed(
                    route,
                    dev_addr,
                    speed,
                    max_packet0,
                    SetupPacket::get_config_descriptor(0, fetch_len as u16),
                    &mut cfg_buf[..fetch_len],
                    true,
                    plat,
                ) {
                    Ok(n_full) => UsbConfigSummary::parse(&cfg_buf[..n_full]).unwrap_or(hdr),
                    Err(_) => hdr,
                }
            } else {
                hdr
            };
            summary.config_value = parsed.configuration_value;
            summary.iface_class = parsed.class_kind;
            summary.raw_iface_class = parsed.iface_class;
            summary.raw_iface_subclass = parsed.iface_subclass;
            summary.raw_iface_protocol = parsed.iface_protocol;
            summary.num_endpoints = parsed.num_endpoints;
            summary.interfaces = parsed.interfaces;
            summary.interface_count = parsed.interface_count;
        }
    }

    // 6. Optionale String-Deskriptoren (`[PERF-01]`):
    // Beim Boot nur für HID- und Massenspeicher-Geräte sofort abfragen; Hubs und sonstige
    // Klassen überspringen den UTF-16-Transfer (`UsbDeviceSummary` speichert keine
    // String-Indizes und `usb-drv::format_lsusb` arbeitet rein lesend auf `inventory`).
    let fetch_strings_now = matches!(
        summary.iface_class,
        InterfaceClass::HidKeyboard | InterfaceClass::MassStorageBot
    ) || summary.interfaces[..summary.interface_count as usize]
        .iter()
        .any(|i| {
            matches!(
                i.class_kind,
                InterfaceClass::HidKeyboard | InterfaceClass::MassStorageBot
            )
        });
    if fetch_strings_now && (dev_desc.i_manufacturer != 0 || dev_desc.i_product != 0) {
        let mut lang_buf = [0u8; 16];
        let langid = hc
            .control_transfer_routed(
                route,
                dev_addr,
                speed,
                max_packet0,
                SetupPacket::get_string_descriptor(0, 0, lang_buf.len() as u16),
                &mut lang_buf,
                true,
                plat,
            )
            .ok()
            .and_then(|n| parse_first_langid(&lang_buf[..n]))
            .unwrap_or(LANGID_EN_US);

        if dev_desc.i_manufacturer != 0 {
            let mut str_buf = [0u8; 66];
            if let Ok(n) = hc.control_transfer_routed(
                route,
                dev_addr,
                speed,
                max_packet0,
                SetupPacket::get_string_descriptor(
                    dev_desc.i_manufacturer,
                    langid,
                    str_buf.len() as u16,
                ),
                &mut str_buf,
                true,
                plat,
            ) {
                summary.manufacturer_len =
                    decode_usb_string_ascii(&str_buf[..n], &mut summary.manufacturer);
            }
        }

        if dev_desc.i_product != 0 {
            let mut str_buf = [0u8; 66];
            if let Ok(n) = hc.control_transfer_routed(
                route,
                dev_addr,
                speed,
                max_packet0,
                SetupPacket::get_string_descriptor(
                    dev_desc.i_product,
                    langid,
                    str_buf.len() as u16,
                ),
                &mut str_buf,
                true,
                plat,
            ) {
                summary.product_len = decode_usb_string_ascii(&str_buf[..n], &mut summary.product);
            }
        }
    }

    // 7. Verbindliches SET_CONFIGURATION(config_value) + 2 ms Settle-Zeit.
    if summary.config_value != 0 {
        let mut empty = [];
        let _ = hc.control_transfer_routed(
            route,
            dev_addr,
            speed,
            max_packet0,
            SetupPacket::set_configuration(summary.config_value),
            &mut empty,
            false,
            plat,
        );
        plat.stall_us(2_000);
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ch9::{DESC_CONFIGURATION, DESC_DEVICE, DESC_INTERFACE, DESC_STRING};
    use crate::UsbPortStatus;

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    struct MockHc {
        kind: UsbControllerKind,
        use_hw_addr: bool,
        port1_stall_once: bool,
        last_evaluated_mps: u16,
        assigned_addrs: [u8; 4],
    }

    impl UsbHostController for MockHc {
        fn kind(&self) -> UsbControllerKind {
            self.kind
        }

        fn port_count(&self) -> u8 {
            3
        }

        fn port_status(&self, port: u8) -> UsbPortStatus {
            match port {
                1 | 2 | 3 => UsbPortStatus {
                    connected: true,
                    powered: true,
                    ..UsbPortStatus::default()
                },
                _ => UsbPortStatus::default(),
            }
        }

        fn reset_and_enable_port(
            &mut self,
            port: u8,
            _plat: &mut dyn HalPlatform,
        ) -> Result<UsbSpeed, UsbError> {
            match port {
                1 => Ok(UsbSpeed::High),
                2 => Err(UsbError::HandedOffToCompanion),
                3 => Ok(UsbSpeed::Full),
                _ => Err(UsbError::InvalidPort),
            }
        }

        fn assign_hardware_address(
            &mut self,
            port: u8,
            _speed: UsbSpeed,
            desired_addr: u8,
            _max_packet0: u16,
            _plat: &mut dyn HalPlatform,
        ) -> Result<Option<u8>, UsbError> {
            if self.use_hw_addr {
                let slot = desired_addr + 10;
                self.assigned_addrs[port as usize] = slot;
                Ok(Some(slot))
            } else {
                Ok(None)
            }
        }

        fn update_ep0_max_packet(
            &mut self,
            _dev_addr: u8,
            max_packet0: u16,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), UsbError> {
            self.last_evaluated_mps = max_packet0;
            Ok(())
        }

        fn control_transfer(
            &mut self,
            port: u8,
            dev_addr: u8,
            _speed: UsbSpeed,
            _max_packet0: u16,
            setup: SetupPacket,
            data: &mut [u8],
            direction_in: bool,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            if port == 1
                && self.port1_stall_once
                && setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR
            {
                self.port1_stall_once = false;
                return Err(UsbError::Stall);
            }
            if !direction_in && setup.b_request == crate::ch9::REQ_SET_ADDRESS {
                self.assigned_addrs[port as usize] = setup.w_value as u8;
                return Ok(0);
            }
            if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR {
                let dtype = (setup.w_value >> 8) as u8;
                let idx = (setup.w_value & 0xFF) as u8;
                match dtype {
                    DESC_DEVICE => {
                        let (vid, pid, mps) = if port == 1 {
                            (0x8087, 0x0024, 64)
                        } else {
                            (0x05AC, 0x025A, 8)
                        };
                        let desc: [u8; 18] = [
                            18,
                            DESC_DEVICE,
                            0x00,
                            0x02,
                            0,
                            0,
                            0,
                            mps,
                            vid as u8,
                            (vid >> 8) as u8,
                            pid as u8,
                            (pid >> 8) as u8,
                            0,
                            1,
                            1,
                            2,
                            0,
                            1,
                        ];
                        let n = data.len().min(desc.len());
                        data[..n].copy_from_slice(&desc[..n]);
                        let _ = dev_addr;
                        return Ok(n);
                    }
                    DESC_CONFIGURATION => {
                        let cfg: [u8; 18] = if port == 1 {
                            [
                                9,
                                DESC_CONFIGURATION,
                                18,
                                0,
                                1,
                                1,
                                0,
                                0xE0,
                                0,
                                9,
                                DESC_INTERFACE,
                                0,
                                0,
                                1,
                                0x09,
                                0x00,
                                0x00,
                                0,
                            ]
                        } else {
                            [
                                9,
                                DESC_CONFIGURATION,
                                18,
                                0,
                                2,
                                1,
                                0,
                                0xA0,
                                50,
                                9,
                                DESC_INTERFACE,
                                0,
                                0,
                                1,
                                0x03,
                                0x01,
                                0x01,
                                0,
                            ]
                        };
                        let n = data.len().min(cfg.len());
                        data[..n].copy_from_slice(&cfg[..n]);
                        return Ok(n);
                    }
                    DESC_STRING => {
                        let src: &[u8] = match idx {
                            0 => &[4, DESC_STRING, 0x09, 0x04],
                            1 => &[12, DESC_STRING, b'A', 0, b'p', 0, b'p', 0, b'l', 0, b'e', 0],
                            2 => &[10, DESC_STRING, b'K', 0, b'e', 0, b'y', 0, b'b', 0],
                            _ => return Err(UsbError::Stall),
                        };
                        let n = data.len().min(src.len());
                        data[..n].copy_from_slice(&src[..n]);
                        return Ok(n);
                    }
                    _ => {}
                }
            }
            Err(UsbError::ProtocolError)
        }

        fn ack_interrupts(&mut self) -> u32 {
            0
        }
    }

    #[test]
    fn full_ep0_enumeration_assigns_addresses_and_recovers_on_stall() {
        let mut plat = DummyPlat;
        let mut hc = MockHc {
            kind: UsbControllerKind::Ehci,
            use_hw_addr: false,
            port1_stall_once: true,
            last_evaluated_mps: 0,
            assigned_addrs: [0; 4],
        };
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);

        assert_eq!(inv.count, 2);
        assert_eq!(inv.companion_handoffs, 1);
        assert_eq!(inv.failed_ports, 0);
        assert_eq!(next_addr, 3);

        let d0 = inv.as_slice()[0];
        assert_eq!(d0.port, 1);
        assert_eq!(d0.address, 1);
        assert_eq!(d0.vendor_id, 0x8087);
        assert_eq!(d0.iface_class, InterfaceClass::Hub);
        // `[PERF-01]`: Hubs und Nicht-HID/Nicht-Storage-Klassen überspringen UTF-16-Strings
        // beim Boot (`UsbDeviceSummary` speichert keine String-Indizes für späteres Nachladen).
        assert_eq!(d0.manufacturer_str(), "");
        assert_eq!(d0.product_str(), "");

        let d1 = inv.as_slice()[1];
        assert_eq!(d1.port, 3);
        assert_eq!(d1.address, 2);
        assert_eq!(d1.vendor_id, 0x05AC);
        assert_eq!(d1.iface_class, InterfaceClass::HidKeyboard);
        assert_eq!(d1.manufacturer_str(), "Apple");
        assert_eq!(d1.product_str(), "Keyb");
        assert_eq!(hc.last_evaluated_mps, 8);
    }

    #[test]
    fn xhci_hardware_slot_assignment_skips_set_address() {
        let mut plat = DummyPlat;
        let mut hc = MockHc {
            kind: UsbControllerKind::Xhci,
            use_hw_addr: true,
            port1_stall_once: false,
            last_evaluated_mps: 0,
            assigned_addrs: [0; 4],
        };
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);
        assert_eq!(inv.count, 2);
        assert_eq!(inv.as_slice()[0].address, 11);
        assert_eq!(inv.as_slice()[1].address, 11);
    }

    #[test]
    fn bfs_enumerates_3_tier_hub_tree_without_recursion() {
        use crate::ch9::{
            DESC_HUB, REQ_CLEAR_FEATURE, REQ_GET_STATUS, REQ_SET_CONFIGURATION, REQ_SET_FEATURE,
        };
        use crate::hub::{
            HUB_FEATURE_PORT_POWER, HUB_FEATURE_PORT_RESET, HUB_PORT_CHANGE_RESET,
            HUB_PORT_STATUS_CONNECTION, HUB_PORT_STATUS_HIGH_SPEED, HUB_PORT_STATUS_LOW_SPEED,
            HUB_PORT_STATUS_POWER,
        };

        struct TreeHc {
            set_config_count: usize,
            port_power_count: usize,
            port_reset_count: usize,
            dev_kind_by_addr: [u8; 16], // 1=Hub1(HS), 2=Hub2(HS), 3=Kbd(FS), 4=Mouse(LS)
        }

        impl TreeHc {
            fn kind_for_route(route: UsbRouteInfo) -> u8 {
                match (route.depth, route.parent_hub_addr, route.parent_hub_port) {
                    (0, 0, 0) => 1, // Hub1 an Root P1
                    (1, _, 3) => 2, // Hub2 an Hub1 P3
                    (2, _, 1) => 3, // Keyboard an Hub2 P1
                    (2, _, 2) => 4, // Mouse an Hub2 P2
                    _ => 0,
                }
            }
        }

        impl UsbHostController for TreeHc {
            fn kind(&self) -> UsbControllerKind {
                UsbControllerKind::Ehci
            }

            fn port_count(&self) -> u8 {
                1
            }

            fn port_status(&self, port: u8) -> UsbPortStatus {
                if port == 1 {
                    UsbPortStatus {
                        connected: true,
                        powered: true,
                        ..UsbPortStatus::default()
                    }
                } else {
                    UsbPortStatus::default()
                }
            }

            fn reset_and_enable_port(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                if port == 1 {
                    Ok(UsbSpeed::High)
                } else {
                    Err(UsbError::InvalidPort)
                }
            }

            fn control_transfer(
                &mut self,
                _port: u8,
                _dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                _setup: SetupPacket,
                _data: &mut [u8],
                _direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                Err(UsbError::ProtocolError)
            }

            fn control_transfer_routed(
                &mut self,
                route: UsbRouteInfo,
                dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                setup: SetupPacket,
                data: &mut [u8],
                direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                let kind = if dev_addr == 0 {
                    Self::kind_for_route(route)
                } else {
                    self.dev_kind_by_addr[dev_addr as usize]
                };

                if !direction_in {
                    match setup.b_request {
                        crate::ch9::REQ_SET_ADDRESS => {
                            let new_addr = setup.w_value as usize;
                            self.dev_kind_by_addr[new_addr] = Self::kind_for_route(route);
                            return Ok(0);
                        }
                        REQ_SET_CONFIGURATION => {
                            self.set_config_count += 1;
                            return Ok(0);
                        }
                        REQ_SET_FEATURE => {
                            if setup.w_value == HUB_FEATURE_PORT_POWER {
                                self.port_power_count += 1;
                            } else if setup.w_value == HUB_FEATURE_PORT_RESET {
                                self.port_reset_count += 1;
                            }
                            return Ok(0);
                        }
                        REQ_CLEAR_FEATURE => return Ok(0),
                        _ => return Ok(0),
                    }
                }

                // Class-Requests (Hub)
                if (setup.bm_request_type & crate::ch9::BM_TYPE_CLASS) != 0 {
                    if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR
                        && (setup.w_value >> 8) as u8 == DESC_HUB
                    {
                        let ports = if kind == 1 { 3 } else { 2 };
                        let hub_desc = [9, DESC_HUB, ports, 0x09, 0x00, 10, 0, 0, 0];
                        let n = data.len().min(hub_desc.len());
                        data[..n].copy_from_slice(&hub_desc[..n]);
                        return Ok(n);
                    }
                    if setup.b_request == REQ_GET_STATUS {
                        let port = setup.w_index as u8;
                        let st: u16 = match (kind, port) {
                            (1, 3) => {
                                HUB_PORT_STATUS_CONNECTION
                                    | HUB_PORT_STATUS_POWER
                                    | HUB_PORT_STATUS_HIGH_SPEED
                            }
                            (2, 1) => HUB_PORT_STATUS_CONNECTION | HUB_PORT_STATUS_POWER,
                            (2, 2) => {
                                HUB_PORT_STATUS_CONNECTION
                                    | HUB_PORT_STATUS_POWER
                                    | HUB_PORT_STATUS_LOW_SPEED
                            }
                            _ => HUB_PORT_STATUS_POWER,
                        };
                        let ch: u16 = HUB_PORT_CHANGE_RESET;
                        let bytes = [st as u8, (st >> 8) as u8, ch as u8, (ch >> 8) as u8];
                        let n = data.len().min(4);
                        data[..n].copy_from_slice(&bytes[..n]);
                        return Ok(n);
                    }
                }

                // Standard-Deskriptoren
                if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR {
                    let dtype = (setup.w_value >> 8) as u8;
                    if dtype == DESC_DEVICE {
                        let (cls, vid, pid, mps) = match kind {
                            1 => (0x09u8, 0x8087u16, 0x0024u16, 64u8),
                            2 => (0x09u8, 0x0424u16, 0x2513u16, 64u8),
                            3 => (0x00u8, 0x05ACu16, 0x025Au16, 8u8),
                            _ => (0x00u8, 0x05ACu16, 0x0304u16, 8u8),
                        };
                        let desc = [
                            18,
                            DESC_DEVICE,
                            0x00,
                            0x02,
                            cls,
                            0,
                            0,
                            mps,
                            vid as u8,
                            (vid >> 8) as u8,
                            pid as u8,
                            (pid >> 8) as u8,
                            0,
                            1,
                            0,
                            0,
                            0,
                            1,
                        ];
                        let n = data.len().min(desc.len());
                        data[..n].copy_from_slice(&desc[..n]);
                        return Ok(n);
                    }
                    if dtype == DESC_CONFIGURATION {
                        let (icls, isub, iproto) = match kind {
                            1 | 2 => (0x09u8, 0x00u8, 0x00u8),
                            3 => (0x03u8, 0x01u8, 0x01u8),
                            _ => (0x03u8, 0x01u8, 0x02u8),
                        };
                        let cfg = [
                            9,
                            DESC_CONFIGURATION,
                            18,
                            0,
                            1,
                            1,
                            0,
                            0xA0,
                            50,
                            9,
                            DESC_INTERFACE,
                            0,
                            0,
                            1,
                            icls,
                            isub,
                            iproto,
                            0,
                        ];
                        let n = data.len().min(cfg.len());
                        data[..n].copy_from_slice(&cfg[..n]);
                        return Ok(n);
                    }
                }
                Err(UsbError::ProtocolError)
            }

            fn ack_interrupts(&mut self) -> u32 {
                0
            }
        }

        let mut plat = DummyPlat;
        let mut hc = TreeHc {
            set_config_count: 0,
            port_power_count: 0,
            port_reset_count: 0,
            dev_kind_by_addr: [0; 16],
        };
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);

        assert_eq!(inv.count, 4);
        assert_eq!(inv.failed_ports, 0);
        assert_eq!(hc.set_config_count, 4);
        assert_eq!(hc.port_power_count, 5); // Hub1: 3 Ports, Hub2: 2 Ports
        assert_eq!(hc.port_reset_count, 3); // Hub2, Keyboard, Mouse

        let devs = inv.as_slice();
        assert_eq!(devs[0].vendor_id, 0x8087);
        assert_eq!(devs[0].route.depth, 0);
        assert_eq!(devs[0].hub_ports, 3);

        assert_eq!(devs[1].vendor_id, 0x0424);
        assert_eq!(devs[1].route.depth, 1);
        assert_eq!(devs[1].route.route_string, 0x0003);
        assert_eq!(devs[1].hub_ports, 2);

        assert_eq!(devs[2].iface_class, InterfaceClass::HidKeyboard);
        assert_eq!(devs[2].route.depth, 2);
        assert_eq!(devs[2].route.route_string, 0x0013);
        assert_eq!(devs[2].route.tt_hub_addr, devs[1].address);
        assert_eq!(devs[2].route.tt_port, 1);

        assert_eq!(devs[3].speed, UsbSpeed::Low);
        assert_eq!(devs[3].route.depth, 2);
        assert_eq!(devs[3].route.route_string, 0x0023);
        assert_eq!(devs[3].route.tt_hub_addr, devs[1].address);
        assert_eq!(devs[3].route.tt_port, 2);
    }

    #[test]
    fn first_error_freeze_preserves_attempt0_root_cause_across_retry() {
        // Simuliert exakt den A1278-Fall: Versuch 0 schafft Port-Reset, bricht bei EP0 mit
        // `ControllerHalted` ab; Versuch 1 scheitert danach bereits im Port-Reset mit `Timeout`.
        struct HaltingOnEp0Hc {
            halted: bool,
        }
        impl UsbHostController for HaltingOnEp0Hc {
            fn kind(&self) -> UsbControllerKind {
                UsbControllerKind::Ehci
            }
            fn port_count(&self) -> u8 {
                1
            }
            fn port_status(&self, _port: u8) -> UsbPortStatus {
                UsbPortStatus {
                    connected: true,
                    powered: true,
                    ..UsbPortStatus::default()
                }
            }
            fn reset_and_enable_port(
                &mut self,
                _port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                if self.halted {
                    Err(UsbError::Timeout)
                } else {
                    Ok(UsbSpeed::High)
                }
            }
            fn control_transfer(
                &mut self,
                _port: u8,
                _dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                _setup: SetupPacket,
                _data: &mut [u8],
                _direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                self.halted = true;
                Err(UsbError::ControllerHalted)
            }
            fn ack_interrupts(&mut self) -> u32 {
                0
            }
        }

        let mut plat = DummyPlat;
        let mut hc = HaltingOnEp0Hc { halted: false };
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);

        assert_eq!(inv.count, 0);
        assert_eq!(inv.failed_ports, 1);
        assert_eq!(inv.last_fail_step, "ep0");
        assert_eq!(inv.last_fail_err, Some(UsbError::ControllerHalted));
    }

    #[test]
    fn parallel_port_reset_never_overlaps_default_address_zero_on_ehci() {
        // Multi-Port-Mock-EHCI: zählt exakt, wie viele Ports gleichzeitig im `Enabled`-Zustand
        // ohne vergebenes `SET_ADDRESS` auf Default-Adresse `0` stehen.
        struct Addr0TrackingEhci {
            addr0_mask: u8,
            max_concurrent_addr0: u32,
            dev_desc_calls: u32,
        }
        impl UsbHostController for Addr0TrackingEhci {
            fn kind(&self) -> UsbControllerKind {
                UsbControllerKind::Ehci
            }
            fn port_count(&self) -> u8 {
                3
            }
            fn port_status(&self, _port: u8) -> UsbPortStatus {
                UsbPortStatus {
                    connected: true,
                    powered: true,
                    ..UsbPortStatus::default()
                }
            }
            fn reset_and_enable_port(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                self.addr0_mask |= 1u8 << (port - 1);
                let active = self.addr0_mask.count_ones();
                self.max_concurrent_addr0 = self.max_concurrent_addr0.max(active);
                assert!(
                    active <= 1,
                    "USB-Adresse-0-Kollision: mask={:#b}",
                    self.addr0_mask
                );
                Ok(UsbSpeed::High)
            }
            fn control_transfer(
                &mut self,
                port: u8,
                dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                setup: SetupPacket,
                data: &mut [u8],
                _direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                // SET_ADDRESS = bRequest 5, bmRequestType 0x00
                if setup.b_request == 0x05 && dev_addr == 0 {
                    self.addr0_mask &= !(1u8 << (port - 1));
                    return Ok(0);
                }
                // GET_DESCRIPTOR(Device)
                if setup.b_request == 0x06 && (setup.w_value >> 8) as u8 == DESC_DEVICE {
                    self.dev_desc_calls += 1;
                    let dev: [u8; 18] = [
                        18,
                        DESC_DEVICE,
                        0x00,
                        0x02,
                        0x00,
                        0x00,
                        0x00,
                        64,
                        0x34,
                        0x12,
                        port,
                        0x00,
                        0x00,
                        0x01,
                        0,
                        0,
                        0,
                        1,
                    ];
                    let n = data.len().min(dev.len());
                    data[..n].copy_from_slice(&dev[..n]);
                    return Ok(n);
                }
                // GET_DESCRIPTOR(Config)
                if setup.b_request == 0x06 && (setup.w_value >> 8) as u8 == DESC_CONFIGURATION {
                    let cfg: [u8; 18] = [
                        9,
                        DESC_CONFIGURATION,
                        18,
                        0,
                        1,
                        1,
                        0,
                        0x80,
                        50,
                        9,
                        DESC_INTERFACE,
                        0,
                        0,
                        1,
                        0x03,
                        0x01,
                        0x01,
                        0,
                    ];
                    let n = data.len().min(cfg.len());
                    data[..n].copy_from_slice(&cfg[..n]);
                    return Ok(n);
                }
                Ok(0)
            }
            fn ack_interrupts(&mut self) -> u32 {
                0
            }
        }

        let mut plat = DummyPlat;
        let mut hc = Addr0TrackingEhci {
            addr0_mask: 0,
            max_concurrent_addr0: 0,
            dev_desc_calls: 0,
        };
        assert!(!hc.supports_parallel_port_reset());
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);
        assert_eq!(inv.count, 3);
        assert_eq!(hc.max_concurrent_addr0, 1);
        assert_eq!(hc.addr0_mask, 0);
    }

    #[test]
    fn next_addr_saturation_stops_enumeration_at_128_without_colliding_127() {
        struct SaturationHc {
            ports: u8,
            hub_on_port1: bool,
            reset_calls: [u32; 4],
            set_addr_calls: [u32; 4],
        }

        impl UsbHostController for SaturationHc {
            fn kind(&self) -> UsbControllerKind {
                UsbControllerKind::Ehci
            }

            fn port_count(&self) -> u8 {
                self.ports
            }

            fn port_status(&self, port: u8) -> UsbPortStatus {
                if port >= 1 && port <= self.ports {
                    UsbPortStatus {
                        connected: true,
                        powered: true,
                        ..UsbPortStatus::default()
                    }
                } else {
                    UsbPortStatus::default()
                }
            }

            fn reset_and_enable_port(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                self.reset_calls[port as usize] += 1;
                Ok(UsbSpeed::High)
            }

            fn control_transfer(
                &mut self,
                port: u8,
                _dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                setup: SetupPacket,
                data: &mut [u8],
                direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                self.control_transfer_routed(
                    UsbRouteInfo::from_root_port(port),
                    _dev_addr,
                    UsbSpeed::High,
                    64,
                    setup,
                    data,
                    direction_in,
                    &mut DummyPlat,
                )
            }

            fn control_transfer_routed(
                &mut self,
                route: UsbRouteInfo,
                _dev_addr: u8,
                _speed: UsbSpeed,
                _max_packet0: u16,
                setup: SetupPacket,
                data: &mut [u8],
                direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                use crate::ch9::{
                    DESC_HUB, REQ_CLEAR_FEATURE, REQ_GET_STATUS, REQ_SET_CONFIGURATION,
                    REQ_SET_FEATURE,
                };
                use crate::hub::{
                    HUB_PORT_CHANGE_RESET, HUB_PORT_STATUS_CONNECTION, HUB_PORT_STATUS_HIGH_SPEED,
                    HUB_PORT_STATUS_POWER,
                };

                if !direction_in {
                    if setup.b_request == crate::ch9::REQ_SET_ADDRESS && route.depth == 0 {
                        self.set_addr_calls[route.root_port as usize] += 1;
                    }
                    if matches!(
                        setup.b_request,
                        crate::ch9::REQ_SET_ADDRESS
                            | REQ_SET_CONFIGURATION
                            | REQ_SET_FEATURE
                            | REQ_CLEAR_FEATURE
                    ) {
                        return Ok(0);
                    }
                }

                if (setup.bm_request_type & crate::ch9::BM_TYPE_CLASS) != 0 {
                    if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR
                        && (setup.w_value >> 8) as u8 == DESC_HUB
                    {
                        let hub_desc = [9, DESC_HUB, 2, 0x09, 0x00, 10, 0, 0, 0];
                        let n = data.len().min(hub_desc.len());
                        data[..n].copy_from_slice(&hub_desc[..n]);
                        return Ok(n);
                    }
                    if setup.b_request == REQ_GET_STATUS {
                        let st = HUB_PORT_STATUS_CONNECTION
                            | HUB_PORT_STATUS_POWER
                            | HUB_PORT_STATUS_HIGH_SPEED;
                        let ch = HUB_PORT_CHANGE_RESET;
                        let bytes = [st as u8, (st >> 8) as u8, ch as u8, (ch >> 8) as u8];
                        let n = data.len().min(4);
                        data[..n].copy_from_slice(&bytes[..n]);
                        return Ok(n);
                    }
                }

                if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR {
                    let dtype = (setup.w_value >> 8) as u8;
                    if dtype == DESC_DEVICE {
                        let is_hub = self.hub_on_port1 && route.depth == 0;
                        let dev_cls = if is_hub { 0x09 } else { 0x00 };
                        let dev: [u8; 18] = [
                            18,
                            DESC_DEVICE,
                            0x00,
                            0x02,
                            dev_cls,
                            0,
                            0,
                            64,
                            0x34,
                            0x12,
                            route.root_port,
                            route.parent_hub_port,
                            0,
                            1,
                            0,
                            0,
                            0,
                            1,
                        ];
                        let n = data.len().min(dev.len());
                        data[..n].copy_from_slice(&dev[..n]);
                        return Ok(n);
                    }
                    if dtype == DESC_CONFIGURATION {
                        let (icls, isub, iproto) = if self.hub_on_port1 && route.depth == 0 {
                            (0x09, 0x00, 0x00)
                        } else {
                            (0x03, 0x01, 0x01)
                        };
                        let cfg: [u8; 18] = [
                            9,
                            DESC_CONFIGURATION,
                            18,
                            0,
                            1,
                            1,
                            0,
                            0x80,
                            50,
                            9,
                            DESC_INTERFACE,
                            0,
                            0,
                            1,
                            icls,
                            isub,
                            iproto,
                            0,
                        ];
                        let n = data.len().min(cfg.len());
                        data[..n].copy_from_slice(&cfg[..n]);
                        return Ok(n);
                    }
                }
                Err(UsbError::ProtocolError)
            }

            fn ack_interrupts(&mut self) -> u32 {
                0
            }
        }

        // 1. Root-Port-Sättigung: Start bei 126 -> P1 bekommt 126, P2 bekommt 127,
        //    next_addr steigt auf Sentinel 128, P3 wird sauber ausgelassen.
        let mut plat = DummyPlat;
        let mut hc = SaturationHc {
            ports: 3,
            hub_on_port1: false,
            reset_calls: [0; 4],
            set_addr_calls: [0; 4],
        };
        let mut next_addr = 126u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);
        assert_eq!(inv.count, 2);
        assert_eq!(inv.failed_ports, 0);
        assert_eq!(next_addr, 128);
        assert_eq!(inv.as_slice()[0].address, 126);
        assert_eq!(inv.as_slice()[1].address, 127);
        assert_eq!(hc.reset_calls[3], 0);
        assert_eq!(hc.set_addr_calls[3], 0);

        // 2. Folgeaufruf mit Sentinel `next_addr == 128` bricht sofort ab, ohne Ports anzufassen.
        let mut hc2 = SaturationHc {
            ports: 2,
            hub_on_port1: false,
            reset_calls: [0; 4],
            set_addr_calls: [0; 4],
        };
        let inv2 = enumerate_root_ports(&mut hc2, &mut next_addr, &mut plat);
        assert_eq!(inv2.count, 0);
        assert_eq!(inv2.failed_ports, 0);
        assert_eq!(next_addr, 128);
        assert_eq!(hc2.reset_calls, [0; 4]);
        assert_eq!(hc2.set_addr_calls, [0; 4]);

        // 3. Hub-BFS-Sättigung: Hub an P1 bekommt 126, Kind 1 bekommt 127 -> Kind 2 bricht ab.
        let mut hc_hub = SaturationHc {
            ports: 1,
            hub_on_port1: true,
            reset_calls: [0; 4],
            set_addr_calls: [0; 4],
        };
        let mut next_addr_hub = 126u8;
        let inv_hub = enumerate_root_ports(&mut hc_hub, &mut next_addr_hub, &mut plat);
        assert_eq!(inv_hub.count, 2);
        assert_eq!(inv_hub.failed_ports, 0);
        assert_eq!(next_addr_hub, 128);
        assert_eq!(inv_hub.as_slice()[0].address, 126);
        assert_eq!(inv_hub.as_slice()[1].address, 127);
    }

    #[test]
    fn xhci_parallel_port_reset_starts_all_connected_ports_before_completing() {
        extern crate alloc;
        use alloc::vec::Vec;

        #[derive(Debug, PartialEq, Eq)]
        enum Event {
            Begin(u8),
            Stall(u64),
            Complete(u8),
            SyncReset(u8),
        }

        struct TrackingPlat<'a> {
            log: &'a mut Vec<Event>,
        }
        impl HalPlatform for TrackingPlat<'_> {
            fn stall_us(&mut self, us: u64) {
                self.log.push(Event::Stall(us));
            }
            fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _pages: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }

        struct ParallelXhciMock {
            log: Vec<Event>,
            port3_skip_begin: bool,
            port1_fail_complete_once: bool,
        }

        impl UsbHostController for ParallelXhciMock {
            fn kind(&self) -> UsbControllerKind {
                UsbControllerKind::Xhci
            }

            fn port_count(&self) -> u8 {
                3
            }

            fn port_status(&self, port: u8) -> UsbPortStatus {
                match port {
                    1 | 3 => UsbPortStatus {
                        connected: true,
                        powered: true,
                        ..UsbPortStatus::default()
                    },
                    _ => UsbPortStatus::default(),
                }
            }

            fn begin_port_reset(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<bool, UsbError> {
                self.log.push(Event::Begin(port));
                if port == 3 && self.port3_skip_begin {
                    Ok(false)
                } else {
                    Ok(true)
                }
            }

            fn complete_port_reset(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                self.log.push(Event::Complete(port));
                if port == 1 && self.port1_fail_complete_once {
                    self.port1_fail_complete_once = false;
                    return Err(UsbError::TransactionError);
                }
                Ok(if port == 3 {
                    UsbSpeed::Super
                } else {
                    UsbSpeed::High
                })
            }

            fn reset_and_enable_port(
                &mut self,
                port: u8,
                _plat: &mut dyn HalPlatform,
            ) -> Result<UsbSpeed, UsbError> {
                self.log.push(Event::SyncReset(port));
                Ok(if port == 3 {
                    UsbSpeed::Super
                } else {
                    UsbSpeed::High
                })
            }

            fn assign_hardware_address(
                &mut self,
                port: u8,
                _speed: UsbSpeed,
                _desired_addr: u8,
                _max_packet0: u16,
                _plat: &mut dyn HalPlatform,
            ) -> Result<Option<u8>, UsbError> {
                Ok(Some(port))
            }

            fn control_transfer(
                &mut self,
                port: u8,
                _dev_addr: u8,
                speed: UsbSpeed,
                _max_packet0: u16,
                setup: SetupPacket,
                data: &mut [u8],
                direction_in: bool,
                _plat: &mut dyn HalPlatform,
            ) -> Result<usize, UsbError> {
                if !direction_in {
                    return Ok(0);
                }
                if setup.b_request == crate::ch9::REQ_GET_DESCRIPTOR {
                    let dtype = (setup.w_value >> 8) as u8;
                    if dtype == DESC_DEVICE {
                        let mps = if matches!(speed, UsbSpeed::Super) {
                            9
                        } else {
                            64
                        };
                        let dev: [u8; 18] = [
                            18,
                            DESC_DEVICE,
                            0x00,
                            0x02,
                            0,
                            0,
                            0,
                            mps,
                            0x34,
                            0x12,
                            port,
                            0,
                            0,
                            1,
                            0,
                            0,
                            0,
                            1,
                        ];
                        let n = data.len().min(dev.len());
                        data[..n].copy_from_slice(&dev[..n]);
                        return Ok(n);
                    }
                    if dtype == DESC_CONFIGURATION {
                        let cfg: [u8; 18] = [
                            9,
                            DESC_CONFIGURATION,
                            18,
                            0,
                            1,
                            1,
                            0,
                            0x80,
                            50,
                            9,
                            DESC_INTERFACE,
                            0,
                            0,
                            1,
                            0x03,
                            0x01,
                            0x01,
                            0,
                        ];
                        let n = data.len().min(cfg.len());
                        data[..n].copy_from_slice(&cfg[..n]);
                        return Ok(n);
                    }
                }
                Err(UsbError::ProtocolError)
            }

            fn ack_interrupts(&mut self) -> u32 {
                0
            }
        }

        // 1. Beide verbundenen Ports starten parallel vor dem 50-ms-Stall und schließen per
        //    `complete_port_reset` ohne `reset_and_enable_port` ab.
        let mut hc = ParallelXhciMock {
            log: Vec::new(),
            port3_skip_begin: false,
            port1_fail_complete_once: false,
        };
        assert!(hc.supports_parallel_port_reset());
        let mut plat_log = Vec::new();
        let mut plat = TrackingPlat { log: &mut plat_log };
        let mut next_addr = 1u8;
        let inv = enumerate_root_ports(&mut hc, &mut next_addr, &mut plat);

        assert_eq!(inv.count, 2);
        assert_eq!(inv.failed_ports, 0);
        assert_eq!(
            hc.log,
            alloc::vec![
                Event::Begin(1),
                Event::Begin(3),
                Event::Complete(1),
                Event::Complete(3),
            ]
        );
        assert!(plat_log.contains(&Event::Stall(50_000)));

        // 2. Fallback: Gibt `begin_port_reset(3)` `Ok(false)` zurück (z. B. USB3 U0) oder
        //    schlägt `complete_port_reset(1)` im ersten Versuch fehl, nutzt Attempt 1 `SyncReset`.
        let mut hc2 = ParallelXhciMock {
            log: Vec::new(),
            port3_skip_begin: true,
            port1_fail_complete_once: true,
        };
        let mut plat_log2 = Vec::new();
        let mut plat2 = TrackingPlat {
            log: &mut plat_log2,
        };
        let mut next_addr2 = 1u8;
        let inv2 = enumerate_root_ports(&mut hc2, &mut next_addr2, &mut plat2);
        assert_eq!(inv2.count, 2);
        assert_eq!(inv2.failed_ports, 0);
        assert_eq!(
            hc2.log,
            alloc::vec![
                Event::Begin(1),
                Event::Begin(3),
                Event::Complete(1),
                Event::SyncReset(1),
                Event::SyncReset(3),
            ]
        );
    }
}
