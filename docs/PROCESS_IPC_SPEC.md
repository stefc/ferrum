# ϜerrumΩΣ — Prozess-, ELF64- & IPC-Spezifikation (RFC-001 v1.1, angepasst)

| Feld | Wert |
| :--- | :--- |
| **Projekt** | ϜerrumΩΣ (`#![no_std]` Rust) |
| **Roadmap-Einordnung** | **Milestone M10 / Sprint 10** (ersetzt das frühere „Audio I: Intel HDA“, da HDA-Chime/CORB/RIRB/BDL bereits seit M1–M3 in `ferrum-hal-audio` auf `A1181`–`A1502` läuft; vgl. [`roadmap.md`](roadmap.md)) |
| **Zielhardware** | Intel-`x86_64`-MacBooks: **A1181** (`MacBook5,2`), **A1278** (`MacBookPro9,2`), **A1425** (`MacBookPro10,2`), **A1502** (`MacBookPro12,1`), später **A1708** |
| **Zielarchitektur** | `x86_64` (**aktuell Identity-Map `@ 0x0400_0000`** → geplanter Umstieg auf Higher-Half + Direct Physical Map als M10-Vorstufe), Ring 0 / Ring 3 |
| **Binärformat** | `ELF64` (statisch gelinkt, `W^X`, Ed25519-signiert per `PT_NOTE`, Multi-Entry-fähig) |
| **Speicher-Backend** | [`mm/buddy.rs`](../crates/kernel/src/mm/buddy.rs) (`ZoneDma32`/`ZoneNormal`, `MAX_ORDER = 12`) + [`mm/slub.rs`](../crates/kernel/src/mm/slub.rs) (`8..=2048 B`) |
| **Architektur-Basis** | Synchrones IPC & Leases (Hubris) + Pulses & Priority Inheritance (QNX) |
| **Performance-Erweiterungen** | `VerifiedElf`-Caching, RO-Code-Sharing, `PCID` (CPUID-geprüft), Capability-vDSO (`ClockPage` auf Basis `ferrum-hal-clock`/`RDTSC`) |
| **Status** | Entwurf v1.1 (an ϜerrumΩΣ angepasst) — *vor Implementierungsstart in `docs/planning/M10.md` in Phasen schneiden* |

---

## 0. Anpassungen gegenüber dem Ursprungsentwurf (RFC-001 v1.1)

Diese Tabelle dokumentiert alle konkreten Anpassungen an den realen Code- und Hardware-Stand von ϜerrumΩΣ (M1–M8 abgeschlossen, M9 `FAT32 RO` + `exFAT R/W` in Arbeit):

| Thema | Ursprungsentwurf (`RFC-001 v1.1`) | Anpassung an ϜerrumΩΣ |
| :--- | :--- | :--- |
| **Kernel-Adressraum** | Higher-Half (`0xFFFF_FFFF_8000_0000`) + Direct Physical Map (`0xFFFF_8000_0000_0000`) vorausgesetzt | **Ist-Stand:** [`crates/kernel/kernel.ld`](../crates/kernel/kernel.ld) linkt **identity-mapped physisch ab `0x0400_0000` (`64 MiB`)**, und `/DISCARD/` verwirft aktuell `*(.note .note.*)`. **Pflicht-Vorstufe M10-0:** Migration auf Higher-Half + Direct Physical Map (inkl. `ferrum-boot`, `trampoline32.rs`, `PAT-WC`, `EfiRuntimeServicesCode` `R+X`) oder bewusste Übergangs-Partitionierung. |
| **GDT & `SYSRET`-Selektoren** | Implizit angenommen | [`crates/kernel/src/arch/gdt.rs`](../crates/kernel/src/arch/gdt.rs) belegt aktuell **`0x18` mit dem TSS** (`5` Einträge). **`SYSRET` erfordert zwingend `User-Data` (`0x18\|3`) vor `User-Code` (`0x20\|3`)** bei `IA32_STAR[63:48] = 0x10` → TSS muss auf **`0x28`** (GDT auf `7` Einträge = `56 B`) verschoben werden. |
| **`PCID`, `INVPCID`, `SMEP`, `SMAP`, `RDTSCP`** | `PCID` allgemein vorausgesetzt | **Echte Hardware-Matrix ([`hardware-targets.md`](hardware-targets.md)):** **`A1181`** (Core 2 Duo): **kein `PCID`**, kein `INVPCID`, kein `SMEP`/`SMAP`, **kein `RDTSCP`**! **`A1278`/`A1425`** (Ivy Bridge): `PCID` + `SMEP`, **kein `INVPCID`**, kein `SMAP`. **`A1502`** (Broadwell): `PCID` + `INVPCID` + `SMEP` + `SMAP`. Alle Features strikt per `CPUID` gaten; `ClockPage` nutzt `lfence; rdtsc` (statt `rdtscp`-Zwang). |
| **`PT_NOTE`-Konflikt & Ed25519-Reuse** | `NOTE_TYPE_SIG1 = "SIG1"` (`0x5349_4731`), `NOTE_TYPE_APPLETS1 = "APP1"` (`0x4150_5031`); `50–100 µs` | Wiederverwendung von [`ferrum_common::ed25519`](../crates/common/src/ed25519.rs) (`#![forbid(unsafe_code)]`, `Sha512`, `verify_strict_chunks`). **Abgleich mit [`backlog-plan.md`](backlog-plan.md) §10:** Für Kernel-Note-Signierung wurde dort vorab `n_type = 0x4652_5349` (`"FRSI"`) notiert — Owner bleibt `"FERRUM"`, Typen werden eindeutig getrennt (`"SIG1"`/`"APP1"` für User-ELF64, Kernel-`FRLZ4K v2` bis zur Ablösung unverändert). Laufzeit auf `A1181` (Core 2 Duo ohne AVX/SSE4.1) real per `RDTSC` messen! |
| **`AppletEntry`-Padding-Bug** | `stack_pages: u16` vor `required_caps: u32` (2 B implizites + 6 B End-Padding → `40 B`!) | **Korrigiert auf `32 B` ohne implizites Padding** (`required_caps: u32` vor `stack_pages: u16` und `_pad: u16`), damit das kanonische Hashing deterministisch bleibt und keine uninitialisierten Padding-Bytes enthält. |
| **FPU/SSE/AVX & Zero-SIMD-IRQs** | `FXSAVE`/`XSAVE` im IPC vermieden | Bleibt für den `sys_call`-GPR-Fastpath gültig; bei **Timer-Preemption zwischen zwei Ring-3-Prozessen** muss jedoch per-Prozess `FXSAVE`/`FXRSTOR` (`A1181`, SSE2) bzw. `XSAVE`/`XRSTOR` (`A1278`–`A1502`, AVX `XCR0=0x7`) samt Register-Nullung gesichert werden. Hardware-IRQ-Stubs (`0x30`, `0x40..=0x4F`) in [`arch/irq.rs`](../crates/kernel/src/arch/irq.rs) bleiben Zero-SIMD. |
| **RAM-Overhead pro Prozess** | `24–40 KiB` geschätzt | Bei eigenem **`16-KiB`-Kernel-Stack** (+ `4-KiB`-Guard-Page) + `16-KiB`-User-Stack + `16–20 KiB` Seitentabellen + `.data`/`.bss` sind realistisch **`~56–80 KiB`** (bzw. `~28–44 KiB`, falls ein kompakter `8-KiB`-Syscall-Kernel-Stack ohne tiefe Rekursion verwendet wird). |
| **Sicherheit & Compiler-Invarianten** | Nicht erwähnt | `SYSRET`-Check auf kanonisches `RCX < 0x0000_8000_0000_0000`, `swapgs` + `IA32_KERNEL_GS_BASE`, `alloc_zeroed`-Niche-Falle bei `Process`/`HandleTable`, `overflow-checks = true` im Release (`checked_*`/`wrapping_*`), `sort_unstable_by_key` statt `sort_by_key`, `16-KiB`-Kernel-Stack-Budget (`<= 2.048 B`/Funktion). |
| **Querverweis Netzwerk** | — | Liefert direkt die Zielarchitektur für Stufe **`N6`** (Ring-3-Actor-Isolation & `SharedMem`-Ringbuffer + `sys_pulse`-Doorbell) aus [`NETWORK_SPEC.md`](NETWORK_SPEC.md). |

