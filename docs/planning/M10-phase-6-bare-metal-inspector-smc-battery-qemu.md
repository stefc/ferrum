# M10 – Phase 6: Nerd-TTY-Cockpit II – Bare-Metal-MMU-/Hardware-Inspektor, `elfinfo`, Batterie/SMC & Multi-Target-QEMU-Matrix (`[UX-04]`, `[UX-07]`, Backlog §14, `[TD-10]`, `[TD-15]`)

**Master-Plan:** [`M10.md`](M10.md) · **Vorherige Phase:**
[`M10-phase-5-nerd-tty-vim-pipes-rprompt-ux14.md`](M10-phase-5-nerd-tty-vim-pipes-rprompt-ux14.md)  
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[UX-04]`, `[UX-07]`, `[TD-10]`, `[TD-15]`,
Backlog §14 (`Batterie-Footer`, `battery`)

---

## 1. Zielsetzung & Motivation

Die Abschlussphase stattet das Nerd-TTY-Cockpit mit tiefen Read-Only-Hardware-, MMU- und
`ELF64`-Inspektionswerkzeugen aus (die in M11 sofort beim Debuggen von Higher-Half, `PT_NOTE`-Signaturen und
Ring-3-Page-Tables helfen), integriert die MacBook-Batterie-/SMC-Telemetrie in Footer und Shell und sichert
den gesamten `v0.10.0`-Stand mit einem automatisierten Multi-Target-QEMU-Smoke-Test ab:

1. **Bare-Metal-MMU-, CPU-, PCIe- & Speicher-Inspektor (`[UX-07]`):**
   - **`ptwalk <vaddr>`:** Liest live `CR3` und traversiert `PML4[i4] -> PDPT[i3] -> PD[i2] -> PT[i1]` (inkl.
     `2-MiB`-HugePage-Erkennung, physischer Zieladresse, dekodiertem `IA32_PAT`-Cache-Modus `WB`/`WC`/`UC`,
     `W^X`-Prüfung und `USER`/`GLOBAL`-Bits).
   - **`cpuid [leaf [subleaf]]` & `msr [name|0xHEX]`:** Strukturierte ISA- & Topologie-Übersicht
     (`SSE2`..`AVX2`, `PCID`, `INVPCID`, `SMEP`, `SMAP`, `MAXPHYADDR`, `APIC-ID`) sowie ein strikt
     **Read-Only-whitelisted** MSR-Inspektor (`IA32_EFER`, `IA32_PAT`, `IA32_APIC_BASE`,
     `IA32_STAR`/`LSTAR`/`FMASK`, `IA32_KERNEL_GS_BASE` sowie `IA32_THERM_STATUS` / `IA32_TEMPERATURE_TARGET`
     für die digitale Intel-CPU-Kerntemperatur in `°C`!).
   - **`pci --dump <bb:dd.f> [--ext]`:** Farbiger `256-B`- (bzw. via `MCFG`-ECAM `4096-B`-)
     Config-Space-Hexdump mit dekodierter Capability-Kette (`PM D0..D3`, `MSI`/`MSI-X` Vektor/Adresse,
     `PCIe Link Speed GT/s & Width x1..x4`).
   - **`xxd <dateipfad | --phys 0xADDR [len]>`:** Farbiger Hex+ASCII-Viewer (Nullbytes gedimmt, druckbares
     ASCII grün, Non-ASCII amber); bei `--phys` wird jede Seite vor dem Zugriff per `ptwalk` auf `PTE_PRESENT`
     validiert; bei großen Dateien auf `/boot/efi` oder `/mnt/data` unterstützt `cat`/`xxd` sauberes
     Paging/Offset-Streaming ohne hartes `16-KiB`-Abbruch-Limit (`[TD-15]`-Verbesserung + `cp`/`mv` für
     `/mnt/data`).
2. **`elfinfo <pfad>` – `#![forbid(unsafe_code)]`-ELF64- & `PT_NOTE`-Inspektor (`[UX-07]`, M11-Vorläufer):**
   - Eigenständiges, bereits zu 100 % nach [`docs/spec/PROCESS_IPC_SPEC.md`](../spec/PROCESS_IPC_SPEC.md) §3 gebautes
     `#![forbid(unsafe_code)]`-Verifier-Modul (`crates/common/src/elf_verify.rs`):
     - Prüft `ELF64`-Header, Segment-Alignment, Adressgrenzen und striktes `W^X` (`PF_W | PF_X` → Fehler).
     - Parst `PT_NOTE`-Einträge vom Owner `"FERRUM\0\0"` (`NOTE_TYPE_SIG1` User-ELF64, `NOTE_TYPE_APPLETS1`
       `32-B`-`AppletEntry`-Tabelle sowie `0x4652_5349` `"FRSI"` Kernel-Note), verifiziert die
       Ed25519-Signatur kanonisch über `ed25519::verify_strict_with` und gibt im Shell-Befehl `elfinfo <pfad>`
       Segmente, Applet-Liste, Signaturstatus und die gemessene Verifikationsdauer in **`µs` (`RDTSC`)** aus!
