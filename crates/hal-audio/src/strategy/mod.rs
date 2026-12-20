//! Heapfreies `#![no_std]` Strategy Pattern für Audio-Controller und Codecs.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use crate::transport::{AudioDiagReport, HdaPciDevice};

#[cfg(feature = "cirrus")]
pub mod cirrus;
#[cfg(feature = "intel-hda")]
pub mod intel_hda;

/// Cirrus Logic Codec-IDs (MacBook Pro Baureihen).
pub const CODEC_CS4206: u32 = 0x1013_4206;
pub const CODEC_CS4207: u32 = 0x1013_4207;
pub const CODEC_CS4208: u32 = 0x1013_4208;

/// Standard-Stream-Format: 48 kHz, 16-Bit, Stereo.
pub const HDA_FMT_48K_16BIT_STEREO: u16 = 0x0011;
/// Verwendeter HDA-Stream-Tag.
pub const HDA_STREAM_TAG: u32 = 1;

/// Abstrakte Verb-Schnittstelle zum HDA-Codec (CORB/RIRB, Immediate oder Mock).
pub trait CodecVerbBus {
    /// Sendet ein einzelnes HDA-Verb und liefert optional die 32-Bit-Antwort.
    fn send_verb(
        &mut self,
        platform: &mut dyn HalPlatform,
        cad: u8,
        nid: u8,
        verb: u16,
        param: u16,
    ) -> Option<u32>;

    /// Sendet mehrere reine Set-Verben (optional gebündelt über den CORB-Ring).
    fn send_verbs_batch(
        &mut self,
        platform: &mut dyn HalPlatform,
        cad: u8,
        verbs: &[(u8, u16, u16)],
    ) {
        for &(nid, verb, param) in verbs {
            let _ = self.send_verb(platform, cad, nid, verb, param);
        }
    }
}

/// Ergebnis der Codec-Konfiguration durch eine [`AudioChipStrategy`].
#[derive(Clone, Copy, Debug, Default)]
pub struct CodecConfigResult {
    pub afg_nid: u8,
    pub w_start: u8,
    pub w_count: u8,
    pub dac_count: u8,
    pub pin_count: u8,
    pub measured_tsc_hz: u64,
    pub gpio_data: u8,
}

/// Strategie für ein Controller-/Codec-Paar innerhalb von `ferrum-hal-audio`.
pub trait AudioChipStrategy: Sync {
    /// ABI-stabile Kennung der Strategie.
    fn kind(&self) -> AudioStrategyKind;

    /// Kurzer Bezeichner für Diagnose-Logs (z. B. `"intel-hda"`, `"cirrus-cs4208"`).
    fn name(&self) -> &'static str;

    /// Priorität eines PCI-HDA-Controllers (`0` = ungeeignet/nicht bevorzugt, höher = besser).
    fn controller_priority(&self, dev: &HdaPciDevice) -> u8;

    /// Führt controllerspezifische PCI-Vorbereitungen durch (z. B. D0-Wakeup, TCSEL, CGCTL, DEVC).
    fn prepare_controller(
        &self,
        platform: &mut dyn HalPlatform,
        pci: &mut dyn PciConfigBus,
        dev: &HdaPciDevice,
        diag: &mut AudioDiagReport,
    );

    /// Gibt `true` zurück, wenn diese Strategie für den Codec spezialisiert ist.
    fn supports_codec(&self, vendor_id: u32, subsystem_id: u32) -> bool;

    /// Konfiguriert AFG, Vendor-Koeffizienten, DACs, Mixer, Pins und Endstufen-GPIOs.
    #[allow(clippy::too_many_arguments)]
    fn configure_codec(
        &self,
        platform: &mut dyn HalPlatform,
        verbs: &mut dyn CodecVerbBus,
        cad: u8,
        vendor_id: u32,
        subsystem_id: u32,
        tsc_hz: u64,
        diag: &mut AudioDiagReport,
    ) -> CodecConfigResult;
}

/// Statisch registrierte Audio-Strategien (gesteuert über Cargo-Features).
pub static REGISTERED_STRATEGIES: &[&dyn AudioChipStrategy] = &[
    #[cfg(feature = "cirrus")]
    &cirrus::CIRRUS_STRATEGY,
    #[cfg(feature = "intel-hda")]
    &intel_hda::INTEL_HDA_STRATEGY,
];

