# Plan: Wechselseitige Release-SemVer-Prüfung (`PE/COFF` ↔ `ELF64 PT_NOTE`) & Versionsanzeige unter dem Volume-Icon

**Tracking:** Backlog-Ticket `[TD-21]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#13](https://github.com/stefc/ferrum/issues/13)

## 1. Ziel & Hintergrund

Zwischen dem Dual-UEFI-Bootloader (`BOOTX64.EFI` als `PE32+` und `BOOTIA32.EFI` als `PE32`) und den modellspezifischen Bare-Metal-Kerneln (`kernel.a1181`..`kernel.a1502` als `ELF64`) wird eine **wechselseitige SemVer-Versionsprüfung** eingeführt:

1. **Statische SemVer-Einbettung in beiden Binärformaten:**
   - **PE/COFF-EFI-App (`ferrum-boot`):** Setzt zur Link-Zeit `MajorImageVersion` und `MinorImageVersion` im PE-`OptionalHeader` (`/version:<major>.<minor>`) **und** bettet den vollständigen `64-Byte`-SemVer-Datensatz (`FerrumVersionRecord`: `<major>.<minor>.<git_height>+<hash>`, z. B. `0.10.245+7778343`) statisch in eine schreibgeschützte, von UEFI `LoadImage()` in den RAM geladene PE-Section **`.fver`** ein.
   - **ELF64-Kernel-App (`ferrum-kernel`):** Bettet exakt denselben `FerrumVersionRecord` statisch als echte `SHT_NOTE`-Sektion (`.note.ferrum.version`, `@note`, `Owner = "FERRUM\0\0"`, `n_type = 0x4656_4552` `"FVER"`) ein, sodass `rust-lld` einen standardkonformen **`PT_NOTE`**-Program-Header erzeugt und die Note zugleich innerhalb von `[__rodata_start, __rodata_end)` (`R + NX`) zur Laufzeit lesbar ist.
2. **Wechselseitige Prüfung ausschließlich im Release-Profil (`cfg!(not(debug_assertions))`):**
   - **Vorwärts (`Bootloader → Kernel`):** `ferrum-boot` parst nach dem Entpacken von `kernel.<modell>` dessen `ELF64`-`PT_NOTE` (`"FVER"`) und bricht **vor** `load_elf64_segments` und **vor** `ExitBootServices()` ab, falls die SemVer von seiner eigenen `.fver`-Version abweicht.
   - **Rückwärts (`Kernel → Bootloader`):** `ferrum-kernel` erhält über `BootInfo` (`FERRUM_BOOT_ABI_VERSION = 8`) Basisadresse und Größe des geladenen Bootloader-PE-Images (`EFI_LOADED_IMAGE_PROTOCOL`), prüft die Grenzen gegen `EfiLoaderCode` in der UEFI-Memory-Map, parst direkt im RAM den PE/COFF-Header (`OptionalHeader` + `.fver`-Section) des Aufrufers und stoppt bei Abweichung sofort mit lila Fehler-Krabbe und Spline-Banner (`BOOT VERSION MISMATCH`), bevor `mm::reclaim_boot_code_memory()` den Bootloader-RAM freigibt.
   - **Debug-Profil (`make build` / `make run-debug`, `cfg!(debug_assertions)`):** Header und Notes sind identisch eingebettet (kein Format-Drift), Abweichungen werden aber nur geloggt und blockieren den Start nicht.
3. **Dreiteilige Version unter dem Volume-Icon (`.disk_label` / `.disk_label_2x`):**
   - Der vordere dreiteilige Teil der SemVer (`<major>.<minor>.<git_height>`, z. B. `0.10.245`) wird automatisch aus einer gemeinsamen Quelle abgeleitet und unter dem Apple-EFI-Volume-Icon als **`ϜerrumΩΣ 0.10.245`** (ASCII-ContentDetails: `FerrumOS 0.10.245`) gerendert — inklusive Korrektur des bisherigen `BOOT_LABEL`-Overrides in [`.github/workflows/release.yml`](../../.github/workflows/release.yml) und Synchronisation nach `System/Library/CoreServices/.disk_label*` auf dem USB-Stick.

---

## 2. Sequenzdiagramm: Wechselseitige Versionsprüfung (`Bootloader ↔ Kernel`)

### Mermaid-Sequenzdiagramm

```mermaid
sequenceDiagram
    autonumber
    participant Build as "Build-System (build.rs / rust-lld / make-usb-img.sh)"
    participant EFI as "Apple EFI / OVMF Startup Manager"
    participant Boot as "ferrum-boot (PE32 / PE32+ in EfiLoaderCode)"
    participant Log as "FAT32-ESP (kernel.<modell> & boot.log)"
    participant Kernel as "ferrum-kernel (ELF64 @ 0x04000000)"

    Build->>Boot: Linke OptionalHeader ImageVersion (major.minor) + RO-Section .fver (major.minor.height+hash)
    Build->>Kernel: Linke SHT_NOTE .note.ferrum.version -> ELF64 PT_NOTE ("FERRUM", Typ "FVER")
    Build->>Log: Erzeuge .VolumeIcon.icns + .disk_label/_2x ("ϜerrumΩΣ major.minor.height")

    EFI->>EFI: Zeige Volume-Icon + darunter .disk_label ("ϜerrumΩΣ 0.10.245")
    EFI->>Boot: LoadImage() mappt PE-Header & .fver nach ImageBase..+ImageSize (EfiLoaderCode)
    Boot->>Boot: HandleProtocol(LoadedImageProtocol) -> ermittle eigene ImageBase & ImageSize
    Boot->>Log: Lade & entpacke kernel.<modell> (FRLZ4K) in temporären RAM-Puffer (elf_slice)

    rect rgb(35, 52, 70)
        Note over Boot,Log: 1. Vorwärts-Prüfung (Bootloader -> Kernel, aktiv bei not(debug_assertions))
        Boot->>Boot: Lese eigene SemVer aus PE-Section .fver & parse ELF64 PT_NOTE ("FVER") aus elf_slice
        alt SemVer weicht ab oder PT_NOTE fehlt (im Release-Profil)
            Boot->>Boot: free_pages(elf_addr) — KEIN Segment-Load, KEIN ExitBootServices()
            Boot->>Log: Flushe Versionskonflikt in <Modell>-boot.log
            Boot->>EFI: Zeige Fehler im Bootscreen / con_out ("VERSION MISMATCH") & halte im Fallback
        else SemVer identisch (oder Debug-Profil)
            Boot->>Kernel: Kopiere PT_LOAD-Segmente (inkl. .rodata/.note.ferrum) nach 0x04000000
            Boot->>Log: Flushe <Modell>-boot.log & rufe ExitBootServices() auf
            Boot->>Kernel: Sprung nach _kernel_start(&BootInfo ABI v8 mit bootloader_image_base/size)
        end
    end

    rect rgb(58, 38, 68)
        Note over Boot,Kernel: 2. Rückwärts-Prüfung (Kernel -> Aufrufer-Bootloader, aktiv bei not(debug_assertions))
        Kernel->>Kernel: Bootstep 6: panic::register_context() & IDT aktivieren
        Kernel->>Kernel: Lese eigene SemVer direkt aus .note.ferrum.version (FERRUM_KERNEL_VERSION_NOTE)
        Kernel->>Kernel: Prüfe [bootloader_image_base..+size) gegen UEFI-Memory-Map == EfiLoaderCode (Typ 1)
        Kernel->>Boot: Parse PE/COFF-Header (OptionalHeader ImageVersion + Section .fver) direkt im RAM
        alt SemVer weicht ab oder PE/.fver ungültig (im Release-Profil)
            Kernel->>Kernel: cli + HDA-Audio stoppen + lila Fehler-Krabbe + Banner "BOOT VERSION MISMATCH" + hlt
        else SemVer identisch (oder Debug-Profil)
            Kernel->>Kernel: Logge "[VER] Mutual SemVer match OK" auf COM1 & TTY_SERVER
            Kernel->>Kernel: mm::init() + mm::reclaim_boot_code_memory() gibt Bootloader-RAM vollständig frei
        end
    end
