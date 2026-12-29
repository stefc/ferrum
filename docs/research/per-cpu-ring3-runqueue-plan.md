# Plan: Per-CPU-Entkopplung des Ring-3-Laufzeitpfads & präemptive `PerCpuRunQueue`-Anbindung

**Tracking:** Backlog-Ticket `[TD-30]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#53](https://github.com/stefc/ferrum/issues/53)

---

## 1. Kontext & Problemstellung

Bis Milestone M11 (Microkernel `Phase A` + präemptiver Scheduler-Unterbau `[PERF-06]` /
[#16](https://github.com/stefc/ferrum/issues/16)) liefen zwar bereits die `CPUID.0BH`-Topologie-Erkennung,
die `64`-Bit-Prioritäts-Bitmaps (`PerCpuRunQueue`), `VEC_IPI_RESCHED` (`0x31`), `VEC_IPI_TLB` (`0x32`) und der
Zero-SIMD-Timer-Cut (`0x30`), der eigentliche **Ring-0 ↔ Ring-3-Übergangspfad** in
[`crates/kernel/src/proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs) war jedoch noch an
globale Single-Core-Strukturen gebunden:

1. **Globale Übergangspuffer (Race-Gefahr bei echtem SMP-Ring-3):** Ein einziger globaler `RING0_RETURN_CTX`,
   ein globaler `KERNEL_FPU_SAVE`-Puffer, ein globaler `NEST_DEPTH`-Zähler sowie globale
   `LAST_USER_FAULT_*`-Variablen verhinderten, dass `BSP` und `AP1..AP3` gleichzeitig unabhängige
   Ring-3-Prozesse (z. B. `usb-drv.elf` auf `AP2` parallel zu `coreutils.elf` auf `BSP`) betreten und wieder
   nach Ring 0 verlassen konnten.
2. **Falscher `TSS.rsp0`-Fallback auf Sekundärkernen:** `restore_kernel_address_space()` setzte `TSS.rsp0`
   nach einem Prozess-Exit oder Fault hart auf das Linker-Symbol `__stack_top` des `BSP`, statt den
   jeweiligen Per-CPU-Idle-Kernel-Stack des ausführenden APs wiederherzustellen.
3. **Lineares Prozess-Scanning statt `PerCpuRunQueue`:** `SYS_YIELD`, blockierendes `SYS_CALL`/`SYS_RECV`,
   `SYS_PULSE`-Wakeups und der AP-Idle-Loop nutzten noch nicht durchgängig die $O(1)$-`PerCpuRunQueue`
   inklusive SMT-Core-Spreading (`idle_phys` vor `idle_logical`) und `VEC_IPI_RESCHED`.

