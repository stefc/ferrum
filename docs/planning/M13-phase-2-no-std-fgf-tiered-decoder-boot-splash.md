# Milestone M13 – Phase 2: Geteilter `#![no_std]`-`FGF v1.0`-Decoder mit Conformance-Tier-Split (`Bootloader` vs. `Kernel`) & Live-`boot.fgf`-Splash

## 1. Zielsetzung

Implementiert den gemeinsamen, speichersicheren `#![no_std]`-Decoder und Rasterizer für das **Ferrum Glyph
Format (`FGF v1.0`, [`docs/spec/FGF_SPEC.md`](../spec/FGF_SPEC.md))** in `ferrum-common` — strikt aufgeteilt in einen
schlanken, heapfreien **`Tier 1 Small`-Pfad für `ferrum-boot`** (mit garantiertem $O(1)$-Skipping höherer
Tiers) und einen vollständigen **`Tier 2/3 Medium/Large`-Pfad für `ferrum-kernel`**. Schaltet anschließend den
GOP-Bootscreen (`BootScreenRenderer`) live auf die vom ESP geladene `boot.fgf` um.

## 2. Betroffene Crates & Dateien

- **`crates/common/src/fgf/{mod,header,bitstream,tier1,tier3,raster}.rs` (NEU, `#![forbid(unsafe_code)]`):**
  - **`header.rs` & Integrität:** Zero-Copy-Parser für den 64-Byte-Header (`\x89FGF`, `version_major == 1`),
    verpflichtende IEEE-802.3-`CRC-32`-Prüfung über das gesamte File vor jedem Verzeichnis- oder
    Bitstream-Zugriff (`FGF_SPEC.md` §11.1) sowie $O(\log N)$ Binary-Search im sortierten
    8-Byte-`GlyphDirEntry`-Verzeichnis (`21-Bit` Unicode + `0x110000..` Variant-GIDs).
  - **`bitstream.rs`:** MSB-First-`BitReader` mit Prüfung auf Null-Padding-Bits (`ERR_NONZERO_PAD_BITS`),
    dynamischer Opcode-Bitbreite $w_{\text{op}} = \lceil \log_2 K \rceil$ aus `active_opcode_mask` und harten
    Freestanding-Schranken (`MAX_CALL_DEPTH = 4`, `MAX_DERIVE_DEPTH = 2`, `MAX_SYM_NESTING = 2`, max. `1024`
    Instruktionen und `2048` Segmente pro Glyphe).
  - **Conformance-Tier-Split (`const MAX_TIER: u8` / Cargo-Features `fgf-tier1` vs. `fgf-tier3`):**
    - **`BootFgfDecoder` (`MAX_TIER = 1`, aktiv in `ferrum-boot`):**
      - **`0 B` Heap-Allokation**, reine Integer-/Fixpunkt-Auswertung (`Q12.4` / `1/16 px`
        Subpixel-SDF/Coverage, keinerlei `f32`-Abhängigkeit auf `+soft-float` UEFI-Targets `BOOTX64.EFI` &
        `BOOTIA32.EFI`).
      - Unterstützt `Tier 0` (`U4..U8`/`I8`, `M, L, HV, Z, Q`, Single-File-Weight-Offset & Baseline-Anchored
        Italic-Shear `x_q4 + (((h_q4 - xh_q4/2) * slant_q7) >> 7)`) sowie `Tier 1` (`A` singularitätsfreier
        Kreisbogen `sweep_i8`, `CIRC`, alle 7 diedrischen Symmetriegruppen `SYM_VERT..SYM_OCTAGONAL_D4` und
        2-Byte-`KIND_DERIVED` inkl. optischer Strichstärken-Kompensation).
      - **Normatives $O(1)$ Progressive Filtering (`FGF_SPEC.md` §2.2):** Lehnt Dateien mit
        `header.max_file_tier > 1` **nicht** ab (sofern `coord_fmt <= I8` bzw. unterstütztes Koordinatenformat
        vorliegt), sondern überspringt `Section 2`-TLV-Chunks mit `chunk.req_tier > 1` in $O(1)$ über
        `payload_words` und einzelne Glyphen mit `entry.req_tier > 1` in $O(1)$ (Fallback auf `.notdef`).
    - **`KernelFgfDecoder` (`MAX_TIER = 3`, aktiv in `ferrum-kernel`):**
      - Erweitert den Decoder um `I12_EM`/`I16_EM`, rotierte Ellipsenbögen (`EA`), Lamé-Superellipsen (`LP`,
        $|u/a|^n + |v/b|^n = 1$), zentripetale Catmull-Rom-Splines (`CR`), `SYM`-Scopes, `SUBR`/`CALL` mit
        $D_4$-Transformationen, `KIND_COMPOSITE`, analytische `STROKE`-Radien, `EXT_METRICS` (`advance` &
        `double_width`), `EXT_HINT` (deklaratives Stem-/Blue-Zone-Snapping ohne Bytecode-VM), `EXT_KERN_LIGA`
        ($O(\log N)$ Kerning & `2..4`-Codepoint-Ligaturen), `RQ` (NURBS-Kegelschnitt), `CLOTHOID`, `WAVE`,
        `EXT_ANCHOR`, `EXT_UVS_ITAL` und `EXT_COLR`-Mehrfarbschichten.
