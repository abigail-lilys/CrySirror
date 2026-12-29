// SPDX-License-Identifier: MPL-2.0
//! Additional SoLd effects. Descriptor keys follow ag-psd 27.0.0.
//! Procedural filters use a document-stable seed and bounded neighborhoods.
use super::*;
use kernel::hash;
use std::sync::Arc;
type Pt = [f64; 2];

#[derive(Debug, Clone)]
pub(super) enum Effect {
    Cloud(u32, bool),
    Fibers(u32, f32, f32),
    Halftone(f32, [(f32, f32); 3]),
    Cells(i32, u32, bool),
    Mezzotint(i32, i32, u32),
    Flare(Pt, f32),
    Wind(i32, i32),
    Tiles(i32, f32, u32),
    Extrude(i32, f32, bool, u32),
    Oil(i32, f32, f32),
    Convert(bool, bool),
    Curves(Box<[[u8; 256]; 4]>),
    Shear(Vec<Pt>, bool),
    Displace {
        path: Option<String>,
        data: Option<Arc<[u8]>>,
        scale: [f32; 2],
        tile: bool,
        wrap: bool,
    },
    Liquify {
        grid: Vec<[f32; 2]>,
        width: usize,
        height: usize,
    },
    Triangles(Vec<[[f64; 4]; 3]>),
}

