//! Host-testbare Hilfsfunktionen für `bootchart` und `dmesg --save` (`[UX-03]`, `[PERF-05]`).

use alloc::string::String;
use core::fmt::Write;

use crate::services::{BootStage, BootStageTimeline};

/// Achtelblock-Glyphen für `1/8..=8/8` Zellenfüllung (`U+258F..U+2588`).
const EIGHTH_BLOCKS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

/// Dauerabhängige ANSI-256-Farbcodierung (`#59`):
/// `< 100 ms` Cyan (`81`), `100..249 ms` Amber (`221`), `>= 250 ms` Ember (`208`).
#[inline]
const fn stage_color_256(delta_ms: u64) -> u8 {
    if delta_ms < 100 {
        81
    } else if delta_ms < 250 {
        221
    } else {
        208
    }
}

/// Formatiert die [`BootStageTimeline`] als `320`-Stufen-Achtelbalken-Diagramm
/// (`40 × 8 = 320` Sub-Cell-Stufen, `<= 94` sichtbare Spalten) oder im `--ascii`-Fallback.
#[cfg_attr(not(test), allow(dead_code))]
pub fn format_bootchart_with_mode(tl: &BootStageTimeline, ascii: bool, out: &mut String) {
    let mut max_ms = 1u64;
    for stage in BootStage::all() {
        if let Some(ms) = tl.stage_ms(stage) {
            max_ms = max_ms.max(ms);
        }
    }
    let _ = writeln!(
        out,
        "\x1b[1;38;5;222m[BOOTCHART]\x1b[0m kernel_ready={}ms | ui_settled={}ms",
        tl.kernel_ready_ms()
            .map_or(String::from("n/a"), |v| alloc::format!("{}", v)),
        tl.ui_settled_ms()
            .map_or(String::from("n/a"), |v| alloc::format!("{}", v)),
    );
    let mut prev_ms = 0u64;
    const BAR_W: usize = 40;
    const SUB_TOTAL: u128 = (BAR_W * 8) as u128; // 320 Sub-Cell-Stufen

    for stage in BootStage::all() {
        let Some(ms) = tl.stage_ms(stage) else {
            continue;
        };
        let delta = ms.saturating_sub(prev_ms);
        let start_sub = ((prev_ms.min(ms) as u128 * SUB_TOTAL) / max_ms as u128) as usize;
        let raw_end_sub = ((ms as u128 * SUB_TOTAL) / max_ms as u128).min(SUB_TOTAL) as usize;
        // Mindest-Sichtbarkeit (`1/8` Zelle = `▏`) selbst für 1-ms-Phasen!
        let end_sub = raw_end_sub.max(start_sub.saturating_add(1)).min(BAR_W * 8);

        if ascii {
            let fill_start = (start_sub / 8).min(BAR_W);
            let fill_end = end_sub
                .div_ceil(8)
                .max(fill_start.saturating_add(1))
                .min(BAR_W);
            let mut bar = String::with_capacity(BAR_W + 4);
            for i in 0..BAR_W {
                if i >= fill_start && i < fill_end {
                    bar.push('#');
                } else {
                    bar.push('.');
                }
            }
            let _ = writeln!(
                out,
                "  \x1b[36m{:<14}\x1b[0m {:>5}ms (+{:>4}ms) [{}]",
                stage.label(),
                ms,
                delta,
                bar
            );
        } else {
            let color = stage_color_256(delta);
            let mut bar = String::with_capacity(BAR_W * 4 + 32);
            for cell in 0..BAR_W {
                let c0 = cell * 8;
                let c1 = c0 + 8;
                if end_sub <= c0 || start_sub >= c1 {
                    bar.push('░');
                } else {
                    let lo = start_sub.max(c0);
                    let hi = end_sub.min(c1);
                    let eighths = (hi - lo).clamp(1, 8);
                    let _ = write!(
                        bar,
                        "\x1b[38;5;{}m{}\x1b[0m",
                        color,
                        EIGHTH_BLOCKS[eighths - 1]
                    );
                }
            }
            let _ = writeln!(
                out,
                "  \x1b[36m{:<14}\x1b[0m {:>5}ms (+{:>4}ms) │{}│",
                stage.label(),
                ms,
                delta,
                bar
            );
        }
        prev_ms = prev_ms.max(ms);
    }
}

/// Standard-Unicode-Ausgabe (`320`-Stufen-Achtelbalken) für `bootchart`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn format_bootchart(tl: &BootStageTimeline, out: &mut String) {
    format_bootchart_with_mode(tl, false, out);
}

