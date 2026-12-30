# ϜerrumΩΣ – Abschlussbericht Milestone 7 (`v0.7.0`)

**Datum:** 26. Dezember 2026
**Build-Ziele:** Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) + 4× LZ4-gepackte ELF64-Kernel `kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` (`--release`; Dev/CI `FRLZ4K v1` unsigniert, Release `FRLZ4K v2` mit Ed25519-Signatur)
**ABI-Basis:** `BootInfo` ABI v7 (`400 Bytes`, `#[repr(C)]`, unverändert ohne ABI-Bruch; `0 Bytes` USB-Code im Bootloader)
**Status Milestone M7:** **Erreicht (`v0.7.0`, in QEMU/OVMF sowie auf echter MacBook-Hardware `A1181`, `A1278`, `A1425` und `A1502` verifiziert)** (iterative Multi-Tier-USB-Hub-Enumeration `Class 0x09`, `EHCI` 64-Bit-`AC64` & High-Speed-TT-Split-Transactions, `xHCI` `Route String` & `PORTSC_PED`-RW1CS-Schutz, nicht-blockierende `Interrupt-IN`-Pipes & USB-HID-Boot-Keyboard-Treiber auf `xHCI`/`EHCI`/`OHCI`, `InputEventQueue<128>`, `DeIso`/`MacDeIso`/`UsAnsi` mit Dead-Keys & `1000-Hz`-Typematic, 106-Glyphen-`GlyphAtlas` inkl. deutscher Umlaute, UTF-8-`LineDiscipline`, Live-„Forge Glass“-Konsole mit kontrastinvertierendem Ember-Cursor, zweistufiges UEFI-Memory-Reclaim mit `A1502`-VT-d-Schutz, kooperativer `1000-Hz`-Scheduler, akustischer `Esc`-Boot-Chirp sowie Read-Only-Hardware-Inventar `<MODELL>-hardware.txt`)

---

## 1. Testzusammenfassung (QEMU/OVMF & echte MacBook-Hardware)

Milestone 7 wurde entlang des Sechs-Phasen-Plans (vgl. [`docs/planning/M7.md`](../planning/M7.md)) inklusive drei integrierter Backlog-Pakete umgesetzt und sowohl in QEMU/OVMF (xHCI-Direkt- sowie EHCI-Hub-Split-Topologie) als auch auf den vier unterstützten MacBook-Generationen verifiziert:

