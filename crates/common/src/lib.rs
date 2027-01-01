//! Gemeinsame `no_std`-Typen für Bootloader und Kernel von FerrumOS.
//!
//! Enthält den ABI-stabilen `#[repr(C)]`-Vertrag für die Übergabe zwischen
//! UEFI-Bootloader (`ferrum-boot`, `x86_64-unknown-uefi`) und Kernel
//! (`ferrum-kernel`, `x86_64-unknown-none`) über `ExitBootServices()` hinweg.

#![cfg_attr(not(test), no_std)]

/// Anzahl der Git-Commits bis `HEAD` (aus `crates/common/build.rs`).
pub const FERRUM_GIT_HEIGHT: &str = env!("FERRUM_GIT_HEIGHT");
/// Kurzer Git-Commit-Hash (7 Zeichen, aus `crates/common/build.rs`).
pub const FERRUM_GIT_HASH: &str = env!("FERRUM_GIT_HASH");
/// Vollständige Anzeige-Version ohne `v`-Präfix (z. B. `0.4.21+6f3f795`).
pub const FERRUM_VERSION: &str = env!("FERRUM_VERSION");
/// Vollständige Anzeige-Version mit `v`-Präfix (z. B. `v0.4.21+6f3f795`).
pub const FERRUM_VERSION_LABEL: &str = concat!("v", env!("FERRUM_VERSION"));

#[rustfmt::skip]
pub mod audio_dt;
pub mod boot_mod;
pub mod drv_ipc;
pub mod ed25519;
pub mod elf_verify;
#[cfg(feature = "tier1")]
pub use ferrum_font as fgf;
#[cfg(feature = "font")]
pub mod font;
pub mod kimg;
pub mod pixel;
#[cfg(feature = "splash")]
pub mod splash;
pub mod synth;
pub use ferrum_uabi as uabi;
pub use ferrum_uabi::wire as uabi_wire;
pub mod uelf;

include!(concat!(env!("OUT_DIR"), "/kernel_signing_pubkey.rs"));

/// Sichere Ausgabe-Senke für zeigerfreie Grafik-Renderer (z. B. `splash`).
///
/// Implementierungen sind [`LinearFramebuffer`] (WC-VRAM via Non-Temporal-Stores)
/// sowie `RamSurfaceMut` (WB-RAM für Offscreen-Tests und Backbuffer).
pub trait FrameSink {
    /// Sichtbare Breite in Pixeln.
    fn width(&self) -> usize;

    /// Sichtbare Höhe in Pixeln.
    fn height(&self) -> usize;

    /// Pixelformat der Oberfläche.
    fn format(&self) -> PixelFormat;

    /// Effektive Farbkanalmasken (relevant für `PixelFormat::Bitmask`).
    fn color_masks(&self) -> pixel::ColorMasks;

    /// Schreibt einen gepackten 32-Bit-Pixel-Span an Position `(x, y)` (mit Clipping).
    fn write_span(&mut self, x: usize, y: usize, src: &[u32]);

    /// Füllt `len` Pixel ab `(x, y)` mit einem gepackten 32-Bit-Farbwert (mit Clipping).
    fn fill_span(&mut self, x: usize, y: usize, len: usize, packed_px: u32);

    /// Schließt ausstehende Schreibvorgänge (z. B. WC-`sfence`) sichtbar ab.
    fn flush(&mut self);
}

/// Typisiertes DMA-Allokationspaar aus CPU-virtueller und Geräte-physischer Adresse.
///
/// Trennt in Vorbereitung auf die Higher-Half-Migration (M11) und aktives VT-d (`A1502`)
/// strikt den CPU-Adressraum (`cpu_virt`) von der Hardware-/Bus-Master-Adresse (`dma_phys`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaAllocation {
    /// Im aktuellen CPU-Adressraum les-/schreibbare virtuelle Adresse.
    pub cpu_virt: usize,
    /// Für Hardware-Register/Deskriptoren (`BDL`, `QH`, `qTD`, `TRB`, `PRDT`, `SQ/CQ`) nutzbare Adresse.
    pub dma_phys: u64,
    /// Größe der Allokation in 4-KiB-Seiten.
    pub pages: usize,
}

/// Plattform-Abstraktion für den Hardware Abstraction Layer (`ferrum-hal`).
///
/// Ermöglicht denselben Treibercode im UEFI-Bootloader (`UefiHalPlatform`)
/// und im späteren Bare-Metal-Kernel (`KernelHalPlatform`).
pub trait HalPlatform {
    /// Blockiert mindestens `us` Mikrosekunden.
    fn stall_us(&mut self, us: u64);

    /// Alloziert `pages` 4-KiB-Seiten unterhalb von 4 GiB (geeignet für 32-Bit-DMA).
    fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64>;

    /// Alloziert `pages` beliebige 4-KiB-Seiten.
    fn alloc_pages(&mut self, pages: usize) -> Option<u64>;

    /// Gibt zuvor allozierte 4-KiB-Seiten wieder frei.
    fn free_pages(&mut self, phys: u64, pages: usize);

