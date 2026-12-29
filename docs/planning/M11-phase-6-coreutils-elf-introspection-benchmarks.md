# Milestone M11 – Phase 6: Userspace-SDK `ferrum-user-rt`, `coreutils.elf` (`mem`, `date`), Introspektion & Multi-ISA-QEMU-Matrix

## 1. Zielsetzung

Schließt Milestone M11 End-to-End ab: ein schlankes `#![no_std]`-Userspace-SDK (`crates/user-rt`), das
Ed25519-signierte Multi-Entry-Ring-3-Binary **`coreutils.elf`** (`mem` & `date`) auf der Boot-ESP
(`/EFI/FERRUM/coreutils.elf`), interaktive Microkernel-Introspektions- und Benchmark-Befehle (`run`, `ps`,
`capls`, `ipctrace`, `ipcbench`) in der „Forge Glass“-Shell sowie die automatisierte
Multi-ISA-QEMU-Smoke-Matrix über `core2duo` (`A1181`), `ivy` (`A1278` `5G`) und `broadwell` (`A1502`
`+smap,+invpcid`).

## 2. Betroffene Crates & Dateien

- `crates/user-rt/` *(neues `#![no_std]`-Workspace-Crate)* & `apps/coreutils/` *(oder Binary-Target
  `crates/coreutils`)*:
  - `crates/user-rt`: dünne `x86_64`-`syscall0..syscall6`-Wrapper, `LeaseDesc`, `ClockPageReader`
    (`lfence; rdtsc` + `Seqlock`), Stack-basierter `BufWriter<256>` für `TtyWriteOnly`-Leases, Panic-Handler
    (`sys_exit(101)`).
  - **`coreutils.elf` (statisch gelinkt auf `0x0000_0000_0040_0000`, Basis-ISA `SSE2` für universelle
    Lauffähigkeit auf `A1181`..`A1502`, `0` AVX/SSE4.1/RDTSCP!):**
    - **Applet `0 = "mem"`** (`required_caps = CAP_TTY_OUT | CAP_MEM_RO`): ruft `HeapStatsReadOnly` per
      `32-B`-Register-RPC ab, formatiert auf dem User-Stack und gibt das Ergebnis per `LEASE_READ` an
      `TtyWriteOnly` aus (`sys_exit(0)` → `Parked`-Pool).
    - **Applet `1 = "date"`** (`required_caps = CAP_TTY_OUT | CAP_CLOCK_PAGE`): mappt die `ClockPage`
      (`USER | RO | NX`), berechnet UTC-Datum/Uhrzeit + monotone Uptime in `~20 ns` ohne Zeit-Syscall, gibt
      sie per `LEASE_READ` aus (`sys_exit(0)` → `Parked`-Pool).
    - **Applet `2 = "faulttest"`** (nur für gezielten Isolationstest `run faulttest`): provoziert auf Wunsch
      eine Null-Dereferenz in Ring 3, um `Faulted` + `PeerDead` ohne Kernel-Beeinträchtigung auf echter
      Hardware ohne `COM1` zu demonstrieren.
- `Makefile`, `scripts/make-usb-img.sh`, `scripts/update-usb-efi.sh`:
  - Baut `coreutils.elf`, bettet per `scripts/sign-user-elf.py` `NOTE_TYPE_APPLETS1` + `NOTE_TYPE_SIG1`
    (Ed25519) ein und legt die signierte Datei unter `EFI/FERRUM/coreutils.elf` im ESP-Verzeichnis und
    GPT-Image ab (im Dev-Modus mit `config/dev-signing.key`, im Release-Workflow `release.yml` mit
    `FERRUM_SIGNING_KEY`!).
- `crates/kernel/src/shell/{proc_cmds.rs,mod.rs,completion.rs}`:
  - Beim Boot (nach Auto-Mount von `/boot/efi`) einmaliges Laden & `sys_elf_verify` von
    `/boot/efi/EFI/FERRUM/coreutils.elf` in den `VerifiedElfCache` (mit `[PROC-ERR]`-120-Zeichen-Diagnosezeile
    bei Fehlern).
  - Neue Shell-Befehle (mit Tab-Completion & `help`):
    - `run <applet>` (spawnt `mem`, `date` oder `faulttest` in Ring 3 mit minimalen Capabilities und wartet
      nicht-blockierend/kurz bis `Parked`/`Faulted`),
    - `ps` (zeigt aktive, blockierte, `Parked`- und `Faulted`-Slots inkl. `PID:gen`, `PCID`, Priorität, Applet
      & Speicher),
    - `capls [pid]` (zeigt die belegten Slots und `Rights` der `HandleTable`),
    - `ipctrace [on|off|clear]` (kompakter Ringpuffer der letzten `32` IPC-/Spawn-/Fault-Ereignisse mit
      `RDTSC`-Dauer in `ns`/`µs`),
    - `ipcbench` (`RDTSC`-Mikrobenchmark für `40-B`-Register-IPC, `Parked`-Warm-Rebirth
      `spawn -> date -> park`, Kalt-Spawn und Zero-Syscall-`ClockPage`).
- `scripts/smoke-test-qemu.py`:
  - Erweitert die automatisierte Smoke-Matrix um den Ring-3-Nachweis (`[PROC] coreutils.elf verified` +
    Ring-3-`mem`/`date`-Selbsttest beim Boot) auf:
    1. `a1181` (`-cpu core2duo`, TCG, ohne `PCID`/`AVX`),
    2. `a1278` (`-m 5G -smp 2`, `ZoneNormal >= 4 GiB` + `PCID`),
    3. `a1502` (`-cpu Broadwell` / `host`, `PCID` + `INVPCID` + `SMEP` + `SMAP`).

## 3. Pflicht-Unit-Tests

- `shell::proc_cmds::tests::formats_ps_capls_and_ipctrace_tables_cleanly`: Prüft Ausgabeformat und
  Tab-Completion für `run`, `ps`, `capls`, `ipctrace`, `ipcbench`.
- Build-/ISA-Gate auf `coreutils.elf`: `llvm-objdump -d` bestätigt `0` AVX/SSE4.1/RDTSCP-Instruktionen;
  `scripts/sign-user-elf.py --verify` + `1-Bit-Tamper`-Negativtest bestätigen Signaturzwang.

## 4. Phasen-Gate (Gesamtabnahme M11)

- `make check`, `make test`, `make clippy` (`0` Warnungen), `make image-release` (`check-stack-sizes.py` grün,
  `rwx_pages == 0`), Core-2-Duo-ISA-Audit (`BOOTIA32.EFI`, `kernel.a1181`, `coreutils.elf`), Feature-Isolation
  (`llvm-nm`) und `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img` (alle Fälle inkl.
  `5G`-High-RAM & Ring-3-`coreutils.elf` **`PASS`**).
