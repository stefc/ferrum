# Milestone M11 – Phase 3: `#![forbid(unsafe_code)]`-User-`ELF64`-Verifier, `PT_NOTE`-Ed25519 & `VerifiedElf`-Cache

## 1. Zielsetzung

Implementiert die kryptografische und strukturelle Root-of-Trust für Ring-3-Programme gemäß
[`docs/spec/PROCESS_IPC_SPEC.md` §3](../spec/PROCESS_IPC_SPEC.md): ein `100 %` sicherer (`#![forbid(unsafe_code)]`),
`overflow-checks`-fester `ELF64`-Verifier mit `W^X`-Zwang, Multi-Entry-`AppletEntry`-Tabelle (`"APP1"`),
kanonischer Ed25519-Signaturprüfung (`"SIG1"`), ein Kernel-seitiger `VerifiedElf`-Cache mit physischem
RO-Code-Sharing sowie das Signier-Werkzeug `scripts/sign-user-elf.py`.

## 2. Betroffene Crates & Dateien

- `crates/common/src/uelf.rs` *(neu, `#![forbid(unsafe_code)]` auf Modul-Ebene)* & `crates/common/src/lib.rs`:
  - Konstanten & `#[repr(C)]`-Typen: `FERRUM_NOTE_NAME = *b"FERRUM\0\0"`, `NOTE_TYPE_SIG1 = 0x5349_4731`,
    `NOTE_TYPE_APPLETS1 = 0x4150_5031`, `FerrumSigNote` (`92 B`), `FerrumSigDesc` (`72 B`), paddingfreies
    **`AppletEntry` (`32 B`, `offset_of!`-geprüft)**.
  - `verify_user_elf64(elf_bytes: &[u8], trusted_pubkey: &[u8; 32], expected_key_id: u32) -> Result<VerifiedElfPlan, UserElfError>`:
    1. Prüft ELF64-Header (`ET_EXEC` / statisches `ET_DYN`, lehnt `PT_INTERP` ab),
    2. Prüft alle `PT_LOAD`-Segmente (`p_align >= 4096`, `p_offset % 4096 == p_vaddr % 4096`,
       Überlappungsfreiheit via `checked_add`, Adressfenster
       `0x0000_0000_0040_0000 ..= 0x0000_3FFF_FFFF_FFFF`, striktes **`W^X`** — `PF_W | PF_X` liefert
       `Err(WritableExecutable)`!),
    3. Parst `NOTE_TYPE_APPLETS1` (max. `16` Applets; jeder `entry_vaddr` muss innerhalb eines
       `PF_R | PF_X`-Segments liegen; ohne `APP1` dient `e_entry` als Default-Applet `0`),
    4. Prüft `NOTE_TYPE_SIG1` über `ferrum_common::ed25519::verify_strict_with` gegen den kanonischen
       Byte-Strom (`b"ferrum-elf64-v1\0"`, `e_entry`, `version/flags/key_id`, `APP1`-Einträge, alle
       `PT_LOAD`-Header ohne `p_offset` + `elf_bytes[p_offset..p_offset+p_filesz]`).
- `crates/kernel/src/proc/elf_cache.rs` *(neu)*:
  - `VerifiedElfObject`: Hält einmalig allozierte, mit Nullen aufgefüllte physische Buddy-Frames (`ZoneNormal`
    bevorzugt, Zugriff über `phys_to_virt`!) für geteilte `RO`/`RX`-Segmente (`Arc`/atomarer Refcount für
    RO-Code-Sharing) sowie eine kompakte Vorlage für `RW`-Segmente (`.data`/`.bss`-Größe) und die
    `AppletEntry`-Liste.
  - Registrierung im `VerifiedElfCache` (`IrqSpinLock`, bis zu `32` gecachte Objekte) für `sys_elf_verify`
    (Syscall `9`).
- `scripts/sign-user-elf.py` *(neu)*:
  - Bettet `NOTE_TYPE_APPLETS1` (optional aus `--applet name=symbol:caps:stack_pages`) und `NOTE_TYPE_SIG1`
    (Ed25519-Signatur mit dem Dev-/Release-Signing-Key passend zu `config/kernel-signing.pub`) als
    `PT_NOTE`-Segment in ein gebautes User-`ELF64` ein und verifiziert den Hash sofort gegen.

## 3. Pflicht-Unit-Tests

- `common::uelf::tests::applet_entry_and_sig_note_layouts_are_padding_free`: Prüft
  `size_of::<AppletEntry>() == 32`, `size_of::<FerrumSigNote>() == 92` und alle `offset_of!`-Positionen.
- `common::uelf::tests::accepts_valid_signed_multi_applet_elf_and_rejects_tamper`: Erzeugt ein synthetisches,
  Ed25519-signiertes Multi-Applet-`ELF64` (`mem`, `date`) und prüft:
  - gültiges Binary → `Ok`,
  - 1-Bit-Flip in `.text`, `.data`, `p_flags` oder `AppletEntry` → `Err(InvalidSignature)`,
  - `PF_W | PF_X`-Segment → `Err(WritableExecutable)`,
  - `p_vaddr < 0x0040_0000` oder `>= 0x0000_4000_0000_0000` → `Err(AddressOutOfBounds)`,
  - `AppletEntry.entry_vaddr` in `.rodata`/`.data` statt `.text` → `Err(InvalidEntryPoint)`,
  - `u64::MAX`-Überlauf in `p_vaddr + p_memsz` / `p_offset + p_filesz` → `Err` ohne Panic
    (`overflow-checks = true`).
- `proc::elf_cache::tests::shares_ro_frames_and_clones_rw_template_above_4gib`: Prüft RO-Refcounting und
  `phys_to_virt`-Kopieren mit Buddy-Frames `>= 0x1_0000_0000`.

## 4. Phasen-Gate

- `make check`, `make test`, `make clippy` (`0` Warnungen, `#![forbid(unsafe_code)]` in `uelf.rs` aktiv),
  Python-Roundtrip-Test `scripts/sign-user-elf.py` + `elfinfo` erkennt `"SIG1"`/`"APP1"` sauber.
