//! Hardware-Abstraktion für Echtzeituhr (`CMOS RTC` in UTC) und astronomische
//! Sonnenaufgangs-/Sonnenuntergangs-Berechnung (`#![no_std]`).

#![cfg_attr(not(test), no_std)]

pub mod cmos;
pub mod solar;
pub mod tz;

pub use cmos::{
    calc_weekday, decode_rtc_datetime, decode_rtc_time, CmosRtc, FixedClock, RealtimeClock,
    UtcDateTime,
};
pub use solar::{compute_solar_day, format_hhmm_utc, SolarDayState, SolarRamCache};
pub use tz::{
    apply_utc_offset, days_in_month, format_hhmm_local, is_eu_dst, is_leap_year, is_us_dst,
    last_sunday_of_month, nth_sunday_of_month, resolve_local_time, DstRule, LocalDateTime,
};
