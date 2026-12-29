# M8 – Phase 6: Kernel-`BlockSubsystem`, Auto-GPT-Scan, On-Screen-Anzeige, `[BLK-ERR]`-Flight-Recorder, Shell & Multi-Target-QEMU-Rig

**Master-Plan:** [`M8.md`](M8.md) · **Vorherige Phase:**
[`M8-phase-5-pcie-nvme-ssd.md`](M8-phase-5-pcie-nvme-ssd.md)  
**Ziel-Release:** `v0.8.0` · **Voraussetzungen:** Phasen 1–5 abgeschlossen

---

## 1. Zielsetzung & Motivation

Phase 6 führt alle Bausteine aus den Phasen 1–5 im Bare-Metal-Kernel zusammen, macht erkannte Festplatten,
USB-Sticks und deren GPT-Partitionen **sofort beim Boot auf dem Bildschirm sichtbar** (ohne serielle Konsole
und selbst ohne Tastatureingabe!) und stellt eine reproduzierbare **Multi-Target-QEMU-Testumgebung** bereit,
die sowohl die SATA-Kernels (`a1278`, `a1181`) als auch den reinen NVMe-Kernel (`a1502`) lokal mit echten
DMA-Reads und abgesicherten DMA-Writes verifiziert.

---

## 2. Kritische Integrations-, Diagnose- & Stack-Invarianten

> [!CAUTION]
> **1. Niemals gegen echte Host- oder MacBook-Systemplatten schreiben!**
> - `scripts/run-qemu.sh` legt seine Test-Laufwerke ausschließlich als temporäre Dateien unter
>   `/tmp/ferrum-qemu-*.raw` an (oder im Build-Verzeichnis `target/qemu-disks/*.raw`, niemals `/dev/*`!).
> - Beim Kernel-Boot führt `drivers::storage::init_all` **ausschließlich Leseoperationen**
>   (`IDENTIFY`/`INQUIRY` + GPT/MBR-Scan) durch.
> - `blk test-write <ziel>` schreibt ein verifizierbares `CRC32`-Testmuster in einen Sektor innerhalb einer
>   freigegebenen `FERRUM-TEST`-Partition, flusht den Geräte-Cache, liest den Sektor in einen genullten
>   DMA-Puffer zurück, prüft die Prüfsumme und stellt anschließend den ursprünglichen Sektorinhalt wieder her.
>   Auf `AppleApfs`, `AppleHfsPlus`, `EfiSystem` und nicht-entsperrten internen SSDs bricht der Befehl sofort
>   vor jedem Hardware-Zugriff mit `[BLK] REFUSED: target is write-protected (system/internal volume)` ab.

> [!WARNING]
> **2. On-Screen „Flight-Recorder“ ohne `COM1` (`ferrum-hardware-bringup` §3):**
> Da MacBooks keinen seriellen Port haben und `boot.log` bei `ExitBootServices()` endet, gelten zwei feste
> Anzeigeregeln:
> 1. **Automatische Partitionen-Übersicht im „Forge Glass“-Konsolenband beim Boot:** Jedes erkannte Laufwerk
>    (`sata0`, `nvme0n1`, `usb0`, …) gibt beim Start automatisch eine übersichtliche Zeile inkl. seiner
>    erkannten GPT-/MBR-Partitionen ins sichtbare HUD-Konsolenband aus — damit ist das Milestone-8-Ziel
>    (*„Partitionen der Platte werden erkannt und angezeigt“*) auf jedem MacBook sofort nach dem Slide-In
>    sichtbar!
> 2. **Ungekürzte `120`-Zeichen-`[BLK-ERR]`-Zeile bei Fehlern:** Wurde im PCI-Baum ein unterstützter
>    Storage-Controller (`AHCI` bzw. `NVMe`) oder am USB-Bus ein Mass-Storage-Stick gefunden, dessen
>    Initialisierung oder GPT-Read scheiterte, gibt `render_panel_once` am Ende automatisch den eingefrorenen
>    `FirstStorageError` ungekürzt (~120 Zeichen, inkl. BDF/USB-Route, `step`, `raw_status` und `raw_detail`)
>    aus.
> - *Zusatz-Hinweis für `A1502`:* Falls in einem `A1502` (`target-a1502`, gebaut ohne `storage-ahci`) im
>   PCI-Scan statt einer NVMe-SSD (`01:08:02`) eine alte Apple-PCIe-AHCI-Blade (`01:06:01`, z. B. `144D:A801`)
>   entdeckt werden sollte, gibt der Kernel eine klare Info-Zeile
>   `[BLK] note: PCIe-AHCI 144D:A801 detected (kernel.a1502 built with storage-nvme only)` aus — kein stilles
>   Rätselraten!

