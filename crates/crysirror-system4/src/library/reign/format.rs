//! The files of the 3D games: models (.POL) with their settings (.amt, .opr),
//! motions (.MOT) with theirs (.txa, .mpr) and lights (.lit).
//!
//! Lengths are in inches and z grows away from the viewer in the files; here
//! they are in metres and z grows towards the viewer.
use anyhow::{Context, Result, ensure};

const METRES: f32 = 0.0254;

pub(super) struct Reader<'a>(pub(super) &'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (head, rest) = self
            .0
            .split_at_checked(count)
            .context("the file is cut off")?;
        self.0 = rest;
        Ok(head)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn short(&mut self) -> Result<u32> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?).into())
    }
    pub(super) fn int(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?))
    }
    pub(super) fn float(&mut self) -> Result<f32> {
        let number = f32::from_bits(self.int()? as u32);
        Ok(if number.is_finite() { number } else { 0. })
    }
    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.; N];
        for n in &mut out {
            *n = self.float()?;
        }
        Ok(out)
    }
    /// A count of things that take at least `each` bytes.
    fn count(&mut self, each: usize) -> Result<usize> {
        let count = usize::try_from(self.int()?).context("a count below zero")?;
        ensure!(
            count.checked_mul(each).is_some_and(|n| n <= self.0.len()),
            "{count} things do not fit in the file"
        );
        Ok(count)
    }
    fn name(&mut self) -> Result<Vec<u8>> {
        let end = self
            .0
            .iter()
            .position(|b| *b == 0)
            .context("a name without an end")?;
        Ok(self.take(end + 1)?[..end].to_vec())
    }
    fn way(&mut self) -> Result<[f32; 3]> {
        let [x, y, z] = self.floats()?;
        Ok([x, y, -z])
    }
    fn place(&mut self) -> Result<[f32; 3]> {
        Ok(self.way()?.map(|n| n * METRES))
    }
    /// A turn, as a quaternion x, y, z, w of length 1.
    fn turn(&mut self) -> Result<[f32; 4]> {
        let [w, x, y, z] = self.floats()?;
        let length = (w * w + x * x + y * y + z * z).sqrt();
        Ok(if length > 0. {
            [-x, -y, z, w].map(|n| n / length)
        } else {
            [0., 0., 0., 1.]
        })
    }
    fn begin(bytes: &'a [u8], mark: &[u8]) -> Result<(Self, i32)> {
        let mut reader = Self(bytes);
        ensure!(
            reader.take(4)? == mark,
            "this is no {} file",
            String::from_utf8_lossy(mark).trim_end_matches('\0')
        );
        let version = reader.int()?;
        Ok((reader, version))
    }
}
fn holds(name: &[u8], part: &[u8]) -> bool {
    name.windows(part.len()).any(|w| w == part)
}

/// What pictures of a material are for, by their number.
pub(super) const COLORS: usize = 1;
pub(super) const SHINE: usize = 4;
pub(super) const ALPHA: usize = 6;
pub(super) const LIGHT: usize = 7;
pub(super) const NORMALS: usize = 8;

