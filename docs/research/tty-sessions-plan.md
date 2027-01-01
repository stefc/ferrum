# Plan: 8 gerichtete TTY-Sessions (Kompass-Workspace, Fullscreen & Vim-Befehlsmodus)

Dieser Plan beschreibt den Ausbau der reinen ANSI-TTY-Konsole in **FerrumOS** (`crates/kernel`,
`crates/hal-gpu`) zu einem Workspace mit bis zu **8 langlebigen, unabhängig gepufferten TTY-Sessions**,
angeordnet als **Windrose** rund um die Vollbild-Taste **`Cmd+A`**, inklusive 2D-Slide-Animationen,
Windrose-Footer, Fullscreen mit `-2 pt`-Schrift und einem Vim-ähnlichen `Esc`+`:`-Befehlsmodus.

> [!NOTE]
> Alle offenen Designentscheidungen (Abschnitt 8) sind abgestimmt und fest eingearbeitet. Bereit zur Umsetzung
> ab Phase 1.

---

## 1. Übersicht & Kompass-Geometrie

```mermaid
flowchart TD
    NW["Cmd+W (NW)<br/>(-1, -1)"] --- N["Cmd+E (N · System-Session)<br/>(0, -1)"] --- NE["Cmd+R (NE)<br/>(+1, -1)"]
    W["Cmd+S (W)<br/>(-1, 0)"] --- FS["Cmd+A<br/>Fullscreen (-2 pt)"] --- E["Cmd+D (E)<br/>(+1, 0)"]
    SW["Cmd+Y (QWERTZ) / Z (US)<br/>SW · (-1, +1)"] --- S["Cmd+X (S)<br/>(0, +1)"] --- SE["Cmd+C (SE)<br/>(+1, +1)"]
```

| Taste (`Cmd` = `Left/Right GUI`) | Richtung | Vektor `(dx, dy)` | Rolle |
| --- | --- | --- | --- |
| **`Cmd+E`** | Norden (`N`) | `(0, -1)` | **Initiale System-Session** (4 ANSI-Diagnoseboxen, `[SYS]`, `[MEMMAP]`, `[NVRAM]`, voller Telemetrie-Footer + Windrose) |
| **`Cmd+R`** | Nord-Ost (`NE`) | `(+1, -1)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+D`** | Osten (`E`) | `(+1, 0)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+C`** | Süd-Ost (`SE`) | `(+1, +1)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+X`** | Süden (`S`) | `(0, +1)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+Y`** *(Usage `0x1D`, US: `Cmd+Z`)* | Süd-West (`SW`) | `(-1, +1)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+S`** | Westen (`W`) | `(-1, 0)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+W`** | Nord-West (`NW`) | `(-1, -1)` | Reguläre TTY-Session (Footer: nur Windrose) |
| **`Cmd+A`** | — | — | Toggle **Fullscreen** für die aktive Session (Schrift `-2 pt`, Footer bleibt sichtbar) |
| **`Cmd+Q`** oder **`/exit`** | — | — | Aktive Session **endgültig schließen** und ihren Heap-Speicher freigeben |

> [!NOTE]
> **QWERTZ-Belegung (festgelegt):** Die Kompass-Tasten beziehen sich auf die physische Geometrie einer
> deutschen QWERTZ-Tastatur (`W-E-R / S-D / Y-X-C`). Süd-West liegt daher auf HID-Usage **`0x1D`**
> (beschriftet `Y` auf DE-ISO, `Z` auf US-ANSI).

---

## 2. Architektur & Datenmodell

### 2.1 Neue Module & Zustände (`crates/kernel/src/tty/manager.rs`)

