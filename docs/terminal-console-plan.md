# Plan Kernel-Terminal-Konsole („Forge Glass“): Rex-TTY-Backend, 3-Plane-GPU-Pipeline (`ferrum-hal-gpu`) & Tageszeit-3D-Acryl-Typografie (`ferrum-kernel` / M3 bis M14)

**Kontext (vgl. [`docs/roadmap.md`](roadmap.md), [`docs/milestone-3-plan.md`](milestone-3-plan.md), [`docs/hal-audio-plan.md`](hal-audio-plan.md) & [`docs/grafik-optimierung-plan.md`](grafik-optimierung-plan.md)):**
In Milestone M3 (`v0.3.0`) laufen der modellspezifische ELF64-Handoff (`a1278`/`a1425`/`a1502`), `ExitBootServices()`, GDT/TSS (`IST1`)/IDT, der One-Shot-Audio-Handoff sowie die farbigen Exception-/Panic-Screens bereits vollständig. Nach Abschluss der Kernel-Bootstufen 7–15 und dem 1,5-s-Fade-Out (Phase B in [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)) verbleibt der Kernel aktuell im leeren Hintergrund-Loop (`tick_background_only`).

Dieser Plan schließt den offenen Punkt aus Sprint 3 (**Schrift-Rendering, Kernel-Logger und frühe Terminal-Konsole**) als direkt bis Milestone M14 (`v1.0`) tragfähiges Fundament mit **vier ineinandergreifenden Kernkonzepten** ab:

