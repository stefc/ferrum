//! Read/Write-getrennte EFI-NVRAM-Abstraktion für FerrumOS gemäß `docs/spec/NVRAM_SPEC.md` (v1.0).
//!
//! - **Default-Features (`ferrum-boot`):** rein lesend (`GetVariable`), nur `BootConfig`
//!   und `ChimeVolume`, kein `SetVariable`, kein `alloc`, kein `GeoPosition`.
//! - **Feature `write` (`ferrum-kernel`):** Schreibpfad mit 2-Stufen-Hysterese, Debounce
//!   und atomarer Read-Modify-Write-Prüfung.
//! - **Feature `geo` (`ferrum-kernel`):** `GeoPosition` (H3 Resolution 6 via `h3o`).

#![cfg_attr(not(test), no_std)]

pub mod backend;
pub mod boot_config;
pub mod boot_device;
#[cfg(feature = "geo")]
pub mod geo;
pub mod keyboard_layout;
pub mod volume;

#[cfg(feature = "geo")]
pub use backend::GeoReadResult;
#[cfg(feature = "write")]
pub use backend::{
    BootTimeCommitOutcome, EfiRuntimeNvramBackend, NvramKernelStore, NvramWriteBackend,
};
pub use backend::{EfiGetVariableReader, NvramEfiError, NvramReadBackend, NvramReader};
pub use boot_config::{
    boot_time_code, compute_boot_progress, decode_boot_time, decode_boot_time_ms, fmt_hex_u8_or_na,
    get_chime, round_up_5ms, Chime, BOOT_DEFAULT, CHIME_MASK, DEFAULT_FIRST_BOOT_EST_MS, LOG_STEPS,
    MAX_MS, MIN_MS, TIME_MASK, UPDATE_THRESHOLD,
};
#[cfg(feature = "write")]
pub use boot_config::{encode_boot_time, update_boot_time, with_chime};
pub use keyboard_layout::{KeyboardLayoutId, KEYBOARD_LAYOUT_DEFAULT};
pub use volume::{
    chime_muted, chime_volume, should_play, should_play_available_asset, volume_to_gain_q15,
    MUTE_MASK, VOLUME_DEFAULT, VOLUME_MASK,
};
#[cfg(feature = "write")]
pub use volume::{with_mute, with_volume, VolumeDebouncer};

/// Privater Vendor-GUID-Namespace (`a4197816-64ad-4d16-b3aa-c177894e8021`) als UEFI-Rohlayout.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EfiGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// Feste Vendor-GUID aus `docs/spec/NVRAM_SPEC.md` §1.
pub const FERRUM_CONFIG_GUID: EfiGuid = EfiGuid {
    data1: 0xA419_7816,
    data2: 0x64AD,
    data3: 0x4D16,
    data4: [0xB3, 0xAA, 0xC1, 0x77, 0x89, 0x4E, 0x80, 0x21],
};

/// Verpflichtende EFI-Variablenattribute: `NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS`.
pub const EFI_VAR_NV_BS_RT: u32 = 0x0000_0007;

/// UTF-16LE-Name der NVRAM-Variable `"BootConfig"` (1 Byte).
pub const VAR_BOOT_CONFIG_UTF16: [u16; 11] = [
    b'B' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'C' as u16,
    b'o' as u16,
    b'n' as u16,
    b'f' as u16,
    b'i' as u16,
    b'g' as u16,
    0,
];

/// UTF-16LE-Name der NVRAM-Variable `"KeyboardLayout"` (1 Byte).
pub const VAR_KEYBOARD_LAYOUT_UTF16: [u16; 15] = [
    b'K' as u16,
    b'e' as u16,
    b'y' as u16,
    b'b' as u16,
    b'o' as u16,
    b'a' as u16,
    b'r' as u16,
    b'd' as u16,
    b'L' as u16,
    b'a' as u16,
    b'y' as u16,
    b'o' as u16,
    b'u' as u16,
    b't' as u16,
    0,
];

/// UTF-16LE-Name der NVRAM-Variable `"ChimeVolume"` (1 Byte).
pub const VAR_CHIME_VOLUME_UTF16: [u16; 12] = [
    b'C' as u16,
    b'h' as u16,
    b'i' as u16,
    b'm' as u16,
    b'e' as u16,
    b'V' as u16,
    b'o' as u16,
    b'l' as u16,
    b'u' as u16,
    b'm' as u16,
    b'e' as u16,
    0,
];

/// UTF-16LE-Name der NVRAM-Variable `"GeoPosition"` (3 Bytes, Bootloader-Rohpreload + Kernel-`geo`).
pub const VAR_GEO_POSITION_UTF16: [u16; 12] = [
    b'G' as u16,
    b'e' as u16,
    b'o' as u16,
    b'P' as u16,
    b'o' as u16,
    b's' as u16,
    b'i' as u16,
    b't' as u16,
    b'i' as u16,
    b'o' as u16,
    b'n' as u16,
    0,
];
