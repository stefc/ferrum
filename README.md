# ϜerrumΩΣ

**Ein sicheres, ultra-schlankes Bare-Metal-Betriebssystem in Rust (`no_std`) für Legacy-MacBooks.**

<p align="center">
  <img src="assets/bootscreen.gif" alt="ϜerrumΩΣ Bootscreen" width="640">
</p>

> **Status:** Aktive Entwicklung – **Milestone M11 (`v0.11.0`)** erreicht (Dual-EFI, 4 modellspezifische
> Higher-Half-Kernel `A1181`–`A1502`, `SYSCALL`/`SYSRET`, Capability-IPC, `ClockPage`, 8 Ed25519-signierte
> Ring-3-Utilities mit `65` Applets per `__discover` & „Forge Glass“ 8-Wege-ANSI-TTY-Cockpit).  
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

Details zur Hardware-Strategie findest du in [`docs/hardware-targets.md`](docs/hardware-targets.md).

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
| **M12** | Microkernel `Phase B`: Hardware-, Bus- & DMA-Treiber in Ring 3 (`MMIO`, `IRQ`-Pulses, `DmaMem`, `VT-d`, Supervisor-Restart) | 12 |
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
│   ├── architecture.md              # Architektur-Überblick & Boot-Ablauf (inkl. architecture.pdf)
│   ├── hardware-targets.md          # Zielgeräte-Matrix (A1278 … A1181)
│   ├── roadmap.md                   # Vollständiger Sprint- und Risikoplan
│   ├── NVRAM_SPEC.md                # 5-Byte-NVRAM-Spezifikation (inkl. H3-Bitlayout)
│   ├── FGF_SPEC.md                  # Ferrum Glyph Format (FGF) Spezifikation
│   ├── planning/                    # Meilenstein-/Phasenpläne (M5, M6) & Tech-Debt-Dokumente
│   ├── topics/                      # Release- und Themennotizen (v0.2.0 – v0.5.0)
│   └── milestone-*-abschlussbericht.md # Meilenstein-Abschlussberichte (M2–M6), Benchmarks & KPIs
├── scripts/
│   ├── make-usb-img.sh              # Erstellt bootfähige GPT/FAT32-USB-Images (auch Multi-Target)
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
│   └── audio-ddsp/                  # Python-DSP-Optimierung & Rust-Codegen für Boot-Chime-Synth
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

ϜerrumΩΣ speichert seine kompakte **5-Byte-Konfiguration** gemäß [`docs/NVRAM_SPEC.md`](docs/NVRAM_SPEC.md)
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

Die vier Workspace-Skills unter `.agents/skills/` bilden den gesamten FerrumOS-Milestone-Lebenszyklus ab: von
der Planung und Hardware-Vorprüfung (`ferrum-milestone-kickoff`) über die 1-Loop-Treiberentwicklung
(`ferrum-hardware-bringup`) bis zum verifizierten Abschluss mit Abschlussbericht und Top-5-Tech-Debt-Audit
(`ferrum-milestone-closeout`). Den Abschluss bildet `ferrum-release-workflow` für Merge nach `main`,
signierten CI-Release-Build, QEMU-Screenshot, USB-Stick-Sync sowie den Versions- und Icon-Bump für den
nächsten Milestone auf `dev`.

