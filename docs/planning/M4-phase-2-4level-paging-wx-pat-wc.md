# Milestone M4 – Phase 2: 4-Level-Paging (`W^X`, `MAXPHYADDR`, Guard-Pages) & `FB:PAT-WC`

## 1. Zielsetzung

Ersetzt die flachen Firmware-Seitentabellen durch eigene gehärtete 4-Level-Seitentabellen (`CR3`) mit
`W^X`-Speicherschutz, Null-/Stack-Guard-Pages sowie `IA32_PAT` Write-Combining für den GOP-Framebuffer
gegen den Apple-EFI-`MTRR=UC`-Flaschenhals.

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/mm/paging.rs` & `crates/kernel/src/mm/mod.rs`:
  - `PageTableBuilder` mit dynamischer `MAXPHYADDR`-Maskierung aus `CPUID.80000008H` (`36 Bit` auf Ivy
    Bridge `A1278`/`A1425`, `39 Bit` auf Broadwell `A1502` — verhindert `#PF (RSVD)`).
  - Kombiniert **`2-MiB`-HugePages** für zusammenhängenden RAM mit feingranularen **`4-KiB`-Pages**
    für Kernel-Segmente, Guard-Pages und MMIO.
  - Aktiviert `EFER.NXE` und `CR0.WP`: `.text` = `R+X`, `.rodata` = `R+NX`, `.data`/`.bss` = `R+W+NX`;
    `EfiRuntimeServicesCode` bleibt für `SetVariable` ausführbar.
  - Entmappt explizit Seite `0x0000_0000` (`null_guard = true`) sowie `__stack_guard_page` unterhalb
    des Kernel-Stacks (`crates/kernel/kernel.ld`).
  - Programmiert `IA32_PAT` (`MSR 0x277`, `PA4 = 0x01`) auf **Write-Combining (`WC`)** für den gesamten
    GOP-Framebuffer-Bereich (`FB:PAT-WC`).

## 3. Pflicht-Unit-Tests & Checks

- Host-Unit-Tests für `PageTableBuilder` (`2 MiB`/`4 KiB`-Splits, `W^X`-Flags, `PAT-WC`-Bits,
  `MAXPHYADDR`-Maskierung `36/39 Bit`).
- QEMU-Fault-Test (`Del` / Null-Pointer-Zugriff): löst deterministisch `#PF` mit `CR2 = 0x0` in den
  2-Plane-Exception-Screen aus.
- Hardware-Benchmark auf **A1278**, **A1425** und **A1502**: Framebuffer steigt von `~60 fps` auf
  **`120 fps`**, Bootdauer sinkt auf **`~1,5 s`**.

## 4. Phasen-Gate

- Eigene `CR3`-Hierarchie mit `W^X:ON`, aktiven Guard-Pages und `FB:PAT-WC` läuft in QEMU (`-m 512M`
  & `-m 6144M`) sowie auf MacBook-Hardware.
