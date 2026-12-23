# Implementierungsplan: MacBook A1181 (Fokus `MacBook5,2` + Dual-EFI 32/64-Bit → 64-Bit-Kernel)

## Zielbeschreibung

Unterstützung des weißen 13"-Polycarbonat-MacBooks **A1181** mit primärem Hardware-Fokus auf das vorhandene Testgerät **`MacBook5,2`** (Early/Mid 2009, Intel Core 2 Duo Penryn `P7350`/`P7450`, Nvidia MCP79 Chipsatz mit GeForce 9400M `10DE:0863`, `1280×800`).

Der Plan vereint alle besprochenen Eckpunkte:

1. **Paralleler 32-Bit- & 64-Bit-UEFI-Bootloader auf derselben ESP:**
   - `EFI/BOOT/BOOTIA32.EFI` (`target/ferrumOs.efi32`, 32-Bit IA-32 SSE2) lädt den 64-Bit-ELF-Kernel `kernel.a1181` nach `0x0400_0000` und schaltet die CPU nach `ExitBootServices()` über ein eigenes **32→64-Bit Long-Mode-Trampolin** in den 64-Bit-Modus um.
   - `EFI/BOOT/BOOTX64.EFI` (`target/ferrumOs.efi64`, 64-Bit) bleibt parallel erhalten, wird aber im Prolog `efi_start` und in der Target-Baseline so geöffnet, dass es auf Core-2-Duo-CPUs ohne AVX nicht mehr in `.Lno_avx` einfriert (wichtig für `MacBook5,2`, siehe unten!), während Ivy Bridge/Broadwell (`A1278`–`A1502`) ihre volle AVX-Beschleunigung behalten.
2. **Neuer 64-Bit-Kernel `kernel.a1181` (Core-2-Duo-ISA, ohne Audio):**
   - Eigenes Bare-Metal-Target `targets/x86_64-unknown-none-core2.json` (`SSE..SSSE3`, **kein AVX**, **kein SSE4.1**).
   - **Audio bleibt auf `A1181` vorerst komplett deaktiviert** (weder im Bootloader gestartet noch in `kernel.a1181` einkompiliert) und wird als Folgepunkt im Backlog erfasst.
3. **NVRAM auf 32-Bit-EFI:**
   - Sicherer Read-Only-Handoff aller 5 Bytes (`BootConfig`, `ChimeVolume` + 3 Rohbytes `GeoPosition`) aus dem 32-Bit-Bootloader vor `ExitBootServices()`, ohne riskanten 64→32-Bit-Runtime-Call im Kernel; eine spätere Schreiblösung für 32-Bit-EFI wird explizit im Backlog vermerkt.

---

## Wichtige Architektur-Hinweise

> [!IMPORTANT]
> **Entscheidender Hardware-Befund speziell zum `MacBook5,2` (`MB52.0088`):**
> Während die älteren A1181-Modelle (`MacBook1,1`, `MacBook2,1`) ein **32-Bit-EFI** haben, besitzt das 2009er **`MacBook5,2`** bereits ein **64-Bit-EFI**, aber noch einen **Core 2 Duo (`P7350`/`P7450`) ohne AVX / ohne `XSAVE`**!
> - Das bedeutet: Das `MacBook5,2` wählt auf einem Dual-EFI-Stick `EFI/BOOT/BOOTX64.EFI` statt `BOOTIA32.EFI` – und das bisherige `BOOTX64.EFI` hält in `efi_start` (`crates/boot/src/main.rs`) sofort per `cli; hlt` (`.Lno_avx`) an, sobald `CPUID` kein AVX meldet!
> - **Lösung für beide Welten:**
>   1. `BOOTIA32.EFI` (`ferrumOs.efi32`) inkl. **32→64-Bit Long-Mode-Trampolin** für 32-Bit-EFI-Boots.
>   2. `BOOTX64.EFI` (`ferrumOs.efi64`) auf **SSE2-Baseline mit dynamischer AVX-Erkennung**: Auf `A1278`/`A1425`/`A1502` schaltet `efi_start` weiterhin `CR4.OSXSAVE` + `XCR0 = 0x7` frei und nutzt `#[target_feature(enable = "avx")]` in den Hot-Loops (`0 %` Performance-Verlust); auf dem `MacBook5,2` läuft `BOOTX64.EFI` ohne AVX-Freeze mit SSE2 durch und lädt `kernel.a1181`.
>   Damit bootet das `MacBook5,2` garantiert – unabhängig davon, ob eine Firmware `BOOTX64.EFI` oder `BOOTIA32.EFI` anspringt.