    /// Übersetzt eine physische RAM-Adresse in die zugreifbare virtuelle CPU-Adresse.
    ///
    /// In M10 (`KERNEL_PHYS_OFFSET = 0`) identisch mit `phys as usize`; in M11 liefert
    /// der Kernel hier `PHYS_MAP_OFFSET + phys` zurück.
    #[inline]
    fn phys_to_virt(&self, phys: u64) -> usize {
        phys as usize
    }

    /// Übersetzt eine physische MMIO-BAR-Adresse in die zugreifbare virtuelle CPU-Adresse.
    #[inline]
    fn mmio_virt(&self, phys: u64) -> usize {
        self.phys_to_virt(phys)
    }

    /// Optionaler PCI-Geräte-Kontext für IOMMU-/Bus-Master-konformes DMA-Mapping
    /// (z. B. über UEFI `EFI_PCI_IO_PROTOCOL`).
    fn set_dma_device(&mut self, _seg: u16, _bus: u8, _dev: u8, _func: u8) {}

    /// Alloziert einen DMA-Puffer und liefert `(cpu_addr, device_dma_addr)`.
    /// Standardmäßig wird auf `alloc_dma_pages` + [`HalPlatform::phys_to_virt`] zurückgefallen.
    fn alloc_dma_buffer(&mut self, pages: usize) -> Option<(u64, u64)> {
        let phys = self.alloc_dma_pages(pages)?;
        Some((self.phys_to_virt(phys) as u64, phys))
    }

    /// Alloziert eine typisierte [`DmaAllocation`] mit getrennten `cpu_virt` und `dma_phys`.
    fn alloc_dma_region(&mut self, pages: usize) -> Option<DmaAllocation> {
        let (cpu_addr, dma_phys) = self.alloc_dma_buffer(pages)?;
        Some(DmaAllocation {
            cpu_virt: cpu_addr as usize,
            dma_phys,
            pages,
        })
    }

    /// Gibt einen über [`HalPlatform::alloc_dma_buffer`] bezogenen Puffer frei.
    fn free_dma_buffer(&mut self, cpu_addr: u64, _dma_addr: u64, pages: usize) {
        self.free_pages(cpu_addr, pages);
    }

    /// Gibt eine über [`HalPlatform::alloc_dma_region`] bezogene Region frei.
    fn free_dma_region(&mut self, alloc: DmaAllocation) {
        self.free_dma_buffer(alloc.cpu_virt as u64, alloc.dma_phys, alloc.pages);
    }

    /// Gibt `true` zurück, wenn die letzte DMA-Allokation über ein explizites
    /// PCI-Bus-Master-Mapping (z. B. `EFI_PCI_IO_PROTOCOL`) erfolgte.
    fn dma_used_pci_io(&self) -> bool {
        false
    }

    /// Liest den aktuellen `RDTSC`-Zähler (oder `0`, falls nicht verfügbar).
    fn read_tsc(&self) -> u64;
}

/// Abstrakter Zugriff auf den PCI-Konfigurationsraum (z. B. x86-Ports `0xCF8`/`0xCFC`,
/// PCIe-ECAM über `MCFG` oder `MockPciBus` in Host-Unit-Tests).
pub trait PciConfigBus {
    /// Liest ein 4-Byte-aligned 32-Bit-Register aus dem PCI-Konfigurationsraum.
    fn read_u32(&self, bus: u8, dev: u8, func: u8, offset: u8) -> u32;

    /// Schreibt ein 4-Byte-aligned 32-Bit-Register in den PCI-Konfigurationsraum.
    fn write_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u8, val: u32);

    /// Liest aus dem PCIe Extended Config Space (`0..4096`, 4-Byte-aligned).
    /// Fällt ohne ECAM ab Offset `>= 256` auf `0xFFFF_FFFF` zurück.
    fn read_ext_u32(&self, bus: u8, dev: u8, func: u8, offset: u16) -> u32 {
        if offset < 256 {
            self.read_u32(bus, dev, func, offset as u8)
        } else {
            0xFFFF_FFFF
        }
    }

    /// Schreibt in den PCIe Extended Config Space (`0..4096`, 4-Byte-aligned).
    /// Ignoriert ohne ECAM Offsets `>= 256`.
    fn write_ext_u32(&mut self, bus: u8, dev: u8, func: u8, offset: u16, val: u32) {
        if offset < 256 {
            self.write_u32(bus, dev, func, offset as u8, val);
        }
    }
}

/// Minimale Audio-Quelle für den HAL-Ausgabestream (16-Bit signed PCM, interleaved).
pub trait PcmSource {
    /// Abtastrate in Hertz (z. B. `48_000`).
    fn sample_rate(&self) -> u32;

    /// Kanalzahl (z. B. `2` für Stereo).
    fn channels(&self) -> u16;

    /// Füllt `out` mit den nächsten interleaved 16-Bit-PCM-Samples.
    fn render_i16(&mut self, out: &mut [i16]);
}

