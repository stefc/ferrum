# M6 – Phase 3: Kryptografische Ed25519-Kernel-Signatur (`FRLZ4K v2`)

**Master-Plan:** [`M6.md`](M6.md) · **Vorherige Phase:**
[`M6-phase-2-release-slub-hardening.md`](M6-phase-2-release-slub-hardening.md) · **Nächste Phase:**
[`M6-phase-4-pci-enumeration-irq.md`](M6-phase-4-pci-enumeration-irq.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phasen 1–2 abgeschlossen

---

## 1. Zielsetzung & Motivation

Bisher verpackt [`scripts/pack-kernel.py`](../../scripts/pack-kernel.py) die vier modellspezifischen
ELF64-Kernel (`kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`) als `FRLZ4K\x00\x01`-Container
mit einer `IEEE-CRC-32`-Prüfsumme. Während CRC-32 zufällige Speicherfehler auf FAT32-Medien erkennt, schützt
es weder vor manipulierten Kernel-Dateien auf der unverschlüsselten ESP (Evil-Maid-Angriff) noch vor einem
vertauschten Modell-Kernel (z. B. `kernel.a1502` mit AVX2 umbenannt zu `kernel.a1181` → `#UD`-Crash auf Core 2
Duo).

Phase 3 setzt Maßnahme **4** aus [`docs/research/security-hardening-plan.md`](../research/security-hardening-plan.md) um:

1. **Container-Format `FRLZ4K\x00\x02` (`88 Bytes` Header, Verify-before-Decompress):** Ein manipuliertes oder
   modellfremdes Image wird bereits **vor** dem LZ4-Dekomprimierer und dem ELF64-Loader kryptografisch
   abgewiesen.
2. **Eigenständiges `#![no_std]`- & `#![forbid(unsafe_code)]`-Ed25519-Modul (`ferrum_common::ed25519`):**
   Implementiert RFC 8032 (`verify_strict` inkl. SHA-512) ohne externe Crates, ohne `alloc` und ohne
   AVX/SSE4.1 – 100 % kompatibel mit `BOOTX64.EFI` (`x86_64-unknown-uefi-sse2`) **und** `BOOTIA32.EFI`
   (`i686-unknown-uefi-sse2`).
3. **Nahtloser Schlüssel-Workflow ohne `pip`-Abhängigkeiten:** Automatische Dev-Schlüssel-Generierung
   außerhalb von Git (`target/dev-keys/`) bei voller Unterstützung externer Release-Signaturschlüssel
   (`FERRUM_SIGNING_KEY` / `config/kernel-signing.pub`).

---

## 2. Sicherheits- & Build-Invarianten

> [!CAUTION]
> **1. Strict-Verification gegen Malleability & Small-Order-Punkte (`RFC 8032 §5.1.7` / `ZIP-215`):**
> Eine naive Ed25519-Prüfung ohne Kanonizitäts-Checks lässt manipulierbare Signaturen oder triviale
> Identitäts-Punkte `(0, 1)` zu. `ed25519::verify_strict` erzwingt zwingend:
> - Der Skalar $S$ muss strikt kleiner als die Gruppenordnung $L = 2^{252} +
>   27742317777372353535851937790883648493$ sein ($0 \le S < L$, nicht bloß 253 Bit!).
> - Sowohl der öffentliche Schlüssel $A$ als auch der Signaturpunkt $R$ müssen **kanonisch** kodiert sein ($y
>   < p = 2^{255}-19$, keine nicht-reduzierten Feldwerte und kein `−0`).
> - Punkte kleiner Ordnung ($[8]A = \mathcal{O}$ oder $[8]R = \mathcal{O}$) werden abgelehnt; geprüft wird die
>   kofaktorbereinigte Gleichung $[8][S]B = [8]R + [8][k]A$.

### 2. Strikte Trennung privater Schlüssel vom Git-Repository

> [!IMPORTANT]
> **Kein Private Key im Repo – trotzdem Zero-Friction bei `make esp-release` und in CI:**
> - `.gitignore` sperrt `*.key`, `*.pem`, `config/*.key` und `target/dev-keys/`.
> - Ist `FERRUM_SIGNING_KEY` beim Aufruf von `make` / `pack-kernel.py` / `crates/common/build.rs` nicht
>   gesetzt, ruft der Build automatisch
>   `scripts/gen-dev-signing-key.py --ensure target/dev-keys/kernel-signing` auf (legt das lokale
>   32-Byte-Seed-Paar nur an, wenn es noch nicht existiert, damit inkrementelle Builds stabil bleiben!).
> - Für offizielle GitHub-Releases setzt der Release-Workflow `FERRUM_SIGNING_KEY` (Secret) und
>   `FERRUM_SIGNING_PUBKEY=config/kernel-signing.pub`.

### 3. Ehrliche Abgrenzung der Vertrauenskette

> [!NOTE]
> **Was `FRLZ4K v2` schützt (und was nicht):**
> Die Signaturprüfung in `BOOTX64.EFI` / `BOOTIA32.EFI` stellt sicher, dass der Bootloader ausschließlich
> authentische, zum erkannten MacBook-Modell passende `kernel.<modell>`-Container entpackt und startet. Da
> Apple EFI 1.10 (`A1181`–`A1502`) kein UEFI Secure Boot für Drittanbieter-EFIs erzwingt, schützt dies die
> Kernel-Payloads auf der FAT32-ESP, ersetzt aber kein Firmware-Passwort gegen den direkten Austausch der
> `.efi`-Binärdatei selbst (wird in `docs/arch/architecture.md` explizit dokumentiert).

---

## 3. Container-Format `FRLZ4K v2` & Verifikationsfluss

```text
Offset  Größe  Feld                 Beschreibung (Little-Endian)
------  -----  -------------------  ---------------------------------------------------------------
0x00     8 B   magic                b"FRLZ4K\x00\x02"
0x08     4 B   uncompressed_size    u32 (1 ..= 32 MiB)
0x0C     4 B   compressed_size      u32 (exakte Byte-Länge des Raw-LZ4-Blocks ab Offset 0x58)
0x10     4 B   uncompressed_crc32   u32 (IEEE 802.3 CRC-32 des entpackten ELF64 als Hardware-Bitflip-Check)
0x14     4 B   flags                u32 (Bits 0..7 = KernelTargetId: 1=A1181, 2=A1278, 3=A1425, 4=A1502; Bits 8..31 = 0)
0x18    64 B   ed25519_signature    [u8; 64] (R || S gemäß RFC 8032)
0x58     N B   lz4_payload          Raw-LZ4-komprimiertes ELF64-Image
```

**Signierte Nachricht (gestreamt über 3 Slices ohne Zwischenkopie):**
$$\text{msg} = \texttt{b"FerrumOS-Kernel-v2\textbackslash x00"} \;\|\; \text{header}[0\text{x}00..0\text{x}18]
\;\|\; \text{payload}[0\text{x}58..]$$

```mermaid
sequenceDiagram
    participant FS as FAT32 ESP (EFI/BOOT/kernel.a*)
    participant BOOT as ferrum-boot (BOOTX64 / BOOTIA32)
    participant KIMG as ferrum_common::{kimg, ed25519}
    participant ELF as elf64::load_elf64

    BOOT->>FS: Lade kernel.<modell> in Read-Buffer
    BOOT->>KIMG: verify_and_inspect_kernel(raw_bytes, expected_target, &EMBEDDED_PUBKEY)
    KIMG->>KIMG: Prüfe Magic "FRLZ4K\0\x02", Längen & flags == expected_target
    KIMG->>KIMG: ed25519::verify_strict(PUBKEY, [DOMAIN, hdr[..24], payload], sig)
    alt Signatur oder Target-ID ungültig (oder v1/RawElf im Strict-Mode)
        KIMG-->>BOOT: Err(KernelImageError::SignatureInvalid / TargetMismatch / UnsignedRejected)
        BOOT->>BOOT: Schreibe Fehler ins boot.log & zeige Fehler auf Konsole -> Abbruch!
    else Signatur gültig
        KIMG-->>BOOT: Ok(VerifiedLz4Kernel)
        BOOT->>KIMG: decompress_lz4_block(payload, dst_buf) + CRC-32-Post-Check
        BOOT->>ELF: Parse & lade verifiziertes ELF64 @ 0x0400_0000
    end
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Kryptografie & Container-Prüfung in `ferrum-common`

#### [NEW] `crates/common/src/ed25519.rs`
- `#![forbid(unsafe_code)]`, 0 Heap-Allokationen, reine 64-Bit-Integer-Arithmetik (läuft identisch auf
  `x86_64`, `i686` und Host):
  - `pub struct Sha512` (`new`, `update`, `finalize() -> [u8; 64]`).
  - Primkörper $\mathbb{F}_{2^{255}-19}$ (`Fe([i64; 10])` oder `[u64; 5]` Radix-$2^{51}$ mit
    `u128`-Zwischenprodukten und `overflow-checks`-sicherer Carry-Reduktion!), Extended-Edwards-Punkte
    `(X:Y:Z:T)` mit $d = -121665/121666 \bmod p$, Punkt-Dekodierung inkl. Quadratwurzel via $u v^3 (u
    v^7)^{(p-5)/8}$ und Kanonizitäts-Rückkodierung.
  - Öffentliche API:
    ```rust
    /// Prüft eine 64-Byte-Ed25519-Signatur strikt nach RFC 8032 / ZIP-215 über mehrere Nachrichten-Segmente.
    pub fn verify_strict_chunks(
        public_key: &[u8; 32],
        message_chunks: &[&[u8]],
        signature: &[u8; 64],
    ) -> bool;
    ```

