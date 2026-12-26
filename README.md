# ϜerrumΩΣ

**Ein sicheres, ultra-schlankes Bare-Metal-Betriebssystem in Rust (`no_std`) für Legacy-MacBooks.**

<p align="center">
  <img src="assets/bootscreen.gif" alt="ϜerrumΩΣ Bootscreen" width="640">
</p>

> **Status:** Frühe Entwicklungsphase (Setup & Sprint 1 – UEFI-Bootloader).  
> **Sprache / Target:** Rust nightly · `no_std` · `x86_64-unknown-uefi`

---

## Warum ϜerrumΩΣ?

Alte Apple-Intel-MacBooks gehören längst nicht zum Elektroschrott – die Hardware ist robust, gut verarbeitet und für viele Aufgaben weiterhin mehr als ausreichend. Doch ohne aktuelle Betriebssystem-Updates werden diese Geräte zunehmend unsicher oder unbrauchbar.

**ϜerrumΩΣ** verfolgt das Ziel, diese **Legacy-Hardware auch in Zukunft sinnvoll weiterzunutzen** – mit einem:

- **sicheren** (speichersicheres Rust, minimale Angriffsfläche),
- **super schlanken** (kein aufgeblähter Stack, direkter Boot per UEFI),
- **offenen** (Public Open-Source-Projekt)

Betriebssystem von Grund auf.

### Warum jetzt? Die Rolle von AI

Ein vollständiges Betriebssystem samt UEFI-Bootloader, Speicherverwaltung, Interrupt-Handling, USB-/AHCI-/Intel-HDA-Treibern, FAT32-Dateisystem, eigenem Terminalemulator mit Nerd-Font-Rendering und Shell aus dem Nichts zu entwickeln, war für Einzelpersonen oder kleine Community-Teams früher kaum zu stemmen. **Ein Projekt dieser Tiefe und Breite zu produzieren, ist erst durch AI-gestützte Entwicklung überhaupt realistisch möglich geworden.** ϜerrumΩΣ versteht sich bewusst als offenes Experiment und Beweisstück dafür, was Mensch + AI im Low-Level-Systems-Engineering heute erreichen können.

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

ϜerrumΩΣ **beginnt mit dem MacBook Pro A1278** als primärem Entwicklungs- und Referenzgerät. Die Architektur ist jedoch darauf ausgelegt, das System schrittweise auf weitere Legacy-MacBooks auszudehnen:

| Modell | Baureihe | Status | Hinweise |
|---|---|---|---|
| **A1278** | MacBook Pro 13" Unibody (bevorzugt 2011/2012, `MacBookPro8,1` / `9,2`) | **Start-Target (v1.0)** | Intel HD 3000/4000, 64-Bit-EFI, SATA/AHCI, EHCI/USB |
| **A1425** | MacBook Pro 13" Retina (Late 2012 / Early 2013) | Geplant | Intel HD 4000, 64-Bit-EFI, Retina-Framebuffer |
| **A1502** | MacBook Pro 13" Retina (Late 2013 – Early 2015) | Geplant | Intel Iris 5100/6100, 64-Bit-EFI, PCIe-SSD |
| **A1708** | MacBook Pro 13" Non-Touch Bar (2016/2017) | Geplant | Intel Iris 540/640, 64-Bit-EFI, NVMe, USB-C |
| **A1181** | MacBook 13" Polycarbonate (2006–2009) | Evtl. / Experimentell | Ältere Plattform, teils 32-Bit-EFI – deutlicher Zusatzaufwand |

Details zur Hardware-Strategie findest du in [`docs/hardware-targets.md`](docs/hardware-targets.md).

> **Sicherheitshinweis:** Beim Testen auf echter Hardware ausschließlich auf **eigene Test-Medien** (USB-Stick oder dedizierte Testpartition) schreiben – das produktive macOS-Volume bleibt unangetastet.

---

## Milestones (Roadmap bis v1.0)

