# Plan: Worktree-fähiges `crates/common/build.rs`, Release-SemVer-Guard & gehärtetes CI-ISA-Disassembly-Gate (`scripts/check-isa-gates.py`)

**Tracking:** Backlog-Ticket `[TD-32]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#55](https://github.com/stefc/ferrum/issues/55)

---

## 1. Zielsetzung & Architektur-Überblick

FerrumOS bedient fünf streng abgestufte x86-Hardware- und Laufzeitumgebungen aus einer gemeinsamen
Workspace-Pipeline ([`Makefile`](../../Makefile),
[`.github/workflows/ci.yml`](../../.github/workflows/ci.yml),
[`.github/workflows/release.yml`](../../.github/workflows/release.yml)): 32-Bit-Apple-EFI (`BOOTIA32.EFI`),
64-Bit-UEFI mit CPUID-geschütztem AVX-1.0-Runtime-Dispatch (`BOOTX64.EFI`), Core 2 Duo (`A1181`, Penryn ohne
AVX/SSE4.1/XSAVE/PCID), Ivy Bridge (`A1278`/`A1425`, AVX 1.0 ohne AVX2/FMA3/BMI1/INVPCID), Broadwell (`A1502`,
AVX2/FMA3 ohne AVX-512) sowie `12` plattformübergreifende, Ed25519-signierte Ring-3-ELFs (`8` Utilities unter
`EFI/FERRUM/*.elf` + `4` Treiber-Server unter `EFI/FERRUM/DRV/*.elf`). Gleichzeitig findet die Entwicklung
parallel in isolierten Git-Worktrees (`.worktrees/implement`, `.worktrees/research`, `.worktrees/feature`,
`.worktrees/hotfix`) statt, während Releases über zweistellige Branches (`release/vX.Y`) mit dreistelligen
SemVer-Tags (`vX.Y.Z`) ausgerollt werden.

Ticket `[TD-32]` ([`#55`](https://github.com/stefc/ferrum/issues/55)) schließt drei eng gekoppelte
Pipeline-Lücken:

1. **Deterministisches `release/vX.Y`-SemVer-Tagging mit Branch-Präfix-Guard (`release.yml`):** Ableitung von
   `vX.Y.Z` aus [`Cargo.toml`](../../Cargo.toml) (`[workspace.package].version`) inklusive harter
   Plausibilitätsprüfung gegen `${GITHUB_REF_NAME}`, damit ein Push auf `release/vX.Y` niemals versehentlich
   ein fremdes SemVer-Tag überschreibt.
2. **Worktree-sichere Cargo-Rerun-Trigger (`crates/common/build.rs`):** Vollständige Auflösung von `HEAD`,
   `logs/HEAD`, symbolischer Branch-Ref und `packed-refs` über `git -C <manifest_dir> rev-parse --git-path`,
   damit `FERRUM_VERSION` (`<major>.<minor>.<height>+<hash>`) auch in `.worktrees/*` mit warmem `target/` bei
   jedem Commit-, Amend-, Rebase- oder Branch-Wechsel zuverlässig neu berechnet wird.
3. **Gehärtetes, paralleles ISA- & Zero-SIMD-IRQ-Disassembly-Gate (`scripts/check-isa-gates.py`):**
   Automatische Prüfung aller `6` Target-JSON-Spezifikationen, aller `18` Release-Binaries (bzw. `17` nach der
   `3`-Plattform-Kernel-Konsolidierung aus `[TD-41]` / [#67](https://github.com/stefc/ferrum/issues/67)) sowie
   aller `22` Hardware-IRQ-Fastpath-Stubs (`0` `%xmm`/`%ymm`-Zugriffe) in `Makefile`, `ci.yml` und
   `release.yml`.

```mermaid
flowchart LR
    subgraph Git["Git & Worktree (.worktrees/*)"]
        WT["HEAD + logs/HEAD +\nrefs/heads/* + packed-refs"]
        CT["Cargo.toml\nworkspace.package.version"]
    end

    subgraph Build["Build-Pipeline (Makefile)"]
        BRS["crates/common/build.rs\ngit rev-parse --git-path\n-> FERRUM_VERSION"]
        EFI["Dual-EFI:\nBOOTIA32.EFI + BOOTX64.EFI"]
        KRN["ELF64-Kernels:\na1181 / a1278 / a1425 / a1502\n(stack-check + 0-symbol-gate)"]
        R3["12 signierte Ring-3-ELFs:\n8 userutils + 4 drivers"]
    end

    subgraph Gate["scripts/check-isa-gates.py"]
        JS["Stufe 1: targets/*.json\nFeature-Whitelist"]
        DIS["Stufe 2: llvm-objdump -d\nCore2 / BootX64 / Ivy / Bdw"]
        IRQ["Stufe 3: 22x irq_stub_*\nZero-SIMD (%xmm/%ymm == 0)"]
    end

    subgraph CI["GitHub Actions"]
        CIY["ci.yml (dev / main):\nmake esp-release + isa-check"]
        RELY["release.yml (release/vX.Y):\nBranch-SemVer-Guard + Tag vX.Y.Z"]
    end

    WT --> BRS
    CT --> BRS
    BRS --> EFI
    BRS --> KRN
    BRS --> R3
    EFI --> DIS
    KRN --> DIS
    KRN --> IRQ
    R3 --> DIS
    JS --> CIY
    DIS --> CIY
    IRQ --> CIY
    DIS --> RELY
    IRQ --> RELY
    CT --> RELY
```

---

## 2. Exakter Code-IST-Audit (`research` vs. `dev`)

Ein Abgleich zwischen dem Planungs-Worktree (`research`) und dem aktuellen Hauptentwicklungszweig (`dev`, nach
Commit `eb96de2` sowie dem ersten M13-Phase-1-Vorstoß `0387866`) zeigt genau, welche Basisarbeiten auf `dev`
bereits eingeflossen sind und welche **kritischen Rest-Drifts und Prüflücken** für den vollständigen Abschluss
von `[TD-32]` noch behoben werden müssen:

### 2.1 Teil A — Release- & CI-Workflows (`release.yml`, `ci.yml`, `Makefile`)

- **Bereits auf `dev` umgesetzt (`eb96de2` & `0387866`):**
  - [`.github/workflows/release.yml`](../../.github/workflows/release.yml) liest `PKG_VER` aus
    [`Cargo.toml`](../../Cargo.toml), übergibt `BOOT_LABEL="ϜerrumΩΣ (v${PKG_VER})"` /
    `BOOT_LABEL_ASCII="FerrumOS (v${PKG_VER})"` samt `target/drivers` und `target/fonts` an
    [`scripts/make-usb-img.sh`](../../scripts/make-usb-img.sh) und setzt `TAG="v${PKG_VER}"`.
  - [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) und `release.yml` rufen bereits
    `python3 scripts/check-isa-gates.py` auf.
- **Verbleibende Lücken auf `dev`:**
  1. **Fehlender Branch-zu-`Cargo.toml`-Präfix-Guard in `release.yml` (Abnahmekriterium 1 aus `#55`):**
     Aktuell liest `release.yml` `PKG_VER` per ungeankertem Zeilen-Regex (`^version\s*=`) ohne Abgleich gegen
     `${GITHUB_REF_NAME}`. Wird versehentlich ein Stand mit `version = "0.14.0"` auf `release/v0.13` gepusht
     (oder ein Hotfix ohne Patch-Bump auf `release/v0.12`), überschreibt `git tag -f "v${PKG_VER}"` +
     `git push --force` stillschweigend ein falsches Release-Tag. Stattdessen muss Python `tomllib` exakt
     `["workspace"]["package"]["version"]` lesen und für `release/v<X>.<Y>` zwingend
     `PKG_VER.startswith("<X>.<Y>.")` (sowie für historische dreistellige Branches `release/v<X>.<Y>.<Z>`
     exakte Gleichheit) erzwingen.
  2. **Fehlende `llvm-tools-preview`-Komponente in `ci.yml` & `release.yml`:** Beide Workflows installieren
     `dtolnay/rust-toolchain@nightly` bislang **ohne** `llvm-tools-preview`, und `check-isa-gates.py` sucht im
     Gegensatz zu [`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py)
     (`find_rustup_llvm_bin()`) nicht im Rustup-Sysroot. Auf Ubuntu-Runnern ohne globales
     `/usr/bin/llvm-objdump` fällt der Check unbemerkt auf GNU `/usr/bin/objdump` zurück. Zwar disassembliert
     GNU `objdump` auf `x86_64-linux-gnu` sowohl `elf64-x86-64` als auch `pei-x86-64`/`pei-i386` (`.EFI`),
     setzt aber abweichende Präfix-Tokens (`repz`, `data16`, `rex.W`).
  3. **Fehlende Einbindung in `make esp-release` / `make image-release`:** Im [`Makefile`](../../Makefile)
     existiert das Ziel `isa-check`, es hängt aber noch nicht als Pflichtschritt an `esp-release` und
     `image-release`, sodass lokale Release- und USB-Stick-Builds ohne CI das ISA-Gate überspringen.

### 2.2 Teil B — Worktree-Rerun-Trigger in `crates/common/build.rs`

- **Stand auf `research`:** [`crates/common/build.rs`](../../crates/common/build.rs) prüft starr
  `Path::new("../../.git").join("HEAD")`. In jedem Git-Worktree (`.worktrees/*`) ist `../../.git` jedoch eine
  Textdatei (`gitdir: /.../.git/worktrees/<name>`), sodass `../../.git/HEAD` als Dateipfad nicht existiert
  (`exists() == false`), `register_git_rerun_hints()` sofort abbricht und Cargo keinerlei Git-Rerun-Trigger
  registriert.
- **Stand auf `dev` (`0387866`) & verbleibende Randfälle:** Auf `dev` nutzt `build.rs` bereits
  `git rev-parse --git-path HEAD`, `packed-refs` und den aus `HEAD` gelesenen `ref: `-Pfad, lässt aber drei
  reale Fehlerquellen offen:
  1. **Fehlendes `logs/HEAD` (Packed-Ref-zu-Loose-Ref-Übergang):** Wurde ein Branch frisch angelegt oder per
     `git pack-refs` / `git gc` in `packed-refs` komprimiert, existiert `.git/refs/heads/<branch>` beim ersten
     `cargo build` nicht — Cargo kann den nichtexistenten Pfad nicht überwachen und beobachtet nur `HEAD` +
     `packed-refs`. Beim nächsten `git commit` schreibt Git eine **neue** lose Datei
     `.git/refs/heads/<branch>`, während `HEAD` (`ref: refs/heads/<branch>`) und `packed-refs` byte-identisch
     bleiben: `build.rs` wird **nicht** erneut ausgeführt und `FERRUM_VERSION` behält den alten Commit-Hash!
     Die Hinzunahme von `git rev-parse --git-path logs/HEAD` schließt diese Lücke vollständig, weil Git bei
     jedem Commit, Amend, Rebase, Merge, Reset und Checkout im jeweiligen Worktree zwingend das
     Worktree-eigene Reflog fortschreibt.
  2. **Fehlende Arbeitsverzeichnis-Bindung (`git -C <manifest_dir>`):** `Command::new("git")` wird ohne
     `.current_dir(&manifest_dir)` gestartet und manuell relativ zu `env::current_dir()` aufgelöst; zudem ist
     `git symbolic-ref -q HEAD` robuster als String-Splitting auf `HEAD`.
  3. ** Reproduzierbarer Tarball-/Offline-Fallback:** Fehlt `.git` (z. B. `git archive`-Quellpaket oder
     isolierte Build-Sandbox ohne `git`), muss `build.rs` deterministisch auf `FERRUM_GIT_HEIGHT_OVERRIDE` /
     `FERRUM_GIT_HASH_OVERRIDE` (sofern gesetzt, inkl. `cargo:rerun-if-env-changed`) bzw. `"0"` und
     `"unknown"` zurückfallen, ohne Warnungen oder Panics auszulösen.

### 2.3 Teil C — Empirischer Disassembly-Audit & Lücken der `check-isa-gates.py`-Erstfassung (`0387866`)

Ein vollständiger Disassembly-Lauf über alle `18` aktuell auf `dev` gebauten Release-Artefakte deckt fünf
konkrete Schwachstellen in der Erstfassung von `scripts/check-isa-gates.py` auf:

1. **Unvollständige Core-2-Duo-Verbotsliste (`RE_FORBIDDEN_CORE2`):**
   - Die Erstfassung prüft nur VEX (`v*`), SSE4.1, `lzcnt`, `invpcid` und `rdtscp`.
   - **Komplett ungeprüft** blieben **SSE4.2** (`pcmpestri`, `pcmpestrm`, `pcmpistri`, `pcmpistrm`, `pcmpgtq`,
     `crc32[bwlq]?`, `popcnt[wlq]?`), **VEX-BMI1/BMI2** (`andn`, `bextr`, `blsi`, `blsmsk`, `blsr`, `bzhi`,
     `mulx`, `pdep`, `pext`, `rorx`, `sarx`, `shlx`, `shrx`), die **`XSAVE`-Familie** (`xsave*`, `xrstor*`),
     **`AES-NI` / `PCLMULQDQ`**, **`MOVBE` / `ADX`** (`adcx`, `adox`), **`RDRAND` / `RDSEED`** sowie
     **`FSGSBASE`** (`rdfsbase`..`wrgsbase`). Jede dieser Instruktionen löst auf dem `A1181` (`MacBook5,2`,
     Core 2 Duo Penryn) sofort `#UD` aus.
2. **Architektur-Feinheit `F3 0F BC` (`REP BSF` / `tzcnt`) vs. `F3 0F BD` (`REP BSR` / `lzcnt`):**
   - Die reale Disassembly-Analyse zeigt in `ferrumOs.efi32` (`"cpu": "core2"`) `33` Vorkommen und in
     `kernel.a1181` `30` Vorkommen von `f3 0f bc` (von `llvm-objdump` immer als `tzcntl`/`tzcntq` formatiert,
     selbst mit `--mcpu=core2`), während `lzcnt` (`f3 0f bd`) in sämtlichen Core2-/Ivy-/UEFI-/Ring-3-Binaries
     exakt **`0`-mal** vorkommt.
   - **Technischer Hintergrund (Intel SDM Vol. 2B & LLVM `X86ISelLowering`):** `F3 0F BC` ist auf
     Pre-BMI1-CPUs (`80386` bis `Ivy Bridge`) rückwärtskompatibel als `REP BSF` definiert (kein `#UD`, für
     `src != 0` identischer Ergebniswert zu `TZCNT`; für `src == 0` generiert LLVM solange `-bmi` aktiv ist
     explizite Zero-Guards bzw. nutzt das Ergebnis nur in `0 >> cl`-Ausdrücken wie `pixel.rs:54`). Im
     Gegensatz dazu berechnet `F3 0F BD` (`REP BSR`) auf Core 2 Duo und Ivy Bridge `31 - clz(x)` statt
     `clz(x)` (stille Datenkorruption!) und VEX-BMI1-Opcodes (`andn`, `blsr`, `bextr` …) werfen sofort `#UD`.
   - **Konsequenz für das Gate:** Ein pauschales Mnemonic-Verbot von `tzcnt` würde jeden `core`-Build
     fehlschlagen lassen. Stattdessen muss das Gate **zweistufig** prüfen: **(a)** statische Validierung aller
     `targets/*.json`, dass `+bmi`, `+bmi2` und `+lzcnt` nirgends auf Core2/Ivy/UEFI/User aktiviert sind
     (damit LLVM niemals ungeguardetes BMI1-`TZCNT` für `src == 0` emittiert), und **(b)** hartes
     `0`-Treffer-Verbot für `lzcnt[bwlq]?` (`F3 0F BD`) sowie alle VEX-BMI1/BMI2-Mnemonics im Disassembly.
3. **Gefährlich weites `BOOTX64.EFI`-Profil (`RE_FORBIDDEN_IVY` auf PE/COFF ohne Funktionssymbole):**
   - Weil `rust-lld -flavor link` Debug-Symbole in `.pdb` auslagert, besitzt `target/ferrumOs.efi64`
     (`BOOTX64.EFI`) im PE/COFF-Image nur einen einzigen Abschnittskopf `<.text>:`.
   - Da `ferrum_common::audio_dt` und `ferrum_hal_framebuf::transfer` per `CPUID` (`avx_runtime_ok` in
     `crates/boot/src/main.rs`) geschützte `#[target_feature(enable = "avx")]`-Funktionen enthalten, prüfte
     `0387866` ganz `BOOTX64.EFI` nur mit `RE_FORBIDDEN_IVY`. Dadurch wären versehentlich eingestreute
     **Legacy-SSE4.1-, SSE4.2-, `popcnt`-, `crc32`-, `xsave*`-, `invpcid`- oder `rdtscp`-Opcodes** im
     ungegateten Hauptpfad von `BOOTX64.EFI` unentdeckt geblieben — obwohl `BOOTX64.EFI` auch das 64-Bit-EFI
     des Core-2-Duo-MacBooks **`A1181` (`MacBook5,2`)** bootet!
   - Der echte Disassembly-Befund von `BOOTX64.EFI` beweist: Im gesamten Binary kommen **ausschließlich** `23`
     VEX-codierte AVX-1.0-FP-/Streaming-Mnemonics (`vaddps`..`vzeroupper`, `vmovntdq`) sowie das
     CPUID-gegatete `xgetbv`/`xsetbv`-Paar in `efi_start` vor — und **`0`**
     Legacy-SSE4.1/4.2/`popcnt`/`crc32`/`xsave*`/`invpcid`/`rdtscp`-Instruktionen. Ein eigenes
     **`bootx64`-Profil** verbietet daher sämtliche Legacy-Post-SSE2-Erweiterungen im gesamten Binary und
     erlaubt ausschließlich die eng abgegrenzte AVX-1.0-FP/NT-Mnemonic-Whitelist.
4. **Fehlende AVX2-`%ymm`-Integer-Prüfung & ungegatetes `invpcid` auf Ivy Bridge (`kernel.a1278` / `a1425`):**
   - Ivy Bridge beherrscht AVX 1.0 (`256-Bit-%ymm` für Floating-Point sowie `vptest` und `vperm2f128`), wirft
     aber bei **jeder 256-Bit-Integer-Vektorinstruktion** (`vpaddd %ymm...`, `vpxor %ymm...`,
     `vpshufb %ymm...`, `vpcmpeqb %ymm...` — erst AVX2/Haswell!) sofort `#UD`. Die Erstfassung prüfte nur
     wenige AVX2-Sondernamen (`vpermq`, `vpbroadcast*`), nicht aber `vp*` mit `%ymm`-Operanden!
   - Zudem ist `raw_invpcid` (`.byte 0x66, 0x0f, 0x38, 0x82, 0x01` in
     [`crates/kernel/src/arch/cpu_caps.rs`](../../crates/kernel/src/arch/cpu_caps.rs)) auf
     `not(feature = "target-a1181")` hinter `TlbFlushStrategy::PcidInvpcid` (`CPUID.07H:EBX[10]`)
     einkompiliert. Im Ivy-Kernel muss `check-isa-gates.py` daher sicherstellen, dass `invpcid`
     **ausschließlich** innerhalb der CPUID-gegateten TLB-Flush-Symbole (`tlb_flush_pcid`, `tlb_flush_vaddr`,
     `raw_invpcid` sowie deren Inlining-Aufrufer `teardown_slot` und `dispatch_syscall`) auftritt und
     nirgendwo sonst.
5. **Fehlendes AVX-512-Gate auf `kernel.a1502`, fehlendes Zero-SIMD-IRQ-Gate, fehlende Pflicht-Artefaktliste &
   `7-s`-Seriell-Laufzeit:**
   - `kernel.a1502` wurde bisher mit `pattern = None` gar nicht disassembliert (kein Schutz gegen AVX-512
     `%zmm` / `{%k1}`), fehlende `target/userutils/*.elf`-Dateien hätten bei leerem `glob` keinen Fehler
     ausgelöst, die `22` `irq_stub_*`-Symbole wurden nicht auf Zero-SIMD geprüft, und die serielle Ausführung
     benötigte `~7 s` statt `< 1,5 s` parallel.

---

## 3. Verbindliche ISA- & IRQ-Prüfmatrix

| Artefakt-Klasse | Pfad(e) (`target/`) | Target-Spec (`targets/*.json`) | Erlaubte ISA-Baseline | Strikt verbotene Instruktionen (`0` Treffer) | Kontrollierte CPUID-Ausnahmen |
|---|---|---|---|---|---|
| **32-Bit-UEFI-Bootloader** | `target/ferrumOs.efi32` (`BOOTIA32.EFI`) | `i686-unknown-uefi-sse2.json` (`cpu: core2`, `SSE2`/`SSSE3`) | x86-32 + `SSE2` + `SSSE3` | Alle `v*` (AVX/AVX2/FMA/AVX-512), SSE4.1, SSE4.2 (`pcmp*str*`, `pcmpgtq`, `crc32`, `popcnt`), `lzcnt`, VEX-BMI1/2, `xsave*`/`xrstor*`, `aes*`/`pclmulqdq`, `movbe`, `adcx`/`adox`, `rdrand`/`rdseed`, `invpcid`, `rdtscp` | *Keine* (`32-Bit`-Pfad hat `0` AVX-Dispatch) |
| **64-Bit-UEFI-Bootloader** | `target/ferrumOs.efi64` (`BOOTX64.EFI`) | `x86_64-unknown-uefi-sse2.json` (`cpu: x86-64`, `SSE2`) | x86-64 + `SSE2` | Alle Legacy-SSE4.1/SSE4.2/`popcnt`/`crc32`, `lzcnt`, VEX-BMI1/2, alle AVX2/FMA3/AVX-512, alle `vp*` auf `%ymm`, `xsave*`/`xrstor*`, `invpcid`, `rdtscp`, `fsgsbase`, `movbe`, `adcx`/`adox`, `rdrand`/`rdseed` | Nur CPUID-gegatete AVX-1.0-FP/NT-Mnemonics (`v*ps`, `v*ss`, `vmovdqa`/`u`, `vmovntdq`, `vextractf128`, `vinsertf128`, `vbroadcastss`, `vzeroupper`) + `xgetbv`/`xsetbv` in `efi_start` |
| **Core-2-Duo-Kernel (`A1181`)** | `target/x86_64-unknown-none-core2/release/ferrum-kernel` (`kernel.a1181` bzw. `[TD-41]` `kernel.core2`) | `x86_64-unknown-none-core2.json` (`SSE2`/`SSSE3`) | x86-64 + `SSE2` + `SSSE3` (`fxsave64`) | Alle `v*` (AVX/AVX2/FMA/AVX-512), SSE4.1, SSE4.2 (`crc32`, `popcnt`, `pcmp*str*`, `pcmpgtq`), `lzcnt`, VEX-BMI1/2, `xsave*`/`xrstor*`, `invpcid`, `rdtscp`, `fsgsbase`, `aes*`/`pclmulqdq`, `movbe`, `adcx`/`adox`, `rdrand`/`rdseed` | `xgetbv`/`xsetbv` nur hinter `CR4.OSXSAVE` / `CPUID`-Prüfung (`ap_tramp_end`, `read_control_regs`, `dispatch_sysinfo_ro`) |
| **Ivy-Bridge-Kernel (`A1278`, `A1425`)** | `target/x86_64-unknown-none-ivy/release/ferrum-kernel` (+ `target/kernel-a1425/...`, bzw. `[TD-41]` `kernel.ivy`) | `x86_64-unknown-none-ivy.json` (`SSE2`..`AVX 1.0`) | x86-64 + `SSE4.2` + `AVX 1.0` + `XSAVEOPT` | Alle FMA3/FMA4 (`vfmadd*`/`vfmsub*`/`vfnm*`), AVX2 (`vgather*`, `vpgather*`, `vpermq`/`d`/`ps`/`pd`, `vperm2i128`, `vextracti128`, `vinserti128`, `vpbroadcast*`, `vpblendd`, `vpmaskmov*`, `vpsllv*`/`vpsrlv*`/`vpsravd`), **alle `vp*` (außer `vptest`) mit `%ymm`**, `lzcnt`, VEX-BMI1/2, `movbe`, `adcx`/`adox`, `rdseed`, `xsavec*`/`xsaves*`, AVX-512 (`%zmm`/`{%k}`) | `invpcid` (`raw_invpcid`) ausschließlich in CPUID-gegateten TLB-Flush-Symbolen (`tlb_flush_pcid`, `tlb_flush_vaddr`, `teardown_slot`, `dispatch_syscall`) |
| **Broadwell-Kernel (`A1502`, künftig `A1708`)** | `target/x86_64-unknown-none-broadwell/release/ferrum-kernel` (`kernel.a1502` bzw. `[TD-41]` `kernel.broadwell`) | `x86_64-unknown-none-broadwell.json` (`AVX2` + `FMA3`) | x86-64 + `AVX2` + `FMA3` + `INVPCID` | Sämtliche **AVX-512 / EVEX**-Instruktionen (`%zmm0..31`, Opmask-Register `{%k0..7}`, `{z}`, `{1to*}`) sowie `xsaves*`/`xrstors*` | Voller Broadwell-Befehlssatz |
| **12 signierte Ring-3-ELFs** | `8× target/userutils/*.elf` + `4× target/drivers/*.elf` | `x86_64-unknown-none-user-sse2.json` (`SSE2`) | x86-64 + `SSE2` (universell `A1181`..`A1708`) | Exakt wie **Core-2-Duo-Kernel** + zusätzlich `0` `xgetbv`/`xsetbv` und `0` privilegierte Systeminstruktionen | *Keine* (`100 %` portabler Ring-3-Userspace) |
| **22 Hardware-IRQ-Stubs** | In allen gebauten Kernel-ELFs (`irq_stub_*` in [`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs)) | Alle Kernel-Targets (`core2`, `ivy`, `broadwell`) | Reines Integer-`global_asm!` | **`0` Referenzen auf `%xmm*`, `%ymm*`, `%zmm*`, `%mm*`** und `0` VEX-/FPU-Mnemonics (`v*`, `fxsave*`, `xsave*`) direkt im Fastpath (`irq_save_fpu_stub` separat: auf `core2` `0` `xsave*`) | Präemptiver Ring-3-Pfad (`40:`) ruft isoliert `call irq_save_fpu_stub` auf |

---

## 4. Technischer Umsetzungsentwurf

### 4.1 Teil A — Release-SemVer-Präfix-Guard & CI-Toolchain (`release.yml`, `ci.yml`, `Makefile`)

#### 1. Deterministischer Branch-zu-`Cargo.toml`-Guard in `.github/workflows/release.yml`

Vor dem Bau bzw. beim Metadaten-Schritt liest ein kompakter Python-3.11+-Check (`tomllib`) die exakte
Workspace-Version aus [`Cargo.toml`](../../Cargo.toml) und gleicht sie bei Branch-Pushes
(`refs/heads/release/v*`) hart gegen `${GITHUB_REF_NAME}` ab:

```yaml
      - name: Validate Cargo.toml SemVer against release/vX.Y branch
        id: semver
        env:
          REF_NAME: ${{ github.ref_name }}
          REF_TYPE: ${{ github.ref_type }}
          EVENT_NAME: ${{ github.event_name }}
        run: |
          python3 - <<'PY'
          import os, re, sys, tomllib

          with open("Cargo.toml", "rb") as fp:
              data = tomllib.load(fp)
          pkg_ver = data["workspace"]["package"]["version"].strip()
          m_ver = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?", pkg_ver)
          if not m_ver:
              print(f"::error::Ungueltige SemVer in Cargo.toml: {pkg_ver!r}", file=sys.stderr)
              sys.exit(1)
          major, minor, _patch = m_ver.groups()

          ref_name = os.environ.get("REF_NAME", "")
          if ref_name.startswith("release/v"):
              branch_ver = ref_name.removeprefix("release/v")
              # Neues zweistelliges Schema: release/vX.Y -> Cargo.toml muss X.Y.* tragen
              if re.fullmatch(r"\d+\.\d+", branch_ver):
                  expected_prefix = f"{branch_ver}."
                  if not pkg_ver.startswith(expected_prefix):
                      print(
                          f"::error::Branch {ref_name!r} verlangt Cargo.toml-Version "
                          f"'{branch_ver}.Z', gefunden: {pkg_ver!r}!",
                          file=sys.stderr,
                      )
                      sys.exit(1)
              # Legacy-Kompatibilitaet: release/vX.Y.Z -> Cargo.toml muss exakt X.Y.Z tragen
              elif re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", branch_ver):
                  if pkg_ver != branch_ver:
                      print(
                          f"::error::Legacy-Branch {ref_name!r} stimmt nicht mit "
                          f"Cargo.toml ({pkg_ver!r}) ueberein!",
                          file=sys.stderr,
                      )
                      sys.exit(1)
              else:
                  print(f"::error::Unbekanntes Release-Branch-Format: {ref_name!r}", file=sys.stderr)
                  sys.exit(1)

          with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as out:
              out.write(f"pkg_ver={pkg_ver}\n")
              out.write(f"tag=v{pkg_ver}\n")
          print(f"Release-SemVer validiert: Cargo.toml={pkg_ver} -> Tag=v{pkg_ver} (Branch={ref_name})")
          PY
```

Damit werden sowohl reguläre Releases (`release/v0.13` → `v0.13.0`) als auch Hotfix-Releases auf demselben
Zweig (`release/v0.13` mit gebumpter `Cargo.toml` → `v0.13.1`), historische dreistellige Branches
(`release/v0.11.0`) und manuelle `workflow_dispatch`-Testläufe ohne jede Tag-Drift unterstützt.

#### 2. Garantierter `llvm-objdump` in `ci.yml` & `release.yml` sowie `Makefile`-Integration

- In [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)
  (`components: rust-src, rustfmt, clippy, llvm-tools-preview`) und
  [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
  (`components: rust-src, llvm-tools-preview`) wird `llvm-tools-preview` ergänzt. Dadurch steht exakt der zur
  aktiven Rust-Nightly-LLVM-Version passende `llvm-objdump` im Rustup-Sysroot bereit (keine Versionslücke
  zwischen `rustc`-LLVM-Codegen und älterem Ubuntu-Binutils-`objdump`!).
- Im [`Makefile`](../../Makefile) wird `$(MAKE) isa-check` direkt am Ende von `esp-release` und
  `image-release` ausgeführt. Dadurch ist lokal wie in CI garantiert, dass kein Release-ESP-Verzeichnis und
  kein `ferrumos.img` mit verbotenen Opcodes entstehen kann.

---

### 4.2 Teil B — Worktree-sicheres `crates/common/build.rs`

`crates/common/build.rs` führt alle `git`-Aufrufe explizit mit `.current_dir(manifest_dir)` aus und
registriert über `git rev-parse --git-path` sämtliche Dateien, die sich bei Commits, Branch-Wechseln, Rebases,
Amends oder `git pack-refs` im Haupt-Checkout **oder** in `.worktrees/<name>` ändern können:

```rust
fn git_output(manifest_dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(manifest_dir)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn git_path(manifest_dir: &Path, rel: &str) -> Option<PathBuf> {
    let raw = git_output(manifest_dir, &["rev-parse", "--git-path", rel])?;
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        Some(p)
    } else {
        Some(manifest_dir.join(p))
    }
}

fn emit_rerun_if_exists(path: Option<PathBuf>) {
    if let Some(p) = path {
        if p.exists() {
            println!("cargo:rerun-if-changed={}", p.display());
        }
    }
}

fn register_git_rerun_hints(manifest_dir: &Path) {
    // 1. Worktree-lokales HEAD (.git/HEAD bzw. .git/worktrees/<name>/HEAD):
    //    feuert bei `git checkout` / `git switch` / Detached-HEAD-Wechseln.
    emit_rerun_if_exists(git_path(manifest_dir, "HEAD"));

    // 2. Worktree-lokales Reflog (.git/logs/HEAD bzw. .git/worktrees/<name>/logs/HEAD):
    //    feuert garantiert auch dann, wenn ein Branch zuvor nur in `packed-refs` stand
    //    und `git commit` erstmals eine neue lose Datei unter `refs/heads/<branch>` anlegt!
    emit_rerun_if_exists(git_path(manifest_dir, "logs/HEAD"));

    // 3. Aufgeloeste symbolische Branch-Ref im gemeinsamen Git-Common-Dir
    //    (z. B. .git/refs/heads/implement oder .git/refs/heads/feature/foo):
    //    feuert auch bei externem Branch-Fast-Forward ohne lokales Reflog-Update.
    if let Some(sym_ref) = git_output(manifest_dir, &["symbolic-ref", "-q", "HEAD"]) {
        emit_rerun_if_exists(git_path(manifest_dir, &sym_ref));
    }

    // 4. Gemeinsame `packed-refs`-Datei (.git/packed-refs):
    //    feuert nach `git gc` / `git pack-refs` / `git fetch`.
    emit_rerun_if_exists(git_path(manifest_dir, "packed-refs"));
}
```

Ergänzend unterstützt `main()` optionale, reproduzierbare Build-Overrides für `git archive`-Tarballs ohne
`.git`-Metadaten:

```rust
    println!("cargo:rerun-if-env-changed=FERRUM_GIT_HEIGHT_OVERRIDE");
    println!("cargo:rerun-if-env-changed=FERRUM_GIT_HASH_OVERRIDE");

    let height = env::var("FERRUM_GIT_HEIGHT_OVERRIDE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| git_output(&manifest_dir, &["rev-list", "--count", "HEAD"]))
        .unwrap_or_else(|| "0".to_owned());
    let hash = env::var("FERRUM_GIT_HASH_OVERRIDE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| git_output(&manifest_dir, &["rev-parse", "--short=7", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_owned());
```

**Verhalten in allen vier Umgebungen:**
- **Haupt-Checkout (`dev`):** Überwacht `.git/HEAD`, `.git/logs/HEAD`, `.git/refs/heads/dev` und
  `.git/packed-refs`.
- **Git-Worktrees (`.worktrees/implement`, `.worktrees/research`, `.worktrees/feature`,
  `.worktrees/hotfix`):** Überwacht `.git/worktrees/<name>/HEAD`, `.git/worktrees/<name>/logs/HEAD`,
  `.git/refs/heads/<branch>` und `.git/packed-refs`.
- **Detached `HEAD` (z. B. `git checkout v0.13.0` oder CI-PR-Merge-Commit):** `symbolic-ref -q HEAD` liefert
  `None` (Exit-Code `1` ohne Warnung), während `HEAD` und `logs/HEAD` jede Bewegung erfassen.
- **Tarball ohne Git:** `register_git_rerun_hints` kehrt sofort sauber zurück; `FERRUM_VERSION` lautet
  `<major>.<minor>.0+unknown` (bzw. nutzt gesetzte `*_OVERRIDE`-Variablen).

---

### 4.3 Teil C — Gehärtetes `scripts/check-isa-gates.py` (3-Stufen-Architektur)

[`scripts/check-isa-gates.py`](../../scripts/check-isa-gates.py) wird auf eine schnelle, deterministische
**3-Stufen-Prüfung** ausgebaut (reine Python-3-Standardbibliothek + `llvm-objdump` aus Rustup-`llvm-tools` mit
System-`llvm-objdump`/`objdump`-Fallback):

#### Stufe 1: Statisches `targets/*.json`-Feature-Audit (`check_target_specs()`)

Prüft alle Target-Spezifikationen unter `targets/*.json` vorab auf verbotene `+feature`-Aktivierung, damit
LLVM niemals BMI1-`TZCNT`-Semantik ohne Zero-Guard oder unerlaubte Vektor-Features freischaltet:

- `i686-unknown-uefi-sse2.json`, `x86_64-unknown-uefi-sse2.json`, `x86_64-unknown-none-core2.json`,
  `x86_64-unknown-none-user-sse2.json`: erlaubt sind ausschließlich `+sse`, `+sse2` (sowie `+sse3`, `+ssse3`
  auf `core2` und `i686-uefi`); jedes `+avx*`, `+sse4*`, `+popcnt`, `+bmi*`, `+lzcnt`, `+fma*`, `+xsave*`,
  `+invpcid`, `+movbe`, `+adx` bricht sofort ab.
- `x86_64-unknown-none-ivy.json`: zusätzlich `+sse3`, `+ssse3`, `+sse4.1`, `+sse4.2`, `+popcnt`, `+avx`,
  `+xsave`, `+xsaveopt`, `+f16c`, `+rdrnd` zulässig; jedes `+avx2`, `+fma`, `+bmi`, `+bmi2`, `+lzcnt`,
  `+invpcid`, `+avx512*` bricht sofort ab.
- `x86_64-unknown-none-broadwell.json`: jedes `+avx512*` / `+evex*` bricht sofort ab.

#### Stufe 2: Paralleles Disassembly-Gate über alle Pflicht-Artefakte (`ThreadPoolExecutor`)

1. **Tool-Auflösung analog `check-stack-sizes.py`:** Sucht `llvm-objdump` zuerst im aktiven
   `rustc --print sysroot` (`lib/rustlib/*/bin/llvm-objdump`), danach `llvm-objdump` / `objdump` im `PATH`.
2. **Pflicht-Artefaktliste (kein stilles Überspringen bei fehlenden Binaries!):**
   - `BOOTIA32.EFI` (`target/ferrumOs.efi32`) → Profil `core2` (mit `allow_os_xgetbv=False`),
   - `BOOTX64.EFI` (`target/ferrumOs.efi64`) → Profil `bootx64`,
   - Kernel-ELFs: unterstützt sowohl das aktuelle `4`-Kernel-Layout (`core2` `a1181`, `ivy` `a1278` +
     `target/kernel-a1425/.../ferrum-kernel` `a1425`, `broadwell` `a1502`) als auch vorwärtskompatibel das
     `3`-Plattform-Kernel-Layout aus `[TD-41]`
     ([`docs/research/platform-kernels-plan.md`](platform-kernels-plan.md)), fordert aber zwingend mindestens
     je ein existierendes `core2`-, `ivy`- und `broadwell`-Kernel-ELF,
   - Exakt alle **`8` User-Utilities** (`coreutils.elf`, `cpuutils.elf`, `fsutils.elf`, `hudutils.elf`,
     `hwutils.elf`, `kbdutils.elf`, `procutils.elf`, `shellutils.elf`) → Profil `user_core2` (`0`
     `xgetbv`/`xsetbv`),
   - Exakt alle **`4` Ring-3-Treiber** (`audio-drv.elf`, `storage-drv.elf`, `usb-drv.elf`, `vfs-server.elf`) →
     Profil `user_core2` (`0` `xgetbv`/`xsetbv`).
3. **Präfix-robuster Zeilen-Parser & Profil-Regeln:**

```python
INSN_PREFIXES = frozenset({
    "lock", "rep", "repe", "repz", "repne", "repnz",
    "data16", "addr32", "rex", "rex.w", "rex64",
    "cs", "ds", "es", "fs", "gs", "ss", "bnd", "notrack",
})

