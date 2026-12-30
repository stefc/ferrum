# Rust-OS für das MacBook Pro A1278 – Projektplan

**Zielgerät:** A1278 (bevorzugt 2011/2012: MacBookPro8,1 / 9,2, Intel HD 3000/4000, 64-Bit-EFI)
**Sprache / Target:** Rust nightly, `no_std`, `x86_64-unknown-uefi`
**Sprintlänge:** 3 Wochen · **Umfang:** 14 Sprints ≈ 42 Wochen (ca. 10 Monate bei Teilzeit)

## Projektziel (Version 1.0)

Der A1278 bootet per UEFI, zeigt ein PNG-Bild, spielt einen Boot-Sound ab, nimmt Tastatureingaben entgegen,
liest und schreibt eine FAT-Partition und
startet einen eigenen Terminalemulator mit Nerd Font und einer kleinen Shell (Befehle orientiert an den
Rust-Coreutils `uutils`).

**Nicht im Umfang von 1.0:** WLAN, 3D-Beschleunigung, Sway/Wayland, Linux-Syscall-Kompatibilität, echte
`uutils`-Binaries, andere Dateisysteme als
FAT32/exFAT.

## Meilensteine im Überblick

| Meilenstein | Beschreibung | Ende Sprint |
|---|---|---|
| **M1** | UEFI-„Hello World“ läuft in QEMU und auf dem A1278 *(zusätzlich A1425, A1502)* | 1 ✅ |
| **M2** | Prozeduraler GOP-Splash läuft auf A1278 *(zusätzlich A1425, A1502)* | 2 ✅ |
| **M3** | Exceptions werden als lesbarer Text angezeigt, Kernel läuft nach `ExitBootServices` *(inkl. „Forge Glass“-Konsole auf A1278, A1425, A1502)* | 3 ✅ |
| **M4** | Heap läuft (`Vec`, `String`, `Box` funktionieren) *(Zoned Binary Buddy + 4-Level-Paging/`PAT-WC` + SLUB-Heap in QEMU verifiziert; echte Hardware offen)* | 4 |
| **M5** | Timer-Interrupts laufen, ACPI-Tabellen gelesen *(no_std ACPI, PIC/LAPIC/IOAPIC, HPET 1000 Hz, Zero-SIMD-IRQs, ACPI-Reclaim, lokale TZ)* | 5 ✅ |
| **M6** | PCI-Geräteliste und enumerierte USB-Geräte werden auf dem Bildschirm angezeigt *(QEMU/OVMF verifiziert; echte Hardware offen)* | 6 ✅ |
| **M7** | Tippen auf der Tastatur, Zeichen erscheinen *(Multi-Tier-USB-Hubs, HID-Boot-Keyboards auf `xHCI`/`EHCI`/`OHCI`, `DeIso`/`MacDeIso`, Live-HUD-Konsole auf QEMU & `A1181`–`A1502`)* | 7 ✅ |
| **M8** | Sektoren der SSD/HDD lesbar, GPT erkannt *(modellspezifische Feature-Flags: `USB-BOT`, `SATA-AHCI`, `PCIe-NVMe`, `MCFG`-ECAM Bus `> 3`, `Apple-APFS`-Write-Guard; QEMU & `A1181`–`A1502` verifiziert)* | 8 ✅ |
| **M9** | FAT32 (Read-Only für `/boot/efi`) & exFAT (Read/Write, per Default `rw`), Auto-Mount `/boot/efi` & `/mnt/data`, Shell (`cd`/`pwd`/`ls`/`cat`), Scrollback, `Tab`-Completion, 8 Kompass-ANSI-TTY-Sessions *(QEMU/OVMF verifiziert; echte MacBook-Hardware für finalen `v0.9.0`-Stand offen)* | 9 ✅ |
| **M10** | Architektur- & TechDebt-Bereinigung (M11-DMA-/Higher-Half-/Ring-3-Brücke, `hud`-Split, Stack-Sentinel), Bootzeit-Offensive (`3,0–3,9×` schnellerer Single-Pass-Splash, `AMP light` `AP1`), Nerd-TTY-Cockpit (Vim-Normal-Mode, `RPROMPT`, Pipes, `watch`, `:vsplit`, Bare-Metal-Inspektor, SMC/`battery`) & `9/9`-QEMU-Smoke-Matrix *(QEMU `9/9` inkl. `5G`-SMP + `A1181` auf `v0.11.147+` verifiziert; Gegentest auf `A1278`/`A1425`/`A1502` offen)* | 10 ✅ |
| **M11** | Prozessmodell, Higher-Half-Kernel + Direct Physical Map, `SYSCALL`/`SYSRET`, Ed25519-signiertes Ring-3-`ELF64` (`PT_NOTE` `SIG1`/`APP1`), Capability-IPC + `ClockPage`, 8 Ring-3-Utilities (`65` Applets per `__discover`) & Smooth-Scrolling ([`PROCESS_IPC_SPEC.md`](spec/PROCESS_IPC_SPEC.md); *QEMU `9/9` **und alle 4 Ziel-MacBooks `A1181`/`A1278`/`A1425`/`A1502`** auf `v0.11.1` inkl. `ipcbench` verifiziert*) | 11 ✅ |
| **M12** | Microkernel `Phase B`: Hardware-, Bus- & DMA-Treiber in Ring 3 (`BootInfo v8`, `MMIO`/`IRQ`-Pulses/`DmaMem`/`VT-d`, präemptiver HT-SMP-Scheduler, `0`-Symbol-Ring-0-HAL-Rückbau & Supervisor-Restart `drvkill`; *QEMU `12/12` + `v0.12.175` auf allen 4 MacBooks `A1181`–`A1502` inkl. `bootchart`/`ipcbench` verifiziert; Hardware-Nachtest `0`-Symbol-Stand offen*) | 12 ✅ |
| **M13** | Nerd-Font-Terminalemulator (`FeTerm`) mit zweistufiger `FGF`-Font-Pipeline (`boot.fgf` + `jetbrains-mono.fgf`), `ECMA-48`, Truecolor/OKLab, `bootchart` (`14` Phasen + JSON/YAML), `uname` & Nerd-Font-Shell-Prompt *(QEMU-Matrix verifiziert; echte MacBook-Hardware `A1181`–`A1502` als `[TD-43]` offen)* | 13 ✅ |
| **M14** | Shell mit Basis-Befehlen, stabiler Release **v1.0** | 14 |

---

## Sprint 1 – Setup und Hello UEFI (Woche 1–3) ✅

**Ziel:** Entwicklungsumgebung steht, eigener Code startet auf echter Hardware.