```

### Skizze (Monochrom)

![Sequenzdiagramm: Wechselseitige Bootloader- und Kernel-SemVer-Versionsprüfung](../../assets/bootloader-kernel-version-sequence.png)

---

## 3. Architektur-Leitplanken & ABI-Sicherheit

> [!IMPORTANT]
> **`BootInfo`-ABI-Erweiterung (`v7` → `v8`, Strukturgröße bleibt `400 Bytes`):**
> Damit der Kernel nach `ExitBootServices()` das tatsächlich im RAM geladene PE/COFF-Image seines Aufrufers inspizieren kann (statt einem bloßen Versionsfeld im Handoff-Struct blind zu vertrauen), werden zwei der vier vorhandenen `reserved: [u64; 4]`-Slots in `BootInfo` ([`crates/common/src/lib.rs`](../../crates/common/src/lib.rs)) in `bootloader_image_base: u64` und `bootloader_image_size: u64` (`reserved: [u64; 2]`) umgewandelt und `FERRUM_BOOT_ABI_VERSION` gemäß [`AGENTS.md`](../../AGENTS.md) auf **`8`** erhöht. Die Gesamtgröße (`400 Bytes`) und alle vorherigen Feld-Offsets bleiben Cross-Bitness-identisch (`i686` & `x86_64`).

Ein zweiter zentraler Linker-Aspekt betrifft das `W^X`-Speicherlayout des Kernels:

> [!NOTE]
> **Platzierung von `.note.ferrum` innerhalb von `[__rodata_start, __rodata_end)`:**
> In [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld) lag `.note.ferrum` bisher hinter `__bss_end`. Da `current_kernel_layout()` in [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs) nur `text`, `rodata` und `data_bss` als geschützte Kernel-Regionen mappt, wird `.note.ferrum` als eigene `@note`-Output-Section vor `__rodata_end` gezogen. So legt `rust-lld` gleichzeitig einen echten `PT_NOTE`-Program-Header (`p_type = 4`) an **und** mappt die Note in `mm::init()` strikt `R + NX` (`PagingStats::rwx_pages == 0`).

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Gemeinsame SemVer-Struktur, `#![forbid(unsafe_code)]`-PE/ELF-Parser & `BootInfo` ABI v8 (`ferrum-common`)