Statt einer einzelnen `static mut TTY_SERVER` verwaltet ein `SessionManager` **8 feste Slots**
(`[Option<Box<TtySession>>; 8]` — Lazy-Allokation erst beim ersten Öffnen einer Richtung; beim Start wird nur
**`N` (`Cmd+E`)** angelegt):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CompassDir {
    North = 0,     // Cmd+E (System-Session)
    NorthEast = 1, // Cmd+R
    East = 2,      // Cmd+D
    SouthEast = 3, // Cmd+C
    South = 4,     // Cmd+X
    SouthWest = 5, // Cmd+Y (DE) / Cmd+Z (US), Usage 0x1D
    West = 6,      // Cmd+S
    NorthWest = 7, // Cmd+W
}

pub struct TtySession {
    pub dir: CompassDir,
    pub server: TtySessionServer, // eigener Scrollback (512 Zeilen), VtParser, ANSI-Style, LineDiscipline & History
    pub cwd: String,              // eigenes CWD, geerbt von der aktiven Session beim Öffnen
    pub dirty_full: bool,
}

pub struct SessionManager {
    slots: [Option<Box<TtySession>>; 8], // explizit None init (alloc_zeroed-Niche-Regel!)
    active: Option<CompassDir>,          // None = alle Fenster versteckt / Live-Hintergrund sichtbar
    fullscreen: bool,
    vim_mode: WindowCmdMode,             // Prompt | Normal | Command(String)
}
```

* **`alloc_zeroed`-Sicherheit:** Alle `Option<CompassDir>`- und `Option<Box<TtySession>>`-Felder werden in
  `init_runtime` explizit per `ptr::write(None)` bzw. `SessionManager::new()` initialisiert
  (`AGENTS.md`-Invariante).
* **Zustandserhalt & `cwd`-Vererbung:** Ein Richtungswechsel ändert nur `active` und stößt die Transition an —
  Scrollback, ANSI-Stil, History, Eingabezeile, Cursorposition, Scroll-Offset und `cwd` der verlassenen
  Session bleiben vollständig erhalten. Wird eine neue Session erstellt, erbt sie das aktuelle `cwd` der
  Session, aus der heraus sie gestartet wurde (oder `"/"`, falls keine Session aktiv war).
* **Sauberes Beenden (`/exit` oder `Cmd+Q`):**
  * `/exit` im Prompt (vor `execute_command` bzw. als `ShellAction::CloseSession(dir)`) und `Cmd+Q` geben
    `slots[dir]` komplett frei (`drop` → Heap-Speicher kehrt in den SLUB/Buddy zurück).
  * Danach gleitet die geschlossene Session in ihre eigene Richtung hinaus (z. B. `X` nach unten). Auch **`E`
    und die letzte offene Session** sind schließbar → anschließend bleibt der animierte Live-Hintergrund
    sichtbar, bis erneut ein `Cmd+<Richtung>` eine Session öffnet.
* **Tastatur-Routing (`input/event.rs` & `hud_loop.rs`):**
  * Vor `ldisc` prüft der Input-Router `ev.modifiers.gui() && !ev.modifiers.ctrl() && !ev.modifiers.alt()`
    (funktioniert auf Apple-`Cmd` und PC-`Super`/`Win` gleichermaßen, ohne dass Buchstaben in den Prompt
    leaken).
  * `Cmd+A/Q/W/E/R/S/D/Z/X/C` werden konsumiert; `Cmd+Left/Right` bleiben weiter `Home`/`End` (`MacDeIso`).

---

## 3. 2D-Slide-Übergänge (gekoppelte Dual-Buffer-Slides & Fullscreen-Crossfades)

### 3.1 Transitionsregeln

Für Zielrichtung `target` mit Einheitsvektor `(dx, dy) ∈ {-1, 0, +1}²`:

1. **Toggle-Hide** (`active == Some(target)`):
   * Die aktive Session gleitet im bestehenden `sprite_overlay_buf` **in Richtung `(dx, dy)`** aus dem
     Bildschirm (`(0, 0) → (dx * W, dy * H)`, `SlidePhase::Exit`; im Fullscreen `CrossfadeMode::FadeOut`),
     z. B. `Cmd+E` bei offenem `E` → **smooth nach oben (Norden) raus**.
   * `active` wird `None` (der animierte Live-Hintergrund bleibt sichtbar).
2. **Einblenden aus verstecktem Zustand** (`active == None`):
   * `target` wird bei Bedarf lazy erstellt, direkt in `sprite_overlay_buf` gerendert und gleitet **aus
     Richtung `(dx, dy)`** herein (`(dx * W, dy * H) → (0, 0)`, `SlidePhase::Enter`; im Fullscreen
     `CrossfadeMode::FadeIn`).
3. **Gekoppelter Dual-Buffer-Wechsel ohne Überlappung** (`active == Some(from)` mit `from != target`):
   * `start_coupled_switch` reserviert in
     [`crates/kernel/src/hud/transition.rs`](../../crates/kernel/src/hud/transition.rs)
     on-demand den zweiten Puffer `sprite_prev_buf` (`ensure_prev_sprite_buf` via `try_reserve_exact`,
     `~3,9 MiB` Non-Retina / `~15,6 MiB` Retina `<= 16 MiB` Buddy-`MAX_ORDER`), tauscht den bisherigen
     Panel-Inhalt per `core::mem::swap(&mut sprite_overlay_buf, &mut sprite_prev_buf)` in den
     Ausgangspuffer und rendert `target` in `sprite_overlay_buf`.
   * **Normal-Modus (`SlidePhase::Switch`):** Beide Puffer animieren über einen gemeinsamen
     `NormalizedSlideSpring` im Ein-Pass-RAM-Compositor (`blit_coupled_sprites_2d_ram`) mit
     Sicherheitsabstand ohne Überlappung: `from` gleitet nach `(-dx, -dy)` heraus, `to` gleichzeitig aus
     `(dx, dy)` herein, gefolgt von `SlidePhase::LockPulse` (`140 ms` Kupferschimmer).
   * **Fullscreen-Modus (`CrossfadeMode::Switch`):** `blit_crossfade_2d_ram` blendet `sprite_prev_buf` ohne
     VRAM-Reads nahtlos in `sprite_overlay_buf` über (`alpha_q8 ∈ 0..=256`).
   * **Idle-Freigabe & OOM-Fallback:** Sobald die Transition abgeschlossen ist (`SlidePhase::Idle`), gibt
     `release_prev_sprite_if_idle` `sprite_prev_buf` sofort wieder frei (ohne auf `open_count() == 0` zu
     warten, niemals während `Switch`/`Crossfade`/`Exit`/`Enter`/`LockPulse`). Scheitert `try_reserve_exact`
     auf fragmentiertem RAM, greift automatisch ein Single-Buffer-Fallback (`Enter`/`FadeIn`).
   * Beispiel aus der Anforderung: **`E` (N) ist offen, `Cmd+X` (S, `(0, +1)`) wird gedrückt** → `E`
     gleitet nach `(0, -H)` (**oben raus**), während `X` von `(0, +H)` (**von unten rein**) einläuft.
   * Diagonal-Wechsel (`W`, `R`, `Z`/`Y`, `C`) bewegen beide Panels gleichmäßig in X und Y.

### 3.2 Physik & Performance (`crates/hal-gpu/src/{physics,softpipe}.rs`, `crates/kernel/src/hud/transition.rs`)

* Ein einzelner normalisierter `NormalizedSlideSpring` (`MagneticSpringDamper`, Fortschritt `p ∈ [0.0, 1.0]`
  inkl. Overshoot, magnetischem Lock und `LockPulse`) treibt `Enter` und gekoppeltes `Switch`; `Exit` nutzt
  `exit_ramp_progress` (`EXIT_DURATION_S = 220 ms`).
* **Zero-VRAM-Read Dual-Buffer-On-Demand-Compositor (`softpipe.rs` / `transition.rs`):**
  * Dauerhaft im Heap liegt nur **ein** Vollbild-Puffer (`sprite_overlay_buf`: `~3,9 MiB` Non-Retina
    `1280×800` bzw. `~15,6 MiB` Retina `2560×1600`, durch Compile-Time-Assert `<= 16 MiB` Buddy-`MAX_ORDER`
    abgesichert).
  * Ausschließlich für gekoppelte Wechsel (`start_coupled_switch`) wird `sprite_prev_buf` temporär
    alloziert (`try_reserve_exact`), per `core::mem::swap` getauscht und in `blit_coupled_sprites_2d_ram`
    bzw. `blit_crossfade_2d_ram` über `ROW_SCRATCH_BUF` → `blit_span_nt` direkt im RAM komponiert (**keine
    VRAM-Reads, kein Flackern, 0 AVX-Abhängigkeit**, Core-2-Duo-sicher).
  * Beim Erreichen von `SlidePhase::Idle` (nach `LockPulse`, `Crossfade`, `Exit` oder `refresh_in_place`)
    gibt `release_prev_sprite_if_idle` `sprite_prev_buf` sofort wieder frei (`Vec::new()`), während laufende
    Transitionen den Puffer geschützt behalten.
  * Während der Transition wird die `Cursor Plane` ausgeblendet und beim Lock exakt auf dem neuen Prompt
    reaktiviert.

---

## 4. Fullscreen (`Cmd+A`) & `-2 pt`-Vektor-Schrift

### 4.1 Zweiter `GlyphAtlas` für `-2 pt` (`crates/kernel/src/graphics/atlas.rs`)

Statt den `15 pt`-Atlas unscharf herunterzuskalieren, wird der Atlas parametrisiert (`AtlasMetrics` für
`Normal` vs. `Compact`):

| Modus | Non-Retina (`1280×800`) | Retina (`2560×1600`) | Ca. Raster im Panel |
| --- | --- | --- | --- |
| **Normal (`~15 pt`)** | `12×26 px` (`ATLAS 512×512`) | `24×52 px` (`ATLAS 1024×1024`) | `94 × 23` Zeichen |
| **Fullscreen (`~13 pt`, `-2 pt`)** | `10×22 px` (`ATLAS 512×384`) | `20×44 px` (`ATLAS 1024×768`) | `~125 × 34` Zeichen *(ohne Header)* |

* **Lazy-Bake beim ersten `Cmd+A`:** spart Bootzeit und RAM, falls Fullscreen nicht genutzt wird; danach
  bleibt `GLYPH_ATLAS_FS` gecacht im Heap (`~384 KiB` Non-Retina / `~1,5 MiB` Retina).
* Alle bestehenden `TOTAL_BAKED_GLYPHS = 106`-Slots und `DYNAMIC_SLOT_START = 212`-Tests bleiben unverändert
  gültig.

### 4.2 Fullscreen-Layout (`runtime.rs` & `hud_loop.rs`)

* `SPRITE_MAX_W` / `SPRITE_MAX_H` auf volle Framebuffer-Größe anheben:
  * Non-Retina: `1216×728` → **`1280×800`** (`~3,9 MiB` pro Puffer)
  * Retina: `2432×1456` → **`2560×1600`** (`~15,6 MiB` pro Puffer)
* Bei **`Cmd+A`**:
  * Wechsel zwischen Normal-Panel (zentriert, `1200×728` / `2400×1456`, abgerundete Ecken, **mit Header**) und
    Fullscreen (`fb_w × fb_h`, kleine/0 px Eckenradius, **Header ausgeblendet** für maximalen Terminal-Platz).
  * **Footer bleibt im Fullscreen sichtbar** (mit Windrose bzw. voller Telemetrie + Windrose bei `E`).
  * `console_cols` / `console_visible_rows` werden neu berechnet → weicher Zeilenumbruch
    (`collect_visual_rows`) passt sich automatisch an die größere Spalten- und Zeilenzahl an.
  * Erneutes **`Cmd+A`** stellt exakt den Ausgangszustand (Normal-Größe & `15 pt`-Atlas) wieder her.

---

## 5. Windrose-Footer & Spezial-Session `E`

In `crates/kernel/src/graphics/footer.rs` wird ein prozeduraler Anti-Aliased-Renderer **`draw_windrose(...)`**
ergänzt (analog zu `draw_day_night_icon` und `draw_micro_symbol` — keine Font-Abhängigkeit, scharf auf
Non-Retina und Retina):

* **Grafik:** Kleiner Kreis + 8 Kompass-Strahlen/Punkte (`N, NE, E, SE, S, SW, W, NW`):
  * **Aktive Richtung:** leuchtender Amber-/Ember-Zeiger (`#FFC870`) + kurzes Richtungs-Label (z. B. `N`,
    `SW`, `NE`).
  * **Belegte (aber inaktive) Sessions:** dezente helle Punkte (so sieht man sofort, wo noch offene Sessions
    „parken“).
  * **Leere Slots:** kaum sichtbare dunkle Punkte.
  * **Zentraler Punkt:** Session-Status-LED (`OSC 7501` — grün `idle`, amber `working`, blau `blocked`, lila
    `fault`).
