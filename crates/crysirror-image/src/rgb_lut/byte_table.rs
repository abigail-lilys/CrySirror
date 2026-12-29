// Copyright (c) 2026 CrySirror contributors. MPL-2.0.
//! Byte-table layer blends (`ByteTableBlend`). Each operation is a
//! 256×256 table `T[s][d]` over stored straight channel bytes; a pixel moves
//! from the destination toward the table value by an integer weight `w`
//! (0..=256): `d + floor(w·(T − d) / 256)`.
//!
//! The table forms are the integer ones of the YU-RIS 0.5 software
//! compositor (table builder `0x462470` in the 0.555 runtime, row kernels
//! `0x412cf8`–`0x416d5c`), which several operations approximate rather than
//! reproduce the textbook formula (overlay/hard light offsets, the soft
//! light curve, subtract and divide taking the source first). They are
//! written here in closed form; the unit tests rebuild every table with the
//! native loops and compare all 65 536 entries.
use crysirror_core::image_blend::ByteTableBlend;

/// `trunc(16384 − √(256 − d)·(768 − 8d))` for `d <= 32` (soft light, upper
/// half of the source range). The renderer embeds the same constants.
pub const SOFT_LIGHT_LOW: [i32; 33] = [
    4096, 4247, 4399, 4549, 4700, 4850, 4999, 5148, 5297, 5445, 5593, 5740, 5887, 6033, 6179, 6324,
    6469, 6613, 6757, 6900, 7043, 7186, 7328, 7469, 7610, 7751, 7891, 8030, 8169, 8308, 8446, 8584,
    8721,
];

fn mul255(a: i32, b: i32) -> i32 {
    a * b / 255
}

/// `16384 − ceil(√n)` for `n` in 1..=256, i.e. `trunc(16384 − √n)`.
fn soft_light_high(n: i32) -> i32 {
    let mut r = (n as f64).sqrt() as i32;
    while r * r > n {
        r -= 1;
    }
    while (r + 1) * (r + 1) <= n {
        r += 1;
    }
    16384 - if r * r == n { r } else { r + 1 }
}

/// The table entry `T[s][d]`.
pub fn value(blend: ByteTableBlend, s: u8, d: u8) -> u8 {
    use ByteTableBlend::*;
    let (s, d) = (i32::from(s), i32::from(d));
    let v = match blend {
        Add => (s + d).min(255),
        Subtract => (s - d).max(0),
        Multiply => mul255(s, d),
        Divide => {
            if d == 0 {
                (255 * s).min(255)
            } else {
                (255 * s / d).min(255)
            }
        }
        Screen => s + d - mul255(s, d),
        Lighten => s.max(d),
        Darken => s.min(d),
        Difference => (s - d).abs(),
        Exclusion => (s + d - 2 * mul255(s, d)) & 255,
        Overlay => match d {
            0..=127 => mul255(s, 2 * d),
            128 => s,
            _ => (mul255(s, 512 - 2 * d) + 2 * d - 1) & 255,
        },
        ColorDodge => (256 * d / (256 - s)).min(255),
        ColorBurn => (255 - (65_280 - 256 * d) / (s + 1)).max(0),
        LinearBurn => (s + d - 255).clamp(0, 255),
        HardLight => match s {
            0..=127 => mul255(d, 2 * s) & 255,
            128 => d,
            _ => (mul255(d, 512 - 2 * s) - (512 - 2 * s) + 255) & 255,
        },
        SoftLight => {
            let (v, shift) = if s < 128 {
                (soft_light_high(256 - d), 15)
            } else if d <= 32 {
                (SOFT_LIGHT_LOW[d as usize], 15)
            } else {
                (soft_light_high(256 - d), 16)
            };
            (d + ((s * v - 128 * v) >> shift)).clamp(0, 255)
        }
        VividLight => {
            if s < 128 {
                if s == 0 { 0 } else { ((510 * s - 65_025 + 255 * d) / (2 * s)).max(0) & 255 }
            } else if s == 255 {
                255
            } else {
                (255 * d / (510 - 2 * s)).min(255)
            }
        }
        LinearLight => (2 * s + d - 256).clamp(0, 255),
        PinLight => {
            if s < 128 {
                d.min(2 * s)
            } else {
                d.max(2 * s - 255)
            }
        }
    };
    v as u8
}

