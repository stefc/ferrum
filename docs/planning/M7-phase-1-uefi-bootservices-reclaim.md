# M7 – Phase 1: Zweistufiges UEFI-Memory-Reclaim (`EfiLoader*` & `EfiBootServices*`) mit VT-d-Schutz

**Master-Plan:** [`M7.md`](M7.md) · **Nächste Phase:**
[`M7-phase-2-coop-scheduler-esc-chirp.md`](M7-phase-2-coop-scheduler-esc-chirp.md)  
**Ziel-Release:** `v0.7.0` · **Backlog-Referenz:** [`docs/backlog-plan.md` §4.1](../backlog-plan.md) ·
**Voraussetzungen:** `v0.6.0`
(`BuddyAllocator`, `RWX = 0`, One-Shot-Audio-Stop)

---

## 1. Zielsetzung & Motivation

Aktuell übernimmt [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs) beim Boot lediglich
`EfiConventionalMemory` (UEFI-Typ `7`) und
führt nach dem Kopieren des `AcpiInfo`-Snapshots gezielt `EfiACPIReclaimMemory` (UEFI-Typ `9`) über
`mm::reclaim_acpi_memory()` zurück. Die vier
temporären Boot-Speicherklassen der UEFI-Firmware bleiben dagegen dauerhaft blockiert:

- `EfiLoaderCode` (UEFI-Typ `1`): PE32+-Code von `BOOTX64.EFI` / `BOOTIA32.EFI`
- `EfiLoaderData` (UEFI-Typ `2`): Vom Bootloader vor `ExitBootServices()` allozierte Puffer (temporäre
  LZ4-/Datei-Seiten, **aber auch langlebige
  Handoff-Puffer!**)
- `EfiBootServicesCode` (UEFI-Typ `3`): UEFI-Boot-Services-Treiber der Firmware (nach `ExitBootServices()`
  tot)
- `EfiBootServicesData` (UEFI-Typ `4`): UEFI-Boot-Services-Heaps, GOP-/DXE-Tabellen **und auf `A1502` aktive
  `EFI_PCI_IO_PROTOCOL`-Audio-DMA-Seiten!**

Auf realen MacBooks und in OVMF binden diese vier Typen zusammen **`20 MiB` bis über `65 MiB` physischen RAM**
(insbesondere in `ZoneDma32 < 4 GiB`,
die für USB-/AHCI-DMA kostbar ist). Phase 1 schließt den letzten offenen Punkt aus Kapitel 4 von
[`docs/backlog-plan.md`](../backlog-plan.md) mit
einem **deterministischen, zweistufigen Reclaim-Protokoll**, das sowohl die langlebigen Grafik-Handoff-Puffer
als auch aktives Intel-VT-d-Audio-DMA
auf dem `A1502` wasserdicht schützt.

---

## 2. Sicherheits- & Hardware-Invarianten

> [!CAUTION]
> **1. Schutz von `anim.backbuffer_addr` & `BootInfo` in `EfiLoaderData` (UEFI-Typ `2`):**
> `ferrum-boot` allokiert `BootInfo`, die kopierte UEFI-Memory-Map, `anim.backbuffer_addr` (`4 MiB` auf
> `1280×800`, **`16,38 MiB`** auf `2560×1600`
> Retina!) sowie `logo_gear_addr` und `logo_crab_addr` über `AllocatePages(EfiLoaderData)`.
> - `hud_loop.rs` liest `backbuffer` und `logo_crab` während der **gesamten Kernel-Laufzeit**
>   (`tick_background_through_sprite`,
>   Smoked-Paper-Glass-Restaurierung und Exception-Krabbe).
> - Ein ungeschütztes Reclaimen von Typ `2` würde sofort zu sichtbarer Hintergrund-Korruption oder
>   Metadaten-Überschreibern führen! Alle dauerhaft
>   genutzten Handoff-Bereiche müssen daher über eine page-aufgerundete **`PermanentExclusionList`** dauerhaft
>   ausgespart bleiben.

