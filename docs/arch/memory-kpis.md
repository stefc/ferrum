# ϜerrumΩΣ – Memory-Management-KPIs & Technische Architektur (Stand M12)

Dieses Dokument erklärt alle Kennzahlen (KPIs) und Sicherheitsmechanismen der Speicherverwaltung in
**ϜerrumΩΣ** (`crates/kernel/src/mm/`), wie sie im HUD-Telemetrie-Footer sowie über die signierten
Ring-3-Utilities (`mem`, `heap`, `heap --bench` in
[`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs)
und `ptwalk` in [`crates/hwutils/src/main.rs`](../../crates/hwutils/src/main.rs) über das `SysinfoGateway`)
ausgegeben werden.

---

## 1. Gesamtübersicht: Speicherarchitektur (M12 / Phase B)

Die Speicherverwaltung (`crates/kernel/src/mm/`) arbeitet komplett ohne externe Fremd-Crates (`#![no_std]`
+ `alloc`) in drei aufeinander aufbauenden Schichten — ergänzt um 3-Stufen-UEFI-Reclaim,
  Ring-0-Intel-`VT-d`-DMA-Isolation
sowie Live-Stack-Sentinels:

![Speicherarchitektur (Stand M12 / Phase B)](../../assets/memory-architecture.png)

```mermaid
flowchart TD
    UEFI["UEFI Physical Memory Map &amp; 3-Stufen-Reclaim (reclaim.rs)<br/>Typ 7 Boot · Typ 9 ACPI · Stufe A Typ 1 · Stufe B Typ 2+4 Post-Audio"]
    EX["Permanente Ausschlüsse (MAX_EXCLUSIONS=24)<br/>&lt;1 MiB, Kernel-ELF, BootInfo v8, Backbuffer, BootModules, Typ 3 &amp; 5/6"]

    UEFI --> BUDDY
    EX -.->|"ausgespart"| BUDDY

    subgraph L1["Schicht 1: Physischer Frame-Allocator (buddy.rs)"]
        BUDDY["Zoned Binary Buddy Allocator<br/>Orders O0..O12 (4 KiB .. 16 MiB) · Double-Free-Guards"]
        Z1["ZoneDma32 (&lt; 4 GiB)<br/>32-Bit-DMA, Root-CR3, DmaPool"]
        Z2["ZoneNormal (&gt;= 4 GiB .. 64 GiB)<br/>SLUB, Page-Tables, Retina-Puffer, User"]
        BUDDY --> Z1
        BUDDY --> Z2
    end

    subgraph L2A["Schicht 2a: Intel VT-d &amp; DMA (vtd.rs)"]
        VTD["Ring-0-VT-d-Domänen 1..4 (DMAR)<br/>RMRR 1:1 · GSTS.IRES · ECAP.C clflush<br/>A1181-Bypass · BME=0→IOTLB→Free"]
    end

    subgraph L2B["Schicht 2b: 4-Level-Paging &amp; W^X (paging.rs)"]
        PAGING["Higher-Half (PML4[511]) + Direct Physmap (PML4[256])<br/>Ring-3 User (PML4[0..255]) + KERNEL_EFI_PML4 (rwx=0)"]
        HUGE["2-MiB HugePages (RAM WB, FB PAT-WC PA4)<br/>4-KiB Pages (Kernel/User W^X, MMIO UC, Guards)"]
        TLB["CR0.WP · NXE · SMEP/SMAP · PCID/INVPCID<br/>Lazy-CR3 + VEC_IPI_TLB (0x32)"]
        PAGING --> HUGE
        PAGING --> TLB
    end

    subgraph L3["Schicht 3: Gehärteter SLUB-Heap &amp; Stacks (slub.rs, stack_probe.rs)"]
        ALLOC["#[global_allocator] (Box, Vec, String)"]
        SLUB["SLUB Fast-Path (&lt;= 2048 B)<br/>11 Klassen · 128-B Header · 512-Bit Bitmap · Freelist-XOR"]
        LARGE["Direct-Buddy (&gt; 2048 B)<br/>2^order Seiten bis O12 (16 MiB)"]
        STACK["16-KiB BSP/AP + 32-KiB IST1 Guards<br/>Sentinel 0xAA55_AA55_AA55_AA55"]
        ALLOC -->|"size &lt;= 2048 B"| SLUB
        ALLOC -->|"size &gt; 2048 B"| LARGE
    end

    Z1 -->|"ZoneDma32-Frames &amp; SL-PTs"| VTD
    Z2 -->|"4-KiB-Frames (PML4..PT, User)"| PAGING
    Z2 -->|"Order-0 (4 KiB) / Order-2 (16 KiB) Slabs"| SLUB
    Z2 -->|"2^order Seiten (bis O12)"| LARGE
```

### Zuordnung der Subsysteme & Befehle

| Bereich / Befehl | Schicht | Quelldatei |
| :--- | :--- | :--- |
| `BUDDY`, `ZONES`, `O0..O12` (`mem`) | Physischer Frame-Allocator | [`crates/kernel/src/mm/buddy.rs`](../../crates/kernel/src/mm/buddy.rs) |
| `reclaim` (ACPI / Stufe A / Stufe B) | 3-Stufen-UEFI-Reclaim | [`crates/kernel/src/mm/reclaim.rs`](../../crates/kernel/src/mm/reclaim.rs) |
| `CR3/MMU`, `PAGING`, `ptwalk` | 4-Level-Higher-Half-Paging & `W^X` | [`crates/kernel/src/mm/paging.rs`](../../crates/kernel/src/mm/paging.rs) |
| `VTD` / `DMAR` / `DmaPool` | Intel-`VT-d`-DMA-Domänen (`Phase B`) | [`crates/kernel/src/mm/vtd.rs`](../../crates/kernel/src/mm/vtd.rs) |
| `SLUB`, `OPS/HIT`, `LATENCY` (`heap`) | Gehärteter Kernel-Heap | [`crates/kernel/src/mm/slub.rs`](../../crates/kernel/src/mm/slub.rs) |
| `stack` High-Watermark (`mem`) | `BSP`/`AP`/`IST1`-Stack-Guards & Sentinels | [`crates/kernel/src/mm/stack_probe.rs`](../../crates/kernel/src/mm/stack_probe.rs) |

---

## 2. Physischer Frame-Allocator (`BUDDY`, `ZONES` & 3-Stufen-Reclaim)

Der **Zoned Binary Buddy Allocator** ([`crates/kernel/src/mm/buddy.rs`](../../crates/kernel/src/mm/buddy.rs))
verwaltet freien physischen RAM in 4-KiB-Frames (`PAGE_SIZE = 4096`) über **`13` Order-Buckets (`O0..O12`,
`MAX_ORDER = 12` → `4 KiB .. 16 MiB` zusammenhängend**, erforderlich z. B. für Retina-Sprite-Planes).

### Zonen & Kennzahlen (`mem` / `mem --top`)

- **`BUDDY <free> / <total> MiB (<free_pg> pg)`:** Aktuell verfügbare physische Seiten im Buddy
  (`256 × 4 KiB = 1 MiB`) gegenüber dem insgesamt verwalteten RAM (`dma32_total_pages + normal_total_pages`).
- **`ZONES DMA32 <X> MiB | NORM <Y> MiB`:**
  - **`ZoneDma32` (`< 4 GiB`, `0x0001_0000 .. 0xFFFF_FFFF`):** Exakt teilbar durch `1 << MAX_ORDER`
    (`16 MiB`). Reserviert für 32-Bit-PCI-DMA (`xHCI`/`EHCI`/`OHCI`/`AHCI`/`NVMe`/`HDA`), Root-`PML4`
    (`CR3 < 4 GiB` für das 32-Bit-AP-Trampolin auf `8/16-GiB`-MacBooks), Ring-3-`DmaPool`/`DmaMem` sowie als
    Fallback auf Systemen mit `<= 4 GiB` RAM.
  - **`ZoneNormal` (`>= 4 GiB .. 64 GiB`):** Auf `8/16-GiB`-MacBooks (`A1278`, `A1425`, `A1502`) bevorzugt
    für SLUB-Slabs, Direct-Buddy-Puffer, Seitentabellen, User-Space-ELFs und `SharedMem`
    (`ZonePolicy::NormalPreferred`).
- **3-Stufen-UEFI-Reclaim ([`crates/kernel/src/mm/reclaim.rs`](../../crates/kernel/src/mm/reclaim.rs)):**
  1. **Boot-Start:** Übernahme von `EfiConventionalMemory` (Typ `7`).
  2. **ACPI-Reclaim (`M5`):** Rückführung von `EfiACPIReclaimMemory` (Typ `9`) direkt nach dem ACPI-Parse.
  3. **Stufe A (`RECLAIM_MASK_STAGE_A`):** Frühe Rückführung von `EfiLoaderCode` (Typ `1`).
     **Apple-EFI-Invariante:** `EfiBootServicesCode` (Typ `3`) bleibt dauerhaft reserviert (`R+X` in
     `KERNEL_EFI_PML4`), weil Apple-EFI (insbesondere nach Start über den grafischen `Alt`-Startup-Manager)
     Runtime-Hooks für `GetVariable`/`SetVariable` in Typ-`3`-Seiten belässt.
  4. **Stufe B (`RECLAIM_MASK_STAGE_B`):** Rückführung von `EfiLoaderData` (Typ `2`) und
     `EfiBootServicesData` (Typ `4`) erst **nach** dem Ende des One-Shot-Boot-Chimes (`SD_CTL.RUN == 0`), da
     auf Broadwell (`A1502`) aktive `EFI_PCI_IO_PROTOCOL`-HDA-DMA-Puffer in Typ `4` liegen.
- **`[ORDERS] O0=.. O1=.. ... O12=..` & `splits`/`merges`:**
  - `O0` = `4 KiB`, `O1` = `8 KiB`, …, `O9` = `2 MiB`, `O10` = `4 MiB`, `O11` = `8 MiB`, `O12` = `16 MiB`.
  - **XOR-Coalescing in $O(1)$:** Beim Freigeben von `(pfn, order)` prüft `free_order()` per
    `assert!(!self.bitmap_get(pfn))` auf Double-Frees und verschmilzt mit `buddy_pfn = pfn ^ (1 << order)`,
    sofern der Partner in derselben Zone liegt, sein Bitmap-Bit gesetzt ist und sein 16-Byte-`FreeBlockHeader`
    (`magic = 0xB0DD`, `zone`, `order`) übereinstimmt.
- **Stack-High-Watermark (`stack_probe.rs`):** `mem` meldet live die maximale Belegung und den freien
  Headroom bis zur ungemappten `4-KiB`-Guard-Page für den `16-KiB`-`BSP`-Stack, den `32-KiB`-`IST1`-Stack
  und alle Online-AP-Stacks (`AP1..AP7`) über den Sentinel `0xAA55_AA55_AA55_AA55`.

### Physisches Zonen-Layout

```text
Physischer Adressraum (0 .. MAXPHYADDR, max. 64 GiB verwaltet)
+-----------------------+-----------------------------------+---------------------------------------+
| 0x0000_0000           | 0x0001_0000 (64 KiB)              | 0x1_0000_0000 (4 GiB)                 |
| .. 0x0000_FFFF        | .. 0xFFFF_FFFF                    | .. 64 GiB (MAX_MANAGED_PHYS_DEFAULT)  |
+-----------------------+-----------------------------------+---------------------------------------+
| Geschützt             | ZoneDma32 (ZoneId = 0)            | ZoneNormal (ZoneId = 1)               |
| (Null-Page, IVT,      | 32-Bit-DMA, Root-CR3 (< 4 GiB),   | Bevorzugt für SLUB, Page-Tables,      |
|  BIOS/EBDA, < 1 MiB)  | DmaPool/VT-d, Fallback <= 4 GiB   | User-Space & Retina-Puffer (bis 16M)  |
+-----------------------+-----------------------------------+---------------------------------------+
```

---

## 3. Virtueller Speicher, Higher-Half-Paging, `W^X` & `VT-d`

Das 4-Level-Paging ([`crates/kernel/src/mm/paging.rs`](../../crates/kernel/src/mm/paging.rs)) betreibt den
Kernel seit M11 im **Higher-Half** mit getrennter **Direct Physical Map**, isolierten
**Ring-3-User-Adressräumen**
und einer separaten **`KERNEL_EFI_PML4`** für UEFI-NVRAM-Aufrufe ohne `SetVirtualAddressMap()`.

![4-Level-Paging, Higher-Half & W^X-Schutz (Stand M12)](../../assets/memory-paging.png)

```mermaid
flowchart LR
    CR3["CR3 (&lt; 4 GiB)<br/>PCID[11:0] · NOFLUSH[63]"] --> PML4["PML4 (Bits 47..39)<br/>0..255 User/EFI | 256 Physmap | 511 Kernel"]
    PML4 --> PDPT["PDPT<br/>(Bits 38..30)"]
    PDPT --> PD["PD<br/>(Bits 29..21)"]
    PD -->|"PS = 1 (Bit 7)<br/>PAT = Bit 12"| P2M["2-MiB HugePage<br/>(Physmap RAM WB / FB PAT-WC PA4)"]
    PD -->|"PS = 0"| PT["PT<br/>(Bits 20..12)"]
    PT -->|"PAT = Bit 7"| P4K["4-KiB Page<br/>(Kernel/User W^X, Guards, MMIO UC PA3)"]
```

### Virtueller Adressraum (`PML4[0..511]`) & Sicherheitsinvarianten

| Bereich | Virtuelle Adresse / Index | Rechte & Zweck |
| :--- | :--- | :--- |
| **Lower-Half Ring 3** | `PML4[0..255]` (`< 0x0000_8000_0000_0000`) | Pro-Prozess-Adressraum (`PTE_USER`): `0x0` Null-Guard, Ed25519-ELF (`.text` `R+X+U` RO-shared, `.rodata` `R+NX+U`, `.data`/Stack `RW+NX+U` + Guard), RO-`ClockPage`, `DeviceMmio` (`UC`/`WC`, kein Buddy-Free) & `DmaMem` (`ZoneDma32`) |
| **`KERNEL_EFI_PML4`** | `PML4[0..255]` (temporär im Guard) | 2-Pass-1:1-UEFI-Mapping für `EfiRuntimeCallGuard` (`GetVariable`/`SetVariable`); `EfiRuntimeServicesCode` (Typ `5`) & `EfiBootServicesCode` (Typ `3`) strikt **`R+X`** (`rwx_pages == 0`) |
| **Direct Physical Map** | `PML4[256]` (`0xFFFF_8000_0000_0000 + phys`) | `0..512 GiB` linear (Supervisor-Only, `NX`): RAM als `2-MiB`-HugePages (`WB`, `PA0`), GOP-Framebuffer als **`PAT-WC` (`PA4 = 0x01`)**, MMIO-BARs `4-KiB`-granular als **`UC` (`PA3 = 0x00`)** |
| **Higher-Half Kernel** | `PML4[511]` (`0xFFFF_FFFF_8000_0000`) | `4-KiB`-granular (`W^X`): `.text` `R+X+G`, `.rodata` `R+NX+G`, `.data/.bss` `RW+NX`, ungemappte `4-KiB`-Guard-Pages vor `16-KiB`-`BSP`/`AP`-Stacks & `32-KiB`-`IST1`-Stacks, temporäres `R+X`-SIPI-Trampolin `0x8000` |

### CPU-Schutzbits, `IA32_PAT`, TLB-Shootdown & Intel `VT-d`

- **`MAXPHYADDR` & `W^X`:** Über `CPUID.80000008H` ermittelt (`36` Bit auf `A1181`/`A1278`/`A1425`, `39` Bit
  auf `A1502`); alle Bits `MAXPHYADDR..51` werden auf `0` maskiert (`#PF RSVD`-Schutz). `CR0.WP` + `EFER.NXE`
  sind immer aktiv; `PagingStats::rwx_pages == 0` gilt sowohl für `KERNEL_MASTER_PML4` als auch für
  `KERNEL_EFI_PML4`.
- **`IA32_PAT` (`MSR 0x277 = 0x0007_0501_0007_0406`):** `PA0 = WB (06)`, `PA3 = UC (00)`, `PA4 = WC (01)` —
  pro logischem CPU-Thread (`BSP` und `AP1..AP7`) identisch gesetzt. `PA4 = WC` überschreibt den
  Apple-EFI-`MTRR=UC`
  des GOP-Framebuffers effektiv zu Write-Combining.
- **`SMEP`/`SMAP`, `PCID`/`INVPCID` & Lazy-`CR3`:** CPUID-geprüft (`A1181`: Legacy-`CR3`; `A1278`/`A1425`:
  `PCID + NOFLUSH`; `A1502`/`A1708`: `+ INVPCID`). Im Idle-Pfad bleibt `active_mm_cr3` aktiv (spart
  Komplett-TLB-Flushes); `reap_process` sendet `VEC_IPI_TLB (0x32)` gezielt an betroffene SMT-Threads.
- **Ring-0-Intel-`VT-d`-Domänen ([`crates/kernel/src/mm/vtd.rs`](../../crates/kernel/src/mm/vtd.rs)):**
  Isoliert
  ab M12 Ring-3-Treiber-DMA (`VTD_DOMAIN_KERNEL = 1`, `USB = 2`, `STORAGE = 3`, `AUDIO = 4`) über
  Second-Level-Page-Tables (`3-Level 39b` / `4-Level 48b`), übernimmt `DMAR`-`RMRR`-Bereiche vor `SRTP`,
  erhält `GSTS.IRES` bei jedem `GCMD`-Write (`& 0x96FF_FFFF`), flusht bei `ECAP.C == 0` per `clflush + mfence`
  und fällt auf `A1181` ohne `DMAR` sauber auf `BypassDirectDma32` zurück.

---

## 4. Gehärteter Kernel-Heap (`SLUB`, `OPS/HIT`, `LATENCY`)

Der Kernel-Heap ([`crates/kernel/src/mm/slub.rs`](../../crates/kernel/src/mm/slub.rs)) implementiert Rusts
`#[global_allocator]` nach Linux-SLUB-Vorbild mit **11 festen Größenklassen**
(`8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048 B`), einem **`128-B`-`SlabPageHeader` (2 Cachelines)**
samt `512`-Bit-Double-Free-Bitmap und XOR-obfuskierter Freelist.

![Gehärteter SLUB-Heap & Direct-Buddy-Fluss (Stand M12)](../../assets/memory-slub-flow.png)

```mermaid
flowchart LR
    REQ["GlobalAlloc::alloc(layout)"] --> CHK{"size &lt;= 2048 B<br/>&amp;&amp; align passend?"}
    CHK -->|"Ja (SLUB Fast-Path)"| CLS["Klasse 0..10 (8..2048 B)"]
    CLS --> PART{"Partial-Slab<br/>hat freien Slot?"}
    PART -->|"Ja: O(1)"| POP["free_head poppen (XOR-Dekod.)<br/>bitmap_set · 0 B Objekt-Header"]
    PART -->|"Nein"| NEW["Neuer Slab vom Buddy<br/>O0 (4 KiB) / O2 (16 KiB)<br/>128-B Header + XOR-Freelist"]
    NEW --> POP
    CHK -->|"Nein (Direct-Buddy)"| BIG["Buddy::alloc_order(order &lt;= 12)<br/>2^order × 4 KiB bis 16 MiB (Physmap)"]
```

### Byte-genaues Slab-Layout (`128 B` Header = 2 Cachelines, `align(64)`)

```text
Aufbau einer SLUB-Slab-Seite (Order 0 = 4 KiB für 8..512 B; Order 2 = 16 KiB für 1024/2048 B)
+-------------------------------+-------------------------------+---------------------------------------+
| Offset 0 .. 63 (Cacheline 0)  | Offset 64 .. 127 (Cacheline 1)| Offset first_slot_offset .. Slab-Ende |
+-------------------------------+-------------------------------+---------------------------------------+
| SlabPageHeader (align 64)     | in_use_bitmap: [u64; 8]       | [ Slot 0 ] [ Slot 1 ] ... [ Slot N-1 ]|
|  - magic: 0x51AB_F322         |  - 512-Bit Belegungs-Bitmap   |                                       |
|  - class_idx, order, partial  |  - 1 Bit pro Objekt-Slot      | Frei: next ^ secret ^ swap_bytes(slot)|
|  - in_use / capacity (u16)    |  - max. 496 Slots (8-B-Kl.)   | Belegt: 100 % Nutzdaten, 0 B Header!  |
|  - free_head, next/prev_part. |  - O(1) Double-Free-Schutz    | first_slot_offset: 128 B / class_size |
+-------------------------------+-------------------------------+---------------------------------------+
```

### Kennzahlen, Security-Hardening & `alloc_zeroed`-Invariante

- **`SLUB <used> / <res> KiB (pk <peak> KiB)` & `OPS/HIT`:** Aktuell belegte Bytes, reservierte
  Slab-/Buddy-Bytes,
  Spitzenwert (`peak`) sowie SLUB-Fast-Path-Trefferquote (`slub_fast_hits * 100 / alloc_count`).
- **`LATENCY <cyc> cyc (~<ns> ns) | frag <pct>%`:** Geglätteter EMA (`(7 * avg_alt + cyc) / 8`, `RDTSC`)
  und interne Slab-Fragmentierung (`0%` bei `slub_used_bytes == 0`).
- **Hardening (M6+):**
  - `freelist_secret` wird in `mm::init()` aus CPUID-geprüftem `RDRAND` / `RDTSC` gemischt und per
    `next ^ secret ^ slot_ptr.swap_bytes()` auf alle freien Slots angewendet.
  - `dealloc()` validiert Slab-Magic, Slot-Grenzen/Alignment sowie `assert!(bitmap_test(slot_idx))` in $O(1)$,
    nullt bei aktivem Feature `heap-zero-on-free` und gibt leere Slabs mit 1-Slab-Hysterese an den Buddy
    zurück.
- **`alloc_zeroed`-Niche-Regel:** Große Kernel-Container (`KernelRuntimeState`, `PerCpuRunQueue`, `AcpiInfo`)
  werden direkt via `alloc_zeroed` + In-Place-Init angelegt (schont den `16-KiB`-Kernel-Stack); jedes
  Enum-/`Option<Enum>`-Feld wird dabei explizit initialisiert, damit `0x00` nicht als `Some(Variante0)`
  dekodiert wird.

---

## 5. Praxis-Details: UEFI-Memory-Map, DMA-Zonen & Buddy-Interna

### 5.1 UEFI-Memory-Map & die 16 `EFI_MEMORY_TYPE`-Kategorien (Stand M12)

| Typ | `EFI_MEMORY_TYPE` | Umgang in ϜerrumΩΣ (Stand M12) |
| :---: | :--- | :--- |
| `0` | `EfiReservedMemoryType` | Dauerhaft ausgespart |
| `1` | `EfiLoaderCode` | In **Stufe A** (`mm::reclaim_boot_code_memory`) früh an den Buddy zurückgeführt |
| `2` | `EfiLoaderData` | In **Stufe B** nach Audio-Stopp zurückgeführt (geschützte Handoff-/BootModule-Regionen ausgenommen) |
| `3` | `EfiBootServicesCode` | **Permanent reserviert** (`R+NX` in Physmap, `R+X` in `KERNEL_EFI_PML4`) für Apple-EFI-`Alt`-Boot-Hooks |
| `4` | `EfiBootServicesData` | In **Stufe B** erst nach `SD_CTL.RUN == 0` zurückgeführt (schützt `A1502`-VT-d-Audio-DMA) |
| `5` | `EfiRuntimeServicesCode` | Dauerhaft ausgespart, strikt **`R+X`** in `KERNEL_EFI_PML4` (`rwx_pages == 0`) |
| `6` | `EfiRuntimeServicesData` | Dauerhaft ausgespart (`RW+NX` in `KERNEL_EFI_PML4`) |
| **`7`** | **`EfiConventionalMemory`** | **Direkt beim Boot in den Zoned Binary Buddy Allocator übernommen** |
| `8` | `EfiUnusableMemory` | Ignoriert (defekter RAM) |
| `9` | `EfiACPIReclaimMemory` | Nach dem ACPI-Parse per `mm::reclaim_acpi_memory()` an den Buddy zurückgeführt |
| `10` | `EfiACPIMemoryNVS` | Dauerhaft ausgespart |
| `11` / `12` | `EfiMemoryMappedIO` / `PortSpace` | Kein RAM; `4-KiB`-granular als **`UC + NX`** (`PA3`) gemappt |
| `13`–`15` | `EfiPalCode`, `Persistent`, `Unaccepted` | Ausgespart / auf x86_64-MacBooks nicht relevant |

### 5.2 Interne Datenstrukturen des Buddy Allocators

1. **Intrusiver `FreeBlockHeader` (`16 Bytes`):** Liegt direkt in den ersten 16 Bytes jedes freien RAM-Blocks
   (`prev_pfn`, `next_pfn`, `order`, `zone`, `magic = 0xB0DD`) für $O(1)$-Merge ohne Extra-RAM.
2. **Zonen-Listenköpfe (`ZoneState`):** Statisches Array `free_heads: [u32; 13]` (`O0..O12`,
   `4 KiB .. 16 MiB`)
   pro Zone (`ZoneDma32`, `ZoneNormal`).
3. **State-Bitmap (`1 Bit pro 4-KiB-PFN`):** Kompaktes Bit-Array (~512 KiB bei 16 GiB RAM) für $O(1)$-Prüfung
   des XOR-Partners (`pfn ^ (1 << order)`) und Double-Free-Erkennung.
4. **Synchronisation (`IrqSpinLock`):** Schützt den globalen Buddy gemäß dokumentierter Lock-Hierarchie
   (`KernelLockRank::BuddyAlloc`).

### 5.3 Daten-Handoff vom Bootloader an den Kernel (`BootInfo` ABI v8)

Über `BootInfo` (`400 B`, Cross-Bitness `i686`/`x86_64`) reicht `ferrum-boot` neben Memory-Map, GOP-,
Audio- und NVRAM-Handoff seit M12 auch die vorgeladenen Ring-3-Treiber-ELFs (`\EFI\FERRUM\DRV\*.elf` via
`BootModuleTable` in `EfiLoaderData < 4 GiB`) an den Kernel weiter. Alle dauerhaft benötigten Handoff-Regionen
werden in `mm::reclaim::collect_exclusions` (`MAX_EXCLUSIONS = 24`) vor Stufe-B-Reclaim geschützt.

---

## 6. Gerenderte Blueprint-Diagramme (`assets/`)

Alle drei Architektur- und Ablaufdiagramme liegen als hochauflösende, monochrome technische Blueprints im
Punktraster-Stil (`#f7f7f5`) im Repository und sind oben direkt eingebunden:

- Gesamt-Speicherarchitektur (Stand M12 / Phase B):
  [`../assets/memory-architecture.png`](../../assets/memory-architecture.png)
- 4-Level-Paging, Higher-Half, `KERNEL_EFI_PML4` & `W^X`:
  [`../assets/memory-paging.png`](../../assets/memory-paging.png)
- Gehärteter SLUB-Heap (`128-B`-Header, 512-Bit-Bitmap, XOR) & Direct-Buddy:
  [`../assets/memory-slub-flow.png`](../../assets/memory-slub-flow.png)

---

## 7. Weiterführende Referenzen (English Wikipedia)

| Konzept in ϜerrumΩΣ | Englischer Wikipedia-Artikel |
| :--- | :--- |
| **Zoned Binary Buddy Allocator** (`BUDDY`, `splits`/`merges`, `O0..O12`) | [Buddy memory allocation](https://en.wikipedia.org/wiki/Buddy_memory_allocation) |
| **ZoneDma32 (`< 4 GiB`)**, Intel **`VT-d`** & IOMMU | [Direct memory access (DMA)](https://en.wikipedia.org/wiki/Direct_memory_access) & [IOMMU](https://en.wikipedia.org/wiki/Input%E2%80%93output_memory_management_unit) |
| **4-Level-Paging (`CR3`, PML4/PDPT/PD/PT)** & **PCID** | [Memory paging](https://en.wikipedia.org/wiki/Memory_paging) & [Translation lookaside buffer (TLB)](https://en.wikipedia.org/wiki/Translation_lookaside_buffer) |
| **2-MiB-HugePages & TLB-Entlastung** | [Page (computer memory) – Huge pages](https://en.wikipedia.org/wiki/Page_(computer_memory)#Multiple_page_sizes) |
| **`IA32_PAT` & Framebuffer Write-Combining (`PAT-WC` vs. `UC`)** | [Page attribute table (PAT)](https://en.wikipedia.org/wiki/Page_attribute_table) & [Write-combining](https://en.wikipedia.org/wiki/Write-combining) |
| **`W^X` (`EFER.NXE` / `CR0.WP`), `SMEP`/`SMAP`** | [W^X](https://en.wikipedia.org/wiki/W%5EX) & [NX bit](https://en.wikipedia.org/wiki/NX_bit) |
| **SLUB-Kernel-Heap (`SLUB`, `O(1) hit`, `frag`)** | [Slab allocation](https://en.wikipedia.org/wiki/Slab_allocation) & [SLUB (software)](https://en.wikipedia.org/wiki/SLUB_(software)) |
| **Latenzmessung (`RDTSC`) & EMA-Glättung** | [Time Stamp Counter (TSC)](https://en.wikipedia.org/wiki/Time_Stamp_Counter) & [Exponential smoothing](https://en.wikipedia.org/wiki/Exponential_smoothing) |