| Testprofil / Gerät | USB- & Tastatur-Topologie | Geprüfte Schwerpunkte | Ergebnis |
| --- | --- | --- | --- |
| **QEMU / OVMF-KVM (Dual-USB & EHCI-Hub)** | `q35`, `qemu-xhci` (`usb-kbd` + `usb-tablet`) & `ich9-usb-ehci1` (`usb-hub` → `usb-kbd`) | Multi-Tier-Hub-Enumeration, `EHCI` Split-Control & Split-Interrupt (`S/C-mask`), `xHCI` `MSIX 0x40` `Interrupt-IN`, `DeIso`-Umlaute/Dead-Keys, UTF-8-`LineDiscipline`, `kbd`/`sched`/`mem`, `16-KiB`-Stack-Gate & `RWX = 0` | **OK** – Live-Eingabe, Umlaute, History & Kontrast-Ember-Cursor flüssig bei `120 Hz` |
| **MacBook `A1181`** (`MacBook5,2`) | Nvidia `MCP79` `EHCI` (`PortOwner = 1`) → `OHCI` (`10DE:0AA5`/`0AA7`), extern & internes Apple-ISO-Topcase | SSE2-only (`kernel.a1181`, `0` AVX/SSE4.1-Instruktionen), `EHCI`→`OHCI`-Companion-Handoff, `OHCI`-HCCA-`Interrupt-IN`, `MacDeIso` (`05AC:*`), zweistufiges Memory-Reclaim, `<MODELL>-hardware.txt` | **OK** – externe & interne Tastatur funktionieren im Live-HUD |
| **MacBook Pro `A1278`** (`MacBookPro9,2`) | Extern: Panther-Point-`xHCI` (`8086:1E31`); Intern: `EHCI` (`8086:1E26`/`1E2D`, `AC64 = 1`) → `8087:0024` (RMH) → `0424:2513` (SMSC) → `05AC:*` (FS) | Intel-7-Series-`EHCI` 64-Bit-Appendix-B-Deskriptoren (`buffer_hi[5]`), `OS_OWNED`-BIOS-Handoff, 2-stufige High-Speed-Hub-Kaskade mit TT-Split-Control (`RL = 0`) & Split-Interrupt, `xHCI` `PORTSC_PED`-RW1CS-Maskierung, `MacDeIso` | **OK** – externe (`xHCI`) & interne (`EHCI`-Split-TT) Tastatur aktiv |
| **MacBook Pro `A1425`** (`MacBookPro10,2`) | Extern: Panther-Point-`xHCI` (`8086:1E31`); Intern: `EHCI` (`AC64 = 1`) → Rate-Matching-Hub → SMSC-Hub → Apple-Topcase (`2560×1600` Retina) | Wie `A1278` plus Retina-`1024×1024`-`GlyphAtlas` (`24×52 px` Zellen), 106 gebackene Spline-Glyphen inkl. `ä ö ü Ä Ö Ü ß €`, Dirty-Row-Restauration ohne Framezeit-Einbruch | **OK** – Retina-Konsole, Umlaute & beide USB-Pfade stabil |
| **MacBook Pro `A1502`** (`MacBookPro12,1`) | Wildcat-Point-`xHCI` (`8086:9CB1`), externe USB-Tastatur & internes Apple-HID-Topcase (`05AC:0273`, `2560×1600` Retina, aktives VT-d) | `xHCI` `Max ESIT Payload Lo = max_pkt`, Hub-`Slot Context`-Erhalt (`Route String`/`Speed`/`Root Port`/`TT`), Stufe-B-Reclaim von `EfiBootServicesData` erst nach HDA-One-Shot-Stopp (kein VT-d-DMA-Fault) | **OK** – Tastatureingabe & Post-Audio-Reclaim ohne VT-d-Fault |

---

## 2. Erreichte Ergebnisse in Milestone 7 (`v0.7.0`)

### 2.1 Phase 1 (Backlog §4.1) – Zweistufiges UEFI-Memory-Reclaim mit VT-d-DMA-Schutz
- **Sichere Rückführung von `EfiLoader*` und `EfiBootServices*` (`crates/kernel/src/mm/reclaim.rs`):**
  - **Stufe A (`reclaim_boot_code_memory`):** Gibt `EfiLoaderCode` (Typ `1`) und `EfiBootServicesCode` (Typ `3`) unmittelbar nach `reclaim_acpi_memory()` in den `BuddyAllocator` (`ZoneDma32` / `ZoneNormal`) frei.
  - **Stufe B (`reclaim_boot_data_memory`):** Hält `EfiLoaderData` (Typ `2`) und `EfiBootServicesData` (Typ `4`) gezielt zurück, bis der HDA-One-Shot-Boot-Sound im Kernel regulär beendet ist (`SD_CTL.RUN == 0`), damit aktive `EFI_PCI_IO_PROTOCOL`-VT-d-Puffer auf `A1502` niemals während laufendem Audio-DMA überschrieben werden.
  - **Permanente Handoff-Exclusions (`collect_exclusions`):** Schützt bis zu `24` page-aufgerundete Regionen (`< 1 MiB`, `KernelLayout`, `BootInfo`, UEFI-Memory-Map, `backbuffer`, `logo_gear`, `logo_crab`, `smbios`, `framebuffer`); `ReclaimStats` werden lock-frei in `mem` ausgewiesen.