> [!NOTE]
> **Grafik-Topologie auf `MacBook5,2` (Nvidia GeForce 9400M `10DE:0863`):**
> Im Gegensatz zu Intel-IGPs (`[00:02.0]`) sitzt die GeForce 9400M im MCP79-Chipsatz hinter einer PCI-Bridge auf **Bus `02:00.0` bzw. `03:00.0`**. `probe_display_adapter()` wird deshalb von einem reinen Bus-0-Scan auf **Bus `0..=15`** erweitert. Falls die Firmware kein UEFI GOP bereitstellt, greift automatisch ein `EFI_UGA_DRAW_PROTOCOL`-Fallback mit den aus Linux `efifb` verifizierten `MacBook5,2`-Parametern (`base = 0x8001_0000` bzw. Prefetchable `BAR1 + 0x1_0000`, `1280×800`, `stride = 2048 px` / `8192 Bytes`, `BGRX`).

---

## Boot-Architektur im Überblick

```mermaid
flowchart TD
    subgraph ESP["FAT32-ESP (/EFI/BOOT/)"]
        BIA32["BOOTIA32.EFI\n(ferrumOs.efi32, 32-Bit SSE2)"]
        BX64["BOOTX64.EFI\n(ferrumOs.efi64, 64-Bit SSE2 + dyn. AVX)"]
        KA1181["kernel.a1181\n(ELF64 Core2 SSE2/SSSE3, kein Audio)"]
        K64["kernel.a1278 / a1425 / a1502\n(ELF64 Ivy/Broadwell AVX/AVX2)"]
    end

    MB21["32-Bit EFI (A1181 MacBook2,1 / OVMF ia32)"] --> BIA32
    MB52["64-Bit EFI ohne AVX (A1181 MacBook5,2)"] --> BX64
    MBPRO["64-Bit EFI mit AVX (A1278, A1425, A1502)"] --> BX64

    BIA32 -->|"GOP oder UGA+PCI, NVRAM 5B Read\nAudio auf A1181 uebersprungen"| TRAMP["trampoline32.rs:\n24 KiB Identity-PT (0..4 GiB, 2M)\nCR0.PG=0 -> PAE -> EFER.LME -> GDT64 -> ljmp"]
    TRAMP -->|"rdi = &BootInfo (ABI v6)"| KA1181

    BX64 -->|"SMBIOS MacBook5,2 oder !AVX\nAudio uebersprungen"| KA1181
    BX64 -->|"SMBIOS A1278/A1425/A1502\ndyn. AVX + HDA/Cirrus aktiv"| K64
```

### Dual-EFI-Koexistenz auf derselben FAT32-ESP (UEFI Spec §3.5.1.1 & Apple Startup Manager)

- **Kein Such-Fallback zwischen 64-Bit und 32-Bit:** Jede Apple-EFI-Firmware hat exakt **einen** zur eigenen Firmware-Bitness gehörenden Removable-Media-Pfad fest einkompiliert:
  - **64-Bit-EFI** (`A1278`, `A1425`, `A1502`, `A1708`, `MacBook5,2`, OVMF x64) sucht **ausschließlich** `\EFI\BOOT\BOOTX64.EFI` (`PE32+`, Machine `0x8664`) und ignoriert `BOOTIA32.EFI` komplett (auch kein doppeltes Icon im `Option`-Bootmenü).
  - **32-Bit-EFI** (`MacBook1,1`, `MacBook2,1`, OVMF ia32) sucht **ausschließlich** `\EFI\BOOT\BOOTIA32.EFI` (`PE32`, Machine `0x014c`) und ignoriert `BOOTX64.EFI` komplett.
- **Harte PE/COFF-Architektursperre in `BootServices::LoadImage()`:** Eine 64-Bit-UEFI-Firmware besitzt keinen 32-Bit-Loader und weist jedes `0x014c`-Binary sofort mit `EFI_UNSUPPORTED` ab (und umgekehrt). Ein `A1278` **kann** `BOOTIA32.EFI` technisch gar nicht ausführen.
- **Nachvollziehbarkeit im `boot.log`:** `ferrum-boot` loggt in der Kopfzeile explizit `Loader: BOOTX64.EFI (64-bit)` bzw. `Loader: BOOTIA32.EFI (32-bit -> 64-bit long mode)`, sodass die geladene EFI-App in jedem Log eindeutig dokumentiert ist.

