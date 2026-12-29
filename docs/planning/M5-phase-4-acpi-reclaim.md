# M5 – Phase 4: Live-MMIO-Paging, `#![no_std]`-ACPI-Parser & `EfiACPIReclaimMemory`-Reclaim

**Master-Plan:** [`docs/planning/M5.md`](planning/M5.md) · **Vorherige Phase:**
[`docs/M5-phase-3-timezone-dst.md`](M5-phase-3-timezone-dst.md) ·
**Nächste Phase:** [`docs/M5-phase-5-apic-hpet-timer.md`](M5-phase-5-apic-hpet-timer.md) **Ziel-Release:**
`v0.6.0` · **Voraussetzungen:** Phasen 1–3
abgeschlossen

---

## 1. Zielsetzung & Motivation

Um in Milestone M5 den Local APIC, den I/O-APIC, den HPET-Zeitgeber sowie ACPI-basiertes Reboot/Poweroff auf
QEMU und allen vier MacBook-Generationen
(`A1181`, `A1278`, `A1425`, `A1502`) zuverlässig zu initialisieren, braucht der Kernel drei eng verzahnte
Bausteine:

1. **Dynamisches Live-Paging-Nachmapping (`mm::ensure_mapped_wb` & `mm::map_mmio_uc`):** Weder OVMF noch Apple
   EFI tragen alle Chipsatz-MMIO-Bereiche
   (`0xFEC0_0000` I/O-APIC, `0xFED0_0000` HPET, `0xFEE0_0000` Local APIC) oder hohe `XSDT`-Tabellen lückenlos
   in die UEFI-Memory-Map ein. Unter
   unseren eigenen 4-Level-Seitentabellen aus M4 müssen solche physischen Adressen vor dem ersten Zugriff
   dynamisch nachgemappt werden.
2. **Eigener zero-copy `#![no_std]`-ACPI-Parser (`crates/kernel/src/arch/acpi.rs`, 0 externe Crates):** Liest
   `RSDP` (v1 & v2+), `XSDT` / `RSDT`,
   `MADT`, `FADT` (inkl. `DSDT`-`\_S5_`-Scan für Shutdown), `HPET` und `MCFG` (Vorarbeit für PCIe-ECAM in
   Milestone M6) streng prüfsummen- und
   bounds-validiert aus und überführt alle Fakten in einen kopierten `AcpiInfo`-Snapshot.
3. **Sicheres Reclaim von `EfiACPIReclaimMemory` ([`docs/backlog-plan.md` §4](../docs/backlog-plan.md)):**
   Unmittelbar nachdem `AcpiInfo` als
   selbstständiger Wert im Kernel-RAM liegt (keine offenen Pointer in die Firmware-Tabellen!), werden die
   bisher zurückgehaltenen
   `EfiACPIReclaimMemory`-Seiten (UEFI-Typ `9`) unter Beachtung aller Handoff-Exclusions dem `BuddyAllocator`
   zugeführt.

---

## 2. Sicherheits- & Architektur-Leitplanken

> [!CAUTION]
> **Lock-Reihenfolge beim Live-Paging-Nachmapping (`Deadlock-Freiheit`):** Wenn
> `PageTableBuilder::from_existing` beim Splitten einer 2-MiB-HugePage
> oder beim Anlegen einer neuen `PD`/`PT` einen 4-KiB-Seitenrahmen benötigt, ruft sein Closure den
> `BuddyAllocator` auf.
> - **Strikte Lock-Ordnung:** Immer zuerst `let mut buddy = BUDDY_ALLOC.lock();` und danach
>   `let mut pstats = PAGING_STATS.lock();` (identisch zu
>   `kpi_snapshot()`!). Niemals umgekehrt sperren!
> - Da `mm::init()` den gesamten konventionellen RAM (`Typ 7`) bereits `1:1` (`virt == phys`) als `RW+NX+WB`
>   gemappt hat, ist jeder neu aus `buddy`
>   bezogene Page-Table-Frame sofort über seine physische Adresse beschreibbar.

