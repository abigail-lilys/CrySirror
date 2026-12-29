//! Effects of the later 3D games (.3de): pictures or models that stream from a
//! moving source, and flights of the camera.
use super::super::solid::{Matrix, Texture, add, cross, dot, scaled, sub, unit};
use super::{
    effect::{Shown, between},
    model::Model,
    script::{Chance, Fields, Script},
};
use std::{f32::consts::TAU, sync::Arc};

pub(super) const PICTURE: usize = 0;
pub(super) const POLYGON: usize = 1;
const CAMERA: usize = 2;

/// How the numbers go on from one frame of a list to the next.
#[derive(Clone, Debug, PartialEq)]
struct Key<const N: usize> {
    frame: f32,
    values: [f32; N],
    jumps: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct Keys<const N: usize>(Vec<Key<N>>);
impl<const N: usize> Keys<N> {
    fn new(fields: &Fields, key: &str) -> Self {
        let mut keys = Vec::new();
        for (n, word) in fields.groups(key) {
            let Some((frame, rest)) = n.split_first() else {
                continue;
            };
            let values = std::array::from_fn(|i| rest.get(i).copied().unwrap_or(0.));
            keys.push(Key {
                frame: *frame,
                values,
                jumps: word == "なし",
            });
        }
        Self(keys)
    }
    fn at(&self, frame: f32) -> Option<[f32; N]> {
        let next = self.0.partition_point(|k| k.frame <= frame);
        let from = self.0.get(next.saturating_sub(1))?;
        Some(match self.0.get(next).filter(|_| next > 0 && !from.jumps) {
            Some(to) => between(
                from.values,
                to.values,
                (frame - from.frame) / (to.frame - from.frame),
            ),
            None => from.values,
        })
    }
    /// Along a curve through every third place, which the others pull.
    fn curved(&self, frame: f32) -> Option<[f32; N]> {
        let keys = &self.0;
        let (first, last) = (keys.first()?, keys.last()?);
        if frame <= first.frame || frame >= last.frame {
            return Some(if frame <= first.frame {
                first.values
            } else {
                last.values
            });
        }
        let mut k = 0;
        while k + 1 < keys.len() {
            if keys[k].jumps {
                if frame < keys[k + 1].frame {
                    return Some(keys[k].values);
                }
                k += 1;
                continue;
            }
            let end = (k + 3).min(keys.len() - 1);
            if frame < keys[end].frame || end == keys.len() - 1 {
                let rate = (frame - keys[k].frame) / (keys[end].frame - keys[k].frame);
                let mut points = keys[k..=end].iter().map(|p| p.values).collect::<Vec<_>>();
                while points.len() > 1 {
                    points = points
                        .windows(2)
                        .map(|p| between(p[0], p[1], rate))
                        .collect();
                }
                return points.pop();
            }
            k = end;
        }
        Some(last.values)
    }
}
/// A number and how much chance changes it.
type Range = [f32; 2];
fn some(chance: &mut Chance, [base, spread]: Range) -> f32 {
    base + (chance.next() - 0.5) * spread
}

#[derive(Debug)]
pub(super) struct Piece {
    pub(super) kind: usize,
    pub(super) adds: bool,
    pub(super) picture_name: Option<String>,
    pub(super) model_name: Option<String>,
    pub(super) picture: Option<Arc<Texture>>,
    pub(super) model: Option<Arc<Model>>,
    curved: bool,
    spawn: usize,
    spawn_far: f32,
    count: usize,
    link: usize,
    pose: usize,
    goes: usize,
    way: [f32; 3],
    cone: f32,
    size: [[Range; 3]; 2],
    offset: [Range; 2],
    speed: Range,
    gain: Range,
    far: Range,
    curve: Range,
    falls: bool,
    mass: f32,
    drag: f32,
    turn: [[Range; 3]; 2],
    life: f32,
    seed: u32,
    fade: [Range; 2],
    /// x, y, z, and how far and at what angle things begin.
    path: Keys<5>,
    sizes: [Keys<1>; 3],
    alpha: Keys<1>,
    turns: Keys<3>,
    multiplied: Keys<3>,
    added: Keys<3>,
}
impl Piece {
    fn new(f: &Fields) -> Self {
        let n = |key: &str| f.number(key, 0.);
        let range = |key: String| f.pair(&key, false);
        let axes = ["Ｘ", "Ｙ", "Ｚ"];
        let turn = |when: usize| {
            axes.map(|axis| {
                let both = f.numbers(&format!("{axis}軸自転角度"));
                match both.get(when) {
                    Some(angle) => [*angle, 0.],
                    None => range(format!("{}{axis}回転角度", ["開始", "終了"][when])),
                }
            })
        };
        let size = |when: &str| ["", "Ｘ", "Ｙ"].map(|axis| range(format!("{when}{axis}サイズ")));
        let way = f.numbers("方向");
        let mut path = Keys::new(f, "位置リスト");
        path.0
            .iter_mut()
            .for_each(|k: &mut Key<5>| k.values[2] = -k.values[2]);
        let name = |key: &str| f.quoted(key).into_iter().next();
        let ways = [
            "ランダム",
            "指定方向",
            "エミッタ方向",
            "エミッタ逆方向",
            "エミッタ座標系",
            "任意平面",
            "生成方向",
        ];
        let poses = [
            "なし",
            "カメラ",
            "移動方向",
            "移動＆飛行方向",
            "飛行＆エミッタ移動方向",
        ];
        Self {
            kind: f.choice(
                "種類",
                &["ビルボード", "ポリゴンオブジェクト", "カメラ"],
                PICTURE,
            ),
            adds: f.choice("ブレンドタイプ", &["標準", "加算"], 0) == 1,
            picture_name: name("テクスチャ"),
            model_name: name("ポリゴン"),
            picture: None,
            model: None,
            curved: f.choice("移動タイプ", &["直線", "ベジェ"], 0) == 1,
            spawn: f.choice("生成位置タイプ", &["標準", "球", "水平面"], 0),
            spawn_far: n("生成距離"),
            count: n("個数").clamp(0., 65536.) as usize,
            link: n("エミッタ連動タイプ").clamp(0., 3.) as usize,
            pose: f.choice("姿勢タイプ", &poses, 0),
            goes: f.choice("方向タイプ", &ways, 0),
            way: [0, 1, 2]
                .map(|i| way.get(i).copied().unwrap_or(0.) * if i == 2 { -1. } else { 1. }),
            cone: n("方向角度"),
            size: ["開始", "終了"].map(size),
            offset: ["オフセットＸ", "オフセットＹ"].map(|k| range(k.into())),
            speed: range("速度".into()),
            gain: range("加速度".into()),
            far: range("移動距離".into()),
            curve: range("移動カーブ".into()),
            falls: n("自由落下") != 0.,
            mass: n("質量"),
            drag: n("空気抵抗係数"),
            turn: [0, 1].map(turn),
            life: n("子フレーム"),
            seed: f.word("乱数の種").parse().unwrap_or(0),
            fade: [
                "アルファフェードインフレーム",
                "アルファフェードアウトフレーム",
            ]
            .map(|k| range(k.into())),
            sizes: ["サイズリスト", "Ｘサイズリスト", "Ｙサイズリスト"].map(|k| Keys::new(f, k)),
            alpha: Keys::new(f, "アルファリスト"),
            turns: Keys::new(f, "回転リスト"),
            multiplied: Keys::new(f, "乗算カラーリスト"),
            added: Keys::new(f, "加算カラーリスト"),
            path,
        }
    }
    /// Where the source is at a frame.
    fn source(&self, frame: f32) -> [f32; 3] {
        let at = if self.curved {
            self.path.curved(frame)
        } else {
            self.path.at(frame)
        };
        at.map_or([0.; 3], |[x, y, z, ..]| [x, y, z])
    }
}
/// The turn that three angles in degrees make, first round z.
fn turned([x, y, z]: [f32; 3]) -> [Matrix; 3] {
    [
        Matrix::turned_x(-x.to_radians()),
        Matrix::turned_y(-y.to_radians()),
        Matrix::turned_z(z.to_radians()),
    ]
}
fn source_turn(angles: [f32; 3]) -> Matrix {
    let [x, y, z] = turned(angles);
    z.times(&x).times(&y)
}

/// An effect as it is written.
#[derive(Debug)]
pub(super) struct Recipe {
    pub(super) pieces: Vec<Piece>,
    pub(super) frames: [f32; 2],
}
impl Recipe {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let script = Script::parse(text)?;
        let from = script.outside.number("ループ開始フレーム", -1.).max(0.);
        let to = script.outside.number("ループ終了フレーム", -1.);
        Some(Self {
            pieces: script.objects.iter().map(Piece::new).collect(),
            frames: [from, if to >= 0. { to } else { from }],
        })
    }
}
#[derive(Clone, Debug)]
struct Speck {
    frames: [f32; 2],
    born: [f32; 3],
    offset: [f32; 3],
    way: [f32; 3],
    /// Where the source went when this began.
    source_way: [f32; 3],
    speed: f32,
    gain: f32,
    far: f32,
    curve: f32,
    size: [[f32; 3]; 2],
    shift: [f32; 2],
    turn: [[f32; 3]; 2],
    fade: [f32; 2],
}
fn any_way(chance: &mut Chance) -> [f32; 3] {
    let z = chance.around();
    let (s, c) = (chance.next() * TAU).sin_cos();
    let r = (1. - z * z).max(0.).sqrt();
    [r * c, r * s, z]
}
/// Another way that differs from this one by at most so many degrees.
fn in_cone(chance: &mut Chance, way: [f32; 3], degrees: f32) -> [f32; 3] {
    let least = degrees.to_radians().cos();
    let mut tries = (0..100).map(|_| any_way(chance));
    if degrees > 0. {
        tries.find(|w| dot(way, *w) >= least).unwrap_or(way)
    } else {
        way
    }
}
impl Speck {
    fn new(piece: &Piece, chance: &mut Chance, index: usize) -> Self {
        const UP: [f32; 3] = [0., 1., 0.];
        let ends = [piece.path.0.first(), piece.path.0.last()].map(|k| k.map_or(0., |k| k.frame));
        let rate = if piece.count > 1 {
            index as f32 / (piece.count - 1) as f32
        } else {
            0.
        };
        let begin = ends[0] + rate * (ends[1] - ends[0]);
        let shift = piece.offset.map(|r| some(chance, r));
        let [.., radius, angle] = piece.path.at(begin).unwrap_or_default();
        let (s, c) = angle.to_radians().sin_cos();
        let mut offset = [radius * c, 0., radius * s];
        if piece.spawn_far != 0. && piece.spawn != 0 {
            let level = piece.spawn == 2;
            let mut found = [1., 0., 0.];
            for _ in 0..100 {
                let at = if level {
                    [chance.around(), 0., chance.around()]
                } else {
                    [(); 3].map(|()| chance.around())
                };
                if dot(at, at) <= 1. {
                    found = at;
                    break;
                }
            }
            offset = add(offset, scaled(found, piece.spawn_far));
        }
        let source_way = unit(sub(piece.source(begin + 0.1), piece.source(begin - 0.1)));
        let way = match piece.goes {
            1 => {
                let way = if piece.way == [0.; 3] {
                    UP
                } else {
                    unit(piece.way)
                };
                in_cone(chance, way, piece.cone)
            }
            2 => in_cone(chance, source_way, piece.cone),
            3 => in_cone(chance, source_way.map(|n| -n), piece.cone),
            4 => source_turn(piece.turns.at(begin).unwrap_or_default()).way(unit(piece.way)),
            5 if piece.way != [0.; 3] => unit(cross(piece.way, any_way(chance))),
            6 => unit(offset),
            _ => any_way(chance),
        };
        let speed = some(chance, piece.speed);
        let gain = some(chance, piece.gain);
        let far = some(chance, piece.far);
        let curve = some(chance, piece.curve);
        let mut size = [[0.; 3]; 2];
        for axis in 0..3 {
            for end in 0..2 {
                size[end][axis] = some(chance, piece.size[end][axis]);
            }
        }
        let turn = piece.turn.map(|t| t.map(|r| some(chance, r)));
        let fade = piece.fade.map(|r| some(chance, r));
        let born = add(piece.source(begin), offset);
        Self {
            frames: [begin, begin + piece.life],
            born,
            offset,
            way,
            source_way,
            speed,
            gain,
            far,
            curve,
            size,
            shift,
            turn,
            fade,
        }
    }
    fn alpha(&self, frame: f32) -> f32 {
        let (past, left) = (frame - self.frames[0], self.frames[1] - frame);
        let [first, last] = self.fade;
        if first > 0. && past < first {
            (past / first).clamp(0., 1.)
        } else if last > 0. && left < last {
            (left / last).clamp(0., 1.)
        } else {
            1.
        }
    }
    fn at(&self, piece: &Piece, source: &Source, frame: f32) -> [f32; 3] {
        let past = frame - self.frames[0];
        let time = past * 0.03;
        let moving = if self.gain < 0. {
            time.min(-self.speed / self.gain)
        } else {
            time
        };
        let mut far = self.speed * moving + 0.5 * self.gain * moving * moving;
        if self.far != 0. {
            let rate = (past / (self.frames[1] - self.frames[0])).min(1.);
            far += self.far
                * match self.curve {
                    c if c > 1. => rate.powf(c),
                    c if c < -1. => 1. - (1. - rate).powf(-c),
                    _ => rate,
                };
        }
        let mut moved = scaled(self.way, far);
        if piece.falls {
            const G: f32 = 9.80665;
            moved[1] -= if piece.mass != 0. && piece.drag != 0. {
                let slow = piece.mass / piece.drag;
                (time - (1. - (-time / slow).exp()) * slow) * slow * G
            } else {
                time * time * G * 0.5
            };
        }
        let turned = |at| source_turn(source.turn).way(at);
        match piece.link {
            1 => add(add(source.at, self.offset), moved),
            2 => add(turned(add(self.offset, moved)), sub(self.born, self.offset)),
            3 => add(turned(add(self.offset, moved)), source.at),
            _ => add(self.born, moved),
        }
    }
    fn scale(&self, source: &Source, rate: f32, whole: f32) -> [f32; 3] {
        let [all, x, y] = between(self.size[0], self.size[1], rate);
        let all = all * source.size[0] * whole;
        [all * x * source.size[1], all * y * source.size[2], all]
    }
}
/// The source of an object at this moment.
#[derive(Clone, Debug)]
pub(super) struct Source {
    at: [f32; 3],
    size: [f32; 3],
    turn: [f32; 3],
    alpha: f32,
    pub(super) multiplied: [f32; 3],
    pub(super) added: [f32; 3],
}
/// The camera of an effect: where it is and its angles up, to the side and round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Flight {
    pub(super) at: [f32; 3],
    pub(super) turn: [f32; 3],
}
/// What the pictures of an effect are placed by.
pub(super) struct Stage {
    pub(super) place: Matrix,
    /// The turn alone.
    pub(super) turn: Matrix,
    pub(super) size: f32,
    /// To the right, up and towards the viewer.
    pub(super) camera: [[f32; 3]; 3],
    pub(super) eye: [f32; 3],
}
#[derive(Clone, Debug)]
pub(super) struct Burst {
    pub(super) recipe: Arc<Recipe>,
    specks: Arc<Vec<Vec<Speck>>>,
    pub(super) sources: Vec<Source>,
}
fn basis(right: [f32; 3], up: [f32; 3], back: [f32; 3]) -> Option<[[f32; 3]; 3]> {
    let axes = [unit(right), up, back];
    (right != [0.; 3] && up != [0.; 3] && back != [0.; 3]).then_some(axes)
}
impl Burst {
    pub(super) fn new(recipe: Arc<Recipe>) -> Self {
        let specks = recipe.pieces.iter().map(|piece| {
            let mut chance = Chance(piece.seed);
            let count = if piece.kind == CAMERA { 0 } else { piece.count };
            (0..count)
                .map(|i| Speck::new(piece, &mut chance, i))
                .collect()
        });
        let specks = Arc::new(specks.collect());
        let mut out = Self {
            recipe,
            specks,
            sources: Vec::new(),
        };
        out.update(0.);
        out
    }
    pub(super) fn update(&mut self, frame: f32) {
        let one = |keys: &Keys<1>| keys.at(frame).map_or(1., |[n]| n);
        self.sources = self
            .recipe
            .pieces
            .iter()
            .map(|p| Source {
                at: p.source(frame),
                size: [0, 1, 2].map(|i| one(&p.sizes[i])),
                turn: p.turns.at(frame).unwrap_or_default(),
                alpha: one(&p.alpha),
                multiplied: p.multiplied.at(frame).unwrap_or([1.; 3]),
                added: p.added.at(frame).unwrap_or_default(),
            })
            .collect();
    }
    /// The camera that has its turn at a frame.
    pub(super) fn flight(&self, frame: f32) -> Option<Flight> {
        let mut best: Option<([f32; 2], usize)> = None;
        for (n, piece) in self
            .recipe
            .pieces
            .iter()
            .enumerate()
            .filter(|(_, p)| p.kind == CAMERA)
        {
            let (Some(first), Some(last)) = (piece.path.0.first(), piece.path.0.last()) else {
                continue;
            };
            if first.frame > frame {
                continue;
            }
            if frame < last.frame {
                best = Some(([0.; 2], n));
                break;
            }
            let key = [last.frame, first.frame];
            if best.is_none_or(|(old, _)| key > old) {
                best = Some((key, n));
            }
        }
        best.map(|(_, n)| Flight {
            at: self.sources[n].at,
            turn: self.sources[n].turn,
        })
    }
    /// How far away each object is, by its number.
    pub(super) fn far(&self, stage: &Stage) -> Vec<f32> {
        self.sources
            .iter()
            .map(|s| sub(stage.place.point(s.at), stage.eye))
            .map(|d| dot(d, d))
            .collect()
    }
    /// What one object shows at this moment.
    pub(super) fn shown(&self, n: usize, frame: f32, stage: &Stage) -> Vec<Shown> {
        let (piece, source) = (&self.recipe.pieces[n], &self.sources[n]);
        let ready = match piece.kind {
            PICTURE => piece.picture.is_some(),
            POLYGON => piece.model.is_some(),
            _ => false,
        };
        let alive = self.specks[n]
            .iter()
            .filter(|s| ready && s.frames[0] <= frame && frame < s.frames[1]);
        alive
            .map(|speck| {
                let rate = (frame - speck.frames[0]) / (speck.frames[1] - speck.frames[0]);
                let [x, y, z] = turned(between(speck.turn[0], speck.turn[1], rate));
                let own = y
                    .times(&x)
                    .times(&z)
                    .times(&Matrix::sized(speck.scale(source, rate, stage.size)));
                let local = speck.at(piece, source, frame);
                let at = stage.place.point(local);
                let place = if piece.kind == PICTURE {
                    let turn = match self.picture_pose(piece, speck, stage) {
                        Some(axes) => Matrix::axes(axes, [0.; 3]),
                        None if piece.pose == 0 => stage.turn,
                        None => Matrix::axes(stage.camera, [0.; 3]),
                    };
                    let [dx, dy] = speck.shift;
                    Matrix::moved(at)
                        .times(&turn)
                        .times(&own)
                        .times(&Matrix::moved([-dx, -dy, 0.]))
                } else {
                    match self.model_pose(piece, speck, at, stage) {
                        Some(axes) => Matrix::axes(axes, at).times(&own),
                        None => stage.place.times(&Matrix::moved(local)).times(&own),
                    }
                };
                Shown {
                    piece: n,
                    picture: 0,
                    place,
                    alpha: source.alpha * speck.alpha(frame),
                }
            })
            .collect()
    }
    fn picture_pose(&self, piece: &Piece, speck: &Speck, stage: &Stage) -> Option<[[f32; 3]; 3]> {
        let way = unit(stage.place.way(unit(speck.way)));
        if way == [0.; 3] {
            return None;
        }
        let (right, up) = match piece.pose {
            2 => {
                let front = stage.camera[2];
                let right = unit(cross(front, way));
                (right, unit(cross(right, front)))
            }
            3 => (unit(cross(unit(piece.way), way)), way),
            4 => (unit(cross(speck.source_way, way)), way),
            _ => return None,
        };
        basis(right, up, cross(right, up))
    }
    fn model_pose(
        &self,
        piece: &Piece,
        speck: &Speck,
        at: [f32; 3],
        stage: &Stage,
    ) -> Option<[[f32; 3]; 3]> {
        match piece.pose {
            1..=3 => {
                let front = unit(sub(at, stage.eye));
                let right = unit(cross(stage.camera[1], front));
                basis(right, cross(front, right), front)
            }
            4 => {
                let up = unit(stage.place.way(unit(speck.way)));
                let front = unit(cross(speck.source_way, up));
                basis(unit(cross(up, front)), up, front)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage() -> Stage {
        Stage {
            place: Matrix::moved([10., 0., 0.]),
            turn: Matrix::ONE,
            size: 1.,
            camera: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            eye: [0., 0., 9.],
        }
    }
    #[test]
    fn things_stream_from_a_moving_source() {
        let text = "ループ開始フレーム = 0\nループ終了フレーム = 40\nオブジェクト \"a\" = {\n種類 = ビルボード\nテクスチャ = \"t\"\n個数 = 3\n\
            方向タイプ = 指定方向\n方向 = 0, 0, 1\n移動距離 = 4, 0\n子フレーム = 10\n開始サイズ = 1, 0\n終了サイズ = 3, 0\n\
            開始Ｘサイズ = 1\n終了Ｘサイズ = 1\n開始Ｙサイズ = 2\n終了Ｙサイズ = 2\n姿勢タイプ = カメラ\nアルファフェードアウトフレーム = 5\n\
            位置リスト = { 0, 0, 0, 0, 線形 }, { 20, 2, 0, 0, なし }\nアルファリスト = { 0, 1.0, 線形 }, { 20, 0.5, なし }\n}\n\
            オブジェクト \"c\" = { 種類 = カメラ 位置リスト = { 5, 1, 2, 3, なし }, { 30, 4, 5, 6, なし } 回転リスト = { 0, 7, 8, 9, 線形 } }";
        let mut recipe = Recipe::parse(text).unwrap();
        assert_eq!(
            (recipe.frames, recipe.pieces[0].picture_name.as_deref()),
            ([0., 40.], Some("t"))
        );
        recipe.pieces[0].picture = Some(Arc::new(Texture::plain(
            super::super::super::Canvas::new([1, 1], [255; 4]).unwrap(),
        )));
        let mut burst = Burst::new(Arc::new(recipe));
        assert_eq!(burst.flight(4.), None);
        burst.update(15.);
        assert_eq!(
            burst.flight(15.),
            Some(Flight {
                at: [1., 2., -3.],
                turn: [7., 8., 9.]
            })
        );
        // The second begins at frame 10 and has done half of its way; the first is gone.
        let shown = burst.shown(0, 15., &stage());
        assert_eq!(shown.len(), 1);
        let near = |a: [f32; 3], b: [f32; 3]| sub(a, b).iter().all(|n| n.abs() < 1e-4);
        assert!(near(shown[0].place.point([0.; 3]), [11., 0., -2.]));
        assert!(near(shown[0].place.point([1., 1., 0.]), [13., 4., -2.]));
        assert!((shown[0].alpha - 0.625).abs() < 1e-5);
        burst.update(17.5);
        assert_eq!(burst.shown(0, 17.5, &stage())[0].alpha, 0.28125);
        assert!(burst.shown(1, 15., &stage()).is_empty());
    }
    #[test]
    fn curves_and_falling() {
        let text = "オブジェクト \"a\" = { 種類 = ビルボード 移動タイプ = ベジェ 個数 = 1 子フレーム = 1000 自由落下 = 1 方向タイプ = 生成方向 \
            位置リスト = { 0, 0, 0, 0, 線形 }, { 10, 0, 6, 0, 線形 }, { 20, 6, 6, 0, 線形 }, { 30, 6, 0, 0, 線形 } }";
        let burst = Burst::new(Arc::new(Recipe::parse(text).unwrap()));
        let piece = &burst.recipe.pieces[0];
        assert_eq!(piece.source(15.), [3., 4.5, 0.]);
        let speck = &burst.specks[0][0];
        let at = speck.at(piece, &burst.sources[0], 100.);
        assert!((at[1] + 9.80665 * 4.5).abs() < 1e-3, "{at:?}");
    }
}
