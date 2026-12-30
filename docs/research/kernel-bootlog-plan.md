# Plan: Automatisches Kernel-Boot-Timing-Log auf dem Bootstick (`/mnt/data` `exFAT` & `BootInfo` v9)

**Tracking:** Backlog-Ticket `[UX-12]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#58](https://github.com/stefc/ferrum/issues/58)

## 1. Zielsetzung & Ehrlicher Code-IST-Abgleich

Aktuell liegen nach einem Boot auf dem `FERRUMOS`-USB-Stick ausschließlich die vom UEFI-Bootloader
(`ferrum-boot`) vor `ExitBootServices()` geschriebenen Logdateien `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` (sowie
`<MODELL>-hardware.txt`) auf Partition 1 (`FERRUMOS`, `FAT32`-ESP). Auf echten MacBooks (`A1181`–`A1502`) ohne
serielle Konsole (`COM1`) stehen die detaillierten Kernel-Bootup-Zeiten bislang nicht automatisch auf dem
Stick zur Auswertung bereit.

### Code-IST-Stand
- **Bootloader ([`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)):** Schreibt
  `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` unmittelbar vor
  `ExitBootServices()` auf die `FAT32`-ESP und übergibt `boot_start_tsc` + `tsc_hz` in `BootInfo.anim`.
- **Kernel-Zeitmessung ([`crates/kernel/src/services.rs`](../../crates/kernel/src/services.rs),
  [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs),
  [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs),
  [`crates/kernel/src/hud/transition.rs`](../../crates/kernel/src/hud/transition.rs)):** Der Kernel erfasst
  bereits alle `11` Bootphasen (`KernelEntry`, `Protection`, `MemoryPatWc`, `AcpiIrq`, `PciScan`, `UsbEnum`,
  `Storage`, `AutoMount`, `KernelReady`, `HudPrebake`, `UiSettled`) per `RDTSC` in `BOOT_STAGE_TIMELINE` sowie
  `boot_duration_raw_ms` / `boot_duration_5ms` beim Einrasten des Nord-Panels
  (`dispatch::commit_nvram_and_log()`). Diese Messwerte existieren jedoch nur im RAM (`bootchart`-Applet in
  [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs)), auf `COM1` sowie 1-Byte-quantisiert im
  UEFI-NVRAM (`BootConfig`).
- **Dateisystem & USB-Stick ([`crates/hal-fs/src/lib.rs`](../../crates/hal-fs/src/lib.rs),
  [`crates/kernel/src/fs/automount.rs`](../../crates/kernel/src/fs/automount.rs),
  [`scripts/init-usb.sh`](../../scripts/init-usb.sh),
  [`scripts/update-usb-efi.sh`](../../scripts/update-usb-efi.sh)):** Partition 1 (`/boot/efi`, `FAT32`) ist im
  Kernel bewusst strikt **Read-Only** (`0 B` FAT32-Schreibcode). Gleichzeitig legen `init-usb.sh` und
  `update-usb-efi.sh` standardmäßig Partition 2 (`FERRUM-DATA` / `PARTLABEL=FERRUM-TEST`, `512 MiB` `exFAT`)
  auf demselben Stick an, die der Kernel automatisch **Read/Write unter `/mnt/data`** (mit
  `WriteGuardMode::TestRangeUnlocked` exklusiv auf Partition 2) einhängt.

### Zielzustand
Unmittelbar nach `BootStage::UiSettled` persistiert der Kernel die komplette Boot-Timing-Zeitleiste
vollautomatisch und ohne Messverfälschung als reines ASCII-Log `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log` auf
`/mnt/data` (`exFAT`, Partition 2 des Bootsticks) – inklusive exakter Dateinamen-Korrelation mit `*-boot.log`
und durchgängiger End-to-End-Zeitleiste über `BootInfo` v9.

---

## 2. Sequenz- & Architekturdiagramm

![Sequenz- & Architekturdiagramm: Automatisches Kernel-Boot-Timing-Log auf dem Bootstick](../../assets/kernel-bootlog-sequence.png)

