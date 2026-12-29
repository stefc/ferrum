# Plan: Präemptiver Pro-Kern-$O(1)$-Bitmap-Scheduler über fünf Intel-Generationsgrenzen (`A1181` .. `A1708`)

**Tracking:** Backlog-Ticket `[PERF-06]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#16](https://github.com/stefc/ferrum/issues/16)

## 1. Zielsetzung & Architektur-Einordnung (Vorstufe zu Microkernel `Phase B`)

Bevor hardwarenahe Bus-, USB-, Storage- und Dateisystem-Treiber in Milestone 12 (`Phase B`, vgl. [`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md) §10.2) als dauerhafte Ring-3-Server laufen können, benötigt FerrumOS einen **allokationsfreien, präemptiven Pro-Kern-$O(1)$-Scheduler und Dispatcher**.

### Ehrlicher Code-IST-Abgleich
- **IST-Stand im Kernel:**
  - [`crates/kernel/src/sched/mod.rs`](../../crates/kernel/src/sched/mod.rs) implementiert bislang den rein kooperativen Ring-0-`CoopScheduler` (`16` Wartungs-Slots, `1000 Hz`, `[TD-04]`).
  - [`crates/kernel/src/proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs) führt Ring-3-Utilities synchron über `run_process_sync` / `enter_ring3_trampoline` einzeln bis `sys_exit` aus (`RING3_SLICE_LIMIT_MS = 50 ms` kooperativ), und [`crates/kernel/src/proc/table.rs`](../../crates/kernel/src/proc/table.rs) (`1.485 LOC`) bündelt PCB, Spawn, Reap und IPC-Wartezustände noch monolithisch.
  - [`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) startet bislang nur **einen einzigen** Zweit-Thread (`AP1`, per `(apic_id ^ bsp_apic_id) >= 2`-Heuristik) mit eigener `GDT_AP1`, `TSS_AP1`, `16-KiB`-Stack, `IA32_PAT` und `SSE2`/`AVX` (`[PERF-03]`) und legt `AP1` nach dem `GLYPH_ATLAS`-Prebake per `cli; hlt` schlafen — auf Dual-Core-MacBooks mit Hyper-Threading (`A1278`, `A1425`, `A1502`, i7-`A1708` mit `2C/4T` = 4 logischen MADT-CPUs) bleiben die SMT-Sibling-Threads `AP2`/`AP3` bislang komplett ungenutzt.
  - [`crates/kernel/src/arch/cpu_caps.rs`](../../crates/kernel/src/arch/cpu_caps.rs) und [`crates/kernel/src/proc/fpu.rs`](../../crates/kernel/src/proc/fpu.rs) besitzen bereits das 3-stufige `PCID`/`INVPCID`-Dispatch sowie `FXSAVE64` (`512 B` auf `A1181`) vs. `XSAVE64` (`XCR0 = 0x7`), prüfen aber noch weder `ARAT` (`CPUID.06H:EAX[2]`), `TSC-Deadline` (`CPUID.01H:ECX[24]`) noch `XSAVEOPT` (`CPUID.0DH.1:EAX[0]`), und [`crates/kernel/src/arch/apic.rs`](../../crates/kernel/src/arch/apic.rs) bricht bei voraktiviertem `x2APIC` (`IA32_APIC_BASE.EXTD`) noch früh ab.
- **Zielzustand:**
  Ein statischer Pro-Kern-$O(1)$-Bitmap-Scheduler (`32` Prioritätsstufen, feste hohe Stufen für IRQ-/IPC-Treiber + `8`-stufige MLFQ für normale Prozesse), ergänzt um **Lazy-`CR3` & Lazy-FPU im Idle-Pfad**, eine **2-stufige SMT-Idle-Maske**, einen zweifunktionalen **`ApicOps`-Layer (`eoi` / `send_ipi`)** sowie den modularen Split von `proc/table.rs`, der vom 2006er **MacBook `A1181` (Core 2 Duo)** bis zum 2017er **MacBook Pro `A1708` (Kaby Lake)** bitgenau deterministisch und ohne dynamische Heap-Allokationen arbeitet.

---

## 2. Sequenz- & Architekturdiagramm

![Sequenz- & Architekturdiagramm: Präemptiver Pro-Kern-O(1)-Bitmap-Scheduler (A1181 .. A1708)](../../assets/preemptive-scheduler-sequence.png)

