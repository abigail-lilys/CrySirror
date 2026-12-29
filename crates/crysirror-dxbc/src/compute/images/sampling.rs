// SPDX-License-Identifier: MPL-2.0
//! Explicit-LOD sampling and four-texel gathers for 2D and 2D array SRVs.
//! Address offsets are in texels at each mip and precede addressing.
//! The array coordinate is never normalized or filtered.
use super::*;

#[derive(Clone, Copy)]
pub enum Filter {
    Point,
    Bilinear,
    Trilinear,
}

#[derive(Clone, Copy)]
pub enum AddressMode {
    Repeat,
    Clamp,
    Mirror,
    MirrorOnce,
}

#[derive(Clone, Copy)]
pub struct Sampler {
    pub filter: Filter,
    pub u: AddressMode,
    pub v: AddressMode,
}

impl AddressMode {
    fn texel(self, n: i64, extent: i64) -> u32 {
        (match self {
            Self::Repeat => n.rem_euclid(extent),
            Self::Clamp => n.clamp(0, extent - 1),
            Self::Mirror => {
                let x = n.rem_euclid(2 * extent);
                x.min(2 * extent - 1 - x)
            }
            Self::MirrorOnce => if n < 0 { !n } else { n }.min(extent - 1),
        }) as u32
    }
}

type Pixel = [f32; 4];

fn mix(a: Pixel, b: Pixel, f: f32) -> Pixel {
    // A tap with zero weight must not introduce a neighboring NaN.
    if f == 0.0 {
        return a;
    }
    if f == 1.0 {
        return b;
    }
    std::array::from_fn(|i| a[i] * (1.0 - f) + b[i] * f)
}
impl Image {
    fn footprint(
        &self,
        s: Sampler,
        position: Pixel,
        mip: usize,
        offset: [i8; 3],
    ) -> ([u32; 3], [u32; 2], [f32; 2]) {
        let z = position[2]
            .round_ties_even()
            .max(0.0)
            .min((self.layers.unwrap_or(1) - 1) as f32) as u32;
        let (width, height) = self.size(mip);
        let axis = |i: usize, size: usize, mode: AddressMode| {
            let bias = if matches!(s.filter, Filter::Point) {
                0.0
            } else {
                0.5
            };
            let x = position[i] as f64 * size as f64 + f64::from(offset[i]) - bias;
            let n = x.floor() as i64;
            let f = if x.is_finite() {
                (x - x.floor()) as f32
            } else {
                0.
            };
            (
                mode.texel(n, size as i64),
                mode.texel(n.saturating_add(1), size as i64),
                f,
            )
        };
        let (x, r, fx) = axis(0, width, s.u);
        let (y, b, fy) = axis(1, height, s.v);
        ([x, y, z], [r, b], [fx, fy])
    }

    fn gather(&self, mut s: Sampler, position: Pixel, offset: [i8; 3], component: usize) -> Vec4 {
        s.filter = Filter::Bilinear;
        let ([x, y, z], [r, b], _) = self.footprint(s, position, 0, offset);
        // SM5 orders the four raw values counterclockwise from bottom left.
        [(x, b), (r, b), (r, y), (x, y)].map(|(u, v)| self.load([u, v, z, 0], 0)[component])
    }

    fn sample(&self, s: Sampler, position: Pixel, lod: f32, offset: [i8; 3]) -> Pixel {
        let level = |mip: usize| {
            let ([x, y, z], [r, b], [fx, fy]) = self.footprint(s, position, mip, offset);
            let tap = |i, j| self.load([i, j, z, 0], mip).map(f32::from_bits);
            if matches!(s.filter, Filter::Point) {
                return tap(x, y);
            }
            let row = |j| mix(tap(x, j), tap(r, j), fx);
            mix(row(y), row(b), fy)
        };
        let last = self.levels.len() - 1;
        let mip = lod.max(0.).min(last as f32);
        if !matches!(s.filter, Filter::Trilinear) {
            return level(mip.round_ties_even() as usize);
        }
        let n = mip as usize;
        let base = level(n);
        if n == last || mip.fract() == 0. {
            base
        } else {
            mix(base, level(n + 1), mip.fract())
        }
    }
}