1. **Rex-inspiriertes TTY-Backend (`crates/kernel/src/tty/`):** Nach dem Vorbild von [Superlogical Rex](https://www.superlogical.com/rex) laufen alle echten Aktionen (Zeilendisziplin, VT/ANSI/OSC-Parser, Scrollback, Diagnose-/Shell-Ausführung, Kernel-Logging und strukturelles Pane-Multiplexing) in einem persistenten, UI-unabhängigen **TTY-Session-Server**. Die sichtbare Konsole ist lediglich ein angekoppelter **visueller Client** (`ForgeConsoleClient`) neben `SerialTtyClient` (`COM1`) und einer Headless-Test-API.
2. **Hardware-3-Plane-Display-Architektur in `ferrum-hal-gpu` (`Primary` + `Sprite/Overlay` + `Cursor`):** Statt Hintergrund, Fenster und Cursor destruktiv in einen einzigen flachen Puffer zu malen, nutzt `ferrum-hal-gpu` die drei Hardware-Display-Planes der **Intel HD Graphics 4000 (`8086:0166`, Ivy Bridge Gen7)** im **MacBook Pro A1278 (`MacBookPro9,2`)**:
   - **`Primary Plane` (`Z = 0`, `DSPA*`):** Trägt exklusiv die lebende Hintergrund-Welt (Radialverlauf, geätzte PCB-Bahnen, Energie-Swirls & Rost-Funken).
   - **`Sprite / Overlay Plane` (`Z = 1`, `SPRA*`):** Trägt das schwebende „Forge Glass“-Konsolenfenster (Smoked-Obsidian-Papierglas, **breiter `~11,5 px` rosttexturierter Schmiedeeisen-Kupfer-Rahmen** mit **Apples $G^2$-stetigen Continuous-Curvature-Außenecken wie beim Mac mini**, Header mit **Apple-„Liquid Glass“-Status-Widgets**, Split-Cards, **adminfreundliche ~15 pt Schrift (`12×26 px` Zellen)** & Footer) und gleitet beim Start **physikalisch vom oberen Bildschirmrand herab, schwingt träge ein kleines Stück über die Mitte hinaus und rastet wie von einem Neodym-Magneten eingefangen satt in der Zielposition ein** – rein über Hardware-Plane-Register (`SPRLINOFF_A`/`SPRPOS_A`/`SPRSURF_A`) mit **0 Fenster-Re-Renders**!
   - **`Cursor Plane` (`Z = 2`, `CURA*`):** Trägt im Normalbetrieb als unabhängige `64×64`-/`128×128`-`ARGB8888`-Hardware-Plane den atmenden **„Ember Glow“ Kupfer-Glut-Cursor** (`O(1)`-Positionsupdate ohne Fenster-Redraw!). **Im Exception-/Panic-Fall** wird `SPRCTL_A` komplett deaktiviert (nur `Primary` + `Cursor` aktiv), und die **`Cursor Plane` morpht im `256×256`-`ARGB8888`-Modus zur farbig getönten Fehler-Krabbe in der Bildschirmmitte**!
3. **Echte GPU-Render-Pipeline & 100 % QEMU-Entwicklungsfähigkeit:** Jedes UI-Element durchläuft eine vollständige GPU-Pipeline (**Vertex-Buffer → Vertex-Shader → Rasterizer → Textur-Sampler → Fragment-Shader → Blend-Unit → Plane-RenderTarget**). Für die Entwicklung ohne echte Hardware bildet `SoftGpuPipelineStrategy` (AVX-1.0/SSE2 Tile-GPU) sowohl alle Shader als auch den **3-Plane-Display-Scanout-Controller (`SoftwareDisplayPipeA`)** 1:1 in QEMU nach, ergänzt um einen trockenen **`Gen7BatchValidator`** für alle A1278-PRM-Register und Ring-Befehle.
4. **Senior-Admin-freundliche ~15 pt Typografie & Bold-exklusives 3D-Acrylfarben-Relief („Impasto“):** Die Konsole nutzt eine große, ermüdungsfrei lesbare **~15 pt Darstellung (`20,5 px` Em-Höhe, `12×26 px` Monospace-Zellen = `94×22` Raster auf `1280×800`; `24×52 px` auf Retina `2560×1600`)**. Regulärer Fließtext bleibt bewusst ruhig und flach wie gestochen scharfer Mattdruck, während **ausschließlich `BOLD`-Glyphen** über den **2-Kanal-GPU-Atlas (`RG8Unorm`: Coverage + Heightmap)** ein plastisches **3D-Acrylfarben-Relief** erhalten. Ein dynamisches **`LightingRig`** (CMOS-RTC `0x70`/`0x71`) führt tagsüber (`06:00–18:00`) eine imaginäre Sonne im Bogen von **links oben nach rechts unten** und schaltet abends/nachts (`18:30–05:30`) auf eine **fixe warmweiße Lichtquelle (`~2900 K`) von oben hinter dem Benutzer**.

---

## 1. Leitprinzipien & Architektur-Invarianten

| Säule | Festlegung | Nutzen & Schutzinvariante |
|---|---|---|
| **1. Rex-Client/Server-Trennung** | Strikte Trennung zwischen **`TtySessionServer`** (echtes TTY-/Mux-Backend) und **`ForgeConsoleClient`** (visueller GPU-Plane-Client). | Prozesse, `kprintln!`, Diagnose-Kommandos und spätere M14-Shell-Befehle kennen weder Pixel noch Planes oder Shader. Boot-Logs fließen bereits während Bootscreen Phase A/B in den Server und stehen beim Attach in Phase C sofort bereit. |
| **2. Hardware-3-Plane-Komposition & Exception-Morphing** | `Primary Plane` = Hintergrund-Funken, `Sprite/Overlay Plane` = Terminal-Fenster (mit Apple-Mac-mini-Squircle-Ecken), `Cursor Plane` = Ember-Glow-Cursor (`64×64`/`128×128`) bzw. **im Exception-Fall `256×256`-Fehler-Krabbe in der Bildschirmmitte bei deaktiviertem `SPRCTL_A`**. | Funken auf `Primary` können das Fenster auf `Sprite` nicht übermalen; Cursor-Bewegung/Atmung berührt **0 Bytes** der `Sprite`-/`Primary`-Plane; beim Kernel-Crash blendet `SPRCTL_A = 0` das Terminal sofort aus, während `Primary` (Hintergrund + Spline-Fehlerbanner) und `Cursor` (zentrale Fehler-Krabbe in Blau/Gelb/Lila) ohne 3D-Ring-Abhängigkeit übernehmen. |
| **3. `ferrum-hal-gpu`-Schnitt** | Eigenes `#![no_std]`-Crate `crates/hal-gpu` (hängt wie `ferrum-hal-audio` **nur von `ferrum-common`** ab). | Keine zyklischen Abhängigkeiten zu `ferrum-hal`; `BOOTX64.EFI` wächst um **0 Bytes** (GPU-Features nur im Kernel aktiv); `BootInfo` ABI v4 bleibt zu **100 % unverändert**. |
| **4. Primärfokus A1278 (`8086:0166`) + QEMU-Parität** | `IntelGen7GpuStrategy` für Intel HD Graphics 4000 (`GTTMMADR`, `GGTT`, `RCS`-3D-Ring + `DSPA*`/`SPRA*`/`CURA*` Display Planes) mit `RDTSC`-Watchdog-Fallback auf `SoftGpuPipelineStrategy`. | Alle 9 Umsetzungsstufen, alle 3 Display-Planes und jeder Tageszeit-Lichtwinkel sind ohne echte Hardware per QEMU-`screendump` und `COM1` automatisiert testbar. |
| **5. ~15 pt Ergonomie & Bold-exklusiver `RG8Unorm`-Acryl-Atlas** | Große ~15 pt Zellen (`12×26 px` / `24×52 px` Retina = `94×22` Spalten/Zeilen). Reguläre Schrift rendert flach (`1 Tap R8`); **nur `BOLD`-Glyphen** aktivieren das 3D-Acryl-Relief (`G8` Höhenfeld + `2 px` Schatten-Gutter) über reine **Shader-Uniforms (`UBO`)**. | Perfekte Lesbarkeit auch für ältere Admins ohne Lesebrille; klare visuelle Hierarchie ohne Unruhe im Fließtext; ~3× weniger Textur-Taps für Normaltext und **0 Glyphen-Re-Rasterisierungen** bei wanderndem Sonnenstand! |
| **6. M3-Speicher- & ISA-Invarianten** | **0 Bytes Heap** (`#![no_std]`, statische `.bss`-Puffer), **0 VRAM-Reads**, **max. AVX 1.0 + SSE2** auf Ivy Bridge, `CLI` + `RDTSC` + CMOS-RTC (`0x70`/`0x71`), `ϜerrumΩΣ` nur auf GOP/GPU (`FerrumOS` auf `COM1`). | Sofort in M3 vor dem M4-Heap lauffähig; modellspezifische `.bss`-Plane-Größen halten den RAM-Fußabdruck auf dem A1278 bei schlanken **~5,0 MiB** (`0 Bytes` in `*-kernel.img` auf Disk). |

---

## 2. Referenz-Mockups (Statisch & Animierte Magnet-Transition), 3-Plane-Z-Stacking & UI-Elemente

![Animiertes Mockup: Physikalischer Slide-In & Magnet-Snap-Back der Forge Glass Console](../assets/forge_glass_console_transition.gif)

![Statisches Detail-Mockup: Forge Glass Kernel Console (1280x800)](../assets/forge_glass_console_mock.png)

### 2.1 Hardware-Plane-Schichtung (`Z = 0 .. 2`) & imaginäre Lichtquelle

```mermaid
flowchart TB
    subgraph Light["Tageszeit-Lichtmodell (CMOS-RTC 0x70/0x71 -> Shader Uniforms UBO)"]
        DAY["Tag (06:00 - 18:00): Sonnenbogen\nLinks-Oben (-X,-Y) -> Hoher Bogen -> Rechts-Unten (+X,+Y)\n4200 K Morgen-Gold -> 5800 K Mittag -> 3400 K Abend-Amber"]
        NIGHT["Abend/Nacht (18:30 - 05:30, 30 min Dämmerungs-Fade)\nFixe Lichtquelle von OBEN HINTER DEM BENUTZER\nL = norm(0.0, -0.42, +0.91) · Warmweiß ~2900 K (#FFE8C7)"]
    end

    subgraph Planes["Hardware Display Engine Pipe A / SoftwareDisplayPipeA (Scanout Z-Order)"]
        P2["Z = 2: CURSOR PLANE (CURACNTR / CURAPOS / CURABASE)\nNormal: 64x64 / 128x128 ARGB8888 [E7] Ember-Glow-Cursor\nException: 256x256 ARGB8888 Fehler-Krabbe @ Bildschirmmitte!"]
        P1["Z = 1: SPRITE / OVERLAY PLANE (SPRCTL_A / SPRPOS_A / SPRSIZE_A / SPRSURF_A)\nNormal: Panel-Surface + Apple Mac-mini Squircle-Ecken (n=4, G2)\nException: SPRCTL_A komplett DEAKTIVIERT (Bit 31 = 0)!"]
        P0["Z = 0: PRIMARY PLANE (DSPACNTR / DSPASTRIDE / DSPASURF)\nNormal: [E0] Geätzte PCB-Bahnen, Swirls & lebende Rost-Funken\nException: Dunkler Backdrop + unterer Brand-Spline-Fehlerbanner"]
    end

    DAY --> P1
    NIGHT --> P1
    P2 -->|"Hardware-ARGB-Alpha\nüberlagert Sprite & Primary"| SCAN["LVDS-Panel (A1278) /\nOVMF-GOP-Scanout (QEMU)"]
    P1 -->|"Hardware-Overlay @ SPRPOS\nverdeckt Funken automatisch"| SCAN
    P0 --> SCAN
```

### 2.2 Katalog aller Mockup-UI-Elemente (`E0`–`E8`) nach Ziel-Plane & Shader

| ID | UI-Element im Mockup | Ziel-Plane (`Z`) | Datenquelle (TTY vs. System) | GPU-Pipeline-Primitive & Shader |
|---|---|---|---|---|
| **E0** | **Ambient Outer Canvas** (PCB-Bahnen, Swirls & Funken) | **`Primary Plane` (`Z=0`)** | `BootAnimState` (`RDTSC`) | Vollbild-Hintergrund + animierte `48×48`-Funken-/Swirl-Patches auf `DSPASURF` (durch `SpriteOverlay` darüber automatisch verdeckt!). |
| **E1** | **Forge Glass Matte-Paper Backdrop** (~16 % Rauchglas + feine Papierfaser) | **`SpriteOverlay` (`Z=1`)** | `tex_backbuffer` (`Rgba8Unorm`) + Papier-Micro-Grain | `1× Quad` (`RECTLIST`) + **`FS_SMOKED_PAPER_GLASS`** (`0.16 × bg` + mattes Obsidian-Karton-Grain, **4 Apple-Continuous-Curvature-Außenecken $n=4$** transparent freigestellt). |
| **E2** | **Breiter rostiger Schmiedeeisen-Außenrahmen (`~11,5 px`) & Teiler** | **`SpriteOverlay` (`Z=1`)** | Panel-Geometrie ($R_c = 30/60\text{ px}$, $L_4$-Squircle, `11,5/23 px` Bezel) + `LightingRig` | `3× UiRectInstance` + **`FS_SDF_RUSTY_FORGE_FRAME`** ($G^2$-Mac-mini-Bezel mit 4-Oktaven-Rost-/Pitting-Textur, 3D-Fase & Lichtglanz + 2 horizontale Rost-Kupfer-Teiler). |
| **E3** | **HUD-Header: Krabben-Emblem, `ϜerrumΩΣ` & 3 „Liquid Glass“-Widgets** | **`SpriteOverlay` (`Z=1`)** | `tex_logo_crab`, `SMBIOS`/`CPUID`/`CPL`, Header-Backdrop | `1× Sprite-Quad` (**`FS_TEXTURED_SPRITE`**) + Bold-Acryl-Brand-Glyphen (`ϜerrumΩΣ`) + `3× Kapsel-Quads` (**`FS_APPLE_LIQUID_GLASS`**: Meniskus-Refraktion, Frosted-Tint, nasser Specular-Rim & Gegenkanten-Kaustik). |
| **E4** | **~15 pt Typografie (`12×26 px`): Flach (Normal) vs. 3D-Acryl (`BOLD`)** | **`SpriteOverlay` (`Z=1`)** | `TtyClientView` (`94×22`) + `tex_glyph_atlas` (`RG8Unorm`) + `LightingRig` | Instanziierte Zell-Quads + **`FS_ACRYLIC_IMPASTO_GLYPH`**: `BOLD == 0` → ruhiger flacher 1-Tap-Mattdruck; **`BOLD != 0`** → erhabenes 3D-Acryl-Relief mit Sonnenbogen-Glanzgrat & Kontaktschatten! |
| **E5** | **Strukturelle Rex-Split-Cards** (`SUMMARY` \| `MEMORY MAP`) | **`SpriteOverlay` (`Z=1`)** | `TtyMuxTree` Split-Panes + `diag.rs` | Native SDF-Sub-Card-Rahmen mit Titel-Cutout (**`FS_SDF_ROUNDED_FRAME`**) + lückenlos gepinnte Box-Drawing-Glyphen (`U+2500..U+257F`). |
| **E6** | **Interaktiver TTY-Scroll-Viewport & Prompt** (`ferrum@a1278 / ›`) | **`SpriteOverlay` (`Z=1`)** | `TtySessionServer` (`pane:0` Scrollback, `LineDiscipline`) | Hardware-/Tile-**`ScissorRect`** auf den inneren Viewport der `SpriteOverlay Plane` + Dirty-Row-Tracking. |
| **E7** | **Dual-Role Hardware-Cursor:** Ember-Glow-Cursor *(Normal)* / Zentrale Fehler-Krabbe *(Exception)* | **`Cursor Plane` (`Z=2`)** | `TtyCursorState` *(Normal)* bzw. `ErrorSeverity` + `logo_crab` *(Exception)* | Normal: `64×64` (`128×128` Retina) `ARGB8888` + **`FS_EMBER_CURSOR`** @ `CURAPOS`. Exception (`SPRCTL_A = 0`): `256×256` `ARGB8888` (`MCURSOR_MODE_256_ARGB_AX`) getönte **Fehler-Krabbe @ Bildschirmmitte**! |
| **E8** | **Live-Telemetrie-Footer & Session-Status-LED `●`** | **`SpriteOverlay` (`Z=1`)** | Rex-Session-State (`OSC 7501`) + RTC/GPU/HDA-Telemetrie (10 Hz) | SDF-LED `●` + Acryl-Footer-Segmente (`UP`, `RAM`, `GPU 3-Plane [WC · µs]`, `LIGHT`, `HDA`, `COM1`/`TTY0`). |

---

## 3. Teil I – Rex-inspiriertes TTY-Backend vs. Visueller Client (`crates/kernel/src/tty/`)

### 3.1 Übertragung des Superlogical-Rex-Konzepts auf Bare-Metal `ϜerrumΩΣ`

Nach dem **Rex-Architekturmodell** ist das Terminal zweigeteilt: Das **Backend (`TtySessionServer`)** besitzt die alleinige Hoheit über Ein-/Ausgabeströme, Zeilendisziplin, Terminal-Zustandsmaschine und Pane-Struktur; der **Frontend-Client (`ForgeConsoleClient`)** ist ein reiner Beobachter und Darsteller, der Änderungen in GPU-Plane-Updates übersetzt.

```mermaid
flowchart LR
    subgraph Actors["Kernel- & Shell-Aktoren (kennen weder Pixel noch Planes)"]
        KLOG["kprint! / kprintln!\n(ab kernel_entry aktiv)"]
        DIAG["Diagnose-Interpreter\n(sys, mem, idt, gpu, light, trap)"]
        SHELL["Spätere M13/M14-Shell\n& uutils-Befehle"]
    end

    subgraph Server["TtySessionServer (Single Source of Truth in .bss)"]
        RX["TtyInputRouter\n(rx_ring: 256 B)"]
        LD["LineDiscipline\n(Canonical/Raw, Echo,\n8-Zeilen-History, Ctrl+C/L/U)"]
        VT["VtParser (UTF-8, CSI Truecolor,\nDECSCUSR, OSC 7501 SessionState)"]
        MUX["TtyMuxTree (Strukturelle Panes)\nPane 0: 256-Zeilen O(1)-Ring\nPane 1/2: Summary / MemMap Split"]
    end

    subgraph AttachedClients["Gleichberechtigte Clients"]
        FORGE["Client #1: ForgeConsoleClient\n-> SpriteOverlay Plane (Fenster & Acryl-Text)\n-> Cursor Plane (CURAPOS + Ember-Quad)"]
        SER["Client #2: SerialTtyClient\n-> COM1 (0x3F8, ASCII 'FerrumOS')\n<- UART RX (falls 16550 vorhanden)"]
        CAP["Client #3: Headless Test-Client\n-> capture_pane() / inject_input()\nfür Unit- & QEMU-Tests"]
    end

    KLOG --> VT
    DIAG <--> LD
    SHELL -.-> LD
    RX --> LD
    LD --> VT
    VT --> MUX
    MUX -->|"TtyFrameDelta (generation,\ndirty_rows, TtyCursorState)"| FORGE
    MUX <--> SER
    MUX <--> CAP
```

### 3.2 Kernmodule des TTY-Backends (`crates/kernel/src/tty/`)

1. **`LineDiscipline` (`ldisc.rs`):**
   - Heap-freie Ringpuffer in `.bss` (`rx_ring: [u8; 256]`, `tx_ring: [u8; 4096]`), `LdiscMode::{Canonical, Raw}`, UTF-8-sicherer Zeilen-Editor (`line_buf: [u8; 128]`, `←`/`→`/`Home`/`End`, `Backspace`, `Ctrl+U`, `Ctrl+L`, `Ctrl+C`) und statischer **8-Einträge-History-Ring** (`↑`/`↓`).
   - Verwaltet `TtyWinsize { cols, rows, cell_px_w, cell_px_h }` und informiert angeschlossene Prozesse/Clients bei Layout-Änderungen.
2. **`VtParser` & `OSC 7501` Session-States (`vt.rs`):**
   - Vollständiger `#![no_std]`-UTF-8-, CSI- und OSC-Automat (Cursor-Bewegung, Löschen, Scroll-Regionen, `DECSCUSR`-Cursorform `Block | Beam | Underline`, 16/256-Farben sowie 24-Bit-Truecolor `\x1b[38;2;R;G;Bm` / `\x1b[48;2;R;G;Bm`).
   - **Rex-Status-Protokoll (`OSC 7501`):** `\x1b]7501;state=<idle|working|blocked|done|fault>\x07` setzt den strukturierten `TtySessionState`, der im GPU-Client direkt die Status-LED `●` im Footer steuert.
3. **Struktureller `TtyMuxTree` & Zero-Copy `TtyFrameDelta` (`mux.rs`):**
   - Jedes Pane (`MAX_PANES = 4`) hält seinen eigenen `O(1)`-Ring-Zellpuffer (`TtyCell { codepoint: u32, fg_rgb: [u8; 3], bg_rgb: [u8; 3], flags: u8 }`).
   - Liefert dem GPU-Client zwei sauber getrennte Änderungs-Kanäle – passend zur Hardware-Plane-Trennung:
     - **`content_delta` (`generation`, `dirty_rows: u64`):** Steuert ausschließlich Teil-Updates auf der **`SpriteOverlay Plane`**!
     - **`cursor_delta` (`col`, `row`, `shape`, `visible`, `under_cell: TtyCell`, `last_key_tsc`):** Steuert ausschließlich die **`Cursor Plane`** (`CURAPOS`-Verschiebung + ggf. Re-Shade des `64×64`-Cursor-Puffers, falls der Cursor auf ein anderes Zeichen rückt)!
4. **Frühstart vor Bootscreen Phase A:**
   - Der `TtySessionServer` startet direkt nach `arch::init_protection()` in `kernel_entry`, puffert alle echten Boot-Meldungen während des Bootscreens im Hintergrund (parallel auf `COM1` als `FerrumOS` gespiegelt) und übergibt beim Übergang in Phase C den vollständigen Snapshot an `ForgeConsoleClient`.

---

## 4. Teil II – `ferrum-hal-gpu`: 3-Plane-Display-Engine & GPU-Shader-Pipeline (Fokus A1278)

### 4.1 Workspace-Integration (spiegelbildlich zu `ferrum-hal-audio`)

- **`crates/hal-gpu` (`ferrum-hal-gpu`):** Hängt **ausschließlich von `ferrum-common`** ab (`default = ["softpipe"]`, optionale Features `intel-gen7`, `virtio-gpu`).
- **`crates/hal` (`ferrum-hal`):** Exponiert `pub use ferrum_hal_gpu as gpu;` hinter `gpu-softpipe`, `gpu-intel-gen7`, `gpu-virtio`. `hw-all` (genutzt von `ferrum-boot`) bleibt unverändert, sodass `BOOTX64.EFI` um **0 Bytes** wächst.
- **`crates/kernel` (`ferrum-kernel`):**
  - `target-a1278`: `["ferrum-hal/hw-a1278", "ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7", "ferrum-hal/gpu-virtio"]`
  - `target-a1425`: `["ferrum-hal/hw-a1425", "ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7"]` *(nutzt auf `MacBookPro10,2` exakt dieselbe `8086:0166` Intel HD 4000 mit Retina-Plane-Dimensionen!)*
  - `target-a1502`: `["ferrum-hal/hw-a1502", "ferrum-hal/gpu-softpipe"]` *(Broadwell `8086:162B` läuft in M3 über `SoftGpuPipelineStrategy` inkl. 3-Plane-Scanout).*

---

### 4.2 Die 3-Plane-Hardware-Abstraktion auf der A1278-GPU (`Intel HD Graphics 4000`, `8086:0166`)

Auf dem **MacBook Pro A1278 (Mid 2012, `MacBookPro9,2`)** stellt die **Intel HD Graphics 4000 (`00:02.0`, `8086:0166`, Ivy Bridge Mobile GT2)** über `BAR0` (`GTTMMADR`, `4 MiB`: `0x000000..0x1FFFFF` MMIO + `0x200000..0x3FFFFF` `GGTT`) und `BAR2` (`GMADR` @ `0x9000_0000`) auf **Display Pipe A** exakt die drei benötigten Hardware-Scanout-Planes bereit *(auf 2011er A1278 `MacBookPro8,1` mit Gen6 HD 3000 `8086:0126` liest der Probe die Display-Telemetrie aus und nutzt `SoftGpuPipelineStrategy`)*:

| Plane in `ferrum-hal-gpu` | Intel Gen7 Display-Engine-Register (`GTTMMADR` Offset) | Konfiguration & Zusammenspiel auf dem A1278 |
|---|---|---|
| **`DisplayPlane::Primary`** (`Z = 0`) | `DSPACNTR` (`0x70180`), `DSPALINOFF` (`0x70184`), `DSPASTRIDE` (`0x70188`), `DSPASURF` (`0x7019C`) | Bleibt exakt auf dem von Apple EFI eingerichteten `1280×800` `BGRX8888`-Scanout-Buffer (`DSPASURF`, LVDS-Timings & DPLL bleiben **100 % unangetastet**!). Hier laufen ausschließlich der statische PCB-/Swirl-Hintergrund und die 60-Hz-Rost-Funken. |
| **`DisplayPlane::SpriteOverlay`** (`Z = 1`) | `SPRCTL_A` (`0x70280`), `SPRLINOFF_A` (`0x70284`), `SPRSTRIDE_A` (`0x70288`, 64-Byte-aligned!), `SPRPOS_A` (`0x7028C`), `SPRSIZE_A` (`0x70290`), `SPRKEYVAL_A` (`0x70294`), `SPRKEYMSK_A` (`0x70298`), `SPRKEYMAX_A` (`0x702A0`), `SPRSURF_A` (`0x7029C` = **atomarer VBlank-Trigger**) | Eigene `GGTT`-gemappte Surface in exakt der Panel-Größe (`1200×728 px` Non-Retina / `2400×1456 px` Retina), positioniert per `SPRPOS_A = (panel_y << 16) | panel_x` und `SPRSIZE_A = ((panel_h - 1) << 16) | (panel_w - 1)`. Innerhalb der vier **$G^2$-stetigen Apple-Continuous-Curvature-Ecken** ($L_4$-Superellipse, $R_c = 30/60\text{ px}$, `11,5/23 px` Rost-Bezel) rendert die 3D-Pipeline das Smoked-Paper-Glass + UI + ~15-pt-Texte (Bold mit 3D-Acryl-Relief); die Pixel *außerhalb* der Squircle-Ecken tragen den `SPRKEYVAL_A`-Source-Color-Key (`0x00FF_00FE`) bzw. Alpha `0`, sodass dort nahtlos die `Primary Plane` durchscheint. **Im Exception-Fall wird Bit 31 (`SPRITE_ENABLE`) in `SPRCTL_A` komplett abgeschaltet!** |
| **`DisplayPlane::Cursor`** (`Z = 2`) | `CURACNTR` (`0x70080`), `CURABASE` (`0x70084` = **atomarer VBlank-Trigger**), `CURAPOS` (`0x70088`) | Einheitlicher `256×256`-`ARGB8888`-Puffer (`256 KiB`, 16-KiB-aligned in `GGTT`) mit **zwei Betriebsmodi**: **(1) Normalbetrieb:** `MCURSOR_MODE_64_ARGB_AX` (`0x27`, `64×64`; auf Retina `MCURSOR_MODE_128_ARGB_AX` `0x22`, `128×128`) für den Ember-Glow-Textcursor bei `CURAPOS = panel_xy + cell_xy - halo_pad`. **(2) Exception-/Panic-Modus:** Schaltet `CURACNTR` auf **`MCURSOR_MODE_256_ARGB_AX` (`0x23`, `256×256` Premultiplied `ARGB8888`)**, füllt die Plane mit der eingefärbten Fehler-Krabbe und platziert `CURAPOS` **exakt in die Bildschirmmitte** `((fb.width - 256) / 2, (fb.height - 256) / 2)`! |

> **2-Plane-Exception-/Panic-Modus (`gpu::enter_exception_plane_mode(severity)`):**
> Tritt eine CPU-Exception (`#BP`, `#GP`, `#PF`, `#DF`) oder ein `panic!` auf, werden **nur noch die `Primary Plane` (`Z=0`) und die `Cursor Plane` (`Z=2`) angezeigt**:
> 1. **`SPRCTL_A` komplett deaktivieren:** Bit 31 (`SPRITE_ENABLE`) in `SPRCTL_A` (`0x70280`) wird gelöscht und per Write auf `SPRSURF_A` (`0x7029C`) scharfgeschaltet – das gesamte Terminal-Fenster verschwindet augenblicklich ohne Pixel-Löschschleife.
> 2. **Cursor wird zur zentralen Fehler-Krabbe (`256×256` @ Bildschirmmitte):** Nach Stopp eines ggf. aktiven `RCS`-Batches wird `anim.logo_crab_addr` direkt per CPU-Luminanz-Tint (**blau** = leicht/diagnostisch wie `#BP`, **gelb** = Warnung/`panic!`, **lila** = kritisch/fatal wie `#PF`/`#GP`/`#DF`) in den bereits im `GGTT` gemappten `256×256`-`ARGB8888`-`CursorPlaneBuffer` skaliert (100 % ohne 3D-Ring-Abhängigkeit, sicher auch auf dem 32-KiB-`IST1`-Stack!). Anschließend setzt der Handler `CURACNTR = MCURSOR_MODE_256_ARGB_AX (0x23)`, `CURAPOS = ((width - 256) / 2, (height - 256) / 2)` (auf `1280×800`: `x = 512..768, y = 272..528`; auf `2560×1600`: `x = 1152..1408, y = 672..928`) und triggert `CURABASE` (`0x70084`).
> 3. **Unverdeckte `Primary Plane` darunter:** Auf `DSPASURF` restauriert `panic.rs` den dunklen Hintergrund aus `anim.backbuffer_addr` und zeichnet im unteren Band (`y >= 67 %` bzw. `y >= 540 px` auf `1280×800`, also mit **0 Pixeln Überlappung** zur zentralen `256×256`-Cursor-Krabbe!) den großen Brand-Spline-Fehlerbanner (`BP BREAKPOINT`, `GP FAULT`, `PF PAGE FAULT`, `KERNEL PANIC` ohne `#`). `SoftwareDisplayPipeA` bildet exakt denselben 2-Plane-Exception-Zustand in QEMU ab!

---

### 4.3 Die GPU-Render-Pipeline (Vertex → Raster → Texture → Fragment → Plane-Target)

Sowohl das RenderTarget der **`SpriteOverlay Plane`** als auch das kleine `64×64`-/`128×128`-RenderTarget der **`Cursor Plane`** werden ausschließlich über die 3D-/Shader-Pipeline von `ferrum-hal-gpu` beschickt:

```mermaid
flowchart LR
    VBO["1. Vertex / Instance Buffer\nUiRectInstance (32 B)\nGlyphCellInstance (32 B)"] --> VS["2. Vertex Shader (VS)\nLokale Plane-Koordinaten\nUV- & Schatten-UV-Setup"]
    UBO["Uniform Buffer (UBO)\nPlane-Viewport, u_time_s, u_reveal,\nLightingRig (u_light_dir, u_light_rgb,\nu_shadow_px, u_spec_pow), u_breath"] --> VS
    VS --> RAST["3. Primitive Setup & Rasterizer\nGen7 3DPRIM_RECTLIST / Soft-Tiles\nPlane-ScissorRect & Interpolation"]
    TEX["GPU-Texturen (.bss / GGTT)\ntex_backbuffer (Rgba8Unorm)\ntex_crab_logo (Rgba8Unorm 64x64)\ntex_glyph_atlas (RG8Unorm: α + Height)"] --> SAMP["4. Texture Sampler\nNearestClamp & LinearClamp\n(Multi-Tap für Normalen & Schatten)"]
    UBO --> FS["5. Fragment / Pixel Shaders\n1. FS_SMOKED_PAPER_GLASS (Sprite)\n2. FS_SDF_RUSTY_FORGE_FRAME (Sprite)\n3. FS_APPLE_LIQUID_GLASS (Sprite)\n4. FS_TEXTURED_SPRITE (Sprite)\n5. FS_ACRYLIC_IMPASTO_GLYPH (Sprite)\n6. FS_EMBER_CURSOR (Cursor Plane!)"]
    RAST --> FS
    SAMP --> FS
    FS --> OM["6. Output Merger & Blend\nSpriteOverlay Target (Z=1)\noder Cursor ARGB Target (Z=2)"]
```

#### Gen7 Render Command Streamer (`RCS`) & QEMU `SoftGpuPipelineStrategy`
1. **Auf dem MacBook Pro A1278 (`IntelGen7GpuStrategy`):**
   - Weckt die 3D-Engine über `FORCEWAKE_MT` (`0xA188`, `ECOBUS`-Check `0xA180`, `ACK` `0x130044`), mappt eigene `4-KiB`-ausgerichtete `.bss`-Seiten kollisionsfrei ab **`GGTT`-Offset `64 MiB` (`0x0400_0000`)** (Hardware-Status-Page, `32 KiB` `RCS`-Ring `0x02030..0x0203C`, `SURFACE_STATE`/`SAMPLER_STATE`-Heap, die 6 vorassemblierten Gen7-EU-Kernel, Vertex/Batch-Buffer, `RG8Unorm`-Glyph-Atlas sowie die `SpriteOverlay`- und `Cursor`-Plane-Surfaces).
   - Zeichnet achsenparallele UI- und Zeichen-Quads über **`3DPRIM_RECTLIST` (`0x0F`)**, synchronisiert per `PIPE_CONTROL(RT_CACHE_FLUSH | PIXEL_SCOREBOARD_STALL | WRITE_IMM_FENCE)` und committed danach `SPRSURF_A` bzw. `CURAPOS`/`CURABASE`.
   - Ein `RDTSC`-Watchdog (`5 ms` Budget) fällt bei jedem Timeout unterbrechungsfrei auf `SoftGpuPipelineStrategy` zurück.
2. **In QEMU ohne echte Hardware (`SoftGpuPipelineStrategy` + `SoftwareDisplayPipeA` + `Gen7BatchValidator`):**
   - Hält `PrimarySurface`, `SpriteOverlaySurface` und `CursorSurface` als **drei physisch getrennte Plane-Puffer** samt identischem Plane-Register-Satz (`spr_enabled`, `spr_pos`, `spr_size`, `spr_colorkey`, `cur_enabled`, `cur_pos`, `cur_mode`).
   - Rastert `SpriteOverlay`-Draws und `Cursor`-Draws per `32×16`-Tile-Binning (AVX 1.0 + 128-Bit-SSE2, 0 VRAM-Reads) jeweils in ihre eigene Plane-Surface.
   - `SoftwareDisplayPipeA::scanout_dirty_tiles()` mischt für geänderte Bildschirm-Kacheln `Primary (Z=0)` ⊕ `SpriteOverlay @ spr_pos (Z=1)` ⊕ `Cursor @ cur_pos (Z=2, Premultiplied ARGB)` und streamt das Ergebnis per `blit_span_nt` (`vmovntdq`) + `flush_wc()` in den OVMF-GOP-Framebuffer.
   - Über `gpu plane solo <primary|sprite|cursor>` lässt sich jede der drei Planes in QEMU sogar einzeln sichtbar schalten und per `screendump` abnehmen; `gpu --test-gen7` prüft gleichzeitig alle Gen7-`RCS`-, `GGTT`-, `SPR*_A`- und `CURA*`-Befehle gegen das Ivy-Bridge-PRM!

---

### 4.4 Plastische 3D-Acrylfarben-Typografie („Impasto“) & Tageszeit-Lichtmodell (`LightingRig`)

#### 4.4.1 Uhrzeit-Erfassung in Ring 0 & Tages-/Nacht-Lichtbahn
- **Hardware-Uhrzeit ohne ABI-Änderung (`cmos_rtc.rs`):**
  Liest beim Konsolen-Init direkt in `CPL0` die x86-MC146818-kompatible **CMOS-RTC an Port `0x70`/`0x71`** aus (wartet auf `Status A` `0x0A` Bit 7 `UIP == 0`, liest Stunden `0x04`, Minuten `0x02`, Sekunden `0x00` mit doppelter Konsistenzlesung und konvertiert je nach `Status B` `0x0B` BCD/Binär & 12h/24h). Zwischen Minuten-Checks führt `RDTSC` die Sekundengenauigkeit jitterfrei fort. Sowohl QEMU (`-rtc base=localtime`) als auch die Intel-PCHs in A1278, A1425 und A1502 unterstützen diesen Pfad nativ – **`BootInfo` ABI v4 bleibt zu 100 % unberührt**.
- **Koordinatensystem auf der Papier-/Glas-Ebene (`SpriteOverlay Plane`):**
  $+X$ = rechts, $+Y$ = unten, $+Z$ = aus dem Display heraus zum Betrachter (flache Papier-Normale $\vec{N}_0 = (0, 0, 1)$, Blickvektor $\vec{V} = (0, 0, 1)$).
- **1. Tag-Modus („Sonnenbogen“, `06:00` bis `18:00` Uhr, normierter Tagesfortschritt $s = \frac{t_{\text{min}} - 360}{720} \in [0, 1]$):**
  Die imaginäre Sonne zieht in einem stetigen 3D-Bogen von **links oben** über den hohen Mittagsbogen nach **rechts unten**:
  $$L_x(s) = \text{lerp}(-0.75,\; +0.75,\; s) + 0.18 \cdot \sin(\pi s)$$
  $$L_y(s) = \text{lerp}(-0.65,\; +0.55,\; s) - 0.42 \cdot \sin(\pi s)$$
  $$L_z(s) = 0.42 + 0.38 \cdot \sin(\pi s), \qquad \vec{L}_{\text{day}}(s) = \text{normalize}\big(L_x(s), L_y(s), L_z(s)\big)$$
  - **`06:00` ($s = 0.0$, Morgen):** Licht aus **links oben** ($\text{raw} = (-0.75, -0.65, 0.42)$) → Glanzgrat links-oben an jedem Acrylbuchstaben, plastischer Kontaktschatten nach **rechts-unten**, goldenes Morgenlicht (`~4200 K`, `#FFE3B8`).
  - **`12:00` ($s = 0.5$, Mittag):** Hoher Sonnenbogen von **oben** ($\text{raw} = (+0.18, -0.47, 0.80)$) → steile Elevation $L_z$, knackig-kurzer Schatten nach unten-links, neutrales Tageslicht-Reinweiß (`~5800 K`, `#FFFDF8`).
  - **`18:00` ($s = 1.0$, Spätnachmittag/Abend):** Sonne erreicht **rechts unten** ($\text{raw} = (+0.75, +0.55, 0.42)$) → warme Bernstein-Glanzkante (`~3400 K`, `#FFD199`) rechts-unten an den Acryl-Graten, weicher Kontaktschatten nach **links-oben**!
- **2. Abend- & Nacht-Modus (`18:30` bis `05:30` Uhr, inkl. sanftem 30-Minuten-Dämmerungs-Smoothstep `18:00..18:30` & `05:30..06:00`):**
  - **Fixe Lichtquelle von oben hinter dem Benutzer:**
    $$\vec{L}_{\text{night}} = \text{normalize}(0.0,\; -0.42,\; +0.91) \approx (0.0,\; -0.419,\; +0.908)$$
  - Leuchtet ruhig und blendfrei von oben über die Schulter des Benutzers auf die Acryl-Schrift in behaglichem **Warmweiß (`~2900 K`, `#FFE8C7`, RGB `(1.00, 0.91, 0.78)`)** – jeder Buchstabe trägt eine feine warmweiße Oberkanten-Lichtlippe und einen kurzen, ruhigen Kontaktschatten senkrecht nach unten (`+Y`).

#### 4.4.2 Senior-Admin-freundliche ~15 pt Dimensionierung, 2-Kanal-Atlas (`RG8Unorm`) & Bold-exklusiver Shader `FS_ACRYLIC_IMPASTO_GLYPH`
1. **Ergonomische ~15 pt Zellgeometrie („Senior Admin Readability“):**
   - Statt kleiner `10×20 px`-Mikroschrift arbeitet das Terminal mit einer großen, augenfreundlichen **~15 pt Darstellung**:
     - **Non-Retina (`1280×800`, A1278 & QEMU):** Em-Höhe **`20,5 px`**, Monospace-Zelle **`12 × 26 px`** → ergibt nach Abzug des breiten `11,5 px` Rost-Rahmens und des Innen-Paddings ein luftiges, klassisches **`94 × 22`-Admin-Raster** (volle 80+-Spalten-Tabellenfähigkeit bei ~38 % größerer Versalhöhe).
     - **Retina (`2560×1600`, A1425 & A1502):** Em-Höhe **`41,0 px`**, nativ aus den Splines gerasterte **`24 × 52 px`** HiDPI-Zellen (`94 × 22` Raster).
   - Mit `2 px` Schatten-Gutter pro Atlas-Slot (`16 × 30 px` Non-Retina bzw. `28 × 56 px` Retina) fasst `tex_glyph_atlas` ohne jede Vergrößerung des `.bss`-Budgets **`544` Slots** (`512×512 × 2 B = 512 KiB`) bzw. **`648` Slots** (`1024×1024 × 2 B = 2 MiB`).
2. **Strikte Trennung zwischen `REGULAR` (flacher Mattdruck) und `BOLD` (erhabenes 3D-Acryl-Impasto):**
   - **`BOLD == 0` (Regulärer & gedimmter Text, ~75 % aller Zeichen):**
     - Nutzt die schlanken Konturen aus `JetBrainsMonoNL-Regular.ttf` und belegt im Atlas nur Kanal `R8` (`coverage` $\alpha \in [0, 1]$, `G8 = 0`).
     - Im Fragment-Shader nimmt `if (flags & FLAG_BOLD) == 0` einen **1-Tap-Fast-Path**: Kein Höhen-Gradient, kein Specular-Glanz und kein Kontaktschatten – der Text liegt völlig ruhig, plan und gestochen scharf wie matter Buchdruck auf dem dunklen Papierglas (Kontrast > 13:1).
   - **`BOLD != 0` (Hervorgehobene Tokens, Tags `[ OK ]`/`[ARCH]`, Titel, Prompts & eingegebene Befehle):**
     - Nutzt kräftige Bold-Konturen (`JetBrainsMonoNL-Bold.ttf` bzw. präzise Bold-Kontur-Dilatation) und bäckt in Kanal **`G8` (`height` $h \in [0, 1]$)** das gewölbte **Acryl-Impasto-Höhenprofil**:
       $$h(x, y) = \text{clamp}\!\left(\frac{d_{\text{in}}(x, y)}{w_{\text{bevel}}},\; 0.0,\; 1.0\right)^{0.58} \cdot \big(0.96 + 0.04 \cdot \text{brush\_ridge}(x, y)\big)$$
       (`w_bevel ≈ 1.85 px` Non-Retina / `3.7 px` Retina).
3. **5-Tap-Impasto-Beleuchtung für `BOLD`-Glyphen in `FS_ACRYLIC_IMPASTO_GLYPH`:**
   - **3D-Oberflächen-Normale aus dem Höhenfeld:** Zentraldifferenzen im Atlas (`h_L, h_R, h_U, h_D` um `±1 Texel`):
     $$\vec{N} = \text{normalize}\big((h_L - h_R) \cdot k_{\text{impasto}},\; (h_U - h_D) \cdot k_{\text{impasto}},\; 1.0\big)$$
   - **Acryl-Pigmentkörper & gerichtete Satin-Glanzkante (Blinn-Phong):**
     - Diffuse Flanken-Plastizität: $f_{\text{diff}} = 0.80 + 0.30 \cdot \max(\vec{N} \cdot \vec{L}, 0.0)$.
     - Seidiger Acryl-Polymerglanz mit Halfway-Vektor $\vec{H} = \text{normalize}(\vec{L} + (0, 0, 1))$:
       $$C_{\text{spec}} = C_{\text{light}} \cdot k_{\text{spec}} \cdot \big(\max(\vec{N} \cdot \vec{H}, 0.0)\big)^{16..24}$$
     - Erhabene Acrylfarbe: $C_{\text{paint}} = \text{clamp}(C_{\text{fg}} \cdot f_{\text{diff}} + C_{\text{spec}},\; 0.0,\; 1.0)$.
   - **Gerichteter Kontaktschatten auf dem matten Papier-/Obsidian-Untergrund (nur bei `BOLD`):**
     - Verschiebt die Atlas-UV entgegen der auf das Papier projizierten Lichtrichtung:
       $$\Delta \text{uv}_{\text{shadow}} = \left(\frac{L_x}{L_z},\; \frac{L_y}{L_z}\right) \cdot h_{\text{paint\_px}} \cdot \text{inv\_atlas\_size}$$
     - Wo $\alpha_{\text{shadow}} = \text{texture}(\text{atlas}, \text{uv} + \Delta\text{uv}_{\text{shadow}}).r > \alpha_{\text{main}}$, dämpft ein weicher Kontaktschatten (`shadow_darkness ≈ 0.50`) das darunterliegende matte Papierglas, bevor die deckende Acrylfarbe $C_{\text{paint}}$ mit $\alpha_{\text{main}}$ darübergelegt wird!

---

### 4.5 Breiter rostiger Schmiedeeisen-Rahmen mit Apple Continuous-Curvature-Außenecken ($G^2$-Mac-mini-Formensprache)

Klassische Kreisbögen (`L2`-Norm $\sqrt{q_x^2 + q_y^2} - R_c$) besitzen am Übergang von der geraden Gehäusekante ($\kappa = 0$) in den Bogen ($\kappa = 1/R_c$) einen abrupten **Krümmungssprung** ($G^1$-stetig, aber nicht $G^2$-stetig). Zudem lässt eine `1–2 px` dünne Rahmenlinie keinerlei echte Materialtextur erkennen.

Der Außenrahmen des „Forge Glass“-Fensters (`FS_SDF_RUSTY_FORGE_FRAME`) kombiniert daher **Apples $G^2$-krümmungsstetige Mac-mini-$L_4$-Superellipse** mit einem **bewusst breiten, massiv geschmiedeten & angerosteten Eisen-Kupfer-Bezel (`W_bezel = 11,5 px` bei `1280×800`, `23 px` auf `2560×1600` Retina)**:

1. **Exakt gerade Seitenflanken + lokale $L_4$-Superellipse in den vier Eckzonen ($R_c = 30\text{ px}$ bei `1280×800`, $R_c = 60\text{ px}$ auf `2560×1600` Retina):**
   Für die relativ zum Panel-Zentrum gemessene Koordinate $p = (x, y)$ und die Panel-Halbausdehnung $b = (W/2, H/2)$ liegt der Eck-Quadranten-Vektor bei $q = |p| - (b - R_c)$:
   - **Entlang der geraden Kanten ($q_x \le 0$ oder $q_y \le 0$):** $d_{\text{apple}}(p) = \max(q_x, q_y) - R_c$.
   - **In den vier Außenecken ($q_x > 0$ und $q_y > 0$, Exponent $n = 4$, `pow`-frei über zwei `sqrt`):**
     $$\|q\|_4 = \sqrt{\sqrt{(q_x^2)^2 + (q_y^2)^2}}, \qquad \nabla \|q\|_4 = \frac{(q_x^3,\; q_y^3)}{\|q\|_4^3}, \qquad d_{\text{euclid}}(p) = \frac{\|q\|_4 - R_c}{\max(|\nabla \|q\|_4|,\; 10^{-4})}$$
     Am Übergangspunkt zur Geraden ($q_x = 0, q_y = R_c$) ist die Krümmung exakt $\kappa = 0$ ($G^2$-stetig wie beim gefrästen Mac-mini-Gehäuse), und die Euklid-Normierung garantiert über den gesamten Bogen exakt `11,5 px` (`23 px` Retina) Rahmenbreite!
2. **Prozedurale 4-Oktaven-Rost-, Schmiedeeisen- & Fasen-Textur auf dem `11,5 px`-Bezel ($d_{\text{euclid}} \in [-11.5, 0.0]$):**
   - **3D-Fasen-Querschnitt:** Über $u_{\text{prof}} = -d_{\text{euclid}} / W_{\text{bezel}} \in [0, 1]$ wölbt sich die Oberflächennormale von der äußeren Lichtfase ($+0.85\,\vec{n}_{\text{rim}}$) über den breiten Metallrücken in eine abgedunkelte innere Einfassungsnut ($u_{\text{prof}} \to 1$) am Übergang zum Rauchglas.
   - **Deutlich erkennbare Rost-Patina (0 externe Textur-Assets):** Ein 4-Oktaven-2D-Value-FBM (`rust_fbm`) + tangentiale Bürstenspuren mischen dunkles geschmiedetes Walzeisen (`#302624`) mit tiefroten Eisenoxid-Inseln (`#8F3D1C`) und warm leuchtenden Ocker-Rostadern (`#D66B26`). Aus den FBM-Ableitungen perturbierte **Pitting-Bump-Normalen** lassen blanke Eisenstellen unter dem Tageszeit-Licht $\vec{L}(t)$ metallisch schimmern, während raue Rostinseln matt-diffus streuen.

---

### 4.6 Physikalischer Slide-In vom oberen Rand & Magnet-Rastfeld („Magnetic Detent Spring-Damper“)

Statt einer künstlichen linearen oder kubischen Easing-Kurve wird das Einrücken des Terminal-Fensters beim Wechsel in Phase C durch eine **echte zweistufige Starrkörper- & Magnetfeld-Differentialgleichung** gesteuert (`RDTSC`-gekoppelt mit fixem Integrations-Substep $\Delta t = 0.5\text{ ms}$, sodass die Bewegung unabhängig von Frame-Jitter zu 100 % reproduzierbar abläuft):

1. **Physikalisches Kräftemodell ($m = 1$, Auslenkung $\Delta y(t) = y(t) - y_{\text{target}}$):**
   - **Startwert am oberen Bildschirmrand:** $y(0) = -H_{\text{panel}} - 10\text{ px}$ (komplett oberhalb von Scanline `0`), Anfangsimpuls nach unten $v(0) = +960\text{ px/s}$, Ruhepunkt in der Bildschirmmitte $y_{\text{target}} = (H_{\text{screen}} - H_{\text{panel}}) / 2$ (`+36 px` bei `1200×728` auf `1280×800`).
   - **Kraft 1 – Langreichweitige Führung & laminare Luftlager-Reibung:**
     $$F_{\text{guide}}(\Delta y, v) = -k_{\text{far}}\,\Delta y - c_{\text{air}}\,v \qquad (k_{\text{far}} = 42,\; c_{\text{air}} = 7.58)$$
   - **Kraft 2 – Nichtlineares Neodym-Magnet-Rastfeld & Kupfer-Wirbelstrombremse (Eddy-Current Damping im Nahfeld $|\Delta y| \lesssim r_{\text{mag}}$):**
     $$F_{\text{mag}}(\Delta y, v) = g(\Delta y)\!\left(-k_{\text{mag}} \frac{\Delta y}{\big(1 + (\Delta y / r_{\text{mag}})^2\big)^{0.75}} - c_{\text{eddy}} \frac{v}{1 + (\Delta y / r_{\text{eddy}})^2}\right)$$
     mit Nahfeld-Kopplung $g(\Delta y) = \big(1 + (\max(0, -\Delta y - 12) / 30)^2\big)^{-1}$ und $(k_{\text{mag}} = 490,\; r_{\text{mag}} = 44\text{ px},\; c_{\text{eddy}} = 18.2,\; r_{\text{eddy}} = 18\text{ px})$.
   - **Spürbare Phasen der Bewegung (vgl. [`assets/forge_glass_console_transition.gif`](../assets/forge_glass_console_transition.gif)):**
     1. *Ballistischer Gleit-Einschub (`0 .. ~370 ms`):* Das schwere Glas-Kupfer-Panel gleitet mit sattem Schwung vom oberen Rand herab und schiebt sich physisch über die auf der `Primary Plane` fliegenden Funken.
     2. *Trägheits-Overshoot (`~370 .. ~450 ms`):* Die Massenträgheit trägt das Panel **`~22..24 px`** (`~45 px` auf Retina) **über die Mittelposition hinaus nach unten** (wahrt dabei jederzeit `~13..14 px` Respektabstand zur unteren Bildschirmkante!), während sich das virtuelle Magnetfeld elastisch dagegen spannt.
     3. *Magnetischer Snap-Back & Wirbelstrom-Lock (`~450 .. ~780 ms`):* Der steile Nahfeld-Gradient $k_{\text{mag}}$ zieht das Fenster kräftig zurück in die Mitte; ein winziger metallischer Mikro-Nachschwinger (`~ -3.5 px`) wird durch die im Kupferrahmen induzierte Wirbelstromdämpfung $c_{\text{eddy}}$ sofort beruhigt, bis das Fenster bei $|\Delta y| < 0.2\text{ px} \land |v| < 1.5\text{ px/s}$ satt einrastet – begleitet von einem kurzen `140 ms` warmen Kupfer-Induktionsschimmer (`u_lock_pulse`) entlang der Mac-mini-Rahmenkante.

2. **Zero-Re-Render-Umsetzung über die Hardware-Plane-Register auf dem A1278 (`SPRLINOFF_A` / `SPRPOS_A` + `CURAPOS`):**
   - Das gesamte Terminal-Fenster wird **ein einziges Mal** vor Beginn des Slide-Ins in die `SpriteOverlaySurface` gerendert; während der gesamten 60-FPS-Physik-Transition kostet ein Animations-Tick **0 Shader-Draws und 0 Pixel-Kopien** im Fensterpuffer:
     - **Oberkante noch oberhalb des Bildschirms ($y < 0$):** Da `SPRPOS_A` (`0x7028C`) vorzeichenlose Bildschirmkoordinaten erwartet, setzt `IntelGen7GpuStrategy` (analog `ivb_update_plane` im Linux-`i915`-Treiber) `SPRPOS_A = (0 << 16) | panel_x`, die sichtbare Teilhöhe `vis_h = panel_h + y` in `SPRSIZE_A` (`0x70290`) und den Zeilen-Startversatz **`SPRLINOFF_A` (`0x70284`) = `(-y) * spr_stride_bytes`**!
     - **Vollständig im Sichtfeld ($y \ge 0$, inkl. Overshoot & Magnet-Rücksprung):** `SPRLINOFF_A = 0`, volle `SPRSIZE_A = ((panel_h - 1) << 16) | (panel_w - 1)`, `SPRPOS_A = (y << 16) | panel_x` + VBlank-Trigger `SPRSURF_A` (`0x7029C`).
     - **Mitfahrende `Cursor Plane` (`Z = 2`):** `CURAPOS` (`0x70088`, unterstützt negative Y-Werte nativ über Sign-Magnitude-Bit 31) führt `cursor_screen_y = y(t) + cursor_rel_y` synchron mit, sodass der glühende Ember-Cursor während Einschub, Overshoot und Magnet-Snap-Back wie auf dem Papier festgeschweißt mitgleitet!

---

## 5. Teil III – Schritt-für-Schritt-Konzept für jedes Mockup-Element (inkl. QEMU-Test pro Stufe)

Alle **neun Stufen (`Stufe 0` bis `Stufe 8`)** sind einzeln baubar und **vollständig in QEMU ohne echte Hardware** testbar. Über den Diagnose-Befehl `gpu plane solo <primary|sprite|cursor>` sowie `light time <HH:MM>` / `light sweep` lassen sich jede Display-Plane und jeder Sonnenstand isoliert in QEMU verifizieren.

```mermaid
flowchart TD
    S0["Stufe 0: TtySessionServer + ferrum-hal-gpu 3-Plane-Skeleton\n(Primary/Sprite/Cursor + CMOS-RTC + Gen7-Validator)"] --> S1["Stufe 1 [E0+E1]: Primary-Plane-Funken + Sprite-Plane-Fenster\ninkl. Magnet-Slide-In & Mac-mini-Squircle-Ecken"]
    S1 --> S2["Stufe 2 [E2]: Breiter rosttexturierter 11.5px-Rahmen\n(Mac-mini-G2-Squircle & 4-Oktaven-Rost-Patina)"]
    S2 --> S3["Stufe 3 [E3]: HUD Header Krabben-Sprite, ϜerrumΩΣ\n& 3 Apple-'Liquid Glass'-Kapsel-Widgets"]
    S3 --> S4["Stufe 4 [E4]: ~15pt JetBrains Mono (12x26) -> RG8Unorm-Atlas\n(Normal = flach, NUR Bold = 3D-Acryl-Impasto + Sonnenbogen)"]
    S4 --> S5["Stufe 5 [E5]: Strukturelle Rex-Split-Cards\n(Hardware Summary | UEFI Memory Map)"]
    S5 --> S6["Stufe 6 [E7]: Ember-Glow-Cursor exklusiv in der\nHardware Cursor Plane (Z=2, 64x64 ARGB8888)"]
    S6 --> S7["Stufe 7 [E8]: Live-Telemetrie-Footer (inkl. Licht/Plane-Info)\n& Pulsierende Session-Status-LED"]
    S7 --> S8["Stufe 8 [E6]: Interaktiver TTY-Viewport, Diagnose-Shell &\n2-Plane-Exception-Modus (SPRCTL_A=0, 256x256 Cursor-Krabbe @ Mitte)"]
```

---

### Stufe 0 — Fundament: `TtySessionServer`, CMOS-RTC & `ferrum-hal-gpu` 3-Plane-Skeleton

- **Ziel:** Das Rex-TTY-Backend (`crates/kernel/src/tty/`), der Ring-0-CMOS-RTC-Reader (`0x70`/`0x71`) und das neue Crate `crates/hal-gpu` mit allen drei Display-Planes (`Primary`, `SpriteOverlay`, `Cursor`) stehen.
- **Umsetzung:**
  - `TtySessionServer`, `LineDiscipline`, `VtParser` und `SerialTtyClient` (`COM1` mit 16550-Presence-Check).
  - `ferrum-hal-gpu`: PCI-Probe auf `[00:02.0]` (erkennt `8086:0166` A1278 HD 4000, `8086:0126` HD 3000, `8086:162B` Iris 6100, `1234:1111` QEMU `bochs-display`, `1af4:1050` `virtio-gpu`), Initialisierung der 3 Plane-Surfaces, `SoftwareDisplayPipeA`-Scanout-Compositor für QEMU, `Gen7BatchValidator` (prüft `RCS`, `GGTT`, `DSPA*`, `SPRA*`, `CURA*`) und Ring-0-MTRR-Abfrage (`WC`/`UC`).
- **QEMU-Test (ohne echte Hardware):**
  - Headless-QEMU startet in Phase C, zeigt Test-Rechtecke auf `Primary` (Blau), `SpriteOverlay` (Kupfer) und `Cursor` (Bernstein) in korrekter Z-Überdeckung (`Z=2 > Z=1 > Z=0`), meldet auf `COM1` die gelesene CMOS-RTC-Uhrzeit und besteht `gen7-3plane-dry-run: PASS`.

---

### Stufe 1 — `[E0]` Hintergrund in der `Primary Plane` (`Z=0`), `[E1]` Matte-Paper Smoked-Glass in der `SpriteOverlay Plane` (`Z=1`) & Physikalischer Magnet-Slide-In

- **Mockup-Bezug:** Lebende Rost-Funken und PCB-Bahnen im Hintergrund, darüber das vom oberen Bildschirmrand herabgleitende, leicht überschwingende und magnetisch in der Mitte einrastende Rauchglas-/Kartonpapier-Fenster (`1200×728 px`, ~94 % × 91 %) mit vier transparent freigestellten Apple-Continuous-Curvature-Außenecken ($L_4$-Superellipse, $R_c = 30/60\text{ px}$).
- **3-Plane-, Physik- & Shader-Konzept:**
  - **`Primary Plane` (`Z = 0`):** Der bestehende Hintergrund-Animator (`BootScreenRenderer::tick_background_only`) arbeitet direkt und unbeschnitten auf `Primary` (`DSPASURF`). Weil das Terminal-Fenster auf `Z = 1` darüberliegt, verdeckt die Display-Engine alle hinter dem Fenster fliegenden Funken von selbst!
  - **`SpriteOverlay Plane` (`Z = 1`) + Magnet-Kinematik:** Integriert pro Frame `MagneticSpringDamper::step(now_tsc)` (Abschnitt 4.6) von $y(0) = -H_{\text{panel}} - 10$ über den `+22..24 px`-Overshoot bis zum magnetischen Lock auf $y_{\text{target}}$ und aktualisiert `SPRLINOFF_A`, `SPRPOS_A`, `SPRSIZE_A` und `SPRSURF_A`.
  - **Fragment-Shader `FS_SMOKED_PAPER_GLASS` (rendert einmalig in `RenderTarget::SpriteOverlay`):**
    1. Wertet die $G^2$-stetige Mac-mini-Superellipsen-SDF $d_{\text{euclid}}(p)$ aus Abschnitt 4.5 aus: Für Pixel außerhalb der vier Squircle-Ecken ($d_{\text{euclid}} > 0.5$) schreibt der Shader `alpha = 0` bzw. `SPRKEYVAL_A` (`0x00FF_00FE`), sodass an den 4 Außenecken die `Primary Plane` unverfälscht durchscheint.
    2. Für $d_{\text{euclid}} \le 0.5$: Sampelt den statischen Hintergrund `tex_backbuffer` (`anim.backbuffer_addr`, **0 VRAM-Reads**!) bei `16 %` Helligkeit, mischt den tiefen Obsidian-Grundton `#090C12` hinzu und moduliert eine feine, deterministische **matte Büttenpapier-Mikrokörnung** (`paper_grain(x, y) ∈ [-0.012, +0.012]`, leicht schräg mit $\vec{L}(t)$ schattiert), auf der die Acrylfarbe in Stufe 4 plastisch haftet.
- **QEMU-Test:**
  - Mehrpunkt-`screendump`-Serie während der Slide-Transition (sowie reproduzierbar über den TTY-Befehl `gpu slide`) prüft die physikalische Bahnkurve: `y(150 ms) < 0` (Top-Clipping via `SPRLINOFF`), `y(440 ms) > y_target + 18 px` (echter Trägheits-Overshoot ohne Berührung der Unterkante), `y(600 ms) < y_target - 2 px` (magnetischer Snap-Back) und `y(850 ms) == y_target` (exakter Lock-In mit **`inner_diff == 0 px`** gegenüber den Rand-Funken).

---

### Stufe 2 — `[E2]` Breiter rostiger Schmiedeeisen-Außenrahmen (`11,5 px`, Apple Mac-mini Continuous Curvature) & Divider Chrome (`SpriteOverlay Plane`)

- **Mockup-Bezug:** Massiver, deutlich als rostiges Schmiedeeisen erkennbarer `11,5 px` (`23 px` Retina) Außenrahmen mit vier $G^2$-stetigen Mac-mini-Außenecken ($R_c = 30/60\text{ px}$) sowie die zwei horizontalen `1,5 px` Rost-Kupfer-Trennlinien für Header und Footer.
- **GPU-Pipeline-Konzept:**
  - `3× UiRectInstance` in `RenderTarget::SpriteOverlay` mit **`FS_SDF_RUSTY_FORGE_FRAME`** ($d_{\text{euclid}} \in [-11.5, 0.0]$ mit 3D-Fasen-Profil, innerer Schattenfuge, 4-Oktaven-Rost-/Pitting-FBM und kubischem Mac-mini-Normalenverlauf).
  - **Tageszeit-gekoppelte Metall- & Rost-Beleuchtung:** Blanke Eisenpartien reflektieren das wandernde Sonnenlicht $\vec{L}(t)$ glänzend, während oxidierte Rostinseln rau und matt streuen.
- **QEMU-Test:**
  - Automatisierter `screendump`-Test prüft die exakte `11,5 px`-Rahmenbreite über Geraden und $45^\circ$-Mac-mini-Scheitel, verifiziert die Varianz der Rost-Textur auf dem Rahmen (`stddev_rgb > threshold`, kein flacher Einfarb-Rand!) und prüft die Lichtreaktion bei `light time 08:00` vs. `17:30`.

---

### Stufe 3 — `[E3]` HUD-Header: Krabben-Emblem, Brand-Wortmarke `ϜerrumΩΣ` & 3 Apple-„Liquid Glass“-Widgets (`SpriteOverlay Plane`)

- **Mockup-Bezug:** Oben links das originale Ferrum-Zahnrad+Krabben-Logo (`[🦀]`) mit `ϜerrumΩΣ Kernel Console v0.3.0`, rechts oben die drei schwebenden Status-Kapseln `MacBookPro9,2 · A1278`, `Ivy Bridge · AVX` und `CPL0 · CLI` im Stil von **Apples „Liquid Glass“** (bewusster edler Materialkontrast zum rauen rostigen Schmiedeeisen-Rahmen!).
- **GPU-Pipeline-Konzept:**
  1. **Header-Emblem & Wortmarke:** `tex_crab_logo` (`64×64` `Rgba8Unorm`) über `FS_TEXTURED_SPRITE` (`Linear`); `ϜerrumΩΣ` als `BOLD`-Glyphen mit vollem 3D-Acryl-Impasto-Relief.
  2. **3 Apple-„Liquid Glass“-Widgets (`ShaderProgramId::AppleLiquidGlass` / `FS_APPLE_LIQUID_GLASS`):**
     - **Konvexes Meniskus-Linsenprofil:** Berechnet aus dem SDF-Randabstand der Kapsel ($R_c = H_{\text{pill}} / 2$) eine nach außen gekrümmte 3D-Glasnormale $\vec{n}_{\text{glass}} = (n_x, n_y, n_z)$.
     - **Optische Hintergrund-Refraktion & Dispersion:** Bricht den darunterliegenden Header-Hintergrund über $\Delta \text{uv} = -\vec{n}_{xy} \cdot k_{\text{refract}}$ mit subtiler chromatischer RGB-Randdispersion (`1.12 / 1.00 / 0.88`).
     - **Frosted-Tint, nasser Specular-Rim & Gegenkanten-Kaustik:** Kombiniert einen transluzenten Milchglas-Körper (dezent getönt in Eisblau, Bernstein-Kupfer bzw. Smaragd) mit einem hellen, an $\vec{L}(t)$ ausgerichteten **Wet-Glass-Specular-Bogen**, einer gegenläufigen internen **Fresnel-/Kaustik-Lippe** $(1 - n_z)^{2.1}$ an der gegenüberliegenden Kapselkante sowie einem weichen Schwebe-Schatten darunter.
     - Innerhalb der Kapseln sitzen die Text-Labels (`MacBookPro9,2 · ` flach + **`A1278`** Bold-Acryl, `Ivy Bridge · ` flach + **`AVX`** Bold-Acryl, **`CPL0 · CLI`** Bold-Acryl).
- **QEMU-Test:**
  - `screendump` verifiziert an den drei Header-Widgets die optische Hintergrund-Brechung, den hellen Specular-Glanzbogen + gegenüberliegenden Kaustik-Rand sowie `FerrumOS`-ASCII auf `COM1`.

---

### Stufe 4 — `[E4]` Admin-freundliche ~15 pt Typografie (`12×26 px`) & Bold-exklusives 3D-Acryl-Impasto-Shading (`SpriteOverlay Plane`)

- **Mockup-Bezug:** Große, für ältere/erfahrene Admins mühelos lesbare ~15 pt Konsolenschrift (`94×22` Zellen auf `1280×800`), bei der normaler Text ruhig und flach bleibt und **nur `BOLD`-Glyphen** als plastische 3D-Acrylfarbe mit Sonnenbogen-Glanz und Kontaktschatten hervorstechen.
- **Umsetzung:**
  1. **Offline-Konverter `scripts/gen-jetbrains-spline-font.py` + `THIRD_PARTY_NOTICES.md` (SIL OFL-1.1):** Konvertiert `JetBrainsMonoNL-Regular.ttf` und `JetBrainsMonoNL-Bold.ttf` (+ synthetisches `U+03DC Ϝ` in Regular & Bold) deterministisch in `#![no_std]`-Spline-Bytecode.
  2. **2-Kanal-Rasterizer (`12×26 px` Non-Retina / `24×52 px` Retina + `2 px` Gutter) → `tex_glyph_atlas` (`RG8Unorm`):**
     - `Regular`-Slots (`BOLD == 0`): Baken ausschließlich `R8 = Coverage α` (`G8 = 0`).
     - `Bold`-Slots (`BOLD != 0`): Baken `(R8 = Coverage α, G8 = Acryl-Meniskus-Höhe h)`.
  3. **`LightingRig` (`lighting.rs`) & Dual-Path-Shader `FS_ACRYLIC_IMPASTO_GLYPH`:**
     - `BOLD == 0` → 1-Tap flacher Mattdruck (`0` Schatten, `0` Specular).
     - `BOLD != 0` → 5-Tap 3D-Acryl-Impasto-Relief (Höhen-Normalen $\vec{N}$, Blinn-Phong-Glanzgrat unter $\vec{L}(t)$ und gerichteter Kontaktschatten auf dem matten Papierglas).
- **QEMU-Test (Bold-vs.-Regular- & 4-Zeiten-Lichtprüfung ohne echte Hardware!):**
  - Prüft per `screendump`-Pixelanalyse an einem Testpaar aus identischem Buchstaben in `Regular` vs. `Bold`:
    - `Regular`-Buchstabe besitzt exakt **0 Schattenpixel** außerhalb seiner Silhouette und homogene Pigmentfarbe im Inneren.
    - `Bold`-Buchstabe zeigt bei `light time 07:00`, `12:00`, `17:30` und `23:00` die exakt mit dem Sonnenbogen wandernde Glanzflanke samt gegenüberliegendem Kontaktschatten (bzw. nachts die warmweiße `~2900 K` Oberkanten-Lichtlippe von oben hinter dem Benutzer).

---

### Stufe 5 — `[E5]` Strukturelle Rex-Split-Cards (`HARDWARE & PROTECTION SUMMARY` | `UEFI PHYSICAL MEMORY MAP`) (`SpriteOverlay Plane`)

- **Mockup-Bezug:** Die zweispaltige abgerundete Split-Card mit eingelassenen Kupfer-Überschriften und echtem Hardware-/Memory-Map-Bericht.
- **Umsetzung:**
  - `diag.rs` liest SMBIOS, CPUID, `CR0/CR4/XCR0`, `RSDP` und die UEFI-Memory-Map aus und legt die Split-Card als strukturelles Sub-Pane im `TtyMuxTree` an.
  - Die GPU-Pipeline rendert den abgerundeten Kupferrahmen mit Titel-Cutout über `FS_SDF_ROUNDED_FRAME` (inkl. subtiler Acryl-Erhabenheit ohne Naht-Schatten an Box-Drawing-Stoßkanten).
- **QEMU-Test:**
  - `screendump`- und `COM1`-Abgleich bei `-m 512M` vs. `-m 1024M` bestätigt lückenlose Rahmenlinien und exakte MiB-/Seitenzahlen.

---

### Stufe 6 — `[E7]` Atmender „Ember Glow“ Kupfer-Glut-Cursor in der `Cursor Plane` (`Z=2`, vorbereitet für 256×256 Exception-Morph)

- **Mockup-Bezug:** Der glühende Kupfer-/Bernstein-Cursor mit radialem Bloom-Halo bei `ferrum@a1278 / › ▊`.
- **Hardware-Cursor-Plane-Konzept:**
  - **Exklusives RenderTarget:** Statischer `256×256`-Premultiplied-`ARGB8888`-Puffer (`256 KiB` in `.bss`), der im Normalbetrieb im schnellen `64×64`-Hardware-Modus (`MCURSOR_MODE_64_ARGB_AX = 0x27` auf A1278/QEMU bzw. `128×128` `0x22` auf Retina) betrieben wird und im Exception-Fall ohne Reallokation sofort als `256×256`-Fehler-Krabbe (`MCURSOR_MODE_256_ARGB_AX = 0x23`) dient.
  - **Fragment-Shader `FS_EMBER_CURSOR`:**
    - Rendert den abgerundeten Glut-Kern (`#FFD08A` → `#E87424`) + weichen exponentiellen Kupfer-Halo (`exp(-d * 0.55)`) direkt als **Premultiplied `ARGB8888`** in die Cursor-Textur, moduliert mit der `RDTSC`-Cosinus-Atmungskurve (`1.0` Vollglut während des Tippens!).
    - Steht der Cursor auf einem sichtbaren Zeichen (`cursor.under_cell.codepoint != ' '`), stanzt der Shader das Zeichen aus `tex_glyph_atlas` dunkel-invertiert (`#120B07`) in den heißen Glut-Kern, sodass der Buchstabe unter dem Hardware-Cursor gestochen scharf lesbar bleibt.
  - **Zero-Copy-Bewegung:** Rückt der Cursor beim Tippen weiter, aktualisiert der Treiber auf `IntelGen7` lediglich `CURAPOS` (`0x70088`: `panel_pos + cell_pos - halo_offset`) + Trigger `CURABASE` (`0x70084`) – die **`SpriteOverlay Plane` (`Z=1`) wird beim Bewegen oder Atmen des Cursors zu 0 Bytes verändert**!
- **QEMU-Test:**
  - `gpu plane solo cursor` zeigt auf transparentem Grund isoliert das `64×64`-Glut-Quad samt Halo; ein Hash über die gesamte `SpriteOverlaySurface` vor und während 60 Frames Cursor-Atmung und Cursor-Bewegung beweist **`sprite_plane_bytes_changed == 0`**!

---

### Stufe 7 — `[E8]` Live-Telemetrie-Footer & Pulsierende Session-Status-LED `●` (`SpriteOverlay Plane`)

- **Mockup-Bezug:** Untere Statuszeile mit grüner LED `●`, Uptime/TSC, freiem RAM, Grafik-/Plane-Metrik, HDA-Status und Input-Kanal.
- **Umsetzung (10-Hz-Partial-Update nur im unteren Footer-Streifen der `SpriteOverlay Plane`):**
  - SDF-Status-LED `●` gekoppelt an den Rex-`TtySessionState` (`Idle` Smaragdgrün, `Working` Bernstein, `Blocked` Eisblau).
  - Segmente: `UP HH:MM:SS.cc (TSC xxxx.x MHz)` | `RAM xxxx MiB free` | `GPU <Gen7·3P | Soft·3P> [WC · xx µs]` | `LIGHT <HH:MM SUN/NIGHT>` | `HDA <PLAY|IDLE> (ur=0)` | `COM1: READY` (bzw. `TTY0: LOCAL`).
- **QEMU-Test:**
  - Zwei `screendump`s im Abstand von 2 Sekunden bestätigen hochzählende Uptime, Live-Framezeit in `µs`, erkannte RTC-Lichtphase und `HDA PLAY -> IDLE (ur=0)`.

---

### Stufe 8 — `[E6]` Interaktiver TTY-Viewport, Diagnose-Shell & 2-Plane-Exception-Modus (`SPRCTL_A = 0` + zentrale Cursor-Fehler-Krabbe)

- **Mockup-Bezug:** Zweifarbiger Prompt `ferrum@a1278 / › `, Tabellen-Ausgaben für `idt` und `mem --top`, flüssiges `O(1)`-Ring-Scrolling im Scissor-geclippten Viewport und farbige Fault-Trigger.
- **Diagnose-Befehlssatz im TTY-Backend (`diag.rs`):**
  - `help`, `sys`, `mem`, `mem --top`, `idt`, `audio`, `tty`, `clear`
  - `gpu` | `gpu slide` (wiederholt live den Magnet-Slide-In!) | `gpu plane status` | `gpu plane solo <primary|sprite|cursor|all>` | `gpu --test-gen7` (voller A1278-PRM-Selbsttest aller 3D- & 3-Plane-Register in QEMU!)
  - `light` | `light time <HH:MM>` | `light sweep` (24-Stunden-Sonnenbogen + Nachtlicht-Demo in 8 s!) | `light auto`
  - `trap bp` (**blau**) | `trap panic` (**gelb**) | `trap gp` / `trap pf` (**lila**):
    Ruft in `panic.rs` sofort `gpu::enter_exception_plane_mode(severity)` auf:
    1. **`SPRCTL_A` wird komplett deaktiviert** (nur `Primary Plane` + `Cursor Plane` bleiben aktiv).
    2. **Die `Cursor Plane` schaltet auf `256×256` `ARGB8888` (`MCURSOR_MODE_256_ARGB_AX`) um**, ersetzt den Ember-Glow-Cursor durch die in der Schweregrad-Farbe getönte **Fehler-Krabbe** und platziert sie per `CURAPOS` **exakt in der Mitte des Bildschirms** `((width - 256) / 2, (height - 256) / 2)`.
    3. HDA-DMA wird gestoppt und auf der `Primary Plane` erscheinen vor dem restaurierten dunklen Hintergrund unterhalb der zentrierten Cursor-Krabbe (`y >= 67 %`, 0 px Überlapp) die großen Brand-Spline-Zeilen (`BP BREAKPOINT`, `GP FAULT`, `PF PAGE FAULT`, `KERNEL PANIC` ohne `#`).
- **QEMU-Gesamtabnahme:**
  - `scripts/test-console-qemu.py` testet den kompletten Mockup-Ablauf (`idt`, `mem --top`, `light sweep`, `gpu --test-gen7`, > 200 Zeilen Scroll-Stresstest) sowie alle drei Crash-Farben (`trap bp`, `trap panic`, `trap gp`) und prüft dabei explizit: `spr_enabled == false`, `cur_mode == 256x256_ARGB`, `cur_pos == screen_center` und `solo cursor` enthält die farbig getönte Fehler-Krabbe!

---

## 6. Teil IV – Dateistruktur, Speicherbilanz (M3) & Evolutionspfad (M4–M14)

### 6.1 Geplante Dateien im Workspace

| Pfad | Verantwortung |
|---|---|
| `Cargo.toml` & `Makefile` | Neues Workspace-Crate `crates/hal-gpu` + Test-/Clippy-Matrix (`softpipe`, `intel-gen7`, `softpipe,intel-gen7`). |
| `THIRD_PARTY_NOTICES.md` *(neu)* | Copyright © JetBrains s.r.o. & Lizenztext **SIL Open Font License 1.1 (OFL-1.1)**. |
| `scripts/gen-jetbrains-spline-font.py` *(neu)* | Deterministischer Python-3-Stdlib-Konverter (`JetBrainsMonoNL-Regular.ttf` + `JetBrainsMonoNL-Bold.ttf` + `U+03DC Ϝ` → `jetbrains_mono_data.rs`, `--check`). |
| `scripts/gen-intel-gen7-shaders.py` *(neu)* | Offline-Assembler & PRM-Validator für die 6 Intel-Gen7-EU-Pixel-Shader (`SmokedPaperGlass`, `RustyForgeFrame`, `AppleLiquidGlass`, `TexturedSprite`, `AcrylicImpastoGlyph`, `EmberCursor`, `--check`). |
| `scripts/test-console-qemu.py` *(neu)* | Automatisierte Headless-QEMU-Testsuite für alle 3 Display-Planes, 11,5-px-Rost-Rahmen, Liquid-Glass-Refraktion, ~15pt Bold-vs.-Regular-Acryl-Shading, Stufen `0..8` & 2-Plane-Exception-Cursor-Morph. |
| `assets/forge_glass_console_mock.png` & `assets/forge_glass_console_transition.gif` | Statisches `1280×800`-Detail-Mockup & animiertes `960×600`-3-Plane-Transition-GIF (~15pt Schrift, Bold-only Acryl-Relief, 11,5-px-Rost-Bezel, Apple-Liquid-Glass-Widgets & Magnet-Slide-In). |
| `crates/hal-gpu/Cargo.toml` & `src/{lib.rs, planes.rs, physics.rs, lighting.rs, shaders.rs, softpipe.rs}` *(neu)* | `#![no_std]` GPU-HAL (nur `ferrum-common`): 3-Plane-API (`Primary`, `SpriteOverlay`, `Cursor`), `MagneticSpringDamper`-Physik, Mac-mini-$L_4$-Rost-Bezel, `AppleLiquidGlass`-Refraktion, `LightingRig`-Mathematik, die 6 Shader-Programme sowie `SoftGpuPipelineStrategy` + `SoftwareDisplayPipeA`. |
| `crates/hal-gpu/src/gen7/{mod.rs, regs.rs, ggtt.rs, planes.rs, state.rs, batch.rs, eu_kernels.rs, validator.rs}` *(neu)* | Primäres Hardware-Backend für **A1278 (`8086:0166` Intel HD 4000)**: `GTTMMADR`/`FORCEWAKE_MT`, `GGTT` ab `64 MiB`, `DSPA*`/`SPRA*`/`CURA*` Hardware-Planes, `3DPRIM_RECTLIST`-`RCS`-Pipeline, `enter_exception_plane_mode()`, Watchdog & `Gen7BatchValidator`. |
| `crates/hal/Cargo.toml` & `src/{lib.rs, video/mod.rs}` | `gpu-*`-Features, Re-Export `pub use ferrum_hal_gpu as gpu;` und Ring-0-Freigabe von `inspect_framebuffer_caching`. |
| `crates/kernel/src/tty/{mod.rs, ldisc.rs, vt.rs, mux.rs, serial_client.rs}` *(neu)* | Rex-inspiriertes TTY-Session- & Pane-Multiplexer-Backend + `kprint!`/`kprintln!`. |
| `crates/kernel/src/graphics/{mod.rs, cmos_rtc.rs, jetbrains_mono_data.rs, jetbrains_mono.rs, atlas.rs, forge_client.rs, diag.rs}` *(neu)* | Ring-0-CMOS-RTC, `RG8Unorm`-Acryl-Höhen-&-Coverage-Rasterizer, `ForgeConsoleClient` (bespielt getrennt `SpriteOverlay` & `Cursor Plane`) und System-/Memory-Map-/GPU-/Licht-Diagnose. |
| `crates/kernel/src/{platform.rs, panic.rs, main.rs}` | 16550-UART-Check, `gpu::enter_exception_plane_mode()` (`SPRCTL_A = 0` + `256×256` zentrale Cursor-Krabbe) im Exception-/Panic-Pfad, früher `TtySessionServer`-Start vor Phase A und 3-Plane-Loop in Phase C. |

---

### 6.2 Statische Speicherbilanz in Milestone M3 (`0 Bytes Heap`, `0 Bytes` `.bss` auf Disk)

Durch die modellspezifischen Kernel-Builds (`target-a1278` für `1280×800` vs. `target-a1425`/`target-a1502` für `2560×1600` Retina) werden die statischen Plane-Puffer in `.bss` exakt passend dimensioniert:

| Ressource | Sektion | `a1278-kernel.img` (`1280×800` & QEMU) | Retina-Kernel (`2560×1600`) |
|---|---|---|---|
| `jetbrains_mono_data.rs` (Regular + Bold) + 6 Gen7-EU-Shader | `.rodata` (nur Kernel) | ~135 KiB (`+0 B` in `BOOTX64.EFI`) | ~135 KiB |
| `TtySessionServer` (Scrollback, Split-Panes, Ringe) | `.bss` | ~520 KiB | ~520 KiB |
| `tex_glyph_atlas` (`RG8Unorm`, ~15pt: `16×30` bzw. `28×56` inkl. `2 px` Gutter) | `.bss` (`4-KiB`-aligned für `GGTT`) | `512 KiB` (`512×512 × 2 B`, 544 Slots) | `2.048 KiB` (`1024×1024 × 2 B`, 648 Slots) |
| **`Primary Plane` (`Z=0`)** | Nutzt `FramebufferInfo.base` (`DSPASURF`) | **`+0 KiB`** | **`+0 KiB`** |
| **`SpriteOverlay Plane` (`Z=1`)** (64-Byte-Stride-aligned, `1200×728` / `2400×1456`) | `.bss` (`4-KiB`-aligned für `GGTT`) | `3.456 KiB` (`1216×728 × 4 B`) | `13.824 KiB` (`2432×1456 × 4 B`) |
| **`Cursor Plane` (`Z=2`)** (`64/128` Normal → `256×256` Exception-Krabbe) | `.bss` (`16-KiB`-aligned für `GGTT`) | `256 KiB` (`256×256 × 4 B` `ARGB8888`) | `256 KiB` (`256×256 × 4 B` `ARGB8888`) |
| Batch-/Vertex-/State-Heaps + `tex_crab_logo` | `.bss` (`4-KiB`-aligned für `GGTT`) | ~384 KiB | ~384 KiB |
| **Gesamter statischer RAM-Bedarf** | `.rodata` + `.bss` | **~5,0 MiB** (< 1 % in 512-MiB-QEMU) | **~16,6 MiB** (< 0,2 % bei 8–16 GiB Mac) |

---

### 6.3 Nahtloser Ausbaupfad (M4 bis M14 `v1.0`)

- **M4 (Paging, Heap & `ZoneNormal`-Auslagerung):** Eigene Seitentabellen mappen `GMADR` / GOP-Scanout als **PAT `Write-Combining (WC)`** und `BAR0`-MMIO (`HDA`, `GPU`) als **`Uncacheable (UC)`** *(umgesetzt in M4, QEMU-Framezeit `1.881 µs → ~1.072 µs`)*. Im nächsten Schritt ([`console-heap-plan.md`](console-heap-plan.md)) werden Scrollback/History (`VecDeque<String>`), Formatierungs-Puffer (`String`/`format!`), `GLYPH_ATLAS`, `FOOTER_BAND_BUF` und `SPRITE_OVERLAY_BUF` (via `MAX_ORDER = 12` = `16 MiB`) nach **`ZoneNormal` (`>= 4 GiB`, mit `DMA32`-Fallback)** ausgelagert, wodurch `.bss` auf **alle drei Kernels auf `~370 KiB`** sinkt (Minimal-RAM: `512 MiB` Non-Retina / `1 GiB` Retina). `CURSOR_PLANE_BUF` (`256 KiB`) bleibt für `IST1`-Exceptions statisch in `.bss`.
- **M6/M7 (USB-HID-Tastatur):** Der MacBook-USB-Tastaturtreiber speist Tastenanschläge einfach in `TtySessionServer::push_input_bytes(...)` ein – die Hardware-`Cursor Plane` (`CURAPOS`) und der 3D-Acryl-Text auf der `SpriteOverlay Plane` reagieren sofort ohne Client-Umbau.
- **M12–M14 (Nerd Font & `v1.0`-Shell):** Nerd-Font-Glyphen durchlaufen beim Laden denselben 2-Kanal-Atlas-Pfad (regulär flacher Mattdruck, im `BOLD`-Schnitt automatisch mit **3D-Acryl-Impasto-Relief** unter dem Tageszeit-Sonnenbogen).

---

## 7. Verifikations- & Abnahmeplan

1. **Host-Tests & Reproduzierbarkeit:**
   - `python3 scripts/gen-jetbrains-spline-font.py --check` & `python3 scripts/gen-intel-gen7-shaders.py --check`
   - `make test`, `make check`, `make clippy` (`-D warnings` über alle Feature-Kombinationen von `ferrum-hal-gpu` und alle 3 Modell-Kernel): Prüft insbesondere die `LightingRig`-Sonnenbogen-Kurve (`06:00` links-oben → `12:00` hoch → `18:00` rechts-unten), den Dämmerungs-Übergang ins warmweiße Nachtlicht (`2900 K`, $\vec{L} = \text{norm}(0, -0.42, 0.91)$), das Bold-exklusive `RG8Unorm`-Acryl-Höhenfeld (`G8 == 0` für `Regular`), die 3-Plane-Isolation und den `Gen7BatchValidator`.
2. **Vollständige QEMU-Verifikation ohne echte Hardware (`python3 scripts/test-console-qemu.py`):**
   - Isolierte Plane-Prüfung (`gpu plane solo primary|sprite|cursor`), `0 Bytes` Sprite-Plane-Mutation bei Cursor-Bewegung/Atmung, analytischer $G^2$-Superellipsen- & Rosttextur-Test des `11,5 px` breiten Mac-mini-Außenrahmens ($n=4$ vs. $n=2$, $R_c = 30\text{ px}$), Refraktions-/Specular-Prüfung der drei Apple-„Liquid Glass“-Header-Widgets, ~15-pt-Bold-vs.-Regular-Test (`0` Schattenpixel bei `Regular`, 4-Tageszeiten-Pixel-Gradiententest des 3D-Acryl-Reliefs bei `BOLD` für `07:00`, `12:00`, `17:30`, `23:00`), `gpu --test-gen7` (`PASS`) sowie der 2-Plane-Exception-Übergang (`SPRCTL_A = 0`, `Cursor Plane` morpht auf `256×256` Fehler-Krabbe in der Bildschirmmitte über der `Primary Plane`) bei `trap bp` / `trap panic` / `trap gp`.
3. **Echte Hardware (nur auf separatem Test-USB-Stick über `./scripts/update-usb-efi.sh`):**
   - **Primärziel MacBook Pro A1278 (`MacBookPro9,2`, `8086:0166`):** Verifikation der drei echten Intel-Gen7-Hardware-Planes (`DSPASURF` Funken + `SPRSURF_A` ~15-pt-Konsole mit `11,5 px` Rost-Rahmen, Liquid-Glass-Widgets & Mac-mini-Ecken + `CURABASE` Hardware-Glut-Cursor), korrekter RTC-Tageszeit-Lichteinfall und fehlerfreier `⌫`-Exception-Modus (`SPRCTL_A` aus, `256×256` lila Hardware-Cursor-Krabbe zentriert über dem `Primary Plane`-Fehlerbanner).
   - **Sekundärziele A1425 (`8086:0166` Retina) & A1502 (`8086:162B` Retina):** HiDPI-Prüfung der ~15-pt-Typografie (`24×52 px` Zellen, `28×56 px` Atlas-Slots inkl. `2 px` Gutter), des `23 px` Rost-Bezels und des Bold-exklusiven Acryl-Reliefs.
