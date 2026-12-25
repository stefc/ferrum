# ϜerrumΩΣ – Font-Rendering-Analyse & Zielarchitektur (`A`, Superellipsen, Catmull-Rom)

Dieses Dokument fasst die empirische Funktionsanalyse der beiden Font-Renderer in **ϜerrumΩΣ** zusammen und begründet die Architekturentscheidung,
künftig **Kreis-/Ellipsenbögen (`A`) in beiden Fonts** sowie auf **Kernel-Ebene zusätzlich Superellipsen ($L_p$) und Catmull-Rom-Splines**
einzusetzen.

---

## 1. Ist-Zustand der beiden Font-Renderer

### 1.1 Prozedurale Vektor-Spline-Font (Bootscreen & Fehlerbanner)
- **Quelle:** [`crates/common/src/font.rs`](../crates/common/src/font.rs)
- **Kurven & Rasterung:** Jede Glyphe besteht aus einem kompakten Bytecode aus `MoveTo` (`M`), `LineTo` (`L`) und quadratischen Bézier-Kurven (`Q`)
  mit `4+4`-Bit-Gitterkoordinaten (`1 Byte` pro Punkt). `tessellate_glyph` wertet `Q` über Bernstein-Gewichte in reiner Integer-Arithmetik in
  Liniensegmente aus; `dist_sq_seg_i32` berechnet den quadrierten Abstand per linearer `Q8`-Fixpunkt-Projektion (`1/16 px` SDF) ohne `f32`/`libm`.
- **Animation:** Optionales Kontrollpunkt-Morphing über `sin_lut` für die griechischen Markenglyphen `Ϝ`, `Ω`, `Σ`.

### 1.2 JetBrains-Mono-Atlas-Renderer („Forge Glass“-Terminal-Konsole)
- **Quellen:** [`scripts/gen-jetbrains-spline-font.py`](../scripts/gen-jetbrains-spline-font.py),
  [`crates/kernel/src/graphics/jetbrains_mono_data.rs`](../crates/kernel/src/graphics/jetbrains_mono_data.rs) und
  [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs)
- **Kurven & Rasterung:** Die TrueType-`glyf`-Tabellen (`JetBrains Mono Regular & Bold`, ASCII `0x20..=0x7E`, `95 × 2 = 190` Glyphen) bestehen aus
  quadratischen Bézier-Splines, die offline mit `FLATTEN_STEPS = 4` in geschlossene `i16`-Polygone abgeflacht werden. Zur Laufzeit rastert
  `collect_scanline_hits` die Kanten per linearer Scanline-Interpolation (`x0 + (py - y0) * (x1 - x0) / (y1 - y0)`) und Even-Odd-SSAA (`4×4`
  Non-Retina, `2×2` Retina) in einen `RG8Unorm`-Atlas (`R8` = Deckung $\alpha$, `G8` = Acryl-Meniskus-Höhenfeld für Bold).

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
- **Aktueller `.rodata`-Bedarf im Kernel:** Durch `FLATTEN_STEPS = 4` belegen die vorgeflachten Polygone **`8.743` `i16`-Punkte** (`34,2 KiB`) plus
  `266` Kontur-Einträge (`2,1 KiB`) = **`36,2 KiB` `.rodata`**.

---

## 3. Architekturentscheidung: Geplante Kurven-Primitive

Auf Basis der Messwerte gilt für die Weiterentwicklung beider Renderer folgende klare Aufteilung:

```mermaid
flowchart LR
    subgraph BOOT["Bootscreen-Font (crates/common/src/font.rs)"]
        B_OPS["M, L, Q + A (Kreis-/Ellipsenbögen)"]
    end

    subgraph KERNEL["Kernel-Font (JetBrains Mono + M13 Nerd-Font-Icons)"]
        K_OPS["M, L + A (Bögen) + Superellipsen (Lp) + Catmull-Rom"]
        K_BAKE["On-the-fly Bake in RG8Unorm-Atlas"]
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
  Off-Curve-Kontrollpunkte. Das hält den Bytecode kompakt, während das einmalige `bake_ascii_with_pump()` im Kernel-RAM (mit Hardware-FP/AVX)
  genug Rechenleistung für die Auswertung in den `RG8Unorm`-Atlas besitzt.

### 3.4 Bewusster Verzicht auf kubische Béziers (`C`)
- Mit nur **`4` Wendepunkten** in `font.rs` und **`32` Wendepunkten (`2,5 %`)** im gesamten ASCII-Kernel-Font rechtfertigt `C` den zusätzlichen
  Bytecode- und Auswertungsaufwand nicht.

### 3.5 Erwarteter Speicher- & Skalierungseffekt im Kernel
- Durch den Wechsel von `8.743` vorgeflachten Polygon-Punkten (`36,2 KiB` `.rodata`) auf kompakte `M`/`L`/`A` + Superellipsen + Catmull-Rom-Konturen
  mit einmaligem On-the-fly-Baking in den `RG8Unorm`-Atlas sinkt der `.rodata`-Bedarf geschätzt auf **`~6–9 KiB`** (**~75 % Ersparnis**). Dieser
  Effekt skaliert besonders stark, sobald in **M13** hunderte Nerd-Font-Icons hinzukommen.

---

## 4. Einordnung gegenüber macOS (CoreText) & Windows (DirectWrite / ClearType)

| Kriterium | macOS / Windows | ϜerrumΩΣ (`font.rs` + `atlas.rs`) |
| :--- | :---: | :---: |
| **Welt-Skripte, OpenType-Shaping, Ligaturen, Hinting, LCD-ClearType** | **Klar überlegen** | Bewusst nicht im v1.0-Scope |
| **Fußabdruck, Startzeit, `#![no_std]`-Determinismus** | Schwergewichtig (MBs, Daemons) | **Klar überlegen** (wenige KiB, 0 Abhängigkeiten) |
| **Material- & Licht-Integration (3D-Acryl-Relief, SDF-Glow, Morphing)** | Nur über Zusatz-Shader | **Nativ in der Font-Pipeline integriert** |
| **Terminal-Laufzeit ($O(1)$-Atlas-Lookup)** | Sehr schnell | **Ebenbürtig / minimaler Overhead** |

**Fazit:** Als allgemeiner Desktop-Text-Stack bleiben CoreText und DirectWrite wegen Text-Shaping, Hinting und Subpixel-Rendering überlegen. Als
spezialisierter **Bare-Metal-, Bootscreen-, HUD- und Terminal-Font-Renderer** ist die Kombination aus `A`-Bögen, Superellipsen, Catmull-Rom-Splines
und dem `RG8Unorm`-Acryl-Atlas jedoch in Kompaktheit, Determinismus und integrierter Licht-/Materialdarstellung klar im Vorteil.