RE_CORE2_FORBIDDEN = re.compile(
    r"^(?:"
    r"v[a-z0-9_]+"  # Alle VEX/EVEX-Instruktionen (AVX, AVX2, FMA3, AVX-512)
    # SSE4.1
    r"|pblendvb|blendvpd|blendvps|pblendw|blendpd|blendps"
    r"|roundps|roundpd|roundss|roundsd|dpps|dppd|mpsadbw|phminposuw"
    r"|pmovsxbw|pmovsxbd|pmovsxbq|pmovsxwd|pmovsxwq|pmovsxdq"
    r"|pmovzxbw|pmovzxbd|pmovzxbq|pmovzxwd|pmovzxwq|pmovzxdq"
    r"|pmuldq|pmulld|pcmpeqq|packusdw|pminsb|pminsd|pminuw|pminud"
    r"|pmaxsb|pmaxsd|pmaxuw|pmaxud|pinsrb|pinsrd|pinsrq"
    r"|pextrb|pextrd|pextrq|extractps|insertps|ptest|movntdqa"
    # SSE4.2 + POPCNT + CRC32
    r"|pcmpestri|pcmpestrm|pcmpistri|pcmpistrm|pcmpgtq|crc32[bwlq]?|popcnt[wlq]?"
    # AES-NI / PCLMUL / RDRAND / RDSEED / MOVBE / ADX
    r"|aes(?:enc|enclast|dec|declast|imc|keygenassist)|pclmulqdq"
    r"|rdrand[wlq]?|rdseed[wlq]?|movbe[wlq]?|adcx[lq]?|adox[lq]?"
    # LZCNT (F3 0F BD -> REP BSR!) & VEX-BMI1 / BMI2
    r"|lzcnt[bwlq]?|andn[lq]?|bextr[lq]?|blsi[lq]?|blsmsk[lq]?|blsr[lq]?"
    r"|bzhi[lq]?|mulx[lq]?|pdep[lq]?|pext[lq]?|rorx[lq]?|sarx[lq]?|shlx[lq]?|shrx[lq]?"
    # XSAVE / INVPCID / RDTSCP / FSGSBASE
    r"|xsave(?:64|opt|opt64|c|c64|s|s64)?|xrstor(?:64|s|s64)?"
    r"|invpcid|rdtscp|rdfsbase[lq]?|rdgsbase[lq]?|wrfsbase[lq]?|wrgsbase[lq]?"
    r")$"
)

