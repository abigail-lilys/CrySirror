// SPDX-License-Identifier: MPL-2.0
//! Exact blends of packed 32-bit pixels done as four 16-bit lanes.
//!
//! A pixel is the little-endian word `0xAARRGGBB` of a 32-bit device-independent
//! bitmap: byte 0 is blue and byte 3 alpha. A blend widens the four bytes of each
//! operand to 16-bit lanes, multiplies every lane by a 16-bit weight keeping the low
//! 16 bits, adds the two products with unsigned saturation, shifts each lane right by
//! 8 and narrows it back to a byte. That is the MMX sequence `punpcklbw`, `pmullw`,
//! `paddusw`, `psrlw 8`, `packuswb`, and its results are the ones these functions give
//! for every input, out-of-range weights included.
//!
//! A weight given as one number is spread over the three colour lanes the way such
//! code builds it from a 32-bit value: `x + (x << 16) + (x << 32)` in saturating
//! 16-bit lanes, which leaves the alpha lane's weight 0 for numbers up to `0xffff`.
//! A blend whose alpha weight is 0 writes alpha 0.
//!
//! Behaviour reference: *Ever17* PC (`Ever17PC.exe`) `0x40f400`, `0x40f4b0`, `0x40f560`,
//! `0x40f620`, `0x40f6e0`, `0x40f7a0`, `0x40f870`, and the plain kernels `0x40ed00`,
//! `0x40f0f0`. The plain kernels the program keeps for processors without MMX give the
//! same colour bytes except where noted.

use anyhow::{Result, ensure};

/// Rows of pixels starting at the top left of the area used; `stride` counts pixels.
#[derive(Clone, Copy, Debug)]
pub struct Rows<'a> {
    pub words: &'a [u32],
    pub stride: usize,
}

#[derive(Debug)]
pub struct RowsMut<'a> {
    pub words: &'a mut [u32],
    pub stride: usize,
}

/// Rows of bytes, `stride` counting bytes.
#[derive(Clone, Copy, Debug)]
pub struct ByteRows<'a> {
    pub bytes: &'a [u8],
    pub stride: usize,
}

fn fits(len: usize, stride: usize, [width, height]: [usize; 2], what: &str) -> Result<()> {
    if width == 0 || height == 0 {
        return Ok(());
    }
    let need = (height - 1)
        .checked_mul(stride)
        .and_then(|rows| rows.checked_add(width));
    ensure!(
        stride >= width && need.is_some_and(|need| need <= len),
        "{what}: {width}x{height} does not fit {len} with stride {stride}"
    );
    Ok(())
}

type Lanes = [u16; 4];

fn unpack(word: u32) -> Lanes {
    word.to_le_bytes().map(u16::from)
}

fn pack(lanes: Lanes) -> u32 {
    // After the shift every lane is at most 0xff, so narrowing never saturates.
    u32::from_le_bytes(lanes.map(|lane| (lane >> 8) as u8))
}

fn mul(a: Lanes, b: Lanes) -> Lanes {
    std::array::from_fn(|at| a[at].wrapping_mul(b[at]))
}

fn add(a: Lanes, b: Lanes) -> Lanes {
    std::array::from_fn(|at| a[at].saturating_add(b[at]))
}

fn mix(source: u32, weight: Lanes, under: u32, under_weight: Lanes) -> u32 {
    pack(add(
        mul(unpack(source), weight),
        mul(unpack(under), under_weight),
    ))
}

/// `x + (x << 16) + (x << 32)` in saturating 16-bit lanes, `x` the 32-bit value.
pub fn spread(value: u32) -> [u16; 4] {
    let [low, high] = [value as u16, (value >> 16) as u16];
    let both = low.saturating_add(high);
    [low, both, both, high]
}