* **Unterschied `E` (Norden) vs. alle anderen 7 Sessions:**
  * **`E` (`CompassDir::North`):** voller System-Telemetrie-Footer (`uptime`, `boot_duration`, `GHz`, `RAM`,
    `Heap`, `FPS/µs`, `WC/UC`, `RTC/Geo/Sonne-Mond`, `HDA`, `COM1`) **+** Windrose rechts im Footer.
    Zusätzlich erhält nur `E` beim Boot die 4 ANSI-Diagnoseboxen, `[SYS]`, `[MEMMAP]` und `[NVRAM]`.
  * **`W`, `R`, `S`, `D`, `Z`, `C`, `X`:** im Footer **ausschließlich die Windrose** (zentriert oder links —
    kein Telemetrie-Rauschen), auch im Fullscreen.

---

## 6. Vim-ähnlicher `Esc` + `:`-Befehlsmodus

### 6.1 Zustandsautomat

```mermaid
stateDiagram-v2
    [*] --> Prompt
    Prompt --> Normal: Esc
    Normal --> Prompt: i / a / Enter / Esc
    Normal --> Command: ':'
    Command --> Prompt: Enter (Befehl ausführen) / Esc / Backspace bei leerem Puffer
```

* **`Prompt` (Default):** Normales Tippen, Cursor-Editing, History (`↑`/`↓`), `Tab`-Completion,
  `clear`/`Ctrl+L`, `/exit`.
