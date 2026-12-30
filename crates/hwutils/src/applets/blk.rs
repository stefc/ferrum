//! Applet `blk`: `read`, `unlock-test` und `test-write` (unter Kernel-`WriteProtectPolicy`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;
use ferrum_user_rt::uabi::{OP_HW_BLK_CTRL, OP_HW_BLK_READ};

use crate::common::stream_hw_text_with_spec;

/// Applet `5 = "blk"`: `read`, `unlock-test` und `test-write` (unter Kernel-`WriteProtectPolicy`).
#[no_mangle]
pub extern "C" fn applet_blk() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut parts = args.args().split_whitespace();
    let sub = parts.next().unwrap_or("");
    match sub {
        "read" => {
            if let (Some(spec), Some(lba_s)) = (parts.next(), parts.next()) {
                if let Ok(lba) = lba_s.parse::<u64>() {
                    let cnt = parts
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(1)
                        .clamp(1, 8);
                    sys_exit(stream_hw_text_with_spec(
                        OP_HW_BLK_READ,
                        spec,
                        [lba, cnt],
                        2,
                    ))
                }
            }
        }
        "unlock-test" => {
            if let Some(spec) = parts.next() {
                sys_exit(stream_hw_text_with_spec(OP_HW_BLK_CTRL, spec, [0, 0], 2))
            }
        }
        "test-write" => {
            if let Some(spec) = parts.next() {
                let lba = parts
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                sys_exit(stream_hw_text_with_spec(OP_HW_BLK_CTRL, spec, [1, lba], 2))
            }
        }
        _ => {}
    }
    let mut out = BufWriter::<160>::new();
    let _ = writeln!(
        out,
        "[BLK] usage: blk read <dev> <lba> [cnt] | blk unlock-test <dev> | blk test-write <dev> [lba]"
    );
    let _ = out.flush_stdout();
    sys_exit(1)
}
