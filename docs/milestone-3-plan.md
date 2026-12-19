# Plan Milestone M3 – Kernel-Grundlagen I (`v0.3.0`)

**Ziel (vgl. [`docs/roadmap.md`](roadmap.md)):**
Für die drei aktiven Testgeräte (**A1278**, **A1425**, **A1502**) eigene Kernel-Target-Builds (`kernel-a1278.elf`, `kernel-a1425.elf`, `kernel-a1502.elf`; später `kernel-a1708.elf`, Fallback `kernel.elf`) anlegen, über einen ELF64-Loader modellabhängig laden, `ExitBootServices()` sauber ausführen, den laufenden Bootscreen- **und** Intel-HDA-Hintergrundaudio-Zustand nahtlos über die gemeinsame Systemclock (`RDTSC`) an den Kernel übergeben, eigene GDT/TSS/IDT + Exception-Handler einrichten und einen absichtlichen Fehler (Boot-Taste **`Del`/`⌫` oben rechts**) als lesbaren Exception-/Panic-Text auf dem Bildschirm anzeigen.

> **Ausgangsbasis (`v0.3.0` auf `dev`):**
> - `BootInfo`, `FramebufferInfo`, `PixelFormat` und `BootAnimState` in `crates/common/src/lib.rs` sind bereits `#[repr(C)]` ohne Rust-ABI-`Option` vorbereitet.
> - `ferrum-boot` nutzt AVX (`targets/x86_64-unknown-uefi-avx.json`) mit dem Integer-Prolog `efi_start` (`CR0`, `CR4.OSFXSR|OSXMMEXCPT|OSXSAVE`, `XCR0 |= 0x7`).
> - `BackgroundAudio` in `crates/boot/src/hda.rs` betreibt bereits einen 4×500-ms-Ring-DMA (ca. 1,5 s Puffervorlauf) mit `RDTSC`-Zeitmessung.
> - M2 ist auf `main` bereits gemergt (lokales Remote-Tracking ggf. per `git fetch` aktualisieren).

---

## Festgelegte Architektur-Entscheidungen

| Thema | Entscheidung | Konsequenz für die Umsetzung |
|---|---|---|
| **Kernel-Handoff** | **ELF64-Loader** (separates Kernel-Binary statt direkt eingelinkter Lib) | `ferrum-kernel` bekommt eigene `x86_64-unknown-none`-Targets und ein minimales Linker-Skript (`kernel.ld`). `ferrum-boot` bleibt bei AVX 1.0 (läuft auf allen Zielgeräten) und lädt bei bekanntem Modell gezielt den dedizierten Kernel (Fallback: `kernel.elf`). Entscheidung *eigener Parser vs. Crate* siehe unten. |
| **Dedizierte Kernel pro Modell** | Ab M3: **`kernel-a1278.elf`**, **`kernel-a1425.elf`**, **`kernel-a1502.elf`** *(zukünftig: `kernel-a1708.elf`)* | Hintergrund: das Maximum aus der jeweiligen Geräteklasse herausholen (CPU-Befehlssätze wie AVX 1.0 auf Ivy Bridge vs. AVX2/FMA3 ab Haswell/Broadwell, gerätespezifische Treiber/Audio-Fixups, Retina-Pfade, schlanke Binaries ohne unnötigen Code). Erkennung über `SMBIOS` / `HardwareTarget` in `ferrum-boot`. |
| **Frühes Lebenszeichen (GOP-Breadcrumb)** | **Prozedurales Mini-Ferrum-Logo mit Farbwechsel oben links (`128×128`-Quadrant)** | Reine Integer-/Pixel-Writes direkt in den GOP-Framebuffer (`0..128, 0..128`) — ganz ohne Font, Heap, GDT oder IDT. Ein Emblem wechselt die Farbe je nach erreichter Phase: **Gelb** → `kernel_entry` erreicht, **Cyan** → `BootInfo`-Magic/ABI gültig, **Grün** → GDT/TSS/IDT aktiv, **Rot/Magenta** → Exception-/Panic-Handler betreten. |
| **Audio & laufende Aufgaben** | **HDA-DMA weiterlaufen lassen** und auf Kernel-Seite nahtlos über die **Systemclock (`RDTSC`)** weiterfüttern (ebenso Animation / weitere Aufgaben) | `BootInfo` wird um `#[repr(C)] struct AudioHandoffState` erweitert (`sd_base`, `pcm_phys`, `song_phys`, `write_block`, `refill_count`, `last_pump_tsc`, `tsc_hz`, DMA-Größe). Alle zugehörigen physischen Speicherbereiche bleiben über `ExitBootServices()` hinaus reserviert. |
| **Fault-Test-Auslöser** | **Boot-Taste `Del` / `⌫` oben rechts** (MacBook) | UEFI-Key-Polling prüft sowohl `unicode_char == 0x0008` (MacBook `⌫` Delete/Backspace) als auch `scan_code == 0x0008` (`EFI_SCAN_DELETE` auf PC-/QEMU-Tastaturen). |
| **Zweig-Stand** | M2 bereits auf `main` gemergt | Entwicklung von M3 (`v0.3.0`) läuft weiter auf `dev`. |

