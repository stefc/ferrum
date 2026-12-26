---
description: Projektregeln, Sicherheitsleitplanken und Build-Invarianten für ϜerrumΩΣ.
---

# ϜerrumΩΣ – Agenten-Regeln

## Sprache & Kommunikation
- Antworte auf Deutsch und halte Repo-Dokumentation (`README.md`, `docs/*`) sowie Code-Kommentare auf Deutsch.
- Gib ehrlich an, welche Tests/Prüfungen tatsächlich gelaufen sind und welche noch offen sind (z. B. echte MacBook-Hardware oder YAML-Parsing).

## Scope & Hardware-Sicherheit
- Implementiere immer nur den explizit angefragten Milestone/Sprint (vgl. `docs/roadmap.md`). Nicht eigenmächtig zum nächsten Milestone springen.
- **Speicher-Sicherheitsregel:** Ungetesteten Storage- oder Dateisystem-Code niemals gegen das interne macOS-Volume eines MacBooks testen. Immer
  zuerst QEMU/OVMF verwenden, auf echter Hardware ausschließlich einen separaten USB-Stick oder eine Testpartition.
- Hardware-Zielreihenfolge: Start mit **A1278** (`x86_64-unknown-uefi`), spätere Ausdehnung auf A1425, A1502, A1708 und ggf. A1181.

## Build- & Repo-Invarianten
- Kein Default-Target in `.cargo/config.toml` setzen, damit Host-Tests (`cargo test -p ferrum-common -p ferrum-kernel`) direkt laufen. Für den
  Bootloader das Target explizit angeben.
- **Dual-EFI & Core-2-Duo-Kompatibilität (kein ungeschütztes AVX im Bootloader):** `ferrum-boot` wird parallel als `target/ferrumOs.efi64`
  (`targets/x86_64-unknown-uefi-sse2.json` → `EFI/BOOT/BOOTX64.EFI`) und `target/ferrumOs.efi32` (`targets/i686-unknown-uefi-sse2.json` →
  `EFI/BOOT/BOOTIA32.EFI`) gebaut (`-Z json-target-spec -Z build-std=core,alloc,compiler_builtins -Z build-std-features=compiler-builtins-mem`). Auf
  `x86_64` aktiviert `efi_start` immer `CR0`/`CR4.OSFXSR|OSXMMEXCPT` (SSE2) und schaltet `CR4.OSXSAVE` + `XCR0 |= 0x7` **bedingt** frei, sobald
  `CPUID` `XSAVE+AVX` meldet (Runtime-Dispatch in `audio_dt` und `hal::video`). Dadurch booten sowohl AVX-MacBooks (`A1278`–`A1502`) mit voller
  Geschwindigkeit als auch Core-2-Duo-MacBooks ohne AVX (`MacBook5,2`). Auf 32-Bit-EFI schaltet `crates/boot/src/trampoline32.rs` per
  24-KiB-2-MiB-Identity-Map (`0..4 GiB`) in den 64-Bit Long Mode. **Kein AVX2/FMA3 voraussetzen** auf Ivy Bridge (`A1278`, `A1425`) und **kein
  AVX/SSE4.1** auf Core 2 Duo (`A1181`).
- **Modellspezifische ELF64-Kernel (LZ4-gepackt als `kernel.<modell>`):** `kernel.a1181` nutzt `targets/x86_64-unknown-none-core2.json` (SSE2/SSSE3,
  kein AVX/SSE4.1, `realtek`), `kernel.a1278` und `kernel.a1425` nutzen `targets/x86_64-unknown-none-ivy.json` (AVX 1.0, `intel-hda`), `kernel.a1502`
  nutzt `targets/x86_64-unknown-none-broadwell.json` (AVX2/FMA3, `cirrus`). `scripts/pack-kernel.py` packt sie deterministisch ohne
  `FERRUM_SIGNING_KEY` als unsignierten **`FRLZ4K\0\x01`-Container** (24-B-Header, Dev/CI) und mit `FERRUM_SIGNING_KEY`/`--sign` (Release) als
  **Ed25519-signierten `FRLZ4K\0\x02`-Container** (88-B-Header inkl. `KernelTargetId` + Raw-LZ4-Block + IEEE-CRC-32; Public Key aus
  `config/kernel-signing.pub`). `ferrum-boot` prüft `v2`-Signaturen immer vor dem Entpacken (`ferrum_common::ed25519`, `#![forbid(unsafe_code)]`,
  0 externe Crates, kein AVX/SSE4.1) und erzwingt sie im Release per Cargo-Feature **`require-signed-kernel`** (`REQUIRE_SIGNED=1`). Link-Basis in
  `crates/kernel/kernel.ld` ist **`0x04000000`** (64 MiB), nicht `0x1000000` (kollidiert in QEMU/OVMF mit `AllocateAddress`).