```mermaid
flowchart TD
    IRQ["Timer-IRQ 0x30 / Resched-IPI 0x31 / IPC-Block"] --> EOI["ApicOps::eoi() (xAPIC MMIO vs. x2APIC MSR 0x80B)"]
    EOI --> BSR{"ready_mask != 0?"}
    BSR -- "Ja: BSR (niemals LZCNT!)" --> Pick["O(1) Dequeue aus Prio 1..31 (28..31 Treiber, 16..27 Server, 8..15 MLFQ)"]
    BSR -- "Nein: Idle-Pfad" --> Lazy["Lazy-CR3 & Lazy-FPU aktiv lassen (0 TLB-Flush auf A1181!)"]
    Lazy --> SMTSet["2-Stufen-SMT-Idle-Maske setzen (idle_logical + ggf. idle_phys)"]
    SMTSet --> ARAT{"caps.has_arat?"}
    ARAT -- "Nein (A1181 Merom/Penryn)" --> HLT1["Nur STI; HLT (C1/C1E — LAPIC-Timer läuft weiter)"]
    ARAT -- "Ja (A1278 .. A1708)" --> HLT2["STI; HLT / tiefere C-States erlaubt"]
    Pick --> Switch["Dispatcher: GPR-TrapFrame + FXSAVE (512 B) / XSAVEOPT (CPUID.0DH)"]
    Switch --> MMU{"next.cr3 != active_mm_cr3?"}
    MMU -- "Ja" --> LoadCR3["CR3 wechseln (Legacy-CR3 auf A1181 / PCID+NOFLUSH ab A1278)"]
    MMU -- "Nein (gleicher Prozess nach Idle)" --> KeepCR3["Warmen TLB direkt weiterverwenden"]
    LoadCR3 --> Arm["Quantum bewaffnen (LAPIC One-Shot/Periodic oder IA32_TSC_DEADLINE)"]
    KeepCR3 --> Arm
```

---

## 3. Die fünf Generationsgrenzen (`Core 2 Duo A1181` bis `Kaby Lake A1708`)

Zwischen Merom/Penryn (`A1181`), Ivy Bridge (`A1278`/`A1425`), Broadwell (`A1502`) und Skylake/Kaby Lake (`A1708`) liegen fünf subtile x86_64-Architekturgrenzen, die im Scheduler-/Dispatcher-Design explizit abgefangen werden:

### 3.1 Grenze 1 — Die `LZCNT`/`TZCNT`-Falle bei der Prioritäts-Bitmap (`BSR`/`BSF` erzwingen)
- **Hardware-Falle:** `LZCNT` (`F3 0F BD`) und `TZCNT` (`F3 0F BC`) wurden erst mit Haswell (`A1502`, BMI1/LZCNT) eingeführt. Wird `F3 0F BD` auf einem `A1181` (Core 2 Duo) oder `A1278`/`A1425` (Sandy/Ivy Bridge) ausgeführt, löst die CPU **keinen `#UD` (Invalid Opcode)** aus, sondern dekodiert die Sequenz stillschweigend als **`REP BSR`**! Da `BSR` den höchsten gesetzten Bit-Index (`31 - führende_nullen`) statt der führenden Nullen liefert, würde ein `31 - lzcnt(mask)`-Ausdruck auf alter Hardware die Priorität exakt invertieren.
- **Verbindliche Lösung (`proc/sched/bitmap.rs`):**
  - Keine Abhängigkeit davon, welchen Opcode LLVM für `u32::leading_zeros()` / `trailing_zeros()` auf verschiedenen Target-JSONs wählt.
  - Auf `x86_64` nutzt `highest_bit_u32(mask: u32) -> Option<u8>` nach explizitem `if mask == 0 { return None; }` direkt inline **`bsr eax, edi`**, und `lowest_bit_u32(mask: u32) -> Option<u8>` (für die SMT-Idle-Maske) direkt **`bsf eax, edi`** (mit identischem arithmetischem Host-Fallback für Nicht-x86-Tests).
  - Das CI-/ISA-Audit prüft per `llvm-objdump -d`, dass in `kernel.a1181`, `kernel.a1278` und `kernel.a1425` **0** `lzcnt`/`tzcnt`-Instruktionen vorkommen.

