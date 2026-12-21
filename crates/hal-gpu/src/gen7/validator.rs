//! Trockener PRM-Validator für Intel Gen7 (`8086:0166`) 3-Plane- & `RCS`-Kommandos.
//!
//! Läuft 100 % ohne echte Hardware (Host-Tests & QEMU-Boot-Selbsttest).

use crate::gen7::regs::GGTT_SAFE_BASE_OFFSET;
use crate::planes::{CursorMode, DisplayPipeState};

/// Ergebnis des trockenen Gen7-3-Plane-Selbsttests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gen7DryRunReport {
    pub ggtt_ok: bool,
    pub rcs_ring_ok: bool,
    pub primary_plane_ok: bool,
    pub sprite_plane_ok: bool,
    pub cursor_plane_ok: bool,
    pub passed: bool,
}

/// Validiert Register- und Alignment-Invarianten gegen das Ivy-Bridge-PRM.
pub struct Gen7BatchValidator;

impl Gen7BatchValidator {
    /// Führt den vollständigen Stufe-0-Dry-Run gegen den aktuellen `DisplayPipeState` aus.
    pub fn validate_3plane_state(
        pipe: &DisplayPipeState,
        ggtt_sprite_addr: u64,
        ggtt_cursor_addr: u64,
        rcs_ring_bytes: usize,
    ) -> Gen7DryRunReport {
        // GGTT: kollisionsfrei >= 64 MiB und 4-KiB-aligned.
        let ggtt_ok = ggtt_sprite_addr >= GGTT_SAFE_BASE_OFFSET
            && (ggtt_sprite_addr & 0xFFF) == 0
            && ggtt_cursor_addr >= GGTT_SAFE_BASE_OFFSET
            && (ggtt_cursor_addr & 0x3FFF) == 0; // Cursor braucht 16-KiB-Alignment!

        // RCS-Ring: 4-KiB-Vielfaches, mind. 4 KiB, max. 2 MiB.
        let rcs_ring_ok =
            (4096..=2 * 1024 * 1024).contains(&rcs_ring_bytes) && (rcs_ring_bytes & 0xFFF) == 0;

        // Primary Plane: Bildschirm-Dimensionen gültig.
        let primary_plane_ok = pipe.screen_width > 0 && pipe.screen_height > 0;

        // Sprite Plane: 64-Byte-Stride-Alignment, positive Größe, Color Key 24-Bit.
        let sprite_plane_ok = if pipe.sprite.enabled {
            pipe.sprite.width > 0
                && pipe.sprite.height > 0
                && pipe.sprite.stride_bytes >= pipe.sprite.width * 4
                && (pipe.sprite.stride_bytes & 63) == 0
                && (pipe.sprite.lin_offset_bytes & 63) == 0
                && (pipe.sprite.color_key_rgb & 0xFF00_0000) == 0
        } else {
            true
        };

        // Cursor Plane: gültiger ARGB-Modus.
        let cursor_plane_ok = matches!(
            pipe.cursor.mode,
            CursorMode::Disabled
                | CursorMode::Argb64x64
                | CursorMode::Argb128x128
                | CursorMode::Argb256x256
        );

        let passed =
            ggtt_ok && rcs_ring_ok && primary_plane_ok && sprite_plane_ok && cursor_plane_ok;

        Gen7DryRunReport {
            ggtt_ok,
            rcs_ring_ok,
            primary_plane_ok,
            sprite_plane_ok,
            cursor_plane_ok,
            passed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planes::DisplayPipeState;

    #[test]
    fn validator_accepts_valid_3plane_config() {
        let mut pipe = DisplayPipeState::new(1280, 800);
        pipe.sprite.enabled = true;
        pipe.sprite.width = 1200;
        pipe.sprite.height = 728;
        pipe.sprite.stride_bytes = 1216 * 4;
        pipe.cursor.mode = CursorMode::Argb64x64;

        let rep = Gen7BatchValidator::validate_3plane_state(
            &pipe,
            GGTT_SAFE_BASE_OFFSET,
            GGTT_SAFE_BASE_OFFSET + 0x0040_0000,
            32 * 1024,
        );
        assert!(rep.passed);
    }

    #[test]
    fn validator_rejects_misaligned_cursor_or_sprite_stride() {
        let mut pipe = DisplayPipeState::new(1280, 800);
        pipe.sprite.enabled = true;
        pipe.sprite.width = 100;
        pipe.sprite.height = 100;
        pipe.sprite.stride_bytes = 101 * 4; // nicht 64-Byte-aligned!
        pipe.cursor.mode = CursorMode::Argb64x64;

        let rep = Gen7BatchValidator::validate_3plane_state(
            &pipe,
            GGTT_SAFE_BASE_OFFSET,
            GGTT_SAFE_BASE_OFFSET + 0x1000, // nicht 16-KiB-aligned!
            32 * 1024,
        );
        assert!(!rep.passed);
        assert!(!rep.sprite_plane_ok);
        assert!(!rep.ggtt_ok);
    }
}