| Skill | Pfad | Zweck |
|---|---|---|
| **`ferrum-milestone-kickoff`** | [`.agents/skills/ferrum-milestone-kickoff/SKILL.md`](.agents/skills/ferrum-milestone-kickoff/SKILL.md) | Prüft `dev`-Stand, `docs/roadmap.md`, `docs/backlog-plan.md` und `<MODELL>-hardware.txt`, erstellt den Phasenplan `docs/planning/M<N>.md` inkl. QEMU-Topologie und holt vor dem ersten Code die Freigabe ein. |
| **`ferrum-hardware-bringup`** | [`.agents/skills/ferrum-hardware-bringup/SKILL.md`](.agents/skills/ferrum-hardware-bringup/SKILL.md) | 1-Loop-Methodik für PCI/MMIO/DMA-Treiber: `AC64`/Cacheline- & `RW1C`-Checkliste, aktive QEMU-Geräte an jedem Controller, On-Screen-Flight-Recorder (First-Error-Freeze + 120-Zeichen-Zeile) und verifizierter `FERRUMOS`-USB-Deploy. |
| **`ferrum-milestone-closeout`** | [`.agents/skills/ferrum-milestone-closeout/SKILL.md`](.agents/skills/ferrum-milestone-closeout/SKILL.md) | Führt alle Qualitäts-, Stack-, ISA- und QEMU-Gates aus, erstellt `docs/milestone-<N>-abschlussbericht.md`, trägt die **Top 5 Tech Debts** in `docs/backlog-plan.md` ein, aktualisiert `docs/roadmap.md` und committet sauber auf `dev`. |
| **`ferrum-release-workflow`** | [`.agents/skills/ferrum-release-workflow/SKILL.md`](.agents/skills/ferrum-release-workflow/SKILL.md) | Erstellt und mergt den PR `dev` → `main`, triggert `release/vX.Y.Z`, verifiziert signierte `FRLZ4K v2`-Assets, pflegt Release-Notes + QEMU-Screenshot, synct den `FERRUMOS`-Stick und erhöht Version sowie Icon-Farbe auf `dev`. |

---

## Architektur-Einordnung: ϜerrumΩΣ im Vergleich zu Linux, macOS & Windows

Mit der in [`docs/PROCESS_IPC_SPEC.md`](docs/PROCESS_IPC_SPEC.md) spezifizierten zweiphasigen
Microkernel-Architektur (`Phase A` ab Milestone M11 für hardwarefreie Prozesse/Utilities, `Phase B` in
**Milestone M12** für Ring-3-Bus-/DMA-Treiber) steht ϜerrumΩΣ näher an modernen 3.-Generations-Microkerneln
wie **QNX Neutrino**, **seL4**, **Oxide Hubris** und **Fuchsia (Zircon)** als an den historisch gewachsenen
Kernel-Designs der 1980er und 1990er Jahre:

| Dimension | Linux (`v6.x`) | macOS (`XNU`) | Windows (`NT`) | **ϜerrumΩΣ (Zielausbau `Phase A + B`)** |
|---|---|---|---|---|
| **Kernel-Typ** | Monolith (+ Module) | Hybrid (`Mach` + `BSD` + `IOKit` in Ring 0, neue Treiber via `DriverKit` in Ring 3) | Hybrid (`ntoskrnl` + `win32k`/FS/Net/Treiber meist in Ring 0, teils `UMDF`) | **Echter 3.-Gen.-Microkernel** (nur Scheduling, MMU, IRQ, IPC & ELF-Verify in Ring 0) |
| **Ring-0-Größe (RAM)** | `~15 – 80+ MiB` | `~30 – 60+ MiB` | `~20 – 70+ MiB` | **`~135 KiB`** *(`< 100 KiB` LZ4-gepackt, passt komplett in den L2-Cache)* |
| **Sprache & Memory-Safety** | C (Rust punktuell für neue Treiber) | C / C++ (`IOKit`) | C / C++ (Rust punktuell in `win32k`/Treibern) | **100 % Rust `#![no_std]`**, `#![forbid(unsafe_code)]` in Verifier/Parsern/Krypto |
| **Rechte-Modell** | UID / Pfade (*Ambient Authority* + `seccomp` nachträglich) | UID / Mach-Ports + `Seatbelt`-Sandbox | ACLs / Handles / Tokens | **Reine Capabilities** (`HandleTable`, *0 Ambient Authority*) |
| **Prozess-Start** | `fork` + `execve` + `ld.so` (`~300–2.000 µs`) | `posix_spawn` + `dyld` (`~500–3.000 µs`) | `NtCreateUserProcess` + DLL-Init (`~2.000–10.000 µs`) | **`< 40 µs` kalt** (`VerifiedElf`), **`< 3 µs` warm** (`Parked`-Pool) |
| **Treiber-/FS-Crash** | Kernel Oops / Panic | Kernel Panic (außer `DriverKit`-Dexts) | BSOD (außer `UMDF`) | **`Faulted` → `PeerDead` → Supervisor-Restart** in Millisekunden |

