// SPDX-License-Identifier: MPL-2.0
//! Frame-based rigs from CB3DMeshFileLoader and CXMeshFileLoader (krkr2
//! dec49af9). Both formats animate absolute local channels, unlike MS3D.
use super::*;
mod directx;
pub use directx::{DirectXAsset, DirectXClip};

const LIMIT: usize = 262_144;
#[derive(Default)]
struct Builder {
    x_textures: Vec<Option<String>>,
    x_materials: Vec<Option<usize>>,
    joints: Vec<Joint>,
    offsets: std::collections::BTreeMap<usize, Mat4>,
    rigid: Vec<(std::ops::Range<usize>, usize)>,
    vertices: Vec<(Vec3, Vec<(usize, f32)>)>,
    uv: Vec<[f32; 2]>,
    triangles: Vec<[usize; 3]>,
    influences: usize,
    samples: usize,
    last: usize,
}
impl Builder {
    fn joint(&mut self, name: String, parent: Option<usize>) -> Result<usize> {
        let id = self.joints.len();
        ensure!(id < 512 && name.len() <= 1024, "skeletal joint limit");
        self.joints.push(Joint {
            name,
            parent,
            bind: Mat4::IDENTITY,
            inv: Mat4::IDENTITY,
            angles: vec![],
            positions: vec![],
            scales: vec![],
        });
        Ok(id)
    }
    fn time(&mut self, t: usize) -> Result<f32> {
        self.samples += 1;
        ensure!(
            t <= 1_000_000 && self.samples <= LIMIT * 2,
            "skeletal key limit"
        );
        self.last = self.last.max(t);
        Ok(t as f32)
    }
    fn vertex(&mut self, p: Vec3, uv: [f32; 2]) -> Result<()> {
        ensure!(
            self.vertices.len() < LIMIT && p.is_finite(),
            "skeletal vertex limit"
        );
        self.vertices.push((p, vec![]));
        self.uv.push(uv);
        Ok(())
    }
    fn influence(&mut self, i: usize, j: usize, w: f32) -> Result<()> {
        self.influences += 1;
        ensure!(
            self.influences <= LIMIT * 4
                && w.is_finite()
                && w >= 0.
                && w <= 1.
                && j < self.joints.len(),
            "invalid influence"
        );
        let v = self.vertices.get_mut(i).context("skin vertex index")?;
        if w > 0. {
            v.1.push((j, w));
        }
        Ok(())
    }
    fn face(&mut self, ids: [usize; 3]) -> Result<()> {
        ensure!(
            self.triangles.len() < 65536 && ids.iter().all(|i| *i < self.vertices.len()),
            "triangle bounds"
        );
        self.triangles.push(ids);
        Ok(())
    }
    fn finish(mut self) -> Result<Model> {
        ensure!(!self.triangles.is_empty(), "empty skeletal mesh");
        let mut order = vec![];
        let mut world = vec![None; self.joints.len()];
        while order.len() < self.joints.len() {
            let before = order.len();
            for (i, j) in self.joints.iter_mut().enumerate() {
                if world[i].is_some() {
                    continue;
                }
                let mut m = j.bind;
                if let Some(parent) = j.parent {
                    let Some(p) = world[parent] else { continue };
                    m = p * m;
                }
                ensure!(m.is_finite() && m.inverse().is_finite(), "singular joint");
                world[i] = Some(m);
                j.inv = self.offsets.get(&i).copied().unwrap_or_else(|| m.inverse());
                j.scales.sort_by(|a, b| a.0.total_cmp(&b.0));
                j.angles.sort_by(|a, b| a.0.total_cmp(&b.0));
                j.positions.sort_by(|a, b| a.0.total_cmp(&b.0));
                order.push(i);
            }
            ensure!(before < order.len(), "skeletal joint cycle");
        }
        for (range, j) in std::mem::take(&mut self.rigid) {
            for i in range {
                if self.vertices[i].1.is_empty() {
                    let p = world[j]
                        .context("missing frame")?
                        .transform_point3(self.vertices[i].0);
                    ensure!(p.is_finite(), "invalid rigid mesh position");
                    self.vertices[i].0 = p;
                    self.influence(i, j, 1.)?;
                }
            }
        }
        let faces = self
            .triangles
            .into_iter()
            .map(|ids| ids.map(|i| (i, self.uv[i])))
            .collect();
        Ok(Model {
            joints: self.joints,
            frames: self.last.max(1),
            fps: 25.,
            vertices: self.vertices,
            faces,
            order,
        })
    }
}
fn quaternion(w: f32, v: Vec3) -> Result<Quat> {
    // Irrlicht's quaternion::getMatrix writes the transposed rotation.
    let q = Quat::from_xyzw(-v.x, -v.y, -v.z, w).normalize();
    ensure!(q.is_finite(), "invalid joint quaternion");
    Ok(q)
}
pub(super) fn parse(bytes: &[u8]) -> Result<Model> {
    let mut b = Builder::default();
    if bytes.starts_with(b"xof ") {
        directx::parse(bytes, &mut b)?;
    } else {
        let mut data = Reader(bytes);
        let (_, mut root) = data.chunk()?;
        root.int()?;
        while !root.0.is_empty() {
            let (tag, mut part) = root.chunk()?;
            if tag == b"NODE" {
                node(&mut part, &mut b, None, Mat4::IDENTITY, 0)?;
            }
        }
    }
    b.finish()
}
impl<'a> Reader<'a> {
    fn chunk(&mut self) -> Result<(&'a [u8], Reader<'a>)> {
        let tag = self.take(4)?;
        let n = self.int()?;
        Ok((tag, Reader(self.take(n)?)))
    }
}
fn node(
    r: &mut Reader,
    b: &mut Builder,
    parent: Option<usize>,
    base: Mat4,
    depth: usize,
) -> Result<()> {
    ensure!(depth < 64, "B3D node depth");
    let n =
        r.0.iter()
            .take(1025)
            .position(|x| *x == 0)
            .context("B3D node name")?;
    let id = b.joint(String::from_utf8_lossy(r.take(n)?).into_owned(), parent)?;
    r.byte()?;
    let t = r.v()?;
    let s = r.v()?;
    let q = quaternion(r.f()?, r.v()?)?;
    let local = Mat4::from_scale_rotation_translation(s, q, t);
    b.joints[id].bind = local;
    let world = base * local;
    while !r.0.is_empty() {
        let (kind, mut part) = r.chunk()?;
        match kind {
            b"NODE" => node(&mut part, b, Some(id), world, depth + 1)?,
            b"MESH" => mesh(&mut part, b, world)?,
            b"BONE" => {
                while !part.0.is_empty() {
                    b.influence(part.int()?, id, part.f()?)?;
                }
            }
            b"KEYS" => {
                let flags = part.int()?;
                ensure!((1..=7).contains(&flags), "B3D channel flags");
                while !part.0.is_empty() {
                    let t = b.time(part.int()?)?;
                    let j = &mut b.joints[id];
                    if flags & 1 != 0 {
                        j.positions.push((t, part.v()?));
                    }
                    if flags & 2 != 0 {
                        j.scales.push((t, part.v()?));
                    }
                    if flags & 4 != 0 {
                        j.angles.push((t, quaternion(part.f()?, part.v()?)?));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn mesh(r: &mut Reader, b: &mut Builder, world: Mat4) -> Result<()> {
    let base = b.vertices.len();
    r.int()?; // brush
    while !r.0.is_empty() {
        let (kind, mut v) = r.chunk()?;
        match kind {
            b"VRTS" => {
                let flags = v.int()?;
                let sets = v.int()?;
                let width = v.int()?;
                ensure!(flags <= 3 && sets <= 8 && width <= 4, "B3D vertex layout");
                while !v.0.is_empty() {
                    let p = world.transform_point3(v.v()?);
                    if flags & 1 != 0 {
                        v.take(12)?;
                    }
                    if flags & 2 != 0 {
                        v.take(16)?;
                    }
                    let mut uv = [0.; 2];
                    for i in 0..sets * width {
                        let coord = v.f()?;
                        if i < width && i < 2 {
                            uv[i] = coord;
                        }
                    }
                    b.vertex(p, uv)?;
                }
            }
            b"TRIS" => {
                v.int()?;
                while !v.0.is_empty() {
                    let mut face = [0; 3];
                    for i in &mut face {
                        *i = base
                            .checked_add(v.int()?)
                            .context("B3D triangle overflow")?;
                    }
                    b.face(face)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skin_blends_multiple_joint_weights_per_vertex() -> Result<()> {
        let mut b = Builder::default();
        b.joint("left".into(), None)?;
        b.joint("right".into(), None)?;
        for v in [Vec3::ZERO, Vec3::X, Vec3::Y] {
            b.vertex(v, [0.; 2])?;
        }
        b.influence(0, 0, 0.25)?;
        b.influence(0, 1, 0.75)?;
        b.face([0, 1, 2])?;
        let model = b.finish()?;
        let pose = [Mat4::IDENTITY, Mat4::from_translation(Vec3::X * 4.)];
        let tri = model.skin(&pose)?;
        assert_eq!(tri[0][0].0, [3., 0., 0.]);
        assert_eq!(tri[0][1].0, [1., 0., 0.]);
        assert!(model.skin(&pose[..1]).is_err());
        Ok(())
    }

    #[test]
    fn rejects_truncation_oversized_lists_and_deeply_nested_frames() {
        for data in [
            &b"BB3D\xff\xff\xff\x7f"[..],
            b"xof 0303bin 0032\x06\0\xff\xff\xff\xff",
            b"xof 0303txt 0032Frame r { Mesh m { 3;0;0;0;,1;0;0;,0;1;0;; 1;3;0,1,3;; } }",
        ] {
            assert!(Model::parse(data).is_err());
        }
        let nested = format!(
            "xof 0302txt 0032{}{}",
            "Frame { ".repeat(256),
            "}".repeat(256)
        );
        assert!(Model::parse(nested.as_bytes()).is_err());
    }
    #[test]
    fn rejects_bone_cycles_and_invalid_references() -> Result<()> {
        let mut b = Builder::default();
        b.joint("a".into(), Some(1))?;
        b.joint("b".into(), Some(0))?;
        b.vertex(Vec3::ZERO, [0.; 2])?;
        b.face([0; 3])?;
        assert!(b.influence(0, 2, 1.).is_err());
        assert!(b.influence(1, 0, 1.).is_err());
        assert!(b.influence(0, 0, f32::NAN).is_err());
        assert!(b.finish().is_err());
        Ok(())
    }
}
