# M8 – Phase 5: PCIe-NVMe-SSD-Treiber (`storage-nvme` — `A1502`, vorbereitet für `A1708`, QEMU `nvme`)

**Master-Plan:** [`M8.md`](M8.md) · **Vorherige Phase:**
[`M8-phase-4-sata-ahci-ssd.md`](M8-phase-4-sata-ahci-ssd.md) · **Nächste Phase:**
[`M8-phase-6-kernel-block-hud-qemu.md`](M8-phase-6-kernel-block-hud-qemu.md)  
**Ziel-Release:** `v0.8.0` · **Cargo-Feature:** `ferrum-hal-storage/nvme` (aktiv in `target-a1502`,
vorbereitet für `target-a1708`; **`0 Bytes` in `target-a1181` / `target-a1278` / `target-a1425`!**)

---

## 1. Zielsetzung & Motivation

Ab dem **`A1502` (`MacBookPro11,1` / `12,1`, Late 2013 – Early 2015)** und dem späteren **`A1708`
(`MacBookPro13,1` / `14,1`)** verwendet Apple keine SATA-Schnittstelle mehr, sondern bindet die SSD direkt per
**PCIe x2/x4** an (`Class 0x01 / Subclass 0x08 / ProgIF 0x02`, NVM Express 1.0–1.4):

- **`A1502` (`MacBookPro12,1`):** Moderne M.2-NVMe-SSDs über 12+16-Pin-Sintech-Adapter (z. B. Samsung 970
  EVO/980, WD Black, Crucial, Lexar) sowie Apple/Samsung-NVMe-Blades (`144D:A802` / `A804`), angebunden hinter
  einem Intel-PCIe-Root-Port auf `Bus 03` oder `Bus 04` (über Phase 1 `MCFG`-ECAM voll abgedeckt!).
- **`A1708` *(Ausblick / kompatibel ausgelegt)*:** Apple/Samsung OEM NVMe (`144D:A804`) bzw. Apple `S3X` NVMe
  (`106B:2003`) oder M.2-NVMe-Adapter.
- **QEMU `q35`:** `-device nvme` (`1B36:0010`) hinter PCIe-Root-Port (`ioh3420`) sowohl mit `512 B` als auch
  mit `4096 B` (`4Kn`) Sektorgröße.

Gemäß den Projektvorgaben enthält `kernel.a1502` ausschließlich `storage-nvme` + `storage-usb` (**`0 Bytes`
alter SATA/AHCI-Code**), während `kernel.a1181`/`a1278`/`a1425` **`0 Bytes` NVMe-Code** enthalten.

---

## 2. Kritische NVMe-Datenblatt- & Apple-Quirk-Invarianten (`ferrum-hardware-bringup`)

> [!CAUTION]
> **1. Zwingender `CC.EN = 0` → `CSTS.RDY == 0`-Reset vor dem Setzen der Admin-Queues!**
> Da Apple-EFI und OVMF von NVMe booten können, steht der Controller nach `ExitBootServices()` häufig auf
> **`CC.EN == 1` und `CSTS.RDY == 1`**, wobei `ASQ`/`ACQ` noch in UEFI-BootServices-Speicher zeigen!
> - Laut NVMe-Spec §7.6.1 sind Schreibzugriffe auf `AQA`, `ASQ` und `ACQ` bei `CC.EN == 1` **undefiniert /
>   werden ignoriert**.
> - **Pflicht-Sequenz:**
>   1. Ist `CC.EN != 0` oder `CSTS.RDY != 0`: `CC` mit `EN = 0` schreiben und warten, bis **`CSTS.RDY == 0`**
>      (Timeout `max(2000 ms, CAP.TO * 500 ms)`, währenddessen `on_wait()` für `AudioOutput::pump` +
>      `BootScreenRenderer::tick` aufrufen!).
>   2. `AQA`, `ASQ` (`64-Bit`) und `ACQ` (`64-Bit`) programmieren.
>   3. `CC = (4 << 20 /* IOCQES=16B */) | (6 << 16 /* IOSQES=64B */) | (mps << 7) | (0 << 4 /* CSS=NVM */) | 1 /* EN */`
>      schreiben und auf **`CSTS.RDY == 1`** (bzw. sofortigen Fehlerabbruch bei `CSTS.CFS == 1`) warten.