### ELF64-Loader: Vorhandene Crate bevorzugen
- **Entscheidung:** Möglichst eine **vorhandene `#![no_std]`-ELF64-Crate** nutzen (z. B. `xmas-elf` oder `elf`), um Standard-Parsing und Edge-Cases nicht doppelt zu erfinden.
- **Erweiterung bei Bedarf:** Reicht die gewählte Crate für einen FerrumOS-Bedarf nicht aus (z. B. strikte `PT_LOAD`-Checks, Relocation-Sonderfälle, minimaler Code-Footprint), wird sie gezielt um einen dünnen Wrapper ergänzt bzw. nur die fehlende Logik nachgerüstet.
- **Build-Hinweis (Offline-Toolchain):** Das Repo hat aktuell noch keine externen Crate-Abhängigkeiten und baut `ferrum-boot` mit `--offline` + vendored `rust-src`. Bei Einbindung einer ELF-Crate muss in Schritt 3 das Dependency-Caching/Vendoring (`cargo vendor` o. ä.) sauber mitgezogen werden.

---

## Ablaufplan (8 Schritte)

```mermaid
flowchart LR
    S1["1. Target-Builds (3 Modelle)\n& 4-Farben-Ferrum-Breadcrumb"] --> S2["2. ABI, BootInfo &\nAudio-/Clock-Handoff"]
    S2 --> S3["3. ELF64-Loader &\nmodellabhängige Auswahl"]
    S3 --> S4["4. Bitmap-Font, Logger\n& COM1-Sofort-Byte"]
    S4 --> S5["5. ExitBootServices &\nnahtloser Handoff"]
    S5 --> S6["6. GDT, TSS (IST)\n& IDT"]
    S6 --> S7["7. Exception-/Panic-Screen\n& Del-Fault-Test"]
    S7 --> S8["8. QEMU (-d int) &\nHardware-Check"]
```