Der Entwicklungsplan umfasst **14 Sprints à 3 Wochen** (~42 Wochen bei Teilzeit). Die vollständigen Sprint-Checklisten, Risiken und Arbeitsregeln stehen in [`docs/roadmap.md`](docs/roadmap.md).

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
| **M9** | Verzeichnisinhalt einer FAT-Partition wird angezeigt | 9 |
| **M10** | Sinuston über Intel HDA hörbar | 10 |
| **M11** | Boot-Sound (WAV) beim Start | 11 |
| **M12** | Terminalemulator mit Font-Rendering läuft | 12 |
| **M13** | Nerd-Font-Terminal mit Farben und Shell-Prompt | 13 |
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
├── assets/
│   └── bootscreen.gif         # Designter ϜerrumΩΣ-Bootscreen
├── crates/
│   ├── boot/                  # UEFI-Bootloader (ferrum-boot, x86_64-unknown-uefi)
│   ├── common/                # Gemeinsame no_std-Typen & BootInfo-Schnittstelle
│   └── kernel/                # Bare-Metal-Kernel (ferrum-kernel)
│       └── src/
│           ├── arch/          # GDT, IDT, Exceptions, ACPI, APIC, Timer
│           ├── audio/         # PCM-Streaming & WAV-Boot-Sound
│           ├── drivers/       # PCI, USB/EHCI/HID, AHCI, Intel HDA
│           ├── fs/            # Block-Device-Trait, GPT, FAT32
│           ├── graphics/      # Framebuffer, Splash, Bitmap-Font
│           ├── mm/            # Frame-Allocator, Paging, Heap
│           ├── shell/         # Eingebaute Shell (uutils-orientiert)
│           └── terminal/      # TTF/Nerd-Font-Rendering, VTE, Scrollback
├── docs/
│   ├── architecture.md        # Architektur-Überblick & Boot-Ablauf
│   ├── hardware-targets.md    # Zielgeräte-Matrix (A1278 … A1181)
│   └── roadmap.md             # Vollständiger Sprint- und Risikoplan
├── scripts/
│   ├── make-usb-img.sh        # Erstellt bootfähige GPT/FAT32-USB-Images
│   └── run-qemu.sh            # QEMU + OVMF Start-Skript
├── .github/                   # CI-/Release-Workflows & Issue-Templates
├── Cargo.toml                 # Cargo-Workspace
├── Makefile                   # Build-, Test- und QEMU-Befehle
└── rust-toolchain.toml        # Rust nightly + rust-src + x86_64-unknown-uefi
```

---

## Fertiges Image herunterladen

Auf GitHub wird bei jedem Push auf `main` automatisch ein fertiges, geprüftes 64-MiB-GPT/FAT32-USB-Image (`ferrumos-a1278.img`) unter dem Release **`latest`** bereitgestellt:

- **Direkt-Download (A1278):** [`ferrumos-a1278.img`](https://github.com/stefc/ferrum/releases/latest/download/ferrumos-a1278.img)
- **Alle Releases & Prüfsummen (`SHA256SUMS.txt`):** [GitHub Releases](https://github.com/stefc/ferrum/releases)

> **Achtung:** Alle Daten auf dem gewählten USB-Stick (`/dev/sdX`) werden überschrieben! Gerät vorher z. B. mit `lsblk` prüfen und niemals das interne macOS-Volume auswählen.

```bash
# Optional: Prüfsumme prüfen (im Verzeichnis mit SHA256SUMS.txt)
sha256sum -c SHA256SUMS.txt

