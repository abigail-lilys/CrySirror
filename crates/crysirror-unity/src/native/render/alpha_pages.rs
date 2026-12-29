// SPDX-License-Identifier: MPL-2.0
//! Large single-channel canvas atlases. Keep source texels at authored
//! resolution, expand only the sampled rectangles, including a bilinear
//! gutter. Neither Mesh UVs nor the source Texture2D are mutated.
use super::{Engine, Group, Kind, Part};
use crate::managed::{Fields, Value};
use crate::native::bind::material::texture_stream;
use anyhow::{Context, Result, ensure};
use crysirror_core::{service::HostServices, state::ClientId};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

type Rect = [u32; 4];
type Size = [u32; 2];

pub(crate) struct Page {
    pub path: String,
    map: Mapping,
}

struct Mapping {
    src: Size,
    dst: Size,
    offsets: BTreeMap<Rect, Size>,
}

fn rect(part: &Part, tri: &[u32], [w, h]: Size) -> Option<Rect> {
    let mut min = [w, h];
    let mut max = [0; 2];
    for &i in tri {
        let uv = part.vertices.get(i as usize)?.uv;
        for (a, n) in [w, h].into_iter().enumerate() {
            if !(0.0..=1.0).contains(&uv[a]) {
                return None;
            }
            let t = uv[a] * n as f32;
            min[a] = min[a].min((t.floor() as u32).saturating_sub(1));
            max[a] = max[a].max((t.ceil() as u32 + 1).min(n));
        }
    }
    Some([min[0], min[1], max[0] - min[0], max[1] - min[1]])
}

impl Mapping {
    fn pack(src: Size, set: &BTreeSet<Rect>) -> Option<Self> {
        let mut rects: Vec<_> = set.iter().copied().collect();
        rects.sort_by_key(|[_, _, w, h]| std::cmp::Reverse((*h, *w)));
        for limit in [256, 512, 1024, 2048, 4096] {
            let mut offsets = BTreeMap::new();
            let (mut x, mut y, mut row, mut width) = (0, 0, 0, 0);
            for &r @ [_, _, w, h] in &rects {
                if w > limit {
                    break;
                }
                if x + w > limit {
                    y += row;
                    row = 0;
                    x = 0;
                }
                if y + h > limit {
                    break;
                }
                offsets.insert(r, [x, y]);
                row = row.max(h);
                x += w;
                width = width.max(x);
            }
            if offsets.len() == set.len() && width > 0 {
                return Some(Self {
                    src,
                    dst: [width, y + row],
                    offsets,
                });
            }
        }
        None
    }

    fn pixels(&self, mut read: impl FnMut(u64, &mut [u8]) -> Result<()>) -> Result<Vec<u8>> {
        let [width, height] = self.dst;
        let size = width as usize * height as usize * 4;
        ensure!(
            size <= crysirror_image::MAX_DECODED_BYTES,
            "alpha page too large"
        );
        let mut rgba = vec![255; size];
        let mut scratch = vec![0; width as usize];
        for (&[sx, sy, w, h], &[dx, dy]) in &self.offsets {
            let line = &mut scratch[..w as usize];
            for y in 0..h {
                let source = (self.src[1] - 1 - sy - y) * self.src[0] + sx;
                read(source as u64, line)?;
                let start = (((dy + y) * width + dx) * 4) as usize;
                for (p, a) in rgba[start..].chunks_exact_mut(4).zip(line.iter()) {
                    p[3] = *a;
                }
            }
        }
        Ok(rgba)
    }

    fn remap(&self, part: &mut Part) {
        let mut vertices = Vec::new();
        let mut indices = Vec::with_capacity(part.indices.len());
        let mut seen = HashMap::new();
        let glyph_uv = part
            .program
            .as_ref()
            .and_then(|p| p.varyings.iter().position(|n| n == "glyphUv"));
        for tri in part.indices.chunks_exact(3) {
            let r = rect(part, tri, self.src).expect("preflighted triangle");
            let dst = self.offsets[&r];
            for &i in tri {
                let j = seen.entry((i, r)).or_insert_with(|| {
                    let mut v = part.vertices[i as usize].clone();
                    for a in 0..2 {
                        let px = v.uv[a] * self.src[a] as f32 - r[a] as f32;
                        v.uv[a] = (dst[a] as f32 + px) / self.dst[a] as f32;
                    }
                    if let Some(index) = glyph_uv {
                        v.varyings[index][..2].copy_from_slice(&v.uv);
                    }
                    vertices.push(v);
                    (vertices.len() - 1) as u32
                });
                indices.push(*j);
            }
        }
        part.vertices = vertices;
        part.indices = indices;
    }
}