Ticket `[TD-30]` ([#53](https://github.com/stefc/ferrum/issues/53)) wurde als `Priority: Urgent`-Fundament für
Milestone M12 Phase 1 definiert und **ist im Code auf `dev` bereits vollständig implementiert und in der
QEMU-SMP-Matrix (`-smp 1`, `-smp 2`, `-smp 4,cores=2,threads=2`) verifiziert**. Dieses Planungsdokument
archiviert die realisierte M12-Architektur im Detail, analysiert verbleibende Schnittstellen zu parallelen
Folgetickets (`#51`, `#63`, `[TD-39]`) und legt die exakten echten MacBook-Hardware-Abnahmekriterien
(`A1181`–`A1502`, gekoppelt mit `[TD-36]`) zum formalen Schließen von `#53` fest.

---

## 2. Code-IST-Analyse (`dev` nach Milestone M12 & M13)

Eine Detailprüfung von [`crates/kernel/src/proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs)
(`1.397 LOC`), [`crates/kernel/src/proc/sched/context.rs`](../../crates/kernel/src/proc/sched/context.rs)
(`641 LOC`), [`crates/kernel/src/ipc/mod.rs`](../../crates/kernel/src/ipc/mod.rs) (`675 LOC`),
[`crates/kernel/src/arch/syscall.rs`](../../crates/kernel/src/arch/syscall.rs) (`686 LOC`) und
[`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) (`699 LOC`) auf `dev` bestätigt den
folgenden realisierten Stand:

### 2.1 Vollständig umgesetzte Per-CPU-Entkopplung (`sched_proc.rs`, `syscall.rs`, `smp.rs`)

- **Cacheline-isolierter `PerCpuRing3Slot` (`sched_proc.rs` Z. `61–116`):**
  - `#[repr(C, align(64))] struct PerCpuRing3Slot` trennt für alle `0..MAX_CPUS` (`8` logische Kerne) strikt:
    - `ring0_return_ctx: Ring0ReturnCtx` (`active`, `rip`, `rsp`, `rflags`, `rbx`, `rbp`, `r12..r15`),
    - `idle_kernel_rsp: u64` (registrierter Per-CPU-Idle-Stack für `TSS.rsp0`),
    - `nest_depth: u32` (begrenzte Re-Entranz bis `MAX_RING3_NEST_DEPTH = 4`, z. B. für `ipcbench`),
    - `last_fault_vec`, `last_fault_err`, `last_fault_cr2`, `last_fault_rip`, `last_fault_valid`,
    - `kernel_rpc_reply_valid`, `kernel_rpc_reply_status`, `kernel_rpc_reply_words: [u64; 4]` (für synchrone
      `ProcessId::KERNEL_RPC`-Antworten von Ring-3-Treiber-Daemons).
  - Durch `align(64)` (`128 B` = exakt 2 Cachelines pro Slot) tritt keinerlei False Sharing zwischen `BSP` und
    `AP1..AP3` auf.
- **Per-CPU-FPU-Sicherung (`sched_proc.rs` Z. `144–153`, `189–196`):**
  - `KERNEL_FPU_SAVE: [KernelFpuArea; MAX_CPUS]` (`#[repr(C, align(64))]`, je `FPU_AREA_BYTES`) sichert den
    Ring-0-SIMD-Zustand jedes Kerns isoliert (`512-B`-`FXSAVE64` auf `A1181` Core 2 Duo vs. `XSAVE64` /
    `XSAVEOPT64` auf `A1278`–`A1502`).
  - `CURRENT_FPU_VIRT: [AtomicU64; MAX_CPUS]` hält pro Kern die User-FPU-Adresse bereit, die auch der
    präemptive ASM-Timer-Stub (`irq_stub_apic_timer` in `arch/irq.rs` über `gs:[40]`) vor jedem Rust-Aufruf
    sichert.
  - Bei geschachteltem `run_process_sync` auf demselben Kern lagert `save_outer_kernel_fpu(cpu)` den äußeren
    `KERNEL_FPU_SAVE[cpu]`-Block temporär 64-Byte-aligned auf den SLUB-Heap aus und restauriert ihn samt
    `NestedRing3Snapshot` beim Rücksprung.
- **Per-CPU-`TSS.rsp0` & `GS_BASE` (`arch/smp.rs` Z. `339–347`, `sched_proc.rs` Z. `417–443`,
  `arch/syscall.rs` Z. `89–124`):**
  - Beim Boot jedes APs registriert `ap_rust_entry()` (`arch/smp.rs`) seinen eigenen `16-KiB`-Kernel-Stack via
    `sched_proc::set_cpu_idle_kernel_rsp(cpu_idx, st & !0xF)` und initialisiert seine eigene `GDT`/`TSS`
    (`gdt::init_ap`) sowie seinen eigenen `PerCpuSyscallData`-Block in `IA32_GS_BASE` (`syscall::init_ap`,
    `gs:[20] = cpu_id`).
  - `restore_kernel_address_space_for_cpu(cpu)` lädt `KERNEL_MASTER_PML4` (`PCID 0`), liest
    `cpu_idle_kernel_rsp(cpu)` (mit Fallback auf `__stack_top` nur für `cpu == 0`) und setzt sowohl
    `gs:[0]` (`kernel_rsp`) als auch `TSS.rsp0` kerngenau über `set_kernel_rsp_for_cpu`.

### 2.2 Vollständig umgesetzte `PerCpuRunQueue`-Integration (`context.rs`, `ipc/mod.rs`)

- **$O(1)$-Enqueue mit SMT-Core-Spreading & `VEC_IPI_RESCHED` (`context.rs` Z. `97–128`):**
  - `enqueue_ready_process(pid, prio, preferred_cpu)` wertet über `select_target_cpu_pure` die zweistufige
    SMT-Maske (`SMT_STATE`: `idle_phys_mask` vor `idle_logical_mask`, Cache-Affinität auf `last_cpu`) aus,
    reiht den Prozess in `RUNQUEUES[target_cpu]` (heap-allozierte `Box<PerCpuRunQueue>`, `0 B` auf dem
    `16-KiB`-Stack, Bit-Scan strikt per `BSR`/`BSF` ohne `LZCNT`/`TZCNT`!) ein und weckt entfernte Kerne via
    `ApicOps::send_ipi(apic_id, VEC_IPI_RESCHED)`.
- **Work-Stealing-Dequeue & aktiver AP-Scheduler-Loop (`context.rs` Z. `132–150`, `307–340`):**
  - `dequeue_next_ready_for_cpu(cpu_idx)` bedient zuerst die eigene Queue und stiehlt bei Bedarf den
    höchstprioren `Ready`-Prozess einer anderen Online-CPU.
  - `ap_scheduler_idle_loop(cpu_idx)` (auf `AP2..AP3` sofort nach Boot, auf `AP1` nach Abschluss des
    `GLYPH_ATLAS`-Prebakes) prüft auf wartende `Ready`-Prozesse, führt sie über
    `run_daemon_slice_on_cpu(cpu_idx, pid)` mit bewaffnetem MLFQ-Timer-Quantum aus und schläft im Leerlauf
    `ARAT`-sicher per atomarem `sti; hlt` (`C1`).
- **Durchgängige Anbindung von `0x30`-Timer und IPC (`context.rs` Z. `256–301`, `ipc/mod.rs` Z. `60–75`,
  `248–278`, `506–528`):**
  - `handle_ring3_timer_preempt` (`0x30`) stuft `effective_priority` per MLFQ herab, sichert bei
    `PROCESS_FLAG_DAEMON`-Prozessen den gesamten Register-Frame in `saved_frame`, reiht den Prozess per
    `enqueue_ready_process` wieder ein und kehrt über `populate_ring0_return_exception_frame` sauber in den
    Scheduler-Loop des Kerns zurück.
  - `SYS_YIELD` (`sched_proc.rs` Z. `554–594`), blockierendes `SYS_CALL` / `SYS_RECV`, `SYS_PULSE` sowie
    `IrqControl::drain_pending_pci_irqs_to_pulses` nutzen sämtlich `dequeue_next_ready_for_cpu` bzw.
    `enqueue_ready_process`.
- **Vorhandene Tests auf `dev`:**
  - Host-Unit-Tests `nested_ring3_snapshot_preserves_outer_context_on_exit_and_fault` und
    `per_cpu_ring3_contexts_isolate_concurrent_cores_and_nested_calls` in `sched_proc.rs`.
  - Bare-Metal-Selbsttest `run schedtest` (`context.rs` Z. `344–599`) prüft live `BSR`/`BSF`, echte
    `0x30`-Preemption einer `jmp $`-Endlosschleife (`EB FE`), Lazy-`CR3`/Lazy-FPU, isolierten Ring-3-`#PF` +
    Lazy-TLB-Shootdown (`0x32`) sowie `VEC_IPI_RESCHED`-Roundtrips über alle Online-APs in der QEMU-Matrix.

### 2.3 Offene Restpunkte & Architektur-Randfälle bis zum Schließen von `#53`

Obwohl die Kernimplementierung von `[TD-30]` auf `dev` abgeschlossen ist, bestehen drei klar abgegrenzte
Restpunkte:

1. **Echte MacBook-Hardware-Verifikation des finalen Standes (`A1181`–`A1502`, vgl. `[TD-36]`):**
   - Auf physischer Hardware wurde am `29.12.2026` der Zwischenstand `v0.12.175+5deda6d` gebootet
     ([`docs/audio-benchmarks.md` §7](../audio-benchmarks.md)), jedoch noch ohne protokollierten
     `run schedtest`-Lauf
     auf dem finalen `0`-Symbol-Microkernel-Stand (`d2c1ad6` / M13) über beide Topologie-Klassen (`2C/2T` ohne
     HT/PCID/ARAT auf `A1181` vs. `2C/4T` mit HT/PCID/AVX auf `A1278`, `A1425`, `A1502`).
2. **Doppel-Run-Guard bei gleichzeitigem Work-Stealing (`in_runqueue` / `Running`-Invariante):**
   - Während `PROCESS_FLAG_DAEMON`-Prozesse über `ap_scheduler_idle_loop` -> `run_daemon_slice_on_cpu` laufen,
     nutzen Vordergrund-Shell-Applets aktuell noch das synchrone `run_process_sync(pid)` auf `BSP`, und
     `driver_rpc::call_service_words` weckt Ring-3-Treiber synchron vom aufrufenden Kern aus.
   - Sobald Streaming-Pipelines (`[TD-28]` / [#51](https://github.com/stefc/ferrum/issues/51)), paralleler
     Utility-Boot (`[PERF-09]` / [#63](https://github.com/stefc/ferrum/issues/63)) oder asynchrone
     Multi-Core-Treiber-RPCs (`[TD-39]`) mehrere Prozesse gleichzeitig über `BSP` und `AP1..AP3` treiben, muss
     strikt garantiert sein, dass ein Prozess während seines Übergangs `Running -> RecvBlocked / Ready`
     niemals
     von einem stehlenden Nachbarkern betreten wird, bevor sein `saved_frame` und FPU-Zustand vollständig im
     PCB abgelegt sind (`in_flight_on_cpu`-Guard).
3. **Vermeidung des linearen `PROCESS_TABLE.pick_next_ready()`-Fallbacks:**
   - An drei Stellen (`sched_proc.rs` Z. `570`, `ipc/mod.rs` Z. `270`, `514`) folgt auf
     `dequeue_next_ready_for_cpu(cpu)` noch ein `.or_else(|| PROCESS_TABLE.lock().pick_next_ready())`. Falls
     `pick_next_ready()` einen `Ready`-Prozess greift, der zugleich noch als Bit in einer `PerCpuRunQueue`
     steht (oder gerade auf einem anderen Kern anläuft), könnte derselbe `ProcessId`-Slot doppelt gezogen
     werden. `PerCpuRunQueue` muss daher die **einzige** Quelle für Scheduler-Dequeues sein (`in_runqueue`
     atomar unter `PROCESS_TABLE`-/`RUNQUEUES`-Disziplin bereinigen).

---

## 3. Zielarchitektur & Technische Spezifikation

### 3.1 Per-CPU-Zustands- & Kontrollfluss-Architektur

```mermaid
flowchart TB
    subgraph CPU["Pro logischem Kern c in 0..MAX_CPUS (BSP, AP1..AP3)"]
        GS["IA32_GS_BASE -> PerCpuSyscallData (align 64)\nkernel_rsp, current_pid_raw, cpu_id\nquantum_subticks_left, preempt_flag, current_fpu_virt"]
        SLOT["PER_CPU_RING3[c]: PerCpuRing3Slot (align 64)\nring0_return_ctx, idle_kernel_rsp\nnest_depth, last_fault_*, kernel_rpc_reply_*"]
        KFPU["KERNEL_FPU_SAVE[c] (align 64)\n512 B FXSAVE64..2688 B XSAVEOPT64"]
        TSS["Per-CPU GDT + TSS\nTSS.rsp0 / TSS.ist1 (32 KiB + Guard)"]
        RQ["RUNQUEUES[c]: Box<PerCpuRunQueue>\n64-Bit Prio-Bitmap (BSR/BSF)\nactive_mm_cr3, lazy_tlb_pid, fpu_owner_pid"]
    end

    TIMER["0x30 irq_stub_apic_timer\n1. Zero-SIMD Fastpath in Ring 0\n2. Ring-3 Quantum-Cut -> save_fpu_stub\n3. handle_ring3_timer_preempt"]
    IPI["0x31 VEC_IPI_RESCHED -> preempt_flag=1\n0x32 VEC_IPI_TLB -> CR3=KERNEL_MASTER_PML4 + ACK"]

    GS --> TIMER
    SLOT --> TIMER
    KFPU --> SLOT
    TSS --> GS
    RQ --> SLOT
    IPI --> GS
```

### 3.2 Harte SMP- & Generations-Invarianten

1. **Exklusiver Kern-Besitz (`Process.running_on_cpu: u8`):**
   - Im `Process`-PCB (`crates/kernel/src/proc/table.rs`, `NO_CPU = 0xFF`) wird explizit festgehalten, welcher
     logische Kern den Prozess aktuell ausführt (`running_on_cpu == cpu as u8`, gesetzt unter `PROCESS_TABLE`
     beim Übergang `Ready -> Running`, zurückgesetzt auf `NO_CPU` erst **nachdem** `saved_frame` und User-FPU
     gesichert wurden).
   - `enqueue_ready_process` setzt `p.in_runqueue = true`; sollte `running_on_cpu != NO_CPU` noch aktiv sein,
     wird der Enqueue bis zum Abschluss des Kontext-Saves verzögert bzw. unter demselben Lock-Übergang
     atomar vollzogen.
2. **Eliminierung von `pick_next_ready()` im SMP-Hotpath:**
   - Alle Dequeue-Stellen (`SYS_YIELD`, `BlockedSend`, `RecvOutcome::Blocked`, `ap_scheduler_idle_loop`)
     beziehen lauffähige Prozesse ausschließlich über `dequeue_next_ready_for_cpu(cpu)` (lokale
     `PerCpuRunQueue`
     + Work-Stealing über `online_mask`), sodass ein Prozess niemals gleichzeitig in einer Runqueue verbleibt
     und über einen separaten Tabellen-Scan gestartet wird.
3. **5-Generationen-CPU-Reinheit (`A1181`..`A1708`):**
   - **Core 2 Duo (`A1181`, `2C/2T` ohne HT):** Kein `PCID`/`INVPCID`, kein `XSAVE`/`AVX`, kein `ARAT`, kein
     `LZCNT`/`TZCNT`. `irq_save_fpu_stub` kompiliert auf `target-a1181` physisch ohne `xsave*`-Opcodes (rein
     `fxsave64`), `ap_scheduler_idle_loop` nutzt ausschließlich `sti; hlt` (`C1`), und Bit-Scans in
     `PerCpuRunQueue` verwenden `BSR`/`BSF` mit `mask != 0`-Prüfung.
   - **Ivy Bridge (`A1278`, `A1425`) & Broadwell (`A1502`, `2C/4T` mit HT):** `CPUID.0BH` erkennt Core- vs.
     SMT-Thread-Ebene; `SMT_STATE` belegt zuerst beide physischen Kerne (`idle_phys_mask`), bevor der zweite
     HT-Thread desselben Kerns geweckt wird, und skaliert die Timer-Subtick-Kosten (`cost = 2` bei schlafendem
     Sibling, `cost = 1` bei geteiltem Kern).

---

## 4. Phased Implementation Plan (Restarbeiten & Abschluss-Härtung)

Da die Hauptimplementierung in M12 Phase 1 bereits erfolgt ist, umfasst der Restplan nur noch die gezielte
SMP-Race-Härtung für parallele Multi-Prozess-Workloads sowie die echte Hardware-Abnahme:

### Phase 1 (Bereits auf `dev` erledigt — Referenz): Per-CPU-Slots & `PerCpuRunQueue`-Basis
- **Status:** Erledigt in
  [`crates/kernel/src/proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs),
  [`crates/kernel/src/proc/sched/context.rs`](../../crates/kernel/src/proc/sched/context.rs),
  [`crates/kernel/src/ipc/mod.rs`](../../crates/kernel/src/ipc/mod.rs) und
  [`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs).

### Phase 2 (Offenes Härtungs-Delta): Exklusiver `running_on_cpu`-Guard & Abbau des `pick_next_ready`-Fallbacks
- **Dateien:** [`crates/kernel/src/proc/table.rs`](../../crates/kernel/src/proc/table.rs),
  [`crates/kernel/src/proc/sched_proc.rs`](../../crates/kernel/src/proc/sched_proc.rs),
  [`crates/kernel/src/proc/sched/context.rs`](../../crates/kernel/src/proc/sched/context.rs),
  [`crates/kernel/src/ipc/mod.rs`](../../crates/kernel/src/ipc/mod.rs).
- **Arbeitspakete:**
  - `running_on_cpu: u8` (`NO_CPU = 0xFF`, in `Process::init_in_place` explizit gesetzt) im PCB ergänzen und
    beim Ein-/Austritt in `run_process_sync`, `run_daemon_slice_on_cpu` sowie `switch_active_user_process`
    prüfen (`assert/Err` gegen Doppel-Betreten desselben PCB auf zwei Kernen).
  - Jeden beim Spawn oder Wakeup auf `Ready` gesetzten Daemon-/Pipeline-Prozess ausnahmslos über
    `enqueue_ready_process` einreihen und den ungeschützten
    `.or_else(|| PROCESS_TABLE.lock().pick_next_ready())`-Fallback
    aus `SYS_YIELD`, `SYS_CALL` und `SYS_RECV` entfernen.
  - Neuen Multi-Core-Stresstest in `run schedtest` ergänzen: startet `4` kurzlebige Ring-3-Worker-Stubs
    parallel über `PerCpuRunQueue` auf `BSP + AP1..AP3` (je `100` `SYS_YIELD`- / Timer-Preemption-Runden mit
    kernspezifischen `XMM0..XMM7`-Bitmustern) und verifiziert `0` Register-Korruptionen sowie `0`
    Kontext-Races.

### Phase 3 (Offene Hardware-Abnahme): Verifikation auf `A1181`, `A1278`, `A1425` & `A1502`
- **Kopplung mit `[TD-36]`:** Synchronisation des aktuellen Release-ESP auf den `FERRUMOS`-Test-USB-Stick
  (inkl. `System/Library/CoreServices/boot.efi`), Ausführung von `run schedtest`, `ipcbench` und `ps` auf
  allen vier MacBooks und Archivierung der Ergebnisse in [`docs/audio-benchmarks.md`](../audio-benchmarks.md).

---

## 5. Verifikations- & Abnahmekriterien zum Schließen von `#53`

1. **Host-Unit-Tests (`make test`):**
   - `cargo test -p ferrum-common -p ferrum-kernel --lib` grün, inklusive:
     - `per_cpu_ring3_contexts_isolate_concurrent_cores_and_nested_calls`,
     - `nested_ring3_snapshot_preserves_outer_context_on_exit_and_fault`,
     - neuem Host-Test `concurrent_work_stealing_never_dispatches_running_pcb_twice` (`running_on_cpu` &
       `in_runqueue`-Invariante über 4 simulierte CPUs).
2. **Stack-, Clippy- & ISA-Gates:**
   - `cargo clippy -p ferrum-kernel --lib -- -D warnings` und `make clippy` ohne Warnungen.
   - `python3 scripts/check-stack-sizes.py`: alle Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`.
   - `python3 scripts/check-isa-gates.py`: `0` `xsave*`/AVX/SSE4.1/`lzcnt`/`tzcnt`-Opcodes in `kernel.a1181`
     (`core2`), `0` SIMD-Registerzugriffe in allen `22` `irq_stub_*`-Fastpaths.
3. **QEMU-SMP-Smoke-Matrix (`make test-qemu-smoke`):**
   - `[SCHED-TEST] PASS` auf allen Topologien:
     - `-smp 1` (Single-Core-Fallback: `smp_ipi SKIP`),
     - `-smp 2` (`core2` / `A1181`-Profil: `2C/2T`, `smt=0`, `online_cpus=2`, `fxsave64`),
     - `-smp 4,cores=2,threads=2` (`ivy` & `broadwell`: `2C/4T`, `smt=1`, `online_cpus=4`, `tlb_ack_mask=0xe`,
       paralleler 4-Worker-XMM-Integritätstest `OK`).
4. **Echte MacBook-Hardware (`A1181`, `A1278`, `A1425`, `A1502` vom `FERRUMOS`-USB-Stick):**
   - `A1181` (`MacBook5,2`, Core 2 Duo): `online_cpus=2/2 (cores=2 smt=0)`, `[SCHED-TEST] PASS`, `ipcbench`
     ohne `#UD` oder `#GP`.
   - `A1278` (`MacBookPro9,2`), `A1425` (`MacBookPro10,2`) & `A1502` (`MacBookPro12,1`):
     `online_cpus=4/4 (cores=2 smt=1 leaf0b=1)`, `[SCHED-TEST] PASS` inkl. `tlb_ack_mask=0xe`, stabiler
     120-Hz-HUD-Betrieb ohne FPU-/XMM-Artefakte und ohne Berührung der internen Apple-SSD.
