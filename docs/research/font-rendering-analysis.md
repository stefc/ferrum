# ϜerrumΩΣ – Font-Rendering-Analyse & Zielarchitektur (`A`, Superellipsen, Catmull-Rom, `FGF v1.0`)

Dieses Dokument fasst die empirische Funktions- und Speicheranalyse der beiden Font-Renderer in **ϜerrumΩΣ** zusammen, begründet die Wahl der
analytischen Kurven-Primitive (**Kreis-/Ellipsenbögen `A`**, **Superellipsen $L_p$**, **Catmull-Rom-Splines `CR`**) und leitet daraus die
Einbettungsstrategie für das normativ spezifizierte **Ferrum Glyph Format (`FGF v1.0`, [`docs/spec/FGF_SPEC.md`](../spec/FGF_SPEC.md))** inklusive
Conformance-Tier-Auswahl und Größenbilanz ab.

---

## 1. Ist-Zustand der beiden Font-Renderer

### 1.1 Prozedurale Vektor-Spline-Font (Bootscreen & Fehlerbanner)
- **Quelle:** [`crates/common/src/font.rs`](../../crates/common/src/font.rs)
- **Kurven & Rasterung:** Jede Glyphe besteht aus einem kompakten Bytecode aus `MoveTo` (`M`), `LineTo` (`L`) und quadratischen Bézier-Kurven (`Q`)
  mit `4+4`-Bit-Gitterkoordinaten (`1 Byte` pro Punkt). `tessellate_glyph` wertet `Q` über Bernstein-Gewichte in reiner Integer-Arithmetik in
  Liniensegmente aus; `dist_sq_seg_i32` berechnet den quadrierten Abstand per linearer `Q8`-Fixpunkt-Projektion (`1/16 px` SDF) ohne `f32`/`libm`.
- **Animation:** Optionales Kontrollpunkt-Morphing über `sin_lut` für die griechischen Markenglyphen `Ϝ`, `Ω`, `Σ`.
- **Aktueller Footprint (`1.701` Zeilen, `0` `f32`-Werte):** Insgesamt **`86` aktive Glyphen** (`26` `A–Z`, `26` `a–z`, `10` `0–9`, `21` Satzzeichen,
  `3` griechische Titelglyphen `TG_*`, plus `G_EMPTY`) mit **`449` Opcodes** (`129 M`, `158 L`, `162 Q`) und **`611` gepackten `u8`-Punkten**
  (`1.222` `4-Bit`-Koordinaten) belegen **`1.060 B` (`1,04 KiB`)** reinen Pfad-Bytecode.