- `rust-toolchain.toml` nicht von `nightly` / `rust-src` / `x86_64-unknown-uefi` wegändern, solange nicht ausdrücklich gewünscht.
- `efi_main` in `crates/boot` als `pub unsafe extern "efiapi" fn efi_main(...)` mit `# Safety`-Dokumentation belassen (vermeidet
  `clippy::not_unsafe_ptr_arg_deref`).
- Bootfähige USB-Images für Apple EFI immer als **GPT + FAT32-ESP (`set 1 esp on`)** über `scripts/make-usb-img.sh` erzeugen, nicht als rohes
  Superfloppy-FAT32.
- Keine Build-Binaries oder Images (`target/`, `dist/`, `*.efi`, `*.img`) committen; `Cargo.lock` wird getrackt. `LICENSE-APACHE` unverändert
  (SPDX-Original) belassen.
- Keine lokalen Benutzerpfade in Repo-Dateien aufnehmen (öffentliches Repository).
- **Apple-EFI-Konsole & Grafikmodus:** Vor `con_out`-Ausgaben (`SimpleTextOutputProtocol`, z. B. im `Esc`-Konsolenmodus oder bei fehlendem GOP) muss
  `EFI_CONSOLE_CONTROL_PROTOCOL::SetMode(Text)` (`F42F7782-012E-4C12-9956-49F94304F721`) aufgerufen werden, sofern vorhanden (ältere Intel-Macs
  starten sonst unsichtbar im Grafikmodus; OVMF besitzt dieses Protokoll nicht). Im grafischen Default-Bootvorgang stattdessen in den Grafikmodus
  wechseln und `enable_cursor(false)` setzen, damit kein aktiver Text-Cursor den Framebuffer übermalt.
- **Volume-Icon-Pipeline:** `assets/ferrum.png` ist die getrackte Quelle; `assets/Ferrum.iconset/` und `*.icns` bleiben in `.gitignore`.
  `.VolumeIcon.icns` immer über `scripts/make-volume-icon.sh` erzeugen, damit Legacy-`it32`/`t8mk`-Chunks (128×128 PackBits-RLE, 4 führende
  Null-Bytes) für ältere Apple-EFI-Startup-Manager erhalten bleiben.
- **MacBook-„Lebenszeichen“:** Keinen Legacy-PC-Speaker-Beep (`0x61`) als Boot-Nachweis auf MacBooks verwenden (nicht verdrahtet); stattdessen
  UEFI-Konsole, GOP oder Intel HDA nutzen.
- **USB-Update:** Zum schnellen Aktualisieren von `EFI/BOOT/BOOTX64.EFI`, `BOOTIA32.EFI`, **allen `kernel.<modell>`** sowie `.disk_label*` auf einem
  bereits eingerichteten ϜerrumΩΣ-Stick bevorzugt `./scripts/update-usb-efi.sh` nutzen (prüft `TRAN=usb`, `vfat`, Label `FERRUMOS`, `FERRUM.TXT`,
  entfernt veraltete `*-kernel.img` und verifiziert jede Datei mit `cmp -s`). *(Hinweis: FAT-Hidden-Attribut `+h` auf `.disk_label*` setzt aktuell nur
  `scripts/make-usb-img.sh` via `mattrib +h`.)*
- **`target/esp` synchron halten:** Nach Änderungen an `ferrum-boot` oder `ferrum-kernel` neben `scripts/make-usb-img.sh` auch
  `target/esp/EFI/BOOT/BOOTX64.EFI` und `target/esp/EFI/BOOT/kernel.a*` aus dem `--release`-Build aktualisieren, damit Verzeichnis-Starts in QEMU
  keinen veralteten Stand booten.