> [!WARNING]
> **2. Dynamisches Doorbell-Stride (`CAP.DSTRD`) & Host-Page-Size (`CAP.MPSMIN`):**
> - **Niemals feste `4-Byte`-Doorbell-Abstände hardcoden!** Der Byte-Offset einer Queue-Doorbell in `BAR0`
>   lautet zwingend:
>   - Submission Queue `qid` Tail Doorbell: `0x1000 + (2 * qid) * (4 << dstrd)`
>   - Completion Queue `qid` Head Doorbell: `0x1000 + (2 * qid + 1) * (4 << dstrd)`
>   *(Speziell Apple-NVMe-Controller nutzen teilweise `DSTRD > 0`!)*
> - `CAP.MPSMIN` (`Bits 51:48`) gibt die minimale unterstützte Speicherseitengröße `2^(12 + MPSMIN)` an. Für
>   `4-KiB`-Seiten (`MPSMIN == 0`) setzen wir `CC.MPS = 0`; falls ein Controller `MPSMIN > 0` verlangen sollte
>   (z. B. `8 KiB` / `16 KiB` bei späteren Apple-ANS-Varianten), prüft der Treiber dies explizit statt blind
>   mit falschen PRP-Offsets zu starten.

> [!IMPORTANT]
> **3. `64-Byte`-Cacheline-Trennung der Queues, `PRP1`/`PRP2`-Alignment & Apple-NVMe-Quirks:**
> - **Eigene `4-KiB`-DMA-Seiten pro Queue:** `ASQ` (`32 × 64 B = 2 KiB`), `ACQ` (`32 × 16 B = 512 B`), `IOSQ1`
>   (`32 × 64 B = 2 KiB`) und `IOCQ1` (`32 × 16 B = 512 B`) liegen auf **vier getrennten `4-KiB`-DMA-Seiten**
>   (`#[repr(C, align(64))]` für `NvmeSqEntry`). Damit berührt ein CPU-Write/`clflush` in einer Submission
>   Queue niemals die Cachelines der vom Controller beschriebenen Completion Queue (Schutz des
>   **Phase-Tag-Bits `P`** in `DW3 Bit 16`!).
> - **`PRP1` / `PRP2` / `PRP-List`:** Unser Treiber nutzt ein dediziertes, `4-KiB`-page-aligned
>   DMA-Transferfenster (`64 KiB` = `16 × 4-KiB`-Seiten) plus eine dedizierte `4-KiB`-`PRP-List`-Seite
>   (`512 × u64`):
>   - Transfer `<= 4 KiB` (`1` Page): `PRP1 = page[0]`, `PRP2 = 0`.
>   - Transfer `== 8 KiB` (`2` Pages): `PRP1 = page[0]`, `PRP2 = page[1]` (**direkte Page-Adresse, noch keine
>     Liste!**).
>   - Transfer `12..=64 KiB` (`3..=16` Pages): `PRP1 = page[0]`, **`PRP2 = prp_list_phys`** mit
>     `prp_list[0..N-1] = page[1..N]`!
> - **Apple-/M.2-Quirk-Sicherheit (`drivers/nvme/host/pci.c`):** Genau **1 I/O-Queue-Paar (`QID = 1`)**,
>   Single-Vector `MSI-X`/`MSI` (mit direktem CQ-Phase-Bit-Fastpath) und serialisierte In-Flight-Kommandos
>   (`QDepth = 1`). Das erfüllt `NVME_QUIRK_SINGLE_VECTOR | NVME_QUIRK_QDEPTH_ONE` für Apple
>   `106B:2001`/`2003` automatisch und ist auch auf jedem Standard-M.2-Controller (Samsung/WD/Phison/Crucial)
>   maximal robust.

