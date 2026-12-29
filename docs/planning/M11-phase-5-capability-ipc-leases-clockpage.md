# Milestone M11 – Phase 5: 3-stufiges Capability-IPC (`CALL`/`RECV`/`REPLY`, Leases, Pulses, `SharedMem`) & `ClockPage`

## 1. Zielsetzung

Implementiert das vollständige dreistufige `Phase-A`-IPC-System, die Zero-Syscall-`ClockPage` und die beiden
Ring-0-`KernelService`-Gateways (`TtyWriteOnly`, `HeapStatsReadOnly`) gemäß
[`docs/spec/PROCESS_IPC_SPEC.md` §5 & §7](../spec/PROCESS_IPC_SPEC.md) — `0` Bytes Kernel-Heap im IPC-Fastpath und
`100 %` `SMAP`-sicher über die Higher-Half Direct Physical Map.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/ipc/{mod.rs,sync_rpc.rs,lease.rs,pulse.rs,shmem.rs,clock_page.rs,services.rs}` *(neu)*:
  - **Stufe 1 – Synchrones Register-RPC (`sys_call` Nr. `2`, `sys_recv` Nr. `3`, `sys_reply` Nr. `4`):**
    - `40 B` Payload in `RSI`, `RDX`, `R10`, `R8`, `R9` (bzw. `32 B` + `lease_ptr` in `R9` bei `1..=4`
      Leases).
    - Einmalige `ReplyCap(client_pid, token)` beim `sys_recv`, sofort beim `sys_reply` invalidiert.
    - **Direct Handoff** (Time-Slice Donation an wartenden `RecvBlocked`-Server) + **Priority Inheritance**
      (`server.effective_priority = max(...)` bis `sys_reply`, inkl. transitiver Kette bis Tiefe `4`).
    - **Deadlock- & Crash-Schutz:** Selbst-Call → `Err(WouldDeadlock)`; optionales `1000-Hz`-Timeout →
      `Err(Timeout)`; stirbt oder faultet ein Peer während `SendBlocked`/`ReplyBlocked`, weckt der Kernel alle
      Wartenden sofort mit `Err(PeerDead)`.
  - **Stufe 2 – `SMAP`-sichere Memory Leases (`LeaseDesc`, `sys_lease_io` Nr. `6`):**
    - Validiert `ReplyCap`, `lease_idx < 4`, `offset.checked_add(len) <= lease.len` (`Err(LeaseBounds)`),
      Lower-Half-Grenze `< 0x0000_8000_0000_0000` und geht seitenweise über die `PML4` des
      `ReplyBlocked`-Clients (`PTE_PRESENT | PTE_USER`, plus `PTE_WRITABLE` bei `LEASE_WRITE`).
    - Kopiert ausschließlich zwischen den **Higher-Half-Direct-Physical-Map-Adressen
      (`phys_to_virt(client_paddr)` ↔ `phys_to_virt(server_paddr)`)** — benötigt weder Kernel-Heap noch
      TLB-Flushes noch `STAC`/`CLAC` (`SMAP`-immun auf `A1502`!).
  - **Stufe 3 – Pulses (`sys_pulse` Nr. `5`) & RAM-`SharedMem` (`sys_mem_map` Nr. `8`):**
    - Atomares `O(1)`-`pending_pulses |= bits` + Aufwecken aus `RecvBlocked` (sofern
      `pulse_mask & bits != 0`).
    - `sys_mem_map` blendet `SharedMem` oder `ReadOnlyKernelPage` im Fenster
      `0x0000_4000_0000_0000 .. 0x0000_6FFF_FFFF_FFFF` als `PTE_USER | PTE_NX` (`RW` oder `RO`) ein bzw.
      entmappt sie wieder.
  - **`ClockPage` (`clock_page.rs`, `#[repr(C, align(4096))]`):**
    - Physische 4-KiB-Seite mit `Seqlock` (`seq: AtomicU64`), `tsc_base`, `monotonic_base_ns`,
      `wall_offset_ns` (aus `ferrum-hal-clock` CMOS-RTC UTC), `tsc_mult`, `tsc_shift`; im `1-Hz`-RTC-Tick
      kollisionsfrei aktualisiert; Userspace liest mit `lfence; rdtsc` + `u128`-Skalierung
      (`A1181`-kompatibel!).
  - **Ring-0-`KernelService`-Gateways (`services.rs`):**
    - `HeapStatsReadOnly`: beantwortet `OP_QUERY_HEAP_STATS` synchron im `32-B`-Register-Reply
      (`buddy_free_pages`, `buddy_total_pages`, `slub_allocated_bytes`, `stack_peak_bytes`).
    - `TtyWriteOnly`: nimmt `LEASE_READ` (max. `4 KiB` UTF-8/ANSI) entgegen und schreibt über `TTY_LOG_INBOX`
      / aktive Session-Inbox in die „Forge Glass“-Konsole + `COM1`.

## 3. Pflicht-Unit-Tests

- `ipc::sync_rpc::tests::direct_handoff_one_shot_reply_cap_priority_inheritance_and_peer_dead`: Prüft
  `40-B`-Roundtrip, Ablehnung eines doppelt benutzten `ReplyCap`, Priority-Boost + Rückfall nach `sys_reply`,
  `WouldDeadlock` bei Selbst-Call und `PeerDead` bei Server-Crash.
- `ipc::lease::tests::smap_safe_physmap_lease_io_enforces_bounds_rw_flags_and_above_4gib_pages`: Prüft
  seitenübergreifendes `sys_lease_io` (inkl. unaligned Offset und physischer Seiten `>= 0x1_4000_0000`),
  Ablehnung von `LEASE_WRITE` auf Read-Only-Lease/RO-PTE und `u64`-Overflow-Schutz.
- `ipc::clock_page::tests::seqlock_tsc_scaling_is_monotonic_and_overflow_safe`: Prüft `ClockPage`-Formel über
  mehrere Stunden `RDTSC`-Delta (`2,0..3,5 GHz`) mit aktivem `overflow-checks = true`.
- `ipc::pulse::tests::coalesces_64bit_pulses_and_wakes_matching_recv_mask`: Prüft `sys_pulse` + selektive
  `pulse_mask`.

## 4. Phasen-Gate

- `make check`, `make test`, `make clippy`, `make image-release` (`check-stack-sizes.py` grün) und
  `smoke-test-qemu.py` `9/9 PASS`.