### Wo ϜerrumΩΣ architektonisch im Vorteil ist

1. **Vermeidet den historischen `Mach`-Engpass von macOS:** Apple musste `BSD`, Dateisysteme, Netzwerk und
   `IOKit` bei `XNU` wieder in Ring 0 zurückholen, weil klassisches Mach-IPC pro Nachricht Kernel-Heap und
   teure Page-Table-/Copy-on-Write-Operationen benötigte (`> 5–10 µs`). ϜerrumΩΣ überträgt `40 Bytes` direkt
   in CPU-Registern mit Direct Time-Slice-Handoff und `PCID` (`< 1 µs`, `0 B` Kernel-Heap), nutzt
   Single-Copy-Leases über die Direct Physical Map und bindet Bulk-Streams über lockfreie
   `SharedMem`-Ringbuffer + `O(1)`-Pulses an.
2. **Minimale Trusted Computing Base (TCB):** Historisch entstehen rund 70 % aller kritischen Kernel-CVEs
   großer Betriebssysteme durch C/C++-Speicherfehler in Ring-0-Treibern, Dateisystemen oder
   Grafik-/Font-Parsern. Im Zielausbau von ϜerrumΩΣ laufen Fonts, Compositor, `FAT32`/`exFAT`, USB und Storage
   isoliert in Ring 3 – während der `~135-KiB`-Kern durchgängig in Rust mit `W^X` (`rwx_pages == 0`),
   `overflow-checks = true` und `16-KiB`-Stack-Guards gehärtet ist.
3. **Echtzeit- & Latenz-Disziplin:** Zero-SIMD-IRQ-Stubs, Priority Inheritance entlang synchroner IPC-Ketten,
   `< 3 µs` Warm-Rebirth aus dem `Parked`-Pool und eine Bootzeit im `< 2-s`-Zielkorridor bis zur interaktiven
   `120-Hz`-Konsole.
4. **Kein historischer POSIX-/Win32-Ballast:** Kein `fork()`-Copy-on-Write-Churn vor `exec()`, kein
   Dynamic-Linker-Overhead, kein `/proc`-Textparsing.

### Ehrliche Grenzen: Wo Linux, macOS & Windows in einer anderen Liga spielen

1. **Virtuelles Speichermanagement:** Demand Paging, Copy-on-Write, RAM-Kompression, Swapping auf SSD und
   globale Unified Page Caches erlauben auf den großen Systemen starkes Memory-Overcommit – ϜerrumΩΣ setzt
   bewusst auf explizite, deterministische physische RAM-Zuteilung.
2. **ACPI-AML-Interpreter & tiefes Laptop-Power-Management:** Vollständige AML-Bytecode-Ausführung (`ACPICA`),
   feingranulare `C-States`/`SpeedStep`/`HWP`, aktive Lüfter-/Thermal-Regelung und `ACPI S3` Suspend-to-RAM
   (Deckel-Standby) sorgen unter macOS/Linux/Windows aktuell noch für deutlich längere Akkulaufzeiten.
3. **Massives SMP & NUMA:** Lockless-`RCU`-Pfadstrukturen und komplexe Multi-Socket-Scheduler skalieren dort
   auf hunderte Kerne, während ϜerrumΩΣ gezielt auf minimale Latenz für die `2–4` Kerne der unterstützten
   Intel-MacBooks (`A1181`–`A1708`) optimiert ist.
4. **Hardware-Breite, 3D-GPU-Stacks & Ökosystem:** `Metal`/`DirectX 12`/`Vulkan`, tausende Gerätetreiber sowie
   Binärkompatibilität zu Millionen bestehenden POSIX-/Win32-Anwendungen.

### Gesamturteil

