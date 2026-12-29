# Plan: Cleanroom-Shell-Befehl `uname` & `ϜerrumΩΣ`-Glyphen im Terminal-`GlyphAtlas`

**Tracking:** Backlog-Ticket `[UX-09]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#11](https://github.com/stefc/ferrum/issues/11)

## 1. Ziel & Hintergrund

Für die Ring-0-Shell von **ϜerrumΩΣ** wird der Befehl `uname` als vollständige, lizenzreine **Cleanroom-Implementierung** (`#![no_std]`, `MIT OR Apache-2.0`, ohne Rückgriff auf externe Codebases oder Host-Binaries) entworfen und integriert.

Da `uname` bei `-s` (`--kernel-name`) und `-o` (`--operating-system`) den Markennamen **`ϜerrumΩΣ`** mit den drei griechischen Großbuchstaben **`Ϝ` (`U+03DC`)**, **`Ω` (`U+03A9`)** und **`Σ` (`U+03A3`)** ausgibt, erweitert dieser Plan zugleich den `RG8Unorm`-Terminal-Glyphen-Atlas ([`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs)), der bisher nur `ASCII 0x20..=0x7E` plus 11 europäische Sonderzeichen (`§ ° µ Ä Ö Ü ß ä ö ü €`) enthielt und unbekannte Codepoints auf Slot `0` (Leerzeichen) abbildete.

```mermaid
flowchart LR
    Input["Shell-Eingabe: uname [OPTION]..."] --> Parser["uname::parse_uname_args\n(Cleanroom, no_std)"]
    Parser --> Info["UnameInfo\n(-s/-r/-v/-m/-p/-i/-o)"]
    Info --> Fmt["uname::format_uname\n(Einzeilig oder -A Labeled)"]
    Fmt --> Tty["TtySessionServer\n(UTF-8: ϜerrumΩΣ -> GlyphAtlas Slots 106..108)"]
    Fmt --> Com1["COM1 Serial Mirror\n(ASCII-Transliteration: FerrumOS)"]
```

---

## 2. Cleanroom-Spezifikation & Feldmatrix

Alle ausgewählten Felder werden unabhängig von der Reihenfolge auf der Kommandozeile **höchstens einmal** und stets in der festen kanonischen Reihenfolge (`-s`, `-r`, `-v`, `-m`, `-p`, `-i`, `-o`) ausgegeben; ohne Option entspricht `uname` exakt `uname -s`:

| Kurz | Lang | Label bei `-A` / `--all-labeled` | Wert in ϜerrumΩΣ (Beispiel auf `kernel.a1278`) | Verhalten wenn unbekannt (`None`) |
| :--- | :--- | :--- | :--- | :--- |
| `-s` | `--kernel-name` | `Kernel name` | `ϜerrumΩΣ` | *(immer bekannt)* |
| `-r` | `--kernel-release` | `Kernel release` | `FERRUM_VERSION` (z. B. `0.10.245+a1b2c3d`, ohne Target-Suffix) | *(immer bekannt)* |
| `-v` | `--kernel-version` | `Kernel version` | `#<FERRUM_GIT_HEIGHT> <profil> ABI-v7` (z. B. `#245 a1278/intel-hda ABI-v7`) | *(immer bekannt)* |
| `-m` | `--machine` | `Machine` | `x86_64` | *(immer bekannt)* |
| `-p` | `--processor` | `Processor` | Kompaktes CPU/ISA-Token: `core2` (`a1181`), `ivybridge` (`a1278`/`a1425`), `broadwell` (`a1502`), künftig `kabylake` (`a1708`) | Bei `-a`/`-A` ausgelassen; einzeln (`-p`) `unknown` |
| `-i` | `--hardware-platform` | `Hardware platform` | Zielmodell aus `boot_info.target`: `A1181`, `A1278`, `A1425`, `A1502`, `A1708` | Bei `-a`/`-A` ausgelassen; einzeln (`-i`) `unknown` |
| `-o` | `--operating-system` | `Operating system` | `ϜerrumΩΣ` | *(immer bekannt)* |
| `-a` | `--all` | *(einzeilig, `' '`-getrennt)* | `ϜerrumΩΣ 0.10.245+a1b2c3d #245 a1278/intel-hda ABI-v7 x86_64 ivybridge A1278 ϜerrumΩΣ` | Lässt `-p` / `-i` weg, falls `None` |
| `-A` | `--all-labeled` | *(mehrzeilig, `<Label>: <Wert>`)* | Ein beschriftetes Feld pro Zeile in obiger Reihenfolge | Lässt `-p` / `-i` weg, falls `None` |
| `-h` | `--help` | *(Hilfetext)* | Kompakte Optionsübersicht | Bricht weitere Auswertung ab |

### Trennung GOP-Terminal (`ϜerrumΩΣ`) vs. serieller `COM1`-Spiegel (`FerrumOS`)

- **Forge-Glass-Konsole (GOP / `TtySessionServer`):** Erhält und rendert den echten UTF-8-Markennamen `ϜerrumΩΣ` (`U+03DC`, `U+03A9`, `U+03A3`). Dafür werden `Σ` und `Ω` direkt aus `JetBrainsMono-{Regular,Bold}.ttf` und das in JetBrains Mono fehlende altgriechische Digamma `Ϝ` (`U+03DC`) als maßgeschneiderte geschlossene Vektorkontur (mit identischer JetBrains-Mono-Strichstärke `88`/`82` bzw. `123`/`116` und den FerrumOS-Digamma-Serifen aus `TG_DIGAMMA`) fest in den `GlyphAtlas` gebacken (`109` statt `106` feste Glyphen, `O(1)`-Lookup + voller Ember-Kontrastcursor-Support).
- **Serieller Log-Spiegel (`COM1`):** Gemäß [`AGENTS.md`](../../AGENTS.md) (*„`ϜerrumΩΣ` nur im GOP-Renderer verwenden, auf `con_out` und in Logs immer ASCII `FerrumOS`“*) transliteriert der serielle Ausgabepfad `Ϝ`→`F`, `Ω`→`O` und `Σ`→`S` allokationsfrei zu `FerrumOS`, sodass serielle Terminals und automatisierte QEMU-Logs kein Mojibake sehen.

---

## 3. Geplante Komponenten & Code-Änderungen

### 3.1 Komponente 1: Griechische Marken-Glyphen (`Σ`, `Ω`, `Ϝ`) im Terminal-`GlyphAtlas`

#### [`scripts/gen-jetbrains-spline-font.py`](../../scripts/gen-jetbrains-spline-font.py)
- Erweiterung von `EXTRA_CODEPOINTS` von `11` auf **`14`** Einträge um `0x03A3` (`Σ`), `0x03A9` (`Ω`) und `0x03DC` (`Ϝ`).
- `0x03A3` und `0x03A9` sind nativ in `JetBrainsMono-Regular.ttf` und `JetBrainsMono-Bold.ttf` (SIL OFL-1.1, vgl. [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md)) enthalten und werden unverändert über `TtfFont` extrahiert.
- Da JetBrains Mono kein `0x03DC` (`Ϝ`) besitzt, ergänzt `encode_font` bei fehlendem `cmap`-Treffer für `0x03DC` eine deterministische, geschlossene 18-Punkt-Polygonkontur im `EM = 1000`-Koordinatenraum (`Advance = 600`, `Cap-Height = 730`), abgeleitet aus den exakten Stamm-/Balkenmaßen des JetBrains-Mono-`'F'` plus oberem rechtem Digamma-Haken und Fuß-Serife (analog zu `TG_DIGAMMA` in [`crates/common/src/font.rs`](../../crates/common/src/font.rs)):

```python
EXTRA_CODEPOINTS = [
    0x00A7, 0x00B0, 0x00B5, 0x00C4, 0x00D6, 0x00DC,
    0x00DF, 0x00E4, 0x00F6, 0x00FC, 0x20AC,
    0x03A3,  # Σ (Greek Capital Letter Sigma)
    0x03A9,  # Ω (Greek Capital Letter Omega)
    0x03DC,  # Ϝ (Greek Letter Digamma)
]

SYNTHETIC_CONTOURS: dict[tuple[str, int], list[list[tuple[float, float]]]] = {
    ("JB_REGULAR", 0x03DC): [[
        (52.0, 0.0), (52.0, 82.0), (95.0, 82.0),
        (95.0, 648.0), (52.0, 648.0), (52.0, 730.0),
        (535.0, 730.0), (535.0, 535.0), (453.0, 535.0), (453.0, 648.0),
        (183.0, 648.0), (183.0, 406.0), (485.0, 406.0), (485.0, 324.0), (183.0, 324.0),
        (183.0, 82.0), (228.0, 82.0), (228.0, 0.0),
    ]],
    ("JB_BOLD", 0x03DC): [[
        (36.0, 0.0), (36.0, 116.0), (80.0, 116.0),
        (80.0, 614.0), (36.0, 614.0), (36.0, 730.0),
        (546.0, 730.0), (546.0, 500.0), (430.0, 500.0), (430.0, 614.0),
        (203.0, 614.0), (203.0, 419.0), (495.0, 419.0), (495.0, 303.0), (203.0, 303.0),
        (203.0, 116.0), (248.0, 116.0), (248.0, 0.0),
    ]],
}
```

#### [`crates/kernel/src/graphics/jetbrains_mono_data.rs`](../../crates/kernel/src/graphics/jetbrains_mono_data.rs) & [`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs)
- `jetbrains_mono_data.rs` deterministisch über `python3 scripts/gen-jetbrains-spline-font.py` neu generieren (`109` Glyphen pro Schnitt).
- In `atlas.rs`: `EXTRA_COUNT = 14` (`TOTAL_BAKED_GLYPHS = 109`, `DYNAMIC_SLOT_START = 218`, liegt auf allen Targets weit unter `AtlasMetrics::COMPACT.max_slots() >= 504`).
- `GlyphAtlas::glyph_index` um `'Σ' => Some(ASCII_COUNT + 11)`, `'Ω' => Some(ASCII_COUNT + 12)` und `'Ϝ' => Some(ASCII_COUNT + 13)` ergänzen.
- Unit-Test `dynamic_slot_allocation_preserves_ascii_fastpath` aktualisieren (prüft `Σ`, `Ω`, `Ϝ` als direkte `O(1)`-Slots `< 218` inkl. gerasterter Pixel-Coverage nach `bake_ascii_with_pump` und nutzt `'Δ'` / `'Π'` für die dynamischen Slots ab `218`).

---

### 3.2 Komponente 2: Host-testbares Cleanroom-Modul `crates/kernel/src/shell/uname.rs`

Das neue Modul kapselt Datenmodell, Argument-Parser, Formatierer und Hardware-Auflösung plattformunabhängig (`#![no_std]` + `alloc`), sodass es ohne Bare-Metal-Gating direkt in `cargo test -p ferrum-kernel --lib` und `cargo clippy -p ferrum-kernel --lib -- -D warnings` geprüft wird:

- **Konstanten & Datenstrukturen:**
  - `pub const FERRUM_BRAND_NAME: &str = "ϜerrumΩΣ";`
  - `UnameInfo<'a>` mit `kernel_name`, `kernel_release`, `kernel_version`, `machine`, `processor: Option<&'a str>`, `hardware_platform: Option<&'a str>` und `operating_system`.
  - `UnameFields` (Booleans für die 7 Einzelfelder, `all_known: bool`, `labeled: bool`).
  - `UnameParseOutcome<'a>`: `Print(UnameFields)`, `Help`, `Error(UnameError<'a>)` mit `InvalidShortOption(char)`, `UnrecognizedOption(&'a str)` und `ExtraOperand(&'a str)`.
- **Cleanroom-Options-Parser `parse_uname_args(rest: &str) -> UnameParseOutcome<'_>`:**
  - Leere Eingabe → `kernel_name = true` (identisch zu `-s`).
  - `--` beendet die Optionsliste; jedes nachfolgende Token sowie jedes nicht mit `-` beginnende Token (oder einzelnes `"-"`) liefert `ExtraOperand`.
  - Langoptionen: `--all`, `--all-labeled`, `--kernel-name`, `--kernel-release`, `--kernel-version`, `--machine`, `--processor`, `--hardware-platform`, `--operating-system`, `--help`.
  - Kurzoptionen einzeln und gebündelt: `-a`, `-A`, `-srvmpio`, `-ap`, `-h`.
  - Semantik für `-p` und `-i`:
    - `-a` und `-A` setzen `all_known = true` (und `-A` zusätzlich `labeled = true`). Über `all_known` werden `-p` und `-i` **nur** ausgegeben, wenn `processor.is_some()` bzw. `hardware_platform.is_some()`.
    - Explizites `-p` / `--processor` bzw. `-i` / `--hardware-platform` erzwingt die Ausgabe und gibt bei `None` `"unknown"` aus (auch in Kombination wie `uname -ap` oder `uname -Ap`).
- **Hardware- & Build-Auflösung (`#[inline(never)]` für `16-KiB`-Stack-Budget):**
  - `active_processor_profile()`: `target-a1181` → `Some("core2")`, `target-a1278` | `target-a1425` → `Some("ivybridge")`, `target-a1502` → `Some("broadwell")`, sonst `None`.
  - `target_hardware_platform(HardwareTarget)`: `"A1181"`, `"A1278"`, `"A1425"`, `"A1502"`, `"A1708"`.
  - `execute_uname_for_target(...)`: Formatiert `#<FERRUM_GIT_HEIGHT> <profile_name> ABI-v<FERRUM_BOOT_ABI_VERSION>` in einem kleinen `64-B`-Stackpuffer (`#[inline(never)]` hält den Zusatz-Stackbedarf in `diag_cmds::execute_command` bei `0 B`).
  - `write_serial_brand_ascii(s, emit_serial)`: Ersetzt für `COM1` allokationsfrei `'Ϝ'`→`"F"`, `'Ω'`→`"O"`, `'Σ'`→`"S"`.

```rust
/// Beschriftungen für `-A` / `--all-labeled` in kanonischer Reihenfolge.
const LABELED_FIELDS: [&str; 7] = [
    "Kernel name",
    "Kernel release",
    "Kernel version",
    "Machine",
    "Processor",
    "Hardware platform",
    "Operating system",
];
```

---

### 3.3 Komponente 3: Shell-Dispatch, `Tab`-Completion & Stream-Pipe-Integration

- **[`crates/kernel/src/shell/mod.rs`](../../crates/kernel/src/shell/mod.rs):** `pub mod uname;` ohne Bare-Metal-`cfg`-Schranke exportieren.
- **[`crates/kernel/src/shell/completion.rs`](../../crates/kernel/src/shell/completion.rs):**
  - `"uname"` alphabetisch zwischen `"umount"` und `"uptime"` in `KNOWN_COMMANDS` einfügen (`binary_search`-Invariante für Live-Syntax-Highlighting und `Tab`-Completion).
  - Statische Tabelle `UNAME_OPTIONS` für RAM-basierte Flag-Vervollständigung (`0` Disk-I/O), sobald `first_cmd == "uname"` und `token.starts_with('-')`.
- **[`crates/kernel/src/shell/diag_cmds.rs`](../../crates/kernel/src/shell/diag_cmds.rs):**
  - `help`-Eintrag unter `Core:` um `uname` ergänzen (koexistiert sauber mit dem Kurzbefehl `version`).
  - Dispatch für `verb == "uname"` an `uname::execute_uname_for_target(...)` mit getrennter Ausgabe auf `COM1` (`write_serial_brand_ascii`) und GOP-Terminal (`tty_srv.push_log_str`), kompatibel mit Stream-Pipes (`uname -A | grep Kernel`, `uname -a > /mnt/data/uname.txt`).

---

## 4. Verifikations- & Abnahmeplan

1. **Font-Generator-Determinismus & Glyphen-Prüfung:**
   ```bash
   python3 scripts/gen-jetbrains-spline-font.py && python3 scripts/gen-jetbrains-spline-font.py --check
   ```
2. **Host-Unit-Tests (`make test` über alle Crates & Target-Features `a1181`..`a1502`):**
   - `uname_default_matches_kernel_name_with_greek_letters`: Prüft `uname` == `uname -s` == `"ϜerrumΩΣ\n"`.
   - `uname_all_and_all_labeled_omit_unknown_p_and_i_but_keep_known`: Prüft `-a`, `--all`, `-A` und `--all-labeled` sowohl mit bekannten `processor`/`hardware_platform`-Werten als auch mit `None` (exakte Auslassung von `-p`/`-i`, während `uname -p`, `uname -i` und `uname -ap` `"unknown"` liefern).
   - `uname_bundled_short_and_long_flags_follow_canonical_order_once`: Prüft `-o -s -m`, `-srmpio`, `--operating-system --kernel-name` auf Duplikatfreiheit und kanonische Reihenfolge.
   - `uname_rejects_invalid_flags_and_extra_operands_and_supports_help`: Prüft `-x`, `--bogus`, `uname foo`, `uname -- -s` sowie `-h` / `--help`.
   - `serial_transliteration_maps_greek_brand_to_ascii_ferrumos`: Prüft `ϜerrumΩΣ` → `FerrumOS` für `COM1`.
   - `known_commands_remain_strictly_sorted_and_complete_uname_flags`: Prüft `KNOWN_COMMANDS`-Sortierung, `is_known_command("uname")` und Options-Completion.
   - `atlas_bakes_greek_brand_glyphs_with_nonzero_coverage`: Prüft im `GlyphAtlas`, dass `'Ϝ'`, `'Ω'` und `'Σ'` in Regular und Bold direkte Slots `< DYNAMIC_SLOT_START` erhalten und nach dem Backen echte Pixel-Coverage besitzen.
3. **Formatierung, Host-/Bare-Metal-Clippy (`-D warnings`) & Release-Stack-Gate (`<= 2.048 B`):**
   ```bash
   make check && make clippy && make esp-release
   ```
4. **QEMU/OVMF- & optionale MacBook-Hardware-Verifikation (`make run` / `FERRUMOS`-USB-Stick):**
   - Im „Forge Glass“-Terminal `una<Tab>`, `uname`, `uname -a`, `uname -A` und `uname --help` prüfen (`ϜerrumΩΣ` mit scharfen Glyphen `Ϝ`, `Ω`, `Σ` im GOP-Fenster; ASCII `FerrumOS` auf `COM1`).
