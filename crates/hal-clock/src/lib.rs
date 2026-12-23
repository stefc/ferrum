//! Hardware-Abstraktion für Echtzeituhr (`CMOS RTC` in UTC) und astronomische
//! Sonnenaufgangs-/Sonnenuntergangs-Berechnung (`#![no_std]`).

#![cfg_attr(not(test), no_std)]

pub mod cmos;
pub mod solar;

pub use cmos::{
    calc_weekday, decode_rtc_datetime, decode_rtc_time, CmosRtc, FixedClock, RealtimeClock,
    UtcDateTime,
};
pub use solar::{compute_solar_day, format_hhmm_utc, SolarDayState, SolarRamCache};
