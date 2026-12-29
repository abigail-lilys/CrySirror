//! Models ready to be drawn, read from the archive of the 3D games.
use super::super::{
    Canvas, Desk, Outcome,
    aar::Aar,
    solid::{Matrix, Texture, cross, dot, scaled, sub, unit},
};
use super::{
    Kind,
    format::{self, Gloss, Motion, Pose, Shape, Surface, Tracks, Wishes},
    ground::Ground,
};
use crate::code_page::CodePage;
use anyhow::{Context, Result, ensure};
use crysirror_core::image_processing::ImageResource;
use std::{collections::HashMap, sync::Arc};

/// How many bones move one corner.
const PULLS: usize = 4;

pub(super) type Pull = [(u16, f32); PULLS];
#[derive(Clone, Copy, Debug)]
pub(super) struct Corner {
    pub(super) at: [f32; 3],
    pub(super) normal: [f32; 3],
    /// Along the picture to the right, and which way is down.
    pub(super) side: [f32; 4],
    pub(super) uv: [f32; 2],
    pub(super) light_uv: [f32; 2],
    pub(super) mix_uv: [f32; 2],
    pub(super) mix: f32,
    pub(super) color: [f32; 4],
    pub(super) pulls: Pull,
}
#[derive(Debug)]
pub(super) struct Material {
    pub(super) colors: Vec<Arc<Texture>>,
    pub(super) shine: Option<Arc<Texture>>,
    pub(super) alpha: Option<Arc<Texture>>,
    pub(super) light: Option<Arc<Texture>>,
    pub(super) normals: Option<Arc<Texture>>,
    pub(super) mix: Option<(Arc<Texture>, [f32; 2])>,
    pub(super) repeat: [f32; 2],
    pub(super) gloss: Gloss,
    see_through: bool,
    /// Its name says that it is cut out of its picture.
    pub(super) cut_out: bool,
}
/// The triangles of a mesh that have the same material.
#[derive(Debug)]
pub(super) struct Part {
    pub(super) name: Vec<u8>,
    pub(super) material: usize,
    /// Three for each triangle.
    pub(super) corners: Vec<Corner>,
    pub(super) see_through: bool,
    pub(super) wishes: Wishes,
    pub(super) unlit: bool,
    pub(super) mirror: bool,
    pub(super) both_sides: bool,
    pub(super) cut_out: bool,
    pub(super) casts: bool,
    pub(super) has_light_uv: bool,
}
#[derive(Debug)]
pub(super) struct Bone {
    pub(super) name: Vec<u8>,
    /// Comes before this one.
    pub(super) parent: Option<usize>,
    pub(super) rest: Matrix,
}
#[derive(Debug)]
pub(super) struct Model {
    pub(super) path: String,
    pub(super) parts: Vec<Part>,
    pub(super) materials: Vec<Material>,
    pub(super) bones: Vec<Bone>,
    /// Which bone each one of the file is.
    pub(super) order: Vec<usize>,
    pub(super) bounds: [[f32; 3]; 2],
    pub(super) ground: Option<Arc<Ground>>,
}
pub(super) fn turned([x, y, z, w]: [f32; 4]) -> Matrix {
    let two = |a: f32, b: f32| 2. * a * b;
    Matrix::axes(
        [
            [
                1. - two(y, y) - two(z, z),
                two(x, y) + two(z, w),
                two(x, z) - two(y, w),
            ],
            [
                two(x, y) - two(z, w),
                1. - two(x, x) - two(z, z),
                two(y, z) + two(x, w),
            ],
            [
                two(x, z) + two(y, w),
                two(y, z) - two(x, w),
                1. - two(x, x) - two(y, y),
            ],
        ],
        [0.; 3],
    )
}
impl Pose {
    pub(super) fn matrix(&self) -> Matrix {
        Matrix::moved(self.at).times(&turned(self.turn))
    }
}
/// The last part of a path, which is also the name of the files in it.
pub(super) fn own_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The files of a model, before its pictures are decoded.
struct Raw {
    path: String,
    shape: Shape,
    glosses: Vec<(Vec<u8>, Gloss)>,
    pictures: Vec<(Vec<u8>, Vec<u8>)>,
}
/// A name with a number before its ending.
pub(super) fn numbered(name: &str, number: usize) -> Option<String> {
    let (start, end) = name.rsplit_once('.')?;
    Some(format!("{start}[{number}].{end}"))
}
fn read(archive: &Aar, page: CodePage, path: &str) -> Result<Option<Raw>> {
    let file = |end: &str| archive.read(&format!("{path}\\{}{end}", own_name(path)));
    let Some(shape) = file(".POL")? else {
        log::warn!("System4 model: there is no {path}");
        return Ok(None);
    };
    let mut shape = Shape::parse(&shape).with_context(|| format!("the model {path}"))?;
    if let Some(settings) = file(".opr")? {
        shape.apply(&settings);
    }
    let glosses = file(".amt")?
        .map(|f| format::glosses(&f))
        .transpose()
        .unwrap_or_else(|error| {
            log::warn!("System4 model {path}: {error:#}");
            None
        });
    let mut pictures: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    let mut all = shape.materials.iter().collect::<Vec<_>>();
    while let Some(surface) = all.pop() {
        all.extend(&surface.parts);
        for (kind, name) in surface.pictures.iter().enumerate() {
            let Some(name) = name
                .as_ref()
                .filter(|n| pictures.iter().all(|p| p.0 != **n))
            else {
                continue;
            };
            let readable = page.readable(name);
            let Some(picture) = archive.read(&format!("{path}\\{readable}"))? else {
                log::warn!("System4 model {path}: there is no picture {readable}");
                continue;
            };
            pictures.push((name.clone(), picture));
            for n in (1..1000).take_while(|_| kind == format::COLORS) {
                let Some(next) = numbered(&readable, n)
                    .map(|next| archive.read(&format!("{path}\\{next}")))
                    .transpose()?
                    .flatten()
                else {
                    break;
                };
                pictures.push(([name.as_slice(), &[0], &n.to_le_bytes()].concat(), next));
            }
        }
    }
    Ok(Some(Raw {
        path: path.to_owned(),
        shape,
        glosses: glosses.unwrap_or_default(),
        pictures,
    }))
}
fn texture(image: Option<&Arc<dyn ImageResource>>) -> Result<Option<Arc<Texture>>> {
    let canvas = image
        .map(|i| Canvas::from_resource(i.as_ref()))
        .transpose()?;
    Ok(canvas.map(Texture::new).transpose()?.map(Arc::new))
}
struct Builder<'a> {
    kind: Kind,
    raw: &'a Raw,
    textures: HashMap<&'a [u8], Arc<Texture>>,
    /// Which surfaces the finished materials are made of.
    made: Vec<(*const Surface, Option<*const Surface>)>,
    materials: Vec<Material>,
}
impl Builder<'_> {
    fn picture(&self, name: &Option<Vec<u8>>) -> Option<Arc<Texture>> {
        self.textures.get(name.as_deref()?).cloned()
    }
    fn material(&mut self, base: &Surface, mix: Option<&Surface>) -> usize {
        let key = (std::ptr::from_ref(base), mix.map(std::ptr::from_ref));
        if let Some(at) = self.made.iter().position(|m| *m == key) {
            return at;
        }
        let pictures = &base.pictures;
        let mut colors = Vec::from_iter(self.picture(&pictures[format::COLORS]));
        if let (Some(name), false) = (&pictures[format::COLORS], colors.is_empty()) {
            let more = (1usize..).map_while(|n| {
                let key = [name.as_slice(), &[0], &n.to_le_bytes()].concat();
                self.textures.get(key.as_slice()).cloned()
            });
            colors.extend(more);
        }
        let holes = colors.first().is_some_and(|t| !t.opaque);
        // A picture that has its own holes needs none to say where they are.
        let own = holes && pictures[format::ALPHA] == pictures[format::COLORS];
        let alpha = self.picture(&pictures[format::ALPHA]).filter(|_| !own);
        let may = match self.kind {
            Kind::Reign => !base.is("(sprite)"),
            _ => base.is("(alpha)"),
        };
        let plain = Gloss {
            strength: 0.,
            shininess: 0.,
            shadow: 1.,
            rim_exponent: 0.,
            rim_color: [0.; 3],
        };
        self.materials.push(Material {
            see_through: (holes || alpha.is_some()) && may,
            shine: self.picture(&pictures[format::SHINE]),
            alpha,
            light: self.picture(&pictures[format::LIGHT]),
            normals: self.picture(&pictures[format::NORMALS]),
            mix: mix.and_then(|m| Some((self.picture(&m.pictures[format::COLORS])?, m.repeat))),
            repeat: base.repeat,
            gloss: self
                .raw
                .glosses
                .iter()
                .find(|g| g.0 == base.name)
                .map_or(plain, |g| g.1.clone()),
            cut_out: base.is("(sprite)") || base.is("(alpha)"),
            colors,
        });
        self.made.push(key);
        self.materials.len() - 1
    }
}
/// Which way the picture of a triangle goes: to the right and down.
fn sides(at: [[f32; 3]; 3], uv: [[f32; 2]; 3]) -> [[f32; 3]; 2] {
    let (v1, v2) = (sub(at[1], at[0]), sub(at[2], at[0]));
    let [w1, w2] = [1, 2].map(|i| [uv[i][0] - uv[0][0], uv[i][1] - uv[0][1]]);
    let r = (w1[0] * w2[1] - w2[0] * w1[1]).recip();
    let r = if r.is_finite() { r } else { 1. };
    let mixed = |a: [f32; 3], by: f32, b: [f32; 3], less: f32| {
        scaled(sub(scaled(a, by), scaled(b, less)), r)
    };
    [mixed(v1, w2[1], v2, w1[1]), mixed(v2, w1[0], v1, w2[0])]
}
fn pulls(bones: &[(i32, f32)], places: &HashMap<i32, usize>) -> Pull {
    let mut bones = bones.to_vec();
    bones.sort_by(|a, b| b.1.total_cmp(&a.1));
    bones.truncate(PULLS);
    let whole: f32 = bones.iter().map(|b| b.1).sum();
    let mut out = [(0, 0.); PULLS];
    for (to, (id, weight)) in out.iter_mut().zip(bones) {
        if let (Some(place), true) = (places.get(&id), whole > 0.) {
            *to = (*place as u16, weight / whole);
        }
    }
    out
}
fn build(kind: Kind, raw: &Raw, images: &[Option<Arc<dyn ImageResource>>]) -> Result<Model> {
    let shape = &raw.shape;
    let mut textures = HashMap::new();
    for ((name, _), image) in raw.pictures.iter().zip(images) {
        if let Some(texture) = texture(image.as_ref())? {
            textures.insert(name.as_slice(), texture);
        }
    }
    let mut builder = Builder {
        kind,
        raw,
        textures,
        made: Vec::new(),
        materials: Vec::new(),
    };

    // Bones, each after the one it hangs on.
    ensure!(shape.bones.len() <= usize::from(u16::MAX), "too many bones");
    let mut places = HashMap::new();
    let mut bones = Vec::new();
    while bones.len() < shape.bones.len() {
        let before = bones.len();
        for bone in &shape.bones {
            let parent = if bone.parent < 0 {
                Some(None)
            } else {
                places.get(&bone.parent).map(|n| Some(*n))
            };
            if let (Some(parent), false) = (parent, places.contains_key(&bone.id)) {
                places.insert(bone.id, bones.len());
                bones.push(Bone {
                    name: bone.name.clone(),
                    parent,
                    rest: turned(bone.turn).times(&Matrix::moved(bone.at)),
                });
            }
        }
        ensure!(
            bones.len() > before,
            "a bone hangs on one that does not exist"
        );
    }
    let order = shape.bones.iter().map(|b| places[&b.id]).collect();

    let (mut parts, mut ground, mut loose) = (Vec::new(), None, Vec::new());
    let mut bounds = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for mesh in &shape.meshes {
        for point in &mesh.points {
            for i in 0..3 {
                bounds[0][i] = bounds[0][i].min(point.at[i]);
                bounds[1][i] = bounds[1][i].max(point.at[i]);
            }
        }
        let places_of = |t: &format::Triangle| t.points.map(|n| mesh.points[n].at);
        if mesh.name == b"collision" {
            let points = mesh.points.iter().map(|p| p.at).collect::<Vec<_>>();
            let triangles = mesh.triangles.iter().map(|t| t.points).collect::<Vec<_>>();
            ground.get_or_insert_with(|| Ground::new(&points, &triangles));
            continue;
        }
        if mesh.wishes.ground {
            loose.extend(mesh.triangles.iter().map(places_of));
        }
        let top = &shape.materials[mesh.material];
        for part in 0..top.parts.len().max(1) {
            let mut surface = top.parts.get(part).unwrap_or(top);
            let mixes = mesh.has_mix_uv && mesh.has_mix;
            if mixes && surface.parts.is_empty() {
                surface = top;
            }
            if mixes && surface.parts.is_empty() {
                log::warn!("System4 model {}: a mesh has nothing to mix", raw.path);
                continue;
            }
            let base = surface.parts.first().unwrap_or(surface);
            let material = builder.material(base, surface.parts.get(1).filter(|_| mixes));
            let see_through = builder.materials[material].see_through;
            let mut corners = Vec::new();
            for triangle in mesh.triangles.iter().filter(|t| t.part == part) {
                let at = places_of(triangle);
                let [right, down] = sides(at, triangle.uv);
                corners.extend((0..3).map(|i| {
                    let normal = triangle.normals[i];
                    let side = unit(sub(right, scaled(normal, dot(normal, right))));
                    let sign = if dot(cross(normal, right), down) < 0. {
                        -1.
                    } else {
                        1.
                    };
                    Corner {
                        at: at[i],
                        normal,
                        side: [side[0], side[1], side[2], sign],
                        uv: triangle.uv[i],
                        light_uv: triangle.light_uv[i],
                        mix_uv: triangle.mix_uv[i],
                        mix: triangle.mix[i],
                        color: triangle.colors[i],
                        pulls: pulls(&mesh.points[triangle.points[i]].bones, &places),
                    }
                }));
            }
            if corners.is_empty() {
                continue;
            }
            parts.push(Part {
                name: mesh.name.clone(),
                material,
                corners,
                see_through: match kind {
                    Kind::Reign => see_through && !mesh.is("(sprite)"),
                    _ => see_through || mesh.is("(alpha)"),
                },
                wishes: mesh.wishes.clone(),
                unlit: mesh.is("(nolighting)"),
                mirror: mesh.is("(env)"),
                both_sides: mesh.is("(both)"),
                cut_out: mesh.is("(sprite)") || mesh.is("(alpha)"),
                casts: !mesh.is("(nomakeshadow)"),
                has_light_uv: mesh.has_light_uv,
            });
        }
    }
    if ground.is_none() && !loose.is_empty() {
        ground = Some(Ground::loose(loose.into_iter()));
    }
    if bounds[0][0] > bounds[1][0] {
        bounds = [[0.; 3]; 2];
    }
    let (path, materials) = (raw.path.clone(), builder.materials);
    Ok(Model {
        path,
        parts,
        materials,
        bones,
        order,
        bounds,
        ground: ground.map(Arc::new),
    })
}
impl Model {
    /// The highest place of the model above or below a spot.
    pub(super) fn height(&self, [x, z]: [f32; 2]) -> Option<f32> {
        let mut best = None;
        for t in self.parts.iter().flat_map(|p| p.corners.chunks_exact(3)) {
            let [a, b, c] = [0, 1, 2].map(|i: usize| t[i].at);
            let side =
                |a: [f32; 3], b: [f32; 3]| (b[0] - a[0]) * (z - a[2]) - (b[2] - a[2]) * (x - a[0]);
            let [u, v, w] = [side(b, c), side(c, a), side(a, b)];
            let whole = u + v + w;
            if whole == 0. || [u, v, w].iter().any(|n| n * whole < 0.) {
                continue;
            }
            let y = (u * a[1] + v * b[1] + w * c[1]) / whole;
            if best.is_none_or(|old| y > old) {
                best = Some(y);
            }
        }
        best
    }
    pub(super) fn middle(&self) -> [f32; 3] {
        std::array::from_fn(|i| (self.bounds[0][i] + self.bounds[1][i]) / 2.)
    }
}