* **`Normal` (nach `Esc`):** Zeigt dezent `[NORMAL]` in der Footer-/Statuszeile (bzw. als ANSI-Hint), schluckt
  normale Zeichen und wartet auf `:` (oder `i`/`Esc` zurück in `Prompt`). Optional später erweiterbar (`j`/`k`
  = Scrollback, `q` = schließen).
* **`Command` (nach `:`):** Rendert eine schmale ANSI-Eingabezeile `:<cmd>` auf der untersten TTY-Zeile
  (direkt über dem Footer) mit `Backspace`, `Enter` und `Esc`.
* **`COM1`-Behandlung:** `0x1B` gefolgt von `:` in `ldisc::EscState::Esc` öffnet den `Command`-Modus auch
  seriell ohne Latenz (Pfeiltasten `\x1b[A` bleiben unberührt).

### 6.2 Unterstützte `:`-Befehle

| Befehl | Aliase | Aktion |
| --- | --- | --- |
| `:quit` | `:q` | Aktive Session endgültig schließen (wie `/exit` / `Cmd+Q`) |
| `:fullscreen` | `:fs`, `:full` | Fullscreen umschalten (wie `Cmd+A`) |
| `:north` | `:n` | Zu Session `N` (`Cmd+E`) wechseln / Toggle-Hide |
| `:northeast` | `:ne` | Zu Session `NE` (`Cmd+R`) wechseln / Toggle-Hide |
| `:east` | `:e` | Zu Session Osten (`Cmd+D`) wechseln / Toggle-Hide |
| `:southeast` | `:se` | Zu Session Süd-Ost (`Cmd+C`) wechseln / Toggle-Hide |
| `:south` | `:s` | Zu Session Süden (`Cmd+X`) wechseln / Toggle-Hide |
| `:southwest` | `:sw` | Zu Session Süd-West (`Cmd+Y` DE / `Cmd+Z` US) wechseln / Toggle-Hide |
| `:west` | `:w` | Zu Session `W` (`Cmd+S`) wechseln / Toggle-Hide |
| `:northwest` | `:nw` | Zu Session `NW` (`Cmd+W`) wechseln / Toggle-Hide |
| `:hide` | `:close` | Aktive Session ausblenden ohne sie zu beenden |
| `:sessions` | `:ls` | Offene Sessions & Status in die aktive Session drucken |
| `:clear` | — | Aktive Session leeren (wie `clear` / `Ctrl+L`) |

