//! Spezialisierte Audio-Strategie für MacBook A1181 (`MacBook5,2`: Nvidia MCP79 +
//! Realtek `ALC885`/`ALC889A`).
//!
//! Der Nvidia-MCP79-`CORBRP_SELF_CLEAR`-Quirk liegt im gemeinsamen Transport
//! (`transport.rs`); der Standard-HDA-Widget-Walk und die PCI-Vorbereitung werden
//! ohne Code-Duplikation über `strategy/mod.rs` geteilt.

use ferrum_common::{AudioStrategyKind, HalPlatform, PciConfigBus};

use super::{
    apply_afg_gpio, configure_generic_hda_widgets, find_afg_nid, power_up_afg_and_calibrate_tsc,
    prepare_standard_hda_controller, AudioChipStrategy, CodecConfigResult, CodecVerbBus,
    CODEC_ALC885, CODEC_ALC889,
};
use crate::transport::{AudioDiagReport, HdaPciDevice};

/// Statische Zero-Sized-Instanz der Realtek-ALC885/889-Strategie.
pub static REALTEK_STRATEGY: RealtekStrategy = RealtekStrategy;

/// Strategie für **MacBook A1181 (`MacBook5,2`)** (`10DE:0AC0` + `10EC:0885`/`0889`).
pub struct RealtekStrategy;

impl AudioChipStrategy for RealtekStrategy {
    fn kind(&self) -> AudioStrategyKind {
        AudioStrategyKind::Realtek
    }

    fn name(&self) -> &'static str {
        "realtek-alc885"
    }

    fn controller_priority(&self, dev: &HdaPciDevice) -> u8 {
        match (dev.vendor_id, dev.device_id) {
            // A1181 MacBook5,2 (Nvidia MCP79 HDA)
            (0x10DE, 0x0AC0) => 95,
            // QEMU ICH9 / ICH6 (Fallback, falls nur `realtek` aktiv ist)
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
        prepare_standard_hda_controller(platform, pci, dev, diag);
    }

    fn supports_codec(&self, vendor_id: u32, _subsystem_id: u32) -> bool {
        matches!(vendor_id, CODEC_ALC885 | CODEC_ALC889)
    }

    fn configure_codec(
        &self,
        platform: &mut dyn HalPlatform,
        verbs: &mut dyn CodecVerbBus,
        cad: u8,
        vendor_id: u32,
        subsystem_id: u32,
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

        // Apple MacBook5,2 (Realtek ALC885/ALC889A, Subsystem-Vendor 0x106B):
        // Interne Lautsprecher-/Kopfhörer-Endstufe über GPIO0/GPIO1 freischalten.
        if matches!(vendor_id, CODEC_ALC885 | CODEC_ALC889) && (subsystem_id >> 16) == 0x106B {
            apply_afg_gpio(platform, verbs, cad, afg_nid, 0x03, &mut res, diag);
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
