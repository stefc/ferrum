# Plan: Wechselseitige Ed25519-Bootloader-Signatur im PE/COFF-Image (`DataDirectory[4]` & `.fsig`)

**Tracking:** Backlog-Ticket `[TD-20]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue [#10](https://github.com/stefc/ferrum/issues/10)

## 1. Ziel & Hintergrund

Aktuell ist die kryptographische Vertrauenskette in ϜerrumΩΣ einseitig (*Forward Verification*):
[`crates/boot/src/main.rs`](../../crates/boot/src/main.rs) (`BOOTX64.EFI` / `BOOTIA32.EFI`) prüft im Release-Build vor dem Entpacken die Ed25519-Signatur
(`FRLZ4K v2`) von `kernel.<modell>` gegen `EMBEDDED_KERNEL_SIGNING_PUBKEY` ([`config/kernel-signing.pub`](../../config/kernel-signing.pub)). Umgekehrt
akzeptiert [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) bislang jeden Aufrufer, der ein strukturell gültiges `BootInfo`-Struct
übergibt.

Dieser Plan erweitert die Release-Pipeline um die umgekehrte Prüfungsrichtung (*Caller Bootloader Verification* durch den Kernel), sodass sich im
Release-Modus (`REQUIRE_SIGNED=1`) Bootloader und Kernel gegenseitig über Ed25519 authentifizieren.

### Strikte Trennung: Entwicklungsphase (unsigniert) vs. Release-Build (wechselseitig signiert)

| Phase / Workflow | Build-Flag | Artefakte (`BOOT*.EFI` & `kernel.a*`) | Wechselseitige Prüfung (`Bootloader <-> Kernel`) |
| :--- | :--- | :--- | :--- |
| **Entwicklung & CI** (`make build`, `make esp-release`, `make image-release`, `make run`, [`ci.yml`](../../.github/workflows/ci.yml)) | `REQUIRE_SIGNED=0` *(Default)* | **Komplett unsigniert** (kein privater Key nötig, kein `sign-efi.py`-Lauf, `FRLZ4K v1` + leerer `.fsig`-Platzhalter `FRPESIG\0`) | **Deaktiviert** (`require-signed-kernel` & `require-signed-bootloader` aus → `0 ms` Bootzeit-Overhead, kein Phase-B-ESP-Read) |
| **Release-Erstellung** ([`release.yml`](../../.github/workflows/release.yml) bzw. `REQUIRE_SIGNED=1`) | `REQUIRE_SIGNED=1` + `FERRUM_SIGNING_KEY` | **Vollständig Ed25519-signiert** (`BOOTX64.EFI`, `BOOTIA32.EFI`, `boot.efi` via `sign-efi.py --sign`; `kernel.a*` via `pack-kernel.py --sign`) | **Aktiviert (Mutual Verification):** Bootloader erzwingt signierten `FRLZ4K v2`-Kernel **und** Kernel erzwingt signierten PE-Bootloader (Phase A RAM + Phase B `/boot/efi`) |

---

## 2. Architektur: Dual-Anchor-Signatur im PE/COFF-Header

Im PE/COFF-Format (`PE32` `0x10B` für `BOOTIA32.EFI`, `PE32+` `0x20B` für `BOOTX64.EFI`) gibt es eine zentrale Besonderheit des UEFI-Firmware-Loaders,
weshalb die Signatur an **zwei komplementären Stellen** verankert wird:

1. **Offizieller PE-Header-Slot (`OptionalHeader.DataDirectory[4]` = Certificate Table / `WIN_CERTIFICATE`):**
   `DataDirectory[4]` (`IMAGE_DIRECTORY_ENTRY_SECURITY`) ist der standardisierte PE/Authenticode-Slot für Binärsignaturen. Im Gegensatz zu allen
   übrigen Data Directories speichert `DataDirectory[4].VirtualAddress` **keinen RVA**, sondern einen **Dateioffset** auf eine 8-Byte-ausgerichtete
   `WIN_CERTIFICATE`-Struktur am Ende der `.efi`-Datei.
   *Konsequenz:* Der UEFI-PE-Loader (`LoadImage` auf Apple EFI `1.10` und EDK2/OVMF) kopiert nur `SizeOfHeaders` und die Sections (`Section[i]`) nach
   `LoadedImage.ImageBase`, **lädt den angehängten `WIN_CERTIFICATE`-Tail jedoch nicht in den RAM**. Zudem verschiebt UEFI absolute Pointer anhand von
   `.reloc` (`DIR64` / `HIGHLOW`), und zur Laufzeit ändern sich in `.data` zwei AVX-Dispatch-Flags (`RUNTIME_AVX_ENABLED`, `RUNTIME_AVX_VIDEO`).
2. **Gemappte Read-Only-PE-Section `.fsig` (in der Section-Table des PE-Headers):**
   Damit der Kernel den aufrufenden Bootloader **sofort beim Kernel-Start im RAM** verifizieren kann (noch bevor USB/AHCI/NVMe und `/boot/efi`
   bereitstehen und bevor `EfiLoaderCode` an den Buddy-Allocator freigegeben wird), führt `ferrum-boot` zusätzlich einen 96-Byte-Block
   `FerrumPeSigBlock` in einer schreibgeschützten PE-Section `#[link_section = ".fsig"]` mit. Diese Section steht im PE-Section-Header, wird von UEFI
   garantiert nach `ImageBase + VirtualAddress` in den RAM geladen und trägt die kanonische In-Memory-Ed25519-Signatur über den normalisierten
   PE-Header und alle Read-Only-/Code-Sections (`.text`, `.rdata`, `.pdata`, `.reloc`, `.fsig`).