- [x] Rust nightly, `rust-src`, Target `x86_64-unknown-uefi` einrichten
- [x] Cargo-Workspace anlegen (Bootloader, Kernel, gemeinsame Crates)
- [x] QEMU mit OVMF aufsetzen, Build- und Start-Skript (`make run`)
- [x] USB-Stick mit FAT32 und `EFI/BOOT/BOOTX64.EFI` vorbereiten (inkl. GPT-ESP und `.VolumeIcon.icns`)
- [x] Textausgabe über UEFI-Console (inkl. `EFI_CONSOLE_CONTROL_PROTOCOL` für Apple EFI)
- [x] Start am A1278 mit gedrückter Option-Taste testen *(auch auf A1425 und A1502 bestätigt)*
- [x] Modell am Gerät prüfen (SMBIOS/CPUID/UEFI-Memory-Map)
- [x] Bonus: früher PCI/Intel-HDA-Startup-Chime (F#-Akkord) auf `8086:1E20` / CS4206 über Lautsprecher &
  Kopfhörer bestätigt; CS4208-GPIO0-Fixup für
  A1502 (`8086:9C20`/`8C20`/`9CA0`) eingebaut *(Hardware-Hörtest auf A1425/A1502 noch offen)*

**Milestone M1:** ✅ **Erreicht** – „Hello ϜerrumΩΣ!“ läuft in QEMU/OVMF sowie auf echter Hardware (**A1278**,
**A1425**, **A1502**).
**Risiko:** Apple-EFI bootet den Stick nicht. Gegenmaßnahme: Partitionierung (GPT) und Dateipfad prüfen.

## Sprint 2 – Framebuffer und prozeduraler GOP-Bootscreen (Woche 4–6, `v0.2` auf `dev`) ✅

**Ziel:** Grafikausgabe funktioniert, prozeduraler Bootscreen wird beim Start angezeigt.

- [x] GOP-Framebuffer holen (Auflösung, Pixelformat `RGBR`/`BGRR`/`Bitmask`, Stride)
- [x] Prozeduraler `#![no_std]`-Renderer (Radialverlauf, PCB-Leiterbahnen, animierte Energie-Swirls mit
  Funken, zweischichtiges rostiges Parallax-Logo
  Zahnrad + Krabbe, prozedurale Bézier-Spline-Font mit proportionalem Kerning, `ϜerrumΩΣ` mit dezenter
  synchroner Bold/Normal/Italic-Animation,
  Versionsnummer `v0.2.0`, Boot-Stages `1.`–`6.`)
- [x] Gestaffeltes Smooth-Fade-In, Zonen-Trennung, Zone-3-Caching, RAM-Zeilen-Bursts sowie
  Retina-2×2-Upscaling (`height >= 1200`)
- [x] AVX als Hardware-FP-Basis (`targets/x86_64-unknown-uefi-avx.json`, reiner Integer-Prolog `efi_start`) +
  `#[repr(C)]` Shared State
  (`BootAnimState`) & `RDTSC`-Zeitbasis
- [x] Dual-Boot-Modus: Default = grafischer Bootscreen ohne Pflicht-Tastendruck; `Esc` beim Start =
  Textkonsolen-Boot (`FerrumOS`)
- [x] Persistentes `<timestamp>-boot.log` auf dem Boot-Volume *(veraltete `TestString`/`HII`-Checks nach
  negativem Apple-EFI-Test entfernt)*
- [x] Persistente Bootdauer-Messung im UEFI-NVRAM (`ferrum_boot_duration`, Standard beim ersten Start:
  `10000 ms`)
- [x] Hintergrundaudio (`audio_dt.rs`, Intel-HDA 4×500-ms-Ring-DMA) auf A1278 und A1425 bestätigt *(A1502
  `CS4208` erkannt & DMA aktiv, aber noch ohne
  Ton; Lautstärke später dezenter)*
- [x] Speicherkarte (Memory Map) auslesen und ausgeben *(bereits aus M1 übernommen)*
- [x] In QEMU/OVMF-KVM sowie auf echter Hardware (**A1278**, **A1425**, **A1502**) verifiziert – Details siehe
  [`docs/report/milestone-2-abschlussbericht.md`](report/milestone-2-abschlussbericht.md)

**Milestone M2:** ✅ **Erreicht** – prozeduraler GOP-Bootscreen mit Parallax-Logo, AVX, Zone-3-Caching,
Retina-2×2-Upscaling, `Esc`-Konsolenboot,
NVRAM-Bootdauer und `<timestamp>-boot.log` auf A1278, A1425 und A1502 bestätigt (Abschlussbericht:
[`docs/report/milestone-2-abschlussbericht.md`](report/milestone-2-abschlussbericht.md)).
**Offene Follow-ups (nach M2):** Tonausgabe auf A1502 (`CS4208` Pin-/Vendor-Init), etwas dezentere
Audio-Lautstärke, Bereinigung der
`ferrum_boot_duration`-Messung bei Endlos-Splash, **akustisches Feedback bei erkanntem `Esc`-Tastendruck** (z.
B. ca. 1 s Sägezahn-Noise als sofortige
Bestätigung).

## Sprint 3 – Kernel-Grundlagen I (Woche 7–9, `v0.3` auf `dev`) ✅

**Ziel:** Kontrolle über die Maschine, Fehler sind sichtbar.

- [x] `ExitBootServices` aufrufen, Framebuffer und Memory Map übergeben *(inkl. modellspezifischer
  ELF64-Kernel `a1278`/`a1425`/`a1502`,
  Audio-/Grafik-Handoff & `COM1`-Sofort-Byte)*
- [x] Schrift-Rendering, Kernel-Logger und frühe Terminal-Konsole *(„Forge Glass“: `ferrum-hal-gpu`
  3-Plane-Modell, Rex-TTY-Backend, echte JetBrains
  Mono Regular & Bold im `RG8Unorm`-Acryl-Atlas, Live-Telemetrie-Footer mit CMOS-RTC-Wochentag,
  `COM1`-Diagnose-Shell)*
- [x] GDT, TSS (`IST1` 32 KiB) und IDT (`256` Einträge) einrichten
- [x] Exception-Handler (`0..=31` inkl. `#PF`/`CR2`, `#DF` auf `IST1`, `#GP`, `#BP`, `#UD`, …)
- [x] Panic-Handler mit Bildschirmausgabe *(2-Plane-Exception-Modus: `SPRCTL_A` aus, zentrierte
  `256×256`-Fehler-Krabbe in der `Cursor Plane`: blau =
  leicht, gelb = Warnung/`panic!`, lila = kritisch + großer Brand-Spline-Banner ab `y >= 67 %` + HDA-Stop)*

**Milestone M3:** ✅ **Erreicht** – In QEMU/OVMF-KVM sowie auf allen drei Zielgeräten (**A1278**, **A1425**,
**A1502**) verifiziert (Abschlussbericht:
[`docs/report/milestone-3-abschlussbericht.md`](report/milestone-3-abschlussbericht.md)).
**Risiko:** Triple Fault ohne Ausgabe. Gegenmaßnahme: in QEMU mit `-d int` debuggen.

## Sprint 4 – Speicherverwaltung (Woche 10–12, `v0.4` abgeschlossen auf `main`)

**Ziel:** Dynamischer Speicher steht zur Verfügung.

- [x] Physischen Frame-Allocator bauen (Linux-Zoned-Binary-Buddy: `ZoneDma32 < 4 GiB`, `ZoneNormal >= 4 GiB`,
  Orders `0..=10`, Schutz von
  `EfiBootServicesData`/A1502-VT-d-DMA)
- [x] Paging: eigene 4-Level-Seitentabellen (`2 MiB` + `4 KiB`, `MAXPHYADDR` 36/39 Bit), `W^X` (`CR0.WP` +
  `EFER.NXE`), Null-/Stack-Guard-Pages,
  `IA32_PAT` `WC` für GOP-Framebuffer, `UC` für MMIO
- [x] Heap-Allocator (Linux-SLUB: 11 Größenklassen `8..2048 B`, $O(1)$ headerfrei + Direct-Buddy für
  Großobjekte, ohne externe Crates)
- [x] `alloc`-Crate nutzbar machen (`Box`, `Vec`, `String` + Selbsttest & Live-KPIs in Split-Card,
  10-Hz-Footer und `mem`/`heap`/`heap --bench`-Shell)
- [x] Bootsteps in Echtzeit vorgezogen (`10,1-s`-Simulationszeit entfernt, Boot-Sound auf `5 %`
  Hintergrundpegel)
- [x] Bonus: LZ4-Kernel-Komprimierung (`FRLZ4K\0\x01`, `kernel.<modell>`), 5-Byte-NVRAM-Spec
  (`BootConfig`/`ChimeVolume`/`GeoPosition`) &
  DDSP-Stufe-A-Presets + Offline-Toolchain (`tools/audio-ddsp/`)
- [ ] Echter Hardware-Test auf A1278, A1425 und A1502 (inkl. `PAT-WC`-Durchsatz, `DMA32`/`NORM`-Split,
  VT-d-Handoff & LZ4-`kernel.<modell>`)
- [x] Follow-up (in M5 abgeschlossen): TTY-Scrollback/History (`VecDeque<String>`), `String`/`format!`,
  Heap-Glyphen-Atlas sowie
  `FOOTER_BAND_BUF`/`SPRITE_OVERLAY_BUF` in `ZoneNormal` (`MAX_ORDER = 12`, `.bss < 420 KiB`)
- [ ] **Backlog A1181 (`feature/a1181`, [`docs/backlog-plan.md`](backlog-plan.md)):**
  - Dual-EFI (`BOOTX64.EFI` SSE2+dyn. AVX + `BOOTIA32.EFI` 32→64-Bit-Trampolin) und `kernel.a1181` (Core 2
    Duo, Strategie `realtek`) implementiert
    *(echtes `MacBook5,2` bestätigt: GOP `1280×800`, NVRAM `BootConfig`, Sound über `realtek`/MCP79
    `10DE:0AC0` + `CORBRP_SELF_CLEAR`, `2,0 s`
    Bootzeit, `101 fps`; `OVMF32.fd`/`MacBook2,1`-Test noch offen)*
  - **32-Bit-EFI-NVRAM-Schreibpfad:** Mixed-Mode 64→32-Bit-Thunk (oder ESP-Fallback-Persistenz) für
    `SetVariable` auf 32-Bit-EFI-A1181 (`MacBook2,1`)
  - **A1181-Audio-HAL:** Eigene Strategie `realtek.rs` (`10DE:0AC0` + `ALC885`/`ALC889A` GPIO `0x03`, auf
    `MacBook5,2` bestätigt); ältere Intel
    ICH7-M/ICH8-M (`8086:27D8`/`284B` + SigmaTel `STAC9221`) weiter offen
  - **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`):** `.disk_label` /
    `.disk_label_2x` (auch mit `mattrib +h` und
    korrigierter Graustufen-CLUT ohne `0xD5`) werden auf removable FAT32-USB ignoriert → zeigt weiterhin
    `"EFI Boot"`. Gegentest mit
    macOS-`bless --label` bzw. HFS+-Volume offen.

**Milestone M4:** `Vec`, `String` und `Box` funktionieren im Kernel *(in QEMU/OVMF-KVM `-m 512M` & `-m 6144M`
inkl. `NULL-GUARD`-`#PF` verifiziert;
echte MacBook-Hardware noch offen – Abschlussbericht:
[`docs/report/milestone-4-abschlussbericht.md`](report/milestone-4-abschlussbericht.md))*.