- **Bootscreen- & Retina-Performance:** Trotz AVX sollten zeitkritische Bootscreen-Pfade RAM-Zeilen-Bursts (`copy_nonoverlapping`) statt direkter
  Einzelpixel-VRAM-Writes nutzen, Layer gestaffelt (schnellster zuerst) in Top-to-Bottom-Reihenfolge einblenden und statische Zonen cachen (z. B.
  Zone-3-Caches `title_glow_cache`/`title_static_cache`). Auf Retina-Displays (`height >= 1200`) werden Hintergrund und Logo-Sprites in 2×2-Blöcken
  gerendert und Fades in 2 Stufen (`[128, 255]`) statt 4 ausgeführt, während Typografie und Fortschrittsbalken nativ scharf bleiben.
- **Markenname `ϜerrumΩΣ` (nur GOP):** Im grafischen GOP-Bootscreen (`font.rs`/`splash.rs`) `ϜerrumΩΣ` (`U+03DC`, `U+03A9`, `U+03A3`, `errum`
  lateinisch klein) über prozedurale Spline-Glyphen darstellen. Auf der UEFI-Textkonsole (`con_out`) und im `boot.log` hingegen immer `FerrumOS`
  verwenden (Apple EFI auf A1278/A1425/A1502 und OVMF melden `TestString` fälschlich als `ok`, stellen die Glyphen aber nicht dar;
  `EFI_HII_FONT_PROTOCOL` fehlt auf allen drei Apple-EFIs).
- **Bootscreen Shared State, `RDTSC` & NVRAM-Spec (5 Byte):** ABI-Übergabe-Structs in `ferrum-common` (`PixelFormat`, `FramebufferInfo`,
  `BootAnimState`, `AudioHandoffState` inkl. `volume_q15`, `NvramVarStatus`, `NvramBootHandoff` inkl. 32-Bit-`geo_raw`/`geo_preloaded`, `BootMode`,
  `BootInfo`, Cross-Bitness-ABI-Version **`7`** mit festen `u64`/`u32`-Breiten ohne `usize` und `efi_pointer_width`) müssen `#[repr(C)]` ohne
  Rust-ABI-`Option` sein. **Bei jeder Layout-Änderung** an einem Handoff-Struct in `ferrum-common` muss `FERRUM_BOOT_ABI_VERSION` erhöht und der
  `size_of`/`offset_of!`-Test bzw. `const`-Assert in `crates/common/src/lib.rs` aktualisiert werden (nicht bloß auf die Workspace-Version verlassen).
  Die Animation nutzt eine gemeinsame `RDTSC`-Zeitbasis (`elapsed_s` / `last_t`) mit rein deterministischen Partikel-/Pulsfunktionen ohne
  Partikel-Arrays im Shared State; Dirty-Rect-Restaurierungen erfolgen ausschließlich aus dem RAM-Backbuffer (niemals VRAM-Reads). Statt der alten
  Variablen (`ferrum_boot_duration`/`ferrum_boot_ratio`) gilt die 5-Byte-NVRAM-Spec (`docs/NVRAM_SPEC.md`) unter Vendor-GUID
  `a4197816-64ad-4d16-b3aa-c177894e8021` (Attribute `0x0000_0007`): `BootConfig` (1 B), `ChimeVolume` (1 B) und `GeoPosition` (3 B).
  **Schreibschutz/Wear-Leveling:** `BootConfig` nur einmal pro Boot schreiben, wenn `old_q == 0` oder `|old_q - new_q| >= 2` Stufen. Die
  Fortschrittsanzeige wird immer auf `0.0..=1.0` geclampt (`clamp01`), läuft streng monoton und ohne Ruckler. Im normalen Bootscreen gibt es **keine**
  Debug-Krabbe oben links und **keine** vertikale Kernel-Handoff-Markierung im Progressbar. Im Fehlerfall wird die **zentrale Krabbe**
  (`logo_crab`-Sprite) per Luminanz-Tint eingefärbt (**rostfarben** = OK, **blau** = leicht/diagnostisch, **gelb** = Warnung/`panic!`, **lila** =
  kritisch/fatal wie `#PF`/`#GP`/`#DF`).