---

## 1. Architektur-Leitbild & Adressierung der Nachteile

ϜerrumΩΣ kombiniert die deterministische, heapfreie IPC-Mechanik von **Hubris** mit dem echtzeitfähigen Rendezvous- und Pulse-Modell von **QNX Neutrino**. Gleichzeitig werden bekannte Schwächen klassischer Microkernel- und UNIX-Designs auf `x86_64` gezielt eliminiert:

| Ursprung | Nachteil im Vorbild | Lösung in ϜerrumΩΣ |
| :--- | :--- | :--- |
| **Hubris** | Rein statische Build-Time-Konfiguration (keine neuen Prozesse zur Laufzeit) | Dynamisches Spawning isolierter **ELF64**-Binaries per `sys_spawn` (kein `fork()`). |
| **Hubris** | Nur MPU-Schutz, kein voller virtueller Adressraum | Volle **x86_64-MMU** (eigene PML4 pro Prozess) mit **PCID** (`CR3`, CPUID-geprüft) gegen TLB-Flushes. |
| **Hubris / QNX** | Synchrones IPC blockiert bei asynchronen Events oder hohem Datendurchsatz | Ergänzung um nicht-blockierende **64-Bit-Pulses** (`O(1)`) und **Shared-Memory-Ringbuffer**. |
| **QNX** | Gefahr von Deadlocks bei zyklischem `Send` oder abgestürzten Servern | Einmalige **Reply-Capabilities**, optionale Timeouts und sofortiges `PeerDead`-Aufwecken bei Faults. |
| **QNX** | Priority Inversion bei gemeinsam genutzten Server-Prozessen | **Priority Inheritance** entlang aktiver `Call`-/`Reply`-Ketten im Scheduler. |
| **QNX / Linux** | POSIX-Altlasten (`fork`, globale Pfade, `/proc`-Textparsing, Dynamic Linker) | Striktes **Capability-Modell**, statische ELF64-Images, typisierte Register-Structs statt Textparsing. |
| **macOS / Signing** | Hoher Spawn-Overhead durch wiederholte Signatur- & Loader-Prüfung | **Einmalige Ed25519-Prüfung** in unveränderliches `VerifiedElf`-Handle + Multi-Entry-ELF + RO-Code-Sharing. |
| **Microkernel-IPC** | Syscall-Overhead bei hochfrequenten Lese-Metadaten (z. B. Systemzeit für `date`) | Capability-basierte **Read-Only Kernel-Pages** mit `Seqlock` + `lfence; rdtsc` (Zero-Syscall vDSO-Pendant). |

---

## 2. Prozess-Modell & Identität

Ein Prozess ist in ϜerrumΩΣ eine isolierte **Besitz- und Ausführungseinheit** in Ring 3. In Version 1.1 gilt ein striktes **1:1-Modell** (ein Ausführungsfaden pro Adressraum); die Datenstrukturen trennen jedoch logisch zwischen Adressraum/Capabilities und CPU-Kontext, um spätere Multi-Thread-Erweiterungen sauber zu ermöglichen.

### 2.1 Generationsbasierte Identität (Anti-ABA)

Um nach einem Prozess-Neustart (Supervisor-Recovery) Verwechslungen mit veralteten Handles auszuschließen, trägt jede Prozess-ID einen Generationszähler:

```rust
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessId {
    pub slot: u16,       // Index in der Kernel-Prozesstabelle
    pub generation: u16, // Wird bei jedem Neustart / Slot-Reuse mit wrapping_add inkrementiert
}
```

### 2.2 Process Control Block (PCB)

PCBs werden über [`mm/slub.rs`](../crates/kernel/src/mm/slub.rs) (oder bei Größe `> 2048 B` per Direct-Buddy) per **`alloc_zeroed` + expliziter In-Place-Initialisierung** bezogen — **niemals** per `Box::new(Process::new())` auf dem `16-KiB`-Kernel-Stack! Dabei müssen **alle Enum-/`Option`-Felder (`state`, `supervisor`, `HandleTable`-Einträge) explizit initialisiert** werden (`alloc_zeroed`-Niche-Falle laut `AGENTS.md`). Physische 4-KiB-Seiten für Page Tables, User-Stacks und Kernel-Stacks liefert [`mm/buddy.rs`](../crates/kernel/src/mm/buddy.rs).

