//! PRM-Register-Offsets für Intel Gen7 (Ivy Bridge, `GTTMMADR`).

/// Kollisionsfreier GGTT-Startoffset ab 64 MiB.
pub const GGTT_SAFE_BASE_OFFSET: u64 = 0x0400_0000;

/// Multi-Threaded Forcewake (`FORCEWAKE_MT`).
pub const FORCEWAKE_MT: u32 = 0x00A188;
/// `ECOBUS` (Presence-/Forcewake-Prüfung).
pub const ECOBUS: u32 = 0x00A180;
/// Forcewake Acknowledge.
pub const FORCEWAKE_ACK_HSW: u32 = 0x130044;

/// Render Command Streamer (`RCS`) Ring-Register.
pub const RCS_RING_TAIL: u32 = 0x02030;
pub const RCS_RING_HEAD: u32 = 0x02034;
pub const RCS_RING_START: u32 = 0x02038;
pub const RCS_RING_CTL: u32 = 0x0203C;

/// Display Pipe A – Primary Plane (`DSPA*`).
pub const DSPACNTR: u32 = 0x70180;
pub const DSPALINOFF: u32 = 0x70184;
pub const DSPASTRIDE: u32 = 0x70188;
pub const DSPASURF: u32 = 0x7019C;

/// Display Pipe A – Sprite / Overlay Plane (`SPR*_A`).
pub const SPRCTL_A: u32 = 0x70280;
pub const SPRLINOFF_A: u32 = 0x70284;
pub const SPRSTRIDE_A: u32 = 0x70288;
pub const SPRPOS_A: u32 = 0x7028C;
pub const SPRSIZE_A: u32 = 0x70290;
pub const SPRKEYVAL_A: u32 = 0x70294;
pub const SPRKEYMSK_A: u32 = 0x70298;
pub const SPRSURF_A: u32 = 0x7029C;
pub const SPRKEYMAX_A: u32 = 0x702A0;

/// Display Pipe A – Cursor Plane (`CURA*`).
pub const CURACNTR: u32 = 0x70080;
pub const CURABASE: u32 = 0x70084;
pub const CURAPOS: u32 = 0x70088;

/// `SPRCTL_A` Enable-Bit (Bit 31).
pub const SPRITE_ENABLE: u32 = 1 << 31;
/// `SPRCTL_A` Source-Color-Keying-Bit (Bit 22).
pub const SPRITE_SOURCE_KEY: u32 = 1 << 22;