/// Ausgewählte Audio-HAL-Strategie (ABI-stabil ohne Rust-`Option`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioStrategyKind {
    /// Keine passende Audio-Strategie aktiv.
    None = 0,
    /// Standard-Intel-HDA-Pfad (A1278, A1425, QEMU).
    IntelHda = 1,
    /// Spezialisierter Cirrus-Logic-Pfad (A1502 `CS4208` + LP-PCH-Quirks).
    Cirrus = 2,
    /// Spezialisierter Realtek-Pfad (A1181 `MacBook5,2` `MCP79` + `ALC885`/`ALC889A`).
    Realtek = 3,
}

/// Magische Signatur für [`BootInfo`] (`"FERRUMOS"` in Little-Endian).
pub const FERRUM_BOOT_MAGIC: u64 = 0x534F_4D55_5252_4546;

/// Aktuelle ABI-Version von [`BootInfo`].
///
/// **Regel:** Bei jeder Layout-Änderung an einem `#[repr(C)]`-Handoff-Struct
/// in `ferrum-common` diese Konstante erhöhen und die `offset_of!`/`size_of`-Tests
/// unten aktualisieren.
pub const FERRUM_BOOT_ABI_VERSION: u32 = 9;

/// Vom Bootloader übergebener Start- bzw. Fault-Test-Modus.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootMode {
    /// Regulärer grafischer Bootscreen (Standard).
    Graphics = 0,
    /// UEFI-Textkonsolen-Boot (`Esc`).
    Console = 1,
    /// Fault-Test: Breakpoint `#BP` (`F8` → blaue Krabbe).
    FaultTestBp = 2,
    /// Fault-Test: Rust `panic!` (`F9` → gelbe Krabbe).
    FaultTestPanic = 3,
    /// Fault-Test: Page Fault `#PF` (`Del`/`⌫` → rote Krabbe).
    FaultTestPf = 4,
}

/// Validierungsstatus einer vom Bootloader aus dem UEFI-NVRAM gelesenen Variable.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvramVarStatus {
    /// Variable nicht im NVRAM vorhanden (`EFI_NOT_FOUND`), In-Memory-Default aktiv.
    MissingDefault = 0,
    /// Variable gültig gelesen und validiert.
    Valid = 1,
    /// Variable vorhanden, aber falsche Byte-Länge oder ungültiger Inhalt.
    Malformed = 2,
    /// UEFI-Lesefehler oder `RuntimeServices` nicht verfügbar.
    ReadError = 3,
}

/// ABI-stabiler Handoff der vom Bootloader gelesenen NVRAM-Variablen
/// (`BootConfig`, `ChimeVolume`, sowie auf 32-Bit-EFI optional die 3 Rohbytes
/// von `GeoPosition`).
///
/// Auf 64-Bit-UEFI wird `GeoPosition` vom Bootloader bewusst **nicht** ausgelesen
/// (`geo_preloaded = 0`) und erst im Kernel direkt über `GetVariable` geladen.
#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NvramBootHandoff {
    /// Effektives `BootConfig`-Byte (Default `0x40`).
    pub boot_config: u8,
    /// Im NVRAM persistiertes `BootConfig`-Byte (`0x40` mit `BootTimeCode = 0`, falls nicht `Valid`).
    pub persisted_boot_config: u8,
    /// Effektives `ChimeVolume`-Byte (Default `0x40`).
    pub chime_volume: u8,
    /// Status von `BootConfig`.
    pub boot_config_status: NvramVarStatus,
    /// Status von `ChimeVolume`.
    pub chime_volume_status: NvramVarStatus,
    /// Vom 32-Bit-Bootloader vorab gelesener Status für `GeoPosition`
    /// (`MissingDefault` + `geo_preloaded = 0`, wenn der 64-Bit-Kernel selbst liest).
    pub geo_status: NvramVarStatus,
    /// `1`, wenn `geo_raw`/`geo_status` bereits vom 32-Bit-Bootloader befüllt wurden.
    pub geo_preloaded: u8,
    /// Explizites Alignment-Padding.
    pub _pad: u8,
    /// Rohe 3 Bytes von `GeoPosition` (ohne H3-Dekodierung im Bootloader).
    pub geo_raw: [u8; 3],
    /// Persistierte Keyboard-Layout-ID (`0x00` = `AutoDe`, vgl. `NVRAM_SPEC.md` v1.2).
    pub keyboard_layout: u8,
    /// Status von `KeyboardLayout`.
    pub keyboard_layout_status: NvramVarStatus,
    /// Explizites End-Padding auf 16 Bytes.
    pub _pad2: [u8; 3],
}

impl NvramBootHandoff {
    /// Standard-In-Memory-Zustand ohne persistierte NVRAM-Werte.
    pub const fn defaults() -> Self {
        Self {
            boot_config: 0x40,
            persisted_boot_config: 0x40,
            chime_volume: 0x40,
            boot_config_status: NvramVarStatus::MissingDefault,
            chime_volume_status: NvramVarStatus::MissingDefault,
            geo_status: NvramVarStatus::MissingDefault,
            geo_preloaded: 0,
            _pad: 0,
            geo_raw: [0xFF, 0xFF, 0xFF],
            keyboard_layout: 0x00,
            keyboard_layout_status: NvramVarStatus::MissingDefault,
            _pad2: [0; 3],
        }
    }
}

