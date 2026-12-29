// SPDX-License-Identifier: MPL-2.0
//! Automation dates use a signed whole day and an absolute time fraction.
//! WSH exposes local wall time independently of KAG's simulation clock.
use super::*;
use chrono::{Datelike, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};
fn epoch() -> NaiveDate {
    NaiveDate::from_ymd_opt(1899, 12, 30).unwrap()
}
const DAY: i64 = 86_400_000;
fn encode(t: NaiveDateTime) -> V {
    let d = (t.date() - epoch()).num_days();
    let frac = (t.time() - NaiveTime::MIN).num_milliseconds() as f64 / DAY as f64;
    V::Real(d as f64 + if d < 0 { -frac } else { frac })
}
fn valid(d: NaiveDateTime) -> bool {
    (100..=9999).contains(&d.year())
}
fn decode(v: &V) -> Option<NaiveDateTime> {
    if let V::String(s) = v {
        let s = s.trim();
        for fmt in ["%Y-%m-%d", "%Y/%m/%d", "%m/%d/%Y", "%m/%d/%y", "%d %b %Y"] {
            if let Ok(d) = NaiveDate::parse_from_str(s, fmt) {
                return Some(d.and_time(NaiveTime::MIN)).filter(|&d| valid(d));
            }
            for time in ["%H:%M:%S", "%H:%M", "%I:%M:%S %p", "%I:%M %p"] {
                if let Ok(d) = NaiveDateTime::parse_from_str(s, &format!("{fmt} {time}")) {
                    return Some(d).filter(|&d| valid(d));
                }
            }
        }
        for fmt in ["%H:%M:%S", "%H:%M", "%I:%M:%S %p", "%I:%M %p"] {
            if let Ok(t) = NaiveTime::parse_from_str(s, fmt) {
                return Some(epoch().and_time(t));
            }
        }
        return None;
    }
    if !matches!(v, V::Integer(_) | V::Real(_)) {
        return None;
    }
    let x = v.to_real().ok()?;
    if !(-658435.0..2958466.0).contains(&x) {
        return None;
    }
    let ms = x.trunc() as i64 * DAY + (x.fract().abs() * DAY as f64).round() as i64;
    epoch()
        .and_time(NaiveTime::MIN)
        .checked_add_signed(TimeDelta::milliseconds(ms))
        .filter(|&t| valid(t))
}
fn bad() -> TjsError {
    error("invalid date or interval")
}
pub(super) fn literal_date(s: &str) -> Result<V> {
    decode(&V::String(s.to_owned())).map(encode).ok_or_else(bad)
}
fn adjusted(t: NaiveDateTime, unit: &str, n: i64) -> Option<NaiveDateTime> {
    let mult = match unit {
        "yyyy" => 12,
        "q" => 3,
        "m" => 1,
        _ => {
            let seconds = match unit {
                "s" => 1,
                "n" => 60,
                "h" => 3600,
                "d" | "w" | "y" => 86400,
                "ww" => 604800,
                _ => return None,
            };
            return t.checked_add_signed(TimeDelta::try_seconds(n.checked_mul(seconds)?)?);
        }
    };
    let months = Months::new(u32::try_from(n.checked_mul(mult)?.unsigned_abs()).ok()?);
    if n < 0 {
        t.checked_sub_months(months)
    } else {
        t.checked_add_months(months)
    }
}
pub(super) fn builtin(k: &str, a: &[V]) -> Result<V> {
    use V::{Integer as I, String as S};
    let get = |i: usize| a.get(i).ok_or_else(TjsError::bad_param_count);
    let int = |i| get(i)?.to_integer();
    let date = |i| decode(get(i)?).ok_or_else(bad);
    let weekday = |t: NaiveDateTime, i: usize| -> Result<i64> {
        let first = a.get(i).map(V::to_integer).transpose()?.unwrap_or(1);
        if !(0..=7).contains(&first) {
            return Err(bad());
        }
        Ok((i64::from(t.weekday().num_days_from_sunday()) + 1 - first.max(1)).rem_euclid(7) + 1)
    };
    let idx = |t: NaiveDateTime, unit: &str| -> Result<i64> {
        let y = i64::from(t.year());
        let m = i64::from(t.month0());
        let d = (t.date() - epoch()).num_days();
        let h = d * 24 + i64::from(t.hour());
        let n = h * 60 + i64::from(t.minute());
        Ok(match unit {
            "yyyy" => y,
            "q" => y * 4 + m / 3,
            "m" => y * 12 + m,
            "d" | "y" => d,
            "ww" => (d - weekday(t, 3)? + 1).div_euclid(7),
            "h" => h,
            "n" => n,
            "s" => n * 60 + i64::from(t.second()),
            _ => return Err(bad()),
        })
    };
    Ok(match k {
        "isdate" => boolean(decode(get(0)?).is_some()),
        "now" => encode(Local::now().naive_local()),
        "timer" => V::Real(f64::from(Local::now().num_seconds_from_midnight())),
        "date" | "datevalue" => encode(
            if k == "date" {
                Local::now().date_naive()
            } else {
                date(0)?.date()
            }
            .and_time(NaiveTime::MIN),
        ),
        "time" | "timevalue" => encode(epoch().and_time(if k == "time" {
            Local::now().time()
        } else {
            date(0)?.time()
        })),
        "cdate" => encode(date(0)?),
        "timeserial" | "dateserial" => {
            let mut x = int(0)?;
            let y = int(1)?;
            let z = int(2)?;
            if ![x, y, z].into_iter().all(|v| i16::try_from(v).is_ok()) {
                return Err(bad());
            }
            let t = if k == "timeserial" {
                epoch().and_time(NaiveTime::MIN) + TimeDelta::seconds(x * 3600 + y * 60 + z)
            } else {
                if (0..100).contains(&x) {
                    x += if x < 30 { 2000 } else { 1900 }
                }
                let months = x * 12 + y - 1;
                NaiveDate::from_ymd_opt(
                    months.div_euclid(12) as i32,
                    months.rem_euclid(12) as u32 + 1,
                    1,
                )
                .ok_or_else(bad)?
                .and_time(NaiveTime::MIN)
                    + TimeDelta::days(z - 1)
            };
            if !valid(t) {
                return Err(bad());
            }
            encode(t)
        }
        "dateadd" => encode(
            adjusted(
                date(2)?,
                &get(0)?.to_tjs_string()?.to_ascii_lowercase(),
                get(1)?.to_real()?.round_ties_even() as i64,
            )
            .filter(|&t| valid(t))
            .ok_or_else(bad)?,
        ),
        "datediff" => {
            let unit = get(0)?.to_tjs_string()?.to_ascii_lowercase();
            let (start, end) = (date(1)?, date(2)?);
            I(if unit == "w" {
                (end.date() - start.date()).num_days() / 7
            } else {
                idx(end, &unit)? - idx(start, &unit)?
            })
        }
        "formatdatetime" => {
            let t = date(0)?;
            S(t.format(
                match a.get(1).map(V::to_integer).transpose()?.unwrap_or(0) {
                    0 if t.date() == epoch() => "%H:%M:%S",
                    0 if t.time() == NaiveTime::MIN => "%Y/%m/%d",
                    0 => "%Y/%m/%d %H:%M:%S",
                    1 => "%A, %B %-d, %Y",
                    2 => "%Y/%m/%d",
                    3 => "%H:%M:%S",
                    4 => "%H:%M",
                    _ => return Err(bad()),
                },
            )
            .to_string())
        }
        _ => {
            let part = k == "datepart";
            let t = date(usize::from(part))?;
            let unit = if part {
                get(0)?.to_tjs_string()?.to_ascii_lowercase()
            } else {
                k.to_owned()
            };
            I(match unit.as_str() {
                "year" | "yyyy" => t.year() as i64,
                "month" | "m" => t.month() as i64,
                "day" | "d" => t.day() as i64,
                "hour" | "h" => t.hour() as i64,
                "minute" | "n" => t.minute() as i64,
                "second" | "s" => t.second() as i64,
                "weekday" | "w" => weekday(t, if part { 2 } else { 1 })?,
                "y" => t.ordinal() as i64,
                "q" => i64::from(t.month0() / 3) + 1,
                "ww" => {
                    let first = t.with_ordinal(1).ok_or_else(bad)?;
                    (i64::from(t.ordinal0()) + weekday(first, 2)? - 1) / 7 + 1
                }
                _ => return Err(bad()),
            })
        }
    })
}