fn list<'a>(d: &'a Descriptor, key: &str) -> Result<&'a [Item]> {
    let Some(Item::List(items)) = d.get(key) else {
        bail!("PSD missing {key}")
    };
    ensure!(items.len() <= 262144, "PSD smart filter list limit");
    Ok(items)
}
fn obj(item: &Item) -> Result<&Descriptor> {
    if let Item::Object(d) = item {
        Ok(d)
    } else {
        bail!("PSD smart filter object")
    }
}
fn point(d: &Descriptor) -> Result<Pt> {
    let xy = [number(d, "Hrzn", f64::NAN), number(d, "Vrtc", f64::NAN)];
    ensure!(xy.iter().all(|n| n.abs() < 1e7), "PSD filter point");
    Ok(xy)
}
fn raw<'a>(d: &'a Descriptor, key: &str) -> Result<&'a [u8]> {
    if let Some(Item::Raw(data)) = d.get(key) {
        Ok(data)
    } else {
        bail!("PSD missing binary {key}")
    }
}
fn path(d: &Descriptor) -> Option<String> {
    let bytes = raw(d, "DspF").ok()?;
    let n = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    if n > 1024 {
        return None;
    }
    let path = String::from_utf16(
        &bytes
            .get(12..12 + n * 2)?
            .chunks_exact(2)
            .map(|v| u16::from_le_bytes([v[0], v[1]]))
            .collect::<Vec<_>>(),
    )
    .ok()?;
    embedded::relative_name(path.trim_end_matches('\0'))
}
fn curves(d: &Descriptor) -> Result<Box<[[u8; 256]; 4]>> {
    let mut tables = Box::new([std::array::from_fn(|i| i as u8); 4]);
    let adjustments = list(d, "Adjs")?;
    ensure!(
        !adjustments.is_empty() && adjustments.len() <= 64,
        "PSD filter curves"
    );
    for item in adjustments {
        let adj = obj(item)?;
        let lut = if adj.get("Mpng").is_some() {
            let mapping = list(adj, "Mpng")?;
            ensure!(mapping.len() == 256, "PSD curve map");
            let mut lut = [0; 256];
            for (x, v) in lut.iter_mut().zip(mapping) {
                *x = u8::try_from(v.int().context("PSD curve value")?)?;
            }
            lut
        } else {
            let mut pts = Vec::new();
            for p in list(adj, "Crv ")? {
                let [x, y] = point(obj(p)?)?;
                pts.push((x.clamp(0., 255.) as u16, y.clamp(0., 255.) as u16));
            }
            pts.sort_unstable();
            pts.dedup_by_key(|v| v.0);
            ensure!(pts.len() >= 2, "PSD curve control points");
            adjust::curve_lut(&pts)
        };
        for channel in list(adj, "Chnl")? {
            let Item::Enum(name) = channel else {
                bail!("PSD curve channel")
            };
            let i = match name.as_str() {
                "Cmps" => 0,
                "Rd  " => 1,
                "Grn " => 2,
                "Bl  " => 3,
                _ => bail!("PSD curve channel {name}"),
            };
            tables[i] = lut;
        }
    }
    Ok(tables)
}
fn little_points(bytes: &[u8]) -> Result<Vec<Pt>> {
    ensure!(
        bytes.len() % 8 == 0 && bytes.len() <= 2 << 20,
        "PSD puppet mesh size"
    );
    bytes
        .chunks_exact(8)
        .map(|v| {
            let p = [0, 4].map(|i| f32::from_le_bytes(v[i..i + 4].try_into().unwrap()) as f64);
            ensure!(p.iter().all(|n| n.abs() < 1e7), "PSD puppet mesh vertex");
            Ok(p)
        })
        .collect()
}
fn triangles(d: &Descriptor, puppet: bool) -> Result<Effect> {
    let mut triangles = Vec::new();
    let mut append = |from: &[Pt], to: &[Pt], indices: [usize; 3]| -> Result<()> {
        ensure!(
            triangles.len() < 262144
                && from.len() == to.len()
                && indices.iter().all(|i| *i < from.len()),
            "PSD warp index"
        );
        triangles.push(indices.map(|i| [to[i][0], to[i][1], from[i][0], from[i][1]]));
        Ok(())
    };
    if puppet {
        for shape in list(d, "puppetShapeList")? {
            let shape = obj(shape)?;
            let from = little_points(raw(shape, "originalVertexArray")?)?;
            let to = little_points(raw(shape, "deformedVertexArray")?)?;
            let indices = raw(shape, "indexArray")?;
            ensure!(indices.len() % 12 == 0, "PSD puppet triangle list");
            for t in indices.chunks_exact(12) {
                append(
                    &from,
                    &to,
                    [0, 4, 8].map(|i| u32::from_le_bytes(t[i..i + 4].try_into().unwrap()) as usize),
                )?;
            }
        }
    } else {
        let read = |key| {
            list(d, key)?
                .iter()
                .map(|v| point(obj(v)?))
                .collect::<Result<Vec<_>>>()
        };
        let (from, to) = (read("vertices")?, read("warpedVertices")?);
        for quad in list(d, "quads")? {
            let q = list(obj(quad)?, "indices")?;
            ensure!(q.len() == 4, "PSD perspective quad");
            let mut index = [0; 4];
            for (i, v) in index.iter_mut().zip(q) {
                *i = usize::try_from(v.int().context("PSD quad index")?)?;
            }
            let [a, b, c, d] = index;
            append(&from, &to, [a, b, c])?;
            append(&from, &to, [a, c, d])?;
        }
    }
    ensure!(!triangles.is_empty(), "PSD empty warp mesh");
    Ok(Effect::Triangles(triangles))
}

// Sparse 64-byte-header MSH rows, as documented by Stefan Dragnev:
// https://reverseengineering.stackexchange.com/questions/19952/
fn liquify(data: &[u8]) -> Result<Effect> {
    let mut c = Cursor::new(data, 0);
    let read =
        |c: &mut Cursor<'_>| -> Result<u32> { Ok(u32::from_le_bytes(c.take(4)?.try_into()?)) };
    c.skip(16)?;
    let width = read(&mut c)? as usize;
    let height = read(&mut c)? as usize;
    c.skip(40)?;
    ensure!(
        width > 0 && height > 0 && width <= 4194304 / height && height <= c.rest() / 4,
        "PSD liquify grid"
    );
    let mut grid = vec![[0.; 2]; width * height];
    for row in grid.chunks_exact_mut(width) {
        let mut x = 0;
        while x < width {
            let skip = read(&mut c)? as usize;
            ensure!(skip <= width - x, "PSD liquify skip");
            x += skip;
            if x == width {
                break;
            }
            let count = read(&mut c)? as usize;
            ensure!(count > 0 && count <= width - x, "PSD liquify run");
            for p in &mut row[x..x + count] {
                for n in p {
                    *n = f32::from_bits(read(&mut c)?);
                    ensure!(n.abs() <= 1e6, "PSD liquify offset");
                }
            }
            x += count;
        }
    }
    Ok(Effect::Liquify {
        grid,
        width,
        height,
    })
}