> [!IMPORTANT]
> **3. `16-KiB`-Stack-Disziplin & `alloc_zeroed`-Niche-Schutz:**
> - `BlockSubsystem` wird wie `UsbSubsystem` und `InputSubsystem` per `alloc_zeroed` direkt im Heap angelegt;
>   alle `Option<...>`- und Enum-Felder (`FirstStorageError`, `UnlockedTestWindow`, `PartitionScheme`) werden
>   explizit per `ptr::write(None)` initialisiert!
> - Alle Init- und Shell-Funktionen (`drivers::storage::init_all`, `cmd_lsblk`, `cmd_gpt`, `cmd_blk`) erhalten
>   `#[inline(never)]`, sodass `kernel_main <= 1.536 B` und jede Funktion `<= 2.048 B` bleibt.

---

## 3. Gesamt-Integration im Kernel (`drivers/storage.rs` → HUD & Shell)

```mermaid
flowchart TD
    PCI["rt.pci_devs + rt.pci_bus (Phase 1)"] --> STOR["drivers::storage::init_all (Heap BlockSubsystem)"]
    USB["rt.usb (enumerierte USB-Geräte)"] --> STOR

    STOR -->|"cfg(storage-ahci)"| AHCI["AhciDiskPort -> GuardedBlockDevice ('sata0..N', RO-SYS)"]
    STOR -->|"cfg(storage-nvme)"| NVME["NvmeNamespaceDrive -> GuardedBlockDevice ('nvme0n1', RO-SYS)"]
    STOR -->|"cfg(storage-usb)"| UBOT["UsbBotDrive (&mut rt.usb) -> GuardedBlockDevice ('usb0..N', RO)"]

    AHCI --> GPT["gpt::read_partitions (512 B / 4Kn, 100 % Read-Only)"]
    NVME --> GPT
    UBOT --> GPT

    GPT --> HUD["Forge Glass HUD:\n- PCI Card: AHCI/NVMe grün + IRQ-Mode\n- USB Card: [MSC]-Badge für USB-Sticks\n- Konsolenband: [BLK]-Partitionsliste + [BLK-ERR]-Flight-Recorder"]
    GPT --> SH["Diagnose-Shell:\n- lsblk (disks)\n- gpt <dev>\n- blk read <dev|part> <lba> [n]\n- blk unlock-test / blk test-write"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Kernel-Storage-Orchestrierung (`crates/kernel/src/drivers/{mod.rs,storage.rs,usb.rs}`)

#### [NEW] `crates/kernel/src/drivers/storage.rs`
- Verwaltet alle erkannten Laufwerke (`Vec<RegisteredBlockDisk>`) mit stabilen Gerätenamen:
  - `nvme0n1` (`#[cfg(feature = "target-a1502")]` / `storage-nvme`)
  - `sata0`, `sata1`
    (`#[cfg(any(feature = "target-a1181", feature = "target-a1278", feature = "target-a1425"))]` /
    `storage-ahci`)
  - `usb0`, `usb1`, … (`storage-usb`, verknüpft über `(controller_idx, dev_addr, UsbBulkPairHandle)` mit
    `rt.usb`, sodass USB-Sticks auch bei `usb --rescan` sauber neu gebunden bzw. abgeräumt werden!).