---

## Geplante Änderungen nach Komponenten

### 1. Cross-Bitness Boot-ABI (`ferrum-common`)

Damit `BootInfo` zwischen 32-Bit-Bootloader (`i686`, `usize = 4`) und 64-Bit-Kernel (`x86_64`, `usize = 8`) bit-identisch ist, werden alle `usize`-Felder durch feste Breiten ersetzt und `FERRUM_BOOT_ABI_VERSION` auf `6` erhöht.

#### [MODIFY] [`crates/common/src/lib.rs`](../crates/common/src/lib.rs)
- `FERRUM_BOOT_ABI_VERSION`: `5` → `6`.
- `#[repr(C, align(8))]` auf `AudioHandoffState`, `FramebufferInfo`, `BootAnimState`, `BootInfo`.
- Ersatz aller `usize`-Felder in Handoff-Structs:
  - `AudioHandoffState::ring_total_bytes: u64` + explizites `_pad_end: [u8; 3]`.
  - `FramebufferInfo`: `size: u64`, `width: u32`, `height: u32`, `stride: u32`, `_pad: u32`.
  - `BootAnimState`: `backbuffer_bytes: u64`, `scratch_bytes: u64`, `active: bool`, `_pad: [u8; 3]`.
  - `BootInfo`: `memory_map_len: u64`, `memory_map_desc_size: u64`, `has_framebuffer: bool`, `efi_pointer_width: u8` (`32` oder `64`), `_pad_fb: [u8; 6]`.
- `NvramBootHandoff`: Bisheriges `reserved: [u8; 3]` wird für den 32-Bit-EFI-Read-Handoff genutzt:
  ```rust
  #[repr(C)]
  #[derive(Debug, Clone, Copy, PartialEq, Eq)]
  pub struct NvramBootHandoff {
      pub boot_config: u8,
      pub persisted_boot_config: u8,
      pub chime_volume: u8,
      pub boot_config_status: NvramVarStatus,
      pub chime_volume_status: NvramVarStatus,
      /// Vom 32-Bit-Bootloader vorab gelesener Status für `GeoPosition`
      /// (`MissingDefault` + `geo_preloaded = 0`, wenn der 64-Bit-Kernel selbst liest).
      pub geo_status: NvramVarStatus,
      /// `1`, wenn `geo_raw`/`geo_status` bereits vom 32-Bit-Bootloader befüllt wurden.
      pub geo_preloaded: u8,
      pub _pad: u8,
      /// Rohe 3 Bytes von `GeoPosition` (ohne H3-Dekodierung im Bootloader).
      pub geo_raw: [u8; 3],
      pub _pad2: [u8; 5],
  }
  ```
- Compile-Time-Assertions (`const _: () = { ... };`) außerhalb von `#[cfg(test)]` garantieren identische `size_of` und `offset_of!` auf `i686` und `x86_64`.

#### [MODIFY] [`crates/common/src/audio_dt.rs`](../crates/common/src/audio_dt.rs)
- Ergänzt für `x86_64`-Builds ohne globales `+avx` (das neue `BOOTX64.EFI`) optionalen Runtime-Dispatch auf die vorhandenen AVX-Helfer (`#[target_feature(enable = "avx")]`), sobald `efi_start` `OSXSAVE` + `XCR0` aktiviert hat; fällt auf Core 2 Duo und `i686` sauber auf den bestehenden skalaren/SSE2-Pfad zurück.

---

### 2. `x86`/`x86_64`-Portabilität & Multi-Bus-GPU-Probe (`ferrum-hal`, `ferrum-hal-gpu`)

#### [MODIFY] [`crates/hal/src/bus/pci.rs`](../crates/hal/src/bus/pci.rs)
- Erweitert Port-I/O (`0xCF8`/`0xCFC`, `outl`/`inl`) von `#[cfg(target_arch = "x86_64")]` auf `#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]`.

#### [MODIFY] [`crates/hal/src/bus/mmio.rs`](../crates/hal/src/bus/mmio.rs)
- Erweitert `flush_cache_range` (`clflush` + `mfence`) auf `#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]`.