#### `[NEW]` `scripts/version-info.py`
Kleines Python-3-Stdlib-Skript als zentrale Versionsquelle für Image-/USB-Skripte und CI (identische Berechnung wie [`crates/common/build.rs`](../../crates/common/build.rs)):
- `--core`: Gibt den vorderen dreiteiligen SemVer-Teil `<major>.<minor>.<git_height>` aus (z. B. `0.10.245`).
- `--full`: Gibt `<major>.<minor>.<git_height>+<short_hash>` aus (z. B. `0.10.245+7778343`).
- `--disk-label`: Gibt `ϜerrumΩΣ <major>.<minor>.<git_height>` aus; `--disk-label-ascii` gibt `FerrumOS <major>.<minor>.<git_height>` aus.

#### `[MODIFY]` [`crates/common/build.rs`](../../crates/common/build.rs)
- Exportiert zusätzlich `FERRUM_VERSION_CORE={major}.{minor}.{height}`.
- Generiert in `$OUT_DIR/embedded_version.rs`:
  1. `pub const EMBEDDED_VERSION_RECORD: FerrumVersionRecord` (mit geparstem `u16`-`major`, `u16`-`minor`, `u32`-`patch` [= `height`], 7-Byte-`build_hash` und NUL-gepaddetem `semver_utf8`).
  2. `pub const EMBEDDED_ELF64_VERSION_NOTE_BYTES: [u8; 84]` (`12 B` `Elf64_Nhdr` mit `namesz = 8`, `descsz = 64`, `n_type = 0x4656_4552` + `8 B` `*b"FERRUM\0\0"` + `64 B` `FerrumVersionRecord`).
