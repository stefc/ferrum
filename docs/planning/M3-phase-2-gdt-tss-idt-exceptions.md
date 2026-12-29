# Milestone M3 – Phase 2: GDT, TSS (`IST1` `32 KiB`) & `256`-Einträge-IDT

## 1. Zielsetzung

Ersetzt die temporären UEFI-Deskriptortabellen unmittelbar nach dem Kernel-Start durch eigene,
vollständig kontrollierte Ring-0-Schutzstrukturen (`GDT`, `TSS` mit dediziertem `32-KiB`-`IST1`-Stack
für Double Faults und eine `256`-Einträge-`IDT` mit Handlern für alle CPU-Exceptions `0..=31`).

## 2. Betroffene Crates & Dateien

- `crates/kernel/src/arch/gdt.rs`:
  - Baut `GDT` (`Null`, `Kernel Code 64-Bit`, `Kernel Data`, `64-Bit TSS`-Deskriptor) und `TSS` mit
    dediziertem `32-KiB`-`IST1`-Notfallstack (`lgdt`, `ltr`, Far-Return zum `CS`-Reload).
- `crates/kernel/src/arch/idt.rs`:
  - Baut die `256`-Einträge-`IDT` (`64-Bit Interrupt Gate 0x8E`), verdrahtet die Ausnahmen `0..=31`
    und weist Vektor `8` (`#DF`) explizit `IST = 1` zu.
- `crates/kernel/src/arch/exceptions.rs` & `crates/kernel/src/arch/mod.rs`:
  - `global_asm!`-Stubs sichern den vollständigen Registerkontext (`InterruptStackFrame` + GPRs +
    Error-Code) und verzweigen in `rust_exception_dispatch`, inklusive Auslesen von `CR2` bei `#PF`.
  - Strikte `#[cfg(all(target_arch = "x86_64", target_os = "none"))]`-Kapselung für Host-Tests.

## 3. Pflicht-Unit-Tests & Checks

- Host-Unit-Tests für GDT-/TSS-/IDT-Deskriptor-Bitlayouts in `ferrum-kernel --lib`.
- QEMU-Test mit `-d int` für gezielte Ausnahmen (`#BP`, `#GP`, `#PF`): kein Triple-Fault, exakte
  Ausgabe von Vektor, `RIP`, `RSP`, `RFLAGS`, Error-Code und `CR2`.

## 4. Phasen-Gate

- Eigene GDT, TSS (`IST1`) und IDT sind im Kernel aktiv und fangen CPU-Exceptions deterministisch ab.
