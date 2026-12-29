// SPDX-License-Identifier: MPL-2.0
//! CPU implementation of nd_spatial_bloom.wgsl for GXM's mapped buffers.
//! This payload is a biased truncated float, not IEEE binary16 conversion.

pub(super) fn run(
    params: &[u32; 20],
    input: &[u16],
    output: &mut [u16],
    vertical: bool,
    groups: [u32; 3],
) -> Result<(), &'static str> {
    let w = params[0] as usize;
    let h = params[1] as usize;
    let len = w
        .checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .ok_or("bloom dimensions")?;
    if len > input.len() || len > output.len() || w == 0 || h == 0 {
        return Err("bloom buffer extent");
    }
    if groups.contains(&0) {
        return Ok(());
    }
    let cfg = params.map(f32::from_bits);
    for y in 0..h.min(groups[1].saturating_mul(8) as usize) {
        for x in 0..w.min(groups[0].saturating_mul(8) as usize) {
            let mut acc = [0f32; 4];
            for k in -8isize..=8 {
                // One tap in each of the last two rows of a tile comes
                // from the neighbouring pixel of a packed pair.
                let (sx, sy) = if vertical {
                    let flip = matches!((y & 7, k), (6, 8) | (7, 7));
                    (
                        (x ^ usize::from(flip)).min(w - 1),
                        y.saturating_add_signed(k).min(h - 1),
                    )
                } else {
                    (x.saturating_add_signed(k).min(w - 1), y)
                };
                let pos = (sy * w + sx) * 4;
                for c in 0..4 {
                    let v = f32::from_bits(((input[pos + c] as u32) << 13) + 0x38000000);
                    acc[c] = v.mul_add(cfg[4 + k.unsigned_abs()], acc[c]);
                }
            }
            for (c, mut v) in acc.into_iter().enumerate() {
                if vertical {
                    let pivot = 1065353216.0;
                    let bits = v.mul_add(cfg[16], cfg[17]).to_bits() as f32;
                    v = f32::from_bits(cfg[18].mul_add(bits - pivot, pivot) as u32).max(0.0001);
                }
                output[(y * w + x) * 4 + c] = (v.to_bits().wrapping_sub(0x38000000) >> 13) as u16;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_bloom_matches_shared_impulses_edges_and_borders() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../crysirror-wgpu/tests/data/nd_spatial_bloom.json"
        ))
        .unwrap();
        for (name, case) in fixture["cases"].as_object().unwrap() {
            let (area, shape) = name.split_once('-').unwrap();
            let bank = &fixture["banks"][area];
            let mut p = [0u32; 20];
            p[..2].copy_from_slice(&[160, 90]);
            for (key, offset) in [("weights", 4), ("post", 16)] {
                for (j, f) in bank[key].as_array().unwrap().iter().enumerate() {
                    p[offset + j] = (f.as_f64().unwrap() as f32).to_bits();
                }
            }
            let mut a = vec![0x068du16; 160 * 90 * 4];
            let mut b = vec![0u16; a.len()];
            for (idx, pixel) in a.chunks_exact_mut(4).enumerate() {
                let (x, y) = (idx % 160, idx / 160);
                if shape == "constant"
                    || (shape == "edge" && x >= 80)
                    || (shape == "impulse" && (x, y) == (80, 45))
                {
                    pixel.copy_from_slice(&[0x4900, 0x4200, 0x3c00, 0x3c00]);
                }
            }
            run(&p, &a, &mut b, false, [20, 12, 1]).unwrap();
            run(&p, &b, &mut a, true, [20, 12, 1]).unwrap();
            let check = |x: usize, y: usize, r: &serde_json::Value| {
                for c in 0..4 {
                    let f = r[c].as_f64().unwrap() as f32;
                    let want = ((f.to_bits().wrapping_sub(0x38000000) + 4096) >> 13) as u16;
                    assert!(
                        a[(y * 160 + x) * 4 + c].abs_diff(want) <= 1,
                        "{name} {x},{y} channel {c}"
                    );
                }
            };
            check(80, 45, &case["center"]);
            for (i, r) in case["x"].as_array().unwrap().iter().enumerate() {
                check(69 + i, 45, r);
            }
            for (i, r) in case["y"].as_array().unwrap().iter().enumerate() {
                check(80, 34 + i, r);
            }
            for (i, (x, y)) in [(0, 0), (159, 89), (0, 45), (159, 45)]
                .into_iter()
                .enumerate()
            {
                check(x, y, &case["boundary"][i]);
            }
        }
    }
}
