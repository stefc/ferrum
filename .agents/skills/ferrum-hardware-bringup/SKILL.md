---
name: ferrum-hardware-bringup
description: >-
  Use this skill when planning a new FerrumOS hardware or driver milestone (M8+ storage,
  network, GPU display planes, USB/audio/power), implementing bare-metal PCI/MMIO/DMA drivers,
  debugging MacBook hardware failures without serial console, or deploying test builds to the
  FERRUMOS USB stick.
---

# FerrumOS Hardware-Bring-up & Treiber-Planung (1-Loop-Methodik)

Runbook, um lange USB-Stick-Debug-Schleifen auf echter MacBook-Hardware (`A1181`..`A1708`)
bereits in der Planungs- und QEMU-Phase abzufangen.

## 1. Pflicht-Checkliste in der Milestone-/Phasen-Planung (vor dem ersten Code)

1. **`<MODELL>-hardware.txt` der Ziel-MacBooks auswerten:**
   - Prüfe vorab echte Registerwerte aus `A1181-hardware.txt`, `A1278-hardware.txt`,
     `A1425-hardware.txt`, `A1502-hardware.txt` (vom Bootloader in `crates/boot/src/hw_dump.rs`
     rein lesend vor `ExitBootServices()` erzeugt):
     - **VT-d / IOMMU (`DMAR`):** Ist `VT-d_DMA_TRANSLATION_ACTIVE=1` (`DRHD.GSTS.TES`)?
       Falls aktiv (z. B. Broadwell `A1502`), darf kein ungemapptes `ZoneDma32`-RAM für
       DMA ohne `RMRR`/`EFI_PCI_IO_PROTOCOL` bzw. eigenes IOMMU-Setup vorausgesetzt werden.
     - **PCI-IDs, BAR-Typen (`Mem32` vs. `Mem64`), Capabilities (`MSI-X`/`MSI`/`PM` `D0`/`D3`)**
       und Controller-Capabilities (`AC64`, `EECP`, `CSZ`, `CAP`).
2. **64-Bit-Deskriptor- & Cacheline-Audit:**
   - Prüfe im Datenblatt, ob `AC64 == 1` das Hardware-Deskriptor-Layout verbreitert
     (wie `EHCI` Appendix B `buffer_hi[5]`, selbst wenn QEMU `AC64 == 0` emuliert!).
   - Trenne aktiv vom Controller beschriebene DMA-Deskriptoren (QH/qTD/TRB/PRD/CQ) strikt
     auf `64-Byte`-Cacheline-Grenzen (`#[repr(C, align(64))]` + `const`-`size_of`/`offset_of!`-Asserts),
     damit `clflush` niemals benachbarte aktive Strukturen korrumpiert.
3. **RW1C / RW1CS / RsvdZ-Register-Builder + Unit-Tests einplanen:**
   - Niemals rohes `mmio_write32(reg, mmio_read32(reg) | bit)` auf Status-/Port-Registern!
   - Für jedes Status-/Control-Register mit `RW1C`/`RW1CS`-Bits (z. B. `xHCI PORTSC.PED`,
     `EHCI PORTSC`, `USBLEGCTLSTS`, `AHCI PxIS`/`PxSERR`, `NVMe CSTS`) eine reine `const fn`-Maskenfunktion
     mit dediziertem Host-Unit-Test spezifizieren.
4. **Linux-/BSD-Quirk-Abgleich pro Ziel-PCI-ID:**
   - Vorab gezielt nach Quirks für unsere exakten PCI-IDs in Linux (`drivers/*/*-pci.c`,
     `pci-quirks.c`) suchen (BIOS/SMI-Ownership-Handoff, Reset-Settle-Zeiten, Mux-Register).

## 2. QEMU-Topologie: Jeder Treiberpfad muss lokal DMA ausführen

Kein Controller darf in QEMU mit `0` Geräten „leer“ mitlaufen, bevor auf echter Hardware getestet wird:
- **Dual-USB (`xHCI` + `EHCI`):** Neben `-device qemu-xhci` + `usb-kbd` immer ein High-Speed-Gerät
  direkt an `ich9-usb-ehci1` hängen (`-device usb-storage,bus=ehci.0,port=1,drive=...`; keinen
  Full-Speed-`usb-hub` direkt an `ehci.0`).
- **Storage (ab M8):** Sowohl `ICH9 AHCI` als auch `-device nvme` ausschließlich mit separaten
  temporären Test-Images (`/tmp/*.raw`) in QEMU einbinden (niemals echte Host-/Mac-Volumes!).