```rust
#[repr(C)]
pub struct CpuContext {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rip: u64,
}

pub struct Process {
    pub id: ProcessId,
    pub state: ProcessState,
    pub base_priority: u8,
    pub effective_priority: u8,        // Für Priority Inheritance
    pub pml4_phys: u64,                // Physische Adresse der L4-Page-Table (ZoneDma32/Normal)
    pub pcid: u16,                     // 1..=4095 (0 reserviert für Kernel / CPUs ohne PCID wie A1181)
    pub kernel_stack_top: u64,         // Wird beim Switch in TSS.rsp0 & per-CPU-SYSCALL-Area geladen
    pub context: CpuContext,
    pub fpu_state_phys: u64,           // 64-B-aligned FXSAVE/XSAVE-Puffer für Timer-Preemption
    pub image_ref: ElfObjectId,        // Referenz auf VerifiedElf (RO-Code-Sharing-Refcount)
    pub handles: HandleTable,          // Feste Capability-Tabelle (Default: 32 Slots)
    pub pending_pulses: u64,           // 64-Bit-Bitmaske für asynchrone Events
    pub active_leases: [LeaseDesc; 4], // Gültige Leases während ReplyBlocked
    pub supervisor: Option<ProcessId>, // Empfänger von Fault-/Exit-Pulses
}
```

*Integration mit [`sched/mod.rs`](../crates/kernel/src/sched/mod.rs):* Der bestehende kooperative `1000-Hz`-`CoopScheduler` (Ring-0-`KernelJob`s wie `UsbHidPoll`, `KbdTypematic`, `UsbHotplugCheck`, `HudFooter10Hz`, `RtcSolar1Hz`) bleibt für Hardware-/UI-Wartung erhalten; Ring-3-Prozesse laufen in einer vorgelagerten Prioritäts-Runqueue mit Priority Inheritance und sauberer Zeitscheiben-Abrechnung über den bestehenden `1000-Hz`-APIC-Timer (`0x30`).

---

## 3. ELF64-Binärformat, Signatur, Multi-Entry & Speicherlayout

Jeder Userspace-Prozess wird zwingend aus einem vorab verifizierten **ELF64**-Image erzeugt (ab M9 z. B. ladbar von `/mnt/data` `exFAT` oder `/boot/efi/EFI/FERRUM/` `FAT32`, für frühe Bring-up-Tests optional eingebettet). Section Headers (`e_shoff`, `e_shnum`) werden vollständig ignoriert; gestrippte Binaries (`e_shnum == 0`) sind der Regelfall.

### 3.1 Strikte ELF64-Validierungsregeln

Der Verifier (`#![forbid(unsafe_code)]`, `overflow-checks`-fest mit `checked_add`/`checked_sub`) prüft folgende Invarianten **vor** jeder Speicherallokation (`Err(InvalidElf)` bei Verstoß):

1. **Header-Validierung:** Magic `\x7FELF`, `EI_CLASS = ELFCLASS64 (2)`, `EI_DATA = ELFDATA2LSB (1)`, `e_machine = EM_X86_64 (62)`.
2. **Binärtyp:** Nur `ET_EXEC` (feste Lower-Half-Basisadresse, Standard `0x0000_0000_0040_0000`) oder `ET_DYN` (statisches PIE ohne dynamische Relocations außerhalb `R_X86_64_RELATIVE`). `PT_INTERP` und dynamische Bibliotheken sind unzulässig.
3. **Segment-Alignment:** Alle `PT_LOAD`-Segmente müssen `p_align >= 4096` sowie `p_offset % 4096 == p_vaddr % 4096` erfüllen; virtuelle Zielbereiche dürfen sich nicht überlappen (alle Summen per `checked_add`!).
4. **Adressraum-Grenzen:** Alle Zieladressen (`p_vaddr .. p_vaddr + p_memsz`) sowie `e_entry` und alle Applet-Entry-Points müssen strikt innerhalb `0x0000_0000_0040_0000` bis `0x0000_3FFF_FFFF_FFFF` liegen (und für jeden Applet-Entry in einem `PF_R | PF_X`-Segment!).
5. **`W^X`-Zwang (Write XOR Execute):** Ein `PT_LOAD`-Segment mit `PF_W | PF_X` wird abgelehnt (wie bereits im Kernel über [`mm/paging.rs`](../crates/kernel/src/mm/paging.rs) mit `CR0.WP = 1`, `IA32_EFER.NXE = 1` und `PTE_USER = 1 << 2` *neu zu ergänzen*):
   - `PF_R | PF_X` (`.text`) → `PTE_PRESENT | PTE_USER` *(teilbar via RO-Code-Sharing)*
   - `PF_R` (`.rodata`) → `PTE_PRESENT | PTE_USER | PTE_NX` *(teilbar via RO-Code-Sharing)*
   - `PF_R | PF_W` (`.data`, `.bss`) → `PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX` *(pro Prozess kopiert)*
6. **Zero-Fill:** `p_filesz .. p_memsz` (`.bss`) sowie ungenutzte Rest-Bytes jeder 4-KiB-Seite werden vor dem Mapping zwingend genullt.

### 3.2 Kryptografische Signatur (`PT_NOTE` + Ed25519)

Die Ed25519-Signatur liegt in einem nicht-ladbaren `PT_NOTE`-Program-Header (`p_type = 4`):

