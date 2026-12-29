# ϜerrumΩΣ — Prozess-, ELF64- & IPC-Spezifikation (RFC-001 v2.0, Ist-Stand `v0.11.0`)

| Feld | Wert |
| :--- | :--- |
| **Projekt** | ϜerrumΩΣ (`#![no_std]` Rust) |
| **Roadmap-Einordnung** | **Milestone M11 / `v0.11.0`** (baut auf der Higher-Half-Vorarbeit & `cpu_virt`/`dma_phys`-Entkopplung aus [`planning/M10.md`](../planning/M10.md) auf; vgl. [`planning/M11.md`](../planning/M11.md) & [`roadmap.md`](../roadmap.md)) |
| **Microkernel-Stufenplan** | **Zweiphasig (`Phase A` & `Phase B`, vgl. §10):** **M11 realisiert `Phase A`** (hardwarefreie Ring-3-Prozesse, 8 signierte Multi-Entry-Utilities, `__discover`-Protokoll, Ring-3-Pipe-Filter, `14` capability-isolierte `KernelService`-Gateways ohne MMIO-/IRQ-/DMA-Rechte in Ring 3). **`Phase B`** (Ring-3-Bus-/DMA-/IRQ-Treiber + Intel-VT-d) folgt unmittelbar in **Milestone M12 (`v0.12.0`)**. |
| **Zielhardware** | Intel-`x86_64`-MacBooks: **A1181** (`MacBook5,2`), **A1278** (`MacBookPro9,2`), **A1425** (`MacBookPro10,2`), **A1502** (`MacBookPro12,1`), später **A1708** |
| **Zielarchitektur** | `x86_64`, **Higher-Half-Kernel (`VMA 0xFFFF_FFFF_8400_0000`, `LMA 0x0400_0000`) + Direct Physical Map (`0xFFFF_8000_0000_0000`)**, Ring 0 / Ring 3 |
| **Binärformat** | `ELF64` (statisch gelinkt, Target [`targets/x86_64-unknown-none-user-sse2.json`](../../targets/x86_64-unknown-none-user-sse2.json), `W^X`, Ed25519-signiert per `PT_NOTE` `SIG1`/`APP1`, Multi-Entry-fähig) |
| **Speicher-Backend** | [`mm/buddy.rs`](../../crates/kernel/src/mm/buddy.rs) (`ZoneDma32`/`ZoneNormal`, `MAX_ORDER = 12`) + [`mm/slub.rs`](../../crates/kernel/src/mm/slub.rs) (`8..=2048 B`) |
| **Architektur-Basis** | Synchrones IPC & `SMAP`-sichere Leases (Hubris) + Pulses & transitive Priority Inheritance (QNX) + dynamische `__discover`-Utility-Registry |
| **Performance-Erweiterungen** | `VerifiedElf`-Caching (`MAX_CACHED_ELFS = 32`), RO-Code-Sharing (`ZoneNormal >= 4 GiB` bevorzugt), **`Parked`-Hüllen-Recycling** (`8` Slots, `5 s` Idle-TTL + `O(1)`-OOM-Shrinker), `PCID`/`INVPCID` (CPUID-geprüft), Capability-vDSO (`ClockPage` mit `Seqlock` + `lfence; rdtsc`) |
| **Status** | **v2.0 — Implementierter Ist-Stand (`v0.11.0`, `Phase A` aktiv, Host- & `9/9`-QEMU-Smoke verifiziert; finale MacBook-Hardware-Messungen offen)** |

---

## 0. Umsetzungsstand & Abgleich zum Ursprungsentwurf (RFC-001 v1.1 → v2.0)

Diese Tabelle dokumentiert den realen Code-Stand in `v0.11.0` gegenüber den früheren Entwurfsannahmen:

