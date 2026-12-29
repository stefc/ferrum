# Milestone M11 – Phase 2: GDT (`0x18`/`0x20`/`0x28`), `SYSCALL`/`SYSRET`, `PCID`/`SMEP`/`SMAP` & Ring-3-Fault-Isolation

## 1. Zielsetzung

Richtet die komplette `x86_64`-Ring-3-Hardware-Grenze ein: `SYSRET`-kompatibles GDT-Layout auf `BSP` & `AP1`,
Per-CPU-Syscall-Stack-Umschaltung via `SWAPGS`, schneller `SYSCALL`/`SYSRET`-Eintritts-/Austrittspfad mit
kanonischem `RCX`-Schutzgatter, `CPUID`-geprüfte MMU-/Schutz-Features (`PCID`, `INVPCID`, `SMEP`, `SMAP`) für
`A1181`..`A1502` sowie saubere Trennung zwischen Ring-3-Prozess-Faults und Ring-0-Kernel-Panics.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/arch/gdt.rs`:
  - Ausbau von `GlobalDescriptorTable` von `5` auf **`7` Einträge (`56 B`)** auf `BSP` und `AP1`:
    - `0x00` Null, `0x08` Kernel-Code (`DPL=0`), `0x10` Kernel-Data (`DPL=0`),
    - **`0x18` (`0x1B`) User-Data (`DPL=3`)**, **`0x20` (`0x23`) User-Code (`DPL=3`, 64-Bit `L=1`)**,
    - **`0x28..0x37` 64-Bit-TSS** (`IST1` + aktualisierbares `TSS.privilege_stack_table[0]` = `rsp0` via
      `gdt::set_kernel_rsp0(rsp0)`).
- `crates/kernel/src/arch/cpu_caps.rs` *(neu)*:
  - Zentrale `CpuSecurityCaps`-Erkennung per `CPUID` (`has_pcid`, `has_invpcid`, `has_smep`, `has_smap`,
    `has_xsave`, `xsave_area_bytes`).
  - Sichere Aktivierung in `CR4` (`CR4.FSGSBASE` falls vorhanden, `CR4.SMEP`, `CR4.SMAP`, `CR4.PCIDE` erst bei
    sauberem `CR3[11:0] == 0`); `tlb_flush_pcid` mit 3-stufigem Dispatch (`INVPCID` auf `A1502` → `CR3`-Reload
    auf `A1278`/`A1425` → Standard-`CR3` auf `A1181`).
- `crates/kernel/src/arch/syscall.rs` *(neu)*:
  - `#[repr(C)] PerCpuSyscallData { kernel_rsp: u64, user_rsp_scratch: u64, current_pid_raw: u32, cpu_id: u32 }`
    hinter `IA32_KERNEL_GS_BASE` (`IA32_GS_BASE = 0`).
  - Programmierung von `IA32_EFER.SCE = 1`, `IA32_STAR` (`[47:32] = 0x0008`, `[63:48] = 0x0010`),
    `IA32_LSTAR = syscall_entry_asm`, `IA32_SFMASK = IF | DF | TF | AC` (`AC` zwingend löschen für `SMAP` auf
    `A1502`!).
  - Reiner Integer-`global_asm!`-Fastpath `syscall_entry_asm`: `swapgs`, User-`RSP` sichern,
    per-Prozess-`kernel_rsp` laden, `SyscallFrame` (`RAX`, `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`, `RCX`,
    `R11`, Callee-Saved `RBX`, `RBP`, `R12`–`R15`) an `rust_syscall_dispatch` übergeben.
  - **Kanonischer `SYSRET`-Guard:** Vor `sysretq` zwingend prüfen, dass `user_rip < 0x0000_8000_0000_0000` und
    `user_rsp < 0x0000_8000_0000_0000` (verhindert die klassische `x86_64`-`SYSRET`-Privilege-Escalation /
    Ring-0-`#GP` mit User-`RSP`); bei Verstoß Rückkehr über `iretq` bzw. Prozess-Fault!
- `crates/kernel/src/arch/exceptions.rs` & `crates/kernel/src/panic.rs`:
  - Bei `frame.cs & 3 == 3`: **kein** `IN_EXCEPTION`-Lockout und **kein** 2-Plane-Crash-Screen, sondern
    Übergabe von `(vector, error_code, cr2, rip, rsp)` an den Prozess-Fault-Handler, der den aktuellen Prozess
    als `Faulted` markiert und in den Kernel-Scheduler/Supervisor-Kontext zurückkehrt.

## 3. Pflicht-Unit-Tests

- `arch::gdt::tests::sysret_selector_math_and_tss_at_0x28`: Prüft `IA32_STAR`-Selektor-Arithmetik
  (`0x10 + 8 | 3 == 0x1B`, `0x10 + 16 | 3 == 0x23`), `size_of::<GlobalDescriptorTable>() == 56` und
  `TSS_SELECTOR == 0x28`.
- `arch::syscall::tests::canonical_sysret_guard_rejects_higher_half_and_noncanonical_rcx`: Prüft
  `is_safe_for_sysret(rip, rsp, rflags)` gegen `0xFFFF_FFFF_8400_0000`, `0x0000_8000_0000_0000` und gültige
  Lower-Half-Adressen.
- `arch::cpu_caps::tests::tlb_strategy_matches_a1181_ivy_and_broadwell_profiles`: Prüft die
  `CPUID`-Entscheidungslogik für `A1181` (kein `PCID`), `A1278` (`PCID` ohne `INVPCID`) und `A1502`
  (`PCID + INVPCID + SMAP`).

## 4. Phasen-Gate

- `make check`, `make test`, `make clippy`, `make image-release`, Core-2-Duo-ISA-Check (`0`
  `invpcid`/`stac`/`clac` auf `kernel.a1181` bzw. strikt hinter `CPUID`/Byte-Encoding!) und
  `smoke-test-qemu.py` `9/9 PASS`.