/// ABI-stabiler Handoff-Zustand eines laufenden Audio-Ring-DMA-Streams
/// für die Übergabe zwischen Bootloader und Kernel über `ExitBootServices()`.
#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioHandoffState {
    /// Physische Basisadresse des Stream-Descriptors (`BAR0 + 0x80 + iss * 0x20`).
    pub sd_base: u64,
    /// Physische Basisadresse des zyklischen PCM-Ringpuffers.
    pub pcm_phys: u64,
    /// Physische Adresse des laufenden [`audio_dt::Song`]-Zustands (`0` = keiner).
    pub song_addr: u64,
    /// Physische `BAR0`-Basisadresse des HDA-PCI-Controllers.
    pub pci_bar0: u64,
    /// Größe des gesamten PCM-Ringpuffers in Bytes.
    pub ring_total_bytes: u64,
    /// Anzahl der Blöcke im Ringpuffer (typ. `4`).
    pub ring_blocks: u32,
    /// Nächster zu beschreibender Block-Index.
    pub write_block: u32,
    /// Nächster zu beschreibender Teilscheiben-Index innerhalb von `write_block`.
    pub write_slice: u32,
    /// Anzahl bereits vollständig initialisierter Blöcke.
    pub primed_blocks: u32,
    /// Anzahl bisher abgeschlossener Block-Nachfüllungen.
    pub refill_count: u64,
    /// Kalibrierte TSC-Frequenz in Hertz (`0` = unbekannt).
    pub tsc_hz: u64,
    /// Aktive Audio-HAL-Strategie.
    pub strategy: AudioStrategyKind,
    /// Q15-Lautstärkefaktor (`0..=32768`, `32768` = 1.0) aus NVRAM `ChimeVolume`.
    pub volume_q15: u16,
    /// Explizites Padding für stabiles `#[repr(C)]`-Layout.
    pub _pad: u16,
    /// PCI-Bus des HDA-Controllers.
    pub pci_bus: u8,
    /// PCI-Device des HDA-Controllers.
    pub pci_dev: u8,
    /// PCI-Function des HDA-Controllers.
    pub pci_func: u8,
    /// `true`, wenn der DMA-Stream beim Handoff aktiv läuft.
    pub active: bool,
    /// Explizites End-Padding auf ein Vielfaches von 8 Bytes.
    pub _pad_end: [u8; 4],
}

impl AudioHandoffState {
    /// Leerer, inaktiver Handoff-Zustand.
    pub const fn empty() -> Self {
        Self {
            sd_base: 0,
            pcm_phys: 0,
            song_addr: 0,
            pci_bar0: 0,
            ring_total_bytes: 0,
            ring_blocks: 0,
            write_block: 0,
            write_slice: 0,
            primed_blocks: 0,
            refill_count: 0,
            tsc_hz: 0,
            strategy: AudioStrategyKind::None,
            volume_q15: 32_768,
            _pad: 0,
            pci_bus: 0,
            pci_dev: 0,
            pci_func: 0,
            active: false,
            _pad_end: [0; 4],
        }
    }
}

/// Pixelformat eines linearen Framebuffers (UEFI GOP / UGA).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Rot, Grün, Blau (typisch 32 Bit mit Padding-Byte).
    Rgb,
    /// Blau, Grün, Rot (typisch auf vielen UEFI-Systemen).
    Bgr,
    /// Bitmasken-basiertes Format.
    Bitmask,
}

/// Beschreibung des vom Bootloader übergebenen Framebuffers (Sprint 2 / Sprint 3).
#[repr(C, align(8))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferInfo {
    /// Physische Basisadresse des Framebuffers.
    pub base: u64,
    /// Gesamtgröße des Framebuffers in Bytes.
    pub size: u64,
    /// Sichtbare Breite in Pixeln.
    pub width: u32,
    /// Sichtbare Höhe in Pixeln.
    pub height: u32,
    /// Anzahl der Pixel pro Zeile (inkl. Padding).
    pub stride: u32,
    /// Anordnung der Farbkanäle.
    pub format: PixelFormat,
    /// Rote Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub red_mask: u32,
    /// Grüne Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub green_mask: u32,
    /// Blaue Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub blue_mask: u32,
    /// Explizites End-Padding auf 48 Bytes.
    pub _pad: u32,
}

