# ϜerrumΩΣ

**Ein sicheres, ultra-schlankes Bare-Metal-Betriebssystem in Rust (`no_std`) für Legacy-MacBooks.**

<p align="center">
  <img src="assets/bootscreen.gif" alt="ϜerrumΩΣ Bootscreen" width="640">
</p>

> **Status:** Aktive Entwicklung – **Milestone M12 (`v0.12.0` – Microkernel `Phase B`)** erreicht (Dual-EFI,
> `BootInfo v8`, 4 Higher-Half-Kernel mit **`0` Ring-0-Treiber-HAL-Symbolen** `664–693 KiB`, präemptiver
> HT-SMP-Scheduler, Intel-`VT-d`-Domänen, Supervisor-Self-Healing `drvkill`, 8 Ed25519-signierte
> Ring-3-Utilities & 4 signierte Ring-3-Treiber-ELFs `audio-drv`/`usb-drv`/`storage-drv`/`vfs-server`).  
> **Sprache / Target:** Rust nightly · `no_std` · `x86_64-unknown-uefi` / `i686-unknown-uefi` +
> `x86_64-unknown-none`

---

## Warum ϜerrumΩΣ?

Alte Apple-Intel-MacBooks gehören längst nicht zum Elektroschrott – die Hardware ist robust, gut verarbeitet
und für viele Aufgaben weiterhin mehr als ausreichend. Doch ohne aktuelle Betriebssystem-Updates werden diese
Geräte zunehmend unsicher oder unbrauchbar.

**ϜerrumΩΣ** verfolgt das Ziel, diese **Legacy-Hardware auch in Zukunft sinnvoll weiterzunutzen** – mit einem:

- **sicheren** (speichersicheres Rust, minimale Angriffsfläche),
- **super schlanken** (kein aufgeblähter Stack, direkter Boot per UEFI),
- **offenen** (Public Open-Source-Projekt)

Betriebssystem von Grund auf.

### Warum jetzt? Die Rolle von AI

Ein vollständiges Betriebssystem samt UEFI-Bootloader, Speicherverwaltung, Interrupt-Handling,
USB-/AHCI-/Intel-HDA-Treibern, FAT32-Dateisystem, eigenem Terminalemulator mit Nerd-Font-Rendering und Shell
aus dem Nichts zu entwickeln, war für Einzelpersonen oder kleine Community-Teams früher kaum zu stemmen. **Ein
Projekt dieser Tiefe und Breite zu produzieren, ist erst durch AI-gestützte Entwicklung überhaupt realistisch
möglich geworden.** ϜerrumΩΣ versteht sich bewusst als offenes Experiment und Beweisstück dafür, was Mensch +
AI im Low-Level-Systems-Engineering heute erreichen können.

---

## Projektscope (Version 1.0)

### Im Umfang von v1.0

Der Ziel-Bootablauf von **ϜerrumΩΣ v1.0** auf dem Startgerät **A1278**:

1. Boot per UEFI (`x86_64-unknown-uefi`)
2. Anzeige des Bootscreens / Splash-Bilds
3. Wiedergabe eines Boot-Sounds (WAV über Intel HDA)
4. Tastatureingabe (USB / interne MacBook-Tastatur über HID-Boot-Protokoll)
5. Lesen und Schreiben einer FAT32-Partition (AHCI + GPT)
6. Eigener Terminalemulator mit Nerd-Font-Unterstützung, Farben und Icons
7. Eingebaute Shell mit Basis-Befehlen nach Vorbild der Rust-Coreutils (`uutils`)

### Bewusst *nicht* im Umfang von v1.0

- WLAN
- 3D-Beschleunigung
- Sway / Wayland
- Linux-Syscall-Kompatibilität
- Echte `uutils`-Binaries
- Andere Dateisysteme als FAT32

---

## Unterstützte & geplante Hardware-Targets

ϜerrumΩΣ **beginnt mit dem MacBook Pro A1278** als primärem Entwicklungs- und Referenzgerät. Die Architektur
ist jedoch darauf ausgelegt, das System schrittweise auf weitere Legacy-MacBooks auszudehnen:

| Modell | Baureihe | Status | Hinweise |
|---|---|---|---|
| **A1278** | MacBook Pro 13" Unibody (bevorzugt 2011/2012, `MacBookPro8,1` / `9,2`) | **Start-Target (v1.0)** | Intel HD 3000/4000, 64-Bit-EFI, SATA/AHCI, EHCI/USB |
| **A1425** | MacBook Pro 13" Retina (Late 2012 / Early 2013) | Geplant | Intel HD 4000, 64-Bit-EFI, Retina-Framebuffer |
| **A1502** | MacBook Pro 13" Retina (Late 2013 – Early 2015) | Geplant | Intel Iris 5100/6100, 64-Bit-EFI, PCIe-SSD |
| **A1708** | MacBook Pro 13" Non-Touch Bar (2016/2017) | Geplant | Intel Iris 540/640, 64-Bit-EFI, NVMe, USB-C |
| **A1181** | MacBook 13" Polycarbonate (2006–2009) | Evtl. / Experimentell | Ältere Plattform, teils 32-Bit-EFI – deutlicher Zusatzaufwand |

Details zur Hardware-Strategie findest du in [`docs/arch/hardware-targets.md`](docs/arch/hardware-targets.md);
die Dateisystem-Hierarchie ist in [`docs/arch/filesystem-hierarchy.md`](docs/arch/filesystem-hierarchy.md)
und das deutsche Benutzerhandbuch (Shell-Befehle, Shortcuts, `:vim` & SSD-Installation) in
[`docs/manual/README.md`](docs/manual/README.md) dokumentiert.

> **Sicherheitshinweis:** Beim Testen auf echter Hardware ausschließlich auf **eigene Test-Medien** (USB-Stick
> oder dedizierte Testpartition) schreiben – das produktive macOS-Volume bleibt unangetastet.

---

## Milestones (Roadmap bis v1.0)

Der Entwicklungsplan umfasst **14 Sprints à 3 Wochen** (~42 Wochen bei Teilzeit). Die vollständigen
Sprint-Checklisten, Risiken und Arbeitsregeln stehen in [`docs/roadmap.md`](docs/roadmap.md).

| Meilenstein | Beschreibung | Ende Sprint |
|---|---|---|
| **M1** | UEFI-„Hello World“ läuft in QEMU und auf dem A1278 | 1 |
| **M2** | PNG-Splash erscheint auf dem A1278 | 2 |
| **M3** | Exceptions werden als lesbarer Text angezeigt, Kernel läuft nach `ExitBootServices` | 3 |
| **M4** | Heap läuft (`Vec`, `String`, `Box` funktionieren) | 4 |
| **M5** | Timer-Interrupts laufen, ACPI-Tabellen gelesen | 5 |
| **M6** | PCI-Geräteliste (und erkannte USB-Geräte) wird auf dem Bildschirm angezeigt | 6 |
| **M7** | Tippen auf der Tastatur, Zeichen erscheinen | 7 |
| **M8** | Sektoren der SSD/HDD lesbar, GPT erkannt | 8 |
| **M9** | FAT32 (Read-Only `/boot/efi`) & exFAT (Read/Write `/mnt/data`), Shell, Scrollback, 8 Kompass-ANSI-TTY-Sessions | 9 ✅ |
| **M10** | M11-Higher-Half-/DMA-Brücke, `hud`-Split, Stack-Sentinel, Single-Pass-Splash, `AMP light` (`AP1`) & Nerd-TTY-Cockpit | 10 ✅ |
| **M11** | Prozessmodell, Higher-Half-Kernel, `SYSCALL`/`SYSRET`, signiertes Ring-3-`ELF64` (`PT_NOTE`), Capability-IPC, `ClockPage` & 8 Ring-3-Utilities (`65` Applets) | 11 ✅ |
| **M12** | Microkernel `Phase B`: Hardware-, Bus- & DMA-Treiber in Ring 3 (`MMIO`, `IRQ`-Pulses, `DmaMem`, `VT-d`, `0`-Symbol-Ring-0-HAL-Rückbau & Supervisor-Restart `drvkill`) | 12 ✅ |
| **M13** | Nerd-Font-Terminalemulator mit Font-Rendering, Escape-Sequenzen, Farben & Shell-Prompt | 13 |
| **M14** | Shell mit Basis-Befehlen, stabiler Release **v1.0** | 14 |