/// The complete table, `[s * 256 + d]`.
pub fn table(blend: ByteTableBlend) -> &'static [u8; 65_536] {
    static TABLES: std::sync::OnceLock<Box<[[u8; 65_536]; 18]>> = std::sync::OnceLock::new();
    let all = TABLES.get_or_init(|| {
        let mut t = Box::new([[0u8; 65_536]; 18]);
        for (i, b) in ByteTableBlend::ALL.iter().enumerate() {
            for s in 0..=255u8 {
                for d in 0..=255u8 {
                    t[i][usize::from(s) * 256 + usize::from(d)] = value(*b, s, d);
                }
            }
        }
        t
    });
    &all[usize::from(blend.index())]
}

/// Weight of a source pixel with straight alpha `alpha` drawn at layer
/// opacity `opacity` (0..=256): `alpha + 1` at full opacity, otherwise
/// `(opacity·(alpha + 1)) >> 8`.
pub fn weight(opacity: u16, alpha: u8) -> i32 {
    let (o, a) = (i32::from(opacity.min(256)), i32::from(alpha));
    if o == 256 { a + 1 } else { (o + o * a) >> 8 }
}

/// One channel moved toward `T[s][d]` by `weight` (0..=256), floored.
pub fn channel(blend: ByteTableBlend, d: u8, s: u8, weight: i32) -> u8 {
    let t = i32::from(table(blend)[usize::from(s) * 256 + usize::from(d)]);
    let d = i32::from(d);
    (d + (weight.clamp(0, 256) * (t - d)).div_euclid(256)) as u8
}