### Schritt 1 – Eigene Target-Builds (A1278, A1425, A1502) & 4-Farben-Ferrum-Breadcrumb-Marker
- **Ziel:** Das Fundament für alle drei aktiven Testgeräte steht als baubares Kernel-Binary inklusive des unverwechselbaren, abhängigkeitsfreien 4-Farben-Lebenszeichens oben links.
- **Arbeitspakete:**
  - **Drei dedizierte Kernel-Targets anlegen** (zzgl. späterem `A1708` und generischem Fallback `kernel.elf`):
    - `kernel-a1278.elf` – Ivy Bridge, **AVX 1.0** (`-mmx,-soft-float,+sse,+sse2,+avx`, kein AVX2/FMA3)
    - `kernel-a1425.elf` – Ivy Bridge, **AVX 1.0** (kein AVX2/FMA3), Retina-Profil (`height >= 1200`)
    - `kernel-a1502.elf` – Haswell/Broadwell, **AVX2/FMA3**-Profil *(Bootloader selbst bleibt immer bei AVX 1.0!)*
    - Zukünftig: `kernel-a1708.elf` (Skylake/Kaby Lake, AVX2)
    - Gemeinsames Feature-/Cfg-Konzept (z. B. `target_a1278`, `target_a1425`, `target_a1502` / Target-JSONs unter `targets/`) und minimales Linker-Skript `kernel.ld` (`ENTRY(kernel_entry)`, getrennte Sektionen `.text`, `.rodata`, `.data`, `.bss`).
    - `Makefile` erweitern, sodass alle drei Kernel-Binaries (`kernel-a1278.elf`, `kernel-a1425.elf`, `kernel-a1502.elf`) reproduzierbar gebaut werden können.
  - **Prozedurales Mini-Ferrum-Logo als GOP-Breadcrumb-Marker (oben links, `128×128`-Quadrant):**
    - Kompakte, `#![no_std]`-reine Integer-/Pixel-Routine (`crates/kernel/src/graphics/breadcrumb.rs`), die keinerlei Font, Heap, GDT, IDT oder Float/AVX benötigt (funktioniert direkt als allererste Instruktion in `kernel_entry`!).
    - Zeichnet das prozedurale Mini-Ferrum-Logo in den ersten **`128×128`-Quadranten oben links** (`x: 0..128, y: 0..128`), unterstützt `PixelFormat::{Rgb, Bgr, Bitmask}` und beliebigen `stride`.
    - **Farbwechsel** desselben Emblems je nach erreichter Phase:
      1. **Gelb** (`#FFD43B`) – `kernel_entry` tatsächlich erreicht
      2. **Cyan** (`#38D9E8`) – `BootInfo`-Pointer, `magic`, `abi_version` & `struct_size` gültig
      3. **Grün** (`#40C057`) – eigene GDT / TSS (IST1) / IDT erfolgreich geladen
      4. **Rot/Magenta** (`#E64980`) – Exception-/Panic-Handler betreten
    - Host-Unit-Tests auf einem In-Memory-Framebuffer (Pixel-Format-Packing, strikte Begrenzung auf `128×128` oben links, Bounds-Safety bei kleinem Framebuffer, alle 4 Farben).
- **Abnahme:** Alle drei Kernel-ELF64-Binaries (`kernel-a1278.elf`, `kernel-a1425.elf`, `kernel-a1502.elf`) bauen fehlerfrei; Host-Tests für den 4-Farben-Ferrum-Breadcrumb-Marker sind grün; ELF-Header bestätigen `ELF64`, `EM_X86_64` und `kernel_entry`.

### Schritt 2 – ABI-Vertrag (`ferrum-common`) & UEFI-Vorarbeiten (`ferrum-boot`)
- **Ziel:** Alle Daten für den nahtlosen Übergang von Framebuffer, Memory Map, ACPI-RSDP, Systemclock (`RDTSC`) und laufendem Intel-HDA-Audio ABI-stabil vorbereiten.
- **Arbeitspakete:**
  - `crates/common/src/lib.rs` (strikt `#[repr(C)]`, keine Rust-ABI-`Option`):
    - **`BootInfo`-Kopf zur ABI-Gegenprüfung:** `magic: u64` (z. B. `"FERRUMOS"`), `abi_version: u32`, `struct_size: u32`.
    - `BootMode` (`Graphics`, `Console`, `FaultTest`).
    - `AudioHandoffState` für das laufende `BackgroundAudio` (MMIO `sd_base`, `pcm_phys`, `pcm_bytes`, `song_phys`, `write_block`, `refill_count`, `last_pump_tsc`, `tsc_hz`, `active`, Metriken).
    - `BootInfo` um `memory_map_desc_version: u32`, `boot_mode: BootMode`, `audio: AudioHandoffState` und reservierte Kernel-/DMA-/Backbuffer-Adressbereiche (für den späteren Frame-Allocator in M4) ergänzen.
    - Gemeinsame `no_std`-Logik für `audio_dt` (`Song`) prüfen: Weil `ferrum-boot` und `kernel-*.elf` getrennte Binaries sind, muss der `Song`-Zustand **`#[repr(C)]`** sein und über `ferrum-common` geteilt werden.
  - `crates/boot/src/uefi.rs`:
    - `BootServices::exit_boot_services(image_handle, map_key)` aus `_reserved_after_stall` freilegen (mit Compile-Time-Offset-Assert!).
    - `get_memory_map_raw(...)`: Memory Map in reserviertem Puffer inkl. `map_key`, `desc_size` und `desc_version` abrufen (mit Reserve-Zuschlag und Retry-Loop).
    - `find_acpi_rsdp(system_table)`: in `configuration_table` nach `EFI_ACPI_20_TABLE_GUID` (bevorzugt) und `EFI_ACPI_TABLE_GUID` (Fallback) suchen.
    - `read_boot_key(con_in)` ergänzen: erkennt sowohl **`Esc`** (`SCAN_ESC` / `0x001B`) als auch **`Del`/`⌫` oben rechts** (`unicode_char == 0x0008` **oder** `scan_code == SCAN_DELETE` = `0x0008`).
