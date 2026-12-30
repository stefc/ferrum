# Plan: Kernel-Konsolidierung — 4 Modell-Kernel auf 3 Plattform-Kernel reduzieren (`kernel.core2`, `kernel.ivy`, `kernel.broadwell`)

**Tracking:** Backlog-Ticket `[TD-41]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#67](https://github.com/stefc/ferrum/issues/67)

---

## 1. Motivation & Kernidee

Ursprünglich (M2–M11) baute FerrumOS pro MacBook-Modell ein eigenes Kernel-Image (`kernel.a1181`,
`kernel.a1278`, `kernel.a1425`, `kernel.a1502`), weil Audio- (`realtek`/`intel-hda`/`cirrus`), USB-
(`ohci`/`ehci`/`xhci`) und Storage-Treiber (`ahci`/`nvme`) noch direkt in Ring 0 einkompiliert waren.

Seit dem Abschluss von **M12 (`Phase B`, `0`-Symbol-Microkernel)** enthält `ferrum-kernel` jedoch
**keinerlei** Hardware-Treiber mehr (`0` Symbole aus `ferrum_hal_{usb,storage,fs,audio}` — alle Treiber laufen
isoliert in den `4` Ring-3-Servern unter `EFI/FERRUM/DRV/*.elf`). Die einzige echte Grenze zwischen
Kernel-Binaries ist heute die **CPU-Mikroarchitektur / ISA-Stufe** (sowie optionale
Display-Plane-Unterstützung):

| Bisher (`4` Modell-Kernel) | Künftig (`3` Plattform-Kernel) | Target-JSON & ISA | Abgedeckte MacBook-Modelle (`HardwareTarget`) |
|---|---|---|---|
| `kernel.a1181` | **`kernel.core2`** | `targets/x86_64-unknown-none-core2.json` (`SSE2`/`SSSE3`, kein AVX/SSE4.1/`BMI1`/`PCID`) | `A1181` (`MacBook5,2`) + Non-AVX-x86_64-Fallback |
| `kernel.a1278` + `kernel.a1425` *(doppelter Build in `target/kernel-a1425/`!)* | **`kernel.ivy`** | `targets/x86_64-unknown-none-ivy.json` (`AVX 1.0`, `SSE4.2`, kein `AVX2`/`FMA3`/`LZCNT`/`TZCNT`) | `A1278` (`MacBookPro8,1`/`9,2`), `A1425` (`MacBookPro10,2` Retina), QEMU-Default mit AVX |
| `kernel.a1502` *(+ künftig `kernel.a1708`)* | **`kernel.broadwell`** | `targets/x86_64-unknown-none-broadwell.json` (`AVX2`/`FMA3`/`BMI1`/`BMI2`/`INVPCID`) | `A1502` (`MacBookPro11,1`/`12,1`), künftig `A1708` (`MacBookPro14,1`/`14,2` Kaby Lake — voller Broadwell-ISA-Superset) |

```mermaid
flowchart LR
    SMBIOS["SMBIOS + CPUID\nin ferrum-boot"] --> HT["BootInfo.target\nHardwareTarget (unverändert):\nA1181 / A1278 / A1425 / A1502 / A1708"]
    HT -->|"A1181"| K1["EFI/BOOT/kernel.core2\n(platform-core2)"]
    HT -->|"A1278, A1425"| K2["EFI/BOOT/kernel.ivy\n(platform-ivy)"]
    HT -->|"A1502, A1708"| K3["EFI/BOOT/kernel.broadwell\n(platform-broadwell)"]
    HT -.bleibt erhalten für.-> RT["Laufzeit-Quirks:\nPrompt ferrum@<modell>, Retina 2×2,\nAudio/VT-d-Policy, uname -i"]
```

**Direkter Nutzen:**
- **Kein doppeltes `CARGO_TARGET_DIR` (`target/kernel-a1425/`) mehr:** ~25 % weniger Kernel-Build-,
  `cargo check`-, `cargo clippy`-, Host-Test- und CI-Laufzeit sowie weniger Platz auf der FAT32-ESP.
- **Zukunftssicher für `A1708` (`Kaby Lake`):** Kein 5. Kernel-Binary nötig — `A1708` bootet direkt
  `kernel.broadwell` mit voller `AVX2`/`FMA3`-Leistung.
- **Kein `BootInfo ABI v8`-Bruch:** `BootInfo.target: HardwareTarget` bleibt unverändert für alle
  modellspezifischen Laufzeit-Quirks (HUD-Pills, `ferrum@a1425`, Retina-Skalierung, `VT-d`-`DRHD`-Zuordnung,
  Ring-3-Audio-Codec-Wahl).

---

## 2. Code-IST-Analyse & letzte Compile-Time-Differenzen

Ein Voll-Audit der Codebasis zeigt, dass `target-a1278` und `target-a1425` in
[`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml) bereits **identische Feature-Listen** besitzen:

```toml
target-a1181 = ["ferrum-hal/gpu-softpipe"]
target-a1278 = ["ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7"]
target-a1425 = ["ferrum-hal/gpu-softpipe", "ferrum-hal/gpu-intel-gen7"]
target-a1502 = ["ferrum-hal/gpu-softpipe"]
```

Alle verbliebenen Compile-Time-Unterschiede zwischen den 4 Features beschränken sich auf genau **drei kleine
Stellen**:

| Stelle | Aktueller IST-Stand | Lösung für 3 Plattform-Kernel |
|---|---|---|
| [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) Z. `45–58` | `SPRITE_MAX_W`/`H` (`1280×800` vs. `2560×1600`) und `FOOTER_MAX_PIXELS` (`1280*44` vs. `2560*76`) per `#[cfg(feature = "target-a1425")]` gewählt | `SPRITE_MAX_W = 2560`, `SPRITE_MAX_H = 1600` sind bereits reine Obergrenzen (`fb_w.min(SPRITE_MAX_W)`) für dynamische Heap-Allokation — `A1278` (`1280×800`) alloziert zur Laufzeit weiterhin nur `~3,9 MiB`; Footer-Puffergröße ebenfalls aus `fb_w` & `fb_h >= 1200` berechnen (`0 B` Mehrverbrauch auf `A1278`!) |
| [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) Z. `218–228` | `kernel_profile_name()` liefert noch Alt-Strings wie `"a1425/intel-hda"` oder `"a1502/cirrus"` | Auf Plattform-Namen umstellen: `"core2"`, `"ivy"`, `"broadwell"` (bzw. `"generic"` im featurelosen Host-Build) |
| [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml) + `#[cfg(any(feature = "target-..."))]` | ~25 wiederholte 4-Zeilen-`cfg`-Blöcke in `main.rs`, `lib.rs`, `runtime.rs`, `shell/bootchart.rs` | Umstellen auf `platform-core2`, `platform-ivy`, `platform-broadwell` (und zentrales internes Helper-Feature `bare-metal-runtime` bzw. `platform-any`, sodass die langen 4-fach-`cfg`-Listen auf ein einziges `#[cfg(feature = "platform-any")]` schrumpfen!) |

---

## 3. Betroffene Dateien & Synchronisations-Matrix

| Bereich | Dateien | Konkrete Anpassung |
|---|---|---|
| **Kernel-Features & Runtime** | [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml), [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs), [`crates/kernel/src/lib.rs`](../../crates/kernel/src/lib.rs), [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs), [`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs) | Features `platform-core2`, `platform-ivy`, `platform-broadwell` (+ internes Meta-Feature `platform-any`), dynamische Footer-/Sprite-Obergrenze aus GOP-Maßen, `kernel_profile_name()` auf Plattform-Namen umstellen |
| **Bootloader (`ferrum-boot`)** | [`crates/boot/src/sysinfo.rs`](../../crates/boot/src/sysinfo.rs), [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs) | `kernel_filename(target)` mappt `A1181 -> "kernel.core2"`, `A1278 \| A1425 -> "kernel.ivy"`, `A1502 \| A1708 -> "kernel.broadwell"`; bei unbekanntem SMBIOS zusätzlich CPUID-Plattformwahl (`AVX2+FMA3` → `broadwell`, `AVX` → `ivy`, sonst `core2`) |
| **Ring-3-Utilities & Treiber-Hinweise** | [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs) (`version`, `uname`), [`crates/kernel/src/shell/uname.rs`](../../crates/kernel/src/shell/uname.rs), [`crates/storage-drv/src/main.rs`](../../crates/storage-drv/src/main.rs) | `version`/`uname` melden Plattform-Kernel (`kernel.core2`, `kernel.ivy`, `kernel.broadwell`) getrennt vom SMBIOS-Modell (`MacBookPro9,2`, `MacBookPro10,2`, `MacBookPro12,1`); veraltete `kernel.a1502`-Notiz in `storage-drv` bereinigen |
| **Build & Packaging** | [`Makefile`](../../Makefile), [`scripts/make-usb-img.sh`](../../scripts/make-usb-img.sh), [`scripts/update-usb-efi.sh`](../../scripts/update-usb-efi.sh), [`scripts/pack-kernel.py`](../../scripts/pack-kernel.py) | `make kernels` baut nur noch 3 Kernel (`kernel.core2`, `kernel.ivy`, `kernel.broadwell`), entfernt `target/kernel-a1425/`, `make test`/`check`/`clippy` testen 3 Plattform-Features; USB-Skripte kopieren `kernel.core2`, `kernel.ivy`, `kernel.broadwell` (und entfernen beim USB-Sync optional veraltete `kernel.a*`-Altlasten!) |
| **Qualitäts- & Sicherheits-Gates** | [`scripts/check-isa-gates.py`](../../scripts/check-isa-gates.py), [`scripts/check-driver-isolation.py`](../../scripts/check-driver-isolation.py), [`scripts/verify-ferrum.py`](../../scripts/verify-ferrum.py), [`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py) | Alle 4 Gate-Skripte auf `kernel.core2`, `kernel.ivy`, `kernel.broadwell` umstellen; Sonderpfad `target/kernel-a1425/...` aus `check-isa-gates.py` entfernen; QEMU-Smoke-Assertions (`version`, `uname -a`, `/boot/efi/EFI/BOOT/kernel.ivy`) anpassen |
| **Dokumentation & Regeln** | [`AGENTS.md`](../../AGENTS.md), [`README.md`](../../README.md), [`docs/arch/hardware-targets.md`](../arch/hardware-targets.md), Skills (`ferrum-qemu-testing`, `ferrum-release-workflow`) | Kernel-Namen und `3`-Kernel-Matrix konsistent nachziehen; `docs/research/install-applet-plan.md` (`[UX-14]` / [#62](https://github.com/stefc/ferrum/issues/62)) profitiert automatisch von den 3 eindeutigen Plattform-Dateien |

---

## 4. Umsetzungsphasen

- **Phase 1 — Kernel-Features & dynamische Retina-Puffer (`crates/kernel`):**
  - `target-a1181`..`target-a1502` in `crates/kernel/Cargo.toml` durch `platform-core2`, `platform-ivy`,
    `platform-broadwell` (jeweils inklusive gemeinsamem `platform-any`-Marker) ersetzen.
  - `SPRITE_MAX_W`/`SPRITE_MAX_H` einheitlich auf `2560×1600`-Clamp setzen und `footer_buf` dynamisch nach
    `fb_w` + Retina (`fb_h >= 1200`) dimensionieren, damit `A1278` keinen Byte mehr RAM belegt.
  - `kernel_profile_name()` und `uname`/`version`-Strings auf `kernel.core2` / `kernel.ivy` /
    `kernel.broadwell` umstellen (inkl. Unit-Tests).
- **Phase 2 — Bootloader (`crates/boot`):**
  - `kernel_filename(target)` auf die 3 Plattform-Dateinamen umstellen und durch Host-Unit-Tests für alle `5`
    `HardwareTarget`-Varianten (`A1181`, `A1278`, `A1425`, `A1502`, `A1708`) sowie CPUID-Fallback absichern.
  - Sicherstellen, dass `BootInfo.target` weiterhin exakt das erkannte MacBook-Modell überträgt
    (`BootInfo ABI v8` bleibt unverändert).
- **Phase 3 — `Makefile`, Packaging-, USB- & Gate-Skripte:**
  - `Makefile` (`kernels`, `kernels-release`, `esp`, `esp-release`, `test`, `check`, `clippy`) auf die 3
    Plattform-Kernel umstellen und `target/kernel-a1425/` streichen.
  - `scripts/make-usb-img.sh`, `scripts/update-usb-efi.sh` (inkl. sauberer Bereinigung alter
    `EFI/BOOT/kernel.a*` auf Bestands-Sticks!), `scripts/verify-ferrum.py`,
    `scripts/check-driver-isolation.py`, `scripts/check-isa-gates.py` und `scripts/smoke-test-qemu.py`
    synchron anpassen.
- **Phase 4 — Verifikation & Doku-Sync:**
  - Volle CI-/QEMU-Abnahme (`-smp 1` & `-smp 2`, Core2-/Ivy-/Broadwell-ISA-Gates,
    Ed25519-`FRLZ4K v2`-Signaturprüfung) und Doku-Update (`AGENTS.md`, `README.md`,
    `docs/arch/hardware-targets.md`).

---

## 5. Verifikations- & Abnahmekriterien

- **Exakt `3` Kernel-Images auf ESP & USB-Image:** `EFI/BOOT/kernel.core2`, `EFI/BOOT/kernel.ivy`,
  `EFI/BOOT/kernel.broadwell` (keine `kernel.a*`-Reste mehr in `target/kernels/` oder `target/esp/EFI/BOOT/`).
- **Host- & Cross-Checks grün:** `make test`, `make clippy` (inkl. featurelosem
  `cargo clippy -p ferrum-kernel --lib -- -D warnings`), `make esp-release`,
  `scripts/verify-ferrum.py target/esp`.
- **Strikte ISA-, Stack- & Isolations-Gates:**
  - `scripts/check-isa-gates.py` bestätigt `0` AVX/SSE4.1/`lzcnt`/`tzcnt`/`pcid`/`invpcid` in `kernel.core2`
    sowie `0` AVX2/FMA3/`lzcnt`/`tzcnt` in `kernel.ivy`.
  - `scripts/check-driver-isolation.py --strict` bestätigt `0` HAL-Treiber-Symbole in allen 3 Kerneln.
  - `scripts/check-stack-sizes.py` bestätigt alle Stack-Grenzen (`<= 2.048 B`/Fn, `kernel_main <= 1.536 B`).
- **QEMU- & Hardware-Abnahme:**
  - `make test-qemu-smoke` (`-smp 1` & `-smp 2`) bootet `kernel.ivy` (bzw. `kernel.core2` im Core2-Profil und
    `kernel.broadwell` im `a1502_vtd`-Profil) sauber ins HUD; `version` & `uname -a` zeigen den passenden
    Plattform-Kernel bei korrektem Modellnamen.
  - **Nach Umsetzung auf echter Hardware testen:** Boot-Smoke-Test mit `FERRUMOS`-USB-Stick auf `A1181`
    (`kernel.core2`), `A1278` & `A1425` (beide `kernel.ivy`, Retina `2560×1600` vs. `1280×800`) und `A1502`
    (`kernel.broadwell`).
