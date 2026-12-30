//! Gemeinsame HUD-RPC- und Formatier-Helfer für `hudutils`.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, LeaseDesc, CAP_HUD, LEASE_WRITE};
use ferrum_user_rt::uabi::OP_HUD_STATUS;
use ferrum_user_rt::uabi_wire::HudStatusWire;

pub use ferrum_hudutils::parse_hh_mm;

pub fn fetch_hud_status() -> Option<HudStatusWire> {
    let mut raw = [0u8; HudStatusWire::SIZE];
    let lease = [LeaseDesc {
        user_vaddr: raw.as_mut_ptr() as u64,
        len: raw.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_HUD, OP_HUD_STATUS, &lease, [0; 4]);
    if rep.status < 0 {
        return None;
    }
    HudStatusWire::from_bytes(&raw)
}

pub fn fmt_milli_2dp(milli: i16, out: &mut BufWriter<512>) {
    let neg = milli < 0;
    let abs = milli.unsigned_abs() as u32;
    let centi = (abs + 5) / 10;
    let whole = centi / 100;
    let frac = centi % 100;
    if neg {
        let _ = write!(out, "-");
    }
    let _ = write!(out, "{}.{:02}", whole, frac);
}