---

## 3. NVMe-Initialisierungs- & I/O-Pipeline

```mermaid
flowchart TD
    BAR0["PCI Class 01:08:02 (oder Apple 106B:2001/2003)\nBAR0 (Mem64 >= 16 KiB) + MSE | BME + D0"] --> RESET["Controller-Reset\nCC.EN = 0 -> Warten auf CSTS.RDY == 0\n(Timeout aus CAP.TO * 500 ms)"]
    RESET --> ADMIN["Admin Queue Setup (QID 0, Tiefe 32)\nAQA = 0x001F_001F, ASQ, ACQ\nCC.EN = 1 -> Warten auf CSTS.RDY == 1"]
    ADMIN --> IDENT["Admin Commands:\n1. IDENTIFY CONTROLLER (CNS=0x01 -> Model, Serial, MDTS, NN)\n2. IDENTIFY NAMESPACE (NSID=1..NN, CNS=0x00 -> NSZE, LBADS 512B/4Kn)\n3. CREATE I/O CQ (QID=1, PC=1, Size=32)\n4. CREATE I/O SQ (QID=1, CQID=1, PC=1, Size=32)"]
    IDENT --> IO["BlockDevice (NvmeNamespace)\nNVM READ (0x02) | NVM WRITE (0x01) | NVM FLUSH (0x00)\nPRP1 / PRP2 / PRP-List (bis 64 KiB pro Cmd, gekappt auf MDTS)\nDoorbell(0x1000 + idx * (4 << DSTRD)) + CQ Phase-Tag-Poll"]
```

---

## 4. Detaillierte Änderungen nach Dateien (`crates/hal-storage/src/nvme/`)

### 4.1 Register, `DSTRD`-Doorbells & Queue-Einträge (`nvme/{regs.rs,queue.rs,prp.rs}`)

#### [NEW] `crates/hal-storage/src/nvme/regs.rs`
- BAR0-Register (`CAP = 0x00` [64-Bit], `VS = 0x08`, `INTMS = 0x0C`, `INTMC = 0x10`, `CC = 0x14`,
  `CSTS = 0x1C`, `AQA = 0x24`, `ASQ = 0x28` [64-Bit], `ACQ = 0x30` [64-Bit]).
- Reine `const fn`-Helfer mit Unit-Tests:
  - `pub const fn doorbell_sq_tail_offset(qid: u16, dstrd: u8) -> usize`
    (`0x1000 + ((qid as usize) * 2) * (4usize << dstrd)`)
  - `pub const fn doorbell_cq_head_offset(qid: u16, dstrd: u8) -> usize`
    (`0x1000 + ((qid as usize) * 2 + 1) * (4usize << dstrd)`)
  - `pub const fn decode_cap_timeout_ms(cap: u64) -> u64` (`(((cap >> 24) & 0xFF).max(4)) * 500`)
  - `pub const fn decode_mdts_max_bytes(mdts: u8, mps_shift: u8) -> usize` (kappt Transfergröße sicher auf
    `(1 << mdts) * (1 << mps_shift)` bzw. `64 KiB`).

#### [NEW] `crates/hal-storage/src/nvme/queue.rs`
- `#[repr(C, align(64))] pub struct NvmeSqEntry` (`64 Bytes`: `cdw0` [Opcode, Flags, CID], `nsid`, `cdw2`,
  `cdw3`, `mptr`, `prp1`, `prp2`, `cdw10..=cdw15`) + `const`-Size-Assert (`== 64`).
- `#[repr(C)] pub struct NvmeCqEntry` (`16 Bytes`: `dw0`, `dw1`, `sq_head_sq_id`, `cid_phase_status`) +
  `const`-Size-Assert (`== 16`).
  - `phase(&self) -> bool` (`(self.cid_phase_status & (1 << 16)) != 0`)
  - `status_code(&self) -> u16` (`(self.cid_phase_status >> 17) as u16`)
