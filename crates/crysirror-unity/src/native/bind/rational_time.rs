// SPDX-License-Identifier: MPL-2.0
//! `Unity.IntegerTime.RationalTime` arithmetic: a tick count at a rational
//! rate {long count, uint numerator, uint denominator}. Linux 6000.7
//! wrappers 0x2c92920..0x2c930a3 operate on integer counts. Only Convert
//! changes rate. Their shared error helper 0x3004730 creates ArgumentException.
use super::{Runtime, Shared, on, release2023};
use crate::native::{
    Engine, R, host,
    math::{boolean, deref, put},
};
use crysirror_dotnet::clr::Value;

const TIME: &str = "Unity.IntegerTime.RationalTime";
const RATE: &str = "Unity.IntegerTime.RationalTime+TicksPerSecond";
const OPS: &str = "Unity.IntegerTime.RationalTimeExtensions";

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rate(u32, u32);

const DEFAULT: Rate = Rate(release2023::RATIONAL_TICKS, 1);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Time(i64, Rate);

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

fn argument(message: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

impl Rate {
    fn valid(self) -> bool {
        self.1 != 0
    }
}

impl Time {
    fn valid(self) -> bool {
        self.1.valid()
    }

    fn from_seconds(seconds: f64, rate: Rate) -> R<Self> {
        if !seconds.is_finite() {
            return Err(argument("Invalid double parameter."));
        }
        let freq = if rate.valid() {
            f64::from(rate.0) / f64::from(rate.1)
        } else {
            0.
        };
        Ok(Self((seconds * freq) as i64, rate))
    }

    fn seconds(self) -> R<f64> {
        if !self.valid() {
            return Err(argument("Invalid RationalTime TicksPerSecond."));
        }
        let period = if self.1.0 == 0 {
            0.
        } else {
            f64::from(self.1.1) / f64::from(self.1.0)
        };
        Ok(period * self.0 as f64)
    }

    // 0x271c3d0 cancels the rate ratio and the count with its denominator
    // before rounding. Finer rates round magnitude up, coarser ones down.
    fn at(self, rate: Rate) -> R<Self> {
        if !self.valid() || !rate.valid() {
            return Err(argument("Invalid parameter."));
        }
        if self.1 == rate {
            return Ok(self);
        }
        if rate.0 == 0 {
            return Ok(if self.1.0 == 0 {
                Self(0, rate)
            } else {
                Self(0, Rate(0, 0))
            });
        }
        if self.1.0 == 0 {
            return Ok(Self(0, DEFAULT));
        }
        let up = u128::from(self.1.1) * u128::from(rate.0);
        let down = u128::from(self.1.0) * u128::from(rate.1);
        let g = gcd(up, down);
        let (num, den) = (up / g, down / g);
        let ticks = u128::from(self.0.unsigned_abs());
        let g = gcd(ticks, den);
        let (ticks, den) = (ticks / g, den / g);
        let scaled = ticks * num + if up > down { den - 1 } else { 0 };
        let count = if scaled > i64::MAX as u128 {
            let mag = ticks as f64 * num as f64 / den as f64;
            if self.0 < 0 {
                (-mag) as i64
            } else {
                mag as i64
            }
        } else {
            (scaled / den) as i64 * self.0.signum()
        };
        Ok(Self(count, rate))
    }

    fn binary(self, op: &str, right: Self) -> R<Self> {
        if op == "Divide_Injected" && (right.0 == 0 || (right.valid() && right.1.0 == 0)) {
            return Err(argument("Division by Zero"));
        }
        if self.1 != right.1 {
            return Err(argument("Mixed rate operations are not supported"));
        }
        let count = match op {
            "Add_Injected" => self.0.wrapping_add(right.0),
            "Subtract_Injected" => self.0.wrapping_sub(right.0),
            "Multiply_Injected" => self.0.wrapping_mul(right.0),
            "Divide_Injected" => self
                .0
                .checked_div(right.0)
                .ok_or_else(|| argument("Division overflow"))?,
            _ => unreachable!(),
        };
        Ok(Self(count, self.1))
    }
}

fn record(e: &Engine, vm: &mut Runtime, ty: &str, v: &Value, size: usize) -> R<Vec<u8>> {
    let v = deref(vm, v)?;
    let ty = e.managed_type(vm, ty)?;
    let image = vm.native_value_image(&ty, &v)?;
    if image.len() != size {
        Err(host("RationalTime layout"))
    } else {
        Ok(image)
    }
}

fn rate_at(b: &[u8]) -> Rate {
    let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    Rate(word(0), word(4))
}

fn time(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Time> {
    let b = record(e, vm, TIME, v, 16)?;
    Ok(Time(
        i64::from_le_bytes(b[..8].try_into().unwrap()),
        rate_at(&b[8..]),
    ))
}

fn rate(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Rate> {
    Ok(rate_at(&record(e, vm, RATE, v, 8)?))
}

fn answer(e: &Engine, vm: &mut Runtime, out: &Value, t: Time) -> R<Option<Value>> {
    let mut image = t.0.to_le_bytes().to_vec();
    image.extend(t.1.0.to_le_bytes());
    image.extend(t.1.1.to_le_bytes());
    let ty = e.managed_type(vm, TIME)?;
    let v = vm.native_value_from_image(&ty, &image)?;
    put(vm, out, v)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2022, 1) {
        return;
    }
    on(
        vm,
        e,
        TIME,
        &["FromDouble_Injected"],
        3,
        true,
        |e, vm, a| {
            let seconds = a[0].as_f64()?;
            let rate = rate(e, vm, &a[1])?;
            answer(e, vm, &a[2], Time::from_seconds(seconds, rate)?)
        },
    );
    on(vm, e, RATE, &["IsValid_Injected"], 1, true, |e, vm, a| {
        Ok(boolean(rate(e, vm, &a[0])?.valid()))
    });
    on(vm, e, OPS, &["IsValid_Injected"], 1, true, |e, vm, a| {
        Ok(boolean(time(e, vm, &a[0])?.valid()))
    });
    on(vm, e, OPS, &["ToDouble_Injected"], 1, true, |e, vm, a| {
        let t = time(e, vm, &a[0])?;
        Ok(Some(Value::F64(t.seconds()?)))
    });
    on(vm, e, OPS, &["Convert_Injected"], 3, true, |e, vm, a| {
        let (t, r) = (time(e, vm, &a[0])?, rate(e, vm, &a[1])?);
        answer(e, vm, &a[2], t.at(r)?)
    });
    for name in [
        "Add_Injected",
        "Subtract_Injected",
        "Multiply_Injected",
        "Divide_Injected",
    ] {
        on(vm, e, OPS, &[name], 3, true, move |e, vm, a| {
            let (l, r) = (time(e, vm, &a[0])?, time(e, vm, &a[1])?);
            answer(e, vm, &a[2], l.binary(name, r)?)
        });
    }
}

#[test]
fn rational_time_distinguishes_conversion_from_tick_arithmetic() -> R<()> {
    let rate = Rate(24, 1);
    let film = Time(24, rate);
    let ntsc = Rate(30_000, 1001);
    assert_eq!(film.at(DEFAULT)?, Time(DEFAULT.0.into(), DEFAULT));
    assert_eq!(film.at(ntsc)?, Time(30, ntsc));
    assert_eq!(Time(-1, rate).at(ntsc)?, Time(-2, ntsc));
    assert_eq!(Time(1, ntsc).at(rate)?, Time(0, rate));
    assert_eq!(Time(31, ntsc).at(rate)?, Time(24, rate));
    assert!(film.binary("Add_Injected", Time(24, ntsc)).is_err());
    assert_eq!(
        film.binary("Multiply_Injected", Time(5, rate))?,
        Time(120, rate)
    );
    assert_eq!(
        film.binary("Divide_Injected", Time(-5, rate))?,
        Time(-4, rate)
    );
    assert!(film.binary("Divide_Injected", Time(0, rate)).is_err());
    assert!(Time::from_seconds(f64::NAN, rate).is_err());
    assert!(Time(1, Rate(123, 0)).seconds().is_err());
    assert_eq!(
        Time(i64::MAX, Rate(1, u32::MAX)).at(Rate(u32::MAX, 1))?.0,
        i64::MAX
    );
    Ok(())
}