/// Gemeinsamer Zustand für die nahtlose, `RDTSC`-basierte Bootscreen-Animation
/// zwischen UEFI-Bootloader und späterem Kernel.
///
/// Durch `last_t` und rein deterministische Partikel-/Pulsfunktionen benötigt der
/// Kernel keine Partikel-Arrays im Shared State.
#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct BootAnimState {
    /// Physische Adresse des vorgerenderten statischen Hintergrunds im RAM.
    pub backbuffer_addr: u64,
    /// Größe des RAM-Backbuffers in Bytes.
    pub backbuffer_bytes: u64,
    /// Physische Adresse des RAM-Scratch-Puffers für flackerfreies Text-Compositing.
    pub scratch_addr: u64,
    /// Größe des RAM-Scratch-Puffers in Bytes.
    pub scratch_bytes: u64,
    /// Physische Adresse des vorgerenderten Zahnrad-RGBA-Sprites (Parallax hinten).
    pub logo_gear_addr: u64,
    /// Physische Adresse des vorgerenderten Krabben-RGBA-Sprites (Parallax vorne).
    pub logo_crab_addr: u64,
    /// Breite eines Logo-Sprites in Pixeln.
    pub logo_sprite_w: u32,
    /// Höhe eines Logo-Sprites in Pixeln.
    pub logo_sprite_h: u32,
    /// Referenz-TSC-Wert für `t = 0.0` Sekunden.
    pub boot_start_tsc: u64,
    /// Kalibrierte TSC-Frequenz in Hertz (`0` = nicht kalibriert).
    pub tsc_hz: u64,
    /// Erwartete Gesamtbootdauer in Millisekunden (aus NVRAM `"BootConfig"` bzw. Erstboot-Schätzwert).
    pub expected_duration_ms: u64,
    /// Zeitstempel des zuletzt gezeichneten dynamischen Frames in Sekunden (`< 0.0` = keiner).
    pub last_t: f32,
    /// Ladebalken-Fortschritt (`0.0 ..= 1.0`).
    pub progress: f32,
    /// `true`, solange die Bootscreen-Animation aktiv ist (`false` nach Terminal-Switch).
    pub active: bool,
    /// Explizites End-Padding auf 96 Bytes.
    pub _pad: [u8; 7],
}

impl BootAnimState {
    /// Leerer, inaktiver Zustand.
    pub const fn empty() -> Self {
        Self {
            backbuffer_addr: 0,
            backbuffer_bytes: 0,
            scratch_addr: 0,
            scratch_bytes: 0,
            logo_gear_addr: 0,
            logo_crab_addr: 0,
            logo_sprite_w: 0,
            logo_sprite_h: 0,
            boot_start_tsc: 0,
            tsc_hz: 0,
            expected_duration_ms: 10_000,
            last_t: -1.0,
            progress: 0.0,
            active: false,
            _pad: [0; 7],
        }
    }

    /// Gibt `true` zurück, wenn bereits mindestens ein dynamischer Frame gezeichnet wurde.
    #[inline]
    pub const fn has_prev_frame(&self) -> bool {
        self.last_t >= 0.0
    }

    /// Berechnet die vergangene Zeit in Sekunden über die gemeinsame `RDTSC`-Zeitbasis.
    #[inline]
    pub fn elapsed_s(&self, now_tsc: u64) -> f32 {
        if self.tsc_hz == 0 {
            return if self.last_t >= 0.0 { self.last_t } else { 0.0 };
        }
        let ticks = now_tsc.wrapping_sub(self.boot_start_tsc);
        (ticks as f64 / self.tsc_hz as f64) as f32
    }

    /// Berechnet die vergangene Zeit in Millisekunden über die gemeinsame `RDTSC`-Zeitbasis.
    #[inline]
    pub fn elapsed_ms(&self, now_tsc: u64) -> Option<u64> {
        if self.tsc_hz == 0 {
            return None;
        }
        let ticks = now_tsc.wrapping_sub(self.boot_start_tsc);
        Some(((ticks as u128).saturating_mul(1000) / self.tsc_hz as u128) as u64)
    }
}

/// Ziel-Hardware-Familie für spätere Multi-Target-Unterstützung.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTarget {
    /// Primäres Start-Target: MacBook Pro 13" Unibody (2011/2012, MacBookPro8,1 / 9,2).
    A1278,
    /// Geplant: MacBook Pro 13" Retina (Late 2012 / Early 2013).
    A1425,
    /// Geplant: MacBook Pro 13" Retina (Late 2013 – Early 2015).
    A1502,
    /// Geplant: MacBook Pro 13" Non-Touch Bar (2016/2017).
    A1708,
    /// Optional / experimentell: MacBook 13" Polycarbonate (2006–2009).
    A1181,
}