### Ausblick nach v1.0

1. Linux-Syscall-Kompatibilität oder eigene `std`-Portierung (für echte `uutils` und Yazi)
2. Eigener Tiling-Window-Manager mit mehreren Terminal-Fenstern (Sway-Gefühl)
3. USB-WLAN oder Ethernet, später interner WLAN-Chip
4. Intel-HD-Grafik: Mode-Setting, später optional Beschleunigung
5. Portierung auf weitere MacBook-Targets (**A1425**, **A1502**, **A1708**, ggf. **A1181**)

---

## Projektstruktur

```text
ferrum/
├── assets/                          # Bootscreen-GIF, Volume-Icon (ferrum.png), Diagramme & FGF-Showcase
├── config/
│   ├── cities.yml                   # Städte-/Zeitzonen- & H3-Koordinatenliste
│   └── kernel-signing.pub           # Offizieller Ed25519-Public-Key (Kernel FRLZ4K v2 & Ring-3-ELF64)
├── crates/
│   ├── boot/                        # Dual-EFI-Bootloader (ferrum-boot: 64-/32-Bit-EFI, ELF64, GOP/UGA)
│   ├── common/                      # no_std-Typen, BootInfo-ABI, Ed25519, FRLZ4K, Splash-Font & Audio-Synth
│   ├── hal/                         # Bus-Abstraktion: MMIO, PCI-Config-Space, PCI-Scan & IDs (ferrum-hal)
│   ├── hal-audio/                   # HDA-Transport & Codec-Strategien (intel_hda, cirrus, realtek)
│   ├── hal-clock/                   # CMOS-RTC, Zeitzonen/DST & NOAA-Sonnenstand
│   ├── hal-framebuf/                # Framebuffer-Surface, MTRR-Write-Combining & RAM→VRAM-Transfer
│   ├── hal-gpu/                     # Intel-Gen7-Display-Planes, SoftPipe-Renderer, Lighting & Shader
│   ├── hal-nvram/                   # 5-Byte-UEFI-NVRAM (BootConfig, ChimeVolume, GeoPosition/H3)
│   ├── hal-usb/                     # USB-Host-Controller (xHCI, EHCI, OHCI) & Chapter-9-Enumeration
│   └── kernel/                      # Bare-Metal-Kernel (ferrum-kernel, kernel.ld, 16-KiB-Stack)
│       └── src/
│           ├── arch/                # GDT, IDT, Exceptions, ACPI, APIC/PIC, Timer, PCI-IRQs, Power
│           ├── audio/               # Kernel-Audio-Fortsetzung (One-Shot-Boot-Sound)
│           ├── drivers/             # Kernel-Treiberanbindung (USB-Inventory & Controller)
│           ├── fs/                  # Dateisystem-Schicht (Vorbereitung GPT/FAT32)
│           ├── graphics/            # HUD (Header, Footer, Diagnose), GlyphAtlas (JetBrains Mono), Shell-UI
│           ├── mm/                  # Buddy-Allocator, 4-Level-Paging (R+X/W^X), SLUB-Heap
│           ├── shell/               # Eingebaute Shell
│           ├── terminal/            # Terminal-Schicht (Vorbereitung VTE/Scrollback)
│           └── tty/                 # Line-Discipline, Virtuelles Terminal (VT) & Serial-Client
├── docs/
│   ├── roadmap.md                   # Vollständiger Sprint- und Risikoplan (M1–M14)
│   ├── audio-benchmarks.md          # Reale Hardware-Messwerte & Bootcharts (A1181–A1502)
│   ├── arch/                        # Architektur, Zielgeräte-Matrix & Memory-KPIs (inkl. PDF)
│   ├── spec/                        # Spezifikationen (NVRAM, PROCESS_IPC, FGF, FeTerm, NETWORK)
│   ├── planning/                    # Meilenstein- und Phasenpläne (M1–M13)
│   ├── report/                      # Meilenstein-Abschlussberichte (M2–M12)
│   ├── research/                    # Cleanroom-Recherchen & Einzel-Feature-Pläne
│   └── topics/                      # Release- und Themennotizen (v0.2.0 – v0.12.0)
├── scripts/
│   ├── make-usb-img.sh              # Erstellt bootfähige GPT/FAT32-USB-Images (auch Multi-Target)
│   ├── make-multi-usb-img.sh        # Multi-Image-USB-Stick mit parallelen Release-ESPs & exFAT-Datenpartition
│   ├── update-usb-efi.sh            # Aktualisiert EFI-Binaries, Kernel & Labels auf vorhandenem USB-Stick
│   ├── make-volume-icon.sh          # Apple-EFI-.VolumeIcon.icns-Pipeline (inkl. make-disk-label.sh)
│   ├── pack-kernel.py               # LZ4-Kernel-Packer, Ed25519-Signierung & Verifikation (FRLZ4K v1/v2)
│   ├── sign-user-elf.py             # Bettet APP1/SIG1-PT_NOTE in Ring-3-ELF64 ein & prüft Ed25519
│   ├── verify-ferrum.py             # Prüft Bootloader-PE, FRLZ4K/ELF64-Kernel, Ring-3-ELFs & ferrumos.img
│   ├── check-stack-sizes.py         # Prüft maximale Release-Kernel-Stack-Größen
│   ├── run-qemu.sh                  # QEMU + OVMF Start-Skript
│   └── ...                          # Key-Hilfsskripte, USB-Mount-Helfer & Font-/FGF-Generatoren
├── targets/                         # Custom-JSON-Targets (UEFI SSE2/AVX, Bare-Metal core2/ivy/broadwell)
├── tools/
│   ├── audio-ddsp/                  # Python-DSP-Optimierung & Rust-Codegen für Boot-Chime-Synth
│   ├── ferrum-build-elf/            # Standalone-MCP-Server für Cargo-Gates & ELF/PE-Analysen
│   └── rust-analyzer/               # Standalone-Rust-AST-MCP-Server (tree-sitter-rust)
├── .github/                         # CI-/Release-Workflows & Issue-Templates
├── AGENTS.md                        # Projektregeln, Sicherheitsleitplanken & Build-Invarianten
├── Cargo.toml                       # Cargo-Workspace (10 Crates)
├── Makefile                         # Build-, Test-, Clippy-, Kernel-Pack- und QEMU-Befehle
└── rust-toolchain.toml              # Rust nightly + rust-src + x86_64-unknown-uefi
```

