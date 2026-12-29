// SPDX-License-Identifier: MPL-2.0
use super::*;

/// Shift the exponent without an intermediate subnormal rounding. A subnormal
/// result is rounded once to nearest-even from the full normalized significand.
fn scale(bits: u64, n: i32, fraction: u32, exponent: u32) -> u64 {
    let head = (1_u64 << fraction) - 1;
    let exp_limit = (1_i32 << exponent) - 1;
    let sign = bits & (1_u64 << (fraction + exponent));
    let mag = bits & !sign;
    let encoded = (mag >> fraction) as i32;
    if mag == 0 || encoded == exp_limit {
        return bits;
    }
    let (significand, exp) = if encoded == 0 {
        let shift = fraction - mag.ilog2();
        (mag << shift, 1 - shift as i32)
    } else {
        ((mag & head) | (1_u64 << fraction), encoded)
    };
    let exp = i64::from(exp) + i64::from(n);
    if exp >= i64::from(exp_limit) {
        return sign | ((exp_limit as u64) << fraction);
    }
    if exp > 0 {
        return sign | ((exp as u64) << fraction) | (significand & head);
    }
    let shift = 1 - exp;
    if shift > i64::from(fraction + 1) {
        return sign;
    }
    let truncated = significand >> shift;
    let half = 1_u64 << (shift - 1);
    let discarded = significand & ((half << 1) - 1);
    sign | (truncated + u64::from(discarded > half || (discarded == half && truncated & 1 != 0)))
}

fn ilog(bits: u64, fraction: u32, exponent: u32) -> i32 {
    let limit = (1_u64 << exponent) - 1;
    let exp = (bits >> fraction) & limit;
    let bias = (limit / 2) as i32;
    match exp {
        0 => {
            let mantissa = bits & ((1_u64 << fraction) - 1);
            if mantissa == 0 {
                i32::MIN
            } else {
                1 - bias - fraction as i32 + mantissa.ilog2() as i32
            }
        }
        e if e == limit => i32::MAX,
        e => e as i32 - bias,
    }
}

// Preserve the CLR operand precision for FMA and the entire payload of a
// selected NaN. Converting Single through Double changes signaling-NaN bits.
macro_rules! operations {
    ($fun:ident,$ty:ty,$uint:ty,$get:ident,$variant:ident,$fraction:literal,$exponent:literal) => {
        fn $fun(name: &str, x: $ty, args: &[Value]) -> Result<Option<Value>> {
            let y = || args[1].$get();
            let result = match name {
                "Asinh" => x.asinh(),
                "Acosh" => x.acosh(),
                "Atanh" => x.atanh(),
                "Cbrt" => x.cbrt(),
                "Log2" => x.log2(),
                "Log" => {
                    let base = y()?;
                    if x.is_nan() {
                        x
                    } else if base.is_nan() {
                        base
                    } else if base == 1.0 || (x != 1.0 && (base == 0.0 || base == <$ty>::INFINITY))
                    {
                        -<$ty>::NAN
                    } else {
                        x.ln() / base.ln()
                    }
                }
                "IEEERemainder" => {
                    let divisor = y()?;
                    if x.is_nan() {
                        x
                    } else if divisor.is_nan() {
                        divisor
                    } else if x.is_infinite() || divisor == 0.0 {
                        -<$ty>::NAN
                    } else {
                        let r = x % divisor;
                        let step = divisor.abs();
                        let other = step - r.abs();
                        // Halfway quotients round to the nearest even multiple.
                        // Modulo twice the divisor works even when x / divisor
                        // would overflow or lose its integer low bit.
                        if r.abs() > other || (r.abs() == other && x.abs() % (2.0 * step) >= step) {
                            r - step.copysign(x)
                        } else {
                            r
                        }
                    }
                }
                "BitIncrement" => x.next_up(),
                "BitDecrement" => x.next_down(),
                "ILogB" => {
                    return Ok(Some(Value::I32(ilog(
                        x.to_bits() as u64,
                        $fraction,
                        $exponent,
                    ))))
                }
                "ScaleB" => <$ty>::from_bits(scale(
                    x.to_bits() as u64,
                    args[1].as_i32()?,
                    $fraction,
                    $exponent,
                ) as $uint),
                "CopySign" => x.copysign(y()?),
                "FusedMultiplyAdd" => x.mul_add(y()?, args[2].$get()?),
                "DegreesToRadians" => x * (std::f64::consts::PI as $ty) / 180.0,
                "RadiansToDegrees" => x * 180.0 / (std::f64::consts::PI as $ty),
                "Lerp" => {
                    let amount = args[2].$get()?;
                    x * (1.0 - amount) + y()? * amount
                }
                "MinMagnitude" | "MaxMagnitude" | "MinNumber" | "MaxNumber"
                | "MinMagnitudeNumber" | "MaxMagnitudeNumber" => {
                    let y = y()?;
                    let (a, b) = if name.contains("Magnitude") {
                        (x.abs(), y.abs())
                    } else {
                        (x, y)
                    };
                    let min = name.starts_with("Min");
                    // *Number prefers the non-NaN operand, preserving the
                    // left payload if both are NaN. Ties use the sign bit.
                    let prefer_left = if name.ends_with("Number") {
                        y.is_nan()
                    } else {
                        x.is_nan()
                    };
                    if prefer_left
                        || (if min { a < b } else { a > b })
                        || (a == b && x.is_sign_negative() == min)
                    {
                        x
                    } else {
                        y
                    }
                }
                _ => return Ok(None),
            };
            Ok(Some(Value::$variant(result)))
        }
    };
}
operations!(single, f32, u32, as_f32, F32, 23, 8);
operations!(double, f64, u64, as_f64, F64, 52, 11);

