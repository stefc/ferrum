---
description: Projektregeln, Sicherheitsleitplanken und Build-Invarianten für ϜerrumΩΣ.
---

# ϜerrumΩΣ – Agenten-Regeln

## Sprache & Kommunikation
- **Deutsch & Markdown:** Antworte auf Deutsch; Repo-Doku (`README.md`, `docs/*`) und Code-Kommentare auf
  Deutsch. Neue/bearbeitete Markdown-Dateien vor Abnahme mit
  `cargo run --manifest-path tools/wrap-markdown/Cargo.toml -- -w 110 <pfade>` formatieren (`--check`).
- **Blueprint-Skizzen:** Milestone-Pläne (`docs/planning/M<N>.md`) erhalten mindestens eine monochrome
  Blueprint-PNG unter `assets/*.png`; bei Research-Plänen (`docs/research/<slug>-plan.md`) optional. PNGs via
  `rsvg-convert` im `#f7f7f5`-Punktraster rendern und per `read_file` prüfen.
- **Ehrlichkeit:** Klar benennen, welche Tests/Prüfungen liefen und welche offen sind (z. B. echte
  MacBook-Hardware).
- **MCP-Server-Hinweis:** MCP-Server lassen sich durch Agenten nicht selbst initialisieren. Ist ein
  benötigter MCP-Server (z. B. `github`) beim Aufgabenstart nicht verfügbar/initialisiert, den Nutzer
  sofort kurz darüber informieren, bevor auf CLI-Fallbacks (`gh` mit `BypassSandbox`) ausgewichen wird.
  Read-Only-Subagenten, die MCP-Tools nutzen sollen, per `define_subagent` (`EnableWriteTools: false`,
  `EnableMCPTools: true`) statt dem MCP-losen Built-in-`research`-Typ starten. Bricht ein MCP-Aufruf in
  einem Hintergrund-Subagenten einmal mit einem Permission-Timeout (`60 s`) ab, dort keine weiteren
  MCP-Calls mehr versuchen, sondern sofort auf `rg -n` + enge `read_file`-Fenster (`StartLine`/`EndLine`),
  `cargo`/`make`/`scripts/check-*.py` bzw. `gh` (`BypassSandbox: true`) ausweichen.

## Scope & Hardware-Sicherheit
- Immer nur den explizit angefragten Milestone/Sprint implementieren (`docs/roadmap.md`), nicht eigenmächtig
  vorspringen.
- **Speicher-Schutz:** Ungetesteten Storage-/FS-Code niemals gegen das interne macOS-Volume testen. Erst
  QEMU/OVMF, auf Hardware nur den separaten `FERRUMOS`-USB-Stick.
- **Hardware-Ziele:** **A1181** (`MacBook5,2`), **A1278** (`MacBookPro9,2`), **A1425** (`MacBookPro10,2`),
  **A1502** (`MacBookPro12,1`), später **A1708**.
- **Hardware-Bring-up (M8+):** Skill `.agents/skills/ferrum-hardware-bringup/SKILL.md` anwenden
  (`<Modell>-hardware.yaml`-Audit vorab, RW1C/64-Bit-Checkliste, aktives QEMU-Gerät, First-Error-Freeze).

## Build- & Repo-Invarianten
- Kein Default-Target in `.cargo/config.toml` (Host-Tests:
  `cargo test -p ferrum-common -p ferrum-kernel --lib`). Bootloader-/Kernel-Targets explizit über `Makefile`.
- **CI-Gleichlauf:** `.github/workflows/ci.yml` nutzt `make test`, `make clippy`, `make esp-release`. Bei
  Änderungen an `crates/kernel/src/main.rs` auch `cargo clippy -p ferrum-kernel --lib -- -D warnings` sauber
  halten (`#[cfg_attr(not(...), allow(...))]`).