- **Abnahme:** `make test`, `make check`, `make clippy` grün; Compile-Time-Size/Offset-Tests in `ferrum-common`; `boot.log` meldet erkannte RSDP-Adresse und Boot-Taste.

### Schritt 3 – ELF64-Loader & modellabhängige Kernel-Auswahl (`ferrum-boot`)
- **Ziel:** `ferrum-boot` erkennt das Gerät per `SMBIOS` (`HardwareTarget`), wählt das passende Kernel-Binary aus, validiert und lädt es in den RAM.
- **Arbeitspakete:**
  - **Modell→Dateiname-Zuordnung:**
    - `A1278` → `kernel-a1278.elf`
    - `A1425` → `kernel-a1425.elf`
    - `A1502` → `kernel-a1502.elf`
    - `A1708` → `kernel-a1708.elf` *(zukünftig)*
    - Fallback bei unbekanntem Modell oder fehlender Datei: `kernel.elf` (AVX 1.0 Baseline).
  - **ELF64-Loader (`crates/boot/src/elf64.rs` auf Basis einer `#![no_std]`-Crate, z. B. `xmas-elf` / `elf`):**
    - Datei über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` vom Boot-Volume lesen (währenddessen `bg_audio.pump()` weiter aufrufen!).
    - Bestehende `#![no_std]`-Crate für Header- & Program-Header-Parsing einbinden (inkl. Offline-Vendor-/Cache-Einrichtung) und bei Lücken gezielt ergänzen; strikte Prüfungen (`EI_MAG`, `ELFCLASS64`, `ELFDATA2LSB`, `EM_X86_64`, `p_filesz <= p_memsz`, Überlauf-/Bounds-Checks).
    - `PT_LOAD`-Segmente seitenaligned allozieren, kopieren, `.bss` nullen, `entry_addr` bestimmen, optional Checksum (CRC32/FNV-1a) berechnen.
    - Host-Unit-Tests für ELF64-Validierung (gültige und korrupte Test-Header) sowie Modell→Dateiname-Zuordnung.
  - **Deployment-Skripte synchron halten:**
    - `scripts/make-usb-img.sh`, `target/esp` und `scripts/update-usb-efi.sh` so erweitern, dass `kernel-a1278.elf`, `kernel-a1425.elf`, `kernel-a1502.elf` (und ggf. `kernel.elf`) mit ins Image bzw. auf den Test-Stick kopiert werden.
  - Hinweis für **Apple EFI / Identity Mapping**: Direkt nach `ExitBootServices()` läuft die CPU noch mit der UEFI-Identity-Map — Kernel direkt an physischer Ladeadresse ausführen (`ET_DYN`/PIE oder passender Adressbereich im freien RAM), bis M4 eigene Seitentabellen aufbaut.
- **Abnahme:** Loader wählt in QEMU nach `HardwareTarget` das passende Binary (inkl. Fallback-Test); `boot.log` zeigt Modell, gewählten Dateinamen, Dateigröße, Segmente, Checksum und `entry_addr`.

