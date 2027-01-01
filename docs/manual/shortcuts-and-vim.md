# ϜerrumΩΣ – Tastenkombinationen & `:vim`-Befehlsreferenz

## 1. Globale HUD- & Session-Tastenkombinationen (8-Wege-Kompass)

Im Forge-Glass-HUD lassen sich bis zu 8 unabhängige `FeTerm`-Terminal-Sessions entlang des Kompasses
anordnen und flüssig animiert umschalten:

| Tastenkombination | Funktion |
| :--- | :--- |
| `Cmd+W` / `Cmd+E` / `Cmd+R` | Kompass-Sessions **Nordwest** / **Nord** / **Nordost** öffnen oder fokussieren |
| `Cmd+S` / `Cmd+D` | Kompass-Sessions **West** / **Ost** öffnen oder fokussieren |
| `Cmd+Y` (DE) / `Cmd+Z` (US), `Cmd+X`, `Cmd+C` | Kompass-Sessions **Südwest** / **Süd** / **Südost** öffnen oder fokussieren |
| `Cmd+A` | Aktive Session zwischen Panel-Ansicht und **Vollbild** umschalten |
| `Cmd+Q` | Aktive Kompass-Session schließen |
| `Cmd+Space` | Tastaturlayout live zwischen **Deutsch (`DE`)** und **US-Englisch (`US`)** umschalten |
| `Fn+PowerOn` | System sauber synchronisieren und per ACPI S5 kontrolliert ausschalten |

## 2. Zeilen-Editor, Verlauf & Scrollback

| Tastenkombination | Funktion |
| :--- | :--- |
| `Tab` | Kontextsensitive Tab-Vervollständigung (Befehle, Unterkommandos, VFS-Pfade, Blockgeräte) |
| `↑` / `↓` | Befehlsverlauf vorwärts/rückwärts durchblättern (bis 64 Einträge) |
| `Ctrl+R` | Inkrementelle Rückwärtssuche im Befehlsverlauf (`Enter` übernimmt, `Esc` bricht ab) |
| `Option+←` / `Option+→` | Wort- bzw. Pfadsegment-weise springen |
| `Ctrl+A` / `Ctrl+E` | An Zeilenanfang / Zeilenende springen |
| `Ctrl+L` | Bildschirm leeren (entspricht `clear`) |
| `Ctrl+C` | Laufende Eingabe oder `watch`-Schleife abbrechen |
| `Shift+↑` / `Shift+↓` oder `PgUp` / `PgDn` (`Fn+↑` / `Fn+↓`) | Im Scrollback-Puffer (bis 512 Zeilen) blättern |

## 3. `:vim`-Normal-Mode & Befehlszeile

Mit **`Esc`** wechselt das aktive Terminal in den Vim-Normal-Mode (Navigation und Suche im gesamten
Scrollback ohne Maus); mit **`i`** oder **`a`** kehrt es in den Eingabemodus zurück.

### Navigation & Suche im Normal-Mode

| Taste | Funktion |
| :--- | :--- |
| `j` / `k` | Eine Zeile nach unten / oben scrollen |
| `gg` / `G` | An den Anfang / das Ende des Scrollbacks springen |
| `/<muster>` + `Enter` | Smartcase-Vorwärtssuche im Scrollback (`n` nächster Treffer, `N` vorheriger Treffer) |
| `yy` | Aktuelle Zeile in den Session-übergreifenden Yank-Puffer kopieren |
| `p` | Inhalt des Yank-Puffers an der Eingabezeile einfügen |

### `:vim`-Befehlszeile (`Esc`, danach `:`)

| Kommando | Beschreibung |
| :--- | :--- |
| `:q` / `:close` | Aktive Session schließen |
| `:vsplit` | Vertikale Split-Ansicht mit einer zweiten Session aktivieren |
| `:clear` | Scrollback der aktiven Session leeren |
| `:fs` / `:fullscreen` | Vollbildmodus umschalten |
| `:layout de` / `:layout us` | Tastaturlayout explizit setzen |
| `:reboot` / `:poweroff` | System sauber synchronisieren und neu starten bzw. ausschalten |

## 4. Komfort-Umlaute, `ß` & `€` auf US-Tastaturen (`US`-Layout)

Im US-Tastaturlayout (`UsAnsi` / `MacUsAnsi`) stehen deutsche Umlaute (`äöüÄÖÜ`), `ß` und `€` über drei
additive Eingabewege zur Verfügung (das Standardverhalten von `Left Alt` für Terminal-Shortcuts bleibt
unberührt):

| Eingabeweg | Tasten / Verhalten |
| :--- | :--- |
| **`Right Alt` (`Option`) / `Fn`-Ebene** | `Right Alt` (bzw. `Fn`) + `a`/`o`/`u` → `ä`/`ö`/`ü` (mit `Shift`/`CapsLock` groß), `+ s` → `ß`, `+ e` → `€` |
| **`"`-Compose (`DeadKey::Diaeresis`)** | `"` gefolgt von `a`/`o`/`u`/`A`/`O`/`U`/`s` → `ä`/`ö`/`ü`/`Ä`/`Ö`/`Ü`/`ß`; `"` + `Space`/`"` → `"`; sonst `"` + Zeichen |
| **Zeitbasiertes `Fast-ss`** | Doppeltes `s` innerhalb von `180 ms` → ersetzt das erste `s` automatisch durch `ß` |
