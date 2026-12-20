//! Spezialisierte Audio-Strategie für MacBook Pro A1502 (`CS4208` + Wildcat/Lynx Point-LP).
//!
//! Basiert auf den Linux-ALSA-Profilen `CS4208_MBP11` (`SSID 106b:7b00`) und
//! `azx_init_pci()` in `sound/pci/hda/hda_intel.c`.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use super::{
    ensure_pci_power_d0, find_afg_nid, pci_read_u16, pci_read_u8, pci_write_u16, pci_write_u8,
    power_up_afg_and_calibrate_tsc, safe_gain_from_caps_with_fallback, AudioChipStrategy,
    CodecConfigResult, CodecVerbBus, CODEC_CS4208, HDA_FMT_48K_16BIT_STEREO, HDA_STREAM_TAG,
};
use crate::transport::{AudioDiagReport, HdaPciDevice};

/// Vendor-Processing-Widget des `CS4208` (`CS4208_VENDOR_NID`).
pub const CS4208_VENDOR_NID: u8 = 0x24;

/// Koeffizienten-Initialisierung für `CS4208` nach `GCTL.CRST` (`cs4208_coef_init_verbs`).
pub const CS4208_COEF_INIT: &[(u16, u16)] = &[
    (0x0000, 0x0080),
    (0x0004, 0x0C04),
    (0x0005, 0x1000),
    (0x001D, 0x0BF6),
    (0x0033, 0x0001),
    (0x0034, 0x1C01),
];

/// PCI-Register auf Intel Wildcat/Lynx Point-LP.
pub const INTEL_HDA_CGCTL: u8 = 0x48;
pub const INTEL_HDA_CGCTL_MISCBDCGE: u32 = 1 << 6;
pub const INTEL_SCH_HDA_DEVC: u8 = 0x78;
pub const INTEL_SCH_HDA_DEVC_NOSNOOP: u16 = 1 << 11;

/// Bekannte Bi-Amped-Pin-NIDs auf `CS4208_MBP11` (MacBook Pro A1502).
pub const PIN_HP: u8 = 0x10;
pub const PIN_TWEETER: u8 = 0x12;
pub const PIN_WOOFER: u8 = 0x13;
pub const PIN_SPDIF: u8 = 0x21;

/// Statische Zero-Sized-Instanz der Cirrus-CS4208-Strategie.
pub static CIRRUS_STRATEGY: CirrusStrategy = CirrusStrategy;

/// Strategie für **MacBook Pro A1502** (`8086:9CA0`/`9C20`/`8C20` + `1013:4208`).
pub struct CirrusStrategy;

impl AudioChipStrategy for CirrusStrategy {
    fn kind(&self) -> AudioStrategyKind {
        AudioStrategyKind::Cirrus
    }

