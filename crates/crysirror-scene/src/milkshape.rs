// SPDX-License-Identifier: MPL-2.0
//! MilkShape 3D 3/4, Blitz3D and DirectX .x skeletal meshes. Joint transforms are local, vertex
//! positions are in model space at bind time. See CMS3DMeshFileLoader.cpp
//! in the Irrlicht tree shipped in kirikiri2 dec49af9.
mod interchange;
pub use interchange::{DirectXAsset, DirectXClip};
use crate::vertex_animation::Triangle;
use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Mat4, Quat, Vec3};
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (x, y) = self.0.split_at_checked(n).context("short MS3D stream")?;
        self.0 = y;
        Ok(x)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn short(&mut self) -> Result<usize> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?) as usize)
    }
    fn int(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?) as usize)
    }
    fn f(&mut self) -> Result<f32> {
        let f = f32::from_le_bytes(self.take(4)?.try_into()?);
        ensure!(f.is_finite(), "invalid float");
        Ok(f)
    }
    fn v(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.f()?, self.f()?, self.f()?))
    }
    fn name(&mut self) -> Result<String> {
        Ok(
            String::from_utf8_lossy(self.take(32)?.split(|v| *v == 0).next().unwrap_or_default())
                .into_owned(),
        )
    }
}
fn rotation(v: Vec3) -> Quat {
    Quat::from_euler(EulerRot::ZYX, v.z, v.y, v.x)
}
pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    bind: Mat4,
    inv: Mat4,
    scales: Vec<(f32, Vec3)>,
    angles: Vec<(f32, Quat)>,
    positions: Vec<(f32, Vec3)>,
}
pub struct Model {
    pub joints: Vec<Joint>,
    pub fps: f32,
    pub frames: usize,
    vertices: Vec<(Vec3, Vec<(usize, f32)>)>,
    faces: Vec<[(usize, [f32; 2]); 3]>,
    order: Vec<usize>,
}
fn keys<T: Copy>(a: &[(f32, T)], f: f32, def: T, mix: impl Fn(T, T, f32) -> T) -> T {
    match a.partition_point(|p| p.0 <= f) {
        0 => a.first().map_or(def, |x| x.1),
        n if n == a.len() => a[n - 1].1,
        n => {
            let (t, x) = a[n - 1];
            let (u, y) = a[n];
            mix(x, y, (f - t) / (u - t))
        }
    }
}
impl Model {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= 64 << 20, "skeletal mesh too large");
        if bytes.starts_with(b"BB3D") || bytes.starts_with(b"xof ") {
            return interchange::parse(bytes);
        }
        let mut r = Reader(bytes);
        ensure!(
            bytes.len() <= 64 << 20 && r.take(10)? == b"MS3D000000",
            "invalid MS3D header"
        );
        let ver = r.int()?;
        ensure!(matches!(ver, 3 | 4), "MS3D version");
        let mut vertices = Vec::new();
        for _ in 0..r.short()? {
            r.byte()?;
            let p = r.v()?;
            let bone = r.byte()?;
            r.byte()?;
            vertices.push((p, [(bone, 1.), (255, 0.), (255, 0.), (255, 0.)]));
        }
        let mut faces = Vec::new();
        for _ in 0..r.short()? {
            r.short()?;
            let ids = [r.short()?, r.short()?, r.short()?];
            ensure!(ids.iter().all(|i| *i < vertices.len()), "MS3D vertex index");
            r.take(36)?;
            let u = r.v()?.to_array();
            let v = r.v()?.to_array();
            r.take(2)?;
            faces.push(std::array::from_fn(|i| (ids[i], [u[i], v[i]])));
        }
        ensure!(!faces.is_empty(), "empty MS3D mesh");
        for _ in 0..r.short()? {
            r.take(33)?;
            let n = r.short()?;
            r.take(n * 2 + 1)?;
        }
        let mats = r.short()?;
        r.take(mats * 361)?;
        let fps = r.f()?;
        r.f()?;
        let frames = r.int()?.max(1);
        ensure!(fps > 0. && frames <= 1_000_000, "invalid animation timing");
        let count = r.short()?;
        ensure!(count <= 256, "too many MS3D joints");
        let mut joints = Vec::new();
        let mut parents = Vec::new();
        for _ in 0..count {
            r.byte()?;
            let name = r.name()?;
            parents.push(r.name()?);
            let rot = rotation(r.v()?);
            let pos = r.v()?;
            let nr = r.short()?;
            let np = r.short()?;
            let mut angles = vec![];
            let mut positions = vec![];
            for _ in 0..nr {
                angles.push((r.f()? * fps, rot * rotation(r.v()?)));
            }
            for _ in 0..np {
                positions.push((r.f()? * fps, pos + r.v()?));
            }
            angles.sort_by(|a, b| a.0.total_cmp(&b.0));
            positions.sort_by(|a, b| a.0.total_cmp(&b.0));
            joints.push(Joint {
                name,
                parent: None,
                bind: Mat4::from_rotation_translation(rot, pos),
                inv: Mat4::IDENTITY,
                scales: Vec::new(),
                angles,
                positions,
            });
        }
        for (i, parent) in parents.iter().enumerate() {
            if !parent.is_empty() {
                joints[i].parent = Some(
                    joints
                        .iter()
                        .position(|j| &j.name == parent)
                        .context("MS3D joint parent")?,
                )
            }
        }
        let mut order = vec![];
        let mut world = vec![None; count];
        while order.len() < count {
            let before = order.len();
            for (i, j) in joints.iter_mut().enumerate() {
                if world[i].is_some() {
                    continue;
                }
                let mut m = j.bind;
                if let Some(k) = j.parent {
                    let Some(p) = world[k] else { continue };
                    m = p * m;
                }
                world[i] = Some(m);
                j.inv = m.inverse();
                order.push(i)
            }
            ensure!(before != order.len(), "joint cycle");
        }
        if ver == 4 && !r.0.is_empty() && r.int()? == 1 {
            for group in 0..4 {
                let comments = r.int()?;
                ensure!(comments <= 65536, "comment limit");
                for _ in 0..comments {
                    if group != 3 {
                        r.int()?;
                    }
                    let len = r.int()?;
                    r.take(len)?;
                }
            }
            if !r.0.is_empty() {
                let v = r.int()?;
                ensure!((1..=3).contains(&v), "MS3D extra version");
                for (_, w) in &mut vertices {
                    let e = r.take(if v == 1 { 6 } else { 10 })?;
                    let total = e[3..6].iter().map(|x| *x as usize).sum::<usize>();
                    if total == 0 {
                        continue;
                    }
                    ensure!(total <= 100, "MS3D weight total");
                    w[0].1 = e[3] as f32 / 100.;
                    w[1] = (e[0], e[4] as f32 / 100.);
                    w[2] = (e[1], e[5] as f32 / 100.);
                    w[3] = (e[2], (100 - total) as f32 / 100.);
                }
            }
        }
        for (_, weights) in &vertices {
            ensure!(
                weights
                    .iter()
                    .all(|&(idx, w)| idx == 255 || w == 0. || (idx as usize) < count),
                "MS3D joint index"
            );
        }
        Ok(Self {
            joints,
            fps,
            frames,
            vertices: vertices
                .into_iter()
                .map(|(p, weights)| {
                    (
                        p,
                        weights
                            .into_iter()
                            .filter(|&(id, w)| id != 255 && w > 0.)
                            .map(|(id, w)| (usize::from(id), w))
                            .collect(),
                    )
                })
                .collect(),
            faces,
            order,
        })
    }
    pub fn pose(&self, frame: f32) -> Vec<Mat4> {
        self.joints
            .iter()
            .map(|j| {
                let (scale, rot, pos) = j.bind.to_scale_rotation_translation();
                Mat4::from_scale_rotation_translation(
                    keys(&j.scales, frame, scale, Vec3::lerp),
                    keys(&j.angles, frame, rot, Quat::slerp),
                    keys(&j.positions, frame, pos, Vec3::lerp),
                )
            })
            .collect()
    }
    pub fn skin(&self, local: &[Mat4]) -> Result<Vec<Triangle>> {
        ensure!(
            local.len() == self.joints.len() && local.iter().all(|m| m.is_finite()),
            "invalid skeletal pose"
        );
        let mut world = vec![Mat4::IDENTITY; local.len()];
        for &i in &self.order {
            world[i] = self.joints[i]
                .parent
                .map_or(local[i], |p| world[p] * local[i]);
        }
        for (m, j) in world.iter_mut().zip(&self.joints) {
            *m *= j.inv;
        }
        let points: Vec<_> = self
            .vertices
            .iter()
            .map(|(p, w)| {
                let mut value = Vec3::ZERO;
                let mut sum = 0.;
                for &(id, f) in w {
                    if f > 0. {
                        value += world[id].transform_point3(*p) * f;
                        sum += f;
                    }
                }
                if sum > 0. { value / sum } else { *p }
            })
            .collect();
        Ok(self
            .faces
            .iter()
            .map(|face| face.map(|(i, uv)| (points[i].to_array(), uv)))
            .collect())
    }
}
