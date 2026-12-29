// SPDX-License-Identifier: MPL-2.0
//! InstanceCount job, Linux players 2021.3.45f2 0x138e312,
//! 2022.3.62f3 0x13df4b3, 2023.2.22f1 0x13990e3, 6000.7 0x176da5a.
//! Every accepted instance takes three Rand draws even with jitter off.
use super::*;

struct Rand([u32; 4]);
impl Rand {
    fn new(seed: u32) -> Self {
        let mut s = [seed; 4];
        for i in 1..4 {
            s[i] = s[i - 1].wrapping_mul(0x6c078965).wrapping_add(1);
        }
        Self(s)
    }
    fn draw(&mut self) -> f32 {
        let [a, b, c, d] = self.0;
        let t = a ^ (a << 11);
        let n = t ^ (t >> 8) ^ d ^ (d >> 19);
        self.0 = [b, c, d, n];
        (n & 0x7fffff) as f32 * (1. / 8388607.)
    }
}

// 2023.2: 0x2ff1c0 is a one-based Bayer matrix, indexed x-major.
fn threshold(x: usize, z: usize) -> f32 {
    let mut value = 0;
    for i in 0..3 {
        value = (value << 2) | ((((x ^ z) >> i) & 1) << 1) | ((z >> i) & 1);
    }
    (value as f32 + 0.5) / 64.
}
fn fract(x: f32) -> f32 {
    x - x.floor()
}

// ComputeRandomScatterObjectCount (2023.2 0x1398020): independently
// perturb the two spatial frequencies and round each cell's endpoints.
fn candidates(rng: &mut Rand, rate: f32, x: usize, z: usize, cell_x: f32, cell_z: f32) -> R<usize> {
    if rate <= 0. {
        return Ok(0);
    }
    if !(rate.is_finite() && cell_x > 0. && cell_z > 0.) {
        return Err(host("invalid terrain coverage geometry"));
    }
    let mut axis = |index: usize, cell: f32| {
        let perturbation = ((rng.draw() - 0.5) * rate.min(1.) / cell).clamp(-0.5, 0.5);
        let spacing = 1. / (rate - perturbation + 1e-6).abs();
        let at = |n: usize| (n as f32 * cell / spacing).round();
        (at(index + 1) - at(index)) as usize
    };
    axis(x, cell_x)
        .checked_mul(axis(z, cell_z))
        .ok_or_else(|| host("terrain coverage count overflow"))
}

#[derive(Default)]
pub(super) struct Output {
    pub(super) words: Vec<i32>,
    pub(super) center: Vec3,
    pub(super) extents: Vec3,
}

pub(super) struct Patch {
    pub(super) count: usize,
    pub(super) per: usize,
    pub(super) x: usize,
    pub(super) z: usize,
    pub(super) order: Option<usize>,
    pub(super) cells: Vec<(usize, usize, u8)>,
}