#### [MODIFY] [`crates/hal/src/video/mod.rs`](../crates/hal/src/video/mod.rs)
- Öffnet SSE2-Zeilenoperationen (`add_glow_row_sse2`, `blend_half_row_sse2`, `flush_wc`) und MTRR-Diagnose für `target_arch = "x86"` (`core::arch::x86`) und `target_arch = "x86_64"`.
- `blit_span_nt`:
  - Nutzt auf `x86_64` bei aktivem AVX (`target_feature = "avx"` oder Runtime-Check `CR4.OSXSAVE` via `#[target_feature(enable = "avx")]`) weiterhin 256-Bit `_mm256_stream_si256` (`vmovntdq`).
  - Nutzt auf Core 2 Duo (`x86` und `x86_64` ohne AVX) einen neuen 4× entrollten **128-Bit-SSE2-Streaming-Pfad (`_mm_stream_si128` / `movntdq`)** mit 16-Byte-Alignment-Prolog.

#### [MODIFY] [`crates/hal/src/video/font.rs`](../crates/hal/src/video/font.rs)
- Öffnet den SSE-`sqrtss`-Pfad für `any(target_arch = "x86", target_arch = "x86_64")`.

#### [MODIFY] [`crates/hal/src/video/splash.rs`](../crates/hal/src/video/splash.rs)
- Öffnet `_mm_sqrt_ss` und `_rdtsc` für `any(target_arch = "x86", target_arch = "x86_64")` und passt die `FramebufferInfo`-Zugriffe (`width`/`height`/`stride` als `usize`-Cast) an ABI v6 an.

#### [MODIFY] [`crates/hal-gpu/src/planes.rs`](../crates/hal-gpu/src/planes.rs)
- Neue Varianten in `GpuAdapterKind`:
  - `NvidiaGeforce9400M` (`10DE:0863`, `"Nvidia GeForce 9400M (MCP79)"`)
  - `IntelGma950Gen3` (`8086:27A2`, `"Intel GMA 950 (Gen3)"`)
  - `IntelGmaX3100Gen4` (`8086:2A02`, `"Intel GMA X3100 (Gen4)"`)
- `probe_display_adapter`:
  - Scannt nach dem schnellen `[00:02.0]`-Check die Busse `0..=15` (`dev 0..32`), damit die GeForce 9400M des `MacBook5,2` hinter der MCP79-PCI-Bridge (`[02:00.0]` / `[03:00.0]`) gefunden wird.
  - Berücksichtigt beim Lesen des zweiten Memory-BARs, ob `BAR0` (`0x10`) 32-Bit (Nvidia: VRAM liegt in 64-Bit-`BAR1` ab `0x14`) oder 64-Bit (Intel: `GMADR` liegt in `BAR2` ab `0x18`) ist.

#### [MODIFY] [`crates/hal-gpu/src/softpipe.rs`](../crates/hal-gpu/src/softpipe.rs)
- Ergänzt in `stream_span_nt` analog zu `hal::video::blit_span_nt` den 128-Bit-SSE2-Streaming-Fallback (`_mm_stream_si128`) für `kernel.a1181` auf Core 2 Duo.

---

### 3. Dual-EFI-Bootloader (`BOOTIA32.EFI` + Core2-fähiges `BOOTX64.EFI`) & Long-Mode-Trampolin

#### [NEW] `targets/i686-unknown-uefi-sse2.json`
- 32-Bit-UEFI-Target (`arch: "x86"`, `target-pointer-width: 32`, `binary-format: "coff"`, `linker-flavor: "msvc-lld"`, `cpu: "core2"`, `features: "-mmx,-soft-float,+sse,+sse2,+sse3,+ssse3"`, `entry-name: "efi_start"`, ohne `"rustc-abi": "softfloat"`).

#### [NEW] `targets/x86_64-unknown-uefi-sse2.json`
- Ersetzt für `ferrumOs.efi64` (`BOOTX64.EFI`) das harte globale `+avx` durch die SSE2-Baseline (`features: "-mmx,-soft-float,+sse,+sse2"`), damit LLVM keine ungeschützten VEX-Befehle vor der CPU-Erkennung erzeugt. AVX-Hot-Loops werden gezielt per `#[target_feature(enable = "avx")]` bei gesetztem `OSXSAVE` ausgeführt.