impl Effect {
    pub(super) fn read(id: i32, d: &Descriptor) -> Result<Option<Self>> {
        let n = |key, default| number(d, key, default).clamp(-1e5, 1e5) as f32;
        let mode = |key| match d.get(key) {
            Some(Item::Enum(s)) => s.as_str(),
            _ => "",
        };
        let seed = d
            .get("FlRs")
            .or_else(|| d.get("RndS"))
            .and_then(Item::int)
            .unwrap_or(0) as u32;
        Ok(Some(match id {
            1131177075 | 1147564611 => Self::Cloud(seed, id == 1147564611),
            1180856947 => Self::Fibers(
                seed,
                n("Vrnc", 16.).clamp(1., 64.),
                n("Strg", 4.).clamp(1., 64.),
            ),
            1131180616 => Self::Halftone(
                n("Rds ", 8.).max(1.),
                [("Ang1", 108.), ("Ang2", 162.), ("Ang3", 90.)]
                    .map(|(k, a)| n(k, a).to_radians().sin_cos()),
            ),
            1131574132 | 1349416044 => Self::Cells(
                n("ClSz", 8.).clamp(2., 1024.) as i32,
                seed,
                id == 1349416044,
            ),
            1299870830 => {
                let (w, h) = match mode("MztT") {
                    "MdmD" => (2, 2),
                    "CrsD" => (4, 4),
                    "ShrL" => (5, 1),
                    "MdmL" => (10, 1),
                    "LngL" => (20, 1),
                    _ => (1, 1),
                };
                Self::Mezzotint(w, h, seed)
            }
            1282306886 => Self::Flare(
                object(d, "FlrC")
                    .map(point)
                    .transpose()?
                    .unwrap_or([0.5; 2]),
                n("Brgh", 100.) / 100.,
            ),
            1466852384 => Self::Wind(
                if mode("Drct") == "Left" { -1 } else { 1 },
                match mode("WndM") {
                    "Blst" => 16,
                    "Stgr" => 10,
                    _ => 6,
                },
            ),
            1416393504 => Self::Tiles(
                n("TlNm", 10.).clamp(1., 256.) as i32,
                n("TlOf", 10.).clamp(0., 100.) / 100.,
                seed,
            ),
            1165522034 => Self::Extrude(
                n("ExtS", 12.).clamp(1., 1024.) as i32,
                n("ExtD", 8.),
                mode("ExtT") == "Pyrm",
                seed,
            ),
            1122 | 1348620396 => Self::Oil(
                n("brushScale", n("PFaa", 2.) as f64).round().clamp(1., 16.) as i32,
                n("stylization", 5.).clamp(0., 10.),
                if d.get("lightingOn").and_then(Item::boolean).unwrap_or(true) {
                    n("specularity", 1.)
                } else {
                    0.
                },
            ),
            1215521360 => Self::Convert(
                mode("Inpt") == "RGBC" || mode("Inpt").is_empty(),
                mode("Otpt") == "HSLC",
            ),
            1131574899 => Self::Curves(curves(d)?),
            1399353888 => {
                let mut points = list(d, "ShrP")?
                    .iter()
                    .map(|v| point(obj(v)?))
                    .collect::<Result<Vec<_>>>()?;
                ensure!(!points.is_empty(), "PSD empty shear");
                points.sort_by(|a, b| a[1].total_cmp(&b[1]));
                Self::Shear(points, mode("UndA") == "WrpA")
            }
            1148416108 => Self::Displace {
                path: path(d),
                data: None,
                scale: [n("HrzS", 10.), n("VrtS", 10.)],
                tile: mode("DspM") == "Tile",
                wrap: mode("UndA") == "WrpA",
            },
            1282492025 => liquify(raw(d, "LqMe")?)?,
            442 | 943 | 991 => triangles(d, id != 442)?,
            _ => return Ok(None),
        }))
    }