#[derive(Clone, Debug, Default)]
pub(super) struct Surface {
    pub(super) name: Vec<u8>,
    pub(super) pictures: [Option<Vec<u8>>; 9],
    /// How often the colours repeat.
    pub(super) repeat: [f32; 2],
    /// A group has surfaces instead of pictures; one with two of them inside a
    /// group mixes both.
    pub(super) parts: Vec<Surface>,
}
impl Surface {
    fn read(r: &mut Reader<'_>, version: i32, level: u32) -> Result<Self> {
        let mut out = Self {
            name: r.name()?,
            repeat: [1.; 2],
            ..Self::default()
        };
        let group = version >= 4 && r.int()? != 0;
        let mut parts = 0;
        if group {
            ensure!(
                level < 2 && r.int()? == 0,
                "a group of materials of an unknown kind"
            );
            parts = r.count(8)?;
            ensure!(level == 0 || parts == 2, "{parts} materials to mix");
        } else {
            for _ in 0..r.count(5)? {
                let (name, kind) = (r.name()?, r.int()?);
                let repeat = if version >= 3 { r.floats()? } else { [1.; 2] };
                match usize::try_from(kind)
                    .ok()
                    .and_then(|k| out.pictures.get_mut(k))
                {
                    Some(picture) => *picture = Some(name),
                    None => log::warn!("System4 model: a picture of kind {kind}"),
                }
                if kind == COLORS as i32 {
                    out.repeat = repeat;
                }
            }
            if version >= 4 {
                ensure!(r.int()? == 0, "a material of an unknown kind");
            } else if level == 0 {
                parts = r.count(8)?;
            }
        }
        for _ in 0..parts {
            out.parts.push(Self::read(r, version, level + 1)?);
        }
        Ok(out)
    }
    pub(super) fn is(&self, mark: &str) -> bool {
        holds(&self.name, mark.as_bytes())
    }
}