- `rust-toolchain.toml` (`nightly`, `rust-src`, `x86_64-unknown-uefi`), `LICENSE-APACHE` und `efi_main`
  (`pub unsafe extern "efiapi" fn efi_main(...)` + `# Safety`) unverändert lassen. Keine Build-Artefakte
  (`target/`, `dist/`, `*.efi`, `*.img`) oder lokalen Benutzerpfade committen; `Cargo.lock` wird getrackt.
- **Standalone-Host-Tools (`tools/<name>/`):** Native Rust-Hilfswerkzeuge und MCP-Server außerhalb des
  Bare-Metal-Workspaces als eigenes Crate mit leerem `[workspace]`, `MIT OR Apache-2.0`-Dependencies und
  `/tools/*/target/` in `.gitignore` anlegen, ohne Root-`Cargo.toml` oder Root-`Cargo.lock` zu ändern.
- **Cleanroom (`MIT OR Apache-2.0`):** Shell-Befehle, Treiber und Subsysteme strikt aus öffentlichen
  Spezifikationen, Manpages (`search_web`) und Datenblättern entwickeln — niemals lokale Host-Binaries
  (`--help`, `strings`, Disassembly) oder GPL-Code inspizieren.
- **Git-Worktrees (`.worktrees/<name>`):** Worktrees immer unter `.worktrees/<name>` anlegen (`implement`,
  `research`, `feature/<slug>`). Nach Wechsel auf `.worktrees/<name>` alle Reads/Edits/Befehle strikt auf
  diesen Pfad beschränken, ohne Haupt-Checkout oder parallele Worktrees anzutasten.
- **Worktree-Basis & `BypassSandbox`-Disziplin:** Neue Ticket-/Implementierungs-Worktrees nach
  `git fetch origin dev` immer von `origin/dev` abzweigen (nie von lokalem `dev`, falls dort unpushte
  Commits/Stashes liegen). Schreibende `git`-Befehle und `gh`-Aufrufe (`BypassSandbox: true`) niemals per
  `&&`/`;` verketten und in doppelten Anführungszeichen keine Backticks oder `$(...)` nutzen (`--body-file`
  bzw. reinen ASCII-Text verwenden, damit Prefix-Auto-Approval greift und Subagenten nicht in
  `60-s`-Permission-Timeouts laufen).
- **Dual-EFI & ISA-Grenzen:** `ferrum-boot` baut parallel `target/ferrumOs.efi64` (`BOOTX64.EFI`) und
  `target/ferrumOs.efi32` (`BOOTIA32.EFI`, `trampoline32.rs`). **Kein AVX2/FMA3, kein `LZCNT` (`F3 0F BD`)
  und kein BMI1 (`andn`/`bextr`/`blsi`/`blsmsk`/`blsr`)** auf Core 2 Duo (`A1181`) oder Ivy Bridge
  (`A1278`, `A1425` — `F3 0F BD` wird dort still als `REP BSR` dekodiert; `BSR`/`BSF` mit `mask != 0`
  nutzen; LLVM-`rep bsf` `F3 0F BC` / `tzcnt` ist für `x != 0` semantisch identisch zu `bsf` ohne `#UD` und
  wird von `check-isa-gates` als `[Hinweis]` gezählt) sowie **kein AVX/SSE4.1/`PCID`/`INVPCID`** auf
  `A1181` oder im Bootloader. Intrinsics auch in `unsafe fn` mit `unsafe { ... }` kapseln.
- **Modellspezifische Kernel (`kernel.<modell>`, Basis `0x04000000`):** `a1181` (`core2`), `a1278`/`a1425`
  (`ivy`), `a1502` (`broadwell`). `scripts/pack-kernel.py` erzeugt `FRLZ4K\0\x01` (Dev) bzw.
  Ed25519-signiertes `FRLZ4K\0\x02` (`config/kernel-signing.pub`; `REQUIRE_SIGNED=1` im Release).
