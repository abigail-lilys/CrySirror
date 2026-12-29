// SPDX-License-Identifier: MPL-2.0
//! Client-independent indexed geometry with vertex keyframes. OBJ coordinates
//! are retained in file space, MD2 is converted from Z-up to Y-up.
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
pub type Triangle = [([f32; 3], [f32; 2]); 3];

/// Evaluate a segment between the middle keys with cardinal tangents.
/// A tangent scale of 0.5 gives the uniform Catmull-Rom spline.
pub fn cardinal_segment([a, b, c, d]: [[f32; 3]; 4], u: f32, scale: f32) -> [f32; 3] {
    let v = 1. - u;
    std::array::from_fn(|i| {
        (1. + 2. * u) * v * v * b[i]
            + (1. + 2. * v) * u * u * c[i]
            + scale * u * v * (v * (c[i] - a[i]) - u * (d[i] - b[i]))
    })
}

pub struct Clip {
    frames: Vec<Vec<[f32; 3]>>,
    faces: Vec<[(usize, [f32; 2]); 3]>,
    names: Vec<String>,
}
impl Clip {
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }
    pub fn animation(&self, name: &str) -> Option<[usize; 2]> {
        let start = self
            .names
            .iter()
            .position(|s| s.eq_ignore_ascii_case(name))?;
        let count = self.names[start..]
            .iter()
            .take_while(|s| s.eq_ignore_ascii_case(name))
            .count();
        Some([start, start + count - 1])
    }
    pub fn sample(
        &self,
        frame: usize,
        next: usize,
        alpha: f32,
        scale: [f32; 3],
    ) -> Result<Arc<[Triangle]>> {
        let a = self.frames.get(frame).context("mesh frame")?;
        let b = self.frames.get(next).context("mesh frame")?;
        ensure!(
            alpha.is_finite() && scale.iter().all(|v| v.is_finite()),
            "non-finite mesh transform"
        );
        let t = alpha.clamp(0., 1.);
        Ok(self
            .faces
            .iter()
            .map(|face| {
                face.map(|(i, uv)| {
                    (
                        std::array::from_fn(|k| (a[i][k] * (1. - t) + b[i][k] * t) * scale[k]),
                        uv,
                    )
                })
            })
            .collect())
    }
}
fn index(s: &str, len: usize) -> Result<usize> {
    let n = s.parse::<i64>()?;
    ensure!(
        n != 0 && n >= -(len as i64) && n <= len as i64,
        "OBJ index out of bounds"
    );
    Ok(if n < 0 {
        (len as i64 + n) as usize
    } else {
        (n - 1) as usize
    })
}
/// Wavefront geometry. Texture images and material policies are supplied by the caller.
pub fn obj(data: &[u8]) -> Result<Clip> {
    ensure!(data.len() <= 32 << 20, "OBJ size limit");
    let mut positions = Vec::new();
    let mut uv = Vec::new();
    let mut faces = Vec::new();
    for bytes in data.split(|&b| b == b'\n') {
        let mut words = bytes
            .split(|&b| b == b'#')
            .next()
            .unwrap_or_default()
            .split(u8::is_ascii_whitespace)
            .filter(|s| !s.is_empty());
        let Some(tag) = words.next() else { continue };
        match tag {
            b"v" | b"vt" => {
                let mut f = || -> Result<f32> {
                    let value =
                        std::str::from_utf8(words.next().context("OBJ missing component")?)?
                            .parse::<f32>()?;
                    ensure!(value.is_finite(), "OBJ invalid component");
                    Ok(value)
                };
                if tag == b"v" {
                    positions.push([f()?, f()?, f()?]);
                } else {
                    uv.push([f()?, 1. - f()?]);
                }
                ensure!(positions.len() + uv.len() <= 1 << 20, "OBJ vertex limit")
            }
            b"f" => {
                let mut prev = [(0, [0.; 2]); 2];
                let mut count = 0;
                for word in words {
                    let mut fields = std::str::from_utf8(word)?.split('/');
                    let p = index(fields.next().context("OBJ position")?, positions.len())?;
                    let t = match fields.next() {
                        None | Some("") => [0.; 2],
                        Some(s) => uv[index(s, uv.len())?],
                    };
                    if count < 2 {
                        prev[count] = (p, t)
                    } else {
                        ensure!(faces.len() < 65536, "OBJ triangle limit");
                        faces.push([prev[0], prev[1], (p, t)]);
                        prev[1] = (p, t);
                    }
                    count += 1;
                }
                ensure!(count >= 3, "OBJ face without triangle")
            }
            _ => (),
        }
    }
    ensure!(!faces.is_empty(), "OBJ missing faces");
    Ok(Clip {
        frames: vec![positions],
        faces,
        names: vec![String::new()],
    })
}
/// Quake II vertex animation, including named frame groups and per-corner UVs.
pub fn md2(data: &[u8]) -> Result<Clip> {
    ensure!(
        data.len() >= 68 && data.len() <= 64 << 20 && &data[..4] == b"IDP2",
        "MD2 header"
    );
    let word = |n: usize| u32::from_le_bytes(data[n * 4..n * 4 + 4].try_into().unwrap()) as usize;
    let (w, h, stride, nv, nt, nf, frames) = (
        word(2),
        word(3),
        word(4),
        word(6),
        word(7),
        word(8),
        word(10),
    );
    ensure!(
        word(1) == 8
            && w > 0
            && h > 0
            && (1..=65536).contains(&nv)
            && (1..=65536).contains(&nt)
            && (1..=65536).contains(&nf)
            && (1..=4096).contains(&frames)
            && nv * frames <= 4 << 20,
        "MD2 dimensions"
    );
    ensure!(
        stride >= 40 + nv * 4 && word(16) <= data.len(),
        "MD2 layout"
    );
    let section = |i, n| -> Result<&[u8]> {
        let start = word(i);
        ensure!(
            start >= 68 && start <= word(16) && n <= word(16) - start,
            "MD2 truncated section"
        );
        Ok(&data[start..start + n])
    };
    let coords = section(12, nt * 4)?;
    let mut faces = Vec::with_capacity(nf);
    for tri in section(13, nf * 12)?.chunks_exact(12) {
        let mut face = [(0, [0.; 2]); 3];
        for (j, v) in face.iter_mut().enumerate() {
            let id = |i: usize| u16::from_le_bytes([tri[i], tri[i + 1]]) as usize;
            let (p, t) = (id(j * 2), id(6 + j * 2));
            ensure!(p < nv && t < nt, "MD2 index out of bounds");
            let uv = |i: usize| i16::from_le_bytes([coords[i], coords[i + 1]]) as f32 + 0.5;
            *v = (p, [uv(t * 4) / w as f32, uv(t * 4 + 2) / h as f32]);
        }
        faces.push(face);
    }
    let mut keys = Vec::with_capacity(frames);
    let mut names = Vec::with_capacity(frames);
    for buf in section(
        14,
        stride.checked_mul(frames).context("MD2 frame overflow")?,
    )?
    .chunks_exact(stride)
    {
        let f = |n: usize| f32::from_le_bytes(buf[n * 4..n * 4 + 4].try_into().unwrap());
        let name =
            String::from_utf8_lossy(buf[24..40].split(|&v| v == 0).next().unwrap_or_default());
        names.push(
            name.trim_end_matches(|c: char| c.is_ascii_digit())
                .to_owned(),
        );
        let mut positions = Vec::with_capacity(nv);
        for v in buf[40..40 + nv * 4].chunks_exact(4) {
            let pos = [0, 2, 1].map(|i| v[i] as f32 * f(i) + f(i + 3));
            ensure!(pos.iter().all(|x| x.is_finite()), "MD2 nonfinite position");
            positions.push(pos);
        }
        keys.push(positions)
    }
    Ok(Clip {
        frames: keys,
        faces,
        names,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vertex_animation_md2_interpolation() -> Result<()> {
        let mut data = Vec::from(*b"IDP2");
        for v in [8u32, 16, 16, 52, 0, 3, 3, 1, 0, 2, 68, 68, 80, 92, 196, 196] {
            data.extend(v.to_le_bytes())
        }
        data.extend([0; 12]);
        for v in [0u16, 1, 2, 0, 1, 2] {
            data.extend(v.to_le_bytes())
        }
        for x in [0u8, 8] {
            for f in [1f32, 1., 1., 0., 0., 0.] {
                data.extend(f.to_le_bytes())
            }
            data.extend(*b"walk01");
            data.extend([0; 10]);
            data.extend([x, 2, 3, 0, 1, 2, 3, 0, 2, 1, 3, 0]);
        }
        let mesh = md2(&data)?;
        assert_eq!(mesh.animation("walk"), Some([0, 1]));
        assert_eq!(mesh.sample(0, 1, 0.25, [1.; 3])?[0][0].0, [2., 3., 2.]);
        data[80] = 3;
        assert!(md2(&data).is_err());
        assert!(md2(&data[..100]).is_err());
        Ok(())
    }
}

impl Clip {
    /// Build a single-frame mesh from vertices with indexed UV coordinates.
    pub fn from_triangles(faces: &[Triangle]) -> Result<Self> {
        ensure!(
            !faces.is_empty() && faces.len() <= 65536,
            "static mesh face count"
        );
        let mut points = Vec::with_capacity(faces.len() * 3);
        let faces = faces
            .iter()
            .map(|tri| {
                tri.map(|(p, uv)| {
                    let i = points.len();
                    points.push(p);
                    (i, uv)
                })
            })
            .collect();
        ensure!(
            points.iter().flatten().all(|n| n.is_finite()),
            "invalid mesh vertex"
        );
        Ok(Self {
            frames: vec![points],
            faces,
            names: vec![String::new()],
        })
    }

    /// Rectangular grid with per-vertex height and repeating UVs. Coordinates
    /// are centered on the origin. The sampler receives grid and local positions.
    pub fn grid(
        tiles: [u32; 2],
        spacing: [f32; 2],
        repeat: [f32; 2],
        mut sample: impl FnMut([u32; 2], [f32; 2]) -> f32,
    ) -> Result<Self> {
        let [w, h] = tiles;
        ensure!(
            w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 32768,
            "grid face limit"
        );
        ensure!(
            spacing.iter().all(|n| n.is_finite() && *n > 0.)
                && repeat.iter().all(|n| n.is_finite()),
            "invalid grid size"
        );
        let mut points = vec![];
        let mut faces = vec![];
        let at = |x: u32, y: u32| {
            (
                (y * (w + 1) + x) as usize,
                [
                    x as f32 / w as f32 * repeat[0],
                    1. - y as f32 / h as f32 * repeat[1],
                ],
            )
        };
        for y in 0..=h {
            for x in 0..=w {
                let a = (x as f32 - w as f32 * 0.5) * spacing[0];
                let b = (y as f32 - h as f32 * 0.5) * spacing[1];
                let height = sample([x, y], [a, b]);
                ensure!(
                    a.is_finite() && b.is_finite() && height.is_finite(),
                    "invalid grid position"
                );
                points.push([a, height, b]);
                if x < w && y < h {
                    faces.push([at(x, y), at(x, y + 1), at(x + 1, y)]);
                    faces.push([at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)]);
                }
            }
        }
        Ok(Self {
            frames: vec![points],
            faces,
            names: vec![String::new()],
        })
    }

    /// Generate a surface of revolution from (radius, height) profile points.
    pub fn lathe(profile: &[[f32; 2]], sides: usize) -> Result<Self> {
        ensure!(
            profile.len() >= 2 && (3..=1024).contains(&sides) && profile.len() <= 32768 / sides,
            "lathe geometry limit"
        );
        let mut tris = Vec::new();
        for j in 0..profile.len() - 1 {
            let v = |i: usize, k: usize| {
                let (r, y) = (profile[k][0], profile[k][1]);
                let u = i as f32 / sides as f32;
                let (s, c) = (u * std::f32::consts::TAU).sin_cos();
                (
                    [r * c, y, r * s],
                    [u, 1. - k as f32 / (profile.len() - 1) as f32],
                )
            };
            for i in 0..sides {
                if profile[j][0] != 0. {
                    tris.push([v(i, j), v(i, j + 1), v(i + 1, j)])
                }
                if profile[j + 1][0] != 0. {
                    tris.push([v(i + 1, j), v(i, j + 1), v(i + 1, j + 1)])
                }
            }
        }
        Self::from_triangles(&tris)
    }
}

/// Displace a sampled mesh without mutating the original clip.
pub fn ripple(faces: &mut [Triangle], height: f32, wavelength: f32, phase: f32) -> Result<()> {
    ensure!(
        height.is_finite() && wavelength.abs() > 1e-7 && phase.is_finite(),
        "invalid ripple"
    );
    for (p, _) in faces.iter_mut().flatten() {
        p[1] += height * ((p[0] / wavelength + phase).sin() + (-p[2] / wavelength + phase).cos());
    }
    Ok(())
}
