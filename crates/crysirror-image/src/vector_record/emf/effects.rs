// SPDX-License-Identifier: MPL-2.0
//! MS-EMFPLUS §§2.1.3.1, 2.2.3. Serialized GUIDs use mixed endian
//! Windows packet order. No code or external class is instantiated.
use super::*;
use crate::{
    integer_color::RgbaColorMatrix,
    rgb_lut::{RgbLookup, RgbLookupProfile},
    triangular_blur::TriangularBlur,
};

pub(super) struct Effect {
    pub data: Arc<[u8]>,
    pub padding: u32,
}

fn lookup([red, green, blue]: [Vec<u8>; 3]) -> ImageEffect {
    ImageEffect::RgbLookup {
        spec: RgbLookup {
            red,
            green,
            blue,
            profile: RgbLookupProfile::StraightRgba,
        },
    }
}
fn levels(high: i32, mid: i32, shadow: i32) -> ImageEffect {
    let black = shadow as f32 / 100.;
    let white = high as f32 / 100.;
    let exponent = 2f32.powf(-mid as f32 / 50.);
    let table: Vec<_> = (0..256)
        .map(|i| {
            let v = (i as f32 / 255. - black) / (white - black).max(1. / 255.);
            (255. * v.clamp(0., 1.).powf(exponent)).round() as u8
        })
        .collect();
    lookup([table.clone(), table.clone(), table])
}
fn curve(which: usize, channel: usize, n: i32) -> ImageEffect {
    let adjust = |v: f32| {
        let a = n as f32 / 100.;
        let byte = n as f32 / 255.;
        match which {
            0 => v + byte,
            1 => v * 2f32.powf(byte),
            2 => {
                0.5 + (v - 0.5)
                    * if a > 0. {
                        1. / (1. - a).max(0.001)
                    } else {
                        1. + a
                    }
            }
            3 => v + a * v * v,
            4 => v + a * (1. - v) * (1. - v),
            5 => v.powf(2f32.powf(-2. * a)),
            6 => v / byte.max(1. / 255.),
            7 => (v - byte) / (1. - byte).max(1. / 255.),
            _ => unreachable!(),
        }
    };
    lookup(std::array::from_fn(|c| {
        (0..=255u8)
            .map(|i| {
                if channel == 0 || channel == c + 1 {
                    (255. * adjust(f32::from(i) / 255.)).round().clamp(0., 255.) as u8
                } else {
                    i
                }
            })
            .collect()
    }))
}

pub(super) fn read(mut record: Input) -> Result<Effect> {
    let a = record.dword()?;
    let b = record.word()?;
    let c = record.word()?;
    let d = u64::from_be_bytes(record.take(8)?.try_into()?);
    let guid =
        (u128::from(a) << 96) | (u128::from(b) << 80) | (u128::from(c) << 64) | u128::from(d);
    let n = record.count(1 << 16)?;
    ensure!(n == record.0.len(), "invalid image effect length");
    let mut r = record;
    let signed = |r: &mut Input, lo: i32, hi: i32| -> Result<i32> {
        let v = r.dword()? as i32;
        ensure!((lo..=hi).contains(&v), "image adjustment out of range");
        Ok(v)
    };
    let percent = |r: &mut Input| signed(r, -100, 100);
    let mut padding = 0;
    let mut ops = vec![];
    let effect = match guid {
        0x633c80a4_1843_482b_9ef2_be2834c5fdd4 => {
            let radius = r.float()?;
            ensure!((0.0..=255.).contains(&radius), "invalid blur radius");
            let radius = radius.ceil() as u8;
            if r.count(1)? == 1 {
                padding = u32::from(radius);
            }
            ImageEffect::TriangularBlur {
                spec: TriangularBlur {
                    radius: [radius; 2],
                    padding: [padding; 4],
                    math: Default::default(),
                },
            }
        }
        0xd3a1dbe1_8ec4_4c17_9f4c_ea97ad1c343d => ImageEffect::BrightnessContrast {
            brightness: signed(&mut r, -255, 255)?,
            contrast: percent(&mut r)?,
        },
        0x537e597d_251e_48da_9664_29ca496b70f8 => {
            let offsets = [percent(&mut r)?, percent(&mut r)?, percent(&mut r)?];
            lookup(offsets.map(|delta| {
                (0..256)
                    .map(|v| (v + delta * 255 / 100).clamp(0, 255) as u8)
                    .collect()
            }))
        }
        0xdd6a0022_58e4_4a67_9d9b_d48eb881a53d => {
            let which = r.count(7)?;
            let channel = r.count(3)?;
            let value = match which {
                0 | 1 => signed(&mut r, -255, 255)?,
                6 | 7 => signed(&mut r, 0, 255)?,
                _ => percent(&mut r)?,
            };
            curve(which, channel, value)
        }
        0xa7ce72a9_0f7f_40d7_b3cc_d0c02d5c3212 => {
            let blue = r.take(256)?.to_vec();
            let green = r.take(256)?.to_vec();
            let red = r.take(256)?.to_vec();
            ops.push(lookup([red, green, blue]));
            ImageEffect::AlphaLookup {
                table: r.take(256)?.to_vec(),
            }
        }
        0x718f2615_7933_40e3_a511_5f68fe14dd74 => {
            let m = r.floats::<25>()?;
            let matrix = std::array::from_fn(|out| std::array::from_fn(|i| m[i * 5 + out]));
            ImageEffect::RgbaColorMatrix {
                spec: RgbaColorMatrix { matrix },
            }
        }
        0x8b2dd6c3_eb07_4d87_a5f0_7108e26a9c5f => ImageEffect::HslModulate {
            hue: signed(&mut r, -180, 180)?,
            saturation: percent(&mut r)?,
            luminance: percent(&mut r)?,
            rect: None,
        },
        0x99c354ec_2a31_4f3a_8c34_17a803b33a25 => levels(
            signed(&mut r, 0, 100)?,
            percent(&mut r)?,
            signed(&mut r, 0, 100)?,
        ),
        0x74d29d05_69a4_4266_9549_3cc52836b632 => {
            let count = r.count(1024)?;
            let mut areas = Vec::with_capacity(count);
            for _ in 0..count {
                areas.push([
                    r.dword()? as i32,
                    r.dword()? as i32,
                    r.dword()? as i32,
                    r.dword()? as i32,
                ]);
            }
            ImageEffect::RedEyeCorrection { areas }
        }
        0x63cbf3ee_c526_402c_8f71_62c540bf5142 => ImageEffect::UnsharpMask {
            radius: r.float()?,
            amount: r.float()? / 100.,
        },
        0x1077af00_2848_4441_9489_44ad4c2d7a2c => {
            let hue = signed(&mut r, -180, 180)?;
            let amount = percent(&mut r)?;
            let angle = (240 + hue + if amount < 0 { 180 } else { 0 }).rem_euclid(360);
            ImageEffect::Colorize {
                hue: (angle * 255 / 360) as u8,
                saturation: 255,
                blend: f64::from(amount.abs()) / 100.,
            }
        }
        _ => bail!("unknown image effect GUID {guid:032x}"),
    };
    ensure!(r.0.is_empty(), "trailing image effect data");
    ops.push(effect);
    for op in &ops {
        op.validate()?;
    }
    Ok(Effect {
        data: serde_json::to_vec(&ops)?.into(),
        padding,
    })
}