# Explizite AVX-1.0-FP/NT-Whitelist fuer CPUID-gegatete Helfer in BOOTX64.EFI
# (audio_dt::*_avx & hal_framebuf::*_avx; KEINE Legacy-SSE4.*, KEINE 256-Bit-Integer-AVX2!):
ALLOWED_BOOTX64_AVX1 = frozenset({
    "vaddps", "vaddss", "vandps", "vandnps", "vorps", "vxorps",
    "vsubps", "vsubss", "vmulps", "vmulss", "vdivps", "vdivss",
    "vminps", "vminss", "vmaxps", "vmaxss", "vsqrtps", "vsqrtss",
    "vrsqrtps", "vrsqrtss", "vrcpps", "vrcpss",
    "vcmpps", "vcmpss", "vcmpeqps", "vcmpltps", "vcmpleps", "vcmpunordps",
    "vcmpneqps", "vcmpnltps", "vcmpnleps", "vcmpordps",
    "vblendps", "vblendvps", "vshufps", "vunpcklps", "vunpckhps",
    "vmovaps", "vmovups", "vmovss", "vmovlps", "vmovhps", "vmovlhps", "vmovhlps",
    "vmovsldup", "vmovshdup", "vmovmskps",
    "vmovdqa", "vmovdqu", "vmovntdq", "vmovntps", "vmovd", "vmovq",
    "vcvtsi2ss", "vcvtsi2ssl", "vcvtsi2ssq", "vcvttps2dq", "vcvtps2dq", "vcvtdq2ps",
    "vextractf128", "vinsertf128", "vperm2f128", "vpermilps", "vbroadcastss", "vbroadcastf128",
    "vmaskmovps", "vinsertps", "vextractps", "vroundps", "vroundss",
    "vzeroupper", "vzeroall",
})