> [!WARNING]
> **2. `A1502` (`MacBookPro12,1`) Intel VT-d & HDA-Audio-DMA in `EfiBootServicesData` (UEFI-Typ `4`):**
> Auf Broadwell (`A1502`, `prefer_direct_dma = false`) allokiert `ferrum-boot` die HDA-DMA-Puffer (`CORB`,
> `RIRB`, `BDL` und den `4×500-ms`-PCM-Ring)
> über `EFI_PCI_IO_PROTOCOL::AllocateBuffer`, welches UEFI-seitig Seiten vom Typ **`EfiBootServicesData` (Typ
> `4`)** vergibt und in den aktiven
> VT-d-DMAR-Tabellen freischaltet.
> - Solange der One-Shot-Boot-Sound im Kernel noch läuft (`audio_ctx.is_some()`), greift der HDA-Bus-Master
>   per DMA auf diese Typ-4-Seiten zu.
> - **Invariante:** `EfiLoaderData` (Typ `2`) und `EfiBootServicesData` (Typ `4`) werden **erst in Stufe B**
>   zurückgeführt — unmittelbar **nachdem**
>   `pump_audio_oneshot` `audio_out.stop()` ausgeführt hat (`SD_CTL.RUN == 0`) bzw. beim Eintritt in Phase C,
>   falls der Boot-Sound stumm/deaktiviert
>   war!

> [!NOTE]
> **3. Untere `1 MiB` (`0x0000_0000 .. 0x0010_0000`) & `EfiRuntimeServices*` / `ACPI NVS` niemals antasten:**
> - Physische Adressen `< 1 MiB` (Legacy-BIOS/EBDA/Real-Mode-Trampolin-Reste), `EfiRuntimeServicesCode/Data`
>   (Typ `5`/`6`, für `SetVariable` nötig!),
>   `EfiACPIMemoryNVS` (Typ `10`), `EfiReservedMemoryType` (Typ `0`) und `MMIO` (Typ `11`/`12`) werden
>   **niemals** gereclaimt.
> - Da `build_and_activate_paging` alle Typ-`1..4`-Regionen bereits `1:1` als
>   `PTE_PRESENT | PTE_WRITABLE | PTE_NX` (`CacheMode::Wb`, `RWX = 0`)
>   gemappt hat, ist beim Reclaim kein Page-Table-Rebuild nötig.

---

## 3. Zweistufiger Reclaim-Ablauf