- **Bare-Metal-`cfg`:** Reinen Bare-Metal-Code (`global_asm!`, `lidt`/`lgdt`/`ltr`) mit
  `#[cfg(all(target_arch = "x86_64", target_os = "none"))]` kapseln. `overflow-checks = true` bleibt im
  Release aktiv (`wrapping_*` nutzen; `rdrand` nur nach `CPUID.01H:ECX[30]`).

## Boot-Medium, Apple EFI & Bootscreen
- **GPT + FAT32-ESP & Assets:** Images via `scripts/make-usb-img.sh`, `.VolumeIcon.icns` via
  `scripts/make-volume-icon.sh`, `.disk_label*` via `scripts/make-disk-label.sh` (einzeilig, 15
  Mac-CLUT-Graustufen ohne `0xD5`).
- **USB-Sync & `boot.efi`:** `target/esp/EFI/BOOT/` aktuell halten. Auf dem `FERRUMOS`-Stick neben
  `EFI/BOOT/*`, `kernel.a*`, `EFI/FERRUM/*.elf`, `EFI/FERRUM/DRV/*.elf` und `.disk_label*` **immer auch
  `System/Library/CoreServices/boot.efi` aktualisieren** (Apple EFI bootet diesen Pfad vorrangig). In
  Agent-Sessions `udisksctl mount/unmount` + `cp` + `cmp -s` + `scripts/verify-ferrum.py` + `sync` nutzen.
- **Boot-Logs & Konsole:** `ferrum-boot` schreibt vor `ExitBootServices()`
  `<Modell>-<YYYYMMDD-HHMMSS>-boot.log` sowie ausschließlich im `Esc`-Textmodus bzw. bei `F2`
  (`<MODELL>-hardware.yaml`). `ϜerrumΩΣ` nur im GOP-Renderer nutzen,
  auf `con_out`/Logs immer ASCII `FerrumOS`. Vor `QueryVariableInfo`
  `revision >= 0x0002_0000 && header_size >= 136` prüfen (fehlt auf Apple EFI `0x0001000A`).
- **BootInfo-ABI (v8) & Bootscreen:** Cross-Bitness-`#[repr(C)]` ohne `Option`/`usize`
  (`FERRUM_BOOT_ABI_VERSION = 8`, `400 B`); Layout-Änderungen erfordern Bump + `size_of`/`offset_of!`-Tests.
  Dirty-Rects nur aus RAM-Backbuffer restaurieren (nie VRAM-Reads). Keine Debug-Overlays im Normalboot; Fehler
  färben `logo_crab` (rost=OK, blau=Diag, gelb=Warn/`panic!`, lila=fatal). NVRAM (`docs/spec/NVRAM_SPEC.md`):
  `BootConfig` (1 B, max. 1 Write/Boot), `ChimeVolume` (1 B), `GeoPosition` (3 B LE H3 Res 6).

## Kernel-, Speicher-, Grafik- & HAL-Architektur
- **`16-KiB`-Stack & `alloc_zeroed`-Falle:** `kernel.ld` reserviert `16 KiB` hinter `4-KiB`-Guard-Page
  (`scripts/check-stack-sizes.py`: `<= 2.048 B`/Funktion, `kernel_main <= 1.536 B`). Im Kernel niemals
  `slice::sort_by_key` (`sort_unstable_by_key` nutzen) und große Container per `alloc_zeroed` + In-Place-Init
  anlegen. **Wichtig:** `alloc_zeroed` dekodiert `0x00` in `Option<Enum>` als `Some(Variante0)` — jedes
  Enum/`Option`-Feld explizit per `write(None)`/`reset()` initialisieren! `KERNEL_EFI_PML4` mappt alle
  UEFI-Typen 1:1 (`rwx_pages == 0`); 2-stufiges Reclaim gibt `LoaderCode` früh und
  `LoaderData`/`BootServicesData` nach HDA-One-Shot frei.
