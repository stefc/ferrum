# ϜerrumΩΣ – Memory-Management-KPIs & Technische Architektur

Dieses Dokument erklärt alle Kennzahlen (KPIs) der Speicherverwaltung in **ϜerrumΩΣ**, wie sie in der grafischen HUD-Split-Card (`MEMORY & LINUX-SLUB HEAP KPIs` sowie `CR3/MMU` in `crates/kernel/src/graphics/diag.rs`) und in der Diagnose-Shell (`mem`, `heap`, `heap --bench` in `crates/kernel/src/graphics/shell_cmd.rs`) angezeigt werden.

---

## 1. Gesamtübersicht: 3-stufige Speicherarchitektur

Die Speicherverwaltung (`crates/kernel/src/mm/`) arbeitet ohne externe Fremd-Crates in drei aufeinander aufbauenden Schichten:

```mermaid
flowchart TD
    UEFI["UEFI Physical Memory Map<br/>(nur Typ 7: EfiConventionalMemory)"]
    EX["Schutz-/Ausschlussbereiche<br/>(Kernel-ELF, BootInfo, Backbuffer, Audio-DMA, RSDP/SMBIOS)"]

    UEFI --> BUDDY
    EX -.->|"ausgespart"| BUDDY

    subgraph L1["Schicht 1: Physischer Frame-Allocator (buddy.rs)"]
        BUDDY["Zoned Binary Buddy Allocator<br/>Orders O0..O10 (4 KiB .. 4 MiB)"]
        Z1["ZoneDma32 (&lt; 4 GiB)<br/>32-Bit-PCI-DMA &amp; Fallback"]
        Z2["ZoneNormal (&gt;= 4 GiB)<br/>Heap, Page-Tables, Puffer"]
        BUDDY --> Z1
        BUDDY --> Z2
    end

    subgraph L2["Schicht 2: Virtueller Speicher &amp; Schutz (paging.rs)"]
        PAGING["4-Level-Paging (CR3)<br/>PML4 -&gt; PDPT -&gt; PD -&gt; PT"]
        HUGE["2-MiB-HugePages (RAM)<br/>4-KiB-Pages (Kernel W^X &amp; Guards)"]
        PAT["IA32_PAT PA4 = WC<br/>(GOP-Framebuffer)"]
        PAGING --> HUGE
        PAGING --> PAT
    end

    subgraph L3["Schicht 3: Kernel-Heap (slub.rs)"]
        ALLOC["#[global_allocator] (Box, Vec, String)"]
        SLUB["SLUB Fast-Path (&lt;= 2048 B)<br/>11 Größenklassen, O(1), 0 B Objekt-Header"]
        LARGE["Direct-Buddy-Pfad (&gt; 2048 B)<br/>2^order Seiten direkt aus Buddy"]
        ALLOC -->|"size &lt;= 2048 B"| SLUB
        ALLOC -->|"size &gt; 2048 B"| LARGE
    end

    Z2 -->|"4-KiB-Frames für Seitentabellen"| PAGING
    Z2 -->|"Order-0 (4 KiB) / Order-2 (16 KiB) Slabs"| SLUB
    Z2 -->|"2^order Seiten"| LARGE
```

### Zuordnung der HUD-Zeilen zu den Schichten

| HUD-Zeile | Card | Schicht | Quelldatei |
| :--- | :--- | :--- | :--- |
| `CR3/MMU` | Links (`HARDWARE & PROTECTION`) | 4-Level-Paging / MMU | `mm/paging.rs` |
| `BUDDY` | Rechts (`MEMORY & LINUX-SLUB`) | Physischer Frame-Allocator | `mm/buddy.rs` |
| `ZONES` | Rechts | Physische Speicherzonen | `mm/buddy.rs` |
| `PAGING` | Rechts | Seitentabellen & Framebuffer-Cache | `mm/paging.rs` |
| `SLUB` | Rechts | Kernel-Heap Auslastung | `mm/slub.rs` |
| `OPS/HIT` | Rechts | Allokations-Zähler & Fast-Path-Quote | `mm/slub.rs` |
| `LATENCY` | Rechts | `RDTSC`-Latenz & Fragmentierung | `mm/slub.rs`, `mm/mod.rs` |