### 3.2 Grenze 2 — Preemption-Timer & Schlafzustände (`ARAT` & `TSC-Deadline`)
- **Hardware-Falle:** `A1708` (und `A1278`..`A1502`) unterstützen `IA32_TSC_DEADLINE` (`CPUID.01H:ECX[24]`, ticklose One-Shot-Deadlines per `WRMSR 0x6E0` ohne MMIO-Buszugriff) sowie **`ARAT`** (*Always Running APIC Timer*, `CPUID.06H:EAX[2]`). Dem `A1181` fehlt `TSC-Deadline`, und vor allem 65-nm-Merom-Kernen fehlt `ARAT`: Schickt der Idle-Thread den Kern dort z. B. per `MWAIT` in tiefere Schlafzustände ab `C3`, bleibt der Local-APIC-Timer stehen und der Kern wacht zum Zeitscheiben-Ende nicht mehr auf.
- **Verbindliche Lösung (`arch/cpu_caps.rs` + `arch/timer.rs`):**
  - `CpuSecurityCaps` wird um `has_tsc_deadline: bool` (`CPUID.01H:ECX[24]`) und `has_arat: bool` (`max_basic_leaf >= 6 && (CPUID.06H:EAX & (1 << 2)) != 0`) erweitert.
  - **Universelle Basis:** Klassischer Local-APIC-Timer (Periodic `1000 Hz` bzw. kalibrierter One-Shot über `LAPIC_TIMER_ICR`) funktioniert auf `A1181`..`A1708` identisch.
  - **ARAT-Idle-Sperre:** Ist `!caps.has_arat`, nutzt der Per-Core-Idle-Thread ausschließlich einfaches **`sti; hlt`** (`C1`/`C1E`), niemals tiefe `MWAIT`-`C3+`-Substates.
  - **Optionaler Fastpath ab Sandy Bridge (`A1278`..`A1708`):** Bei `caps.has_tsc_deadline && invariant_tsc` schaltet der Per-Core-Timer `LVT_TIMER` auf Mode `0b10` (*TSC-Deadline*, mit architektonischem `mfence; lfence` nach dem LVT-Write) und programmiert Quantum-Deadlines direkt per `wrmsr(0x6E0, now_tsc + quantum_tsc)`.

### 3.3 Grenze 3 — Lazy `CR3`-Switching im Idle-Pfad (fehlendes `PCID` auf `A1181`)
- **Hardware-Falle:** `PCID` (`CR4.PCIDE`, ab Westmere) und `INVPCID` (ab Haswell) fehlen auf dem `A1181` komplett (`TlbFlushStrategy::LegacyCr3Reload`). Jedes Neuladen von `CR3` leert dort den gesamten nicht-globalen TLB.
- **Verbindliche Lösung (`proc/sched/context.rs`):**
  - Da in FerrumOS alle User-`PML4`s die obere Kernel-Hälfte `PML4[256..511]` (Higher-Half-Kernel + Direct Physical Map) 1:1 teilen, darf der Per-Core-Idle-Thread (ebenso wie reine Ring-0-Maintenance-Jobs) in jedem beliebigen User-Adressraum laufen.
  - **Lazy-TLB-Protokoll:** Jeder Kern führt `active_mm_cr3: u64` und `lazy_tlb_pid: ProcessId`. Wechselt der Kern `User(P) -> Idle`, wird `CR3` **nicht** auf `KERNEL_PML4` umgeladen! Wacht `User(P)` nach einem kurzen `HLT` (z. B. nach Tastatur- oder Storage-IRQ) auf demselben 2-Kern-Laptop wieder auf, gilt `P.cr3 == active_mm_cr3` → **`0` `CR3`-Writes und `0` TLB-Flushes auf dem `A1181`**.
  - **Sicheres Teardown (`sys_exit` / `teardown_user_address_space`):** Bevor die Seitentabellen eines beendeten Prozesses `P` an den Buddy-Allocator zurückfallen, prüft `reap_process`, ob `P` auf dem eigenen oder einem anderen Kern noch als `lazy_tlb_pid` aktiv ist; falls ja, wechselt dieser Kern sofort auf `KERNEL_PML4` (lokal direkt bzw. remote per synchron quittiertem `VEC_IPI_TLB = 0x32`).