fn fields(kind: &Kind) -> Option<&Fields> {
    match kind {
        Kind::Asset(a) => a.fields.as_ref(),
        _ => None,
    }
}

fn size(f: &Fields) -> Option<Size> {
    if f.int("m_TextureFormat") != Some(1) {
        return None;
    }
    let w = f.int("m_Width")?;
    let h = f.int("m_Height")?;
    if !(1..=16384).contains(&w)
        || !(1..=16384).contains(&h)
        || w * h * 4 <= crysirror_image::MAX_DECODED_BYTES as i64
    {
        return None;
    }
    Some([w as u32, h as u32])
}

fn expand(e: &Engine, id: i32, map: &Mapping) -> Result<Vec<u8>> {
    let (path, file, base) = {
        let world = e.world()?;
        let Kind::Asset(a) = &world.obj(id)?.kind else {
            anyhow::bail!("atlas not an asset")
        };
        let f = a.fields.as_ref().context("no atlas fields")?;
        let length = u64::from(map.src[0]) * u64::from(map.src[1]);
        if let Some(s) = f
            .fields("m_StreamData")
            .filter(|s| s.int("size").unwrap_or(0) != 0)
        {
            ensure!(
                u64::try_from(s.int("size").unwrap_or(0))? >= length,
                "short atlas stream"
            );
            (
                s.string("path").context("atlas stream")?.to_owned(),
                a.source.map(|s| s.file),
                u64::try_from(s.int("offset").unwrap_or(0))?,
            )
        } else {
            let Some(Value::Bytes(data)) = f.get("image data") else {
                anyhow::bail!("missing atlas")
            };
            ensure!(data.len() as u64 >= length, "short inline atlas");
            return map.pixels(|i, line| {
                let i = i as usize;
                line.copy_from_slice(&data[i..i + line.len()]);
                Ok(())
            });
        }
    };
    let reader = texture_stream(&*e.files()?, file, &path).context("missing atlas stream")?;
    ensure!(
        base.checked_add(u64::from(map.src[0]) * u64::from(map.src[1]))
            .is_some_and(|end| end <= reader.len().unwrap_or(0)),
        "truncated atlas"
    );
    map.pixels(|i, line| crate::read_exact(reader.as_ref(), base + i, line))
}