---

## 2. Physischer Frame-Allocator (`BUDDY` & `ZONES`)

Der **Zoned Binary Buddy Allocator** (`crates/kernel/src/mm/buddy.rs`) verwaltet freien physischen RAM in 4-KiB-Frames (`PAGE_SIZE = 4096`).

### HUD-Angaben

- **`BUDDY   <free> / <total> MiB (<free_pg> pg)`**
  - `<free>`: Aktuell verfügbare physische Seiten im Buddy, umgerechnet in MiB (`pages / 256`, da `256 × 4 KiB = 1 MiB`).
  - `<total>`: Gesamter vom Buddy verwalteter RAM (`dma32_total_pages + normal_total_pages`).
  - `(<free_pg> pg)`: Exakte Anzahl freier 4-KiB-Seiten (Frames).
- **`ZONES   DMA32 <X> MiB | NORM <Y> MiB`**
  - `DMA32`: Freier physischer RAM unterhalb der **4-GiB-Grenze** (`0x0001_0000 .. 0x1_0000_0000`). Diese Zone ist für 32-Bit-PCI-DMA-Geräte reserviert und dient auf Systemen mit `<= 2 GiB` RAM (z. B. QEMU) als Fallback.
  - `NORM`: Freier physischer RAM ab **4 GiB** (`>= 0x1_0000_0000`). Wird auf 8-/16-GiB-MacBooks (`A1278`, `A1425`, `A1502`) bevorzugt für Kernel-Heap, Seitentabellen und große Puffer genutzt (`ZonePolicy::NormalPreferred`).

### Physisches Zonen-Layout

```text
Physischer Adressraum (0 .. MAXPHYADDR, max. 64 GiB verwaltet)
+-----------------------+-----------------------------------+---------------------------------------+
| 0x0000_0000           | 0x0001_0000 (64 KiB)              | 0x1_0000_0000 (4 GiB)                 |
| .. 0x0000_FFFF        | .. 0xFFFF_FFFF                    | .. 64 GiB (MAX_MANAGED_PHYS_DEFAULT)  |
+-----------------------+-----------------------------------+---------------------------------------+
| Geschützt             | ZoneDma32 (ZoneId = 0)            | ZoneNormal (ZoneId = 1)               |
| (Null-Page, IVT,      | 32-Bit-DMA-fähig                  | Bevorzugt für SLUB, Page-Tables,      |
|  BIOS/EBDA)           | Fallback bei <= 4 GiB RAM         | große Kernel-Puffer                   |
+-----------------------+-----------------------------------+---------------------------------------+
```

### Buddy-Orders, `splits`, `merges` & Shell-Befehl `mem`

In der Shell (`mem` / `mem --top`) werden zusätzlich ausgegeben:
- **`uefi_total`, `usable`, `bootsrv`, `desc`**: Rohwerte aus der UEFI-Memory-Map (`MemoryMapSummary`). Nur `EfiConventionalMemory` (Typ 7) geht in den Buddy; `EfiBootServicesData` (Typ 4) bleibt bewusst unangetastet, um Apple-EFI-/VT-d-Audio-DMA-Puffer (z. B. `A1502`) nicht zu überschreiben.
- **`bitmap=<N> KiB`**: Speicherbedarf der kompakten State-Bitmap (**1 Bit pro 4-KiB-PFN**). Ein Bit ist nur gesetzt, wenn die zugehörige Page Frame Number (PFN) der Kopf eines aktuell freien Buddy-Blocks ist.
- **`[ORDERS] O0=.. O1=.. ... O10=..`**: Anzahl freier Blöcke pro Zweierpotenz-Klasse (`2^order` Seiten):
  - `O0` = `4 KiB` (1 Seite), `O1` = `8 KiB` (2 Seiten), …, `O9` = `2 MiB` (512 Seiten), `O10` = `4 MiB` (1024 Seiten).