> [!IMPORTANT]
> **Unaligned-Sicherheit & 32-Bit-RSDT-Fallback (`A1181`):**
> - ACPI-Tabellen sind Byte-gepackt (`#[repr(C, packed)]`) und liegen auf beliebigen Byte-Offsets innerhalb
>   einer Seite. Alle Felder mehrerer Bytes
>   Breite müssen über `read_unaligned()` oder `from_le_bytes` gelesen werden (vermeidet UB/Alignment-Panics
>   in Rust!).
> - Auf älteren `A1181`-MacBooks (`MacBook2,1` / 32-Bit-EFI) kann `RSDP.revision == 0` sein (nur
>   32-Bit-`RsdtAddress`, keine `XsdtAddress`). Der
>   Parser
>   unterstützt beide Pfade gleichwertig.

> [!WARNING]
> **Schutz von `EfiACPIMemoryNVS` (Typ `10`) und `EfiBootServicesData` (Typ `4`):**
> - **Nur** `EfiACPIReclaimMemory` (UEFI-Typ **`9`**) darf nach dem Tabellen-Snapshot gereclaimt werden!
> - `EfiACPIMemoryNVS` (Typ **`10`**) gehört dauerhaft der Firmware (SMM / Runtime) und darf **niemals**
>   überschrieben oder dem Buddy-Allocator
>   übergeben werden.
> - `EfiBootServicesData` (Typ **`4`**) bleibt wegen aktiver Apple-EFI-/VT-d-Audio-DMA-Puffer auf `A1502`
>   weiterhin unberührt.

---

## 3. Ablaufdiagramm (Bootstep `ACPI & Reclaim`)

```mermaid
sequenceDiagram
    participant K as kernel_main
    participant MM as crates/kernel/src/mm
    participant ACPI as arch::acpi

    K->>ACPI: acpi::parse_tables(boot_info.rsdp_addr)
    ACPI->>MM: ensure_mapped_wb(rsdp_addr, 36)
    ACPI->>ACPI: Prüfe RSDP Signatur & Checksumme (v2 XSDT -> Fallback v1 RSDT)
    ACPI->>MM: ensure_mapped_wb(sdt_root, header_len + entries)
    loop Für jeden Tabellen-Zeiger in XSDT / RSDT
        ACPI->>MM: ensure_mapped_wb(tbl_phys, tbl_len)
        ACPI->>ACPI: Prüfe SDT-Checksumme == 0
        ACPI->>ACPI: Extrahiere MADT / FADT(+DSDT _S5_) / HPET / MCFG -> AcpiInfo (Copy)
    end
    ACPI-->>K: AcpiInfo (100% zeigerfreier Wert-Snapshot)
    K->>MM: mm::reclaim_acpi_memory(boot_info)
    MM->>MM: Filtere UEFI-Typ 9 gegen Handoff-Exclusions -> BuddyAllocator
    MM-->>K: ReclaimReport { pages, kib }
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Live-Paging & ACPI-Reclaim in `crates/kernel/src/mm/`

#### [MODIFY] [`crates/kernel/src/mm/paging.rs`](../crates/kernel/src/mm/paging.rs)
- Ergänzt `PageTableBuilder::from_existing`:
  ```rust
  impl<F: FnMut() -> Option<u64>> PageTableBuilder<F> {
      /// Öffnet eine bereits aktive 4-Level-Seitentabelle (`cr3_phys`) für Live-Nachmappings.
      pub fn from_existing(
          pml4_phys: u64,
          virt_base: usize,
          max_phys_bits: u8,
          alloc_frame: F,
      ) -> Self { ... }

      /// Prüft, ob eine 4-KiB-Seite bereits mit `PTE_PRESENT` (4K oder 2M) gemappt ist.
      pub fn is_page_mapped(&self, phys: u64) -> bool { ... }
  }
  ```
- Ergänzt `#[inline] pub fn invlpg_range(start: u64, len: u64)` (führt auf `x86_64` `invlpg [addr]` für jede
  betroffene 4-KiB-Seite aus; No-Op unter
  Host-Tests).