### Schritt 4 – Kompakte Bitmap-Font, Kernel-Logger & `COM1`-Sofort-Byte
- **Ziel:** Lesbare Textausgabe auf dem GOP-Framebuffer (ohne UEFI) sowie exakte maschinell prüfbare Ausgabe auf `COM1` (`0x3F8`) für QEMU.
- **Arbeitspakete:**
  - `crates/kernel/src/graphics/console.rs`:
    - Eingebettete kompakte Monospace-Bitmap-Font (8×16 oder 8×8, ASCII `0x20..=0x7E`, Fallback `?`).
    - `FramebufferConsole` für `PixelFormat::{Rgb, Bgr, Bitmask}` und beliebigen `stride`, mit Zeilenumbruch, Scrolling, Farben und `core::fmt::Write`.
    - Integer-Scaling (`2x`) ab `height >= 1200` (Retina A1425/A1502).
    - Host-Unit-Tests auf In-Memory-Framebuffer (Packing, Umbruch, Scrolling, Bounds-Checks).
  - `crates/kernel/src/arch/serial.rs`:
    - Sofort-Byte `outb(0x3F8, b'K')` noch vor jedem `core::fmt`, danach strukturierte Kernel-Logs für QEMU `-serial stdio`.
- **Abnahme:** Host-Tests grün; Testausgaben rendern sauber in `1280×800` und `2560×1600`.

### Schritt 5 – `ExitBootServices()`, nahtloser Clock-/Audio-/Task-Handoff
- **Ziel:** Sauberer Übergang von `ferrum-boot` in `kernel_entry(&boot_info)` bei weiterlaufendem HDA-DMA und nahtloser `RDTSC`-Zeitbasis.
- **Arbeitspakete:**
  - Vor `ExitBootServices()`:
    1. `ferrum_boot_duration` (soweit bis hierhin sinnvoll) und **`<timestamp>-boot.log` final schreiben**.
    2. `bg_audio.pump()` weiter füttern und kurz vor dem Handoff frischen Ring-Block nachrendern (~1,5 s Puffer).
    3. Alle benötigten Strukturen (`BootInfo`, Memory-Map-Puffer, `AudioHandoffState`, `BootAnimState`, eigener Kernel-Stack) *vor* dem finalen `GetMemoryMap` allozieren.
    4. Interrupts sperren (`cli`), `GetMemoryMap` → `ExitBootServices(image_handle, map_key)` in strikter Retry-Schleife (ohne Allokation/`con_out`-Calls dazwischen).
  - Im Kernel (`kernel_entry`):
    1. **Sofort Breadcrumb 1 (Gelb)** + optional `COM1` `'K'`.
    2. `BootInfo`-Pointer, `magic`, `abi_version` und `struct_size` prüfen → **Breadcrumb 2 (Cyan)**!
    3. `audio_handoff` übernehmen und `BackgroundAudio::pump()` nahtlos über `RDTSC` weiterfüttern.
    4. Gemeinsame `RDTSC`-Systemclock weiterführen (sichtbare hochzählende Uptime / laufende Status-Aufgaben im `Graphics`- oder `Console`-Modus).
- **Abnahme:** In QEMU/OVMF-KVM läuft `ExitBootServices()` mit `EFI_SUCCESS` durch; Ferrum-Breadcrumb zeigt **Gelb → Cyan**; Kernel meldet sich sichtbar auf GOP + `-serial stdio`; HDA-WAV-Aufnahme läuft **ohne Unterbrechung (`ur=0`)** weiter.

### Schritt 6 – Eigene GDT, TSS (mit IST1) & IDT (`ferrum-kernel::arch`)
- **Ziel:** Unabhängigkeit von UEFI-Deskriptortabellen, Schutz vor Stack-Overflow-Triple-Faults.
- **Arbeitspakete:**
  - `crates/kernel/src/arch/gdt.rs`: 64-Bit-GDT (Null, Kernel-Code `CS`, Kernel-Data `DS/ES/SS`, 16-Byte-TSS-Deskriptor) + statischer `IST1`-Stack (32 KiB, 16-Byte-aligned) für `#DF`; laden per `lgdt`, `ltr` und Far-Return (`retfq`).
  - `crates/kernel/src/arch/idt.rs`: 256-Einträge-IDT (Host-Unit-Tests für Gate-Encoding), `#DF` (Vektor 8) auf `IST1`, laden per `lidt`.
  - Interrupts bleiben maskiert (`cli`; APIC/Timer folgt in M5); AVX-Zustand aus `efi_start` (`CR0`/`CR4`/`XCR0`) bleibt unberührt.
  - Nach erfolgreichem Laden → **Breadcrumb 3 (Grün)**!