fn each(
    source: Rows,
    target: &mut RowsMut,
    size: [usize; 2],
    what: &str,
    mut pixel: impl FnMut(u32, &mut u32),
) -> Result<()> {
    fits(source.words.len(), source.stride, size, what)?;
    fits(target.words.len(), target.stride, size, what)?;
    let [width, height] = size;
    for y in 0..height {
        let from = &source.words[y * source.stride..][..width];
        let to = &mut target.words[y * target.stride..][..width];
        for (source, target) in from.iter().zip(to) {
            pixel(*source, target);
        }
    }
    Ok(())
}

/// Copies whole words, leaving out those equal to `key` (`0x40ed00`; without a key the
/// program uses `BitBlt`).
pub fn copy(source: Rows, mut target: RowsMut, size: [usize; 2], key: Option<u32>) -> Result<()> {
    each(source, &mut target, size, "keyed copy", |pixel, out| {
        if Some(pixel) != key {
            *out = pixel;
        }
    })
}

/// `source · w + target · (256 − w)` in the colour lanes, alpha 0, leaving out source
/// words equal to `key` (`0x40f6e0`, `0x40f620`). The plain kernels keep the target's
/// alpha instead.
pub fn mix_constant(
    source: Rows,
    mut target: RowsMut,
    size: [usize; 2],
    weight: i32,
    key: Option<u32>,
) -> Result<()> {
    let (front, back) = (
        spread(weight as u32),
        spread(256i32.wrapping_sub(weight) as u32),
    );
    each(source, &mut target, size, "constant mix", |pixel, out| {
        if Some(pixel) != key {
            *out = mix(pixel, front, *out, back);
        }
    })
}

/// `first · w + second · (256 − w)` into the target, leaving out first words equal to
/// `key` (`0x40f7a0`). Nothing else of the target is read.
pub fn mix_pair(
    first: Rows,
    second: Rows,
    mut target: RowsMut,
    size: [usize; 2],
    weight: i32,
    key: u32,
) -> Result<()> {
    fits(second.words.len(), second.stride, size, "pair mix")?;
    let (front, back) = (
        spread(weight as u32),
        spread(256i32.wrapping_sub(weight) as u32),
    );
    let mut at = 0;
    let width = size[0].max(1);
    each(first, &mut target, size, "pair mix", |pixel, out| {
        let (y, x) = (at / width, at % width);
        at += 1;
        if pixel != key {
            *out = mix(pixel, front, second.words[y * second.stride + x], back);
        }
    })
}

/// `colour · w + colour′ · (256 − w)` where `colour` is the source's RGB and `colour′`
/// the given `0x00RRGGBB`; source pixels whose RGB equals `key` are left out
/// (`0x40f560`). The target is not read.
pub fn mix_toward(
    source: Rows,
    mut target: RowsMut,
    size: [usize; 2],
    weight: i32,
    key: u32,
    color: u32,
) -> Result<()> {
    let front = spread(weight as u32);
    let behind = mul(unpack(color), spread(256i32.wrapping_sub(weight) as u32));
    each(source, &mut target, size, "colour mix", |pixel, out| {
        let rgb = pixel & 0xff_ffff;
        if rgb != key {
            *out = pack(add(mul(unpack(rgb), front), behind));
        }
    })
}

/// Lays the source over the target by its own alpha `a`: 0 is left out, and the colour
/// lanes become `(source · a + target · (255 − a)) >> 8`, alpha `(alpha′ · 255) >> 8`.
///
/// Without `scale` (`0x40f4b0`) alpha 255 copies the source word; the plain kernel
/// `0x40f210` blends that case too and so gives `(source · 255) >> 8`. With `scale`, from
/// 0 to 256 (`0x40f400`), `a` is first `(scale · alpha) >> 8` and nothing is copied.
pub fn over(source: Rows, mut target: RowsMut, size: [usize; 2], scale: Option<u32>) -> Result<()> {
    each(source, &mut target, size, "alpha over", |pixel, out| {
        let alpha = pixel >> 24;
        if alpha == 0 {
            return;
        }
        let used = match scale {
            None if alpha == 255 => {
                *out = pixel;
                return;
            }
            None => alpha,
            Some(scale) => scale.wrapping_mul(alpha) >> 8,
        };
        let spread = used | used << 8 | used << 16;
        *out = mix(pixel, unpack(spread), *out, unpack(!spread));
    })
}

