# M7 – Phase 5: Lock-freie Input-Event-Queue, Deutsches Tastaturlayout (`PC-DE` / `Mac-DE` / `US`) & Key-Repeat

**Master-Plan:** [`M7.md`](M7.md) · **Vorherige Phase:**
[`M7-phase-4-usb-interrupt-hid-keyboard.md`](M7-phase-4-usb-interrupt-hid-keyboard.md) ·
**Nächste Phase:** [`M7-phase-6-forge-glass-live-console.md`](M7-phase-6-forge-glass-live-console.md)  
**Ziel-Release:** `v0.7.0` · **Voraussetzungen:** Unabhängig in Welle 1 implementierbar (konsumiert die
`HidKeyTransition`-Semantik aus Phase 4)

---

## 1. Zielsetzung & Motivation

Phase 5 implementiert die komplette hardwareunabhängige Tastatur-Verarbeitungsschicht des Kernels in einem
neuen, rein in sicherem Rust
(`#![forbid(unsafe_code)]` innerhalb von `input/`) geschriebenen Modulbaum `crates/kernel/src/input/` gemäß
[`docs/roadmap.md` Sprint 7](../roadmap.md):

1. **Zentrale Input-Event-Queue (`InputEventQueue<128>`):** Entkoppelt den USB-HID-Treiber-Poll sauber vom
   Konsolen-/Shell-Konsumenten, puffert
   schnelle Tastenanschläge ohne Allokationen und zählt etwaige Drops transparent mit.
2. **Vollständiges deutsches Tastaturlayout (`DeIso` + `MacDeIso`) & `UsAnsi`-Fallback:**
   - Deckt das klassische **deutsche 105-Tasten-PC-ISO-Layout (`DeIso`)** für externe USB-Tastaturen komplett
     ab (`QWERTZ`, `ä ö ü Ä Ö Ü ß`,
     `Shift`-Ziffernreihe `! " § $ % & / ( ) = ?`, `AltGr`-Ebene `@ € µ { [ ] } \ ~ |`, `< > |` auf Usage
     `0x64` sowie **Dead-Key-Automaten** für `^`
     und `` ´ `` / `` ` ` ).
   - Ergänzt ein dediziertes **Apple-MacBook-Deutsch-Layout (`MacDeIso`)**, das automatisch aktiviert wird
     (bzw. per `kbd layout` umschaltbar ist),
     wenn die Eingabe von einer Apple-Tastatur (`VID == 0x05AC`) stammt: behandelt den physischen
     Apple-ISO-Keycode-Tausch zwischen `0x35` (`< > |`
     unten links) und `0x64` (`^ °` oben links) und unterstützt alle auf MacBook-Tastaturen aufgedruckten
     **`Option`-Kombinationen** (`Option+L = @`,
     `Option+5/6 = [ ]`, `Option+7 = |`, `Option+Shift+7 = \`, `Option+8/9 = { }`, `Option+N = ~`,
     `Option+E = €`) **parallel** zu
     `Right-Option+Q = @`!
3. **Deterministisches Software-Key-Repeat (`KeyRepeatEngine`):** Angetrieben vom `1000-Hz`-APIC-Timer
   (`400 ms` Ansprechverzögerung, `33 ms` /
   `~30 Hz` Wiederholrate, live anpassbar via `kbd rate`).

---

## 2. Design-Entscheidungen & Ergonomie-Invarianten

> [!IMPORTANT]
> **1. Warum Software-Key-Repeat im Kernel statt USB-HID-`SET_IDLE` Auto-Repeat?**
> Viele billige externe USB-Tastaturen und manche interne Apple-HID-Controller ignorieren nicht-null
> `SET_IDLE`-Raten oder senden unregelmäßige
> Report-Stürme ohne Unterscheidung zwischen gehaltenen Modifiern und Zeichentasten.
> - Mit `SET_IDLE(0)` sendet die USB-Hardware **nur echte physikalische Zustandsänderungen**, während
>   `KeyRepeatEngine::tick(now_ms)` auf Basis
>   unseres HPET-kalibrierten `1000-Hz`-APIC-Timers auf **allen** vier MacBooks und in QEMU exakt identisches,
>   ruckelfreies Typematic-Verhalten
>   (`Last-Key-Wins`) garantiert.

> [!NOTE]
> **2. `CapsLock`- vs. `Shift`-Semantik & Dead-Key-Ergonomie für die Shell:**
> - **`CapsLock`** invertiert die Groß-/Kleinschreibung **ausschließlich bei Buchstaben** (`a..z` sowie
>   `ä, ö, ü` → `A..Z`, `Ä, Ö, Ü`), lässt aber die
>   Ziffernreihe (`1..0`), `< >` und Satzzeichen unverändert (`CapsLock + 7` bleibt `'7'`, nicht `'/'` — exakt
>   wie unter Linux und macOS!). Bei jedem
>   `CapsLock`-Press liefert der Übersetzer ein `LedSyncRequest`-Flag, damit der USB-Treiber die physische
>   `CapsLock`-LED der Tastatur per
>   `SET_REPORT` umschaltet.
> - **Dead-Keys (`^` und `` ´ `` / `` ` ``):** Im deutschen Layout sind `^` (ohne Shift) und `` ´ `` / `` ` ``
>   Tottasten. In einer
>   Betriebssystem-Shell braucht man `^` und `` ` ` ständig als Einzelzeichen:
>   - `DeadKey + Space` → gibt sofort das Einzelzeichen (`'^'` bzw. `` '`' `` / `'´'`) aus.
>   - `DeadKey + gleicher DeadKey` → gibt das Zeichen sofort aus (`^^` → `'^'`).
>   - `DeadKey + passender Vokal` → falls im Latin-1/ASCII-Zielumfang oder Fallback, sonst `DeadKey-Zeichen`
>     gefolgt vom getippten Zeichen (kein
>     Zeichen geht jemals stumm verloren!).

