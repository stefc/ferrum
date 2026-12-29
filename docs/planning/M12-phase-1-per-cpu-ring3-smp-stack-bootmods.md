# Milestone M12 – Phase 1: Per-CPU-Ring-3-Entkopplung (`[TD-30]`), Stack-/SMP-Härtung (`[TD-33]`) & `BootInfo`-v8-Treiber-Preload

## 1. Zielsetzung

Beseitigt vor dem Start dauerhafter Mehrkern-Ring-3-Treiber alle verbleibenden Single-Core-Annahmen im
Ring-3-Laufzeitpfad (`[TD-30]`, [#53](https://github.com/stefc/ferrum/issues/53)), schafft wieder komfortablen
`16-KiB`-Stack-Headroom samt gehärtetem, parallelem All-AP-Bring-up (`[TD-33]`,
[#56](https://github.com/stefc/ferrum/issues/56)) und löst das Microkernel-Boot-Henne-Ei-Problem durch
Preloading der signierten Treiber-ELFs (`EFI/FERRUM/DRV/*.elf`) über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` in
`BootInfo` ABI v8 (`400 B` Layoutgröße bleibt erhalten).

## 2. Betroffene Crates & Dateien

- `crates/common/src/{lib.rs,boot_mod.rs}`:
  - Bump `FERRUM_BOOT_ABI_VERSION` von `7` auf **`8`** bei unveränderter Gesamtgröße
    `size_of::<BootInfo>() == 400`: `reserved: [u64; 4]` wird aufgeteilt in `boot_modules_addr: u64` (Offset
    `368`), `boot_modules_bytes: u64` (Offset `376`) und `reserved: [u64; 2]` (Offset `384`).
  - `#[repr(C)]` `BootModuleTableHeader` +
    `BootModuleDesc { name: [u8; 24], data_phys: u64, data_len: u32, flags: u32 }` (Cross-Bitness-stabil für
    `i686` & `x86_64`, ohne `usize`/`Option`).
- `crates/boot/src/{main.rs,fs_boot.rs}`:
  - Lädt vor `ExitBootServices()` rein über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` (`0 B`
    USB-/Storage-/FS-Treibercode im Bootloader!) alle vorhandenen Dateien unter `\EFI\FERRUM\DRV\*.elf` in
    `EfiLoaderData`-Seiten (`< 4 GiB` für `BOOTIA32.EFI`-Kompatibilität) und trägt die Tabelle in `BootInfo`
    ein (ist `\EFI\FERRUM\DRV\` in frühen Phasen noch leer, bleibt `boot_modules_addr = 0`).
- `crates/kernel/src/{main.rs,mm/reclaim.rs,arch/smp.rs}` (`[TD-33]`):
  - `init_acpi_and_runtime` (`main.rs`) von `2.040 B` auf **`<= 1.400 B`** reduzieren (Heap-/Static-Ablage von
    `AcpiInfo` + Auslagerung der Formatier-/Log-Blöcke in `#[inline(never)]`-Helfer).
  - `arch/smp.rs`: ungemappte `4-KiB`-Guard-Page auch vor dem `32-KiB`-`IST1`-Stack jedes APs, vollständiges
    `free_pages`-Rollback bei Teilfehlern, `stack_probe`-Sentinels für **alle** Online-APs
    (`AP1..AP_{MAX_CPUS-1}`) sowie paralleles `send_init_ipi_u32` an alle MADT-APs in `begin_ap1_init`
    (gemeinsame Überlappung mit dem `10-ms`-HPET-Kalibrierfenster!).
  - `mm/reclaim.rs`: schützt `boot_modules_addr..+boot_modules_bytes` bis zum Import aller Treiber-ELFs in
    `VerifiedElfCache`.
- `crates/kernel/src/proc/{sched_proc.rs,table.rs,sched/context.rs}` & `crates/kernel/src/ipc/mod.rs`
  (`[TD-30]`):
  - Ersetzt globale `static mut` (`RING0_RETURN_CTX`, `KERNEL_FPU_SAVE`, `RING3_NEST_DEPTH`,
    `LAST_USER_FAULT_*`) durch `#[repr(C, align(64))]`-isolierte Per-CPU-Slots (`[...; MAX_CPUS]`) und
    speichert pro CPU den eigenen Idle-Kernel-Stack (`per_cpu_idle_rsp[cpu]`) statt `BSP`-`__stack_top`.
  - Koppelt `SYS_YIELD`, `SYS_CALL`/`SYS_RECV`/`SYS_REPLY`, `sys_pulse`-Wakeups (inkl. `send_resched_ipi`
    `0x31` bei schlafendem Zielkern) und den `0x30`-Timer-Preemptionspfad direkt an `PerCpuRunQueue`, sodass
    Hintergrund-Daemons (`ProcessFlags::DAEMON`) präemptiv auf `BSP` und `AP1..AP3` laufen können, während
    synchrone Shell-Kurzläufer (`run_process_sync`) kompatibel weiterfunktionieren.

## 3. Pflicht-Unit-Tests

- `ferrum_common::tests::boot_info_v8_preserves_400b_cross_bitness_layout`: Prüft
  `FERRUM_BOOT_ABI_VERSION == 8`, `size_of::<BootInfo>() == 400`,
  `offset_of!(BootInfo, boot_modules_addr) == 368` und `BootModuleDesc`-Layout.
- `proc::sched_proc::tests::per_cpu_ring3_contexts_isolate_concurrent_cores_and_nested_calls`: Simuliert
  gleichzeitige Ring-3-Läufe + Faults auf `cpu 0..3` und verifiziert, dass `Ring0ReturnCtx`, `idle_kernel_rsp`
  und `LastUserFaultSnapshot` strikt pro CPU getrennt bleiben.
- `arch::smp::tests::ap_stack_guard_and_parallel_init_plan_handles_oom_rollback`: Prüft Guard-Page-Berechnung
  und vollständige Seitenfreigabe bei Fehler im zweiten Allokationsschritt.
- `mm::reclaim::tests::protects_boot_module_ranges_until_elf_cache_ingest`: Prüft mit Adressen `< 4 GiB` und
  `>= 4 GiB`, dass `BootModule`-Seiten erst nach expliziter Freigabe recycelt werden.

## 4. Phasen-Gate

- `cargo fmt --all -- --check`, `make check`, `make test`, `make clippy`, `make image-release`
  (`init_acpi_and_runtime <= 1.400 B` in `check-stack-sizes.py`!) und `smoke-test-qemu.py` **`10/10 PASS`**
  (inkl. Mehrkern-Ring-3-Paralleltest unter `-smp 4,cores=2,threads=2` und messbar reduziertem `stage9_ms` auf
  `2C/4T`).
