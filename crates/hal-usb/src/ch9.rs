//! USB-Chapter-9-Protokollstrukturen und bounds-sichere Deskriptor-Parser.
//!
//! Alle Parser arbeiten rein slice-basiert ohne Heap-Allokationen und eignen
//! sich sowohl für Bare-Metal-Kernel als auch für Host-Unit-Tests.

/// Richtung Device -> Host (`IN`).
pub const BM_DIR_IN: u8 = 0x80;
/// Richtung Host -> Device (`OUT`).
pub const BM_DIR_OUT: u8 = 0x00;

/// Standard-Request: `SET_ADDRESS`.
pub const REQ_SET_ADDRESS: u8 = 0x05;
/// Standard-Request: `GET_DESCRIPTOR`.
pub const REQ_GET_DESCRIPTOR: u8 = 0x06;
/// Standard-Request: `SET_CONFIGURATION`.
pub const REQ_SET_CONFIGURATION: u8 = 0x09;

/// Deskriptortyp: Device (`18 B`).
pub const DESC_DEVICE: u8 = 0x01;
/// Deskriptortyp: Configuration (`9 B` + Anhang).
pub const DESC_CONFIGURATION: u8 = 0x02;
/// Deskriptortyp: String (`UTF-16LE`).
pub const DESC_STRING: u8 = 0x03;
/// Deskriptortyp: Interface (`9 B`).
pub const DESC_INTERFACE: u8 = 0x04;
/// Deskriptortyp: Endpoint (`7 B`).
pub const DESC_ENDPOINT: u8 = 0x05;

/// Standard-Sprachcode US-Englisch (`LANGID 0x0409`).
pub const LANGID_EN_US: u16 = 0x0409;

/// 8-Byte-USB-Setup-Paket für Control-Transfers auf Endpoint 0.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupPacket {
    /// Request-Typ (Richtung, Typ, Empfänger).
    pub bm_request_type: u8,
    /// Request-Code (z. B. [`REQ_GET_DESCRIPTOR`]).
    pub b_request: u8,
    /// Request-spezifischer Wert (Little-Endian).
    pub w_value: u16,
    /// Index oder `LANGID` (Little-Endian).
    pub w_index: u16,
    /// Maximale Nutzdatenlänge der Data-Stage in Bytes.
    pub w_length: u16,
}

const _: () = assert!(core::mem::size_of::<SetupPacket>() == 8);

impl SetupPacket {
    /// Erzeugt `GET_DESCRIPTOR(Device, len)`.
    pub const fn get_device_descriptor(len: u16) -> Self {
        Self {
            bm_request_type: BM_DIR_IN,
            b_request: REQ_GET_DESCRIPTOR,
            w_value: (DESC_DEVICE as u16) << 8,
            w_index: 0,
            w_length: len,
        }
    }

    /// Erzeugt `SET_ADDRESS(address)`.
    pub const fn set_address(address: u8) -> Self {
        Self {
            bm_request_type: BM_DIR_OUT,
            b_request: REQ_SET_ADDRESS,
            w_value: address as u16,
            w_index: 0,
            w_length: 0,
        }
    }

    /// Erzeugt `GET_DESCRIPTOR(Configuration, index, len)`.
    pub const fn get_config_descriptor(index: u8, len: u16) -> Self {
        Self {
            bm_request_type: BM_DIR_IN,
            b_request: REQ_GET_DESCRIPTOR,
            w_value: ((DESC_CONFIGURATION as u16) << 8) | (index as u16),
            w_index: 0,
            w_length: len,
        }
    }

    /// Erzeugt `GET_DESCRIPTOR(String, index, langid, len)`.
    pub const fn get_string_descriptor(index: u8, langid: u16, len: u16) -> Self {
        Self {
            bm_request_type: BM_DIR_IN,
            b_request: REQ_GET_DESCRIPTOR,
            w_value: ((DESC_STRING as u16) << 8) | (index as u16),
            w_index: langid,
            w_length: len,
        }
    }

    /// Erzeugt `SET_CONFIGURATION(config_value)`.
    pub const fn set_configuration(config_value: u8) -> Self {
        Self {
            bm_request_type: BM_DIR_OUT,
            b_request: REQ_SET_CONFIGURATION,
            w_value: config_value as u16,
            w_index: 0,
            w_length: 0,
        }
    }

    /// Serialisiert das Setup-Paket als 8 Little-Endian-Bytes.
    pub const fn to_bytes(self) -> [u8; 8] {
        let val = self.w_value.to_le_bytes();
        let idx = self.w_index.to_le_bytes();
        let len = self.w_length.to_le_bytes();
        [
            self.bm_request_type,
            self.b_request,
            val[0],
            val[1],
            idx[0],
            idx[1],
            len[0],
            len[1],
        ]
    }
}