```mermaid
flowchart TD
    BOOT["Early Boot (nach mm::init & ACPI-Snapshot)"] --> R_ACPI["Bestehend: mm::reclaim_acpi_memory\nUEFI-Typ 9 (EfiACPIReclaimMemory)"]
    R_ACPI --> ST1["NEU Stufe A: mm::reclaim_boot_code_memory\nUEFI-Typ 1 (EfiLoaderCode)\n+ UEFI-Typ 3 (EfiBootServicesCode)\nminus AllActiveExclusions + < 1 MiB"]
    ST1 --> LOOP["Kernel-Hauptloop & One-Shot-Boot-Sound\n(A1502 VT-d HDA-DMA in Typ 4 geschützt!)"]
    LOOP -->|"audio_out.stop() beendet\nODER Phase C ohne aktives Audio"| ST2["NEU Stufe B: mm::reclaim_boot_data_memory_once\nUEFI-Typ 2 (EfiLoaderData)\n+ UEFI-Typ 4 (EfiBootServicesData)\nminus PermanentExclusions (Kernel, BootInfo,\nMemMap, Backbuffer, LogoGear/Crab, SMBIOS)"]
    ST2 --> BUDDY["BuddyAllocator (ZoneDma32 + ZoneNormal)\n+20..65 MiB freier RAM live in HUD, Footer & 'mem'"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Trennung permanenter vs. temporärer Exclusionen & Reclaim-Logik (`crates/kernel/src/mm/`)

#### [NEW] `crates/kernel/src/mm/reclaim.rs` & [MODIFY] [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs)

1. **Strukturierte Reclaim-Statistik (`ReclaimStats` in `MmKpiSnapshot`):**
   ```rust
   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   pub struct ReclaimStats {
       /// Gereclaimte 4-KiB-Seiten aus `EfiACPIReclaimMemory` (Typ 9).
       pub acpi_pages: u64,
       /// Gereclaimte 4-KiB-Seiten aus `EfiLoaderCode` + `EfiBootServicesCode` (Typ 1 & 3, Stufe A).
       pub boot_code_pages: u64,
       /// Gereclaimte 4-KiB-Seiten aus `EfiLoaderData` + `EfiBootServicesData` (Typ 2 & 4, Stufe B).
       pub boot_data_pages: u64,
       /// Gibt an, ob Stufe B (Post-Audio-Stop) bereits abgeschlossen wurde.
       pub boot_data_done: bool,
   }

   impl ReclaimStats {
       pub const fn total_pages(&self) -> u64 {
           self.acpi_pages
               .saturating_add(self.boot_code_pages)
               .saturating_add(self.boot_data_pages)
       }
   }
   ```
2. **Page-aufgerundete `PermanentExclusionList` (`MAX_EXCLUSIONS = 24`):**
   - `pub(crate) fn collect_exclusions(boot_info: &BootInfo, include_rsdp: bool, include_transient_boot_dma: bool) -> ([PhysRegion; 24], usize)`
   - **Immer geschützt (permanent):**
     - `0x0000_0000 .. 0x0010_0000` (untere `1 MiB` Guard-Zone)
     - `KernelLayout`: `min(__text_start, kernel_load_start) .. max(__bss_end, kernel_load_end)`
     - `boot_info as *const BootInfo` (`size_of::<BootInfo>()`)
     - `boot_info.memory_map_ptr .. + memory_map_len` (wird für `mem --top` und Stufe-B-Iteration weiter
       gelesen!)
     - `boot_info.anim.backbuffer_addr .. + backbuffer_bytes`
     - `boot_info.anim.logo_gear_addr .. + sprite_bytes` und `logo_crab_addr .. + sprite_bytes`
     - `boot_info.smbios_addr` (`64 KiB` konservatives Schutzfenster, falls `!= 0`)
     - falls `boot_info.framebuffer.base != 0`: `framebuffer.base .. + framebuffer.size` (Schutz gegen
       fehlerhafte Firmware-Maps)
   - **Nur während aktivem Splash / Audio geschützt (`include_transient_boot_dma == true`):**
     - `boot_info.anim.scratch_addr .. + scratch_bytes` (`hero_scratch` wird nur während der Boot-Animation
       vor Phase C genutzt!)
     - `boot_info.audio.pcm_phys .. + ring_total_bytes`
     - `boot_info.audio.bdl_phys` (`4 KiB`), `corb_phys` (`4 KiB`), `rirb_phys` (`4 KiB`), falls im Handoff
       belegt / bzw.
       `song_addr .. + size_of::<Song>()`
   - Jede eingetragene `PhysRegion` wird explizit auf 4-KiB-Seitengrenzen expandiert (`start & !0xFFF`,
     `(end + 0xFFF) & !0xFFF`), sodass niemals eine
     angebrochene Handoff-Seite in den Buddy-Pool gelangt!
3. **Testbarer Kern-Algorithmus (läuft sowohl auf Bare-Metal als auch in Host-Unit-Tests!):**
   ```rust
   pub fn reclaim_uefi_types_into_buddy(
       buddy: &mut BuddyAllocator,
       raw_memory_map: &[u8],
       desc_size: usize,
       allowed_types_mask: u32,
       exclusions: &[PhysRegion],
       max_phys_addr: u64,
       zero_pages: bool,
   ) -> u64
   ```
   - `allowed_types_mask` für **Stufe A**: `(1 << 1) | (1 << 3)` (`EfiLoaderCode`, `EfiBootServicesCode`).
   - `allowed_types_mask` für **Stufe B**: `(1 << 2) | (1 << 4)` (`EfiLoaderData`, `EfiBootServicesData`).
   - Bei `cfg!(feature = "heap-zero-on-free")` (`zero_pages == true`) wird jede zugewonnene Seite vor der
     Übergabe an `buddy.reclaim_region(...)`
     genullt (überschreibt alte Bootloader-/Firmware-Reste im RAM).
   - `static BOOT_DATA_RECLAIMED: AtomicBool = AtomicBool::new(false);` stellt per `compare_exchange` sicher,
     dass
     `mm::reclaim_boot_data_memory_once(boot_info)` exakt **einmal** pro Boot ausgeführt wird.

---

### 4.2 Einbindung in Boot-Sequenz, Audio-One-Shot-Ende & Shell

#### [MODIFY] [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) & [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs)
- Ruft in `run_early_boot` unmittelbar nach `mm::reclaim_acpi_memory(boot_info)` neu
  `mm::reclaim_boot_code_memory(boot_info)` (Stufe A) auf und loggt
  beide Werte in `[ACPI]` / `[MM]`.

#### [MODIFY] [`crates/kernel/src/hud_loop.rs`](../../crates/kernel/src/hud_loop.rs)
- Sobald in `pump_audio_oneshot` `stop_audio_now == true` eintritt (`audio_out.stop()`, `*audio_ctx = None`) —
  **oder** beim ersten Eintritt in Phase
  C (`logged_ambient_start`), falls `audio_ctx.is_none()` (z. B. `Chime 0` oder `Mute`) — wird
  `#[inline(never)] fn trigger_post_audio_reclaim(boot_info, rt, tty_srv)` aufgerufen:
  1. Führt `let pages = mm::reclaim_boot_data_memory_once(boot_info);` aus.
  2. Falls `pages > 0`: Aktualisiert `rt.hud.usable_ram_mib`, loggt
     `[MM] post-audio reclaim: +X pages (+Y MiB from EfiLoaderData/BootServicesData)`
     auf `COM1` und in `tty_srv` und setzt
     `rt.hud.refresh_in_place = true; rt.hud.panel_rendered_once = false;` (aktualisiert einmalig die
     `BUDDY`-Zeile in der rechten HUD-Card; der 10-Hz-Footer zeigt den Zuwachs automatisch sofort an).

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs)
- Erweitert `mem` um eine eigene `RECLAIM`-Zeile:
  `RECLAIM: total=X MiB (acpi=A KiB, boot_code=B KiB, boot_data=C KiB [done|deferred-audio])`.