RE_IVY_FORBIDDEN = re.compile(
    r"^(?:"
    r"vfmadd[0-9a-z]*|vfmsub[0-9a-z]*|vfnmadd[0-9a-z]*|vfnmsub[0-9a-z]*"
    r"|vfmaddsub[0-9a-z]*|vfmsubadd[0-9a-z]*"
    r"|vgather[a-z0-9]+|vpgather[a-z0-9]+|vpermq|vpermd|vpermps|vpermpd"
    r"|vperm2i128|vextracti128|vinserti128|vpbroadcast[bwdq]|vbroadcasti128"
    r"|vpblendd|vpmaskmov[dq]|vpsllv[dq]|vpsrlv[dq]|vpsravd"
    r"|lzcnt[bwlq]?|andn[lq]?|bextr[lq]?|blsi[lq]?|blsmsk[lq]?|blsr[lq]?"
    r"|bzhi[lq]?|mulx[lq]?|pdep[lq]?|pext[lq]?|rorx[lq]?|sarx[lq]?|shlx[lq]?|shrx[lq]?"
    r"|movbe[wlq]?|adcx[lq]?|adox[lq]?|rdseed[wlq]?"
    r"|xsavec(?:64)?|xsaves(?:64)?|xrstors(?:64)?"
    r")$"
)

