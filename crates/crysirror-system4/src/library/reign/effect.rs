//! Effects of the first 3D games (.pae): pictures or models that move through
//! the scene and shake the camera.
use super::super::solid::{Matrix, Texture, add, cross, dot, scaled, sub, unit};
use super::{
    model::Model,
    script::{Chance, Fields, Script, Token, Values, numbers},
};
use crate::code_page::CodePage;
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    sync::Arc,
};

pub(super) fn between<const N: usize>(a: [f32; N], b: [f32; N], rate: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * rate)
}
/// Turned round an axis of length 1.
pub(super) fn spun(v: [f32; 3], angle: f32, axis: [f32; 3]) -> [f32; 3] {
    let (s, c) = angle.sin_cos();
    add(
        add(scaled(v, c), scaled(cross(axis, v), s)),
        scaled(axis, dot(axis, v) * (1. - c)),
    )
}
/// Any way at a right angle to another.
pub(super) fn across(v: [f32; 3]) -> [f32; 3] {
    let least = if v[0].abs() < v[1].abs().min(v[2].abs()) {
        [1., 0., 0.]
    } else if v[1].abs() < v[2].abs() {
        [0., 1., 0.]
    } else {
        [0., 0., 1.]
    };
    unit(cross(v, least))
}

/// One part of a place: something that is fixed, someone's, or left to chance.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Unit {
    None,
    Fixed([f32; 3]),
    Bone {
        target: usize,
        name: Vec<u8>,
        offset: [f32; 3],
    },
    Target {
        target: usize,
        offset: [f32; 3],
    },
    Chance(f32),
    ChanceUp(f32),
}
impl Unit {
    fn parse(values: &Values, page: CodePage) -> Option<Self> {
        let Token::Word(word) = values.first()? else {
            return None;
        };
        let n = numbers(values);
        let vector = |from: usize| Some([*n.get(from)?, *n.get(from + 1)?, -*n.get(from + 2)?]);
        let target = || Some(*n.first()? as usize);
        Some(match word.as_str() {
            "なし" => Self::None,
            "絶対位置" => Self::Fixed(vector(0)?),
            "ボーン" => {
                let name = values.iter().find_map(|t| {
                    if let Token::Quoted(name) = t {
                        Some(name.clone())
                    } else {
                        None
                    }
                });
                Self::Bone {
                    target: target()?,
                    name: page.encode(&name?).unwrap_or_default(),
                    offset: vector(1)?,
                }
            }
            "ターゲット" => Self::Target {
                target: target()?,
                offset: vector(1)?,
            },
            "ランダム方向" => Self::Chance(*n.first()?),
            "ランダム方向Ｙ＋" => Self::ChanceUp(*n.first()?),
            _ => return None,
        })
    }
    pub(super) fn number(&self) -> i32 {
        match self {
            Self::None => 0,
            Self::Target { .. } => 1,
            Self::Bone { .. } => 2,
            Self::Chance(_) => 4,
            Self::ChanceUp(_) => 5,
            Self::Fixed(_) => 6,
        }
    }
}
fn places(object: &Fields, page: CodePage) -> [Vec<Unit>; 2] {
    let mut depth = 0;
    let mut whole = object.get("位置").split(|t| {
        match t {
            Token::Mark('(' | '[') => depth += 1,
            Token::Mark(')' | ']') => depth -= 1,
            _ => {}
        }
        depth == 0 && *t == Token::Mark(',')
    });
    [(); 2].map(|()| {
        let units = whole
            .next()
            .unwrap_or(&[])
            .split(|t| *t == Token::Mark('+'))
            .filter(|u| !u.is_empty());
        units
            .map(|unit| {
                Unit::parse(unit, page).unwrap_or_else(|| {
                    log::warn!(
                        "System4 effect {}: a part of a place is not known: {unit:?}",
                        object.name
                    );
                    Unit::None
                })
            })
            .take(3)
            .collect()
    })
}

/// What an object is.
pub(super) const PICTURE: usize = 0;
pub(super) const POLYGON: usize = 1;
const SHAKE: usize = 3;
/// How it moves.
const STAYS: usize = 0;
const SPREADS: usize = 2;

