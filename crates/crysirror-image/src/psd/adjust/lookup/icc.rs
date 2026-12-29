// SPDX-License-Identifier: MPL-2.0
//! Bake document-owned ICC profiles on a bounded RGB lattice. A device link
//! already describes input -> output device channels, without an sRGB PCS leg.
use super::Cube;
use moxcms::{ColorProfile, DataColorSpace, Layout, LutStore, LutWarehouse, ProfileClass};

pub(super) fn bake(bytes: &[u8]) -> Option<Cube> {
    if bytes.len() > 8 << 20 {
        return None;
    }
    let profile = ColorProfile::new_from_slice(bytes).ok()?;
    let side = 33usize;
    let mut src = Vec::with_capacity(side.pow(3) * 3);
    for i in 0..side.pow(3) {
        for v in [i, i / side, i / (side * side)] {
            src.push(((v % side * 255 + 16) / 32) as u8);
        }
    }
    let mut dst = vec![0; src.len()];
    if profile.profile_class == ProfileClass::DeviceLink {
        if profile.color_space != DataColorSpace::Rgb || profile.pcs != DataColorSpace::Rgb {
            return None;
        }
        let LutWarehouse::Lut(lut) = profile
            .lut_a_to_b_perceptual
            .as_ref()
            .or(profile.lut_a_to_b_colorimetric.as_ref())?
        else {
            return None;
        };
        let n = lut.num_clut_grid_points as usize;
        if lut.num_input_channels != 3 || lut.num_output_channels != 3 || !(2..=65).contains(&n) {
            return None;
        }
        let decode = |v: &LutStore| -> Vec<f32> {
            match v {
                LutStore::Store8(data) => data.iter().map(|v| f32::from(*v) / 255.).collect(),
                LutStore::Store16(data) => data.iter().map(|v| f32::from(*v) / 65535.).collect(),
            }
        };
        let input = decode(&lut.input_table);
        let output = decode(&lut.output_table);
        let grid = decode(&lut.clut_table);
        if input.len() < 6 || output.len() < 6 || grid.len() != 3 * n.pow(3) {
            return None;
        }
        let link = Cube {
            side: n,
            min: [0.; 3],
            max: [1.; 3],
            reverse: true,
            shaper: None,
            samples: grid.chunks_exact(3).map(|v| [v[0], v[1], v[2]]).collect(),
        };
        let sample = |table: &[f32], i: usize, value: u8| {
            let length = table.len() / 3;
            let t = f32::from(value) * (length - 1) as f32 / 255.;
            let lo = (t as usize).min(length - 2);
            let j = i * length + lo;
            ((table[j] + (table[j + 1] - table[j]) * (t - lo as f32)) * 255.).round() as u8
        };
        for (pixel, out) in src.chunks_exact(3).zip(dst.chunks_exact_mut(3)) {
            let val = link.apply(std::array::from_fn(|i| sample(&input, i, pixel[i])));
            for i in 0..3 {
                out[i] = sample(&output, i, val[i]);
            }
        }
    } else {
        let srgb = ColorProfile::new_srgb();
        match profile.color_space {
            DataColorSpace::Lab if profile.profile_class == ProfileClass::Abstract => {
                srgb.create_transform_8bit(
                    Layout::Rgb,
                    &ColorProfile::new_lab(),
                    Layout::Rgb,
                    Default::default(),
                )
                .ok()?
                .transform(&src, &mut dst)
                .ok()?;
                std::mem::swap(&mut src, &mut dst);
            }
            DataColorSpace::Rgb => {}
            _ => return None,
        }
        profile
            .create_transform_8bit(Layout::Rgb, &srgb, Layout::Rgb, Default::default())
            .ok()?
            .transform(&src, &mut dst)
            .ok()?;
    }
    Some(Cube {
        side,
        min: [0.; 3],
        max: [1.; 3],
        reverse: false,
        shaper: None,
        samples: dst
            .chunks_exact(3)
            .map(|p| [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.))
            .collect(),
    })
}
