//! Applet `date` (`date`, `tz`, `clock`): Zero-Syscall-`ClockPage` + optionale TZ/Geo/Solar-Meta.

use core::fmt::Write;

use ferrum_user_rt::clock::{unix_secs_to_ymd_hms, ClockPageReader};
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_CLOCK_PAGE, CAP_SYSINFO};
use ferrum_user_rt::uabi::OP_SYS_CLOCK_META;
use ferrum_user_rt::uabi_wire::ClockMetaWire;

use crate::common::{call_read_struct, fmt_hm_local, weekday_short_from_unix};

/// Applet `2 = "date"` (`date`, `tz`, `clock`): Zero-Syscall-`ClockPage` + optionale TZ/Geo/Solar-Meta.
#[no_mangle]
pub extern "C" fn applet_date() -> ! {
    let mut out = BufWriter::<512>::new();
    let Some(clk) = ClockPageReader::map_from_handle(CAP_CLOCK_PAGE) else {
        let _ = writeln!(out, "[RING3 date] failed to map ClockPage");
        let _ = out.flush_stdout();
        sys_exit(2)
    };
    let (mono_ns, wall_ns) = clk.read_now();
    let unix_secs = wall_ns / 1_000_000_000;
    let (y, m, d, hh, mm, ss) = unix_secs_to_ymd_hms(unix_secs);
    let up_ms = mono_ns / 1_000_000;

    let mut meta_buf = [0u8; ClockMetaWire::SIZE];
    let meta_ok = call_read_struct(CAP_SYSINFO, OP_SYS_CLOCK_META, &mut meta_buf, [0; 4]) == 0;
    if meta_ok {
        if let Some(meta) = ClockMetaWire::from_bytes(&meta_buf) {
            let loc_secs = unix_secs + (meta.utc_offset_minutes as i64) * 60;
            let (ly, lm, ld, lhh, lmm, lss) = unix_secs_to_ymd_hms(loc_secs);
            let sign = if meta.utc_offset_minutes < 0 {
                '-'
            } else {
                '+'
            };
            let abs_off = meta.utc_offset_minutes.unsigned_abs();
            let _ = writeln!(
                out,
                "UTC      : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} UTC (ClockPage up={}ms)",
                y,
                m,
                d,
                weekday_short_from_unix(unix_secs),
                hh,
                mm,
                ss,
                up_ms
            );
            let _ = writeln!(
                out,
                "Local    : {:04}-{:02}-{:02} {} {:02}:{:02}:{:02} {} (UTC{}{:02}:{:02}, DST={}, rule={})",
                ly,
                lm,
                ld,
                weekday_short_from_unix(loc_secs),
                lhh,
                lmm,
                lss,
                meta.tz_abbr_str(),
                sign,
                abs_off / 60,
                abs_off % 60,
                if meta.is_dst != 0 { "on" } else { "off" },
                meta.rule_label_str()
            );
            if meta.has_geo != 0 {
                let lat_ns = if meta.lat_centi_deg >= 0 { 'N' } else { 'S' };
                let lng_ew = if meta.lng_centi_deg >= 0 { 'E' } else { 'W' };
                let lat_a = meta.lat_centi_deg.unsigned_abs();
                let lng_a = meta.lng_centi_deg.unsigned_abs();
                let _ = writeln!(
                    out,
                    "Geo (H3) : {}.{:02}{}, {}.{:02}{} (raw={})",
                    lat_a / 100,
                    lat_a % 100,
                    lat_ns,
                    lng_a / 100,
                    lng_a % 100,
                    lng_ew,
                    meta.geo_raw_str()
                );
            } else {
                let _ = writeln!(out, "Geo (H3) : n/a -> UTC fallback");
            }
            match meta.solar_kind {
                1 => {
                    let (srh, srm) = fmt_hm_local(meta.sunrise_utc_min, meta.utc_offset_minutes);
                    let (ssh, ssm) = fmt_hm_local(meta.sunset_utc_min, meta.utc_offset_minutes);
                    let _ = writeln!(
                        out,
                        "Solar    : sunrise {:02}:{:02} {} ({:02}:{:02} UTC) | sunset {:02}:{:02} {} ({:02}:{:02} UTC) | mode={}",
                        srh,
                        srm,
                        meta.tz_abbr_str(),
                        meta.sunrise_utc_min / 60,
                        meta.sunrise_utc_min % 60,
                        ssh,
                        ssm,
                        meta.tz_abbr_str(),
                        meta.sunset_utc_min / 60,
                        meta.sunset_utc_min % 60,
                        meta.light_mode_str()
                    );
                }
                2 => {
                    let _ = writeln!(
                        out,
                        "Solar    : polar day (noon={:02}:{:02} UTC) | mode={}",
                        meta.solar_noon_utc_min / 60,
                        meta.solar_noon_utc_min % 60,
                        meta.light_mode_str()
                    );
                }
                3 => {
                    let _ = writeln!(
                        out,
                        "Solar    : polar night | mode={}",
                        meta.light_mode_str()
                    );
                }
                _ => {
                    let _ = writeln!(
                        out,
                        "Solar    : fallback 06:00-18:00 UTC | mode={}",
                        meta.light_mode_str()
                    );
                }
            }
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }

    let _ = writeln!(
        out,
        "[RING3 date] {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC (uptime={}ms, zero-syscall ClockPage)",
        y, m, d, hh, mm, ss, up_ms
    );
    let _ = out.flush_stdout();
    sys_exit(0)
}