### 1.2 JetBrains-Mono-Atlas-Renderer („Forge Glass“-Terminal-Konsole)
- **Quellen:** [`scripts/gen-jetbrains-spline-font.py`](../../scripts/gen-jetbrains-spline-font.py),
  [`crates/kernel/src/graphics/jetbrains_mono_data.rs`](../../crates/kernel/src/graphics/jetbrains_mono_data.rs) und
  [`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs)
- **Kurven & Rasterung:** Die TrueType-`glyf`-Tabellen (`JetBrains Mono Regular & Bold`, ASCII `0x20..=0x7E`, `95 × 2 = 190` Glyphen) bestehen aus
  quadratischen Bézier-Splines, die offline mit `FLATTEN_STEPS = 4` in geschlossene `i16`-Polygone abgeflacht werden. Zur Laufzeit rastert
  `collect_scanline_hits` die Kanten per linearer Scanline-Interpolation (`x0 + (py - y0) * (x1 - x0) / (y1 - y0)`) und Even-Odd-SSAA (`4×4`
  Non-Retina, `2×2` Retina) in einen `RG8Unorm`-Atlas (`R8` = Deckung $\alpha$, `G8` = Acryl-Meniskus-Höhenfeld für Bold).
- **Aktueller Footprint (`1.175` Zeilen, `0` `f32`-Werte):** `JB_REGULAR_POINTS` (`4.341 × [i16; 2] = 17.364 B`) + `JB_BOLD_POINTS`
  (`4.402 × [i16; 2] = 17.608 B`) + Kontur-/Glyphen-Indizes (`3.648 B` nominal) ergeben **`38.620 B` (`37,71 KiB`)** im Quellcode bzw. nach
  LTO-Deduplizierung der identischen `JB_BOLD_GLYPHS`-Tabelle exakt **`37.860 B` (`36,97 KiB`)** in `.rodata` aller vier Kernel-Images
  (`kernel.a1181`–`kernel.a1502`; davon `19.188 B` / `18,74 KiB` für `Regular` allein; `34.427 B` komprimiert im `FRLZ4K`-Container auf der ESP).

---

## 2. Empirische Auswertung & Histogramme

### 2.1 Bootscreen-Font (`crates/common/src/font.rs`)

Auswertung über alle **`58` `G_*`-Glyphen** (`276` Opcodes, `649` Bytes):

```text
Nach Opcode-Anzahl (n = 276):
L (LineTo)      | █████████████████████████████████████  101  (36,6 %)
Q (Quad Bézier) | ███████████████████████████████████     97  (35,1 %)
M (MoveTo)      | ████████████████████████████            78  (28,3 %)

Nach Bytecode-Anteil (n = 649 Bytes; M/L = 2 B, Q = 3 B):
Q (Quad Bézier) | █████████████████████████████████████████████  291 B  (44,8 %)
L (LineTo)      | ███████████████████████████████                202 B  (31,1 %)
M (MoveTo)      | ████████████████████████                       156 B  (24,0 %)
```

- **Glyphen-Aufteilung:** `32` Glyphen (`55,2 %`) nutzen ausschließlich `M+L`, `26` Glyphen (`44,8 %`) nutzen `Q`.
- **Zusammenhängende `Q`-Ketten:** `1 Q` (`5×`), `2 Q` (`9×`), `3 Q` (`3×`), `4 Q` (`7×`), `5 Q` (`1×`), `6 Q` (`4×`), `8 Q` (`1×`).
- **Krümmungsübergänge (`Q→Q`):** **`63` gleichsinnige Bögen (`94,0 %`)** gegenüber nur **`4` echten Wendepunkten (`6,0 %`)** in den 4 Glyphen
  `G_S`, `G_8`, `G_TILDE`, `G_AMP`.
- **Gesamtbestand inkl. Kleinbuchstaben (`GL_*`) & Markenglyphen (`TG_*`):** Über alle **`86` aktiven Glyphen** (`1.060 B`) dominieren `Q`
  (`162` Ops = `486 B`, `45,8 %`) und `L` (`158` Ops = `316 B`, `29,8 %`) vor `M` (`129` Ops = `258 B`, `24,3 %`).

### 2.2 Kernel-Font (`JetBrains Mono Regular & Bold`, `0x20..=0x7E`)

Auswertung der TrueType-Originalkonturen über **`190` Glyphen** (`266` Konturen, `3.666` Opcodes – 100 % deckungsgleich mit den `133 + 133`
Konturen in `jetbrains_mono_data.rs`):

```text
Gesamt Regular + Bold (n = 3.666 Opcodes):
Q (Quad Bézier) | █████████████████████████████████████████████████  1.781  (48,6 %)
L (LineTo)      | ████████████████████████████████████████████       1.619  (44,2 %)
M (MoveTo)      | ███████                                              266  ( 7,3 %)
```

| Schnitt (`0x20..=0x7E`) | Konturen (`M`) | Linien (`L`) | Quad Bézier (`Q`) | Summe Ops | Nur `M+L` | Mit `Q` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Regular** (`95` Glyphen) | `133` (`7,3 %`) | `817` (`44,6 %`) | `881` (`48,1 %`) | `1.831` | `28` | `67` |
| **Bold** (`95` Glyphen) | `133` (`7,2 %`) | `802` (`43,7 %`) | `900` (`49,0 %`) | `1.835` | `28` | `67` |
| **Gesamt (`190` Glyphen)** | **`266` (`7,3 %`)** | **`1.619` (`44,2 %`)** | **`1.781` (`48,6 %`)** | **`3.666`** | **`56` (`29,5 %`)** | **`134` (`70,5 %`)** |

```text
Längenverteilung zusammenhängender Q-Ketten (Regular + Bold):
1 Q                      | █                                          6
2 Q (90°-Ecken / Bögen)  | ████████████████████████████████████████  204
3 Q                      | ████████                                   42
4 Q (180°-Halbbögen)     | █████████████████████████████████████     190
5 Q                      | ███                                        16
6 Q                      | ████                                       18
7 Q                      | ▏                                           1
8 Q (360°-Ovale / Kreise)| ██████                                     30
10–13 Q (komplexe Loops) | █                                           4
```

- **Krümmungsübergänge (`Q→Q`):** **`1.235` gleichsinnige Bögen (`97,5 %`)** gegenüber nur **`32` echten Wendepunkten (`2,5 %`)** (`Q W X ^ v w x ~`
  in Regular, `N W w x ~` in Bold).
- **Aktueller `.rodata`-Bedarf im Kernel:** Durch `FLATTEN_STEPS = 4` belegen die vorgeflachten Polygone **`8.743` `[i16; 2]`-Punkte** (`34.972 B` /
  `34,15 KiB`) plus deduplizierte Kontur- und Glyphen-Tabellen (`2.888 B` / `2,82 KiB`) = **`37.860 B` (`36,97 KiB`) `.rodata`**.

---

## 3. Architekturentscheidung: Geplante Kurven-Primitive

Auf Basis der Messwerte gilt für die Weiterentwicklung beider Renderer folgende klare Aufteilung:

```mermaid
flowchart LR
    subgraph BOOT["Bootscreen & Panic-HUD (FGF Tier 1: Small)"]
        B_OPS["U4/U8 + M, L, HV, Z, Q + A, CIRC + SYM + DERIVED"]
    end

    subgraph KERNEL["Kernel-Konsole & M13-Terminal (FGF Tier 2: Medium)"]
        K_OPS["I12_EM + A, EA + Superellipsen (LP) + Catmull-Rom (CR) + SUBR/STROKE"]
        K_BAKE["Cold-Bake in RG8Unorm-Atlas (Regular/Bold/Italic aus 1 .fgf)"]
        K_OPS --> K_BAKE
    end
```

### 3.1 Beide Fonts: Kreis- und Ellipsenbögen (`A`) – Pflicht-Primitiv
- **Empirischer Hebel:** Im Bootscreen-Font sind **94 %** (`63/67`) und im Kernel-Font **97,5 %** (`1.235/1.267`) aller `Q→Q`-Übergänge gleichsinnige
  Bögen. Allein die regulären `2 Q`- (`204×`), `4 Q`- (`190×`) und `8 Q`-Ketten (`30×`) in JetBrains Mono bündeln rund **80 %** aller Kurvensegmente.
- **Potenzielle Einsatzstellen:** ~`20–25` Stellen in `font.rs` (ersetzt ~`55–65` `Q`-Ops) sowie ~`420–470` Stellen im Kernel-Font (ersetzt
  ~`1.400–1.550` `Q`-Ops).
- **Technischer Gewinn:** Analytisch exakte Kreise/Ellipsen (`O`, `0`, `C`, `G`, `Ω`, abgerundete Ecken) statt Polynom-Näherung; im Bootscreen-SDF
  ist der Abstand zum Kreisbogen sogar direkt ohne Segment-Tessellation berechenbar ($|\|p - c\| - r|$ mit Winkelprüfung).

### 3.2 Zusätzlich auf Kernel-Ebene: Superellipsen ($L_p$-Squircle)
- **Potenzielle Einsatzstellen:** ~`60–90` Stellen für JetBrains Monos charakteristische abgerundete Rechteck- und Oval-Körper (`O`, `0`, `o`, `D`,
  `U`, `Q`, `B`, `8`, `%`, `@` in Regular & Bold).
- **Technischer Gewinn:** JetBrains Mono verwendet typografisch bewusst superelliptische Rundungen statt harter Kreis-Gerade-Übergänge. Ein
  $L_p$-Primitiv ($\left|x/a\right|^n + \left|y/b\right|^n = 1$) bildet diese $G^2$-krümmungsstetige Form direkt ab – konsistent zum
  `L4`-Squircle-Rahmen der „Forge Glass“-Konsole – und ersetzt jeweils 4–8 `Q`-Segmente durch einen kompakten Datensatz.

### 3.3 Zusätzlich auf Kernel-Ebene: Catmull-Rom-Splines
- **Potenzielle Einsatzstellen:** ~`260` längere Kurvenzüge (`≥ 4 Q`) sowie insbesondere die für **M13** geplanten organischen **Nerd-Font-Icons**
  (Logos, Dateityp-Symbole, Git-Glyphen).
- **Technischer Gewinn:** Catmull-Rom-Splines verlaufen direkt durch die gespeicherten Stützpunkte und garantieren $C^1$-Glattheit ohne separate
  Off-Curve-Kontrollpunkte. Das hält den Bytecode kompakt, während das einmalige `bake_ascii_with_pump()` im Kernel-RAM genug Rechenleistung für die
  Auswertung in den `RG8Unorm`-Atlas besitzt.

### 3.4 Bewusster Verzicht auf kubische Béziers (`C`)
- Mit nur **`4` Wendepunkten** in `font.rs` und **`32` Wendepunkten (`2,5 %`)** im gesamten ASCII-Kernel-Font rechtfertigt `C` den zusätzlichen
  Bytecode- und Auswertungsaufwand nicht.

### 3.5 Erwarteter Speicher- & Skalierungseffekt im Kernel
- Durch den Wechsel von `8.743` vorgeflachten Polygon-Punkten (`37,0 KiB` `.rodata` für `Regular + Bold`) auf eine einzige eingebettete
  `FGF v1.0`-Datei (`Tier 2 — Medium`) mit analytischen Bögen, Superellipsen, Catmull-Rom-Splines und Single-File-Gewichtssynthese sinkt der
  `.rodata`-Bedarf für den 95-Glyphen-ASCII-Kern auf **`~2,4–3,1 KiB`** (**`~91–93 %` Ersparnis**) und selbst inklusive Deutsch/Latin-1, Box-Drawing
  sowie hunderten **M13-Nerd-Font-Icons** auf geschätzt **`~10–16 KiB`**.

---

## 4. Zielformat `FGF v1.0` & Tier-Empfehlung für Bootloader und Kernel

Die in Abschnitt 3 definierten Kurven-Primitive sind normativ im **Ferrum Glyph Format (`FGF v1.0`)** spezifiziert ([`docs/spec/FGF_SPEC.md`](../spec/FGF_SPEC.md);
Referenz-Encoder/VM: [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py), Testvektoren & `512×512`-RGBA-Renderings:
[`assets/fgf-showcase/`](../../assets/fgf-showcase)). `FGF v1.0` staffelt alle Fähigkeiten nach Implementierungskomplexität und Einsatzhäufigkeit in
fünf strikt kumulative Conformance-Tiers (`0 Basic` $\subset$ `1 Small` $\subset$ `2 Medium` $\subset$ `3 Large` $\subset$ `4 Extra Large`).

### 4.1 Empfohlene `FGF`-Conformance-Tiers in ϜerrumΩΣ

| Subsystem | Empfohlenes Tier | Decoder-Umfang | Genutzte `FGF v1.0`-Fähigkeiten |
| :--- | :--- | :---: | :--- |
| **UEFI-Bootloader & Exception-/Panic-HUD** (`ferrum-boot` / `ferrum-hal`) | **`Tier 1 — Small`** (`T_rend = 1`) | `~350–500 LOC` (`0 f32`, `0 Heap`) | `U4_NIBBLE`/`U8_POINT`, `M, L, HV, Z, Q` + exakte Kreisbögen (`A`, `CIRC`), diedrische Symmetrien (`SYM_VERT` halbiert z. B. `Ω`), `2-Byte` `KIND_DERIVED` (`²`, `³`, Kleinbuchstaben) sowie Single-File-`Bold`/`Italic`-Synthese. |
| **Kernel-Konsole & Nerd-Font-Terminal** (`ferrum-kernel` / `atlas.rs`) | **`Tier 2 — Medium`** (`T_rend = 2`) | `~750–1.100 LOC` (`#[inline(never)]` Cold-Bake) | Zusätzlich **`I12_EM`** (`-2048..+2047`), Ellipsenbögen (`EA`), **Superellipsen (`LP`)**, **Catmull-Rom (`CR`)**, Intra-Glyphen-`SYM`, **`SUBR`/`CALL` + `KIND_COMPOSITE`**, **`STROKE`**, deklaratives Auto-Hinting (`EXT_HINT`) und Programmier-Ligaturen (`EXT_KERN_LIGA`). |

#### Warum `Tier 1 (Small)` im Kernel zu knapp wäre
1. **`I12_EM`-Präzision für Non-Retina und Retina:** `Basic` und `Small` enden bei `8-Bit`-Gittern (`0..255`). JetBrains Mono (`EM = 1000`,
   Koordinaten `-180..+870`) benötigt `I12_EM` (`12 Bit` signed, `3 B/Punkt`), damit dieselbe eingebettete `.fgf` sowohl auf `1280×800` (`A1181`,
   `A1278`) als auch verlustfrei auf `2560×1600` Retina (`A1425`, `A1502`) in den `RG8Unorm`-Atlas gebacken werden kann.
2. **Kernel-Kurvenprimitive liegen exakt in `Medium`:** Sowohl Lamé-Superellipsen (`LP`, Opcode `9`) als auch Catmull-Rom-Splines (`CR`, Opcode `10`)
   sind normativ in `Tier 2 — Medium` verankert.
3. **Umlaute (M7), Nerd-Font-Icons (M13) & Footer-Symbole:** Ab **M7** (deutsches Tastaturlayout `ä, ö, ü, Ä, Ö, Ü, ß`) und **M13** (Nerd-Font-Icons,
   Box-Drawing) reduziert `KIND_COMPOSITE` + `SUBR`/`CALL` (`b/d/p/q`, `h/n/m`, geteilte Diakritika) den Speicherbedarf erheblich. Über `STROKE`
   (Opcode `15`) lassen sich zudem Symbole wie `µ`, Sonne oder Mond im Telemetrie-Footer direkt als reguläre Font-Glyphen statt über prozedurale
   Sonderfunktionen pflegen.
4. **Scharfe Stämme auf `1280×800` & Programmier-Ligaturen:** `EXT_HINT` liefert auf Non-Retina-Panels gleichmäßige Pixel-Stämme (`StemSnap` +
   `BlueZones`) komplett ohne TrueType-Bytecode-VM; `EXT_KERN_LIGA` ermöglicht im M12/M13-Terminal echte Ligaturen (`->`, `=>`, `::`, `!=`, `<=`) per
   binärer Suche auf uncodierte Variant-GIDs (`0x110000..`).

#### Warum `Tier 3 (Large)` und `Tier 4 (Extra Large)` im Kernel bewusst entfallen
- **Kein Mehrwert für den `v1.0`-Kernel-Scope:** Die Single-File-Synthese für **`Light` / `Regular` / `Bold` + `Italic`-Skewing** ist bereits ab
  `Basic`/`Medium` Pflichtbestandteil (kein `EXT_VAR` aus `Large` erforderlich). Ebenso nutzt `atlas.rs` bewusst einen kompakten
  2-Kanal-`RG8Unorm`-Atlas (Coverage + 3D-Acryl-Meniskus) statt eines Multi-Layer-`RGBA8`-Farbverlauf-Compositors (`EXT_COLR`). NURBS (`RQ`),
  Klothoiden (`CLOTHOID`), Arabisch/Indisch-Shaping (`EXT_SHAPE`), $\TeX$-Mathematiksatz (`EXT_MATH`) und vertikales Pan-CJK (`EXT_VERT`) würden den
  Decoder-Code auf `~2.500–4.500 LOC` vergrößern.
- **Vorwärtskompatibilität für externe FAT32-Fonts (ab M9):** Dank der normativen `REQ_TIER_CLOSURE`-Regel in `FGF v1.0` kann der `Medium`-Renderer
  im Kernel später auch beliebige `Large`- oder `Extra Large`-`.fgf`-Dateien von einer FAT32-Partition öffnen: Er überspringt `EXT_*`-Chunks und
  Einzelglyphen mit `req_tier > 2` in **$O(1)$** und rendert alle `Basic`..`Medium`-Glyphen derselben Datei regulär.
- **Hardware- & L1I-Cache-Invariante (`A1181` bis `A1502`):** Der `Medium`-Decoder benötigt lediglich Integer-/SSE2-Operationen (volle
  Core-2-Duo-Kompatibilität auf `kernel.a1181`, kein AVX/SSE4.1 nötig) und läuft mit `#[inline(never)]` ausschließlich beim einmaligen Atlas-Baking
  (`0 µs` Zusatzlast im `120 Hz`-`kernel_main`-Loop). Selbst inklusive Decoder-`.text` (`~4–7 KiB`) sinkt die Kernel-Gesamtgröße deutlich unter den
  heutigen Stand.

### 4.2 Größenbilanz: `JetBrainsMono-Regular.ttf` nach `FGF v1.0`

#### A. Vollständige `JetBrainsMono-Regular.ttf` (v2.304, ~`1.388` Glyphen inkl. Ligaturen, Kyrillisch & Box-Drawing)

| Format / Ausbaustufe | Dateigröße (ca.) | Ersparnis ggü. TTF | Enthaltene Daten & Mechanismen |
| :--- | ---: | ---: | :--- |
| **`JetBrainsMono-Regular.ttf`** (Original) | **`~268–274 KiB`** | Referenz | `glyf`/`loca` (~`185 KiB` inkl. ~`45–55 KiB` TT-Hinting-Bytecode), `GSUB`/`GPOS` (~`38 KiB`), `cmap`/`hmtx`/`post`/`name` (~`32 KiB`) |
| **`FGF v1.0` – konservativ** (`I12_EM`, Tier `Medium`) | **`~58–62 KiB`** | **`~77–78 %`** (`~4,5×` kleiner) | Verlustfreies `EM = 1000` (`I12_EM`), analytische Kurven (`A`, `LP`, `CIRC`, `HV`), `KIND_COMPOSITE` (>450 Akzentglyphen), `EXT_HINT` & `EXT_KERN_LIGA` |
| **`FGF v1.0` – idiomatisch optimiert** (`I12_EM`, Tier `Medium`) | **`~40–45 KiB`** | **`~83–85 %`** (`~6,3×` kleiner) | Zusätzlich diedrische Symmetrien (`SYM_*`), `SUBR`-Sharing (Stämme/Bögen) & `2-Byte` `KIND_DERIVED` (`⁰..⁹`, `₀..₉`, `()[]{}<>`, skalierte Kleinbuchstaben) |
| **Familien-Vergleich:** 4 TTFs (`Reg`/`Bold`/`Ital`/`BoldItal` = **`~1,07 MiB`**) vs. **1 `FGF`** | **`~42–48 KiB`** | **`~95–96 %`** (`~23×` kleiner) | Single-File-Synthese von `Light`/`Regular`/`Bold` + `Italic`-Skewing aus einer einzigen `.fgf`-Datei |

#### B. FerrumOS-Kernel-Subset (`ASCII 0x20..=0x7E`, `95` Slots / `133` Konturen)

| Repräsentation (`95` ASCII-Slots) | Größe | Ersparnis ggü. ASCII-TTF | Ersparnis ggü. Kernel-`.rodata` |
| :--- | ---: | ---: | ---: |
| Aktuelles Kernel-`.rodata` (`Regular + Bold` dedupliziert) | **`37.860 B` (`37,0 KiB`)** | — | Referenz (`Regular + Bold`) |
| Aktuelles Kernel-`.rodata` (`JB_REGULAR_*` allein) | **`19.188 B` (`18,7 KiB`)** | — | Referenz (`Regular`) |
| Gesubsettete `JetBrainsMono-Regular` ASCII-TTF (`95` Glyphen) | **`~14,0–16,0 KiB`** | Referenz | `~18–25 %` |
| **`FGF v1.0` Stufe 1:** 1:1-TTF-Kurven ohne Umformung (`M,L,HV,Z,Q`, `I12_EM`) | **`~8,6 KiB`** (`~8.620 B`) | **`~40–46 %`** | **`~55 %`** vs. `Regular` |
| **`FGF v1.0` Stufe 2:** Analytisches Curve-Fitting (`A`, `LP`, `CIRC`, `HV`, `I12_EM`) | **`~4,7 KiB`** (`~4.830 B`) | **`~68–70 %`** | **`~75 %`** vs. `Regular` |
| **`FGF v1.0` Stufe 3a:** Voll optimiert (`SYM_*` + `SUBR` + `DERIVED`, **`I12_EM`**) | **`~3,1 KiB`** (`~3.190 B`) | **`~78–80 %`** | **`~83 %`** vs. `Regular` / **`~91,6 %`** vs. `Regular+Bold` |
| **`FGF v1.0` Stufe 3b:** Voll optimiert auf **`U8_POINT`** (`256×256`, Konsole) | **`~2,4 KiB`** (`~2.500 B`) | **`~83–84 %`** | **`~87 %`** vs. `Regular` / **`~93,4 %`** vs. `Regular+Bold` |

*(Im ASCII-Subset entfallen `828 B` auf den festen Container-Rahmen aus `64 B` Header, `95 × 8 B = 760 B` Directory und `4 B` CRC-32; die Vektorpfade
aller 94 sichtbaren Zeichen belegen in Stufe 3a nur noch `~2,3 KiB` bzw. im Schnitt `~25 B` pro Glyphe.)*

#### Die 5 Haupttreiber der Kompression
1. **Deklaratives `EXT_HINT` statt Stack-VM-Bytecode (`~45–55 KiB` auf `~24 B`):** TrueTypes `fpgm`/`prep`/`cvt`- und Glyphen-Hinting-Programme
   entfallen vollständig.
2. **Kollaps von `4Q`/`8Q`-Ketten in `LP`/`A`/`CIRC` + `3-Bit`-Opcodes + `1D`-`HV`:** Superelliptische Bögen schrumpfen von 4–8 quadratischen
   Béziers auf einen einzigen analytischen Opcode; ~`72 %` aller geraden Stämme sind achsenparallel und benötigen als `HV` nur eine Koordinate
   (`12 Bit` statt `24 Bit`).
3. **`0 Bit` für `hmtx`, `loca` und `post`:** Durch `MONOSPACE = 1` (`CADV = 0`) im `FGF`-Header kostet die Zeichenbreite über alle `1.388` Glyphen
   exakt `0 Bit` (statt `5,5 KiB` `hmtx` + `post`-Namen + `loca`-Offsets).
4. **Flache Ligatur-Tupel (`~38 KiB` auf `~4,8 KiB`):** Verschachtelte OpenType-`GSUB`/`GPOS`-Tabellen werden durch direkt binär durchsuchbare
   `EXT_KERN_LIGA`- und `EXT_ANCHOR`-Einträge ersetzt.
5. **Geometrische Selbstähnlichkeit & Single-File-Schnitte:** Geteilte Teilpfade (`SUBR`), Spiegelachsen (`SYM_*`), `2-Byte`-Ableitungen
   (`KIND_DERIVED`) sowie die laufzeitseitige Synthese von `Light`/`Regular`/`Bold` und `Italic` vermeiden jede doppelte Pfadspeicherung.

> [!NOTE]
> **Methodischer Status (Messung vs. Hochrechnung):** Die Kontur-, Punkt-, Opcode- und `.rodata`-Werte des Bootscreen-Fonts (`font.rs`) und des
> 95-Glyphen-Kernel-Fonts (`jetbrains_mono_data.rs`) sowie das Bit-Packing der `19` Referenzvektoren in
> [`scripts/fgf-encoder.py`](../../scripts/fgf-encoder.py) sind **empirisch exakt vermessen**. Die Größen für die Überführung sämtlicher ~`1.388`
> Glyphen von `JetBrainsMono-Regular.ttf` (`~40–62 KiB`) basieren auf einer **analytischen Bottom-up-Rechnung** über die TTF-Tabellengrößen und
> gemessenen Konturklassen; ein automatischer `TTF -> FGF`-Curve-Fitter (Least-Squares-Fitting von `Q`-Ketten auf `LP`/`A` und automatisches
> `SUBR`-Mining) ist noch offen.

---

## 5. Einordnung gegenüber macOS (CoreText) & Windows (DirectWrite / ClearType)

| Kriterium | macOS / Windows | ϜerrumΩΣ (`FGF` Tier 1 `Small` + Tier 2 `Medium` + `atlas.rs`) |
| :--- | :---: | :--- |
| **Welt-Skripte, komplexes Shaping, LCD-ClearType** | **Klar überlegen** | Im `FGF v1.0`-Standard (`Tier 3/4`) spezifiziert, im `Tier-2`-Kernel-Renderer für v1.0 bewusst ausgeklammert (Ligaturen & `EXT_HINT` jedoch enthalten) |
| **Fußabdruck, Startzeit, `#![no_std]`-Determinismus** | Schwergewichtig (MBs, Daemons) | **Klar überlegen** (`~2,5–16 KiB` Font-Daten, `< 1.100 LOC`, 0 externe Abhängigkeiten) |
| **Material- & Licht-Integration (3D-Acryl-Relief, SDF-Glow, Morphing)** | Nur über Zusatz-Shader | **Nativ in der Font-Pipeline integriert** (`RG8Unorm`-Meniskus & `Q8`-SDF) |
| **Terminal-Laufzeit ($O(1)$-Atlas-Lookup)** | Sehr schnell | **Ebenbürtig / minimaler Overhead** (`0 µs` Decoder-Last im `120 Hz`-Loop) |

**Fazit:** Als allgemeiner Desktop-Text-Stack für komplexe Welt-Skripte bleiben CoreText und DirectWrite überlegen. Als spezialisierte **Bare-Metal-,
Bootscreen-, HUD- und Nerd-Font-Terminal-Architektur** bietet die Kombination aus **`FGF v1.0` (`Tier 1 Small` im Bootloader, `Tier 2 Medium` im
Kernel)**, analytischen `A`-/Superellipsen-/Catmull-Rom-Kurven, Single-File-Gewichts-/Italic-Synthese und dem `RG8Unorm`-Acryl-Atlas jedoch einen
drastisch kleineren Speicher-Footprint bei vollem `#![no_std]`-Determinismus.