impl Desk<'_> {
    pub(super) fn model(
        &mut self,
        archive: &Arc<Option<Aar>>,
        kind: Kind,
        path: &str,
    ) -> Outcome<Option<Arc<Model>>> {
        let (archive, page, name) = (archive.clone(), self.code_page(), path.to_owned());
        let raw = self.work(move |_| {
            let Some(archive) = archive.as_ref() else {
                return Ok(None);
            };
            read(archive, page, &name).or_else(|error| {
                log::warn!("System4: {error:#}");
                Ok(None)
            })
        })?;
        let Some(found) = raw.as_ref() else {
            return Ok(None);
        };
        let files = found
            .pictures
            .iter()
            .map(|p| Some(p.1.as_slice()))
            .collect::<Vec<_>>();
        let images = self.decoded_all(&files)?;
        let model = self.work(move |_| {
            Ok(raw
                .as_ref()
                .as_ref()
                .and_then(|raw| match build(kind, raw, &images) {
                    Ok(model) => Some(Arc::new(model)),
                    Err(error) => {
                        log::warn!("System4 model {}: {error:#}", raw.path);
                        None
                    }
                }))
        })?;
        Ok(model.as_ref().clone())
    }
    /// A motion for a model, its bones in the order of the model.
    pub(super) fn motion(
        &mut self,
        archive: &Arc<Option<Aar>>,
        kind: Kind,
        model: &Arc<Model>,
        name: &str,
    ) -> Outcome<Option<Arc<Motion>>> {
        let (archive, model, name) = (archive.clone(), model.clone(), name.to_owned());
        let found = self.work(move |_| {
            let Some(archive) = archive.as_ref() else {
                return Ok(None);
            };
            let file = |end: &str| archive.read(&format!("{}\\{name}{end}", model.path));
            let Some(bytes) = file(".MOT")? else {
                log::warn!("System4 model {}: there is no motion {name}", model.path);
                return Ok(None);
            };
            let parsed = Motion::parse(&bytes).and_then(|m| {
                ensure!(
                    m.bones.len() == model.bones.len(),
                    "{} bones for {}",
                    m.bones.len(),
                    model.bones.len()
                );
                Ok(m)
            });
            let mut motion = match parsed {
                Ok(motion) => motion,
                Err(error) => {
                    log::warn!("System4 model {}: motion {name}: {error:#}", model.path);
                    return Ok(None);
                }
            };
            let mut bones = vec![Vec::new(); motion.bones.len()];
            for (poses, place) in motion.bones.into_iter().zip(&model.order) {
                bones[*place] = poses;
            }
            motion.bones = bones;
            if kind == Kind::Seal {
                motion.tracks = file(".mpr")?.map(|t| Tracks::parse(&t)).unwrap_or_default();
            } else {
                motion.pictures = file(".txa")?
                    .map(|t| format::picture_numbers(&t))
                    .unwrap_or_default();
            }
            Ok(Some(Arc::new(motion)))
        })?;
        Ok(found.as_ref().clone())
    }
    /// A picture of the archive.
    pub(super) fn texture(&mut self, bytes: &[u8]) -> Outcome<Option<Arc<Texture>>> {
        let image = self.decoded(bytes)?;
        let done = self.work(move |_| texture(image.as_ref()))?;
        Ok(done.as_ref().clone())
    }
}
#[cfg(test)]
impl Model {
    pub(super) fn nothing() -> Self {
        Self {
            path: String::new(),
            parts: Vec::new(),
            materials: Vec::new(),
            bones: Vec::new(),
            order: Vec::new(),
            bounds: [[0.; 3]; 2],
            ground: None,
        }
    }
}
