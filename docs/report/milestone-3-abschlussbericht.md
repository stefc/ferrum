# ϜerrumΩΣ – Abschlussbericht Milestone 3 (`v0.3.0`)

**Datum:** 21. Dezember 2026
**Build-Ziele:** `ferrumOs.efi64` (`x86_64-unknown-uefi-avx`) + modellspezifische ELF64-Kernel `a1278-kernel.img`, `a1425-kernel.img`, `a1502-kernel.img` (`--release`)
**ABI-Basis:** `BootInfo` ABI v4 (`#[repr(C)]`, `FERRUM_BOOT_MAGIC`, unverändert geblieben)
**Status Milestone M3:** **Erreicht** (ELF64-Handoff nach `ExitBootServices()`, GDT/TSS `IST1`/IDT, 2-Plane-Exception-/Panic-Screens, `ferrum-hal-gpu` 3-Plane-Pipeline, Rex-TTY-Backend & „Forge Glass“-Terminal-Konsole mit echter JetBrains Mono Regular & Bold auf **A1278**, **A1425** und **A1502** bestätigt)

---

## 1. Testzusammenfassung (Echte Hardware & QEMU)

Alle drei Referenz-MacBooks wurden mit dem aktuellen Release-Build (`target/ferrumos.img`, GPT + FAT32-ESP) über USB-Stick gebootet und vom Benutzer geprüft:

| Gerät | Kernel-Image | Auflösung / Skalierung | Ergebnis |
| --- | --- | --- | --- |
| **MacBook Pro A1278** (`MacBookPro9,2`) | `a1278-kernel.img` (AVX 1.0, `intel-hda`) | `1280×800` (1×) | **OK** – konsistent & flackerfrei |
| **MacBook Pro A1425** (`MacBookPro10,2`) | `a1425-kernel.img` (AVX 1.0, `intel-hda`) | `2560×1600` (2× Retina) | **OK** – Header-/Liquid-Glass-Spacing & Retina-`bake_ascii_with_pump` (`ss = 2`) behoben; konsistent |
| **MacBook Pro A1502** (`MacBookPro12,1`) | `a1502-kernel.img` (AVX2/FMA3, `cirrus`) | `2560×1600` (2× Retina) | **OK** – konsistent |
| **QEMU / OVMF-KVM** (`q35`, `-vga std`) | `a1278-kernel.img` | `1280×800` (1×) | **OK** – Stufen 0–8, `-m 512M` / `1024M` / `2048M`, `COM1`-Shell & `trap gp` verifiziert |

---

## 2. Erreichte Ergebnisse in Milestone 3

### 2.1 Kernel-Grundlagen & Schutzmodus
- **Modellspezifische ELF64-Kernel & Handoff:** `ferrum-boot` lädt `a1278-kernel.img`, `a1425-kernel.img` oder `a1502-kernel.img` an Basis `0x04000000` (`.bss` auf `ALIGN(16384)`), führt `ExitBootServices()` sauber aus und übergibt `BootInfo` ABI v4 samt `RDTSC`-Animation und laufendem HDA-One-Shot-Ring-DMA.
- **GDT, TSS (`IST1` 32 KiB) & IDT (`256` Einträge):** Vollständige CPU-Exception-Handler (`0..=31`, inkl. `#DF` auf `IST1`, `#PF`/`CR2`, `#GP`, `#BP`).
- **2-Plane-Exception- & Panic-Modus (`panic.rs`):**
  - `SPRCTL_A` wird deaktiviert (`sprite.enabled = false`), die `Primary Plane` auf den dunklen RAM-Backbuffer restauriert.
  - Die **`Cursor Plane`** schaltet auf **`256×256` Premultiplied `ARGB8888` (`0x23`)** exakt in der Bildschirmmitte (`(width - 256) / 2`, `(height - 256) / 2`) mit farbig getönter Fehler-Krabbe (**blau** = leicht/`#BP`, **gelb** = Warnung/`panic!`, **lila** = kritisch/`#GP`/`#PF`/`#DF`).
  - Großer Brand-Spline-Fehlerbanner ohne `#` unterhalb ab `y >= 67 %` (`0 px` Überlappung) + HDA-Stream-Stop + `COM1`-Dump.

### 2.2 „Forge Glass“-Terminal-Konsole (Stufen 0–8 aus `docs/terminal-console-plan.md`)
- **Neues Crate `ferrum-hal-gpu` (`#![no_std]`, hängt nur von `ferrum-common` ab):**
  - 3-Plane-Modell (`Primary`, `SpriteOverlay` mit Source Color Key `0x00FF_00FE`, `Cursor` `ARGB8888`).
  - `SoftwareDisplayPipeA` (Zero-VRAM-Read-RAM-Compositing, `0` Flackern).
  - Intel-Gen7-PRM-Register (`GTTMMADR`, `RCS`, `DSPA*`, `SPRA*`, `CURA*`) & `Gen7BatchValidator` (`gen7-3plane-dry-run: PASS`).
  - `MagneticSpringDamper` (`0.5 ms` Substep, Overshoot `+26 px`, magnetischer Snap-Back & Lock-In bei `y = 36` in `888 ms`).
  - `LightingRig`: Sonnenbogen (`06:00–18:00`) + fixes warmweißes Nachtlicht (`~2900 K`, `18:30–05:30`) über Ring-0-CMOS-RTC (`0x70`/`0x71`, Datum + Wochentag per Sakamotos Algorithmus).
  - Shader: `FS_SMOKED_PAPER_GLASS`, `FS_SDF_RUSTY_FORGE_FRAME` (`11,5 px` / `23 px` Retina, $G^2$-Mac-mini-$L_4$-Squircle, 4-Oktaven-Rost-FBM), `FS_TEXTURED_SPRITE`, `FS_APPLE_LIQUID_GLASS`, `FS_ACRYLIC_IMPASTO_GLYPH` (Bold-exklusives 3D-Acryl-Relief), `FS_SDF_ROUNDED_FRAME`, `FS_EMBER_CURSOR`.