```rust
pub const FERRUM_NOTE_NAME: [u8; 8] = *b"FERRUM\0\0";
pub const NOTE_TYPE_SIG1: u32 = 0x5349_4731;     // "SIG1" (User-ELF64)
pub const NOTE_TYPE_APPLETS1: u32 = 0x4150_5031; // "APP1" (Multi-Entry-Tabelle)

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FerrumSigNote {
    pub namesz: u32,         // 8
    pub descsz: u32,         // 72 (size_of::<FerrumSigDesc>())
    pub note_type: u32,      // NOTE_TYPE_SIG1
    pub name: [u8; 8],       // b"FERRUM\0\0"
    pub desc: FerrumSigDesc, // Offset 20..92 (4-Byte-aligned)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FerrumSigDesc {
    pub version: u16,        // 1
    pub flags: u16,          // Policy-Flags (z. B. Multi-Applet erlaubt)
    pub key_id: u32,         // Identifiziert den vertrauenswürdigen Public Key (vgl. config/kernel-signing.pub)
    pub signature: [u8; 64], // Ed25519-Signatur (Note gesamt: 92 Bytes)
}
```

*Hinweis zu [`backlog-plan.md`](backlog-plan.md) §10 (`.note.ferrum.sig`):* Für den Kernel-Container wird weiterhin `FRLZ4K v2` genutzt; falls künftig zusätzlich die Kernel-ELF64-Note umgesetzt wird, teilt sie den Owner `"FERRUM"` mit eigenem Typ (`0x4652_5349` `"FRSI"`), klar getrennt von User-ELF64 (`"SIG1"`/`"APP1"`).

#### Kanonischer Hash-Input (`ferrum_common::ed25519::verify_strict_chunks`)

Um Henne-Ei-Probleme und manipulierte Datei-Lücken auszuschließen, wird ausschließlich der kanonische Byte-Strom signiert bzw. geprüft (direkt kompatibel mit [`verify_strict_chunks`](../crates/common/src/ed25519.rs) ohne Zwischenkopie; bei `> 16` Segmenten ggf. um einen Streaming-Helper in `ed25519.rs` ergänzen):

1. **Domain-Separator:** `b"ferrum-elf64-v1\0"`
2. **Header- & Signatur-Metadaten:** `ehdr.e_entry`, `desc.version`, `desc.flags`, `desc.key_id` (jeweils explizit Little-Endian!)
3. **Optionale Applet-Tabelle (`NOTE_TYPE_APPLETS1`):** Anzahl der Einträge (`u32` LE) + exakte Bytes aller padding-freien `AppletEntry`-Structs (`32 B` je Eintrag)
4. **Alle `PT_LOAD`-Segmente in Program-Header-Reihenfolge:**
   - `p_vaddr`, `p_memsz`, `p_filesz`, `p_flags`, `p_align` (Little-Endian, bewusst **ohne** `p_offset`)
   - Exakter Byte-Slice `elf_bytes[p_offset .. p_offset + p_filesz]`

### 3.3 Multi-Entry-ELF (`coreutils.elf`) & RO-Code-Sharing

Kleinwerkzeuge (`mem`, `date`, `ps`, `ls`) können in einer einzelnen signierten ELF64-Datei gebündelt werden, um `4-KiB`-`W^X`-Padding, `core::fmt` und `ferrum-rt` nur einmal zu bezahlen. Treiber, Netzwerk-Stacks ([`NETWORK_SPEC.md`](NETWORK_SPEC.md)) und isolierte Server bleiben separate ELF64-Dateien.

**Padding-freies Layout (`32 Bytes`, `align_of == 8`, gegenüber dem Ursprungsentwurf umsortiert):**

```rust
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AppletEntry {
    pub name: [u8; 16],     // Offset  0..16: Null-terminiert, z. B. b"mem\0..."
    pub entry_vaddr: u64,   // Offset 16..24: Einstiegspunkt in PF_R | PF_X Segment
    pub required_caps: u32, // Offset 24..28: Deklarative Bitmaske erwarteter Capabilities
    pub stack_pages: u16,   // Offset 28..30: User-Stack in 4-KiB-Seiten (Default: 4 = 16 KiB)
    pub _pad: u16,          // Offset 30..32: Explizit 0 (keine uninitialisierten Padding-Bytes!)
}
```

- **Prozess-Isolation:** Jeder `sys_spawn` auf ein Applet erzeugt eine unabhängige Ring-3-Instanz (eigene PML4, User-Stack, `.data`/`.bss`-Kopie, `HandleTable`).
- **RO-Code-Sharing:** Unveränderliche `PF_R | PF_X`- und `PF_R`-Frames werden beim `sys_elf_verify` einmalig im Buddy-Allokator angelegt und per Referenzzähler in die PML4 jedes gespawnten Prozesses gemappt.

### 3.4 `VerifiedElf`-Caching (Anti-Ed25519-Spawn-Overhead)

1. **`sys_elf_verify(elf_ptr, elf_len)` (einmalig beim Laden):** Validiert ELF64-Struktur, `W^X`, Applet-Entry-Points und Ed25519-Signatur, legt die unveränderlichen `.text`/`.rodata`-Frames plus `.data`-Vorlage als Kernel-Objekt (`VerifiedElf`) an und liefert ein `VerifiedElf`-Handle.
2. **`sys_spawn(verified_elf_handle, applet_idx, ...)` (`O(1)`):** Überspringt ELF-Parsing und Kryptografie komplett, mappt gecachte RO-Frames in eine neue PML4, kopiert `.data`/`.bss` und allokiert User-/Kernel-Stack.

### 3.5 Virtuelles Adressraum-Layout (Voraussetzung: Higher-Half-Migration!)

> [!IMPORTANT]
> **Aktueller FerrumOS-Zustand ([`kernel.ld`](../crates/kernel/kernel.ld) & [`mm/paging.rs`](../crates/kernel/src/mm/paging.rs)):**
> Der Kernel ist heute **identity-mapped physisch ab `0x0400_0000`**. Solange diese Identity-Map aktiv ist, liegen `0x0040_0000..0x0400_0000` im physischen `ZoneDma32`-Raum (UEFI-/Handoff-/DMA-Strukturen). Das folgende Layout erfordert daher als **M10-Phase 0** den Umstieg auf einen Higher-Half-Kernel samt Direct Physical Map (unter Beibehaltung von `MAXPHYADDR` `36/39 Bit`, `IA32_PAT` `PA4 = WC`, `EfiRuntimeServicesCode` `R+X` und `rwx_pages == 0`, sowie Anpassung von `ferrum-boot` und `trampoline32.rs`).

