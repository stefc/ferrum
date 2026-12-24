# Plan: Sicherheits-Härtung (Phase 1 – Quick Wins)

**Kontext:** Nach Abschluss von **Milestone 4** (`v0.6.0`: Zoned Binary Buddy, 4-Level-Paging mit `W^X`, `CR0.WP`, `EFER.NXE`, Null- und
Kernel-Stack-Guard-Page sowie SLUB-Heap) besitzt ϜerrumΩΣ bereits eine solide Basis gegen klassische Buffer Overflows im sicheren Rust-Code.
Gleichzeitig bestehen noch vier klar abgegrenzte Härtungslücken im Release-Build, im Paging, im Kernel-Allocator und im Bootloader-Ladevorgang, die
sich
ohne tiefgreifende Architekturumbauten (wie Ring 3 oder KPTI) zeitnah schließen lassen.

Dieser Plan beschreibt die Umsetzung und Verifikation dieser **4 Punkte** in kleinen, unabhängig testbaren Schritten.

---

## Übersicht der 4 Maßnahmen

| # | Maßnahme | Ziel / Schutz gegen | Betroffene Komponenten | Hardware-Test |
|---|---|---|---|---|
| **1** | `overflow-checks = true` im Release-Profil | Stille Integer-Overflows als Vorstufe zu Längen-/Buffer-Bugs in `unsafe`-Code | `Cargo.toml`, Hot-Loops in `crates/*` | QEMU + Benchmark |
| **2** | `EfiRuntimeServicesCode` auf `R+X` härten | Beseitigung der letzten **RWX**-Seiten im Kernel-Adressraum | `crates/kernel/src/mm/{mod.rs,paging.rs}` | **Pflicht** (A1181–A1502 `SetVariable`) |
| **3** | SLUB- & Buddy-Allocator-Hardening | Freelist-Hijacking, Double-Free, Arbitrary-Free und UAF-Datenlecks | `crates/kernel/src/mm/{slub.rs,buddy.rs,mod.rs}` | QEMU + `heap --bench` |
| **4** | Kryptografische Kernel-Signatur (Ed25519) | Manipulation von `kernel.<modell>` auf der FAT32-ESP (Evil-Maid-Schutz) | `crates/common/src/kimg.rs`, `crates/boot/`, `scripts/pack-kernel.py`, `Makefile` | QEMU (`x64`+`ia32`) + USB-Stick |

---

## Schritt 1 – `overflow-checks = true` im Release-Profil

### Ist-Zustand
- In [`Cargo.toml`](../Cargo.toml) setzt `[profile.release]` aktuell `panic = "abort"`, `lto = true`, `codegen-units = 1` und `opt-level = 3`, aber
  **kein** `overflow-checks = true`.
- Dadurch wrappen reguläre `+`/`-`/`*`-Operationen in Release-Builds stillschweigend (Zweierkomplement), was bei Längen-, Index- oder
  Adressberechnungen vor `unsafe`-Blöcken (`copy_nonoverlapping`, `from_raw_parts_mut`, DMA-Größen) zu Buffer Overflows führen kann.

### Ziel-Design
1. **Workspace-Profil erweitern (`Cargo.toml`):**
   ```toml
   [profile.release]
   panic = "abort"
   lto = true
   codegen-units = 1
   opt-level = 3
   overflow-checks = true
   ```
2. **Audit beabsichtigter Wrap-Around-Stellen:**
   - Alle zeitbasierten Differenzen (`RDTSC`, Zykluszähler, Hash-/PRNG-Mixer, Audio-Phasenakkumulatoren in `crates/common/src/synth.rs`,
     `crates/common/src/audio_dt.rs`, `crates/hal/src/video/splash.rs`, `crates/hal-gpu/src/shaders.rs`) prüfen und sicherstellen, dass absichtliches
     Wrapping explizit über `wrapping_add` / `wrapping_sub` / `wrapping_mul` bzw. `Wrapping<T>` formuliert ist.
   - `checked_*` / `saturating_*` für Puffergrößen, Framebuffer-Offets (`y * stride + x`) und PCI-/UEFI-Adressrechnungen beibehalten bzw.
     nachschärfen.
