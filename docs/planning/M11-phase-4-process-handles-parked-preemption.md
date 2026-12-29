# Milestone M11 – Phase 4: `Process`, `HandleTable`, `Parked`-Warm-Hüllen-Pool & `FXSAVE`/`XSAVE`-Preemption

## 1. Zielsetzung

Baut die Prozess- und Capability-Verwaltung gemäß
[`docs/spec/PROCESS_IPC_SPEC.md` §2, §4 & §6](../spec/PROCESS_IPC_SPEC.md): generationsbasierte `ProcessId`,
`alloc_zeroed`-sicherer `Process`, 32-Slot-`HandleTable`, `sys_spawn`/`sys_exit`/`sys_yield`, der
`Parked`-Warm-Hüllen-Pool (`< 3 µs` Fast-Rebirth mit Idle-TTL & synchronem `O(1)`-OOM-Shrinker),
`ProcessControl` (`OP_PROC_INSPECT`/`OP_PROC_KILL`, Anti-Zombie) sowie `FXSAVE`/`XSAVE`-gesicherte
Timer-Preemption neben dem bestehenden Ring-0-`CoopScheduler`.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/proc/{mod.rs,handle.rs,table.rs,parked.rs,fpu.rs,sched_proc.rs}` *(neu)*:
  - **`ProcessId { slot: u16, generation: u16 }`**: `generation` wird bei jedem Slot-Reuse und beim Übergang
    nach `Parked` per `wrapping_add(1)` rotiert (Anti-ABA).
  - **`HandleTable` (`32` Slots, `Rights: u16`)**: `Endpoint`, `ReplyCap` (Einmal-Token!), `KernelService`,
    `SharedMem`, `ReadOnlyKernelPage`, `VerifiedElf`, `ProcessControl`.
  - **`Process` (`alloc_zeroed` + explizite `init_in_place`)**:
    - **Pflicht gegen `alloc_zeroed`-Niche-Falle:** Jedes Enum-/`Option`-Feld (`state`, `supervisor`, alle 32
      `HandleSlot`s) wird explizit geschrieben (`write(None)` / `ProcessState::Dead`).
    - Eigener **`16-KiB`-Kernel-Syscall-Stack** hinter einer ungemappten `4-KiB`-Guard-Page (beim
      Kontextwechsel in `TSS.rsp0` und `PerCpuSyscallData.kernel_rsp` eingetragen).
    - Eigene `pml4_phys` (`PML4[256..511]` aus `KERNEL_MASTER_PML4` kopiert, `PML4[0..255]` für User-Segmente
      + User-Stack `0x0000_7FFF_FFFF_F000` mit `4-KiB`-Guard) und `pcid` (`1..=4095` auf `A1278`–`A1502`, `0`
      auf `A1181`).
  - **Syscalls `0`, `1`, `7` (`sys_exit`, `sys_yield`, `sys_spawn`) & `Parked`-Pool (`parked.rs`):**
    - `sys_exit(0)` ohne Fault → `Parked` (Limit `8` Slots, `IDLE_TTL_MS = 5_000 ms`): schließt sofort alle
      `HandleTable`-Slots, entmappt dynamische `sys_mem_map`-Seiten
      (`0x0000_4000_0000_0000..0x0000_6FFF_FFFF_FFFF`), weckt wartende Peers mit `Err(PeerDead)` und rotiert
      `generation`.
    - `sys_spawn` prüft zuerst den `Parked`-Pool auf `(image_ref, applet_idx, stack_pages)` → Fast-Rebirth
      (`.data` frisch kopiert, `.bss` + User-Stack + FPU-Puffer genullt, **0 State-Leak!**); bei Miss frischer
      Aufbau + RO-Code-Sharing.
    - Synchroner `O(1)`-OOM-Shrinker gibt bei Buddy-/PCID-/Slot-Knappheit sofort die älteste `Parked`-Hülle
      über `teardown_user_address_space` frei.
  - **`ProcessControl` & Anti-Zombie:** `OP_PROC_INSPECT` / `OP_PROC_KILL`; ohne offenes Supervisor-Handle
    wird jeder beendete/`Faulted`-Prozess sofort automatisch abgeräumt (`0` Zombies!).
  - **`fpu.rs` (`FXSAVE`/`XSAVE`):** `64-B`-aligned Puffer pro Prozess (`FXSAVE64`/`FXRSTOR64` auf `A1181`,
    `XSAVE64`/`XRSTOR64` mit `XCR0 = 0x7` auf `A1278`–`A1502`) nur bei echtem Prozess-Preemption-Wechsel
    (synchrones GPR-IPC spart `XSAVE`!).

## 3. Pflicht-Unit-Tests

- `proc::table::tests::alloc_zeroed_process_init_leaves_no_enum_or_option_niche_corruption`: Prüft nach
  Vorfüllen mit `0x00` und `0xFF`, dass `init_in_place` alle `Option`- und `HandleSlot`-Felder deterministisch
  auf `None`/`Empty` setzt.
- `proc::parked::tests::parked_rebirth_rotates_generation_scrubs_bss_handles_and_evicts_on_oom`: Prüft
  Anti-ABA (`Err(InvalidHandle)`/`PeerDead` auf altem Endpoint), `.data`/`.bss`-Reset, `5-s`-TTL-Ablauf und
  `O(1)`-LRU-Eviction.
- `proc::handle::tests::rights_delegation_can_only_attenuate_never_escalate`: Prüft `RIGHT_DELEGATE` und
  Rechte-Maskierung bei `sys_spawn`.
- `proc::table::tests::unsupervised_fault_or_nonzero_exit_reaps_immediately_without_zombies`: Prüft, dass
  `Faulted` und `sys_exit(1)` niemals parken und sofort alle Buddy-/RO-Refcounts freigeben.

## 4. Phasen-Gate

- `make check`, `make test`, `make clippy`, `make image-release` (`check-stack-sizes.py` grün) und
  `smoke-test-qemu.py` `9/9 PASS`.
