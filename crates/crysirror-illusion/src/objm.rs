// SPDX-License-Identifier: MPL-2.0
//! AI2's contiguous OBJM scene records. Serialized object keys are local
//! identities, never addresses. Keep offsets into one bounded, immutable pack.
pub(crate) mod wardrobe;
use super::Reader;
use anyhow::{Context, Result, ensure};
use crysirror_puppet::cpu_snapshot::SnapshotTexture;
use crysirror_scene::primitive_scene::{Primitive, Shape};
use glam::Mat4;
use std::{collections::BTreeMap, ops::Range, sync::Arc};

type Table = BTreeMap<[u8; 4], Range<usize>>;
pub(crate) struct Scenery {
    pub objects: Vec<Primitive>,
    /// Destination area and foot of each Exit_mNN portal in native space.
    pub portals: Vec<(u8, glam::Vec3)>,
}
pub(crate) struct Pack {
    data: Vec<u8>,
    models: BTreeMap<Vec<u8>, Table>,
    images: BTreeMap<Vec<u8>, Range<usize>>,
}
fn name(bytes: &[u8]) -> Vec<u8> {
    bytes
        .split(|&c| c == 0)
        .next()
        .unwrap()
        .to_ascii_lowercase()
}
fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}
fn records(bytes: &[u8], stride: usize) -> Result<std::slice::ChunksExact<'_, u8>> {
    ensure!(
        bytes.len().is_multiple_of(stride) && bytes.len() / stride <= 4096,
        "invalid OBJM table"
    );
    Ok(bytes.chunks_exact(stride))
}

pub(crate) fn picture_spans(data: &[u8], offset: usize) -> Result<Vec<Range<usize>>> {
    let mut src = Reader(data.get(offset..).context("invalid picture offset")?);
    let mut spans = Vec::new();
    while src.0.len() >= 18 {
        let head = src.0;
        let len = if head.starts_with(b"BM") {
            word(head, 2) as usize
        } else if head.starts_with(&[0, 0, 2]) && head[16] == 32 {
            let dim = |i| u16::from_le_bytes([head[i], head[i + 1]]) as usize;
            let (w, h) = (dim(12), dim(14));
            ensure!(
                (1..=4096).contains(&w) && (1..=4096).contains(&h),
                "AI2 TGA dimensions"
            );
            let size = 18 + w * h * 4;
            if head.get(size + 8..size + 24) == Some(b"TRUEVISION-XFILE") {
                size + 26
            } else {
                size
            }
        } else {
            break;
        };
        ensure!(len >= 18 && spans.len() < 1024, "invalid AI2 image block");
        let pos = data.len() - src.0.len();
        src.take(len)?;
        spans.push(pos..pos + len);
    }
    Ok(spans)
}

// Each MORP track references the mesh key rather than the frame key.
// The editor's neutral expression uses the open eyelids and closed mouth.
fn neutral_pose(bytes: &[u8]) -> Result<BTreeMap<u32, &[u8]>> {
    let mut src = Reader(bytes);
    let count = word(src.take(72)?, 68);
    ensure!(count <= 512, "invalid OBJM morph track count");
    let mut poses = BTreeMap::new();
    for _ in 0..count {
        let track = src.take(24)?;
        let key = word(track, 0);
        let keys = word(track, 20);
        ensure!(keys <= 4096, "invalid OBJM morph keys");
        for _ in 0..keys {
            let n = word(src.take(12)?, 8) as usize;
            ensure!(n <= 65536, "oversized OBJM morph");
            let vertices = src.take(n * 60)?;
            let pose = name(src.take(64)?);
            // The eyelash track shares its neutral open pose with other expressions.
            if pose.ends_with(b"_defo_aki")
                || pose == b"matu_defo_h_feraa_aki"
                || pose == b"kuch_kyoutuu_toji"
            {
                poses.entry(key).or_insert(vertices);
            }
        }
    }
    ensure!(src.0.is_empty(), "unknown OBJM morph tail");
    Ok(poses)
}