3. **Performance- & Größenmessung:**
   - Vorher/Nachher-Vergleich in QEMU/OVMF für:
     - Bootzeit bis Kernel-Main (`boot.log`)
     - Audio-Synthese (`Block0` / Sub-Slices)
     - Kernel-Hauptloop (`frame_us` in `µs` im Footer)
     - Binärgröße (`target/ferrumOs.efi64`, `target/ferrumOs.efi32`, `kernel.a1278`)
   - Sollte ein einzelner SIMD-/Pixel-Hot-Loop messbar abfallen, werden gezielt dessen Schleifenindizes mit `saturating_*` oder vorab geprüften
     Slice-Iterationen (ohne `unsafe`) optimiert, statt `overflow-checks` global abzuschalten.

### Abnahmekriterien (Schritt 1)
- `make test`, `make clippy` und `make esp-release` laufen fehlerfrei durch.
- Bootscreen, Audio-Wiedergabe, Forge-Glass-Konsole und Shell (`mem`, `heap --bench`, `gpu`) laufen in QEMU ohne unerwarteten Arithmetic-Panic.
- Kein spürbarer Rückgang bei `frame_us` oder Audio-Pumping.

---

## Schritt 2 – `EfiRuntimeServicesCode` auf `R+X` härten (RWX entfernen)

### Ist-Zustand
- In [`crates/kernel/src/mm/mod.rs`](../crates/kernel/src/mm/mod.rs) wird beim Aufbau der 4-Level-Seitentabellen der UEFI-Speichertyp `5`
  (`EfiRuntimeServicesCode`) aktuell als **RWX** gemappt:
  ```rust
  5 => {
      builder.map_range(reg, PTE_PRESENT | PTE_WRITABLE, CacheMode::Wb)?;
  }
  ```
- Alle übrigen Kernel- und RAM-Regionen sind bereits strikt `W^X` (`.text` = `R+X`, `.rodata` = `R+NX`, Daten/Heap/MMIO = `R+W+NX`).
  `EfiRuntimeServicesCode` stellt damit die **einzige verbleibende RWX-Lücke** im Adressraum dar.

### Hardware-Risiko (Apple EFI `0x0001000A`)
- Moderne UEFI-2.x-Implementierungen (OVMF) trennen `EfiRuntimeServicesCode` (Typ `5`) und `EfiRuntimeServicesData` (Typ `6`) sauber, sodass Typ `5`
  als reines `R+X` funktioniert.
- Ältere Apple-EFIs (EFI 1.10 / `0x0001000A` auf `A1181`, `A1278`, `A1425`, `A1502`) legen gelegentlich statische Variablen oder Stub-Daten in
  derselben 4-KiB-Seite wie Runtime-Code ab. Ein Schreibzugriff während `SetVariable()` würde bei aktivem `CR0.WP` dann ein `#PF` (Write on RO)
  auslösen.

### Ziel-Design
1. **Default auf `R+X` umstellen (`crates/kernel/src/mm/mod.rs`):**
   - `EfiRuntimeServicesCode` (Typ `5`) mit `PTE_PRESENT` (ohne `PTE_WRITABLE` und ohne `PTE_NX`) mappen.
   - `EfiRuntimeServicesData` (Typ `6`) bleibt wie bisher `PTE_PRESENT | PTE_WRITABLE | PTE_NX` (`R+W+NX`).
2. **Sichtbarkeit & Verifikation in `PagingStats` (`crates/kernel/src/mm/paging.rs`):**
   - Ein neues Feld `rwx_pages: u64` (oder `efi_rt_rx_only: bool`) in `PagingStats` aufnehmen und im Shell-Befehl `mem` ausgeben, damit sich auf jedem
     Zielgerät sofort verifizieren lässt, dass `RWX = 0` aktiv ist.
   - Unit-Test in `crates/kernel/src/mm/paging.rs`, der prüft, dass keine Seite gleichzeitig `PTE_WRITABLE` und `!PTE_NX` trägt (außer explizit
     angeforderter Ausnahme).
3. **Absicherungsstrategie für reale Apple-EFI-Hardware:**
   - Zuerst auf OVMF testen (NVRAM-Schreibtest `BootConfig` / `nvram`-Befehl).
   - Danach gezielt auf **echter MacBook-Hardware** (`A1278`, `A1425`, `A1502`, `A1181`) einen vollständigen Boot inklusive `SetVariable`-Commit
     testen.
   - **Falls** eine Apple-EFI-Firmware bei `SetVariable` tatsächlich in eine Typ-5-Seite schreibt (`#PF` mit `RIP` innerhalb Typ 5):
     - **Option A (bevorzugt):** Zeitlich begrenztes Umschalten (nur für die Dauer des `SetVariable`-Aufrufs unter `cli` mit sofortigem
       `invlpg`/CR3-Reload
       zurück auf `R+X`), sodass im Normalbetrieb weiterhin **0 RWX-Seiten** existieren.
     - **Option B (Fallback pro Quirk):** Nur für betroffene Apple-EFI-1.10-Systeme nach `UEFI-Revision < 0x0002_0000` dokumentiert zulassen und im
       `mem`-Status klar als `efi-rt: rwx-quirk` kennzeichnen.