### 3.4 Grenze 4 — Wakeup- & Preemption-IPIs (`xAPIC` MMIO vs. `x2APIC` MSR)
- **Hardware-Falle:** `A1181` kennt nur Memory-Mapped `xAPIC` (`0xFEE0_0000`), während neuere Firmware auf `A1502`/`A1708` teilweise bereits mit gesetztem `IA32_APIC_BASE.EXTD` (`x2APIC`, MSR `0x800..0x83F`) übergibt (`x2APIC` lässt sich ohne kompletten APIC-Disable-Zyklus nicht direkt auf `xAPIC` zurückschalten, wohingegen ein `A1708` im `xAPIC`-Modus regulär per MMIO läuft).
- **Verbindliche Lösung (`arch/apic.rs`):**
  - Winziger, statisch gedispatchter **`ApicOps`**-Layer (Auswahl über ein einziges `AtomicBool` / Read-Only-Boot-Flag `X2APIC_ACTIVE` aus `IA32_APIC_BASE[10]`, ohne dynamische Trait-Objekte):
    1. `ApicOps::eoi()`: schreibt `0` nach `[LAPIC_MMIO_BASE + 0xB0]` (`xAPIC`) bzw. `wrmsr(0x80B, 0)` (`x2APIC`).
    2. `ApicOps::send_ipi(target_apic_id: u32, vector: u8)`: wartet im `xAPIC`-Modus auf `ICR_LO.DELIVS == 0`, schreibt `(target_apic_id << 24)` nach `ICR_HI (0x310)` und `vector` nach `ICR_LO (0x300)`; nutzt im `x2APIC`-Modus einen einzigen atomaren `wrmsr(0x830, ((target_apic_id as u64) << 32) | (vector as u64))` ohne Delivery-Status-Polling.
  - Zwei feste IPI-Vektoren in `arch/irq.rs`: `VEC_IPI_RESCHED = 0x31` (Zero-SIMD-Wakeup/Preempt) und `VEC_IPI_TLB = 0x32` (Lazy-TLB-/Page-Shootdown).

### 3.5 Grenze 5 — FPU/SIMD-Sicherung beim Kontextwechsel (`FXSAVE` 512 B vs. `XSAVEOPT` dyn. aus `CPUID.0DH`)
- **Hardware-Falle:** Auf dem `A1181` umfasst der x87/XMM-Zustand exakt `512 B` (`FXSAVE64`/`FXRSTOR64`, `16-B`-aligned; `XSAVE`-Opcodes lösen `#UD` aus). Ab Sandy Bridge bis Kaby Lake (`A1278`..`A1708`) kommen `256-Bit`-YMM-Register hinzu (`XCR0 = 0x7`), die `64-B`-Alignment und die dynamische Bereichsgröße aus `CPUID.0DH.0:EBX` (`832 B` für x87+SSE+AVX) verlangen.
- **Verbindliche Lösung (`proc/fpu.rs` + `arch/cpu_caps.rs`):**
  - `CpuSecurityCaps` liest zusätzlich `CPUID.0DH.1:EAX[0]` (`has_xsaveopt`).
  - Auf `target-a1181` bleiben alle `xsave*`/`xrstor*`-Opcodes per `#[cfg(not(feature = "target-a1181"))]` physisch aus dem Binary ausgeschlossen (`512 B` `fxsave64`/`fxrstor64`).
  - Auf `A1278`..`A1708` nutzt `save_fpu_state` bei `has_xsaveopt` bevorzugt **`xsaveopt64`** (nutzt das Hardware-Init/Modified-Tracking der CPU und überspringt unveränderte YMM-Bänke), sonst `xsave64`, mit Boot-Assertion `caps.xsave_area_bytes as usize <= FPU_AREA_BYTES` (`1.024 B`, `align(64)`).
  - **Lazy-FPU über Idle hinweg:** Da alle Ring-0-IRQ-Stubs und der Idle-Pfad strikt **Zero-SIMD** sind, bleibt `per_cpu.fpu_owner_pid` über `User(P) -> Idle -> User(P)` erhalten — `FXSAVE`/`XSAVEOPT` + `FXRSTOR`/`XRSTOR` laufen ausschließlich dann, wenn tatsächlich ein **anderer** User-Prozess `Q != P` den Kern übernimmt.

---

## 4. Datenstrukturen & Algorithmen (`crates/kernel/src/proc/sched/`)

### 4.1 32-Stufen-Prioritätsmodell & 8-Stufen-MLFQ (`0` Heap-Allokationen)

