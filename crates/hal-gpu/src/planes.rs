//! 3-Plane-Display-Abstraktion (`Primary`, `SpriteOverlay`, `Cursor`) & PCI-Probe.
//!
//! Bildet die Hardware-Display-Pipe-A-Architektur der Intel HD Graphics 4000
//! (`8086:0166`, A1278 `MacBookPro9,2`) sowie die QEMU-Software-Parität ab:
//! - `Primary Plane` (`Z = 0`): Hintergrund-Welt (`DSPA*`)
//! - `Sprite/Overlay Plane` (`Z = 1`): Konsolenfenster mit Source Color Key (`SPRA*`)
//! - `Cursor Plane` (`Z = 2`): Premultiplied `ARGB8888`-Cursor bzw. 256×256-Fehler-Krabbe (`CURA*`)

use ferrum_common::PciConfigBus;

/// Standard-Source-Color-Key für transparente Bereiche auf der `SpriteOverlay Plane`.
/// Pixel mit diesem RGB-Wert (ohne Alpha) lassen die `Primary Plane` durchscheinen.
pub const SPRITE_DEFAULT_COLOR_KEY: u32 = 0x00FF_00FE;

/// Die drei Display-Planes einer Pipe in aufsteigender Z-Reihenfolge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayPlane {
    /// `Z = 0` (`DSPA*`): Hintergrund-Welt / Funken / PCB-Bahnen.
    Primary = 0,
    /// `Z = 1` (`SPRA*`): Schwebendes Terminal-Fenster (Color Key für Ecken).
    SpriteOverlay = 1,
    /// `Z = 2` (`CURA*`): Hardware-Cursor (`64×64`/`128×128`) bzw. Exception-Krabbe (`256×256`).
    Cursor = 2,
}

/// Optionale Einzelansicht für QEMU- und Diagnose-Checks (`gpu plane solo ...`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaneSoloMode {
    /// Alle aktivierten Planes regulär mischen (`Z=2 > Z=1 > Z=0`).
    All,
    /// Nur `Primary Plane` ausgeben.
    PrimaryOnly,
    /// Nur `SpriteOverlay Plane` ausgeben.
    SpriteOnly,
    /// Nur `Cursor Plane` ausgeben.
    CursorOnly,
}

/// Betriebsmodus der `Cursor Plane` (`CURACNTR` auf Intel Gen7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorMode {
    /// Ausgeschaltet (`0x00`).
    Disabled,
    /// Normalbetrieb Non-Retina: `64×64` Premultiplied `ARGB8888` (`0x27`).
    Argb64x64,
    /// Normalbetrieb Retina: `128×128` Premultiplied `ARGB8888` (`0x22`).
    Argb128x128,
    /// Exception-/Panic-Modus: `256×256` Premultiplied `ARGB8888` (`0x23`).
    Argb256x256,
}

impl CursorMode {
    /// Pixel-Kantenlänge der quadratischen Cursor-Surface.
    pub const fn size_px(self) -> usize {
        match self {
            Self::Disabled => 0,
            Self::Argb64x64 => 64,
            Self::Argb128x128 => 128,
            Self::Argb256x256 => 256,
        }
    }

    /// Passender `CURACNTR`-Registerwert für Intel Gen7 (Ivy Bridge).
    pub const fn gen7_curacntr(self) -> u32 {
        match self {
            Self::Disabled => 0x00,
            Self::Argb64x64 => 0x27,
            Self::Argb128x128 => 0x22,
            Self::Argb256x256 => 0x23,
        }
    }
}

/// Zustand der `SpriteOverlay Plane` (`Z = 1`, analog `SPR*_A`).
#[derive(Clone, Copy, Debug)]
pub struct SpritePlaneState {
    pub enabled: bool,
    pub pos_x: i32,
    pub pos_y: i32,
    pub width: usize,
    pub height: usize,
    /// Zeilen-Stride in **Bytes** (muss für Gen7 64-Byte-aligned sein).
    pub stride_bytes: usize,
    /// Startversatz in Bytes (genutzt für Top-Clipping via `SPRLINOFF_A`).
    pub lin_offset_bytes: usize,
    pub color_key_rgb: u32,
}