    pub(super) fn render(&self, src: &ImageSurface, budget: &mut u64) -> Result<ImageSurface> {
        let (w, h) = (src.width as i32, src.height as i32);
        let (wf, hf) = (w as f32, h as f32);
        let mut out = src.clone();
        if let Self::Triangles(tris) = self {
            let mut work = (w as u64 * h as u64 * 16).max(65536);
            for &t in tris {
                triangle(
                    src,
                    &mut out,
                    t.map(|[x, y, u, v]| [x, y, u / w as f64, v / h as f64]),
                    &mut work,
                )?;
            }
            return Ok(out);
        }
        let map = if let Self::Displace { data, .. } = self {
            let data = data.as_ref().context("PSD missing displacement map")?;
            let image = if data.starts_with(b"8BPS") {
                let doc = Document::parse(data.clone())?;
                let (width, height) = (doc.width, doc.height);
                ensure!(
                    u64::from(width) * u64::from(height) <= 16 << 20,
                    "PSD displacement map limit"
                );
                let rgba = doc
                    .composite_with_budget([0, 0, width, height], budget)?
                    .context("PSD empty map")?;
                ImageSurface {
                    width,
                    height,
                    rgba,
                }
            } else {
                crate::decode_standard(data)?
            };
            ensure!(
                image.width > 0 && image.height > 0 && image.rgba.len() <= 64 << 20,
                "PSD displacement map dimensions"
            );
            *budget = budget
                .checked_sub(image.rgba.len() as u64 / 4)
                .context("PSD displacement budget")?;
            Some(image)
        } else {
            None
        };
        let at = |x: i32, y: i32| -> [u8; 4] {
            let i = ((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize;
            src.rgba[i..i + 4].try_into().unwrap()
        };
        for (i, p) in out.rgba.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as i32 % w, i as i32 / w);
            let (u, v) = ((x as f32 + 0.5) / wf, (y as f32 + 0.5) / hf);
            let sample = |dx: f32, dy: f32, wrap: bool, p: &mut [u8]| {
                let bound = |t: f32| if wrap { t.rem_euclid(1.) } else { t };
                src.sample_projected(bound(u + dx / wf) as f64, bound(v + dy / hf) as f64, p);
            };
            let gray = |p: [u8; 4]| p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114;
            match *self {
                Self::Cloud(seed, difference) => {
                    let mut sum = 0.;
                    for k in 0..5 {
                        let f = (1 << k) as f32;
                        sum +=
                            noise(x as f32 * f / 64., y as f32 * f / 64., seed.wrapping_add(k)) / f;
                    }
                    let n = (sum * 131.61).round() as u8;
                    for c in &mut p[..3] {
                        *c = if difference { c.abs_diff(n) } else { n };
                    }
                }
                Self::Fibers(seed, variance, strength) => {
                    let a = noise(x as f32 * 0.55, y as f32 / strength / 8., seed);
                    let b = noise(x as f32, y as f32 / strength, seed ^ 42);
                    p[..3].fill((128. + ((a * 0.7 + b * 0.3) - 0.5) * variance * 22.) as u8);
                }
                Self::Halftone(r, angles) => {
                    for (c, (s, k)) in angles.into_iter().enumerate() {
                        let a = (x as f32 * k + y as f32 * s) / (2. * r);
                        let b = (y as f32 * k - x as f32 * s) / (2. * r);
                        let dist = (a - a.round()).hypot(b - b.round());
                        p[c] = if dist < (1. - p[c] as f32 / 255.).sqrt() * 0.71 {
                            0
                        } else {
                            255
                        };
                    }
                }
                Self::Cells(size, seed, dots) => {
                    let mut best = f32::INFINITY;
                    let mut q = at(x, y);
                    for j in y / size - 1..=y / size + 1 {
                        for k in x / size - 1..=x / size + 1 {
                            let a = k * size + (rand(k, j, seed) * size as f32) as i32;
                            let b = j * size + (rand(k, j, !seed) * size as f32) as i32;
                            let d = ((a - x).pow(2) + (b - y).pow(2)) as f32;
                            if d < best {
                                q = at(a, b);
                                best = d;
                            }
                        }
                    }
                    if dots && best > 0.19 * (size * size) as f32 {
                        p[..3].fill(255);
                    } else {
                        p[..3].copy_from_slice(&q[..3]);
                    }
                }
                Self::Mezzotint(dx, dy, seed) => {
                    let t = rand(x / dx, y / dy, seed) * 255.;
                    for c in &mut p[..3] {
                        *c = if *c as f32 > t { 255 } else { 0 };
                    }
                }
                Self::Flare([cx, cy], amount) => {
                    let norm = |n: f64, extent: f32| {
                        if n.abs() <= 1. {
                            n as f32
                        } else {
                            n as f32 / extent
                        }
                    };
                    let d = (u - norm(cx, wf)).hypot((v - norm(cy, hf)) * hf / wf);
                    let light =
                        amount * ((-d * 14.).exp() + 0.24 * (-((d - 0.16) * 110.).powi(2)).exp());
                    for (c, k) in p.iter_mut().zip([1., 0.83, 0.64]) {
                        *c = (*c as f32 + (255 - *c) as f32 * light * k).round() as u8;
                    }
                }
                Self::Wind(dir, len) => {
                    let n = 1 + (rand(0, y, 13) * len as f32) as i32;
                    let mut sum = [0; 3];
                    for j in 0..=n {
                        let q = at(x + dir * j, y);
                        for c in 0..3 {
                            sum[c] += q[c] as i32;
                        }
                    }
                    for c in 0..3 {
                        p[c] = (sum[c] / (n + 1)) as u8;
                    }
                }
                Self::Tiles(count, offset, seed) => {
                    let size = (w.max(h) / count).max(1);
                    let shift = |s| (rand(x / size, y / size, s) * 2. - 1.) * size as f32 * offset;
                    sample(shift(seed), shift(!seed), false, p);
                }
                Self::Extrude(size, depth, pyramid, seed) => {
                    let (a, b) = (x % size, y % size);
                    let height = rand(x / size, y / size, seed) * depth;
                    let edge = a.min(b).min(size - 1 - a).min(size - 1 - b) as f32 / size as f32;
                    let slope = if pyramid {
                        edge * 2.
                    } else {
                        (edge * 8.).min(1.)
                    };
                    sample(
                        (0.5 - u) * height * slope,
                        (0.5 - v) * height * slope,
                        false,
                        p,
                    );
                    let shade = (1. - slope) * if a + b < size { 50. } else { -50. };
                    for c in &mut p[..3] {
                        *c = (*c as f32 + shade) as u8;
                    }
                }
                Self::Oil(r, style, shine) => {
                    let mut bins = [[0u32; 4]; 16];
                    let steps = r.min(2);
                    for a in -steps..=steps {
                        for b in -steps..=steps {
                            let q = at(x + a * r / steps, y + b * r / steps);
                            if q[3] == 0 {
                                continue;
                            }
                            let bin = &mut bins[(gray(q) * (15. - style) / 256.) as usize];
                            bin[3] += 1;
                            for c in 0..3 {
                                bin[c] += u32::from(q[c]);
                            }
                        }
                    }
                    let bin = bins.iter().max_by_key(|b| b[3]).unwrap();
                    let shade = shine * (gray(at(x - 1, y - 1)) - gray(at(x + 1, y + 1))) * 0.12;
                    if bin[3] > 0 {
                        for c in 0..3 {
                            p[c] = (bin[c] as f32 / bin[3] as f32 + shade).round() as u8;
                        }
                    }
                }
                Self::Convert(rgb, hsl) => {
                    let (a, b, c) = (p[0], p[1], p[2]);
                    let (r, g, b) = if rgb {
                        let (h, s, l) = crate::cximage::rgb_to_hsl(a, b, c);
                        if hsl {
                            (h, s, l)
                        } else {
                            let hi = a.max(b).max(c);
                            let lo = a.min(b).min(c);
                            (
                                h,
                                if hi == 0 {
                                    0
                                } else {
                                    ((hi - lo) as u16 * 255 / hi as u16) as u8
                                },
                                hi,
                            )
                        }
                    } else if hsl {
                        crate::cximage::hsl_to_rgb(a, b, c)
                    } else {
                        let l = c as f32 * (1. - b as f32 / 510.);
                        let s = if l <= 0. || l >= 255. {
                            0.
                        } else {
                            (c as f32 - l) * 255. / l.min(255. - l)
                        };
                        crate::cximage::hsl_to_rgb(a, s.round() as u8, l.round() as u8)
                    };
                    p[..3].copy_from_slice(&[r, g, b]);
                }
                Self::Curves(ref lut) => {
                    for c in 0..3 {
                        p[c] = lut[0][lut[c + 1][p[c] as usize] as usize];
                    }
                }
                Self::Shear(ref points, wrap) => {
                    let max = points.last().unwrap()[1];
                    let scale = if max <= 1. {
                        1.
                    } else if max <= 255. {
                        255.
                    } else {
                        max
                    };
                    let y = v as f64 * scale;
                    let k = points.partition_point(|p| p[1] < y);
                    let (a, b) = (points[k.saturating_sub(1)], points[k.min(points.len() - 1)]);
                    let t = ((y - a[1]) / (b[1] - a[1]).max(1e-8)).clamp(0., 1.);
                    sample(
                        (0.5 - ((a[0] + t * (b[0] - a[0])) / scale) as f32) * wf,
                        0.,
                        wrap,
                        p,
                    );
                }
                Self::Displace {
                    scale, tile, wrap, ..
                } => {
                    let m = map.as_ref().unwrap();
                    let mut q = [0; 4];
                    let (a, b) = if tile {
                        (
                            (x as f32 + 0.5) / m.width as f32 % 1.,
                            (y as f32 + 0.5) / m.height as f32 % 1.,
                        )
                    } else {
                        (u, v)
                    };
                    m.sample_projected(a as f64, b as f64, &mut q);
                    sample(
                        (q[0] as f32 - 128.) * scale[0] * 0.01,
                        (q[1] as f32 - 128.) * scale[1] * 0.01,
                        wrap,
                        p,
                    );
                }
                Self::Liquify {
                    ref grid,
                    width,
                    height,
                } => {
                    let (a, b) = (
                        (u * width as f32 - 0.5).max(0.),
                        (v * height as f32 - 0.5).max(0.),
                    );
                    let offset = |channel: usize| {
                        let get = |i: usize, j: usize| {
                            grid[j.min(height - 1) * width + i.min(width - 1)][channel]
                        };
                        let (i, j) = (a as usize, b as usize);
                        let line = |k| get(i, k) * (1. - a.fract()) + get(i + 1, k) * a.fract();
                        line(j) * (1. - b.fract()) + line(j + 1) * b.fract()
                    };
                    sample(offset(0), offset(1), false, p);
                }
                Self::Triangles(_) => unreachable!(),
            }
        }
        Ok(out)
    }
}
fn rand(x: i32, y: i32, seed: u32) -> f32 {
    hash((x as u32).wrapping_mul(0x9e3779b9) ^ (y as u32).wrapping_mul(0x85ebca6b) ^ seed) as f32
        / u32::MAX as f32
}
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (i, j) = (x.floor() as i32, y.floor() as i32);
    let smooth = |t: f32| t * t * (3. - 2. * t);
    let (u, v) = (smooth(x.fract()), smooth(y.fract()));
    let line = |k| rand(i, k, seed) * (1. - u) + rand(i + 1, k, seed) * u;
    line(j) * (1. - v) + line(j + 1) * v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn desc<const N: usize>(fields: [(&str, Item); N]) -> Descriptor {
        Descriptor {
            items: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        }
    }
    fn pair(x: i32, y: i32) -> Item {
        Item::Object(desc([("Hrzn", Item::Int(x)), ("Vrtc", Item::Int(y))]))
    }
    fn fixture() -> ImageSurface {
        ImageSurface {
            width: 16,
            height: 16,
            rgba: (0..256)
                .flat_map(|i| [i as u8, (i * 7) as u8, (i * 29) as u8, 255])
                .collect(),
        }
    }
    fn execute(id: i32, mut d: Descriptor) -> Result<ImageSurface> {
        d.items.push(("filterID".into(), Item::Int(id)));
        let mut image = fixture();
        Filter::read(&d)?.apply(&mut image, &mut 1_000_000)?;
        Ok(image)
    }
    #[test]
    fn authored_filters_are_repeatable_and_change_pixels() -> Result<()> {
        for id in [
            1131177075, 1147564611, 1180856947, 1131180616, 1131574132, 1349416044, 1299870830,
            1282306886, 1466852384, 1416393504, 1165522034, 1122, 1348620396, 1215521360,
            1399353888,
        ] {
            let d = desc([
                ("FlRs", Item::Int(47)),
                ("TlNm", Item::Int(2)),
                ("TlOf", Item::Int(45)),
                ("ShrP", Item::List(vec![pair(0, 0), pair(1, 1)])),
            ]);
            let output = execute(id, d.clone())?;
            assert_ne!(output.rgba, fixture().rgba, "filter {id}");
            assert_eq!(output, execute(id, d)?);
        }
        Ok(())
    }
    #[test]
    fn curves_and_displacement_map_use_the_selected_channels() -> Result<()> {
        let adj = desc([
            ("Chnl", Item::List(vec![Item::Enum("Rd  ".into())])),
            ("Crv ", Item::List(vec![pair(0, 255), pair(255, 0)])),
        ]);
        let image = execute(
            1131574899,
            desc([("Adjs", Item::List(vec![Item::Object(adj)]))]),
        )?;
        assert_eq!(&image.rgba[4..8], &[254, 7, 29, 255]);
        let mut bytes = vec![0; 8];
        bytes.extend(8u32.to_le_bytes());
        bytes.extend("warp.png".encode_utf16().flat_map(u16::to_le_bytes));
        let d = desc([
            ("DspF", Item::Raw(bytes)),
            ("HrzS", Item::Int(100)),
            ("filterID", Item::Int(1148416108)),
        ]);
        let mut stack = Effects {
            filters: vec![Filter::read(&d)?],
            ..Default::default()
        };
        stack.bind_maps(|name| {
            assert_eq!(name, "warp.png");
            Some(
                crate::encode_png_pixels(1, 1, &[129, 128, 0, 255])
                    .unwrap()
                    .into(),
            )
        });
        let mut image = fixture();
        stack.filters[0].apply(&mut image, &mut 1000)?;
        assert_eq!(&image.rgba[..4], &[1, 7, 29, 255]);
        Ok(())
    }
    #[test]
    fn geometry_filters_sample_displaced_source_and_reject_truncated_runs() -> Result<()> {
        let mut msh = vec![0u8; 64];
        msh[16..24].copy_from_slice(&[1, 0, 0, 0, 1, 0, 0, 0]);
        msh.extend([0, 0, 0, 0, 1, 0, 0, 0]);
        msh.extend(1f32.to_le_bytes());
        msh.extend([0; 4]);
        let img = execute(1282492025, desc([("LqMe", Item::Raw(msh.clone()))]))?;
        assert_eq!(img.rgba[0], 1);
        assert!(liquify(&msh[..79]).is_err());
        let pts = |dx| {
            Item::List(vec![
                pair(dx, 0),
                pair(dx + 16, 0),
                pair(dx + 16, 16),
                pair(dx, 16),
            ])
        };
        let quad = desc([("indices", Item::List((0..4).map(Item::Int).collect()))]);
        let d = desc([
            ("vertices", pts(0)),
            ("warpedVertices", pts(-1)),
            ("quads", Item::List(vec![Item::Object(quad)])),
        ]);
        assert_eq!(execute(442, d)?.rgba[0], 1);
        let vertices = |x: f32| {
            Item::Raw(
                [x, 0., x + 16., 0., x, 16.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            )
        };
        let shape = desc([
            ("originalVertexArray", vertices(0.)),
            ("deformedVertexArray", vertices(-1.)),
            (
                "indexArray",
                Item::Raw(
                    [0u32, 1, 2]
                        .into_iter()
                        .flat_map(u32::to_le_bytes)
                        .collect(),
                ),
            ),
        ]);
        for id in [943, 991] {
            assert_eq!(
                execute(
                    id,
                    desc([(
                        "puppetShapeList",
                        Item::List(vec![Item::Object(shape.clone())])
                    )])
                )?
                .rgba[0],
                1
            );
        }
        Ok(())
    }
}