### Abnahmekriterien (Schritt 2)
- In QEMU/OVMF zeigt `mem` `rwx_pages = 0` und `SetVariable` läuft ohne `#PF` durch.
- Auf echter MacBook-Hardware (`A1278`, `A1425`, `A1502`, `A1181`) ist `SetVariable` mit `R+X` (oder Option A) verifiziert; bis dahin bleibt der
  Hardware-Status explizit als offen markiert.

---

## Schritt 3 – SLUB- & Buddy-Allocator-Hardening

### Ist-Zustand
- **SLUB (`crates/kernel/src/mm/slub.rs`):**
  - Intrusive Freelist speichert den nächsten freien Slot-Zeiger ungeschützt im Klartext am Anfang jedes freien Objekts.
  - `SLAB_MAGIC`- und `class_idx`-Prüfungen in `dealloc_with_buddy` laufen nur per `debug_assert_eq!` (im Release-Build komplett wegoptimiert).
  - Keine Prüfung auf Double-Free, unaligned/ungültigen Slot-Offset oder Out-of-Slab-Free.
  - Freigegebene Objekte behalten ihren alten Inhalt (UAF-Datenleck möglich).
- **Buddy (`crates/kernel/src/mm/buddy.rs`):**
  - `free_order` prüft nicht, ob `self.bitmap_get(pfn)` bereits `true` ist (ein Double-Free kann denselben Frame doppelt in die Free-Liste einhängen
    und
    die verkettete Liste korrumpieren).

### Ziel-Design

#### 3.1 Boot-Secret (64-Bit-Entropie bei `mm::init`)
- Neuer kleiner Helfer `init_heap_secret(tsc_hz: u64) -> u64` in `crates/kernel/src/mm/mod.rs`:
  - Nutzt `RDRAND` (`CPUID.01H:ECX[30]`, verfügbar ab Ivy Bridge `A1278`/`A1425` und Broadwell `A1502`), gemischt mit `RDTSC`, `CR3` und aktuellem
    CMOS-RTC-Wert (Fallback-Entropie für Core 2 Duo `A1181` ohne `RDRAND`).
  - Durchläuft SplitMix64-Finalisierung; garantiert `secret != 0` (Fallback-Konstante nur als letzter Schutz gegen `0`).
  - Einmalig vor der ersten SLUB-Allokation gesetzt (`SlubAllocator::set_freelist_secret(secret)`).

#### 3.2 SLUB Freelist-Pointer-Obfuskierung (`CONFIG_SLAB_FREELIST_HARDENED`)
- Hilfsfunktion analog zum Linux-Kernel:
  ```rust
  #[inline]
  fn encode_freelist_ptr(secret: usize, slot_addr: usize, next: *mut u8) -> usize {
      (next as usize) ^ secret ^ slot_addr.swap_bytes()
  }
  ```
- Jeder freie Slot speichert `encode_freelist_ptr(self.secret, slot as usize, next)` statt des Klartext-Zeigers.
- Nutzen:
  - Ein linearer Buffer-Overflow oder Null-Write in einen freien Nachbarslot erzeugt beim Decodieren eine **ungültige/nicht-kanonische Adresse**, die
    sofort erkannt wird, statt den Allocator auf eine Angreifer-Adresse umzuleiten.
  - `slot_addr.swap_bytes()` sorgt dafür, dass selbst `NULL` (`0x0`) an jeder Slot-Adresse anders kodiert ist.