#### [MODIFY] [`crates/common/build.rs`](../../crates/common/build.rs) & [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs)
- `build.rs` ermittelt den aktiven 32-Byte-Public-Key in dieser Priorität:
  1. `FERRUM_SIGNING_PUBKEY` (Pfad zu 32-Byte-Raw- oder 64-Zeichen-Hex-Datei)
  2. Falls `FERRUM_SIGNING_KEY` gesetzt ist: leitet den Public Key über
     `scripts/gen-dev-signing-key.py --derive-pub` ab
  3. `target/dev-keys/kernel-signing.pub` (wird falls fehlend automatisch über
     `scripts/gen-dev-signing-key.py --ensure` angelegt)
- Schreibt `$OUT_DIR/kernel_signing_pubkey.rs`
  (`pub const EMBEDDED_KERNEL_SIGNING_PUBKEY: [u8; 32] = [...];`).

#### [MODIFY] [`crates/common/src/kimg.rs`](../../crates/common/src/kimg.rs)
- Neue Typen & Konstanten:
  - `pub const FERRUM_KERNEL_MAGIC_V2: [u8; 8] = *b"FRLZ4K\x00\x02";`
  - `pub const FERRUM_KERNEL_HEADER_V2_SIZE: usize = 88;`
  - `pub const FERRUM_KERNEL_SIGN_DOMAIN: &[u8] = b"FerrumOS-Kernel-v2\x00";`
  - `#[repr(u8)] pub enum KernelTargetId { Any = 0, A1181 = 1, A1278 = 2, A1425 = 3, A1502 = 4 }` (mit
    Konvertierung aus `HardwareTarget`: `A1708` fällt im Bootloader-Fallback dokumentiert auf `A1278`/`Any`).
