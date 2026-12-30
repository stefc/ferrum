//! Geteilter `#![no_std]`-`FGF v1.0`-Decoder und Rasterizer für Bootloader (`Tier 1 Small`)
//! und Kernel (`Tier 2/3 Medium/Large`).
//!
//! Implementiert [`docs/FGF_SPEC.md`](../../../docs/FGF_SPEC.md) strikt unter `#![forbid(unsafe_code)]`:
//! - [`BootFgfDecoder`]: `Tier 1 Small`, `0 B` Heap, reine Integer-/Fixpunkt-Arithmetik (`Q12.4`),
//!   normatives $O(1)$-Tier-Skipping für höhere Chunks & Glyphen.
//! - [`KernelFgfDecoder`]: `Tier 2/3 Medium/Large`, `I12_EM`/`I16_EM`, `LP`, `CR`, `EA`, `SUBR`/`CALL`,
//!   `EXT_METRICS` (Double-Width), `EXT_HINT`, `EXT_KERN_LIGA`, `EXT_COLR`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod bitstream;
pub mod crc32;
pub mod header;
#[cfg(any(feature = "tier1", test))]
pub mod raster;
#[cfg(any(feature = "tier1", test))]
pub mod tier1;
#[cfg(any(feature = "tier2", test))]
pub mod tier3;