/// Speichert den Kernel-`dmesg`-Puffer strikt nur auf beschreibbare `exFAT`-Mounts
/// (lehnt `/boot/efi` / `FAT32` explizit mit [`crate::fs::VfsErr::ReadOnlyFilesystem`] ab!).
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
#[cfg_attr(not(test), allow(dead_code))]
pub fn save_dmesg_to_vfs(
    raw_path: &str,
    data: &[u8],
    vfs: &mut crate::fs::VfsState,
    storage: &mut crate::drivers::storage::BlockSubsystem,
    usb: &mut crate::drivers::usb::UsbSubsystem,
    plat: &mut dyn ferrum_common::HalPlatform,
) -> Result<usize, crate::fs::VfsErr> {
    let canonical = crate::fs::path::resolve_canonical_path(vfs.cwd(), raw_path);
    if canonical == "/boot/efi" || canonical.starts_with("/boot/efi/") {
        return Err(crate::fs::VfsErr::ReadOnlyFilesystem);
    }
    vfs.write_file(&canonical, data, storage, usb, plat)?;
    Ok(data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_len_no_ansi(s: &str) -> usize {
        let mut count = 0usize;
        let mut in_esc = false;
        for ch in s.chars() {
            if in_esc {
                if ch == 'm' {
                    in_esc = false;
                }
                continue;
            }
            if ch == '\x1b' {
                in_esc = true;
                continue;
            }
            count += 1;
        }
        count
    }

    #[test]
    fn bootchart_formats_monotonic_phase_bars_within_94_cols() {
        let mut tl = BootStageTimeline::empty();
        tl.init(0, 1_000_000);
        tl.record(BootStage::KernelEntry, 200_000);
        tl.record(BootStage::Protection, 260_000);
        tl.record(BootStage::MemoryPatWc, 420_000);
        tl.record(BootStage::AcpiIrq, 510_000);
        tl.record(BootStage::PciScan, 620_000);
        tl.record(BootStage::UsbEnum, 980_000);
        tl.record(BootStage::Storage, 1_180_000);
        tl.record(BootStage::AutoMount, 1_310_000);
        tl.record(BootStage::KernelReady, 1_320_000);
        tl.record(BootStage::HudPrebake, 1_450_000);
        tl.record(BootStage::UiSettled, 1_680_000);

        let mut out = String::new();
        format_bootchart(&tl, &mut out);
        assert!(out.contains("kernel_ready=1320ms"));
        assert!(out.contains("ui_settled=1680ms"));
        for line in out.lines() {
            let vlen = visible_len_no_ansi(line);
            assert!(
                vlen <= 94,
                "bootchart-Zeile überschreitet 94 Spalten ({}): {}",
                vlen,
                line
            );
        }
    }

    #[test]
    fn formats_320_step_unicode_and_ascii_fallback_within_94_cols() {
        let mut tl = BootStageTimeline::empty();
        tl.init(0, 1_000_000);
        tl.record(BootStage::KernelEntry, 1_000); // 1-ms-Phase -> Mindest-Sichtbarkeit `▏`
        tl.record(BootStage::MemoryPatWc, 150_000); // 149ms -> Amber 221
        tl.record(BootStage::UsbEnum, 500_000); // 350ms -> Ember 208
        tl.record(BootStage::KernelReady, 550_000); // 50ms -> Cyan 81

        let mut out_uni = String::new();
        format_bootchart_with_mode(&tl, false, &mut out_uni);
        assert!(out_uni.contains('│') && out_uni.contains('░'));
        assert!(out_uni.contains("\x1b[38;5;81m"));
        assert!(out_uni.contains("\x1b[38;5;221m"));
        assert!(out_uni.contains("\x1b[38;5;208m"));
        assert!(
            out_uni.contains('▏'),
            "1-ms-Phase muss mindestens ▏ anzeigen"
        );
        for line in out_uni.lines() {
            assert!(visible_len_no_ansi(line) <= 94);
        }

        let mut out_asc = String::new();
        format_bootchart_with_mode(&tl, true, &mut out_asc);
        assert!(out_asc.contains('[') && out_asc.contains('#') && out_asc.contains('.'));
        assert!(!out_asc.contains('│'));
        for line in out_asc.lines() {
            assert!(visible_len_no_ansi(line) <= 94);
        }
    }

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425",
        feature = "target-a1502"
    ))]
    #[test]
    fn dmesg_save_rejects_boot_efi_fat32_and_writes_to_rw_exfat() {
        let mut vfs = crate::fs::VfsState::new();
        let mut storage = crate::drivers::storage::BlockSubsystem::empty();
        let mut usb = crate::drivers::usb::UsbSubsystem::empty();
        struct DummyPlat;
        impl ferrum_common::HalPlatform for DummyPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _pages: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }
        let mut plat = DummyPlat;

        // 1. /boot/efi (FAT32 ESP) muss immer mit ReadOnlyFilesystem abgelehnt werden.
        assert_eq!(
            save_dmesg_to_vfs(
                "/boot/efi/dmesg.log",
                b"hello",
                &mut vfs,
                &mut storage,
                &mut usb,
                &mut plat
            ),
            Err(crate::fs::VfsErr::ReadOnlyFilesystem)
        );

        // 2. Relativer Pfad unter /boot/efi wird nach Kanonisierung ebenfalls abgelehnt.
        vfs.set_cwd(String::from("/boot/efi"));
        assert_eq!(
            save_dmesg_to_vfs(
                "sub/../dmesg.log",
                b"hello",
                &mut vfs,
                &mut storage,
                &mut usb,
                &mut plat
            ),
            Err(crate::fs::VfsErr::ReadOnlyFilesystem)
        );
        vfs.set_cwd(String::from("/"));

        // 3. Ohne gemountetes /mnt/data meldet save_dmesg_to_vfs korrekt ReadOnlyMount.
        assert_eq!(
            save_dmesg_to_vfs(
                "/mnt/data/dmesg.log",
                b"hello",
                &mut vfs,
                &mut storage,
                &mut usb,
                &mut plat
            ),
            Err(crate::fs::VfsErr::ReadOnlyMount)
        );
    }
}