/// ABI-stabile Übergabestruktur vom UEFI-Bootloader an den Kernel (Sprint 3, Cross-Bitness 32/64).
#[repr(C, align(8))]
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    /// Magische Signatur ([`FERRUM_BOOT_MAGIC`]).
    pub magic: u64,
    /// ABI-Version ([`FERRUM_BOOT_ABI_VERSION`]).
    pub abi_version: u32,
    /// Größe dieser Struktur in Bytes (`size_of::<BootInfo>() as u32`).
    pub struct_size: u32,
    /// GOP-/UGA-Framebuffer (nur gültig, wenn `has_framebuffer == true`).
    pub framebuffer: FramebufferInfo,
    /// `true`, wenn ein gültiger linearer Framebuffer übergeben wurde.
    pub has_framebuffer: bool,
    /// Zeigerbreite des startenden UEFI-Bootloaders (`32` oder `64`).
    pub efi_pointer_width: u8,
    /// Explizites Padding auf 8-Byte-Grenze.
    pub _pad_fb: [u8; 6],
    /// Gemeinsamer `RDTSC`- und Backbuffer-State für nahtlose Bootscreen-Animation.
    pub anim: BootAnimState,
    /// Handoff-Zustand eines laufenden Audio-Ring-DMA-Streams.
    pub audio: AudioHandoffState,
    /// Physische Adresse der UEFI-Memory-Map (Sprint 3/4).
    pub memory_map_ptr: u64,
    /// Länge der UEFI-Memory-Map in Bytes (Sprint 3/4).
    pub memory_map_len: u64,
    /// Descriptor-Größe eines Eintrags in der UEFI-Memory-Map (Sprint 3/4).
    pub memory_map_desc_size: u64,
    /// Descriptor-Version der UEFI-Memory-Map.
    pub memory_map_desc_version: u32,
    /// Explizites Padding auf 8-Byte-Grenze.
    pub _pad_mmap: u32,
    /// Physische Adresse der ACPI-RSDP-Tabelle (`0` = nicht vorhanden, Sprint 5).
    pub rsdp_addr: u64,
    /// Physische Adresse der SMBIOS-2.x/3.x-Tabelle (`0` = nicht vorhanden).
    pub smbios_addr: u64,
    /// Niedrigste physische Ladeadresse des Kernels (inkl., 4-KiB-aligned, für M4 & `RIP`-Check).
    pub kernel_load_start: u64,
    /// Höchste physische Ladeadresse des Kernels (exkl., 4-KiB-aligned).
    pub kernel_load_end: u64,
    /// Physische Adresse von `EFI_RUNTIME_SERVICES` (`0` = nicht verfügbar, z. B. 32-Bit-EFI).
    pub runtime_services_addr: u64,
    /// Funktionszeiger auf `EFI_RUNTIME_SERVICES::GetVariable` (`0` = nicht verfügbar / 32-Bit-EFI).
    pub get_variable_addr: u64,
    /// Funktionszeiger auf `EFI_RUNTIME_SERVICES::SetVariable` (`0` = nicht verfügbar / 32-Bit-EFI).
    pub set_variable_addr: u64,
    /// Vom Bootloader gelesene NVRAM-Konfiguration (`BootConfig`, `ChimeVolume`, opt. `GeoPosition`).
    pub nvram: NvramBootHandoff,
    /// Erkanntes oder konfiguriertes Zielgerät.
    pub target: HardwareTarget,
    /// Vom Bootloader ermittelter Start- bzw. Fault-Test-Modus.
    pub boot_mode: BootMode,
    /// Physische Basisadresse der [`boot_mod::BootModuleTableHeader`]-Region (`0` = keine Module).
    pub boot_modules_addr: u64,
    /// Gesamtgröße der zusammenhängenden Boot-Modul-Region (Tabelle + ELF-Bytes) in Bytes (`0` = keine).
    pub boot_modules_bytes: u64,
    /// Kompakter `EFI_TIME`-Zeitstempel vom Bootloader (`[UX-12]` `#58`, ABI v9, `0` = unbekannt):
    /// `year[63..48] | month[47..40] | day[39..32] | hour[31..24] | minute[23..16] | second[15..8] | valid[7..0]`.
    pub boot_time_packed: u64,
    /// Pre-Handoff-Dauer des UEFI-Bootloaders in Millisekunden (`[UX-12]` `#58`, ABI v9).
    pub boot_pre_handoff_ms: u64,
}

// Harte Compile-Time-Garantie für bit-identisches Layout zwischen `i686` und `x86_64`.
const _: () = {
    assert!(core::mem::size_of::<NvramBootHandoff>() == 16);
    assert!(core::mem::size_of::<AudioHandoffState>() == 88);
    assert!(core::mem::size_of::<FramebufferInfo>() == 48);
    assert!(core::mem::size_of::<BootAnimState>() == 96);
    assert!(core::mem::size_of::<BootInfo>() == 400);

    assert!(core::mem::offset_of!(BootInfo, magic) == 0);
    assert!(core::mem::offset_of!(BootInfo, abi_version) == 8);
    assert!(core::mem::offset_of!(BootInfo, struct_size) == 12);
    assert!(core::mem::offset_of!(BootInfo, framebuffer) == 16);
    assert!(core::mem::offset_of!(BootInfo, has_framebuffer) == 64);
    assert!(core::mem::offset_of!(BootInfo, efi_pointer_width) == 65);
    assert!(core::mem::offset_of!(BootInfo, anim) == 72);
    assert!(core::mem::offset_of!(BootInfo, audio) == 168);
    assert!(core::mem::offset_of!(BootInfo, memory_map_ptr) == 256);
    assert!(core::mem::offset_of!(BootInfo, memory_map_len) == 264);
    assert!(core::mem::offset_of!(BootInfo, memory_map_desc_size) == 272);
    assert!(core::mem::offset_of!(BootInfo, memory_map_desc_version) == 280);
    assert!(core::mem::offset_of!(BootInfo, rsdp_addr) == 288);
    assert!(core::mem::offset_of!(BootInfo, smbios_addr) == 296);
    assert!(core::mem::offset_of!(BootInfo, kernel_load_start) == 304);
    assert!(core::mem::offset_of!(BootInfo, kernel_load_end) == 312);
    assert!(core::mem::offset_of!(BootInfo, runtime_services_addr) == 320);
    assert!(core::mem::offset_of!(BootInfo, get_variable_addr) == 328);
    assert!(core::mem::offset_of!(BootInfo, set_variable_addr) == 336);
    assert!(core::mem::offset_of!(BootInfo, nvram) == 344);
    assert!(core::mem::offset_of!(BootInfo, target) == 360);
    assert!(core::mem::offset_of!(BootInfo, boot_mode) == 364);
    assert!(core::mem::offset_of!(BootInfo, boot_modules_addr) == 368);
    assert!(core::mem::offset_of!(BootInfo, boot_modules_bytes) == 376);
    assert!(core::mem::offset_of!(BootInfo, boot_time_packed) == 384);
    assert!(core::mem::offset_of!(BootInfo, boot_pre_handoff_ms) == 392);
    assert!(core::mem::offset_of!(AudioHandoffState, volume_q15) == 76);
};