impl SpritePlaneState {
    pub const fn disabled() -> Self {
        Self {
            enabled: false,
            pos_x: 0,
            pos_y: 0,
            width: 0,
            height: 0,
            stride_bytes: 0,
            lin_offset_bytes: 0,
            color_key_rgb: SPRITE_DEFAULT_COLOR_KEY,
        }
    }
}

/// Zustand der `Cursor Plane` (`Z = 2`, analog `CURA*`).
#[derive(Clone, Copy, Debug)]
pub struct CursorPlaneState {
    pub mode: CursorMode,
    pub pos_x: i32,
    pub pos_y: i32,
}

impl CursorPlaneState {
    pub const fn disabled() -> Self {
        Self {
            mode: CursorMode::Disabled,
            pos_x: 0,
            pos_y: 0,
        }
    }
}

/// Gesamtzustand von Display Pipe A (Hardware & `SoftwareDisplayPipeA`).
#[derive(Clone, Copy, Debug)]
pub struct DisplayPipeState {
    pub screen_width: usize,
    pub screen_height: usize,
    pub primary_enabled: bool,
    pub sprite: SpritePlaneState,
    pub cursor: CursorPlaneState,
    pub solo_mode: PlaneSoloMode,
}

impl DisplayPipeState {
    pub const fn new(screen_width: usize, screen_height: usize) -> Self {
        Self {
            screen_width,
            screen_height,
            primary_enabled: true,
            sprite: SpritePlaneState::disabled(),
            cursor: CursorPlaneState::disabled(),
            solo_mode: PlaneSoloMode::All,
        }
    }

    /// Schaltet sofort in den 2-Plane-Exception-/Panic-Modus um:
    /// - `SPRCTL_A` komplett deaktiviert (`sprite.enabled = false`)
    /// - `Cursor Plane` auf `256×256` Premultiplied `ARGB8888` (`0x23`) exakt in
    ///   der Bildschirmmitte positioniert.
    pub fn enter_exception_mode(&mut self) {
        self.primary_enabled = true;
        self.sprite.enabled = false;
        self.cursor.mode = CursorMode::Argb256x256;
        self.cursor.pos_x = (self.screen_width as i32 - 256) / 2;
        self.cursor.pos_y = (self.screen_height as i32 - 256) / 2;
        self.solo_mode = PlaneSoloMode::All;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exception_mode_disables_sprite_and_centers_256_cursor() {
        let mut pipe = DisplayPipeState::new(1280, 800);
        pipe.sprite.enabled = true;
        pipe.cursor.mode = CursorMode::Argb64x64;

        pipe.enter_exception_mode();
        assert!(!pipe.sprite.enabled);
        assert_eq!(pipe.cursor.mode, CursorMode::Argb256x256);
        assert_eq!(pipe.cursor.mode.gen7_curacntr(), 0x23);
        assert_eq!(pipe.cursor.pos_x, (1280 - 256) / 2);
        assert_eq!(pipe.cursor.pos_y, (800 - 256) / 2);
    }
}

/// Erkannte Display-Adapter-Familie auf PCI `[00:02.0]` (bzw. Display-Klasse `0x03`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuAdapterKind {
    /// Apple A1278 (2012) / A1425: Intel HD Graphics 4000 (`8086:0166`, Gen7).
    IntelHd4000Gen7,
    /// Apple A1278 (2011): Intel HD Graphics 3000 (`8086:0126`, Gen6).
    IntelHd3000Gen6,
    /// Apple A1502 (2015): Intel Iris Graphics 6100 (`8086:162B`, Gen8).
    IntelIris6100Gen8,
    /// QEMU `bochs-display` / Standard-VGA (`1234:1111`).
    QemuBochsDisplay,
    /// QEMU `virtio-gpu` (`1AF4:1050`).
    VirtioGpu,
    /// Unbekannter Display-Controller.
    Unknown,
    /// Kein Display-Controller gefunden.
    None,
}

impl GpuAdapterKind {
    /// Kurzer Diagnosename für `COM1` und Telemetrie.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::IntelHd4000Gen7 => "Intel HD 4000 (Gen7)",
            Self::IntelHd3000Gen6 => "Intel HD 3000 (Gen6)",
            Self::IntelIris6100Gen8 => "Intel Iris 6100 (Gen8)",
            Self::QemuBochsDisplay => "QEMU bochs-display",
            Self::VirtioGpu => "QEMU virtio-gpu",
            Self::Unknown => "Unknown VGA/Display",
            Self::None => "None",
        }
    }
}