#[derive(Clone, Debug)]
pub(super) struct Point {
    pub(super) at: [f32; 3],
    /// Bones by their numbers in the file and how much each counts.
    pub(super) bones: Vec<(i32, f32)>,
}
#[derive(Clone, Debug)]
pub(super) struct Triangle {
    pub(super) points: [usize; 3],
    pub(super) uv: [[f32; 2]; 3],
    pub(super) light_uv: [[f32; 2]; 3],
    pub(super) mix_uv: [[f32; 2]; 3],
    pub(super) mix: [f32; 3],
    pub(super) colors: [[f32; 4]; 3],
    pub(super) normals: [[f32; 3]; 3],
    /// Which part of the material.
    pub(super) part: usize,
}
/// What a settings file says of a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wishes {
    pub(super) adds: bool,
    pub(super) no_edge: bool,
    pub(super) edge_color: [f32; 3],
    pub(super) edge_size: f32,
    pub(super) ground: bool,
    pub(super) no_shadow: bool,
    pub(super) no_depth: bool,
    pub(super) scroll: [f32; 2],
    pub(super) shine_color: Option<[f32; 3]>,
    pub(super) shine_power: Option<f32>,
}
#[derive(Clone, Debug)]
pub(super) struct Mesh {
    pub(super) name: Vec<u8>,
    pub(super) material: usize,
    pub(super) points: Vec<Point>,
    pub(super) triangles: Vec<Triangle>,
    pub(super) has_light_uv: bool,
    pub(super) has_mix_uv: bool,
    pub(super) has_mix: bool,
    pub(super) wishes: Wishes,
}
impl Mesh {
    pub(super) fn is(&self, mark: &str) -> bool {
        holds(&self.name, mark.as_bytes())
    }
    fn read(r: &mut Reader<'_>, version: i32, materials: &[Surface]) -> Result<Option<Self>> {
        let kind = r.int()?;
        if kind != 0 {
            if kind != -1 {
                log::warn!("System4 model: a mesh of kind {kind}");
            }
            return Ok(None);
        }
        let name = r.name()?;
        let material = usize::try_from(r.int()?)
            .ok()
            .filter(|n| *n < materials.len())
            .unwrap_or(0);
        ensure!(!materials.is_empty(), "a mesh without a material");
        let small = |r: &mut Reader<'_>| {
            if version == 1 {
                Ok(r.int()? as u32)
            } else {
                r.short()
            }
        };
        let mut points = Vec::new();
        for _ in 0..r.count(14)? {
            let at = r.place()?;
            let mut bones = Vec::new();
            for _ in 0..small(r)? {
                bones.push((small(r)? as i32, r.float()?));
            }
            points.push(Point { at, bones });
        }
        let pairs = |r: &mut Reader<'_>| {
            (0..r.count(8)?)
                .map(|_| r.floats())
                .collect::<Result<Vec<[f32; 2]>>>()
        };
        let (uvs, light_uvs) = (pairs(r)?, pairs(r)?);
        let mix_uvs = if version >= 4 { pairs(r)? } else { Vec::new() };
        let part = |n: u8| f32::from(n) / 255.;
        let mut colors = Vec::new();
        for _ in 0..r.count(4)? {
            colors.push(if version == 1 {
                r.floats()?
            } else {
                let [red, green, blue, _] = <[u8; 4]>::try_from(r.take(4)?)?;
                [red, green, blue].map(part)
            });
        }
        let bytes = |r: &mut Reader<'_>| {
            (0..r.count(1)?)
                .map(|_| Ok(part(r.byte()?)))
                .collect::<Result<Vec<f32>>>()
        };
        let alphas = if version >= 2 { bytes(r)? } else { Vec::new() };
        let mixes = if version >= 4 { bytes(r)? } else { Vec::new() };
        let mut triangles = Vec::new();
        // Numbers of the later lists go on where the earlier ones end.
        let (first_light, first_mix) = (uvs.len(), uvs.len() + light_uvs.len());
        for _ in 0..r.count(76)? {
            let mut three = |from: usize| -> Result<[usize; 3]> {
                let mut out = [0; 3];
                for n in &mut out {
                    *n = (r.int()? as u32 as usize).wrapping_sub(from);
                }
                Ok(out)
            };
            let pick = |all: &[[f32; 2]], n: [usize; 3]| {
                n.map(|n| all.get(n).copied().unwrap_or_default())
            };
            let points_of = three(0)?;
            ensure!(
                points_of.iter().all(|n| *n < points.len()),
                "a corner of a triangle is missing"
            );
            let uv = pick(&uvs, three(0)?);
            let light_uv = if light_uvs.is_empty() {
                uv
            } else {
                pick(&light_uvs, three(first_light)?)
            };
            let mix_uv = if mix_uvs.is_empty() {
                uv
            } else {
                pick(&mix_uvs, three(first_mix)?)
            };
            let color = three(0)?.map(|n| colors.get(n).copied().unwrap_or([1.; 3]));
            let alpha = if alphas.is_empty() {
                [1.; 3]
            } else {
                three(0)?.map(|n| alphas.get(n).copied().unwrap_or(1.))
            };
            let mix = if mixes.is_empty() {
                [0.; 3]
            } else {
                three(0)?.map(|n| mixes.get(n).copied().unwrap_or(0.))
            };
            let normals = [r.way()?, r.way()?, r.way()?];
            let part = usize::try_from(r.int()?)
                .ok()
                .filter(|n| *n < materials[material].parts.len())
                .unwrap_or(0);
            let colors = std::array::from_fn(|i| [color[i][0], color[i][1], color[i][2], alpha[i]]);
            triangles.push(Triangle {
                points: points_of,
                uv,
                light_uv,
                mix_uv,
                mix,
                colors,
                normals,
                part,
            });
        }
        if version == 1 {
            r.take(8)?;
        }
        Ok(Some(Self {
            name,
            material,
            points,
            triangles,
            has_light_uv: !light_uvs.is_empty(),
            has_mix_uv: !mix_uvs.is_empty(),
            has_mix: !mixes.is_empty(),
            wishes: Wishes::default(),
        }))
    }
}
#[derive(Clone, Debug)]
pub(super) struct Bone {
    pub(super) name: Vec<u8>,
    pub(super) id: i32,
    pub(super) parent: i32,
    pub(super) at: [f32; 3],
    pub(super) turn: [f32; 4],
}
#[derive(Clone, Debug)]
pub(super) struct Shape {
    pub(super) materials: Vec<Surface>,
    pub(super) meshes: Vec<Mesh>,
    pub(super) bones: Vec<Bone>,
}
impl Shape {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let (mut r, version) = Reader::begin(bytes, b"POL\0")?;
        ensure!(
            matches!(version, 1 | 2 | 4),
            "models of version {version} are not known"
        );
        let materials = (0..r.count(9)?)
            .map(|_| Surface::read(&mut r, version, 0))
            .collect::<Result<Vec<_>>>()?;
        let mut meshes = Vec::new();
        for _ in 0..r.count(4)? {
            meshes.extend(Mesh::read(&mut r, version, &materials)?);
        }
        let mut bones = Vec::new();
        for _ in 0..r.count(37)? {
            bones.push(Bone {
                name: r.name()?,
                id: r.int()?,
                parent: r.int()?,
                at: r.place()?,
                turn: r.turn()?,
            });
        }
        Ok(Self {
            materials,
            meshes,
            bones,
        })
    }
    /// Takes over the settings of the meshes (.opr).
    pub(super) fn apply(&mut self, text: &[u8]) {
        let mut chosen = vec![true; self.meshes.len()];
        for (key, value) in lines(text) {
            if matches!(key, b"Mesh" | b"MeshPart") {
                let Some(name) = quoted(value) else { continue };
                let whole = key == b"Mesh";
                chosen = self
                    .meshes
                    .iter()
                    .map(|m| {
                        if whole {
                            m.name == name
                        } else {
                            holds(&m.name, name)
                        }
                    })
                    .collect();
                continue;
            }
            let (word, n) = (value.trim_ascii(), numbers(value));
            let mut each = |change: &dyn Fn(&mut Wishes)| {
                self.meshes
                    .iter_mut()
                    .zip(&chosen)
                    .filter(|(_, c)| **c)
                    .for_each(|(m, _)| change(&mut m.wishes));
            };
            match (key, word, &n[..]) {
                (b"BlendMode", b"Add", _) => each(&|w| w.adds = true),
                (b"Edge", _, [0., ..]) => each(&|w| w.no_edge = true),
                (b"EdgeColor", _, [r, g, b, ..]) => {
                    each(&|w| w.edge_color = [r / 255., g / 255., b / 255.])
                }
                (b"EdgeSize", _, [size, ..]) => each(&|w| w.edge_size = *size),
                (b"HeightDetection", b"true", _) => each(&|w| w.ground = true),
                (b"DrawShadow", b"false", _) => each(&|w| w.no_shadow = true),
                (b"ZWrite", b"false", _) => each(&|w| w.no_depth = true),
                (b"UVScroll", _, [u, v, ..]) => each(&|w| w.scroll = [*u, *v]),
                (b"SpecularColor", _, [r, g, b, ..]) => {
                    each(&|w| w.shine_color = Some([*r, *g, *b]))
                }
                (b"SpecularPower", _, [power, ..]) => each(&|w| w.shine_power = Some(*power)),
                (b"HeightDetection" | b"DrawShadow" | b"ZWrite", b"true" | b"false", _) => {}
                (b"ParallaxScale" | b"ReliefScale" | b"MeshCombinable", ..) => {}
                _ => log::warn!(
                    "System4 model settings: {} is not known",
                    String::from_utf8_lossy(key)
                ),
            }
        }
    }
}
/// The lines `key = value` of a text.
fn lines(text: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    text.split(|b| *b == b'\n').filter_map(|line| {
        let at = line.iter().position(|b| *b == b'=')?;
        Some((line[..at].trim_ascii(), line[at + 1..].trim_ascii()))
    })
}
fn quoted(value: &[u8]) -> Option<&[u8]> {
    let mut parts = value.split(|b| *b == b'"');
    parts.next()?;
    parts.next()
}
fn numbers(value: &[u8]) -> Vec<f32> {
    let parts = value
        .split(|b| b"(), \t\r".contains(b))
        .filter(|p| !p.is_empty());
    parts
        .map_while(|p| std::str::from_utf8(p).ok()?.parse().ok())
        .collect()
}