| Virtueller Adressbereich | Nutzung | Page-Flags | Sichtbarkeit |
| :--- | :--- | :--- | :--- |
| `0x0000_0000_0000_0000` – `0x0000_0000_003F_FFFF` | Unmapped Null-Guard (`4 MiB`) | Nicht gemappt | Fault bei Null-Dereferenz |
| `0x0000_0000_0040_0000` – `0x0000_3FFF_FFFF_FFFF` | ELF64 `PT_LOAD`-Segmente & optionaler User-Heap | Gemäß `W^X` + `PTE_USER` | RO geteilt / RW exklusiv |
| `0x0000_4000_0000_0000` – `0x0000_6FFF_FFFF_FFFF` | Shared-Memory-Regionen & `ReadOnlyKernelPage` (`sys_mem_map`) | `USER \| RW \| NX` oder `USER \| RO \| NX` | Capability-basiert |
| `0x0000_7FFF_F000_0000` – `0x0000_7FFF_FFFF_EFFF` | User-Stack (abwärts wachsend, Default `16 KiB`) + `4-KiB`-Guard | `USER \| RW \| NX` | Prozess-exklusiv |
| `0xFFFF_8000_0000_0000` – `0xFFFF_BFFF_FFFF_FFFF` | **Higher-Half Direct Physical Map** (gesamter physischer RAM) | `RING0 \| RW \| NX` *(MMIO/GOP: `UC`/`PAT-WC`!)* | Kernel-global |
| `0xFFFF_FFFF_8000_0000` – `0xFFFF_FFFF_FFFF_FFFF` | Kernel-ELF64 (`.text`, `.rodata`, `.data`, `.bss`, Slab/Buddy) | `RING0` (`W^X`) | Kernel-global |

### 3.6 TLB-Optimierung via `PCID` (CPUID-geprüft)

- Nur bei `CPUID.01H:ECX[17] == 1` (`A1278`, `A1425`, `A1502`; **nicht** auf `A1181`!) aktiviert der Kernel `CR4.PCIDE` und weist Prozessen eine `pcid` (`1..=4095`) zu (`CR3 = pml4_phys | pcid | (1 << 63)`).
- **Invalidierung nach Hardware-Fähigkeit:**
  - `INVPCID` (`CPUID.07H:EBX[10] == 1`, erst ab **`A1502`/Broadwell**): gezielter Flush einzelner PCID/VAddr.
  - `PCID` ohne `INVPCID` (**`A1278`/`A1425`/Ivy Bridge**): `CR3`-Write ohne Bit `63` (Flush der PCID) bzw. temporärer `CR4.PGE`/Full-Flush.
  - Kein `PCID` (**`A1181`/Core 2 Duo**): klassischer `CR3`-Wechsel.

---

## 4. Capability- & Handle-System

Prozesse besitzen keine impliziten Zugriffsrechte (*No Ambient Authority*). Jeder Zugriff erfolgt über einen lokalen Integer-Index (`Handle = u32`) in der Kernel-seitigen `HandleTable` (`32` Slots Default).

### 4.1 Handle-Typen

| Typ | Beschreibung |
| :--- | :--- |
| **`Endpoint(ProcessId, Rights)`** | Erlaubt `sys_call` und/oder `sys_pulse` an den Zielprozess (inkl. Generationsprüfung). |
| **`ReplyCap(ProcessId, Token)`** | **Einmal-Capability**, die der Kernel beim `sys_recv` automatisch einsetzt und beim `sys_reply` sofort konsumiert. |
| **`KernelService(ServiceKind, Rights)`** | Direkter Ring-0-Pseudo-Actor (z. B. `HeapStatsReadOnly`, `TtyWriteOnly`, `IrqControl`, später `FsReadOnly`/`NetControl`). |
| **`SharedMem(MemObjectId, Rights)`** | Referenz auf physische 4-KiB-Frames zum Einblenden per `sys_mem_map`. |
| **`ReadOnlyKernelPage(PageKind)`** | Read-Only-Mapping einer Kernel-Info-Seite (`ClockPage` für Zero-Syscall-Zeitmessung). |
| **`VerifiedElf(ElfObjectId, Rights)`** | Unveränderliches, Ed25519-geprüftes ELF64-Image für `O(1)`-`sys_spawn` mit RO-Code-Sharing. |
| **`ProcessControl(ProcessId)`** | Erlaubt dem Supervisor Fault-Inspektion, Beenden oder Neustart eines Kindprozesses. |

### 4.2 Rechte-Bitmaske (`Rights: u16`)

- `RIGHT_CALL` (`1 << 0`): Synchrones Request-Response erlaubt.
- `RIGHT_PULSE` (`1 << 1`): Asynchrone 64-Bit-Benachrichtigung erlaubt.
- `RIGHT_READ` (`1 << 2`): Lesezugriff (Service / Shared Memory / Kernel-Page).
- `RIGHT_WRITE` (`1 << 3`): Schreibzugriff (Service / Shared Memory).
- `RIGHT_DELEGATE` (`1 << 4`): Darf bei `sys_spawn` (mit gleichen oder reduzierten Rechten) vererbt werden.
- `RIGHT_EXEC` (`1 << 5`): Erlaubt `sys_spawn` aus einem `VerifiedElf`-Handle.

---

## 5. Dreistufiges IPC-Modell & Zero-Syscall Kernel-Pages

### 5.1 Stufe 1: Synchroner Register-Fast-Path (`CALL` / `RECV` / `REPLY`)

1. **Zero-Heap-Übertragung in GPRs:**
   - **Ohne Leases / bei `sys_reply`:** **`40 Bytes`** in `RSI`, `RDX`, `R10`, `R8`, `R9`.
   - **Mit Leases (bei `sys_call`):** **`32 Bytes`** (`RSI`, `RDX`, `R10`, `R8`), `R9` trägt `lease_ptr`.
   - Callee-Saved- (`RBX`, `RBP`, `R12`–`R15`) und `XMM`/`YMM`-Register werden beim IPC nicht als Payload genutzt (kein `FXSAVE`/`XSAVE` im synchronen IPC-Pfad).