- **Echte JetBrains Mono (Regular & Bold):**
  - Offline-Stdlib-Konverter `scripts/gen-jetbrains-spline-font.py` (`--check: OK`) + `THIRD_PARTY_NOTICES.md` (SIL OFL-1.1).
  - 2-Kanal-`RG8Unorm`-Atlas (`512×512×2` Non-Retina / `1024×1024×2` Retina, `0 Bytes Heap`); auf Retina `2×2` SSAA + regelmäßiges `audio_out.pump()` gegen Soundaussetzer.
  - Luftige, nicht-fette `ϜerrumΩΣ`-Wortmarke & Liquid-Glass-Kapseln im Header (`MacBookPro9,2 · A1278` / `A1425` / `A1502`, `Ivy Bridge · AVX` / `Broadwell · AVX2`, `CPL0 · CLI`).
- **Rex-TTY-Backend & Diagnose-Shell (`crates/kernel/src/tty/`, `shell_cmd.rs`):**
  - `TtySessionServer`, `LineDiscipline` (Canonical/Raw, History), `VtParser` (`OSC 7501`), `SerialTtyClient` (`COM1` 16550-Presence-Check).
  - Live-Diagnose-Split-Cards (`HARDWARE & PROTECTION SUMMARY` | `UEFI PHYSICAL MEMORY MAP`) mit echten Ring-0-Werten (`CR0`, `CR4`, `XCR0`, `RSDP`, `SMBIOS`, `UEFI Memory Map`) und **Tausendertrennzeichen (`,`)** (`2,047 MiB`, `508,404 pages`, `2,101MHz`, `1,881us`).
  - 10-Hz-Live-Telemetrie-Footer mit pulsierender Status-LED `●`, laufend aktualisierter CMOS-RTC-Uhrzeit + Wochentag (`Mon HH:MM SUN`), `HDA`-Status und `COM1:RDY`.
  - Interaktive `COM1`-Befehle: `help`, `sys`, `mem`, `mem --top`, `idt`, `audio`, `tty`, `clear`, `gpu`, `gpu slide`, `gpu plane status`, `gpu --test-gen7`, `light`, `light time HH:MM`, `light auto`, `trap bp`, `trap panic`, `trap gp` / `trap pf`.

---

## 3. Durchgeführte Verifikationen

- **Formatierung & Linting:** `cargo fmt --all -- --check`, `make clippy` (`-D warnings` über alle Crates, Feature-Kombinationen, 3 Ziel-Kernel und `ferrum-boot`) — **grün** (0 Warnungen).
- **Reproduzierbarkeit:** `python3 scripts/gen-jetbrains-spline-font.py --check` → `OK`.
- **Host-Unit-Tests:** `ferrum-common`, `ferrum-hal`, `ferrum-hal-gpu` (`12 passed`), `ferrum-kernel --lib` (`10 passed`, inkl. `cmos_rtc::tests::decodes_bcd_24h_12h_and_weekday` und `planes::tests::exception_mode_disables_sprite_and_centers_256_cursor`).
- **QEMU/OVMF-KVM:**
  - `gen7-3plane-dry-run: PASS`
  - Slide-In: `[SLIDE] locked y=36 max_overshoot_y=62 elapsed_ms=888`
  - Cursor: `[CURSOR] frames=60 mode=64x64_ARGB sprite_plane_bytes_changed=0`
  - Memory Map: `-m 512M` (`511 MiB`), `-m 1024M` (`1,023 MiB`), `-m 2048M` (`2,047 MiB`, `508,404 pages`)
  - Live-Footer: `footer_diff (2.1s) = 3364 px`
  - Interactive Shell & Fault-Test: `help`, `sys`, `mem --top`, `idt`, `gpu --test-gen7`, `trap gp` (`[EXC-PLANE] spr_enabled=false cur_mode=256x256_ARGB cur_pos=(512,272)`).
- **Echte Hardware:** Auf **A1278**, **A1425** und **A1502** durch den Benutzer geprüft und als konsistent bestätigt.

---

## 4. Bewusst offene Punkte (für spätere Milestones)

1. **Echte Intel-HD-4000-Hardware-Pipeline (`crates/hal-gpu/src/gen7/`):** Direkte `GTTMMADR`/`GGTT`/`RCS`-3D-Ring- und `DSPA*`/`SPRA*`/`CURA*`-Registerprogrammierung für `8086:0166` (A1278 2012 & A1425) inkl. `scripts/gen-intel-gen7-shaders.py` — aktuell läuft die 3-Plane-Architektur flackerfrei über `SoftwareDisplayPipeA`.
2. **Sichtbares Scrollback-Rendering & Tastatur-Eingabe:** Ab **M6/M7** (USB-HID-Tastatur) fließen Tastenanschläge direkt in `TtySessionServer`; Shell-Ausgaben können dann zusätzlich im unteren Konsolenkörper gescrollt werden.
3. **Nächster Meilenstein:** **Milestone M4 – Speicherverwaltung** (`docs/roadmap.md`: physischer Frame-Allocator aus der Memory Map, eigenes Paging inkl. `WC`/`UC` für Framebuffer/MMIO, Kernel-Heap & `alloc`).