/// How a material takes light (.amt), as far as it is used.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gloss {
    pub(super) strength: f32,
    pub(super) shininess: f32,
    pub(super) shadow: f32,
    pub(super) rim_exponent: f32,
    pub(super) rim_color: [f32; 3],
}
pub(super) fn glosses(bytes: &[u8]) -> Result<Vec<(Vec<u8>, Gloss)>> {
    let (mut r, version) = Reader::begin(bytes, b"AMT\0")?;
    let fields = match version {
        1 => 3,
        2 => 5,
        3 => 6,
        4 => 7,
        5 => 11,
        6 => 15,
        _ => anyhow::bail!("material settings of version {version} are not known"),
    };
    let mut out = Vec::new();
    for _ in 0..r.count(13)? {
        let name = r.name()?;
        let n = (0..fields).map(|_| r.float()).collect::<Result<Vec<_>>>()?;
        let at = |i: usize, other: f32| n.get(i).copied().unwrap_or(other);
        let rim_exponent = at(7, 0.);
        let gloss = Gloss {
            strength: at(0, 0.),
            shininess: at(2, 0.),
            shadow: at(6, 1.),
            // The smallest number that the graphics cards of the time knew.
            rim_exponent: if rim_exponent < 6.103_516e-5 {
                0.
            } else {
                rim_exponent
            },
            rim_color: [at(8, 0.), at(9, 0.), at(10, 0.)],
        };
        out.push((name, gloss));
    }
    Ok(out)
}