/// Wählt das beste `(HdaPciDevice, &dyn AudioChipStrategy)`-Paar aus den gefundenen Controllern.
pub fn select_controller_and_strategy(
    devices: &[Option<HdaPciDevice>],
) -> Option<(HdaPciDevice, &'static dyn AudioChipStrategy)> {
    let mut best: Option<(u8, HdaPciDevice, &'static dyn AudioChipStrategy)> = None;
    for dev in devices.iter().flatten().copied() {
        for &strat in REGISTERED_STRATEGIES {
            let prio = strat.controller_priority(&dev);
            if prio == 0 {
                continue;
            }
            if best.is_none_or(|(best_prio, _, _)| prio > best_prio) {
                best = Some((prio, dev, strat));
            }
        }
    }
    best.map(|(_, dev, strat)| (dev, strat))
}

/// Wählt die passende Codec-Strategie (bevorzugt spezialisierte Treffer).
pub fn select_codec_strategy(
    vendor_id: u32,
    subsystem_id: u32,
    fallback: &'static dyn AudioChipStrategy,
) -> &'static dyn AudioChipStrategy {
    for &strat in REGISTERED_STRATEGIES {
        if strat.supports_codec(vendor_id, subsystem_id) {
            return strat;
        }
    }
    fallback
}

/// Lesbare Beschreibung bekannter HDA-Codecs.
pub fn codec_description(vendor_id: u32) -> &'static str {
    match vendor_id {
        CODEC_CS4206 => "Cirrus Logic CS4206 (A1278/A1425)",
        CODEC_CS4207 => "Cirrus Logic CS4207",
        CODEC_CS4208 => "Cirrus Logic CS4208 (A1502)",
        0x1AF4_0012 => "QEMU HDA Output Codec",
        0x1AF4_0022 => "QEMU HDA Audio Codec",
        0x10EC_0269 | 0x10EC_0887 | 0x10EC_0888 => "Realtek HDA Codec",
        _ => "Unbekannter HDA-Codec",
    }
}

/// Berechnet einen sicheren Gain-Wert (`0..=127`) aus Amp-Capabilities mit `AFG`-Fallback.
///
/// Meldet ein Widget kein eigenes `Amp Param Override` (`wcaps` Bit 3 = 0) oder liefert
/// `0`, wird auf die AFG-Default-Amp-Capabilities zurückgefallen.
pub fn safe_gain_from_caps_with_fallback(widget_caps: Option<u32>, afg_caps: Option<u32>) -> u16 {
    let caps = match widget_caps {
        Some(c) if c != 0 => Some(c),
        _ => afg_caps,
    };
    let Some(c) = caps else {
        return 0;
    };
    let offset = (c & 0x7F) as u16;
    let num_steps = ((c >> 8) & 0x7F) as u16;
    if num_steps == 0 {
        return 0;
    }
    if offset > 0 {
        offset.min(num_steps)
    } else {
        (num_steps * 3) / 4
    }
}

/// Sucht die erste Audio Function Group (`0x01`) unter dem Root-Node (`0x00`).
pub(crate) fn find_afg_nid(
    platform: &mut dyn HalPlatform,
    verbs: &mut dyn CodecVerbBus,
    cad: u8,
) -> Result<u8, (u8, u8, u8)> {
    let Some(root_sub) = verbs.send_verb(platform, cad, 0, 0xF00, 0x04) else {
        return Err((0xFE, 0, 0));
    };
    let fg_start = ((root_sub >> 16) & 0xFF) as u8;
    let fg_count = (root_sub & 0xFF) as u8;
    for i in 0..fg_count {
        let nid = fg_start.wrapping_add(i);
        if let Some(fg_type) = verbs.send_verb(platform, cad, nid, 0xF00, 0x05) {
            if (fg_type & 0xFF) == 0x01 {
                return Ok(nid);
            }
        }
    }
    Err((0xFD, fg_start, fg_count))
}