Unbekannte `:`-Befehle zeigen eine kurze rote/gelbe ANSI-Fehlermeldung in der Befehlszeile, ohne die Shell zu
stören.

---

## 7. Geplante Umsetzungsphasen & Verifikation

| Phase | Umfang | Betroffene Dateien | Prüfung |
| --- | --- | --- | --- |
| **1. Session-Manager & Kompass-Routing** | `CompassDir`, `SessionManager` (8 Slots, lazy), `/exit`, `Cmd+Q`, `Cmd+W/E/R/S/D/Z/X/C`, Zustandserhalt, Host-Unit-Tests | `crates/kernel/src/tty/manager.rs` (neu), `tty/mod.rs`, `input/event.rs`, `shell/diag_cmds.rs`, `shell/completion.rs` | `make test` (inkl. Create/Switch/Close/Reuse/Fallback) |
| **2. Vim-Befehlsmodus (`Esc` + `:`)** | `WindowCmdMode`, `Esc`/`:`-Parser auf USB-HID & `COM1`, Befehlstabelle inkl. Aliase & Fehlertext | `crates/kernel/src/tty/vim_cmd.rs` (neu), `tty/ldisc.rs`, `hud_loop.rs` | Host-Tests für alle `:commands`, Aliase, Cancel, `\x1b:` vs. `\x1b[A` |
| **3. Windrose-Footer** | Prozedurale SDF-Windrose in `footer.rs`, Modus `E` (volle Telemetrie + Windrose) vs. andere Sessions (nur Windrose) | `crates/kernel/src/graphics/footer.rs`, `hud_loop.rs` | `make clippy`, QEMU-Screenshots für `E` und `X`/`W` |
| **4. 2D-Slide-Transitionen** | `NormalizedSlideSpring`, gekoppelter Dual-Buffer-Wechsel (`start_coupled_switch`, `core::mem::swap`, `blit_coupled_sprites_2d_ram`), Fullscreen-Crossfade (`blit_crossfade_2d_ram`), `release_prev_sprite_if_idle` bei `SlidePhase::Idle` | `crates/hal-gpu/src/{physics,softpipe}.rs`, `crates/kernel/src/runtime.rs`, `crates/kernel/src/hud/transition.rs` | Host-Unit-Tests (`transition::tests`, Richtungsvektoren), QEMU-Smoke & `heap`-Gegenprüfung |
| **5. Fullscreen (`Cmd+A`) & `-2 pt`-Atlas** | `AtlasMetrics` + `GLYPH_ATLAS_FS` (lazy), `SPRITE_MAX_W`/`H` Bump, Fullscreen-Toggle mit erhaltenem Footer | `crates/kernel/src/graphics/atlas.rs`, `runtime.rs`, `hud_loop.rs` | `make test` (`atlas`), `check-stack-sizes.py`, QEMU-Screenshots Normal vs. Fullscreen |
| **6. Gesamt-Abnahme & Image** | `make fmt`, `make test`, `make clippy`, `make esp-release`, `make-usb-img.sh`, kompletter QEMU-End-to-End-Lauf (inkl. Core-2-Duo-ISA-Check & echte Hardware offen dokumentieren) | Alle | Exit 0 + Screenshot-Serie (`boot/E`, `E→X`, `E→E`, `W/R/S/D`, `Cmd+A` Fullscreen, `Esc :north`, `/exit`, `Cmd+Q`) |

