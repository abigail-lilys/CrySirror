// SPDX-License-Identifier: MPL-2.0
//! Built-in UI/Default material on the shared triangle rasterizer.
use super::*;
use crate::native::render::static_world::project_color;
use crysirror_image::color::{linear_to_srgb8, srgb8_to_linear};

#[derive(Clone, Copy)]
pub(super) struct Ui {
    tint: Vec4,
    add: Vec4,
    clip: Option<Vec4>,
    softness: Vec2,
    alpha_test: bool,
    channels: u8,
    ztest: i32,
    compare: i32,
    reference: u8,
    operation: i32,
    read_mask: u8,
    write_mask: u8,
    modern: bool,
    quantize: bool,
    gamma_vertex: bool,
}

impl Ui {
    pub(super) fn new(
        version: &str,
        linear: bool,
        m: &MaterialData,
        float: impl Fn(&str) -> Option<f32>,
        vector: impl Fn(&str, Vec4) -> Vec4,
    ) -> Self {
        let mut numbers = version
            .split(['.', 'a', 'b', 'f', 'p'])
            .map(|s| s.parse::<u32>().unwrap_or(0));
        let release = (
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
            numbers.next().unwrap_or(0),
        );
        let mut tint = vector("_Color", Vec4::ONE);
        for i in 0..3 {
            tint[i] = project_color(tint[i], linear);
        }
        let keyword = |name: &str| m.keywords.iter().any(|k| k == name);
        Self {
            tint,
            add: vector("_TextureSampleAdd", Vec4::ZERO),
            clip: keyword("UNITY_UI_CLIP_RECT").then(|| {
                vector("_ClipRect", Vec4::ZERO).clamp(Vec4::splat(-2e10), Vec4::splat(2e10))
            }),
            softness: Vec2::new(
                float("_UIMaskSoftnessX")
                    .or_else(|| float("_MaskSoftnessX"))
                    .unwrap_or(0.),
                float("_UIMaskSoftnessY")
                    .or_else(|| float("_MaskSoftnessY"))
                    .unwrap_or(0.),
            ),
            alpha_test: keyword("UNITY_UI_ALPHACLIP"),
            channels: float("_ColorMask").unwrap_or(15.) as u8,
            ztest: float("unity_GUIZTestMode").unwrap_or(4.) as i32,
            compare: float("_StencilComp").unwrap_or(8.) as i32,
            reference: float("_Stencil").unwrap_or(0.) as u8,
            operation: float("_StencilOp").unwrap_or(0.) as i32,
            read_mask: float("_StencilReadMask").unwrap_or(255.) as u8,
            write_mask: float("_StencilWriteMask").unwrap_or(255.) as u8,
            modern: release.0 >= 2020,
            quantize: release >= (2021, 3, 1),
            gamma_vertex: linear && float("_UIVertexColorAlwaysGammaSpace").unwrap_or(0.) != 0.,
        }
    }

    pub(super) fn passes(self, z: f32, previous: f32) -> bool {
        Self::test(self.ztest, z, previous)
    }
    pub(super) fn needs_stencil(self) -> bool {
        self.compare != 0 && (self.compare != 8 || self.operation != 0)
    }
    fn apply(self, dst: &mut u8) -> bool {
        if self.compare == 0 {
            return true;
        }
        if !Self::test(
            self.compare,
            self.reference & self.read_mask,
            *dst & self.read_mask,
        ) {
            return false;
        }
        let result = match self.operation {
            1 => 0,
            2 => self.reference,
            3 => dst.saturating_add(1),
            4 => dst.saturating_sub(1),
            5 => !*dst,
            6 => dst.wrapping_add(1),
            7 => dst.wrapping_sub(1),
            _ => *dst,
        };
        *dst = (*dst & !self.write_mask) | (result & self.write_mask);
        true
    }
    fn test<T: PartialOrd>(mode: i32, z: T, previous: T) -> bool {
        match mode {
            1 => false,
            2 => z < previous,
            3 => z == previous,
            4 => z <= previous,
            5 => z > previous,
            6 => z != previous,
            7 => z >= previous,
            _ => true,
        }
    }