### Sequenzdiagramm (Mermaid)

```mermaid
sequenceDiagram
    participant Build as "scripts/sign-efi.py"
    participant UEFI as "Apple EFI / OVMF"
    participant Boot as "ferrum-boot (.efi64/.efi32)"
    participant KEarly as "ferrum-kernel (Phase A: RAM)"
    participant KFs as "ferrum-kernel (Phase B: /boot/efi)"

    Build->>Boot: 1. Kanonische RO/Reloc-Signatur -> .fsig (FRPESIG v1)
    Build->>Boot: 2. Authenticode-Volldatei-Signatur -> DataDirectory[4] WIN_CERTIFICATE + CheckSum
    UEFI->>Boot: LoadImage() + Base Relocation (.reloc) in EfiLoaderCode (Typ 1)
    Boot->>Boot: LoadedImageProtocol (ImageBase, ImageSize, FilePath) lesen & FRLZ4K v2 prüfen
    Boot->>KEarly: ExitBootServices() + BootInfo (ABI v8 inkl. BootloaderHandoff)
    KEarly->>KEarly: Prüfe EfiLoaderCode-Bounds in UEFI-Memory-Map
    KEarly->>KEarly: Streaming-De-Relocation (-delta) + Ed25519-Verify (.fsig)
    KEarly->>KEarly: mm::reclaim_boot_code_memory() gibt Bootloader-RAM frei
    KFs->>KFs: auto_mount_boot_esp() -> /boot/efi (ro)
    KFs->>KFs: Prüfe DataDirectory[4] WIN_CERTIFICATE Volldatei + Abgleich mem_sig + boot.efi-Drift
```

### Handgezeichnete Visualisierung (Monochrom)

![Handgezeichnetes Sequenzdiagramm: Wechselseitige Bootloader- und Kernel-Signaturprüfung](../../assets/bootloader-pe-signing-sequence.png)

---

## 3. Sicherheitsmodell & Grenzen (Threat Model)

