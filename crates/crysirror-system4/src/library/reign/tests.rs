//! Scenes of made-up models: what is seen, touched, moved and saved.
use super::super::tests::{
    Arg::{self, Float, Int, Ref, Row, Text},
    Bench, Done, picture,
};
use super::{super::aar::tests::archive, *};

const OWNER: crysirror_core::state::ClientId = crysirror_core::state::ClientId(1);
/// One metre in the inches of the files.
const METRE: f32 = 1. / 0.0254;

/// Writes the files of models.
#[derive(Default)]
struct Out(Vec<u8>);
impl Out {
    fn int(mut self, n: i32) -> Self {
        self.0.extend(n.to_le_bytes());
        self
    }
    fn floats(mut self, all: &[f32]) -> Self {
        all.iter().for_each(|n| self.0.extend(n.to_le_bytes()));
        self
    }
    fn text(mut self, text: &str) -> Self {
        self.0.extend(text.bytes().chain([0]));
        self
    }
    /// A place in metres, as the script gives it.
    fn place(self, at: [f32; 3]) -> Self {
        self.floats(&at.map(|n| n * METRE))
    }
}
/// A mesh of version 1 with squares, each of four corners against the clock.
fn mesh(
    out: Out,
    name: &str,
    squares: &[[[f32; 3]; 4]],
    normal: [f32; 3],
    bone: Option<i32>,
) -> Out {
    let mut out = out.int(0).text(name).int(0).int(4 * squares.len() as i32);
    for at in squares.iter().flatten() {
        out = out.place(*at).int(bone.iter().count() as i32);
        if let Some(bone) = bone {
            out = out.int(bone).floats(&[1.]);
        }
    }
    out = out.int(4).floats(&[0., 1., 1., 1., 1., 0., 0., 0.]).int(0);
    out = out
        .int(1)
        .floats(&[1., 1., 1.])
        .int(2 * squares.len() as i32);
    for square in 0..squares.len() as i32 {
        for corners in [[0, 1, 2], [0, 2, 3]] {
            for n in corners
                .map(|n| n + 4 * square)
                .into_iter()
                .chain(corners)
                .chain([0; 3])
            {
                out = out.int(n);
            }
            out = out.floats(&normal).floats(&normal).floats(&normal).int(0);
        }
    }
    out.int(0).int(0)
}
fn head(version: i32) -> Out {
    // One material with one picture.
    let out = Out(b"POL\0".to_vec()).int(version).int(1);
    out.text("skin").int(1).text("skin.png").int(1).int(0)
}
/// A square two metres wide that looks at the viewer.
const PLATE: [[f32; 3]; 4] = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
const TO_US: [f32; 3] = [0., 0., -1.];
fn flat(x: [f32; 2], z: [f32; 2], y: f32) -> [[f32; 3]; 4] {
    [
        [x[0], y, z[0]],
        [x[1], y, z[0]],
        [x[1], y, z[1]],
        [x[0], y, z[1]],
    ]
}
pub(in crate::library) fn plate() -> Vec<u8> {
    mesh(head(1).int(1), "front", &[PLATE], TO_US, None)
        .int(0)
        .0
}
/// A floor like an L; its squares touch side by side.
fn floor() -> Vec<u8> {
    let squares = [
        flat([0., 1.], [0., 3.], 0.),
        flat([0., 1.], [3., 4.], 0.),
        flat([1., 4.], [3., 4.], 0.),
    ];
    mesh(head(1).int(1), "collision", &squares, [0., 1., 0.], None)
        .int(0)
        .0
}
/// A plate on the second of two bones.
fn puppet() -> Vec<u8> {
    let out = mesh(head(1).int(1), "front", &[PLATE], TO_US, Some(8)).int(2);
    let still = [1., 0., 0., 0.];
    out.text("arm")
        .int(8)
        .int(3)
        .place([0.; 3])
        .floats(&still)
        .text("root")
        .int(3)
        .int(-1)
        .place([0.; 3])
        .floats(&still)
        .0
}
/// The arm goes to the right, one metre in each frame.
fn motion() -> Vec<u8> {
    let mut out = Out(b"MOT\0".to_vec()).int(0).int(4).int(2);
    for (name, id, parent) in [("arm", 8, 3), ("root", 3, -1)] {
        out = out.text(name).int(id).int(parent);
        for frame in 0..4 {
            let x = if id == 8 { frame as f32 } else { 0. };
            out = out
                .place([x, 0., 0.])
                .floats(&[1., 0., 0., 0.])
                .floats(&[0.; 4]);
        }
    }
    out.0
}
/// A picture that flies to an actor, and one that a camera follows.
const EFFECTS: [&str; 2] = [
    "オブジェクト \"a\" = { 種類 = ビルボード 位置 = 絶対位置( 0 , 0 , 5 ) , ターゲット[ 1 , 0 , 0 , 0 ] 移動カーブ = 1 フレーム = 0 , 20 個数 = 1 \
     サイズ = 2 , 2 サイズ2 = 1 , 0.5 テクスチャ = \"spark\" }",
    "ループ開始フレーム = 0\nループ終了フレーム = 20\nオブジェクト \"a\" = { 種類 = ビルボード テクスチャ = \"spark\" 個数 = 1 子フレーム = 1000 \
     開始サイズ = 1, 0 終了サイズ = 1, 0 開始Ｘサイズ = 1 終了Ｘサイズ = 1 開始Ｙサイズ = 1 終了Ｙサイズ = 1 姿勢タイプ = カメラ \
     位置リスト = { 0, 0, 0, 0, 線形 }, { 20, 4, 0, 0, なし } }",
];
struct Stage {
    bench: Bench,
    library: &'static str,
    scene: i32,
}
impl Stage {
    fn new(library: &'static str) -> Self {
        let mut bench = Bench::new();
        let (red, green) = (
            picture([2, 2], [200, 0, 0, 255]),
            picture([2, 2], [0, 200, 0, 255]),
        );
        let (plate, floor, puppet, motion) = (plate(), floor(), puppet(), motion());
        let page = crate::code_page::CodePage::default();
        let effects = EFFECTS.map(|text| page.encode(text).unwrap());
        let files: [(&str, &[u8]); 14] = [
            ("old\\old.pae", &effects[0]),
            ("old\\spark.bmp", &green),
            ("new\\new.3de", &effects[1]),
            ("new\\spark.png", &green),
            ("man\\man.opr", b"Mesh = \"front\"\nEdge = 0\n"),
            ("room\\room.POL", &plate),
            ("room\\skin.png", &red),
            ("floor\\floor.POL", &floor),
            ("floor\\skin.png", &red),
            ("man\\man.POL", &puppet),
            ("man\\skin.png", &green),
            ("man\\walk.MOT", &motion),
            ("card\\card.png", &green),
            ("card\\card[1].png", &red),
        ];
        bench.file(
            if library == "SealEngine" {
                "Data/3DData.red"
            } else {
                "Data/ReignData.red"
            },
            &archive(&files),
        );
        let sprites = bench
            .bridge
            .sact
            .as_mut()
            .unwrap()
            .sprites
            .as_mut()
            .unwrap();
        sprites
            .create(OWNER, 20, [40, 30], [0, 0, 0, 255], &mut bench.host)
            .unwrap();
        let mut stage = Self {
            bench,
            library,
            scene: 0,
        };
        stage.scene = stage
            .bench
            .call(library, "CreatePlugin", 10, &[])
            .unwrap()
            .value
            .unwrap();
        assert!(stage.yes("BindPlugin", vec![Int(20)]));
        assert!(stage.yes(
            "SetProjection",
            vec![Float(40.), Float(30.), Float(0.1), Float(100.), Float(60.)]
        ));
        assert!(stage.yes("SetCameraPos", vec![Float(0.), Float(0.), Float(0.)]));
        stage
    }
    fn call(&mut self, name: &str, more: Vec<Arg<'_>>) -> Done {
        let arguments = std::iter::once(Int(self.scene))
            .chain(more)
            .collect::<Vec<_>>();
        self.bench
            .call(self.library, name, 10, &arguments)
            .unwrap_or_else(|e| panic!("{name}: {e:#}"))
    }
    fn yes(&mut self, name: &str, more: Vec<Arg<'_>>) -> bool {
        self.call(name, more).value == Some(1)
    }
    fn real(&mut self, name: &str, more: Vec<Arg<'_>>) -> f32 {
        let arguments = std::iter::once(Int(self.scene))
            .chain(more)
            .collect::<Vec<_>>();
        f32::from_bits(
            self.bench
                .call(self.library, name, 11, &arguments)
                .unwrap()
                .value
                .unwrap() as u32,
        )
    }
    fn actor(&mut self, kind: i32, name: &str, at: [f32; 3]) -> i32 {
        let number = self.call("CreateInstance", vec![]).value.unwrap();
        assert!(self.yes("SetInstanceType", vec![Int(number), Int(kind)]));
        if !name.is_empty() {
            assert!(self.yes("LoadInstance", vec![Int(number), Text(name)]));
        }
        assert!(self.yes(
            "SetInstancePos",
            vec![Int(number), Float(at[0]), Float(at[1]), Float(at[2])]
        ));
        number
    }
    fn look(&mut self) -> Canvas {
        if let Err(error) = self.bench.call("SACT2", "Update", 0, &[]) {
            // The bench leaves the rest of that function to the player.
            assert_eq!(format!("{error:#}"), "no such function");
        }
        let (_, image) = self.bench.host.images.last().unwrap();
        Canvas::from_resource(image.as_ref()).unwrap()
    }
    fn main(&mut self, x: i32, y: i32) -> &'static str {
        let canvas = self.look();
        assert_eq!(canvas.size, [40, 30]);
        let [r, g, b, _] = canvas.pixel(x, y).unwrap();
        match (r > 60, g > 60, b > 60) {
            (true, false, false) => "red",
            (false, true, false) => "green",
            (false, false, false) => "black",
            _ => panic!("{r} {g} {b} at {x} {y}"),
        }
    }
    /// The same light from everywhere; only the first engine has lamps.
    fn bright(&mut self) {
        if self.library == "ReignEngine" {
            let lamp = self.actor(4, "", [0.; 3]);
            self.yes(
                "SetInstanceGlobeDiffuse",
                vec![Int(lamp), Float(1.), Float(1.), Float(1.)],
            );
        }
    }
}
fn reals(done: &Done) -> Vec<f32> {
    done.numbers
        .iter()
        .map(|n| f32::from_bits(*n as u32))
        .collect()
}
fn near(a: &[f32], b: &[f32]) {
    assert!(
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01),
        "{a:?} is not {b:?}"
    );
}