#### 3.3 Release-Validierung gegen Double-Free & Arbitrary-Free im SLUB
- In `dealloc_with_buddy` (auch im **Release-Build**, nicht nur `debug_assert!`):
  1. **Header-Validierung:** `(*slab).magic == SLAB_MAGIC` und `(*slab).class_idx as usize == class_idx` sowie `(*slab).in_use > 0`. Bei Verletzung
     sofortiger `panic!("slub: corrupted slab header or invalid free")` (bei `panic = "abort"` deterministischer Halt statt stiller Korruption).
  2. **Slot-Geometrie-Check:** Prüfen, dass `slot_off >= first_slot_offset(class_size)`,
     `(slot_off - first_slot_offset(class_size)) % class_size == 0`
     und `slot_idx < (*slab).capacity`.
  3. **Schneller Double-Free-Schutz:**
     - Sofortige Prüfung `ptr != (*slab).free_head` (fängt direktes Double-Free in $O(1)$).
     - Zusätzlich eine kompakte **In-Use-Bitmap** pro Slab (max. `504` Slots bei 8-B-Klasse = `64 Bytes` = eine Cacheline direkt im `SlabPageHeader`,
       dessen Größe von `64 B` auf `128 B` steigt; `first_slot_offset` für `8..128 B` wird sauber auf `128 B` angepasst).
     - Vorteil der 64-Byte-Bitmap im Header: **$O(1)$-Double-Free-Erkennung für alle Slots** ohne Freelist-Walk und minimalem Verschnitt (`< 1,6 %`
       bei 4-KiB-Slabs)!
     - Beim `alloc`: Bit muss `0` sein → auf `1` setzen. Beim `dealloc`: Bit muss `1` sein → sonst sofortiger `panic!("slub: double free detected")` →
       auf `0` setzen.

#### 3.4 Optionales `zero-on-free`
- Cargo-Feature `heap-zero-on-free` in `crates/kernel/Cargo.toml` (im ersten Schritt aktivierbar, nach Benchmark-Prüfung ggf. als Default):
  - Nullt bei `dealloc_with_buddy` die Nutzdaten des freigegebenen Slots (ausgenommen die 8 Bytes des obfuskierten Freelist-Zeigers) bzw. bei
    Direct-Buddy-Großobjekten die freigegebenen Seiten.
  - Verhindert Informationslecks aus wiederverwendetem Heap-Speicher.

#### 3.5 Buddy-Allocator-Hardening (`crates/kernel/src/mm/buddy.rs`)
- In `free_order(phys, order)`:
  - Prüfen, ob `pfn` korrekt auf `1 << order` ausgerichtet ist (`(pfn & ((1 << order) - 1)) == 0`).
  - Prüfen, ob `self.bitmap_get(pfn)` bereits `true` ist → bei Treffer `panic!("buddy: double free detected")` (statt doppelter Listeneinträge).
  - Beim Poppen (`pop_free_head` / `remove_free`) ebenfalls `magic == FREE_BLOCK_MAGIC` als Release-Check absichern.

### Abnahmekriterien (Schritt 3)
- Neue Host-Unit-Tests in `slub.rs` und `buddy.rs`:
  - Freelist-Obfuskierung: Rohspeicher eines freien Slots enthält nicht den Klartext-Pointer des Nachfolgers.
  - Double-Free-Tests (`#[should_panic]`) für SLUB (direkt und verzögert nach anderen Allokationen) sowie für Buddy (`free_order`).
  - Ungültige/fehlgerichtete Zeiger und korruptes `SLAB_MAGIC` werden per `#[should_panic]` abgefangen.
  - `zero-on-free` löscht vorherige Daten nach `dealloc`.
- QEMU-Lauf mit `heap --bench` zeigt weiterhin sub-Mikrosekunden-Fast-Path (`avg_ns_per_op` dokumentieren).

---

## Schritt 4 – Kryptografische Kernel-Signaturprüfung (Ed25519) im Bootloader

### Ist-Zustand
- [`scripts/pack-kernel.py`](../scripts/pack-kernel.py) packt die vier ELF64-Kernel (`kernel.a1181`, `kernel.a1278`, `kernel.a1425`, `kernel.a1502`)
  in einen 24-Byte-Container `FRLZ4K\x00\x01` mit **IEEE-CRC-32**.
- [`crates/common/src/kimg.rs`](../crates/common/src/kimg.rs) und [`crates/boot/src/main.rs`](../crates/boot/src/main.rs) akzeptieren sowohl
  `FRLZ4K\x00\x01` als auch unkomprimierte, ungeprüfte `\x7FELF`-Images (`RawElf64`).
- CRC-32 erkennt Zufallsfehler (Bitflips auf dem USB-Stick), bietet aber **keinen Schutz gegen absichtliche Manipulation** (Evil Maid).