#### [MODIFY] [`crates/boot/src/uefi.rs`](../crates/boot/src/uefi.rs)
- Alle hartcodierten 64-Bit-`header_size`-Prüfungen (`< 96`, `>= 256`, `< 80`, `< 56`, `>= 104`) werden auf `offset_of!(Table, field) + size_of::<usize>()` umgestellt, damit 32-Bit-EFI-1.10-Tabellen (`RuntimeServices` = 76 B, `BootServices` < 256 B) nicht fälschlich abgelehnt werden.
- Der bestehende `const`-Assert-Block in Zeile 1495 erhält `#[cfg(target_pointer_width = "64")]`; ein neuer `#[cfg(target_pointer_width = "32")]`-Block prüft alle IA32-UEFI-Offsets zur Compile-Zeit.

#### [NEW] `crates/boot/src/uga.rs`
- Fallback-Framebuffer-Erkennung für ältere Apple-EFIs ohne GOP:
  1. Sucht `EFI_UGA_DRAW_PROTOCOL` (`982C298B-F4FA-41CB-B838-77AA688FB839`) und liest `GetMode(&mut w, &mut h, &mut depth, &mut refresh)`.
  2. Kombiniert die UGA-Auflösung mit `probe_display_adapter(&mut X86PortPciBus)`:
     - **`MacBook5,2` (`10DE:0863`, GeForce 9400M):** Nutzt Prefetchable `BAR1` (`0x8000_0000` → `base = bar1 + 0x1_0000 = 0x8001_0000` analog Linux `efifb` `M_MB5_1`/`MacBook5,2`), `stride = 2048 px` (`8192 B`), `1280×800`, `PixelFormat::Bgr`.
     - **`MacBook2,1`–`4,1` (`8086:27A2` GMA 950 / `8086:2A02` X3100):** Liest aktive Pipe (`DSPBCNTR` `0x71180` vor `DSPACNTR` `0x70180`), `DSP*STRIDE` und `DSP*ADDR`/`DSP*SURF` relativ zu `BAR2`.

#### [NEW] `crates/boot/src/trampoline32.rs`
- Nur unter `#[cfg(target_arch = "x86")]` kompiliert:
  - `prepare_identity_pagetables_4g(boot_services)` alloziert vor `GetMemoryMap()` 6 Seiten (`24 KiB` `EfiLoaderData` `< 4 GiB`): `1 × PML4`, `1 × PDPT`, `4 × PD` mit **2-MiB-HugePages** (`PDE.PS = 1`, `0..4 GiB` 1:1 gemappt; bewusst keine 1-GiB-Pages, da Core 2 Duo kein `PDPE1GB` besitzt).
  - `enter_long_mode_and_jump(pml4_phys: u32, entry_addr: u64, boot_info_addr: u64) -> !`:
    ```rust
    // 1. cli & 32-Bit-Paging deaktivieren (CR0.PG = 0)
    // 2. CR4 |= PAE (1<<5) | OSFXSR (1<<9) | OSXMMEXCPT (1<<10)
    // 3. CR3 = pml4_phys
    // 4. IA32_EFER (0xC000_0080) |= LME (1<<8)
    // 5. CR0 = (CR0 & ~(EM | TS)) | PG | MP | PE
    // 6. lgdt [GDT64_GDTR] (0x08 = Code64 L=1, 0x10 = Data64)
    // 7. ljmp 0x08, 2f -> .code64: ds=es=ss=0x10, rdi=boot_info_addr, jmp entry_addr
    ```

#### [MODIFY] [`crates/boot/src/sysinfo.rs`](../crates/boot/src/sysinfo.rs)
- `__cpuid` für `x86` und `x86_64` aktivieren; neue Helfer `cpu_supports_long_mode()` (`CPUID.80000001H:EDX[29]`) und `cpu_supports_avx()`.
- `detect_hardware_target`:
  - `"MacBook5,2" | "MacBook4,1" | "MacBook3,1" | "MacBook2,1" | "MacBook1,1" => HardwareTarget::A1181`.
  - Fallback bei unbekanntem SMBIOS (z. B. QEMU `-cpu core2duo`): wenn `!cpu_supports_avx()` → `HardwareTarget::A1181` (sonst `HardwareTarget::A1278`).
- `kernel_filename(HardwareTarget::A1181)` → `"kernel.a1181"`.

#### [MODIFY] [`crates/boot/src/elf64.rs`](../crates/boot/src/elf64.rs)
- Prüft auf 32-Bit (`target_pointer_width = "32"`), dass `load_end <= u32::MAX as u64` und alle Segmentgrößen ohne `usize`-Überlauf kopiert werden.