- **`splits` / `merges`**:
  - **Split**: Wenn für eine kleine Anfrage (z. B. `O0`) kein passender Block frei ist, wird ein größerer Block halbiert.
  - **Merge (Coalescing in $O(1)$)**: Beim Freigeben eines Blocks `(pfn, order)` wird der Partnerblock direkt per Bit-XOR bestimmt: `buddy_pfn = pfn ^ (1 << order)`. Liegt der Partner in derselben Zone, ist sein Bitmap-Bit gesetzt und stimmt sein 16-Byte-`FreeBlockHeader` (`magic = 0xB0DD`, `zone`, `order`) überein, werden beide sofort zu einem Block der Größe `order + 1` verschmolzen.

```text
Beispiel: Split & O(1)-Merge (XOR-Buddy)
  Order 2 (16 KiB):  [ PFN 0x100 .. 0x103 ]
                              |  Split
                     +--------+--------+
                     v                 v
  Order 1 (8 KiB): [ 0x100..0x101 ]  [ 0x102..0x103 ]   <-- buddy = 0x100 ^ (1<<1) = 0x102
                          |  Split
                     +----+----+
                     v         v
  Order 0 (4 KiB): [ 0x100 ] [ 0x101 ]                  <-- buddy = 0x100 ^ (1<<0) = 0x101
```

---

## 3. Virtueller Speicher & Schutz (`PAGING` & `CR3/MMU`)

Das 4-Level-Paging (`crates/kernel/src/mm/paging.rs`) ersetzt die Firmware-Seitentabellen durch eigene, gehärtete Tabellen (1:1-Identity-Mapping für RAM/MMIO).

### HUD-Angaben

- **`CR3/MMU  0x<cr3> (<bits>b PA)  W^X:ON|OFF`**
  - `0x<cr3>`: Physische Adresse der aktiven **PML4**-Tabelle (Root der 4-Level-Seitentabelle).
  - `(<bits>b PA)`: Über `CPUID.80000008H` ermittelte `MAXPHYADDR`-Breite (`36` Bit auf Ivy Bridge `A1278`/`A1425`, `39` Bit auf Broadwell `A1502`). Alle Bits `MAXPHYADDR..51` werden strikt auf `0` maskiert, um `#PF (RSVD)`-Faults zu verhindern.
  - `W^X:ON`: **Write XOR Execute** ist aktiv (`EFER.NXE` + `CR0.WP`). Kein Speichersegment des Kernels ist gleichzeitig schreibbar und ausführbar.
- **`PAGING  2M:<n> 4K:<m> | FB:PAT-WC|UC`**
  - `2M:<n>`: Anzahl gemappter **2-MiB-HugePages** (`PDE.PS = 1`). Spart enormen Seitentabellen-Speicher (für 16 GiB RAM nur ~64 KiB) und entlastet den TLB.
  - `4K:<m>`: Anzahl feingranularer **4-KiB-Seiten** (z. B. für Kernel-ELF-Segmente, Guard-Pages und nicht-2-MiB-ausgerichtete Bereiche).
  - `FB:PAT-WC`: Der GOP-Framebuffer wurde über `IA32_PAT` (`MSR 0x277`, Eintrag `PA4 = 0x01`) von langsamem `MTRR = UC` (Uncacheable) auf **Write-Combining (`WC`)** umgeschaltet – entscheidend für hohe Framebuffer-Transferraten.

### Shell-Zusatzwerte (`mem`)

- **`pt_frames`**: Anzahl der vom Buddy bezogenen 4-KiB-Frames, die für die Seitentabellen-Hierarchie (`PML4`, `PDPT`, `PD`, `PT`) selbst benötigt wurden.
- **`null_guard=true`**: Virtuelle Seite `0x0` ist explizit entmappt (Null-Pointer-Dereferenzierungen lösen sofort `#PF` aus).
- **`stack_guard=true`**: Die Seite direkt unterhalb des Kernel-Stacks (`__stack_guard_page .. __stack_bottom`) ist entmappt (Stack-Overflows lösen sofort `#PF` auf IST1 aus statt stillen Speicher zu korrumpieren).

### 4-Level-Paging & `W^X`-Speicherschutz