---

## Fertiges Image herunterladen

Auf GitHub wird für jedes Release automatisch ein fertiges, geprüftes 64-MiB-GPT/FAT32-Universal-USB-Image
(`ferrumos.img` mit Dual-EFI und Kernels für `A1181`, `A1278`, `A1425`, `A1502`) unter dem Release
**`latest`** bereitgestellt:

- **Direkt-Download (Universal):**
  [`ferrumos.img`](https://github.com/stefc/ferrum/releases/latest/download/ferrumos.img)
- **Alle Releases & Prüfsummen (`SHA256SUMS.txt`):**
  [GitHub Releases](https://github.com/stefc/ferrum/releases)

> **Achtung:** Alle Daten auf dem gewählten USB-Stick (`/dev/sdX`) werden überschrieben! Gerät vorher z. B.
> mit `lsblk` prüfen und niemals das interne macOS-Volume auswählen.

```bash
# Optional: Prüfsumme prüfen (im Verzeichnis mit SHA256SUMS.txt)
sha256sum -c SHA256SUMS.txt

# Fertiges Image auf USB-Stick schreiben (Linux)
sudo dd if=ferrumos.img of=/dev/sdX bs=4M status=progress conv=fsync
```

Danach den Stick in das Ziel-MacBook (`A1181`, `A1278`, `A1425` oder `A1502`) einstecken und beim Einschalten
die **Option**-Taste (`Alt`) gedrückt halten.

---

## Offizieller Public Key & Verifikation von Release-Artefakten

Alle offiziellen ϜerrumΩΣ-Releases werden in GitHub Actions mit einem einzigen **Ed25519-Schlüsselpaar** (RFC
8032 / ZIP-215) signiert. Der zugehörige 32-Byte-Public-Key liegt im Repository unter
[`config/kernel-signing.pub`](config/kernel-signing.pub):

```text
2d32a9620500e32819be4730cb1b490a4c630dbf5b17643a5d29e5697a241c04
```

### Dreistufige Vertrauenskette

| Stufe | Artefakt | Binärformat | Was geprüft wird |
|---|---|---|---|
| **1. Bootloader (Root of Trust)** | `ferrum-boot.efi`, `EFI/BOOT/BOOTX64.EFI`, `BOOTIA32.EFI`, `System/Library/CoreServices/boot.efi` | Microsoft **PE32+ (`x86_64`)** bzw. **PE32 (`i386`)**, `EFI_APPLICATION` | SHA-256 gegen `SHA256SUMS.txt`, gültige PE/COFF-Header, striktes **PE-`W^X`** (keine Sektion gleichzeitig `WRITE \| EXECUTE`) sowie exakte Einbettung des offiziellen 32-Byte-Ed25519-Public-Keys in `.rdata` *(Legacy-MacBooks `A1181`–`A1502` besitzen kein UEFI-Secure-Boot/Authenticode)*. |
| **2. Kernel** | `EFI/BOOT/kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502` | **`FRLZ4K v2`**-Container (`88 B` Header + LZ4-gepacktes Higher-Half-**`ELF64`**) | **Ed25519-Signatur** über `"FerrumOS-Kernel-v2\0" \|\| header[0..24] \|\| lz4_payload` vor dem Entpacken, danach LZ4-Dekomprimierung, IEEE-CRC-32, `ELF64`-`W^X` und eingebetteter User-ELF-Public-Key im entpackten Kernel. |
| **3. Ring-3-Utilities** | `EFI/FERRUM/coreutils.elf` .. `hudutils.elf` (`8` Binaries, `65` Applets) | Statisches Lower-Half-**`ELF64`** mit `PT_NOTE` (`FERRUM`: `APP1` + `SIG1`) | **Ed25519-Signatur** (`SIG1`, `key_id = 1`) über `"ferrum-elf64-v1\0" \|\| Header \|\| APP1 \|\| alle PT_LOAD-Segmente`, `0` `PT_INTERP`, `4-KiB`-Alignment, Lower-Half-Adressgrenzen und striktes **`W^X`**. |

### Artefakte prüfen mit `scripts/verify-ferrum.py`

Das Skript [`scripts/verify-ferrum.py`](scripts/verify-ferrum.py) benötigt ausschließlich die
**Python-3-Standardbibliothek** (für komplette `ferrumos.img`-Abbilder zusätzlich `mtools`/`mcopy`) und
erkennt PE-Bootloader, `FRLZ4K`-Kernel, `ELF64`-Binaries, GPT-Images sowie gemountete USB-Sticks automatisch.
Ohne `--pubkey` wird [`config/kernel-signing.pub`](config/kernel-signing.pub) genutzt; alternativ kann der
64-stellige Hex-Key direkt übergeben werden:

#### Komplettes Release (`ferrumos.img` + `ferrum-boot.efi`) oder USB-Stick auf einmal prüfen

```bash
# Prüft SHA256SUMS.txt, BOOTX64.EFI, BOOTIA32.EFI, boot.efi, alle 4 Kernel & alle 8 Ring-3-ELFs
python3 scripts/verify-ferrum.py ferrum-boot.efi ferrumos.img \
  --sha256sums SHA256SUMS.txt \
  --pubkey 2d32a9620500e32819be4730cb1b490a4c630dbf5b17643a5d29e5697a241c04

# Oder direkt einen eingehängten FERRUMOS-USB-Stick prüfen
python3 scripts/verify-ferrum.py /run/media/$USER/FERRUMOS
```

#### 1. UEFI-Bootloader (`PE32+` / `PE32`) verifizieren

```bash
# Release-Download inkl. SHA256SUMS-Abgleich, PE-W^X & eingebettetem Root-of-Trust-Public-Key
python3 scripts/verify-ferrum.py ferrum-boot.efi --sha256sums SHA256SUMS.txt

# Einzelne 64-Bit- oder 32-Bit-EFI-Bootloader vom Stick / aus target/ prüfen
python3 scripts/verify-ferrum.py \
  /run/media/$USER/FERRUMOS/EFI/BOOT/BOOTX64.EFI \
  /run/media/$USER/FERRUMOS/EFI/BOOT/BOOTIA32.EFI \
  /run/media/$USER/FERRUMOS/System/Library/CoreServices/boot.efi
```

#### 2. Kernel (`FRLZ4K v2`-Container oder entpacktes `ELF64`) verifizieren

```bash
# Gepackten Release-Kernel prüfen (Ed25519-Signatur, LZ4-Entpacken, CRC-32 & inneres Kernel-ELF64)
python3 scripts/verify-ferrum.py /run/media/$USER/FERRUMOS/EFI/BOOT/kernel.a1278

# Alternativ direkt mit dem Kernel-Packer:
python3 scripts/pack-kernel.py --verify /run/media/$USER/FERRUMOS/EFI/BOOT/kernel.a1278 \
  --pubkey config/kernel-signing.pub

# Lokalen Dev-Build (unsignierter FRLZ4K v1 oder rohes entpacktes Higher-Half-Kernel-ELF64) auf Struktur & W^X prüfen:
python3 scripts/verify-ferrum.py --allow-unsigned-dev \
  target/x86_64-unknown-none-ivy/release/ferrum-kernel
```

#### 3. Ring-3-Utilities (`ELF64` mit `PT_NOTE` `SIG1`/`APP1`) verifizieren

```bash
# Ein einzelnes oder alle 8 Ring-3-Utilities prüfen
python3 scripts/verify-ferrum.py /run/media/$USER/FERRUMOS/EFI/FERRUM/*.elf

# Alternativ direkt über das User-ELF-Signierskript:
python3 scripts/sign-user-elf.py --verify /run/media/$USER/FERRUMOS/EFI/FERRUM/coreutils.elf \
  --pubkey config/kernel-signing.pub --key-id 1
```

---

## Schnellstart (Entwicklungsumgebung)

### Voraussetzungen

- [Rust](https://rustup.rs/) (`nightly` inkl. `rust-src` und Target `x86_64-unknown-uefi` – über
  `rust-toolchain.toml` definiert)
- `qemu-system-x86_64`
- OVMF / EDK2 UEFI-Firmware (`edk2-ovmf` bzw. `ovmf`)

```bash
# Rust-Komponenten manuell installieren (falls nicht automatisch durch rustup erfolgt)
rustup toolchain install nightly --component rust-src rustfmt clippy --target x86_64-unknown-uefi

# Host-Unit-Tests ausführen
make test

# UEFI-Bootloader bauen & in QEMU starten
make run
```

Alle verfügbaren Befehle zeigt `make help`.

---

## Kernel-Signierung (Ed25519-Schlüsselpaar mit OpenSSH)

Alle gepackten Kernel-Images (`kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`) werden in Dev/CI
standardmäßig als unsignierte `FRLZ4K v1`-Container gebaut und in Release-Builds (`REQUIRE_SIGNED=1` /
`.github/workflows/release.yml`) durch `scripts/pack-kernel.py` im `FRLZ4K v2`-Format mit **Ed25519 (RFC
8032)** signiert sowie beim Booten in `ferrum-boot` (`--features require-signed-kernel`) vor dem Entpacken
strikt geprüft.

Da `scripts/pack-kernel.py`, `crates/common/build.rs` und die GitHub-Workflows den 32-Byte-Seed (Private Key)
bzw. den 32-Byte-Public-Key als **64 Hex-Zeichen** erwarten (nicht direkt im OpenSSH-PEM-Format), wird ein mit
OpenSSH erzeugtes Schlüsselpaar in zwei kurzen Schritten in Hex-Form extrahiert.

### 1. Neues Schlüsselpaar mit OpenSSH erzeugen

```bash
umask 077
KEY_FILE="/tmp/ferrum-kernel-signing"
ssh-keygen -t ed25519 -f "$KEY_FILE" -N "" -C "ferrum-kernel-signing"
```

> **Wichtig:** Bei `ssh-keygen` **immer** explizit einen eigenen Dateinamen per `-f <dateiname>` angeben (z.
> B. `-f /tmp/ferrum-kernel-signing`), damit kein bestehender Standard-SSH-Schlüssel (`~/.ssh/id_ed25519`)
> überschrieben wird. `-N ""` (ohne Passphrase) ist notwendig, damit der 32-Byte-Ed25519-Seed im nächsten
> Schritt direkt aus dem unverschlüsselten OpenSSH-Container ausgelesen werden kann. Die temporären
> OpenSSH-Dateien anschließend wieder löschen.

### 2. Private Key (Seed) und Public Key als 64 Hex-Zeichen extrahieren

Das Hilfsskript [`scripts/extract-openssh-signing-key.py`](scripts/extract-openssh-signing-key.py) (nur
Python-3-Standardbibliothek) liest Private- und Public-Key aus `"$KEY_FILE"`, schreibt sie nach
`target/dev-keys/kernel-signing.key` (`0600`) bzw. `config/kernel-signing.pub` und lässt sich anschließend
gegen `scripts/gen-dev-signing-key.py` gegenprüfen:

```bash
python3 scripts/extract-openssh-signing-key.py "$KEY_FILE"

# Gegenprüfung: Abgeleiteter Public Key muss exakt zu config/kernel-signing.pub passen
diff -u <(python3 scripts/gen-dev-signing-key.py --derive-pub target/dev-keys/kernel-signing.key) config/kernel-signing.pub

# Temporäre OpenSSH-Dateien entfernen
rm -f "$KEY_FILE" "${KEY_FILE}.pub"
```

### 3. Wo Private Key (`priv`) und Public Key (`pub`) eingetragen werden

| Schlüssel | Zielort | Format | Hinweise |
|---|---|---|---|
| **Public Key (`pub`)** | [`config/kernel-signing.pub`](config/kernel-signing.pub) (im Git-Repo) | 1 Zeile, **64 Hex-Zeichen** | Wird eingecheckt und von `crates/common/build.rs` als `EMBEDDED_KERNEL_SIGNING_PUBKEY` fest in `ferrum-boot` eingebettet. Optional lokal per Umgebungsvariable `FERRUM_SIGNING_PUBKEY=<pfad>` überschreibbar. |
| **Private Key (`priv`) – GitHub CI / Releases** | GitHub Repository-Secret **`FERRUM_SIGNING_KEY`** (*Settings → Secrets and variables → Actions*) | **64 Hex-Zeichen** (der 32-Byte-Seed, **nicht** die OpenSSH-PEM-Datei) | `.github/workflows/ci.yml` und `.github/workflows/release.yml` prüfen automatisch, ob der daraus abgeleitete Public Key mit `config/kernel-signing.pub` übereinstimmt. |
| **Private Key (`priv`) – lokale Builds** | Lokale Datei außerhalb von Git mit `chmod 600` (z. B. `target/dev-keys/kernel-signing.key` oder `~/.config/ferrum/kernel-signing.key`) | 1 Zeile, **64 Hex-Zeichen** (oder 32 Bytes raw) | **Niemals ins Git-Repo committen** (`*.key`, `*.pem`, `config/*.key` und `target/dev-keys/` sind in `.gitignore` gesperrt). Übergabe beim Bauen über die Umgebungsvariable `FERRUM_SIGNING_KEY`. |

#### Lokalen signierten Release-Build mit eigenem Schlüssel ausführen

```bash
REQUIRE_SIGNED=1 \
FERRUM_SIGNING_KEY=target/dev-keys/kernel-signing.key \
FERRUM_SIGNING_PUBKEY=config/kernel-signing.pub \
make esp-release
```

> **Hinweis für lokale Entwicklung ohne eigenen Release-Key:** Im Standard-Dev-/CI-Build (`make esp-release`
> ohne `FERRUM_SIGNING_KEY`) wird deterministisch das unsignierte `FRLZ4K v1`-Format erzeugt — ganz ohne
> privaten Schlüssel. Nur Release-Builds (`REQUIRE_SIGNED=1`) erzwingen Ed25519-signierte `FRLZ4K v2`-Kernel.

---

## NVRAM-Konfiguration unter macOS

ϜerrumΩΣ speichert seine kompakte **5-Byte-Konfiguration** gemäß
[`docs/spec/NVRAM_SPEC.md`](docs/spec/NVRAM_SPEC.md)
unter der privaten Vendor-GUID `a4197816-64ad-4d16-b3aa-c177894e8021`:

| Variable | Größe | Inhalt |
|---|---|---|
| `BootConfig` | 1 Byte | Bits `6..7`: Chime (`0`=Aus, `1`=`D.T.`/AC/DC, `2`/`3`=Reserve); Bits `0..5`: logarithmische Bootdauer (`0`=unbekannt) |
| `ChimeVolume` | 1 Byte | Bit `7`: Mute; Bits `0..6`: Lautstärke `0..127` (Default `%40` = `64/127`) |
| `GeoPosition` | 3 Bytes | H3-Resolution-6-Zelle (Little-Endian, z. B. für Sonnenaufgang/-untergang in UTC; `%00%00%00`=unbekannt) |

> **Hinweis:** Der Bootloader liest ausschließlich `BootConfig` und `ChimeVolume` (nur lesend). `GeoPosition`
> wird erst im Kernel ausgewertet.

### Beispiel 1: ChimeSound AC/DC (`Chime 1`) & Ort Hamburg

```bash
# Chime 1 (AC/DC - D.T.) auswählen (Bootdauer wird beim nächsten Start automatisch gelernt)
sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig=%40
# Lautstärke auf Standard (64/127 = %40) bzw. kräftiger (96/127 = %60) setzen
sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:ChimeVolume=%40
# Standort Hamburg (H3 Resolution 6: 0861F15AD7FFFFFF -> 3 Bytes LE: 9C 0E 1C)
sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:GeoPosition=%9c%0e%1c
```

### Beispiel 2: Chime beim Booten aus (`Chime 0`) & Ort Berlin

```bash
# Kein Song beim Booten (Chime 0)
sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig=%00
# Standort Berlin (H3 Resolution 6: 0861F1D48FFFFFFF -> 3 Bytes LE: 62 17 1C)
sudo nvram a4197816-64ad-4d16-b3aa-c177894e8021:GeoPosition=%62%17%1c
```

### Weitere Beispiele & Verwalten

| Ort / Einstellung | Wert |
|---|---|
| Hamburg (H3 Res-6) | `GeoPosition=%9c%0e%1c` |
| Berlin (H3 Res-6) | `GeoPosition=%62%17%1c` |
| München (H3 Res-6) | `GeoPosition=%e7%87%1c` |
| Unbekannter Ort | `GeoPosition=%00%00%00` |
| Temporär stummschalten (Chime 1 bleibt erhalten) | `ChimeVolume=%c0` |

```bash
# Aktuelle Werte auslesen
nvram a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig
nvram a4197816-64ad-4d16-b3aa-c177894e8021:ChimeVolume
nvram a4197816-64ad-4d16-b3aa-c177894e8021:GeoPosition

# Einzelne Variable zurücksetzen
sudo nvram -d a4197816-64ad-4d16-b3aa-c177894e8021:BootConfig
```

> **Tipp:** Beim Ändern der Chime-Auswahl unter macOS werden die unteren 6 Timing-Bits von `BootConfig`
> überschrieben, sofern man sie nicht übernimmt – ϜerrumΩΣ lernt die Bootdauer dann beim nächsten Start
> automatisch neu.

---

## Agenten-Skills & Entwicklungs-Workflow

Die Workspace-Skills unter `.agents/skills/` bilden den gesamten FerrumOS-Lebenszyklus ab: von
Backlog-Triage und Milestone-Planung (`product-owner`) über die 1-Loop-Treiberentwicklung
(`ferrum-hardware-bringup` / `developer`) bis zur QA-Verifikation und dem Milestone-Closeout mit
Abschlussbericht und Top-5-Tech-Debt-Audit (`qa`). Den Abschluss bildet `devop` für Merge nach `main`,
signierten CI-Release-Build, QEMU-Screenshot, USB-Stick-Sync sowie den Versions- und Icon-Bump für den
nächsten Milestone auf `dev`.

| Skill | Pfad | Zweck |
|---|---|---|
| **`product-owner`** | [`.agents/skills/product-owner/SKILL.md`](.agents/skills/product-owner/SKILL.md) | Erfasst/triagiert GitHub-Tickets (`stefc/ferrum`), priorisiert `refined` → `planned` und führt den Milestone-Kickoff (`dev`-Stand, `docs/roadmap.md`, `<MODELL>-hardware.yaml`, Phasenplan `docs/planning/M<N>.md` inkl. QEMU-Topologie & Freigabe) aus. |
| **`ferrum-hardware-bringup`** | [`.agents/skills/ferrum-hardware-bringup/SKILL.md`](.agents/skills/ferrum-hardware-bringup/SKILL.md) | 1-Loop-Methodik für PCI/MMIO/DMA-Treiber: `AC64`/Cacheline- & `RW1C`-Checkliste, aktive QEMU-Geräte an jedem Controller, On-Screen-Flight-Recorder (First-Error-Freeze + 120-Zeichen-Zeile) und verifizierter `FERRUMOS`-USB-Deploy. |
| **`qa`** | [`.agents/skills/qa/SKILL.md`](.agents/skills/qa/SKILL.md) | Führt alle Qualitäts-, Stack-, ISA- und QEMU-Gates aus und übernimmt den Milestone-Closeout (`Claude Sonnet (Low)`: `docs/report/milestone-<N>-abschlussbericht.md`, Top-5-Tech-Debt-Issues auf GitHub, `docs/roadmap.md`, `dev`-CI-Gate). |
| **`devop`** | [`.agents/skills/devop/SKILL.md`](.agents/skills/devop/SKILL.md) | Erstellt und mergt den PR `dev` → `main`, triggert `release/vX.Y.Z`, verifiziert signierte `FRLZ4K v2`-Assets, pflegt Release-Notes + QEMU-Screenshot, synct den `FERRUMOS`-Stick und erhöht Version sowie Icon-Farbe auf `dev`. |

### MCP-Server für `git` & `gh` (optional)

Für direkte `git`- und GitHub-Operationen über MCP (zusätzlich zu `git`/`gh` in der Shell) lassen sich zwei
Standard-MCP-Server in `~/.gemini/antigravity/mcp_config.json` hinterlegen:

```json
{
  "mcpServers": {
    "git": {
      "command": "uvx",
      "args": ["mcp-server-git", "--repository", "/pfad/zu/ferrum"]
    },
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {
        "GITHUB_PERSONAL_ACCESS_TOKEN": "<dein_github_pat>"
      }
    }
  }
}
```

- **Voraussetzungen:** `uv` (`uvx`) für `mcp-server-git`, `node`/`npx` für
  `@modelcontextprotocol/server-github` sowie ein GitHub Personal Access Token (`repo`-Scope; alternativ
  Ausgabe von `gh auth token`).
- **Lokale FerrumOS-MCP-Server:** Die nativen Rust-MCP-Server `tools/ferrum-build-elf/` und
  [`tools/rust-analyzer/README.md`](tools/rust-analyzer/README.md) (`ferrum-rust-analyzer`) lassen sich
  gemeinsam über `make mcp-tools` bauen und direkt in `mcp_config.json` einbinden.

## Installation CachyOs 

Unter CachyOS (Arch-Basis) installierst du alle benötigten Pakete direkt über pacman:

`sudo pacman -S uv nodejs npm

---

## Architektur-Einordnung: ϜerrumΩΣ im Detailvergleich zu anderen Betriebssystemen

Mit der in [`docs/spec/PROCESS_IPC_SPEC.md`](docs/spec/PROCESS_IPC_SPEC.md) spezifizierten zweiphasigen
Microkernel-Architektur (`Phase A` ab Milestone M11, `Phase B` ab Milestone M12, ergänzt in **Milestone M13 /
`v0.13.0`** und **`v0.14.0-dev`** um `ferrum-uabi`, `BootInfo v9`, `#![forbid(unsafe_code)]`-`FGF v1.0`-Fonts
und das `FeTerm`-Zellraster-Terminal) steht ϜerrumΩΣ konzeptionell näher an modernen
3.-Generations-Microkerneln
wie **QNX Neutrino**, **seL4**, **Oxide Hubris**, **Redox OS** und **Fuchsia (Zircon)** als an den historisch
gewachsenen Desktop-Kerneln der 1980er/1990er Jahre.

### 1. Vergleich mit großen Desktop- & Server-Betriebssystemen

| Dimension | Linux (`v6.x`) | macOS (`XNU`) | Windows (`NT`) | **ϜerrumΩΣ (`v0.13.0` / `v0.14.0-dev`)** |
|---|---|---|---|---|
| **Kernel-Architektur** | Monolith + ladbare Ring-0-Module | Hybrid (`Mach` + `BSD` + `IOKit` in Ring 0; neue Treiber über `DriverKit` in Ring 3) | Hybrid (`ntoskrnl`, `win32k`, FS/Net/Treiber meist in Ring 0; teils `UMDF`) | **3.-Gen.-Microkernel** (Higher-Half-MMU, `VT-d`, SMP-Scheduler, IPC, `FeTerm`, ELF-Verifier & Supervisor in Ring 0; **9 Utilities (`127` Applets) + 4 Treiber-ELFs (`16` Applets)** in Ring 3) |
| **Ring-0-Codegröße (TCB)** | `~15 – 80+ MiB` (Millionen LOC) | `~30 – 60+ MiB` | `~20 – 70+ MiB` | **`680–724 KiB`** LZ4-gepackt (`696–728 KB` in `v0.13.0`, `709–741 KB` auf `dev`) mit **`0` Ring-0-Treiber-HAL-Symbolen** |
| **Sprache & Memory-Safety** | C (Rust punktuell für neue Treiber) | C / C++ (`IOKit`) | C / C++ (Rust punktuell in `win32k`/Treibern) | **100 % Rust `#![no_std]`**, `#![forbid(unsafe_code)]` in `ferrum-uabi`, `ferrum-font`, `FeTerm`, ELF-Verifier, Ed25519, Splash & Parsern, `overflow-checks = true` im Release, `rwx_pages == 0` |
| **Rechte- & Sicherheitsmodell** | UID/GID + Pfade (*Ambient Authority*; `seccomp`/LSM nachträglich) | UID + Mach-Ports + `Seatbelt`-Sandbox | ACLs, Access-Tokens, Integrity Levels | **Reine Capabilities** (`32`-Slot-`HandleTable`, `0` Ambient Authority), Ed25519-Pflicht (`FRLZ4K v2` + `PT_NOTE APP1/SIG1`), serverseitiger `WPROT`-Schutz (`/boot/efi` unveränderlich gesperrt, Datenpartitionen per `ReadWrite`-Token) |
| **Scheduling & CPU-Topologie** | `EEVDF` + NUMA + `RCU` für 1–1.000+ Kerne | Mach-Thread-Scheduler + QoS-Klassen (`P`/`E`-Cores) | Prioritäts-Dispatcher + Group-Affinität | **Pro-Kern-O(1)-`BSR`-Bitmap-MLFQ** (`32` Stufen, frei von `LZCNT`-Falle auf `A1181`–`A1425`), `CPUID.0BH`-HT-Core-Spreading (`2C/2T`..`2C/4T`), `Lazy-CR3`/FPU, `ARAT`-Idle |
| **Prozess-Start & IPC-Latenz** | `fork`+`execve`+`ld.so` (`~300–2.000 µs`); `pipe`/Unix-Socket (`~1–5 µs`) | `posix_spawn`+`dyld` (`~500–3.000 µs`); Mach-IPC (`~5–15 µs`) | `NtCreateUserProcess`+DLL-Init (`~2.000–10.000 µs`); `ALPC` (`~3–10 µs`) | **Echte MacBook-Messwerte (`A1181`–`A1502`, `v0.11`/`v0.12`):** `ClockPage` **`8–10 ns`** (`30 ns` `A1181`), **Warm-Rebirth `8–11 µs`** (`17 µs` `A1181`), **Cold-Spawn `24–32 µs`** (`50 µs` `A1181`), `mem` RPC+Lease **`28–36 µs`** |
| **Treiber-/FS-Absturz** | Kernel Oops / Panic | Kernel Panic (außer `DriverKit`-Dexts) | BSOD (außer `UMDF`) | Ring-3-`Faulted` (`CS & 3 == 3`) → `BME=0` / IRQ-Mask / `VT-d`-Flush → `PeerDead` → **Supervisor-Zero-Disk-Respawn** aus gepinntem `VerifiedElfCache` (`drvkill` in `v0.13.0` `13/13`-QEMU-Matrix verifiziert) |
| **Bootzeit bis interaktive Shell** | `~5 – 20 s` (UEFI → GRUB → Initramfs → systemd) | `~12 – 35 s` (EFI → XNU → launchd → GUI) | `~10 – 25 s` (UEFI → Winload → NT → Desktop) | **Echte MacBook-Messwerte (`v0.12` USB-Boot inkl. `hw_dump`):** **`3,1 s`** (`A1278`), **`3,9 s`** (`A1181`), **`4,8 s`** (`A1502`), **`5,4 s`** (`A1425`); `kernel_ready` **`2,35–4,33 s`** *(M13/M14-HW-Messung via `14`-Phasen-`bootchart` als `#81` offen)* |

### 2. Vergleich mit modernen Microkernel- & Rust-OS-Systemen

| Dimension | **QNX Neutrino** | **seL4** | **Oxide Hubris** | **Redox OS** | **Fuchsia (Zircon)** | **ϜerrumΩΣ (`v0.13.0` / `v0.14.0-dev`)** |
|---|---|---|---|---|---|---|
| **Einsatzfokus** | Kommerzielles POSIX-Echtzeit-OS (Automotive/Industrie) | Formal verifizierter Sicherheits-Microkernel | Embedded-Management-Controller (ARM/RISC-V) | Allgemeines POSIX-ähnliches Rust-Desktop-OS | Googles Capability-OS (IoT/Displays/Desktop) | **Fokussiertes Bare-Metal-Rust-OS für Legacy-Intel-MacBooks (`A1181`–`A1708`)** |
| **Sprache** | C | C (formal bewiesen in Isabelle/HOL) | 100 % Rust (`no_std`) | 100 % Rust (`no_std` + `relibc`) | C++ | **100 % Rust (`no_std`)** |
| **IPC-Design & ABI** | Synchrones `MsgSend`/`Receive`/`Reply` + IOV + Pulses | Kurze synchrone Endpoints + Notifications | Strikt synchrones `SEND`/`RECV`/`REPLY` + `Lease` | URL-basierte *Schemes* (`file:`, `pci:`, …) über `read`/`write` | Asynchrone `Channels` + `FIFOs` + `VMOs` + `Ports` | **Hubris/QNX-Hybrid (`ferrum-uabi`):** `40 B` Register-`CALL`/`RECV`/`REPLY` + `LeaseDesc` (Direct PhysMap) + `64-Bit`-Pulses + `SharedMem` + Zero-Syscall-`ClockPage` |
| **Prozess- & Speicher-Dynamik** | Dynamisch (POSIX + Dynamic Linker) | Komplett statisch/delegiert (*Untyped Memory* in Ring 3) | **100 % statisch** zur Compile-Zeit (kein dynamischer Loader) | Dynamisch (ELF + `relibc` + Demand Paging) | Dynamisch (ELF + `VMO`-Paging) | **Pragmatische Mitte:** `9` statische, Ed25519-signierte Multi-Applet-ELFs (`127` Applets) + `4` Treiber-ELFs + `Parked`-Warm-Pool + gepinnter `VerifiedElfCache` (kein Dynamic Linker, kein `fork`) |
| **Hardware- & DMA-Isolation** | Ring-3-`devu-*`/`devb-*` + IOMMU | Vollständige Capability- & IOMMU-Isolation | MPU-Regionen + Supervisor-Restart | Ring-3-Treiber-Schemes (IOMMU im Aufbau) | Ring-3-Driver-Framework + IOMMU | **`DeviceMmio` + `PciDevice` + `IrqControl` + `DmaMem` + Ring-0-Intel-`VT-d`** (`GSTS.IRES`-Erhalt für Apple EFI) + Supervisor (**`0` Treiber-HAL-Symbole** im Kernel!) |
| **Verifikations-/Safety-Grad** | `ISO 26262 ASIL D` zertifiziert | Mathematischer Korrektheitsbeweis (Functional + IFC) | Statische Compile-Time-Garantien, kein Kernel-Heap | Praktische Rust-Safety | Praktische C++-Isolation + Fuzzing | Praktische Rust-Safety + `W^X` + `16-KiB`-Stack-Guard + Ed25519-Kette + `v0.13.0`-QEMU-Matrix (`13/13` inkl. `a1278_elf_tamper` & `VT-d`) + ISA-Gates *(M13-HW-Gegentest als `#81` offen; keine formale Zertifizierung)* |

### 3. Architektur-Stärken: Wo ϜerrumΩΣ bewusst anders (und schneller) ist

1. **Vermeidet den historischen `Mach`-Engpass von macOS (`XNU`):** Apple musste `BSD`, Dateisysteme,
   Netzwerk und `IOKit` bei `XNU` wieder in Ring 0 zurückholen, weil klassisches Mach-IPC pro Nachricht
   Kernel-Heap und teure Page-Table-/Copy-on-Write-Umbauten kostete (`> 5–15 µs`). ϜerrumΩΣ überträgt
   `40 Bytes` direkt in CPU-Registern ohne Kernel-Heap, koppelt Bulk-Transfers über `SMAP`-geprüfte
   `LeaseDesc`-Fenster (Direct Physical Map) sowie `SharedMem` + `O(1)`-Pulses über `ferrum-uabi` an und
   erreicht auf echten 2012–2015er MacBooks **`8–11 µs`** für einen kompletten Warm-Prozess-Durchlauf
   (`rebirth → date → park`) bzw. **`28–36 µs`** für ein vollständiges Ring-3-`mem`-Kommando inkl. RPC und
   Lease.
2. **Zero-Syscall-Telemetrie nach QNX-`syspage`-/`vDSO`-Vorbild (`ClockPage`):** Eine lesbar gemappte
   `ClockPage` mit Seqlock und `lfence; rdtsc` (bewusst ohne `rdtscp`, damit sie auch auf dem 2008er Core 2
   Duo `A1181` läuft) liefert Zeitstempel in exakt **`27` CPU-Zyklen (`8–10 ns`)** auf Ivy Bridge / Broadwell
   und **`67` Zyklen (`30 ns`)** auf dem `A1181` — ganz ohne Ringwechsel.
3. **Zero-Disk-Supervisor-Recovery löst das klassische Microkernel-Henne-Ei-Problem:** Anders als Systeme,
   die einen abgestürzten USB- oder Storage-Treiber erst wieder von genau jenem ausgefallenen Dateisystem
   nachladen müssten, lädt `ferrum-boot` die 4 signierten Treiber-ELFs (`EFI/FERRUM/DRV/*.elf`) sowie beide
   `CRC-32`-gesicherten `FGF v1.0`-Fonts (`EFI/FERRUM/FONTS/*.fgf`) vor `ExitBootServices()` in `BootInfo v9`
   und pinnt die Treiber im `VerifiedElfCache` im RAM — ein Restart nach Treiber-Fault kostet kein einziges
   Byte Disk-I/O.
4. **Minimale Angriffsfläche inklusive `unsafe`-freiem Font- & Terminal-Stack:** Historisch entstehen rund 70
   Prozent aller kritischen Kernel-CVEs großer Betriebssysteme durch C/C++-Speicherfehler in Ring-0-Treibern,
   Dateisystemen, Font-Engines (FreeType/HarfBuzz) oder Terminal-Parsern. ϜerrumΩΣ kombiniert
   Rust-Speichersicherheit, `#![forbid(unsafe_code)]` in `ferrum-uabi`, `ferrum-font`, `FeTerm`, ELF-Verifier
   & Ed25519, `W^X` (`rwx_pages == 0`), `overflow-checks = true` im Release, `16-KiB`-Stack-Budget
   (`<= 2.048 B`/Funktion), `0` Ambient Authority sowie aktive Tamper-Abwehr (`a1278_elf_tamper`,
   `a1278_fgf_crc_tamper`).
5. **Saubere Abdeckung über 11 Jahre Intel-CPU-Evolution (`A1181` bis `A1708`):** Ohne
   Legacy-Treiber-Altlasten
   berücksichtigt der Kernel gezielt alle fünf Generationsgrenzen zwischen Core 2 Duo und Kaby Lake
   (`BSR`/`BSF` statt `LZCNT`-Falle, `ARAT`-geprüftes `HLT`-Idle, `Lazy-CR3` bei fehlendem `PCID`,
   `xAPIC`/`x2APIC`-Abstraktion, `FXSAVE64` vs. `XSAVEOPT64`) sowie reale Apple-EFI-Eigenheiten (z. B.
   Erhalt von `VT-d GSTS.IRES = 1` auf `A1278`–`A1502`), abgesichert durch automatisierte
   `check-isa-gates.py`-Läufe
   über Dual-EFI, alle 4 Kernel und alle Ring-3-Binaries.

### 4. Ehrliche Grenzen: Wo Linux, macOS, Windows & QNX weit voraus sind

1. **Virtuelles Speichermanagement & Unified Page Cache:** Demand Paging, Copy-on-Write, RAM-Kompression,
   Swapping auf SSD und dynamische Datei-Caches ermöglichen auf Linux/macOS/Windows starkes Memory-Overcommit
   und hohen Datei-Durchsatz — ϜerrumΩΣ setzt bewusst auf explizite, deterministische physische Zuteilung
   (`ZoneDma32` / `ZoneNormal`).
2. **Vollständiges Power-, Thermal- & Standby-Management:** Ein kontrollierter ACPI-S5-Shutdown
   (`Fn + PowerOn`) und SMC-Auslesen existieren zwar, ein vollständiger ACPI-AML-Interpreter (`ACPICA`),
   tiefe `C-States`/`MWAIT`, `Intel SpeedStep`/`HWP`, aktive SMC-Lüfterkurven, Display-Backlight und
   `ACPI S3` Suspend-to-RAM (Deckel-Standby) fehlen noch und sind erst nach `v1.0` eingeplant.
3. **Massives SMP, NUMA & Multi-Thread-Server:** Lockless-`RCU` und Multi-Socket-Scheduler skalieren bei
   Linux/Windows/QNX auf hunderte Kerne und hochgradig parallele Multi-Thread-Server-Pools; ϜerrumΩΣ zielt
   bewusst auf minimale Latenz für `2C/2T` bis `2C/4T` der Intel-MacBooks.
4. **Hardware-Breite, 3D-GPU, Netzwerk & Ökosystem:** `Vulkan`/`Metal`/`DirectX 12`, WLAN/Bluetooth/TCP-IP
   (erst als IPv6-Only-Konzept in [`docs/spec/NETWORK_SPEC.md`](docs/spec/NETWORK_SPEC.md) skizziert),
   tausende
   Fremdtreiber sowie POSIX-/Win32-Binärkompatibilität liegen klar außerhalb des `v1.0`-Scopes.
5. **Formale Verifikation & harte Echtzeit-Garantien (WCET):** Anders als **seL4** (maschinell bewiesene
   Korrektheit) oder **QNX Neutrino** (`ISO 26262 ASIL D` + garantierte Worst-Case-Interrupt-Sperrzeiten im
   einstelligen Mikrosekundenbereich) liefert ϜerrumΩΣ praxisnahe Rust-Sicherheit und sehr niedrige typische
   Latenzen, aber keine formale Zertifizierung.

### 5. Aktuelle Standortbestimmung (`v0.13.0` / `v0.14.0-dev`) im Vergleich zu QNX Neutrino

Nach **Milestone M12 (`Phase B`, Treiber-Isolation & HT-SMP)** und **Milestone M13 (`v0.13.0`,
`FGF`-Font-Pipeline & `FeTerm`-Terminal)** befindet sich ϜerrumΩΣ auf dem Weg zu `v1.0` (M14 / `v0.14.0-dev`):

| Dimension | QNX Neutrino (Referenz) | **ϜerrumΩΣ (Ist-Stand `v0.13.0` / `v0.14.0-dev`)** | Reifegrad vs. QNX |
|---|---|---|---|
| **IPC-Mechanik & Zeitbasis** | Synchrones `MsgSend`/`Receive`/`Reply`, Multipart-IOVs, Pulses, Shared Memory, `syspage` | `ferrum-uabi`, 3-stufiges Register-IPC (`40 B`), `SMAP`-sichere `LeaseDesc`, `64-Bit`-Pulses, `SharedMem`, Zero-Syscall-`ClockPage` (`8–10 ns` auf `A1278`–`A1502`), `ipcbench` (`--json`/`--yaml`) | **~85 %** *(fehlen noch Multi-Thread-Receive-Pools & Lock-Feintuning)* |
| **Scheduling & SMP** | Voll präemptiver, tickless Hard-Real-Time-SMP-Scheduler, POSIX-Threads, Adaptive Partitioning | Präemptiver Pro-Kern-O(1)-`BSR`-Bitmap-Scheduler (`32` Stufen), `CPUID.0BH`-HT-Topologie (`2C/2T`..`2C/4T`), Core-Spreading, `ApicOps` (`xAPIC`/`x2APIC`), `TSC-Deadline`, `Lazy-CR3`/FPU, `ARAT`-Idle, paralleles All-AP-Bring-up | **~65 %** *(offen: mehrere Threads pro Prozess & harte WCET-Schranken)* |
| **Isolation & Security** | MMU-Prozessisolation, Abilities/Pathspace, C-Codebasis, `ISO 26262 ASIL D` | `#![no_std]` Rust, 4-Level-`PML4` + `PCID`/`SMEP`/`SMAP`, `W^X` (`rwx_pages == 0`), `0` Ambient Authority, Ed25519-Pflicht (`a1278_elf_tamper` Negativtest `3/3`), **Ring-0-Intel-`VT-d`-Domänen** (`DMAR` + `RMRR` + `GSTS.IRES`-Erhalt) | **Konzeptionell moderner** *(ohne formale Safety-Zertifizierung)* |
| **Treiber-Architektur & Recovery** | Reine Ring-3-Treiber (`devu-*`, `devb-*`, `io-pkt`), IOMMU & Neustart im laufenden Betrieb | `BootInfo v9`-Preload, `DeviceMmio`, `PciDevice`, `IrqControl`-Pulses, `DmaMem`, `UserHalPlatform`, Ring-0-Supervisor (`drvkill` Live-Restart in `v0.13.0`-QEMU `13/13` verifiziert) & 4 echte Ring-3-Treiber-ELFs (**`0` Treiber-HAL-Symbole** im Kernel per `check-driver-isolation.py --strict`!) | **~85 %** *(offen: Hardware-`VT-d`-Commit `[TD-35]` & M13-HW-Gegentest `#81`)* |
| **System-Umfang** | Vollständiges POSIX-RTOS, Dynamic Linker, Netzwerkstack, Multi-Window-Compositor | Bewusst **kein POSIX** (`fork`, `/proc`-Textparsing vermieden): `FeTerm`-Zellraster (`ECMA-48`, OKLab, `120 Hz`), `FGF v1.0`-Fonts (`CRC-32`), `9` signierte Ring-3-Utilities (`127` Applets) + `4` Treiber (`16` Applets), `FAT32` (RO) / `exFAT` (RW), `14`-Phasen-`bootchart`, `NVRAM_SPEC v1.2` (`KeyboardLayout`), `Fn + PowerOn` ACPI-S5-Shutdown | Bewusst fokussiertes MacBook-Bare-Metal-System statt generisches POSIX-RTOS |

### Gesamturteil

Als universeller Desktop- oder Server-Ersatz will und kann ϜerrumΩΣ nicht mit Jahrzehnten an Treiber- und
Ökosystem-Arbeit von Linux, macOS oder Windows konkurrieren. **Als fokussierter, hardwarenaher
Rust-Microkernel für eine klar definierte Intel-MacBook-Plattform (`A1181`–`A1708`) ist die Architektur mit
`v0.13.0` / `v0.14.0-dev` jedoch außergewöhnlich konsequent aufgestellt:** Sie verbindet reale, auf vier
MacBook-Generationen gemessene Mikrosekunden-Latenzen (`8–10 ns` `ClockPage`, `8–11 µs` Warm-Rebirth,
`3,1–5,4 s` USB-Boot) mit Capabilities, Ed25519-Verifikation, `VT-d`-DMA-Isolation, Supervisor-Recovery
und einer `unsafe`-freien `FGF`/`FeTerm`-Terminal-Pipeline — Prinzipien, die große Bestandssysteme heute
über `DriverKit`, `UMDF` oder vereinzelte Rust-Module nur schrittweise nachrüsten können.


---

## Mitwirken

ϜerrumΩΣ ist ein öffentliches Open-Source-Projekt – Beiträge, Hardware-Tests (insbesondere auf A1278 und den
geplanten Zielgeräten), Bug-Reports und Ideen sind herzlich willkommen!

Bitte lies vor dem ersten Pull Request [`CONTRIBUTING.md`](CONTRIBUTING.md) und den
[`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

---

## Lizenz

ϜerrumΩΣ steht wahlweise unter der [MIT-Lizenz](LICENSE-MIT) oder der [Apache-Lizenz 2.0](LICENSE-APACHE)
(`MIT OR Apache-2.0`).