#### [MODIFY] [`crates/boot/src/main.rs`](../crates/boot/src/main.rs)
- **64-Bit `efi_start`:** Aktiviert immer `CR0` + `CR4.OSFXSR|OSXMMEXCPT`; schaltet `CR4.OSXSAVE` + `XCR0 |= 0x7` **bedingt** frei, wenn `CPUID` `XSAVE + AVX` meldet (kein `.Lno_avx`-Halt mehr auf `MacBook5,2`!).
- **32-Bit `efi_start` (`#[cfg(target_arch = "x86")]`):** Aktiviert `CR0` + `CR4.OSFXSR|OSXMMEXCPT` und springt mit intaktem `cdecl`-Stack per `jmp {efi_main}` (`sym efi_main`) nach `efi_main`.
- **Long-Mode-Guard:** Falls `!cpu_supports_long_mode()` (32-Bit Core Duo `MacBook1,1`), Wechsel in Textkonsole, Schreiben des `boot.log` und lesbare Diagnosemeldung.
- `model_log_prefix`: `"MacBook1,1" | "MacBook2,1" | "MacBook3,1" | "MacBook4,1" | "MacBook5,2" => "A1181"`.
- **Loader-Diagnose im `boot.log`:** `Loader: BOOTX64.EFI (64-bit)` bzw. `Loader: BOOTIA32.EFI (32-bit -> 64-bit long mode)`.
- **Audio für A1181 überspringen:** `let play_boot_audio = target != HardwareTarget::A1181 && should_play_available_asset(...);`.
- **32-Bit-NVRAM-Preload:** Unter `#[cfg(target_pointer_width = "32")]` liest der Bootloader zusätzlich die 3 Rohbytes von `GeoPosition` in `nvram_handoff.geo_raw` (`geo_preloaded = 1`) und übergibt `get_variable_addr = 0`, `set_variable_addr = 0` an den 64-Bit-Kernel. (Auf 64-Bit-EFI wie `MacBook5,2` bleiben die echten 64-Bit-`RuntimeServices`-Zeiger aktiv!)
- **Kernel-Sprung:** Unter `x86_64` direkter `extern "sysv64"`-Aufruf; unter `x86` Aufruf von `trampoline32::enter_long_mode_and_jump(...)`.

---

### 4. 64-Bit-Kernel `kernel.a1181` (Core 2 Duo, ohne Audio) & MMU-Härtung

#### [NEW] `targets/x86_64-unknown-none-core2.json`
- 64-Bit-ELF-Target (`kernel.ld` @ `0x0400_0000`), `"cpu": "core2"`, `"features": "-mmx,-soft-float,+sse,+sse2,+sse3,+ssse3"` (**kein** `+avx`, **kein** `+sse4.1`).

#### [MODIFY] [`crates/kernel/Cargo.toml`](../crates/kernel/Cargo.toml)
- Neues Feature `target-a1181 = ["ferrum-hal/gpu-softpipe"]` (bewusst ohne `ferrum-hal/hw-*` Audio-Feature, sodass `0 Bytes` Audio-Treiber in `kernel.a1181` landen).

#### [MODIFY] [`crates/kernel/src/graphics/atlas.rs`](../crates/kernel/src/graphics/atlas.rs)
- Non-Retina-Glyphen-Atlas-Dimensionen von `#[cfg(feature = "target-a1278")]` auf `#[cfg(any(feature = "target-a1181", feature = "target-a1278"))]` erweitern.

#### [MODIFY] [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
- Grafik-/Forge-Glass-Blöcke und Non-Retina-Puffer (`SPRITE_MAX_W = 1216`, `SPRITE_MAX_H = 728`, `FOOTER_BAND_BUF = 1200 * 40`) für `feature = "target-a1181"` freischalten; Audio-Handoff/-Pumping bleibt exklusiv auf `target-a1278`/`a1425`/`a1502` gegatet.
- `kernel_profile_name()` liefert `"a1181/no-audio"`.
- NVRAM-GeoPosition-Auswertung: Wenn `boot_info.nvram.geo_preloaded != 0` (32-Bit-EFI-Boot), dekodiert der Kernel `boot_info.nvram.geo_raw` direkt über `ferrum_hal::nvram::geo::decode_geo` ohne `GetVariable`-Aufruf.