- **HAL-, Audio-, NVRAM- & Clock-Architektur (`ferrum-hal*`):** `ferrum-hal-audio` hängt bewusst nur von `ferrum-common` ab (nicht von `ferrum-hal`),
  um zyklische Abhängigkeiten zu vermeiden. In `ferrum-kernel` ist `ferrum-hal` nicht mehr optional (gemeinsamer GOP-Renderer in
  `crates/hal/src/video/{font.rs,splash.rs}`); Hardware-Audio-Strategien (`intel-hda`, `cirrus`, `realtek`) werden heap-frei per Feature-Gating
  eingebunden (`ferrum-boot`: `hw-all`; `ferrum-kernel`: `target-a1181` → `realtek`, `target-a1278`/`target-a1425` → `intel-hda`, `target-a1502` →
  `cirrus`). Gemeinsame HDA-PCI-/GPIO-/Widget-Walk-Helfer liegen dedupliziert in `crates/hal-audio/src/strategy/mod.rs`; Nvidia MCP79 (`10DE:0AC0`,
  `MacBook5,2`) benötigt `AZX_DCAPS_CORBRP_SELF_CLEAR` im gemeinsamen `transport.rs`. `ferrum-hal-nvram` trennt streng per Feature-Gate: `default`
  (`nvram-read` im Bootloader) ist rein lesend ohne `alloc`, `SetVariable` oder `GeoPosition` (Bootloader loggt nur `BootConfig`/`ChimeVolume` hex
  oder `n/a`); `write` und `geo` (`h3o`) sind nur in `ferrum-kernel` aktiv. Bei `#[cfg(feature = "write")]`-Tests/Mocks zugehörige Felder ebenso gaten
  (`--no-default-features` + `-D warnings`). CMOS-RTC (`0x70`/`0x71`, UTC) und NOAA-Sonnenstand liegen zentral in `ferrum-hal-clock`. **H3-Bitlayout
  (`GeoPosition` Res 6):** `mode` = Bits `59..62` (`1u64 << 59`), `resolution` = Bits `52..55` (`6u64 << 52`), `base_cell` = Bits `45..51`, 6 Digits
  an Shifts `42, 39, 36, 33, 30, 27`, ungenutzte Digits = `0x07FF_FFFF`. Verifizierte 3-Byte-LE-Werte: Hamburg `[0x9C, 0x0E, 0x1C]`, Berlin
  `[0x62, 0x17, 0x1C]`, München `[0xE7, 0x87, 0x1C]`. `prefer_direct_dma` ist auf Ivy Bridge (`A1278`, `A1425`) `true` (`< 4 GiB` `EfiLoaderData`),
  auf `A1502` `false` (`EFI_PCI_IO_PROTOCOL` für VT-d). Da Apple EFI auf `A1278` (`MacBookPro9,2`, `8086:1E20`) bei `ExitBootServices()` PCI `COMMAND`
  (`MSE`/`BME`), `BAR0` oder `PMCSR` (`D3hot`) zurücksetzen kann (`ctl=0xffffff lpib=4294967295`), darf `ensure_pci_mmio_ready()` Register **nur** neu
  schreiben, wenn tatsächlich ein Reset/Deaktivieren erkannt wurde. Der Boot-Sound läuft im Kernel als **One-Shot** (kein Loop) und wird nach dem
  ersten Durchlauf sauber beendet.
- **Performance- & Boot-Log-Tracking:** Boot-Logs werden mit SMBIOS-Modellpräfix benannt (`<Modell>-<YYYYMMDD-HHMMSS>-boot.log`, z. B. `A1278-`,
  `A1425-`, `A1502-`, `QEMU-`). Wenn neue Messwerte von echter MacBook-Hardware (z. B. vom gemounteten `FERRUMOS`-USB-Stick) oder relevante
  QEMU-Referenzläufe ausgewertet werden, die Zeiten in `docs/audio-benchmarks.md` fortschreiben (ohne lokale Benutzerpfade). Unterschiede bei der
  Messbasis (z. B. `Block0` über `500 ms` vs. volle `2.000 ms`) und noch offene Hardware-Tests explizit kennzeichnen.
- **SIMD-Intrinsics (AVX 1.0 + SSE2):** Neben dem Verbot von AVX2/FMA3 auch keine SSE4.1-Intrinsics voraussetzen (z. B. `_mm_and_ps`/`_mm_sub_ps`
  statt `_mm_blendv_ps`). Intrinsic-Aufrufe auch innerhalb von `unsafe fn` in `unsafe { ... }` kapseln (`unsafe_op_in_unsafe_fn`).