/// A straight RGBA source pixel composited at `opacity` (0..=256).
///
/// With `alpha_channel` (a source with transparency) the RGB channels are
/// weighted by [`weight`] and the destination alpha is kept. Without it the
/// source is treated as opaque: all four bytes take the table value at full
/// opacity and move by the opacity otherwise, and difference rounds the
/// step toward zero instead of down (the native kernel of that one row
/// uses a precomputed signed product table).
pub fn pixel(blend: ByteTableBlend, destination: [u8; 4], source: [u8; 4], opacity: u16, alpha_channel: bool) -> [u8; 4] {
    let mut out = destination;
    if alpha_channel {
        let w = weight(opacity, source[3]);
        for c in 0..3 {
            out[c] = channel(blend, destination[c], source[c], w);
        }
        return out;
    }
    let o = i32::from(opacity.min(256));
    for c in 0..4 {
        out[c] = if o == 256 {
            table(blend)[usize::from(source[c]) * 256 + usize::from(destination[c])]
        } else if blend == ByteTableBlend::Difference {
            let d = i32::from(destination[c]);
            let t = i32::from(value(blend, source[c], destination[c]));
            (d + o * (t - d) / 256) as u8
        } else {
            channel(blend, destination[c], source[c], o)
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The native multiplication tables: `[w][x] = w·(x − 255) / 255`
    /// (C division) for w in 0..=256, x in 0..512, read at `x = y + 255`.
    fn mul_word(w: i32, y: i32) -> i32 {
        let x = y + 255;
        assert!((0..512).contains(&x) && (0..=256).contains(&w));
        w * (x - 255) / 255
    }

    /// Tables built with the loops of `0x462470` (rows are the source).
    fn native(blend: ByteTableBlend) -> Vec<u8> {
        use ByteTableBlend::*;
        let mut t = vec![0u8; 65_536];
        for r in 0..256i32 {
            for c in 0..256i32 {
                let v: i32 = match blend {
                    Add => if c + r > 255 { 255 } else { c + r },
                    Subtract => {
                        let k = 255 + r - c;
                        if k < 255 { 0 } else { k - 255 }
                    }
                    Multiply => r * c / 255,
                    Divide => {
                        let j = if c == 0 { 255 * r } else { 255 * r / c };
                        j.min(255)
                    }
                    Screen => r + c - mul_word(c, r),
                    Lighten => if r >= c { r } else { c },
                    Darken => if r >= c { c } else { r },
                    Difference => (r - c).abs(),
                    Exclusion => r + c - 2 * (r * c / 255),
                    Overlay => {
                        if c < 128 {
                            mul_word(r, 2 * c)
                        } else if c == 128 {
                            r & 255
                        } else {
                            mul_word(r, 512 - 2 * c) + 2 * c - 1
                        }
                    }
                    ColorDodge => (256 * c / (256 - r)).min(255),
                    ColorBurn => (255 - 0xff00_i32.wrapping_sub(256 * c) / (r + 1)).max(0),
                    LinearBurn => (r + c - 255).clamp(0, 255),
                    HardLight => {
                        if r < 128 {
                            mul_word(c, 2 * r)
                        } else if r == 128 {
                            c
                        } else {
                            mul_word(c, 512 - 2 * r) - (512 - 2 * r) + 255
                        }
                    }
                    SoftLight => {
                        let n = f64::from(256 - c);
                        let (v, shift) = if r < 128 {
                            ((16384.0 - n.sqrt()) as i32, 15)
                        } else if c <= 32 {
                            ((16384.0 - n.sqrt() * f64::from(768 - 8 * c)) as i32, 15)
                        } else {
                            ((16384.0 - n.sqrt()) as i32, 16)
                        };
                        (c + ((r * v - 128 * v) >> shift)).clamp(0, 255)
                    }
                    VividLight => {
                        let (ebp, ebx) = (255 * c, 510 * r - 65_025 + 255 * c);
                        if r < 128 {
                            if r == 0 { 0 } else { (ebx / (2 * r)).max(0) }
                        } else if r == 255 {
                            255
                        } else {
                            (ebp / (510 - 2 * r)).min(255)
                        }
                    }
                    LinearLight => (2 * r + c - 256).clamp(0, 255),
                    PinLight => {
                        if r < 128 {
                            if c > 2 * r { 2 * r } else { c }
                        } else if c > 2 * r - 255 {
                            c
                        } else {
                            2 * r - 255
                        }
                    }
                };
                t[(r * 256 + c) as usize] = v as u8;
            }
        }
        t
    }

    #[test]
    fn byte_table_closed_forms_match_native_loops() {
        for blend in ByteTableBlend::ALL {
            let native = native(blend);
            let table = table(blend);
            for i in 0..65_536 {
                assert_eq!(table[i], native[i], "{blend:?} s={} d={}", i / 256, i % 256);
            }
        }
    }

    #[test]
    fn byte_table_soft_light_constants() {
        for d in 0..=32 {
            let v = (16384.0 - f64::from(256 - d).sqrt() * f64::from(768 - 8 * d)) as i32;
            assert_eq!(SOFT_LIGHT_LOW[d as usize], v, "d={d}");
        }
        for n in 1..=256 {
            assert_eq!(soft_light_high(n), (16384.0 - f64::from(n).sqrt()) as i32, "n={n}");
        }
    }

    #[test]
    fn byte_table_weighting() {
        // u16 product >> 8, added as a byte, is floor division.
        for blend in [ByteTableBlend::Divide, ByteTableBlend::VividLight] {
            for (d, s, w) in [(200u8, 10u8, 128i32), (5, 250, 77), (128, 128, 256)] {
                let t = table(blend)[usize::from(s) * 256 + usize::from(d)];
                let native = (i32::from(d) as u8).wrapping_add((((w * (i32::from(t) - i32::from(d))) as u16) >> 8) as u8);
                assert_eq!(channel(blend, d, s, w), native);
            }
        }
        assert_eq!(weight(256, 255), 256);
        assert_eq!(weight(128, 255), 128);
        assert_eq!(weight(256, 0), 1);
        let p = pixel(ByteTableBlend::Subtract, [10, 200, 30, 77], [200, 10, 30, 255], 256, true);
        assert_eq!(p, [190, 0, 0, 77]);
    }
}
