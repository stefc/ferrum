# Plan: Paralleler Kernel-Boot auf `BSP + AP1..AP3` zur Bootzeit-Verkürzung (`AHCI/NVMe ‖ USB`, Parallel-Ed25519 & Utility-Pipeline)

**Tracking:** Backlog-Ticket `[PERF-09]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#63](https://github.com/stefc/ferrum/issues/63)

## 1. Zielsetzung & Ehrlicher Code-IST-Abgleich (Stand M12)

Mit Milestone M12 stehen im Kernel bereits alle logischen CPUs (`BSP + AP1..AP3`, `2C/2T` auf `A1181` bis
`2C/4T` mit Hyper-Threading auf `A1278`–`A1502`), der präemptive Pro-Kern-$O(1)$-Scheduler (`PerCpuRunQueue`),
vorgeladene Ring-3-Treiber-ELFs (`BootInfo` v8) sowie getrennte Intel-`VT-d`-Domänen (`USB = Dom 2`,
`STORAGE = Dom 3`, `AUDIO = Dom 4`) bereit. Dennoch laufen die größten Zeitfresser im Kernel-Boot bislang noch
**strikt sequenziell auf `BSP`**. Ziel dieses Plans ist es, alle unabhängigen Boot-Schritte systematisch über
`BSP + AP1..AP3` und die isolierten Ring-3-Server zu parallelisieren, um `kernel_ready_ms` und `ui_settled_ms`
auf echter MacBook-Hardware (`A1181`–`A1502`) deutlich zu drücken (ergänzt `[PERF-01]`, `[PERF-03]`,
`[PERF-05]` und `[PERF-08]` / [#60](https://github.com/stefc/ferrum/issues/60)).

### 1.1 Was heute (Stand M12) bereits parallel läuft
- **All-AP-`INIT-IPI` + `10-ms`-HPET-Kalibrierung
  ([`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs)):** Alle MADT-APs (`AP1..AP3`) erhalten
  ihr `INIT-IPI` parallel vor dem `10-ms`-HPET-Wartefenster (`[TD-33]`).