- Erweitert `KernelImageError` um `SignatureInvalid`, `TargetMismatch` und `UnsignedRejected`.
- Neue Hauptfunktion für den Bootloader:
  ```rust
  pub fn verify_and_unpack_kernel<'a>(
      src: &'a [u8],
      dst: &'a mut [u8],
      expected_target: KernelTargetId,
      pubkey: &[u8; 32],
      allow_unsigned_fallback: bool,
  ) -> Result<&'a [u8], KernelImageError>
  ```

---

### 4.2 Schlüssel- & Pack-Pipeline (`scripts/` & `Makefile`)

#### [NEW] `scripts/gen-dev-signing-key.py`
- Reines Python-3-Standardbibliotheks-Tool (`hashlib.sha512`, `os.urandom`), enthält dieselbe
  RFC-8032-Kurvenarithmetik (`ed25519_pubkey`, `ed25519_sign`, `ed25519_verify`) samt eingebautem
  RFC-8032-Testvektor-Self-Check beim Modulstart:
  - `--ensure <prefix>`: Erzeugt `<prefix>.key` (`0600`-Permissions, 32-Byte-Seed Hex) und `<prefix>.pub`
    (32-Byte-Pubkey Hex), falls noch nicht vorhanden.
  - `--derive-pub <keyfile>`: Gibt den 64-Zeichen-Hex-Public-Key aus.