### 2.2 Phase 2 (Backlog §6.2 & M2 Follow-up) – Kooperativer `1000-Hz`-Scheduler & `Esc`-Boot-Chirp
- **Allokations- und `unsafe`-freier `CoopScheduler` (`crates/kernel/src/sched/mod.rs`):**
  - Verwaltet bis zu `16` Task-Slots über vier Prioritätsklassen (`CriticalInput`, `DriverPoll`, `UiTelemetry`, `Background`) auf Basis des `1000-Hz`-APIC-Timers im regulären Ring-0-Kontext (`0` Zusatzarbeit im `0x30`-Timer-ISR).
  - Driftfreie periodische Deadlines mit Coalescing nach längeren Operationen (verhindert Catch-up-Stürme) sowie `RDTSC`-Laufzeitmessung (`last_duration_us`, `max_duration_us`), einsehbar über den neuen Shell-Befehl `sched` / `tasks`.
- **Akustisches `Esc`-Boot-Feedback (`crates/common/src/synth.rs`, `crates/boot/src/main.rs`):**
  - Neue, rein SSE2-basierte `EscFeedbackSynth`-`PcmSource` spielt beim Wechsel in den `Esc`-Textkonsolenmodus einen pegelbegrenzten `~220 ms`-Sägezahn-Zweiklang (`F#4 → C#5`) unter Beachtung von `ChimeVolume` und Mute-Bit.

### 2.3 Phase 3 – Multi-Tier-USB-Hubs (`Class 0x09`), Split-Transactions & MacBook-Controller-Härtung
- **Iterative Hub-Traversierung & Composite-Parser (`crates/hal-usb/src/{ch9,hub,enum_core}.rs`):**
  - Stack-schonende iterative BFS-Enumeration über bis zu `4` Hub-Ebenen (`MAX_HUB_DEPTH = 4`) für USB-2.0- (`0x29`) und USB-3.0-SuperSpeed-Hubs (`0x2A`) inklusive Sammel-`PwrOn2PwrGood`-Wait und USB-2.0-§11.14-Transaction-Translator-Vererbung (`UsbRouteInfo`).
  - Vollständiger Multi-Interface-/Endpoint-Parser (`MAX_USB_INTERFACES = 4`) mit verbindlichem `SET_CONFIGURATION`, sodass Composite-Geräte wie `Apple Internal Keyboard / Trackpad` zuverlässig auf jedem HID-Boot-Keyboard-Interface erkannt werden.
- **Verifizierte Hardware-Fixes für Intel-7-Series-`EHCI` & Intel-`xHCI`:**
  - **`EHCI` (`crates/hal-usb/src/ehci.rs`):** Unterstützung für `HCCPARAMS.AC64 = 1` auf Intel-7-Series-PCHs (`A1278`/`A1425`, `8086:1E26`/`1E2D`) durch 64-Bit-Appendix-B-Deskriptoren (`buffer_hi: [u32; 5]`, `EhciQh = 128 B`, `EhciQtd = 64 B`, strikt 64-B-cacheline-isoliert), bedingungsloses Setzen von `USBLEGSUP_OS_OWNED` im BIOS-Handoff, `RL = 0` bei FS/LS-Split-Control-Transfers, verzögerte `CMD_ASE`-Aktivierung sowie vollständiges `HubAddr`/`PortNumber`-TT-Routing durch die interne 2-stufige Hub-Kaskade.
  - **`xHCI` (`crates/hal-usb/src/xhci.rs`):** `build_portsc_write_base` maskiert `PORTSC_PED` (`Bit 1`, `RW1CS`) und sämtliche Change-Bits (`17..=22`) beim Schreiben auf `0`, erhält `Route String`/`Speed`/`Root Port`/`TT` im `Slot Context` bei `configure_hub` und programmiert `Max ESIT Payload Lo = max_pkt` in `ep_ctx[4]`.

