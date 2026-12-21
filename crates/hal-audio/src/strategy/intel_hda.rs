//! Standard-Intel-HDA-Strategie für MacBook Pro A1278 / A1425 (`CS4206/4207`) und QEMU.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use super::{
    ensure_pci_power_d0, find_afg_nid, pci_read_u16, pci_read_u8, pci_write_u16, pci_write_u8,
    power_up_afg_and_calibrate_tsc, safe_gain_from_caps_with_fallback, AudioChipStrategy,
    CodecConfigResult, CodecVerbBus, CODEC_CS4206, CODEC_CS4207, HDA_FMT_48K_16BIT_STEREO,
    HDA_STREAM_TAG,
};
use crate::transport::{AudioDiagReport, HdaPciDevice};

/// Statische Zero-Sized-Instanz der Standard-Intel-HDA-Strategie.
pub static INTEL_HDA_STRATEGY: IntelHdaStrategy = IntelHdaStrategy;

/// Standard-Intel-HDA-Pfad (Intel 6/7 Series & ICH9, `TCSEL=0`, HDA-1.0a-Widget-Walk).
pub struct IntelHdaStrategy;

impl AudioChipStrategy for IntelHdaStrategy {
    fn kind(&self) -> AudioStrategyKind {
        AudioStrategyKind::IntelHda
    }

    fn name(&self) -> &'static str {
        "intel-hda"
    }

    fn controller_priority(&self, dev: &HdaPciDevice) -> u8 {
        match (dev.vendor_id, dev.device_id) {
            // A1278 / A1425 PCH (Intel 6/7 Series)
            (0x8086, 0x1C20) | (0x8086, 0x1E20) => 100,
            // QEMU ICH9 / ICH6
            (0x8086, 0x293E) | (0x8086, 0x2668) => 80,
            // Andere analoge Nicht-HDMI-Controller
            _ if !dev.is_hdmi_audio() => 50,
            // HDMI-Display-Audio nur als letzter Fallback
            _ => 10,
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

        // Intel PCH: Traffic Class Select (Reg 0x44) auf TC0 setzen (DMA-Kohärenz).
        if dev.vendor_id == 0x8086 {
            let tcsel = pci_read_u8(pci, dev.bus, dev.dev, dev.func, 0x44);
            pci_write_u8(pci, dev.bus, dev.dev, dev.func, 0x44, tcsel & !0x07);
        }
    }

    fn supports_codec(&self, vendor_id: u32, _subsystem_id: u32) -> bool {
        matches!(vendor_id, CODEC_CS4206 | CODEC_CS4207)
    }

    fn configure_codec(
        &self,
        platform: &mut dyn HalPlatform,
        verbs: &mut dyn CodecVerbBus,
        cad: u8,
        vendor_id: u32,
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

        let afg_out_amp_caps = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x12);
        let afg_in_amp_caps = verbs.send_verb(platform, cad, afg_nid, 0xF00, 0x0D);

        // MacBook Pro A1278 / A1425 (Cirrus Logic CS4206/CS4207):
        // Interne Lautsprecher- und Kopfhörer-Endstufen hängen an GPIO1/2/3 (Maske 0x0E).
        if matches!(vendor_id, CODEC_CS4206 | CODEC_CS4207) {
            let gpio_verbs = [
                (afg_nid, 0x716, 0x0E), // GPIO Enable Mask
                (afg_nid, 0x717, 0x0E), // GPIO Direction (Out)
                (afg_nid, 0x715, 0x0E), // GPIO Data (High)
            ];
            verbs.send_verbs_batch(platform, cad, &gpio_verbs);
            res.gpio_data = 0x0E;
            diag.dbg_gpio_data = 0x0E;
        }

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

        res
    }
}