### Architektur-Entscheidungen
1. **Verify-before-Decompress (Container-Format v2: `FRLZ4K\x00\x02`):**
   - Statt erst zu entpacken und danach zu prüfen, signiert v2 einen festen Domain-Separator plus Header-Metadaten plus den **komprimierten**
     LZ4-Payload.
   - Dadurch läuft ein manipuliertes Image **gar nicht erst** durch den LZ4-Dekomprimierer oder den ELF64-Parser!
   - **Binary-Layout v2 (`88 Bytes` Header, Little-Endian):**
     ```text
     0x00 ( 8 B): magic              = b"FRLZ4K\x00\x02"
     0x08 ( 4 B): uncompressed_size  (u32 LE, 1..=32 MiB)
     0x0C ( 4 B): compressed_size    (u32 LE)
     0x10 ( 4 B): uncompressed_crc32 (u32 LE, verbleibt als zusätzlicher Post-Decompress-Sanity-Check)
     0x14 ( 4 B): flags              (u32 LE, Bit 0..3 = Zielmodell-ID optional, Rest 0)
     0x18 (64 B): ed25519_signature  ([u8; 64])
     0x58 (... ): Raw-LZ4-Block      (compressed_size Bytes)
     ```
   - **Signierte Nachricht (Domain-Separation):**
     `b"FerrumOS-Kernel-v2\x00" || header[0x00..0x18] || payload[0x58..]`
     *(Einbinden der Zielmodell-ID in `flags` verhindert zusätzlich Cross-Model-Replay, z. B. das Unterschieben eines fremden Modell-Kernels.)*

2. **Kryptografische Verifikation in `#![no_std]` (`crates/common` oder `crates/boot`):**
   - Anforderungen:
     - Strikte `#![no_std]`-Kompatibilität **ohne `alloc`**.
     - Muss auf **beiden** UEFI-Targets sauber bauen und schnell laufen: `x86_64-unknown-uefi-sse2.json` **und** `i686-unknown-uefi-sse2.json`
       (Core 2 Duo ohne AVX!).
     - Verifikationsdauer auf realer Hardware (inkl. Core 2 Duo A1181) typisch `< 2 ms` – vernachlässigbar gegenüber der Bootzeit (`~2 s`).
   - Implementierungsoption: `ed25519-dalek` (`default-features = false`, reine Verify-API `VerifyingKey::verify_strict`) als schlanke, weit
     verbreitete
     und auditierte Crate (mit `verify_strict` gegen Malleability / Small-Order-Punkte). Vorab prüfen, ob die Abhängigkeit unter `build-std` für
     `x86_64` + `i686` ohne Zusatz-Features baut.

3. **Schlüsselverwaltung & Repo-Hygiene:**
   - **Öffentlicher Schlüssel (32 Bytes):** eingecheckt als z. B. `config/kernel-signing.pub` (Hex/Raw) und über `include_bytes!` (oder `build.rs`)
     fest
     in `ferrum-boot` einkompiliert.
   - **Privater Schlüssel:** liegt **niemals** im Git-Repository (`.gitignore` für `*.key`, `*.pem`, `config/local-signing.key`).
   - Übergabe beim Bauen über Umgebungsvariable `FERRUM_SIGNING_KEY` (Dateipfad) an `scripts/pack-kernel.py`:
     - **Release-Builds (`make release` / CI):** erfordern gültigen Signaturschlüssel (CI-Secret) und erzeugen ausschließlich signierte `v2`-Images.
     - **Lokale Entwicklung:** Ein Hilfsskript `scripts/gen-dev-signing-key.py` erzeugt auf Wunsch ein lokales Dev-Schlüsselpaar außerhalb von Git
       (z. B. unter `target/dev-keys/`), das im Dev-Build eingebettet wird.

4. **Strict-Mode vs. Dev-Fallback (`RawElf64` / `v1`):**
   - In `crates/boot/Cargo.toml`:
     - Standard (Release): **nur** gültig signierte `FRLZ4K\x00\x02`-Container akzeptieren; ungültige Signatur, `v1` oder rohes `\x7FELF` führen zum
       sofortigen Boot-Abbruch mit klarer Fehlermeldung (`"kernel signature invalid"`) im `boot.log` und auf der Konsole.
     - Optionales Cargo-Feature `allow-unsigned-kernel`: erlaubt für isolierte lokale Tests weiterhin `v1`/`RawElf64`, schreibt aber eine
       unübersehbare
       Warnung (`WARN: unsigned kernel allowed (dev feature)`) ins `boot.log`.