# 256-Bit-Integer-SIMD auf %ymm ist erst AVX2 (Haswell+); Ausnahme: `vptest` (AVX 1.0)!
RE_AVX2_INT_MNEM = re.compile(r"^vp(?!test$)[a-z0-9]+$")
RE_AVX512_OPERAND = re.compile(r"%zmm\d+|\{%k[0-7]\}|\{1to\d+\}")
ALLOWED_IVY_INVPCID_SYMS = (
    "tlb_flush_pcid",
    "tlb_flush_vaddr",
    "raw_invpcid",
    "teardown_slot",
    "dispatch_syscall",
)
```

#### Stufe 3: Zero-SIMD-IRQ-Fastpath-Gate (`check_kernel_irq_stubs()`)

Während desselben `llvm-objdump -d`-Durchlaufs über jedes Kernel-ELF verfolgt der Scanner das aktuelle
Funktionssymbol `<name>:` und erzwingt für die Hardware-IRQ-Stubs aus
[`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs):

- **Vollständigkeit:** Alle **`22` Pflicht-IRQ-Symbole** (`irq_stub_apic_timer`, `irq_stub_ipi_resched`,
  `irq_stub_ipi_tlb`, `irq_stub_apic_spurious`, `irq_stub_apic_error`, `irq_stub_pic_spurious` sowie
  `irq_stub_pci_0` bis `irq_stub_pci_15`) müssen im Kernel-ELF vorhanden sein.