- **Bare-Metal-`cfg`-Gating in `ferrum-kernel`:** Da `ferrum-kernel` sowohl `lib` (Host-Tests) als auch `bin` (`x86_64-unknown-none`) baut, reinen
  Bare-Metal-Code (`global_asm!`-ISR-Stubs, `lidt`/`lgdt`/`ltr`, `rust_exception_dispatch`) mit
  `#[cfg(all(target_arch = "x86_64", target_os = "none"))]` kapseln (nicht bloß `not(test)`), und `function_casts_as_integer` mit
  `as *const () as usize as u64` vermeiden.
- **CI- & `Makefile`-Gleichlauf (`ci.yml`):** `.github/workflows/ci.yml` delegiert an `make test`, `make clippy` und `make esp-release`, damit Host-,
  HAL-, Bare-Metal-Kernel- und AVX-UEFI-Targets nicht vom `Makefile` auseinanderlaufen. Bei Änderungen an `crates/kernel/src/main.rs` auch den
  featurelosen Host-Clippy-Lauf (`cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings`) sauber halten: `dead_code`/`unused_*`-Ausnahmen ggf.
  nur per `#[cfg_attr(not(...), allow(...))]` für Nicht-Bare-Metal bzw. fehlende `target-*`-Features setzen, damit Bare-Metal-Prüfungen strikt
  bleiben.
- **Exception-/Panic-Darstellung & Font:** Für Fehler-Banner auf dem GOP-Framebuffer die vorhandene prozedurale Spline-Font
  (`ferrum_hal::video::font`) nutzen (keine ungefragte 8×8-Bitmap-Font). `lookup_glyph` enthält aktuell kein `#` – daher in großen Überschriften
  `GP FAULT`, `BP BREAKPOINT`, `PF PAGE FAULT` ohne `#` schreiben. Hinweis für Fault-Tests: `0xDEAD_BEEF_0000_0000` ist auf x86_64 nicht-kanonisch
  (`#GP`, vec=13); für `#PF` (vec=14 inkl. `CR2`) eine kanonische ungemappte Adresse verwenden.
- **Intel-Display-Planes & Tiling-WM-Architektur:** CPU und GPU dürfen nicht unkoordiniert gleichzeitig in denselben sichtbaren Framebuffer schreiben;
  stattdessen getrennte Display-Planes oder GPU-Compositing mit Page Flip verwenden. Für den geplanten Tiling-WM gilt die 3-Plane-Aufteilung pro Pipe:
  **Primary Plane** = dynamischer Hintergrund (CPU/Framebuffer), **Sprite/Overlay Plane** = nebeneinanderliegende Kachelfenster (GPU), **Cursor
  Plane** = Mauszeiger oder (im reinen Tastaturbetrieb ohne Maus) **Glowing Text-Cursor**. **Hardware-Limits beachten:** `A1278` (Gen 6/7), `A1425`
  (Gen 7) und `A1502` (Gen 7.5/8) bieten pro Pipe nur **1 Sprite-Plane** **ohne Per-Pixel-Alpha** (`XRGB8888` + **Source Color Keying** für
  transparente Gaps zum Wallpaper; halbtransparente Fenster erfordern dort Compositing). Erst `A1708` (Gen 9/9.5) unterstützt Universal Planes (2
  Sprite-Planes auf Pipe A/B, 1 auf Pipe C) mit echtem `ARGB8888`-Per-Pixel-Alpha. Die **Hardware-Cursor-Plane** unterstützt auf allen Haupt-Targets
  (`A1278`–`A1708`) `64×64`, `128×128` und `256×256` Pixel mit **32-Bit `ARGB8888` Pre-multiplied Alpha** (`MCURSOR_MODE_*_ARGB_AX` – geeignet für
  additive Glow-Effekte, Positionierung via `CURPOS`, Puls-Frames via `CURBASE`).
- **`QueryVariableInfo` & Apple EFI 1.10 (`0x0001000A`):** Auf `A1278`, `A1425` und `A1502` ist `EFI_RUNTIME_SERVICES::QueryVariableInfo` (Offset
  `0x80`, UEFI 2.0+) nicht vorhanden (`UEFI 0x0001000A < 2.0`). Vor dem Aufruf immer `revision >= 0x0002_0000 && header_size >= 136` prüfen und sonst
  `n/a` im `--- NVRAM ---`-Abschnitt des `boot.log` ausweisen. `runtime_get_variable_addr` / `runtime_set_variable_addr` hingegen bewusst weiter gegen
  `header_size >= 96` prüfen, damit ältere Apple-EFIs NVRAM-Lese-/Schreibzugriff behalten.