Als universeller Desktop- oder Server-Ersatz will und kann ϜerrumΩΣ nicht mit Jahrzehnten an Treiber- und
Ökosystem-Arbeit konkurrieren. **Als fokussierter, hardwarenaher Rust-Microkernel für eine klar definierte
MacBook-Plattform ist die Architektur jedoch hervorragend aufgestellt:** Sie vereint von Tag 1 an genau jene
Prinzipien – winziger, auditierbarer Ring-0-Kern (`< 150 KiB`), strikte Capability-Isolation, `< 1 µs`
Register-IPC und `< 3 µs` Warm-Spawning –, die etablierte Systeme heute über `DriverKit`, `UMDF` oder
punktuelle Rust-Module erst nachträglich einführen. Mit Milestone M12 (`Phase B`) wandern nun auch die
Hardwaretreiber vor `v1.0` nach Ring 3; welche weiteren Ausbaustufen nach `v1.0` (z. B. Universal-Kernel und
Laptop-Power-Management) folgen, ist im Ausblick von [`docs/roadmap.md`](docs/roadmap.md) festgehalten.

---

## Standortbestimmung: Ist-Stand (`v0.11.0`) im Vergleich zu QNX Neutrino

Während der obige Vergleich den Zielausbau (`Phase A + B`) gegenüber monolithischen bzw. hybriden
Desktop-Kerneln betrachtet, lohnt sich für den **aktuell erreichten Implementierungsstand (Milestone M11 /
`v0.11.0`, Microkernel `Phase A`)** der direkte Abgleich mit dem klassischen Echtzeit-Microkernel **QNX
Neutrino (`procnto`)**. Aktuell steht ϜerrumΩΣ dabei auf dem Niveau eines **„Hybrid-Microkernels auf halber
Strecke“**: Die IPC- und Sicherheits-DNA ist bereits nah an QNX (und in Teilen moderner), während
User-Space-Treiber, präemptives Ring-3-Scheduling und Self-Healing im direkt anschließenden **Milestone M12
(`Phase B`)** folgen.

| Dimension | QNX Neutrino (Referenz) | **ϜerrumΩΣ (Ist-Stand `v0.11.0` / `Phase A`)** | Reifegrad vs. QNX |
|---|---|---|---|
| **IPC-Mechanik** | Synchrones `MsgSend` / `MsgReceive` / `MsgReply`, Multipart-IOVs, asynchrone Pulses, Shared Memory | 3-stufiges IPC (`CALL` / `RECV` / `REPLY` mit `40 B` Register-Payload), `LeaseDesc` über Direct Physical Map, `O(1)` 64-Bit-Pulses, `SharedMem` ([`docs/PROCESS_IPC_SPEC.md`](docs/PROCESS_IPC_SPEC.md)) | **~80 %** (inkl. Zero-Syscall-`ClockPage` analog zur QNX-`syspage`) |
| **Priority Inversion** | Vollständige transitive Priority Inheritance über Threads & Server-Ketten | Transitive Priority Inheritance entlang aktiver `Call`/`Reply`-Ketten (bis Tiefe `4`) + einmalige `ReplyCap`s & `WouldDeadlock`-Erkennung | **~65 %** (Mechanik aktiv, noch ohne Multi-Thread-Server-Pools) |
| **Isolation & Security** | MMU-Prozessisolation, Abilities/Pathspace, C-Codebasis, Safety-zertifiziert (`ISO 26262 ASIL D`) | `#![no_std]` Rust, eigene 4-Level-`PML4` + `PCID`/`SMEP`/`SMAP`, striktes `W^X` (`rwx_pages == 0`), **0 Ambient Authority** (`32`-Slot-Capability-Tabelle), `#![forbid(unsafe_code)]`-ELF64-Verifier mit **Ed25519-Signaturpflicht** | **Konzeptionell moderner** (Hubris-inspiriert), natürlich ohne formale Safety-Zertifizierung |
| **Treiber-Architektur** | **Reiner Microkernel:** PCI, USB (`devu-*`), Block/FS (`devb-*`), Audio, Netzwerk & Grafik laufen als isolierte, im Betrieb **neustartbare Ring-3-Prozesse** (+ IOMMU) | **Noch Hybrid (`Phase A`):** Die 8 Utilities (`~65–70` Befehle) laufen isoliert in Ring 3; USB, AHCI/NVMe, FAT32/exFAT, HDA-Audio & Grafik verbleiben noch **in Ring 0** hinter 14 Capability-Gateways ([`crates/kernel/src/ipc/gateways/mod.rs`](crates/kernel/src/ipc/gateways/mod.rs)) | **~20 %** *(größter Abstand: ein Treiber-Crash betrifft in `Phase A` noch Ring 0)* |
| **Scheduling & SMP** | Voll präemptiver, tickless Hard-Real-Time-SMP-Scheduler auf allen Kernen, POSIX-Threads (`pthread`), Adaptive Partitioning | `1000-Hz`-`CoopScheduler` in Ring 0, synchrones Ring-3-Ausführen mit `50 ms` Slice-Limit ([`crates/kernel/src/proc/sched_proc.rs`](crates/kernel/src/proc/sched_proc.rs)) + `ParkedPool` (`8` warme Hüllen); `AP1` nur als Boot-Helfer (`AMP light`), danach `hlt` | **~25 %** (noch kein paralleles Multi-Core-Preemptive-Multitasking / keine Threads pro Prozess) |
| **System-Umfang** | Vollständiges POSIX-RTOS, Dynamic Linker, `io-pkt`-Netzwerkstack, Multi-Window-Compositor (`screen`) | Bewusst **kein POSIX** (`fork`, `/proc`-Textparsing vermieden), statische SSE2-ELFs, Nerd-TTY-Cockpit (8 Kompass-Sessions), noch kein Netzwerk/Window-Manager | Bewusst anderer Fokus (schlankes MacBook-Bare-Metal-System statt generisches POSIX-RTOS) |