// ENVL stores a separate bone-local position per influence, followed by
// normal, vertex-index and weight arrays. Such points already include the
// mesh placement after resolving the bone. Applying FRAM again inverts some
// rear hairstyles or raises their side locks by the full character height.
fn envelopes(bytes: &[u8]) -> Result<BTreeMap<u32, &[u8]>> {
    let mut reader = Reader(bytes);
    let count = word(reader.take(72)?, 68);
    ensure!(count <= 512, "too many OBJM envelopes");
    let mut result = BTreeMap::new();
    for _ in 0..count {
        let start = reader.0;
        let header = reader.take(80)?;
        let bones = word(header, 76);
        ensure!((1..=512).contains(&bones), "invalid OBJM bone count");
        for _ in 0..bones {
            let n = word(reader.take(8)?, 4) as usize;
            ensure!(n <= 65536, "oversize OBJM bone");
            reader.take(n * 32)?;
        }
        let block = &start[..start.len() - reader.0.len()];
        ensure!(
            result.insert(word(header, 72), block).is_none(),
            "duplicate OBJM envelope"
        );
    }
    ensure!(reader.0.is_empty(), "unexpected OBJM envelope tail");
    Ok(result)
}
fn bind_vertices(block: &[u8], joints: &BTreeMap<u32, Mat4>, nv: usize) -> Result<Vec<glam::Vec3>> {
    let mut vertices = vec![glam::Vec3::ZERO; nv];
    let mut weights = vec![0f32; nv];
    let mut reader = Reader(block);
    for _ in 0..word(reader.take(80)?, 76) {
        let bone = joints
            .get(&reader.word()?)
            .context("missing OBJM envelope joint")?;
        let n = reader.word()? as usize;
        ensure!(n <= 65536, "oversize OBJM bone");
        let mut positions = Reader(reader.take(n * 12)?);
        reader.take(n * 12)?;
        let mut indices = Reader(reader.take(n * 4)?);
        for _ in 0..n {
            let index = indices.word()? as usize;
            let w = reader.scalar()?;
            ensure!(
                index < nv && (0.0..=1.001).contains(&w),
                "invalid OBJM influence"
            );
            vertices[index] += bone.transform_point3(positions.xyz()?) * w;
            weights[index] += w;
        }
    }
    for (point, total) in vertices.iter_mut().zip(weights) {
        ensure!(total > 0. && total.is_finite(), "unbound OBJM vertex");
        *point /= total;
    }
    Ok(vertices)
}

/// Resolve the opaque parent IDs once, preserving the native child order.
pub(crate) fn frames(bytes: &[u8]) -> Result<Vec<(&[u8], Option<usize>, Mat4)>> {
    let mut ids = BTreeMap::from([(0, (None, Mat4::IDENTITY))]);
    let mut frames = Vec::new();
    for r in records(bytes, 396)? {
        ensure!(frames.len() < 65536, "OBJM frame limit");
        let mut values = [0.; 16];
        let mut matrix = Reader(&r[68..]);
        for v in &mut values {
            *v = matrix.scalar()?;
        }
        let &(index, parent) = ids.get(&word(r, 172)).context("unresolved OBJM parent")?;
        let transform = parent * Mat4::from_cols_array(&values);
        ensure!(transform.is_finite(), "invalid OBJM transform");
        ids.insert(word(r, 64), (Some(frames.len()), transform));
        frames.push((r, index, transform));
    }
    Ok(frames)
}

