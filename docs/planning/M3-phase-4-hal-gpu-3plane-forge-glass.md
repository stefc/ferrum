# Milestone M3 – Phase 4: `ferrum-hal-gpu` 3-Plane-Pipeline, Gen7-Validator & „Forge Glass“-Shader

## 1. Zielsetzung

Führt das eigenständige, zyklusfreie Grafik-HAL-Crate `ferrum-hal-gpu` (`#![no_std]`, hängt nur von
`ferrum-common` ab) mit 3-Plane-Display-Architektur, Intel-Gen7-PRM-Dry-Run-Validator, physikalischem
Slide-In (`MagneticSpringDamper`), tageszeitabhängigem `LightingRig` und 7 prozeduralen Shadern ein.

## 2. Betroffene Crates & Dateien

- `crates/hal-gpu/Cargo.toml` & `crates/hal-gpu/src/lib.rs`:
  - Neues `#![no_std]`-Workspace-Crate für Display-Planes, Physik, Beleuchtung und Prozedural-Shader.
- `crates/hal-gpu/src/{planes.rs,softpipe.rs}`:
  - 3-Plane-Modell pro Pipe: `Primary Plane` (Hintergrund), `SpriteOverlay Plane` (`XRGB8888` mit
    Source Color Key `0x00FF_00FE` passend zu `A1278`/`A1425`/`A1502`), `Cursor Plane`
    (`64×64`..`256×256` Premultiplied `ARGB8888`).
  - `SoftwareDisplayPipeA`: flackerfreies Zero-VRAM-Read-RAM-Compositing mit isolierten
    Dirty-Updates.
- `crates/hal-gpu/src/gen7/{mod.rs,regs.rs,validator.rs}`:
  - Intel-Gen7-PRM-Registerdefinitionen (`GTTMMADR`, `RCS`, `DSPA*`, `SPRA*`, `CURA*`) und
    `Gen7BatchValidator` (`gen7-3plane-dry-run: PASS`).
- `crates/hal-gpu/src/{physics.rs,lighting.rs,math.rs,shaders.rs}`:
  - `MagneticSpringDamper` (`0.5 ms`-Substeps, Overshoot `+26 px`, Lock-In bei `y = 36` in `888 ms`),
    `LightingRig` (Sonnenbogen `06:00–18:00` + warmweißes Nachtlicht `~2900 K`) sowie 7 Shader
    (`FS_SMOKED_PAPER_GLASS`, `FS_SDF_RUSTY_FORGE_FRAME` mit $G^2$-$L_4$-Squircle & Rost-FBM,
    `FS_TEXTURED_SPRITE`, `FS_APPLE_LIQUID_GLASS`, `FS_ACRYLIC_IMPASTO_GLYPH`,
    `FS_SDF_ROUNDED_FRAME`, `FS_EMBER_CURSOR`).

## 3. Pflicht-Unit-Tests & Checks

- `ferrum-hal-gpu` Host-Unit-Tests (`12 passed`: 3-Plane-Compositing, Color-Keying,
  `Gen7BatchValidator`, `MagneticSpringDamper`-Konvergenz, `LightingRig`-Bogen).
- QEMU/OVMF-Verifikation: `[SLIDE] locked y=36 max_overshoot_y=62 elapsed_ms=888`,
  `[CURSOR] frames=60 mode=64x64_ARGB sprite_plane_bytes_changed=0` und `gen7-3plane-dry-run: PASS`.

## 4. Phasen-Gate

- Die 3-Plane-Pipeline und alle „Forge Glass“-Shader laufen flackerfrei in QEMU und auf `1×`- sowie
  `2×`-Retina-Displays.