# Fertiges Image auf USB-Stick schreiben (Linux)
sudo dd if=ferrumos-a1278.img of=/dev/sdX bs=4M status=progress conv=fsync
```

Danach den Stick in das MacBook Pro **A1278** einstecken und beim Einschalten die **Option**-Taste (`Alt`) gedrückt halten.

---

## Schnellstart (Entwicklungsumgebung)

### Voraussetzungen

- [Rust](https://rustup.rs/) (`nightly` inkl. `rust-src` und Target `x86_64-unknown-uefi` – über `rust-toolchain.toml` definiert)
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

Alle gepackten Kernel-Images (`kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`) werden beim Bauen durch `scripts/pack-kernel.py` im `FRLZ4K v2`-Format mit **Ed25519 (RFC 8032)** signiert und beim Booten in `ferrum-boot` vor dem Entpacken strikt geprüft.

Da `scripts/pack-kernel.py`, `crates/common/build.rs` und die GitHub-Workflows den 32-Byte-Seed (Private Key) bzw. den 32-Byte-Public-Key als **64 Hex-Zeichen** erwarten (nicht direkt im OpenSSH-PEM-Format), wird ein mit OpenSSH erzeugtes Schlüsselpaar in zwei kurzen Schritten in Hex-Form extrahiert.

### 1. Neues Schlüsselpaar mit OpenSSH erzeugen

```bash
umask 077
ssh-keygen -t ed25519 -N "" -C "ferrum-kernel-signing" -f /tmp/ferrum-kernel-signing
```

> **Hinweis:** `-N ""` (ohne Passphrase) ist notwendig, damit der 32-Byte-Ed25519-Seed im nächsten Schritt direkt aus dem unverschlüsselten OpenSSH-Container ausgelesen werden kann. Die temporären OpenSSH-Dateien anschließend wieder löschen.

### 2. Private Key (Seed) und Public Key als 64 Hex-Zeichen extrahieren

Das folgende Python-3-Kommando (nur Standardbibliothek) liest Private- und Public-Key aus `/tmp/ferrum-kernel-signing`, schreibt sie nach `target/dev-keys/kernel-signing.key` (`0600`) bzw. `config/kernel-signing.pub` und verifiziert das Paar über `scripts/gen-dev-signing-key.py`:

```bash
python3 - <<'PY'
import base64, os, struct

key_path = "/tmp/ferrum-kernel-signing"
lines = [l.strip() for l in open(key_path) if not l.startswith("-----")]
blob = base64.b64decode("".join(lines))
assert blob.startswith(b"openssh-key-v1\0"), "Kein OpenSSH-Key"
pos = len(b"openssh-key-v1\0")

def read_str(buf, p):
    n = struct.unpack_from(">I", buf, p)[0]
    return buf[p + 4 : p + 4 + n], p + 4 + n

cipher, pos = read_str(blob, pos)
kdf, pos = read_str(blob, pos)
_, pos = read_str(blob, pos)
assert cipher == b"none" and kdf == b"none", "Schlüssel darf keine Passphrase haben (-N '')"
pos += 4  # Anzahl Schlüssel
_, pos = read_str(blob, pos)       # Public-Blob überspringen
priv_blob, _ = read_str(blob, pos) # Private-Blob

c1, c2 = struct.unpack_from(">II", priv_blob, 0)
assert c1 == c2
p = 8
ktype, p = read_str(priv_blob, p)
assert ktype == b"ssh-ed25519", f"Unerwarteter Typ: {ktype!r}"
pub, p = read_str(priv_blob, p)
priv64, _ = read_str(priv_blob, p)
seed = priv64[:32]
assert len(seed) == 32 and priv64[32:] == pub

