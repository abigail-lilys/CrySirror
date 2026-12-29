//! The picture of a scene. A worker first puts all corners in their places and
//! gives them light; several then draw a band of the picture each.
use super::super::{
    Canvas,
    canvas::Mode,
    solid::{Band, Cull, Join, Matrix, Style, Texture, add, cross, dot, scaled, sub, unit},
};
use super::{
    Kind,
    actor::normals,
    format::{self, Lights, Motion, Track},
    model::{Corner, Material, Model, Part},
};
use anyhow::Result;
use crysirror_image::clip_triangle::{Vertex, rasterize};
use std::{f32::consts::PI, sync::Arc};

const SHADOW_SIZE: usize = 512;

/// How far things vanish in the distance.
#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Haze {
    #[default]
    None,
    Even {
        near: f32,
        far: f32,
        color: [f32; 3],
    },
    /// Light that the air takes away and gives: how much it scatters of two
    /// kinds, how much forward, the distance; the way of the light, its colour
    /// and that of the sun.
    Air {
        amounts: [f32; 4],
        way: [f32; 3],
        light: [f32; 3],
        sun: [f32; 3],
    },
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Lamp {
    pub(super) way: [f32; 3],
    pub(super) diffuse: [f32; 3],
    pub(super) globe: [f32; 3],
}
/// What is the same for everything in a picture.
#[derive(Clone, Debug)]
pub(super) struct Setting {
    pub(super) kind: Kind,
    pub(super) size: [u32; 2],
    pub(super) view: Matrix,
    pub(super) lens: Matrix,
    pub(super) eye: [f32; 3],
    pub(super) haze: Haze,
    pub(super) lamps: Vec<Lamp>,
    pub(super) shine: [f32; 3],
    pub(super) ambient: [f32; 3],
    pub(super) lights: Lights,
    pub(super) unlit: bool,
    pub(super) glosses: bool,
    pub(super) light_maps: bool,
    pub(super) bumps: bool,
    /// Which way the light goes that makes shadows, what is round everything
    /// that casts one, and how much nearer a surface may be.
    pub(super) shadow: Option<([f32; 3], ([f32; 3], f32), f32)>,
    /// The width of lines round models, and their colour where all have the same.
    pub(super) edge: Option<(Option<f32>, [f32; 3])>,
    /// For pictures that move on surfaces, in seconds.
    pub(super) time: f32,
}
#[derive(Clone, Debug)]
pub(super) struct Dress {
    pub(super) model: Arc<Model>,
    pub(super) bones: Option<Arc<Vec<Matrix>>>,
    pub(super) hidden: Vec<Vec<u8>>,
    /// A motion that changes colours, and its frame.
    pub(super) tracks: Option<(Arc<Motion>, f32)>,
    pub(super) picture: u32,
    pub(super) shaded: bool,
    pub(super) casts: bool,
    pub(super) bumps: bool,
    pub(super) edge: bool,
    /// Pieces of effects have no gloss, no edge and no shadow.
    pub(super) simple: bool,
    /// Its see-through surfaces do not hide others.
    pub(super) thin: bool,
}
#[derive(Clone, Debug)]
pub(super) enum What {
    Model(Dress),
    /// Upper left, lower left, upper right, lower right.
    Picture {
        picture: Arc<Texture>,
        corners: [([f32; 3], [f32; 2]); 4],
        lit: bool,
        both_sides: bool,
        thin: bool,
    },
}
/// Something in a scene.
#[derive(Clone, Debug)]
pub(super) struct Thing {
    pub(super) what: What,
    pub(super) place: Matrix,
    pub(super) alpha: f32,
    pub(super) ambient: [f32; 3],
    pub(super) diffuse: [f32; 3],
    pub(super) adds: bool,
    pub(super) gray: f32,
    pub(super) hazy: bool,
}
/// A picture behind everything: where it is, how large and how clear.
#[derive(Clone, Debug)]
pub(super) struct Behind {
    pub(super) picture: Arc<Canvas>,
    pub(super) at: [f32; 2],
    pub(super) size: f32,
    pub(super) rate: f32,
}
#[derive(Clone, Debug)]
pub(super) struct Scene {
    pub(super) setting: Setting,
    pub(super) behind: Vec<Behind>,
    /// From the farthest to the nearest.
    pub(super) things: Vec<Thing>,
    /// Drawn after the others.
    pub(super) late: Vec<Thing>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Holes {
    /// By its alpha, or not at all.
    Blend,
    Cut,
    BlendMap,
    CutMap,
}
/// How a surface is coloured.
struct Paint {
    picture: Arc<Texture>,
    alpha_map: Option<Arc<Texture>>,
    light_map: Option<Arc<Texture>>,
    normal_map: Option<Arc<Texture>>,
    shine_map: Option<Arc<Texture>>,
    mix: Option<Arc<Texture>>,
    holes: Holes,
    alpha: f32,
    ambient: [f32; 3],
    /// Colour and power of the gloss.
    gloss: Option<([f32; 3], f32)>,
    rim: Option<([f32; 3], f32)>,
    shadow: f32,
    haze: Haze,
    tone: bool,
    gray: f32,
    lit: bool,
    style: Style,
}
type Corners<const N: usize> = Vec<([f32; 4], [f32; N])>;
/// Light is known at the corners: place in the picture, colour with light,
/// alpha, two numbers for the haze.
const PLAIN: usize = 8;
/// Light is made for each pixel: three places in pictures, how much of the
/// second picture, colour, alpha, haze, normal, place, side.
const RICH: usize = 23;
enum Surface {
    Plain(Corners<PLAIN>, Box<Paint>),
    Rich(Corners<RICH>, Box<Paint>),
    Edge(Vec<[f32; 4]>, [f32; 4]),
}
/// Everything in its place.
pub(super) struct Prepared {
    setting: Setting,
    base: Canvas,
    surfaces: Vec<Surface>,
    shadow: Option<(Matrix, Vec<f32>)>,
}

fn times(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] * b[i])
}
fn mixed(a: [f32; 3], b: [f32; 3], rate: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * rate)
}
fn three(lights: &Lights, at: usize) -> [f32; 3] {
    [lights[at], lights[at + 1], lights[at + 2]]
}
impl Setting {
    /// The light that a surface takes from all around.
    fn diffuse(&self, normal: [f32; 3]) -> [f32; 3] {
        match self.kind {
            Kind::Reign => self.lamps.iter().fold([0.; 3], |light, lamp| {
                add(
                    light,
                    mixed(lamp.globe, lamp.diffuse, 0.5 - 0.5 * dot(normal, lamp.way)),
                )
            }),
            Kind::Tapir => [1.; 3],
            Kind::Seal => {
                let rate = 0.5 * dot(normal, self.sky()) + 0.5;
                let [sky, middle, ground] =
                    [format::SKY, format::MIDDLE, format::GROUND].map(|at| three(&self.lights, at));
                mixed(mixed(ground, middle, rate), mixed(middle, sky, rate), rate)
            }
        }
    }
    /// Where the sky is, for the later games.
    fn sky(&self) -> [f32; 3] {
        let [x, y, z] = three(&self.lights, format::SKY_WAY);
        unit([-x, -y, z])
    }
    fn shine(&self) -> [f32; 3] {
        if self.kind == Kind::Seal {
            self.sky().map(|n| -n)
        } else {
            self.shine
        }
    }
    /// Brings light of any strength to what a screen can show.
    fn tone(&self, color: [f32; 3]) -> [f32; 3] {
        let [exposure, white, a, b, c, d, e, f] =
            std::array::from_fn(|i| self.lights[format::TONE + i]);
        let curve = |v: f32| (v * (a * v + c * b) + d * e) / (v * (a * v + b) + d * f) - e / f;
        color.map(|v| curve(v * exposure) / curve(white))
    }
    /// Two numbers for the haze at a corner.
    fn haze(&self, haze: &Haze, at: [f32; 3], far: f32) -> [f32; 2] {
        let Haze::Air {
            amounts: [round, forward, g, reach],
            way,
            ..
        } = haze
        else {
            return [far, 0.];
        };
        let c = dot(unit(sub(self.eye, at)), unit(*way));
        let even = 3. / 16. * PI * (1. + c * c);
        let ahead = 1. / 4. * PI * (1. - g) * (1. - g) / (1. + g * g - 2. * g * c).powf(1.5);
        let both = round + forward;
        let kept = (both * -far / reach).exp();
        [
            kept,
            if both != 0. {
                (even * round + ahead * forward) / both * (1. - kept)
            } else {
                0.
            },
        ]
    }
}
impl Haze {
    fn over(&self, color: [f32; 3], [a, b]: [f32; 2]) -> [f32; 3] {
        match self {
            Self::None => color,
            Self::Even {
                near,
                far,
                color: haze,
            } => mixed(color, *haze, ((a - near) / (far - near)).clamp(0., 1.)),
            Self::Air { light, sun, .. } => add(times(color, scaled(*light, a)), scaled(*sun, b)),
        }
    }
}
/// A light from far away sees everything in a ball like this.
fn from_light(way: [f32; 3], (middle, room): ([f32; 3], f32)) -> Option<Matrix> {
    let room = room * 1.2;
    if room <= 0. || way == [0.; 3] {
        return None;
    }
    let lens = Matrix::sized([1. / room, 1. / room, -1. / room]);
    Some(lens.times(&Matrix::look(
        middle,
        add(middle, way),
        super::effect::across(way),
    )))
}