```mermaid
flowchart LR
    CR3["CR3 Register<br/>(PML4 Basis)"] --> PML4["PML4<br/>(Bits 47..39)"]
    PML4 --> PDPT["PDPT<br/>(Bits 38..30)"]
    PDPT --> PD["PD<br/>(Bits 29..21)"]
    PD -->|"PS = 1 (Bit 7)<br/>PAT = Bit 12"| P2M["2-MiB HugePage<br/>(RAM: WB, FB: PAT-WC)"]
    PD -->|"PS = 0"| PT["PT<br/>(Bits 20..12)"]
    PT -->|"PAT = Bit 7"| P4K["4-KiB Page<br/>(Kernel W^X, Guards, MMIO UC)"]
```

```text
Kernel-ELF W^X-Härtung (4-KiB-granular):
+-------------------+------------------+------------------------------------+
| Segment           | Rechte           | Zweck                              |
+-------------------+------------------+------------------------------------+
| 0x0000_0000       | UNMAPPED         | Null-Guard-Page (#PF bei *NULL)    |
| .text             | R + X  (Global)  | Ausführbarer Code (nicht schreibbar)|
| .rodata           | R + NX (Global)  | Konstanten (nicht ausführbar)      |
| .data / .bss      | R + W + NX       | Variablen (nicht ausführbar)       |
| __stack_guard_page| UNMAPPED         | Stack-Overflow-Falle (#PF auf IST1)|
| GOP Framebuffer   | R + W + NX + WC  | Write-Combining via IA32_PAT PA4   |
| Device MMIO BARs  | R + W + NX + UC  | Strong Uncacheable (Register-I/O)  |
+-------------------+------------------+------------------------------------+
```

---

## 4. Kernel-Heap (`SLUB`, `OPS/HIT`, `LATENCY`)

Der Kernel-Heap (`crates/kernel/src/mm/slub.rs`) implementiert Rusts `#[global_allocator]` nach Linux-SLUB-Vorbild mit **11 festen Größenklassen** (`8, 16, 32, 64, 96, 128, 192, 256, 512, 1024, 2048 B`).

### HUD-Angaben

- **`SLUB    <used> / <res> KiB (pk <peak> KiB)`**
  - `<used>`: Netto aktuell allozierte Bytes (`allocated_bytes`, aufgerundet auf KiB) über SLUB **und** Direct-Buddy.
  - `<res>`: Gesamt vom Buddy für den Heap bezogener Speicher (`slub_reserved_bytes + large_alloc_bytes`), also inklusive der noch freien Reserve-Slots in aktiven Slabs.
  - `(pk <peak> KiB)`: Historischer Spitzenwert (`peak_allocated_bytes`) seit Kernel-Start.
- **`OPS/HIT <alloc> / <free> | O(1) hit <pct>%`**
  - `<alloc> / <free>`: Gesamtzahl aller `alloc`- und `dealloc`-Aufrufe.
  - `O(1) hit <pct>%`: Anteil der Allokationen, die direkt über den schnellen SLUB-Fast-Path bedient wurden (`slub_fast_hits * 100 / alloc_count`). Der Rest entfällt auf Großobjekte (`> 2048 B` oder `align > 2048`), die direkt über den Buddy laufen (`buddy_large_hits`).
- **`LATENCY <cyc> cyc (~<ns> ns) | frag <pct>%`**
  - `<cyc> cyc`: Geglättete mittlere Allokationslatenz in CPU-Taktzyklen (`RDTSC`), berechnet als exponentiell gewichteter gleitender Durchschnitt (EMA):
    $$\text{avg\_alloc\_cycles}_{\text{neu}} = \frac{7 \cdot \text{avg\_alloc\_cycles}_{\text{alt}} + \text{cycles}}{8}$$
  - `(~<ns> ns)`: Umrechnung in Nanosekunden anhand der kalibrierten TSC-Frequenz (`avg_alloc_cycles * 1_000_000_000 / tsc_hz`).
  - `frag <pct>%`: Interne Slab-Fragmentierung laufender Objekte:
    $$\text{frag\_pct} = \frac{\text{slub\_reserved\_bytes} - \text{slub\_used\_bytes}}{\text{slub\_reserved\_bytes}} \cdot 100$$
    *Besonderheit:* Wenn aktuell `slub_used_bytes == 0` ist (nur warmgehaltene, leere Reserve-Slabs vorhanden), wird bewusst **`0%`** gemeldet.