| Prioritätsband | Stufen | Scheduling-Klasse & Quantum | Typische Prozesse |
| :--- | :--- | :--- | :--- |
| **Realtime / IRQ-Treiber** | `28 ..= 31` | Fixed-Priority FIFO/RR (`2 ms` Slice + sofortige Preemption) | `Phase-B`-Ring-3-Treiber (`usb-drv`, `audio-drv`, `storage-drv`) & Priority-Inheritance-Boost |
| **System-Server & UI** | `16 ..= 27` | Fixed-Priority Round-Robin (`4 ms` Slice) | `vfs-server`, `FeTerm` / Compositor, `tty-server`, aktive Vordergrund-Shell |
| **Normale Prozesse (MLFQ)** | `8 ..= 15` | **8-Stufen-MLFQ** (`4 ms` @ `15` bis `16 ms` @ `8`) | Reguläre Ring-3-Utilities (`coreutils`, Filter-Pipelines, Build-/Analyse-Tools) |
| **Batch / Background** | `1 ..= 7` | Fixed-Low Round-Robin (`20 ms` Slice) | Hintergrund-Indexierung, Scrubbing, Niedrigprioritäts-Jobs |
| **Per-Core-Idle** | `0` *(implizit)* | Aktiv genau bei `ready_mask == 0` | `per_cpu_idle_loop` (`Lazy-CR3` + `ARAT`-geprüftes `STI; HLT`) |

- **MLFQ-Regeln & SMT-Kapazitätsskalierung (`proc/sched/mlfq.rs`):**
  1. Neue oder nach blockierendem I/O (`sys_recv` / `Lease` / `Pulse`) aufwachende Normalprozesse starten auf Stufe `15` (maximale Interaktivität).
  2. Verbraucht ein Prozess im Band `9..=15` sein volles Zeitquantum ohne freiwilliges Blockieren, sinkt er um `1` Stufe (`prio - 1`, Untergrenze `8`).
  3. **Hyper-Threading-Fairness beim Quantum-Abzug:** Läuft ein Prozess allein auf einem physischen Kern (sein HT-Sibling steht in `HLT`), erhält er `100 %` der Ausführungs-Pipeline (`cost = 2` Subticks pro `1-ms`-Tick). Ist der HT-Sibling gleichzeitig mit einem zweiten Prozess aktiv (`!sibling_is_idle`), teilt sich der physische Kern Decoder, ALUs und L1/L2 (~60–65 % Einzel-IPC), sodass nur `cost = 1` Subtick abgebucht wird — kein Prozess wird bloß wegen eines lauten HT-Nachbarn unfair schnell abgestuft.
  4. Alle `250 ms` hebt ein $O(1)$-Anti-Starvation-Boost (`mlfq_periodic_boost`) wartende MLFQ-Prozesse im Band `8..=14` zurück auf `15` (reine Bitmasken-/Ring-Verschiebung unter dem lokalen Runqueue-Lock).
- **Priority Inheritance bei `sys_call`:** Ruft ein hochpriorer Client (`prio_c`) synchron einen niedriger priorisierten Server (`prio_s < prio_c`) auf, erbt der Server `effective_prio = max(base_prio, donated_prio)` bis zum `sys_reply` (knüpft direkt an die bestehende M11-IPC-Infrastruktur an).

### 4.2 Statische Pro-Kern-Runqueue (`PerCpuRunQueue`) & 2-Stufen-SMT-Idle-Maske

```rust
pub const MAX_CPUS: usize = 8;        // Deckt A1181 (2T) bis A1708 (2C/4T) + QEMU -smp 8 ab
pub const NUM_PRIOS: usize = 32;      // Bit 0 unbenutzt (Idle), Bits 1..=31 aktive Queues
pub const PRIO_RING_CAP: usize = 64;  // Deckt MAX_PROCS ohne Überlauf statisch ab

pub struct PrioRing {
    head: u8,
    tail: u8,
    len: u8,
    slots: [u16; PRIO_RING_CAP],      // Kompakte ProcessId-Indizes, 0 Heap-Allokationen
}

pub struct PerCpuRunQueue {
    pub ready_mask: u32,              // Auswahl in O(1) via BSR (niemals LZCNT!)
    pub total_runnable: u16,
    pub current_pid: Option<ProcessId>,
    pub active_mm_cr3: u64,           // Lazy-CR3-Tracking über Idle hinweg
    pub lazy_tlb_pid: Option<ProcessId>,
    pub fpu_owner_pid: Option<ProcessId>,
    pub quantum_ticks_left: u8,
    pub need_resched: bool,
    queues: [PrioRing; NUM_PRIOS],
}
```

- **Speicher- & Stack-Footprint:** Eine `PerCpuRunQueue` belegt `~4,2 KiB` pro logischem Thread und wird beim Booten per `alloc_zeroed` + expliziter `Option`-Initialisierung (`write(None)` gegen die `alloc_zeroed`-Niche-Falle!) auf dem Heap / Per-CPU-Descriptor angelegt — `0` Bytes auf dem `16-KiB`-Kernel-Stack.

