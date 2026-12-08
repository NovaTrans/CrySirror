// SPDX-License-Identifier: MPL-2.0
//! Windows UTC calendar and 100 ns FILETIME. Integer conversions avoid
//! floating-point loss for dates outside the nanosecond Unix timestamp range.
use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const COUNTS_PER_SECOND: u64 = 10_000_000;
const EPOCH_OFFSET: i64 = 11_644_473_600;

/// Both uptime APIs use the guest process creation instant. QPC ticks keep
/// advancing between Ruby callbacks, including while a script is polling.
pub struct Clock(Instant);

impl Default for Clock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock {
    pub fn counter(&self) -> u64 {
        let elapsed = self.0.elapsed();
        elapsed.as_secs().wrapping_mul(COUNTS_PER_SECOND) + u64::from(elapsed.subsec_nanos() / 100)
    }
}

pub fn now_file_time() -> Option<u64> {
    let epoch = UNIX_EPOCH.checked_sub(Duration::from_secs(EPOCH_OFFSET as u64))?;
    let elapsed = SystemTime::now().duration_since(epoch).ok()?;
    u64::try_from(elapsed.as_nanos() / 100).ok()
}

pub fn to_system_time(ticks: u64) -> Option<[u16; 8]> {
    if ticks > i64::MAX as u64 {
        return None;
    }
    let seconds = (ticks / COUNTS_PER_SECOND) as i64 - EPOCH_OFFSET;
    let nanos = ((ticks % COUNTS_PER_SECOND) * 100) as u32;
    let utc = DateTime::<Utc>::from_timestamp(seconds, nanos)?;
    Some([
        utc.year() as u16,
        utc.month() as u16,
        utc.weekday().num_days_from_sunday() as u16,
        utc.day() as u16,
        utc.hour() as u16,
        utc.minute() as u16,
        utc.second() as u16,
        (nanos / 1_000_000) as u16,
    ])
}

pub fn from_system_time(words: [u16; 8]) -> Option<u64> {
    let [year, month, _, day, hour, minute, second, millis] = words;
    if year < 1601 || millis >= 1000 {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(year.into(), month.into(), day.into())?;
    let timestamp = date
        .and_hms_opt(hour.into(), minute.into(), second.into())?
        .and_utc()
        .timestamp();
    let ticks = (timestamp + EPOCH_OFFSET)
        .checked_mul(COUNTS_PER_SECOND as i64)?
        .checked_add(i64::from(millis) * 10000)?;
    u64::try_from(ticks).ok()
}

/// Win32's FILETIME/local FILETIME pair applies the bias active *now*,
/// independently of historical daylight-saving rules on the input date.
pub fn current_utc_offset() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

pub fn shift_ticks(ticks: u64, seconds: i32) -> Option<u64> {
    let shifted = i64::try_from(ticks)
        .ok()?
        .checked_add(i64::from(seconds) * COUNTS_PER_SECOND as i64)?;
    u64::try_from(shifted).ok()
}

pub fn to_dos_time(ticks: u64) -> Option<(u16, u16)> {
    // Windows rounds towards the *next* FAT two-second boundary, carrying
    // through minutes, midnight and leap days.
    let interval = 2 * COUNTS_PER_SECOND;
    let rounded = ticks.div_ceil(interval).checked_mul(interval)?;
    let [year, month, _, day, hour, minute, second, _] = to_system_time(rounded)?;
    if !(1980..=2107).contains(&year) {
        return None;
    }
    Some((
        ((year - 1980) << 9) | (month << 5) | day,
        (hour << 11) | (minute << 5) | (second / 2),
    ))
}