**Stack- & Sicherheits-Invarianten über alle Phasen:**
* Jede neue Render-/Transition-Funktion `#[inline(never)]`, `check-stack-sizes.py` bleibt `<= 2.048 B`
  (`kernel_main <= 1.536 B`).
* Keine `Box::new(Large::new())`, kein `slice::sort_by_key`, keine `Option`-Niche-Bugs nach `alloc_zeroed`.
* Keine AVX/SSE4.1-Instruktionen in Core-2-Duo-Kernel `kernel.a1181` oder `BOOTIA32.EFI`.
* Kein Speicher-/Dateisystem-Code-Umbau — Storage-Sicherheit unberührt.

---

## 8. Beschlossene Designentscheidungen

1. **`Cmd+Y` / `Cmd+Z` (SW):** Vorerst **QWERTZ-Geometrie** (`W-E-R / S-D / Y-X-C`) → physische Taste links
   neben `X` (HID-Usage `0x1D`, DE = `Y`, US = `Z`).
2. **Schließen von `E` / letzter Session (`/exit`, `Cmd+Q`):** Schließbar bis zum leeren Desktop (animierter
   Live-Hintergrund bleibt sichtbar), bis per `Cmd+<Richtung>` wieder eine Session geöffnet wird.
3. **Header im Fullscreen (`Cmd+A`):** **Header ausblenden**; nur dünner Rahmen und Footer (mit Windrose bzw.
   Telemetrie bei `E`) bleiben sichtbar.