#### [MODIFY] [`crates/kernel/src/mm/buddy.rs`](../crates/kernel/src/mm/buddy.rs) & [`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs)
- Erweitert `BuddyStats` um `pub reclaimed_acpi_pages: u64`.
- Ergänzt auf `BuddyAllocator`:
  ```rust
  /// Führt nachträglich freigegebene physische Seiten (z. B. `EfiACPIReclaimMemory`)
  /// nach Ausschluss aller `exclusions` sicher den Zonen `Dma32`/`Normal` zu
  /// (nutzt bestehendes $O(1)$-Coalescing über `free_order(page_phys, 0)`).
  pub fn reclaim_region(&mut self, region: PhysRegion, exclusions: &[PhysRegion]) -> u64
  ```
  *(Wichtig: Prüft zusätzlich gegen `managed_top_pfn`, damit kein PFN außerhalb der initialisierten
  Buddy-State-Bitmap angefasst wird; Seiten oberhalb
  der initialen Bitmap werden sauber übersprungen!)*
- Lagert die Handoff-Exclusion-Sammlung aus `mm::init` in eine gemeinsame Hilfsfunktion
  `collect_handoff_exclusions(boot_info: &BootInfo, include_rsdp: bool)-> ([PhysRegion; 16], usize)` aus.
- Neue öffentliche API in `crates/kernel/src/mm/mod.rs`:
  - `pub fn ensure_mapped_wb(phys_start: u64, len: u64)-> bool`: Prüft über `is_page_mapped` jede 4-KiB-Seite
    im Intervall; fehlt eine Seite, wird sie
    als `PTE_PRESENT | PTE_WRITABLE | PTE_NX` (`CacheMode::Wb`) nachgemappt + `invlpg_range`.
  - `pub fn map_mmio_uc(phys_start: u64, len: u64)-> bool`: Erzwingt für alle 4-KiB-Seiten im Intervall
    `PTE_PRESENT | PTE_WRITABLE | PTE_NX` mit
    **`CacheMode::Uc`** (splittet ggf. ein vorhandenes 2-MiB-WB-Mapping automatisch über `ensure_pt_for_4k`!)
    + `invlpg_range`.
  - `pub fn reclaim_acpi_memory(boot_info: &BootInfo)-> u64`: Durchläuft alle UEFI-Memory-Map-Deskriptoren mit
    `mem_type == 9`
    (`EfiACPIReclaimMemory`), ruft `buddy.reclaim_region(reg, &exclusions)` (`include_rsdp = false`) auf,
    addiert die Seiten zu `reclaimed_acpi_pages`
    und gibt die Anzahl zurückgewonnener 4-KiB-Seiten zurück.

---

### 4.2 Zero-Copy `#![no_std]`-ACPI-Parser (`crates/kernel/src/arch/acpi.rs`)

#### [NEW] `crates/kernel/src/arch/acpi.rs`
Entkoppelt den Parser über einen Mapping-Callback `map_fn: impl FnMut(u64, u64)-> bool`, sodass **exakt
derselbe Parser** auf Bare-Metal (mit
`mm::ensure_mapped_wb`) und in Host-Unit-Tests (auf synthetischen Byte-Arrays im Prozessspeicher!) läuft.