---

## 5. Verifikation & Abnahmekriterien (Phase 1)

1. **Host-Unit-Tests (`cargo test -p ferrum-kernel --lib`):**
   - `mm::reclaim::tests::reclaims_code_and_data_while_preserving_unaligned_handoff_buffers`: Baut eine
     realistische synthetische UEFI-Memory-Map mit:
     - `EfiLoaderCode` (`512 KiB`),
     - `EfiBootServicesCode` (`4 MiB`),
     - `EfiLoaderData` (`20 MiB`, darin eingebettet ein unaligned `BootInfo` und ein
       `16-MiB`-Retina-`backbuffer`),
     - `EfiBootServicesData` (`12 MiB`, darin ein `1,5-MiB`-`A1502`-Audio-Ring),
     - `EfiRuntimeServicesCode/Data` (Typ `5`/`6`) und `EfiACPIMemoryNVS` (Typ `10`).
   - Prüft:
     1. Nach **Stufe A** sind ausschließlich Typ `1` & `3` (`> 1 MiB`) im Buddy-Allocator; kein einziges Byte
        von Typ `2` oder `4` wurde angerührt.
     2. Nach **Stufe B** sind auch die freien Teile von Typ `2` & `4` (inkl. altem Audio-Ring &
        `hero_scratch`) im Buddy-Allocator, während **keine
        einzige Seite** von `backbuffer`, `BootInfo`, `MemoryMap`, `KernelLayout`, `< 1 MiB`, Typ `5`/`6` oder
        Typ `10` jemals von
        `buddy.alloc_order(0, ...)` vergeben wird!
     3. Ein zweiter Aufruf von `reclaim_boot_data_memory_once` gibt `0` zurück (Idempotenz).
2. **Stack- & Clippy-Gates:**
   - `make clippy` (inkl. `--features heap-zero-on-free`) und `python3 scripts/check-stack-sizes.py` grün
     (`<= 2.048 B`).
3. **QEMU- & `A1502`-Hardware-Abnahme:**
   - In QEMU (`-m 512M`) steigt `BUDDY free` nach Ende des Boot-Sounds sichtbar an; `mem` weist `boot_code`
     und `boot_data [done]` aus;
     Smoked-Glass-Hintergrund und NVRAM-`SetVariable` bleiben völlig intakt.
   - Auf echtem **`A1502`** kein VT-d-DMA-Fault während des Boot-Sounds und sauberer RAM-Zuwachs nach
     `Boot-Sound beendet (kein Loop)`.