### 2.4 Phase 4 – Nicht-blockierende `Interrupt-IN`-Pipes & USB-HID-Boot-Keyboard (`crates/hal-usb/src/hid.rs`)
- **Periodische `Interrupt-IN`-Transfers über alle drei Host-Controller (`xHCI`, `EHCI`, `OHCI`):**
  - Einheitliche Trait-Erweiterung `open_interrupt_in` / `poll_interrupt_in` / `close_interrupt_pipe` (`MAX_INTERRUPT_PIPES_PER_HC = 4`), strikt nicht-blockierend (`< 1 µs` bei `NAK` ohne `stall_us`) mit persistentem `DATA0`/`DATA1`-Toggle und Split-Interrupt-Masken (`S-mask = 0x01`, `C-mask = 0x1C << 8`) auf `EHCI`.
- **Zustandshaltender HID-Boot-Keyboard-Treiber (`03:01:01`):**
  - Konfiguriert erkannte Tastaturen per `SET_PROTOCOL(0)` (Boot Protocol), `SET_IDLE(0)` und `SET_REPORT` (Status-LEDs `CapsLock`/`NumLock`/`ScrollLock`), filtert `ErrorRollOver` (`0x01`) und erzeugt über eine 8-/9-Byte-Differenzmaschine präzise Press-/Release-Edges inklusive Apple-`VID == 0x05AC`- und `fn`-Erkennung.

