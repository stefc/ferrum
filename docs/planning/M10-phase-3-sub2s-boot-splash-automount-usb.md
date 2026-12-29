# M10 – Phase 3: Bootzeit-Offensive I – Single-Pass-Splash, Deduplizierter Auto-Mount & Paralleles USB (`[PERF-01]`, `[PERF-02]`, `[PERF-05]`, `[UX-03]`)

**Master-Plan:** [`M10.md`](M10.md) · **Vorherige Phase:**
[`M10-phase-2-kernel-mod-hud-split-stack-sentinel.md`](M10-phase-2-kernel-mod-hud-split-stack-sentinel.md) ·
**Nächste Phase:** [`M10-phase-4-amp-media-core-irq-wakeup.md`](M10-phase-4-amp-media-core-irq-wakeup.md)  
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[PERF-01]`, `[PERF-02]`, `[PERF-05]`, `[UX-03]`

---

## 1. Zielsetzung & Motivation

Phase 3 eliminiert die vier größten I/O-, `UC`-VRAM- und Wartezeit-Flaschenhälse entlang des Boot-Pfads und
macht jede einzelne Millisekunde über `bootchart` transparent messbar:

1. **Bedarfsgesteuertes `<MODELL>-hardware.txt` (`-250..700 ms`, `[PERF-02]`):**
   Vor `ExitBootServices()` prüft `crates/boot/src/hw_dump.rs` per schnellem Read-Only-`Open` den Header einer
   vorhandenen `<MODELL>-hardware.txt`. Stimmt die `FERRUM_VERSION`-Zeile überein und wurde keine
   Diagnose-Taste (`F2`) gedrückt, entfällt der komplette PCI-/MMIO-Text-Dump samt langsamem
   UEFI-FAT32-USB-2.0-Schreibzugriff (`hw_dump: cached (skip)` im Boot-Log).
2. **Single-Pass-`WB`-RAM-Compose im UEFI-Splash (`-400..1.100 ms`, v. a. Retina `A1425`/`A1502`,
   `[PERF-02]`):**
   Unter Apple-EFI ist der GOP-Framebuffer vor `mm::init()` als `MTRR = UC` gemappt
   (`splash_init_ms = 1.525 ms` auf `A1425`). Ein neuer Fast-Init-Pfad in `BootScreenRenderer` komponiert
   Background, PCB-Tracks, Swirls und Logo-Sprites komplett im schnellen `Write-Back`-RAM-Backbuffer
   (`prev_buffer` von `16,4 MiB` auf Retina entfällt komplett!) und überträgt den fertigen Start-Frame in
   **einem einzigen** linearen Zeilen-Burst ins GOP-VRAM. Alle weiteren Animationen laufen kurz darauf im
   Kernel mit aktivem `IA32_PAT`-`WC`.
3. **Deduplizierter `VFS`-Auto-Mount & `exFAT`-Batch-Reads (`-150..400 ms`, `[PERF-05]`):**
   `auto_mount_boot_esp` in `crates/kernel/src/fs/automount.rs` verwirft ein erfolgreich geprobtes
   `Fat32Volume` bzw. `ExFatVolume` **nicht** mehr, sondern übergibt die bereits geöffnete Instanz (inkl.
   warmem `SectorCache` und geladener `Up-Case Table`) direkt per `vfs.adopt_mounted_volume(...)` (für
   `/mnt/data` mit Umschaltung auf `rw`, sofern `WriteProtectPolicy` dies erlaubt). Zusätzlich liest
   `ExFatBootSector::read_and_validate` die `12` Boot-Checksum-Sektoren in einem zusammenhängenden
   Multi-Block-Read statt in `12` einzelnen USB-BOT-Roundtrips.
4. **Überlappte USB-/Hub-Port-Reset-State-Machine & Lazy USB-Strings (`-350..750 ms`, `[PERF-01]`):**
   - In `crates/hal-usb/src/{enum_core.rs,hub.rs}` und `crates/kernel/src/drivers/usb.rs` werden
     `PORT_POWER`-Wartezeiten und `50-ms`-Port-Resets über mehrere verbundene Ports parallel angestoßen und
     gemeinsam abgewartet; strikt serialisiert wird ausschließlich das kurze
     `ADDRESS_DEVICE`/`SET_ADDRESS`-Fenster auf USB-Adresse `0` (die Reihenfolge `xHCI -> EHCI -> OHCI` für
     den `A1181`/`A1278`-Companion-Handoff bleibt gewahrt!).
   - Während des Boots werden UTF-16-String-Deskriptoren (`LANGID`, `iManufacturer`, `iProduct`) für
     Nicht-HID/Nicht-Storage-Geräte übersprungen bzw. erst bedarfsgesteuert bei `lsusb` nachgeladen;
     `TEST_UNIT_READY`-Polls in `usb_bot_bind.rs` starten mit kurzem Backoff (`2 ms -> 5 ms -> 15 ms` statt
     pauschal `25 ms`).
5. **Überlappte End-Choreografie, `bootchart` & `dmesg --save` (`-200..350 ms`, `[PERF-05]`, `[UX-03]`):**
   - `BootStageTimeline` erfasst exakte `RDTSC`-Zeitstempel für jede Bootphase (`UEFI-HDA`, `UEFI-Splash`,
     `LZ4/ELF`, `MM/PAT-WC`, `ACPI/IRQ`, `PCI`, `USB`, `Storage`, `AutoMount`, `HUD-Bake`, `Slide-Lock`) und
     weist getrennt **`kernel_ready_ms`** (Treiber & VFS bereit) sowie **`ui_settled_ms`** aus.
   - Das Ausblenden des Splash-Vordergrunds überlappt direkt mit dem magnetischen Slide-In des Nord-Panels
     (statt `250 ms` seriell vorab zu warten).
   - Neue Shell-Befehle: **`bootchart`** (kompaktes farbiges ANSI-Balkendiagramm aller Bootphasen) und
     **`dmesg [--save [/mnt/data/dmesg.log]]`** (speichert das vollständige Kernel-Boot-Log ausschließlich auf
     `rw`-`exFAT`, geschützt durch `WriteProtectPolicy`).

---

## 2. Betroffene Crates & Dateien

- **`crates/boot/src/{main.rs,hw_dump.rs,uefi.rs}`:** `check_existing_hw_inventory_version(...)` +
  `F2`-Force-Refresh; Aufruf des Single-Pass-Splash-Inits ohne `prev_buffer`-Allokation.
- **`crates/common/src/splash.rs`:** `BootScreenRenderer::init_fast_single_pass(...)` (behält `init_layered`
  für Host-Previews/Tests kompatibel bei).
- **`crates/hal-fs/src/{part.rs,exfat/{boot.rs,mod.rs}}` & `crates/kernel/src/fs/{mod.rs,automount.rs}`:**
  Multi-Sektor-Batch-Read für BootChecksum, `ExFatVolume::set_read_only(bool)` &
  `VfsState::adopt_mounted_volume(...)`.
- **`crates/hal-usb/src/{lib.rs,enum_core.rs,hub.rs,ehci.rs,xhci.rs,ohci.rs}` &
  `crates/kernel/src/drivers/{usb.rs,storage/usb_bot_bind.rs}`:** Zweiphasiges Port-Resetting
  (`begin_port_reset` / `complete_port_reset` oder paralleles Hub-Port-Reset-Batching) + Lazy-String-Fetch +
  exponentieller `TUR`-Backoff.
- **`crates/kernel/src/shell/diag_cmds.rs` & `crates/kernel/src/hud/transition.rs`:** `BootStageTimeline`,
  `bootchart`, `dmesg [--save]` und überlapptes Splash-Fade/Panel-Slide.

---

## 3. Hardware- & Datenblatt-Invarianten

> [!CAUTION]
> **1. USB-Spezifikations- & Hardware-Grenzen beim Parallelisieren (`AGENTS.md`):**
> - **Companion-Reihenfolge `xHCI -> EHCI -> OHCI`:** `OHCI` auf `A1181` darf erst scannen, **nachdem** `EHCI`
>   seine Nicht-High-Speed-Ports per `PortOwner = 1` übergeben hat! Parallelisiert wird daher innerhalb der
>   aktiven Controller-Stufe bzw. über bereits übergebene Ports, niemals `OHCI` vor `EHCI`.
> - **USB-Adresse `0` Exklusivität:** Auf demselben USB-Bus darf zu jedem Zeitpunkt maximal **ein** frisch
>   resettetes Gerät auf Default-Adresse `0` aktiv sein! Parallele Resets dürfen gleichzeitig laufen, sobald
>   der Port jedoch `Enabled` wird, muss `SET_ADDRESS` (EHCI/OHCI) vor dem Enable des nächsten Ports desselben
>   Busses abgeschlossen sein (bei `xHCI` vergibt `Address Device` die Hardware-Adresse direkt pro Slot).
> - **`xHCI` `PORTSC_PED` (`RW1CS`) & `EHCI` `AC64`:** Beim Starten/Abschließen von Port-Resets auf `xHCI`
>   niemals `PORTSC` per blindem RMW mit gesetztem `PED` (`Bit 1`) zurückschreiben!

---

## 4. Pflicht-Unit-Tests (Phase 3)

1. **`crates/kernel/src/fs/automount.rs`:**
   - `automount_adopts_probed_volumes_with_single_mount_pass`: Zählt im Mock-`PartitionIo` die Sektor-Reads
     und beweist, dass Boot-Sektor, Root-Dir und `exFAT`-`Up-Case Table` beim Auto-Mount von `/boot/efi` +
     `/mnt/data` **genau einmal** (statt doppelt) gelesen werden.
2. **`crates/hal-usb/src/enum_core.rs`:**
   - `parallel_port_reset_never_overlaps_default_address_zero_on_ehci`: Verifiziert am Mock-Controller mit
     mehreren Ports/Hub-Ports, dass zu keinem Zeitpunkt zwei Ports gleichzeitig unadressiert im
     `Enabled`-Zustand auf Adresse `0` stehen.
3. **`crates/kernel/src/shell/` (`bootchart` & `dmesg --save`):**
   - `bootchart_formats_monotonic_phase_bars_within_94_cols`: Prüft Balkenbreite und Summenbildung.
   - `dmesg_save_rejects_boot_efi_fat32_and_writes_to_rw_exfat`: Verifiziert `Err(ReadOnlyFilesystem)` auf
     `/boot/efi/...` und erfolgreichen Export auf `/mnt/data/dmesg.log`.