- **Footer-Pacing, Einheiten & `GlyphAtlas`-ASCII-Grenze:** Der Kernel-Hauptloop nutzt einen driftfreien `RDTSC`-Deadline-Pacer (Standard `120 Hz`,
  live umschaltbar per `fps 60|120|240|max`) und misst `frame_us` über die gesamte Frame-Arbeit ohne Pacer-Wartezeit. Im Footer die Bootzeit in
  Sekunden mit einer Nachkommastelle (`1.5s`) und `frame_us` in `µs` anzeigen. Da `GlyphAtlas` aktuell nur ASCII `0x20..=0x7E` enthält (andere Zeichen
  fallen auf Leerzeichen zurück), müssen Nicht-ASCII-Symbole wie `µ`, Sonne oder Mond im Footer prozedural gezeichnet werden (`draw_micro_symbol`,
  `draw_day_night_icon`).
- **Hot-Loop- vs. Cold-Code-Inlining (`kernel_main`):** `#[inline(always)]` nur in echten Audio-/Video-Hot-Loops (`synth.rs`, `audio_dt.rs`)
  einsetzen. Wegen globalem `lto = true` + `codegen-units = 1` + `opt-level = 3` einmalige Init-, Diagnose- und Shell-Pfade (`mm::init`,
  `verify_alloc_primitives`, `run_heap_bench`, `render_hud_header`, `render_split_cards`, `bake_ascii_with_pump`, `execute_command`) mit
  `#[inline(never)]` (bzw. `#[cold] #[inline(never)]`) außerhalb von `kernel_main` halten, damit der L1I-Cache (`32 KiB` auf Ivy Bridge/Broadwell) und
  die Symbolübersicht sauber bleiben.
- **Konsistente Target-Anzeige bei neuen Modellen:** Beim Ergänzen eines `HardwareTarget` alle sichtbaren Modell-Texte gemeinsam anpassen und per
  QEMU-`screendump` gegenprüfen: HUD-Header-Pills (`crates/kernel/src/graphics/header.rs`), Shell-Prompt (`ferrum@<modell>` in
  `crates/kernel/src/main.rs`), GPU-Statuszeile (`Gen7 dry-run: PASS` nur bei `target-a1278`/`target-a1425`, sonst `SoftPipe active`) sowie
  `MacBook-Treffer:` in `crates/boot/src/main.rs`.
- **`.disk_label`-Pipeline & griechische Glyphen (`scripts/make-disk-label.sh`):** Apple-EFI-Labels bleiben strikt **einzeilig** (`12 px` / `24 px`)
  mit den **15 reinen Mac-256-Farben-CLUT-Graustufen** (ohne `0xD5` = `#000033`), gerendert über `-filter Triangle` (kein `LanczosSharp`-Halo) und
  Schwellwert-Mapping (`>= 238 -> 0x00`, `<= 68 -> 0xFF`). **Griechische Glyphen (`U+0370..=U+03FF`, `U+1F00..=U+1FFF`) immer bold rendern** (Pango:
  `JetBrains Mono` besitzt `Ω`/`Σ`, aber kein Digamma `Ϝ` `U+03DC` → Fallback `DejaVu Sans Mono Bold`); `.disk_label.contentDetails` bleibt ASCII.
- **Audio-Strategie-Isolation & Deduplizierung:** Unterschiedliche Codec-Familien als eigene schlanke Strategie-Dateien in
  `crates/hal-audio/src/strategy/` führen (`intel_hda.rs`, `cirrus.rs`, `realtek.rs`), aber gemeinsame PCI-/GPIO-/Widget-Walk-Helfer dedupliziert in
  `strategy/mod.rs` belassen (kein Copy-Paste von `configure_generic_hda_widgets`).