### 2.5 Phase 5 – `InputEventQueue<128>`, Deutsches Layout (`DeIso` / `MacDeIso` / `UsAnsi`) & Typematic
- **Plattformunabhängige Kernel-Eingabeschicht (`crates/kernel/src/input/`):**
  - Lock-freie `InputEventQueue<128>`, tabellengetriebene Übersetzung für **`DeIso`** (PC-QWERTZ, `Shift`, `AltGr`, `CapsLock`, Dead-Keys `^` `` ` `` `´`), **`MacDeIso`** (automatisch für Apple-Tastaturen `05AC:*` mit `0x35`/`0x64`-ISO-Tausch `< > |` ↔ `^ °` sowie Mac-`Option`-Ebene `Option+L → @`, `Option+5..9 → [ ] | { }`, `Option+E → €`) und **`UsAnsi`**.
  - `1000-Hz`-gesteuerter Software-Typematic-Automat (`400 ms` Initial-Delay, `33 ms` / `~30 Hz` Repeat-Intervall) sowie explizite In-Place-Initialisierung gegen die `alloc_zeroed`-Enum-Niche-Falle bei `Option<DeadKey>`.

### 2.6 Phase 6 – 106-Glyphen-`GlyphAtlas`, UTF-8-`LineDiscipline`, Live-Konsole & Hardware-Inventar
- **Deutsche & europäische Sonderzeichen ohne zusätzlichen Atlas-RAM (`crates/kernel/src/graphics/atlas.rs`):**
  - `scripts/gen-jetbrains-spline-font.py` und `GlyphAtlas` backen nun `106` Spline-Glyphen pro Schnitt (`ASCII 0x20..=0x7E` + `§ ° µ Ä Ö Ü ß ä ö ü €` in JetBrains Mono Regular & Bold) direkt in die bestehenden `512×512`- bzw. `1024×1024`-`RG8Unorm`-Atlanten.
- **UTF-8-Zeilendisziplin & Live-„Forge Glass“-Konsole (`tty/ldisc.rs`, `hud_loop.rs`, `shell_cmd.rs`):**
  - `LineDiscipline` unterstützt mehrbytiges UTF-8-Codepoint-Editing, Cursor-Navigation (`←`/`→`/`Home`/`End`, auf `MacDeIso` auch `Cmd+←`/`→`), `64` Einträge Command-History (`↑`/`↓`) und parallelen Dual-Input über USB-Tastatur und `COM1`.
  - Dirty-Row-Konsolenrendering (`0 µs` Zusatzlast im Idle-Frame) mit kontrastinvertierendem Ember-Cursor (`best_contrast_ink_rgb`: das Zeichen unter dem Cursor wird kontraststark invertiert statt verdeckt) sowie neuen Shell-Befehlen `kbd` (`layout auto|de|mac-de|us`, `rate`, `--events`) und `sched`.
- **Hardware-Inventar & Bring-up-Diagnose (`crates/boot/src/hw_dump.rs`, `scripts/update-usb-efi.sh`):**
  - Vor `ExitBootServices()` schreibt `ferrum-boot` rein lesend `<MODELL>-hardware.txt` (SMBIOS, CPUID, ACPI/`MCFG`/`DMAR` inkl. Live-`GSTS.TES`, kompletter PCI-Baum & Controller-MMIO-Snapshots).
  - First-Error-Freeze in den USB-Controllern mit ungekürzter 120-Zeichen-`[USB-ERR]`-Zeile im HUD-Konsolenband bei Bring-up-Fehlern; `scripts/update-usb-efi.sh` hält auf blessed Apple-Sticks automatisch auch `System/Library/CoreServices/boot.efi` synchron.

---

## 3. Durchgeführte Verifikationen

- **Formatierung, Host-Unit-Tests & Clippy-Matrix:** `make check`, `make test` (inkl. Reclaim-Exclusion-Tests, `CoopScheduler`-Coalescing, Hub-TT-Routing, RW1C/RW1CS-Masken-Tests, HID-6KRO/Rollover, `DeIso`/`MacDeIso`-Keymaps & UTF-8-`LineDiscipline`) sowie `make clippy` (`-D warnings` über Host, alle USB-/Audio-/GPU-Features, alle 4 Bare-Metal-Kernels und Dual-EFI inkl. `require-signed-kernel`) — **grün** (0 Warnungen).
- **Release-Build, ISA- & Stack-Budget-Gates:** `make image-release` und `python3 scripts/check-stack-sizes.py` (`16-KiB`-Kernel-Stack, alle Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`) sowie Core-2-Duo-ISA-Prüfung (`0` AVX/SSE4.1-Instruktionen in `BOOTIA32.EFI` und `kernel.a1181`) — **Exit-Code `0`**.
- **QEMU/OVMF & echte MacBook-Hardware:** End-to-End-Tastatur- und Hub-Tests in QEMU (`xhci` & `ehci-hub`) sowie physischer USB-Bootlauf mit Live-Tastatureingabe auf **`A1181` (`MacBook5,2`)**, **`A1278` (`MacBookPro9,2`)**, **`A1425` (`MacBookPro10,2`)** und **`A1502` (`MacBookPro12,1`)**.

---

## 4. Offene Punkte & Ausblick

1. **Nächster Meilenstein – Milestone M8 (`v0.8.0`, Massenspeicher / SATA-AHCI & GPT):** AHCI-Controller-Initialisierung, DMA-Sektor-Zugriffe, GPT-Partitionstabellen-Parser und `BlockDevice`-Trait — strikt unter Beachtung der Speicher-Sicherheitsregel (niemals gegen das produktive interne macOS-Volume schreiben; Tests ausschließlich in QEMU und gegen dedizierte Testmedien, vgl. [`docs/roadmap.md`](../roadmap.md)).
2. **Tastatur-Komfort & Tech-Debt-Backlog ([`docs/backlog-plan.md`](../backlog-plan.md)):** Vollständiger `MacUsAnsi`-Ausbau mit `Cmd + Space`-Live-Toggle (`DE ↔ US`), persistente `1-Byte`-NVRAM-Variable `KeyboardLayout`, `Fn + PowerOn` → kontrollierter `ACPI S5`-Shutdown sowie `xHCI`-Hotplug-Slot-Teardown und erweitertes `MCFG`-ECAM-Bus-Mapping für M8+.