- `NvmeQueuePair` verwaltet `sq_tail`, `cq_head`, `cq_expected_phase: bool` (startet bei `true`, kippt exakt
  beim Wraparound `cq_head: size - 1 -> 0`!) und `next_cid: u16`.

#### [NEW] `crates/hal-storage/src/nvme/prp.rs`
- `pub fn build_prp_for_pages(page_addrs: &[u64], num_pages: usize, prp_list_phys: u64, prp_list_out: &mut [u64]) -> Result<(u64, u64), StorageError>`:
  - Prüft `4-KiB`-Alignment aller Seiten (`(addr & 0xFFF) == 0`) und erzeugt deterministisch `(prp1, 0)` für
    `1` Seite, `(prp1, page[1])` für `2` Seiten und `(prp1, prp_list_phys)` für `3..=16` Seiten.

---

### 4.2 Controller-Bring-up & `BlockDevice`-Implementierung (`nvme/mod.rs`)

#### [NEW] `crates/hal-storage/src/nvme/mod.rs`
- Erkennt sowohl Standard-NVMe-Controller (`class == 0x01 && subclass == 0x08 && prog_if == 0x02`) als auch
  explizite Apple-NVMe-PCI-IDs (`106B:2001`, `106B:2002`, `106B:2003`, falls Subclass/ProgIF abweicht).
- `NvmeNamespaceDrive` implementiert `BlockDevice`:
  - `read_blocks`: Chunking in `<= max_transfer_blocks` (`<= 64 KiB` und `<= MDTS`), `NVM READ (0x02)`
    (`cdw10 = lba as u32`, `cdw11 = (lba >> 32) as u32`, `cdw12 = (blocks - 1) as u32`), Kopie aus dem
    `4-KiB`-aligned DMA-Fenster in `buf`.
  - `write_blocks`: Kopie in das DMA-Fenster, `clflush` / `mfence`, `NVM WRITE (0x01)`.
  - `flush`: `NVM FLUSH (0x00)` auf `nsid`.
  - Friert bei jedem Admin- oder I/O-Fehler sofort `FirstStorageError` (`step`, `csts`, `(sct << 8) | sc`)
    ein.

---

## 5. Verifikation & Abnahmekriterien (Phase 5)

1. **Host-Unit-Tests (`cargo test -p ferrum-hal-storage --no-default-features --features nvme`):**
   - `nvme::regs::tests::computes_doorbell_offsets_for_dstrd_0_1_2`: Prüft `DSTRD = 0` (`stride 4 B` →
     `IOSQ1 = 0x1008`, `IOCQ1 = 0x100C`), `DSTRD = 1` (`stride 8 B` → `0x1010`/`0x1018`) und `DSTRD = 2`
     (`stride 16 B`).
   - `nvme::prp::tests::builds_single_dual_and_list_prps_and_rejects_unaligned`: Prüft `4 KiB` (`PRP2 == 0`),
     `8 KiB` (`PRP2 == page[1]`), `16 KiB` (`PRP2 == list_phys`, `list[0..3] == page[1..4]`) sowie Fehler bei
     `0x1004`.
   - `nvme::queue::tests::toggles_expected_cq_phase_bit_exactly_on_ring_wrap`: Simuliert `65` Completions über
     einen `32`-Einträge-Ring (`2` Wraps: `true -> false -> true`).
   - `nvme::tests::parses_identify_controller_and_namespace_512b_and_4kn`: Prüft Extraktion von
     ASCII-Model/Serial, `MDTS`-Kappung sowie `FLBAS -> LBAF[idx].LBADS = 9 (512 B)` und `12 (4096 B)`.
2. **Feature-Isolation:**
   - Kompiliert warnungsfrei unter `--features nvme`; in `kernel.a1181`, `kernel.a1278` und `kernel.a1425`
     wird **`0` NVMe-Code** übersetzt.