pub(crate) fn prepare(
    e: &Engine,
    host: &mut dyn HostServices,
    client: ClientId,
    groups: &mut [Group],
) -> Result<()> {
    let candidates: BTreeMap<_, _> = {
        let world = e.world()?;
        groups
            .iter()
            .flat_map(|g| &g.parts)
            .filter_map(|p| {
                let id = p.texture?;
                let t = world.obj(id).ok()?;
                if t.class != 28 {
                    return None;
                }
                Some((id, size(fields(&t.kind)?)?))
            })
            .collect()
    };
    'image: for (id, src) in candidates {
        if e.gfx()?.textures.contains_key(&id) {
            continue;
        }
        let mut set = BTreeSet::new();
        for p in groups
            .iter()
            .flat_map(|g| &g.parts)
            .filter(|p| p.texture == Some(id))
        {
            for tri in p.part.indices.chunks_exact(3) {
                let Some(r) = rect(&p.part, tri, src) else {
                    continue 'image;
                };
                set.insert(r);
                if set.len() > 65536 {
                    continue 'image;
                }
            }
        }
        let cached = e.gfx()?.alpha_pages.get(&id).cloned();
        let page = if let Some(cached) =
            cached.filter(|p| p.map.src == src && set.iter().all(|r| p.map.offsets.contains_key(r)))
        {
            cached
        } else {
            let Some(map) = Mapping::pack(src, &set) else {
                continue;
            };
            let pixels = match expand(e, id, &map) {
                Ok(data) => data,
                Err(err) => {
                    e.warn(format!("alpha atlas {id}: {err}"));
                    continue;
                }
            };
            let slot = 0x5600_0000 ^ (id as u32 & 0x00ff_ffff);
            let path = host
                .upload_rgba_lease(client, slot, map.dst[0], map.dst[1], pixels.into())?
                .relative()
                .to_owned();
            let page = Arc::new(Page { path, map });
            let mut g = e.gfx()?;
            if let Some(old) = g.alpha_pages.insert(id, page.clone())
                && old.path != page.path
            {
                g.retired_uploads.insert(old.path.clone());
            }
            g.retired_uploads.remove(&page.path);
            g.upload_epoch += 1;
            page
        };
        for dp in groups
            .iter_mut()
            .flat_map(|g| &mut g.parts)
            .filter(|p| p.texture == Some(id))
        {
            page.map.remap(&mut dp.part);
            if let Some(program) = &mut dp.part.program {
                program
                    .images
                    .first_mut()
                    .context("missing atlas sampler")?
                    .asset = Some(page.path.clone());
            } else {
                dp.part.texture = Some(page.path.clone());
            }
            dp.texture = None;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_scene::projected_mesh::Vertex;

    #[test]
    fn remaps_distant_glyphs_without_resampling_or_row_inversion() {
        let src = [8192, 8192];
        let mut part = Part {
            vertices: Vec::new(),
            indices: Vec::new(),
            blend: None,
            add: [0.; 3],
            texture: None,
            linear: true,
            program: None,
            depth_test: false,
            depth_write: false,
        };
        for (x, y) in [(60., 120.), (8050., 7950.), (60., 120.)] {
            for (u, v) in [(x, y), (x + 15., y), (x, y + 16.)] {
                part.indices.push(part.vertices.len() as u32);
                part.vertices.push(Vertex {
                    position: [0., 0., 0., 1.],
                    uv: [u / 8192., v / 8192.],
                    color: [1.; 4],
                    varyings: vec![],
                });
            }
        }
        crysirror_scene::projected_mesh::shade_distance_glyphs(
            &mut part, 0.5, 0., 0., 1., [1.; 4], [0.; 4],
        );
        let original = part.clone();
        let set = part
            .indices
            .chunks_exact(3)
            .map(|tri| rect(&part, tri, src).unwrap())
            .collect();
        let map = Mapping::pack(src, &set).unwrap();
        assert_eq!(map.offsets.len(), 2);
        let mut read = 0;
        let pattern = |x: u64, y: u64| (x * 3 + y * 5) as u8;
        let data = map
            .pixels(|at, line| {
                read += line.len();
                for (i, t) in line.iter_mut().enumerate() {
                    *t = pattern(at % 8192 + i as u64, at / 8192);
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(read, 2 * 17 * 18);
        assert_eq!(data.len(), 4 * read);
        map.remap(&mut part);
        for (src, dst) in original.vertices.iter().zip(&part.vertices) {
            assert_eq!(dst.varyings[0][..2], dst.uv);
            assert_eq!(dst.varyings[1], src.varyings[1]);
            let x = (dst.uv[0] * map.dst[0] as f32).round() as usize;
            let y = (dst.uv[1] * map.dst[1] as f32).round() as usize;
            let left = (src.uv[0] * 8192.) as u64;
            let top = (src.uv[1] * 8192.) as u64;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let at = ((y - dy) * map.dst[0] as usize + x - dx) * 4;
                let a = pattern(left - dx as u64, 8191 - top + dy as u64);
                assert_eq!(&data[at..at + 4], &[255, 255, 255, a]);
            }
        }
        assert!(Mapping::pack(src, &BTreeSet::from([[0, 0, 8192, 8192]])).is_none());
        part.vertices[0].uv[0] = f32::NAN;
        assert!(rect(&part, &part.indices[..3], src).is_none());
    }
}