2. **Direct Handoff (Time-Slice Donation):** Wartet der Server in `RecvBlocked`, übergibt der Kernel die Register samt Restzeitscheibe direkt.
3. **Priority Inheritance:** Ist `client.effective_priority > server.effective_priority`, erbt der Server die höhere Priorität bis `sys_reply`.
4. **Deadlock-Schutz:** Selbst-Calls liefern `Err(WouldDeadlock)`; optionale Timeouts nutzen den `1000-Hz`-LAPIC-Timer (`TIMER_TICKS_MS` in [`arch/irq.rs`](../crates/kernel/src/arch/irq.rs)) und enden mit `Err(Timeout)`.

### 5.2 Stufe 2: Hubris Memory Leases (Zero-Heap Bulk-Transfer)

```rust
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LeaseDesc {
    pub user_vaddr: u64, // Adresse im Adressraum des Clients (auch Stack-Puffer erlaubt)
    pub len: u32,        // Länge in Bytes (beliebig, kein 4-KiB-Alignment nötig)
    pub flags: u32,      // LEASE_READ (1 = &[u8]) | LEASE_WRITE (2 = &mut [u8])
}
```

- **Speichersicherheit:** Solange der Client in `ReplyBlocked` steht, sind seine geliehenen Speicherbereiche eingefroren. Mit `sys_reply` erlöschen alle Leases.
- **Single-Copy über Direct Physical Map (`SMAP`-sicher auf `A1502`!):** `sys_lease_io` validiert `ReplyCap`, Bounds (`checked_add`), Lower-Half-Grenze und `PTE_USER` (sowie `PTE_WRITABLE` bei `LEASE_WRITE`) und kopiert über die **Higher-Half Direct Physical Map** — ohne Kernel-Heap, ohne TLB-Shootdowns und ohne direkten Ring-0-Zugriff auf User-VAddrs (`SMAP`-kompatibel ohne `STAC`/`CLAC`-Risiko).

### 5.3 Stufe 3: Asynchrone Pulses & Shared-Memory-Ringbuffer

- **64-Bit-Pulses (`sys_pulse`):** Atomares `target.pending_pulses |= bits` (`O(1)`, koaleszierend, nicht blockierend). Weckt Zielprozess aus `RecvBlocked`.
- **Shared-Memory-Ringbuffer:** Zwei Prozesse mappen `SharedMem` per `sys_mem_map` für lockfreie SPSC-Ringe (`AtomicU32` `Acquire`/`Release`); `sys_pulse` dient als Doorbell (Basis für Block-I/O, Audio-Streams & Netzwerk-`PacketLease`-Übergabe gemäß [`NETWORK_SPEC.md`](NETWORK_SPEC.md)).

### 5.4 Zero-Syscall Read-Only Kernel-Pages (Capability-vDSO)

Für `date`/Profiler wird `ReadOnlyKernelPage(ClockPage)` gemappt (gespeist aus der bestehenden `HPET`/`PM_TMR`/`RDTSC`-Kalibrierung und `CMOS-RTC`-UTC-Basis von `ferrum-hal-clock`):

```rust
#[repr(C, align(4096))]
pub struct ClockPage {
    pub seq: core::sync::atomic::AtomicU64, // Gerade = konsistent, Ungerade = Kernel schreibt
    pub tsc_base: u64,                      // RDTSC-Wert am Kalibrierungspunkt
    pub monotonic_base_ns: u64,             // Monotone Nanosekunden seit Boot
    pub wall_offset_ns: i64,                // Offset zur Unix-Epoch (UTC)
    pub tsc_mult: u32,                      // Fixed-Point-Skalierungsfaktor
    pub tsc_shift: u32,                     // Bit-Shift für ((delta_tsc as u128 * mult) >> shift)
}
```

*`A1181`- & Overflow-Hinweis:* Der Userspace serialisiert `RDTSC` über **`lfence; rdtsc`** (nicht `rdtscp`, da Core 2 Duo dies nicht unterstützt!), rechnet in `u128` (`overflow-checks = true`-sicher!) und liest `seq` (`Acquire`) vor und nach den Feldern.

---

## 6. Lebenszyklus, Spawning & Supervisor-Fehlertoleranz

### 6.1 Zustandsautomat

| Zustand | Bedeutung | Mögliche Folgezustände |
| :--- | :--- | :--- |
| **`Created`** | PML4 & Stack angelegt, Handles gesetzt, noch nicht eingeplant | `Ready`, `Dead` |
| **`Ready`** | Lauffähig in der Prioritäts-Queue des Schedulers | `Running`, `Dead` |
| **`Running`** | Aktiv auf der CPU | `Ready`, `SendBlocked`, `RecvBlocked`, `ReplyBlocked`, `Faulted`, `Dead` |
| **`SendBlocked`** | Wartet darauf, dass Server `sys_recv` aufruft | `ReplyBlocked`, `Ready` (bei Timeout / `PeerDead`) |
| **`RecvBlocked`** | Wartet auf `sys_call` oder `pending_pulses` | `Running`, `Ready` |
| **`ReplyBlocked`** | Nachricht abgeliefert, Leases aktiv, wartet auf `sys_reply` | `Running`, `Ready` (bei Reply / `PeerDead`) |
| **`Faulted`** | CPU-Exception (`#PF`, `#GP`, `#UD`, `#DE`) oder Userspace-Panic; eingefroren | `Dead` (Supervisor entscheidet über Neustart) |
| **`Dead`** | Buddy-Frames, Slab-PCB, FPU-Puffer & RO-Refcount freigegeben, Generation verbrannt | — |

### 6.2 Prozess-Erzeugung (`sys_spawn`) & Crash-Isolation

- Kein `fork()`. `sys_spawn` nimmt `VerifiedElf` (`RIGHT_EXEC`), `applet_idx`, delegierbare Capabilities (`RIGHT_DELEGATE`), gedeckelte Priorität und optionale Stack-Seitenanzahl entgegen.
- Bei einer unbehandelten **Ring-3-Exception** (in [`arch/exceptions.rs`](../crates/kernel/src/arch/exceptions.rs) sauber über `CS & 3 == 3` von Kernel-Panics getrennt — **kein 2-Plane-Crash-Screen für User-Faults!**):
  1. Prozess einfrieren (`Faulted`), Vektor, `CR2` und `RIP` im PCB sichern.
  2. Alle blockierten Clients / offenen `ReplyCap`-Inhaber sofort mit `Err(PeerDead)` wecken.
  3. Dem `supervisor` `PULSE_CHILD_FAULT` senden (*Let it crash* + Neustart mit neuer `generation`).