/// One object of an effect as it is written.
#[derive(Debug)]
pub(super) struct Piece {
    pub(super) fields: Fields,
    pub(super) kind: usize,
    pub(super) moves: usize,
    pub(super) adds: bool,
    pub(super) up: usize,
    pub(super) frames: [f32; 2],
    pub(super) places: [Vec<Unit>; 2],
    pub(super) count: usize,
    pub(super) pictures: Vec<Option<Arc<Texture>>>,
    pub(super) model: Option<Arc<Model>>,
    curve: f32,
    size: [f32; 2],
    sizes: [Vec<f32>; 3],
    pace: f32,
    fade: [f32; 2],
    turn: [[f32; 3]; 2],
    circle: [[f32; 2]; 3],
    circle_far: [[f32; 2]; 3],
    bend: [f32; 3],
    child_frames: f32,
    child_length: f32,
    child_slope: [f32; 2],
    child_from: [f32; 2],
    child_back: bool,
    flat: bool,
    offset: [f32; 2],
}
impl Piece {
    fn new(fields: Fields, page: CodePage) -> Self {
        let f = &fields;
        let n = |key: &str| f.number(key, 0.);
        let axes =
            |what: &str| ["Ｘ", "Ｙ", "Ｚ"].map(|axis| f.pair(&format!("{axis}軸{what}"), false));
        let turn = axes("自転角度");
        Self {
            kind: f.choice(
                "種類",
                &[
                    "ビルボード",
                    "ポリゴンオブジェクト",
                    "剣ブラー",
                    "カメラ振動",
                ],
                PICTURE,
            ),
            moves: f.choice("移動タイプ", &["固定", "直線", "放射"], 1),
            adds: f.choice("ブレンドタイプ", &["標準", "加算"], 0) == 1,
            up: n("アップベクトルタイプ").clamp(0., 2.) as usize,
            frames: f.pair("フレーム", false),
            places: places(f, page),
            count: n("個数").clamp(0., 65536.) as usize,
            pictures: Vec::new(),
            model: None,
            curve: n("移動カーブ"),
            size: f.pair("サイズ", true),
            sizes: ["サイズ2", "サイズＸ", "サイズＹ"].map(|key| f.numbers(key)),
            pace: f.number("テクスチャアニメフレーム", 1.),
            fade: [
                n("アルファフェードインフレーム"),
                n("アルファフェードアウトフレーム"),
            ],
            turn: [0, 1].map(|end| turn.map(|axis| axis[end])),
            circle: axes("公転角度"),
            circle_far: axes("公転距離"),
            bend: [n("カーブＸ距離"), n("カーブＹ距離"), -n("カーブＺ距離")],
            child_frames: n("子フレーム"),
            child_length: n("子距離"),
            child_slope: [n("子傾き"), f.number("子傾き２", 1.)],
            child_from: [n("子生成開始フレーム"), n("子生成終了フレーム")],
            child_back: n("子移動方向タイプ") >= 1.,
            flat: n("方向タイプ") >= 1.,
            offset: [n("オフセットＸ"), n("オフセットＹ")],
            fields,
        }
    }
    fn alpha(&self, speck: &Speck, frame: f32) -> f32 {
        let (past, whole) = (frame - speck.frames[0], speck.frames[1] - speck.frames[0]);
        if past < self.fade[0] {
            (past / self.fade[0]).clamp(0., 1.)
        } else if whole - self.fade[1] < past {
            ((whole - past) / self.fade[1]).clamp(0., 1.)
        } else {
            1.
        }
    }
    fn scale(&self, frame: f32, rate: f32) -> [f32; 3] {
        let [all, x, y] = &self.sizes;
        if all.is_empty() {
            return [self.size[0] + (self.size[1] - self.size[0]) * rate; 3];
        }
        let at = |sizes: &Vec<f32>, step: usize| {
            sizes
                .get(step.min(sizes.len().saturating_sub(1)))
                .copied()
                .unwrap_or(1.)
        };
        let step = |n: f32| {
            let size = at(all, n as usize);
            [size * at(x, n as usize), size * at(y, n as usize), size]
        };
        between(step(frame.floor()), step(frame.ceil()), frame.fract())
    }
}
/// An effect as it is written.
#[derive(Debug)]
pub(super) struct Recipe {
    pub(super) pieces: Vec<Piece>,
}
impl Recipe {
    pub(super) fn parse(text: &str, page: CodePage) -> Option<Self> {
        let script = Script::parse(text)?;
        Some(Self {
            pieces: script
                .objects
                .into_iter()
                .map(|o| Piece::new(o, page))
                .collect(),
        })
    }
    pub(super) fn frames(&self) -> [f32; 2] {
        let begin = self
            .pieces
            .iter()
            .map(|p| p.frames[0])
            .fold(f32::INFINITY, f32::min);
        let end = self
            .pieces
            .iter()
            .map(|p| p.frames[1].max(p.child_from[1] + p.child_frames))
            .fold(0., f32::max);
        [if begin.is_finite() { begin } else { 0. }, end]
    }
}