- **Ring-3-Isolation (`0`-Symbol-Microkernel):** Higher-Half (`0xFFFF_FFFF_8000_0000`), Direct Physical Map
  (`0xFFFF_8000_0000_0000`). Shell-Befehle laufen in 8 signierten Ring-3-Utilities (`EFI/FERRUM/*.elf`),
  Treiber (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`) in 4 Ring-3-Servern (`EFI/FERRUM/DRV/*.elf`).
  **`ferrum-kernel` darf `0` Symbole aus `ferrum_hal_{usb,storage,fs,audio}` enthalten**
  (`scripts/check-driver-isolation.py --strict`); alle 13 Ring-3-ELFs strikt `0`
  AVX/SSE4.1/`lzcnt`/BMI1/`rdtscp` (`make isa-check`).
  `SYSCALL`/`SYSRET` wahrt `SWAPGS`, prüft Lower-Half `< 0x0000_8000_0000_0000` (`iretq`-Fallback) und
  maskiert `IA32_SFMASK = IF|DF|TF|AC`.
- **Zero-SIMD-IRQs & SMP:** Schnelle IRQ-Stubs (`0x30`, `0x27`/`0x2F`, `0x40..=0x4F`, `0xFE`, `0xFF`) sind
  reine Integer-`global_asm!`-Fastpaths (`0` XMM/YMM); Spurious (`0xFF`, `0x27`, `0x2F`) senden **kein** EOI.
  `route_device_irq` priorisiert `MSI-X -> MSI -> INTx -> Polled`. In `panic.rs` sofort `cli` +
  `apic::stop_on_crash()`. SMP (`arch/smp.rs`) beachtet HT (`2C/2T` auf `A1181` vs. `2C/4T` auf
  `A1278`..`A1708`), `CR4.OSFXSR`/`OSXSAVE` in `ap1_asm_entry` vor Rust-Prolog, `RW+NX` -> `R+X` für Trampolin
  (`0x8000`), ohne `ARAT` (`A1181`) nur `STI; HLT`.
- **HAL, PCI & Intel-`VT-d`:** `ferrum-hal-audio` hängt nur von `ferrum-common` ab; `ferrum-hal-nvram` trennt
  `default` (Bootloader, read-only) von `write`+`geo` (Kernel). Beim PCI-Scan niemals `COMMAND.MSE` auf
  aktiven Display- (`class == 0x03`) oder HDA-Controllern abschalten. **Apple-EFI-`VT-d` (`A1278`–`A1502`):**
  `DRHD #1` (`0xFED91000`) läuft live (`TES=1`, `IRES=1`) → `GCMD` aus `read32(GSTS) & 0x96FF_FFFF` ableiten,
  `RMRR`-Fenster 1:1 mappen, bei `ECAP.C == 0` `clflush + mfence` (`A1181`: `BypassDirectDma32`).
- **USB-Stack (`ferrum-hal-usb`):** Läuft nur in `usb-drv.elf`, Init-Reihenfolge **`xHCI -> EHCI -> OHCI`**.
  Intel-7-Series-EHCIs (`A1278`/`A1425`) verlangen `buffer_hi: [u32; 5]` (`EhciQh` = `128 B`, `EhciQtd` =
  `64 B`), `OS_OWNED`, `RL = 0` für FS/LS-Split-Control, `CMD_ASE` erst beim ersten Control-Transfer. Bei
  `xHCI` ist `PORTSC_PED` `RW1CS` (`0` beim Schreiben!).
- **Display-Planes & HUD:** 3-Plane-Architektur (Primary, Sprite/Overlay ohne Per-Pixel-Alpha auf
  `A1278`–`A1502`, Cursor `ARGB8888`). `GlyphAtlas` bäckt 106 Spline-Glyphen
  (`scripts/gen-jetbrains-spline-font.py`), Pacing über `RDTSC` (`120 Hz`). Bei neuem `HardwareTarget` alle
  sichtbaren Modell-Texte (HUD, Prompt `ferrum@<modell>`, Bootloader) synchron halten.