- **Abnahme:** Host-Tests für GDT-/TSS-/IDT-Encoding grün; in QEMU leuchtet das Ferrum-Breadcrumb **Grün**, `info registers` bestätigt Kernel-`GDTR`/`IDTR`/`TR`, HDA-Pump läuft weiter.

### Schritt 7 – Exception-Handler, Panic-Screen & `Del`-Fault-Test
- **Ziel:** Jede CPU-Exception (`0..=31`) und jeder Kernel-`panic!` erscheinen als lesbarer Text auf dem Bildschirm.
- **Arbeitspakete:**
  - `crates/kernel/src/arch/exceptions.rs`:
    - Dünne `global_asm!`-Stubs für Vektoren `0..=31` (einheitlicher Stack-Frame inkl. `RAX..R15`).
    - Klartextnamen (`#DE`, `#DB`, `#NMI`, `#BP`, `#OF`, `#BR`, `#UD`, `#NM`, `#DF`, `#TS`, `#NP`, `#SS`, `#GP`, `#PF`, `#MF`, `#AC`, `#MC`, `#XM`, …).
    - Bei `#PF` (14): `CR2` + decodierte Error-Code-Bits (`P`, `W/R`, `U/S`, `RSVD`, `I/D`).
    - Re-Entrancy-Schutz; **Breadcrumb 4 (Rot/Magenta)** sofort setzen; nach Ausgabe HDA-Stream (`SDCTL.RUN=0`) sauber stoppen, dann `cli; loop { hlt(); }`.
  - `crates/kernel/src/panic.rs`:
    - Eigener `#[panic_handler]` in den Kernel-Binaries (`kernel-*.elf`).
    - Hochkontrastiger Exception-/Panic-Screen auf GOP (Titel, Meldung, Ort, `RIP` im geladenen Kernel-Bereich, Register-Dump, `CR2`, `RDTSC`-Uptime, `System halted`) + Spiegelung auf Serial (`COM1`).
  - **`Del`/`⌫`-Fault-Test (`BootMode::FaultTest`):**
    - Beim Booten mit **`Del` / `⌫` oben rechts** löst der Kernel *nach* GDT/TSS/IDT-Einrichtung eine sichtbare Test-Exception aus (Standard `#PF` oder `#UD`; weitere Varianten `#GP`, `#DF`, `panic!` für QEMU-Testmatrix).
- **Abnahme:** Normalboot zeigt grünes Breadcrumb + laufenden Kernel/Audio; Boot mit **`Del`/`⌫`** zeigt rotes/magentafarbenes Breadcrumb + lesbaren Exception-Screen mit `RIP` innerhalb des geladenen Kernel-Bereichs.

### Schritt 8 – Verifikation in QEMU (`-d int`) & auf echter Hardware
- **Ziel:** Stabiler, nachgewiesener M3-Stand in QEMU und auf allen drei Zielgeräten.
- **Arbeitspakete:**
  - **QEMU/OVMF-KVM:**
    - Normalboot: `ExitBootServices()` ok, `kernel-a1278.elf` (sowie Fallback-Test) geladen, Breadcrumb **Gelb → Cyan → Grün**, `info registers` bestätigt Kernel-`GDTR`/`IDTR`/`TR`, HDA-WAV-Aufnahme ohne Underrun (`ur=0`).
    - Fault-Tests mit `-d int,cpu_reset -no-reboot` + Monitor-`screendump`: `#PF`, `#GP`, `#UD`, `#DF` (beweist `IST1`) und Rust-`panic!` jeweils mit **Rot/Magenta**-Breadcrumb + lesbarem GOP-Screen + Serial-Output.
    - `Del`/`⌫`-Trigger via QEMU-Tastatureingabe prüfen.
  - **Echte Hardware** (Reihenfolge gemäß `AGENTS.md`):
    1. **A1278** (`kernel-a1278.elf`): Normalboot (Grün + Audio-Übergang) + `⌫`-Fault-Test (Rot/Magenta + Exception-Screen).
    2. **A1425** (`kernel-a1425.elf`): Normalboot & `⌫`-Fault-Test (Lesbarkeit `2x`-Retina auf `2560×1600`).
    3. **A1502** (`kernel-a1502.elf`): Normalboot & `⌫`-Fault-Test (prüft insbesondere AVX2-Target-Build auf realer CPU + `2x`-Retina).
  - Abschlussbericht `docs/milestone-3-abschlussbericht.md` anlegen, `docs/roadmap.md` aktualisieren.