impl Declarations {
    pub(in crate::compute) fn sample(
        &self,
        t: &mut Thread<'_>,
        ins: &crate::decode::Instruction,
        images: &Images,
    ) -> Result<()> {
        let [dst, addr, res, state, rest @ ..] = ins.operands.as_slice() else {
            bail!("sampling operands")
        };
        ensure!(
            res.ty == Reg::Resource && self.inputs.contains(&res.reg()),
            "sampling missing SRV"
        );
        ensure!(
            state.ty == Reg::Sampler && self.samplers.contains(&state.reg()),
            "undeclared sampler"
        );
        let image = &images.inputs[&res.reg()];
        let position = t.read_float_bits(addr)?.map(f32::from_bits);
        let sampler = images.samplers[&state.reg()];
        if ins.opcode == 109 {
            let values = image.gather(
                sampler,
                position,
                ins.offsets.0,
                state.swizzle()[0] as usize,
            );
            return t.write(dst, res.swizzle().map(|lane| values[lane as usize]));
        }
        let [lod] = rest else {
            bail!("sample_l operands")
        };
        ensure!(
            !matches!(image.encoding, Encoding::Uint | Encoding::Sint),
            "sample_l requires a floating-point view"
        );
        let mip = f32::from_bits(t.read_float_bits(lod)?[0]);
        let color = image.sample(sampler, position, mip, ins.offsets.0);
        t.write(
            dst,
            res.swizzle()
                .map(|c| {
                    let f = color[c as usize];
                    if ins.saturate { f.max(0.).min(1.) } else { f }
                })
                .map(f32::to_bits),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AddressMode::*;
    use Filter::*;
    #[test]
    fn normalized_sample_array_rounding_and_lod() {
        let image = Image {
            width: 2,
            height: 2,
            layers: Some(3),
            channels: 1,
            encoding: Encoding::Float,
            levels: vec![
                (0..12).map(|n| [(n as f32).to_bits(), 0, 0, 0]).collect(),
                [12., 20., 28.]
                    .map(|v: f32| [v.to_bits(), 0, 0, 0])
                    .to_vec(),
            ],
        };
        let point = Sampler {
            filter: Point,
            u: Repeat,
            v: Clamp,
        };
        assert_eq!(
            image
                .gather(point, [0.5, 0.5, 1., 0.], [0; 3], 0)
                .map(f32::from_bits),
            [6., 7., 5., 4.]
        );
        assert_eq!(
            image
                .gather(point, [0.5, 0.5, 1., 0.], [1, -1, 0], 0)
                .map(f32::from_bits),
            [5., 4., 4., 5.]
        );
        let get = |filter, u, x, y, z, lod, off| {
            image.sample(
                Sampler {
                    filter,
                    u,
                    v: Clamp,
                },
                [x, y, z, 0.],
                lod,
                [off, 0, 0],
            )
        };
        assert_eq!(
            get(Bilinear, Clamp, 0.5, 0.5, 0.5, 0., 0),
            [1.5, 0., 0., 1.]
        );
        assert_eq!(get(Trilinear, Clamp, 0.5, 0.5, 1.5, 0.25, 0)[0], 14.125);
        assert_eq!(get(Point, Repeat, -0.25, 0., -1., -3., 0)[0], 1.);
        assert_eq!(get(Point, Mirror, -0.25, 1., 0., 0., 0)[0], 2.);
        assert_eq!(get(Point, MirrorOnce, -1.75, 1., 0., 0., 0)[0], 3.);
        assert_eq!(get(Bilinear, Repeat, 1., 1., 1., 0., 0)[0], 6.5);
        assert_eq!(get(Bilinear, Clamp, 1., 1., 1., 0., 0)[0], 7.);
        assert_eq!(get(Bilinear, Clamp, 0.75, 1., 1., 0., -1)[0], 6.);
        assert_eq!(get(Trilinear, Repeat, 0.25, 0.25, 1., 0.5, 1)[0], 12.5);
        assert_eq!(get(Point, Clamp, 1., 1., 9., 10., 0)[0], 28.);
    }
}