> [!IMPORTANT]
> **Architekturgrenze auf x86 ohne Hardware-Root-of-Trust:**
> Auf Intel-MacBooks ohne T2/TPM/UEFI-Secure-Boot (`A1181`..`A1502`) läuft der Bootloader *vor* dem Kernel in Ring 0. Ein gezielt bösartig
> konstruierter Angreifer-Bootloader könnte den entpackten Kernel im RAM vor dem Sprung nach `_kernel_start` patchen und jeden Check im Kernel
> entfernen – dagegen schützt prinzipbedingt nur Firmware-Secure-Boot.

Was diese wechselseitige Release-Verifikation zuverlässig verhindert:
1. **Unautorisierter / veralteter Bootloader vor signiertem Release-Kernel:** Start eines offiziellen Release-Kernels durch einen unsignierten
   Dev-Bootloader, einen fremden Loader oder ein vergessenes/veraltetes `System/Library/CoreServices/boot.efi` neben aktualisiertem
   `EFI/BOOT/BOOTX64.EFI` auf Apple-EFI-USB-Sticks.
2. **Offline-Manipulationen & Bitflips auf dem Boot-Medium:** Jede Veränderung an `BOOTX64.EFI`, `BOOTIA32.EFI` oder `boot.efi` auf der FAT32-ESP wird
   erkannt.
3. **Einfaches `BootInfo`-Pointer-Spoofing:** Durch die `EfiLoaderCode`-Grenzprüfung gegen die UEFI-Memory-Map in Phase A sowie den unabhängigen
   On-Disk-Gegencheck über den Kernel-eigenen Storage-/FAT32-Stack auf `/boot/efi` in Phase B kann kein gefälschter Puffer unterschoben werden, ohne
   auch auf dem Boot-Medium eine gültig Ed25519-signierte `.efi`-Datei vorzuweisen.

> [!WARNING]
> **`BootInfo`-ABI-Bump (`v7` → `v8`) & Release-Only-Aktivierung (`REQUIRE_SIGNED=1`):**
> - `BootInfo` wird um `BootloaderHandoff` erweitert (`FERRUM_BOOT_ABI_VERSION = 8`), inkl. Cross-Bitness-`size_of`/`offset_of!`-Tests für `i686` und
>   `x86_64` in [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs).
> - Im Entwicklungsalltag (`REQUIRE_SIGNED=0`, Default) bleiben Bootloader und Kernel unsigniert und die Laufzeitprüfung im Kernel ist per
>   Cargo-Feature (`#[cfg(feature = "require-signed-bootloader")]`) abgeschaltet. `make test` und `make clippy` testen dennoch beide
>   Feature-Kombinationen, um Code-Drift bis zum Release auszuschließen.

---

## 4. Geplante Änderungen nach Komponenten

### 4.1 Kryptographie & `#![no_std]`-PE/COFF-Signaturprüfer (`ferrum-common`)

Erweiterung der `no_std`-Kryptographie (`#![forbid(unsafe_code)]`, `0` Heap-Allokationen, reine Integer-Arithmetik ohne AVX/SSE4.1 für `BOOTIA32.EFI`,
Core 2 Duo `A1181` und `x86_64`).

#### `[MODIFY]` [`crates/common/src/ed25519.rs`](../../crates/common/src/ed25519.rs)
- Ergänzt den Streaming-Verifier `verify_strict_with`, damit PE-Header, de-relozierte Section-Fenster und Datei-Segmente ohne Zwischenpuffer und ohne
  feste Slice-Array-Obergrenze in `Sha512` gestreamt werden können (deckt zugleich den Krypto-Baustein aus Backlog `[TD-19]` ab):
  ```rust
  pub fn verify_strict_with<F>(
      public_key: &[u8; 32],
      feed_message: F,
      signature: &[u8; 64],
  ) -> bool
  where
      F: FnOnce(&mut Sha512),
  ```
- `verify_strict_chunks` delegiert intern an `verify_strict_with`.