## Sprint 5 – Interrupts, Timer, ACPI (Woche 13–15, `v0.5.0` abgeschlossen auf `main`) ✅

**Ziel:** Zeitgeber und Hardware-Beschreibung verfügbar.

- [x] Zero-copy `#![no_std]`-ACPI-Parser (RSDP v1/v2, RSDT/XSDT, MADT, FADT inkl. DSDT-`_S5_`, HPET, MCFG) +
  `EfiACPIReclaimMemory`-Reclaim
  (`mm::reclaim_acpi_memory`)
- [x] Legacy-8259A-PIC remappen (`0x20..=0x2F`) & vollständig maskieren; Local APIC (`xAPIC` `UC`-MMIO) &
  I/O-APIC initialisieren (`route_isa_irq`)
- [x] HPET-Initialisierung & dreistufige Kalibrierung des Local-APIC-Timers (`HPET` → `PM_TMR` → `RDTSC`) auf
  `1000 Hz` (Vektor `0x30`)
- [x] Zero-SIMD-Clobber `global_asm!`-IRQ-Fastpaths (`0x27`/`0x2F`, `0x30`, `0xFE`, `0xFF`), `sti` &
  Hybrid-Pacer (`hlt`/RDTSC)
- [x] System-Shell (`acpi`, `timer`/`irq`/`uptime`, `reboot`, `poweroff`/`shutdown`),
  `ACPI/IRQ`-Split-Card-Zeile & Live-Uptime im Footer
- [x] Optional: einfacher kooperativer Scheduler *(seit M7 als `CoopScheduler` in
  `crates/kernel/src/sched/mod.rs`, in M10 `[TD-04]` echt per `RDTSC` getaktet)*
- [ ] Echte MacBook-Hardware-Verifikation (`A1181`, `A1278`, `A1425`, `A1502`)