/// Gekürzte, ausgerichtete Darstellung des 18-Byte-USB-Device-Descriptors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbDeviceDescriptor {
    /// USB-Spezifikationsversion in BCD (z. B. `0x0200` für USB 2.0, `0x0300` für USB 3.0).
    pub bcd_usb: u16,
    /// Geräteklasse (`0x00` = pro Interface definiert).
    pub device_class: u8,
    /// Gerätesubklasse.
    pub device_subclass: u8,
    /// Geräteprotokoll.
    pub device_protocol: u8,
    /// Maximale Paketgröße für Endpoint 0.
    pub max_packet0: u16,
    /// Hersteller-ID (`VID`).
    pub vendor_id: u16,
    /// Produkt-ID (`PID`/`DID`).
    pub product_id: u16,
    /// Geräte-Revision in BCD.
    pub bcd_device: u16,
    /// String-Index für Herstellername (`0` = nicht vorhanden).
    pub i_manufacturer: u8,
    /// String-Index für Produktname (`0` = nicht vorhanden).
    pub i_product: u8,
    /// String-Index für Seriennummer (`0` = nicht vorhanden).
    pub i_serial_number: u8,
    /// Anzahl unterstützter Konfigurationen.
    pub num_configurations: u8,
}

impl UsbDeviceDescriptor {
    /// Extrahiert `bMaxPacketSize0` aus einem 8-Byte-Device-Descriptor-Prefix.
    ///
    /// Für USB 3.x (`bcdUSB >= 0x0300`) wird das Feld als Exponent `2^n` interpretiert
    /// (z. B. `9` → `512`).
    pub fn parse_max_packet0(buf: &[u8]) -> Option<u16> {
        if buf.len() < 8 || buf[0] < 8 || buf[1] != DESC_DEVICE {
            return None;
        }
        let bcd_usb = u16::from_le_bytes([buf[2], buf[3]]);
        let raw = buf[7];
        if bcd_usb >= 0x0300 {
            if raw <= 10 {
                Some(1u16 << raw)
            } else {
                None
            }
        } else if raw == 0 {
            None
        } else {
            Some(raw as u16)
        }
    }

    /// Parst einen vollständigen 18-Byte-USB-Device-Descriptor.
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < 18 || buf[0] < 18 || buf[1] != DESC_DEVICE {
            return None;
        }
        let bcd_usb = u16::from_le_bytes([buf[2], buf[3]]);
        let max_packet0 = Self::parse_max_packet0(buf)?;
        Some(Self {
            bcd_usb,
            device_class: buf[4],
            device_subclass: buf[5],
            device_protocol: buf[6],
            max_packet0,
            vendor_id: u16::from_le_bytes([buf[8], buf[9]]),
            product_id: u16::from_le_bytes([buf[10], buf[11]]),
            bcd_device: u16::from_le_bytes([buf[12], buf[13]]),
            i_manufacturer: buf[14],
            i_product: buf[15],
            i_serial_number: buf[16],
            num_configurations: buf[17],
        })
    }
}

/// Klassifizierte USB-Interface-Klasse für HUD, Shell und spätere Sprints (M7/M8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceClass {
    /// HID Boot/Report-Tastatur (`03:01:01`).
    HidKeyboard,
    /// HID Maus oder Trackpad (`03:01:02` oder `03:00:*`).
    HidMouseOrTrackpad,
    /// Sonstiges HID-Gerät (`03:*:*`).
    HidOther,
    /// USB Mass Storage Bulk-Only Transport (`08:06:50`).
    MassStorageBot,
    /// Sonstiges Mass-Storage-Gerät (`08:*:*`).
    MassStorageOther,
    /// USB-Hub (`09:00:*`).
    Hub,
    /// USB-Audio (`01:*:*`).
    Audio,
    /// Herstellerspezifisch (`FF:*:*`).
    VendorSpecific,
    /// Nicht näher klassifizierte Klasse.
    Other(u8),
}

impl InterfaceClass {
    /// Ordnet das `(bInterfaceClass, bInterfaceSubClass, bInterfaceProtocol)`-Tripel zu.
    pub const fn from_triple(class: u8, subclass: u8, protocol: u8) -> Self {
        match (class, subclass, protocol) {
            (0x03, 0x01, 0x01) => Self::HidKeyboard,
            (0x03, 0x01, 0x02) | (0x03, 0x00, _) => Self::HidMouseOrTrackpad,
            (0x03, _, _) => Self::HidOther,
            (0x08, 0x06, 0x50) => Self::MassStorageBot,
            (0x08, _, _) => Self::MassStorageOther,
            (0x09, _, _) => Self::Hub,
            (0x01, _, _) => Self::Audio,
            (0xFF, _, _) => Self::VendorSpecific,
            (c, _, _) => Self::Other(c),
        }
    }