- Jedes `RegisteredBlockDisk` hält:
  - `name: [u8; 12]`, `bdf_or_route`, `info: BlockDeviceInfo`, `partitions: GptDiskLayout`,
    `write_mode: WriteGuardState`, `unlocked_test_range: Option<(u64, u64)>`.
- Während `drivers::storage::init_all` wird derselbe `pump_audio`-Callback wie bei `drivers::usb::init_all`
  übergeben, sodass Boot-Sound und `80-Hz`-Bootscreen-Fortschritt ruckelfrei weiterlaufen.

---

### 4.2 HUD-Darstellung & Shell-Befehle (`crates/kernel/src/{runtime.rs,hud_loop.rs}`, `graphics/{diag.rs,shell_cmd.rs}`)

#### [MODIFY] [`crates/kernel/src/graphics/diag.rs`](../../crates/kernel/src/graphics/diag.rs)
- **`PCIe / PCI FABRIC`-Card:** Gebundene Storage-Controller (`01:06:01` unter `storage-ahci`, `01:08:02`
  unter `storage-nvme`) werden analog zu aktiven USB-Controllern in `ok_rgb` hervorgehoben und bei der
  Anzeige-Priorität (`pci_display_priority`) direkt nach GPU/Audio/USB ganz oben einsortiert (damit sie auf
  Systemen mit vielen PCI-Bridges niemals unter `+N more` verschwinden!).
- **`USB CONTROLLERS & DEVICES`-Card:** Gebundene USB-Sticks erhalten das Badge **`[MSC]`** neben `[KBD]`.

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs)
- Ergänzt vier neue Befehle (inkl. `help`-Übersicht):
  1. **`lsblk`** (Alias `disks`):
     ```text
     NAME       TRAN       SECT     SIZE   MODE     MODEL / PARTITIONS
     nvme0n1    PCIe-NVMe  4096   500.1G   RO-SYS   Samsung SSD 970 EVO [04:00.0]
       +-p1     EFI-SYS    4096   200.0M   RO-PROT  LBA 6..51205 'EFI'
       +-p2     Apple-APFS 4096   499.9G   RO-PROT  LBA 51206..122096640 'Macintosh HD'
     usb0       USB-BOT     512    14.9G   RO       SanDisk Ultra [HC0 P3->A2 SS]
       +-p1     EFI-SYS     512    64.0M   RO-PROT  LBA 2048..133119 'FERRUMOS'
       +-p2     FerrumTest  512    16.0M   RO-TEST  LBA 133120..165887 'FERRUM-TEST'
     ```
  2. **`gpt <dev>`:** Zeigt Protective-MBR-Status, Primary-/Backup-Header-LBAs, Disk-GUID, CRC32-Validierung
     (`OK` / `BACKUP-FALLBACK`) sowie alle Partitionen mit Start-/End-LBA, Größe, Typ-GUID und Label.
  3. **`blk read <dev|part> <rel_lba> [count]`:** Liest `1..=4` Sektoren per echtem DMA-Transfer und gibt die
     ersten `256 B` als kompakten Hex+ASCII-Dump samt `CRC32` des gesamten gelesenen Puffers aus.
  4. **`blk unlock-test <part>` & `blk test-write <part> [rel_lba]`:** Schaltet ausschließlich eine
     `FerrumTest`-Partition (oder ein explizites externes Test-USB-Medium ohne System-GUIDs) frei und führt
     den zerstörungsfreien **Read-Save → Write-Pattern → Flush → Zero-Buffer → Read-Verify → Restore →
     Flush**-DMA-Zyklus inkl. Latenzmessung in `µs` aus.

---

### 4.3 Multi-Target-QEMU-Rig (`scripts/run-qemu.sh` + GPT-Test-Image-Generator)

