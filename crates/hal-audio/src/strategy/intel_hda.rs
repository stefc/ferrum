//! Standard-Intel-HDA-Strategie für MacBook Pro A1278 / A1425 (`CS4206/4207`) und QEMU.
//!
//! PCI-Vorbereitung, AFG-GPIO-Hilfsfunktion und der Standard-HDA-Widget-Walk liegen
//! gemeinsam mit `realtek.rs` in `strategy/mod.rs`.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use super::{
    apply_afg_gpio, configure_generic_hda_widgets, find_afg_nid, power_up_afg_and_calibrate_tsc,
    prepare_standard_hda_controller, AudioChipStrategy, CodecConfigResult, CodecVerbBus,
    CODEC_CS4206, CODEC_CS4207,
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
            // A1181 MacBook2,1–4,1 (Intel ICH7-M / ICH8-M)
            (0x8086, 0x27D8) | (0x8086, 0x284B) => 90,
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
        prepare_standard_hda_controller(platform, pci, dev, diag);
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
            apply_afg_gpio(platform, verbs, cad, afg_nid, 0x0E, &mut res, diag);
        }

        configure_generic_hda_widgets(
            platform,
            verbs,
            cad,
            afg_nid,
            afg_out_amp_caps,
            afg_in_amp_caps,
            &mut res,
        );
        res
    }
}