- **Core-2-Duo-ISA-Gate (`A1181`):** `BOOTIA32.EFI` und `x86_64-unknown-none-core2/release/ferrum-kernel`
  per `/usr/bin/llvm-objdump -d` auf `0` AVX/VEX/SSE4.1-Instruktionen prüfen.
- **QEMU-`-smbios`- & Image-Pfad-Stolpersteine:** In `-smbios`-Argumenten müssen Kommas in
  Apple-Modellstrings verdoppelt werden (`MacBookPro9,,2`, `MacBookPro12,,1`, `MacBook5,,2`).
  Beim Prüfen von `target/ferrumos.img` per `mcopy` liegen `.disk_label*` unter `::/EFI/BOOT/`.
- **Automatisierte SMP-Smoke-Matrix (`make test-qemu-smoke`):** Nach Änderungen an `arch/smp.rs`,
  `mm/paging.rs`, `arch/gdt.rs` oder Treiber-Bindungen `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img`
  ausführen (`a1278` `AHCI+xHCI+EHCI+FAT32/exFAT`, `a1502` `NVMe 512B/4096B Bus04`, `a1181`
  `core2duo TCG + OHCI`, jeweils `-smp 2` und `-smp 1`). Typische `AP1`-Falle: Trampolin-Seite
  `0x8000` mit `EFER.NXE=1` temporär auf `R+X` setzen (GDT-Accessed-Bit `0x9B`/`0x93` vorab setzen!)
  und `CR4.OSFXSR`/`OSXSAVE`/`XCR0` in reinem Integer-`global_asm!` vor dem ersten Rust-Prolog aktivieren.

## 3. On-Screen „Flight-Recorder“ (MacBooks haben kein `COM1`!)

Da `boot.log` bei `ExitBootServices()` endet und bei defekter Tastatur kein Shell-Befehl getippt
werden kann, muss jeder neue Hardware-Treiber diese zwei Diagnose-Regeln erfüllen:

1. **First-Error-Freeze (keine Retry-Maskierung):**
   - Friere beim **allerersten** Fehler sofort `(step, attempt, err, raw_status_reg, raw_token_or_cmd)`
     im Controller-Struct ein – **bevor** `ack_interrupts()` Fehlerbits (wie `STS_HSE`) per RW1C
     löscht und **bevor** ein Retry Folgefehler produziert.
2. **Ungekürzte 120-Zeichen-Zeile im HUD-Konsolenband:**
   - Schlägt ein Bring-up-Ziel fehl (z. B. `failed_ports > 0`, `KBD:0`, Disk/NIC offline), gib
     automatisch am Ende von `render_panel_once` eine ungekürzte `[<SUBSYS>-ERR]`-Zeile über
     `tty_srv.push_log_str(...)` aus (volle Panelbreite ~120–140 Zeichen statt 45-Zeichen-Card).

## 4. Schneller, verifizierter USB-Stick-Deploy (`FERRUMOS`)

1. Sicherheitscheck: Nur auf `TRAN=usb`, `FSTYPE=vfat`, `LABEL=FERRUMOS` und vorhandenes `FERRUM.TXT` schreiben!
2. In nicht-interaktiven Agent-Sessions `udisksctl mount -b /dev/sdX1` (`BypassSandbox: true`) statt `sudo` nutzen.
3. **Vor dem Überschreiben** neueste `<MODELL>-*-boot.log` und `<MODELL>-hardware.txt` vom Stick prüfen/auswerten.
4. **Alle** Bootpfade aktualisieren und jede Datei mit `cmp -s` verifizieren:
   - `EFI/BOOT/BOOTX64.EFI` + `EFI/BOOT/BOOTIA32.EFI`
   - **`System/Library/CoreServices/boot.efi`** (+ `.disk_label*`), falls das Verzeichnis existiert
     (Apple EFI bootet diesen Pfad vorrangig vor `EFI/BOOT/BOOTX64.EFI`!)
   - Alle `EFI/BOOT/kernel.a*`, `.disk_label*`, `FERRUM.TXT`, `.VolumeIcon.icns`
   - Eingebetteten Versionsstring (`0.X.Y+<hash>`) in `BOOTX64.EFI` und `boot.efi` gegenprüfen,
     `sync` ausführen und per `udisksctl unmount -b /dev/sdX1` sauber aushängen.