    /// Kompakte Anzeige-Bezeichnung.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HidKeyboard => "HID Keyboard",
            Self::HidMouseOrTrackpad => "HID Mouse/Trackpad",
            Self::HidOther => "HID",
            Self::MassStorageBot => "Mass Storage BOT",
            Self::MassStorageOther => "Mass Storage",
            Self::Hub => "USB Hub",
            Self::Audio => "Audio",
            Self::VendorSpecific => "Vendor",
            Self::Other(_) => "Other",
        }
    }
}

/// Zusammenfassung eines Configuration-Descriptors samt erstem Interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbConfigSummary {
    /// Gesamtlänge des Configuration-Blobs (`wTotalLength`).
    pub total_length: u16,
    /// Anzahl der Interfaces (`bNumInterfaces`).
    pub num_interfaces: u8,
    /// Konfigurationswert für `SET_CONFIGURATION`.
    pub configuration_value: u8,
    /// Klasse des ersten Interface-Descriptors.
    pub iface_class: u8,
    /// Subklasse des ersten Interface-Descriptors.
    pub iface_subclass: u8,
    /// Protokoll des ersten Interface-Descriptors.
    pub iface_protocol: u8,
    /// Anzahl Endpoints des ersten Interface-Descriptors.
    pub num_endpoints: u8,
    /// Klassifizierte Interface-Art.
    pub class_kind: InterfaceClass,
}

impl UsbConfigSummary {
    /// Parst den Configuration-Header und (falls vorhanden) den ersten Interface-Descriptor.
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < 9 || buf[0] < 9 || buf[1] != DESC_CONFIGURATION {
            return None;
        }
        let total_length = u16::from_le_bytes([buf[2], buf[3]]);
        let num_interfaces = buf[4];
        let configuration_value = buf[5];

        let mut iface_class = 0u8;
        let mut iface_subclass = 0u8;
        let mut iface_protocol = 0u8;
        let mut num_endpoints = 0u8;

        let limit = buf.len().min(total_length as usize);
        let mut offset = buf[0] as usize;
        while offset + 2 <= limit {
            let dlen = buf[offset] as usize;
            let dtype = buf[offset + 1];
            if dlen < 2 || offset + dlen > limit {
                break;
            }
            if dtype == DESC_INTERFACE && dlen >= 9 {
                num_endpoints = buf[offset + 4];
                iface_class = buf[offset + 5];
                iface_subclass = buf[offset + 6];
                iface_protocol = buf[offset + 7];
                break;
            }
            offset += dlen;
        }

        Some(Self {
            total_length,
            num_interfaces,
            configuration_value,
            iface_class,
            iface_subclass,
            iface_protocol,
            num_endpoints,
            class_kind: InterfaceClass::from_triple(iface_class, iface_subclass, iface_protocol),
        })
    }
}

/// Liest die erste verfügbare `LANGID` aus dem String-Descriptor 0.
pub fn parse_first_langid(buf: &[u8]) -> Option<u16> {
    if buf.len() < 4 || buf[0] < 4 || buf[1] != DESC_STRING {
        return None;
    }
    Some(u16::from_le_bytes([buf[2], buf[3]]))
}