- **Zero-SIMD-Clobber:** Innerhalb dieser `22` Symbole darf **keine einzige Instruktion** ein `%xmm*`-,
  `%ymm*`-, `%zmm*`- oder `%mm*`-Register referenzieren oder einen SIMD-/FPU-Mnemonic (`v*`, `fxsave*`,
  `fxrstor*`, `xsave*`, `xrstor*`) direkt ausführen (die Ring-3-Preemption-Sicherung erfolgt isoliert über
  `call irq_save_fpu_stub`).
- **`A1181`-`fxsave64`-Invariante:** Auf dem Core-2-Duo-Kernel (`kernel.a1181` / `kernel.core2`) muss
  `irq_save_fpu_stub` vorhanden sein und `0` `xsave*`-Instruktionen enthalten.

---

## 5. Umsetzungsphasen & Verifikationsplan (inkl. Negativtests)

### Phase 1: `crates/common/build.rs` härten & Worktree-Rerun verifizieren
1. `register_git_rerun_hints(&manifest_dir)` um `git -C <manifest_dir> rev-parse --git-path` für `HEAD`,
   `logs/HEAD`, `git symbolic-ref -q HEAD` und `packed-refs` sowie `FERRUM_GIT_*_OVERRIDE`-Support ergänzen.
2. **Positiv-/Worktree-Test:** Warmen Inkrememental-Build (`cargo build -p ferrum-common`) in einem
   Git-Worktree ausführen, per Test-Commit / Detached-HEAD-Switch `HEAD` bewegen und prüfen, dass
   `ferrum-common` ohne `cargo clean` neu kompiliert und `FERRUM_VERSION` exakt den neuen `7`-stelligen
   Commit-Hash samt Commit-Höhe trägt.