```mermaid
sequenceDiagram
    participant Boot as ferrum-boot (UEFI)
    participant P1 as USB Part 1: FERRUMOS (FAT32)
    participant Kern as ferrum-kernel (Ring 0)
    participant P2 as USB Part 2: FERRUM-DATA (exFAT)

    Boot->>Boot: RDTSC t=0 (boot_entry_tsc), splash_init_ms, kernel_load_ms, drv_preload_ms
    Boot->>P1: Schreibt <MODELL>-<TS>-boot.log (vor ExitBootServices)
    Boot->>Kern: BootInfo v9 (boot_start_tsc, tsc_hz, boot_log_ts_packed, boot_stage_ms_packed)
    Note over Kern: ExitBootServices abgeschlossen
    Kern->>Kern: Erfasst BootStage 0..6 in BOOT_STAGE_TIMELINE (RDTSC)
    Kern->>P1: Auto-Mount /boot/efi (FAT32, strikt RO)
    Kern->>P2: Auto-Mount /mnt/data (exFAT, RW, WriteGuard nur Part 2)
    Kern->>Kern: Ring3-Discover -> KernelReady -> HudPrebake -> UiSettled & commit_nvram_and_log()
    Note over Kern: Bootzeit-Messung abgeschlossen (0 ms Verfälschung)
    Kern->>Kern: Audio-Pump -> format_kernel_boot_log() (ASCII, kein ANSI)
    Kern->>P2: VfsState::write_file("/mnt/data/<MODELL>-<TS>-kernel.log") + sync() + flush_disk()
    Kern->>Kern: Audio-Pump -> COM1 & Nord-TTY: "[BOOTLOG] saved ..."
```

---

## 3. Architekturvergleich der untersuchten Optionen

| Option | Mechanismus / Ablageort | Vorteile | Nachteile / Risiken | Entscheidung |
|---|---|---|---|---|
| **A (Gewählt)** | **Auto-Persistenz auf Partition 2 (`/mnt/data`, `exFAT` `rw`, `FERRUM-DATA`) nach `UiSettled`** | `/boot/efi` bleibt 100 % Read-Only; nutzt getesteten `exFAT`-RW-Stack + `WriteGuardMode`; Partition 2 wird von `init-usb.sh` / `update-usb-efi.sh` bereits angelegt; sofort nach dem 1. Boot lesbar; `0 ms` Einfluss auf Bootzeit | Benötigt Partition 2 (auf reinen 64-MiB-Images sauberer Skip ohne Fehler) | **Empfohlen & geplant** |
| **B1** | Vollständiger `FAT32`-RW-Treiber im Kernel für `/boot/efi` | Alles auf einer Partition | Bricht M9-Sicherheitsdesign (`0 B` FAT32-Write); Korruptionsrisiko für bootkritische ESP | Abgelehnt |
| **B2** | Fix-Size-Platzhalter in `*-boot.log` per Raw-Sektor-Overwrite auf `FAT32` | Kein FAT-/Dir-Mutation-Code | Durchbricht ESP-Read-Only-Schutz; fragil bei Fragmentierung & Dateigröße | Abgelehnt |
| **C** | Binär-Timings über UEFI-NVRAM beim *nächsten* Boot durch Bootloader auf `FAT32` schreiben | Klappt auch ohne Partition 2 | Zusätzlicher NVRAM-Wear; Daten erst nach 2. Boot sichtbar; fehlt auf 32-Bit-EFI (`MacBook2,1`) | Nur Notfall-Fallback |

---

## 4. Detailentwurf & Betroffene Komponenten

### 4.1 Bootloader-zu-Kernel-Timing-Handoff (`BootInfo` v9, Cross-Bitness `400 B`)
- **[`crates/common/src/lib.rs`](../../crates/common/src/lib.rs):**
  - `FERRUM_BOOT_ABI_VERSION` von `8` auf `9` erhöhen.
  - Die beiden reservierten Felder `reserved: [u64; 2]` (`16 B`, Gesamtgröße von `BootInfo` bleibt
    bit-identisch `400 B` zwischen `i686` und `x86_64`) typisiert ersetzen:
    - `pub boot_log_ts_packed: u64`: Gepackter `EFI_TIME`-Zeitstempel
      (`year:16 | month:8 | day:8 | hour:8 | minute:8 | second:8 | valid:8`), identisch zum Dateinamen
      `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` (`0` = Fallback auf Kernel-CMOS-RTC).
    - `pub boot_stage_ms_packed: u64`: Vier 16-Bit-Millisekunden-Werte (`splash_init_ms`, `kernel_load_ms`,
      `drv_preload_ms`, `handoff_ms`, saturierend auf `u16::MAX`), sodass `*-kernel.log` die durchgängige Pre-
      + Post-`ExitBootServices`-Zeitleiste zeigt.
  - Reine Pack-/Unpack-Helfer (`pack_boot_log_ts`, `unpack_boot_log_ts`, `pack_boot_stage_ms`,
    `unpack_boot_stage_ms`) inkl. Compile-Time-`offset_of!`- und Unit-Tests ergänzen.