#[test]
fn a_model_is_seen_where_it_stands() {
    for library in ["ReignEngine", "TapirEngine", "SealEngine"] {
        let mut stage = Stage::new(library);
        stage.bright();
        let room = stage.actor(1, "room", [0., 0., 5.]);
        // Two metres wide, five away: nearly 14 of the 40 pixels.
        assert_eq!(
            [
                stage.main(20, 15),
                stage.main(14, 15),
                stage.main(5, 15),
                stage.main(20, 2)
            ],
            ["red", "red", "black", "black"],
            "{library}"
        );
        let count = stage.bench.host.images.len();
        let _ = stage.bench.call("SACT2", "Update", 0, &[]);
        assert_eq!(stage.bench.host.images.len(), count, "nothing has changed");
        stage.yes(
            "SetInstancePos",
            vec![Int(room), Float(-2.), Float(0.), Float(5.)],
        );
        assert_eq!([stage.main(20, 15), stage.main(5, 15)], ["black", "red"]);
        // The camera turns to the left, after it.
        stage.yes("SetCameraAngle", vec![Float(22.)]);
        assert_eq!(stage.main(20, 15), "red");
        // From behind there is nothing to see.
        stage.yes("SetInstanceAngle", vec![Int(room), Float(180.)]);
        assert_eq!(stage.main(20, 15), "black");
        stage.yes("SetInstanceAngle", vec![Int(room), Float(0.)]);
        stage.yes("SetInstanceDraw", vec![Int(room), Int(0)]);
        assert_eq!(stage.main(20, 15), "black");
        assert!(!stage.yes("LoadInstance", vec![Int(room), Text("nowhere")]));
        assert!(
            stage.yes("ReleaseInstance", vec![Int(room)])
                && !stage.yes("ReleaseInstance", vec![Int(room)])
        );
        assert!(stage.yes("ReleasePlugin", vec![]) && !stage.yes("ReleasePlugin", vec![]));
    }
}
#[test]
fn light_comes_from_its_side() {
    let mut stage = Stage::new("ReignEngine");
    stage.actor(1, "room", [0., 0., 5.]);
    assert_eq!(stage.main(20, 15), "black");
    let lamp = stage.actor(4, "", [0.; 3]);
    // Away from the viewer it falls on the front, towards the viewer on the back.
    stage.yes(
        "SetInstanceVector",
        vec![Int(lamp), Float(0.), Float(0.), Float(1.)],
    );
    assert_eq!(stage.main(20, 15), "red");
    stage.yes(
        "SetInstanceVector",
        vec![Int(lamp), Float(0.), Float(0.), Float(-1.)],
    );
    assert_eq!(stage.main(20, 15), "black");
    // The second engine has the same light everywhere.
    let mut stage = Stage::new("TapirEngine");
    stage.actor(1, "room", [0., 0., 5.]);
    assert_eq!(stage.look().pixel(20, 15), Some([200, 0, 0, 255]));
}
#[test]
fn motions_move_the_bones() {
    let mut stage = Stage::new("TapirEngine");
    stage.bright();
    let man = stage.actor(2, "man", [-1.5, 0., 5.]);
    assert!(stage.yes("LoadInstanceMotion", vec![Int(man), Text("walk")]));
    assert!(
        !stage.yes("LoadInstanceMotion", vec![Int(man), Text("fly")]) || stage.library.is_empty()
    );
    assert!(stage.yes("LoadInstanceMotion", vec![Int(man), Text("walk")]));
    for name in [
        "SetInstanceMotionFrameRange",
        "SetInstanceMotionLoopFrameRange",
    ] {
        assert!(stage.yes(name, vec![Int(man), Float(0.), Float(3.)]));
    }
    assert!(stage.yes("SetInstanceMotionState", vec![Int(man), Int(1)]));
    assert_eq!(
        stage
            .call("GetInstanceBoneIndex", vec![Int(man), Text("root")])
            .value,
        Some(0)
    );
    assert_eq!(
        stage
            .call("GetInstanceBoneIndex", vec![Int(man), Text("none")])
            .value,
        Some(-1)
    );
    // Thirty frames each second.
    stage.yes("BuildModel", vec![Int(50)]);
    near(
        &[stage.real("GetInstanceMotionFrame", vec![Int(man)])],
        &[1.5],
    );
    let at = stage.call(
        "TransInstanceLocalPosToWorldPosByBone",
        vec![
            Int(man),
            Int(1),
            Float(0.),
            Float(1.),
            Float(2.),
            Ref(0),
            Ref(0),
            Ref(0),
        ],
    );
    near(&reals(&at), &[0., 1., 7.]);
    assert_eq!([stage.main(20, 15), stage.main(10, 15)], ["green", "black"]);
    stage.yes("BuildModel", vec![Int(1000)]);
    assert_eq!(
        stage.call("GetInstanceMotionState", vec![Int(man)]).value,
        Some(0)
    );
    near(
        &[stage.real("GetInstanceMotionFrame", vec![Int(man)])],
        &[3.],
    );
    assert_eq!(stage.main(20, 15), "black");
}
#[test]
fn floors_are_felt_and_walked() {
    let mut stage = Stage::new("SealEngine");
    stage.actor(1, "floor", [10., 0.5, 0.]);
    let height = stage.call(
        "Calc2DDetectionHeight",
        vec![Float(10.5), Float(1.), Ref(0)],
    );
    near(&reals(&height), &[0.5]);
    // From above, in the middle of the picture.
    stage.yes("SetCameraPos", vec![Float(10.5), Float(5.), Float(2.)]);
    stage.yes("SetCameraAngleP", vec![Float(-90.)]);
    let hit = stage.call(
        "Calc2DDetectionIntersectEyeVector",
        vec![Int(20), Int(15), Ref(0), Ref(0), Ref(0)],
    );
    assert_eq!(hit.value, Some(1));
    near(&reals(&hit), &[10.5, 0.5, 2.]);
    let screen = stage.call(
        "TransformPosToViewPos",
        vec![Float(10.5), Float(0.5), Float(2.), Ref(0), Ref(0)],
    );
    assert_eq!(screen.numbers, [20, 15]);
    // From one arm to the other, round the corner. All of it has to be in view.
    stage.yes("SetCameraPos", vec![Float(12.), Float(20.), Float(2.)]);
    let ends = |from: [f32; 2], to: [f32; 2]| {
        [from[0], 0.5, from[1], to[0], 0.5, to[1]]
            .map(Float)
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert!(stage.yes("FindPath", ends([10.5, 0.5], [13.5, 3.5])));
    let way = stage.call(
        "GetOptimizedPathLine",
        vec![Row(vec![]), Row(vec![]), Row(vec![])],
    );
    let axis = |n: usize| {
        way.rows[n]
            .iter()
            .map(|n| f32::from_bits(*n as u32))
            .collect::<Vec<_>>()
    };
    let (x, z) = (axis(0), axis(2));
    near(
        &[x[0], z[0], *x.last().unwrap(), *z.last().unwrap()],
        &[10.5, 0.5, 13.5, 3.5],
    );
    assert!(
        x.len() >= 3 && x.iter().zip(&z).all(|(x, z)| *x <= 11.01 || *z >= 2.99),
        "{x:?} {z:?}"
    );
    // A wall stops one, and one slides along it.
    let step = [10.5, 0.5, 1., 11.5, 0.5, 1.5, 0.1]
        .map(Float)
        .into_iter()
        .chain([Ref(0), Ref(0), Ref(0)])
        .collect();
    let step = stage.call("Calc2DDetection", step);
    let at = reals(&step);
    assert!(
        (10.5..=11.).contains(&at[0]) && at[2] > 0.9 && at[1] == 0.5,
        "{at:?}"
    );
}
#[test]
fn pictures_look_at_the_camera() {
    let mut stage = Stage::new("SealEngine");
    stage.bright();
    let card = stage.actor(3, "card", [0., -1., 5.]);
    assert_eq!(stage.main(20, 15), "green");
    stage.yes(
        "SetInstanceMotionFrameRange",
        vec![Int(card), Float(0.), Float(1.)],
    );
    stage.yes("SetInstanceMotionFrame", vec![Int(card), Float(1.)]);
    assert_eq!(stage.main(20, 15), "red");
    stage.yes("SetInstanceAlpha", vec![Int(card), Float(0.)]);
    assert_eq!(stage.main(20, 15), "black");
}
#[test]
fn scenes_come_back_from_a_save() {
    let mut stage = Stage::new("SealEngine");
    stage.bright();
    stage.actor(1, "room", [0., 0., 5.]);
    let man = stage.actor(2, "man", [-1.5, 0., 4.]);
    stage.yes("LoadInstanceMotion", vec![Int(man), Text("walk")]);
    stage.yes(
        "SetInstanceMotionFrameRange",
        vec![Int(man), Float(0.), Float(3.)],
    );
    stage.yes("SetInstanceMotionFrame", vec![Int(man), Float(1.5)]);
    stage.yes("BuildModel", vec![Int(0)]);
    assert_eq!(stage.main(20, 15), "green");
    let reign = &mut stage.bench.libraries.state.reign;
    // What a save does not hold is gone.
    let mut engine = reign.engines.remove(0).unwrap();
    (engine.archive, engine.cache, engine.drawing) = (None, Default::default(), None);
    engine
        .actors
        .iter_mut()
        .flatten()
        .for_each(|a| a.stock = Default::default());
    reign.engines = vec![None, Some(engine.woken())];
    stage.scene = 1;
    assert_eq!(stage.main(20, 15), "green");
    assert_eq!(stage.call("GetNumofInstance", vec![]).value, Some(2));
    stage.yes("ReleaseInstance", vec![Int(man)]);
    assert_eq!(stage.main(20, 15), "red");
}

#[test]
fn older_effects_fly_to_their_target() {
    let mut stage = Stage::new("ReignEngine");
    let goal = stage.actor(1, "room", [-2., 0., 5.]);
    stage.yes("SetInstanceDraw", vec![Int(goal), Int(0)]);
    let effect = stage.actor(8, "old", [0.; 3]);
    assert!(stage.yes("SetInstanceTarget", vec![Int(effect), Int(1), Int(goal)]));
    stage.yes("SetInstanceMotionState", vec![Int(effect), Int(1)]);
    stage.yes("BuildModel", vec![Int(0)]);
    assert_eq!([stage.main(20, 15), stage.main(5, 15)], ["green", "black"]);
    // Eighteen of twenty frames later it is almost there.
    stage.yes("BuildModel", vec![Int(600)]);
    assert_eq!([stage.main(20, 15), stage.main(7, 15)], ["black", "green"]);
    let done = stage.call("GetEffectFrameRange", vec![Int(effect), Ref(0), Ref(0)]);
    assert_eq!(done.numbers, [0, 20]);
    assert_eq!(
        stage.call("GetEffectNumofObject", vec![Int(effect)]).value,
        Some(1)
    );
    let name = stage.call(
        "GetEffectObjectTexture",
        vec![Int(effect), Int(0), Int(0), Arg::TextRef("")],
    );
    assert_eq!(name.texts, [b"spark".to_vec()]);
    let size = stage.call(
        "GetEffectObjectSize2",
        vec![Int(effect), Int(0), Int(1), Ref(0)],
    );
    assert_eq!((size.value, reals(&size)), (Some(1), vec![0.5]));
    assert_eq!(
        stage
            .call(
                "GetEffectObjectPosUnitType",
                vec![Int(effect), Int(0), Int(1), Int(0)]
            )
            .value,
        Some(1)
    );
}
#[test]
fn newer_effects_go_their_way() {
    let mut stage = Stage::new("SealEngine");
    let effect = stage.actor(8, "new", [-2., 0., 5.]);
    stage.yes("SetInstanceMotionState", vec![Int(effect), Int(2)]);
    stage.yes("BuildModel", vec![Int(0)]);
    assert_eq!([stage.main(20, 15), stage.main(5, 15)], ["black", "green"]);
    let middle = 1000 * 10 / 30 + 1;
    stage.yes("BuildModel", vec![Int(middle)]);
    assert_eq!(
        [stage.main(20, 15), stage.main(5, 15)],
        ["black", "green"],
        "what is there stays"
    );
}
#[test]
fn shadows_fall_on_the_floor() {
    let mut stage = Stage::new("ReignEngine");
    stage.bright();
    // Two plates, one behind the other; the light comes over the viewer.
    let wall = stage.actor(1, "room", [0., 0., 6.]);
    let near = stage.actor(1, "room", [1.2, 0., 4.]);
    for (name, actor) in [
        ("SetInstanceDrawShadow", wall),
        ("SetInstanceDrawMakeShadow", near),
        ("SetInstanceDrawMakeShadow", wall),
    ] {
        assert!(stage.yes(name, vec![Int(actor), Int(1)]));
    }
    stage.yes(
        "SetShadowMapLightDir",
        vec![Float(-0.3), Float(0.), Float(1.)],
    );
    stage.yes("SetShadowBias", vec![Int(0), Float(0.01)]);
    let bright = stage.look();
    stage.yes("SetShadowMode", vec![Int(1)]);
    let dark = stage.look();
    let seen = |x| {
        (
            bright.pixel(x, 15).unwrap()[0],
            dark.pixel(x, 15).unwrap()[0],
        )
    };
    // The shadow lies to the left of what throws it.
    let (before, after) = seen(20);
    assert!(before == 200 && after < 150, "{before} {after}");
    let (before, after) = seen(15);
    assert!(before == 200 && after == 200, "{before} {after}");
}