/// Kodiert einen `EFI_TIME`-Zeitstempel in `BootInfo::boot_time_packed` (`[UX-12]` `#58`).
#[inline]
pub const fn pack_boot_timestamp(
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
) -> u64 {
    ((year as u64) << 48)
        | ((month as u64) << 40)
        | ((day as u64) << 32)
        | ((hour as u64) << 24)
        | ((minute as u64) << 16)
        | ((second as u64) << 8)
        | 1u64
}

/// Dekodiert `BootInfo::boot_time_packed` in `(year, month, day, hour, minute, second)`.
#[inline]
pub const fn unpack_boot_timestamp(packed: u64) -> Option<(u16, u8, u8, u8, u8, u8)> {
    if (packed & 0xFF) == 0 {
        return None;
    }
    let year = ((packed >> 48) & 0xFFFF) as u16;
    let month = ((packed >> 40) & 0xFF) as u8;
    let day = ((packed >> 32) & 0xFF) as u8;
    let hour = ((packed >> 24) & 0xFF) as u8;
    let minute = ((packed >> 16) & 0xFF) as u8;
    let second = ((packed >> 8) & 0xFF) as u8;
    if year < 1970 || month == 0 || month > 12 || day == 0 || day > 31 {
        return None;
    }
    Some((year, month, day, hour, minute, second))
}

/// Formatiert `boot_time_packed` als 15-Byte-ASCII `"YYYYMMDD-HHMMSS"` (Fallback `"00000000-000000"`).
pub fn format_boot_timestamp_ascii(packed: u64, out: &mut [u8; 15]) -> &str {
    let (y, mo, d, h, mi, s) = unpack_boot_timestamp(packed).unwrap_or((0, 0, 0, 0, 0, 0));
    let d4 = |v: u16, dst: &mut [u8]| {
        dst[0] = b'0' + ((v / 1000) % 10) as u8;
        dst[1] = b'0' + ((v / 100) % 10) as u8;
        dst[2] = b'0' + ((v / 10) % 10) as u8;
        dst[3] = b'0' + (v % 10) as u8;
    };
    let d2 = |v: u8, dst: &mut [u8]| {
        dst[0] = b'0' + ((v / 10) % 10);
        dst[1] = b'0' + (v % 10);
    };
    d4(y, &mut out[0..4]);
    d2(mo, &mut out[4..6]);
    d2(d, &mut out[6..8]);
    out[8] = b'-';
    d2(h, &mut out[9..11]);
    d2(mi, &mut out[11..13]);
    d2(s, &mut out[13..15]);
    core::str::from_utf8(out).unwrap_or("00000000-000000")
}

impl BootInfo {
    /// Prüft Magic, ABI-Version und Strukturgröße auf Übereinstimmung zwischen
    /// Bootloader und Kernel.
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.magic == FERRUM_BOOT_MAGIC
            && self.abi_version == FERRUM_BOOT_ABI_VERSION
            && self.struct_size == core::mem::size_of::<Self>() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_framebuffer_metadata() {
        let fb = FramebufferInfo {
            base: 0xE000_0000,
            size: 1280 * 800 * 4,
            width: 1280,
            height: 800,
            stride: 1280,
            format: PixelFormat::Bgr,
            red_mask: 0x00FF_0000,
            green_mask: 0x0000_FF00,
            blue_mask: 0x0000_00FF,
            _pad: 0,
        };
        assert_eq!(fb.width, 1280);
        assert_eq!(fb.height, 800);
        assert_eq!(fb.format, PixelFormat::Bgr);
    }

    #[test]
    fn boot_anim_state_rdtsc_timebase() {
        let mut anim = BootAnimState::empty();
        assert!(!anim.has_prev_frame());
        assert_eq!(anim.elapsed_ms(12345), None);
        assert_eq!(anim.elapsed_s(12345), 0.0);

        anim.boot_start_tsc = 1_000_000;
        anim.tsc_hz = 2_000_000_000; // 2 GHz
        let t_half = anim.elapsed_s(1_000_000 + 1_000_000_000);
        assert!((t_half - 0.5).abs() < 1e-5);
        assert_eq!(anim.elapsed_ms(1_000_000 + 1_000_000_000), Some(500));

        // Wraparound-Verhalten prüfen.
        anim.boot_start_tsc = u64::MAX - 999;
        assert_eq!(anim.elapsed_ms(1_999_999_000), Some(1000));
        assert!(!anim.has_prev_frame());
        anim.last_t = t_half;
        assert!(anim.has_prev_frame());
    }