---

## 7. `x86_64` Syscall-ABI (`SYSCALL`/`SYSRET`) & GDT-Umbau

### 7.1 GDT-Layout-Anpassung ([`crates/kernel/src/arch/gdt.rs`](../crates/kernel/src/arch/gdt.rs))

| Selektor | Deskriptor | Hinweis |
| :--- | :--- | :--- |
| `0x00` | Null-Deskriptor | — |
| `0x08` | Kernel-Code (`DPL=0`, 64-Bit) | `IA32_STAR[47:32] = 0x0008` |
| `0x10` | Kernel-Data (`DPL=0`) | `SYSCALL`-`SS = 0x10` |
| `0x18` (`0x1B` in Ring 3) | **User-Data (`DPL=3`)** *(neu!)* | `SYSRET`-`SS = 0x10 + 8 \| 3` (bei `IA32_STAR[63:48] = 0x0010`) |
| `0x20` (`0x23` in Ring 3) | **User-Code (`DPL=3`, 64-Bit)** *(neu!)* | `SYSRET`-`CS = 0x10 + 16 \| 3` |
| `0x28..0x37` | **64-Bit-TSS (`16 B`, `IST1` + `rsp0`)** | *Verschoben von `0x18` auf `0x28`!* |

### 7.2 MSR-, `SWAPGS`- & `SYSRET`-Sicherheitsregeln

- `IA32_EFER.SCE = 1`, `IA32_SFMASK` löscht `IF` (und `DF`/`TF`/`AC`, wichtig bei `SMAP` auf `A1502`!), `IA32_KERNEL_GS_BASE` zeigt auf die per-CPU-Struktur (`kernel_rsp`, `saved_user_rsp`).
- **Eintritt (`SYSCALL`):** Sofort `swapgs`, User-`RSP` sichern, Kernel-`RSP` laden (`SYSCALL` wechselt `RSP` nicht automatisch!).
- **Austritt (`SYSRET`):** **Pflichtprüfung** vor `sysretq`: `RCX` (User-`RIP`) muss kanonisch und `< 0x0000_8000_0000_0000` sein (Schutz gegen `#GP` in Ring 0 mit User-`RSP`!); bei Verstoß über `iretq` zurückkehren oder den Prozess faulten.

### 7.3 Bit-gepackte Register-Belegung

```text
RDI (sys_call Input, 64 Bit):
┌───────────────────────────┬──────────────────┬─────────────────┬────────────┐
│ Bits 0..31 (32 Bit)       │ Bits 32..47 (16) │ Bits 48..55 (8) │ 56..63 (8) │
│ target_handle: u32        │ op_code: u16     │ lease_count: u8 │ flags: u8  │
└───────────────────────────┴──────────────────┴─────────────────┴────────────┘
```

| Register | Richtung | Bedeutung |
| :--- | :--- | :--- |
| **`RAX`** | In / Out | In: Syscall-Nummer (`u64`) / Out: Statuscode (`0` = OK, negativ = `Errno`) |
| **`RDI`** | In / Out | In: Bit-gepacktes `target_handle \| op_code \| lease_count \| flags` / Out: `ReplyCap` oder Pulse-Maske |
| **`RSI`**, **`RDX`**, **`R10`**, **`R8`** | In / Out | Payload-Wörter `0..3` (Bytes `0..32`) |
| **`R9`** | In / Out | Payload-Wort `4` (`lease_count == 0`) **oder** `lease_ptr` (`lease_count > 0`) |
| **`RCX`, `R11`** | Clobbered | Hardware-reserviert für `SYSCALL`/`SYSRET` |
| **`RBX`, `RBP`, `R12`–`R15`** | Preserved | Callee-Saved (unverändert) |

### 7.4 Syscall-Katalog & Fehlercodes

| Nr. | Name | Funktion |
| :--- | :--- | :--- |
| `0` | `sys_exit(code)` | Beendet den Prozess (`Dead`), gibt Ressourcen frei, sendet ggf. `PULSE_CHILD_EXIT`. |
| `1` | `sys_yield()` | Gibt den Rest der laufenden Zeitscheibe freiwillig ab. |
| `2` | `sys_call(rdi_packed, w0..w3, w4_or_lease_ptr)` | Synchrones RPC (40 B Payload oder 32 B + `1..=4` Leases); blockiert bis `Reply`. |
| `3` | `sys_recv(pulse_mask, flags)` | Wartet auf `sys_call` oder Pulse aus `pulse_mask` (optional non-blocking). |
| `4` | `sys_reply(reply_cap, status, w0..w4)` | Sendet bis zu 40 B Antwort, konsumiert `reply_cap`, beendet Priority Inheritance. |
| `5` | `sys_pulse(handle, bits)` | Sendet nicht-blockierende 64-Bit-Event-Bits (`O(1)`). |
| `6` | `sys_lease_io(reply_cap, lease_idx, offset, buf, len, dir)` | Liest/schreibt aktiven Client-Lease via Direct Physical Map (Single-Copy). |
| `7` | `sys_spawn(verified_elf_handle, applet_idx, caps_ptr, caps_len, cfg)` | Erzeugt Prozess in `O(1)` aus `VerifiedElf` (RO-Code-Sharing, PML4, optional `PCID`). |
| `8` | `sys_mem_map(mem_or_kpage_handle, hint_vaddr, flags)` | Mappt/unmappt `SharedMem` oder `ReadOnlyKernelPage` in die Lower Half. |
| `9` | `sys_elf_verify(elf_ptr, elf_len)` | Prüft ELF64, `W^X` und Ed25519-Signatur einmalig; liefert `VerifiedElf`-Handle. |

Fehlercodes (`RAX < 0`): `-1 InvalidHandle`, `-2 PeerDead`, `-3 InvalidArgs`, `-4 OutOfMemory`, `-5 InvalidElf`, `-6 WouldDeadlock`, `-7 Timeout`, `-8 LeaseBounds`, `-9 InvalidSignature`, `-10 InvalidApplet`.