- **[`crates/boot/src/main.rs`](../../crates/boot/src/main.rs):**
  - `format_log_filename` liefert zusätzlich `boot_log_ts_packed: u64` aus `read_efi_time`.
  - Dauer von `read_boot_file_to_pages`/LZ4-Entpacken (`kernel_load_ms`), `preload_driver_modules`
    (`drv_preload_ms`) und Gesamt-Pre-Handoff (`handoff_ms` ab `boot_entry_tsc`) per `read_tsc()` erfassen und
    zusammen mit `splash_init_ms` in `BootInfo` eintragen.

### 4.2 Mikrosekunden-Präzision & reine ASCII-Formatierung (`ferrum-kernel`)
- **[`crates/kernel/src/services.rs`](../../crates/kernel/src/services.rs):**
  - `BootStageTimeline::stage_us(&self, stage: BootStage) -> Option<u64>` ergänzen (ohne Änderung an
    `BootStage::COUNT = 11` oder `BootchartWire = 288 B` in
    [`crates/common/src/uabi_wire.rs`](../../crates/common/src/uabi_wire.rs) → volle ABI-Kompatibilität mit
    `coreutils.elf`).
- **[`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs):**
  - In `KernelRuntimeState` ergänzen und in `alloc_kernel_runtime_state` explizit initialisieren
    (`alloc_zeroed`-Invariante!):
    - `pub(crate) boot_log_persisted: bool` (`.write(false)`)
    - `pub(crate) ring3_discover_ms: u64` (`.write(0)`, in `init_pci_and_usb` rund um
      `boot_discover_and_selftest_utilities` per `RDTSC` gemessen, um den M11-Anteil zwischen `AutoMount` und
      `KernelReady` separat sichtbar zu machen).
- **[`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs):**
  - Host-testbare Struktur `KernelBootLogMeta<'a>` sowie reine Formatierer:
    - `format_kernel_log_filename(model_prefix: &str, packed_ts: u64, rtc_utc: RtcDateTime) -> String`
      (bevorzugt `packed_ts` → exakter Partner-Name `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log`; Fallback auf
      `rtc_utc`).
    - `format_kernel_boot_log(tl: &BootStageTimeline, meta: &KernelBootLogMeta<'_>, out: &mut String)`: Reines
      ASCII ohne ANSI-Escape-Codes (`<= 110` Spalten).
    - Optionaler Helfer `strip_ansi_into(src: &str, out: &mut String)` (gedeckelt auf `<= 12 KiB`) für einen
      angehängten `[BOOT-DMESG]`-Auszug.

Beispiel-Ausgabe von `/mnt/data/A1278-20261229-133118-kernel.log`:

```text
=== FerrumOS Kernel Boot Timing Log ===
version: v0.12.0+abcdef0 (profile=a1278)
target: A1278
rtc_utc: 2026-12-29 13:31:18
tsc_hz: 2494312000
summary: handoff=342ms kernel_ready=1480ms ui_settled=1815ms total_raw=1815ms total_5ms=1815ms
nvram: written BootConfig=0x64 (old_q=0 -> q=36)
hw: cpus=4 ap1_prebake=yes pat_wc=yes pci=21 usb=5 disks=2 ring3_discover=210ms

--- Bootloader Pre-Handoff (ms) ---
splash_init_ms: 145
kernel_load_ms: 68
drv_preload_ms: 42
handoff_ms:     342

--- Kernel Boot Timeline (RDTSC ab efi_main) ---
stage           abs_ms  delta_ms     abs_us  bar
Kernel-Entry       342      +342     342180  [#######.................................]
GDT/IDT/TSS        344        +2     344012  [.......#................................]
MM/PAT-WC/SLUB     389       +45     389450  [........#...............................]
ACPI/APIC/IRQ      432       +43     432901  [.........#..............................]
PCIe/ECAM/DMAR     451       +19     451210  [..........#.............................]
USB-Enum           890      +439     890330  [..........##########....................]
Block-Storage     1120      +230    1120410  [....................#####...............]
VFS-AutoMount     1245      +125    1245890  [.........................###............]
Kernel-Ready      1480      +235    1480120  [............................#####.......]
HUD/Atlas-Bake    1520       +40    1520640  [.................................#......]
UI-Settled        1815      +295    1815205  [..................................######]
```

### 4.3 Einmalige Auto-Persistenz nach `UiSettled` (`hud/` & `fs/`)
- **[`crates/kernel/src/fs/mod.rs`](../../crates/kernel/src/fs/mod.rs):**
  - Kleiner Read-Only-Helper `pub fn has_rw_exfat_mount(&self, mountpoint: &str) -> bool`.