- **Zero-SIMD-Clobber in Hardware-IRQ-Stubs & APIC-EOI-Regeln (M5+):** Alle schnellen Hardware-IRQ-Stubs (`0x30` APIC-Timer, `0x27`/`0x2F`
  PIC-Spurious, `0xFE` APIC-Error, `0xFF` APIC-Spurious) in `crates/kernel/src/arch/irq.rs` als reine Integer-`global_asm!`-Fastpaths umsetzen (0
  berührte `XMM`/`YMM`-Register!). `0x30` und `0xFE` senden LAPIC-EOI (`[LAPIC + 0xB0] = 0`); `0xFF` (Spurious) und `0x27`/`0x2F` (PIC-Spurious)
  senden **kein** LAPIC-EOI. In `panic.rs` sofort `cli` + `crate::arch::apic::stop_on_crash()` vor dem Zeichnen der Fehler-Krabbe aufrufen.
- **Font-Renderer-Kurvenarchitektur (`docs/font-rendering-analysis.md`):** In beiden Font-Renderern (`crates/common/src/font.rs` und
  Kernel-`JetBrains Mono`/`atlas.rs`) künftig **Kreis-/Ellipsenbögen (`A`)** einsetzen; auf Kernel-Ebene zusätzlich **Superellipsen ($L_p$)** und
  **Catmull-Rom-Splines** (für `.rodata`-Kompression & M13-Nerd-Font-Icons) vorsehen und bewusst auf kubische Béziers (`C`) verzichten.
- **`16-KiB`-Kernel-Stack & versteckte Rust-Stack-Fresser (M6+):** `crates/kernel/kernel.ld` reserviert **`16 KiB`** (`16.384 B`) hinter der
  ungemappten `4-KiB`-`__stack_guard_page`. Im Kernel **niemals** `slice::sort_by_key` (`driftsort_main` belegt `4.096 B` Stack!) nutzen, sondern
  `sort_unstable_by_key`. Große Heap-Container (z. B. `UsbBusInventory`, `KernelRuntimeState`) **niemals** per `Box::new(T::new())` /
  `raw.write(T::new())` initialisieren (erzeugt RValue-Stack-Temporary → `#DF`!), sondern via `alloc_zeroed` + In-Place-`reset()`.
  Release-Kernel-Stacks mit `python3 scripts/check-stack-sizes.py` prüfen (`<= 2.048 B` pro Funktion, `kernel_main <= 1.536 B`; wird automatisch
  über `make kernels-release` / `make esp-release` erzwungen). `EfiRuntimeServicesCode` (UEFI-Typ `5`) wird strikt als `R+X` (`PTE_PRESENT` ohne
  `PTE_WRITABLE`/`PTE_NX`, `PagingStats::rwx_pages == 0`) gemappt; `IOAPIC_LOCK` serialisiert indirekte I/O-APIC-Zugriffe (`IOREGSEL`/`IOWIN`),
  und `route_device_irq` priorisiert `1. Single-Vector MSI-X -> 2. MSI -> 3. Legacy INTx -> 4. PolledFallback`.
- **PCI-BAR-Schutz, `ferrum-hal-usb` & Zero-SIMD-PCI-IRQs (`0x40..=0x4F`):** Beim PCI-Scan (`ferrum_hal::bus::pci_scan`) niemals
  `COMMAND.MSE` auf aktiven Display-Controllern (`class == 0x03`) oder dem laufenden HDA-Audio-Controller (`BootInfo.audio`) für `0xFFFF_FFFF`-Sizing
  abschalten (Read-Only!). `ferrum-hal-usb` bleibt aus `ferrum-boot` draußen (`0 B`) und wird im Kernel modellspezifisch ge-gatet (`target-a1181`
  → `ehci+ohci`, `target-a1278`/`a1425` → `ehci+xhci`, `target-a1502` → `xhci`). **Reihenfolge strikt `xHCI -> EHCI -> OHCI`**, damit `EHCI` auf
  `A1181` (`MacBook5,2`, ohne internen USB-2.0-Hub) Full-/Low-Speed-Ports per `PortOwner=1` an `OHCI` übergibt. Level-getriggerte `INTx`-Leitungen
  (`EHCI`/`OHCI`) werden in den Zero-SIMD-Stubs (`0x40..=0x4F`) vor `LAPIC EOI` am I/O-APIC maskiert und erst nach `ack_interrupts()` demaskiert.
  `overflow-checks = true` bleibt im `[profile.release]` aktiv (`wrapping_*` für absichtliches Wrapping; `rdrand` nur nach `CPUID.01H:ECX[30]`).