/// Where the source's alpha is not 0: its colour lanes become `source · w + colour ·
/// (256 − w)` and its alpha stays (`0x40f870`). Other target pixels are not written.
pub fn tint(
    source: Rows,
    mut target: RowsMut,
    size: [usize; 2],
    weight: u32,
    color: u32,
) -> Result<()> {
    let front = spread(weight);
    let behind = mul(unpack(color), spread(256u32.wrapping_sub(weight)));
    each(source, &mut target, size, "tint", |pixel, out| {
        let alpha = pixel >> 24;
        if alpha != 0 {
            *out = pack(add(mul(unpack(pixel), front), behind)) & 0xff_ffff | alpha << 24;
        }
    })
}

/// Lays the source over the target through a byte mask (`0x40f0f0`, which has no MMX
/// form): a mask byte `m` weighs `m + (m >> 7)`; 0 leaves the target, 256 copies the
/// source word, and otherwise the colour bytes become `(target · (256 − m) + source ·
/// m) >> 8` and the target keeps its alpha.
pub fn mask(source: Rows, mut target: RowsMut, size: [usize; 2], mask: ByteRows) -> Result<()> {
    fits(mask.bytes.len(), mask.stride, size, "masked copy")?;
    let width = size[0].max(1);
    let mut at = 0;
    each(source, &mut target, size, "masked copy", |pixel, out| {
        let (y, x) = (at / width, at % width);
        at += 1;
        let byte = u32::from(mask.bytes[y * mask.stride + x]);
        let weight = byte + (byte >> 7);
        match weight {
            0 => {}
            256 => *out = pixel,
            _ => {
                let [s, d] = [pixel, *out].map(u32::to_le_bytes);
                let blend = |at: usize| {
                    ((256 - weight) * u32::from(d[at]) + weight * u32::from(s[at])) >> 8
                };
                *out = u32::from_le_bytes([blend(0) as u8, blend(1) as u8, blend(2) as u8, d[3]]);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(words: &[u32]) -> Rows<'_> {
        Rows {
            words,
            stride: words.len(),
        }
    }

    fn run(target: u32, f: impl FnOnce(RowsMut)) -> u32 {
        let mut out = [target];
        f(RowsMut {
            words: &mut out,
            stride: 1,
        });
        out[0]
    }

    /// The plain kernels' colour byte: `(under · (k − w) + over · w) >> 8`, 16 bits.
    fn plain(over: u32, under: u32, weight: u32, whole: u32) -> [u8; 3] {
        let [o, u] = [over, under].map(u32::to_le_bytes);
        std::array::from_fn(|at| {
            (((whole - weight) * u32::from(u[at]) + weight * u32::from(o[at])) as u16 >> 8) as u8
        })
    }

    fn rgb(word: u32) -> [u8; 3] {
        let [b, g, r, _] = word.to_le_bytes();
        [b, g, r]
    }

    #[test]
    fn spreading_matches_the_lane_sums() {
        assert_eq!(spread(200), [200, 200, 200, 0]);
        assert_eq!(spread(0x1_0005), [5, 6, 6, 1]);
        assert_eq!(spread(-44i32 as u32), [0xffd4, 0xffff, 0xffff, 0xffff]);
    }

    #[test]
    fn constant_mix_gives_the_plain_colours_and_alpha_0() {
        for (source, target, weight) in [
            (0x80ff_8040u32, 0x1234_5678u32, 0),
            (0x80ff_8040, 0x1234_5678, 77),
            (0xff01_02fe, 0xfffe_fd03, 256),
            (0x00ff_ffff, 0x0000_0000, 129),
        ] {
            let out = run(target, |out| {
                mix_constant(rows(&[source]), out, [1, 1], weight, None).unwrap()
            });
            assert_eq!(rgb(out), plain(source, target, weight as u32, 256));
            assert_eq!(out >> 24, 0);
        }
        let keyed = run(5, |out| {
            mix_constant(rows(&[7]), out, [1, 1], 100, Some(7)).unwrap()
        });
        assert_eq!(keyed, 5);
    }

    #[test]
    fn alpha_over_copies_opaque_words_and_scales() {
        let target = 0x7f10_2030;
        assert_eq!(
            run(target, |out| over(rows(&[0xff40_5060]), out, [1, 1], None)
                .unwrap()),
            0xff40_5060
        );
        assert_eq!(
            run(target, |out| over(rows(&[0x0040_5060]), out, [1, 1], None)
                .unwrap()),
            target
        );
        for (source, scale) in [
            (0x80c0_a0e0u32, None),
            (0x80c0_a0e0, Some(200)),
            (0x01ff_ffff, Some(256)),
        ] {
            let out = run(target, |out| {
                over(rows(&[source]), out, [1, 1], scale).unwrap()
            });
            let alpha = source >> 24;
            let used = scale.map_or(alpha, |scale| (scale * alpha) >> 8);
            assert_eq!(rgb(out), plain(source, target, used, 255));
            assert_eq!(out >> 24, (target >> 24) * 255 >> 8);
        }
        // A scale of 0 still darkens the target by its 255/256 weight.
        let out = run(target, |out| {
            over(rows(&[0x80ff_ffff]), out, [1, 1], Some(0)).unwrap()
        });
        assert_eq!(rgb(out), plain(0, target, 0, 255));
    }

    #[test]
    fn pair_toward_tint_and_mask() {
        let out = run(0xdead_beef, |out| {
            mix_pair(
                rows(&[0x0010_2030]),
                rows(&[0x00f0_e0d0]),
                out,
                [1, 1],
                64,
                u32::MAX,
            )
            .unwrap()
        });
        assert_eq!(rgb(out), plain(0x0010_2030, 0x00f0_e0d0, 64, 256));
        let out = run(1, |out| {
            mix_toward(
                rows(&[0xff10_2030]),
                out,
                [1, 1],
                192,
                0xff_ffff,
                0x0080_8080,
            )
            .unwrap()
        });
        assert_eq!(rgb(out), plain(0x0010_2030, 0x0080_8080, 192, 256));
        assert_eq!(out >> 24, 0);
        let skipped = run(1, |out| {
            mix_toward(rows(&[0xff00_ff00]), out, [1, 1], 192, 0x00_ff00, 0).unwrap()
        });
        assert_eq!(skipped, 1);
        let out = run(0, |out| {
            tint(rows(&[0x40ff_0000]), out, [1, 1], 0xa0, 0x0022_4499).unwrap()
        });
        assert_eq!(rgb(out), plain(0x00ff_0000, 0x0022_4499, 0xa0, 256));
        assert_eq!(out >> 24, 0x40);
        let words = [0x11_2233u32, 0x44_5566, 0x77_8899];
        let mut target = [0xff00_0000u32; 3];
        mask(
            rows(&words),
            RowsMut {
                words: &mut target,
                stride: 3,
            },
            [3, 1],
            ByteRows {
                bytes: &[0, 255, 100],
                stride: 3,
            },
        )
        .unwrap();
        assert_eq!(target[0], 0xff00_0000);
        assert_eq!(target[1], 0x44_5566);
        assert_eq!(rgb(target[2]), plain(0x77_8899, 0, 100, 256));
        assert_eq!(target[2] >> 24, 0xff);
    }

    #[test]
    fn short_rows_are_refused() {
        let mut out = [0; 3];
        let target = RowsMut {
            words: &mut out,
            stride: 2,
        };
        assert!(copy(rows(&[1, 2, 3, 4]), target, [2, 2], None).is_err());
    }
}