- **`GLYPH_ATLAS`-Prebake auf `AP1` ([`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs),
  [`crates/kernel/src/media_worker.rs`](../../crates/kernel/src/media_worker.rs)):** Während `BSP` PCIe, USB,
  Storage, AutoMount und Ring-3-Discovery abarbeitet, bäckt `AP1` parallel die `106 × 2` Glyphen im RAM vor
  (`[PERF-03]`).
- **Überlappter Splash-Fade-Out / HUD-Slide-In & parallele USB-Port-Resets** innerhalb einzelner
  Host-Controller (`[PERF-05]`).

### 1.2 Was strikt sequenziell bleiben muss (harte Abhängigkeiten)
- **Frühe Kernel-Bring-up-Kette
  (`KernelEntry → GDT/TSS/IDT → mm::init() → ACPI/APIC/SMP → VT-d (DMAR) → PCI-Scan`):** Vor `mm::init()` und
  `SMP` läuft ausschließlich `BSP`, und vor dem `PCI-Scan` sind keine Controller-BDFs/-BARs bekannt.
- **USB-Companion-Reihenfolge auf `A1181` (`EHCI` vor `OHCI`):** `EHCI` muss vor `OHCI` initialisieren, damit
  FS/LS-Ports per `PortOwner = 1` an den Companion-`OHCI` übergeben werden.
- **Boot-USB-Stick → `/boot/efi`-AutoMount → Utility-Lesen:** Solange `/boot/efi/EFI/FERRUM/*.elf` vom Stick
  gelesen wird, müssen zuerst der zuständige Boot-USB-Controller und `vfs-server` bereitstehen.

---

## 2. Ablaufvergleich: Sequenzieller IST- vs. Paralleler SOLL-Boot

```mermaid
flowchart TD
    S0["Früher Bring-up (strikt sequenziell auf BSP)<br/>GDT/IDT → mm::init → ACPI/APIC/SMP (AP1..AP3 online) → VT-d (DMAR)"]
    S0 --> P1A["Hebel 2 (AP1..AP3 ‖ BSP):<br/>4× Ed25519-Verify der vorgeladenen DRV/*.elf<br/>(BootModuleTable im RAM, lockfrei)"]
    S0 --> P1B["AP1 (wie bisher):<br/>GLYPH_ATLAS-Prebake im RAM"]
    S0 --> P1C["BSP: PCIe/ECAM-Scan<br/>(Controller-BDFs &amp; BARs)"]

    P1A --> SYNC1{"Treiber-ELFs &amp;<br/>PCI-Scan bereit"}
    P1C --> SYNC1

    SYNC1 --> H1A["Hebel 1a + 4 (VT-d Dom 2):<br/>usb-drv.elf startet xHCI ‖ EHCI<br/>(auf A1181 strikt EHCI → OHCI)"]
    SYNC1 --> H1B["Hebel 1b (VT-d Dom 3, parallel!):<br/>storage-drv.elf startet AHCI / NVMe<br/>(verdeckt A1502-NVMe-Spinup!)"]

    H1A --> REBIND["storage-drv: OP_BLK_REBIND_USB (0x0011)<br/>bindet USB-BOT nach usb-drv-Abschluss"]
    H1B --> REBIND

    REBIND --> MOUNT["vfs-server: Auto-Mount /boot/efi (FAT32 RO) &amp; /mnt/data (exFAT RW)"]

    MOUNT --> H3A["Hebel 3a (sofort synchron):<br/>coreutils.elf lesen + Ed25519 + __discover<br/>→ KernelReady &amp; HUD sofort bedienbar!"]
    H3A --> H3B["Hebel 3b (I/O ‖ CPU-Pipeline auf AP1..AP3):<br/>7 weitere Utilities im Hintergrund lesen, verifizieren &amp; registrieren"]
    P1B --> HUD["HUD-Slide-In &amp; UiSettled (Bootzeit deutlich verkürzt)"]
    H3A --> HUD
```

---

## 3. Die vier konkreten Parallelisierungs-Hebel

| # | Paralleler Pfad | Aktueller Code-Engpass (IST) | Parallele M12-Lösung (SOLL) | Erwarteter Effekt |
| :---: | :--- | :--- | :--- | :--- |
| **1** | **`AHCI`/`NVMe` ‖ `USB-Enumeration`** | [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) wartet synchron auf `drivers::usb::init_all()` und startet erst danach `drivers::storage::init_all()`. | Direkt nach dem PCI-Scan starten `usb-drv.elf` (`VT-d` Dom 2) und der PCI-Teil von `storage-drv.elf` (`VT-d` Dom 3: `AHCI`/`NVMe`) zeitgleich auf zwei Kernen. Sobald `usb-drv` die USB-Geräte enumeriert hat, bindet `storage-drv` alle `USB-BOT`-Medien über den bereits vorhandenen Opcode **`OP_BLK_REBIND_USB` (`0x0011`)** ([`crates/common/src/drv_ipc.rs`](../../crates/common/src/drv_ipc.rs), [`crates/storage-drv/src/main.rs`](../../crates/storage-drv/src/main.rs)) nach. | `-150..1.000 ms` (besonders stark auf `A1502` mit `+1.097 ms` NVMe-Init, vgl. `[PERF-08]` / `#60`, und `A1425`) |
| **2** | **Parallele Ed25519-Prüfung der 4 vorgeladenen Treiber-ELFs** | [`crates/kernel/src/proc/supervisor.rs`](../../crates/kernel/src/proc/supervisor.rs) (`ingest_boot_modules`) prüft alle `4` ELFs aus `BootModuleTable` (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`) seriell auf `BSP` (`4× SHA-512 + Curve25519`), obwohl die Rohbytes bereits im RAM liegen (`BootInfo` v8). | Die reine Ed25519-/`W^X`-Prüfung (`elf_verify`) ist komplett CPU-gebunden und lesend/lockfrei → sofort nach `SMP`-Bring-up per statischer Job-Queue (`4` Slots) parallel auf `BSP + AP1..AP3` verteilen (nur der abschließende `VerifiedElfCache`-/`SUPERVISOR`-Insert erfolgt kurz serialisiert) und erst nach Join den Boot-Modul-Block für Stufe-B-Reclaim freigeben. | `2–4×` schnellere Treiber-Verifikation (`-40..120 ms` je nach CPU `A1181`–`A1502`) |
| **3** | **I/O-‖-CPU-Pipeline & Lazy-Background-Discovery der 8 Ring-3-Utilities** | [`crates/kernel/src/shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs) (`boot_discover_and_selftest_utilities`) liest, Ed25519-verifiziert und discovert alle `8` Dateien unter `/boot/efi/EFI/FERRUM/*.elf` streng sequenziell vor `KernelReady`. | **Stufe 3a (I/O ‖ CPU-Pipeline):** `BSP`/`vfs-server` liest Datei `N+1` vom USB-Stick, während `AP1..AP3` parallel Ed25519 + `__discover` für Datei `N` ausführen. **Stufe 3b (Async-HUD-Start):** Nur `coreutils.elf` (oder minimaler Satz) synchron vor `KernelReady` laden; die restlichen `7` Utilities werden unmittelbar nach HUD-Start asynchron im Hintergrund verifiziert & in `CommandRegistry` registriert (mit deterministischem Wait, falls der Nutzer ein noch ladendes Applet sofort tippt). | `-150..350 ms` auf `kernel_ready_ms` / `ui_settled_ms` (gefühlt sofortige Shell-Bereitschaft) |
| **4** | **Verschränkte unabhängige USB-Host-Controller** | In `usb-drv` werden unabhängige Controller (`xHCI` und `EHCI` auf `A1278`/`A1425`) nacheinander initialisiert, wobei elektrische Reset-/Hub-Power-Good-Wartezeiten (`10–100 ms`) seriell aufaddiert werden. | Nicht-Companion-Controller (bzw. Ports verschiedener Root-Controller) über eine gemeinsame zeitverschränkte State-Machine parallel zurücksetzen und pollen (vgl. `[PERF-01]`). Auf `A1181` bleibt die Companion-Abhängigkeit **`EHCI` vor `OHCI`** (`PortOwner = 1`) strikt als harte Barriere bestehen. | `-100..250 ms` auf Multi-HC-Geräten (`A1278`, `A1425`) |

---

## 4. Sicherheits-, Lock- & Hardware-Invarianten (`A1181` .. `A1502`)

1. **Single-Core-Fallback (`-smp 1`):** Alle vier Hebel müssen bei `online_cpus == 1` ohne Deadlock oder
   Busy-Wait sauber auf den seriellen/zeitverschränkten Pfad zurückfallen.
2. **Zyklenfreie Lock-Ordnung (`KernelLockRank` in
   [`crates/kernel/src/services.rs`](../../crates/kernel/src/services.rs)):**
   - Parallele Ed25519-Worker halten während des SHA-512-/Curve25519-Rechnens **keinen** Spinlock
     (`SUPERVISOR`/`ELF_CACHE` erst zum kurzen Commit sperren).
   - `TTY_SESSIONS_LOCK` wird niemals über Disk-/USB-I/O gehalten (asynchrones Logging über `TTY_LOG_INBOX`).
   - `BOOT_STAGE_TIMELINE` bleibt Leaf-Lock; parallele Teilphasen erhalten eindeutige, monotone
     Start-/End-Stempel oder separate Diagnostik-Zähler (`nvme_init_ms`, `usb_init_ms`, `drv_verify_ms`,
     `util_bg_done_ms`).
3. **`VT-d`-Domänen- & PCI-Isolation:** `usb-drv.elf` (`Dom 2`) und `storage-drv.elf` (`Dom 3`) operieren auf
   disjunkten PCI-BDFs, disjunkten `DeviceMmio`-BARs und getrennten Second-Level-Page-Tables;
   `PCI_BUS`-Zugriffe bleiben per `IrqSpinLock` serialisiert.
4. **Audio-Handoff & Splash-Pumping:** Während `BSP` auf parallele Worker wartet, füttert die Wait-Schleife
   weiterhin `AudioOutput::pump()` und gedrosselt (~80 Hz) `BootScreenRenderer::tick()` (kein Audio-Underrun
   auf `A1181`–`A1502`).
5. **Stack- & ISA-Grenzen:** Jeder AP-Worker läuft auf seinem eigenen `16-KiB`-AP-Stack (+ `4-KiB`-Guard-Page
   + `IST1`-Guard, `[TD-33]`), hält alle Einzelframes `<= 2.048 B` (`check-stack-sizes.py`) und wahrt `0`
   AVX/SSE4.1/`lzcnt`/`tzcnt` auf `A1181`.
6. **Deterministisches Utility-Lookup (Hebel 3b):** Tippt der Nutzer einen Befehl, dessen Utility-ELF noch im
   Hintergrund verifiziert wird, wartet `CommandRegistry` kurz auf den Abschluss des Hintergrund-Jobs statt
   fälschlich `"unknown command"` zu melden; `Tab`-Completion und `help` zeigen den Live-Stand sauber an.

---

## 5. Empfohlene Umsetzungsreihenfolge (Inkrementell & risikoarm)

1. **Phase 1 — Parallele Ed25519-Verifikation der 4 Boot-Module (Hebel 2):** Kleinster Eingriff, rein
   CPU-gebunden, kein Hardware-I/O-Risiko, sofort messbar auf `-smp 2` / `-smp 4`.
2. **Phase 2 — `AHCI`/`NVMe` ‖ `USB-Enumeration` + `OP_BLK_REBIND_USB` (Hebel 1):** Größter Einzelgewinn auf
   echter Hardware (insb. `A1502` / `A1425`), nutzt vorhandene `VT-d`-Domänen `2` & `3` sowie
   `OP_BLK_REBIND_USB`.
3. **Phase 3 — Verschränkte `xHCI`/`EHCI`-Controller-Init (Hebel 4):** Zeitverschränkte
   Port-/Hub-Reset-State-Machine in `usb-drv` bei garantierter `EHCI -> OHCI`-Barriere auf `A1181`.
4. **Phase 4 — Utility-I/O-‖-CPU-Pipeline & Hintergrund-Discovery (Hebel 3):** Synchrones `coreutils.elf` +
   parallele/hintergründige Verifikation der 7 weiteren Utilities nach HUD-Start inkl. deterministischem
   Lookup-Wait.

---

## 6. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests & Clippy (`make test && make clippy`):**
  - Unit-Tests für den lockfreien Parallel-Verify-Job-Dispatcher (inkl. `1`-CPU-Fallback und
    Fehlersignatur-Ablehnung), den `OP_BLK_REBIND_USB`-Merge (keine doppelten Disk-IDs) sowie das
    deterministische Warten auf Hintergrund-Utilities in `CommandRegistry`.
- **Stack-, ISA- & Treiber-Isolations-Gates (`make kernels-release`):**
  - `python3 scripts/check-stack-sizes.py` (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`).
  - `python3 scripts/check-driver-isolation.py --strict` (`0` Ring-0-HAL-Symbole).
- **QEMU/OVMF-Smoke-Matrix (`make test-qemu-smoke`):**
  - Alle Topologien (`-smp 1`, `-smp 2`, `-smp 4,cores=2,threads=2`, `5G` High-RAM, `a1502_vtd` `intel-iommu`,
    `a1181` `core2duo`) bestehen ohne Race, Deadlock oder Audio-Underrun.
- **Echte MacBook-Hardware (`A1181`, `A1278`, `A1425`, `A1502`):**
  - Vorher/Nachher-Vergleich per `bootchart` (und künftig `[UX-12]`-`*-kernel.log`) dokumentiert in
    [`docs/audio-benchmarks.md`](../audio-benchmarks.md).