    pub(super) fn attributes(
        self,
        raw: [f32; 4],
        uv: Vec2,
        pos: Vec3,
        clip_w: f32,
        screen_scale: Vec2,
    ) -> [f32; 10] {
        let mut color = Vec4::from_array(raw);
        if self.gamma_vertex {
            for i in 0..3 {
                color[i] = project_color(color[i], true);
            }
        }
        color *= self.tint;
        let scale = if self.clip.is_some() && self.modern {
            (self.softness + Vec2::splat(4. * clip_w.abs()) / screen_scale)
                .max(Vec2::splat(1e-20))
                .recip()
        } else {
            Vec2::ZERO
        };
        [
            color.x, color.y, color.z, uv.x, uv.y, color.w, pos.x, pos.y, scale.x, scale.y,
        ]
    }

    pub(super) fn shade(
        self,
        a: [f32; 10],
        texel: [f32; 4],
        pixel: &mut [u8],
        srgb: bool,
        stencil: Option<&mut u8>,
    ) {
        let mut vertex = Vec4::new(a[0], a[1], a[2], a[5]);
        if self.quantize {
            vertex.w = (vertex.w * 255.).round_ties_even() / 255.;
        }
        let mut src = (Vec4::from_array(texel) + self.add) * vertex;
        if let Some(rect) = self.clip {
            let p = Vec2::new(a[6], a[7]);
            let d = (p - Vec2::new(rect.x, rect.y)).min(Vec2::new(rect.z, rect.w) - p);
            if self.modern {
                let factor = (2. * d * Vec2::new(a[8], a[9])).clamp(Vec2::ZERO, Vec2::ONE);
                src.w *= factor.x * factor.y;
            } else if d.min_element() < 0. {
                return;
            }
        }
        if self.alpha_test && src.w < 0.001 {
            return;
        }
        // UI/Default has Keep on stencil/depth failure. A discarded
        // fragment must not alter the mask, even with ColorMask 0.
        if let Some(dst) = stencil
            && !self.apply(dst)
        {
            return;
        }
        let alpha = src.w.clamp(0., 1.);
        for i in 0..4 {
            if self.channels & (8 >> i) == 0 {
                continue;
            }
            let nonlinear = i != 3 && srgb;
            let dst = if nonlinear {
                srgb8_to_linear(pixel[i])
            } else {
                pixel[i] as f32 / 255.
            };
            // Pre-2020 Blend SrcAlpha multiplies the alpha channel too.
            let contribution = if self.modern && i == 3 {
                alpha
            } else {
                src[i] * alpha
            };
            let out = contribution + dst * (1. - alpha);
            pixel[i] = if nonlinear {
                linear_to_srgb8(out)
            } else {
                (out.clamp(0., 1.) * 255.).round() as u8
            };
        }
    }
}

#[test]
fn alpha_modes_mask_and_srgb() {
    let m = MaterialData::default();
    let ui = |version| Ui::new(version, false, &m, |_| None, |_, v| v);
    let a = [1., 0., 0., 0., 0., 128. / 255., 0., 0., 1., 1.];
    let mut pixel = [0; 4];
    ui("2019.4.9f1").shade(a, [1.; 4], &mut pixel, false, None);
    assert_eq!(pixel, [128, 0, 0, 64]);
    let mut modern = ui("6000.7.0f1");
    pixel = [0, 255, 0, 0];
    modern.shade(a, [1.; 4], &mut pixel, true, None);
    assert_eq!(pixel, [188, 187, 0, 128]);
    modern.channels = 1;
    modern.clip = Some(Vec4::new(-1., -1., 0.25, 1.));
    pixel = [0, 31, 0, 0];
    modern.shade(a, [1.; 4], &mut pixel, false, None);
    assert_eq!(pixel, [0, 31, 0, 64]);
    modern.channels = 15;
    modern.alpha_test = true;
    modern.operation = 2;
    modern.reference = 5;
    modern.write_mask = 7;
    let mut stencil = 0xf0;
    modern.add = Vec4::X * 1000.;
    modern.shade(
        a,
        [0., 0., 0., 0.001],
        &mut pixel,
        false,
        Some(&mut stencil),
    );
    assert_eq!(stencil, 0xf0);
    modern.channels = 0;
    modern.shade(a, [1.; 4], &mut pixel, false, Some(&mut stencil));
    assert_eq!(stencil, 0xf5);
    assert_eq!(pixel, [0, 31, 0, 64]);
}