pub use bitstream::{
    BitReader, MAX_CALL_DEPTH, MAX_DERIVE_DEPTH, MAX_OPCODES_PER_GLYPH, MAX_SEGMENTS_PER_GLYPH,
};
pub use crc32::crc32_ieee;
pub use header::{
    ExtChunk, ExtChunkIter, FgfError, FgfHeader, GlyphDirEntry, EXT_TAG_ANCHOR, EXT_TAG_COLR,
    EXT_TAG_HINT, EXT_TAG_KERN_LIGA, EXT_TAG_METRICS, EXT_TAG_UVS_ITAL, EXT_TAG_VAR, FGF_MAGIC,
};
#[cfg(any(feature = "tier1", test))]
pub use raster::{dist_sq_seg_q4, rasterize_segments_sdf_q4};
#[cfg(any(feature = "tier2", test))]
pub use raster::{embolden_closed_edges, rasterize_edges_ssaa, rasterize_edges_winding};
#[cfg(any(feature = "tier1", test))]
pub use tier1::{BootFgfDecoder, BootGlyphEval, SegQ4, BOOT_DECODER_MAX_TIER};
#[cfg(any(feature = "tier2", test))]
pub use tier3::{
    FgfEdgeF32, FgfHintData, FgfLigature, FgfStyleReq, KernelFgfDecoder, KernelGlyphEval,
    KERNEL_DECODER_MAX_TIER,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc32::crc32_ieee;
    use std::vec::Vec;

    /// Hilfsfunktion zum Erzeugen kleiner synthetischer `FGF v1.0`-Dateien in Host-Tests.
    #[allow(clippy::too_many_arguments)]
    fn build_test_fgf(
        coord_fmt: u8,
        y_down: bool,
        op_mask: u32,
        feat_mask: u16,
        em: u16,
        cap_h: u16,
        ext_chunks: &[u8],
        glyphs: &[(u32, u8, u8, u8, u8, u8, &[u8], u16)],
        subrs: &[(&[u8], u16)],
    ) -> Vec<u8> {
        let mut min_t = 7u8;
        let mut max_t = 0u8;
        for g in glyphs {
            min_t = min_t.min(g.5);
            max_t = max_t.max(g.5);
        }
        let mut p = 0usize;
        while p + 4 <= ext_chunks.len() {
            let ct = ext_chunks[p + 1];
            let words = u16::from_le_bytes([ext_chunks[p + 2], ext_chunks[p + 3]]) as usize;
            max_t = max_t.max(ct);
            p += 4 + words * 4;
        }
        let coord_prec = (coord_fmt & 0x0F) | (if y_down { 1 << 4 } else { 0 });
        let tier_flags = (min_t & 7) | ((max_t & 7) << 3) | (1 << 7);

        let mut payload = Vec::new();
        let mut subr_dir = Vec::new();
        for &(sb, sblen) in subrs {
            let off = payload.len() as u32;
            payload.extend_from_slice(sb);
            let w = (off & 0x000F_FFFF) | (((sblen as u32) & 0x0FFF) << 20);
            subr_dir.extend_from_slice(&w.to_le_bytes());
        }

        let mut g_dir = Vec::new();
        for &(cp, kind, smode, sjoin, cadv, rtier, blob, blen) in glyphs {
            let poff = if kind == 0 {
                0u32
            } else {
                payload.len() as u32
            };
            if kind != 0 {
                payload.extend_from_slice(blob);
            }
            let w0 = (cp & 0x1F_FFFF)
                | (((kind as u32) & 3) << 21)
                | (((smode as u32) & 7) << 23)
                | (((sjoin as u32) & 1) << 26)
                | (((cadv as u32) & 1) << 27)
                | (((rtier as u32) & 7) << 28);
            let w1 = (poff & 0x000F_FFFF) | (((blen as u32) & 0x0FFF) << 20);
            g_dir.extend_from_slice(&w0.to_le_bytes());
            g_dir.extend_from_slice(&w1.to_le_bytes());
        }

        let mut body = Vec::with_capacity(
            64 + ext_chunks.len() + g_dir.len() + subr_dir.len() + payload.len(),
        );
        body.extend_from_slice(&FGF_MAGIC);
        body.push(1); // version_major
        body.push(0); // version_minor
        body.push(coord_prec);
        body.push(tier_flags);
        body.extend_from_slice(&op_mask.to_le_bytes());
        body.extend_from_slice(&feat_mask.to_le_bytes());
        body.extend_from_slice(&em.to_le_bytes());
        body.extend_from_slice(&(cap_h as i16).to_le_bytes());
        body.extend_from_slice(&(-((em - cap_h) as i16)).to_le_bytes());
        body.extend_from_slice(&cap_h.to_le_bytes());
        body.extend_from_slice(&(cap_h * 7 / 10).to_le_bytes());
        body.extend_from_slice(&100u16.to_le_bytes()); // default_advance
        body.push(40); // base_weight_div10
        body.push(0x8B); // weight_gain
        body.push(18u8); // italic_slope_q1_7
        body.push(0x8A); // optical_and_lower
        body.push(38); // super_scale
        body.push(45u8); // super_rise
        body.push(38); // sub_scale
        body.push((-18i8) as u8); // sub_drop
        body.extend_from_slice(&(glyphs.len() as u16).to_le_bytes());
        body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        body.extend_from_slice(&(subrs.len() as u16).to_le_bytes());
        body.extend_from_slice(&((ext_chunks.len() / 4) as u16).to_le_bytes());
        let name = b"TestFGF";
        body.push(name.len() as u8);
        body.extend_from_slice(name);
        body.resize(64, 0);
        body.extend_from_slice(ext_chunks);
        body.extend_from_slice(&g_dir);
        body.extend_from_slice(&subr_dir);
        body.extend_from_slice(&payload);
        let crc = crc32_ieee(&body);
        body.extend_from_slice(&crc.to_le_bytes());
        body
    }

    fn load_repo_font(rel: &str) -> Vec<u8> {
        static BUILD_ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel);
        // Genau einmal serialisiert prüfen/erzeugen (verhindert parallele Schreib-Races
        // zwischen Host-Tests, wenn `target/fonts/` auf CI-Runnern noch leer ist).
        BUILD_ONCE.get_or_init(|| {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let boot = root.join("target/fonts/boot.fgf");
            let jb = root.join("target/fonts/jetbrains-mono.fgf");
            if !boot.exists() || !jb.exists() {
                let status = std::process::Command::new("python3")
                    .arg(root.join("scripts/build-fgf-fonts.py"))
                    .status()
                    .expect("build-fgf-fonts.py konnte nicht gestartet werden");
                assert!(status.success(), "build-fgf-fonts.py fehlgeschlagen");
            }
        });
        std::fs::read(&p).expect("generierte Font-Datei nicht lesbar")
    }

    #[test]
    fn decodes_all_19_normative_spec_vectors() {
        // 1. Produktiver Tier-1-Font (`boot.fgf`: M, L, HV, Z, Q, A, CIRC, SYM_VERT, KIND_DERIVED)
        let boot_raw = load_repo_font("target/fonts/boot.fgf");
        let boot_dec = BootFgfDecoder::parse(&boot_raw).expect("boot.fgf muss in Tier 1 parsen");
        assert_eq!(boot_dec.header().max_file_tier, 1);
        assert!(boot_dec.header().glyph_count >= 100);
        for cp in [
            0x0000u32,
            b'A' as u32,
            b'O' as u32,
            0x03DC,
            0x03A9,
            0x03A3,
            0x00B2,
            0x00B7,
        ] {
            let mut segs = Vec::new();
            let ev = boot_dec
                .eval_codepoint_q4(cp, 32 * 16, false, |s| segs.push(s))
                .expect("boot.fgf Glyphe muss evaluieren");
            assert!(
                ev.segment_count > 0,
                "boot.fgf U+{cp:04X} lieferte 0 Segmente"
            );
        }

        // 2. Produktiver Tier-2/3-Font (`jetbrains-mono.fgf`: I12_EM, LP, CR, EA, SUBR/CALL,
        //    EXT_METRICS Double-Width, EXT_HINT, EXT_KERN_LIGA, EXT_COLR)
        let jb_raw = load_repo_font("target/fonts/jetbrains-mono.fgf");
        let jb_dec =
            KernelFgfDecoder::parse(&jb_raw).expect("jetbrains-mono.fgf muss in Tier 3 parsen");
        assert!(jb_dec.header().max_file_tier >= 2);
        assert!(jb_dec.header().monospace);
        assert_eq!(jb_dec.hint.blue_count, 3);
        assert_eq!(jb_dec.hint.stem_count, 2);
        assert_eq!(jb_dec.ligature_count(), 6);
        assert!(jb_dec.match_ligature(b'-' as u32, b'>' as u32).is_some());
        assert!(jb_dec.match_ligature(b'=' as u32, b'>' as u32).is_some());

        // Alle kritischen Codepoints inkl. PUA, Double-Width, Ligatur, EXT_COLR auswerten
        for cp in [
            b'A' as u32,
            0x00C4,
            0x20AC,
            0x03DC,
            0x03A9,
            0x03A3,
            0x2192,
            0xE0A0,
            0xE0B0,
            0xE700,
            0xE7A8,
            0xF179,
            0x110000,
        ] {
            let gid = jb_dec.find_gid(cp).expect("Codepoint muss existieren");
            let mut edges = Vec::new();
            let ev = jb_dec
                .eval_gid(gid, FgfStyleReq::default(), |e| edges.push(e))
                .expect("jetbrains-mono.fgf Glyphe muss evaluieren");
            assert!(ev.edge_count > 0, "U+{cp:04X} lieferte 0 Kanten");
            if cp == 0xE700 {
                assert!(
                    ev.has_color_layers,
                    "U+E700 muss EXT_COLR-Farbschichten melden"
                );
                assert!(ev.double_width, "U+E700 muss Double-Width melden");
            }
            if cp == 0xE7A8 || cp == 0xF179 || cp == 0x110000 {
                assert!(ev.double_width, "U+{cp:04X} muss Double-Width melden");
            }
        }
    }

    #[test]
    fn tier1_boot_decoder_skips_higher_tier_chunks_and_glyphs_in_o1() {
        // Synthetischer Mixed-Tier-Font (coord_fmt=U8, aber Section-2 Tier-3-TLV + Tier-3-Glyphe 'X')
        // EXT_COLR-Dummy-Chunk: tag=0x06, req_tier=3, words=2 (8 B Payload)
        let ext_chunk = [0x06u8, 3, 2, 0, 1, 2, 3, 4, 5, 6, 7, 8];
        // Glyphe 0 (.notdef, Tier 0): OP_M (0) (10,10) + OP_L (1) (90,90) mit op_mask=(1<<0)|(1<<1) => w_op=1
        // Bits: 0 (M), 00001010 (10), 00001010 (10), 1 (L), 01011010 (90), 01011010 (90) = 34 Bits
        let notdef_blob: [u8; 5] = [0x05, 0x05, 0x56, 0x96, 0x80]; // 34 Bits sauber genullt
                                                                   // Glyphe 1 ('X', Tier 3): absichtlich kaputter/unbekannter Payload -> darf NICHT gelesen werden!
        let bad_tier3_blob: [u8; 2] = [0xFF, 0xFF];

        let raw = build_test_fgf(
            2, // U8
            true,
            (1 << 0) | (1 << 1),
            0x0100,
            160,
            140,
            &ext_chunk,
            &[
                (0x0000, 1, 0, 0, 0, 0, &notdef_blob, 34),
                (b'X' as u32, 1, 0, 0, 0, 3, &bad_tier3_blob, 16),
            ],
            &[],
        );

        let dec =
            BootFgfDecoder::parse(&raw).expect("Tier-1-Decoder darf Mixed-Tier nicht ablehnen");
        assert_eq!(dec.header().max_file_tier, 3);
        assert_eq!(
            dec.skipped_ext_chunks(),
            1,
            "Tier-3-TLV muss in O(1) übersprungen werden"
        );

        // Tier-3-Glyphe 'X' wird in O(1) übersprungen und fällt sauber auf .notdef zurück (kein Fehler!)
        let mut segs = Vec::new();
        let ev = dec
            .eval_codepoint_q4(b'X' as u32, 32 * 16, false, |s| segs.push(s))
            .expect("Tier-3-Glyphe muss graceful auf .notdef fallen");
        assert!(ev.skipped_higher_tier);
        assert_eq!(ev.segment_count, 1, ".notdef-Segment muss gerendert werden");
    }

    #[test]
    fn rejects_1bit_crc_tamper_and_caps_malicious_call_depth() {
        // 1. 1-Bit-Flip in boot.fgf -> zwingend Err(BadCrc32)
        let mut tampered = load_repo_font("target/fonts/boot.fgf");
        tampered[40] ^= 0x01;
        assert_eq!(
            BootFgfDecoder::parse(&tampered).unwrap_err(),
            FgfError::BadCrc32
        );
        assert_eq!(
            KernelFgfDecoder::parse(&tampered).unwrap_err(),
            FgfError::BadCrc32
        );

        // 2. Zyklischer SUBR-CALL-Stream (> MAX_CALL_DEPTH = 4) -> zwingend Err(CallDepthExceeded)
        // op_mask = (1 << OP_CALL) => w_op = 1, local idx 0 = OP_CALL (14)
        // OP_CALL: local(0,1b), wide(0,1b), sid(0,7b), xf(0,3b), anc(0,2b) = 14 Bits (alle 0)
        let subr_cycle: [u8; 2] = [0x00, 0x00];
        let raw_cycle = build_test_fgf(
            2,
            false,
            1 << 14, // OP_CALL
            0x0004,
            160,
            140,
            &[],
            &[(b'A' as u32, 1, 0, 0, 0, 2, &subr_cycle, 14)],
            &[(&subr_cycle, 14)],
        );
        let dec = KernelFgfDecoder::parse(&raw_cycle).expect("Container ist strukturell gültig");
        let err = dec.eval_gid(0, FgfStyleReq::default(), |_| {}).unwrap_err();
        assert_eq!(err, FgfError::CallDepthExceeded);
    }

    #[test]
    fn boot_fgf_renders_ferrum_greek_brand_and_ascii_banners() {
        let boot_raw = load_repo_font("target/fonts/boot.fgf");
        let dec = BootFgfDecoder::parse(&boot_raw).expect("boot.fgf muss parsen");

        for text in ["ϜerrumΩΣ", "PF PAGE FAULT", "v0.13.0"] {
            let w_px = dec.measure_text_px(text, 28, 2);
            assert!(w_px > 20, "Text '{text}' hat ungültige Breite {w_px}");

            let mut total_covered = 0usize;
            for ch in text.chars() {
                if ch == ' ' {
                    continue;
                }
                let mut segs = Vec::new();
                let ev = dec
                    .eval_codepoint_q4(ch as u32, 28 * 16, ch == 'Ω', |s| segs.push(s))
                    .expect("Zeichen muss evaluieren");
                assert!(ev.segment_count > 0, "Zeichen '{ch}' erzeugte 0 Segmente");
                let mut alpha = std::vec![0u8; 40 * 40];
                let cov = rasterize_segments_sdf_q4(&segs, 16, 40, 40, &mut alpha);
                total_covered += cov;
            }
            assert!(
                total_covered > 50,
                "Banner '{text}' lieferte zu wenig Coverage ({total_covered})"
            );
        }
    }

    const fn edge(x0: f32, y0: f32, x1: f32, y1: f32) -> FgfEdgeF32 {
        FgfEdgeF32 {
            x0,
            y0,
            x1,
            y1,
            stroke_r: 0.0,
            rgba: [0, 0, 0, 0],
        }
    }

    #[test]
    fn ssaa_4x4_produces_smooth_horizontal_and_vertical_antialiasing() {
        // Schräges Dreieck (CW bei y_axis_down=false) -> 4x4 SSAA muss deutlich mehr als 4
        // unterschiedliche Zwischen-Alpha-Stufen (0 < a < 255) erzeugen.
        let tri = [
            edge(100.0, 100.0, 260.0, 820.0),
            edge(260.0, 820.0, 520.0, 160.0),
            edge(520.0, 160.0, 100.0, 100.0),
        ];
        let mut alpha = std::vec![0u8; 16 * 28];
        let cov = rasterize_edges_ssaa(&tri, 12.0 / 600.0, 2.0, 6.0, false, 16, 28, 4, &mut alpha);
        assert!(cov > 20);
        let mut distinct = [false; 256];
        for &a in &alpha {
            if a > 0 && a < 255 {
                distinct[a as usize] = true;
            }
        }
        let mid_levels = distinct.iter().filter(|&&b| b).count();
        assert!(
            mid_levels >= 6,
            "4x4-SSAA muss mindestens 6 verschiedene AA-Zwischenstufen erzeugen (gefunden: {mid_levels})"
        );
    }

    #[test]
    fn embolden_closed_edges_thickens_symmetrically_and_keeps_counter_open() {
        // Quadratischer Ring ('O'-Modell, EM=1000): Außenkontur CW, Loch CCW.
        let ring = [
            // Außen CW: (100,100)->(100,700)->(500,700)->(500,100)
            edge(100.0, 100.0, 100.0, 700.0),
            edge(100.0, 700.0, 500.0, 700.0),
            edge(500.0, 700.0, 500.0, 100.0),
            edge(500.0, 100.0, 100.0, 100.0),
            // Innenloch CCW: (210,210)->(390,210)->(390,590)->(210,590)
            edge(210.0, 210.0, 390.0, 210.0),
            edge(390.0, 210.0, 390.0, 590.0),
            edge(390.0, 590.0, 210.0, 590.0),
            edge(210.0, 590.0, 210.0, 210.0),
        ];
        let mut bold_ring = ring;
        embolden_closed_edges(&mut bold_ring, 22.0, 16.0, false);

        let mut reg_a = std::vec![0u8; 20 * 30];
        let mut bold_a = std::vec![0u8; 20 * 30];
        rasterize_edges_ssaa(&ring, 0.025, 2.0, 5.0, false, 20, 30, 4, &mut reg_a);
        rasterize_edges_ssaa(&bold_ring, 0.025, 2.0, 5.0, false, 20, 30, 4, &mut bold_a);

        let reg_sum: u64 = reg_a.iter().map(|&v| v as u64).sum();
        let bold_sum: u64 = bold_a.iter().map(|&v| v as u64).sum();
        assert!(
            bold_sum > reg_sum + reg_sum / 5,
            "Bold muss sichtbar kräftiger sein als Regular (reg={reg_sum}, bold={bold_sum})"
        );
        // Zentrum des Rings (x=9..10, y=15) muss als offene Punze frei bleiben!
        assert_eq!(
            bold_a[15 * 20 + 9],
            0,
            "Punze im Ring-Zentrum darf durch Bold nicht zulaufen"
        );
    }
}
