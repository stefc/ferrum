//! Controllerunabhängiger USB-`EP0`-Enumerator (heap-frei).
//!
//! Führt für jeden verbundenen Root-Port die Standard-Sequenz aus:
//! `Port-Reset` -> `GET_DESCRIPTOR(Device, 8 B)` -> `SET_ADDRESS` (bzw. xHCI-Slot)
//! -> `update_ep0_max_packet` -> `GET_DESCRIPTOR(Device, 18 B)`
//! -> `GET_DESCRIPTOR(Configuration)` -> `GET_DESCRIPTOR(String)`.

use crate::ch9::{
    decode_usb_string_ascii, parse_first_langid, InterfaceClass, SetupPacket, UsbConfigSummary,
    UsbDeviceDescriptor, LANGID_EN_US,
};
use crate::{UsbControllerKind, UsbError, UsbHostController, UsbSpeed};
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
    /// Dekodierter Produktname (ASCII).
    pub product: [u8; MAX_USB_NAME_LEN],
    /// Länge von [`Self::product`].
    pub product_len: usize,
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
        }
    }

    /// Leert das Inventar in-place ohne großes Stack-Temporary (`UsbBusInventory::new`).
    #[inline]
    pub fn reset(&mut self, controller_kind: UsbControllerKind) {
        self.controller_kind = controller_kind;
        self.count = 0;
        self.companion_handoffs = 0;
        self.failed_ports = 0;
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

/// Enumeriert alle verbundenen Root-Ports eines Host-Controllers direkt in `inv`,
/// sodass auf Bare-Metal-Stacks kein großes [`UsbBusInventory`] auf dem Stack entsteht.
pub fn enumerate_root_ports_into(
    hc: &mut dyn UsbHostController,
    next_addr: &mut u8,
    plat: &mut dyn HalPlatform,
    inv: &mut UsbBusInventory,
) {
    inv.reset(hc.kind());
    let ports = hc.port_count();

    for port in 1..=ports {
        let status = hc.port_status(port);
        if status.owner_companion {
            inv.companion_handoffs = inv.companion_handoffs.saturating_add(1);
            continue;
        }
        if !status.connected {
            continue;
        }

        let desired_addr = (*next_addr).clamp(1, 127);
        let mut last_err = UsbError::Timeout;
        let mut enumerated = None;

        for _attempt in 0..2 {
            match enumerate_single_port(hc, port, desired_addr, plat) {
                Ok(dev) => {
                    enumerated = Some(dev);
                    break;
                }
                Err(UsbError::HandedOffToCompanion) => {
                    inv.companion_handoffs = inv.companion_handoffs.saturating_add(1);
                    last_err = UsbError::HandedOffToCompanion;
                    break;
                }
                Err(err) => {
                    last_err = err;
                    plat.stall_us(10_000);
                }
            }
        }

        if let Some(dev) = enumerated {
            if dev.address == desired_addr && *next_addr < 127 {
                *next_addr = next_addr.saturating_add(1);
            }
            let _ = inv.push(dev);
        } else if last_err != UsbError::HandedOffToCompanion {
            inv.failed_ports = inv.failed_ports.saturating_add(1);
        }
    }
}

/// Enumeriert alle verbundenen Root-Ports eines Host-Controllers.
///
/// `next_addr` wird über mehrere Controller hinweg hochgezählt und auf `1..=127` begrenzt.
pub fn enumerate_root_ports(
    hc: &mut dyn UsbHostController,
    next_addr: &mut u8,
    plat: &mut dyn HalPlatform,
) -> UsbBusInventory {
    let mut inv = UsbBusInventory::new(hc.kind());
    enumerate_root_ports_into(hc, next_addr, plat, &mut inv);
    inv
}

fn enumerate_single_port(
    hc: &mut dyn UsbHostController,
    port: u8,
    desired_addr: u8,
    plat: &mut dyn HalPlatform,
) -> Result<UsbDeviceSummary, UsbError> {
    let speed = hc.reset_and_enable_port(port, plat)?;
    let mut max_packet0 = speed.default_ep0_max_packet();

    // Bei xHCI wird die Adresse über Enable Slot + Address Device bereits vor dem
    // ersten Descriptor-Transfer vergeben; bei EHCI/OHCI liefert der Hook `None`.
    let hw_assigned = hc.assign_hardware_address(port, speed, desired_addr, max_packet0, plat)?;
    let mut dev_addr = hw_assigned.unwrap_or(0);

    // 1. Erste 8 Bytes des Device-Descriptors lesen, um `bMaxPacketSize0` zu bestimmen.
    let mut buf8 = [0u8; 8];
    let n8 = hc.control_transfer(
        port,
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
        hc.control_transfer(
            port,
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
    let n18 = hc.control_transfer(
        port,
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
    summary.port = port;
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
    if let Ok(n_hdr) = hc.control_transfer(
        port,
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
                match hc.control_transfer(
                    port,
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
        }
    }

    // 6. Optionale String-Deskriptoren (LANGID, Hersteller, Produkt) lesen.
    if dev_desc.i_manufacturer != 0 || dev_desc.i_product != 0 {
        let mut lang_buf = [0u8; 16];
        let langid = hc
            .control_transfer(
                port,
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
            if let Ok(n) = hc.control_transfer(
                port,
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
            if let Ok(n) = hc.control_transfer(
                port,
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
        assert_eq!(d0.manufacturer_str(), "Apple");

        let d1 = inv.as_slice()[1];
        assert_eq!(d1.port, 3);
        assert_eq!(d1.address, 2);
        assert_eq!(d1.vendor_id, 0x05AC);
        assert_eq!(d1.iface_class, InterfaceClass::HidKeyboard);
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
}
