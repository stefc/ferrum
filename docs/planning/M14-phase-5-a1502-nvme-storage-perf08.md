# Milestone M14 – Phase 5: `A1502`-`Block-Storage`-Init (`[PERF-08]` `#60`) & Automatisches Kernel-Boot-Log (`[UX-12]` `#58`)

## 1. Zielsetzung

Verbindet die beiden eng verzahnten Boot-Timing- und Telemetrie-Pakete von Milestone M14:

1. **`[PERF-08]` ([#60](https://github.com/stefc/ferrum/issues/60)):** Analysiert und beschleunigt den auf
   echter MacBook-Pro-`A1502`-Hardware gemessenen `Block-Storage`-Ausreißer (`+1.097 ms`, `23×` langsamer als
   `A1278` mit `+47 ms` laut [`docs/audio-benchmarks.md`](../audio-benchmarks.md)) durch feingranulares
   Sub-Phasen-Profiling und Abbau unnötiger Poll-/Retina-`on_wait()`-Stalls im NVMe- (`144D:A80D`, Bus `04`,
   `VS 2.0`) und `USB-BOT`-Init-Pfad — Zielrichtung **`< 200 ms`** auf `A1502` ohne Verletzung von `CAP.TO`,
   `CSTS.CFS` oder `VT-d`-Domänen-Isolation.
2. **`[UX-12]` ([#58](https://github.com/stefc/ferrum/issues/58), Detailplan
   [`docs/research/kernel-bootlog-plan.md`](../research/kernel-bootlog-plan.md)):** Persistiert die komplette
   Kernel-Boot-Timeline inkl. der neuen `Block-Storage`-Sub-Phasen unmittelbar nach `BootStage::UiSettled`
   automatisch als reines ASCII-Log `<MODELL>-<YYYYMMDD-HHMMSS>-kernel.log` nach `/var/log/` (auf
   installierter `FerrumOS`-Root) bzw. `/mnt/data` (auf USB-Stick `FERRUM-DATA`), korreliert über einen
   sauberen **`BootInfo` ABI v8 → v9**-Bump (`400 B` unverändert!).

## 2. Hardware- & Code-Befund (Vorprüfung)

In [`crates/hal-storage/src/nvme/mod.rs`](../../crates/hal-storage/src/nvme/mod.rs) und
[`crates/storage-drv/src/usb_bot.rs`](../../crates/storage-drv/src/usb_bot.rs) wurden drei konkrete
Latenz-Quellen identifiziert:

1. **Grobe `1-ms`-Poll-Granularität + ungedrosselter `on_wait()`-Callback auf Retina (`2560×1600`):**
   - Sowohl `disable_controller_and_wait_rdy_clear()` (`CC.EN = 0` → `CSTS.RDY == 0`) als auch die
     `CC.EN = 1` → `CSTS.RDY == 1`-Schleife und Admin-Queue-Completions rufen in jeder Iteration
     `plat.stall_us(1_000); on_wait();` auf.
   - Auf Retina-MacBooks (`A1425`/`A1502`) kann jeder ungedrosselte `on_wait()`-Aufruf teure
     Splash-/Frame-Pacing-Arbeit anstoßen (vgl. `[TD-37]`), sodass selbst kurze Controller-Wartezeiten
     vervielfacht werden.
2. **Sequentielle Admin- & `USB-BOT`-Handshake-Warteschleifen:**
   - Nach `NVMe::init` (`Identify Controller`, `Identify Namespace`, `Create IO CQ/SQ`) führt
     `storage-drv.elf` synchrone `USB-BOT`-`INQUIRY`/`TEST UNIT READY`/`READ CAPACITY`-Schleifen mit
     pauschalen Retry-Delays über `CAP_DRV_PEER_EP` (`usb-drv.elf`) aus.
3. **Fehlende Sub-Phasen-Telemetrie im `bootchart`:**
   - Bisher existiert nur ein einziger Summenbalken `Block-Storage`, sodass auf echter `A1502`-Hardware
     (ohne `COM1`) nicht direkt ablesbar ist, wie viele Millisekunden exakt auf `nvme_disable`,
     `nvme_enable`, `nvme_identify`, `usb_bot_bind` und `gpt_scan` entfallen.

## 3. Betroffene Crates & Maßnahmen

- **`crates/hal-storage/src/nvme/{mod.rs,regs.rs}`:**
  - **Sub-Phasen-Telemetrie (`NvmeInitTimings`):** Erfasst `disable_us`, `dma_alloc_us`, `enable_rdy_us`,
    `admin_identify_us` und `io_queue_us` über `HalPlatform::now_us()` (bzw. `RDTSC`/`ClockPage`).
  - **Adaptives Micro-Polling mit `CAP.TO`-Budget:**
    - Erste `2 ms` mit `50 µs` (`pause`-gestützt, `0` `on_wait()`-Spam), danach `250 µs` und erst ab `10 ms`
      `1 ms` mit zeitgedrosseltem `on_wait()` (maximal alle `16 ms`, d. h. `60 Hz`), unter strikter Wahrung
      des `CAP.TO`-Gesamtbudgets und sofortigem `CSTS.CFS`-Abbruch!
    - Alle `64-B`-Cacheline-Alignments, `clflush + mfence` (für `VT-d` `ECAP.C == 0` auf `A1502`) und
      `ZonePolicy::Dma32Only` bleiben unangetastet.
  - **First-Error-Freeze:** Bei `Timeout` oder `CSTS.CFS` wird sofort
    `(step, cc, csts, cap_to_ms, elapsed_us)`
    eingefroren und als ungekürzte `120`-Zeichen-Zeile im HUD-Konsolenband gemeldet.
- **`crates/storage-drv/src/{disk.rs,usb_bot.rs,rpc.rs}`:**
  - Erfasst `StorageInitProfile` (`nvme_us`, `ahci_us`, `usb_bot_us`, `gpt_scan_us`, `nvme_sub_timings`) und
    exponiert es lesend für `bootchart --detail` / `lsblk --timings` (ohne ABI-v8-Änderung!).
  - **`USB-BOT`-TUR-Fastpath:** Vermeidet feste Vorab-Sleeps vor dem ersten `TEST UNIT READY`, nutzt
    exponentielles Backoff (`5 ms → 10 ms → 25 ms`) nur bei realem `NOT READY (0x02)`-Sense und behält volle
    `EHCI`-/`xHCI`-Kompatibilität auf `A1181`–`A1502`.
- **`crates/coreutils/src/applets/bootchart.rs`:**
  - Zeigt unter `bootchart` (optional via `--storage` oder kompakt im JSON/YAML-Export) die
    `Block-Storage`-Sub-Phasen (`nvme_dis`, `nvme_rdy`, `nvme_id`, `usb_bot`, `gpt`) für sofortige
    Hardware-Diagnose auf `A1502` ohne `COM1`.
- **`[UX-12]` (`#58`) – `crates/common/src/boot_info.rs`, `crates/boot/src/main.rs` &
  `crates/kernel/src/{services.rs,runtime.rs}`:**
  - **`BootInfo` ABI v8 → v9 (`FERRUM_BOOT_ABI_VERSION = 9`, weiterhin exakt `400 B`):** Nutzt die beiden
    vorhandenen `reserved`-`u64`-Slots von `BootInfo` (Cross-Bitness 32/64 ohne `Option`/`usize`), um den
    exakten `EFI_TIME`-Bootzeitstempel (`YYYYMMDD-HHMMSS`) und die Pre-Handoff-Dauern vom Bootloader an den
    Kernel zu übergeben, sodass `*-boot.log` (Part 1) und `*-kernel.log` (Part 2) exakt paarweise korrelieren.
  - **`maybe_persist_kernel_boot_log` (`#[inline(never)]`, `< 1 KiB` Stack):** Läuft erst **nach**
    `BootStage::UiSettled` und `commit_nvram_and_log` (verfälscht also weder `kernel_ready_ms` noch
    `ui_settled_ms`), wählt `/var/log/` (falls beschreibbar auf `FerrumOS`-Root) bzw. Fallback `/mnt/data`
    (USB `FERRUM-DATA`), schreibt reines ASCII (`FerrumOS`, `0` Unicode-Sonderzeichen) über `vfs-server.elf`
    samt `flush_disk()` und führt auf Medien ohne beschreibbare Datenpartition einen sauberen, nicht-fatalen
    Skip (`[BOOTLOG] skip`) aus.

## 4. Pflicht-Unit- & QEMU-Tests

- **Host-Unit-Tests
  (`cargo test -p ferrum-common -p ferrum-hal-storage -p ferrum-storage-drv -p ferrum-kernel --lib`):**
  - `BootInfo` ABI v9: `size_of::<BootInfo>() == 400` + `offset_of!`-Layout-Asserts für beide belegten
    Reserved-Slots, Zeitstempel-Kodierung/Dekodierung (`YYYYMMDD-HHMMSS`) und ASCII-Log-Formatter.
  - `disable_controller_and_wait_rdy_clear`: prüft adaptives Micro-Polling (`50 µs` → `250 µs` → `1 ms`),
    `on_wait()`-Drosselung (`<= 1` Aufruf pro `16 ms`), sofortigen `CSTS.CFS`-Abbruch und exakte
    `CAP.TO`-Budget-Einhaltung (auch bei synthetischer `>= 0x1_0000_0000`-Prüfung für `Dma32Only`-Guards).
  - `NvmeInitTimings` & `USB-BOT`-TUR-Backoff-Tests (Ready beim 1. Versuch = `0 ms` Sleep; `NOT READY`
    eskaliert sauber und bricht bei Limit ab).
- **QEMU-Tests (`a1502` NVMe `512 B` & `4Kn` Bus `04`, `a1502_vtd` `intel-iommu`, `a1278` `AHCI+USB-BOT`,
  `a1181` `core2duo`):**
  - Verifiziert `bootchart --json` inkl. neuer `Block-Storage`-Sub-Phasen, `0` Timeouts unter `VT-d`,
    `drvkill storage-drv`-Recovery sowie Existenz und ASCII-Inhalt von `<MODELL>-<TS>-kernel.log` auf
    `/mnt/data` (Dual-Partition-Lauf) bzw. sauberem `[BOOTLOG] skip` auf Read-Only-Medium.

## 5. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`,
  `check-stack-sizes.py` (`<= 2.048 B`), `check-driver-isolation.py --strict` (`0` HAL-Symbole im Kernel),
  `check-isa-gates.py` und `smoke-test-qemu.py` (inkl. `a1502` `512 B`/`4Kn` & `a1502_vtd`) grün.
- **Ehrlicher Hardware-Hinweis:** Die finale Verifikation des `< 200 ms`-Ziels auf echtem MacBook Pro
  `A1502` (`144D:A80D`) erfolgt im Rahmen der `v1.0`-Hardware-Endabnahme in Phase 6.