3. **Apple-SMC-/Batterie-Telemetrie, Batterie-Footer & Hotplug-Pulse (`[UX-04]`, Backlog §14):**
   - **Read-Only Apple-SMC-Treiber (`crates/kernel/src/drivers/smc.rs`, `Ports 0x300..0x31F`):** Kurze, strikt
     timeout-begrenzte Read-Only-Abfrage ausgewählter SMC-Keys (`TC0P`/`TC0D` CPU-Temp, `F0Ac` Fan-RPM,
     `BATP`/`BBIN`/`B0AC`/`B0FC`/`B0DC`/`B0CT`/`B0AV`/`ACIN` Akku & MagSafe) mit sofortigem,
     verzögerungsfreiem No-Op-Fallback in QEMU/OVMF (`0xFF` auf Port `0x304` → `SmcPresent::No`, `0 µs`
     Laufzeitkosten!).
   - **Prozedurales Batterie-Symbol in jeder Footer-Zeile (`crates/kernel/src/graphics/footer.rs`, Backlog
     §14):** Direkt links neben `draw_windrose` (mit passend erweiterter `windrose_reserve`, sodass niemals
     Text überlappt!) in **allen 8 Kompass-Sessions** sichtbar: Füllstand in Kupfer/Grün (bzw. Rot `< 15 %`,
     Blitz-Indikator beim Laden, dezentes AC-/No-Battery-Symbol in QEMU).
   - **Shell-Befehle `battery` & `smc` + Header-Hotplug-Pulse:** `battery` zeigt Health (`%`), Ladestand,
     Design- vs. Full-Charge-Kapazität (`mAh`), Zyklen, Spannung (`mV`) und MagSafe-/Lade-Status;
     USB-/Storage-Hotplug löst einen kurzen bernsteinfarbenen Pulse im HUD aus.
4. **Automatisierter Multi-Target-QEMU-Smoke-Test (`[TD-10]`, `[TD-15]`):**
   - Neues `Makefile`-Target `make test-qemu-smoke` prüft reproduzierbar `kernel.a1278` (`AHCI` +
     `xHCI`/`EHCI` + `FAT32`/`exFAT`), `kernel.a1502` (`NVMe` `512 B` & `4Kn` auf Bus `04`) und `kernel.a1181`
     (`-cpu core2duo`, `OHCI`-Bulk) jeweils inklusive `-smp 2` und `-smp 1`.

---

## 2. Betroffene Crates & Dateien

- **`crates/common/src/{elf_verify.rs,lib.rs}`:** `#![forbid(unsafe_code)]`-ELF64- &
  `PT_NOTE`-Parser/Signaturprüfer (`SIG1`, `APP1`, `FRSI`), direkt wiederverwendbar für `sys_elf_verify` in
  Milestone M11!
- **`crates/kernel/src/drivers/{smc.rs,mod.rs}`:** Read-Only Apple-SMC- & Batterie-Snapshot (`1 Hz` gecacht
  über `RtcSolar1Hz` im `CoopScheduler`, niemals I/O-Port-Reads im `120-Hz`-Render-Loop!).
- **`crates/kernel/src/graphics/footer.rs`:** `draw_battery_icon(...)` neben `draw_windrose(...)`, angepasste
  `windrose_reserve`, Erweiterung von `FooterTelemetry` um `BatteryFooterState`.
- **`crates/kernel/src/shell/{inspect_cmds.rs,fs_cmds.rs,diag_cmds.rs,completion.rs}`:** `ptwalk`, `cpuid`,
  `msr`, `pci --dump`, `xxd`, `elfinfo`, `battery`, `smc`, Streaming-`cat` + `cp`/`mv` auf `rw`-`exFAT`.
- **`Makefile` & `scripts/{run-qemu.sh,smoke-test-qemu.py}`:** Automatisierter Headless-QEMU-Smoke-Test über
  `COM1`.

---

## 3. Hardware- & Sicherheits-Invarianten

> [!CAUTION]
> **1. Strikter Read-Only-Vertrag für Apple-SMC & MSRs:**
> - Auf Apple-SMC (`0x300`/`0x304`) wird ausschließlich das Read-Key-Kommando (`0x10`) mit kurzem
>   `RDTSC`-Timeout (`<= 2 ms`, bei erstem Timeout wird SMC dauerhaft als nicht verfügbar markiert!)
>   ausgeführt — **niemals** `Write Key` (`0x11`), keine Lüfter-Overrides!
> - Vor `rdmsr(0x19C)` (`IA32_THERM_STATUS`) wird zwingend `CPUID.06H:EAX[0]` (Digital Thermal Sensor)
>   geprüft, damit weder in QEMU-TCG (`-cpu core2duo`) noch auf Sondermodellen ein `#GP(0)` ausgelöst wird.

---

## 4. Pflicht-Unit-Tests (Phase 6)

1. **`crates/common/src/elf_verify.rs`:**
   - `elf_verifier_accepts_valid_signed_multi_applet_elf_and_rejects_rwx_or_tampered_bytes`: Prüft ein
     synthetisches signiertes `coreutils.elf` (`SIG1` + `APP1` mit `32-B`-`AppletEntry` ohne implizites
     Padding) sowie Ablehnung von `PF_W | PF_X`, Segment-Überlappung, Integer-Overflows und manipulierten
     `PT_LOAD`-Bytes.
2. **`crates/kernel/src/shell/inspect_cmds.rs`:**
   - `ptwalk_formats_4k_and_2m_pat_wc_and_wx_flags_accurately`: Prüft die Dekodierung gegen einen
     `PageTableBuilder`-Baum auf dem Host.
   - `xxd_phys_refuses_unmapped_guard_pages_without_fault`: Verifiziert den sauberen Fehlerabbruch vor dem
     Lesen ungemappter Adressen (`0x0`, `__stack_guard_page`).
3. **`crates/kernel/src/drivers/smc.rs` & `graphics/footer.rs`:**
   - `smc_probe_aborts_instantly_when_port_returns_0xff`: Verifiziert `0` Hänger in QEMU ohne SMC-Device.
   - `footer_layout_reserves_non_overlapping_space_for_battery_and_windrose`: Prüft Pixel-Bounds für
     Non-Retina und Retina in Session `N` und `E..NW`.