### Was gegenüber QNX bereits steht – und was bis `Phase B` noch fehlt

1. **Bereits erreicht (`Phase A`, ~75 % des IPC- & Capability-Fundaments):**
   - Das heapfreie Rendezvous-IPC-Herz (`CALL`/`RECV`/`REPLY` + Leases + Pulses + Priority Inheritance) läuft
     produktiv in Rust.
   - Hubris-inspirierte Capabilities, Ed25519-signierte Multi-Entry-ELFs und der `Parked`-Warm-Pool vermeiden
     klassische QNX-/POSIX-Kosten (`fork`/`exec`, Dynamic Linking, globale `/dev`-Pfad-Auflösung).
   - Alle regulären Shell-Befehle und Pipe-Filter (`grep`, `wc`, `xxd`, `cpuid`, `ls`, …) laufen isoliert in
     Ring 3 – verifiziert in der `9/9`-QEMU-Smoke-Matrix sowie auf echter `A1181`-Hardware *(der abschließende
     M11-Hardware-Gegentest auf `A1278`, `A1425` und `A1502` ist laut
     [`docs/milestone-11-abschlussbericht.md`](docs/milestone-11-abschlussbericht.md) noch offen)*.
2. **Noch offen zum vollwertigen Echtzeit-Microkernel (Fokus für Milestone M12 / `Phase B`, aktuell ~25–30 %
   Gesamtreife vs. QNX):**
   - **Ring-3-Hardwaretreiber & `VT-d` (M12):** Auslagerung von USB, AHCI/NVMe, Dateisystemen und Audio aus
     Ring 0 über MMIO-BAR-Capabilities, IRQ-zu-Pulse-Forwarding, `ZoneDma32`-Puffer und Intel `VT-d` (vgl.
     Sprint 12 in [`docs/roadmap.md`](docs/roadmap.md)), damit fehlerhafte Treiber per Supervisor ohne Reboot
     neu gestartet werden können.
   - **Präemptives Multi-Core-SMP & Hintergrund-Daemons:** Übergang von synchron angestoßenen
     Ring-3-Kurzläufern zu dauerhaft parallel über alle CPU-Kerne verteilten Ring-3-Resource-Managern.
   - **Harte Echtzeit-Schranken (WCET):** Trotz Zero-SIMD-IRQ-Fastpaths und `< 1 ms` Input-Breakout ist der
     Kernel (noch) nicht auf garantierte Worst-Case-Interrupt-Sperrzeiten im einstelligen Mikrosekundenbereich
     ausgelegt.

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