**Milestone M5:** ✅ **Erreicht** (`v0.5.0`) – Sichtbarer Sekundenzähler auf dem Bildschirm läuft über echten
`1000-Hz`-APIC-Timer-IRQ *(Abschlussbericht:
[`docs/report/milestone-5-abschlussbericht.md`](report/milestone-5-abschlussbericht.md); offene Restpunkte im
[`docs/backlog-plan.md`](backlog-plan.md#6-interrupts-timer--acpi-restpunkte-aus-m5))*.

## Sprint 6 – PCI und USB-Grundlagen (Woche 16–18, `v0.6.0` auf `dev`) ✅

**Ziel:** Geräte sind auffindbar, USB-Controller initialisiert.

- [x] Hybride PCI-/PCIe-Enumeration (`MCFG`-ECAM + `0xCF8`/`0xCFC`-Fallback, Bridge-Rekursion, Capabilities,
  nicht-destruktives Read-Only-BAR-Sizing für aktives GOP/HDA)
- [x] Geräteliste mit Vendor-/Device-ID auf dem Bildschirm (`PCIe / PCI FABRIC` | `USB CONTROLLERS & DEVICES`
  Cards im „Forge Glass“-Panel) sowie `lspci`/`lsusb`/`usb --ports`/`usb --rescan`-Shell
- [x] Zweistufiges Interrupt-Routing (MSI/MSI-X bevorzugt, Legacy `INTx` → I/O-APIC GSI mit
  Level-Trigger-Auto-Masking auf Zero-SIMD-IRQs `0x40..=0x4F`)
- [x] Neues zyklusfreies `ferrum-hal-usb` (`xHCI` + `EHCI` mit Companion-`PortOwner`-Handoff + `OHCI`,
  modellspezifisch ge-gatet für `A1181`..`A1502`)
- [x] Geräte am Root-Port enumeriert bis zur USB-Adresse (`QEMU USB Keyboard` & `QEMU USB Tablet` live in
  QEMU/OVMF bestätigt)
- [x] Backlog & Security-Hardening (`v0.6.x`): `16-KiB`-Kernel-Stack (`kernel.ld` +
  `scripts/check-stack-sizes.py` grün `<= 2.048 B`, `kernel_main = 312 B`), `EfiRuntimeServicesCode` strikt
  `R+X` (`RWX = 0`), `IOAPIC_LOCK` + Single-Vector `MSI-X` + aktiver `PCI_IRQ_PENDING`-Drain,
  `overflow-checks = true` im Release, SLUB-Freelist-XOR & 512-Bit-Double-Free-Bitmap +
  `heap-zero-on-free`-CI-Tests, Buddy-Release-Guards, Release-only Ed25519-Kernel-Signatur
  (`require-signed-kernel`, `FRLZ4K v1` Dev/CI vs. `v2` Release)
- [x] Echte MacBook-Hardware-Verifikation (`A1181` `MacBook5,2`, `A1278`, `A1425`, `A1502` — alle 4 Modelle
  mit `RWX = 0` / `EfiRuntimeServicesCode` = `R+X`, `MSI-X`/`IOAPIC_LOCK`, `16-KiB`-Stack-Budget und
  `FRLZ4K v1` erfolgreich gebootet)

**Milestone M6:** ✅ **Erreicht** (`v0.6.0`, QEMU/OVMF **und alle 4 echten MacBooks `A1181` / `A1278` / `A1425`
/ `A1502`** verifiziert) – PCI-Liste (`MCFG-ECAM`) und über `xHCI`/`EHCI`/`OHCI` enumerierte USB-Geräte werden
live auf dem Bildschirm angezeigt; alle Top-5-Tech-Debt-Punkte (`MSI-X`/`IOAPIC_LOCK`, Release-only Signing +
Dual-EFI `release.yml`, `16-KiB`-Stack-Budget grün, `RWX = 0`, Kernel-Modularisierung
`runtime.rs`/`hud_loop.rs`) abgeschlossen (Abschlussbericht:
[`docs/report/milestone-6-abschlussbericht.md`](report/milestone-6-abschlussbericht.md)).

## Sprint 7 – USB-Tastatur (Woche 19–21, `v0.7.0` auf `dev`) ✅

**Ziel:** Eingabe funktioniert.

- [x] USB-Hub-Unterstützung (interne Tastatur hängt intern an USB: iterative Multi-Tier-Hub-BFS `Class 0x09`
  bis Tiefe `4`, Composite-IF-Parser, `EHCI` 64-Bit-`AC64` & High-Speed-TT-Split-Transactions, `xHCI`
  `Route String` & Hub-Context)
- [x] HID-Boot-Protokoll für Tastaturen (nicht-blockierende `Interrupt-IN`-Pipes auf `xHCI`/`EHCI`/`OHCI`,
  `SET_PROTOCOL(0)`, `SET_IDLE(0)`, `SET_REPORT` LEDs, 8-/9-Byte-Report-Diff & `ErrorRollOver`-Schutz)
- [x] Keycode-Übersetzung, deutsches Layout, Shift/Alt, Key-Repeat (`DeIso`, `MacDeIso` für `05AC:*` inkl.
  `0x35`/`0x64`-Swap & `Option`-Layer, `UsAnsi`-Basis, Dead-Keys `^` ``
  ` `` `´`, `1000-Hz`-Software-Typematic `400 ms` / `30 Hz )
- [x] Event-Queue für Eingaben & Live-HUD-Konsole (`InputEventQueue<128>`, 106-Glyphen-`GlyphAtlas` inkl.
  `ä ö ü Ä Ö Ü ß € ° § µ`, UTF-8-`LineDiscipline` mit History, Dirty-Row-Konsole & kontrastinvertierender
  Ember-Cursor, `kbd`/`sched`-Shell)
- [x] Zum Testen zuerst externe USB-Tastatur, dann die interne *(in QEMU/OVMF inkl. EHCI-Hub-Split sowie auf
  `A1181`, `A1278`, `A1425` und `A1502` verifiziert)*
- [x] Bonus / Backlog (`v0.7.0`): Zweistufiges `EfiLoader*`/`EfiBootServices*`-Memory-Reclaim mit
  Post-Audio-VT-d-Schutz (`mm::reclaim`), kooperativer `1000-Hz`-Tick-Scheduler (`kernel::sched`), akustischer
  `Esc`-Boot-Chirp (`EscFeedbackSynth`) sowie Read-Only-Hardware-Inventar `<MODELL>-hardware.txt`
  (`hw_dump.rs`)

**Milestone M7:** ✅ **Erreicht** (`v0.7.0`, QEMU/OVMF **und echte MacBook-Hardware `A1181` / `A1278` / `A1425`
/ `A1502`** verifiziert) – Tippen auf externen und internen USB-Tastaturen lässt Zeichen (inkl. deutscher
Umlaute und mitwanderndem Kontrast-Ember-Cursor) live in der „Forge Glass“-Konsole erscheinen
(Abschlussbericht: [`docs/report/milestone-7-abschlussbericht.md`](report/milestone-7-abschlussbericht.md);
Folgepunkte zu
US-Toggle & NVRAM-Layout im [`docs/backlog-plan.md`](backlog-plan.md)).

## Sprint 8 – Massenspeicher (Woche 22–24, `v0.8.0` auf `dev`) ✅

**Ziel:** Sektoren lesen und schreiben.

- [x] AHCI-Controller (SATA) initialisieren *(feature-gegatet: in `a1181`/`a1278`/`a1425`, `0 B` in `a1502`)*
- [x] PCIe-NVMe-Controller initialisieren *(feature-gegatet: in `a1502` inkl. `MCFG`-ECAM Bus `04`, `0 B` in
  `a1181`–`a1425`; `512 B` & `4Kn` in QEMU)*
- [x] USB-Massenspeicher (`USB-BOT` / `SCSI` über `xHCI` & `EHCI`) anbinden
- [x] Sektoren lesen (DMA), danach schreiben *(mit `WPROT`-Schutz für `Apple-APFS`/`HFS+`)*
- [x] GPT-Partitionstabelle parsen, Partitionen auflisten
- [x] Block-Device-Schnittstelle (Trait) für das Dateisystem (`ferrum-hal-storage`)
- [x] In QEMU/OVMF-KVM/TCG sowie auf echter Hardware (**A1181**, **A1278**, **A1425**, **A1502**) verifiziert

**Milestone M8:** ✅ **Erreicht** (`v0.8.0`) – Partitionen der SSD/HDD/USB-Sticks werden erkannt und angezeigt
(Abschlussbericht: [`docs/report/milestone-8-abschlussbericht.md`](report/milestone-8-abschlussbericht.md);
Top-5-Tech-Debts
`[TD-06]`–`[TD-10]` im [`docs/backlog-plan.md`](backlog-plan.md)).
**Wichtig:** Zum Testen nur eine eigene Testpartition oder einen USB-Stick beschreiben, nie das produktive
macOS-Volume.

## Sprint 9 – FAT32 (Read-Only) & exFAT (Read/Write) Dateisystem (Woche 25–27, `v0.9.0` auf `dev`) ✅

**Ziel:** Boot-ESP (`FAT32`) automatisch Read-Only unter `/boot/efi` mounten, Dateien auf `exFAT`-Volumes
lesen & schreiben (`0 B` alter `8.3`-/LFN-Schreibcode) und per Shell navigieren.

- [x] **FAT32 Read-Only** anbinden (`#![no_std]`-Reader inkl. `VFAT LFN`/`NTRes` für `/boot/efi`, ohne
  `8.3`-/LFN-Schreibballast)
- [x] **exFAT Read/Write** als primäres Arbeits- & Austausch-Dateisystem anbinden (`#![no_std]`-Treiber:
  Bitmap, `NoFatChain` + FAT-Chain, natives UTF-16; per Default `rw` sofern durch `WriteProtectPolicy`
  erlaubt)
- [x] Nach dem Booten den USB-Stick mit der EFI-System-Partition (ESP) automatisch Read-Only unter `/boot/efi`
  mounten *(plus optionales `exFAT`-`/mnt/data` per Default `rw` auf demselben Stick)*
- [x] Verzeichnisse lesen, Dateien lesen (auf FAT32 & exFAT)
- [x] Dateien anlegen, schreiben, löschen, Verzeichnisse anlegen (auf exFAT-Test-/Datenpartitionen)
- [x] Pfad-Auflösung (absolut und relativ), aktuelles Arbeitsverzeichnis
- [x] Rudimentäre Shell-Befehle `cd`, `pwd`, `ls` und `cat` funktionsfähig machen *(plus `mount`, `umount`,
  `df`, `stat`, `mkdir`, `write`, `touch`, `rm`, `rmdir`, `reboot`, `Tab`-Completion & Scrollback)*
- [x] Zusätzlich integriert: reines ANSI-TTY, 8 Kompass-Sessions (`Cmd+E/S/D/X/W/R/Z/C`), nautische Windrose,
  Fullscreen ohne Rahmen mit Zero-Gap-Crossfade, gekoppelte Magnet-Transitions, Kupfer-Header & -Footer,
  `[TAG]`-Farbcodes (nur Nord-TTY) & Apple-`Fn+↑/↓`→`PgUp`/`PgDn`

**Milestone M9:** ✅ **Erreicht** (`v0.9.0`, in QEMU/OVMF verifiziert; abschließende Hardware-Prüfung auf
`A1181`–`A1502` offen) – FAT32 (Read-Only für `/boot/efi`) und exFAT (Read/Write, Default `rw`) werden
unterstützt; Abschlussbericht:
[`docs/report/milestone-9-abschlussbericht.md`](report/milestone-9-abschlussbericht.md),
Top-5-Tech-Debts `[TD-11]`–`[TD-15]` in [`docs/backlog-plan.md`](backlog-plan.md).

## Sprint 10 – Architektur-Härtung, Sub-2s-Boot (`AMP light`) & Nerd-TTY-Cockpit (Woche 28–30, `v0.10.0` auf `dev`) ✅

**Ziel:** Alle strukturellen TechDebts vor dem Ring-3-/Higher-Half-Umstieg abbauen, die Bootzeit durch
I/O-Deduplizierung, Single-Pass-Splash, überlappte USB-Inits und Auslagerung von Grafik/Audio auf CPU-Kern 1
wieder deutlich unter `2,0 s` drücken und die Kernel-TTY-Konsole um tiefgehende Nerd- &
Hardware-Introspektions-Features (inkl. offener Punkte aus [`backlog-plan.md`](backlog-plan.md) §14) erweitern
(Detailplan: [`docs/planning/M10.md`](planning/M10.md)).

*(Hinweis: Das frühere Ziel „Audio I: Intel HDA“ entfällt, da HDA-DMA & DDSP-Boot-Chime seit M1–M3 laufen; das
Prozess- & IPC-Modell wandert geschlossen in Sprint 11.)*

- [x] **M11-Architektur-Brücke (`[TD-16]`–`[TD-19]`):** Strikt getrennte `cpu_virt`-/`dma_phys`-Pfade in
  `HalPlatform` und allen USB-/Storage-/Audio-Treibern, `p_paddr`-Loader in `elf64.rs` &
  Dual-Half-Vorbereitung in `trampoline32.rs`, `KERNEL_EFI_PML4`-Guard für UEFI-NVRAM
  (`GetVariable`/`SetVariable`), Ring-3-fähige `SWAPGS`-/Exception-Return-Weichen, User-Page-Table-Teardown in
  `mm/paging.rs` & `ed25519::verify_strict_with`
- [x] **Kernel-Modularisierung, Scheduler & Stack-Disziplin (`[TD-03]`, `[TD-04]`, `[TD-05]`, `[TD-11]`):**
  Einheitlicher `lib.rs`/`main.rs`-Modulbaum, Aufteilung von `hud_loop.rs` (`3.592 LOC`) in
  `crates/kernel/src/hud/` mit `IrqSpinLock`-gekapselten Kernel-Services, echte `CoopScheduler`-Taktung,
  sofortiger Input-IRQ-Breakout in `pace_frame` (`< 1 ms`, `[PERF-04]`), Stack-Sentinel (`mem`) &
  Call-Chain-Stack-Gate
- [x] **Bootzeit-Offensive (`[PERF-01]`, `[PERF-02]`, `[PERF-05]`):** Wegfall der Doppel-Mounts in
  `automount.rs` + `exFAT`-Batch-Reads, bedarfsgesteuertes `<MODELL>-hardware.txt`, Single-Pass-RAM-Compose im
  UEFI-Splash (`3,0–3,9×` schneller auf `A1181`–`A1502`), überlapptes Splash-Fade-Out/Panel-Slide-In
  (`kernel_ready_ms` vs. `ui_settled_ms`) sowie parallele USB-Port-Resets mit Lazy-Strings
- [x] **Asymmetrischer Media-Core auf Kern 1 (`[PERF-03]`, Backlog §14):** `AP1`-Bring-up per `INIT-SIPI-SIPI`
  (`CR3 < 4 GiB` in `ZoneDma32`, eigener `16-KiB`-Stack + Guard + TSS + identisches `IA32_PAT`-WC &
  `SSE2`/`AVX`) für paralleles `GlyphAtlas`-Vorbacken mit `cli; hlt`-Idle nach Handover
- [x] **Nerd-TTY-Cockpit & Backlog-§14-Finish (`[UX-03]`–`[UX-08]`):** Echter Vim-Normal-Mode (`j`/`k`,
  `gg`/`G`, `/pattern`-Scrollback-Suche mit `n`/`N`, Cross-Session-Yank `yy`/`p`), rechtsbündiger `RPROMPT`
  (`RDTSC`-Zyklen & `µs`), `Ctrl+R` & Stream-Pipes (`| grep`, `| head`, `| wc`, `| xxd`, `> file`),
  `watch <ms> <cmd>` & Fullscreen-`:vsplit`, Bare-Metal-Inspektor (`ptwalk`, `cpuid`, `msr`, `pci --dump`,
  `xxd`, `elfinfo`, `bootchart`) sowie Non-Retina-Fullscreen-Font, Batterie-Footer + `battery`/`smc`,
  `version`, Streichung von `/exit` & `9/9`-QEMU-Smoke-Matrix (`scripts/smoke-test-qemu.py`)
- [ ] **Abschließende Hardware-Regression auf `A1278`/`A1425`/`A1502` (`[TD-24]`/`[TD-29]`):** `A1181` ist mit
  `v0.11.147+d05ae34` bereits verifiziert (Bootzeit, NVRAM, Renesas-SMC `battery`/`smc`, `Alt`-Boot); offen
  bleibt der Gegentest auf `A1278`, `A1425` und `A1502` (insb. `A1502` Audio-Handoff/Footer/`hlt`-Wächter/SMC
  sowie `bootchart`, `ptwalk`, `Fn+↑/↓`).

**Milestone M10:** ✅ **Erreicht** (`v0.10.0`, vollständig in QEMU/OVMF `9/9` inkl. `5G`-High-RAM-SMP
verifiziert; `A1181` inzwischen auf `v0.11.147+` bestätigt, abschließender Hardware-Gegentest auf
`A1278`/`A1425`/`A1502` offen) – Abschlussbericht:
[`docs/report/milestone-10-abschlussbericht.md`](report/milestone-10-abschlussbericht.md), Buchthemen:
[`docs/topics/v0.10.0.md`](topics/v0.10.0.md), Top-5-Tech-Debts `[TD-20]`–`[TD-24]` in
[`docs/backlog-plan.md`](backlog-plan.md).

## Sprint 11 – Prozessmodell, ELF64 & Capability-IPC (RFC-001 v2.0, Woche 31–33, `v0.11.0` auf `dev`) ✅

**Ziel:** Isolierte Ring-3-Prozesse aus Ed25519-signierten `ELF64`-Images mit Higher-Half-Kernel,
`SYSCALL`/`SYSRET`, Capability-IPC und Zero-Syscall-`ClockPage` gemäß
[`docs/spec/PROCESS_IPC_SPEC.md`](spec/PROCESS_IPC_SPEC.md).

*(Hinweis: Ersetzt den ursprünglich geplanten Sprint „Audio II: WAV-Boot-Sound“, da der mehrstimmige
DDSP-HDA-Boot-Chime bereits seit M1–M3 auf echter Hardware läuft; optionales WAV-Abspielen kann später als
reguläres Userspace-/Shell-Werkzeug ergänzt werden.)*

- [x] Higher-Half-Aktivierung (`0xFFFF_FFFF_8000_0000` + Direct Physical Map `0xFFFF_8000_0000_0000` auf Basis
  der M10-DMA-Brücke, `PTE_USER`, `rwx_pages == 0`, `KERNEL_EFI_PML4`-2-Pass-1:1-Mapping inkl.
  `EfiBootServicesCode` `R+X`)
- [x] GDT-Umbau (`User-Data 0x18`, `User-Code 0x20`, `TSS 0x28`), `SYSCALL`/`SYSRET` (`SWAPGS`, kanonischer
  `RCX`/`RSP`-Check gegen `CVE-2012-0217`), CPUID-geprüftes `PCID`/`INVPCID`/`SMEP`/`SMAP`
- [x] `#![forbid(unsafe_code)]`-`ELF64`-Verifier (`W^X`, `PT_NOTE` `SIG1`/`APP1` mit `ferrum_common::ed25519`,
  `32-B`-`AppletEntry`), `VerifiedElf`-Cache & RO-Code-Sharing
- [x] `Process` (Slab/Buddy + `alloc_zeroed`-Init), `HandleTable`, `Parked`-Warm-Pool, `sys_spawn`/`sys_exit`,
  `FXSAVE`/`XSAVE`-Sicherung & Priority Inheritance
- [x] 3-stufiges IPC (`CALL`/`RECV`/`REPLY` 40 B, `LeaseDesc` über Direct Physical Map, 64-Bit-Pulses,
  `SharedMem`), Pseudo-Inboxes (`SYS`/`VFS`/`HW`/`CPU`/`KBD`/`HUD`) & Zero-Syscall-`ClockPage`
  (`lfence; rdtsc`)
- [x] `ferrum-user-rt`-SDK, **8 Ed25519-signierte Ring-3-Utilities (`65` Applets)** mit dynamischem
  `__discover` & Capability-Firewall (`coreutils`, `shellutils`, `procutils`, `fsutils`, `hwutils`,
  `cpuutils`, `kbdutils`, `hudutils`), Smooth-Scrolling (`Shift+↑/↓` Hold-Rampe + Trägheit) &
  `9/9`-QEMU-Matrix inkl. `36` interaktiver Ring-3-Befehle
- [x] Hardware-Stabilisierung `A1181` (`MacBook5,2`): `64-KiB`-FAT32-Extent-Burst-Reads & EHCI-Fast-Poll gegen
  `13,4 s` Boot-Regression, Renesas-`H8S/2117`-SMC (`battery`/`smc` live bestätigt), `Alt`-Startup-Manager
  `#PF 0xBD575A3A`-Fix bestätigt
- [x] **Abschließende M11-Hardware-Verifikation auf `A1278`, `A1425` und `A1502` (`[TD-29]`,
  [#52](https://github.com/stefc/ferrum/issues/52)):** End-to-End-Gegentest mit `v0.11.1` (`0.11.155+b0f1689`)
  auf allen 4 Ziel-MacBooks erfolgreich inkl. `ipcbench` (`Boot`: `A1278` `3,2 s`, `A1181` `3,9 s`, `A1502`
  `4,4 s`, `A1425` `5,4 s`; `ipcbench` `ClockPage`/`Cold`/`Warm`/`mem`: `A1502` `9 ns`/`26 µs`/`8 µs`/`29 µs`,
  `A1278` `10 ns`/`31 µs`/`10 µs`/`35 µs`, `A1181` `29 ns`/`45 µs`/`15 µs`/`61 µs` — siehe
  [`docs/audio-benchmarks.md` §6](audio-benchmarks.md))

**Milestone M11:** ✅ **Erreicht** (`v0.11.0` / `v0.11.1`, vollständig in QEMU/OVMF `9/9` inkl.
`5G`-High-RAM-SMP & `36` interaktiver Ring-3-Shell-Befehle **sowie auf allen 4 echten MacBooks `A1181`,
`A1278`, `A1425` und `A1502`** inkl. `ipcbench` verifiziert) – Abschlussbericht:
[`docs/report/milestone-11-abschlussbericht.md`](report/milestone-11-abschlussbericht.md), Buchthemen:
[`docs/topics/v0.11.0.md`](topics/v0.11.0.md), Top-5-Tech-Debts `[TD-25]`–`[TD-29]` in
[`docs/backlog-plan.md`](backlog-plan.md).

## Sprint 12 – Microkernel `Phase B`: Hardware-, Bus- & DMA-Treiber in Ring 3 (Woche 34–36, `v0.12.0` auf `dev`) ✅

**Ziel:** Hardwarenahe Bus-, Storage-, Dateisystem- und USB-Treiber aus Ring 0 in isolierte, präemptiv
geschedulte und per Supervisor neustartbare Ring-3-Prozesse überführen
([`docs/spec/PROCESS_IPC_SPEC.md`](spec/PROCESS_IPC_SPEC.md) §10.2).

- [x] Präemptiver Pro-Kern-$O(1)$-Bitmap-Scheduler (`[PERF-06]`, `#16`), `proc/table.rs`-Split (`[TD-25]`:
  `table.rs`/`spawn.rs`/`reap.rs`), `CPUID.0BH`-Hyper-Threading (`2C/2T`..`2C/4T`), `ApicOps`
  (`xAPIC`/`x2APIC`), Lazy-`CR3`/FPU, `ARAT`-Idle & `FXSAVE64`/`XSAVEOPT64` *(QEMU `10/10` inkl.
  `-smp 4,cores=2,threads=2` & `run schedtest` auf `a1181`/`a1278`/`a1502`; echte Hardware offen)*
- [x] Per-CPU-Ring-3-Entkopplung (`[TD-30]` [#53](https://github.com/stefc/ferrum/issues/53)),
  Stack-/SMP-Härtung (`[TD-33]` [#56](https://github.com/stefc/ferrum/issues/56):
  `init_acpi_and_runtime <= 1.400 B`, AP-`IST1`-Guards + Rollback + paralleles All-AP-`INIT`) &
  `BootInfo`-v8-Treiber-Preload (`400 B`) *(QEMU `10/10` inkl. `-smp 4,cores=2,threads=2` verifiziert; echte
  MacBook-Hardware offen)*
- [x] Dauerhafte präemptive Mehrprozess-Treiber-Ausführung & Supervisor-Recovery (`Faulted` → `PeerDead` →
  Treiber-Neustart ohne System-Reboot) *(QEMU `11/11` inkl. `UserHalPlatform`, Ring-0-Supervisor &
  `usb-drv.elf` verifiziert; echte MacBook-Hardware offen)*
- [x] Device-MMIO-Capabilities (`UC`/`WC`): gerätegebundene PCI-BAR-Seiten (`PTE_PCD`) sicher über
  `sys_mem_map` in Ring-3-Treiber mappen (**`[TD-31]`** [#54](https://github.com/stefc/ferrum/issues/54))
  *(QEMU `10/10` verifiziert; echte MacBook-Hardware offen)*
- [x] IRQ-zu-Pulse-Forwarding (`KernelService::IrqControl`): Zero-SIMD-ISR-Stubs (`0x40..=0x4F`) maskieren
  Level-`INTx` vor `LAPIC EOI`, senden `O(1)`-Pulses an den Treiber-Prozess und demaskieren nach Quittierung
  (**`[TD-31]`** [#54](https://github.com/stefc/ferrum/issues/54)) *(QEMU `10/10` verifiziert; echte
  MacBook-Hardware offen)*
- [x] DMA-Capabilities (`DmaMem` in `ZoneDma32` inkl. `dma_phys`) & eigene Ring-0-Intel-`VT-d`-Domänen
  (`DMAR`) zur Hardware-DMA-Isolation auf `A1278`–`A1502` (Direkt-DMA-Fallback auf `A1181` ohne IOMMU;
  **`[TD-31]`** [#54](https://github.com/stefc/ferrum/issues/54), vgl. **`[TD-07]`**
  [#35](https://github.com/stefc/ferrum/issues/35)) *(QEMU `11/11` inkl. `a1502_vtd` `intel-iommu`
  verifiziert; echte MacBook-Hardware offen)*
- [x] Auslagerung von USB (`usb-drv.elf`: `xHCI`/`EHCI`/`OHCI` + HID + USB-BOT), Massenspeicher
  (`storage-drv.elf`: `AHCI`/`NVMe`/`USB-BOT` + GPT + doppelte `WPROT`), VFS/Dateisystemen (`vfs-server.elf`:
  `FAT32 RO`/`exFAT RW`, `0` Hardware-Capabilities) und Laufzeit-Audio (`audio-drv.elf`) in Ed25519-signierte
  Ring-3-Server inkl. vollständigem **`0`-Symbol-Ring-0-HAL-Rückbau**
  (`scripts/check-driver-isolation.py --strict`: `total_ring0_hal_symbols=0` auf `a1181`–`a1502`,
  Kernel-Größen `830→664 KiB` / `857→683 KiB` / `858→684 KiB` / `854→693 KiB`) +
  `drvkill`-Live-Supervisor-Recovery *(QEMU `12/12` inkl. `verify-ferrum.py`, `40` interaktiver Ring-3-Befehle
  & `drvkill`-Recovery für alle 4 Server verifiziert; echte MacBook-Hardware `A1181`–`A1502` noch offen)*

**Milestone M12:** ✅ **Erreicht (`v0.12.0`)** – Alle vier Hardware-/FS-Treiber (`audio-drv`, `usb-drv`,
`storage-drv`, `vfs-server`) laufen mit `0` Ring-0-HAL-Symbolen (`-161..174 KiB` Kernel-Größe) vollständig
isoliert in Ring 3 und überleben gezielte Prozess-Faults (`drvkill`) durch Supervisor-Neustart *(in QEMU
`12/12` verifiziert; Vorabstand `v0.12.175+5deda6d` am 29.12.2026 auf allen 4 echten MacBooks `A1181`–`A1502`
inkl. `bootchart`/`ipcbench`/exFAT-Write bestätigt, Nachtest des finalen `0`-Symbol-Stands als `[TD-36]`
offen)* – Abschlussbericht:
[`docs/report/milestone-12-abschlussbericht.md`](report/milestone-12-abschlussbericht.md),
Buchthemen: [`docs/topics/v0.12.0.md`](topics/v0.12.0.md), Top-5-Tech-Debts `[TD-35]`–`[TD-39]` + `[PERF-08]`
([#60](https://github.com/stefc/ferrum/issues/60)) in [`docs/backlog-plan.md`](backlog-plan.md).

## Sprint 13 – Font-Rendering, Nerd-Font-Terminal & Shell-Gerüst (Woche 37–39, `v0.13.0` auf `dev`) ✅

**Ziel:** Vollwertiger Nerd-Font-Terminalemulator (`FeTerm`) im Zellraster mit zweistufiger
`FGF`-Font-Pipeline, ANSI-/Escape-Sequenzen, Farben, Streaming-Pipes und farbigem Shell-Prompt (Detailplan:
[`docs/planning/M13.md`](planning/M13.md)).

- [x] Build- & CI-Fundament für M13: `make image-release` beschleunigt (**`[PERF-07]`**
  [#19](https://github.com/stefc/ferrum/issues/19)), Worktree-sichere Git-Rerun-Trigger in
  `crates/common/build.rs` & automatisiertes Core-2-Duo-/Ivy-Bridge-ISA-Gate (`18` Binaries) in
  `ci.yml`/`release.yml` (**`[TD-32]`** [#55](https://github.com/stefc/ferrum/issues/55))
- [x] Font-Rendering & `FGF`-Nerd-Font laden ([`docs/spec/FGF_SPEC.md`](spec/FGF_SPEC.md)): eigenständiges
  `ferrum-font`-Crate (`tier0..tier3`), Glyphen inkl. Private-Use-Icons rastern und per LRU cachen, doppelt
  breite Zeichen, Font-Fallback; zweistufige `FGF v1.0`-Dateien **`boot.fgf`** (`2.507 B`, `Tier 1`, `0 B`
  Heap + $O(1)$-Tier-Skip im Bootloader) und **`jetbrains-mono.fgf`** (`20.576 B`, `Tier 2/3`) unter
  `\EFI\FERRUM\FONTS\` per `BootModuleTable` vorgeladen
- [x] Zellraster (`FeTerm`), Cursor, Scrolling & Dirty-Cell-Rendering
  ([`docs/spec/FeTerm_SPEC.md`](spec/FeTerm_SPEC.md), [#26](https://github.com/stefc/ferrum/issues/26)):
  `32-B`-`FeTermStyle` (`alloc_zeroed`-sicher), `[u64; 4]`-Dirty-Cell-Bitsets, Rechteck-Default +
  `:hex`-Honeycomb; Rückbau verwaister M3-`terminal/`-/`audio/`-Stubs & `--lib`-Host-Testbarkeit
  (**`[TD-34]`** [#57](https://github.com/stefc/ferrum/issues/57)), prozedurale `0-B`-Block-Glyphen
  `U+2580..=U+259F` & `14`-Phasen-`bootchart` mit rundem Kupfer-Rahmen, Gradienten & JSON/YAML-Export
  (**`[UX-13]`** [#59](https://github.com/stefc/ferrum/issues/59), Bugfix `#73`)
- [x] Escape-Sequenzen (7-Bit-`ECMA-48`: Cursor-Bewegung, Löschen, `DECSTBM`, `?1049h` Alt-Screen, `?2026h`
  Sync-Output), `16`/`256`-Farben, Truecolor, OKLab-Zellgradienten und Textattribute (`Bold`, `Italic`,
  Curly-`Underline`, `Inverse`)
- [x] Scrollback-Puffer, Tastatureingabe ins Terminal (`DECCKM`, `?2004h`, `CSI-u`), vollständiger
  US-Tastatur-Support (`MacUsAnsi`/`AutoUs`) mit `Cmd + Space`-Live-Toggle `DE <-> US`
  ([#29](https://github.com/stefc/ferrum/issues/29)) sowie `pipe_stream`-Grundlage
  (`crates/kernel/src/ipc/pipe_stream.rs`, Rest-Verdrahtung in **`[TD-28]`**
  [#51](https://github.com/stefc/ferrum/issues/51))
- [x] Shell-Schleife & Modularisierung: farbiger Nerd-Font-Prompt mit Icons, Zeileneingabe, Historie,
  Quoting-/Variablen-Befehlsparser, Cleanroom-`uname` mit `ϜerrumΩΣ`-Ausgabe (**`[UX-09]`**
  [#11](https://github.com/stefc/ferrum/issues/11)), `fonts`-Diagnose-Applet, Auslagerung von
  `ferrum-uabi`, Ring-3-Applet-Separierung (**`[TD-40]`** [#66](https://github.com/stefc/ferrum/issues/66))
  sowie Ed25519-Tamper-Negativtest (**`[TD-27]`** [#50](https://github.com/stefc/ferrum/issues/50))
- [ ] **Echter MacBook-Hardware-Gegentest (`A1181`–`A1502`, `[TD-43]`):**
  `boot.fgf`-/Retina-`4×4`-SSAA-Timing,
  `FeTerm`-`120-Hz`-Rendering, `bootchart`-Farbdarstellung und `Cmd+Space` auf echter Hardware prüfen

**Milestone M13:** ✅ **Erreicht (`v0.13.0`)** – Nerd-Font-Terminal (`FeTerm`) mit `boot.fgf` +
`jetbrains-mono.fgf`, Fließtext, Cursor, Farben, Icons, `14`-Phasen-`bootchart`, `uname` und Shell-Prompt
läuft flüssig *(in QEMU/OVMF verifiziert; echte MacBook-Hardware `A1181`–`A1502` als `[TD-43]` offen)* –
Abschlussbericht: [`docs/report/milestone-13-abschlussbericht.md`](report/milestone-13-abschlussbericht.md),
Buchthemen: [`docs/topics/v0.13.0.md`](topics/v0.13.0.md), Top-5-Tech-Debts als GitHub-Issues
(`Technical Debt`):
`[TD-42]` ([#79](https://github.com/stefc/ferrum/issues/79)),
`[TD-43]` ([#81](https://github.com/stefc/ferrum/issues/81)),
`[TD-44]` ([#78](https://github.com/stefc/ferrum/issues/78)),
`[TD-45]` ([#80](https://github.com/stefc/ferrum/issues/80)),
`[TD-46]` ([#77](https://github.com/stefc/ferrum/issues/77)).

## Sprint 14 – Basis-Befehle und Release v1.0 (Woche 40–42)

**Ziel:** Nutzbare Shell, SSD-Installer, Dokumentation und stabile Version **v1.0**.

- [ ] Eingebaute Befehle nach `uutils`-Vorbild (Optionen und Ausgabeformat): `ls`, `cat`, `cd`, `pwd`, `echo`,
  `cp`, `mv`, `rm`, `mkdir`, `touch`, `clear`
- [ ] Zusatz: `help`, `reboot`, `poweroff` (über ACPI)
- [ ] SSD-Installationsvorbereitung via `gpt`-Tool (`-p`/`-v`/`-n`/`-d`/`-c`/`-t`, `sgdisk`-analog,
  `WPROT`-geschützt; **`[UX-16]`** [#65](https://github.com/stefc/ferrum/issues/65)) & `mkfs.exfat`-Applet
  (`mkfs.exfat -L <label> <partition>` samt minimaler POSIX-Ordnerstruktur &
  `docs/arch/filesystem-hierarchy.md`;
  **`[UX-15]`** [#64](https://github.com/stefc/ferrum/issues/64))
- [ ] USB-exklusives `install`-Applet (`install <blockdev>`): Installation auf ein anderes Ziellaufwerk mit
  ESP-Backup + `/EFI/FerrumOS/` (Bootloader, Kernel, `boot.fgf` & `jetbrains-mono.fgf`, Utilities & Treiber
  ohne `install.elf`), `1-GiB`-`exFAT`-Root-Mount `/` (`FerrumOS`) und Setzen der Apple-EFI-NVRAM-Boot-GUID
  (**`[UX-14]`** [#62](https://github.com/stefc/ferrum/issues/62))
- [ ] Performance-Optimierung `A1502` `Block-Storage`-Init (`+1.097 ms` → `< 200 ms`): Sub-Phasen-Profiling
  und Beschleunigung von Apple-NVMe-`CSTS.RDY`/Admin-Identify & `USB-BOT`-Handshake (**`[PERF-08]`**
  [#60](https://github.com/stefc/ferrum/issues/60))
- [ ] Fehlerbehandlung, Security-Negativtests (`[TD-27]` [#50](https://github.com/stefc/ferrum/issues/50)) und
  Stresstests (viele Dateien, lange Ausgaben)
- [ ] Dokumentation: Bauen, Booten, Hardware-Hinweise sowie vollständiges deutsches Benutzerhandbuch unter
  `docs/manual/` mit gruppierten Shell-Befehlen, Keyboard-Shortcuts und `:vim`-Befehlsreferenz (**`[UX-11]`**
  [#17](https://github.com/stefc/ferrum/issues/17))
- [ ] Pufferzeit für liegen gebliebene Aufgaben & Hardware-Endabnahme (`A1181`–`A1502`)

**Milestone M14:** Release **v1.0** – Boot mit Bild und Sound, Ring-3-Treiber-Microkernel, Nerd-Font-Terminal,
Shell, SSD-Installer, Handbuch, FAT32/exFAT.

---

## Ausblick nach v1.0

1. **Universeller `< 100-KiB`-Ring-0-Microkernel ([`PROCESS_IPC_SPEC.md`](spec/PROCESS_IPC_SPEC.md) §10.3):**
   Zusammenführung der 4 modellspezifischen Kernel (`kernel.a1181`..`kernel.a1502`) nach Abschluss der
   M12-Treiber-Auslagerung (`Phase B`) zu einem einzigen universellen Ring-0-Microkernel mit dynamischer
   Modell-Treiberladung im Userspace.
2. **Laptop-Power-, Thermal- & Standby-Management (Akkulaufzeit & Alltagstauglichkeit):** Tiefe
   CPU-Idle-States (`C-States` / `MWAIT`), dynamische Takt- und Spannungsskalierung (`Intel SpeedStep` /
   `P-States` / `HWP`), aktive SMC-Lüfter-/Thermal-Regelung, Display-Backlight-Steuerung sowie Deckel-Standby
   (`ACPI S3` Suspend-to-RAM / Wakeup).
3. **IPv6-Only Lokale MacBook-Vernetzung ([`NETWORK_SPEC.md`](spec/NETWORK_SPEC.md)):** Stufenweiser Bring-up
   über
   `virtio-net` und Gigabit-/USB-Ethernet (`BCM57765`/USB-LAN), danach Bluetooth/BLE-Discovery (`6LoWPAN`) und
   interner WLAN-Chip (`2,4/5 GHz`) mit Zero-Copy-`PacketLease`-Ringen.
4. **Intel-HD-Grafik, Hardware-Display-Planes & Target `A1708`
   ([`hardware-targets.md`](arch/hardware-targets.md)):** Natives Mode-Setting, Hardware-Sprite-/Cursor-Planes
   (inkl. `ARGB8888` Universal Planes auf Skylake/Kaby Lake), Ausdehnung auf das **MacBook Pro `A1708`**
   (USB-C, NVMe) und später optionale GPU-Beschleunigung.
5. **Eigener Tiling-Window-Manager** mit mehreren Terminal- und App-Fenstern auf Basis des Ring-3-Compositors
   (Sway-Gefühl).
6. **Erweiterte Speicher- & Laufzeit-Umgebung (`std` / `mmap`):** Optionales Read-Only-File-`mmap` /
   On-Demand-Paging für große Assets sowie eigene Rust-`std`-Portierung (bzw. optionale
   Linux-Syscall-Kompatibilitätsschicht), damit echte `uutils` und Werkzeuge wie `Yazi` nativ laufen.

## Arbeitsregeln

- Immer erst in QEMU entwickeln, dann auf der echten Hardware testen.
- Früh Logging einbauen, auf echter Hardware sieht man sonst bei Abstürzen nichts.
- Jeder Sprint endet mit einem lauffähigen Stand, der in Git getaggt wird.
- Nur auf Test-Medien schreiben, das Haupt-System des Macs bleibt unangetastet (Backup vorher).