/// A corner after the bones have pulled it.
struct Placed {
    at: [f32; 3],
    normal: [f32; 3],
    side: [f32; 3],
}
struct Pulled<'a> {
    bones: Option<&'a [Matrix]>,
    place: &'a Matrix,
    normals: Matrix,
}
impl<'a> Pulled<'a> {
    fn new(dress: &'a Dress, place: &'a Matrix) -> Self {
        Self {
            bones: dress.bones.as_ref().map(|b| b.as_slice()),
            place,
            normals: normals(place),
        }
    }
    fn put(&self, corner: &Corner) -> Placed {
        let side = [corner.side[0], corner.side[1], corner.side[2]];
        let (mut at, mut normal, mut to_side) = (corner.at, corner.normal, side);
        if let Some(bones) = self.bones {
            let pulls = corner
                .pulls
                .iter()
                .filter(|p| p.1 > 0.)
                .filter_map(|(n, by)| Some((bones.get(usize::from(*n))?, *by)));
            (at, normal, to_side) = ([0.; 3], [0.; 3], [0.; 3]);
            for (bone, by) in pulls {
                at = add(at, scaled(bone.point(corner.at), by));
                normal = add(normal, scaled(bone.way(corner.normal), by));
                to_side = add(to_side, scaled(bone.way(side), by));
            }
        }
        Placed {
            at: self.place.point(at),
            normal: unit(self.normals.way(normal)),
            side: unit(self.normals.way(to_side)),
        }
    }
}
struct Change {
    alpha: f32,
    ambient: [f32; 3],
    diffuse: [f32; 3],
}
impl Scene {
    /// Whether the picture changes without the script doing anything.
    pub(super) fn moves(&self) -> bool {
        self.things.iter().any(|t| match &t.what {
            What::Model(dress) => dress.model.parts.iter().any(|p| p.wishes.scroll != [0.; 2]),
            What::Picture { .. } => false,
        })
    }
    pub(super) fn prepare(&self) -> Result<Prepared> {
        let mut base = Canvas::new(self.setting.size, [0, 0, 0, 255])?;
        for back in &self.behind {
            let [w, h] = back.picture.size.map(|n| n as i32);
            let to = [
                back.at[0] as i32,
                back.at[1] as i32,
                (w as f32 * back.size) as i32,
                (h as f32 * back.size) as i32,
            ];
            base.stretch(
                to,
                &back.picture,
                [0, 0, w, h],
                Mode::BlendAlpha {
                    rate: (back.rate * 255.) as i32,
                    bright: 255,
                },
            );
        }
        for pixel in base.pixels.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        let shadow = self
            .setting
            .shadow
            .and_then(|(way, ball, _)| from_light(way, ball));
        let shadow = shadow.map(|matrix| (matrix, self.shadows(&matrix)));
        let mut out = Prepared {
            setting: self.setting.clone(),
            base,
            surfaces: Vec::new(),
            shadow,
        };
        let show = self.setting.lens.times(&self.setting.view);
        for thing in self.things.iter().rev().chain(self.late.iter().rev()) {
            out.thing(thing, false, &show);
        }
        for thing in self.things.iter().chain(&self.late) {
            out.thing(thing, true, &show);
        }
        if let Some((width, color)) = self.setting.edge {
            for thing in &self.things {
                out.edges(thing, width, color, &show);
            }
        }
        Ok(out)
    }
    fn shadows(&self, matrix: &Matrix) -> Vec<f32> {
        let mut far = vec![1f32; SHADOW_SIZE * SHADOW_SIZE];
        for thing in &self.things {
            let What::Model(dress) = &thing.what else {
                continue;
            };
            let pulled = Pulled::new(dress, &thing.place);
            for part in dress.model.parts.iter().filter(|p| dress.casts && p.casts) {
                let corners = part
                    .corners
                    .iter()
                    .map(|c| matrix.apply(pulled.put(c).at))
                    .collect::<Vec<_>>();
                for t in corners.chunks_exact(3) {
                    let t = [t[0], t[1], t[2]].map(|clip| Vertex {
                        clip,
                        attributes: [],
                    });
                    rasterize(t, SHADOW_SIZE, SHADOW_SIZE, Cull::None, |at, z, _, _, _| {
                        far[at] = far[at].min(z)
                    });
                }
            }
        }
        far
    }
}
impl Prepared {
    fn thing(&mut self, thing: &Thing, see_through: bool, show: &Matrix) {
        match &thing.what {
            What::Model(dress) => self.model(thing, dress, see_through, show),
            What::Picture {
                picture,
                corners,
                lit,
                both_sides,
                thin,
            } => {
                if see_through != (!picture.opaque || thing.alpha < 1. || thing.adds) {
                    return;
                }
                let lit = *lit && !self.setting.unlit;
                let paint = Paint {
                    holes: Holes::Blend,
                    style: Style {
                        cull: if *both_sides {
                            Cull::None
                        } else {
                            Cull::Clockwise
                        },
                        join: if thing.adds { Join::Add } else { Join::Blend },
                        nudge: 1e-6,
                        solid: !thin,
                    },
                    lit,
                    ..self.paint(thing, picture.clone())
                };
                let normal = unit(thing.place.way([0., 0., 1.]));
                let light = if lit {
                    self.setting.diffuse(normal)
                } else {
                    [1.; 3]
                };
                let light = times(light, thing.diffuse);
                let put = |(at, uv): ([f32; 3], [f32; 2])| {
                    let at = thing.place.point(at);
                    let [a, b] =
                        self.setting
                            .haze(&paint.haze, at, -self.setting.view.point(at)[2]);
                    (
                        show.apply(at),
                        [uv[0], uv[1], light[0], light[1], light[2], 1., a, b],
                    )
                };
                let c = corners.map(put);
                self.surfaces.push(Surface::Plain(
                    vec![c[0], c[1], c[2], c[2], c[1], c[3]],
                    Box::new(paint),
                ));
            }
        }
    }
    fn paint(&self, thing: &Thing, picture: Arc<Texture>) -> Paint {
        Paint {
            picture,
            alpha_map: None,
            light_map: None,
            normal_map: None,
            shine_map: None,
            mix: None,
            holes: Holes::Blend,
            alpha: thing.alpha,
            ambient: add(
                thing.ambient,
                if self.setting.kind == Kind::Reign {
                    self.setting.ambient
                } else {
                    [0.; 3]
                },
            ),
            gloss: None,
            rim: None,
            shadow: 0.,
            haze: if thing.hazy {
                self.setting.haze
            } else {
                Haze::None
            },
            tone: self.setting.kind == Kind::Seal && !self.setting.unlit,
            gray: thing.gray,
            lit: false,
            style: Style::BLEND,
        }
    }
    fn change(thing: &Thing, dress: &Dress, part: &Part) -> Change {
        let mut out = Change {
            alpha: thing.alpha,
            ambient: thing.ambient,
            diffuse: thing.diffuse,
        };
        let Some((motion, frame)) = &dress.tracks else {
            return out;
        };
        let mut apply = |track: &Track| {
            out.alpha *= track.alpha.at(*frame).map_or(1., |[n]| n);
            out.ambient = add(out.ambient, track.ambient.at(*frame).unwrap_or_default());
            out.diffuse = times(out.diffuse, track.diffuse.at(*frame).unwrap_or([1.; 3]));
        };
        apply(&motion.tracks.whole);
        motion
            .tracks
            .meshes
            .iter()
            .filter(|t| t.mesh == part.name)
            .for_each(apply);
        out
    }
    fn model(&mut self, thing: &Thing, dress: &Dress, see_through: bool, show: &Matrix) {
        let model = &dress.model;
        let pulled = Pulled::new(dress, &thing.place);
        for part in model
            .parts
            .iter()
            .filter(|p| !dress.hidden.contains(&p.name))
        {
            let material = &model.materials[part.material];
            let change = Self::change(thing, dress, part);
            let through = part.see_through || change.alpha < 1.;
            if change.alpha <= 0. || through != see_through {
                continue;
            }
            // The pictures of a material change with any mesh that has it.
            let tracks = dress
                .tracks
                .iter()
                .flat_map(|(m, frame)| m.tracks.meshes.iter().map(move |t| (t, *frame)));
            let own = |t: &Track| {
                model
                    .parts
                    .iter()
                    .any(|p| p.material == part.material && p.name == t.mesh)
            };
            let picture = tracks
                .filter(|(t, _)| own(t))
                .filter_map(|(t, frame)| t.picture(frame))
                .last();
            let picture = picture.unwrap_or(dress.picture) as usize;
            let Some(picture) = material.colors.get(picture).or(material.colors.first()) else {
                continue;
            };
            let paint = self.part_paint(
                thing,
                dress,
                part,
                material,
                &change,
                through,
                picture.clone(),
            );
            self.part(&pulled, part, material, &change, paint, show);
        }
    }
    fn part_paint(
        &self,
        thing: &Thing,
        dress: &Dress,
        part: &Part,
        material: &Material,
        change: &Change,
        through: bool,
        picture: Arc<Texture>,
    ) -> Paint {
        let setting = &self.setting;
        let base = self.paint(thing, picture);
        let adds = if dress.simple {
            thing.adds
        } else {
            part.wishes.adds
        };
        let unlit = setting.unlit || part.unlit && !dress.simple;
        let style = Style {
            cull: if part.both_sides {
                Cull::None
            } else {
                Cull::Clockwise
            },
            join: if adds { Join::Add } else { Join::Blend },
            nudge: 0.,
            solid: !(part.wishes.no_depth || dress.thin && through),
        };
        let ambient = add(sub(base.ambient, thing.ambient), change.ambient);
        let paint = Paint {
            style,
            alpha: change.alpha,
            ambient,
            lit: !unlit,
            ..base
        };
        if dress.simple {
            return paint;
        }
        let lit = !unlit && !part.mirror;
        let power = part.wishes.shine_power.unwrap_or(material.gloss.shininess);
        let color = part
            .wishes
            .shine_color
            .unwrap_or([material.gloss.strength; 3]);
        let shiny = setting.kind != Kind::Tapir
            && setting.glosses
            && !unlit
            && power > 0.
            && color.iter().any(|n| *n > 0.);
        let rim = setting.kind == Kind::Reign && material.gloss.rim_exponent > 0.;
        // Someone whose name says so has holes in its picture, not in its shadow.
        let shaded = dress.shaded
            && self.shadow.is_some()
            && !(part.cut_out || part.both_sides || part.wishes.no_shadow || material.cut_out);
        Paint {
            alpha_map: material.alpha.clone(),
            light_map: material
                .light
                .clone()
                .filter(|_| lit && part.has_light_uv && setting.light_maps),
            normal_map: material
                .normals
                .clone()
                .filter(|_| dress.bumps && setting.bumps),
            shine_map: material.shine.clone().filter(|_| shiny),
            mix: material.mix.as_ref().map(|m| m.0.clone()),
            holes: match (&material.alpha, through) {
                (None, true) => Holes::Blend,
                (None, false) => Holes::Cut,
                (Some(_), true) => Holes::BlendMap,
                (Some(_), false) => Holes::CutMap,
            },
            gloss: shiny.then_some((color, power)),
            rim: rim.then_some((material.gloss.rim_color, material.gloss.rim_exponent)),
            shadow: if shaded { material.gloss.shadow } else { 0. },
            haze: if setting.kind == Kind::Reign && unlit {
                Haze::None
            } else {
                paint.haze
            },
            tone: paint.tone && !unlit,
            lit,
            ..paint
        }
    }
    fn part(
        &mut self,
        pulled: &Pulled<'_>,
        part: &Part,
        material: &Material,
        change: &Change,
        paint: Paint,
        show: &Matrix,
    ) {
        let setting = &self.setting;
        let scroll = if setting.kind == Kind::Reign {
            [0.; 2]
        } else {
            part.wishes.scroll.map(|n| n * setting.time)
        };
        let moved =
            |uv: [f32; 2], by: [f32; 2]| [(uv[0] + scroll[0]) * by[0], (uv[1] + scroll[1]) * by[1]];
        let colored = |c: &Corner| times([c.color[0], c.color[1], c.color[2]], change.diffuse);
        let haze = |at: [f32; 3]| setting.haze(&paint.haze, at, -setting.view.point(at)[2]);
        let rich = paint.light_map.is_some()
            || paint.normal_map.is_some()
            || paint.mix.is_some()
            || paint.gloss.is_some()
            || paint.rim.is_some()
            || paint.shadow > 0.;
        if !rich {
            let corners = part.corners.iter().map(|corner| {
                let placed = pulled.put(corner);
                let light = if paint.lit {
                    setting.diffuse(placed.normal)
                } else {
                    [1.; 3]
                };
                let [r, g, b] = times(light, colored(corner));
                let [u, v] = if part.mirror {
                    [(placed.normal[0] + 1.) / 2., (1. - placed.normal[1]) / 2.]
                } else {
                    moved(corner.uv, material.repeat)
                };
                let [x, y] = haze(placed.at);
                (
                    show.apply(placed.at),
                    [u, v, r, g, b, corner.color[3], x, y],
                )
            });
            let corners = corners.collect();
            self.surfaces.push(Surface::Plain(corners, Box::new(paint)));
            return;
        }
        let repeat = material.mix.as_ref().map_or([1.; 2], |m| m.1);
        let corners = part.corners.iter().map(|corner| {
            let p = pulled.put(corner);
            let uv = if part.mirror {
                [(p.normal[0] + 1.) / 2., (1. - p.normal[1]) / 2.]
            } else {
                moved(corner.uv, material.repeat)
            };
            let light = moved(corner.light_uv, [1.; 2]);
            let mix = moved(corner.mix_uv, repeat);
            let [r, g, b] = colored(corner);
            let [x, y] = haze(p.at);
            let numbers = [
                uv[0],
                uv[1],
                light[0],
                light[1],
                mix[0],
                mix[1],
                corner.mix,
                r,
                g,
                b,
                corner.color[3],
                x,
                y,
                p.normal[0],
                p.normal[1],
                p.normal[2],
                p.at[0],
                p.at[1],
                p.at[2],
                p.side[0],
                p.side[1],
                p.side[2],
                corner.side[3],
            ];
            (show.apply(p.at), numbers)
        });
        let corners = corners.collect();
        self.surfaces.push(Surface::Rich(corners, Box::new(paint)));
    }
    fn edges(&mut self, thing: &Thing, width: Option<f32>, color: [f32; 3], show: &Matrix) {
        let What::Model(dress) = &thing.what else {
            return;
        };
        if !dress.edge || dress.simple {
            return;
        }
        let pulled = Pulled::new(dress, &thing.place);
        for part in dress.model.parts.iter().filter(|p| !p.wishes.no_edge) {
            let own = if part.wishes.edge_size != 0. {
                part.wishes.edge_size
            } else {
                0.003
            };
            let (size, color) = width.map_or((own, part.wishes.edge_color), |width| (width, color));
            let corners = part.corners.iter().map(|corner| {
                let placed = pulled.put(corner);
                show.apply(add(placed.at, scaled(placed.normal, size)))
            });
            let [r, g, b] = color.map(|n| n * 255.);
            self.surfaces
                .push(Surface::Edge(corners.collect(), [r, g, b, 255.]));
        }
    }