#### [MODIFY] [`scripts/run-qemu.sh`](../../scripts/run-qemu.sh)
- Neuer optionaler Helfer `scripts/make-qemu-test-disks.py` (reines Python 3 Standardbibliothek, `0`
  Root-/sudo-Rechte!), der in `target/qemu-disks/` (bzw. `/tmp/`) deterministische `16-MiB`-GPT-Test-Images
  (`512 B` und `4096 B` `4Kn`) mit **3 Partitionen** (`p1 EFI System`, `p2 Apple APFS` [Dummy zur Verifikation
  des Schreibschutzes!], `p3 FERRUM-TEST` [mit bekanntem Magic-Header zur Read- & Write-Verifikation!])
  erzeugt.
- Neue Umgebungsvariable **`QEMU_TARGET`** in `scripts/run-qemu.sh`:
  - **`QEMU_TARGET=a1278` (Default):** Startet mit
    `-smbios type=1,manufacturer=Apple Inc.,product=MacBookPro9,2` (`ferrum-boot` lädt **`kernel.a1278`**),
    hängt ein GPT-Image an den `q35` `ICH9 SATA AHCI`, einen USB-3.0-Stick an `qemu-xhci`
    (`bus=xhci.0,port=3`) und einen High-Speed-USB-2.0-Stick direkt an `ich9-usb-ehci1` (`bus=ehci.0,port=2`).
  - **`QEMU_TARGET=a1502`:** Startet mit `-smbios type=1,manufacturer=Apple Inc.,product=MacBookPro12,1`
    (`ferrum-boot` lädt **`kernel.a1502`**, `0 B` SATA!), erzeugt eine PCIe-Root-Port-Kette auf **`Bus 04`**
    (`ioh3420`) mit `-device nvme,serial=FERRUMNVME01,drive=nvme0` (wahlweise `QEMU_NVME_BS=512` oder `4096`)
    sowie einen USB-3.0-Stick an `qemu-xhci`.
  - **`QEMU_TARGET=a1181`:** Startet mit
    `-cpu core2duo -smbios type=1,manufacturer=Apple Inc.,product=MacBook5,2` (`ferrum-boot` lädt
    **`kernel.a1181`**), `ICH9 SATA AHCI` + `EHCI` `usb-storage`.

---

## 5. Verifikation & Abnahmekriterien (Phase 6 & Gesamt-M8)

1. **Alle Build-, Lint-, Stack- & ISA-Gates:**
   - `make check`, `make test`, `make clippy`, `make image-release` (`check-stack-sizes.py` grün: alle
     Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`).
   - Symbol-Check (`llvm-nm` / `llvm-objdump`):
     - `kernel.a1181`, `kernel.a1278`, `kernel.a1425` enthalten **`0` `nvme`-Symbole**.
     - `kernel.a1502` enthält **`0` `ahci`-Symbole**.
     - `BOOTIA32.EFI` und `kernel.a1181` enthalten **`0` AVX/VEX/SSE4.1-Instruktionen**.
2. **Automatisierter QEMU/OVMF-End-to-End-Test über alle 3 Profile (`a1278`, `a1502` `512B` & `4Kn`,
   `a1181`):**
   - Prüft per Serial-Log + QMP `screendump`, dass Partitionen automatisch im „Forge Glass“-HUD erscheinen,
     `lsblk`, `gpt`, `blk read` exakte Werte liefern, `blk test-write` auf `p2 (Apple APFS)` hart geblockt
     wird (`WriteProtected`) und auf `p3 (FERRUM-TEST)` nach `blk unlock-test` mit `CRC32 OK` besteht.
3. **Echte MacBook-Hardware-Verifikation (`FERRUMOS`-USB-Stick):**
   - Boot auf `A1181`, `A1278`, `A1425` (`SATA AHCI` + `USB`) und `A1502` (`PCIe NVMe` + `USB`) mit rein
     lesender Erkennung und On-Screen-Anzeige der Partitionen des Boot-Sticks und der internen SSD (`0` Writes
     auf interne Platten!).