/// One of the many things that an object shows.
#[derive(Clone, Debug)]
struct Speck {
    frames: [f32; 2],
    /// How far it is from the places of the object, by chance.
    offset: [[f32; 3]; 2],
    roll: f32,
    round: f32,
}
/// A running object.
#[derive(Clone, Debug)]
struct Run {
    specks: Arc<Vec<Speck>>,
    places: [[f32; 3]; 2],
    way: [f32; 3],
    aside: [f32; 3],
}
#[derive(Clone, Debug)]
pub(super) struct Effect {
    pub(super) recipe: Arc<Recipe>,
    runs: Vec<Run>,
    pub(super) shakes: bool,
}
/// Something to draw at this moment.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub(super) piece: usize,
    pub(super) picture: usize,
    pub(super) place: Matrix,
    pub(super) alpha: f32,
}
impl Effect {
    pub(super) fn new(recipe: Arc<Recipe>, seed: u32) -> Self {
        let mut chance = Chance(seed);
        let runs = recipe.pieces.iter().map(|piece| {
            let mut offset = |units: &[Unit]| {
                units.iter().fold([0.; 3], |at, unit| match unit {
                    Unit::Chance(far) => add(at, [(); 3].map(|()| chance.around() * far)),
                    Unit::ChanceUp(far) => add(
                        at,
                        [
                            chance.around() * far,
                            chance.next() * far,
                            chance.around() * far,
                        ],
                    ),
                    _ => at,
                })
            };
            let offsets = (0..piece.count)
                .map(|_| [offset(&piece.places[0]), offset(&piece.places[1])])
                .collect::<Vec<_>>();
            let specks = offsets.into_iter().enumerate().map(|(i, offset)| {
                if piece.moves != SPREADS {
                    return Speck {
                        frames: piece.frames,
                        offset,
                        roll: 0.,
                        round: 0.,
                    };
                }
                let [from, to] = piece.child_from;
                let begin = from + (to - from) * i as f32 / piece.count as f32;
                let [low, high] = piece.child_slope;
                let slope = low + (high - low) * chance.next();
                let slope = if slope > 1. { 0.5 + 0.5 / slope } else { slope };
                let round = chance.next() * TAU;
                Speck {
                    frames: [begin, begin + piece.child_frames],
                    offset,
                    roll: (1. + slope) * FRAC_PI_2,
                    round,
                }
            });
            Run {
                specks: Arc::new(specks.collect()),
                places: [[0.; 3]; 2],
                way: [0.; 3],
                aside: [0.; 3],
            }
        });
        let runs = runs.collect();
        Self {
            recipe,
            runs,
            shakes: true,
        }
    }
    /// Follows what the places hang on. Gives how the camera is shaken: up and to the side, in degrees.
    pub(super) fn update(
        &mut self,
        frame: f32,
        place: impl Fn(&Unit) -> [f32; 3],
    ) -> Option<[f32; 2]> {
        let mut shaken = None;
        for (piece, run) in self.recipe.pieces.iter().zip(&mut self.runs) {
            if piece.kind == SHAKE {
                let (past, whole) = (frame - piece.frames[0], piece.frames[1] - piece.frames[0]);
                if self.shakes && past >= 0. && past < whole {
                    const EASE: f32 = 4.;
                    let strength = if whole - past < EASE {
                        (whole - past) / EASE
                    } else {
                        (past / EASE).min(1.)
                    };
                    shaken = Some([
                        (past * 1.1).sin() * strength * -8.,
                        (past * 1.7).sin() * strength * 12.,
                    ]);
                }
                continue;
            }
            run.places = [0, 1].map(|i| {
                piece.places[i]
                    .iter()
                    .fold([0.; 3], |at, unit| add(at, place(unit)))
            });
            let mut way = sub(run.places[1], run.places[0]);
            if piece.flat {
                way[2] = 0.;
            }
            run.way = unit(way);
            run.aside = if piece.flat {
                [0., 0., 1.]
            } else {
                across(run.way)
            };
        }
        shaken
    }
    /// Everything to draw. `camera` gives the turn of the camera for a way that is up.
    pub(super) fn shown(&self, frame: f32, camera: impl Fn([f32; 3]) -> Matrix) -> Vec<Shown> {
        let mut out = Vec::new();
        for (n, (piece, run)) in self.recipe.pieces.iter().zip(&self.runs).enumerate() {
            let pictures = piece.pictures.len();
            if !(piece.kind == PICTURE && pictures > 0
                || piece.kind == POLYGON && piece.model.is_some())
            {
                continue;
            }
            for speck in run
                .specks
                .iter()
                .filter(|s| s.frames[0] <= frame && frame < s.frames[1])
            {
                let past = frame - speck.frames[0];
                let rate = past / (speck.frames[1] - speck.frames[0]);
                let picture = if pictures > 0 {
                    (past / piece.pace) as usize % pictures
                } else {
                    0
                };
                let mut alpha = piece.alpha(speck, frame);
                if piece.adds
                    && piece
                        .pictures
                        .get(picture)
                        .is_some_and(|t| t.as_ref().is_some_and(|t| t.opaque))
                {
                    alpha *= alpha;
                }
                let (at, up) = run.at(piece, speck, rate);
                let mut place = Matrix::moved(at);
                if piece.kind == PICTURE {
                    place = place.times(&camera(up));
                }
                let turn = between(piece.turn[0], piece.turn[1], rate).map(f32::to_radians);
                let turn = Matrix::turned_z(turn[2])
                    .times(&Matrix::turned_x(-turn[0]))
                    .times(&Matrix::turned_y(-turn[1]));
                let [dx, dy] = piece.offset;
                let place = place
                    .times(&turn)
                    .times(&Matrix::sized(piece.scale(past, rate)))
                    .times(&Matrix::moved([-dx, -dy, 0.]));
                out.push(Shown {
                    piece: n,
                    picture,
                    place,
                    alpha,
                });
            }
        }
        out
    }
}
impl Run {
    fn on_way(&self, piece: &Piece, speck: &Speck, rate: f32) -> ([f32; 3], [f32; 3]) {
        let [begin, end] = [0, 1].map(|i| add(self.places[i], speck.offset[i]));
        let mut at = match piece.curve {
            0. => end,
            c if c > 0. => between(begin, end, rate.powf(c)),
            c => between(begin, end, 1. - (1. - rate).powf(-c)),
        };
        let circle = |axis: usize| {
            let ([a, b], [near, far]) = (piece.circle[axis], piece.circle_far[axis]);
            (a != 0. || b != 0.).then(|| {
                let (s, c) = (a + (b - a) * rate).to_radians().sin_cos();
                let far = near + (far - near) * rate;
                (far * s, far * c)
            })
        };
        if let Some((s, c)) = circle(0) {
            at = add(at, [0., s, -c]);
        }
        if let Some((s, c)) = circle(1) {
            at = add(at, [s, 0., -c]);
        }
        if let Some((s, c)) = circle(2) {
            at = add(at, [c, s, 0.]);
        }
        (
            add(at, scaled(piece.bend, 4.9 * rate * (1. - rate))),
            sub(end, begin),
        )
    }
    /// Where a speck is and which way is up for it.
    fn at(&self, piece: &Piece, speck: &Speck, rate: f32) -> ([f32; 3], [f32; 3]) {
        const UP: [f32; 3] = [0., 1., 0.];
        const RIGHT: [f32; 3] = [1., 0., 0.];
        match piece.moves {
            STAYS => (add(self.places[0], speck.offset[0]), UP),
            SPREADS => {
                let [from, to] = piece.frames;
                let born = if to != from {
                    ((speck.frames[0] - from) / (to - from)).clamp(0., 1.)
                } else {
                    0.
                };
                let (mut begin, _) = self.on_way(piece, speck, born);
                let mut way = if piece.flat {
                    spun(
                        self.way,
                        if speck.round < PI {
                            -speck.roll
                        } else {
                            speck.roll
                        },
                        self.aside,
                    )
                } else {
                    spun(
                        spun(self.way, speck.roll, self.aside),
                        speck.round,
                        self.way,
                    )
                };
                let mut end = begin;
                let far = scaled(way, piece.child_length);
                if piece.child_back {
                    begin = add(begin, far);
                    way = way.map(|n| -n);
                } else {
                    end = add(end, far);
                }
                let up = match piece.up {
                    1 => self.way,
                    2 if piece.child_length != 0. => way,
                    2 => RIGHT,
                    _ => UP,
                };
                let up = if piece.flat {
                    [
                        way[1] * up[0] + way[0] * up[1],
                        -way[0] * up[0] + way[1] * up[1],
                        up[2],
                    ]
                } else {
                    up
                };
                (between(begin, end, rate), up)
            }
            _ => {
                let (at, way) = self.on_way(piece, speck, rate);
                let up = if piece.up != 1 {
                    UP
                } else if way == [0.; 3] {
                    RIGHT
                } else {
                    unit(way)
                };
                (at, up)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_flies_to_a_target() {
        let text = "オブジェクト \"a\" = { 種類 = ビルボード 位置 = 絶対位置( 1 , 0 , 0 ) + なし , ターゲット[ 1 , 0 , 2 , 3 ] 移動カーブ = 1 \
            フレーム = 10 , 20 個数 = 1 サイズ = 2 , 4 アルファフェードインフレーム = 5 }\n\
            オブジェクト \"b\" = { 種類 = カメラ振動 フレーム = 0 , 100 }";
        let mut recipe = Recipe::parse(text, CodePage::default()).unwrap();
        assert_eq!(recipe.frames(), [0., 100.]);
        assert_eq!(
            recipe.pieces[0].places[1],
            [Unit::Target {
                target: 1,
                offset: [0., 2., -3.]
            }]
        );
        recipe.pieces[0].pictures.push(None);
        let mut effect = Effect::new(Arc::new(recipe), 1);
        let shaken = effect.update(12., |unit| match unit {
            Unit::Fixed(at) => *at,
            Unit::Target { offset, .. } => add(*offset, [11., 0., 0.]),
            _ => [0.; 3],
        });
        assert!(shaken.is_some_and(|[up, side]| up.abs() > 1. && side.abs() > 1.));
        let shown = effect.shown(12., |_| Matrix::ONE);
        assert_eq!(shown.len(), 1);
        let at = shown[0].place.point([0.; 3]);
        assert!(
            (at[0] - 3.).abs() < 1e-4 && (at[1] - 0.4).abs() < 1e-4 && (at[2] + 0.6).abs() < 1e-4,
            "{at:?}"
        );
        let side = sub(shown[0].place.point([1., 0., 0.]), at);
        assert!((side[0] - 2.4).abs() < 1e-4 && (shown[0].alpha - 0.4).abs() < 1e-6);
        assert!(effect.shown(20., |_| Matrix::ONE).is_empty());
    }
    #[test]
    fn many_spread_from_one_place() {
        let text = "オブジェクト \"a\" = { 種類 = ポリゴンオブジェクト 移動タイプ = 放射 位置 = なし , 絶対位置( 0 , 1 , 0 ) \
            フレーム = 0 , 10 個数 = 8 子フレーム = 4 子距離 = 3 子傾き = 0 子傾き２ = 0 子生成終了フレーム = 0 サイズ = 1 }";
        let mut recipe = Recipe::parse(text, CodePage::default()).unwrap();
        recipe.pieces[0].model = Some(Arc::new(Model::nothing()));
        let mut effect = Effect::new(Arc::new(recipe), 7);
        effect.update(0., |unit| {
            if let Unit::Fixed(at) = unit {
                *at
            } else {
                [0.; 3]
            }
        });
        let from = effect.shown(0., |_| Matrix::ONE);
        let to = effect.shown(3.999, |_| Matrix::ONE);
        assert_eq!((from.len(), to.len()), (8, 8));
        // A slope of 0 goes at a right angle to the way.
        for (from, to) in from.iter().zip(&to) {
            let way = sub(to.place.point([0.; 3]), from.place.point([0.; 3]));
            assert!(
                (dot(way, way).sqrt() - 3.).abs() < 0.01 && way[1].abs() < 1e-3,
                "{way:?}"
            );
        }
    }
}