#### `[NEW]` `crates/common/src/pesig.rs`
- `#![forbid(unsafe_code)]`-Modul zur Struktur- und Signaturprüfung von `PE32` (`0x10B`) und `PE32+` (`0x20B`) sowohl im geladenen UEFI-RAM-Abbild als
  auch im rohen Datei-Abbild:
  - **Konstanten & Domain-Separatoren:**
    - `FERRUM_PE_MEM_DOMAIN = b"FerrumOS-PE-Mem-v1\0"` (getrennt von `FERRUM_KERNEL_SIGN_DOMAIN`)
    - `FERRUM_PE_FILE_DOMAIN = b"FerrumOS-PE-File-v1\0"`
    - `WIN_CERT_REVISION_2_0: u16 = 0x0200`
    - `WIN_CERT_TYPE_FERRUM_ED25519: u16 = 0x0EF1` (Vendor-Zertifikatstyp, koexistenzfähig mit X.509/PKCS#7 `0x0002`)
  - **In-Image-Section-Block (`FerrumPeSigBlock`, 96 Bytes, `#[repr(C, align(16))]`):**
    ```rust
    #[repr(C, align(16))]
    #[derive(Clone, Copy, Debug)]
    pub struct FerrumPeSigBlock {
        /// `b"FRPESIG\x00"` (unsigniert Dev/CI) oder `b"FRPESIG\x01"` (signiert v1).
        pub magic: [u8; 8],
        /// PE-Maschinentyp (`0x8664` = x86_64, `0x014C` = i386).
        pub machine: u16,
        /// Flags (Reserviert = `0`).
        pub flags: u16,
        /// Erste 4 Bytes des Ed25519-Public-Keys zur schnellen Diagnose.
        pub pubkey_prefix: [u8; 4],
        /// Bevorzugte `OptionalHeader.ImageBase` vor UEFI-Relocation.
        pub preferred_image_base: u64,
        /// Kanonische `SizeOfImage` aus dem Optional Header.
        pub size_of_image: u32,
        /// Reservierte Metadaten (`0`).
        pub reserved: u32,
        /// 64-Byte-Ed25519-Signatur (`R || S`) über den kanonischen In-Memory-Digest.
        pub mem_signature: [u8; 64],
    }
    ```
  - **PE-Header `WIN_CERTIFICATE`-Payload (`FerrumPeWinCertPayload`, 88 Bytes + 8-Byte-`WIN_CERTIFICATE`-Header = 96 Bytes):**
    - Enthält `magic = *b"FRPECERT"`, `version = 1`, `machine`, `pubkey_prefix`, `mem_sig_crc32` (kryptographische Bindung an `.fsig`) und
      `file_signature: [u8; 64]`.
  - **`verify_loaded_pe_in_ram(image: &[u8], actual_base: u64, pubkey: &[u8; 32], allow_unsigned: bool) -> Result<PeVerifyReport, PeSigError>`:**
    1. Bounds-geprüftes Parsen von DOS-Header (`MZ`, `e_lfanew`), COFF-Header (`PE\0\0`, `Machine`, `NumberOfSections <= 32`, `SizeOfOptionalHeader`),
       Optional Header (`PE32` / `PE32+`, `SizeOfHeaders`, `SizeOfImage`, `CheckSum`-Offset, `DataDirectory[4]` CertTable, `DataDirectory[5]`
       BaseReloc) und Section Table.
    2. Auffinden der Section `.fsig` (`Characteristics` muss `MEM_READ` ohne `MEM_WRITE`/`MEM_EXECUTE` sein). Bei `FRPESIG\0`: Rückgabe `Unsigned`
       bzw. `Err(PeSigError::UnsignedRejected)` wenn `!allow_unsigned`.
    3. Validierung der `.reloc`-Section (`DataDirectory[5]`): Prüft monotone `PageRVA`-Blöcke und Relocation-Typen (`ABSOLUTE = 0`, `HIGHLOW = 3` für
       PE32, `DIR64 = 10` für PE32+).
    4. Streaming-Berechnung von `FERRUM_PE_MEM_DOMAIN || sig_header_without_sig || canonical_pe_headers || de_relocated_readonly_sections`:
       - Im PE-Header (`0..SizeOfHeaders`) werden `OptionalHeader.ImageBase` auf `preferred_image_base`, `OptionalHeader.CheckSum` auf `0` und
         `DataDirectory[4]` auf `{0, 0}` normalisiert.
       - Für jede nicht-beschreibbare Section (`(Characteristics & IMAGE_SCN_MEM_WRITE) == 0`) wird in einem stack-lokalen `520-Byte`-Fenster
         (`512 B + 8 B Carry/Lookahead`, `0` Heap) jedes durch `.reloc` verschobene Wort um `-delta`
         (`delta = actual_base.wrapping_sub(preferred_image_base)`) zurückgerechnet; innerhalb von `.fsig` werden die 64 Bytes `mem_signature` als `0`
         gehasht.
    5. Ed25519-Prüfung über `ed25519::verify_strict_with`.
  - **`verify_pe_file_bytes(file: &[u8], pubkey: &[u8; 32], allow_unsigned: bool) -> Result<PeFileVerifyReport, PeSigError>`:**
    - Prüft auf dem rohen Datei-Slice sowohl die `WIN_CERTIFICATE`-Tabelle aus `OptionalHeader.DataDirectory[4]` nach der
      PE-Authenticode-Ausschlussregel (`0..cert_offset` ohne `CheckSum` und ohne `DataDirectory[4]`) als auch die eingebettete `.fsig`-Section
      (`delta = 0`) samt Bindung zwischen `file_signature` und `mem_signature`.

#### `[MODIFY]` [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs) & [`crates/common/build.rs`](../../crates/common/build.rs)
- Exportiert `pub mod pesig;`.
- Optionaler Build-Override `FERRUM_BOOT_SIGNING_PUBKEY` / `FERRUM_BOOT_SIGNING_KEY` in `build.rs` (Standard-Fallback auf
  `EMBEDDED_KERNEL_SIGNING_PUBKEY` aus [`config/kernel-signing.pub`](../../config/kernel-signing.pub) → `EMBEDDED_BOOT_SIGNING_PUBKEY: [u8; 32]`).
- Neues Cross-Bitness-Handoff-Struct `BootloaderHandoff` (`80 Bytes`, `#[repr(C, align(8))]`, ohne `Option`/`usize`) in `BootInfo` + Bump
  `FERRUM_BOOT_ABI_VERSION = 8`:
  ```rust
  #[repr(u8)]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub enum BootloaderPathKind {
      Unknown = 0,
      EfiBootX64 = 1,
      EfiBootIa32 = 2,
      AppleBlessedBootEfi = 3,
      CustomEspPath = 4,
  }

  #[repr(C, align(8))]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct BootloaderHandoff {
      /// Physische Ladeadresse des PE-Bootloaders (`LoadedImageProtocol.image_base`).
      pub image_base: u64,
      /// Größe des gemappten PE-Abbilds im RAM (`LoadedImageProtocol.image_size`).
      pub image_size: u64,
      /// Klassifizierter Startpfad auf der Boot-ESP.
      pub path_kind: BootloaderPathKind,
      /// Länge von `rel_path_utf8` in Bytes (`0..=62`).
      pub path_len: u8,
      /// Normierter `/`-relativer ASCII/UTF-8-Pfad auf der ESP (z. B. `/EFI/BOOT/BOOTX64.EFI`).
      pub rel_path_utf8: [u8; 62],
  }
  ```

---

### 4.2 Bootloader-Instrumentierung (`ferrum-boot`)

#### `[MODIFY]` [`crates/boot/src/uefi.rs`](../../crates/boot/src/uefi.rs)
- Erweitert `LoadedImageProtocol` bis inkl. `image_code_type` (`file_path`, `image_base`, `image_size`) mit Compile-Time-`offset_of!`-Assertions für
  `64`-Bit und `32`-Bit (inkl. Beachtung des 8-Byte-Alignments von `image_size: u64` unter `i686`).
- Neue Hilfsfunktion `query_loaded_bootloader_handoff(image_handle: Handle, boot_services: *mut BootServices) -> BootloaderHandoff`:
  - Liest `image_base` und `image_size` aus `EFI_LOADED_IMAGE_PROTOCOL`.
  - Konvertiert `file_path` (`MEDIA_DEVICE_PATH` / `MEDIA_FILEPATH_DP`, Typ `0x04`, Subtyp `0x04`, UTF-16LE) bounds-geprüft in einen normierten
    `/`-Pfad (z. B. `/System/Library/CoreServices/boot.efi`, `/EFI/BOOT/BOOTX64.EFI`, `/EFI/BOOT/BOOTIA32.EFI`) und klassifiziert
    `BootloaderPathKind`.

#### `[MODIFY]` [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)
- Bettet den statischen Signatur-Platzhalter in die eigene `.fsig`-PE-Section ein (`#[used]` verhindert Linker-GC in `rust-lld`):
  ```rust
  #[used]
  #[link_section = ".fsig"]
  static FERRUM_BOOT_PE_SIGNATURE: ferrum_common::pesig::FerrumPeSigBlock =
      ferrum_common::pesig::FerrumPeSigBlock::unsigned_placeholder();
  ```
- Ermittelt vor `ExitBootServices()` `bootloader_handoff`, protokolliert Basisadresse, Größe und Startpfad im Boot-Log und übergibt den Block in
  `BootInfo`.

---

### 4.3 Build-Time-PE-Signierskript & Release-Pipeline (`scripts/`, `Makefile`, CI)

#### `[NEW]` `scripts/sign-efi.py`
- Abhängigkeitsfreies Python-3-Stdlib-Skript (nutzt [`scripts/gen-dev-signing-key.py`](../../scripts/gen-dev-signing-key.py) analog zu
  [`scripts/pack-kernel.py`](../../scripts/pack-kernel.py)):
  - Unterstützt `PE32` (`ferrumOs.efi32`) und `PE32+` (`ferrumOs.efi64`).
  - Bei `--sign` (mit `FERRUM_SIGNING_KEY` bzw. `FERRUM_BOOT_SIGNING_KEY`):
    1. Setzt `.fsig` Section-Characteristics auf `IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ` (`0x4000_0040`, ohne `WRITE`/`DISCARDABLE`).
    2. Berechnet den kanonischen In-Memory-Digest, signiert mit Ed25519 (`FerrumOS-PE-Mem-v1\0`) und schreibt `FerrumPeSigBlock` (`FRPESIG\x01`) in
       `.fsig`.
    3. Entfernt etwaige ältere `FerrumPeWinCert`-Einträge (idempotent), paddet die Datei auf 8 Bytes, berechnet den Authenticode-konformen
       Datei-Digest (`FerrumOS-PE-File-v1\0`), hängt `WIN_CERTIFICATE` (`dwLength = 96`, `wRevision = 0x0200`, `wCertificateType = 0x0EF1`) an, trägt
       Offset/Größe in `OptionalHeader.DataDirectory[4]` ein und berechnet `OptionalHeader.CheckSum` neu.
    4. **Integrierter Self-Verify:** Prüft vor `os.replace` sowohl das `WIN_CERTIFICATE` der Datei als auch ein im Speicher künstlich um
       `+0x1357_9000` reloziertes RAM-Abbild (inkl. mutierter `.data`-Bytes und abgeschnittenem `WIN_CERTIFICATE`-Tail).
  - Unterstützt `--verify <pfad.efi> --pubkey config/kernel-signing.pub` für Release-Gates.

#### `[MODIFY]` [`Makefile`](../../Makefile), [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml) & [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
- [`Makefile`](../../Makefile):
  - **Default `REQUIRE_SIGNED ?= 0` (Entwicklung & CI):** Keine Signatur-Features, kein `sign-efi.py`-Aufruf – alle Artefakte bleiben unsigniert
    ([`ci.yml`](../../.github/workflows/ci.yml) läuft unverändert ohne Secret durch).
  - **Nur bei `REQUIRE_SIGNED=1` (Release-Build):**
    - `BOOT_FEATURES` aktiviert `--features require-signed-kernel`, und `build` signiert `$(EFI_NAMED)` sowie `$(EFI32_NAMED)` via
      `python3 scripts/sign-efi.py --sign`.
    - `KERNEL_SIGN_FEATURES` aktiviert `--features require-signed-bootloader` für alle vier Kernel-Targets (`a1181`, `a1278`, `a1425`, `a1502`), und
      `pack-kernel.py --sign` erzeugt `FRLZ4K v2`.
  - `clippy` prüft zusätzlich `ferrum-kernel` mit `--features require-signed-bootloader`.
- [`.github/workflows/release.yml`](../../.github/workflows/release.yml):
  - Übergibt `REQUIRE_SIGNED=1` sowohl an `make release` als auch an `make kernels-release` und verifiziert im Image-Check neben `kernel.a1181..a1502`
    auch `BOOTX64.EFI` und `BOOTIA32.EFI` über `python3 scripts/sign-efi.py --verify`.

---

### 4.4 Zweistufige Bootloader-Verifikation & Shell-Diagnose im Kernel (`ferrum-kernel`)

#### `[MODIFY]` [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml) & [`crates/kernel/src/panic.rs`](../../crates/kernel/src/panic.rs)
- Neues Feature `require-signed-bootloader = []` in [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml).
- Neuer Cold-Halt-Pfad `panic::halt_security_violation(banner_title: &str, detail: &str) -> !` in
  [`crates/kernel/src/panic.rs`](../../crates/kernel/src/panic.rs): sperrt Interrupts (`cli` + `apic::stop_on_crash()`), stoppt aktives HDA-Audio, färbt
  die zentrale `logo_crab` **lila** (`ErrorSeverity::CriticalPurple`), rendert das Spline-Fehlerbanner ohne `#`-Zeichen
  (`BOOTLOADER SIGNATURE INVALID` / `UNSIGNED BOOTLOADER REJECTED`), schreibt den Diagnoseblock auf `COM1` und hält die CPU an.

#### `[NEW]` `crates/kernel/src/security.rs`
- Kapselt den Verifikationszustand (`BootSecurityReport`) außerhalb von `kernel_main` mit `#[inline(never)]` (Stack-Frame `<= 1.200 B` innerhalb des
  `16-KiB`-Kernel-Stacks):
  - **Im Entwicklungs- & CI-Build (`not(feature = "require-signed-bootloader")`, Default bei `REQUIRE_SIGNED=0`):** Schlanke No-Ops
    (`BootSecurityMode::DisabledDev`, `0 ms` Bootzeit-Overhead, kein FAT32-Read beim Start).
  - **Im Release-Build (`#[cfg(feature = "require-signed-bootloader")]`, aktiv bei `REQUIRE_SIGNED=1`):**
    1. **Phase A – `verify_caller_bootloader_in_ram(boot_info: &BootInfo) -> BootSecurityReport`** (direkt vor `mm::reclaim_boot_code_memory`):
       - Prüft in der UEFI-Memory-Map, dass `[image_base, image_base + image_size)` vollständig in `EfiLoaderCode` (Typ `1`) liegt, nicht unter
         `4 KiB` beginnt und nicht mit `[kernel_load_start, kernel_load_end)` überlappt.
       - Prüft die PE-Maschinenarchitektur gegen `boot_info.efi_pointer_width` (`64` → `0x8664`, `32` → `0x014C`) und verifiziert `.fsig` via
         `pesig::verify_loaded_pe_in_ram(..., allow_unsigned = false)` (`< 1,5 ms`).
       - Danach gibt `mm::reclaim_boot_code_memory` die Seiten vollständig an den Buddy-Allocator frei (`0 B` dauerhafter RAM-Verbrauch).
    2. **Phase B – `verify_esp_bootloader_files(...)`** (in [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) direkt nach
       `auto_mount_boot_esp`):
       - Liest die gestartete `.efi`-Datei unter `/boot/efi/<rel_path>`, verifiziert `DataDirectory[4]` / `WIN_CERTIFICATE` via
         `pesig::verify_pe_file_bytes(..., allow_unsigned = false)` und gleicht `mem_sig_crc32` mit Phase A ab.
       - Prüft bei vorhandenem `/System/Library/CoreServices/boot.efi` und `/EFI/BOOT/BOOTX64.EFI` zusätzlich auf Versions-/Signatur-Drift zwischen
         beiden Pfaden.

#### `[MODIFY]` [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs), [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs), [`crates/kernel/src/shell/diag_cmds.rs`](../../crates/kernel/src/shell/diag_cmds.rs) & [`crates/kernel/src/shell/completion.rs`](../../crates/kernel/src/shell/completion.rs)
- Bindet Phase A und Phase B ein und ergänzt den Diagnose-Shell-Befehl **`secboot`** (inkl. Tab-Completion & `help`), der Modus (`dev-unsigned` vs.
  `release-strict`), Public-Key-Fingerprint, Phase-A-RAM-Status, Phase-B-ESP-`WIN_CERTIFICATE`-Status und den Synchronstatus von `BOOTX64.EFI` /
  `BOOTIA32.EFI` / `boot.efi` ausgibt.

---

## 5. Verifikations- & Abnahmeplan

1. **Host-Unit-Tests (`pesig`, `ed25519::verify_strict_with`, `BootInfo` ABI v8):**
   - Synthetische `PE32`- und `PE32+`-Binaries (signiert mit `scripts/sign-efi.py`), geprüft als Datei (`WIN_CERTIFICATE` in `DataDirectory[4]`) sowie
     als verschobenes RAM-Image (`DIR64` & `HIGHLOW`, unaligned Relocations über 512-Byte-Fenstergrenzen, mutierte `.data`-Section).
   - Negativtests: 1-Bit-Flip in `.text`, `.rdata`, Section-Characteristics, `.reloc`, `.fsig` und `WIN_CERTIFICATE`; falscher Public Key;
     `UnsignedRejected` im Strict-Mode.
2. **Qualitäts-, Stack- & ISA-Gates:**
   - `make fmt`, `make test`, `make check`, `make clippy` (inkl. featurelosem Host-`--lib` und `--features require-signed-bootloader`).
   - `python3 scripts/check-stack-sizes.py` (`<= 2.048 B` pro Funktion, `kernel_main <= 1.536 B`).
   - `llvm-objdump -d`-ISA-Check: `0` AVX/SSE4.1-Instruktionen in `BOOTIA32.EFI` und `kernel.a1181`.
3. **QEMU/OVMF-End-to-End-Tests:**
   - **Dev-Default (`REQUIRE_SIGNED=0`):** Unsignierter Standard-Build bootet unverändert ohne Signaturschlüssel (`secboot` meldet `dev-unsigned`).
   - **Release-Positivtest (`REQUIRE_SIGNED=1`):** Wechselseitig signiertes GPT/FAT32-Image bootet sauber mit `[SEC] Phase A (RAM .fsig): Ed25519 OK`
     und `[SEC] Phase B (/boot/efi WIN_CERTIFICATE): Ed25519 OK`.
   - **3 Release-Tamper-Negativtests (`REQUIRE_SIGNED=1`):**
     1. Unsigniertes `BOOTX64.EFI` + signierter Release-Kernel → Stopp mit `UNSIGNED BOOTLOADER REJECTED` (lila Krabbe).
     2. 1-Bit-Flip in `.text` eines signierten `BOOTX64.EFI` → Stopp in Phase A mit `BOOTLOADER SIGNATURE INVALID`.
     3. 1-Bit-Flip ausschließlich im angehängten `WIN_CERTIFICATE` auf der ESP → Phase B erkennt die Manipulation beim `/boot/efi`-Gegencheck.