### Entscheidungsfluss & Byte-genaues Slab-Layout

```mermaid
flowchart LR
    REQ["GlobalAlloc::alloc(layout)"] --> CHK{"size &lt;= 2048 B<br/>und align passend?"}
    CHK -->|"Ja (SLUB Fast-Path)"| CLS["Passende Klasse 0..10<br/>(8..2048 B)"]
    CLS --> PART{"Partial-Slab<br/>hat freien Slot?"}
    PART -->|"Ja: O(1)"| POP["free_head poppen<br/>(0 B Objekt-Header)"]
    PART -->|"Nein"| NEW["Neuen Slab vom Buddy holen<br/>(Order 0 = 4 KiB / Order 2 = 16 KiB)"]
    NEW --> POP
    CHK -->|"Nein (Direct-Buddy)"| BIG["Buddy alloc_order()<br/>(2^order × 4 KiB)"]
```

```text
Aufbau einer SLUB-Slab-Seite (Order 0 = 4 KiB für 8..512 B; Order 2 = 16 KiB für 1024/2048 B)
+-----------------------------------+-------------------------------------------------------+
| Offset 0 .. 63 (64 Bytes)         | Offset 64 .. Slab-Ende (aligned Objekt-Slots)         |
+-----------------------------------+-------------------------------------------------------+
| SlabPageHeader (align 64)         | [ Slot 0 ] [ Slot 1 ] [ Slot 2 ] ... [ Slot N-1 ]     |
|  - magic: 0x51AB_F322             |                                                       |
|  - class_idx, order, is_partial   | Freier Slot: speichert nur *mut u8 (next_free)        |
|  - in_use / capacity              | Belegter Slot: 100 % Nutzdaten, 0 Bytes Header!       |
|  - free_head -> nächster Slot     | => Volle Cacheline-Ausrichtung für AVX/SSE2           |
|  - next_partial / prev_partial    |                                                       |
+-----------------------------------+-------------------------------------------------------+
```

### Shell-Befehle `heap` und `heap --bench`

- **`heap`**: Zeigt zusätzlich zu den globalen SLUB-KPIs für jede der **11 Größenklassen** (`8..2048 B`):
  - `slabs`: Anzahl aktiver Slabs dieser Klasse (leere Slabs werden mit 1-Slab-Hysterese an den Buddy zurückgegeben).
  - `used/total`: Aktuell belegte Slots gegenüber der Gesamtkapazität aller aktiven Slabs dieser Klasse.
- **`heap --bench`**: Führt `1000` gemischte Durchläufe (`3000` Operationen aus `Box`, `Vec` mit `16/64/192/512/3072 B` inkl. Direct-Buddy-Pfad und `String`) aus und misst `total cyc`, `avg cyc/op`, `avg ns/op` sowie eine Prüfsummen-Verifikation (`csum`).

---

## 5. Praxis-Details: UEFI-Memory-Map, DMA-Zonen, Buddy-Interna & Handoff

### 5.1 UEFI-Memory-Map & die 16 `EFI_MEMORY_TYPE`-Kategorien

Unmittelbar vor `ExitBootServices()` ruft `ferrum-boot` `GetMemoryMap()` auf und übergibt das Array aus `EFI_MEMORY_DESCRIPTOR`-Einträgen über `BootInfo` (`memory_map_ptr`, `memory_map_len`, `memory_map_desc_size`) an den Kernel:

- **Eintragsgröße:** Mindestens **40 Bytes** (in der Praxis auf Apple EFI / OVMF meist **40 oder 48 Bytes**).
- **Anzahl Einträge:** Typischerweise **~50–120** (QEMU/OVMF) bzw. **~80–180** (MacBooks `A1278`–`A1502`), unabhängig davon, ob 8 oder 16 GiB RAM verbaut sind (große freie Blöcke oberhalb von 4 GiB sind jeweils ein einzelner Eintrag). Die gesamte Liste belegt nur **~6–7 KiB**.
- **Ausgesparter RAM (~100–300 MiB bei 8–16 GiB):** Setzt sich zusammen aus dauerhaft belegter Hardware/Firmware (Intel-iGPU Stolen Memory/DVMT oft 64–128 MiB, Runtime Services, ACPI), unseren eigenen Handoff-Puffern (~5–7 MiB Non-Retina / ~17–20 MiB Retina) sowie bewusst noch nicht zurückgefordertem `EfiBootServicesData` (Typ 4, Schutz für Apple-EFI-/VT-d-Audio-DMA; späteres Reclaim siehe [`docs/backlog-plan.md`](backlog-plan.md)).

| Typ | `EFI_MEMORY_TYPE` | Umgang in ϜerrumΩΣ |
| :---: | :--- | :--- |
| `0` | `EfiReservedMemoryType` | Ausgespart |
| `1` / `2` | `EfiLoaderCode` / `EfiLoaderData` | Ausgespart, gemappt **`RW + NX + WB`** (Kernel kann Daten lesen, aber keinen Bootloader-Code ausführen) |
| `3` / `4` | `EfiBootServicesCode` / `Data` | Bewusst ausgespart (schützt Apple-EFI-/VT-d-DMA) |
| `5` | `EfiRuntimeServicesCode` | Ausgespart, **ausführbar** gemappt (für NVRAM `SetVariable`) |
| `6` | `EfiRuntimeServicesData` | Ausgespart |
| **`7`** | **`EfiConventionalMemory`** | **Einziger Typ, der in den Buddy-Allocator geht** |
| `8` | `EfiUnusableMemory` | Ignoriert (defekter RAM) |
| `9` / `10` | `EfiACPIReclaimMemory` / `ACPIMemoryNVS` | Ausgespart |
| `11` / `12` | `EfiMemoryMappedIO` / `PortSpace` | Kein RAM; gemappt als **`UC + NX`** |
| `13`–`15` | `EfiPalCode`, `EfiPersistentMemory`, `EfiUnacceptedMemoryType` | Ausgespart / auf x86_64-MacBooks nicht relevant |

### 5.2 Warum `ZoneDma32` auf MacBooks (`A1181`–`A1708`)?

- **Physisch statt virtuell:** Die DMA-Zonentrennung passiert in **Schicht 1 (Buddy)**, weil DMA-Hardware direkt physische Adressen nutzt (ohne CPU-Paging). Über `alloc_dma_pages()` (`ZonePolicy::Dma32Only`) erhalten Treiber garantiert Adressen `< 4 GiB`, während `alloc_pages()` (`ZonePolicy::NormalPreferred`) zuerst `ZoneNormal` (`>= 4 GiB`) nutzt.
- **Konkrete 32-Bit-DMA-Geräte in unserer Flotte:** `UHCI`/`OHCI`/`EHCI`-USB-Controller (`A1181`–`A1425`), FireWire 800 `OHCI 1394` (`A1278`), ältere Audio-/Chipsatz-DMA-Quirks (`MCP79`, `A1278`/`A1425` HDA Direct-DMA) sowie SD-Card-Reader.
- **Weitere theoretische Linux-Zonen:** `ZONE_DMA` (`< 16 MiB` ISA), `ZONE_HIGHMEM` (nur 32-Bit-CPUs), `ZONE_MOVABLE` (Server-Hotplug) und `ZONE_DEVICE` (NVDIMM) werden auf `x86_64`-MacBooks nicht benötigt.

### 5.3 Interne Datenstrukturen des Buddy Allocators

