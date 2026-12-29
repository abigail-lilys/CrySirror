// SPDX-License-Identifier: MPL-2.0
//! Windows FILETIME counts 100 ns ticks since January 1601. Guest local
//! time uses UTC, matching the zero bias reported to the same process.
use chrono::{Datelike, NaiveDate, Timelike};
use std::time::{SystemTime, UNIX_EPOCH};

const EPOCH: u64 = 116_444_736_000_000_000;
const SECOND: u64 = 10_000_000;

pub(crate) fn filetime() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => EPOCH.saturating_add((d.as_nanos() / 100) as u64),
        Err(e) => EPOCH.saturating_sub((e.duration().as_nanos() / 100) as u64),
    }
}

pub(super) fn from_system_time(bytes: &[u8]) -> Option<u64> {
    let mut words = bytes
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]));
    let year = words.next()?;
    if !(1601..=30827).contains(&year) {
        return None;
    }
    let month = words.next()?;
    words.next()?; // DayOfWeek is ignored on input.
    let date = NaiveDate::from_ymd_opt(year.into(), month.into(), words.next()?.into())?;
    let time = date.and_hms_milli_opt(
        words.next()?.into(),
        words.next()?.into(),
        words.next()?.into(),
        words.next()?.into(),
    )?;
    // Chrono can encode a leap second as 1000..1999 milliseconds.
    if time.nanosecond() >= 1_000_000_000 {
        return None;
    }
    let ticks = (time.and_utc().timestamp() + (EPOCH / SECOND) as i64) as u64 * SECOND;
    Some(ticks + u64::from(time.nanosecond()) / 100)
}

pub(super) fn to_system_time(ticks: u64) -> Option<[u8; 16]> {
    if ticks > i64::MAX as u64 {
        return None;
    }
    let seconds = (ticks / SECOND) as i64 - (EPOCH / SECOND) as i64;
    let dt = chrono::DateTime::from_timestamp(seconds, (ticks % SECOND) as u32 * 100)?;
    let fields = [
        dt.year() as u16,
        dt.month() as u16,
        dt.weekday().num_days_from_sunday() as u16,
        dt.day() as u16,
        dt.hour() as u16,
        dt.minute() as u16,
        dt.second() as u16,
        dt.timestamp_subsec_millis() as u16,
    ];
    let mut output = [0; 16];
    for (slot, word) in output.chunks_exact_mut(2).zip(fields) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
    Some(output)
}