### 4.3 Hyper-Threading / Intel-SMT-Architektur (`2C/2T` auf `A1181` vs. `2C/4T` auf `A1278`..`A1708`)

Zwischen den Zielgeräten unterscheidet sich die Kern-/Thread-Topologie grundlegend: **`A1181`** (`Core 2 Duo`, `2C/2T`) und Basis-i5-Modelle des **`A1708`** besitzen kein Hyper-Threading, während **`A1278`**, **`A1425`**, **`A1502`** und Core-i7-Varianten des **`A1708`** **2 physische Kerne mit 4 logischen SMT-Threads (`2C/4T`)** bereitstellen. Zwei HT-Siblings desselben physischen Kerns besitzen zwar getrennte Architekturregister (`GPR`, `XMM`/`YMM`, `CR3`/`PCID`, `GSBASE`, eigener `LAPIC` + `IA32_TSC_DEADLINE`), teilen sich aber **L1I/L1D (`32 KiB`), L2 (`256 KiB`), DTLB/STLB, Decoder, Reorder-Buffer und ALU/AVX-Ports**.

1. **Generationssichere SMT-Topologie-Erkennung (`CPUID.0BH` mit `01H`/`04H`-Fallback):**
   - Die bisherige `(apic_id ^ bsp_apic_id) >= 2`-Heuristik in [`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) wird durch einen echten Topologie-Parser `arch/topology.rs` ersetzt, da Apple-EFIs APIC-IDs je nach Generation als `0,1,2,3` oder `0,2,4,6` vergeben:
     - **Ab Sandy/Ivy Bridge (`A1278`..`A1708`, `max_basic_leaf >= 0x0B` & `CPUID.0BH.0:EBX != 0`):** Liest `LevelType == 1` (`SMT`, `smt_shift = EAX[4:0]`) und `LevelType == 2` (`Core`, `core_shift = EAX[4:0]`) und zerlegt jede `x2APIC_ID` deterministisch in `(pkg_id, phys_core_id, smt_thread_id)`.
     - **Auf Core 2 Duo (`A1181`, kein gültiges Leaf `0x0B`):** Fallback auf `CPUID.01H:EDX[28]` (`HTT`), `CPUID.01H:EBX[23:16]` und `CPUID.04H.0:EAX[31:26]` → erkennt zuverlässig `2` physische Kerne mit je `1` Thread (`smt_siblings_mask[c] = 1 << c`).
   - **All-AP-Bring-up (`AP1 .. AP_{N-1}`):** `arch/smp.rs` startet alle in der `MADT` aktivierten logischen CPUs (bis `MAX_CPUS = 8`) mit jeweils eigenem `16-KiB`-Kernel-Stack + Guard-Page, eigener `GDT`/`TSS` (`rsp0`, `IST1`), eigenem `GSBASE`-Per-CPU-Slot und identischem `IA32_PAT` + `OSFXSR`/`OSXSAVE`.

2. **2-stufige SMT-Idle-Maske & Core-Spreading (`proc/sched/smt_mask.rs`):**
   - Zwei globale `AtomicU32`-Bitmasken bilden den Schlafzustand in Echtzeit ab:
     - `IDLE_LOGICAL_MASK`: Bit `c` gesetzt, sobald logischer Thread `c` in den Idle-Pfad eintritt.
     - `IDLE_PHYS_MASK`: Bit `c` gesetzt genau dann, wenn **alle** logischen Siblings dieses physischen Kerns idle sind (`(idle_logical & smt_siblings_mask[c]) == smt_siblings_mask[c]`).
   - **`select_target_cpu(last_cpu)` in $O(1)$ per `BSF` (*Core Spreading vor SMT-Packing*):**
     1. `(idle_phys & (1 << last_cpu)) != 0` → `last_cpu` (warmer L1/L2 + warmer Lazy-TLB/FPU + komplett freier physischer Kern!).
     2. `idle_phys != 0` → `bsf(idle_phys)` (weist einem zweiten Prozess garantiert den **anderen physischen Kern** zu, statt ihn auf den HT-Sibling von Kern 0 zu packen!).
     3. `(idle_logical & (1 << last_cpu)) != 0` → `last_cpu` (erst ab `>= 3` lauffähigen Prozessen wird ein freier HT-Sibling genutzt, bevorzugt mit warmem Lazy-TLB).
     4. `idle_logical != 0` → `bsf(idle_logical)`.
     5. Sonst logische CPU mit minimaler kombinierter Kernlast (`core_load = rq[c].len + rq[sibling].len`).

3. **SMT-Sibling-Relief für Echtzeit-Treiber, `HLT`-Pipeline-Freigabe & `PAUSE`-Disziplin:**
   - **Sofortige Pipeline-Rekombination durch `HLT`:** Geht ein HT-Sibling in `STI; HLT`, gibt die Intel-Hardware seine ROB-, Load/Store-Buffer- und TLB-Partitionen augenblicklich zu `100 %` an den weiterlaufenden Nachbar-Thread frei (der physische Kern schläft erst, wenn *beide* Siblings in `HLT` stehen).
   - **SMT-Sibling-Relief (*Noisy-Neighbor-Schutz*):** Läuft auf `T0` ein hochpriorer `Phase-B`-Treiber oder Compositor (`Prio 28..31`, z. B. Audio-DMA oder `120-Hz`-UI) und auf seinem HT-Sibling `T1` ein niedrigpriorer MLFQ-/Batch-Prozess (`Prio <= 15`), während der andere physische Kern komplett frei wird (`IDLE_PHYS_MASK != 0`), migriert der Scheduler `T1` aktiv auf den freien physischen Kern, damit `T0` ungebremste Single-Thread-Latenz erhält.
   - **Spinlock-Fairness auf HT-Paaren (`PAUSE` = `F3 90`):** Wartet `T1` kurz auf ein `IrqSpinLock` (Runqueue, `IPC`, `IOAPIC_LOCK`), das `T0` auf demselben Kern hält, ist `core::hint::spin_loop()` (`pause`) zwingend — ohne `pause` flutet der wartende HT-Thread die gemeinsame Ausführungs-Pipeline mit spekulativen Loads und bremst den Lock-Inhaber aus.
   - **Threadgenaue Lazy-TLB-Shootdown-Maske:** Da jeder HT-Thread eigene `CR3`/`PCID`-Register und eigene TLB-Tags hält, trackt `PerCpuRunQueue` `active_mm_cr3` pro logischer CPU (`0..num_logical_cpus`), und `reap_process` sendet `VEC_IPI_TLB (0x32)` gezielt an jeden betroffenen logischen SMT-Thread.

### 4.4 Aufbrechen von `proc/table.rs` & Modulstruktur

Zur gleichzeitigen Bereinigung des `proc/table.rs`-Monolithen wird `crates/kernel/src/proc/` sauber aufgeteilt:

- `proc/table.rs`: Kompakte PCB-Definition (`Process`, `ProcessState`, `ProcessTable`-Storage, `< 450 LOC`).
- `proc/spawn.rs`: `ELF64`-Mapping, Stack-/Guard-Page-Aufbau, `alloc_zeroed`-sichere PCB-Initialisierung.
- `proc/reap.rs`: `sys_exit`, `Faulted -> PeerDead`-Benachrichtigung, Lazy-TLB-Shootdown-Check & `ParkedPool`-Rückgabe.
- `proc/sched/bitmap.rs`: `BSR`/`BSF`-Primitive (`#![no_std]`, x86_64-ASM + Host-Tests) & `PrioRing`.
- `proc/sched/mlfq.rs`: 32-Stufen-Klassen, Quantum-Tabelle, Demotion & `250-ms`-Boost.
- `proc/sched/smt_mask.rs`: 2-Stufen-SMT-Topologie & `select_target_cpu`.
- `proc/sched/context.rs`: `KernelContext` / `TrapFrame`-Switch, Lazy-`CR3`, Lazy-FPU, `TSS.rsp0`-Update & `VEC_IPI_RESCHED`.

---

## 5. Umsetzungsphasen (für späteren `/feature`- oder M12-Phase-1-Lauf)

1. **Stufe 1 — CPU-Caps, `ApicOps` & Timer-Abstraktion (`arch/`):**
   - `has_arat`, `has_tsc_deadline`, `has_xsaveopt` in `arch/cpu_caps.rs` + `xsaveopt64` in `proc/fpu.rs`.
   - `ApicOps` (`xAPIC` MMIO vs. `x2APIC` MSR `0x80B`/`0x830`) in `arch/apic.rs` + Vektoren `0x31` (`RESCHED`) und `0x32` (`TLB`) in `arch/irq.rs` + optionaler `IA32_TSC_DEADLINE`-Fastpath.
2. **Stufe 2 — `proc/table.rs`-Split & host-getesteter $O(1)$-Scheduler-Kern (`proc/sched/`):**
   - Aufteilung in `spawn.rs` / `reap.rs` + `bitmap.rs` (`BSR`/`BSF`), `mlfq.rs` und `smt_mask.rs` inkl. vollständiger Host-Unit-Tests.
3. **Stufe 3 — Präemptiver Ring-3-Dispatcher, Lazy-`CR3` & Multi-Thread-SMP (`BSP + AP1..AP3`):**
   - Topologie-Erkennung (`CPUID.0BH` + `01H`/`04H`-Fallback), All-AP-Bring-up aller logischen SMT-Threads (`2C/2T` .. `2C/4T`), Umstellung von `0x30`/`0x31` auf echtes Ring-3-Quantum-Preempt (`CS & 3 == 3`), Lazy-`CR3`/Lazy-FPU im Idle-Thread, `ARAT`-geprüftes `HLT` und SMT-Sibling-Relief.
4. **Stufe 4 — Supervisor-Recovery & Ring-3-SMT-Stresstest-Suite in QEMU:**
   - Zwei nebenläufige IPC-Ping-Pong-Server + ein CPU-Endlosschleifen-Burner (`while {}` in Ring 3 überlebt ohne UI-/Shell-Freeze!) + gezielter Fault-Restart-Test über die QEMU-Smoke-Matrix (`core2duo` `-smp 2`, `ivy`/`broadwell` `-smp 1`, `-smp 2` und `-smp 4,cores=2,threads=2` Hyper-Threading-Topologie!).

---

## 6. Verifikations- & Abnahmekriterien

- **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
  - Bitgenaue Übereinstimmung von `highest_bit_u32` (`BSR`) und `lowest_bit_u32` (`BSF`) über alle `32` Einzelbits, Randmasken (`0`, `1`, `0x8000_0000`, `u32::MAX`) und Zufallsmuster.
  - Deterministische MLFQ-Demotion (`15 -> 8`), I/O-Wakeup-Erhalt, `250-ms`-Anti-Starvation-Boost und Priority Inheritance (`sys_call` → `sys_reply`).
  - 2-Stufen-SMT-Zielkernwahl & Topologie-Parser (`A1181` `2C/2T` ohne HT über `CPUID.01H/04H` vs. `A1278`..`A1708` `2C/4T` mit HT über `CPUID.0BH`, inkl. nicht-trivialer APIC-IDs `0,2,4,6`: Core-Spreading wählt freien physischen Kern vor HT-Sibling; `last_cpu`-Affinität gewinnt bei Gleichstand; SMT-skaliertes MLFQ-Quantum & Sibling-Relief für `Prio >= 28`).
  - Lazy-`CR3`-Entscheidungsmatrix (`User(P) -> Idle -> User(P)` = `0` `CR3`-Switches; `sys_exit(P)` erzwingt Shootdown auf Kernen mit `lazy_tlb_pid == Some(P)`).
  - `CpuSecurityCaps::from_cpuid_leaves`-Matrix für `A1181` (`!arat`, `!tsc_deadline`, `!pcid`, `!xsave`), `A1278`/`A1425` (`arat`, `tsc_deadline`, `pcid`, `xsaveopt`, `!invpcid`), `A1502` & `A1708` (`+invpcid`, `+smap`).
- **ISA- & Stack-Gates (`make esp-release`):**
  - `llvm-objdump -d`: **`0`** `lzcnt`/`tzcnt`-Opcodes in `kernel.a1181`, `kernel.a1278` und `kernel.a1425`; **`0`** AVX/VEX/SSE4.1/`xsave*`/`invpcid`-Opcodes in `kernel.a1181`.
  - `python3 scripts/check-stack-sizes.py`: alle Scheduler-/Dispatcher-Funktionen `<= 2.048 B` (Ziel `< 768 B`), Gesamttiefe `< 16 KiB`.
- **QEMU-Smoke-Matrix (`make test-qemu-smoke`):**
  - Alle Profile (`a1181` `-cpu core2duo -smp 2` TCG, `a1278`/`a1502` mit `-smp 1`, `-smp 2` sowie expliziter Hyper-Threading-Topologie `-smp 4,cores=2,threads=2`) bestehen inkl. präemptivem Ring-3-Endlosschleifen-Test ohne Shell-/HUD-Blockade.
