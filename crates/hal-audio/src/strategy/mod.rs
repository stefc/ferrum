//! Heapfreies `#![no_std]` Strategy Pattern für Audio-Controller und Codecs.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use crate::transport::{AudioDiagReport, HdaPciDevice};

#[cfg(feature = "cirrus")]
pub mod cirrus;
#[cfg(feature = "intel-hda")]
pub mod intel_hda;
#[cfg(feature = "realtek")]
pub mod realtek;

/// Cirrus Logic Codec-IDs (MacBook Pro Baureihen).
pub const CODEC_CS4206: u32 = 0x1013_4206;
pub const CODEC_CS4207: u32 = 0x1013_4207;
pub const CODEC_CS4208: u32 = 0x1013_4208;
/// Realtek Codec-IDs (u. a. MacBook A1181 `MacBook5,2` `ALC889A`/`ALC885`).
pub const CODEC_ALC885: u32 = 0x10EC_0885;
pub const CODEC_ALC889: u32 = 0x10EC_0889;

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
    #[cfg(feature = "realtek")]
    &realtek::REALTEK_STRATEGY,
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
        CODEC_ALC885 => "Realtek ALC885/ALC889A (A1181/MacBook5,2)",
        CODEC_ALC889 => "Realtek ALC889",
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

/// Gemeinsame Standard-PCI-Vorbereitung für Intel-HDA- und Realtek-Controller
/// (`D3hot -> D0`, Memory Space + Bus Master, `TCSEL = TC0` auf Intel PCH).
#[cfg(any(feature = "intel-hda", feature = "realtek"))]
pub(crate) fn prepare_standard_hda_controller(
    platform: &mut dyn HalPlatform,
    pci: &mut dyn PciConfigBus,
    dev: &HdaPciDevice,
    diag: &mut AudioDiagReport,
) {
    diag.dbg_pmcsr = ensure_pci_power_d0(platform, pci, dev);

    // PCI Memory Space (Bit 1) & Bus Master (Bit 2) aktivieren.
    let cmd = pci_read_u16(pci, dev.bus, dev.dev, dev.func, 0x04);
    pci_write_u16(pci, dev.bus, dev.dev, dev.func, 0x04, cmd | 0x0006);
    diag.dbg_pci_cmd = pci_read_u16(pci, dev.bus, dev.dev, dev.func, 0x04);

    // Intel PCH: Traffic Class Select (Reg 0x44) auf TC0 setzen (DMA-Kohärenz).
    if dev.vendor_id == 0x8086 {
        let tcsel = pci_read_u8(pci, dev.bus, dev.dev, dev.func, 0x44);
        pci_write_u8(pci, dev.bus, dev.dev, dev.func, 0x44, tcsel & !0x07);
    }
}

/// Schaltet die angegebenen AFG-GPIO-Pins (Enable Mask, Direction Out, Data High).
#[cfg(any(feature = "intel-hda", feature = "realtek"))]
pub(crate) fn apply_afg_gpio(
    platform: &mut dyn HalPlatform,
    verbs: &mut dyn CodecVerbBus,
    cad: u8,
    afg_nid: u8,
    mask: u8,
    res: &mut CodecConfigResult,
    diag: &mut AudioDiagReport,
) {
    let m = mask as u16;
    let gpio_verbs = [
        (afg_nid, 0x716, m), // GPIO Enable Mask
        (afg_nid, 0x717, m), // GPIO Direction (Out)
        (afg_nid, 0x715, m), // GPIO Data (High)
    ];
    verbs.send_verbs_batch(platform, cad, &gpio_verbs);
    res.gpio_data = mask;
    diag.dbg_gpio_data = mask;
}

