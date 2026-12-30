# M6 – Phase 2: Release `overflow-checks` & SLUB-/Buddy-Allocator-Hardening

**Master-Plan:** [`M6.md`](M6.md) · **Vorherige Phase:**
[`M6-phase-1-kernel-stack-16k.md`](M6-phase-1-kernel-stack-16k.md) · **Nächste Phase:**
[`M6-phase-3-ed25519-kernel-signing.md`](M6-phase-3-ed25519-kernel-signing.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phase 1 abgeschlossen

---

## 1. Zielsetzung & Motivation

Mit Milestone M6 und M7 beginnt der Kernel, komplexe, von externer Hardware gelieferte Längenfelder
(PCI-Capabilities, USB-Config-/Interface-/String-Deskriptoren mit variabler `wTotalLength` und `bLength`) zu
parsen und dafür dynamisch Speicher im SLUB-/Buddy-Allocator anzufordern.

Phase 2 setzt die Maßnahmen **1** und **3** aus
[`docs/research/security-hardening-plan.md`](../research/security-hardening-plan.md) gezielt vor den neuen Bus- und USB-Treibern
um:

1. **`overflow-checks = true` im `[profile.release]`:** Verhindert stille Zweierkomplement-Überläufe bei
   Index-, Offset- und Puffergrößen-Berechnungen im gesamten Release-Workspace (Bootloader, HALs und alle vier
   Kernel).
2. **ProBoot-Entropie & SLUB-Freelist-Obfuskierung (`CONFIG_SLAB_FREELIST_HARDENED`):** Verschlüsselt jeden
   intrusiven Freelist-Zeiger mit einem pro Systemstart neu erzeugten 64-Bit-Geheimnis und der geswappten
   Slot-Adresse (`next ^ secret ^ slot_addr.swap_bytes()`).
3. **$O(1)$-Double-Free- & Geometrie-Schutz im Release-Build:** Erweitert `SlabPageHeader` um eine
   `64-Byte`-In-Use-Bitmap (`512` Bits, genau 1 Cacheline) und ersetzt reine `debug_assert!`-Prüfungen in
   `slub.rs` und `buddy.rs` durch harte Release-Invarianten-Checks.

---

## 2. Sicherheits- & Architektur-Leitplanken

> [!IMPORTANT]
> **1. Core-2-Duo-Sicherheit bei der Boot-Entropie (`A1181` hat kein `RDRAND`!):**
> - Der Befehl `rdrand` wird erst ab Ivy Bridge (`A1278`, `A1425`) und Broadwell (`A1502`) unterstützt. Auf
>   einem Core 2 Duo (`A1181` / `QEMU -cpu core2duo`) löst ein ungeprüftes `rdrand` sofort `#UD` (Invalid
>   Opcode) aus!
> - `init_heap_secret()` **muss** zuerst `CPUID.01H:ECX[30]` prüfen und `rdrand` ausschließlich bei gesetztem
>   Feature-Bit (in `core::arch::asm!("rdrand ...")` ohne globales `+rdrnd`-Target-Feature) ausführen. Als
>   Basis- und Fallback-Entropie fließen immer `RDTSC`, `CR3`, die Stack-/BootInfo-Adresse und
>   Sekunden/Minuten aus der CMOS-RTC durch einen SplitMix64-Finalizer ein.

### 2. Natürliche Slot-Ausrichtung im `128-Byte`-`SlabPageHeader`

> [!WARNING]
> **SIMD- & `Layout`-Alignment-Invariante in `first_slot_offset`:**
> Rusts `GlobalAlloc`-Vertrag garantiert, dass jede Allokation mit `layout.align()` mindestens auf `align`
> ausgerichtet ist (`select_class` wählt eine Klasse `sz`, für die `sz % align == 0` gilt).
> - Wenn `SlabPageHeader` von `64 B` auf **`128 B`** wächst (um `in_use_bitmap: [u64; 8]` aufzunehmen), muss
>   `first_slot_offset(class_size)` für alle Klassen `<= 128` sowie `96` und `192` den Wert **`128`** liefern:
>   - Für `8, 16, 32, 64, 128`: `128 % sz == 0` ✅
>   - Für `96` (`max align = 32`): `128 % 32 == 0` ✅
>   - Für `192` (`max align = 64`): `128 % 64 == 0` ✅
>   - Für `256, 512, 1024, 2048`: bleibt `first_slot_offset(sz) == sz` (`>= 256 > 128`) ✅
> - Maximale Slot-Anzahl pro Slab tritt bei Klasse `8 B` (Order 0 = `4096 B`) auf: `(4096 - 128) / 8 = 496`
>   Slots. `496 <= 512` Bits (`[u64; 8]`), passt also ohne Überlauf in die 64-Byte-Bitmap!

### 3. Bewusstes Wrapping in DSP-, PRNG- & TSC-Hot-Loops

> [!NOTE]
> **Audit vor scharfem `overflow-checks = true`:**
> Alle Stellen mit gewolltem 32-/64-Bit-Überlauf (`xorshift32`, FNV-1a-Hashes, `RDTSC`-Differenzen,
> Phasenakkumulatoren in `synth.rs`/`audio_dt.rs` sowie Pixel-Mischungen in `splash.rs`/`shaders.rs`) müssen
> explizit `wrapping_add`/`wrapping_sub`/`wrapping_mul` nutzen, damit Release- und Debug-Verhalten identisch
> und panic-frei sind.

---

## 3. Härtungs-Architektur (`SlabPageHeader` `128 B`)

```mermaid
flowchart LR
    subgraph SLAB["4-KiB / 16-KiB Slab-Frame (64-B-aligned)"]
        HDR0["Cacheline 0 (0x00..0x3F)\nmagic = 0x51AB_F322 | class_idx | order\nin_use | capacity | free_head\nnext_partial | prev_partial"]
        HDR1["Cacheline 1 (0x40..0x7F)\nin_use_bitmap: [u64; 8] (512 Bits)\nBit i == 1 -> Slot i aktiv belegt\nBit i == 0 -> Slot i frei (Double-Free-Falle)"]
        S0["Slot 0 @ 0x80 (oder class_size)\nWenn frei: next ^ secret ^ addr.swap_bytes()"]
        SN["Slot 1 .. capacity-1"]
    end
    HDR0 --- HDR1 --- S0 --- SN
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Workspace Release-Profil & Wrapping-Audit

#### [MODIFY] [`Cargo.toml`](../../Cargo.toml)
```toml
[profile.release]
panic = "abort"
lto = true
codegen-units = 1
opt-level = 3
overflow-checks = true
```

#### [MODIFY] [`crates/common/src/synth.rs`](../../crates/common/src/synth.rs), [`crates/common/src/audio_dt.rs`](../../crates/common/src/audio_dt.rs), [`crates/common/src/splash.rs`](../../crates/common/src/splash.rs), [`crates/common/src/pixel.rs`](../../crates/common/src/pixel.rs) & [`crates/hal-gpu/src/shaders.rs`](../../crates/hal-gpu/src/shaders.rs)
- Durchgängiger Check aller ungeschützten `+`, `-`, `*`-Operatoren auf `u8`/`u16`/`u32`/`u64`/`usize` in
  Schleifen, Hash-/Noise-Funktionen und Zeitdifferenzen; Umstellung beabsichtigter Überläufe auf `wrapping_*`
  und von Clamping-Pfaden auf `saturating_*`.

---

### 4.2 Boot-Secret & SLUB-Hardening (`crates/kernel/src/mm/slub.rs` & `mod.rs`)

#### [MODIFY] [`crates/kernel/Cargo.toml`](../../crates/kernel/Cargo.toml)
- Neues optionales Feature für UAF-Mitigation:
  ```toml
  heap-zero-on-free = []
  ```

#### [MODIFY] [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs)
- Ergänzt `fn generate_heap_secret(boot_info: &BootInfo, tsc_hz: u64) -> usize`:
  - Mischt `read_tsc()`, `boot_info as *const _ as u64`, `tsc_hz`, optionales `rdrand` (bis zu 4 Versuche, nur
    wenn `CPUID.01H:ECX[30] == 1`) über `splitmix64` und ersetzt `0` durch `0x9E37_79B9_7F4A_7C15`.
  - Ruft in `mm::init()` unmittelbar vor `verify_alloc_primitives()`
    `SLUB_ALLOC.lock().set_freelist_secret(secret)` auf.

#### [MODIFY] [`crates/kernel/src/mm/slub.rs`](../../crates/kernel/src/mm/slub.rs)
1. **Header & Bitmap (`128 Bytes`):**
   ```rust
   #[repr(C, align(64))]
   struct SlabPageHeader {
       magic: u32,
       class_idx: u8,
       order: u8,
       is_partial: u8,
       _pad: u8,
       in_use: u16,
       capacity: u16,
       _pad2: u32,
       free_head: *mut u8,
       next_partial: *mut SlabPageHeader,
       prev_partial: *mut SlabPageHeader,
       _pad_cl0: [u64; 3],
       /// 512-Bit-Belegungs-Bitmap (1 Bit pro Objekt-Slot, max. 496 Slots bei 8-B-Klasse).
       in_use_bitmap: [u64; 8],
   }
   const _: () = assert!(core::mem::size_of::<SlabPageHeader>() == 128);
   ```
2. **Freelist-Kodierung:**
   - `SlubAllocator` erhält `freelist_secret: usize` (Default für frühe/statische Initialisierung: feste
     Nicht-Null-Konstante `0xA55A_9E37_79B9_7F4A`, überschrieben in `mm::init` vor der ersten Allokation).
   - `write_free_next(secret, slot_ptr, next_ptr)` schreibt
     `(next_ptr as usize) ^ secret ^ (slot_ptr as usize).swap_bytes()`.
   - `read_free_next(secret, slot_ptr)` dekodiert den Wert und validiert bei `!= 0`, dass der Zielzeiger
     innerhalb desselben Slabs liegt und auf einen gültigen, freien Slot (`bitmap == 0`) ausgerichtet ist –
     jede Freelist-Korruption durch Buffer-Overflows wird so bereits beim `alloc` abgefangen!
3. **Release-Prüfungen in `alloc_with_buddy` & `dealloc_with_buddy`:**
   - Beim Allozieren eines Slots `slot_idx`:
     `assert!(bitmap_bit == 0, "slub: corrupted freelist (slot already in use)")` → Bit auf `1` setzen.
   - Beim Freigeben von `ptr`:
     - Prüft `(*slab).magic == SLAB_MAGIC`, `(*slab).class_idx as usize == class_idx` und
       `(*slab).in_use > 0`.
     - Berechnet `rel = slot_off.checked_sub(first_off)` → prüft `rel % class_size == 0` und
       `slot_idx = rel / class_size < capacity`.
     - Prüft in $O(1)$, dass Bit `slot_idx` in `in_use_bitmap` **`1`** ist (sonst sofortiger
       `panic!("slub: double free detected")`), löscht das Bit auf `0`, nullt bei
       `cfg!(feature = "heap-zero-on-free")` den Slot und hängt ihn obfuskiert an `free_head`.

---

### 4.3 Buddy-Allocator-Hardening (`crates/kernel/src/mm/buddy.rs`)

#### [MODIFY] [`crates/kernel/src/mm/buddy.rs`](../../crates/kernel/src/mm/buddy.rs)
- Härtet `free_order(&mut self, phys: u64, order: usize)` für Debug **und** Release:
  1. Prüft Seiten- & Order-Alignment: `(phys & (PAGE_SIZE as u64 - 1)) == 0` und
     `((pfn as usize) & ((1usize << order) - 1)) == 0`.
  2. Prüft `pfn < self.max_pfn` und `!self.bitmap_get(pfn)` (ist das Kopf-Bit bereits gesetzt, liegt ein
     Double-Free vor → `panic!("buddy: double free detected")`).
- Härtet `pop_free_head` / `unlink_block`: Prüft `hdr.magic == FREE_BLOCK_MAGIC` als echten Release-Check
  statt bloßer impliziter Annahme.

---

## 5. Verifikation & Abnahmekriterien (Phase 2)

1. **Neue Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `slub::tests::freelist_pointers_are_obfuscated_in_memory`: Prüft, dass im Rohspeicher eines freigegebenen
     Slots weder `0` (bei Listenende) noch die Klartext-Adresse des nächsten Slots steht.
   - `slub::tests::detects_direct_and_delayed_double_free` (`#[should_panic(expected = "double free")]`):
     Prüft sowohl `free(a); free(a);` als auch `free(a); free(b); free(a);` (was ein reiner
     `ptr == free_head`-Check übersehen würde, die 512-Bit-Bitmap aber in $O(1)$ fängt!).
   - `slub::tests::rejects_misaligned_interior_pointer_free` (`#[should_panic]`): Übergibt `a.add(4)` an
     `dealloc`.
   - `slub::tests::detects_corrupted_freelist_on_next_alloc` (`#[should_panic]`): Simuliert einen
     Write-After-Free in die ersten 8 Bytes eines freien Slots und verifiziert den sofortigen Fang beim
     nächsten `alloc`.
   - `buddy::tests::detects_double_free_and_misaligned_order` (`#[should_panic]`): Verifiziert die
     Buddy-Release-Guards.
2. **Release-Build & Latenz-Benchmark in QEMU (`make esp-release`):**
   - Bootscreen, DDSP-Audio-Synthese, Forge-Glass-Shader und `1000-Hz`-Timer laufen mit
     `overflow-checks = true` ohne Arithmetic-Panic.
   - `heap --bench` auf `COM1` bestätigt weiterhin Sub-Mikrosekunden-Durchsatz (`avg_ns_per_op` dokumentieren)
     und `mem` meldet `SLUB hardening: XOR+BITMAP`.