| Thema | Ursprungsentwurf (`RFC-001 v1.1/v1.2`) | Implementierter Ist-Stand (`v0.11.0`) |
| :--- | :--- | :--- |
| **Kernel-Adressraum** | Higher-Half-Migration als Vorbedingung geplant | **Aktiv umgesetzt:** [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld) linkt Higher-Half ab `VMA 0xFFFF_FFFF_8400_0000` (`KERNEL_VIRT_OFFSET = 0xFFFF_FFFF_8000_0000`, `LMA 0x0400_0000`), [`mm/paging.rs`](../../crates/kernel/src/mm/paging.rs) mappt die Direct Physical Map auf `PML4[256]` (`DIRECT_PHYS_MAP_OFFSET = 0xFFFF_8000_0000_0000`, `0..512 GiB`) und schützt `KERNEL_EFI_PML4` (inkl. `EfiRuntimeServicesCode` `R+X`, `rwx_pages == 0`). `.note.ferrum` bleibt erhalten. |
| **GDT & `SYSRET`-Selektoren** | TSS-Umzug auf `0x28` geplant | **Aktiv umgesetzt:** [`arch/gdt.rs`](../../crates/kernel/src/arch/gdt.rs) nutzt `7 × u64 = 56 B` (`0x08` Kernel-CS, `0x10` Kernel-DS, `0x18\|3` User-DS, `0x20\|3` User-CS, `0x28..0x37` 16-B-TSS mit `IST1` `32 KiB` & `rsp0`). |
| **`PCID`, `INVPCID`, `SMEP`, `SMAP`, `RDTSCP`** | CPUID-Gating gefordert | **Aktiv umgesetzt:** [`arch/cpu_caps.rs`](../../crates/kernel/src/arch/cpu_caps.rs) steuert `PCID`/`INVPCID`/`SMEP`/`SMAP` je Target (`A1181`: kein `PCID`/`INVPCID`/`SMEP`/`SMAP`/`RDTSCP`; `A1278`/`A1425`: `PCID` + `SMEP`; `A1502`: `PCID` + `INVPCID` + `SMEP` + `SMAP`). Alle 8 Ring-3-Utilities nutzen SSE2-Basis-ISA (`0` AVX/SSE4.1/`rdtscp` per `llvm-objdump` verifiziert). |
| **ELF64-Verifier & Ed25519 (`SIG1`/`APP1`)** | `PT_NOTE`-Signierung + `32-B`-`AppletEntry` | **Aktiv umgesetzt:** `#![forbid(unsafe_code)]`-Verifier in [`crates/common/src/uelf.rs`](../../crates/common/src/uelf.rs) + [`elf_verify.rs`](../../crates/common/src/elf_verify.rs) mit [`ed25519::verify_strict_with`](../../crates/common/src/ed25519.rs), `FerrumSigNote` (`92 B`), `AppletEntry` (`32 B`, padding-frei, `MAX_APPLETS = 16`, `MAX_LOAD_SEGMENTS = 8`), Signing-Pipeline [`scripts/sign-user-elf.py`](../../scripts/sign-user-elf.py). |
| **FPU/SSE/AVX & Zero-SIMD-IRQs** | Per-Prozess `FXSAVE`/`XSAVE` gefordert | **Aktiv umgesetzt:** [`proc/fpu.rs`](../../crates/kernel/src/proc/fpu.rs) (`1024 B`, 64-B-aligned): `FXSAVE64`/`FXRSTOR64` auf `A1181` (`XSAVE` per `cfg` ausgeschlossen), CPUID-geprüftes `XSAVE64`/`XRSTOR64` (`XCR0=0x7`) ab `A1278`, deterministischer Clean-State (`FCW=0x037F`, `MXCSR=0x1F80`, `xstate_bv=0x3`). Hardware-IRQ-Stubs in [`arch/irq.rs`](../../crates/kernel/src/arch/irq.rs) bleiben Zero-SIMD. |
| **Userspace-ABI, Auto-Discovery & 8 Utilities** | Nur 2-Applet-Referenz `coreutils.elf` (`mem`, `date`) beschrieben | **Erweitert & aktiv umgesetzt:** Gemeinsamer ABI-Vertrag in [`crates/common/src/uabi.rs`](../../crates/common/src/uabi.rs) & [`uabi_wire.rs`](../../crates/common/src/uabi_wire.rs) + Userspace-Runtime [`crates/user-rt`](../../crates/user-rt). **8 signierte Utilities** unter `/boot/efi/EFI/FERRUM/*.elf` registrieren **70 Befehle** per `__discover` (`OP_DISCOVER_BATCH`) an [`shell/registry.rs`](../../crates/kernel/src/shell/registry.rs) (Capability-Firewall). Alle Pipe-Filter (`grep`, `head`, `tail`, `wc`, `xxd`) laufen über `OP_EXEC_READ_STDIN` in Ring 3 (`shellutils.elf`), `cpuid` läuft 100 % nativ in Ring 3 (`cpuutils.elf`). Ring 0 behält **ohne Notfall-Fallback** nur `run`, `watch`, `trap`, Dateiumleitungen (`>`/`>>`) und Vim-`:`-Befehle. |
| **Ring-0-Pseudo-Inboxes (`Phase A`)** | Nur `HeapStatsReadOnly` & `TtyWriteOnly` skizziert | **Erweitert & aktiv umgesetzt:** `14` capability-isolierte `KernelServiceKind`-Gateways auf den festen Handle-Slots `0..=14` unter [`ipc/gateways/`](../../crates/kernel/src/ipc/gateways/mod.rs), gebunden über `ActiveShellContextGuard` + `PendingShellAction`. |
| **Ausführungsmodell & `Parked`-Pool** | Preemptiver Scheduler + `Parked`-Pool | **Aktiv umgesetzt:** Synchroner Ring-3-Lauf über `run_process_sync` / `enter_ring3_trampoline` ([`proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs), `RING3_SLICE_LIMIT_MS = 50 ms`) neben dem `1000-Hz`-Ring-0-`CoopScheduler`; `ParkedPool` ([`proc/parked.rs`](../../crates/kernel/src/proc/parked.rs): `8` Slots, `5.000 ms` Idle-TTL, `O(1)`-OOM-Shrinker); 3-Stufen-IPC ([`sync_rpc.rs`](../../crates/kernel/src/ipc/sync_rpc.rs), [`lease.rs`](../../crates/kernel/src/ipc/lease.rs), [`pulse.rs`](../../crates/kernel/src/ipc/pulse.rs), [`shmem.rs`](../../crates/kernel/src/ipc/shmem.rs)). |

---

## 1. Architektur-Leitbild & Adressierung der Nachteile

ϜerrumΩΣ kombiniert die deterministische, heapfreie IPC-Mechanik von **Hubris** mit dem echtzeitfähigen Rendezvous- und Pulse-Modell von **QNX Neutrino** sowie einer kryptografisch gesicherten, dynamischen Utility-Discovery:

| Ursprung | Nachteil im Vorbild | Gelöste Umsetzung in ϜerrumΩΣ (`v0.11.0`) |
| :--- | :--- | :--- |
| **Hubris** | Rein statische Build-Time-Konfiguration | Dynamisches Spawning Ed25519-verifizierter **ELF64**-Binaries per `sys_spawn` (kein `fork()`), Boot-Auto-Discovery aller `*.elf` unter `/boot/efi/EFI/FERRUM/`. |
| **Hubris** | Nur MPU-Schutz, kein voller virtueller Adressraum | Volle **x86_64-MMU** (eigene 4-Level-`PML4` pro Prozess) mit CPUID-geprüftem **`PCID`/`INVPCID`** gegen TLB-Flushes. |
| **Hubris / QNX** | Synchrones IPC blockiert bei asynchronen Events oder hohem Durchsatz | Ergänzung um nicht-blockierende **64-Bit-Pulses** (`O(1)`) und **RAM-`SharedMem`-Mappings** (`sys_mem_map`). |
| **QNX** | Gefahr von Deadlocks bei zyklischem `Send` oder abgestürzten Servern | Einmalige **`ReplyCap`**s, `WouldDeadlock`-Erkennung, Timeouts und sofortiges `PeerDead`-Aufwecken bei Faults/Exit. |
| **QNX** | Priority Inversion bei gemeinsam genutzten Servern | **Transitive Priority Inheritance** (bis Tiefe `MAX_PI_CHAIN_DEPTH = 4`) entlang aktiver `Call`-/`Reply`-Ketten. |
| **QNX / Linux** | POSIX-Altlasten (`fork`, globale Pfade, `/proc`-Textparsing, Dynamic Linker) | Striktes **Capability-Modell** (*No Ambient Authority*), statische SSE2-ELF64-Images, binäre `#[repr(C)]`-Wire-Structs ([`uabi_wire.rs`](../../crates/common/src/uabi_wire.rs)). |
| **macOS / Signing** | Hoher Spawn-Overhead durch wiederholte Signatur- & Loader-Prüfung | **Einmalige Ed25519-Prüfung** in unveränderliches `VerifiedElf`-Objekt (`MAX_CACHED_ELFS = 32`) + Multi-Entry-ELF + RO-Code-Sharing. |
| **Spawn-per-Command** | Page-Table- & Buddy-Churn bei hochfrequenten Kurzläufern (`watch`, Pipes) | **`Parked`-Warm-Hüllen-Pool** (`8` Slots, `5 s` Idle-TTL + `O(1)`-OOM-Shrinker) hält `PML4` + `PCID` + Stacks bei vollem `.data`/`.bss`/`HandleTable`/FPU-Reset warm. |
| **Microkernel-IPC** | Syscall-Overhead bei hochfrequenten Zeitabfragen | Capability-basierte **`ReadOnlyKernelPage(ClockPage)`** mit `Seqlock` + `lfence; rdtsc` (Zero-Syscall vDSO-Pendant). |

> [!IMPORTANT]
> **Microkernel-Scope `Phase A` (M11) vs. `Phase B` (M12):**
> In **`v0.11.0` (`Phase A`)** besitzt **kein** Ring-3-Prozess direkte MMIO-, Interrupt- oder Bus-Master-DMA-Privilegien. Alle Hardwaretreiber (PCI/ECAM, USB `xHCI`/`EHCI`/`OHCI`, Storage `AHCI`/`NVMe`/`USB-BOT`, Audio `HDA`, `SMC`, `FAT32`/`exFAT`-VFS, `Forge Glass`-HUD) verbleiben in Ring 0 und werden den 8 Ring-3-Utilities ausschließlich über capability-geprüfte `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“) zugänglich gemacht (Details siehe **§4.4** & **§10**).

---

## 2. Prozess-Modell & Identität

Ein Prozess ist in ϜerrumΩΣ eine isolierte **1:1-Besitz- und Ausführungseinheit** in Ring 3 (`MAX_PROCESSES = 32` gleichzeitige Slots in `PROCESS_TABLE: IrqSpinLock<ProcessTable>`).

### 2.1 Generationsbasierte Identität (Anti-ABA)

Um bei Slot-Reuse, Supervisor-Recovery und `Parked`-Übergängen Verwechslungen mit veralteten Handles auszuschließen, trägt jede [`ProcessId`](../../crates/kernel/src/proc/handle.rs) einen 16-Bit-Generationszähler (`pack()` → `(generation << 16) | slot` für `PerCpuSyscallData.current_pid_raw`):

```rust
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ProcessId {
    pub slot: u16,       // Index 0..32 in ProcessTable (u16::MAX = INVALID)
    pub generation: u16, // Bei jedem Spawn & Parked-Übergang mit wrapping_add(1) rotiert (nie 0)
}
```

### 2.2 Process Control Block (PCB, [`crates/kernel/src/proc/table.rs`](../../crates/kernel/src/proc/table.rs))

PCBs werden **niemals** per `Box::new(Process::new())` auf dem `16-KiB`-Kernel-Stack konstruiert, sondern ausschließlich über `Process::alloc_boxed` (`alloc_zeroed` + `Process::init_in_place` mit explizitem `ptr::write` für alle Enum-, `Option`- und `Vec`-Felder sowie `HandleTable::init_in_place` — immun gegen die `alloc_zeroed`-Niche-Falle). Jede User-`PML4` kopiert `PML4[256..512]` von `KERNEL_MASTER_PML4` und besitzt einen eigenen guard-geschützten `16-KiB`-Kernel-Syscall-Stack (`TSS.rsp0` & `PerCpuSyscallData.kernel_rsp`), einen User-Stack ab `USER_STACK_TOP = 0x0000_7FFF_FFFF_F000` (`4..=16` Seiten + `4-KiB`-Guard-Page) sowie einen 64-B-aligned `1024-B`-FPU/SIMD-Bereich (`fpu_state_phys`).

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
    pub effective_priority: u8,          // Priority Inheritance (bis Tiefe 4)
    pub pml4_phys: u64,                  // Physische Adresse der 4-Level-PML4
    pub pcid: u16,                       // 1..=4095 (0 auf CPUs ohne PCID wie A1181)
    pub applet_idx: u16,                 // Entry-Index im VerifiedElf (Match-Key für ParkedPool)
    pub stack_pages: u16,                // Allokierter User-Stack in 4-KiB-Seiten (Default 4, max 16)
    pub has_supervisor_ctrl: bool,       // Steuert Anti-Zombie-Auto-Reaping
    pub kernel_stack_block_phys: u64,    // 16-KiB-Kernel-Syscall-Stack (+ Guard-Page)
    pub kernel_stack_guard_phys: u64,
    pub kernel_stack_top: u64,           // Geladen in TSS.rsp0 & PerCpuSyscallData.kernel_rsp
    pub fpu_state_phys: u64,             // 64-B-aligned 1024-B FXSAVE/XSAVE-Puffer
    pub parked_deadline_ms: u64,         // Ablaufzeitpunkt im ParkedPool (0 wenn aktiv)
    pub context: CpuContext,
    pub saved_frame: SyscallFrame,       // Kompletter User-Registerzustand für SYSCALL/IRETQ
    pub handles: HandleTable,            // Feste 32-Slot-Capability-Tabelle
    pub pending_pulses: u64,             // 64-Bit-Bitmaske für asynchrone Events
    pub active_leases: [LeaseDesc; 4],   // Gültige Leases während ReplyBlocked
    pub active_lease_count: u8,
    pub supervisor: Option<ProcessId>,   // Empfänger von PULSE_CHILD_EXIT / PULSE_CHILD_FAULT
    pub exit_code: i64,
    pub fault_info: Option<UserFaultInfo>,
    pub image_arc: Option<Arc<VerifiedElfObject>>,
    pub user_stack_frames: Vec<u64>,
    pub rw_mappings: Vec<ProcessRwMapping>,
    pub dyn_mappings: Vec<DynamicMapping>,
    // Zero-Heap-IPC-Zustandsfelder:
    pub ipc_reply_token: u64,
    pub ipc_wait_target: Option<ProcessId>,
    pub ipc_deadline_ms: u64,
    pub ipc_pulse_mask: u64,
    pub ipc_msg_words: [u64; 5],
    pub ipc_msg_op: u16,
    pub ipc_msg_lease_count: u8,
    pub ipc_msg_flags: u8,
    pub ipc_msg_sender: Option<ProcessId>,
    pub ipc_status: i64,
    pub pi_boost_from: Option<ProcessId>,
}
```

*Ausführung neben dem Ring-0-`CoopScheduler`:* Der bestehende kooperative `1000-Hz`-[`CoopScheduler`](../../crates/kernel/src/sched/mod.rs) bedient in `Phase A` weiterhin die Hardware-/UI-Wartungsjobs in Ring 0. Ring-3-Utility-Aufrufe laufen über [`run_process_sync`](../../crates/kernel/src/proc/sched_proc.rs) (`enter_ring3_trampoline` mit Kernel-FPU-Sicherung `KERNEL_FPU_SAVE`, `RING3_SLICE_LIMIT_MS = 50 ms` Zeitscheibenbegrenzung und `ActiveShellContextGuard` für synchrone Gateway-Calls).

---

## 3. ELF64-Binärformat, Signatur, Multi-Entry & Speicherlayout

Alle Ring-3-Utilities werden gegen das Custom-Target [`targets/x86_64-unknown-none-user-sse2.json`](../../targets/x86_64-unknown-none-user-sse2.json) (SSE2-Basis-ISA, `0` AVX/SSE4.1/`rdtscp` für `A1181`..`A1502`) und die Runtime [`crates/user-rt`](../../crates/user-rt) statisch gebaut, über [`scripts/sign-user-elf.py`](../../scripts/sign-user-elf.py) mit `APP1`- und Ed25519-`SIG1`-`PT_NOTE`s versehen und beim Boot von `/boot/efi/EFI/FERRUM/*.elf` (FAT32-ESP) geladen. Section Headers werden ignoriert (`e_shnum == 0` nach dem Strippen).

### 3.1 Strikte ELF64-Validierungsregeln ([`crates/common/src/uelf.rs`](../../crates/common/src/uelf.rs))

Der `#![forbid(unsafe_code)]`-Verifier (`verify_user_elf64_into`, `overflow-checks`-fest per `checked_add`/`checked_sub`) prüft folgende Invarianten **vor** jeder Buddy-Allokation (`UserElfError` bei Verstoß):

1. **Header-Validierung:** Magic `\x7FELF`, `EI_CLASS = ELFCLASS64 (2)`, `EI_DATA = ELFDATA2LSB (1)`, `e_machine = EM_X86_64 (62)`.
2. **Binärtyp:** Nur `ET_EXEC` (Basis `0x0040_0000`) oder statisches `ET_DYN` ohne `PT_INTERP` (`UserElfError::InterpForbidden`).
3. **Segment-Alignment & Limits:** Maximal `MAX_LOAD_SEGMENTS = 8` `PT_LOAD`-Segmente, jeweils `p_align >= 4096`, `p_offset % 4096 == p_vaddr % 4096`, keine virtuellen Überlappungen (`SegmentOverlap`).
4. **Adressraum-Grenzen:** Alle `PT_LOAD`-Bereiche (`p_vaddr .. p_vaddr + p_memsz`), `e_entry` und alle `AppletEntry.entry_vaddr` liegen strikt in `0x0000_0000_0040_0000 ..= 0x0000_3FFF_FFFF_FFFF`; jeder Einstiegspunkt liegt in einem `PF_R | PF_X`-Segment (`InvalidEntryPoint`).
5. **`W^X`-Zwang:** `PF_W | PF_X` wird mit `WritableExecutable` abgelehnt:
   - `PF_R | PF_X` (`.text`) → `PTE_PRESENT | PTE_USER` *(physisch geteilt via RO-Code-Sharing)*
   - `PF_R` (`.rodata`) → `PTE_PRESENT | PTE_USER | PTE_NX` *(physisch geteilt via RO-Code-Sharing)*
   - `PF_R | PF_W` (`.data`, `.bss`) → `PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX` *(pro Prozess kopiert)*
6. **Zero-Fill:** `p_filesz .. p_memsz` (`.bss`) sowie ungenutzte Seitenränder werden vor dem Mapping vollständig genullt.

### 3.2 Kryptografische Signatur (`PT_NOTE` + Ed25519)

Die Ed25519-Signatur (`DEFAULT_USER_ELF_KEY_ID = 1`, Dev-Public-Key aus `target/dev-keys/user-signing.pub` bzw. Release-Key aus `config/kernel-signing.pub`, eingebettet als `EMBEDDED_USER_ELF_SIGNING_PUBKEY`) liegt in einem nicht-ladbaren `PT_NOTE`-Program-Header (`p_type = 4`):

```rust
pub const FERRUM_NOTE_NAME: [u8; 8] = *b"FERRUM\0\0";
pub const NOTE_TYPE_SIG1: u32 = 0x5349_4731;     // "SIG1" (User-ELF64)
pub const NOTE_TYPE_APPLETS1: u32 = 0x4150_5031; // "APP1" (Multi-Entry-Tabelle, max 16 Einträge)

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FerrumSigNote {
    pub namesz: u32,         // 8
    pub descsz: u32,         // 72 (size_of::<FerrumSigDesc>())
    pub note_type: u32,      // NOTE_TYPE_SIG1
    pub name: [u8; 8],       // b"FERRUM\0\0"
    pub desc: FerrumSigDesc, // Offset 20..92 (gesamt 92 B, Compile-Time assert!)
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FerrumSigDesc {
    pub version: u16,        // 1
    pub flags: u16,          // Policy-Flags
    pub key_id: u32,         // Standard: 1 (geprüft gegen expected_key_id)
    pub signature: [u8; 64], // Ed25519-Signatur
}
```

#### Kanonischer Hash-Input ([`ed25519::verify_strict_with`](../../crates/common/src/ed25519.rs))

1. **Domain-Separator:** `ELF_SIG_DOMAIN = b"ferrum-elf64-v1\0"`
2. **Header- & Signatur-Metadaten:** `ehdr.e_entry`, `desc.version`, `desc.flags`, `desc.key_id` (Little-Endian)
3. **Optionale Applet-Tabelle (`APP1`):** Anzahl der Einträge (`u32` LE) + exakte Bytes aller padding-freien `32-B`-`AppletEntry`-Structs (`_pad == 0` erzwungen!)
4. **Alle `PT_LOAD`-Segmente in Program-Header-Reihenfolge:**
   - `p_vaddr`, `p_memsz`, `p_filesz`, `p_flags`, `p_align` (Little-Endian, ohne `p_offset`)
   - Exakter Datei-Slice `elf_bytes[p_offset .. p_offset + p_filesz]`

### 3.3 Multi-Entry-ELF & `VerifiedElf`-Cache ([`proc/elf_cache.rs`](../../crates/kernel/src/proc/elf_cache.rs))

Jedes Utility bündelt verwandte Befehle als signierte `APP1`-Einträge (Applet `0` ist konventionell immer `__discover` mit exklusivem `CAP_BIT_DISCOVERY`):

```rust
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AppletEntry {
    pub name: [u8; 16],     // Offset  0..16: Null-terminiert, z. B. b"__discover\0..."
    pub entry_vaddr: u64,   // Offset 16..24: Einstiegspunkt in PF_R | PF_X Segment
    pub required_caps: u32, // Offset 24..28: Kryptografisch signierte Capability-Obergrenze!
    pub stack_pages: u16,   // Offset 28..30: User-Stack in 4-KiB-Seiten (Default: 4 = 16 KiB)
    pub _pad: u16,          // Offset 30..32: Explizit 0 (Compile-Time size_of == 32)
}
```

- **`VerifiedElfCache` (`MAX_CACHED_ELFS = 32`):** Beim Boot (oder per `sys_elf_verify`) prüft `verify_and_cache_elf` das ELF einmalig, alloziert unveränderliche RO-Frames (bevorzugt aus `ZoneNormal >= 4 GiB`, Fallback `ZoneDma32`) sowie `.data`-Vorlagen und speichert ein `Arc<VerifiedElfObject>` unter einer `ElfObjectId`.
- **RO-Code-Sharing & `O(1)`-Spawn:** Jeder `sys_spawn` (bzw. `run_elf_applet_with_stdin`) überspringt Parsing und Ed25519 vollständig, mappt die geteilten RO-Frames per Referenzzähler in die Ziel-`PML4` und klont nur `.data`/`.bss` sowie den User-Stack.

### 3.4 Aktives Virtuelles Adressraum-Layout

| Virtueller Adressbereich | Nutzung | Page-Flags | Sichtbarkeit |
| :--- | :--- | :--- | :--- |
| `0x0000_0000_0000_0000` – `0x0000_0000_003F_FFFF` | Unmapped Null-Guard (`4 MiB`) | Nicht gemappt | `#PF` bei Null-Dereferenz |
| `0x0000_0000_0040_0000` – `0x0000_3FFF_FFFF_FFFF` | User-ELF64 `PT_LOAD`-Segmente | `W^X` + `PTE_USER` | RO geteilt / RW exklusiv |
| `0x0000_4000_0000_0000` – `0x0000_6FFF_FFFF_FFFF` | Dynamisches `sys_mem_map`-Fenster (`SharedMem` & `ClockPage`) | `USER \| NX` (+ `RW` nur bei `SharedMem`) | Capability-basiert, beim Parken entmappt |
| `0x0000_7FFF_F000_0000` – `0x0000_7FFF_FFFF_EFFF` | User-Stack (abwärts ab `0x0000_7FFF_FFFF_F000`, `4..=16` Seiten) + `4-KiB`-Guard | `USER \| RW \| NX` | Prozess-exklusiv |
| `0xFFFF_8000_0000_0000` – `0xFFFF_807F_FFFF_FFFF` | **Higher-Half Direct Physical Map** (`PML4[256]`, `0..512 GiB`) | `RING0 \| RW \| NX` *(MMIO: `UC`, GOP: `PAT-WC`)* | Kernel-global (in alle User-PML4s kopiert) |
| `0xFFFF_FFFF_8400_0000` – `0xFFFF_FFFF_FFFF_FFFF` | **Higher-Half-Kernel** (`PML4[511]`, `LMA 0x0400_0000`, `16-KiB`-Stack + `4-KiB`-Guard) | `RING0` (`W^X`, `rwx_pages == 0`) | Kernel-global |

### 3.5 TLB- & Hardware-Schutz-Strategie ([`arch/cpu_caps.rs`](../../crates/kernel/src/arch/cpu_caps.rs))

| Hardware-Profil | `PCID` (`CR4.PCIDE`) | `INVPCID` | `SMEP` | `SMAP` | `FXSAVE`/`XSAVE` |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **`A1181`** (Core 2 Duo) | nein (`CR3`-Flush) | nein | nein | nein | `FXSAVE64`/`FXRSTOR64` (`SSE2`) |
| **`A1278` / `A1425`** (Ivy Bridge) | ja (`pcid 1..=4095`) | nein (`CR3` ohne Bit 63) | ja | nein | `XSAVE64`/`XRSTOR64` (`XCR0=0x7`) |
| **`A1502`** (Broadwell) | ja (`pcid 1..=4095`) | ja (gezielt je PCID/VA) | ja | ja (`SMAP`-sichere Leases!) | `XSAVE64`/`XRSTOR64` (`XCR0=0x7`) |

---

## 4. Capability- & Handle-System (`No Ambient Authority`)

Jeder Prozess besitzt eine feste 32-Slot-[`HandleTable`](../../crates/kernel/src/proc/handle.rs) (`MAX_HANDLES = 32`). Nicht angeforderte Slots bleiben `HandleEntry::Empty`. Delegation (`CapDelegationSpec` bei `sys_spawn`) ist strikt **Attenuation-Only**: Rechte dürfen niemals eskaliert werden, `ReplyCap` ist niemals delegierbar, und `ReadOnlyKernelPage` darf niemals `RIGHT_WRITE` erhalten.

### 4.1 Handle-Typen & Rechte-Bitmaske (`Rights: u16`)

- **Handle-Typen:** `Endpoint { target, rights }`, `ReplyCap { client, token }` (Einmal-Token), `KernelService { kind, rights }`, `SharedMem { mem_id, rights }`, `ReadOnlyKernelPage { kind, rights }`, `VerifiedElf { elf_id, rights }`, `ProcessControl { target }`.
- **Rechte-Bits:** `RIGHT_CALL (1<<0)`, `RIGHT_PULSE (1<<1)`, `RIGHT_READ (1<<2)`, `RIGHT_WRITE (1<<3)`, `RIGHT_DELEGATE (1<<4)`, `RIGHT_EXEC (1<<5)` (`capls`-Kurzcode `CPRWDX`).

### 4.2 Standard-Handle-Slots (`0..=14`) & Signierte `CAP_BIT_*`-Maske ([`uabi.rs`](../../crates/common/src/uabi.rs))

`install_caps_from_mask` ([`shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs)) belegt ausschließlich die Slots, deren zugehörige `CAP_BIT_*`-Bits sowohl vom Befehl angefordert als auch im Ed25519-signierten `APP1.required_caps` erlaubt sind (`CAP_BITS_ALL = (1 << 21) - 1`):

| Slot | Konstante | Kernel-Objekt / Gateway | Gesteuert durch `CAP_BIT_*` | Effektive Rechte |
|---:|---|---|---|---|
| `0` | `CAP_STDIO` / `CAP_TTY_OUT` | `KernelService(TtyWriteOnly)` | `CAP_BIT_TTY_OUT` (`1<<0`) | `CALL \| READ \| WRITE` (`stdout`, `args`, Piped-`stdin`) |
| `1` | `CAP_MEM_RO` | `KernelService(HeapStatsReadOnly)` | `CAP_BIT_MEM_RO` (`1<<1`), `+ CAP_BIT_BENCH` (`1<<14`) | `CALL \| READ` (`+ WRITE` für `heap --bench`) |
| `2` | `CAP_CLOCK_PAGE` | `ReadOnlyKernelPage(ClockPage)` | `CAP_BIT_CLOCK_PAGE` (`1<<2`) | `READ` (Zero-Syscall `sys_mem_map`) |
| `3` | `CAP_SYSINFO` | `KernelService(SysInfoReadOnly)` | `CAP_BIT_SYSINFO_RO` (`1<<3`) | `CALL \| READ` |
| `4` | `CAP_SESSION_CTRL` | `KernelService(SessionControl)` | `CAP_BIT_TTY_CTRL` (`1<<4`) | `CALL \| WRITE` (`clear`) |
| `5` | `CAP_VFS` | `KernelService(VfsGateway)` | `CAP_BIT_VFS_RO` (`1<<5`), `CAP_BIT_VFS_RW` (`1<<7`) | `CALL \| READ` (`+ WRITE` unter `WriteProtectPolicy`) |
| `6` | `CAP_KBD` | `KernelService(KbdGateway)` | `CAP_BIT_KBD_RO` (`1<<9`), `CAP_BIT_KBD_CTRL` (`1<<10`) | `CALL \| READ` (`+ WRITE` für Layout/Rate) |
| `7` | `CAP_HUD` | `KernelService(HudGateway)` | `CAP_BIT_HUD_RO` (`1<<11`), `CAP_BIT_HUD_CTRL` (`1<<12`) | `CALL \| READ` (`+ WRITE` für FPS/Slide/Light) |
| `8` | `CAP_POWER` | `KernelService(PowerControl)` | `CAP_BIT_POWER_CTRL` (`1<<13`) | `CALL \| WRITE` (`reboot`, `poweroff`) |
| `9` | `CAP_DISCOVERY` | `KernelService(DiscoveryRegister)` | `CAP_BIT_DISCOVERY` (`1<<15`, **exklusiv `__discover`!**) | `CALL \| WRITE` (für normale Befehle ausmaskiert!) |
| `10` | `CAP_VFS_CHDIR` | `KernelService(VfsChdir)` | `CAP_BIT_VFS_CHDIR` (`1<<6`) | `CALL \| WRITE` (exklusiv `cd`) |
| `11` | `CAP_VFS_ADMIN` | `KernelService(VfsAdmin)` | `CAP_BIT_VFS_ADMIN` (`1<<8`) | `CALL \| WRITE` (exklusiv `mount`/`umount`) |
| `12` | `CAP_PROC` | `KernelService(ProcGateway)` | `CAP_BIT_PROC_RO` (`1<<16`), `CAP_BIT_PROC_CTRL` (`1<<17`) | `CALL \| READ` (`+ WRITE` für `ipctrace ctrl`/`ipcbench`) |
| `13` | `CAP_HW` | `KernelService(HwGateway)` | `CAP_BIT_HW_RO` (`1<<18`), `CAP_BIT_HW_CTRL` (`1<<19`) | `CALL \| READ` (`+ WRITE` für `usb --rescan`/`blk ctrl`) |
| `14` | `CAP_CPU_INSPECT` | `KernelService(CpuInspectGateway)` | `CAP_BIT_CPU_RO` (`1<<20`) | `CALL \| READ` (strikt Read-Only) |

### 4.3 Implementierte `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“, [`ipc/gateways/`](../../crates/kernel/src/ipc/gateways/mod.rs))

Alle `14` Gateways sind über [`ipc/services.rs`](../../crates/kernel/src/ipc/services.rs) und [`ipc/gateways/mod.rs`](../../crates/kernel/src/ipc/gateways/mod.rs) angebunden, prüfen für jeden Op-Code `RIGHT_READ` bzw. `RIGHT_WRITE` (jeweils durch Host-Unit-Tests abgesichert) und erhalten während synchroner Shell-Befehle exklusiven Zugriff auf `ShellContext` per RAII-[`ActiveShellContextGuard`](../../crates/kernel/src/ipc/gateways/mod.rs) (Aliasing-sicher, Drop setzt Zeiger auch nach Ring-3-Faults sofort auf `0`). Zustandsänderungen am Host-Loop (z. B. `Clear`, `ReplaySlide`, `SetFpsMode`, `SetLightOverride`, `RefreshPanel`, `RescanUsb`, `Reboot`, `PowerOff`) werden als `PendingShellAction` vorgemerkt und erst nach der Rückkehr aus Ring 3 angewendet.

| Gateway (`KernelServiceKind`) | Modul | Op-Codes (`uabi.rs`) |
|---|---|---|
| `TtyWriteOnly` (`0`) | [`services.rs`](../../crates/kernel/src/ipc/services.rs) | `OP_TTY_WRITE (0x0001)`, `OP_EXEC_GET_ARGS (0x0002)`, `OP_EXEC_READ_STDIN (0x0003)` |
| `HeapStatsReadOnly` (`1`) | [`services.rs`](../../crates/kernel/src/ipc/services.rs) / [`sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs) | `OP_QUERY_HEAP_STATS (0x0001)`, `OP_QUERY_MEM_DETAIL (0x0002)`, `OP_QUERY_SLUB_DETAIL (0x0003)`, `OP_RUN_HEAP_BENCH (0x0004, W)` |
| `DiscoveryRegister` (`9`) | [`services.rs`](../../crates/kernel/src/ipc/services.rs) | `OP_DISCOVER_BATCH (0x0001, W)` — bis zu `32 × 128 B` `CommandDescriptor` pro Call |
| `SysInfoReadOnly` (`3`) | [`sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs) | `OP_SYS_VERSION (0x0001)` .. `OP_SYS_IDT_AUDIO (0x000D)`, `OP_SYS_LIST_UTILITIES (0x000E)` |
| `SessionControl` (`4`) | [`sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs) | `OP_TTY_CLEAR (0x0001, W)` |
| `PowerControl` (`8`) | [`sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs) | `OP_POWER_REBOOT (0x0001, W)`, `OP_POWER_POWEROFF (0x0002, W)` |
| `VfsGateway` (`5`) | [`vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs) | RO: `GET_CWD (0x0001)`, `STAT (0x0002)`, `READDIR (0x0003)`, `READ_RANGE (0x0004)`, `LIST_MOUNTS (0x0005)`; RW (`WriteProtectPolicy`): `WRITE_FILE (0x0010)`, `MKDIR (0x0011)`, `RM (0x0012)`, `RMDIR (0x0013)`, `COPY_MOVE (0x0014)` |
| `VfsChdir` (`10`) | [`vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs) | `OP_VFS_CHDIR (0x0001, W)` |
| `VfsAdmin` (`11`) | [`vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs) | `OP_VFS_MOUNT (0x0001, W)`, `OP_VFS_UMOUNT (0x0002, W)` |
| `KbdGateway` (`6`) | [`kbd.rs`](../../crates/kernel/src/ipc/gateways/kbd.rs) | RO: `STATUS (0x0001)`, `EVENTS (0x0002)`; CTRL: `SET_LAYOUT (0x0010, W)`, `SET_RATE (0x0011, W)` |
| `HudGateway` (`7`) | [`hud.rs`](../../crates/kernel/src/ipc/gateways/hud.rs) | RO: `STATUS (0x0001)`, `TEST_GEN7 (0x0002)`; CTRL: `SET_FPS (0x0010, W)`, `REPLAY_SLIDE (0x0011, W)`, `SET_LIGHT (0x0012, W)`, `REFRESH_PANEL (0x0013, W)` |
| `ProcGateway` (`12`) | [`proc.rs`](../../crates/kernel/src/ipc/gateways/proc.rs) | RO: `PS (0x0001)`, `CAPLS (0x0002)`, `IPCTRACE (0x0003)`; CTRL: `IPCTRACE_CTRL (0x0010, W)`, `IPCBENCH (0x0011, W)` |
| `HwGateway` (`13`) | [`hw.rs`](../../crates/kernel/src/ipc/gateways/hw.rs) | RO: `PCI (0x0001)`, `PCI_DUMP (0x0002)`, `USB (0x0003)`, `LSBLK (0x0004)`, `GPT (0x0005)`, `BLK_READ (0x0006)`, `SMC_BATTERY (0x0007)`; CTRL: `USB_RESCAN (0x0010, W)`, `BLK_CTRL (0x0011, W)` |
| `CpuInspectGateway` (`14`) | [`cpu.rs`](../../crates/kernel/src/ipc/gateways/cpu.rs) | Strikt RO: `MSR (0x0001)`, `PTWALK (0x0002)`, `ELFINFO (0x0003)`, `XXD_PHYS (0x0004)` |

---

## 5. Dreistufiges IPC-Modell, Argument-/Pipe-Übergabe & `ClockPage`

### 5.1 Stufe 1: Synchroner Register-Fast-Path ([`ipc/sync_rpc.rs`](../../crates/kernel/src/ipc/sync_rpc.rs))

1. **Zero-Heap-Übertragung in GPRs:**
   - **Ohne Leases / bei `sys_reply`:** **`40 Bytes`** in `RSI`, `RDX`, `R10`, `R8`, `R9`.
   - **Mit `1..=4` Leases (`sys_call`):** **`32 Bytes`** (`RSI`, `RDX`, `R10`, `R8`), `R9` trägt `lease_ptr`.
   - Kein `FXSAVE`/`XSAVE` im synchronen IPC-Fastpath.
2. **Direct Handoff & Einmal-`ReplyCap`:** Wartet der Server in `RecvBlocked`, erfolgt sofortiges Direct Handoff mit frisch eingesetzter Einmal-`ReplyCap` (beim `sys_reply` atomar konsumiert).
3. **Transitive Priority Inheritance:** Propagiert höhere Client-Priorität entlang blockierter Call-Ketten bis `MAX_PI_CHAIN_DEPTH = 4` und setzt sie beim `sys_reply` zurück.
4. **Deadlock- & Crash-Schutz:** Selbst-Calls liefern `Err(WouldDeadlock)`; `RECV_FLAG_NONBLOCK (1<<0)` liefert sofort `Err(Timeout)`; Prozessabbruch weckt alle wartenden Peers mit `Err(PeerDead)`.

### 5.2 Stufe 2: `SMAP`-sichere Hubris Memory Leases ([`ipc/lease.rs`](../../crates/kernel/src/ipc/lease.rs))

```rust
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LeaseDesc {
    pub user_vaddr: u64, // Lower-Half-Adresse im Client (auch User-Stack erlaubt)
    pub len: u32,        // Beliebige Länge (kein 4-KiB-Alignment erforderlich)
    pub flags: u32,      // LEASE_READ (1 = &[u8]) | LEASE_WRITE (2 = &mut [u8])
}
```

- **100 % `SMAP`-immun ohne `STAC`/`CLAC`:** Ring 0 dereferenziert niemals rohe Lower-Half-User-Zeiger. Sowohl `sys_lease_io` (Client ↔ Server) als auch `read_lease_into_kernel_buf` / `write_lease_from_kernel_buf` (Client ↔ Ring-0-Gateway) validieren vorab jede beteiligte 4-KiB-Seite per `walk_user_pte` (`PTE_PRESENT | PTE_USER`, bei Schreibzugriff zusätzlich `PTE_WRITABLE`) und kopieren seitenweise über die **Higher-Half Direct Physical Map (`phys_to_virt`)** — `0` Kernel-Heap, kein TLB-Shootdown, `>= 4 GiB` (`ZoneNormal`) sicher.

### 5.3 Stufe 3: Asynchrone Pulses & RAM-`SharedMem` ([`ipc/pulse.rs`](../../crates/kernel/src/ipc/pulse.rs), [`ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs))

- **64-Bit-Pulses (`sys_pulse`):** Atomares `target.pending_pulses |= bits` (`O(1)`, koaleszierend, `bits == 0` → `InvalidArgs`). Weckt Empfänger aus `RecvBlocked`, sobald `(pending_pulses & ipc_pulse_mask) != 0`.
- **RAM-`SharedMem` (`sys_mem_map`):** `SharedMemTable` verwaltet bis zu `MAX_SHMEM_OBJECTS = 16` physische Frame-Objekte. Mapping erfolgt ausschließlich in `0x0000_4000_0000_0000 ..= 0x0000_6FFF_FFFF_FFFF` (`MEM_MAP_FLAG_UNMAP = 1<<0`, `MEM_MAP_FLAG_WRITE = 1<<1`; `ReadOnlyKernelPage` lehnt `MEM_MAP_FLAG_WRITE` strikt ab).

### 5.4 `Parked`-kompatible Argument- & Ring-3-Pipe-Übergabe (`CAP_STDIO`)

Da `Parked`-Hüllen ohne komplexe `argv`-Stack-Rewrites wiederbelebt werden, beziehen Ring-3-Applets Aufrufkontext und Piped-`stdin` on-demand über `CAP_STDIO` (`TtyWriteOnly`, Slot `0`):

- **`OP_EXEC_GET_ARGS (0x0002)`:** Schreibt [`ExecArgsHeader`](../../crates/common/src/uabi.rs) (`16 B`: `verb_len`, `args_len`, `cwd_len`, `flags`, `total_len`) direkt gefolgt von UTF-8 `verb`, `args` und `cwd` (max. `MAX_EXEC_ARGS_BYTES = 512 B`) in den `LEASE_WRITE`-Puffer von [`ExecArgsBuf::fetch()`](../../crates/user-rt/src/args.rs).
- **`OP_EXEC_READ_STDIN (0x0003)`:** Liefert zufallszugriffsfähige Chunks des vorherigen Pipeline-Ausgabepuffers (`ActiveExecState::stdin`, bis `MAX_TTY_CAPTURE_BYTES = 256 KiB`) ab `words[0] = byte_offset` in `Lease 0` (`LEASE_WRITE`) und gibt `[written, total_bytes]` zurück. Damit arbeiten alle Ring-3-Pipe-Filter (`grep`, `head`, `tail`, `wc`, `xxd` in `shellutils.elf`) mit **minimaler Capability `CAP_BIT_TTY_OUT`** (ohne VFS-/Hardware-Rechte); `tail` nutzt den Byte-Offset-Random-Access für einen `O(1)`-Rückwärts-Scan ohne Zeilenlängen- oder Pufferlimit.
- **`OP_TTY_WRITE (0x0001)`:** Schreibt bis zu `MAX_TTY_LEASE_BYTES = 4096 B` pro Call über `UserTtyCapture` (`capture_only`-Modus erlaubt verlustfreie Verkettung von ANSI-/UTF-8-Ausgaben über beliebig viele Ring-3-Pipe-Stufen und `>`/`>>`-Dateiumleitungen).

### 5.5 Zero-Syscall `ClockPage` ([`ipc/clock_page.rs`](../../crates/kernel/src/ipc/clock_page.rs), [`user-rt/src/clock.rs`](../../crates/user-rt/src/clock.rs))

```rust
#[repr(C, align(4096))]
pub struct ClockPage {
    pub seq: core::sync::atomic::AtomicU64, // Offset  0: Gerade = konsistent, Ungerade = Kernel schreibt
    pub tsc_base: u64,                      // Offset  8: RDTSC-Wert am Update-Zeitpunkt
    pub monotonic_base_ns: u64,             // Offset 16: Monotone Nanosekunden seit Boot
    pub wall_offset_ns: i64,                // Offset 24: Offset zur Unix-Epoch (UTC, ns)
    pub tsc_mult: u32,                      // Offset 32: Fixed-Point-Multiplikator (u128-skaliert)
    pub tsc_shift: u32,                     // Offset 36: Bit-Shift (0..=32)
    pub tsc_hz: u64,                        // Offset 40: Kalibrierte TSC-Frequenz in Hz
    pub _reserved: [u8; 4096 - 48],         // Offset 48..4096: Explizites Padding (size_of == 4096)
}
```

Im `1-Hz`-RTC-Tick aktualisiert der Kernel die Seite per `Seqlock`. Im Userspace mappt `ClockPageReader::map_from_handle(CAP_CLOCK_PAGE)` die Seite read-only (`USER | RO | NX`), serialisiert `RDTSC` über **`lfence; rdtsc`** (`A1181`-kompatibel!) und skaliert in `u128` (`overflow-checks = true`-sicher).

---

## 6. Lebenszyklus, `Parked`-Recycling, `ProcessControl` & `ipctrace`

### 6.1 Zustandsautomat (`ProcessState`)

| Zustand | Bedeutung | Mögliche Folgezustände |
| :--- | :--- | :--- |
| **`Created`** | PML4 & Stacks angelegt, Handles gesetzt | `Ready`, `Dead` |
| **`Ready`** | Lauffähig | `Running`, `Dead` |
| **`Running`** | Aktiv in Ring 3 (`enter_ring3_trampoline`) | `Ready`, `SendBlocked`, `RecvBlocked`, `ReplyBlocked`, `Parked`, `Faulted`, `Dead` |
| **`SendBlocked`** | Wartet auf `sys_recv` des Ziel-Servers | `ReplyBlocked`, `Ready` (Timeout / `PeerDead`) |
| **`RecvBlocked`** | Wartet auf `sys_call` oder `pending_pulses` | `Running`, `Ready`, `Dead` |
| **`ReplyBlocked`** | Nachricht abgeliefert, Leases aktiv, wartet auf `sys_reply` | `Running`, `Ready` (Reply / `PeerDead`), `Dead` |
| **`Parked`** | Warme Prozess-Hülle im [`ParkedPool`](../../crates/kernel/src/proc/parked.rs) (`PML4` + `PCID` + Stacks erhalten, `HandleTable` geleert, `dyn_mappings` entmappt, `generation` rotiert) | `Ready` (Fast-Rebirth bei `sys_spawn`), `Dead` (Idle-TTL, LRU oder OOM) |
| **`Faulted`** | Ring-3-CPU-Exception (`#PF`, `#GP`, `#UD`, `#DE`); eingefroren (`0` Kernel-Auswirkung) | `Dead` (Auto-Reap ohne Supervisor bzw. `OP_PROC_KILL`) |
| **`Dead`** | Buddy-Frames, PCB, FPU-Puffer & RO-Refcount freigegeben, Generation verbrannt | — |

### 6.2 Crash-Isolation, `ProcessControl` & Anti-Zombie-Garantie

- **Ring-3-Crash-Isolation (`CS & 3 == 3`):** [`arch/exceptions.rs`](../../crates/kernel/src/arch/exceptions.rs) erkennt Ring-3-Exceptions über das gespeicherte `CS`-Segment und delegiert an `handle_user_fault` ([`proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs)) — **kein** 2-Plane-Crash-Screen und kein Kernel-Halt (live getestet durch `faulttest` in `procutils.elf`: `#PF vec=14 cr2=0x0`, `0 kernel impact`, Shell läuft unmittelbar weiter).
- **`ProcessControl`-RPCs (`OP_PROC_INSPECT = 0x0001`, `OP_PROC_KILL = 0x0002`):** Inspektion von Zustand/Exit-Code/Fault-Registern bzw. sofortiges Hard-Kill/Reaping; Supervisor-Benachrichtigung über `PULSE_CHILD_EXIT (1<<0)` und `PULSE_CHILD_FAULT (1<<1)`.
- **Striktes Anti-Zombie-Prinzip:** Ohne aktives `ProcessControl`-Handle (`has_supervisor_ctrl == false`) räumt der Kernel Prozesse bei `sys_exit` bzw. `Faulted` sofort automatisch nach `Parked` (nur bei `sys_exit(0)`) bzw. `Dead` ab.

### 6.3 Warm-Hüllen-Recycling ([`proc/parked.rs`](../../crates/kernel/src/proc/parked.rs)) & `ipctrace`

- **`ParkedPool`:** `PARKED_POOL_LIMIT = 8` Slots, `PARKED_IDLE_TTL_MS = 5_000 ms`, `O(1)`-LRU-Verdrängung und synchroner `O(1)`-OOM-Shrinker (`shrink_parked_oom`). Beim Parken (`sys_exit(0)`) werden sämtliche `HandleTable`-Slots geleert, alle `dyn_mappings` entmappt und `id.generation` rotiert; beim Fast-Rebirth (Match auf `(image_id, applet_idx, stack_pages)`, MRU bevorzugt für warmen Cache/TLB) werden `.data` frisch aus der `VerifiedElf`-Vorlage kopiert sowie `.bss`, User-Stack und `FXSAVE`/`XSAVE`-Puffer vollständig genullt (`0` State-Leak, verifiziert über `data_seq=1` in `mem` und `parked_rebirths > 0` im Boot-Selbsttest).
- **`IpcTraceRing` ([`ipc/services.rs`](../../crates/kernel/src/ipc/services.rs)):** Heapfreier `32`-Einträge-Ringpuffer (`IPC_TRACE_CAP = 32`) für `CALL`, `RECV`, `REPLY`, `PULSE`, `LEASE`, `MMAP`, `SPAWN`, `EXIT`, `FAULT` mit `RDTSC`-Laufzeit; abruf- und steuerbar über `ipctrace [on|off|clear]` in `procutils.elf`.

---

## 7. `x86_64` Syscall-ABI (`SYSCALL`/`SYSRET`) & GDT

### 7.1 Aktives GDT-Layout ([`crates/kernel/src/arch/gdt.rs`](../../crates/kernel/src/arch/gdt.rs), `7 × u64 = 56 B`)

| Selektor | Deskriptor | Hinweis |
| :--- | :--- | :--- |
| `0x00` | Null-Deskriptor | — |
| `0x08` | Kernel-Code (`DPL=0`, 64-Bit) | `IA32_STAR[47:32] = 0x0008` |
| `0x10` | Kernel-Data (`DPL=0`) | `SYSCALL`-`SS = 0x10` |
| `0x18` (`0x1B` in Ring 3) | User-Data (`DPL=3`) | `SYSRET`-`SS = 0x10 + 8 \| 3` (`IA32_STAR[63:48] = 0x0010`) |
| `0x20` (`0x23` in Ring 3) | User-Code (`DPL=3`, 64-Bit) | `SYSRET`-`CS = 0x10 + 16 \| 3` |
| `0x28..0x37` | 64-Bit-TSS (`16 B`, `IST1 = 32 KiB` + `rsp0`) | `TSS_SELECTOR = 0x28` |

### 7.2 MSR-, `SWAPGS`- & `SYSRET`-Sicherheitsregeln ([`crates/kernel/src/arch/syscall.rs`](../../crates/kernel/src/arch/syscall.rs))

- `IA32_EFER.SCE = 1`, `IA32_SFMASK` löscht `IF`, `DF`, `TF` und `AC` (`SMAP`-Schutz auf `A1502`), `GS_BASE` zeigt in Ring 0 auf `BSP_PER_CPU` / `AP1_PER_CPU`, `KERNEL_GS_BASE` hält User-GS (`0`).
- **Eintritt (`syscall_entry_asm`):** Sofort `swapgs`, User-`RSP` sichern, Kernel-`RSP` laden, `SyscallFrame` auf dem Prozess-Kernel-Stack aufbauen, `rust_syscall_dispatch` aufrufen.
- **Austritt (`SYSRET`):** Pflichtprüfung `RCX < USER_CANONICAL_LIMIT (0x0000_8000_0000_0000)` vor `sysretq` (schließt Intel-`SYSRET`-`#GP` im Ring 0 mit User-`RSP` aus).

### 7.3 Register-Belegung & Syscall-Katalog (`0..=9`)

```text
RDI (sys_call Input, 64 Bit):
┌───────────────────────────┬──────────────────┬─────────────────┬────────────┐
│ Bits 0..31 (32 Bit)       │ Bits 32..47 (16) │ Bits 48..55 (8) │ 56..63 (8) │
│ target_handle: u32        │ op_code: u16     │ lease_count: u8 │ flags: u8  │
└───────────────────────────┴──────────────────┴─────────────────┴────────────┘
```

| Register | Richtung | Bedeutung |
| :--- | :--- | :--- |
| **`RAX`** | In / Out | In: Syscall-Nummer (`0..=9`) / Out: Statuscode (`0` = OK, negativ = `Errno`) |
| **`RDI`** | In / Out | In: Bit-gepacktes `target_handle \| op_code \| lease_count \| flags` / Out: `ReplyCap` oder Pulse-Maske |
| **`RSI`, `RDX`, `R10`, `R8`** | In / Out | Payload-Wörter `0..3` (Bytes `0..32`) |
| **`R9`** | In / Out | Payload-Wort `4` (`lease_count == 0`) **oder** `lease_ptr` (`lease_count > 0`) |
| **`RCX`, `R11`** | Clobbered | Hardware-reserviert für `SYSCALL`/`SYSRET` |
| **`RBX`, `RBP`, `R12`–`R15`** | Preserved | Callee-Saved (unverändert) |

| Nr. | Name | Funktion |
|---:|---|---|
| `0` | `sys_exit(code)` | Beendet den Prozess (`code == 0` → `ParkedPool`, sonst `Dead`), schließt Handles, sendet ggf. `PULSE_CHILD_EXIT`. |
| `1` | `sys_yield()` | Gibt den Rest der laufenden Zeitscheibe freiwillig ab. |
| `2` | `sys_call(rdi_packed, w0..w3, w4_or_lease_ptr)` | Synchrones RPC an `Endpoint`, `ProcessControl` oder eines der `14` `KernelService`-Gateways (`40 B` oder `32 B + 1..=4` Leases). |
| `3` | `sys_recv(pulse_mask, flags)` | Wartet auf `sys_call` oder Pulse aus `pulse_mask` (`RECV_FLAG_NONBLOCK` unterstützt). |
| `4` | `sys_reply(reply_cap, status, w0..w4)` | Sendet bis zu `40 B` Antwort, konsumiert `reply_cap`, beendet Priority Inheritance. |
| `5` | `sys_pulse(handle, bits)` | Sendet nicht-blockierende 64-Bit-Event-Bits (`O(1)`). |
| `6` | `sys_lease_io(reply_cap, lease_idx, offset, buf, len, dir)` | `SMAP`-sicherer Single-Copy-Transfer über Direct Physical Map. |
| `7` | `sys_spawn(verified_elf_handle, applet_idx, caps_ptr, caps_len, cfg)` | Erzeugt Prozess in `O(1)` aus `VerifiedElf` (bevorzugt warme `Parked`-Hülle). |
| `8` | `sys_mem_map(mem_or_kpage_handle, hint_vaddr, flags)` | Mappt/unmappt `SharedMem` oder `ReadOnlyKernelPage` in `0x4000_0000_0000..0x6FFF_FFFF_FFFF`. |
| `9` | `sys_elf_verify(elf_ptr, elf_len)` | Prüft ELF64, `W^X` und Ed25519-Signatur einmalig; liefert `VerifiedElf`-Handle. |

Fehlercodes (`Errno` in [`proc/handle.rs`](../../crates/kernel/src/proc/handle.rs)): `-1 InvalidHandle`, `-2 PeerDead`, `-3 InvalidArgs`, `-4 OutOfMemory`, `-5 InvalidElf`, `-6 WouldDeadlock`, `-7 Timeout`, `-8 LeaseBounds`, `-9 InvalidSignature`, `-10 InvalidApplet`.

---

## 8. Auto-Discovery (`__discover`), `CommandRegistry` & 8 Ring-3-Utilities

### 8.1 Boot-Auto-Discovery & Capability-Firewall

Beim Systemstart führt [`boot_discover_and_selftest_utilities`](../../crates/kernel/src/shell/proc_cmds.rs) folgenden deterministischen Ablauf aus:

1. **Verzeichnis-Scan:** Liest alle `*.elf`-Dateien aus `/boot/efi/EFI/FERRUM/` in stabil sortierter Reihenfolge (`sort_unstable_by_key` — vermeidet `driftsort_main` `4 KiB` Stack!).
2. **Einmalige Verifikation & Caching:** Prüft für jedes ELF64 `W^X` + Ed25519-`SIG1`/`APP1` via `verify_and_cache_elf` in den `VerifiedElfCache`.
3. **Isolierter `__discover`-Lauf:** Startet Applet `0 = "__discover"` jedes Utilities **exklusiv mit `CAP_BIT_DISCOVERY`** (`CAP_DISCOVERY` Slot `9`, **0** andere Capabilities — kein `stdout`, kein VFS, keine Hardware!). Das Utility sendet seine `128-B`-[`CommandDescriptor`](../../crates/common/src/uabi.rs)-Tabelle (`name`, `applet_idx`, `CommandCategory`, `CompletionKind`, `flags`, `requested_caps`, `usage`, `subcommands`) per [`publish_and_exit`](../../crates/user-rt/src/discovery.rs) (`OP_DISCOVER_BATCH`, max. `32` Einträge pro Lease) an `COMMAND_REGISTRY`.
4. **Capability-Firewall ([`shell/registry.rs`](../../crates/kernel/src/shell/registry.rs)):**
   - `effective_caps = desc.requested_caps & applet_required_caps & CAP_BITS_ALL & !CAP_BIT_DISCOVERY` (ein Utility kann über `__discover` niemals Rechte erlangen, die nicht kryptografisch in `APP1` signiert wurden, und niemals `CAP_BIT_DISCOVERY` an reguläre Befehle weitergeben).
   - Geschützte Ring-0-Builtins (`RING0_BUILTIN_COMMANDS = &["run", "trap", "watch"]`) dürfen niemals überlagert werden; Duplikate werden nach First-Wins abgelehnt (`MAX_REGISTERED_UTILITIES = 16`, `MAX_REGISTERED_COMMANDS = 96`).
5. **Boot-Selbsttest:** Führt `coreutils.elf` `mem` (kalt, prüft `.data`-Reset `data_seq=1` & `HeapStatsReadOnly`), `date` (kalt, prüft `ClockPage` Zero-Syscall) und `date` (warm, verifiziert `ParkedPool`-Fast-Rebirth `parked_rebirths >= 1`) aus.

### 8.2 Die 8 produktiven Ring-3-Utilities (`v0.11.0`, gesamt `~252 KiB`)

Alle 70 registrierten Befehle werden in der Shell direkt **ohne `run`** (über `COMMAND_REGISTRY`), per `Tab`-Completion und über dynamisches `help` / `utils` bedient:

| Utility (`/boot/efi/EFI/FERRUM/`) | Signierte Größe | Applets | Registrierte Befehle & Besonderheiten | Genutzte Gateways / Capabilities |
|---|---:|---:|---|---|
| [`coreutils.elf`](../../crates/coreutils/src/main.rs) | `~49 KiB` (`49.848 B`) | 11 | `version`, `mem` (`--top`), `heap` (`--bench`), `date`/`tz`/`clock`, `uptime`/`timer`/`irq`, `sys`, `bootchart`, `idt`, `acpi`, `audio`, `nvram`, `dmesg` (`--save`), `reboot`, `poweroff`/`shutdown` | `CAP_STDIO`, `CAP_MEM_RO`, `CAP_CLOCK_PAGE`, `CAP_SYSINFO`, `CAP_VFS` (`dmesg --save`), `CAP_POWER` |
| [`shellutils.elf`](../../crates/shellutils/src/main.rs) | `~40 KiB` (`41.144 B`) | 11 | `help`, `clear`, `tty`, `history`, `utils` sowie alle **Ring-3-Pipe-Filter** `grep` (`-i`/`-v`), `head`, `tail`, `wc`, `xxd` (Piped-`stdin`, VFS-Datei & `--phys`) | `CAP_STDIO` (`OP_EXEC_READ_STDIN`), `CAP_SYSINFO`, `CAP_SESSION_CTRL`, `CAP_VFS` (RO), `CAP_CPU_INSPECT` (`xxd --phys`) |
| [`procutils.elf`](../../crates/procutils/src/main.rs) | `~18 KiB` (`18.864 B`) | 7 | `ps`, `capls`, `ipctrace` (`on\|off\|clear`), `ipcbench`, `sched`/`tasks`, `faulttest` (isoliertes Ring-3-`#PF` bei `0x0`) | `CAP_STDIO`, `CAP_PROC`, `CAP_SYSINFO` (`sched`) |
| [`fsutils.elf`](../../crates/fsutils/src/main.rs) | `~54 KiB` (`55.504 B`) | 16 | `pwd`, `cd` (in Ring 3 via `VfsChdir`!), `ls` (`-l`/`-a`), `cat` (`-n`/`--head`/`--hex`), `stat`, `df`, `mount`, `umount`, `cp`, `mv`, `mkdir`, `touch`, `write`, `rm`, `rmdir` | `CAP_STDIO`, `CAP_VFS` (RO/RW unter `WriteProtectPolicy`), `CAP_VFS_CHDIR`, `CAP_VFS_ADMIN` |
| [`hwutils.elf`](../../crates/hwutils/src/main.rs) | `~23 KiB` (`23.512 B`) | 8 | `pci`/`lspci` (`-v`, `--dump <bb:dd.f> [--ext]`), `usb`/`lsusb` (`--ports`, `--rescan`), `lsblk`/`disks`, `gpt`, `blk` (`read`, `unlock-test`, `test-write`), `battery`, `smc` | `CAP_STDIO`, `CAP_HW` (RO/CTRL) |
| [`cpuutils.elf`](../../crates/cpuutils/src/main.rs) | `~18 KiB` (`18.624 B`) | 5 | **`cpuid`** (**100 % nativ in Ring 3** via unprivilegierter `CPUID`-Instruktion, `0` Gateways!), `msr` (Read-Only-Whitelist), `ptwalk`, `elfinfo` | `CAP_STDIO`, `CAP_CPU_INSPECT` (strikt RO) |
| [`kbdutils.elf`](../../crates/kbdutils/src/main.rs) | `~22 KiB` (`22.576 B`) | 2 | `kbd` (`layout`, `rate`, `events`) | `CAP_STDIO`, `CAP_KBD` (RO/CTRL) |
| [`hudutils.elf`](../../crates/hudutils/src/main.rs) | `~27 KiB` (`28.056 B`) | 5 | `fps`, `gpu` (`--test-gen7`), `light`, `hud` (`slide`/`refresh`) | `CAP_STDIO`, `CAP_HUD` (RO/CTRL) |

### 8.3 Minimaler Ring-0-Shell-Restkern

In Ring 0 verbleiben ausschließlich:
- [`shell/diag_cmds.rs`](../../crates/kernel/src/shell/diag_cmds.rs): `run <cmd|util applet> [args]` und `trap bp|panic|gp|pf` (für echte Ring-0-Fault-/Panic-Tests) — **keine** Ring-0-Fallbacks für ausgelagerte Befehle.
- [`hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs) & [`shell/pipe.rs`](../../crates/kernel/src/shell/pipe.rs): `watch [ms] <cmd>`, Dateiumleitungen (`>`, `>>`), Vim-`:`-Fensterbefehle sowie der Ring-3-Pipeline-Runner (`exec_ring3_pipe_stage` über `COMMAND_REGISTRY` + `OP_EXEC_READ_STDIN`, ohne Ring-0-Filter-Fallback).

---

## 9. Performance-Ziele & Sicherheits-Profile

Zielwerte für die `ipcbench`-`RDTSC`-Microbenchmark-Suite (Referenz: `~3 GHz` `x86_64` mit `PCID`, z. B. `A1425`/`A1502`; auf **`A1181` Core 2 Duo** ohne `PCID`/AVX werden eigene Hardware-Baselines protokolliert):

| Metrik | Zielwert (`~3 GHz`, mit `PCID`) | Architektonischer Haupthebel |
| :--- | :--- | :--- |
| **Register-IPC-Roundtrip (`call` + `reply`, `32–40 B`)** | `< 1,0 µs` (`~1.000–3.000 Zyklen`) | GPR-Fast-Path + Direct Handoff + `PCID` (`NOFLUSH`) |
| **Warm-Lebenszyklus aus `ParkedPool` (`spawn` → `date` → `park`)** | `< 3,0 µs` | Warme `PML4` + `PCID`/TLB + Stacks, nur `.data`/`.bss`/`HandleTable`/FPU-Reset |
| **Kalt-Lebenszyklus (`spawn` → `mem` → `exit`, neue `PML4`)** | `< 40 µs` | `VerifiedElf`-Cache + RO-Code-Sharing (`ZoneNormal`) + kein Dynamic Linker |
| **RAM-Overhead pro laufender Prozess-Instanz** | `~56–80 KiB` *(mit guard-geschütztem `16-KiB`-Kernel-Syscall-Stack)* | PCB + 4-Level-Paging + geteilte `.text`/`.rodata`-Frames |
| **Zero-Syscall Zeitabfrage (`ClockPage`)** | `15–30 ns` | `ReadOnlyKernelPage` + `Seqlock` + `lfence; rdtsc` |
| **Einmalige Image-Verifikation (`verify_and_cache_elf`)** | `50–100 µs` *(auf `A1181` real zu messen)* | Kanonischer `SHA-512`-Hash + `ed25519::verify_strict_with` |

**KPTI-Option:** Standardmäßig geteilte Higher-Half-PML4 (kein `CR3`-Wechsel beim Syscall). Ein optionales Compile-Time-KPTI-Profil bleibt für spätere nicht-vertrauenswürdige Workloads architektonisch sauber abtrennbar.

---

## 10. Zweiphasige Microkernel-Migration (`Phase A` vs. `Phase B`) & Ring-0-Kern

### 10.1 `Phase A` — Hardwarefreie Ring-3-Prozesse & Software-Server

| Bereich | Status (`v0.11.0`) | Ring-3-Komponente & IPC-Anbindung |
| :--- | :--- | :--- |
| **Core, Shell, Pipe-Filter, FS-CLI, Proc, HW-CLI, CPU-CLI, Kbd-CLI, HUD-CLI** | **Umgesetzt (M11)** | **8 signierte Multi-Entry-ELFs** (`coreutils`, `shellutils`, `procutils`, `fsutils`, `hwutils`, `cpuutils`, `kbdutils`, `hudutils`) per `__discover` + `14` `Phase-A`-`KernelService`-Gateways + `OP_EXEC_READ_STDIN` + `ClockPage` + natives Ring-3-`cpuid`. |
| **Dauerhafte `Phase-A`-Software-Server** (`VFS`/`FAT32`/`exFAT`, `TTY`/`Keymaps`, `Forge Glass`-Compositor, `Audio`-Synthese) | *Nächste `Phase-A`-Ausbaustufe (Post-M11)* | `vfs-server.elf`, `tty-server.elf`, `compositor.elf` (`PAT-WC`-GOP-`SharedMem`), `audio-synth.elf` — nutzen unverändert das bestehende `v0.11.0`-Syscall-ABI (`sys_call`/`sys_recv`/`sys_reply`, `sys_lease_io`, `sys_pulse`, `sys_mem_map`). |
| **Hardwarefreie Netzwerk-Protokoll-Stacks** ([`NETWORK_SPEC.md`](NETWORK_SPEC.md): `net-stack-v6`, `sixlowpan`, `crypto-actor`) | *Post-`v1.0` (`Stufe N6`)* | `#![forbid(unsafe_code)]`-Protokollmaschinen über `SharedMem`-Ringbuffer + `sys_pulse`-Doorbell. |

### 10.2 `Phase B` — Hardware-, Bus- & DMA-Treiber in Ring 3 *(Milestone M12 / `v0.12.0`)*

Erst in `Phase B` wechseln die hardwarenahen Bus- und Gerätetreiber (`usb-drv.elf`, `storage-drv.elf`, `audio-drv.elf`, Hardware-Display-Planes, `net-drv.elf`) in isolierte Ring-3-Prozesse. Dafür erforderliche Spec-Erweiterungen (bewusst nicht Teil von M11):

1. **Device-MMIO-Capabilities (`UC`/`WC`):** Gerätegebundene PCI-BAR-Seiten mit `PTE_PCD` (`Uncacheable`) über `sys_mem_map`.
2. **IRQ-zu-Pulse-Forwarding (`KernelService::IrqControl`):** Zero-SIMD-ISR-Stubs (`0x40..=0x4F`) maskieren Level-`INTx` vor `LAPIC EOI`, setzen einen `O(1)`-Pulse auf den Treiber-Prozess und demaskieren nach `ack_interrupts()`.
3. **DMA-Capabilities (`DmaMem`) & MacBook-IOMMU-Grenze:** Physisch zusammenhängende `ZoneDma32`-Seiten inkl. `dma_phys`-Rückgabe; volle Hardware-DMA-Isolation auf **`A1278`–`A1502`** erst über eigene Ring-0-**Intel-VT-d-Domänen (`DMAR`)** (auf **`A1181`** existiert keine IOMMU).
4. **Abbau des Ring-0-`CoopScheduler`:** Sobald Treiber-Polling, Typematic, Footer und RTC/Solar in Ring-3-Servern laufen.

### 10.3 Unverrückbarer Ring-0-Kern *(Endzustand nach `Phase A` + `Phase B`, ~5.000–7.000 LOC)*

1. **CPU-Bring-up, Schutzringe & Syscall/Exception-Gates (`arch/`):** `_kernel_start`, `AP1`-SMP (`INIT-SIPI-SIPI`), `CR0`/`CR4`/`IA32_EFER`/`IA32_PAT`/`XCR0`, GDT/TSS (`0x28`, `rsp0`, `IST1`), IDT, `SYSCALL`/`SYSRET` (`swapgs`, kanonischer `RCX`-Check), Exception-Dispatch (`CS & 3 == 3` → User-`Faulted`).
2. **Physischer Speicher, MMU/Paging, Metadaten-SLUB & VT-d (`mm/`):** Zoned Binary Buddy, UEFI-Reclaim, 4-Level-Paging (`Higher-Half`, `Direct Physical Map`, `W^X`, `PCID`/`INVPCID`), kompakter Kernel-SLUB und (in `Phase B`) VT-d-Tabellen.
3. **Interrupt-Controller, Timer & `ClockPage` (`arch/`, `ipc/clock_page.rs`):** 8259A-PIC-Maskierung, LAPIC/`IOAPIC_LOCK`, HPET/PM_TMR/RDTSC-Kalibrierung, `1000-Hz`-Timer-IRQ (`0x30`), `Seqlock`-Pflege der `ClockPage`, Zero-SIMD-IRQ-Stubs (`0x40..=0x4F`), MSI/MSI-X/GSI-Routing.
4. **Prozess-, Capability-, IPC- & `ELF64`/Ed25519-Engine (`proc/`, `ipc/`, `common/uelf.rs`):** `FXSAVE`/`XSAVE`, Priority Inheritance, `HandleTable`-Enforcement, 3-Stufen-IPC, `ParkedPool`, `VerifiedElfCache` mit `ferrum_common::ed25519` als Root-of-Trust.
5. **Kuratierte Ring-0-`KernelService`-Gateways (statt `IOPL=3`):** Apple-EFI-NVRAM (`KERNEL_EFI_PML4`-Guard), Boot-ACPI & System-Power (`reboot`/`poweroff`), gefiltertes PCI-Config-/CMOS-RTC-/SMC-/MSR-Whitelist-Gateway und `COM1`-Debug-Port.
6. **Heapfreier Notfall-Crash-Screen ([`panic.rs`](../../crates/kernel/src/panic.rs)):** Ausschließlich für echte Ring-0-Panics / `#DF` auf `IST1` (2-Plane-Fallback + `COM1`-Dump).

---

## 11. Verifikationsstand (`v0.11.0` / Milestone M11)

- **Host-Unit-Tests & Clippy (`make check`, `make test`, `make clippy`):** Alle Workspace-Tests grün (inkl. `110` Kernel-Host-Tests für Higher-Half-Paging, `KERNEL_EFI_PML4`, `GDT`/`TSS`/`SYSRET`, `ELF64`/`Ed25519`-Tamper, `VerifiedElf`-RO-Sharing `>= 4 GiB`, `Process` `alloc_zeroed`-Niche-Schutz, `HandleTable`-Attenuation, `ParkedPool`-Rebirth/TTL/OOM, 3-Stufen-IPC + Priority Inheritance, `SMAP`-sichere Leases, `ClockPage`-`Seqlock`, `CommandRegistry`-Capability-Firewall sowie Rechte-Isolationstests für alle `Phase-A`-Gateways; `0` Clippy-Warnungen).
- **Stack- & ISA-Gates:** [`check-stack-sizes.py`](../../scripts/check-stack-sizes.py) bestanden (`kernel_main = 472 B <= 1.536 B`, alle Frames `<= 1.984 B <= 2.048 B`, schwerste Call-Chain `12.824 B < 16 KiB`); Core-2-Duo-ISA-Audit via `llvm-objdump -d` bestätigt **`0`** AVX/VEX/SSE4.1/`rdtscp`-Instruktionen in allen 8 Ring-3-Utilities, `BOOTIA32.EFI` und `kernel.a1181`.
- **QEMU/OVMF-Smoke-Matrix ([`smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py)):** **`9/9 PASS`** über `a1278` (High-RAM `5G` `ZoneNormal + AP1` sowie `AHCI+xHCI+EHCI+FAT32/exFAT` mit `-smp 2` & `-smp 1`), `a1502` (`NVMe 512 B` & `4096 B` mit `-smp 2` & `-smp 1`) und `a1181` (`core2duo` TCG ohne `PCID`/`AVX` + `OHCI` mit `-smp 2` & `-smp 1`), inkl. **`36` interaktiver COM1-Ring-3-Befehle** über alle 8 Utilities, verkettete Ring-3-Pipes, natives Ring-3-`cpuid` und isoliertes `faulttest`-`#PF`.
- **Noch offen (ehrlicher Hardware-Status):** Laufzeit- und `ipcbench`-Messungen auf echter MacBook-Hardware (**A1181**, **A1278**, **A1425**, **A1502**) stehen noch aus.