#### [MODIFY] [`scripts/pack-kernel.py`](../../scripts/pack-kernel.py) & [`.gitignore`](../../.gitignore)
- `pack-kernel.py` importiert die Ed25519-Helfer aus `gen-dev-signing-key.py`, bestimmt die `KernelTargetId`
  aus dem Ausgabedateinamen (`kernel.a1181` → `1`, `kernel.a1278` → `2`, `kernel.a1425` → `3`, `kernel.a1502`
  → `4`), signiert `DOMAIN || header_prefix(24 B) || lz4_payload`, führt vor dem atomaren `os.replace` sowohl
  `ed25519_verify` als auch den `lz4_decompress_block`-Check aus und gibt den gekürzten Public-Key-Fingerprint
  im Build-Log aus.
- `.gitignore`: Ergänzt `*.key`, `*.pem` und `target/dev-keys/`.

---

### 4.3 Bootloader-Integration (`crates/boot`)

#### [MODIFY] [`crates/boot/Cargo.toml`](../../crates/boot/Cargo.toml) & [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)
- Neues optionales Feature in `crates/boot/Cargo.toml`:
  ```toml
  [features]
  default = []
  allow-unsigned-kernel = []
  ```
- In `crates/boot/src/main.rs` prüft der Kernel-Lader `FRLZ4K v2` mit `EMBEDDED_KERNEL_SIGNING_PUBKEY`,
  `expected_target` und `allow_unsigned_fallback = cfg!(feature = "allow-unsigned-kernel")`.
- Das `<Modell>-<Timestamp>-boot.log` protokolliert unter `--- KERNEL ---` transparent: Format
  `FRLZ4K v2 (Ed25519 OK, target=a1278, pubkey=<first-8-hex>…)` bzw. im Fehlerfall den exakten
  Ablehnungsgrund.

---

## 5. Verifikation & Abnahmekriterien (Phase 3)

1. **Kryptografische Host-Unit-Tests (`cargo test -p ferrum-common`):**
   - Alle 5 offiziellen **RFC-8032-§7.1-Testvektoren** (leere Nachricht, 1 Byte, 2 Bytes, 1024 Bytes, SHA-ABC)
     bestehen `verify_strict_chunks`.
   - **Negativ- & Malleability-Tests:** $S \ge L$ (`S + L`), nicht-kanonisches $y \ge p$,
     Small-Order-Public-Key (`[0; 32]` / Ordnung 2, 4, 8), 1-Bit-Flip in Nachricht, Domain-Separator oder
     Signatur → jeweils `false`.
   - `kimg::tests`: Gültiger `v2`-Roundtrip → `Ok`; Flip eines einzigen Bits in `lz4_payload`, `flags`
     (`A1502` vs. `A1181`) oder Signatur → `Err(SignatureInvalid)` / `Err(TargetMismatch)` **ohne** Aufruf von
     `decompress_lz4_block`; Ablehnung von `v1` und `\x7FELF`, wenn `allow_unsigned_fallback == false`.
2. **Dual-EFI-Build & QEMU-Positiv-/Negativtest:**
   - `make esp-release` baut `BOOTX64.EFI`, `BOOTIA32.EFI` und alle vier signierten `kernel.a*` sauber durch.
   - **Positivtest:** QEMU bootet `kernel.a1278`, `boot.log` meldet `Ed25519 OK`.
   - **Negativtest:** 1 Byte im LZ4-Payload einer Kopie von `kernel.a1278` invertieren → Bootloader verweigert
     das Laden mit `"Kernel-Signatur ungueltig (Ed25519)"` und startet den manipulierten Kernel nicht.
