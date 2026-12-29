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
2. **64-Bit-Deskriptor-, Physische-Adresszonen- & Cacheline-Audit:**
   - Prüfe im Datenblatt, ob `AC64 == 1` das Hardware-Deskriptor-Layout verbreitert
     (wie `EHCI` Appendix B `buffer_hi[5]`, selbst wenn QEMU `AC64 == 0` emuliert!).
   - **32-Bit-Trunkierungsschutz (`ZoneNormal >= 4 GiB` vs. `ZoneDma32 < 4 GiB`):** Auf echten
     `8/16-GiB`-MacBooks (`A1278`, `A1425`, `A1502`) liefert `ZonePolicy::NormalPreferred` sofort
     Seiten `>= 0x1_0000_0000` (`> 4 GiB`), die ein `-m 512M`-QEMU-Lauf niemals erzeugt! Alle
     Strukturen für 16-Bit-Real-Mode (`< 1 MiB`, `SIPI`), 32-Bit-Protected-Mode (`mov cr3, eax`
     Root-`PML4`, 32-Bit-`GDT`, `BOOTIA32.EFI`) oder 32-Bit-PCI-DMA müssen strikt aus
     `ZonePolicy::Dma32Only` (`< 4 GiB`) stammen und per Unit-Test mit Adresse `>= 0x1_0000_0000`
     geprüft werden.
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
5. **Real-Hardware-Latenz auf Legacy-Bussen (`EHCI` & Renesas-SMC `A1181`):**
   - **USB-2.0-EHCI-Bulk-Latenz:** Sektorweises Lesen (`512 B` pro SCSI-`READ(10)`) ist in QEMU
     unsichtbar, verursacht aber auf realem `MCP79`-EHCI (`A1181`) beim Laden mehrerer ELFs
     zweistellige Bootzeiten (`13,4 s`). Dateien auf FAT32/exFAT immer über zusammenhängende
     Multi-Sektor-Extent-Bursts (bis `64 KiB` pro `read_blocks`) + FAT-Sektor-Cache lesen.
   - **Renesas `H8S/2117` SMC (`MacBook5,2`):** Deutlich langsamer als neuere Intel-MacBook-SMCs —
     vor **und** nach jedem Key `wait_smc_idle` mit `16-µs`-LPC-Settle-Pacing und `16-ms`-Timeout
     nutzen, `B0*`-Battery-Keys per Auto-Endianness + `BRSC`-Fallback dekodieren und bereits
     erfolgreiche Keys über `succeeded_keys_mask` gegen spätere Einzel-Timeouts schützen.
6. **CPU-Generationsgrenzen & Hyper-Threading (`A1181` `2C/2T` .. `A1708` `2C/4T`) bei SMP/Scheduler/Timer:**
   - **Kein `LZCNT`/`TZCNT` vor Haswell (`A1502`):** Auf `A1181`–`A1425` dekodiert `F3 0F BD` ohne `#UD` still als `REP BSR` → für Prioritäts-/Idle-Bitmaps explizit `BSR`/`BSF` (`mask != 0`) nutzen.
   - **`ARAT` & Idle-States:** Vor Schlafzuständen jenseits `C1` zwingend `CPUID.06H:EAX[2]` (`ARAT`) prüfen (`A1181` ohne `ARAT` → nur `STI; HLT`, sonst stoppt der Local-APIC-Timer!).
   - **Hyper-Threading (`2C/4T` auf `A1278`..`A1708`):** SMT-Siblings über `CPUID.0BH` (`01H`/`04H`-Fallback auf `A1181`) statt starrer APIC-ID-XOR-Masken ermitteln, Prozesse per Core-Spreading zuerst auf freie physische Kerne verteilen (`idle_phys` vor `idle_logical`), Spinlocks mit `PAUSE` versehen und TLB-Shootdowns pro logischem HT-Thread adressieren.
   - **APIC & FPU:** Voraktiviertes `x2APIC` (`IA32_APIC_BASE.EXTD` auf `A1502`/`A1708`) neben `xAPIC`-MMIO abfangen; `FXSAVE64` (`512 B`, `A1181`) strikt von `XSAVE`/`XSAVEOPT` (`CPUID.0DH`, `align(64)`) trennen.
   - **Paralleles Multi-AP-Bring-up:** `INIT-SIPI-SIPI`-Wartezeiten für `AP2..AP_{N-1}` auf `2C/4T`-Systemen nach Möglichkeit überlappen statt sequenziell abzuwarten (verhindert `+80..120 ms` `stage9_ms`-Aufschlag).
7. **Ring-3-Total-Isolation, `TSS.rsp0`-Stack-Vertrag & Eviction-Tests (bei `proc/`/`ipc/`/`irq/`/`syscall/`):**
   - **Kein Fallthrough-Crash bei `CS & 3 == 3`:** Ein Ring-3-Fault darf niemals über `return false` in `panic::handle_exception` eskalieren (`#18`). Rücksprung-/Fault-Kontexte (`RING0_RETURN_CTX`, `KERNEL_FPU_SAVE`) gehören **per-CPU bzw. auf einen Nesting-Stack**, niemals in einen einzelnen globalen `static mut`-Slot.
   - **Exklusiver Interrupt-Stack (`TSS.rsp0` / `PerCpu.kernel_rsp`):** Jedes Ring-3-Eintritts-Trampolin (inkl. Diagnostik-/Test-Stubs wie `run_raw_ring3_stub`) muss `TSS.rsp0` auf einen eigenen, ungeteilten `16-KiB`-Guard-Stack richten — niemals auf `__stack_top` eines aktiven Caller-Frames, sonst überschreibt ein präemptiver `0x30`-Timer-IRQ Live-Variablen des Callers.
   - **Destruktive Lifecycle-Pfade einplanen:** Bei Caches, Pools und Page-Tables (`ParkedPool`, `VerifiedElf`, `Lazy-TLB`) vorab nicht nur den Happy-Path, sondern explizit **Eviction + direkte Wiederbenutzung** (`shrink_parked_oom` → Cold-Spawn → Warm-Rebirth → Fault) als Pflicht-Testfall definieren.