- **Abnahme:** M3 auf A1278, A1425 und A1502 bestätigt.

---

## Wesentliche Risiken & Gegenmaßnahmen

| Risiko | Auswirkung | Gegenmaßnahme |
|---|---|---|
| **HDA-Ring-DMA läuft beim Laden von `kernel-*.elf` leer** | Knackser / Underrun beim Handoff | 4×500-ms-Ring (~1,5 s Puffer) vor dem Lesen auffüllen, während Datei-I/O `pump()` weiter aufrufen, nach `kernel_entry` sofort erneut pumpen |
| **Struct-Layout-Drift zwischen `ferrum-boot` und `kernel-*.elf`** | Stiller Datenmüll im `BootInfo` oder `Song` | Alle geteilten Übergabe-Typen (`BootInfo`, `BootAnimState`, `AudioHandoffState`, `Song`) strikt `#[repr(C)]` in `ferrum-common` halten + `magic`/`abi_version`/`struct_size`-Prüfung (Breadcrumb **Cyan**) |
| **Linker-Adresse kollidiert mit UEFI-/Apple-EFI-Speicher** | Laden von `PT_LOAD` schlägt fehl | `ET_DYN`/PIE oder konservativer freier RAM-Bereich mit klarer Meldung im `boot.log` |
| **`ExitBootServices()` liefert `EFI_INVALID_PARAMETER`** | Veralteter `map_key` | Strikte Retry-Schleife ohne Allokationen oder Konsolenausgaben zwischen `GetMemoryMap` und `ExitBootServices` |
| **Triple Fault bei `lgdt`/`ltr`/`lidt` oder Stack-Overflow** | Sofortiger Reset ohne Bild | Breadcrumb **Gelb/Cyan/Grün** grenzt Fehlerstelle sofort ein; `cli` vor Tabellenwechsel, `IST1`-Stack für `#DF`, zuerst in QEMU mit `-d int,cpu_reset -no-reboot` prüfen |
| **Audio-Endlosschleife bei Kernel-Exception** | Lauter Hänger / Loop-Artefakt | Im Exception-/Panic-Handler nach der Ausgabe HDA-Stream (`SDCTL.RUN=0`) sauber stoppen, bevor `hlt()`-Endlosschleife beginnt |
| **MacBook-`⌫` vs. PC-`Del`** | Fault-Test löst auf Hardware nicht aus | Im UEFI-Key-Poll sowohl `unicode_char == 0x0008` als auch `scan_code == 0x0008` abfragen |
| **Falscher/fehlender dedizierter Kernel oder Bootloader-ISA** | `#UD` auf älterer CPU oder Datei nicht gefunden | `ferrum-boot` bleibt bei AVX 1.0; Loader prüft `kernel-<modell>.elf` und fällt sauber auf `kernel.elf` (AVX 1.0) zurück; `boot.log` protokolliert Auswahl |
| **`update-usb-efi.sh` kopiert bisher nur `BOOTX64.EFI`** | Veraltete `kernel-*.elf` bleiben auf dem Stick | In Schritt 3 erweitern, sodass alle `kernel-*.elf` / `kernel.elf` synchron mitaktualisiert werden |
| **Abweichung in `.github/workflows/ci.yml`** | CI baut Standard-Target statt AVX-/Kernel-Targets | Bei Bedarf an `targets/x86_64-unknown-uefi-avx.json` und die drei Kernel-Builds angleichen |

---

## Status der offenen Entscheidungen
Alle wesentlichen Architektur- und Design-Entscheidungen für M3 sind festgelegt; vor Schritt 3 ist lediglich die konkrete `#![no_std]`-ELF-Crate (`xmas-elf` vs. `elf` o. ä.) inkl. Offline-Vendoring auszuwählen.