impl Pack {
    /// Keep the eye attachments of the initial rig. The last eleven models
    /// are nine facial variants followed by the title sky and beach.
    pub fn opening(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= 64 << 20, "oversized AI2 opening pack");
        let start = bytes
            .windows(12)
            .enumerate()
            .rev()
            .filter(|(_, s)| s.starts_with(b"OBJM") && s[4..] == [0; 8])
            .nth(10)
            .context("missing title models")?
            .0;
        Self::read_pack(bytes.to_vec(), Some(start))
    }
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        Self::read_pack(data, None)
    }
    fn read_pack(data: Vec<u8>, faces: Option<usize>) -> Result<Self> {
        ensure!(data.len() <= 64 << 20, "AI2 scene pack too large");
        let mut src = Reader(&data);
        let mut models = BTreeMap::new();
        let mut names = BTreeMap::new();
        let mut count = 0;
        while src.0.starts_with(b"OBJM") {
            count += 1;
            ensure!(
                count <= 64 && src.take(12)?[4..] == [0; 8],
                "invalid OBJM header"
            );
            let mut table = Table::new();
            loop {
                let tag: [u8; 4] = src.take(4)?.try_into()?;
                let len = src.word()? as usize;
                let pos = data.len() - src.0.len();
                let body = src.take(len)?;
                ensure!(
                    table.len() < 32 && table.insert(tag, pos..pos + len).is_none(),
                    "invalid OBJM sections"
                );
                if tag == *b"TEXT" && !(count == 1 && faces.is_some()) {
                    for record in records(body, 204)? {
                        let key = name(&record[68..132]);
                        let size = word(record, 200) as usize;
                        let value = names.entry(key).or_insert(size);
                        if *value == 0 {
                            *value = size;
                        }
                        ensure!(names.len() <= 1024, "too many OBJM textures");
                    }
                }
                if tag == *b"FOG " {
                    break;
                }
            }
            if let Some(offset) = faces.filter(|_| count == 1) {
                ensure!(
                    offset >= data.len() - src.0.len() && src.0.starts_with(b"ENVL"),
                    "invalid AI2 editor rig"
                );
                models.insert(b"b00_00_00.x".to_vec(), table);
                src = Reader(&data[offset..]);
                continue;
            }
            // The H and G editor takes carry bone-local positions after FOG.
            if src.0.starts_with(b"ENVL") {
                src.take(4)?;
                let size = src.word()? as usize;
                let offset = data.len() - src.0.len();
                src.take(size)?;
                table.insert(*b"ENVL", offset..offset + size);
            }
            if !src.0.starts_with(b"OBJM") {
                let key = name(&src.take(20880)?[..64]);
                // The editor stores a separate table of vertex indices
                // between the final face variant and its sky model.
                if key == b"f03_02_03.x" && src.0.get(1926..1930) == Some(b"OBJM") {
                    src.take(1926)?;
                }
                ensure!(
                    key.ends_with(b".x") && models.insert(key, table).is_none(),
                    "invalid OBJM scene name"
                );
            }
        }
        ensure!(
            !models.is_empty() && !names.is_empty(),
            "missing AI2 scenes"
        );
        let spans = picture_spans(&data, data.len() - src.0.len())?;
        let mut images = align(&data, names, spans)?;
        if models.contains_key(b"f01_02_01.x".as_slice()) {
            // The X00 face atlas group follows the map textures and
            // precedes the X01 eye and X02 brow textures in this build.
            let spans = picture_spans(&data, data.len() - src.0.len())?;
            ensure!(
                spans.len() == 127
                    && spans[72..90].iter().all(|r| r.len() == 196664)
                    && spans[92].len() == 65580,
                "unknown AI2 face atlas layout"
            );
            // Two identical size pairs precede the water textures. The
            // earlier one belongs to a different prop, not the Moai.
            ensure!(
                spans[30].len() == 12344 && spans[31].len() == 16428,
                "unexpected AI2 title props"
            );
            images.insert(b"t01_04_01.bmp".to_vec(), spans[30].clone());
            images.insert(b"t01_04_02.tga".to_vec(), spans[31].clone());
            images.insert(b"x00_00_00.bmp".to_vec(), spans[70].clone());
            images.insert(b"x01_00_00.tga".to_vec(), spans[90].clone());
            images.insert(b"x01_00_01.bmp".to_vec(), spans[91].clone());
            images.insert(b"x02_00_00.tga".to_vec(), spans[92].clone());
            for (i, r) in spans[72..81].iter().enumerate() {
                images.insert(
                    format!("x00_{:02}_{:02}.bmp", i / 3 + 1, i % 3 + 1).into_bytes(),
                    r.clone(),
                );
            }
        }
        Ok(Self {
            data,
            models,
            images,
        })
    }

    pub fn scenery(&self, area: u8) -> Result<Scenery> {
        let mut level = self.model(area as usize + 1)?;
        if self.models.contains_key(b"m00_00.x".as_slice()) {
            let mut sky = self.model(0)?;
            level.objects.append(&mut sky.objects);
        }
        // A blended shadow drawn before its receiver would write depth over
        // the floor. Submit opaque surfaces first, then cutouts and overlays.
        level.objects.sort_by_cached_key(|o| {
            if o.opacity < 1. {
                2
            } else if o
                .texture
                .as_ref()
                .is_some_and(|t| t.rgba.chunks_exact(4).any(|p| p[3] != 255))
            {
                1
            } else {
                0
            }
        });
        Ok(level)
    }

    fn model(&self, number: usize) -> Result<Scenery> {
        self.named(&format!("m{number:02}_00.x"), None, None, None)
    }
    pub fn hair(data: Vec<u8>, expected: &[(char, u8)]) -> Result<Self> {
        let pack = Self::parse(data)?;
        ensure!(
            pack.models.len() == expected.len()
                && expected.iter().all(|(prefix, id)| pack
                    .models
                    .contains_key(format!("{prefix}00_00_{id:02}.x").as_bytes())),
            "unexpected editor hair models"
        );
        Ok(pack)
    }
    pub fn brows(&mut self, atlas: &[u8]) -> Result<()> {
        let spans = picture_spans(atlas, 0)?;
        let default = self
            .images
            .get(b"x02_00_00.tga".as_slice())
            .context("missing AI2 default brow")?;
        ensure!(
            spans.len() == 4
                && spans.iter().all(|r| r.len() == 65580)
                && self.data[default.clone()] == atlas[spans[0].clone()],
            "unknown AI2 brow atlas"
        );
        for (i, span) in spans.into_iter().enumerate().skip(1) {
            let key = format!("x02_{i:02}_00.tga").into_bytes();
            if !self.images.contains_key(&key) {
                let start = self.data.len();
                self.data.extend_from_slice(&atlas[span]);
                self.images.insert(key, start..self.data.len());
            }
        }
        Ok(())
    }
    pub fn face(&self, choices: &[u8; 11], tint: [u8; 3]) -> Result<Vec<Primitive>> {
        let [shape, height, pattern, brow, ..] = *choices;
        ensure!(
            shape < 3 && height < 3 && pattern < 3 && brow < 3,
            "invalid AI2 face"
        );
        let name = format!("f{:02}_02_{:02}.x", shape + 1, height + 1);
        // 0x559e20 maps the two additional skin styles onto the third face set.
        let tone = match choices[8] {
            0 => 2,
            1 => 1,
            2..=4 => 3,
            _ => anyhow::bail!("invalid AI2 skin"),
        };
        let skin = format!("x00_{tone:02}_{:02}.bmp", pattern + 1);
        let brows = format!("x02_{:02}_00.tga", brow + 1);
        let mut objects = self
            .named(&name, Some(skin.as_bytes()), None, Some(brows.as_bytes()))?
            .objects;
        objects.extend(
            self.named("b00_00_00.x", Some(skin.as_bytes()), Some(tint), None)?
                .objects
                .into_iter()
                .rev(),
        );
        Ok(objects)
    }
    pub fn locks(&self, prefix: char, id: u8, tint: [u8; 3]) -> Result<Vec<Primitive>> {
        Ok(self
            .named(&format!("{prefix}00_00_{id:02}.x"), None, Some(tint), None)?
            .objects)
    }
    fn named(
        &self,
        key: &str,
        skin: Option<&[u8]>,
        tint: Option<[u8; 3]>,
        brow: Option<&[u8]>,
    ) -> Result<Scenery> {
        let table = self
            .models
            .get(key.as_bytes())
            .context("missing AI2 area model")?;
        let section = |tag: &[u8; 4]| -> Result<&[u8]> {
            Ok(&self.data[table.get(tag).context("missing OBJM section")?.clone()])
        };
        let eyes = key == "b00_00_00.x";
        let mut poses = BTreeMap::new();
        if skin.is_some() && !eyes {
            poses = neutral_pose(section(b"MORP")?)?;
        }
        let mut materials = BTreeMap::new();
        for r in records(section(b"MATE")?, 140)? {
            let mut m = Reader(&r[68..]);
            let rgb = m.xyz()?.clamp(glam::Vec3::ZERO, glam::Vec3::ONE);
            materials.insert(
                word(r, 64),
                (
                    (rgb * 255.).to_array().map(|v| v.round() as u8),
                    m.scalar()?.clamp(0., 1.),
                ),
            );
        }
        let mut textures = BTreeMap::new();
        let mut cache = BTreeMap::new();
        let mut budget = 64usize << 20;
        for r in records(section(b"TEXT")?, 204)? {
            let filename = name(&r[68..132]);
            if eyes && !filename.starts_with(b"x01_") && filename != b"x00_00_00.bmp" {
                continue;
            }
            let texture_name = if filename == b"x00_00_00.bmp" {
                skin.unwrap_or(&filename)
            } else if filename == b"x02_00_00.tga" {
                brow.filter(|k| self.images.contains_key(*k))
                    .unwrap_or(&filename)
            } else {
                &filename
            };
            let range = self
                .images
                .get(texture_name)
                .context("missing OBJM texture")?;
            let bytes = &self.data[range.clone()];
            let mut load = || -> Result<SnapshotTexture> {
                let image = if bytes.starts_with(b"BM") {
                    crysirror_image::decode_standard(bytes)?
                } else {
                    crysirror_image::decode_tga(bytes)?
                };
                budget = budget
                    .checked_sub(image.rgba.len())
                    .context("AI2 texture budget")?;
                Ok(SnapshotTexture {
                    size: [image.width, image.height],
                    rgba: image.rgba.into(),
                })
            };
            let texture = match cache.entry(range.start) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => e.insert(load()?),
            };
            textures.insert(word(r, 64), texture.clone());
        }
        let mut world = BTreeMap::new();
        let mut joints = BTreeMap::new();
        for (r, _, transform) in frames(section(b"FRAM")?)? {
            joints.insert(word(r, 64), transform);
            if word(r, 176) != 0 {
                let key = name(&r[..64]);
                let exit = key
                    .strip_prefix(b"exit_m")
                    .and_then(|tail| tail.get(..2))
                    .and_then(|digits| std::str::from_utf8(digits).ok()?.parse::<u8>().ok())
                    .filter(|v| (1..=10).contains(v))
                    .map(|v| v - 1);
                world.insert(
                    word(r, 176),
                    (
                        transform,
                        exit,
                        key == b"sky" || key == b"weather11_sky_layer1",
                        key.starts_with(b"b_on_me") || key == b"b_on_mimi" || key == b"b_on_zura",
                        key.starts_with(b"b_on_mekuro"),
                    ),
                );
            }
        }
        let envelopes = table
            .get(b"ENVL")
            .map(|r| envelopes(&self.data[r.clone()]))
            .transpose()?
            .unwrap_or_default();
        let mut src = Reader(section(b"MESH")?);
        let mut objects = vec![];
        let mut portals = vec![];
        let mut remaining = 65536usize;
        while !src.0.is_empty() {
            let group = src.0.get(..72).context("truncated OBJM mesh group")?;
            let &(transform, portal, sky, eye_part, is_iris) =
                world.get(&word(group, 64)).context("unbound OBJM mesh")?;
            let parts = word(group, 68) as usize;
            ensure!(
                parts > 0 && parts <= 512 - objects.len(),
                "invalid OBJM mesh count"
            );
            if parts > 1 {
                src.take(72)?;
            }
            for _ in 0..parts {
                let r = src.take(404)?;
                let nv = word(r, 136) as usize;
                let ni = word(r, 140) as usize;
                ensure!(
                    nv <= 65536 && ni % 3 == 0 && ni / 3 <= remaining,
                    "invalid OBJM geometry"
                );
                remaining -= ni / 3;
                if eyes && !eye_part {
                    src.take(nv * 60 + ni * 2)?;
                    continue;
                }
                let mut vertices = Vec::with_capacity(nv);
                let raw = src.take(nv * 60)?;
                let posed = poses.get(&word(group, 64)).copied().unwrap_or(raw);
                ensure!(posed.len() == raw.len(), "invalid AI2 morph count");
                let bound = envelopes
                    .get(&word(group, 64))
                    .map(|block| bind_vertices(block, &joints, nv))
                    .transpose()?;
                for (i, v) in posed.chunks_exact(60).enumerate() {
                    let p = match &bound {
                        Some(coords) => coords[i],
                        None => transform.transform_point3(Reader(v).xyz()?),
                    };
                    ensure!(p.is_finite(), "invalid OBJM point");
                    let mut uv = Reader(&v[28..]);
                    vertices.push(([p.x, p.y, -p.z], [uv.scalar()?, uv.scalar()?]));
                }
                if let Some(id) = portal {
                    ensure!(nv > 0, "empty AI2 portal");
                    let mut low = glam::Vec3::splat(f32::INFINITY);
                    let mut high = -low;
                    for &([x, y, z], _) in &vertices {
                        let p = glam::Vec3::new(x, y, -z);
                        low = low.min(p);
                        high = high.max(p);
                    }
                    // Nodes record feet, not eye height. A tall portal can span
                    // two storeys, so match its lower edge to the floor.
                    let mut foot = low * 0.5 + high * 0.5;
                    foot.y = low.y;
                    portals.push((id, foot));
                }
                let mut faces = Vec::with_capacity(ni / 3);
                for tri in src.take(ni * 2)?.chunks_exact(6) {
                    let corner = |i| {
                        vertices
                            .get(u16::from_le_bytes([tri[i], tri[i + 1]]) as usize)
                            .copied()
                            .context("bad OBJM index")
                    };
                    faces.push([corner(0)?, corner(2)?, corner(4)?]);
                }
                let &(color, opacity) = materials
                    .get(&word(r, 76))
                    .context("unknown OBJM material")?;
                let texture = match word(r, 80) {
                    0 => None,
                    id => Some(textures.get(&id).context("unknown OBJM texture")?.clone()),
                };
                // Use the daylight dome only. Other children of the sky
                // model are distinct nighttime or weather passes.
                if opacity == 0. || key == "m00_00.x" && !sky {
                    continue;
                }
                let color = if !eyes
                    && tint.is_some()
                    && !name(&group[..64]).starts_with(b"b_on_kami_ribon")
                {
                    tint.unwrap_or(color)
                        .map(|x| 40 + (x as u16 * 215 / 255) as u8)
                } else if is_iris {
                    tint.unwrap_or(color)
                } else {
                    color
                };
                objects.push(Primitive {
                    shape: Shape::Mesh(Arc::from(faces)),
                    chain: vec![],
                    color,
                    opacity,
                    lit: false,
                    texture,
                });
            }
        }
        ensure!(!objects.is_empty(), "empty OBJM area");
        Ok(Scenery { objects, portals })
    }
}