3. **Packed-Ref-Übergangs- & Tarball-Test:** Prüfen, dass nach `git pack-refs --all` ein neuer Commit über
   `logs/HEAD` zuverlässig einen Rebuild auslöst, und dass eine Kopie ohne `.git` in `/tmp` sauber mit
   `0+unknown` baut.

### Phase 2: `scripts/check-isa-gates.py` auf 3-Stufen-Gate ausbauen
1. Statisches `targets/*.json`-Audit, `find_rustup_llvm_bin()`, parallelen Disassembly-Scanner für alle `18`
   Binaries (vorwärtskompatibel mit `[TD-41]`), `bootx64`-Profil, `vp*`+`%ymm`-AVX2-Detektor,
   `invpcid`-Allowlist, globales AVX-512-Verbot und `22`-Symbol-Zero-SIMD-IRQ-Gate implementieren.
2. **Synthetische Negativtests (`python3 scripts/check-isa-gates.py --self-test`):**
   - *Core 2 Duo / Ring 3:* lehnt `vaddps` (AVX), `pinsrd` (SSE4.1), `popcntl` / `crc32q` / `pcmpistri`
     (SSE4.2), `lzcntl` (`F3 0F BD`), `andnl` / `pdepq` (BMI1/2), `xsave64`, `invpcid`, `rdtscp`, `aesenc`,
     `movbel` deterministisch ab, akzeptiert aber `pextrw`/`pminub`/`pmaxub` (SSE2) und `bsrl`/`bsfl`.
   - *`BOOTX64.EFI`:* akzeptiert `vaddps` / `vmovntdq` / `vzeroupper` (AVX-1.0-FP/NT), lehnt aber `pinsrd`
     (Legacy-SSE4.1), `popcntl` (SSE4.2), `vpaddd %ymm1, %ymm0, %ymm0` (AVX2), `vfmadd231ps` (FMA3), `xsave64`
     und `invpcid` ab.
   - *Ivy Bridge:* akzeptiert `vaddps`, `vptest`, `vperm2f128` und `invpcid` innerhalb
     `<...tlb_flush_pcid...>`, lehnt aber `vpaddd %ymm2, %ymm1, %ymm0` / `vpxor %ymm0, %ymm0, %ymm0`
     (AVX2-256-Bit-Integer), `vfmadd231ps` (FMA3), `lzcntq` (BMI1), `pextq` (BMI2) sowie `invpcid` in einer
     fremden Funktion `<rogue_fn>` ab.
   - *Broadwell & Global:* lehnt `vmovdqa64 %zmm0, %zmm1` und `vpaddd %ymm0, %ymm1, %ymm2 {%k1}` (AVX-512) ab.
   - *Zero-SIMD-IRQ:* lehnt `movdqa %xmm0, (%rsp)` innerhalb `<irq_stub_apic_timer>` sofort ab.