#### [MODIFY] [`crates/kernel/src/mm/paging.rs`](../crates/kernel/src/mm/paging.rs)
- Prüft auf Intel-CPUs vor dem Aktivieren von `EFER.NXE`, ob `CPUID.80000001H:EDX[20]` (`NX`) gesetzt ist; falls Apple EFI in `IA32_MISC_ENABLE` (`MSR 0x1A0`) Bit 34 (`XD Bit Disable`) gesetzt hat, wird Bit 34 gelöscht und `CPUID` erneut geprüft (bzw. `PTE_NX`/`EFER.NXE` sauber maskiert, falls `NX` fehlt).

---

### 5. Build-System, USB-Skripte & Dokumentation

#### [MODIFY] [`Makefile`](../Makefile)
- Baut parallel:
  - `target/ferrumOs.efi64` → `target/esp/EFI/BOOT/BOOTX64.EFI`
  - `target/ferrumOs.efi32` → `target/esp/EFI/BOOT/BOOTIA32.EFI`
  - `target/kernels/kernel.a1181` (`x86_64-unknown-none-core2`, `--features target-a1181`) neben `kernel.a1278`, `kernel.a1425`, `kernel.a1502`.
- Erweitert `make test`, `make check` und `make clippy` (`-D warnings`) um `target-a1181` und beide UEFI-Targets (läuft damit automatisch auch in `.github/workflows/ci.yml`).

#### [MODIFY] [`scripts/make-usb-img.sh`](../scripts/make-usb-img.sh)
- Kopiert sowohl `BOOTX64.EFI` (`ferrumOs.efi64`) als auch – sofern vorhanden/übergeben – `BOOTIA32.EFI` (`ferrumOs.efi32`) sowie alle 4 `kernel.a*` in `::/EFI/BOOT/` und dokumentiert beide Bootloader in `::/FERRUM.TXT`.

#### [MODIFY] [`scripts/update-usb-efi.sh`](../scripts/update-usb-efi.sh)
- Aktualisiert und verifiziert (`cmp -s`) auf dem `FERRUMOS`-Stick `BOOTX64.EFI`, `BOOTIA32.EFI` (`target/ferrumOs.efi32`) sowie alle `kernel.a*`.

#### [MODIFY] [`scripts/run-qemu.sh`](../scripts/run-qemu.sh)
- Unterstützt optional `QEMU_CPU=core2duo` (mit `QEMU_KVM=0`) und `OVMF_ARCH=ia32` (`OVMF_IA32_CODE`), um Core-2-Duo-ISA-Kompatibilität und 32-Bit-EFI-Handoff gezielt in QEMU zu testen.

#### [MODIFY] [`docs/roadmap.md`](roadmap.md), [`docs/hardware-targets.md`](hardware-targets.md), [`AGENTS.md`](../AGENTS.md)
- Aktualisiert die Target-Matrix (`A1181` primär `MacBook5,2` + 32-Bit-EFI-Pfad, Dual-EFI `BOOTX64.EFI`/`BOOTIA32.EFI`, `ABI v6`) und übernimmt die offenen Backlog-Punkte.

---

## Backlog / Offene Folgepunkte

1. **32-Bit-EFI-NVRAM-Schreibpfad:** Mixed-Mode 64→32-Bit Compatibility-Thunk (bzw. alternative Persistenzstrategie, z. B. Fallback-Datei auf der ESP) für `SetVariable` auf 32-Bit-EFI-A1181 (`MacBook2,1`). Aktuell liest `BOOTIA32.EFI` alle 5 Bytes vor `ExitBootServices()` und übergibt sie read-only an den 64-Bit-Kernel.
2. **A1181-Audio-HAL:** Nvidia MCP79 HDA (`10DE:0AC0` + Realtek `ALC885`/`ALC889A` GPIO `0x03`, `CORBRP_SELF_CLEAR`) ist als eigene Strategie `realtek.rs` auf dem echten `MacBook5,2` bestätigt (`2,0 s` Bootzeit, `101 fps`). Offen bleiben Intel ICH7-M/ICH8-M (`8086:27D8`/`284B` + SigmaTel `STAC9221`) für ältere A1181.
3. **Echter Hardware- & `OVMF32.fd`-Test für 32-Bit-EFI (`MacBook2,1`):** End-to-End-Verifikation des `BOOTIA32.EFI` → `trampoline32.rs` → `kernel.a1181`-Übergangs auf 32-Bit-EFI (GMA 950 `UGA_DRAW` + Pipe-B-Stride).
4. **Startup-Manager-Label auf `MacBook5,2` (`MB52.0088`, EFI `0x0001000A`):** `.disk_label` / `.disk_label_2x` (inkl. `mattrib +h` und 15 reinen Mac-CLUT-Graustufen ohne `0xD5`) werden auf removable FAT32-USB ignoriert → es erscheint weiter `"EFI Boot"`. Gegentest mit macOS-`bless --label` bzw. kleinem HFS+-Volume offen.