/// Dekodiert einen USB-`UTF-16LE`-String-Descriptor in druckbares ASCII (`0x20..=0x7E`).
///
/// Nicht-ASCII-Codepoints werden durch `'?'` ersetzt. Gibt die geschriebene Byte-Anzahl zurück.
pub fn decode_usb_string_ascii(buf: &[u8], out: &mut [u8]) -> usize {
    if buf.len() < 2 || buf[1] != DESC_STRING {
        return 0;
    }
    let desc_len = (buf[0] as usize).min(buf.len());
    if desc_len < 2 {
        return 0;
    }
    let payload = &buf[2..desc_len];
    let mut written = 0usize;
    let mut i = 0usize;
    while i + 1 < payload.len() && written < out.len() {
        let code = u16::from_le_bytes([payload[i], payload[i + 1]]);
        out[written] = if (0x20..=0x7E).contains(&code) {
            code as u8
        } else {
            b'?'
        };
        written += 1;
        i += 2;
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_composite_hid_and_mass_storage_descriptors() {
        // Apple Internal Keyboard / Trackpad (05AC:025A), Composite HID Boot Keyboard als IF0
        let apple_dev: [u8; 18] = [
            18,
            DESC_DEVICE,
            0x00,
            0x02,
            0x00,
            0x00,
            0x00,
            8,
            0xAC,
            0x05,
            0x5A,
            0x02,
            0x24,
            0x02,
            1,
            2,
            0,
            1,
        ];
        let dev = UsbDeviceDescriptor::parse(&apple_dev).expect("Apple Device-Descriptor");
        assert_eq!(dev.vendor_id, 0x05AC);
        assert_eq!(dev.product_id, 0x025A);
        assert_eq!(dev.max_packet0, 8);
        assert_eq!(dev.i_manufacturer, 1);
        assert_eq!(dev.i_product, 2);

        let apple_cfg: [u8; 18] = [
            9,
            DESC_CONFIGURATION,
            18,
            0,
            3,
            1,
            0,
            0xA0,
            50,
            // Interface 0: HID Boot Keyboard (03:01:01)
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
        let cfg = UsbConfigSummary::parse(&apple_cfg).expect("Apple Config-Descriptor");
        assert_eq!(cfg.num_interfaces, 3);
        assert_eq!(cfg.class_kind, InterfaceClass::HidKeyboard);
        assert_eq!(cfg.num_endpoints, 1);

        // Trackpad-Interface (05AC:0273, 03:00:00)
        assert_eq!(
            InterfaceClass::from_triple(0x03, 0x00, 0x00),
            InterfaceClass::HidMouseOrTrackpad
        );

        // Intel Rate-Matching Hub (8087:0024)
        let hub_dev: [u8; 18] = [
            18,
            DESC_DEVICE,
            0x00,
            0x02,
            0x09,
            0x00,
            0x01,
            64,
            0x87,
            0x80,
            0x24,
            0x00,
            0x00,
            0x00,
            0,
            0,
            0,
            1,
        ];
        let hub = UsbDeviceDescriptor::parse(&hub_dev).expect("Intel Hub Device-Descriptor");
        assert_eq!(hub.vendor_id, 0x8087);
        assert_eq!(hub.product_id, 0x0024);
        assert_eq!(hub.max_packet0, 64);

        let hub_cfg: [u8; 18] = [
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
        ];
        let hub_c = UsbConfigSummary::parse(&hub_cfg).expect("Hub Config-Descriptor");
        assert_eq!(hub_c.class_kind, InterfaceClass::Hub);

        // USB 3.0 Mass Storage BOT (08:06:50, bMaxPacketSize0 = 9 -> 512)
        let msc_dev: [u8; 18] = [
            18,
            DESC_DEVICE,
            0x00,
            0x03,
            0x00,
            0x00,
            0x00,
            9,
            0x81,
            0x07,
            0x67,
            0x55,
            0x00,
            0x01,
            1,
            2,
            3,
            1,
        ];
        let msc = UsbDeviceDescriptor::parse(&msc_dev).expect("USB3 MSC Device-Descriptor");
        assert_eq!(msc.max_packet0, 512);

        let msc_cfg: [u8; 18] = [
            9,
            DESC_CONFIGURATION,
            18,
            0,
            1,
            1,
            0,
            0x80,
            112,
            9,
            DESC_INTERFACE,
            0,
            0,
            2,
            0x08,
            0x06,
            0x50,
            0,
        ];
        let msc_c = UsbConfigSummary::parse(&msc_cfg).expect("MSC Config-Descriptor");
        assert_eq!(msc_c.class_kind, InterfaceClass::MassStorageBot);
        assert_eq!(msc_c.num_endpoints, 2);

        // UTF-16LE String-Dekodierung inkl. Nicht-ASCII-Ersatz
        let str_desc: [u8; 14] = [
            14,
            DESC_STRING,
            b'A',
            0,
            b'p',
            0,
            b'p',
            0,
            b'l',
            0,
            b'e',
            0,
            0xE4,
            0x00,
        ];
        let mut out = [0u8; 16];
        let n = decode_usb_string_ascii(&str_desc, &mut out);
        assert_eq!(&out[..n], b"Apple?");
    }

    #[test]
    fn setup_packet_serializes_little_endian() {
        let pkt = SetupPacket::get_device_descriptor(18);
        assert_eq!(pkt.to_bytes(), [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 18, 0]);
        let set_addr = SetupPacket::set_address(5);
        assert_eq!(set_addr.to_bytes(), [0x00, 0x05, 5, 0, 0, 0, 0, 0]);
    }
}