- **[`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs):**
  - `#[inline(never)] pub(crate) fn maybe_persist_kernel_boot_log(...)` (eigenes schlankes Stack-Frame
    `< 1.024 B`, Textaufbau auf dem Heap):
    1. Prüft einmalig `rt.hud.logged_slide_locked && !rt.boot_log_persisted` und setzt sofort
       `rt.boot_log_persisted = true` (maximal ein Schreibversuch pro Boot).
    2. Prüft `rt.vfs.has_rw_exfat_mount("/mnt/data")`; fehlt `/mnt/data` (z. B. Single-Partition-Image), folgt
       sauber `[BOOTLOG] skip: /mnt/data not mounted rw` auf `COM1`.
    3. Pumpt den noch laufenden Boot-Chime (`audio_ctx.pump`) unmittelbar vor und nach dem Disk-Write
       (Audio-Ringpuffer hat `4 × 500 ms = 2,0 s` Vorlauf, Write dauert typisch `< 25 ms`).
    4. Ruft `rt.vfs.write_file(&path, payload.as_bytes(), &mut rt.storage, &mut rt.usb, plat)` auf (inkl.
       `m.volume.sync(&mut io)` → `flush_disk()` mit `SCSI SYNCHRONIZE CACHE`).
    5. Protokolliert Ergebnis (`[BOOTLOG] saved /mnt/data/... (N B, M ms)` bzw. nicht-fatales `[BOOTLOG-ERR]`)
       auf `COM1` und ins Nord-TTY.
- **[`crates/kernel/src/hud/loop_tick.rs`](../../crates/kernel/src/hud/loop_tick.rs):**
  - Aufruf von `dispatch::maybe_persist_kernel_boot_log(...)` unmittelbar nach
    `transition::step_slide_transition(...)`, wo `plat: &mut KernelHalPlatform` und `audio_ctx` bereits
    vorliegen (`step_slide_transition` behält seine Signatur).

### 4.4 Offene Detail-Optionen bei späterer Umsetzung
- **Ablagepfad:** Flaches Root `/mnt/data/<MODELL>-<TS>-kernel.log` (Default, spart `create_dir`) vs.
  Unterverzeichnis `/mnt/data/logs/...`.
- **Log-Tiefe:** Kompakte Timing- & HW-Zusammenfassung (`~1,5 KiB`, Default) vs. zusätzlicher ANSI-gestrippter
  `[BOOT-DMESG]`-Anhang (`~4–8 KiB`).
- **Ring-3-VFS-Ausbau (nach vollständigem M12-Rückbau):** Sobald `vfs-server.elf` den vollständigen
  exFAT-Write-Pfad übernimmt, wandert der Aufruf transparent auf das bestehende VFS-IPC-Gateway ohne
  Formatänderung.

---

## 5. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests & Clippy:**
  - `cargo test -p ferrum-common -p ferrum-kernel --lib` (Pack/Unpack `BootInfo` v9 + `size_of`/`offset_of!`,
    `stage_us`, `format_kernel_log_filename`, `format_kernel_boot_log` ohne `\x1b`, Read-Only-Ablehnung für
    `/boot/efi`, sauberer Skip ohne `/mnt/data`).
  - `cargo clippy -p ferrum-kernel --lib -- -D warnings`, `make test`, `make clippy`.
- **Stack- & ISA-Gates:**
  - `make kernels-release && python3 scripts/check-stack-sizes.py`: `maybe_persist_kernel_boot_log <= 1.024 B`
    (Limit `2.048 B`), `kernel_main <= 1.536 B`; Core-2-Duo-/Ivy-Bridge-ISA-Reinheit unverändert.
- **QEMU/OVMF Dual-Partition-Smoke (`make test-qemu-smoke`):**
  - Im Dual-Partition-Fall (`make_dual_fat_exfat_usb` in
    [`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py)) erscheint `[BOOTLOG] saved /mnt/data/` auf
    `COM1`; Rücklesen via `ls /mnt/data` / `cat` sowie `fsck.exfat` bestätigen intakte `exFAT`-Metadaten und
    monotone Phasenwerte (`Kernel-Entry` bis `UI-Settled`).
  - Auf Single-Partition-Images erscheint sauber `[BOOTLOG] skip: /mnt/data not mounted rw` ohne Fehler.
- **Echte MacBook-Hardware (`A1181`–`A1502`):**
  - USB-Stick über `./scripts/update-usb-efi.sh /dev/sdX1` aktualisieren (legt/erhält Partition 2
    `FERRUM-DATA`), booten bis HUD steht, ausschalten, am Host `FERRUMOS/*-boot.log` und
    `FERRUM-DATA/*-kernel.log` paarweise prüfen sowie `fsck.exfat` + störungsfreien Boot-Chime verifizieren.