## 2. QEMU-Topologie: Jeder Treiberpfad muss lokal DMA ausführen

Kein Controller darf in QEMU mit `0` Geräten „leer“ mitlaufen, bevor auf echter Hardware getestet wird:
- **Dual-USB (`xHCI` + `EHCI`):** Neben `-device qemu-xhci` + `usb-kbd` immer ein High-Speed-Gerät
  direkt an `ich9-usb-ehci1` hängen (`-device usb-storage,bus=ehci.0,port=1,drive=...`; keinen
  Full-Speed-`usb-hub` direkt an `ehci.0`).
- **Storage (ab M8):** Sowohl `ICH9 AHCI` als auch `-device nvme` ausschließlich mit separaten
  temporären Test-Images (`/tmp/*.raw`) in QEMU einbinden (niemals echte Host-/Mac-Volumes!).
- **Core-2-Duo- & Ivy-Bridge-ISA-Gate (`A1181`–`A1425`):** `BOOTIA32.EFI` und `x86_64-unknown-none-core2/release/ferrum-kernel`
  per `/usr/bin/llvm-objdump -d` auf `0` AVX/VEX/SSE4.1/`invpcid`-Instruktionen sowie `core2`- **und**
  `ivy/ferrum-kernel` auf `0` `lzcnt`/`tzcnt`-Instruktionen prüfen; SMP-/Scheduler-Änderungen zusätzlich
  mit expliziter QEMU-HT-Topologie (`-smp 4,cores=2,threads=2`) testen.
- **QEMU-`-smbios`- & Image-Pfad-Stolpersteine:** In `-smbios`-Argumenten müssen Kommas in
  Apple-Modellstrings verdoppelt werden (`MacBookPro9,,2`, `MacBookPro12,,1`, `MacBook5,,2`).
  Beim Prüfen von `target/ferrumos.img` per `mcopy` liegen `.disk_label*` unter `::/EFI/BOOT/`.
- **Automatisierte SMP- & High-RAM-Smoke-Matrix (`make test-qemu-smoke`):** Nach Änderungen an `arch/smp.rs`,
  `mm/paging.rs`, `arch/gdt.rs` oder Treiber-Bindungen `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img`
  ausführen (`a1278` `AHCI+xHCI+EHCI+FAT32/exFAT`, **`a1278` `-m 5G -smp 2` High-RAM `ZoneNormal` + `AP1`**,
  `a1502` `NVMe 512B/4096B Bus04`, `a1181` `core2duo TCG + OHCI`, jeweils `-smp 2` und `-smp 1`).
  Typische `AP1`-Fallen: Root-`PML4` (`CR3`) zwingend `< 4 GiB` (`ZoneDma32Only`) für `mov cr3, eax`,
  Trampolin-Seite `0x8000` mit `EFER.NXE=1` temporär auf `R+X` setzen (GDT-Accessed-Bit `0x9B`/`0x93`
  vorab setzen!) und `CR4.OSFXSR`/`OSXSAVE`/`XCR0` in reinem Integer-`global_asm!` vor dem ersten Rust-Prolog aktivieren.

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
3. **Eigene `BootScreenRenderer`-Zwischenstufen vor Hardware-Phasen:**
   - Vor jeder größeren frühen Kernel-Initialisierung (`7` `mm::init`, `7b` `ACPI/APIC/SMP`,
     `8` `PCI/USB/Storage/AutoMount`) eine eigene sichtbare Bootscreen-Statuszeile ausgeben, damit
     ein Hänger auf echter Hardware ohne `COM1` sofort das exakte Subsystem benennt.

## 4. Schneller, verifizierter USB-Stick-Deploy (`FERRUMOS`)

1. Sicherheitscheck: Nur auf `TRAN=usb`, `FSTYPE=vfat`, `LABEL=FERRUMOS` und vorhandenes `FERRUM.TXT` schreiben!
2. In nicht-interaktiven Agent-Sessions `udisksctl mount -b /dev/sdX1` (`BypassSandbox: true`) statt `sudo` nutzen.
3. **Vor dem Überschreiben** neueste `<MODELL>-*-boot.log` und `<MODELL>-hardware.txt` vom Stick prüfen/auswerten.
4. **Alle** Bootpfade aktualisieren und jede Datei mit `cmp -s` verifizieren:
   - `EFI/BOOT/BOOTX64.EFI` + `EFI/BOOT/BOOTIA32.EFI`
   - **`System/Library/CoreServices/boot.efi`** (+ `.disk_label*`), falls das Verzeichnis existiert
     (Apple EFI bootet diesen Pfad vorrangig vor `EFI/BOOT/BOOTX64.EFI`!)
   - Alle `EFI/BOOT/kernel.a*`, **`EFI/FERRUM/*.elf`** (alle 8 signierten Ring-3-Utilities), `.disk_label*`, `FERRUM.TXT`, `.VolumeIcon.icns`
   - Eingebetteten Versionsstring (`0.X.Y+<hash>`) in `BOOTX64.EFI` und `boot.efi` gegenprüfen,
     `sync` ausführen und per `udisksctl unmount -b /dev/sdX1` sauber aushängen.