- Generiert in `$OUT_DIR/kernel_version_note.s` die `@note`-Assembler-Definition (`.section .note.ferrum.version, "a", @note`) mit exakt diesen `84` Bytes für `FERRUM_KERNEL_VERSION_NOTE`, sodass `rust-lld` garantiert den ELF-Section-Typ `SHT_NOTE` setzt.

#### `[NEW]` `crates/common/src/version_check.rs`
`#![forbid(unsafe_code)]`-Modul (0 Heap-Allokationen, Cross-Bitness `i686`/`x86_64`, Host-unit-getestet):
- **`FerrumVersionRecord` (`64 Bytes`, `#[repr(C, align(8))]`):**
  ```rust
  pub const FERRUM_VERSION_RECORD_MAGIC: [u8; 8] = *b"FRVER\0\x01\0";
  pub const NOTE_TYPE_VERSION: u32 = 0x4656_4552; // "FVER"
  pub const PE_VERSION_SECTION_NAME: [u8; 8] = *b".fver\0\0\0";

  #[repr(C, align(8))]
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct FerrumVersionRecord {
      pub magic: [u8; 8],
      pub major: u16,
      pub minor: u16,
      pub patch: u32,
      pub build_hash: [u8; 8],
      pub semver_len: u8,
      pub core_len: u8,
      pub _pad: [u8; 6],
      pub semver_utf8: [u8; 32],
  }
  ```
- **`extract_elf64_version_note(elf: &[u8]) -> Result<FerrumVersionRecord, VersionCheckError>`:**
  - Bounds-geprüfter Walk über die ELF64-Program-Header (`PT_NOTE`, `p_type == 4`) und 4-Byte-ausgerichteten Note-Einträge (`Owner == b"FERRUM\0\0"`, `n_type == NOTE_TYPE_VERSION`, `descsz == 64`), validiert `magic`, Längenfelder und ASCII-Druckbarkeit.
- **`extract_pe_version_from_ram(pe_image: &[u8], expected_bits: u8) -> Result<FerrumVersionRecord, VersionCheckError>`:**
  - Bounds-geprüfter Parser für `DOS`-Header (`MZ`, `e_lfanew`), `COFF`-Header (`PE\0\0`, `Machine == 0x8664` für `64` bzw. `0x014C` für `32`, `NumberOfSections <= 32`) und `OptionalHeader` (`PE32` `0x010B` / `PE32+` `0x020B`).
  - Liest `MajorImageVersion` (`opt_off + 44`) und `MinorImageVersion` (`opt_off + 46`) aus dem PE-`OptionalHeader`.
  - Sucht in der PE-Section-Table die Section `.fver\0\0\0`, prüft Read-Only-Characteristics (`(chars & IMAGE_SCN_MEM_READ) != 0 && (chars & IMAGE_SCN_MEM_WRITE) == 0`), liest `FerrumVersionRecord` an `VirtualAddress..VirtualAddress + 64` und prüft, dass `rec.major == MajorImageVersion && rec.minor == MinorImageVersion`.
- **`verify_exact_version_match(expected: &FerrumVersionRecord, actual: &FerrumVersionRecord) -> Result<(), VersionCheckError>`:**
  - Prüft die strikte Gleichheit von `major`, `minor`, `patch`, `build_hash`, `semver_len` und `semver_utf8`.

#### `[MODIFY]` [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs)
- Exportiert `pub const FERRUM_VERSION_CORE: &str = env!("FERRUM_VERSION_CORE");`, `pub mod version_check;` sowie `EMBEDDED_VERSION_RECORD`.
- Erweitert `BootInfo` um `bootloader_image_base: u64` (Offset `368`) und `bootloader_image_size: u64` (Offset `376`), reduziert `reserved` auf `[u64; 2]` (Offset `384`), bumpt `FERRUM_BOOT_ABI_VERSION = 8` und aktualisiert die Compile-Time- & Unit-Test-Assertions (`size_of::<BootInfo>() == 400`).

---

### 4.2 PE/COFF-Einbettung & Vorwärts-Prüfung im UEFI-Bootloader (`ferrum-boot`)