// Image records follow filename order, including unused entries. Align only
// like formats. Minimize size changes (some shipped BMPs were re-palettized).
fn align(
    data: &[u8],
    names: BTreeMap<Vec<u8>, usize>,
    spans: Vec<Range<usize>>,
) -> Result<BTreeMap<Vec<u8>, Range<usize>>> {
    let extra = spans
        .len()
        .checked_sub(names.len())
        .context("missing AI2 images")?;
    ensure!(extra <= 128, "unsupported AI2 texture layout");
    let mut cost = vec![0usize; extra + 1];
    let mut matched = vec![vec![false; extra + 1]; names.len()];
    for (i, (key, &size)) in names.iter().enumerate() {
        let bmp = key.ends_with(b".bmp");
        ensure!(bmp || key.ends_with(b".tga"), "unsupported OBJM image");
        for skip in 0..=extra {
            let span = &spans[i + skip];
            let take = if data[span.clone()].starts_with(b"BM") == bmp {
                cost[skip] + usize::from(size != 0 && size != span.len())
            } else {
                usize::MAX / 2
            };
            let pass = if skip == 0 {
                usize::MAX / 2
            } else {
                cost[skip - 1]
            };
            matched[i][skip] = take < pass;
            cost[skip] = take.min(pass);
        }
    }
    ensure!(
        cost[extra] <= names.len() / 10,
        "incompatible OBJM texture layout"
    );
    let mut images = BTreeMap::new();
    let mut skip = extra;
    for (i, key) in names.into_keys().enumerate().rev() {
        while !matched[i][skip] {
            skip = skip.checked_sub(1).context("missing OBJM texture match")?;
        }
        images.insert(key, spans[i + skip].clone());
    }
    Ok(images)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texture_order_keeps_unreferenced_images_out() -> Result<()> {
        let spans = vec![0..2, 2..5, 5..9];
        let names = BTreeMap::from([(b"a.bmp".to_vec(), 2), (b"b.bmp".to_vec(), 4)]);
        let result = align(b"BMBM0BM00", names.clone(), spans.clone())?;
        assert_eq!(result[b"b.bmp".as_slice()], 5..9);
        assert!(align(b"BM0000000", names, spans).is_err());
        assert!(Pack::parse(b"OBJM".to_vec()).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "requires the installed AI2 scenes"]
    fn installed_areas() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("ILLUSION_GMAP_DIR").unwrap());
        let pack = Pack::parse(std::fs::read(dir.join("AI2_01.pp"))?)?;
        for id in 0..10 {
            let scene = pack.scenery(id).with_context(|| format!("area {id}"))?;
            assert!(!scene.portals.is_empty());
            assert!(scene.objects.iter().any(|o| o.texture.is_some()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod fixture {
    use super::*;
    fn chunk(file: &mut Vec<u8>, key: &[u8; 4], payload: &[u8]) {
        file.extend_from_slice(key);
        file.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        file.extend_from_slice(payload);
    }
    fn scalars(dst: &mut [u8], values: &[f32]) {
        for (d, x) in dst.chunks_exact_mut(4).zip(values) {
            d.copy_from_slice(&x.to_le_bytes());
        }
    }
    fn model(index: u16) -> Vec<u8> {
        let mut data = b"OBJM".to_vec();
        data.resize(12, 0);
        let mut m = [0; 140];
        m[64] = 1;
        scalars(&mut m[68..], &[1.; 4]);
        chunk(&mut data, b"MATE", &m);
        let mut t = [0; 204];
        t[64] = 2;
        t[68..73].copy_from_slice(b"a.tga");
        t[200] = 22;
        chunk(&mut data, b"TEXT", &t);
        let mut mesh = vec![0; 404 + 3 * 60];
        mesh[64] = 3;
        mesh[68] = 1;
        mesh[76] = 1;
        mesh[80] = 2;
        mesh[136] = 3;
        mesh[140] = 3;
        scalars(&mut mesh[464..], &[1., 0., 0.]);
        scalars(&mut mesh[524..], &[0., 1., 0.]);
        mesh.extend_from_slice(&[0, 0, 1, 0]);
        mesh.extend_from_slice(&index.to_le_bytes());
        chunk(&mut data, b"MESH", &mesh);
        let mut f = [0; 396 * 2];
        f[64] = 4;
        scalars(
            &mut f[68..],
            &Mat4::from_translation(glam::Vec3::Z).to_cols_array(),
        );
        f[396 + 64] = 5;
        f[396 + 172] = 4;
        f[396 + 176] = 3;
        scalars(
            &mut f[396 + 68..],
            &Mat4::from_translation(glam::Vec3::X).to_cols_array(),
        );
        chunk(&mut data, b"FRAM", &f);
        chunk(&mut data, b"FOG ", &[0; 32]);
        data.extend_from_slice(b"m01_00.x");
        data.resize(data.len() + 20880 - 8, 0);
        data.extend_from_slice(&[
            0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 40, 30, 20, 10, 255,
        ]);
        data
    }
    #[test]
    fn weighted_bind_positions() -> Result<()> {
        let mut data = vec![0; 72 + 80];
        data[68] = 1;
        data[72 + 72] = 9;
        data[72 + 76] = 2;
        for (joint, weight) in [(1u32, 0.25f32), (2, 0.75)] {
            data.extend(joint.to_le_bytes());
            data.extend(1u32.to_le_bytes());
            data.extend(1f32.to_le_bytes());
            data.extend([0; 24]); // remaining coordinates, normal and vertex index
            data.extend(weight.to_le_bytes());
        }
        let joints = BTreeMap::from([
            (1, Mat4::IDENTITY),
            (2, Mat4::from_translation(glam::Vec3::Y * 4.)),
        ]);
        let block = envelopes(&data)?[&9];
        assert_eq!(
            bind_vertices(block, &joints, 1)?,
            [glam::Vec3::new(1., 3., 0.)]
        );
        assert!(bind_vertices(block, &joints, 2).is_err());
        assert!(bind_vertices(block, &BTreeMap::new(), 1).is_err());
        assert!(envelopes(&data[..data.len() - 1]).is_err());
        let n = data.len();
        data[n - 8] = 1;
        assert!(bind_vertices(envelopes(&data)?[&9], &joints, 1).is_err());
        Ok(())
    }

    #[test]
    fn nested_frames_and_tga() -> Result<()> {
        let objects = Pack::parse(model(2))?.scenery(0)?.objects;
        let Shape::Mesh(tris) = &objects[0].shape else {
            panic!()
        };
        assert_eq!(tris[0][1].0, [2., 0., -1.]);
        assert_eq!(
            &*objects[0].texture.as_ref().unwrap().rgba,
            &[10, 20, 30, 255]
        );
        assert!(Pack::parse(model(3))?.scenery(0).is_err());
        let mut bad = model(2);
        bad.pop();
        assert!(Pack::parse(bad).is_err());
        Ok(())
    }
}
