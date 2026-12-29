# Milestone M3 – Phase 5: JetBrains-Mono-Atlas, CMOS-RTC, Split-Cards & Rex-TTY-`COM1`-Shell

## 1. Zielsetzung

Vervollständigt die „Forge Glass“-Diagnosekonsole mit echter JetBrains Mono (Regular & Bold) in einem
heapfreien `RG8Unorm`-Acryl-Atlas, Ring-0-CMOS-RTC-Zeiterfassung, Live-Hardware-Split-Cards,
`10-Hz`-Telemetrie-Footer und dem Rex-TTY-Backend samt interaktiver `COM1`-Shell.

## 2. Betroffene Crates & Dateien

- `scripts/gen-jetbrains-spline-font.py`, `crates/kernel/src/graphics/{jetbrains_mono_data.rs,atlas.rs}`,
  `THIRD_PARTY_NOTICES.md`:
  - Reproduzierbarer Offline-Stdlib-Konverter (`--check: OK`, `SIL OFL-1.1`) und 2-Kanal-`RG8Unorm`-Atlas
    (`512×512×2` Non-Retina / `1024×1024×2` Retina, `0 B` Heap; `2×2` SSAA auf Retina mit
    `audio_out.pump()` gegen Soundaussetzer).
- `crates/kernel/src/graphics/{header.rs,diag.rs,footer.rs,cmos_rtc.rs,shell_cmd.rs}`:
  - Header mit luftiger `ϜerrumΩΣ`-Wortmarke und Liquid-Glass-Pills (`MacBookPro*`, ISA, `CPL0 · CLI`).
  - Live-Split-Cards (`HARDWARE & PROTECTION SUMMARY` | `UEFI PHYSICAL MEMORY MAP`) mit
    Tausendertrennzeichen (`CR0`, `CR4`, `XCR0`, `RSDP`, `SMBIOS`, RAM-Statistik).
  - `10-Hz`-Footer mit pulsierender Status-LED, CMOS-RTC (`0x70`/`0x71`, Wochentag per Sakamotos
    Algorithmus), HDA-Status und `COM1:RDY`.
- `crates/kernel/src/tty/{mod.rs,ldisc.rs,vt.rs,serial_client.rs}`:
  - `TtySessionServer`, `LineDiscipline` (Canonical/Raw, History), `VtParser` (`OSC 7501`),
    `SerialTtyClient` (`COM1` 16550-Presence-Check) und Befehle `help`, `sys`, `mem`, `mem --top`,
    `idt`, `audio`, `tty`, `clear`, `gpu`, `light`, `trap bp|panic|gp|pf`.
- `docs/report/milestone-3-abschlussbericht.md` & `docs/roadmap.md`:
  - Dokumentiert vollständige QEMU- & MacBook-Abnahme (`de32023`, Tag `v0.3.0`).

## 3. Pflicht-Unit-Tests & Checks

- `python3 scripts/gen-jetbrains-spline-font.py --check` (`OK`),
  `cmos_rtc::tests::decodes_bcd_24h_12h_and_weekday`.
- QEMU/OVMF (`-m 512M` / `1024M` / `2048M`) & echte Hardware (**A1278**, **A1425**, **A1502**).

## 4. Phasen-Gate

- Milestone M3 (`v0.3.0`, `de32023`) vollständig in QEMU und auf allen drei Ziel-MacBooks bestätigt.