/// Versetzt die AFG nach `D0` und nutzt die `10 ms`-Wartezeit optional zur TSC-Kalibrierung.
pub(crate) fn power_up_afg_and_calibrate_tsc(
    platform: &mut dyn HalPlatform,
    verbs: &mut dyn CodecVerbBus,
    cad: u8,
    afg_nid: u8,
    tsc_hz: u64,
) -> u64 {
    let _ = verbs.send_verb(platform, cad, afg_nid, 0x705, 0x00);
    if tsc_hz == 0 {
        let t0 = platform.read_tsc();
        platform.stall_us(10_000);
        let delta = platform.read_tsc().wrapping_sub(t0);
        if delta >= 10_000 {
            delta.saturating_mul(100)
        } else {
            0
        }
    } else {
        platform.stall_us(10_000);
        tsc_hz
    }
}

/// PCI-Konfigurationsraum-Helfer für `prepare_controller`.
pub(crate) fn pci_read_u8(pci: &dyn PciConfigBus, bus: u8, dev: u8, func: u8, offset: u8) -> u8 {
    let val = pci.read_u32(bus, dev, func, offset & 0xFC);
    let shift = ((offset & 3) * 8) as u32;
    ((val >> shift) & 0xFF) as u8
}

pub(crate) fn pci_write_u8(
    pci: &mut dyn PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    offset: u8,
    value: u8,
) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 3) * 8) as u32;
    let mask = !(0xFFu32 << shift);
    let cur = pci.read_u32(bus, dev, func, aligned);
    pci.write_u32(
        bus,
        dev,
        func,
        aligned,
        (cur & mask) | ((value as u32) << shift),
    );
}

pub(crate) fn pci_read_u16(pci: &dyn PciConfigBus, bus: u8, dev: u8, func: u8, offset: u8) -> u16 {
    let val = pci.read_u32(bus, dev, func, offset & 0xFC);
    let shift = ((offset & 2) * 8) as u32;
    ((val >> shift) & 0xFFFF) as u16
}

pub(crate) fn pci_write_u16(
    pci: &mut dyn PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    offset: u8,
    value: u16,
) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 2) * 8) as u32;
    let mask = !(0xFFFFu32 << shift);
    let cur = pci.read_u32(bus, dev, func, aligned);
    pci.write_u32(
        bus,
        dev,
        func,
        aligned,
        (cur & mask) | ((value as u32) << shift),
    );
}

/// Sucht eine PCI-Capability nach `target_cap_id` (z. B. `0x01` = PM, `0x10` = PCIe)
/// und liefert deren Offset im PCI-Konfigurationsraum zurück.
pub(crate) fn find_pci_capability(
    pci: &dyn PciConfigBus,
    dev: &HdaPciDevice,
    target_cap_id: u8,
) -> Option<u8> {
    let status = pci_read_u16(pci, dev.bus, dev.dev, dev.func, 0x06);
    if (status & (1 << 4)) == 0 {
        return None;
    }
    let mut ptr = pci_read_u8(pci, dev.bus, dev.dev, dev.func, 0x34) & 0xFC;
    for _ in 0..48 {
        if ptr == 0 || ptr == 0xFC {
            break;
        }
        let cap_id = pci_read_u8(pci, dev.bus, dev.dev, dev.func, ptr);
        if cap_id == target_cap_id {
            return Some(ptr);
        }
        ptr = pci_read_u8(pci, dev.bus, dev.dev, dev.func, ptr.wrapping_add(1)) & 0xFC;
    }
    None
}

/// Weckt einen PCI-HDA-Controller über die PM-Capability (`0x01`) aus `D3hot` nach `D0`.
pub(crate) fn ensure_pci_power_d0(
    platform: &mut dyn HalPlatform,
    pci: &mut dyn PciConfigBus,
    dev: &HdaPciDevice,
) -> u16 {
    let Some(ptr) = find_pci_capability(pci, dev, 0x01) else {
        return 0xFFFF;
    };
    let pmcsr = pci_read_u16(pci, dev.bus, dev.dev, dev.func, ptr.wrapping_add(4));
    if (pmcsr & 0x03) != 0 {
        pci_write_u16(
            pci,
            dev.bus,
            dev.dev,
            dev.func,
            ptr.wrapping_add(4),
            pmcsr & !0x03,
        );
        platform.stall_us(10_000);
        return pci_read_u16(pci, dev.bus, dev.dev, dev.func, ptr.wrapping_add(4));
    }
    pmcsr
}