    pub(super) fn band(&self, share: [u32; 2]) -> Result<Band> {
        let mut band = Band::over(&self.base, share)?;
        for surface in &self.surfaces {
            match surface {
                Surface::Plain(corners, paint) => {
                    for t in corners.chunks_exact(3) {
                        band.triangle([t[0], t[1], t[2]], paint.style, |n, dx, dy| {
                            self.plain(paint, n, dx, dy)
                        });
                    }
                }
                Surface::Rich(corners, paint) => {
                    for t in corners.chunks_exact(3) {
                        band.triangle([t[0], t[1], t[2]], paint.style, |n, dx, dy| {
                            self.rich(paint, n, dx, dy)
                        });
                    }
                }
                Surface::Edge(corners, color) => {
                    let style = Style {
                        cull: Cull::CounterClockwise,
                        ..Style::COVER
                    };
                    for t in corners.chunks_exact(3) {
                        band.triangle([0, 1, 2].map(|i: usize| (t[i], [])), style, |[], _, _| {
                            Some(*color)
                        });
                    }
                }
            }
        }
        Ok(band)
    }
    /// The last steps are the same for all surfaces.
    fn finished(&self, paint: &Paint, mut color: [f32; 3], alpha: f32) -> Option<[f32; 4]> {
        if paint.tone {
            color = self.setting.tone(color);
        }
        if paint.gray != 0. {
            color = mixed(color, [dot(color, [0.299, 0.587, 0.114]); 3], paint.gray);
        }
        let [r, g, b] = color.map(|n| n.clamp(0., 1.) * 255.);
        Some([r, g, b, alpha * 255.])
    }
    fn holes(paint: &Paint, mut alpha: f32, uv: [f32; 2], spread: [[f32; 2]; 2]) -> Option<f32> {
        let map = || {
            paint
                .alpha_map
                .as_ref()
                .map_or(1., |map| map.at(uv, spread, true)[0] / 255.)
        };
        match paint.holes {
            Holes::Blend => {}
            Holes::Cut if alpha < 0.75 => return None,
            Holes::CutMap if map() < 0.1 => return None,
            Holes::BlendMap => alpha *= map(),
            Holes::Cut | Holes::CutMap => {}
        }
        Some(alpha)
    }
    fn plain(
        &self,
        paint: &Paint,
        n: [f32; PLAIN],
        dx: [f32; PLAIN],
        dy: [f32; PLAIN],
    ) -> Option<[f32; 4]> {
        let [u, v, r, g, b, a, far, air] = n;
        let spread = [[dx[0], dx[1]], [dy[0], dy[1]]];
        let texel = paint.picture.at([u, v], spread, true).map(|n| n / 255.);
        let alpha = Self::holes(paint, texel[3] * a * paint.alpha, [u, v], spread)?;
        let color = add(
            paint.ambient,
            times([texel[0], texel[1], texel[2]], [r, g, b]),
        );
        self.finished(paint, paint.haze.over(color, [far, air]), alpha)
    }
    fn rich(
        &self,
        paint: &Paint,
        n: [f32; RICH],
        dx: [f32; RICH],
        dy: [f32; RICH],
    ) -> Option<[f32; 4]> {
        let two = |at: usize| {
            (
                [n[at], n[at + 1]],
                [[dx[at], dx[at + 1]], [dy[at], dy[at + 1]]],
            )
        };
        let vector = |at: usize| [n[at], n[at + 1], n[at + 2]];
        let sample = |texture: &Texture, at: usize| {
            let (uv, spread) = two(at);
            texture.at(uv, spread, true).map(|n| n / 255.)
        };
        let mut texel = sample(&paint.picture, 0);
        if let Some(mix) = &paint.mix {
            let other = sample(mix, 4);
            texel = std::array::from_fn(|i| texel[i] + (other[i] - texel[i]) * n[6]);
        }
        let (uv, spread) = two(0);
        let alpha = Self::holes(paint, texel[3] * n[10] * paint.alpha, uv, spread)?;
        let (own, place) = (vector(13), vector(16));
        let smooth = unit(own);
        let normal = match &paint.normal_map {
            Some(map) => {
                let [x, y, z, _] = sample(map, 0).map(|n| n * 2. - 1.);
                let side = vector(19);
                let down = scaled(cross(smooth, side), n[22]);
                add(add(scaled(side, x), scaled(down, y)), scaled(smooth, z))
            }
            None => smooth,
        };
        let setting = &self.setting;
        let mut light = if paint.lit {
            setting.diffuse(normal)
        } else {
            [1.; 3]
        };
        if let Some(map) = &paint.light_map {
            let [r, g, b, _] = sample(map, 2);
            light = times(light, [r, g, b]);
        }
        let mut color = add(
            paint.ambient,
            times(times([texel[0], texel[1], texel[2]], light), vector(7)),
        );
        let to_eye = unit(sub(setting.eye, place));
        if let Some((gloss, power)) = paint.gloss {
            let from = setting.shine();
            let back = sub(from, scaled(normal, 2. * dot(from, normal)));
            let mut much = dot(to_eye, back).max(0.).powf(power);
            if let Some(map) = &paint.shine_map {
                much *= sample(map, 0)[0];
            }
            color = add(color, scaled(gloss, much));
        }
        if let Some((rim, exponent)) = paint.rim {
            color = add(
                color,
                scaled(rim, (1. - dot(smooth, to_eye).max(0.)).powf(exponent)),
            );
        }
        color = paint.haze.over(color, [n[11], n[12]]);
        if let (Some((matrix, map)), true) = (&self.shadow, paint.shadow > 0.) {
            let [x, y, z] = matrix.point(place);
            let bias = setting.shadow.map_or(0., |s| s.2);
            let z = (z * 0.5 + 0.5 - bias).min(1.);
            let size = SHADOW_SIZE as i32;
            let (x, y) = (
                ((x + 1.) / 2. * size as f32) as i32,
                ((1. - y) / 2. * size as f32) as i32,
            );
            let covered = (0..9).filter(|i| {
                let (x, y) = (
                    (x + i % 3 - 1).clamp(0, size - 1),
                    (y + i / 3 - 1).clamp(0, size - 1),
                );
                map[(y * size + x) as usize] < z
            });
            color = scaled(color, 1. - 0.05 * paint.shadow * covered.count() as f32);
        }
        self.finished(paint, color, alpha)
    }
}