pub(super) fn scalar(
    name: &str,
    sig: &MethodSig,
    args: &[Value],
    single_width: bool,
) -> Result<Option<Value>> {
    let t = if single_width {
        TypeSig::R4
    } else {
        TypeSig::R8
    };
    let exact = match (name, sig.params.as_slice()) {
        ("DegreesToRadians" | "RadiansToDegrees", [a]) => *a == t,
        ("MinNumber" | "MaxNumber" | "MinMagnitudeNumber" | "MaxMagnitudeNumber", [a, b]) => {
            *a == t && a == b
        }
        ("Lerp", [a, b, c]) => *a == t && a == b && b == c,
        ("Ieee754Remainder", _) => return call("IEEERemainder", sig, args, single_width),
        (
            "BitIncrement" | "BitDecrement" | "ILogB" | "ScaleB" | "CopySign" | "MinMagnitude"
            | "MaxMagnitude" | "FusedMultiplyAdd",
            _,
        ) => return call(name, sig, args, single_width),
        _ => false,
    };
    if !exact || sig.return_type != t {
        return Ok(None);
    }
    if single_width {
        single(name, args[0].as_f32()?, args)
    } else {
        double(name, args[0].as_f64()?, args)
    }
}

pub(super) fn call(
    name: &str,
    sig: &MethodSig,
    args: &[Value],
    single_width: bool,
) -> Result<Option<Value>> {
    let t = if single_width {
        TypeSig::R4
    } else {
        TypeSig::R8
    };
    let matches = match (name, sig.params.as_slice()) {
        ("BitIncrement" | "BitDecrement" | "Asinh" | "Acosh" | "Atanh" | "Cbrt" | "Log2", [a]) => {
            *a == t && sig.return_type == t
        }
        ("ILogB", [a]) => *a == t && sig.return_type == TypeSig::I4,
        ("ScaleB", [a, TypeSig::I4]) => *a == t && sig.return_type == t,
        ("CopySign" | "MinMagnitude" | "MaxMagnitude" | "IEEERemainder" | "Log", [a, b]) => {
            *a == t && a == b && sig.return_type == t
        }
        ("FusedMultiplyAdd", [a, b, c]) => *a == t && a == b && b == c && sig.return_type == t,
        _ => false,
    };
    if !matches {
        return Ok(None);
    }
    if single_width {
        single(name, args[0].as_f32()?, args)
    } else {
        double(name, args[0].as_f64()?, args)
    }
}
