---
description: Projektregeln, Sicherheitsleitplanken und Build-Invarianten für FerrumOS.
---

# FerrumOS – Agenten-Regeln

## Sprache & Kommunikation
- Antworte auf Deutsch und halte Repo-Dokumentation (`README.md`, `docs/*`) sowie Code-Kommentare auf Deutsch.
- Gib ehrlich an, welche Tests/Prüfungen tatsächlich gelaufen sind und welche noch offen sind (z. B. echte MacBook-Hardware oder YAML-Parsing).

## Scope & Hardware-Sicherheit
- Implementiere immer nur den explizit angefragten Milestone/Sprint (vgl. `docs/roadmap.md`). Nicht eigenmächtig zum nächsten Milestone springen.
- **Speicher-Sicherheitsregel:** Ungetesteten Storage- oder Dateisystem-Code niemals gegen das interne macOS-Volume eines MacBooks testen. Immer zuerst QEMU/OVMF verwenden, auf echter Hardware ausschließlich einen separaten USB-Stick oder eine Testpartition.
- Hardware-Zielreihenfolge: Start mit **A1278** (`x86_64-unknown-uefi`), spätere Ausdehnung auf A1425, A1502, A1708 und ggf. A1181.

## Build- & Repo-Invarianten
- Kein Default-Target in `.cargo/config.toml` setzen, damit Host-Tests (`cargo test -p ferrum-common -p ferrum-kernel`) direkt laufen. Für den Bootloader das Target explizit angeben.
- **AVX als Mindestvoraussetzung (kein AVX2):** `ferrum-boot` wird über `targets/x86_64-unknown-uefi-avx.json` (`-mmx,-soft-float,+sse,+sse2,+avx`, `-Z json-target-spec -Z build-std=core,compiler_builtins -Z build-std-features=compiler-builtins-mem --offline` mit lokalem `rust-src`-Vendor) gebaut. Der reine Integer-Prolog `efi_start` (`global_asm!`) aktiviert `CR0`, `CR4.OSFXSR|OSXMMEXCPT|OSXSAVE` und `XCR0 |= 0x7` vor dem Sprung nach `efi_main`. Ältere CPUs ohne AVX (z. B. A1278 2008–2010 Core 2 Duo) werden bewusst nicht unterstützt. **Kein AVX2/FMA3 voraussetzen:** A1278 (`i5-3210M`) und A1425 (`i7-3540M`) sind Ivy Bridge (nur AVX 1.0); nur A1502 (`i5-5287U`, Broadwell) hat AVX2.
- `rust-toolchain.toml` nicht von `nightly` / `rust-src` / `x86_64-unknown-uefi` wegändern, solange nicht ausdrücklich gewünscht.
- `efi_main` in `crates/boot` als `pub unsafe extern "efiapi" fn efi_main(...)` mit `# Safety`-Dokumentation belassen (vermeidet `clippy::not_unsafe_ptr_arg_deref`).
- Bootfähige USB-Images für Apple EFI immer als **GPT + FAT32-ESP (`set 1 esp on`)** über `scripts/make-usb-img.sh` erzeugen, nicht als rohes Superfloppy-FAT32.
- Keine Build-Binaries oder Images (`target/`, `dist/`, `*.efi`, `*.img`) committen; `Cargo.lock` wird getrackt. `LICENSE-APACHE` unverändert (SPDX-Original) belassen.
- Keine lokalen Benutzerpfade in Repo-Dateien aufnehmen (öffentliches Repository).
- **Apple-EFI-Konsole & Grafikmodus:** Vor `con_out`-Ausgaben (`SimpleTextOutputProtocol`, z. B. im `Esc`-Konsolenmodus oder bei fehlendem GOP) muss `EFI_CONSOLE_CONTROL_PROTOCOL::SetMode(Text)` (`F42F7782-012E-4C12-9956-49F94304F721`) aufgerufen werden, sofern vorhanden (ältere Intel-Macs starten sonst unsichtbar im Grafikmodus; OVMF besitzt dieses Protokoll nicht). Im grafischen Default-Bootvorgang stattdessen in den Grafikmodus wechseln und `enable_cursor(false)` setzen, damit kein aktiver Text-Cursor den Framebuffer übermalt.
- **Volume-Icon-Pipeline:** `assets/ferrum.png` ist die getrackte Quelle; `assets/Ferrum.iconset/` und `*.icns` bleiben in `.gitignore`. `.VolumeIcon.icns` immer über `scripts/make-volume-icon.sh` erzeugen, damit Legacy-`it32`/`t8mk`-Chunks (128×128 PackBits-RLE, 4 führende Null-Bytes) für ältere Apple-EFI-Startup-Manager erhalten bleiben.
- **MacBook-„Lebenszeichen“:** Keinen Legacy-PC-Speaker-Beep (`0x61`) als Boot-Nachweis auf MacBooks verwenden (nicht verdrahtet); stattdessen UEFI-Konsole, GOP oder Intel HDA nutzen.
- **USB-Update:** Zum schnellen Aktualisieren von `EFI/BOOT/BOOTX64.EFI` auf einem bereits eingerichteten FerrumOS-Stick bevorzugt `./scripts/update-usb-efi.sh` nutzen (prüft `TRAN=usb`, `vfat`, Label `FERRUMOS` und `FERRUM.TXT`).
- **`target/esp` synchron halten:** Nach Änderungen an `ferrum-boot` neben `scripts/make-usb-img.sh` auch `target/esp/EFI/BOOT/BOOTX64.EFI` aus dem `--release`-Build aktualisieren, damit Verzeichnis-Starts in QEMU keinen veralteten Stand booten.
- **Bootscreen- & Retina-Performance:** Trotz AVX sollten zeitkritische Bootscreen-Pfade RAM-Zeilen-Bursts (`copy_nonoverlapping`) statt direkter Einzelpixel-VRAM-Writes nutzen, Layer gestaffelt (schnellster zuerst) in Top-to-Bottom-Reihenfolge einblenden und statische Zonen cachen (z. B. Zone-3-Caches `title_glow_cache`/`title_static_cache`). Auf Retina-Displays (`height >= 1200`) werden Hintergrund und Logo-Sprites in 2×2-Blöcken gerendert und Fades in 2 Stufen (`[128, 255]`) statt 4 ausgeführt, während Typografie und Fortschrittsbalken nativ scharf bleiben.
- **Markenname `ϜerrumΩΣ` (nur GOP):** Im grafischen GOP-Bootscreen (`font.rs`/`splash.rs`) `ϜerrumΩΣ` (`U+03DC`, `U+03A9`, `U+03A3`, `errum` lateinisch klein) über prozedurale Spline-Glyphen darstellen. Auf der UEFI-Textkonsole (`con_out`) und im `boot.log` hingegen immer `FerrumOS` verwenden (Apple EFI auf A1278/A1425/A1502 und OVMF melden `TestString` fälschlich als `ok`, stellen die Glyphen aber nicht dar; `EFI_HII_FONT_PROTOCOL` fehlt auf allen drei Apple-EFIs).
- **Bootscreen Shared State & `RDTSC`:** ABI-Übergabe-Structs in `ferrum-common` (`PixelFormat`, `FramebufferInfo`, `BootAnimState`, `BootInfo`) müssen `#[repr(C)]` ohne Rust-ABI-`Option` sein. Die Animation nutzt eine gemeinsame `RDTSC`-Zeitbasis (`elapsed_s` / `last_t`) mit rein deterministischen Partikel-/Pulsfunktionen ohne Partikel-Arrays im Shared State; Dirty-Rect-Restaurierungen erfolgen ausschließlich aus dem RAM-Backbuffer (niemals VRAM-Reads).
- **Performance- & Boot-Log-Tracking:** Wenn neue `<timestamp>-boot.log`-Messwerte von echter MacBook-Hardware (z. B. vom gemounteten `FERRUMOS`-USB-Stick) oder relevante QEMU-Referenzläufe ausgewertet werden, die Zeiten in `docs/audio-benchmarks.md` fortschreiben (ohne lokale Benutzerpfade). Unterschiede bei der Messbasis (z. B. `Block0` über `500 ms` vs. volle `2.000 ms`) und noch offene Hardware-Tests explizit kennzeichnen.
- **SIMD-Intrinsics (AVX 1.0 + SSE2):** Neben dem Verbot von AVX2/FMA3 auch keine SSE4.1-Intrinsics voraussetzen (z. B. `_mm_and_ps`/`_mm_sub_ps` statt `_mm_blendv_ps`). Intrinsic-Aufrufe auch innerhalb von `unsafe fn` in `unsafe { ... }` kapseln (`unsafe_op_in_unsafe_fn`).
