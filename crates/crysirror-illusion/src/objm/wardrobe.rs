// SPDX-License-Identifier: MPL-2.0
//! The standing B01 take shares the editor's head joint and size controls.
//! Retain only the clothed meshes and the keys used for idle, greeting and gait.
mod motion;
use super::{
    BTreeMap, Mat4, Primitive, Reader, Shape, SnapshotTexture, bind_vertices, envelopes, frames,
    name, records, word,
};
use anyhow::{Context, Result, ensure};
use glam::Vec3;
pub(crate) use motion::Motion;
use std::sync::Arc;

pub(crate) const STYLES: u8 = 3;
pub(crate) const FIRST: u8 = 12;
pub(crate) const LAST: u8 = 24;

pub(crate) struct Fabric(Vec<SnapshotTexture>);
impl Fabric {
    pub(crate) fn read(read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>) -> Result<Self> {
        // X10, X12, X13 and X14 have independent strides in the system atlas.
        // Only the first palette of each arm, hand and leg colour is bare skin.
        let mut images = Vec::new();
        for (base, len, stride, count) in [
            (71325076, 196664, 196664, 5),
            (73267980, 24632, 24632 * 12, 3),
            (74167076, 12344, 12344 * 12, 3),
            (74709820, 98360, 98360 * 14, 3),
            (97780856, 262188, 262188, 2),
            (99616172, 262188, 262188 * 4, 3),
            (105941744, 49208, 49208, 1),
            (91951000, 262188, 262188, 1),
            (106138576, 49208, 49208, 1),
        ] {
            for i in 0..count {
                let mut bytes = vec![0u8; len];
                read(base + i * stride, &mut bytes)?;
                ensure!(
                    super::picture_spans(&bytes, 0)? == [0..len],
                    "invalid B01 texture record"
                );
                let mut img = if bytes.starts_with(b"BM") {
                    crysirror_image::decode_standard(&bytes)?
                } else {
                    crysirror_image::decode_tga(&bytes)?
                };
                // The outer layers are opaque in this preview. Cutouts for
                // alternate underlayers have no corresponding pass here.
                for a in img.rgba.iter_mut().skip(3).step_by(4) {
                    *a = 255;
                }
                images.push(SnapshotTexture {
                    size: [img.width, img.height],
                    rgba: img.rgba.into(),
                });
            }
        }
        Ok(Self(images))
    }
    fn get(&self, kind: Part, skin: u8, style: u8) -> Result<SnapshotTexture> {
        let body = match skin {
            0 => 1,
            1 => 0,
            2..=4 => skin as usize,
            _ => anyhow::bail!("invalid B01 skin"),
        };
        let tone = body.min(2);
        let i = match kind {
            Part::Neck => body,
            Part::Arm => 5 + tone,
            Part::Hand => 8 + tone,
            Part::Leg | Part::Ankle(_) => 11 + tone,
            Part::Shirt => 14 + usize::from(style == 1),
            Part::Skirt => 16 + style as usize,
            Part::Loafer => 19,
            Part::Tshirt => 20,
            Part::Trainer => 21,
        };
        Ok(self.0.get(i).context("invalid B01 material")?.clone())
    }
}
#[derive(Copy, Clone)]
enum Part {
    Neck,
    Arm,
    Hand,
    Leg,
    Shirt,
    Skirt,
    Ankle(bool),
    Loafer,
    Trainer,
    Tshirt,
}
struct Piece {
    part: Part,
    uv: Vec<[f32; 2]>,
    faces: Vec<[u16; 3]>,
    forearm: Vec<[u16; 3]>,
    influences: Vec<u8>,
}
struct Joint {
    id: u32,
    parent: Option<usize>,
    local: Mat4,
    keys: Vec<(f32, Mat4)>,
    size: Option<(Vec3, Vec3)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Clip {
    Idle,
    Walk,
    Greet,
}
pub(crate) struct Take {
    pub clip: Clip,
    pub elapsed: u64,
    pub tick: u64,
    pub skin: u8,
    pub size: u16,
    pub style: u8,
    pub hair: std::ops::Range<usize>,
}
impl Take {
    fn frame(tick: u64) -> f32 {
        let steps = u64::from(LAST - FIRST) * 2;
        LAST as f32 - steps.abs_diff(tick % (steps * 2)) as f32 * 0.5
    }
}
impl Joint {
    fn sample(&self, time: f32) -> Mat4 {
        let end = self.keys.partition_point(|&(t, _)| t <= time);
        if end == 0 {
            return self.local;
        }
        let (start, a) = self.keys[end - 1];
        let Some(&(stop, b)) = self.keys.get(end) else {
            return a;
        };
        if start == time {
            return a;
        }
        let f = (time - start) / (stop - start);
        let (s, r, p) = a.to_scale_rotation_translation();
        let (t, q, v) = b.to_scale_rotation_translation();
        Mat4::from_scale_rotation_translation(
            s.lerp(t, f),
            r.normalize().slerp(q.normalize(), f),
            p.lerp(v, f),
        )
    }
}
pub(crate) struct Wardrobe {
    parts: Vec<Piece>,
    joints: Vec<Joint>,
    body: [usize; 6],
    head: usize,
    rest_inverse: Mat4,
}
fn matrix(bytes: &[u8]) -> Result<Mat4> {
    let mut src = Reader(bytes);
    let mut values = [0.; 16];
    for v in &mut values {
        *v = src.scalar()?;
    }
    Ok(Mat4::from_cols_array(&values))
}

// ANIM has a 24-byte track header and 220-byte keys. Skip the thousands of
// unrelated keys between tracks rather than staging the entire 23 MB clip.
fn animations(
    read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>,
) -> Result<BTreeMap<u32, Vec<(f32, Mat4)>>> {
    let mut header = [0; 72];
    read(3144954, &mut header)?;
    let mut pos = 3144954 + 72;
    let mut tracks = BTreeMap::new();
    ensure!(word(&header, 68) == 160, "unrecognized B01 clip");
    for _ in 0..160 {
        let mut track = [0; 24];
        read(pos, &mut track)?;
        let count = word(&track, 20) as usize;
        pos += 24;
        ensure!(
            (1..=4096).contains(&count) && pos + count as u64 * 220 <= 26290006,
            "invalid B01 track"
        );
        // Sparse tracks have different key densities. Keep interpolation
        // neighbours on both sides of each range, never index by frame number.
        let mut keys = Vec::new();
        let mut next = 0;
        for (start, stop) in [(12., 24.), (40., 60.), (280., 320.)] {
            if next == count {
                break;
            }
            let (mut lo, mut hi) = (next, count);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let mut bytes = [0; 4];
                read(pos + mid as u64 * 220, &mut bytes)?;
                if Reader(&bytes).scalar()? < start {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            next = lo.saturating_sub(1).max(next);
            while next < count {
                let mut data = [0; 220 * 4];
                let n = (count - next).min(4) * 220;
                read(pos + next as u64 * 220, &mut data[..n])?;
                for key in data[..n].chunks_exact(220) {
                    let time = Reader(key).scalar()?;
                    ensure!(
                        keys.last().is_none_or(|&(prev, _)| prev <= time),
                        "unsorted B01 keys"
                    );
                    keys.push((time, matrix(&key[52..])?));
                    next += 1;
                    if time >= stop {
                        break;
                    }
                }
                if keys.last().is_some_and(|k| k.0 >= stop) {
                    break;
                }
            }
        }
        ensure!(
            tracks.insert(word(&track, 0), keys).is_none(),
            "duplicate B01 track"
        );
        pos += count as u64 * 220;
    }
    ensure!(pos == 26290006, "invalid B01 clip length");
    Ok(tracks)
}
impl Wardrobe {
    pub(crate) fn read(
        data: &[u8],
        read: &mut impl FnMut(u64, &mut [u8]) -> Result<()>,
    ) -> Result<Self> {
        ensure!(
            data.len() == 3144954 + 3198232 + 64
                && &data[..4] == b"OBJM"
                && &data[3144946..3144950] == b"ANIM"
                && word(data, 3144950) == 23145052
                && &data[3144954..3144958] == b"ENVL"
                && word(data, 3144958) == 3198224
                && name(&data[data.len() - 64..]) == b"b01_00_00.x",
            "unknown B01 rig"
        );
        let mut tracks = animations(read)?;
        let mut src = Reader(&data[12..3144946]);
        let mut sections = BTreeMap::new();
        while !src.0.is_empty() {
            let tag = src.take(4)?;
            let len = src.word()? as usize;
            ensure!(
                sections.len() < 16 && sections.insert(tag, src.take(len)?).is_none(),
                "invalid B01 section"
            );
        }
        let frame = frames(
            sections
                .get(b"FRAM".as_slice())
                .context("missing B01 frames")?,
        )?;
        let mut joints = Vec::new();
        let mut named = BTreeMap::new();
        let mut rest = BTreeMap::new();
        for (i, &(record, parent, world)) in frame.iter().enumerate() {
            let id = word(record, 64);
            ensure!(rest.insert(id, world).is_none(), "duplicate B01 joint");
            named.insert(name(&record[..64]), i);
            joints.push(Joint {
                id,
                parent,
                local: matrix(&record[68..])?,
                keys: tracks.remove(&id).unwrap_or_default(),
                size: None,
            });
        }
        ensure!(tracks.is_empty(), "unbound B01 tracks");
        let find = |key: &str| {
            named
                .get(key.as_bytes())
                .copied()
                .with_context(|| format!("missing B01 joint {key}"))
        };
        let head = find("b_nz_atama")?;
        let body = [
            find("b_kn_momo_l")?,
            find("b_kn_hiza_l")?,
            find("b_kn_momo_r")?,
            find("b_kn_hiza_r")?,
            find("b_kn_kosi")?,
            find("b_kn_mune")?,
        ];
        let rest_inverse = frame[head].2.inverse();
        ensure!(rest_inverse.is_finite(), "singular B01 head transform");
        // 0x559e20 interpolates the two local marker positions per side.
        for side in ["l", "r"] {
            let joint = find(&format!("b_kp_{side}mune1"))?;
            let lo = find(&format!("b_nz_mune_{side}min"))?;
            let hi = find(&format!("b_nz_mune_{side}max"))?;
            ensure!(
                joints[lo].parent == joints[joint].parent
                    && joints[hi].parent == joints[joint].parent,
                "incompatible B01 markers"
            );
            joints[joint].size = Some((
                joints[lo].local.w_axis.truncate(),
                joints[hi].local.w_axis.truncate(),
            ));
        }
        let binds = envelopes(&data[3144962..data.len() - 64])?;
        let textures = records(
            sections
                .get(b"TEXT".as_slice())
                .context("missing B01 textures")?,
            204,
        )?
        .map(|r| (word(r, 64), name(&r[68..132])))
        .collect::<BTreeMap<_, _>>();
        let mut src = Reader(
            sections
                .get(b"MESH".as_slice())
                .context("missing B01 meshes")?,
        );
        let mut parts = Vec::new();
        while !src.0.is_empty() {
            let count = word(src.0.get(..72).context("short B01 mesh")?, 68);
            ensure!((1..=64).contains(&count), "invalid B01 group");
            if count > 1 {
                src.take(72)?;
            }
            for _ in 0..count {
                let r = src.take(404)?;
                let nv = word(r, 136) as usize;
                let ni = word(r, 140) as usize;
                ensure!(
                    nv <= 65536 && ni <= 196608 && ni % 3 == 0,
                    "invalid B01 geometry"
                );
                let vertices = src.take(nv * 60)?;
                let indices = src.take(ni * 2)?;
                let (part, tex) = match name(&r[..64]).as_slice() {
                    b"b_on_bodyshape_  0" => (Part::Leg, "x14"),
                    b"b_on_kawashape_  1" => (Part::Ankle(false), "x14"),
                    b"b_on_undoshape_  0" => (Part::Ankle(true), "x14"),
                    b"b_on_undoshape_  1" => (Part::Trainer, "x52"),
                    b"b_on_taiso_o_ashape" | b"b_on_taiso_o_bshape" => (Part::Tshirt, "x36"),
                    b"b_on_bodyshape_  1" => (Part::Neck, "x10"),
                    b"b_on_bodyshape_  4" => (Part::Hand, "x13"),
                    b"b_on_bodyshape_  5" => (Part::Arm, "x12"),
                    b"b_on_kawashape_  0" => (Part::Loafer, "x51"),
                    b"b_on_y_o_ashape" | b"b_on_y_o_bshape" => (Part::Shirt, "x39"),
                    b"b_on_tskart_o_ashape" | b"b_on_tskart_o_bshape" => (Part::Skirt, "x45"),
                    _ => continue,
                };
                ensure!(
                    textures
                        .get(&word(r, 80))
                        .is_some_and(|n| n.starts_with(tex.as_bytes()))
                        && parts.len() < 14,
                    "unexpected B01 material"
                );
                // Multi-part groups bind by submesh ID, not the parent ID.
                let block = binds.get(&word(r, 64)).context("missing B01 envelope")?;
                let points = bind_vertices(block, &rest, nv)?;
                let uv = vertices
                    .chunks_exact(60)
                    .map(|v| {
                        let mut reader = Reader(&v[28..]);
                        Ok([reader.scalar()?, reader.scalar()?])
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mut faces = Vec::new();
                let mut forearm = Vec::new();
                for mut tri in indices.chunks_exact(6) {
                    let idx = std::array::from_fn(|_| {
                        let (a, b) = tri.split_at(2);
                        tri = b;
                        u16::from_le_bytes([a[0], a[1]])
                    });
                    ensure!(idx.iter().all(|&i| (i as usize) < nv), "invalid B01 index");
                    // Cull the underlying shell where it would intersect the
                    // shirt and skirt. Keep the neck and exposed extremities.
                    let show = idx.iter().any(|&i| {
                        let p = points[i as usize];
                        match part {
                            Part::Neck => p.y > 18.44 || (p.y > 17.92 && p.x.abs() < 0.82),
                            Part::Leg => p.y < 10.4,
                            Part::Arm => p.x.abs() > 3.45,
                            _ => true,
                        }
                    });
                    if show {
                        if matches!(part, Part::Arm)
                            && idx.iter().all(|&i| points[i as usize].x.abs() <= 5.8)
                        {
                            forearm.push(idx);
                        } else {
                            faces.push(idx);
                        }
                    }
                }
                ensure!(!faces.is_empty(), "empty B01 surface");
                parts.push(Piece {
                    part,
                    uv,
                    faces,
                    forearm,
                    influences: block.to_vec(),
                });
            }
        }
        ensure!(parts.len() == 14, "incomplete B01 outfit");
        Ok(Self {
            parts,
            joints,
            body,
            head,
            rest_inverse,
        })
    }
    pub(crate) fn dress(
        &self,
        objects: &mut Vec<Primitive>,
        fabric: &Fabric,
        take: Take,
        motion: &mut Motion,
    ) -> Result<()> {
        let Take {
            tick,
            clip,
            elapsed,
            skin,
            size,
            style,
            hair,
        } = take;
        let time = match clip {
            Clip::Idle => Take::frame(elapsed),
            Clip::Walk => 280. + (elapsed % 20) as f32 * 2.,
            Clip::Greet => 60. - 20u64.abs_diff(elapsed.min(40)) as f32,
        };
        ensure!(
            size <= 256 && style < STYLES && hair.end <= objects.len(),
            "invalid B01 parameters"
        );
        let mut world: Vec<Mat4> = Vec::with_capacity(self.joints.len());
        let mut poses = BTreeMap::new();
        for joint in &self.joints {
            let mut local = joint.sample(time);
            if let Some((lo, hi)) = joint.size {
                local.w_axis = lo.lerp(hi, size as f32 / 256.).extend(1.);
            }
            let m = joint.parent.map_or(local, |i| world[i] * local);
            ensure!(m.is_finite(), "nonfinite B01 pose");
            world.push(m);
            poses.insert(joint.id, m);
        }
        // The standing take faces the opposite direction from the setup rig.
        let mirror = Mat4::from_scale(Vec3::new(-1., 1., 1.));
        let head = mirror
            * world[self.head]
            * self.rest_inverse
            * Mat4::from_scale(Vec3::new(1., 1., -1.));
        for obj in objects.iter_mut() {
            if let Shape::Mesh(faces) = &mut obj.shape {
                for (p, _) in Arc::make_mut(faces).iter_mut().flatten() {
                    *p = head.transform_point3(Vec3::from(*p)).to_array();
                }
            }
        }
        let mut groups = [Vec::new(), Vec::new(), hair.collect()];
        let sport = style == 2;
        for piece in &self.parts {
            let visible = match piece.part {
                Part::Ankle(trainers) => trainers == sport,
                Part::Trainer | Part::Tshirt => sport,
                Part::Loafer | Part::Shirt => !sport,
                _ => true,
            };
            if !visible {
                continue;
            }
            let mut points = bind_vertices(&piece.influences, &poses, piece.uv.len())?;
            if matches!(piece.part, Part::Shirt | Part::Tshirt) {
                // Clearance over the waistband where the two outer panels
                // share their bind surface. Do not offset the sleeves.
                let waist = world[self.body[4]].w_axis.truncate();
                for p in &mut points {
                    let radial = (*p - waist) * Vec3::new(1., 0., 1.);
                    let band = (1. - (p.y - waist.y).abs() / 1.15).max(0.);
                    if radial.length_squared() < 4. {
                        *p += radial.normalize_or_zero() * band * 0.075;
                    }
                }
            }
            let faces = piece
                .faces
                .iter()
                .chain(piece.forearm.iter().filter(|_| sport))
                .map(|tri| {
                    tri.map(|i| {
                        let v = i as usize;
                        (mirror.transform_point3(points[v]).to_array(), piece.uv[v])
                    })
                })
                .collect::<Vec<_>>();
            match piece.part {
                Part::Skirt => groups[0].push(objects.len()),
                Part::Shirt | Part::Tshirt => groups[1].push(objects.len()),
                _ => {}
            }
            objects.push(Primitive {
                shape: Shape::Mesh(faces.into()),
                chain: vec![],
                color: [255; 3],
                opacity: 1.,
                lit: false,
                texture: Some(fabric.get(piece.part, skin, style)?),
            });
        }
        let body = self
            .body
            .map(|i| mirror.transform_point3(world[i].w_axis.truncate()));
        motion.apply(objects, groups, body, tick)
    }
}