#### `[NEW]` `crates/boot/build.rs`
- Übergibt an `msvc-lld` (`rust-lld`) für beide UEFI-Targets (`x86_64-unknown-uefi-sse2` & `i686-unknown-uefi-sse2`) das Linker-Flag:
  ```rust
  println!("cargo:rustc-link-arg=/version:{major}.{minor}");
  ```
  Damit stehen `MajorImageVersion` und `MinorImageVersion` direkt im PE/COFF-`OptionalHeader` von `BOOTX64.EFI` und `BOOTIA32.EFI`.

#### `[MODIFY]` [`crates/boot/src/uefi.rs`](../../crates/boot/src/uefi.rs)
- Erweitert `LoadedImageProtocol` bis `image_size: u64` inklusive Compile-Time-`offset_of!`-Assertions für **beide** Architekturen (`x86_64`: `image_base == 64`, `image_size == 72`; `i686` mit 8-Byte-`u64`-Alignment: `image_base == 32`, `image_size == 40`).
- Neue Hilfsfunktion `query_loaded_image_range(image_handle: Handle, boot_services: *mut BootServices) -> Option<(u64, u64)>`, die `(image_base as usize as u64, image_size)` zurückliefert.

#### `[MODIFY]` [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)
- Bettet den statischen SemVer-Block in die gemappte Read-Only-PE-Section `.fver` ein (`#[used]` schützt vor Linker-GC):
  ```rust
  #[used]
  #[link_section = ".fver"]
  static FERRUM_BOOT_PE_VERSION: ferrum_common::version_check::FerrumVersionRecord =
      ferrum_common::EMBEDDED_VERSION_RECORD;
  ```
- In `try_load_and_jump_kernel(...)` direkt nach `elf64::inspect_elf64(elf_slice)` (noch **vor** `allocate_pages_at` / `load_elf64_segments` / `ExitBootServices()`):
  - Ruft `extract_elf64_version_note(elf_slice)` und `verify_exact_version_match(&FERRUM_BOOT_PE_VERSION, &kernel_ver)` auf (`core::ptr::read_volatile(&FERRUM_BOOT_PE_VERSION)` verhindert Compile-Time-Wegoptimierung der eigenen `.fver`-Section).
  - **Bei `cfg!(not(debug_assertions))` (Release-Profil) und fehlender/abweichender Version:**
    - Gibt `elf_addr` sofort via `free_pages` frei, protokolliert `kernel: SemVer-Mismatch boot=<...> != kernel=<...> (<kname>)` in `boot_log` und kehrt mit `"kernel version mismatch"` in den sicheren Bootscreen-/Konsolen-Fallback zurück (**der Kernel wird nicht aufgerufen**).
  - **Bei `cfg!(debug_assertions)` (Debug-Profil):** Loggt den Vergleichsstatus informativ in `boot_log`, blockiert den Start jedoch nicht.
- Befüllt `boot_info.bootloader_image_base` und `boot_info.bootloader_image_size` aus `query_loaded_image_range(...)`.

---

### 4.3 ELF64-`PT_NOTE`-Einbettung & Rückwärts-Prüfung im Kernel (`ferrum-kernel`)

#### `[NEW]` `crates/kernel/build.rs` & `[MODIFY]` [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld)
- `crates/kernel/build.rs` registriert `println!("cargo:rerun-if-changed=kernel.ld");`, damit Änderungen am Linker-Skript deterministisch neu gelinkt werden.
- In [`crates/kernel/kernel.ld`](../../crates/kernel/kernel.ld) wird `.note.ferrum` direkt vor `__rodata_end` platziert:
  ```ld
    .rodata ALIGN(4096) : {
        __rodata_start = .;
        *(.rodata .rodata.*)
    }

    .note.ferrum ALIGN(4) : {
        __note_ferrum_start = .;
        KEEP(*(.note.ferrum .note.ferrum.*))
        __note_ferrum_end = .;
    }

    __rodata_end = ALIGN(4096);
  ```
  Dadurch erzeugt `rust-lld` einen eigenen **`PT_NOTE`**-Program-Header für `.note.ferrum` und behält den gesamten Bereich `[__rodata_start, __rodata_end)` im Read-Only-`PT_LOAD`-Segment (`R + NX`).