/// A place and a turn of a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub(super) at: [f32; 3],
    pub(super) turn: [f32; 4],
}
impl Pose {
    pub(super) fn toward(&self, other: &Self, rate: f32) -> Self {
        let near = |a: f32, b: f32| a + (b - a) * rate;
        // A turn and its opposite are the same; the shorter way is taken.
        let same = (0..4).map(|i| self.turn[i] * other.turn[i]).sum::<f32>() >= 0.;
        let turn: [f32; 4] = std::array::from_fn(|i| {
            near(
                self.turn[i],
                if same { other.turn[i] } else { -other.turn[i] },
            )
        });
        let length = turn.iter().map(|n| n * n).sum::<f32>().sqrt();
        Self {
            at: std::array::from_fn(|i| near(self.at[i], other.at[i])),
            turn: if length > 0. {
                turn.map(|n| n / length)
            } else {
                self.turn
            },
        }
    }
}
/// How the bones move: the poses of each bone, in the order of the file.
#[derive(Clone, Debug)]
pub(super) struct Motion {
    pub(super) bones: Vec<Vec<Pose>>,
    /// Which picture shows in each frame (.txa).
    pub(super) pictures: Vec<u32>,
    pub(super) tracks: Tracks,
}
impl Motion {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        let (mut r, version) = Reader::begin(bytes, b"MOT\0")?;
        ensure!(version == 0, "motions of version {version} are not known");
        let frames = usize::try_from(r.int()?)?;
        let count = r.count(9)?;
        ensure!(
            count
                .checked_mul(frames)
                .and_then(|n| n.checked_mul(44))
                .is_some_and(|n| n <= r.0.len()),
            "a motion that is cut off"
        );
        let mut bones = Vec::new();
        for _ in 0..count {
            (r.name()?, r.int()?, r.int()?);
            let mut poses = Vec::with_capacity(frames);
            for _ in 0..frames {
                poses.push(Pose {
                    at: r.place()?,
                    turn: r.turn()?,
                });
                // Four more numbers whose meaning is not known.
                r.take(16)?;
            }
            bones.push(poses);
        }
        Ok(Self {
            bones,
            pictures: Vec::new(),
            tracks: Tracks::default(),
        })
    }
}
pub(super) fn picture_numbers(text: &[u8]) -> Vec<u32> {
    text.split(|b| !b.is_ascii_digit())
        .filter_map(|n| std::str::from_utf8(n).ok()?.parse().ok())
        .collect()
}