---

## Verifikationsplan

### Automatisierte Tests (Host, Disassembly & QEMU)

1. **Formatierung, Unit-Tests, Clippy & Release-Image:**
   ```bash
   export PATH="${HOME}/.rustup/toolchains/nightly-x86_64-unknown-linux-gnu/bin:${PATH}"
   make fmt
   make test
   make clippy
   make esp-release
   make image-release
   ```
2. **ISA-Disassembly-Audit (0 AVX-/SSE4.1-Leaks im Core-2-Duo-Pfad):**
   - Prüfung per `llvm-objdump -d` auf `target/ferrumOs.efi32` und `target/x86_64-unknown-none-core2/release/ferrum-kernel`, dass **keine** VEX/AVX-Instruktionen (`vmov*`, `vadd*`, `vxor*`, `xgetbv`, `xsetbv`) und **keine** SSE4.1-Instruktionen enthalten sind.
   - Prüfung auf `target/ferrumOs.efi64`, dass AVX-Befehle ausschließlich innerhalb der per Runtime-Check geschützten `#[target_feature(enable = "avx")]`-Funktionen vorkommen.
3. **GPT/ESP-Inhaltsprüfung:**
   ```bash
   parted -s target/ferrumos.img unit s print
   mdir -i target/ferrumos.img@@1048576 ::/EFI/BOOT
   ```
   *(Muss `BOOTX64.EFI`, `BOOTIA32.EFI`, `kernel.a1181`, `kernel.a1278`, `kernel.a1425` und `kernel.a1502` ausweisen.)*
4. **QEMU-Boot-Tests:**
   - **Test A – Strikte Core-2-Duo-Emulation (`-cpu core2duo`, TCG ohne KVM):**
     Startet `qemu-system-x86_64 -machine q35 -cpu core2duo -m 512M` mit OVMF und `target/ferrumos.img`. Verifiziert Ende-zu-Ende:
     - `BOOTX64.EFI` startet ohne `.Lno_avx`-Freeze und ohne `#UD`,
     - erkennt `!cpu_supports_avx()` → wählt automatisch `HardwareTarget::A1181` (`kernel.a1181`), überspringt Audio,
     - schreibt `A1181-...-boot.log` und bootet `kernel.a1181` bis in die interaktive Forge-Glass-Konsole (`[MM] ... SLUB=PASS`, Screen-Dump via Monitor).
   - **Test B – KVM-Regressionstest (`-enable-kvm -cpu host`):**
     Verifiziert, dass der Standard-Bootpfad (`HardwareTarget::A1278` → `kernel.a1278` inkl. AVX und Intel-HDA-Audio) unverändert fehlerfrei läuft.

### Manuelle Verifikation auf dem echten `MacBook5,2`

1. Aktualisieren des separaten `FERRUMOS`-USB-Sticks über:
   ```bash
   ./scripts/update-usb-efi.sh /dev/sdX1
   ```
2. Einstecken in das **MacBook A1181 (`MacBook5,2`)** und Einschalten mit gedrückter `Option` (`Alt`)-Taste → Auswählen des FerrumOS-Boot-Icons (es erscheint nur **ein** Icon).
3. Prüfen:
   - Prozeduraler Bootscreen (`ϜerrumΩΣ`) erscheint auf dem `1280×800`-Display ohne Grafikversatz/Stride-Verzerrung.
   - Nahtloser Übergang in den 64-Bit-Kernel (`kernel.a1181`) und Einblenden der „Forge Glass“-Konsole inkl. Live-Telemetrie-Footer.
   - Anschließend Auslesen des auf dem Stick abgelegten `A1181-<YYYYMMDD-HHMMSS>-boot.log` zur Kontrolle von `Loader`, EFI-Revision, GOP/UGA-Parametern, MTRR-Status und `splash_init_ms`/`tick_60`.