    #[test]
    fn boot_info_abi_validation() {
        let mut info = BootInfo {
            magic: FERRUM_BOOT_MAGIC,
            abi_version: FERRUM_BOOT_ABI_VERSION,
            struct_size: core::mem::size_of::<BootInfo>() as u32,
            framebuffer: FramebufferInfo {
                base: 0,
                size: 0,
                width: 0,
                height: 0,
                stride: 0,
                format: PixelFormat::Bgr,
                red_mask: 0,
                green_mask: 0,
                blue_mask: 0,
                _pad: 0,
            },
            has_framebuffer: false,
            efi_pointer_width: 64,
            _pad_fb: [0; 6],
            anim: BootAnimState::empty(),
            audio: AudioHandoffState::empty(),
            memory_map_ptr: 0,
            memory_map_len: 0,
            memory_map_desc_size: 0,
            memory_map_desc_version: 0,
            _pad_mmap: 0,
            rsdp_addr: 0,
            smbios_addr: 0,
            kernel_load_start: 0,
            kernel_load_end: 0,
            runtime_services_addr: 0,
            get_variable_addr: 0,
            set_variable_addr: 0,
            nvram: NvramBootHandoff::defaults(),
            target: HardwareTarget::A1278,
            boot_mode: BootMode::Graphics,
            boot_modules_addr: 0,
            boot_modules_bytes: 0,
            boot_time_packed: 0,
            boot_pre_handoff_ms: 0,
        };
        assert!(info.is_valid());
        assert_eq!(core::mem::size_of::<NvramBootHandoff>(), 16);
        assert_eq!(core::mem::size_of::<BootInfo>(), 400);
        assert_eq!(core::mem::offset_of!(BootInfo, magic), 0);
        assert_eq!(core::mem::offset_of!(BootInfo, abi_version), 8);
        assert_eq!(core::mem::offset_of!(BootInfo, struct_size), 12);
        assert_eq!(info.struct_size as usize, core::mem::size_of::<BootInfo>());
        assert_eq!(
            core::mem::offset_of!(BootInfo, nvram),
            core::mem::offset_of!(BootInfo, set_variable_addr) + 8
        );
        assert_eq!(
            core::mem::offset_of!(AudioHandoffState, volume_q15),
            core::mem::offset_of!(AudioHandoffState, strategy) + 4
        );
        info.magic ^= 1;
        assert!(!info.is_valid());
        info.magic = FERRUM_BOOT_MAGIC;
        info.abi_version += 1;
        assert!(!info.is_valid());
        info.abi_version = FERRUM_BOOT_ABI_VERSION;
        info.struct_size += 4;
        assert!(!info.is_valid());
    }

    #[test]
    fn boot_info_v9_preserves_400b_cross_bitness_layout() {
        assert_eq!(FERRUM_BOOT_ABI_VERSION, 9);
        assert_eq!(core::mem::size_of::<BootInfo>(), 400);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_modules_addr), 368);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_modules_bytes), 376);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_time_packed), 384);
        assert_eq!(core::mem::offset_of!(BootInfo, boot_pre_handoff_ms), 392);

        let packed = pack_boot_timestamp(2026, 12, 31, 10, 45, 59);
        let mut ts_buf = [0u8; 15];
        assert_eq!(
            format_boot_timestamp_ascii(packed, &mut ts_buf),
            "20261231-104559"
        );
        assert_eq!(
            format_boot_timestamp_ascii(0, &mut ts_buf),
            "00000000-000000"
        );

        assert_eq!(core::mem::size_of::<boot_mod::BootModuleTableHeader>(), 40);
        assert_eq!(core::mem::size_of::<boot_mod::BootModuleDesc>(), 40);
        assert_eq!(
            core::mem::offset_of!(boot_mod::BootModuleDesc, data_phys),
            24
        );
        assert_eq!(
            core::mem::offset_of!(boot_mod::BootModuleDesc, data_len),
            32
        );
        assert_eq!(core::mem::offset_of!(boot_mod::BootModuleDesc, flags), 36);

        let desc = boot_mod::BootModuleDesc::from_name(
            "usb-drv.elf",
            0x0012_3000,
            40_960,
            boot_mod::BOOT_MOD_FLAG_DRIVER,
        );
        let hdr = boot_mod::BootModuleTableHeader {
            magic: boot_mod::BOOT_MODULE_MAGIC,
            version: boot_mod::BOOT_MODULE_VERSION,
            count: 1,
            total_bytes: 4096 + 40_960,
            boot_part_guid: [0x11; 16],
            boot_part_start_lba: 2048,
        };
        assert_eq!(desc.name_str(), "usb-drv.elf");
        assert_eq!(desc.data_phys, 0x0012_3000);
        assert_eq!(desc.data_len, 40_960);
        assert_eq!(desc.flags, boot_mod::BOOT_MOD_FLAG_DRIVER);
        assert!(hdr.is_valid());
        assert!(hdr.has_boot_part_guid());
    }
}