/// Ergebnis der PCI-Display-Erkennung.
#[derive(Clone, Copy, Debug)]
pub struct GpuProbeInfo {
    pub kind: GpuAdapterKind,
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub bar0: u64,
    pub bar2: u64,
}

impl GpuProbeInfo {
    pub const fn empty() -> Self {
        Self {
            kind: GpuAdapterKind::None,
            bus: 0,
            dev: 0,
            func: 0,
            vendor_id: 0,
            device_id: 0,
            bar0: 0,
            bar2: 0,
        }
    }
}

fn classify_adapter(vendor: u16, device: u16) -> GpuAdapterKind {
    match (vendor, device) {
        (0x8086, 0x0166) => GpuAdapterKind::IntelHd4000Gen7,
        (0x8086, 0x0126) => GpuAdapterKind::IntelHd3000Gen6,
        (0x8086, 0x162B) => GpuAdapterKind::IntelIris6100Gen8,
        (0x1234, 0x1111) => GpuAdapterKind::QemuBochsDisplay,
        (0x1AF4, 0x1050) => GpuAdapterKind::VirtioGpu,
        _ => GpuAdapterKind::Unknown,
    }
}

fn read_bar64(bus: &mut impl PciConfigBus, b: u8, d: u8, f: u8, offset: u8) -> u64 {
    let lo = bus.read_u32(b, d, f, offset);
    if lo == 0 || lo == u32::MAX {
        return 0;
    }
    // Memory-BAR prüfen (Bit 0 == 0) und ggf. 64-Bit-Typ (Bits 2:1 == 0b10).
    if (lo & 0x01) != 0 {
        return (lo & !0x03) as u64;
    }
    let is_64bit = ((lo >> 1) & 0x03) == 0x02;
    let base_lo = (lo & !0x0F) as u64;
    if is_64bit {
        let hi = bus.read_u32(b, d, f, offset + 4) as u64;
        (hi << 32) | base_lo
    } else {
        base_lo
    }
}

/// Durchsucht den PCI-Bus (zuerst `[00:02.0]`, dann Bus 0) nach einem bekannten
/// Display-Controller (`Class 0x03`).
pub fn probe_display_adapter(pci: &mut impl PciConfigBus) -> GpuProbeInfo {
    // Schneller Primär-Check auf [00:02.0] (Standard-Position auf MacBooks & QEMU).
    let id02 = pci.read_u32(0, 2, 0, 0x00);
    if id02 != 0 && id02 != u32::MAX {
        let vendor = (id02 & 0xFFFF) as u16;
        let device = (id02 >> 16) as u16;
        let class_rev = pci.read_u32(0, 2, 0, 0x08);
        let base_class = (class_rev >> 24) as u8;
        if base_class == 0x03 {
            return GpuProbeInfo {
                kind: classify_adapter(vendor, device),
                bus: 0,
                dev: 2,
                func: 0,
                vendor_id: vendor,
                device_id: device,
                bar0: read_bar64(pci, 0, 2, 0, 0x10),
                bar2: read_bar64(pci, 0, 2, 0, 0x18),
            };
        }
    }

    // Fallback: gesamten Bus 0 nach Class 0x03 durchsuchen.
    for dev in 0u8..32 {
        let id = pci.read_u32(0, dev, 0, 0x00);
        if id == 0 || id == u32::MAX {
            continue;
        }
        let class_rev = pci.read_u32(0, dev, 0, 0x08);
        let base_class = (class_rev >> 24) as u8;
        if base_class == 0x03 {
            let vendor = (id & 0xFFFF) as u16;
            let device = (id >> 16) as u16;
            return GpuProbeInfo {
                kind: classify_adapter(vendor, device),
                bus: 0,
                dev,
                func: 0,
                vendor_id: vendor,
                device_id: device,
                bar0: read_bar64(pci, 0, dev, 0, 0x10),
                bar2: read_bar64(pci, 0, dev, 0, 0x18),
            };
        }
    }

    GpuProbeInfo::empty()
}