#### `[NEW]` `crates/kernel/src/version_guard.rs`
Schlankes, mit `#[inline(never)]` vom `kernel_main`-Stackframe isoliertes Prüfmodul (`Stack-Frame < 512 B`):
- Bindet auf Bare-Metal-`x86_64` die aus `ferrum-common` bereitgestellte `@note`-Sektion `.note.ferrum.version` (`FERRUM_KERNEL_VERSION_NOTE: [u8; 84]`) ein und liest daraus den eigenen `FerrumVersionRecord`.
- Prüft in der UEFI-Memory-Map (`boot_info.memory_map_ptr`, `memory_map_len`, `memory_map_desc_size`), dass `[bootloader_image_base, bootloader_image_base + bootloader_image_size)` vollständig in `EfiLoaderCode` (Typ `1`, `>= 0x1000`, `<= 16 MiB`, disjunkter Bereich zu `[kernel_load_start, kernel_load_end)`) liegt.
- Parst mit `ferrum_common::version_check::extract_pe_version_from_ram(pe_slice, boot_info.efi_pointer_width)` den PE-Header und die `.fver`-Section des aufrufenden Bootloaders direkt im RAM.
- Vergleicht Bootloader- und Kernel-SemVer:
  - Im **Release-Profil (`cfg!(not(debug_assertions))`)**: Ruft bei fehlender `EfiLoaderCode`-Abdeckung, ungültigem PE/`.fver`-Header oder abweichender SemVer sofort `panic::halt_version_mismatch(...) -> !` auf.
  - Im **Debug-Profil (`cfg!(debug_assertions)`)**: Schreibt nur eine `[VER] debug-mode: ...`-Diagnosezeile auf `COM1` und in `TTY_SERVER`.

#### `[MODIFY]` [`crates/kernel/src/panic.rs`](../../crates/kernel/src/panic.rs) & [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)
- Ergänzt in [`crates/kernel/src/panic.rs`](../../crates/kernel/src/panic.rs) `#[cold] #[inline(never)] pub fn halt_version_mismatch(detail: &str) -> !`: sperrt Interrupts (`cli` + `apic::stop_on_crash()`), stoppt HDA-DMA (`SDCTL.RUN = 0`), färbt `logo_crab` **lila** (`ErrorSeverity::CriticalPurple`), zeichnet das Spline-Banner ohne `#`-Zeichen (`BOOT VERSION MISMATCH` + `detail`), gibt den Fehler auf `COM1` aus und hält die CPU per `hlt` an.
- Ruft `version_guard::verify_caller_bootloader_version(boot_info, tty_srv)` in `run_pre_mm_steps` unmittelbar nach `panic::register_context(boot_info)` und `arch::init_protection(...)` auf (vor `mm::init()` und vor `mm::reclaim_boot_code_memory()`).

---

### 4.4 Dreiteilige SemVer unter dem Apple-EFI-Volume-Icon (`.disk_label` / `.disk_label_2x`)

#### `[MODIFY]` [`scripts/make-usb-img.sh`](../../scripts/make-usb-img.sh) & [`scripts/update-usb-efi.sh`](../../scripts/update-usb-efi.sh)
- Ersetzt die hartcodierten Fallback-Strings `ϜerrumΩΣ (v0.10.0)` / `FerrumOS (v0.10.0)` durch die automatische Ableitung über `scripts/version-info.py`:
  ```bash
  CORE_VERSION="$(python3 "${SCRIPT_DIR}/version-info.py" --core)"
  BOOT_LABEL="${BOOT_LABEL:-ϜerrumΩΣ ${CORE_VERSION}}"
  BOOT_LABEL_ASCII="${BOOT_LABEL_ASCII:-FerrumOS ${CORE_VERSION}}"
  ```
