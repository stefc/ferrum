//! Applet `echo`: `uutils`-konforme Textausgabe (`-n`, `-e`, `-E`, `--`) in Ring 3.

use ferrum_shellutils::{decode_echo_escapes, parse_echo_args};
use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::sys_exit;

/// Applet `11 = "echo"`: gibt Argumente mit optionaler Escape-Auswertung über `BufWriter` aus.
#[no_mangle]
pub extern "C" fn applet_echo() -> ! {
    let args = ExecArgsBuf::fetch();
    let raw = args.args();
    let opts = parse_echo_args(raw);
    let text = &raw[opts.text_start..];

    let mut out = BufWriter::<512>::new();
    let mut suppress_nl = opts.no_newline;

    if opts.interpret_escapes {
        if decode_echo_escapes(text, |b| {
            out.write_all_bytes(&[b]);
        }) {
            suppress_nl = true;
        }
    } else {
        out.write_all_bytes(text.as_bytes());
    }

    if !suppress_nl {
        out.write_all_bytes(b"\n");
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