1. **Datenstrukturen (`Copy`, `Default`, 0 Heap):**
   ```rust
   pub const MAX_ACPI_TABLES: usize = 24;
   pub const MAX_MADT_CPUS: usize = 16;
   pub const MAX_IOAPICS: usize = 4;
   pub const MAX_ISOS: usize = 16;
   pub const MAX_MCFG_SEGMENTS: usize = 4;

   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   pub enum AcpiAddrSpace {
       #[default]
       SystemMemory = 0,
       SystemIo = 1,
       Other(u8),
   }

   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   pub struct AcpiGenericAddr {
       pub space: AcpiAddrSpace,
       pub bit_width: u8,
       pub bit_offset: u8,
       pub access_size: u8,
       pub address: u64,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct MadtCpu {
       pub acpi_proc_id: u8,
       pub apic_id: u8,
       pub enabled: bool,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct MadtIoApic {
       pub id: u8,
       pub mmio_phys: u64,
       pub gsi_base: u32,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct MadtIso {
       pub bus: u8,
       pub source_irq: u8,
       pub gsi: u32,
       /// MPS INTI Flags: Bits 0..1 Polarity (`01`=ActiveHigh, `11`=ActiveLow),
       /// Bits 2..3 Trigger (`01`=Edge, `11`=Level).
       pub flags: u16,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct FadtInfo {
       pub present: bool,
       pub revision: u8,
       pub sci_irq: u16,
       pub pm1a_cnt_port: u32,
       pub pm1b_cnt_port: u32,
       pub pm_tmr_port: u32,
       pub pm_tmr_32bit: bool,
       pub reset_reg: Option<AcpiGenericAddr>,
       pub reset_value: u8,
       pub century_reg: u8,
       pub legacy_8042: bool,
       pub msi_supported: bool,
       /// Aus `DSDT` extrahierte `_S5_`-Sleep-Types für ACPI-Poweroff.
       pub s5_slp_typa: Option<u8>,
       pub s5_slp_typb: Option<u8>,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct HpetTableInfo {
       pub present: bool,
       pub mmio_phys: u64,
       pub comparator_count: u8,
       pub counter_64bit: bool,
       pub min_tick: u16,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct McfgSegment {
       pub ecam_phys: u64,
       pub segment: u16,
       pub start_bus: u8,
       pub end_bus: u8,
   }

   #[derive(Clone, Copy, Debug, Default)]
   pub struct AcpiInfo {
       pub valid: bool,
       pub rsdp_revision: u8,
       pub used_xsdt: bool,
       pub oem_id: [u8; 6],
       pub table_sigs: [[u8; 4]; MAX_ACPI_TABLES],
       pub table_count: usize,
       pub lapic_phys: u64,
       pub cpus: [MadtCpu; MAX_MADT_CPUS],
       pub cpu_count: usize,
       pub enabled_cpu_count: usize,
       pub ioapics: [MadtIoApic; MAX_IOAPICS],
       pub ioapic_count: usize,
       pub isos: [MadtIso; MAX_ISOS],
       pub iso_count: usize,
       pub nmi_lint: Option<(u8, u16)>,
       pub fadt: FadtInfo,
       pub hpet: HpetTableInfo,
       pub mcfg: [McfgSegment; MAX_MCFG_SEGMENTS],
       pub mcfg_count: usize,
   }
   ```

