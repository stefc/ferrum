//! Headless-Offscreen-Integrationstest für `BootScreenRenderer` + `RamSurfaceMut` (0 `unsafe`).

use ferrum_common::pixel::ColorMasks;
use ferrum_common::splash::BootScreenRenderer;
use ferrum_common::{BootAnimState, PixelFormat};
use ferrum_hal_framebuf::RamSurfaceMut;

#[test]
fn headless_splash_renders_three_ticks_without_unsafe() {
    let w = 160usize;
    let h = 100usize;
    let px = w * h;
    let scratch_px = BootScreenRenderer::hero_scratch_pixels(w, h);
    let (_lw, _lh, logo_px) = BootScreenRenderer::logo_sprite_dims(h);

    let mut fb_buf = vec![0u32; px];
    let mut backbuffer = vec![0u32; px];
    let mut prev_buffer = vec![0u32; px];
    let mut hero_scratch = vec![0u32; scratch_px];
    let mut logo_gear = vec![0u32; logo_px];
    let mut logo_crab = vec![0u32; logo_px];

    let stages = [
        ("1. Init", "CPU"),
        ("2. Memory", "MM"),
        ("3. Audio", "HDA"),
        ("4. Splash", "GOP"),
        ("5. Kernel", "Boot"),
    ];

    let mut sink = RamSurfaceMut::new(
        &mut fb_buf,
        w,
        h,
        w,
        PixelFormat::Bgr,
        ColorMasks::DEFAULT_BGR,
    )
    .expect("valid RamSurfaceMut");

    let mut renderer = BootScreenRenderer::init_layered(
        &mut backbuffer,
        &mut prev_buffer,
        &mut hero_scratch,
        &mut logo_gear,
        &mut logo_crab,
        &mut sink,
        w,
        h,
        PixelFormat::Bgr,
        ColorMasks::DEFAULT_BGR,
        "v0.5.0-test",
        &stages,
        0.5,
        || {},
        || {},
    );

    let mut anim = BootAnimState::empty();
    anim.active = true;
    anim.boot_start_tsc = 0;
    anim.tsc_hz = 1_000_000_000;
    anim.progress = 0.25;

    for i in 1..=3u64 {
        anim.progress = (i as f32) * 0.25;
        renderer.tick(&mut sink, &mut anim, i * 50_000_000, "Booting", "Headless");
    }

    let non_zero = sink.pixels().iter().filter(|&&p| p != 0).count();
    assert!(
        non_zero > px / 2,
        "expected most pixels to be drawn, got {non_zero}/{px}"
    );
}
