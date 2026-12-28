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
├── assets/                          # Bootscreen-GIF, Volume-Icon (ferrum.png), Diagramme & FGF-Showcase
├── config/
│   ├── cities.yml                   # Städte-/Zeitzonen- & H3-Koordinatenliste
│   └── kernel-signing.pub           # Eingebetteter Ed25519-Public-Key für FRLZ4K-v2-Kernel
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
│   ├── pack-kernel.py               # LZ4-Kernel-Packer & Ed25519-Signierung (FRLZ4K v1/v2)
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

Auf GitHub wird für jedes Release automatisch ein fertiges, geprüftes 64-MiB-GPT/FAT32-Universal-USB-Image (`ferrumos.img` mit Dual-EFI und Kernels für `A1181`, `A1278`, `A1425`, `A1502`) unter dem Release **`latest`** bereitgestellt:

- **Direkt-Download (Universal):** [`ferrumos.img`](https://github.com/stefc/ferrum/releases/latest/download/ferrumos.img)
- **Alle Releases & Prüfsummen (`SHA256SUMS.txt`):** [GitHub Releases](https://github.com/stefc/ferrum/releases)

> **Achtung:** Alle Daten auf dem gewählten USB-Stick (`/dev/sdX`) werden überschrieben! Gerät vorher z. B. mit `lsblk` prüfen und niemals das interne macOS-Volume auswählen.

```bash
# Optional: Prüfsumme prüfen (im Verzeichnis mit SHA256SUMS.txt)
sha256sum -c SHA256SUMS.txt

# Fertiges Image auf USB-Stick schreiben (Linux)
sudo dd if=ferrumos.img of=/dev/sdX bs=4M status=progress conv=fsync
```

Danach den Stick in das Ziel-MacBook (`A1181`, `A1278`, `A1425` oder `A1502`) einstecken und beim Einschalten die **Option**-Taste (`Alt`) gedrückt halten.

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

## Setup Dev (MacBook Neo)

Entwicklungsrechner ist ein ARM-Mac (MacBook Neo, A18 Pro). FerrumOS selbst läuft nur auf x86_64 und wird hier ausschließlich per QEMU/OVMF getestet. Damit der Antigravity-Agent `git`- und `gh`-Funktionen (Branches, Commits, PRs, Issues, Releases) als MCP-Tools nutzen kann, sind folgende Schritte nötig:

### 1. Werkzeuge installieren und anmelden

```zsh
brew install git gh uv github-mcp-server qemu

# GitHub anmelden (Scopes: repo, read:org, workflow)
gh auth login --scopes repo,read:org,workflow
gh auth status

rustup toolchain install nightly --component  rustfmt --target x86_64-unknown-uefi
```

- `github-mcp-server` (offizieller GitHub-MCP-Server) deckt die `gh`-Funktionen ab: Issues, Pull Requests, Actions, Releases.
- `mcp-server-git` (Python, wird über `uvx` aus `uv` gestartet) deckt lokale `git`-Operationen ab: Status, Diff, Add, Commit, Branch, Checkout, Log.

### 2. MCP-Server in `~/.gemini/config/mcp_config.json` eintragen

Die Datei gilt global für alle Sessions (bzw. in der App über **Plugins → MCP Servers → Copy Config File Path**). Existiert sie schon, nur die beiden Einträge unter `mcpServers` ergänzen. Komplette Datei:

```json
{
  "mcpServers": {
    "github": {
      "command": "/bin/sh",
      "args": [
        "-c",
        "GITHUB_PERSONAL_ACCESS_TOKEN=$(/opt/homebrew/bin/gh auth token) exec /opt/homebrew/bin/github-mcp-server stdio"
      ]
    },
    "git": {
      "command": "/opt/homebrew/bin/uvx",
      "args": [
        "mcp-server-git",
        "--repository",
        "~/Projects/stefc/ferrum"
      ]
    }
  }
}
```

| Feld | Bedeutung |
| --- | --- |
| `github` → `command`/`args` | Startet den GitHub-MCP-Server per Stdio. Der Token kommt zur Laufzeit aus `gh auth token` und steht **nicht** im Klartext in der Datei (kein `env`-Block mit `ghp_…`). |
| `git` → `--repository` | Absoluter Pfad des lokalen Klons. Wirkt als Sicherheitsgrenze: der Server arbeitet nur in diesem einen Repository. |
| Absolute Pfade `/opt/homebrew/bin/…` | Apple Silicon (Homebrew-Präfix). GUI-Apps und IDEs haben oft einen eingeschränkten `PATH` und finden `gh`/`uvx` sonst nicht. Den Pfad prüfen mit `which gh github-mcp-server uvx`. |

- `/ABSOLUTER/PFAD/ZU/ferrum` durch den lokalen Klon ersetzen (keine Benutzerpfade ins Repo committen; die Datei liegt außerhalb des Repos).
- JSON-Syntax vor dem Neustart prüfen: `python3 -m json.tool ~/.gemini/config/mcp_config.json`.
- Alternative ohne `gh auth token`: Fine-grained Personal Access Token als `"env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "…" }` eintragen und `command` direkt auf `github-mcp-server` mit `args: ["stdio"]` setzen. Dann liegt der Token im Klartext in der Datei und gehört niemals ins Repo.

### 3. Prüfen

- Antigravity CLI: `/mcp` ausführen, Server `github` und `git` müssen als verbunden erscheinen (bei Bedarf dort neu starten). Danach eine neue Session beginnen, damit die Tools im Toolset auftauchen.
- Antigravity App: **Plugins → Installed → MCP Servers**; IDE: **… → MCP Servers**.

> [!NOTE]
> Die Agent-Sandbox blockiert Schreibzugriffe auf `.git` (`index.lock`) und Netzwerkzugriff. Schreibende `git`-/`gh`-Befehle brauchen deshalb Freigabe außerhalb der Sandbox; MCP-Server laufen als eigener Prozess und sind davon nicht betroffen. Pushes und Releases weiterhin nur nach ausdrücklicher Anweisung ausführen (vgl. `ferrum-release-workflow`).

### 4. Bauen und in QEMU starten (macOS/ARM)

```bash
brew install qemu bash
rustup toolchain install nightly --component rust-src rustfmt clippy --target x86_64-unknown-uefi

# Ziel A1278 (Ivy Bridge, AVX), 2560x1600 per EDID, Vollbild
PATH=/opt/homebrew/bin:$PATH QEMU_CPU=IvyBridge QEMU_RES=2560x1600 QEMU_FULLSCREEN=1 make run

# Ziel A1181 (Core 2 Duo, ohne AVX/SSE4.1, EHCI+OHCI statt xHCI)
PATH=/opt/homebrew/bin:$PATH QEMU_TARGET=a1181 QEMU_USB_KBD_BUS=ehci-hub make run
```

| Variable | Wirkung |
| --- | --- |
| `QEMU_TARGET` | `a1278` (Standard), `a1181`, `a1502`: SMBIOS-Modell, CPU und Speicher-/USB-Topologie |
| `QEMU_CPU` | CPU-Modell unter TCG (auf ARM kein KVM); `a1181` erzwingt `core2duo` |
| `QEMU_RES` | `BxH`: Wunschauflösung per EDID (`-vga none -device VGA,edid=on,…`), von OVMF als GOP-Modus übernommen |
| `QEMU_FULLSCREEN=1` | Vollbild (`-display cocoa,full-screen=on,zoom-to-fit=on`); im laufenden Fenster `Ctrl+Alt+F` |
| `QEMU_EXTRA_ARGS` | beliebige weitere QEMU-Argumente, z. B. `-display none -monitor unix:/tmp/q.sock,server,nowait` |
| `QEMU_NVRAM_BLANK=1` | legt eine leere OVMF-Vars-Datei an (Standard aus, siehe Hinweis) |

- `scripts/run-qemu.sh` findet Homebrew-OVMF (`/opt/homebrew/share/qemu/edk2-x86_64-code.fd`) selbst. Homebrew liefert **keine** `OVMF_VARS`-Vorlage; ohne sie ist der NVRAM nicht persistent (Bootzeit, Chime-Lautstärke, Geo-Position gehen zwischen Läufen verloren).
- Die Emulation ist langsam (Bootzeit im Screenshot-Test ca. 5–11 s im Gast, Start bis Shell < 1 min). Ein schwarzer Bildschirm mit „Guest has not initialized the display (yet)“ bedeutet meist, dass OVMF noch startet.
- QEMU bildet weder Nvidia MCP79 noch Realtek-HDA noch den 32-Bit-EFI-Pfad (`BOOTIA32.EFI`) des A1181 nach. Das bleibt der echten Hardware (`FERRUMOS`-USB-Stick) vorbehalten.

---

## Kernel-Signierung (Ed25519-Schlüsselpaar mit OpenSSH)

Alle gepackten Kernel-Images (`kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`) werden in Dev/CI standardmäßig als unsignierte `FRLZ4K v1`-Container gebaut und in Release-Builds (`REQUIRE_SIGNED=1` / `.github/workflows/release.yml`) durch `scripts/pack-kernel.py` im `FRLZ4K v2`-Format mit **Ed25519 (RFC 8032)** signiert sowie beim Booten in `ferrum-boot` (`--features require-signed-kernel`) vor dem Entpacken strikt geprüft.

Da `scripts/pack-kernel.py`, `crates/common/build.rs` und die GitHub-Workflows den 32-Byte-Seed (Private Key) bzw. den 32-Byte-Public-Key als **64 Hex-Zeichen** erwarten (nicht direkt im OpenSSH-PEM-Format), wird ein mit OpenSSH erzeugtes Schlüsselpaar in zwei kurzen Schritten in Hex-Form extrahiert.

### 1. Neues Schlüsselpaar mit OpenSSH erzeugen

```bash
umask 077
KEY_FILE="/tmp/ferrum-kernel-signing"
ssh-keygen -t ed25519 -f "$KEY_FILE" -N "" -C "ferrum-kernel-signing"
```

> **Wichtig:** Bei `ssh-keygen` **immer** explizit einen eigenen Dateinamen per `-f <dateiname>` angeben (z. B. `-f /tmp/ferrum-kernel-signing`), damit kein bestehender Standard-SSH-Schlüssel (`~/.ssh/id_ed25519`) überschrieben wird. `-N ""` (ohne Passphrase) ist notwendig, damit der 32-Byte-Ed25519-Seed im nächsten Schritt direkt aus dem unverschlüsselten OpenSSH-Container ausgelesen werden kann. Die temporären OpenSSH-Dateien anschließend wieder löschen.

### 2. Private Key (Seed) und Public Key als 64 Hex-Zeichen extrahieren

Das Hilfsskript [`scripts/extract-openssh-signing-key.py`](scripts/extract-openssh-signing-key.py) (nur Python-3-Standardbibliothek) liest Private- und Public-Key aus `"$KEY_FILE"`, schreibt sie nach `target/dev-keys/kernel-signing.key` (`0600`) bzw. `config/kernel-signing.pub` und lässt sich anschließend gegen `scripts/gen-dev-signing-key.py` gegenprüfen:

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

> **Hinweis für lokale Entwicklung ohne eigenen Release-Key:** Im Standard-Dev-/CI-Build (`make esp-release` ohne `FERRUM_SIGNING_KEY`) wird deterministisch das unsignierte `FRLZ4K v1`-Format erzeugt — ganz ohne privaten Schlüssel. Nur Release-Builds (`REQUIRE_SIGNED=1`) erzwingen Ed25519-signierte `FRLZ4K v2`-Kernel.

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

## Agenten-Skills & Entwicklungs-Workflow

Die vier Workspace-Skills unter `.agents/skills/` bilden den gesamten FerrumOS-Milestone-Lebenszyklus ab: von der Planung und Hardware-Vorprüfung (`ferrum-milestone-kickoff`) über die 1-Loop-Treiberentwicklung (`ferrum-hardware-bringup`) bis zum verifizierten Abschluss mit Abschlussbericht und Top-5-Tech-Debt-Audit (`ferrum-milestone-closeout`). Den Abschluss bildet `ferrum-release-workflow` für Merge nach `main`, signierten CI-Release-Build, QEMU-Screenshot, USB-Stick-Sync sowie den Versions- und Icon-Bump für den nächsten Milestone auf `dev`.

| Skill | Pfad | Zweck |
|---|---|---|
| **`ferrum-milestone-kickoff`** | [`.agents/skills/ferrum-milestone-kickoff/SKILL.md`](.agents/skills/ferrum-milestone-kickoff/SKILL.md) | Prüft `dev`-Stand, `docs/roadmap.md`, `docs/backlog-plan.md` und `<MODELL>-hardware.txt`, erstellt den Phasenplan `docs/planning/M<N>.md` inkl. QEMU-Topologie und holt vor dem ersten Code die Freigabe ein. |
| **`ferrum-hardware-bringup`** | [`.agents/skills/ferrum-hardware-bringup/SKILL.md`](.agents/skills/ferrum-hardware-bringup/SKILL.md) | 1-Loop-Methodik für PCI/MMIO/DMA-Treiber: `AC64`/Cacheline- & `RW1C`-Checkliste, aktive QEMU-Geräte an jedem Controller, On-Screen-Flight-Recorder (First-Error-Freeze + 120-Zeichen-Zeile) und verifizierter `FERRUMOS`-USB-Deploy. |
| **`ferrum-milestone-closeout`** | [`.agents/skills/ferrum-milestone-closeout/SKILL.md`](.agents/skills/ferrum-milestone-closeout/SKILL.md) | Führt alle Qualitäts-, Stack-, ISA- und QEMU-Gates aus, erstellt `docs/milestone-<N>-abschlussbericht.md`, trägt die **Top 5 Tech Debts** in `docs/backlog-plan.md` ein, aktualisiert `docs/roadmap.md` und committet sauber auf `dev`. |
| **`ferrum-release-workflow`** | [`.agents/skills/ferrum-release-workflow/SKILL.md`](.agents/skills/ferrum-release-workflow/SKILL.md) | Erstellt und mergt den PR `dev` → `main`, triggert `release/vX.Y.Z`, verifiziert signierte `FRLZ4K v2`-Assets, pflegt Release-Notes + QEMU-Screenshot, synct den `FERRUMOS`-Stick und erhöht Version sowie Icon-Farbe auf `dev`. |

---

## Architektur-Einordnung: ϜerrumΩΣ im Vergleich zu Linux, macOS & Windows

Mit der in [`docs/PROCESS_IPC_SPEC.md`](docs/PROCESS_IPC_SPEC.md) spezifizierten zweiphasigen Microkernel-Architektur (`Phase A` ab Milestone M11 für hardwarefreie Prozesse/Server, `Phase B` nach `v1.0` für Ring-3-Bus-/DMA-Treiber) steht ϜerrumΩΣ näher an modernen 3.-Generations-Microkerneln wie **QNX Neutrino**, **seL4**, **Oxide Hubris** und **Fuchsia (Zircon)** als an den historisch gewachsenen Kernel-Designs der 1980er und 1990er Jahre:

| Dimension | Linux (`v6.x`) | macOS (`XNU`) | Windows (`NT`) | **ϜerrumΩΣ (Zielausbau `Phase A + B`)** |
|---|---|---|---|---|
| **Kernel-Typ** | Monolith (+ Module) | Hybrid (`Mach` + `BSD` + `IOKit` in Ring 0, neue Treiber via `DriverKit` in Ring 3) | Hybrid (`ntoskrnl` + `win32k`/FS/Net/Treiber meist in Ring 0, teils `UMDF`) | **Echter 3.-Gen.-Microkernel** (nur Scheduling, MMU, IRQ, IPC & ELF-Verify in Ring 0) |
| **Ring-0-Größe (RAM)** | `~15 – 80+ MiB` | `~30 – 60+ MiB` | `~20 – 70+ MiB` | **`~135 KiB`** *(`< 100 KiB` LZ4-gepackt, passt komplett in den L2-Cache)* |
| **Sprache & Memory-Safety** | C (Rust punktuell für neue Treiber) | C / C++ (`IOKit`) | C / C++ (Rust punktuell in `win32k`/Treibern) | **100 % Rust `#![no_std]`**, `#![forbid(unsafe_code)]` in Verifier/Parsern/Krypto |
| **Rechte-Modell** | UID / Pfade (*Ambient Authority* + `seccomp` nachträglich) | UID / Mach-Ports + `Seatbelt`-Sandbox | ACLs / Handles / Tokens | **Reine Capabilities** (`HandleTable`, *0 Ambient Authority*) |
| **Prozess-Start** | `fork` + `execve` + `ld.so` (`~300–2.000 µs`) | `posix_spawn` + `dyld` (`~500–3.000 µs`) | `NtCreateUserProcess` + DLL-Init (`~2.000–10.000 µs`) | **`< 40 µs` kalt** (`VerifiedElf`), **`< 3 µs` warm** (`Parked`-Pool) |
| **Treiber-/FS-Crash** | Kernel Oops / Panic | Kernel Panic (außer `DriverKit`-Dexts) | BSOD (außer `UMDF`) | **`Faulted` → `PeerDead` → Supervisor-Restart** in Millisekunden |

### Wo ϜerrumΩΣ architektonisch im Vorteil ist

1. **Vermeidet den historischen `Mach`-Engpass von macOS:** Apple musste `BSD`, Dateisysteme, Netzwerk und `IOKit` bei `XNU` wieder in Ring 0 zurückholen, weil klassisches Mach-IPC pro Nachricht Kernel-Heap und teure Page-Table-/Copy-on-Write-Operationen benötigte (`> 5–10 µs`). ϜerrumΩΣ überträgt `40 Bytes` direkt in CPU-Registern mit Direct Time-Slice-Handoff und `PCID` (`< 1 µs`, `0 B` Kernel-Heap), nutzt Single-Copy-Leases über die Direct Physical Map und bindet Bulk-Streams über lockfreie `SharedMem`-Ringbuffer + `O(1)`-Pulses an.
2. **Minimale Trusted Computing Base (TCB):** Historisch entstehen rund 70 % aller kritischen Kernel-CVEs großer Betriebssysteme durch C/C++-Speicherfehler in Ring-0-Treibern, Dateisystemen oder Grafik-/Font-Parsern. Im Zielausbau von ϜerrumΩΣ laufen Fonts, Compositor, `FAT32`/`exFAT`, USB und Storage isoliert in Ring 3 – während der `~135-KiB`-Kern durchgängig in Rust mit `W^X` (`rwx_pages == 0`), `overflow-checks = true` und `16-KiB`-Stack-Guards gehärtet ist.
3. **Echtzeit- & Latenz-Disziplin:** Zero-SIMD-IRQ-Stubs, Priority Inheritance entlang synchroner IPC-Ketten, `< 3 µs` Warm-Rebirth aus dem `Parked`-Pool und eine Bootzeit im `< 2-s`-Zielkorridor bis zur interaktiven `120-Hz`-Konsole.
4. **Kein historischer POSIX-/Win32-Ballast:** Kein `fork()`-Copy-on-Write-Churn vor `exec()`, kein Dynamic-Linker-Overhead, kein `/proc`-Textparsing.

### Ehrliche Grenzen: Wo Linux, macOS & Windows in einer anderen Liga spielen

1. **Virtuelles Speichermanagement:** Demand Paging, Copy-on-Write, RAM-Kompression, Swapping auf SSD und globale Unified Page Caches erlauben auf den großen Systemen starkes Memory-Overcommit – ϜerrumΩΣ setzt bewusst auf explizite, deterministische physische RAM-Zuteilung.
2. **ACPI-AML-Interpreter & tiefes Laptop-Power-Management:** Vollständige AML-Bytecode-Ausführung (`ACPICA`), feingranulare `C-States`/`SpeedStep`/`HWP`, aktive Lüfter-/Thermal-Regelung und `ACPI S3` Suspend-to-RAM (Deckel-Standby) sorgen unter macOS/Linux/Windows aktuell noch für deutlich längere Akkulaufzeiten.
3. **Massives SMP & NUMA:** Lockless-`RCU`-Pfadstrukturen und komplexe Multi-Socket-Scheduler skalieren dort auf hunderte Kerne, während ϜerrumΩΣ gezielt auf minimale Latenz für die `2–4` Kerne der unterstützten Intel-MacBooks (`A1181`–`A1708`) optimiert ist.
4. **Hardware-Breite, 3D-GPU-Stacks & Ökosystem:** `Metal`/`DirectX 12`/`Vulkan`, tausende Gerätetreiber sowie Binärkompatibilität zu Millionen bestehenden POSIX-/Win32-Anwendungen.

### Gesamturteil

Als universeller Desktop- oder Server-Ersatz will und kann ϜerrumΩΣ nicht mit Jahrzehnten an Treiber- und Ökosystem-Arbeit konkurrieren. **Als fokussierter, hardwarenaher Rust-Microkernel für eine klar definierte MacBook-Plattform ist die Architektur jedoch hervorragend aufgestellt:** Sie vereint von Tag 1 an genau jene Prinzipien – winziger, auditierbarer Ring-0-Kern (`< 150 KiB`), strikte Capability-Isolation, `< 1 µs` Register-IPC und `< 3 µs` Warm-Spawning –, die etablierte Systeme heute über `DriverKit`, `UMDF` oder punktuelle Rust-Module erst nachträglich einführen. Welche Baustellen nach `v1.0` (insbesondere `Phase B` und Laptop-Power-Management) gezielt nachgezogen werden, ist im Ausblick von [`docs/roadmap.md`](docs/roadmap.md) festgehalten.

---

## Mitwirken

ϜerrumΩΣ ist ein öffentliches Open-Source-Projekt – Beiträge, Hardware-Tests (insbesondere auf A1278 und den geplanten Zielgeräten), Bug-Reports und Ideen sind herzlich willkommen!

Bitte lies vor dem ersten Pull Request [`CONTRIBUTING.md`](CONTRIBUTING.md) und den [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

---

## Lizenz

ϜerrumΩΣ steht wahlweise unter der [MIT-Lizenz](LICENSE-MIT) oder der [Apache-Lizenz 2.0](LICENSE-APACHE) (`MIT OR Apache-2.0`).