    fn name(&self) -> &'static str {
        "cirrus-cs4208"
    }

    fn controller_priority(&self, dev: &HdaPciDevice) -> u8 {
        match (dev.vendor_id, dev.device_id) {
            // Wildcat Point-LP (A1502 2015) / Lynx Point-LP (A1502 2013/2014) / 8 Series
            (0x8086, 0x9CA0) | (0x8086, 0x9C20) | (0x8086, 0x8C20) => 120,
            // QEMU & andere analoge Controller (falls nur `cirrus` aktiv)
            (0x8086, 0x293E) | (0x8086, 0x2668) => 40,
            _ if !dev.is_hdmi_audio() => 30,
            _ => 5,
        }
    }

    fn prepare_controller(
        &self,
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

        if dev.vendor_id == 0x8086 {
            // Traffic Class auf TC0 (snooped DMA).
            let tcsel = pci_read_u8(pci, dev.bus, dev.dev, dev.func, 0x44);
            pci_write_u8(pci, dev.bus, dev.dev, dev.func, 0x44, tcsel & !0x07);

            // LP-PCH Quirk 1: MISCBDCGE (Bit 6) in CGCTL (0x48) löschen -> verhindert
            // Dynamic Backbone Clock Gating des DMA-Streams.
            if matches!(dev.device_id, 0x9CA0 | 0x9C20 | 0x8C20) {
                let cgctl = pci.read_u32(dev.bus, dev.dev, dev.func, INTEL_HDA_CGCTL);
                let new_cgctl = cgctl & !INTEL_HDA_CGCTL_MISCBDCGE;
                pci.write_u32(dev.bus, dev.dev, dev.func, INTEL_HDA_CGCTL, new_cgctl);
                diag.dbg_cgctl = pci.read_u32(dev.bus, dev.dev, dev.func, INTEL_HDA_CGCTL);

                // LP-PCH Quirk 2: NOSNOOP (Bit 11) in DEVC (0x78) löschen -> kohärentes DMA.
                let devc = pci_read_u16(pci, dev.bus, dev.dev, dev.func, INTEL_SCH_HDA_DEVC);
                let new_devc = devc & !INTEL_SCH_HDA_DEVC_NOSNOOP;
                pci_write_u16(
                    pci,
                    dev.bus,
                    dev.dev,
                    dev.func,
                    INTEL_SCH_HDA_DEVC,
                    new_devc,
                );
                diag.dbg_devc = pci_read_u16(pci, dev.bus, dev.dev, dev.func, INTEL_SCH_HDA_DEVC);
            }
        }
    }

    fn supports_codec(&self, vendor_id: u32, subsystem_id: u32) -> bool {
        vendor_id == CODEC_CS4208 || subsystem_id == 0x106B_7B00
    }

    fn configure_codec(
        &self,
        platform: &mut dyn HalPlatform,
        verbs: &mut dyn CodecVerbBus,
        cad: u8,
        _vendor_id: u32,
        _subsystem_id: u32,
        tsc_hz: u64,
        diag: &mut AudioDiagReport,
    ) -> CodecConfigResult {
        let mut res = CodecConfigResult::default();
        let afg_nid = match find_afg_nid(platform, verbs, cad) {
            Ok(nid) => nid,
            Err((code, start, count)) => {
                res.afg_nid = code;
                res.w_start = start;
                res.w_count = count;
                res.measured_tsc_hz = tsc_hz;
                return res;
            }
        };
        res.afg_nid = afg_nid;
        res.measured_tsc_hz = power_up_afg_and_calibrate_tsc(platform, verbs, cad, afg_nid, tsc_hz);

        // 1. Vendor-Processing-Widget NID 0x24 einschalten & cs4208_coef_init_verbs senden.
        let _ = verbs.send_verb(platform, cad, CS4208_VENDOR_NID, 0x703, 0x01); // PROC_ON
        for &(idx, val) in CS4208_COEF_INIT {
            let coef_pair = [
                (CS4208_VENDOR_NID, 0x500, idx), // SET_COEF_INDEX
                (CS4208_VENDOR_NID, 0x400, val), // SET_PROC_COEF
            ];
            verbs.send_verbs_batch(platform, cad, &coef_pair);
        }

        // 2. AFG-Amp-Capabilities als Fallback auslesen (für Widgets ohne eigenes Override).
        let afg_out_amp_caps = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x12);
        let afg_in_amp_caps = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x0D);

        // 3. Alle Widgets enumerieren und konfigurieren.
        let Some(sub_nodes) = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x04) else {
            res.w_start = 0xFF;
            return res;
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
                // Audio Output (DAC): 0x02 (HP), 0x03 (Tweeter), 0x04 (Woofer)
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
                // Pin Complex: SPDIF 0x21 abschalten, Bi-Amped Pins 0x10/0x12/0x13 explizit aktivieren
                4 => {
                    if nid == PIN_SPDIF {
                        let _ = verbs.send_verb(platform, cad, PIN_SPDIF, 0x707, 0x00);
                        continue;
                    }
                    let pin_caps = verbs
                        .send_verb(platform, cad, nid, 0xF00, 0x0C)
                        .unwrap_or(0);
                    let is_mbp11_out = matches!(nid, PIN_HP | PIN_TWEETER | PIN_WOOFER);
                    let output_capable = (pin_caps & (1 << 4)) != 0 || is_mbp11_out;
                    if !output_capable {
                        continue;
                    }
                    if !is_mbp11_out {
                        let def_cfg = verbs
                            .send_verb(platform, cad, nid, 0xF1C, 0x00)
                            .unwrap_or(0);
                        let connectivity = (def_cfg >> 30) & 0x03;
                        let def_dev = (def_cfg >> 20) & 0x0F;
                        if connectivity == 1 || !matches!(def_dev, 0..=2) {
                            continue;
                        }
                    }

                    let mut pin_ctl: u16 = 0x40; // OUT_EN
                    if nid == PIN_HP && (pin_caps & (1 << 3)) != 0 {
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
                        batch[b_len] = (nid, 0x70C, 0x02); // EAPD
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

        // Sicherheitshalber Pin 0x21 (SPDIF) auch dann abschalten, wenn es außerhalb w_count liegt.
        let _ = verbs.send_verb(platform, cad, PIN_SPDIF, 0x707, 0x00);

        // 4. PinSense auf Kopfhörerbuchse (0x10) prüfen & Endstufen-GPIOs nach Widget-Konfig freigeben.
        let sense = verbs
            .send_verb(platform, cad, PIN_HP, 0xF09, 0x00)
            .unwrap_or(0);
        let hp_plugged = (sense & (1 << 31)) != 0;
        let gpio_data: u8 = if hp_plugged { 0x03 } else { 0x01 };

        let gpio_verbs = [
            (afg_nid, 0x716, 0x03),             // GPIO Enable Mask (GPIO0 + GPIO1)
            (afg_nid, 0x717, 0x03),             // GPIO Direction (Out)
            (afg_nid, 0x715, gpio_data as u16), // GPIO Data (0x01 Speaker / 0x03 HP)
        ];
        verbs.send_verbs_batch(platform, cad, &gpio_verbs);
        res.gpio_data = gpio_data;
        diag.dbg_gpio_data = gpio_data;

        // 10 ms Settle-Zeit für die analogen Endstufen.
        platform.stall_us(10_000);

        res
    }
}