os.makedirs("target/dev-keys", exist_ok=True)
fd = os.open("target/dev-keys/kernel-signing.key", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as fh:
    fh.write(seed.hex() + "\n")
with open("config/kernel-signing.pub", "w") as fh:
    fh.write(pub.hex() + "\n")

print("PRIV (64 Hex -> Secret FERRUM_SIGNING_KEY):", seed.hex())
print("PUB  (64 Hex -> config/kernel-signing.pub):", pub.hex())
PY

# Gegenprüfung: Abgeleiteter Public Key muss exakt zu config/kernel-signing.pub passen
diff -u <(python3 scripts/gen-dev-signing-key.py --derive-pub target/dev-keys/kernel-signing.key) config/kernel-signing.pub

# Temporäre OpenSSH-Dateien entfernen
rm -f /tmp/ferrum-kernel-signing /tmp/ferrum-kernel-signing.pub
```

### 3. Wo Private Key (`priv`) und Public Key (`pub`) eingetragen werden

| Schlüssel | Zielort | Format | Hinweise |
|---|---|---|---|
| **Public Key (`pub`)** | [`config/kernel-signing.pub`](config/kernel-signing.pub) (im Git-Repo) | 1 Zeile, **64 Hex-Zeichen** | Wird eingecheckt und von `crates/common/build.rs` als `EMBEDDED_KERNEL_SIGNING_PUBKEY` fest in `ferrum-boot` eingebettet. Optional lokal per Umgebungsvariable `FERRUM_SIGNING_PUBKEY=<pfad>` überschreibbar. |
| **Private Key (`priv`) – GitHub CI / Releases** | GitHub Repository-Secret **`FERRUM_SIGNING_KEY`** (*Settings → Secrets and variables → Actions*) | **64 Hex-Zeichen** (der 32-Byte-Seed, **nicht** die OpenSSH-PEM-Datei) | `.github/workflows/ci.yml` und `.github/workflows/release.yml` prüfen automatisch, ob der daraus abgeleitete Public Key mit `config/kernel-signing.pub` übereinstimmt. |
| **Private Key (`priv`) – lokale Builds** | Lokale Datei außerhalb von Git mit `chmod 600` (z. B. `target/dev-keys/kernel-signing.key` oder `~/.config/ferrum/kernel-signing.key`) | 1 Zeile, **64 Hex-Zeichen** (oder 32 Bytes raw) | **Niemals ins Git-Repo committen** (`*.key`, `*.pem`, `config/*.key` und `target/dev-keys/` sind in `.gitignore` gesperrt). Übergabe beim Bauen über die Umgebungsvariable `FERRUM_SIGNING_KEY`. |

#### Lokalen Release-Build mit eigenem Schlüssel ausführen

```bash
FERRUM_SIGNING_KEY=target/dev-keys/kernel-signing.key \
FERRUM_SIGNING_PUBKEY=config/kernel-signing.pub \
make esp-release
```

> **Hinweis für lokale Entwicklung ohne eigenen Release-Key:** Wenn du nur lokal entwickelst und `FERRUM_SIGNING_KEY` nicht setzt, lege einmalig ein lokales Dev-Schlüsselpaar mit `python3 scripts/gen-dev-signing-key.py --ensure target/dev-keys/kernel-signing` an. `crates/common/build.rs` und `scripts/pack-kernel.py` verwenden dann konsistent dieses lokale Paar.

---

## NVRAM-Konfiguration unter macOS

ϜerrumΩΣ speichert seine kompakte **5-Byte-Konfiguration** gemäß [`docs/NVRAM_SPEC.md`](docs/NVRAM_SPEC.md) unter der privaten Vendor-GUID `a4197816-64ad-4d16-b3aa-c177894e8021`:

| Variable | Größe | Inhalt |
|---|---|---|
| `BootConfig` | 1 Byte | Bits `6..7`: Chime (`0`=Aus, `1`=`D.T.`/AC/DC, `2`/`3`=Reserve); Bits `0..5`: logarithmische Bootdauer (`0`=unbekannt) |
| `ChimeVolume` | 1 Byte | Bit `7`: Mute; Bits `0..6`: Lautstärke `0..127` (Default `%40` = `64/127`) |
| `GeoPosition` | 3 Bytes | H3-Resolution-6-Zelle (Little-Endian, z. B. für Sonnenaufgang/-untergang in UTC; `%00%00%00`=unbekannt) |

> **Hinweis:** Der Bootloader liest ausschließlich `BootConfig` und `ChimeVolume` (nur lesend). `GeoPosition` wird erst im Kernel ausgewertet.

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

> **Tipp:** Beim Ändern der Chime-Auswahl unter macOS werden die unteren 6 Timing-Bits von `BootConfig` überschrieben, sofern man sie nicht übernimmt – ϜerrumΩΣ lernt die Bootdauer dann beim nächsten Start automatisch neu.

---

## Mitwirken

ϜerrumΩΣ ist ein öffentliches Open-Source-Projekt – Beiträge, Hardware-Tests (insbesondere auf A1278 und den geplanten Zielgeräten), Bug-Reports und Ideen sind herzlich willkommen!

Bitte lies vor dem ersten Pull Request [`CONTRIBUTING.md`](CONTRIBUTING.md) und den [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

---

## Lizenz

ϜerrumΩΣ steht wahlweise unter der [MIT-Lizenz](LICENSE-MIT) oder der [Apache-Lizenz 2.0](LICENSE-APACHE) (`MIT OR Apache-2.0`).