3. **Echter Voll-Lauf:** `python3 scripts/check-isa-gates.py` gegen alle real gebauten Release-Artefakte aus
   `make esp-release` ausführen (`18` Binaries, `0` Verstöße, `22/22` Zero-SIMD-IRQ-Stubs pro Kernel).

### Phase 3: `Makefile`, `ci.yml` & `release.yml` verdrahten
1. `$(MAKE) isa-check` in `esp-release` und `image-release` ([`Makefile`](../../Makefile)) einhängen.
2. `llvm-tools-preview` in [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) und
   [`.github/workflows/release.yml`](../../.github/workflows/release.yml) aktivieren.
3. Den `tomllib`-basierten `release/vX.Y`-zu-`Cargo.toml`-SemVer-Guard in `release.yml` einbauen und lokal mit
   Positiv- (`release/v0.13` ↔ `0.13.0`, `release/v0.13` ↔ `0.13.1`, `release/v0.11.0` ↔ `0.11.0`) sowie
   Negativfällen (`release/v0.13` ↔ `0.14.0` → Exit-Code `1`) verifizieren.
4. Abschließend `make test`, `make clippy` (inkl. Host-`cargo clippy -p ferrum-kernel --lib -- -D warnings`)
   und `make esp-release` grün durchlaufen lassen.
