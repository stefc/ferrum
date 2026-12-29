# Milestone M2 – Phase 2: Prozeduraler Bootscreen (`splash.rs`) & Spline-Typografie (`font.rs`)

## 1. Zielsetzung

Implementiert einen rein prozeduralen `#![no_std]`-Bootscreen ohne externe Grafikdateien: dunkler
Radialverlauf, PCB-Leiterbahnen, animierte Energie-Swirls mit Funken, zweischichtiges Parallax-Logo
und eine eigene Bézier-Spline-Schrift für die Wortmarke `ϜerrumΩΣ`.

## 2. Betroffene Crates & Dateien

- `crates/boot/src/splash.rs`:
  - Schichtaufbau in vier getrennte Bildschirmzonen (Hintergrund/PCB, zentrales Parallax-Logo
    `logo_gear` + `logo_crab`, Titel-/Wortmarken-Zone mit synchroner Bold/Normal/Italic-Animation,
    statische Versions-/Fortschrittszone mit Stages `1.`–`6.`).
  - Deterministische `RDTSC`-getriebene Partikel-, Swirl- und Pulsfunktionen, die ihren Zustand in
    `BootAnimState` abbilden.
- `crates/boot/src/font.rs`:
  - Prozedurale Bézier-Spline-Font mit proportionalem Kerning, inklusive der griechischen Glyphen
    `Ϝ` (`U+03DC`), `Ω` (`U+03A9`) und `Σ` (`U+03A3`) sowie Ziffern und Boot-Stage-Beschriftungen.

## 3. Pflicht-Unit-Tests & Checks

- Visuelle QEMU/OVMF-`screendump`-Prüfung bei `1280×800` (sauberes Kerning, keine Artefakte an
  Logo- und Schriftkanten).
- Zone-4-Differenztest in QEMU bestätigt `0 px` Flackern im statischen Footer-/Stage-Bereich.

## 4. Phasen-Gate

- Der vollständige prozedurale Splashscreen läuft flackerfrei und flüssig unter QEMU/OVMF.