impl Patch {
    pub(super) fn place(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        id: i32,
        layer: usize,
        density: f32,
        d: &Data,
    ) -> R<Output> {
        let old = e.unity_version == "2021.3.45f2";
        let p = serialized::prototype(e, vm, id, layer, old)?;
        let _hold = vm.root(p)?;
        let scaled = old || vm.get_field(p, "m_UseDensityScaling")?.as_i32()? != 0;
        let density = if scaled { density } else { 1. };
        if density == 0. {
            return Ok(Output::default());
        }
        let coverage_mode = !old && props::get_num(e, id, MODE, 0.)? as i32 == 0;
        if !(0.0..=1.0).contains(&density) {
            return Err(host("unsupported terrain density"));
        }
        let seed = vm.get_field(p, "m_NoiseSeed")?.as_i32()? as u32;
        let seed = if seed == 0 {
            let plane = self
                .order
                .ok_or_else(|| host("seed fallback requires native patch layer order"))?;
            (plane * self.per * self.per) as u32
        } else {
            seed
        };
        let min_w = vm.get_field(p, "m_MinWidth")?.as_f32()?;
        let min_h = vm.get_field(p, "m_MinHeight")?.as_f32()?;
        let max_w = vm.get_field(p, "m_MaxWidth")?.as_f32()?;
        let max_h = vm.get_field(p, "m_MaxHeight")?.as_f32()?;
        let spread = vm.get_field(p, "m_NoiseSpread")?.as_f32()?;
        if ![min_w, min_h, max_w, max_h]
            .iter()
            .all(|&v| v.is_finite() && v > 0.)
            || !spread.is_finite()
        {
            return Err(host("invalid terrain detail dimensions or noise spread"));
        }
        if vm.get_field(p, "m_UseInstancing")?.as_i32()? == 0 {
            return Err(host("terrain placement requires an instanced mesh"));
        }
        let align = if old {
            0.
        } else {
            vm.get_field(p, "m_AlignToGround")?.as_f32()?.clamp(0., 1.)
        };
        let padding = vm.get_field(p, "m_HoleEdgePadding")?.as_f32()?.max(0.);
        let legacy = old
            || props::num(
                e.settings()?
                    .quality
                    .active
                    .get("useLegacyDetailDistribution"),
            )
            .unwrap_or(0.)
                != 0.;
        let jitter = if legacy {
            0.
        } else {
            vm.get_field(p, "m_PositionJitter")?.as_f32()?
        };
        let prefab = vm.get_field(p, "m_Prototype")?;
        let filter = {
            let w = e.world()?;
            let id = w.id(&prefab)?;
            w.go(id)?
                .components
                .iter()
                .copied()
                .find(|&c| w.obj(c).is_ok_and(|o| o.class == 33))
                .ok_or_else(|| host("detail mesh has no MeshFilter"))?
        };
        let asset = props::object_id(e, vm, filter, "m_Mesh")?
            .ok_or_else(|| host("detail mesh is missing"))?;
        let (center, extent) = mesh::mesh(e, asset)?.bounds;
        let dims = size(d);
        // 0x1398c16 radial XZ footprint of the most distant AABB corner.
        let far = center.abs() + extent;
        let footprint = padding * (far.x * far.x + far.z * far.z).sqrt();
        let inv = 1. / (self.count * self.per) as f32;
        let rate = if coverage_mode {
            let frequency = vm.get_field(p, "m_Density")?.as_f32()?;
            density * ((1. / ((max_w + min_w) * (extent.x + extent.x) * 0.5)) * frequency)
        } else {
            0.
        };
        let cell = 1. / self.per as f32 / self.count as f32;
        let patch_seed = ((self.x * self.count + self.z) as u32)
            .wrapping_mul(0x3f5)
            .wrapping_add(seed);
        let mut out = Output::default();
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(-f32::MAX);
        for &(x, z, n) in &self.cells {
            let seed = patch_seed.wrapping_add((z * self.per + x) as u32);
            let mut rng = Rand::new(seed);
            let count = if coverage_mode {
                candidates(&mut rng, rate, x, z, dims.x * cell, dims.z * cell)?
            } else {
                (n as f32 * density + threshold(x, z)) as usize
            };
            if count == 0 {
                continue;
            }
            if count > crate::MAX_OBJECTS - out.words.len() / 6 {
                return Err(host("terrain transform array exceeds guest budget"));
            }
            let chance = (n as f32 / 255.).powi(2);
            let offset = seed % 4095 + 2 + 255 * z as u32;
            for i in 0..count {
                if coverage_mode && rng.draw() > chance {
                    continue;
                }
                let pos = |patch: usize, cell: usize, alpha: f32, random: f32| {
                    let base = (patch as f32 + cell as f32 / self.per as f32) / self.count as f32;
                    if old {
                        return base + random * inv;
                    }
                    let shift = if legacy {
                        random
                    } else {
                        let r2 = fract((offset + i as u32) as f32 * alpha + 0.5);
                        fract(r2 - jitter * ((random - 0.5) / (count as f32).sqrt()))
                    };
                    fract(base + shift * inv)
                };
                let u = pos(self.x, x, 0.7548776, rng.draw());
                let v = pos(self.z, z, 0.56984025, rng.draw());
                let point = Vec3::new(u * dims.x, sample(d, u, v), v * dims.z);
                // Same 2D gradient and 512-int permutation as Mathf:
                // table at 0x310440, 0x2d19c0, 0x2ed3c0, 0x46e9b0 in
                // 2021.3, 2022.3, 2023.2 and 6000.7 respectively.
                // 2023.2 0x1399742 / 0x1399815 interpolate both axes
                // from one world-space sample, independent of noiseSeed.
                let t = crate::native::bind::runtime::perlin(point.x * spread, point.z * spread);
                let width = min_w * (1. - t) + max_w * t;
                let height = min_h * (1. - t) + max_h * t;
                let scale = Vec3::new(width, height, width);
                let angle = rng.draw() * std::f32::consts::PI;
                // The RNG advances even when a hole rejects this candidate.
                if surface::intersects_hole(d, u, v, footprint * width, dims) {
                    continue;
                }
                let (s, c) = angle.sin_cos();
                let mut q = glam::Quat::from_xyzw(0., s, 0., c);
                if align > 0. {
                    // 0x139985e..0x13999e8: from Up to Slerp(Up,N,a),
                    // then compose with local yaw. N always faces upward.
                    let n = surface::normal(d, u, v);
                    let axis = Vec3::Y.cross(n);
                    if let Some(axis) = axis.try_normalize() {
                        let tilt =
                            glam::Quat::from_axis_angle(axis, n.y.clamp(0., 1.).acos() * align);
                        q = tilt * q;
                    }
                }
                let rot = glam::Mat3::from_quat(q);
                let local_center = point + rot * (center * scale);
                let local_extent = rot.abs() * (extent * scale);
                lo = lo.min(local_center - local_extent);
                hi = hi.max(local_center + local_extent);
                // DetailDatabase extracts column lengths and reconstructs
                // unsigned yaw from the normalized first column (0x13628fd).
                let right = rot.x_axis * width;
                let sxz = right.length();
                let half = ((1. - right.x / sxz) * 0.5).sqrt().asin();
                let yaw = 2.
                    * if right.z > 0. {
                        std::f32::consts::PI - half
                    } else {
                        half
                    };
                out.words.extend(
                    [
                        point.x,
                        point.y,
                        point.z,
                        sxz,
                        (rot.y_axis * height).length(),
                        yaw,
                    ]
                    .map(|v| v.to_bits() as i32),
                );
            }
        }
        if !out.words.is_empty() {
            out.center = (lo + hi) * 0.5;
            out.extents = (hi - lo) * 0.5;
        }
        Ok(out)
    }
}