---

## 8. Performance-Ziele & Sicherheits-Profile

Zielwerte für die `RDTSC`-Micro-Benchmark-Suite (Referenz: `~3 GHz` `x86_64` mit `PCID`, z. B. `A1425`/`A1502`; auf **`A1181` Core 2 Duo** ohne `PCID`/AVX werden eigene Baseline-Werte protokolliert):

| Metrik | Zielwert (`~3 GHz`, mit `PCID`) | Architektonischer Haupthebel |
| :--- | :--- | :--- |
| **Register-IPC-Roundtrip (`call` + `reply`, 32–40 B)** | `< 1,0 µs` (`~1.000–3.000 Zyklen`) | GPR-Fast-Path + Direct Handoff + `PCID` (`NOFLUSH`) |
| **Prozess-Lebenszyklus (`spawn` → `mem` → `exit`)** | `< 40 µs` | `VerifiedElf`-Caching + RO-Code-Sharing + kein Dynamic Linker |
| **RAM-Overhead pro laufender Prozess-Instanz** | `~56–80 KiB` *(bei `16-KiB`-Kernel-Stack)* bzw. `~28–44 KiB` *(bei `8-KiB`-Syscall-Stack)* | Slab-PCB + 4-Level-Paging + geteilte `.text`/`.rodata`-Frames |
| **Zero-Syscall Zeitabfrage (`ClockPage`)** | `15–30 ns` | `ReadOnlyKernelPage` + `Seqlock` + `lfence; rdtsc` |
| **Einmalige Image-Verifikation (`sys_elf_verify`)** | `50–100 µs` *(auf `A1181` real zu messen!)* | Kanonischer `SHA-512`-Hash + `ed25519::verify_strict_chunks` |

**KPTI-Option:** Standardmäßig geteilte Higher-Half-PML4 (kein `CR3`-Wechsel beim Syscall). Optionales Compile-Time-Profil (`cfg(feature = "kpti")`) für nicht-vertrauenswürdigen Code (hardwarebedingter Faktor ~2–4× Syscall-Latenz).

---

## 9. Referenz-Ablauf (`coreutils.elf`: `mem` & `date`)

1. **Einmaliges Verifizieren beim Systemstart:** `init` lädt die signierte Multi-Entry-Datei `coreutils.elf` (Applet `0 = "mem"`, Applet `1 = "date"`) und ruft einmalig `sys_elf_verify` auf. Der Kernel prüft `W^X`, `AppletEntry`-Grenzen und Ed25519-Signatur und liefert ein `VerifiedElf`-Handle an die Shell.
2. **Aufruf von `mem` (Register-RPC + Lease-TTY):**
   - `sys_spawn(coreutils_elf, 0, caps=[CAP_TTY_OUT, CAP_MEM_RO])` (`O(1)`).
   - `mem` liest per `sys_call(CAP_MEM_RO, OP_QUERY_HEAP_STATS, lease_count=0)` den `32-Byte`-`HeapSnapshot` (0 Bytes Kernel-Heap) in `RSI`/`RDX`/`R10`/`R8`.
   - Formatierung auf dem User-Stack (`[u8; 256]`) und Ausgabe per `LEASE_READ` an `CAP_TTY_OUT`, danach `sys_exit(0)`.
3. **Aufruf von `date` (Zero-Syscall `ClockPage` + Lease-TTY):**
   - `sys_spawn(coreutils_elf, 1, caps=[CAP_TTY_OUT, CAP_CLOCK_PAGE])` (`.text`/`.rodata` physisch geteilt; kein Zugriff auf `CAP_MEM_RO`).
   - Mapping von `CAP_CLOCK_PAGE` als `USER | RO | NX`; UTC-Zeitabfrage per `Seqlock` + `lfence; rdtsc` (~20 ns ohne Syscall), Übergabe per `LEASE_READ` an `CAP_TTY_OUT`, danach `sys_exit(0)`.

---

## 10. Vorgeschlagener M10-Phasenschnitt (für spätere `docs/planning/M10.md`)

1. **Phase 1 – Higher-Half-Kernel & Direct Physical Map (`kernel.ld`, `ferrum-boot`, `trampoline32.rs`, `mm/paging.rs`):** Umstellung von Identity `@ 0x0400_0000` auf Higher-Half + `0xFFFF_8000_0000_0000`, `PTE_USER`, `rwx_pages == 0` & `PAT-WC` Regression.
2. **Phase 2 – GDT (`0x18`/`0x20`/`0x28`), `SYSCALL`/`SYSRET`, `SWAPGS`, `SMEP`/`SMAP`/`PCID`:** CPUID-geprüfte Aktivierung über `A1181`..`A1502`, kanonischer `RCX`-Check, Ring-3-Exception-Isolation (`CS & 3 == 3`).
3. **Phase 3 – `ELF64`-Verifier (`#![forbid(unsafe_code)]`), `PT_NOTE` (`SIG1`/`APP1`) & `VerifiedElf`-Cache:** Wiederverwendung von `ferrum_common::ed25519`, `32-B`-`AppletEntry`, RO-Code-Sharing, Signing-Skript.
4. **Phase 4 – `Process`, `HandleTable`, `sys_spawn` & Preemption (`FXSAVE`/`XSAVE`):** Integration neben dem bestehenden `CoopScheduler` (`1000-Hz`-LAPIC-Timer), Priority Inheritance, `PeerDead`-Recovery.
5. **Phase 5 – 3-stufiges IPC (`CALL`/`RECV`/`REPLY`, Leases, Pulses, `SharedMem`) & `ClockPage`:** Single-Copy über Direct Physical Map (`SMAP`-sicher!), `lfence; rdtsc`.
6. **Phase 6 – Referenz-`coreutils.elf` (`mem`, `date`), `RDTSC`-Benchmarks & QEMU-Matrix:** Verifikation auf `core2duo` (`A1181`, ohne `PCID`), `ivy` (`A1278`/`A1425`, `PCID` ohne `INVPCID`) und `broadwell` (`A1502`, `PCID` + `INVPCID` + `SMAP`).