2. **Tabellen-Spezifika & `\_S5_`-Extraktion:**
   - **Checksummen-Helfer:** `pub fn verify_acpi_checksum(bytes: &[u8])-> bool`
     (`bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b)) == 0`).
   - **`MADT` (`"APIC"`):** Basisadresse `u32` bei Offset `36` (`0xFEE0_0000`), danach variable Records
     `(entry_type: u8, record_len: u8)` ab Offset
     `44` (Abbruchschutz bei `record_len < 2`!). Typ `0` (Local APIC), Typ `1` (I/O APIC), Typ `2` (ISO), Typ
     `4` (LAPIC NMI), Typ `5` (64-Bit LAPIC
     Override bei Offset `+4..+12` überschreibt `lapic_phys`).
   - **`FADT` (`"FACP"`):** Bevorzugt ab Revision `>= 2` und `length >= 244` die
     64-Bit-`X_PM1a_CNT_BLK`/`X_PM_TMR_BLK`/`X_DSDT`-Felder (sofern
     `address != 0`), sonst die klassischen 32-Bit-Felder (`PM1a_CNT_BLK` @ `64`, `PM1b_CNT_BLK` @ `68`,
     `PM_TMR_BLK` @ `76`, `FLAGS` @ `112` Bit 8 =
     `TMR_VAL_EXT` 32-Bit, `RESET_REG` @ `116..128` falls `FLAGS` Bit 10 `RESET_REG_SUP` gesetzt oder
     `length >= 129 && reset_reg.address != 0`,
     `RESET_VALUE` @ `128`).
   - **Kompakter AML-Byte-Scanner für `\_S5_` in `DSDT`
     (`extract_s5_sleep_types(dsdt: &[u8])-> Option<(u8, u8)>`):**
     - Sucht nach `[b'_', b'S', b'5', b'_']` (optional vorangestellt `0x08` `NameOp`, optional `b'\\'`).
     - Prüft dahinter `0x12` (`PackageOp`), überspringt `PkgLength` (`1..4` Bytes je nach oberen 2 Bits) +
       `NumElements` und liest die ersten beiden
       Integer-Elemente (`0x0A <u8>`, `0x0B <u16>`, `0x00` = `ZeroOp`, `0x01` = `OneOp`). Funktioniert
       zuverlässig auf QEMU Q35 (`SLP_TYPa = 5` →
       `0x604` / `PM1a_CNT`) und Intel-MacBooks!

#### [MODIFY] [`crates/kernel/src/arch/mod.rs`](../crates/kernel/src/arch/mod.rs)
- Bindet `pub mod acpi;` ein (ohne Bare-Metal-`cfg`-Gate auf dem Parser selbst, damit alle Unit-Tests auf dem
  Host laufen!).

---

## 5. Verifikationsplan für Phase 4

1. **Synthetische Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `arch::acpi::tests::parses_xsdt_madt_fadt_hpet_mcfg_and_s5`: Baut im Testspeicher einen vollständigen
     ACPI-2.0-Baum (`RSDP v2` → `XSDT` → `MADT`
     mit 4 CPUs, 1 IOAPIC, 2 ISOs + 64-Bit-LAPIC-Override, `FADT` mit Reset-Reg + `DSDT`-`\_S5_`-AML-Paket,
     `HPET`, `MCFG`) mit echten Prüfbytes und
     verifiziert alle Felder von `AcpiInfo`.
   - `arch::acpi::tests::falls_back_to_rsdt_v1_and_rejects_bad_checksum`: Prüft den 32-Bit-`RSDT`-Pfad
     (`A1181`-kompatibel) sowie die saubere
     Zurückweisung korrupter Tabellen ohne Out-of-Bounds-Zugriff.
   - `mm::paging::tests::live_map_mmio_uc_splits_2m_wb_page`: Baut eine 2-MiB-`WB`-HugePage, mappt mitten
     darin eine 4-KiB-Seite per `CacheMode::Uc`
     nach und verifiziert, dass genau diese Seite `PCD | PWT` trägt, während die Nachbarseiten `WB` bleiben.
   - `mm::buddy::tests::reclaim_region_respects_exclusions_and_bitmap_top`: Prüft, dass `reclaim_region`
     Exclusions exakt ausspart und freie
     Nachbarblöcke per Buddy-Coalescing verschmilzt.
2. **QEMU-Boot-Verifikation:**
   - Beim Booten erscheint ein neuer Log-Eintrag
     `[ACPI] rev=2 XSDT tables=N cpus=M ioapic=1 hpet=0xFED00000 mcfg=1 s5=Some(5) reclaimed=K KiB`.
   - Der `mem`-Befehl über `COM1` weist `reclaimed_acpi=... KiB` aus.