- Schreibt in `FERRUM.TXT` ebenfalls die exakte Voll- und Kernversion.
- Kopiert in [`scripts/update-usb-efi.sh`](../../scripts/update-usb-efi.sh) `.disk_label`, `.disk_label_2x` und `.disk_label.contentDetails` neben `EFI/BOOT/` zusätzlich auch nach `System/Library/CoreServices/`, sofern dieser blessed Ordner auf dem `FERRUMOS`-Stick existiert.

#### `[MODIFY]` [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
- Entfernt den fehlerhaften Override `BOOT_LABEL="${GITHUB_REF_NAME#release/}"` (der bisher `ϜerrumΩΣ` abgeschnitten hat), sodass [`scripts/make-usb-img.sh`](../../scripts/make-usb-img.sh) konsistent `ϜerrumΩΣ <major>.<minor>.<height>` unter dem Volume-Icon erzeugt.
- Erweitert den `Verify bootable GPT/FAT32 image`-Step um drei automatische Prüfungen:
  1. PE-Header-Check auf `BOOTX64.EFI` & `BOOTIA32.EFI` (`OptionalHeader.ImageVersion` + `.fver`-SemVer == `version-info.py --full`).
  2. ELF64-`PT_NOTE`-Check auf den entpackten `kernel.a1181`..`kernel.a1502` (`PT_NOTE` `"FVER"` == `version-info.py --full`).
  3. `.disk_label` / `.disk_label_2x` / `.disk_label.contentDetails`-Check auf der ESP (Header `0x01`, Höhe `12 px` / `24 px`, Text `FerrumOS <core_version>`).

---

## 5. Verifikations- & Abnahmeplan

1. **Host-Unit-Tests (`make test`):**
   - `ferrum_common::version_check::tests`:
     - Synthetische `PE32`- (`0x010B`) und `PE32+`- (`0x020B`) Abbilder im RAM: positiver Extraktions- & Match-Test sowie Negativtests (abweichender Patch/`git_height`, abweichender `build_hash`, Mismatch zwischen `OptionalHeader.MajorImageVersion` und `.fver`, beschreibbare `.fver`-Section, falsche Bitness `32` vs. `64`, fehlende `.fver`-Section).
     - Synthetische `ELF64`-Abbilder mit `PT_NOTE`: positiver `"FVER"`-Note-Test sowie Negativtests (fehlende `PT_NOTE`, falscher Owner, abgeschnittene Note, abweichende SemVer).
     - Cross-Bitness-ABI-v8-Layouttests (`size_of::<BootInfo>() == 400`, `size_of::<FerrumVersionRecord>() == 64`).
2. **Workspace-, Clippy-, Stack- & Binärheader-Gates:**
   - `make check && make clippy && make image-release`
   - Prüft alle Host-/Kernel-/UEFI-Crates mit `-D warnings`, [`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py) (`<= 2.048 B` pro Funktion, `kernel_main <= 1.536 B`), `PagingStats::rwx_pages == 0` sowie per `llvm-readobj --coff-headers` / `llvm-readelf --notes` die eingebetteten `.fver`- bzw. `PT_NOTE`-Header und `.disk_label*` im erzeugten Image.
3. **QEMU/OVMF-End-to-End-Tests:**
   - **Release-Positivtest (`make esp-release`):** Bootet normal durch Vorwärts- und Rückwärtsprüfung (`[VER] Mutual SemVer match OK` auf `COM1`).
   - **Release-Negativtest A (Vorwärts):** Manipulierte `PT_NOTE`-SemVer in einer Kopie von `kernel.a1278` → `BOOTX64.EFI` verweigert den Kernel-Aufruf vor `ExitBootServices()` und loggt den Versionskonflikt in `<Modell>-boot.log`.
   - **Release-Negativtest B (Rückwärts):** Abweichende `.fver`-SemVer im aufrufenden Bootloader → Release-Kernel stoppt in Bootstep 6 mit lila Krabbe und Banner `BOOT VERSION MISMATCH`.
   - **Debug-Gegentest (`make esp`, `PROFILE=debug`):** Bootet trotz Versionsdifferenz ohne Blockade mit Log-Hinweis durch.