- **`crates/boot/src/main.rs` & `crates/common/src/{splash.rs,font.rs}`:**
  - `ferrum-boot` liest `\EFI\FERRUM\FONTS\boot.fgf` direkt vor dem ersten GOP-Splash-Frame ein und übergibt
    den validierten `BootFgfDecoder` an `BootScreenRenderer` (inkl. gedrosselter Retina-Dirty-Rect-Updates für
    schnellen Boot-Fortschritt).
  - Die `ϜerrumΩΣ`-Hauptwortmarke nutzt live die analytische Weight-/Italic-Synthese aus `boot.fgf`; ein
    winziger statischer Notfall-ASCII-Satz bleibt ausschließlich als Fallback erhalten, falls `boot.fgf` auf
    einem defekten Medium fehlen sollte (`GP FAULT` / `PF PAGE FAULT` bleiben jederzeit darstellbar).

## 3. Pflicht-Unit-Tests (`cargo test -p ferrum-common`)

- `fgf::tests::decodes_all_19_normative_spec_vectors`: Prüft alle 19 Referenz-Fonts (`B.01`..`C.5`) inkl.
  `CRC-32`, Symmetrien, `KIND_DERIVED`, `LP`, `CR`, `SUBR`, `EXT_COLR` gegen die erwarteten
  Kontur-/Coverage-Summen.
- `fgf::tests::tier1_boot_decoder_skips_higher_tier_chunks_and_glyphs_in_o1`: Öffnet eine gemischte
  `Tier-3`-Datei (sowie `jetbrains-mono.fgf` / synthetischen Mixed-Tier-Font) im `BootFgfDecoder`, verifiziert
  $O(1)$-TLV-Skip, rendert enthaltene `Tier 0/1`-Glyphen korrekt und liefert für `Tier 2/3`-Glyphen
  deterministisch `.notdef` ohne Fehler.
- `fgf::tests::rejects_1bit_crc_tamper_and_caps_malicious_call_depth`: Prüft `Err(FgfError::BadCrc32)` bei
  1-Bit-Flip sowie harten Abbruch bei zyklischem `CALL`-Stream (`> MAX_CALL_DEPTH`) und überlangem Stream
  (`> 1024` Opcodes).
- `fgf::tests::boot_fgf_renders_ferrum_greek_brand_and_ascii_banners`: Rendert `ϜerrumΩΣ`,Versionsstring und
  `PF PAGE FAULT` aus der echten `target/fonts/boot.fgf` über `BootFgfDecoder` mit nicht-leerer
  Pixel-Coverage.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`check-stack-sizes.py` <= `2.048 B`/Fn, `check-isa-gates.py` `0` verbotene Opcodes in
  `BOOTIA32.EFI`/`BOOTX64.EFI`/`kernel.a*`) und `smoke-test-qemu.py` **`12/12 PASS`** mit aktiv aus `boot.fgf`
  gerendertem Bootscreen.