4. **`:`-Befehle & Kurzbefehle:** Eindeutige englische Himmelsrichtungen — `:north` (`:n`, `Cmd+E`),
   `:northeast` (`:ne`, `Cmd+R`), `:east` (`:e`, `Cmd+D`), `:southeast` (`:se`, `Cmd+C`), `:south` (`:s`,
   `Cmd+X`), `:southwest` (`:sw`, `Cmd+Y`/US `Z`), `:west` (`:w`, `Cmd+S`), `:northwest` (`:nw`, `Cmd+W`).
5. **Arbeitsverzeichnis (`cwd`) pro Session:** Jede Session hat ihr **eigenes `cwd`** und startet mit dem
   aktuellen `cwd` der Session, aus der sie geöffnet wurde (Fallback `"/"`).
6. **On-Demand-Dual-Buffer-Transition mit Idle-Freigabe (`sprite_prev_buf`):** Dauerhaft bleibt nur ein
   Vollbild-Puffer (`sprite_overlay_buf`, `~3,9 MiB` Non-Retina / `~15,6 MiB` Retina) im Heap. Ausschließlich
   für nahtlose gekoppelte Session-Wechsel (`start_coupled_switch` → `SlidePhase::Switch` /
   `CrossfadeMode::Switch`) wird `sprite_prev_buf` temporär per `try_reserve_exact` alloziert, per
   `core::mem::swap` mit dem Ausgangs-Panel getauscht und nach Abschluss bei `SlidePhase::Idle` durch
   `release_prev_sprite_if_idle` sofort wieder freigegeben (bei Speicherfragmentierung greift ein
   Single-Buffer-Fallback auf `Enter`/`FadeIn`).
7. **Optionale Mini-Polishes (separat bei Bedarf):** `help`-Zeilenbreite `<= 94` Zeichen und
   Befehls-Syntaxfarbe im `COM1`-Echo.
