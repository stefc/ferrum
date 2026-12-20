//! Gemeinsame `no_std`-Typen für Bootloader und Kernel von FerrumOS.
//!
//! Enthält den ABI-stabilen `#[repr(C)]`-Vertrag für die Übergabe zwischen
//! UEFI-Bootloader (`ferrum-boot`, `x86_64-unknown-uefi`) und Kernel
//! (`ferrum-kernel`, `x86_64-unknown-none`) über `ExitBootServices()` hinweg.

#![cfg_attr(not(test), no_std)]

#[rustfmt::skip]
pub mod audio_dt;

/// Pixelformat eines linearen Framebuffers (UEFI GOP).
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
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferInfo {
    /// Physische Basisadresse des Framebuffers.
    pub base: u64,
    /// Gesamtgröße des Framebuffers in Bytes.
    pub size: usize,
    /// Sichtbare Breite in Pixeln.
    pub width: usize,
    /// Sichtbare Höhe in Pixeln.
    pub height: usize,
    /// Anzahl der Pixel pro Zeile (inkl. Padding).
    pub stride: usize,
    /// Anordnung der Farbkanäle.
    pub format: PixelFormat,
    /// Rote Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub red_mask: u32,
    /// Grüne Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub green_mask: u32,
    /// Blaue Kanalmaske (relevant bei `PixelFormat::Bitmask`).
    pub blue_mask: u32,
}

/// Gemeinsamer Zustand für die nahtlose, `RDTSC`-basierte Bootscreen-Animation
/// zwischen UEFI-Bootloader und späterem Kernel.
///
/// Durch `last_t` und rein deterministische Partikel-/Pulsfunktionen benötigt der
/// Kernel keine Partikel-Arrays im Shared State.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BootAnimState {
    /// Physische Adresse des vorgerenderten statischen Hintergrunds im RAM.
    pub backbuffer_addr: u64,
    /// Größe des RAM-Backbuffers in Bytes.
    pub backbuffer_bytes: usize,
    /// Physische Adresse des RAM-Scratch-Puffers für flackerfreies Text-Compositing.
    pub scratch_addr: u64,
    /// Größe des RAM-Scratch-Puffers in Bytes.
    pub scratch_bytes: usize,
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
    /// Erwartete Bootdauer in Millisekunden (aus NVRAM `"ferrum_boot_duration"`).
    pub expected_duration_ms: u64,
    /// Zeitstempel des zuletzt gezeichneten dynamischen Frames in Sekunden (`< 0.0` = keiner).
    pub last_t: f32,
    /// Ladebalken-Fortschritt (`0.0 ..= 1.0`).
    pub progress: f32,
    /// `true`, solange die Bootscreen-Animation aktiv ist (`false` nach Terminal-Switch).
    pub active: bool,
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

/// ABI-stabile Übergabestruktur vom UEFI-Bootloader an den Kernel (Sprint 3).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct BootInfo {
    /// GOP-Framebuffer (nur gültig, wenn `has_framebuffer == true`).
    pub framebuffer: FramebufferInfo,
    /// `true`, wenn ein gültiger GOP-Framebuffer übergeben wurde.
    pub has_framebuffer: bool,
    /// Gemeinsamer `RDTSC`- und Backbuffer-State für nahtlose Bootscreen-Animation.
    pub anim: BootAnimState,
    /// Physische Adresse der UEFI-Memory-Map (Sprint 3/4).
    pub memory_map_ptr: u64,
    /// Länge der UEFI-Memory-Map in Bytes (Sprint 3/4).
    pub memory_map_len: usize,
    /// Descriptor-Größe eines Eintrags in der UEFI-Memory-Map (Sprint 3/4).
    pub memory_map_desc_size: usize,
    /// Physische Adresse der ACPI-RSDP-Tabelle (`0` = nicht vorhanden, Sprint 5).
    pub rsdp_addr: u64,
    /// Erkanntes oder konfiguriertes Zielgerät.
    pub target: HardwareTarget,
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
}