1. **Intrusive doppelt verkettete Liste (`FreeBlockHeader`, 16 Bytes):** Liegt direkt in den ersten 16 Bytes jedes freien RAM-Blocks (0 Bytes Extra-RAM) und ermöglicht $O(1)$-Aushängen beliebiger Partner beim Merge.
2. **Zonen-Listenköpfe (`ZoneState`):** Statisches Array `free_heads: [u32; 11]` (`O0..O10`) pro Zone (`ZoneDma32`, `ZoneNormal`).
3. **State-Bitmap (`1 Bit pro 4-KiB-PFN`):** Kompaktes Bit-Array (~512 KiB bei 16 GiB RAM) für $O(1)$-Prüfung des XOR-Partners (`pfn ^ (1 << order)`).
4. **Synchronisation (`IrqSpinLock`):** Schützt den globalen Buddy vor gleichzeitigen Zugriffen/Interrupts.

### 5.4 Daten-Handoff vom Bootloader an den Kernel (z. B. Zeitzonen-Tabelle)

Da `EfiLoaderData` im Kernel 1:1 als `RW + NX + WB` gemappt bleibt, kann `ferrum-boot` beliebige Daten (z. B. eine von der ESP geladene `tzdb.bin`) per `(addr: u64, len: u64)` in `BootInfo` an den Kernel weiterreichen. Dabei müssen lediglich `FERRUM_BOOT_ABI_VERSION` erhöht und der Bereich in `mm::init()` zu `exclusions` sowie `ensure_rw_wb` hinzugefügt werden.

---

## 6. Gerenderte Diagramme (`assets/`)

Für Markdown-Viewer ohne Mermaid-Unterstützung liegen alle drei Architektur- und Ablaufdiagramme zusätzlich als hochauflösende PNGs (2×, Dark-Theme) im Repository:

- 3-stufige Speicherarchitektur: `../assets/memory-architecture.png`
- 4-Level-Paging & `W^X`: `../assets/memory-paging.png`
- SLUB vs. Direct-Buddy Entscheidungsfluss: `../assets/memory-slub-flow.png`

---

## 7. Weiterführende Referenzen (English Wikipedia)

| Konzept in ϜerrumΩΣ | Englischer Wikipedia-Artikel |
| :--- | :--- |
| **Zoned Binary Buddy Allocator** (`BUDDY`, `splits`/`merges`, `O0..O10`) | [Buddy memory allocation](https://en.wikipedia.org/wiki/Buddy_memory_allocation) |
| **ZoneDma32 (`< 4 GiB`)** & 32-Bit-PCI-DMA | [Direct memory access (DMA)](https://en.wikipedia.org/wiki/Direct_memory_access) |
| **4-Level-Paging (`CR3`, PML4/PDPT/PD/PT)** | [Memory paging](https://en.wikipedia.org/wiki/Memory_paging) & [Page table](https://en.wikipedia.org/wiki/Page_table) |
| **2-MiB-HugePages & TLB-Entlastung** | [Page (computer memory) – Huge pages](https://en.wikipedia.org/wiki/Page_(computer_memory)#Multiple_page_sizes) & [Translation lookaside buffer (TLB)](https://en.wikipedia.org/wiki/Translation_lookaside_buffer) |
| **`IA32_PAT` & Framebuffer Write-Combining (`PAT-WC` vs. `UC`)** | [Page attribute table (PAT)](https://en.wikipedia.org/wiki/Page_attribute_table) & [Write-combining](https://en.wikipedia.org/wiki/Write-combining) |
| **`W^X` (`EFER.NXE` / `CR0.WP`)** | [W^X](https://en.wikipedia.org/wiki/W%5EX) & [NX bit](https://en.wikipedia.org/wiki/NX_bit) |
| **SLUB-Kernel-Heap (`SLUB`, `O(1) hit`, `frag`)** | [Slab allocation](https://en.wikipedia.org/wiki/Slab_allocation) & [SLUB (software)](https://en.wikipedia.org/wiki/SLUB_(software)) |
| **Interne Fragmentierung (`frag %`)** | [Fragmentation (computing)](https://en.wikipedia.org/wiki/Fragmentation_(computing)) |
| **Latenzmessung (`RDTSC`, `cyc`/`ns`)** | [Time Stamp Counter (TSC)](https://en.wikipedia.org/wiki/Time_Stamp_Counter) |
| **Gleitende Mittelwert-Glättung (EMA)** | [Exponential smoothing](https://en.wikipedia.org/wiki/Exponential_smoothing) |