/// Numbers at certain frames.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Keys<const N: usize>(Vec<(f32, [f32; N])>);
impl<const N: usize> Default for Keys<N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<const N: usize> Keys<N> {
    fn add(&mut self, n: &[f32]) {
        if let (Some(frame), Some(values)) =
            (n.first(), n.get(1..=N).and_then(|v| v.try_into().ok()))
        {
            let at = self.0.partition_point(|k| k.0 <= *frame);
            self.0.insert(at, (*frame, values));
        }
    }
    pub(super) fn at(&self, frame: f32) -> Option<[f32; N]> {
        let next = self.0.partition_point(|k| k.0 <= frame);
        let from = self.0.get(next.saturating_sub(1))?;
        Some(match self.0.get(next).filter(|_| next > 0) {
            Some(to) => std::array::from_fn(|i| {
                from.1[i] + (to.1[i] - from.1[i]) * (frame - from.0) / (to.0 - from.0)
            }),
            None => from.1,
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Track {
    pub(super) mesh: Vec<u8>,
    pub(super) alpha: Keys<1>,
    pub(super) diffuse: Keys<3>,
    pub(super) ambient: Keys<3>,
    pictures: Keys<1>,
}
impl Track {
    pub(super) fn picture(&self, frame: f32) -> Option<u32> {
        let next = self.pictures.0.partition_point(|k| k.0 <= frame);
        self.pictures
            .0
            .get(next.saturating_sub(1))
            .map(|k| k.1[0] as u32)
    }
}
/// How colours change during a motion (.mpr): of everything and of single meshes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Tracks {
    pub(super) whole: Track,
    pub(super) meshes: Vec<Track>,
}
impl Tracks {
    pub(super) fn parse(text: &[u8]) -> Self {
        let mut out = Self::default();
        let mut current = None;
        for (key, value) in lines(text) {
            if key == b"Mesh" {
                let name = quoted(value).unwrap_or_default();
                current = Some(
                    out.meshes
                        .iter()
                        .position(|t| t.mesh == name)
                        .unwrap_or_else(|| {
                            out.meshes.push(Track {
                                mesh: name.to_vec(),
                                ..Track::default()
                            });
                            out.meshes.len() - 1
                        }),
                );
                continue;
            }
            let (of_mesh, what) = match (key.strip_prefix(b"Mesh"), key.strip_prefix(b"Object")) {
                (Some(what), _) => (true, what),
                (_, Some(what)) => (false, what),
                _ => (false, key),
            };
            let track = match current {
                _ if !of_mesh => &mut out.whole,
                Some(n) => &mut out.meshes[n],
                None => continue,
            };
            let n = numbers(value);
            match what {
                b"MulAlpha" => track.alpha.add(&n),
                b"MulDiffuse" => track.diffuse.add(&n),
                b"AddAmbient" => track.ambient.add(&n),
                b"TextureAnime" if of_mesh => track.pictures.add(&n),
                _ => log::warn!(
                    "System4 motion settings: {} is not known",
                    String::from_utf8_lossy(key)
                ),
            }
        }
        out
    }
}

/// The numbers of a light setting (.lit).
pub(super) const LIGHTS: usize = 41;
pub(super) type Lights = [f32; LIGHTS];
pub(super) const TONE: usize = 0;
pub(super) const SKY_WAY: usize = 8;
pub(super) const SKY: usize = 11;
pub(super) const MIDDLE: usize = 14;
pub(super) const GROUND: usize = 17;
pub(super) const HAZE: usize = 20;
pub(super) const HAZE_WAY: usize = 24;
pub(super) const HAZE_LIGHT: usize = 27;
pub(super) const HAZE_SUN: usize = 30;
pub(super) const FIRST_LIGHTS: Lights = {
    let start = [
        1., 1., 0.22, 0.3, 0.1, 0.2, 0.01, 0.3, -1., -1., 1., 1.2, 1.2, 1.2, 0.5, 0.5, 0.5, 0.3,
        0.3, 0.3, 0.25, 1.25, 0.05, 140., -1., -1., 1., 1., 1., 1., 0.5, 0.5, 0.5,
    ];
    let (mut out, mut i) = ([0.; LIGHTS], 0);
    while i < start.len() {
        out[i] = start[i];
        i += 1;
    }
    out
};
pub(super) fn lights(bytes: &[u8]) -> Result<Lights> {
    let (mut r, version) = Reader::begin(bytes, b"LITP")?;
    ensure!(version == 0, "lights of version {version} are not known");
    r.floats()
}