/// Standard-HDA-1.0a-Widget-Walk (DACs, Mixer, Output-Pins + EAPD), geteilt von
/// `intel-hda` und `realtek`.
#[cfg(any(feature = "intel-hda", feature = "realtek"))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn configure_generic_hda_widgets(
    platform: &mut dyn HalPlatform,
    verbs: &mut dyn CodecVerbBus,
    cad: u8,
    afg_nid: u8,
    afg_out_amp_caps: Option<u32>,
    afg_in_amp_caps: Option<u32>,
    res: &mut CodecConfigResult,
) {
    let Some(sub_nodes) = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x04) else {
        res.w_start = 0xFF;
        return;
    };
    let w_start = ((sub_nodes >> 16) & 0xFF) as u8;
    let w_count = (sub_nodes & 0xFF) as u8;
    res.w_start = w_start;
    res.w_count = w_count;

    for i in 0..w_count {
        let nid = w_start.wrapping_add(i);
        let Some(caps) = verbs.send_verb(platform, cad, nid, 0xF00, 0x09) else {
            continue;
        };
        let wtype = (caps >> 20) & 0x0F;
        let is_digital = (caps & (1 << 9)) != 0;
        let has_power_ctl = (caps & (1 << 10)) != 0;
        let has_amp_override = (caps & (1 << 3)) != 0;
        let has_out_amp = (caps & (1 << 2)) != 0;
        let has_in_amp = (caps & (1 << 1)) != 0;

        if has_power_ctl {
            let _ = verbs.send_verb(platform, cad, nid, 0x705, 0x00);
        }

        match wtype {
            // Audio Output (DAC)
            0 if !is_digital => {
                let dac_verbs = [
                    (nid, 0x706, (HDA_STREAM_TAG << 4) as u16),
                    (nid, 0x200, HDA_FMT_48K_16BIT_STEREO),
                ];
                verbs.send_verbs_batch(platform, cad, &dac_verbs);
                if has_out_amp {
                    let w_caps = if has_amp_override {
                        verbs.send_verb(platform, cad, nid, 0xF00, 0x12)
                    } else {
                        None
                    };
                    let gain = safe_gain_from_caps_with_fallback(w_caps, afg_out_amp_caps);
                    let _ = verbs.send_verb(platform, cad, nid, 0x300, 0xB000 | gain);
                }
                res.dac_count = res.dac_count.saturating_add(1);
            }
            // Audio Mixer: Eingangsverstärker entmuten
            2 if has_in_amp => {
                let w_caps = if has_amp_override {
                    verbs.send_verb(platform, cad, nid, 0xF00, 0x0D)
                } else {
                    None
                };
                let gain = safe_gain_from_caps_with_fallback(w_caps, afg_in_amp_caps);
                let _ = verbs.send_verb(platform, cad, nid, 0x300, 0x7000 | gain);
            }
            // Pin Complex (Lautsprecher / Kopfhörer / Line Out)
            4 => {
                let pin_caps = verbs
                    .send_verb(platform, cad, nid, 0xF00, 0x0C)
                    .unwrap_or(0);
                let output_capable = (pin_caps & (1 << 4)) != 0;
                if !output_capable {
                    continue;
                }
                let def_cfg = verbs
                    .send_verb(platform, cad, nid, 0xF1C, 0x00)
                    .unwrap_or(0);
                let connectivity = (def_cfg >> 30) & 0x03;
                let def_dev = (def_cfg >> 20) & 0x0F;
                if connectivity == 1 || !matches!(def_dev, 0..=2) {
                    continue;
                }

                let mut pin_ctl: u16 = 0x40; // OUT_EN
                if def_dev == 2 && (pin_caps & (1 << 3)) != 0 {
                    pin_ctl |= 0x80; // HP_EN
                }
                let mut batch = [(0u8, 0u16, 0u16); 3];
                let mut b_len = 0usize;
                batch[b_len] = (nid, 0x707, pin_ctl);
                b_len += 1;

                if let Some(conn_len) = verbs.send_verb(platform, cad, nid, 0xF00, 0x0E) {
                    if (conn_len & 0x7F) > 1 {
                        batch[b_len] = (nid, 0x701, 0x00);
                        b_len += 1;
                    }
                }

                if (pin_caps & (1 << 16)) != 0 {
                    batch[b_len] = (nid, 0x70C, 0x02);
                    b_len += 1;
                }
                verbs.send_verbs_batch(platform, cad, &batch[..b_len]);

                if has_out_amp {
                    let w_caps = if has_amp_override {
                        verbs.send_verb(platform, cad, nid, 0xF00, 0x12)
                    } else {
                        None
                    };
                    let gain = safe_gain_from_caps_with_fallback(w_caps, afg_out_amp_caps);
                    let _ = verbs.send_verb(platform, cad, nid, 0x300, 0xB000 | gain);
                }
                res.pin_count = res.pin_count.saturating_add(1);
            }
            _ => {}
        }
    }
}