5. **Hinweis zur Vertrauenskette (ehrlicher Scope):**
   - Die Ed25519-Prüfung im Bootloader schützt zuverlässig `kernel.<modell>` vor Manipulation auf der FAT32-ESP.
   - Solange `BOOTX64.EFI` / `BOOTIA32.EFI` selbst nicht durch UEFI Secure Boot (auf älteren Intel-Macs ohnehin nicht standardmäßig vorhanden) oder
     Firmware-Passwort geschützt sind, bleibt ein Austausch der `.efi`-Datei selbst außerhalb dieser Schicht. Dies sollte im Sicherheitsabschnitt von
     `docs/architecture.md` offen dokumentiert werden.

### Abnahmekriterien (Schritt 4)
- Host-Unit-Tests in `crates/common/src/kimg.rs` decken ab:
  - Gültig signierter `v2`-Container → `Ok(...)`
  - 1-Bit-Flip im Payload, im Header, in den `flags` oder in der Signatur → `Err(KernelImageError::SignatureInvalid)`
  - Signatur mit falschem Public Key → `Err(KernelImageError::SignatureInvalid)`
  - Ablehnung von `v1` und `\x7FELF` im Strict-Mode.
- `scripts/pack-kernel.py` signiert deterministisch (Ed25519 ist deterministisch!) und verifiziert die Signatur direkt beim Packen (Self-Check).
- Dual-EFI-Build (`target/ferrumOs.efi64` **und** `target/ferrumOs.efi32`) sowie QEMU-Boot mit signiertem `kernel.a1278` erfolgreich.
- Negativtest in QEMU: 1 Byte in `target/esp/EFI/BOOT/kernel.a1278` manipulieren → Bootloader bricht sauber mit Signaturfehler ab.

---

## Empfohlene Umsetzungsreihenfolge & Verifikationsmatrix

1. **Schritt 1 (`overflow-checks = true`)** – sofort, kleinster Diff, deckt potenzielle Rechenbugs früh auf.
2. **Schritt 2 (`EfiRuntimeServicesCode` `R+X`)** – kleiner Diff, frühzeitig auf echter MacBook-Hardware gegentesten.
3. **Schritt 3 (SLUB- & Buddy-Hardening)** – eigenständig gut über Host-Unit-Tests und `heap --bench` verifizierbar.
4. **Schritt 4 (Ed25519-Kernel-Signatur)** – berührt Build-/Release-Pipeline (`Makefile`, `pack-kernel.py`, Dual-EFI), daher sauber am Ende der Phase.

### Pflichtprüfungen pro Schritt

| Prüfung | Befehl / Methode |
|---|---|
| Host-Unit-Tests | `make test` |
| Clippy (Host + Feature-Varianten + Bare-Metal) | `make clippy` und `cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings` |
| Dual-EFI- & Release-ESP-Build | `make esp-release` |
| QEMU-Funktions- & Negativtests | Boot in QEMU/OVMF (`x86_64`), Shell `mem` / `heap --bench`, Manipulations-Negativtest |
| Echte Hardware (insb. Schritt 2 & 4) | USB-Stick (`./scripts/update-usb-efi.sh`) auf A1278, A1425, A1502 und A1181 (`MacBook5,2`) |

---

## Ausblick: Phase 2 (ab Ring 3 / Treibern / Netzwerk)

Folgende Härtungen sind bewusst **nicht** Teil dieser 4 Quick Wins und folgen erst mit Prozessisolation (Ring 3) und externer I/O:
- **CPU-Isolation:** `CR4.SMEP`, `CR4.SMAP` (Broadwell+), `CR4.UMIP` und getrennte User-/Kernel-Adressräume (KPTI).
- **KASLR:** Zufällige Kernel-Ladebasis auf Basis von `ET_DYN` (in [`elf64.rs`](../crates/boot/src/elf64.rs) bereits vorbereitet) statt statischem
  `0x0400_0000`.
- **Speculative-Execution-Mitigations:** Retpoline, `IBRS`/`IBPB`, `VERW`-Flush und `LFENCE`-Barrieren für die betroffenen Intel-Generationen.
- **DMA-Isolation:** Eigene Intel-VT-d-/IOMMU-Domänen pro PCIe-/USB-Gerät statt reinem 1:1-Mapping.
