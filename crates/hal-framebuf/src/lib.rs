//! Linearer 32-Bit-Framebuffer, Dual-ISA-WC-Streaming, RAM-Surface und MTRR-HAL (`#![no_std]`).
//!
//! Hardware-Invariante:
//! - Non-Temporal-Stores (`*_nt`) sind ausschließlich für `WC`-VRAM ([`LinearFramebuffer`])
//!   bestimmt; für normales Write-Back-RAM stehen [`RamSurfaceMut`] und `*_cached`-Helfer bereit.
//! - Kein SSE4.1, kein AVX2, kein FMA3. Auf `x86` (`BOOTIA32.EFI`) und `x86_64` ohne AVX
//!   (`kernel.a1181`) läuft der 128-Bit-SSE2-Streaming-Pfad (`movntdq`).

#![cfg_attr(not(test), no_std)]

pub mod mtrr;
pub mod surface;
pub mod transfer;

pub use ferrum_common::pixel::{pack_rgb, unpack_rgb, ColorMasks};
pub use mtrr::{inspect_framebuffer_caching, FramebufferCacheInfo, MtrrMemType};
pub use surface::{
    reconstruct_splash_buffers, reconstruct_splash_buffers_with_offset, LinearFramebuffer,
    RamSurfaceMut, SharedSplashBuffers,
};
pub use transfer::{
    blit_rect_nt, blit_span_nt, copy_rect_cached, copy_span_cached, fill_rect_cached, fill_rect_nt,
    fill_span_cached, fill_span_nt, flush_wc, set_runtime_avx,
};