---

## 3. Übersetzungs-Pipeline (`crates/kernel/src/input/`)

```mermaid
flowchart LR
    RAW["Phase 4: HidKeyTransition\n(usage, pressed, raw_mods, is_apple)"] --> MODS["Modifier- & Lock-Tracker\nShift, Ctrl, Alt, AltGr (RAlt | Ctrl+LAlt),\nGui/Cmd, CapsLock (+ LED-Toggle)"]
    MODS --> LAYOUT["Layout-Engine\nDeIso | MacDeIso (Auto bei 05AC) | UsAnsi\n+ Apple 0x35<->0x64 ISO-Swap\n+ Dead-Key-State (^ / ` / ´)"]
    LAYOUT --> REP["KeyRepeatEngine (1000-Hz-Tick)\nDelay 400 ms, Interval 33 ms\n(nur druckbare & Navigations-Tasten)"]
    LAYOUT --> Q["InputEventQueue<128>\n(heap-freier Ringpuffer)"]
    REP --> Q
    Q --> CONS["Phase 6: LineDiscipline & Forge-Glass-HUD"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Event-Typen & Ring-Queue (`crates/kernel/src/input/{mod.rs,event.rs}`)

#### [NEW] `crates/kernel/src/input/event.rs` & `crates/kernel/src/input/mod.rs`
- `#![forbid(unsafe_code)]` für das gesamte `input`-Modul (Synchronisation erfolgt über das bereits sichere
  `crate::mm::sync::IrqSpinLock`).
- **Kerntypen:**
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum KeyboardLayoutKind {
      /// Deutsches Standard-PC-ISO-Layout (105 Tasten, QWERTZ).
      DeIso,
      /// Deutsches Apple-MacBook-ISO-Layout (QWERTZ + Option-Layer + 0x35/0x64-Swap).
      MacDeIso,
      /// US-Englisches ANSI-Layout (QWERTY).
      UsAnsi,
  }

  /// Modus der Layout-Auswahl (`Auto` wählt pro Tastatur `MacDeIso` bei `VID == 0x05AC`, sonst `DeIso`).
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum LayoutPolicy {
      AutoDe,
      Fixed(KeyboardLayoutKind),
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum KeyAction {
      Press,
      Repeat,
      Release,
  }

  /// Semantisch dekodiertes Tastenereignis für Terminal, LineDiscipline und Shortcuts.
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum DecodedKey {
      None,
      /// Druckbarer Unicode-Codepoint (ASCII `0x20..=0x7E` + deutsche Sonderzeichen `äöüÄÖÜß€°§µ`).
      Unicode(char),
      /// Steuerzeichen aus `Ctrl+<Taste>` (z. B. `0x03` = `Ctrl+C`, `0x0C` = `Ctrl+L`, `0x15` = `Ctrl+U`).
      Control(u8),
      Enter,
      Backspace,
      Delete,
      Tab,
      Escape,
      ArrowUp,
      ArrowDown,
      ArrowLeft,
      ArrowRight,
      Home,
      End,
      PageUp,
      PageDown,
      Function(u8), // F1..F12
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct InputEvent {
      pub usage: u8,
      pub action: KeyAction,
      pub modifiers: Modifiers,
      pub decoded: DecodedKey,
      pub timestamp_ms: u64,
  }
  ```
- **`InputEventQueue<const N: usize = 128>`:**
  - Statisch dimensionierter Ringpuffer (`events: [InputEvent; N]`, `head`, `tail`, `len`,
    `total_pushed: u64`, `dropped_overflow: u64`) ohne jede
    Heap-Allokation.
  - Bietet `push(&mut self, ev: InputEvent) -> bool`, `pop(&mut self) -> Option<InputEvent>`,
    `clear(&mut self)` sowie einen kleinen Diagnose-Ring der
    letzten `16` rohen Events für `kbd --events`.

---

### 4.2 Deutsche Keymap-Tabellen & Dead-Key-Automat (`crates/kernel/src/input/keymap.rs`)

#### [NEW] `crates/kernel/src/input/keymap.rs`
- Vollständige, tabellengetriebene Übersetzung der USB-HID-Keyboard-Page (`0x07`, Usages `0x04..=0x65`):
  - **Sondertasten & Navigation (layoutunabhängig):**
    - `0x28` / `0x58` (KP Enter) → `DecodedKey::Enter`
    - `0x29` → `DecodedKey::Escape`
    - `0x2A` → `DecodedKey::Backspace`, `0x4C` → `DecodedKey::Delete` (`MacDeIso`: zusätzlich `Fn+Backspace`
      falls gemeldet)
    - `0x2B` → `DecodedKey::Tab`, `0x2C` → `DecodedKey::Unicode(' ')`
    - `0x4F..=0x52` → `ArrowRight`, `ArrowLeft`, `ArrowDown`, `ArrowUp` (auf `MacDeIso`: `Cmd+Left/Right` →
      `Home`/`End`!)
    - `0x4A` / `0x4D` → `Home` / `End`, `0x4B` / `0x4E` → `PageUp` / `PageDown`
    - `0x3A..=0x45` → `Function(1..=12)`
  - **`Ctrl`-Kombinationen:** `Ctrl + a..z` (ohne `AltGr`!) erzeugt deterministisch
    `DecodedKey::Control(1..=26)` (`Ctrl+C = 0x03`, `Ctrl+D = 0x04`,
    `Ctrl+A = 0x01`, `Ctrl+E = 0x05`, `Ctrl+L = 0x0C`, `Ctrl+U = 0x15`, `Ctrl+W = 0x17`) — beachtet dabei den
    **`Y`/`Z`-Tausch** des aktiven deutschen
    Layouts, sodass `Ctrl+Z` und `Ctrl+Y` auf der physisch beschrifteten Taste liegen!
  - **`DeIso`-Spezifika (Auswahl kritischer Shell-/Programmierer-Zeichen):**
    - `0x1C` → `'z'` / `'Z'`, `0x1D` → `'y'` / `'Y'`
    - `0x1E..=0x27` (`1..0`) mit `Shift`: `'!'`, `'"'`, `'§'`, `'$'`, `'%'`, `'&'`, `'/'`, `'('`, `')'`, `'='`
    - `0x1E..=0x27` mit `AltGr` (`RAlt` oder `LCtrl+LAlt`): `7 -> '{'`, `8 -> '['`, `9 -> ']'`, `0 -> '}'`
    - `0x14` (`Q`) + `AltGr` → `'@'`; `0x08` (`E`) + `AltGr` → `'€'`; `0x10` (`M`) + `AltGr` → `'µ'`
    - `0x2D` (`ß`) → `'ß'` / `'?'` / `AltGr -> '\\'`
    - `0x2F` → `'ü'` / `'Ü'`; `0x33` → `'ö'` / `'Ö'`; `0x34` → `'ä'` / `'Ä'`
    - `0x30` (`+`) → `'+'` / `'*'` / `AltGr -> '~'`; `0x31` (`#`) → `'#'` / `'\''`
    - `0x36` (`,`) → `','` / `';'`; `0x37` (`.`) → `'.'` / `':'`; `0x38` (`-`) → `'-'` / `'_'`
    - `0x64` (`Non-US \ and |`) → `'<'` / `'>'` / `AltGr -> '|'`
    - `0x35` (oben links) → Dead-Key `^` (mit `Shift` sofort `'°'`); `0x2E` (neben `ß`) → Dead-Key `'´'` (mit
      `Shift` Dead-Key `` '`' ` ).
  - **`MacDeIso`-Erweiterung (für `VID == 0x05AC`):**
    - Tauscht vor dem Lookup Usage `0x35` und `0x64` (auf deutschen Apple-ISO-Keyboards sendet die Taste links
      neben `Left Shift` `0x35` für `< >` und
      die Taste unter `Esc` `0x64` für `^ °`!).
    - Unterstützt `Left Option` und `Right Option` für die Mac-Sonderzeichen: `Option+L -> '@'`,
      `Option+Q -> '@'`, `Option+5 -> '['`,
      `Option+6 -> ']'`, `Option+7 -> '|'`, `Option+Shift+7 -> '\\'`, `Option+8 -> '{'`, `Option+9 -> '}'`,
      `Option+N -> '~'` (sofort, ohne Dead-Key),
      `Option+E -> '€'`, `Option+M -> 'µ'`.

---

### 4.3 Software-Key-Repeat (`crates/kernel/src/input/repeat.rs`)

#### [NEW] `crates/kernel/src/input/repeat.rs`
- ```rust
  pub struct KeyRepeatEngine {
      pub initial_delay_ms: u32,   // Default: 400 ms
      pub repeat_interval_ms: u32, // Default: 33 ms (~30 Hz)
      active_usage: Option<u8>,
      active_decoded: DecodedKey,
      active_mods: Modifiers,
      next_fire_ms: u64,
  }
  ```
- `is_repeatable(decoded: DecodedKey) -> bool`: Erlaubt `Unicode(_)`, `Backspace`, `Delete`, `ArrowUp/Down/Left/Right`, `PageUp/Down` (verbietet `Control(_)`, `Enter`, `Escape`, `CapsLock` und reine Modifier — verhindert versehentliches doppeltes Absenden von Shell-Befehlen wie `reboot`!).
- `on_key_transition(...)`: Startet bei `Press` einer wiederholbaren Taste den Countdown `now_ms + initial_delay_ms` (`Last-Key-Wins`) und stoppt sofort bei `Release` von `active_usage` oder bei Änderung der aktiven Modifier-Maske!
- `poll_repeat(&mut self, now_ms: u64) -> Option<InputEvent>`: Liefert bei `now_ms >= next_fire_ms` maximal **ein** `KeyAction::Repeat`-Event pro Scheduler-Tick und setzt `next_fire_ms` burst-sicher fort.

---

## 5. Verifikation & Abnahmekriterien (Phase 5)

1. **Umfassende Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `input::keymap::tests::de_iso_qwertz_umlauts_shift_and_altgr_symbols`: Prüft `y`/`z`-Tausch, `äöüÄÖÜß`, komplette `Shift`-Ziffernreihe (`!"§$%&/()=?`) sowie alle Programmierer-Symbole auf `AltGr` (`@ € µ { [ ] } \ ~ | < >`).
   - `input::keymap::tests::mac_de_iso_swaps_0x35_0x64_and_maps_option_layer`: Verifiziert für `is_apple = true` (`05AC:0253`), dass Taste `0x35` `'<'`/`'>'` liefert, Taste `0x64` Dead-Key `^` / `'°'` liefert und `LAlt+L -> '@'`, `LAlt+5..9 -> '[', ']', '|', '{', '}'` sowie `LAlt+Shift+7 -> '\\'` exakt stimmen.
   - `input::keymap::tests::caps_lock_affects_letters_and_umlauts_but_not_digits`: Prüft `CapsLock` auf `'a' -> 'A'`, `'ä' -> 'Ä'`, `'7' -> '7'` und `CapsLock + Shift + 'a' -> 'a'`.
   - `input::keymap::tests::dead_key_caret_and_backtick_emit_ascii_on_space_or_consonant`: Prüft `^ + Space -> '^'`, `` Shift+´ + Space -> '`' ``, `^ + l -> "^l"`.
   - `input::repeat::tests::typematic_fires_after_400ms_and_stops_on_release_or_modifier_change`: Deterministische Zeitreihen-Simulation bei `t = 0, 399, 400, 433, 466, 470 (Release), 500 ms`.
   - `input::event::tests::ring_queue_wraps_around_and_counts_overflows`: Füllt und leert `InputEventQueue<128>` über mehrere Wrap-Arounds.
2. **Code-Qualität:**
   - `#![forbid(unsafe_code)]` im gesamten `input`-Subsystem; `0` Clippy-Warnungen auf Host und Bare-Metal.
