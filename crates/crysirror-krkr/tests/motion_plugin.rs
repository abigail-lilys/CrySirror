// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Native semantics and engine-owned motion resources; never a legacy framebuffer.
use crysirror_core::{service::InputFrame, state::ClientId};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::{json, Value};
use std::collections::BTreeMap;
fn fixture(script: &str, motion: Option<&[u8]>) -> (tempfile::TempDir, Runtime) {
    fixture_with_files(script, motion, |_| {})
}

fn fixture_with_files(
    script: &str,
    motion: Option<&[u8]>,
    install: impl FnOnce(&std::path::Path),
) -> (tempfile::TempDir, Runtime) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    install(&d.path().join("assets"));
    std::fs::write(d.path().join("assets/startup.tjs"), script).unwrap();
    if let Some(bytes) = motion {
        std::fs::write(d.path().join("assets/motion.mtn"), bytes).unwrap()
    }
    let p=serde_json::from_value(json!({"schema":2,"name":"motion plugin","content_revision":"1","canvas":[1920,1080],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-motion","config":{"canvas":[1920,1080]}}]})).unwrap();
    let path = d.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let runtime = Runtime::with_registry(p, &path, &d.path().join("state"), registry).unwrap();
    (d, runtime)
}

#[test]
fn motion_class_defaults_and_unsupported_profiles_are_explicit() {
    let (_d, mut r) = fixture(
        r#"
if (!CanLoadPlugin('emoteplayer.dll')) throw new Exception('emoteplayer link unavailable');
Plugins.link('emoteplayer.dll');
var originalManager = Motion.ResourceManager;
Plugins.link('motionplayer_nod3d.dll');
if (Motion.ResourceManager !== originalManager) throw new Exception('motion class replaced');
var rm=new Motion.ResourceManager();var p=new Motion.Player(rm);
if(p.getSubImageLayers()!==void)throw new Exception('single-image player');
if(p.playing||p.motion!=''||p.speed!=1||p.opacity!=255)throw new Exception('player defaults');
p.speed=2;p.tickCount=500;if(p.frameTickCount!=30)throw new Exception('clock unit');
p.setVariable('test',3);if(p.getVariable('test')!=3||p.variableKeys[0]!='test')throw new Exception('parameter mapping');
if(p.varibleKeys.count!=1||p.varibleKeys[0]!='test')throw new Exception('legacy parameter keys');
p.setVariable('alpha',2);if(p.varibleKeys.count!=2||p.variableKeys.count!=2)throw new Exception('live parameter keys');
p.setCoord(4,6);p.setCoord(8,10,60,0);p.frameProgress(15);
if(p.x!=6||p.y!=8)throw new Exception('position tween');
p.setRotate(Math.PI/2);p.setZoom(2);
if(Math.abs(p.angleDeg-90)>0.001||p.zoomY!=2)throw new Exception('view transform');
p.syncWaiting=true;p.syncActive=true;p.releaseSyncWait();
if(p.syncWaiting||p.syncActive)throw new Exception('sync wait');
var bad=false;try{p.play('missing',Motion.PlayFlagJoin);}catch(e){bad=true;}if(!bad)throw new Exception('joined an absent motion');
p.setVariable('test',4,60);if(p.getVariable('test')!=4)throw new Exception('mode treated as tween');
p.colorWeight=0xff008080;if(p.colorWeight!=0xff008080)throw new Exception('color weight');
p.setColor(0xff808080,60,0);p.frameProgress(15);
if(p.colorWeight!=0xff408080)throw new Exception('timed modulation');
var e=new Motion.EmotePlayer(rm);e.motion='next';
if(e.motion!='next'||e.playing)throw new Exception('clip assignment must not start playback');
var w=new Window();var base=new Layer(w,null);var child=new Layer(w,base);child.setSize(320,200);child.visible=true;
var a=new Motion.SeparateLayerAdaptor(child incontextof global.Layer);
if(!(a instanceof 'Layer')||a.getSubImageLayers()!==void)throw new Exception('adaptor owner closure');
Debug.message('motion-facade-ok');
"#,
        None,
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(r.inspect()["sessions"][0]["native"]["log_tail"]
        .to_string()
        .contains("motion-facade-ok"));
    let child = r.host.engine.layers.get(ClientId(1), 6).unwrap();
    assert_eq!(child.parent, Some(4));
    assert_eq!(child.rect, [0., 0., 320., 200.]);
}
#[test]
#[ignore = "requires owner-provided MOTION_FILE/MOTION_OBJECT/MOTION_NAME; no game data committed"]
fn external_mtn_native_draw_publishes_engine_textures_and_meshes() {
    let bytes = std::fs::read(std::env::var("MOTION_FILE").unwrap()).unwrap();
    let object = serde_json::to_string(&std::env::var("MOTION_OBJECT").unwrap()).unwrap();
    let name = serde_json::to_string(&std::env::var("MOTION_NAME").unwrap()).unwrap();
    let script = format!(
        r#"
Plugins.link('motionplayer_nod3d.dll');
var w=new Window();var base=new Layer(w,null);var target=new Layer(w,base);
target.setImageSize(1920,1080);target.setSizeToImageSize();target.visible=true;
var a=new Motion.SeparateLayerAdaptor(target incontextof global.Layer);target.type=ltBinder;
var rm=new Motion.ResourceManager();var loaded=rm.load('motion.mtn');var p=new Motion.Player(rm);
p.chara={object};p.play({name},Motion.PlayFlagForce);p.progress(500);
p.setDrawAffineTranslateMatrix(1,0,0,1,0,0);p.clear(a,0);p.draw(a);
var syncs=0;p.onSync=function(){{syncs++;}};p.progress(100000);p.progress(100000);
if(p.playing||syncs!=1)throw new Exception('one-shot completion');
rm.unload('motion.mtn');Debug.message('motion-native-complete');w.visible=true;
"#
    );
    let (_d, mut r) = fixture(&script, Some(&bytes));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        let frame = r.host.engine.layers.frame([1920, 1080]).unwrap();
        if let Some(p) = frame
            .iter()
            .find(|p| p.puppet.as_ref().is_some_and(|f| !f.parts.is_empty()))
        {
            assert_eq!(
                p.size,
                [1920, 1080],
                "adaptor canvas refit must reach the engine"
            );
            let mesh = p.puppet.as_ref().unwrap();
            mesh.validate().unwrap();
            assert!(mesh.parts.iter().any(|p| !p.indices.is_empty()));
            for texture in &mesh.textures {
                let data = r.assets.read_for(ClientId(1), texture).unwrap();
                assert!(
                    data.starts_with(b"\x89PNG"),
                    "missing engine texture {texture}"
                )
            }
            assert!(r.inspect()["sessions"][0]["native"]["log_tail"]
                .to_string()
                .contains("motion-native-complete"));
            assert_eq!(
                r.inspect()["sessions"][0]["native"]["owns_framebuffer"],
                false
            );
            eprintln!(
                "engine motion publication: parts={} textures={} layer={}",
                mesh.parts.len(),
                mesh.textures.len(),
                p.id
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "motion job did not publish engine geometry: {}",
            r.inspect()
        );
        std::thread::yield_now();
    }
}

// An entirely authored plaintext PSB (the packer of the YU-RIS authored
// E-mote test); no vendor PSB bytes or sample model data are used.
fn unsigned_array(items: &[u32]) -> Vec<u8> {
    let mut bytes = vec![0x10];
    bytes.extend((items.len() as u32).to_le_bytes());
    bytes.push(0x10);
    bytes.extend(items.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

#[derive(Default)]
struct PlainFixture {
    names: BTreeMap<String, u32>,
    strings: BTreeMap<String, u32>,
}
impl PlainFixture {
    fn value(&mut self, value: &Value) -> Vec<u8> {
        match value {
            Value::Null => vec![1],
            Value::Bool(b) => vec![if *b { 3 } else { 2 }],
            Value::Number(n) => {
                [vec![8], (n.as_i64().unwrap() as i32).to_le_bytes().to_vec()].concat()
            }
            Value::String(s) if s == "@numbers" => unsigned_array(&[0, 123, u32::MAX]),
            Value::String(s) if s == "@resource" => vec![0x19, 0],
            Value::String(s) if s == "@extra" => vec![0x22, 0],
            Value::String(s) => {
                let len = self.strings.len() as u32;
                let index = *self.strings.entry(s.clone()).or_insert(len);
                [vec![0x18], index.to_le_bytes().to_vec()].concat()
            }
            Value::Array(items) => {
                let mut data = Vec::new();
                let mut offsets = Vec::new();
                for item in items {
                    offsets.push(data.len() as u32);
                    data.extend(self.value(item));
                }
                [vec![0x20], unsigned_array(&offsets), data].concat()
            }
            Value::Object(fields) => {
                let (mut ids, mut offsets, mut data) = (Vec::new(), Vec::new(), Vec::new());
                for (key, item) in fields {
                    let index = self.names.len() as u32;
                    ids.push(*self.names.entry(key.clone()).or_insert(index));
                    offsets.push(data.len() as u32);
                    data.extend(self.value(item));
                }
                [
                    vec![0x21],
                    unsigned_array(&ids),
                    unsigned_array(&offsets),
                    data,
                ]
                .concat()
            }
        }
    }
    fn pack(mut self, root: Value, rgba: Vec<u8>) -> Vec<u8> {
        let body = self.value(&root);
        let mut names = self.names.into_iter().collect::<Vec<_>>();
        names.sort_by_key(|(_, id)| *id);
        // Tiny uncompressed trie for the test keys only.
        let (mut base, mut parent, mut ids) = (vec![0u32; 257], vec![0u32; 257], Vec::new());
        base[0] = 1;
        fn branch(base: &mut Vec<u32>, parent: &mut Vec<u32>, at: usize) -> usize {
            if base[at] == 0 {
                base[at] = base.len() as u32;
                base.resize(base.len() + 256, 0);
                parent.resize(base.len(), 0);
            }
            base[at] as usize
        }
        for (name, _) in names {
            let mut at = 0;
            for b in name.bytes() {
                let node = branch(&mut base, &mut parent, at) + b as usize;
                parent[node] = at as u32;
                at = node;
            }
            let terminal = branch(&mut base, &mut parent, at);
            parent[terminal] = at as u32;
            ids.push(terminal as u32);
        }
        let mut strings = self.strings.into_iter().collect::<Vec<_>>();
        strings.sort_by_key(|(_, id)| *id);
        let (mut string_offsets, mut string_pool) = (Vec::new(), Vec::new());
        for (string, _) in strings {
            string_offsets.push(string_pool.len() as u32);
            string_pool.extend(string.as_bytes());
            string_pool.push(0);
        }
        let mut output = b"PSB\0\x02\0\0\0".to_vec();
        output.extend(40u32.to_le_bytes());
        let parts = [
            [
                unsigned_array(&base),
                unsigned_array(&parent),
                unsigned_array(&ids),
            ]
            .concat(),
            unsigned_array(&string_offsets),
            string_pool,
            unsigned_array(&[0]),
            unsigned_array(&[rgba.len() as u32]),
            rgba,
            body,
        ];
        let mut offset = 40u32;
        for piece in &parts {
            output.extend(offset.to_le_bytes());
            offset += piece.len() as u32;
        }
        for piece in parts {
            output.extend(piece);
        }
        output
    }
}
/// One textured layer whose x position follows `handmadeSlide` (0..100 over
/// 60 frames), a main and a difference timeline writing that variable, and
/// a hair controller writing `hairSwing`.
fn timeline_model() -> Vec<u8> {
    let geom = |t, x| json!({"time":t,"type":3,"content":{"src":"tileAtlas","icon":"tileIcon","coord":[x,0,0],"opa":255}});
    let mut tagged=geom(30,60);
    tagged["content"]["act"]=json!("middle");
    tagged["content"]["mask"]=json!(0x40000);
    let control = |t, value| json!({"time":t,"type":1,"content":{"value":value}});
    let track = |name, end, on| {
        json!({"label":name,"lastTime":60,"loopBegin":if on {0}else{-1},"loopEnd":if on {60}else{-1},"diff":on,
        "variableList":[{"label":"handmadeSlide","frameList":[control(0,0),control(1,end),control(60,end)]}]} )
    };
    PlainFixture::default().pack(json!({
        "object":{"handmadeActor":{"motion":{"rest":{"lastTime":60,"layer":[{"label":"tile","type":0,"parameterize":0,"frameList":[geom(0,0),tagged,geom(60,120)]}]}}}},
        "source":{"tileAtlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tileIcon":{"left":0,"top":0,"width":32,"height":32}}}},
        "parameter":[{"id":"handmadeSlide","rangeBegin":0,"rangeEnd":100,"division":60}],
        "metadata":{
            "timelineControl":[track("handmade-motion",60,false),track("handmade-overlay",20,true)],
            "hairControl":[{"label":"handmadeHair","baseLayer":"tile","var_lr":"hairSwing","gravity":1,"b_rate":1,"v_bound":1,"length":[20,20],"scale_x":[1,1],"scale_y":[1,1]}]
        }
    }), [48,192,224,255].repeat(32*32))
}
fn log(r: &Runtime) -> String {
    r.inspect()["sessions"][0]["native"]["log_tail"].to_string()
}
/// Left edge of the published tile and whether masks use alpha coverage.
fn tile_x(r: &Runtime) -> Option<(f32, bool)> {
    let frame = r.host.engine.layers.frame([1920, 1080]).ok()?;
    let p = frame.iter().find_map(|p| p.puppet.as_ref().filter(|f| f.parts.iter().any(|p| p.visible)))?;
    p.validate().unwrap();
    let x = p.parts.iter().rev().find(|p| p.visible)?.positions.iter().map(|v| v[0]).fold(f32::INFINITY, f32::min);
    Some((x, p.coverage_masks))
}
fn run_until(r: &mut Runtime, marker: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !log(r).contains(marker) {
        r.tick(1, InputFrame::default()).unwrap();
        assert!(std::time::Instant::now() < deadline, "{marker} not reached: {}", log(r));
        std::thread::yield_now();
    }
}

#[test]
fn emote_player_runs_parallel_timelines_blends_tweens_and_physics() {
    let (_d, mut r) = fixture(
        r#"
Plugins.link('motionplayer.dll');
var w=new Window();var base=new Layer(w,null);var target=new Layer(w,base);
target.setImageSize(1920,1080);target.setSizeToImageSize();target.visible=true;
var a=new Motion.SeparateLayerAdaptor(target incontextof global.Layer);target.type=ltBinder;
var rm=new Motion.ResourceManager();rm.load('motion.mtn');
var basic=new Motion.Player(rm);basic.motion='rest';basic.frameTickCount=5;
basic.motion='rest';if(basic.frameTickCount!=5)throw new Exception('same motion restarted');
if(!basic.isExistMotion('rest')||basic.isExistMotion('absent'))throw new Exception('lookup');
if(basic.getLayerNames()[0]!='tile'||basic.getLayerMotion('tile').type!=0)throw new Exception('layers');
var edit=basic.getLayerSetter('tile');edit.setCoord(12,34);edit.angleDeg=90;
if(edit.left!=12||edit.top!=34||Math.abs(edit.angleRad-Math.PI/2)>0.001)throw new Exception('layer edit');
var pose=basic.getLayerGetter("tile");
if(pose.left!=12||pose.top!=34)throw new Exception("pre-draw pose "+pose.left+","+pose.top);
if(basic.getLayerGetterList()[0].label!='tile'||basic.getLayerGetter('absent')!==void)throw new Exception('getter');
basic.motion='';if(basic.playing)throw new Exception('empty motion still playing');
var p=new Motion.EmotePlayer(rm);
p.motion='rest';p.play();
function check(c,m){if(!c)throw new Exception(m);}
check(p.getMainTimelineLabelList().count==1&&p.getMainTimelineLabelList()[0]=='handmade-motion','main labels');
check(p.getDiffTimelineLabelList().count==1&&p.getDiffTimelineLabelList()[0]=='handmade-overlay','diff labels');
check(!p.getLoopTimeline('handmade-motion')&&p.getLoopTimeline('handmade-overlay'),'loop flags');
check(p.getTimelineTotalFrameCount('handmade-motion')==60,'total frames');
var actions=0;
p.onAction=function(action,layer){check(action=="middle" && layer=="tile","action arguments"); actions++;};
var E=Motion.EmotePlayer;
p.playTimeline('handmade-motion');
p.playTimeline('handmade-overlay',E.TimelinePlayFlagParallel|E.TimelinePlayFlagDifference);
check(p.getTimelinePlaying('handmade-motion')&&p.getTimelinePlaying('handmade-overlay')&&p.getTimelinePlaying(),'both playing');
check(p.countPlayingTimelines()==2&&p.getPlayingTimelineInfoList().count==2,'playing list');
check(p.allplaying,'allplaying');
check(p.getPlayingTimelineFlagsAt(0)+p.getPlayingTimelineFlagsAt(1)==3,'playing flags');
// Each frame is a command: frame 1 moves toward its value until frame 60.
for(var i=0;i<30;i++)p.progress(1000/60);
check(actions==1,'layer action fired exactly once');
var mid=p.getVariable('handmadeSlide');
Debug.message('mid='+mid);
check(mid>25&&mid<50,'main plus difference at 30 frames: '+mid);
p.fadeOutTimeline('handmade-overlay',30,0);
p.progress(250);
var ratio=p.getTimelineBlendRatio('handmade-overlay');
check(ratio>0&&ratio<1,'fading ratio '+ratio);
var copy=new Motion.EmotePlayer(rm);
p.outline="edge";
var saved=p.serialize();
copy.unserialize(saved);
check(copy.outline=="edge" && copy.motion=="rest","motion state");
check(copy.countPlayingTimelines()==2 && copy.getTimelineBlendRatio("handmade-overlay")==ratio,"saved fade");
copy.progress(1000);
check(!copy.getTimelinePlaying("handmade-overlay"),"restored fade stops");
copy.playTimeline("handmade-motion");
copy.playTimeline("handmade-overlay",3);
copy.queing=true;
check(copy.queuing,"queue alias");
copy.setTimelineBlendRatio("handmade-overlay",0.25,15,0);
copy.fadeOutTimeline("handmade-overlay",45,0);
var queued=copy.serialize();
copy.queuing=false;
copy.unserialize(queued);
check(copy.queing,"restore queue");
copy.progress(100);
check(copy.getTimelineBlendRatio("handmade-overlay")>0.55,"first queued fade");
copy.progress(200);
check(copy.getTimelineBlendRatio("handmade-overlay")<=0.25,"second queued fade");
copy.queing=false;
var badPhysics=copy.serialize();
badPhysics.crysirrorPhysics="{}";
var rejected=false;
try{copy.unserialize(badPhysics);}catch(e){rejected=true;}
check(rejected && copy.motion=="rest","reject invalid physics snapshot");
copy.skipToSync();
check(!copy.getTimelinePlaying("handmade-motion") && copy.getTimelinePlaying("handmade-overlay"),"sync seek");
saved.motion="missing";
var failed=false;try{copy.unserialize(saved);}catch(e){failed=true;}
check(failed && copy.motion=="rest","atomic reload");
p.progress(1000);
check(!p.getTimelinePlaying('handmade-overlay'),'faded timeline stops');
check(!p.getTimelinePlaying('handmade-motion'),'one-shot timeline ends');
p.setTimelineBlendRatio('handmade-motion',0.5);
p.setVariable('handmadeSlide',0);
p.setVariable('handmadeSlide',100,60,0);
p.progress(500);
var tween=p.getVariable('handmadeSlide');
check(tween>45&&tween<55,'linear tween midpoint '+tween);
check(p.animating,'tween animates');
copy.unserialize(p.serialize());
check(copy.getVariable('handmadeSlide')==tween,'restored tween position');
copy.progress(1000);
check(copy.getVariable('handmadeSlide')==100,'restored tween end');
copy.initPhysics(%["hairControl"=>[%["label"=>"hair","enabled"=>0]]]);
copy.initPhysics();
p.progress(1000);
check(p.getVariable('handmadeSlide')==100,'tween end');
var tk=p.frameTickCount;
p.play('rest',Motion.PlayFlagJoin);check(p.frameTickCount==tk,'join same motion');
p.play('rest',0);check(p.frameTickCount==tk,'replay without force keeps its time');
p.play('rest',Motion.PlayFlagForce|Motion.PlayFlagChain);check(p.frameTickCount==tk,'chained play keeps its time');
p.play('rest',Motion.PlayFlagForce);check(p.frameTickCount==0,'forced play restarts');
p.play('other',Motion.PlayFlagStealth);check(p.stealthMotion=='other'&&p.motion=='rest','stealth play only records');
check(p.getVariable('handmadeSlide')==100,'variables survive a replay of the same model');
check(p.maskMode==Motion.MaskModeAlpha,'alpha mask mode by default');
p.draw(a);w.visible=true;
Debug.message('timelines-ok');
// Physics: the hair controller follows the published poses while the
// anchor layer slides back.
var steps=0,swing=0;
function step(){
    steps++;
    if(steps<40)return;
    if(steps==40){p.setVariable('handmadeSlide',0,20,0);p.maskMode=Motion.MaskModeStencil;}
    p.progress(16);p.draw(a);
    var v=p.getVariable('hairSwing');if(v<0)v=-v;if(v>swing)swing=v;
    if(steps==140){Debug.message('swing='+swing);check(swing>0,'hair physics did not move');Debug.message('physics-ok');}
}
var timer=new Timer(step,'');timer.interval=1;timer.enabled=true;
"#,
        Some(&timeline_model()),
    );
    run_until(&mut r, "timelines-ok");
    // The script's draw at slide 100 puts the tile 120 px right.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let x = loop {
        if let Some(x) = tile_x(&r) {
            break x;
        }
        r.tick(1, InputFrame::default()).unwrap();
        assert!(std::time::Instant::now() < deadline, "no motion frame: {}", log(&r));
        std::thread::yield_now();
    };
    assert!((x.0 - 120.).abs() < 1. && x.1, "variable-driven tile x and alpha masks {x:?}");
    let frame = r.host.engine.layers.frame([1920, 1080]).unwrap();
    let mesh = frame.iter().find_map(|p| p.puppet.as_ref().filter(|f| !f.parts.is_empty())).unwrap();
    assert_eq!(mesh.parts.len(),9);
    assert_eq!(mesh.parts[0].colors[0][..3],[0.;3]);
    assert_eq!(mesh.parts[0].positions[0][0], mesh.parts[8].positions[0][0]+1.);
    run_until(&mut r, "physics-ok");
    let x = tile_x(&r).unwrap();
    assert!(x.0 < 120. && !x.1, "slid tile x and stencil masks {x:?}");
}

#[test]
fn child_actions_observe_offset_and_stop_at_the_replacement_key() {
    let model = PlainFixture::default().pack(json!({
        "object":{"actor":{"motion":{
            "root":{"lastTime":30,"layer":[{"type":3,"label":"inner","frameList":[
                {"time":4,"type":3,"content":{"src":"motion/actor/sub","motion":{"timeOffset":1}}},
                {"time":18,"type":3,"content":{}}
            ]}]},
            "sub":{"lastTime":8,"loopTime":2,"layer":[{"type":0,"label":"eye","frameList":[
                {"time":3,"type":3,"content":{"action":"blink"}},
                {"time":5,"type":3,"content":{"sync":1}}
            ]}]}
        }}},
        "source":{"atlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":32,"height":32}}}}
    }),[0;4096].to_vec());
    let (_d, mut runtime) = fixture(
        r#"
        Plugins.link('motionplayer.dll');
        var m=new Motion.ResourceManager();m.load('motion.mtn');
        var p=new Motion.Player(m);p.play('root');
        var result='';
        p.onAction=function(a,l){result+=a+l;};
        p.onSync=function(){result+='!';};
        p.frameProgress(5);
        if(result!='')throw 'early child event';
        p.frameProgress(15);
        if(result!='blinkeye!blinkeye!')throw 'child event window '+result;
        Debug.message('child-actions-ok');
    "#,
        Some(&model),
    );
    run_until(&mut runtime, "child-actions-ok");
}

#[test]
fn cross_model_join_reuses_pose_but_resolves_the_destination_atlas() {
    use crysirror_puppet_eluna::motion::MotionModel;
    let make = |hold: bool| {
        let frames = if hold {
            json!([{"time":0,"type":0}])
        } else {
            json!([{"time":0,"type":3,"content":{"coord":[15,0,0],"src":"atlas","icon":"tile","opa":255}}])
        };
        let bytes=PlainFixture::default().pack(json!({
            "object":{"actor":{"motion":{"pose":{"lastTime":10,"layer":[{
                "label":if hold {"other"}else{"first"},"type":0,"joinTarget":1,"frameList":frames
            }]}}}},
            "source":{"atlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":32,"height":32}}}}
        }),[if hold {22}else{88};4096].to_vec());
        MotionModel::from_vec(bytes).unwrap()
    };
    let (from, to) = (make(false), make(true));
    let affine = [1., 0., 0., 1., 0., 0.];
    let (_, scene) = from
        .step(
            "actor",
            "pose",
            0.,
            &BTreeMap::new(),
            affine,
            [32., 32.],
            1.,
            None,
        )
        .unwrap();
    let seed = scene.join_seed(to.psb());
    assert!(seed.sprites.is_empty());
    let (_, joined) = to
        .step(
            "actor",
            "pose",
            0.,
            &BTreeMap::new(),
            affine,
            [32., 32.],
            1.,
            Some(&seed),
        )
        .unwrap();
    assert_eq!(joined.layer_states[0].position[0], 15.);
    assert_eq!(joined.layer_states[0].source_and_origin().0, "atlas");
}

#[test]
fn cross_model_join_keeps_live_particles_until_destination_clip_expires() {
    use crysirror_puppet_eluna::motion::MotionModel;
    let make = |source: bool| {
        let rate = if source { 60 } else { 0 };
        let name = if source { "spark" } else { "ember" };
        let bytes = PlainFixture::default().pack(json!({
            "object":{
                "actor":{"motion":{"pose":{"lastTime":60,"layer":[{
                    "label":if source {"old"}else{"new"},"type":4,"joinTarget":1,
                    "particleMaxNum":1,"particleMotionList":[["child",name]],
                    "frameList":[{"time":0,"type":3,"content":{
                        "coord":[0,0,0],"opa":255,"prt":{"fmin":rate,"fmax":rate}
                    }}]
                }]}}},
                "child":{"motion":{(name):{"lastTime":4,"layer":[{
                    "label":name,"type":0,"frameList":[{"time":0,"type":3,"content":{
                        "src":"atlas","icon":"tile","opa":255
                    }}]
                }]}}}
            },
            "source":{"atlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":32,"height":32}}}}
        }),vec![255;4096]);
        MotionModel::from_vec(bytes).unwrap()
    };
    let (from, to) = (make(true), make(false));
    let pose = |model: &MotionModel, tick, prev| {
        model
            .pose(
                "actor",
                "pose",
                tick,
                &BTreeMap::new(),
                &BTreeMap::new(),
                prev,
            )
            .unwrap()
    };
    let initial = pose(&from, 0., None);
    let live = pose(&from, 1., Some(&initial));
    assert!(
        live.layer_states
            .iter()
            .any(|l| l.path.contains("/@particle/"))
    );
    let seed = live.join_seed(to.psb());
    // Seeking the new model must not advance the inherited child by 20 ticks.
    let joined = pose(&to, 20., Some(&seed));
    assert!(
        joined
            .layer_states
            .iter()
            .any(|l| l.path.contains("/@particle/") && l.path.ends_with("ember"))
    );
    let expired = pose(&to, 24., Some(&joined));
    assert!(
        !expired
            .layer_states
            .iter()
            .any(|l| l.path.contains("/@particle/"))
    );
}

#[test]
fn motion_feedback_reuses_one_pose_and_accepts_buffered_blends() {
    use crysirror_puppet::PartBlend;
    use crysirror_puppet_eluna::motion::MotionModel;
    let bytes=PlainFixture::default().pack(json!({
        "object":{"actor":{"motion":{"pose":{"lastTime":60,"layer":[
            {"type":0,"label":"tile","frameList":[{"time":0,"type":3,"content":{
                "src":"atlas","icon":"tile","opa":255,"bm":274
            }}]},
            {"type":10,"label":"echo","screenBounds":{"left":-16,"top":-16,"right":16,"bottom":16},
            "frameList":[{"time":0,"type":3,"content":{"opa":255,"feedback":{"timespan":1}}}]}
        ]}}}},
        "source":{"atlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":32,"height":32}}}}
    }),vec![255;4096]);
    let model = MotionModel::from_vec(bytes).unwrap();
    let sample = |tick, previous| {
        model
            .step(
                "actor",
                "pose",
                tick,
                &BTreeMap::new(),
                [1., 0., 0., 1., 16., 16.],
                [32., 32.],
                1.,
                previous,
            )
            .unwrap()
    };
    let (frame, first) = sample(0., None);
    assert_eq!(frame.parts.len(), 1);
    assert_eq!(frame.parts[0].blend, PartBlend::Overlay);
    let (frame, second) = sample(1., Some(&first));
    frame.validate().unwrap();
    assert_eq!(frame.parts.len(), 2);
    assert!(
        frame
            .parts
            .iter()
            .any(|p| p.id.starts_with("feedback/") && !p.positions.is_empty())
    );
    let (frame, _) = sample(2., Some(&second));
    assert_eq!(frame.parts.len(), 2);
}

#[test]
fn child_event_keys_follow_parameter_crossings_and_reverse() {
    use crysirror_puppet_eluna::motion::{MotionClock, MotionEvent, MotionModel};
    let bytes=PlainFixture::default().pack(json!({
        "object":{"actor":{"motion":{
            "pose":{"lastTime":60,"layer":[{"type":3,"frameList":[
                {"time":0,"type":3,"content":{"src":"motion/actor/sub"}},
                {"time":20,"type":3,"content":{}}
            ]}]},
            "sub":{"lastTime":10,"parameterize":{"id":"eye","rangeBegin":0,"rangeEnd":100,"division":10},
                "layer":[{"type":0,"label":"lid","frameList":[
                    {"time":2,"type":3,"content":{"action":"first"}},
                    {"time":6,"type":3,"content":{"sync":1}}
                ]}]}
        }}},
        "source":{"atlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":32,"height":32}}}}
    }),vec![255;4096]);
    let model = MotionModel::from_vec(bytes).unwrap();
    let mut clock = MotionClock::new(model.timing("actor", "pose").unwrap());
    let values = |v| BTreeMap::from([("eye".to_owned(), v)]);
    let mut advance = |a, b| {
        model
            .advance_sampled("actor", "pose", &mut clock, 100., &values(a), &values(b))
            .unwrap()
            .1
    };
    assert!(advance(0., 0.).is_empty());
    let action = MotionEvent::Action {
        action: "first".into(),
        layer: "lid".into(),
    };
    assert_eq!(advance(0., 80.), [action.clone(), MotionEvent::Sync]);
    assert_eq!(advance(80., 0.), [MotionEvent::Sync, action]);
    assert!(advance(0., 30.).is_empty());
}

#[test]
fn motion_texture_payloads_are_bounded_by_declared_size() {
    use crysirror_puppet_eluna::motion::decode_pixels;
    let rgba = [1, 2, 3, 255];
    let png = crysirror_image::encode_png_pixels(1, 1, &rgba).unwrap();
    assert_eq!(decode_pixels(&png, None, 1, 1, Some("PNG")).unwrap(), rgba);
    assert!(decode_pixels(&png, None, 1, 2, Some("PNG")).is_err());
    for (name, data) in [
        ("lz4", vec![0x40, 1, 2, 3, 255]),
        ("deflate", vec![1, 4, 0, 251, 255, 1, 2, 3, 255]),
        (
            "zlib",
            vec![120, 1, 1, 4, 0, 251, 255, 1, 2, 3, 255, 1, 19, 1, 6],
        ),
    ] {
        assert_eq!(decode_pixels(&data, None, 1, 1, Some(name)).unwrap(), rgba);
        assert!(decode_pixels(&data, None, 1, 2, Some(name)).is_err());
    }
}

#[test]
fn psbfile_exposes_nested_octets_and_storage_to_motion() {
    let bytes = PlainFixture::default().pack(
        json!({"sub":[{"foo.bin":"@resource"}],"nested.mtn":"@resource","numbers":"@numbers"}),
        timeline_model(),
    );
    let (_d, mut runtime) = fixture(
        r#"
Plugins.link('psbfile.dll');
var file=new PSBFile('motion.mtn');
var items=file.root.numbers;
if(items.count!=3||items[1]!=123||items[2]!=-1)throw 'numeric array';
items[1]=7;if(file.root.numbers[1]!=123)throw 'shared root';
var blob=file.root.sub[0]['foo.bin'];
var child=new PSBFile(blob);
if(child.root.parameter[0].id!='handmadeSlide')throw new Exception('octet constructor');
var uri='psb://motion.mtn/sub/0/foo.bin';
if(!Storages.isExistentStorage(uri))throw new Exception('psb member missing');
Plugins.link('fstat.dll');
var names=Storages.dirlist('psb://motion.mtn/sub/0/');
if(names.count!=1||names[0]!='foo.bin')throw new Exception('psb directory');
var copy=new PSBFile();
if(!copy.load(uri)||copy.root.parameter[0].division!=60)throw new Exception('nested load');
Plugins.link('motionplayer.dll');
var rm=new Motion.ResourceManager();
var model=rm.load('psb://motion.mtn/nested.mtn');
if(model.metadata.timelineControl[0].label!='handmade-motion')throw new Exception('model metadata');
Debug.message('nested-ok');
"#,
        Some(&bytes),
    );
    run_until(&mut runtime, "nested-ok");
}

// Append a separate v4 pool to a v2 fixture. Both pools have an index zero.
fn with_extra(mut bytes: Vec<u8>, extra: &[u8]) -> Vec<u8> {
    bytes[4] = 4;
    for entry in bytes[8..40].chunks_exact_mut(4) {
        let offset = u32::from_le_bytes(entry[..].try_into().unwrap());
        entry.copy_from_slice(&(offset + 16).to_le_bytes());
    }
    bytes.splice(40..40, [0; 16]);
    for (field, part) in [
        (44, unsigned_array(&[0])),
        (48, unsigned_array(&[extra.len() as u32])),
        (52, extra.to_vec()),
    ] {
        let start = bytes.len() as u32;
        bytes[field..field + 4].copy_from_slice(&start.to_le_bytes());
        bytes.extend(part);
    }
    bytes
}

#[test]
fn v4_regular_and_extra_resources_keep_distinct_pixels_and_octets() {
    use crysirror_puppet_eluna::motion::MotionModel;
    let bytes = PlainFixture::default().pack(json!({
        "regular":"@resource",
        "object":{"actor":{"motion":{"pose":{"lastTime":10,"layer":[
            {"type":0,"label":"tile","frameList":[{"time":0,"type":3,"content":{
                "src":"atlas","icon":"tile","opa":255
            }}]}
        ]}}}},
        "source":{"atlas":{"texture":{"pixel":"@extra","width":2,"height":2,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":2,"height":2}}}}
    }), timeline_model());
    let bytes = with_extra(bytes, &[42; 16]);
    let model = MotionModel::from_vec(bytes.clone()).unwrap();
    assert_eq!(model.textures()[0].rgba.as_ref(), &[42; 16]);
    let (_d, mut r) = fixture(
        r#"
Plugins.link('psbfile.dll');
var f=new PSBFile('motion.mtn');
var child=new PSBFile(f.root.regular);
if(child.root.parameter[0].division!=60)throw 'wrong regular data';
var pix=f.root.source.atlas.texture.pixel;
if(pix.length!=16||pix[0]!=42)throw 'wrong extra data';
if(!Storages.isExistentStorage('psb://motion.mtn/source/atlas/texture/pixel'))throw 'no extra';
Debug.message('pools-ok');
"#,
        Some(&bytes),
    );
    run_until(&mut r, "pools-ok");
}

#[test]
fn motion_load_in_layer_callback_returns_metadata_and_draws() {
    let (_d, mut r) = fixture(
        r#"
Plugins.link('motionplayer.dll');
Plugins.link('layerExDraw.dll');
var w=new Window();var base=new Layer(w,null);var dest=new Layer(w,base);
dest.setImageSize(128,128);dest.setSizeToImageSize();dest.visible=true;w.visible=true;
var a=new Motion.SeparateLayerAdaptor(dest incontextof global.Layer);
var rm=new Motion.ResourceManager();var actor;
var l=new Layer(w,base);
l.update=function(){
    var res=rm.load('motion.mtn');
    if(res.metadata.timelineControl[0].label!='handmade-motion')throw 'late metadata';
    actor=new Motion.Player(rm);actor.play('rest');actor.draw(a);
    Debug.message('callback-ok');
};
l.clear(0);
"#,
        Some(&timeline_model()),
    );
    run_until(&mut r, "callback-ok");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while tile_x(&r).is_none() {
        r.tick(1, InputFrame::default()).unwrap();
        assert!(std::time::Instant::now() < end, "callback did not publish");
        std::thread::yield_now();
    }
}

#[test]
fn feedback_accumulates_pixels_across_moving_poses_without_growing_meshes() {
    use crysirror_puppet_eluna::motion::{MotionModel, MotionSample, MotionWorkers};
    use std::sync::Arc;
    let tile = |t, x| json!({"time":t,"type":3,"content":{"src":"atlas","icon":"tile","coord":[x,0,0],"opa":255}});
    let bytes=PlainFixture::default().pack(json!({
        "object":{"actor":{"motion":{"pose":{"lastTime":60,"layer":[
            {"type":0,"label":"tile","frameList":[tile(0,0),tile(1,8),tile(2,16)]},
            {"type":10,"label":"echo","screenBounds":{"left":-4,"top":-4,"right":28,"bottom":28},
            "frameList":[{"time":0,"type":3,"content":{"opa":190,"feedback":{"timespan":1}}}]}
        ]}}}},
        "source":{"atlas":{"texture":{"pixel":0,"width":4,"height":4,"type":"BERGBA8"},"icon":{"tile":{"left":0,"top":0,"width":4,"height":4}}}}
    }),vec![255;64]);
    let model = Arc::new(MotionModel::from_vec(bytes).unwrap());
    let workers = MotionWorkers::new().unwrap();
    let mut previous = None;
    let mut history = None;
    for tick in 0..3 {
        let step = workers
            .sample_with_history(
                MotionSample {
                    model: model.clone(),
                    object: "actor".into(),
                    animation: "pose".into(),
                    tick: tick as f64,
                    variables: BTreeMap::new(),
                    edits: BTreeMap::new(),
                    affine: [1., 0., 0., 1., 4., 4.],
                    size: [32., 32.],
                    opacity: 1.,
                    rgb: [128; 3],
                    outline: None,
                    previous,
                    coverage_masks: false,
                },
                history,
            )
            .unwrap()
            .wait()
            .unwrap();
        assert_eq!(step.frame.parts.len(), if tick == 0 { 1 } else { 2 });
        previous = Some(step.scene);
        history = step.history;
        let pixels = &history.as_ref().unwrap().texture.rgba;
        let alpha = |x: usize| pixels[(4 * 32 + x) * 4 + 3];
        for x in [4, 12, 20].into_iter().take(tick + 1) {
            assert!(alpha(x) > 0, "missing echo at tick {tick} x {x}");
        }
        if tick == 2 {
            assert!(alpha(4) < alpha(12) && alpha(12) < alpha(20));
        }
    }
}

#[test]
fn motion_public_classes_cache_transforms_and_native_numeric_flags() {
    let (_d, mut r) = fixture(
        r#"
Plugins.link('emoteplayer.dll');
function check(ok,msg){if(!ok)throw new Exception(msg);}
check(Motion.PlayFlagChain==2&&Motion.PlayFlagAsCan==4&&Motion.PlayFlagJoin==8,'flag values');
var m=new Motion.ResourceManager();
var mod1=m.loadSource('motion.mtn');
check(m.bufLayer===mod1&&m.findMotion('motion.mtn')===mod1&&m.isExistMotion('motion.mtn'),'module identity');
check(m.findSource('motion.mtn')===mod1,'module lookup');
var id=m.requireLayerId();check(id==1&&m.requireLayerId()==2,'ids');m.releaseLayerId(id);
var rnd=m.random();check(rnd>=0&&rnd<1,'random');
var direct=new Motion.Player(m);
direct.onFindMotion('rest',1);direct.onAction('event','tile');direct.onSync();direct.onGroundCorrection(null,null);
check(direct.playing&&direct.motion=='rest','default event methods');
var requested='';direct.onFindMotion=function(name,flags){requested=name;};
direct.play('rest',1);check(requested=='rest','script lookup callback');
var p=new D3DEmotePlayer(m);
p.load(mod1);p.motionKey='rest';p.play();
check(p.module===mod1&&p.metadata.timelineControl.count==2,'metadata');
p.frameProgress(5);p.play('rest',3);check(p.frameTickCount==5,'numeric chain');
p.setCoord(20,30);p.setRot(0.25);p.setScale(2);
p.setCameraOffset(3,5);
check(p.getRot()==0.25&&p.getScale()==2&&p.getCameraOffset().y==5,'view');
var b=p.bounds;
check(b.right>b.left&&b.bottom>b.top&&p.processedMeshVerticesNum>=4,'bounds');
var x=(b.left+b.right)/2,y=(b.top+b.bottom)/2;
check(p.hitTest('tile',x,y)&&p.contains(x,y)&&!p.contains(-1000,-1000),'hit');
var clone=p.clone();clone.hide();check(!clone.visible&&p.visible,'clone');
clone.show();clone.setRot(0);check(clone.getRot()==0&&p.getRot()!=0,'independent state');
var cache=new Motion.SourceCache(m,8);
var obj=cache.loadSource('tileAtlas/tileIcon');
check(obj.width==32&&obj.clip===cache.bufLayer&&cache.loadSource('tileAtlas/tileIcon')===obj,'source cache');
cache.clearCache();check(cache.bufLayer===void,'cache clear');
var rect=new Motion.Rect(2,3,4,5);
var circle=new Motion.Circle(10,10,2);
var quad=new Motion.Quad([1,1,4,1,4,4,1,4]);
check(rect.contains(2,3)&&!rect.contains(6,4)&&circle.contains(11,10)&&quad.contains(2,2),'shapes');
var net=[];for(var i=0;i<32;i++)net.add(i);
var v=BezierPatch.calcBezierPatch(net,0.5,0.25);
check(v[0]==9&&v[1]==10,'patch sampling');
var t=BezierPatch.affineTranslatePatch(net,1,0,0,1,3,4);
check(BezierPatch.calcPatchBounds(t).right==33&&net[0]==0,'patch transform');
var w=new Window();var base=new Layer(w,null);
var adapter=new Motion.D3DAdaptor(w,1,2,32,32);
adapter.setSize(64,64);adapter.setPos(4,5);
check(adapter.width==64&&adapter.left==4,'adaptor');
obj.drawLayer(base);
var img=new Layer(w,base);img.setImageSize(128,128);
check(p.captureCanvas(img)===img,'capture identity');
check((img.getMainPixel(int(x),int(y))&0xffffff)!=0,'captured pixels');
var pose=p.getLayerGetter('tile');
check(pose.vtx.count==8&&pose.color.count==4,'geometry values');
check(p.alphaOpAdd()==1&&p.alphaOpAdd()==2,'alpha op');
clone.create();check(!clone.playing&&clone.module===void,'create reset');
m.unloadAll();check(!m.isExistMotion('motion.mtn')&&m.requireLayerId()==1,'unload');
Debug.message('classes-ok');
"#,
        Some(&timeline_model()),
    );
    run_until(&mut r, "classes-ok");
}

#[test]
fn driven_child_events_survive_a_complete_timeline_turn_in_one_progress() {
    let key = |time, value| json!({"time":time,"type":1,"content":{"value":value}});
    let bytes=PlainFixture::default().pack(json!({
        "object":{"actor":{"motion":{
            "pose":{"lastTime":60,"layer":[{"type":3,"frameList":[
                {"time":0,"type":3,"content":{"src":"motion/actor/sub"}}
            ]}]},
            "sub":{"lastTime":10,"parameterize":{"id":"eye","rangeBegin":0,"rangeEnd":100,"division":10},
                "layer":[{"type":0,"label":"lid","frameList":[
                    {"time":2,"type":3,"content":{"action":"blink"}}
                ]}]}
        }}},
        "source":{"atlas":{"texture":{"pixel":0,"width":4,"height":4,"type":"BERGBA8","compress":"raw"},"icon":{"tile":{"left":0,"top":0,"width":4,"height":4}}}},
        "parameter":[{"id":"eye","rangeBegin":0,"rangeEnd":100,"division":10}],
        "metadata":{"timelineControl":[{"label":"turn","lastTime":30,"loopBegin":-1,"loopEnd":-1,"diff":false,
        "variableList":[{"label":"eye","frameList":[key(0,0),key(3,80),key(6,0),key(9,0),key(30,0)]}]}]}
    }),vec![255;64]);
    let (_d, mut r) = fixture(
        r#"
Plugins.link('emoteplayer.dll');
var rm=new Motion.ResourceManager();rm.load('motion.mtn');
var p=new Motion.EmotePlayer(rm);p.motion='pose';p.play();
var count=0;p.onAction=function(a,l){if(a=='blink')count++;};
p.playTimeline('turn');p.frameProgress(10);
if(count!=2)throw new Exception('child crossings '+count);
Debug.message('turn-ok');
"#,
        Some(&bytes),
    );
    run_until(&mut r, "turn-ok");
}

#[test]
fn psb_domains_keep_same_named_mounts_and_text_streams_distinct() {
    let (_d, mut runtime) = fixture_with_files(
        r#"
Plugins.link('psbfile.dll');
var a=new PSBFile('one/shared.psb');
var b=new PSBFile('two/shared.psb');
var hits=0;
Scripts.execStorage('psb://one/shared.PSB/test.tjs');
if(hits!=1)throw 'first mount shadowed';
Scripts.execStorage('psb://two/shared.psb/test.tjs');
if(hits!=11)throw 'second mount missing';
Scripts.execStorage('psb://shared.psb/test.tjs');
if(hits!=21)throw 'short path';
Debug.message('domains-ok');
"#,
        None,
        |assets| {
            for (folder, script) in [("one", "hits+=1;"), ("two", "hits+=10;")] {
                let path = assets.join(folder);
                std::fs::create_dir_all(&path).unwrap();
                let bytes = PlainFixture::default()
                    .pack(json!({"test.tjs":"@resource"}), script.as_bytes().to_vec());
                std::fs::write(path.join("shared.psb"), bytes).unwrap();
            }
        },
    );
    run_until(&mut runtime, "domains-ok");
}

// Public names by receiver in krkr2-mp 7149e207, motionplayer/main.cpp.
// Read through TJS dispatch: a name registered on another class is not enough.
#[test]
fn motion_surface_dispatches_on_the_declared_receivers() {
    let mut script = String::from(
        r#"
Plugins.link('motionplayer.dll');
Plugins.link('emoteplayer.dll');
var w=new Window();var root=new Layer(w,null);var layer=new Layer(w,root);
var rm=new Motion.ResourceManager();rm.load('motion.mtn');
var receiver, memberValue;
"#,
    );
    const EMOTE_METHODS: &str =
        "create clone serialize unserialize show hide assignState initPhysics setRot setRotate
            getRot setCoord setScale getScale setMirror setColor getColor countVariables
            getVariableLabelAt countVariableFrameAt getVariableFrameLabelAt
            getVariableFrameValueAt setVariable getVariable getVariableFrameList startWind
            stopWind countMainTimelines getMainTimelineLabelAt countDiffTimelines
            getDiffTimelineLabelAt getDiffTimelineLabelList countPlayingTimelines
            getPlayingTimelineLabelAt getPlayingTimelineFlagsAt isLoopTimeline
            getLoopTimeline getTimelineTotalFrameCount play playTimeline isTimelinePlaying
            getTimelinePlaying stopTimeline setTimeline setTimelineBlendRatio
            getTimelineBlendRatio fadeInTimeline fadeOutTimeline
            getPlayingTimelineInfoList skip addPlayCallback pass progress draw
            setDrawAffineTranslateMatrix setOuterForce getOuterForce setCameraOffset";
    const EMOTE_PROPERTIES: &str =
        "module completionType chara motion motionKey maskMode outline priorDraw frameLastTime
            frameLoopTime speed loopTime processedMeshVerticesNum smoothing
            meshDivisionRatio queing hairScale partsScale bustScale bodyScale useD3D
            progress modified drawvisible drawOpacity opengl animating playCallback
            playing allplaying tickCount variableKeys";
    for (class,expr,methods,properties) in [
        ("SourceCache", "new Motion.SourceCache(rm,8)", "loadSource clearCache", "bufLayer"),
        ("ObjSource", "new Motion.ObjSource()", "drawLayer", "originX originY width height clip"),
        ("Point", "new Motion.Point()", "contains", "type x y"),
        ("Circle", "new Motion.Circle()", "contains", "type x y r"),
        ("Rect", "new Motion.Rect()", "contains", "type l t w h"),
        ("Quad", "new Motion.Quad()", "contains", "type p"),
        ("LayerGetter", "new Motion.LayerGetter()", "", "type label src coord visible branchVisible layerVisible x y left top flipX flipY zoomX
            zoomY angleDeg angleRad slantX slantY originX originY opacity mtx vtx color
            bezierPatch shape motion particle"),
        ("SeparateLayerAdaptor", "new Motion.SeparateLayerAdaptor(layer)", "clear assign layerTreeOwnerInterface", "absolute targetLayer"),
        ("LayerSetter", "new Motion.LayerSetter()", "setCoord setFlip setZoom setSlant", "visible branchVisible left top x y flipX flipY zoomX zoomY angleDeg angleRad slantX slantY
            opacity"),
        ("BezierPatch", "BezierPatch", "calcBezierPatch translatePatch affinePatch affineTranslatePatch calcPatchBounds
            calcMeshBounds reverseCalcBezierPatch calcBezierPatchList", ""),
        ("D3DAdaptor", "new Motion.D3DAdaptor(w,0,0,32,32)", "setPos setSize setClearColor setResizable removeAllTextures removeAllBg removeAllCaption
            registerBg registerCaption unloadUnusedTextures captureCanvas", "visible alphaOpAdd canvasCaptureEnabled clearEnabled"),
        ("Player", "new Motion.Player(rm)", "setDrawAffineTranslateMatrix getCameraOffset setCameraOffset modifyRoot isExistMotion
            setClearColor setResizable removeAllTextures removeAllBg removeAllCaption
            registerBg registerCaption unloadUnusedTextures alphaOpAdd captureCanvas
            setSize copyRect adjustGamma draw frameProgress setFlip setOpacity setVisible
            setSlant setZoom getLayerNames releaseSyncWait calcViewParam getLayerMotion
            getLayerGetter getLayerGetterList skipToSync setStereovisionCameraPosition
            setCoord hitTest contains clear setVariable getVariable getVariableRange
            isSelectorTarget deactivateSelectorTarget getCommandList getD3DAvailable
            onFindMotion play progress isPlaying stop motionList emoteEdit getLayerSetter
            onAction onSync onGroundCorrection drawNitro2D drawToIrrlicht", "x y left top completionType metadata chara motion motionKey outline priorDraw
            frameLastTime frameLoopTime loopTime processedMeshVerticesNum playing
            selectorEnabled variableKeys varibleKeys allplaying syncWaiting syncActive
            hasCamera cameraActive stereovisionActive tickCount speed frameTickCount
            maskMode colorWeight independentLayerInherit zFactor cameraTarget
            cameraPosition cameraFOV cameraAlive canvasCaptureEnabled clearEnabled
            hitThreshold preview outsideFactor resourceManager stealthChara stealthMotion
            tags project useD3D meshline busy flipX flipY zoomX zoomY slantX slantY
            angleDeg angleRad opacity visible bounds lastTime transformOrder coordinate
            meshDivisionRatio defaultTransformOrder defaultSyncActive"),
        ("EmotePlayer", "new Motion.EmotePlayer(rm)", "getMainTimelineLabelList frameProgress getCameraOffset getVariableRange modifyRoot
            setHairScale setPartsScale setBustScale convergePendControl
            convergeHairControl convergePartsControl convergeBustControl
            convergeEyeControl convergeLoopControl convergeClampControl", "queuing bounds lastTime project directEdit debugPrint"),
        ("ResourceManager", "rm", "load loadSource unload unloadAll clearCache findSource requireLayerId releaseLayerId
            isExistMotion findMotion random setEmotePSBDecryptSeed setEmotePSBDecryptFunc", "bufLayer"),
        ("Motion", "Motion", "getD3DAvailable doAlphaMaskOperation", "enableD3D"),
        ("D3DEmoteModule", "new D3DEmoteModule()", "setMaxTextureSize", "maskMode maskRegionClipping mipMapEnabled alphaOp protectTranslucentTextureColor
            pixelateDivision"),
        ("D3DEmotePlayer", "new D3DEmotePlayer(rm)", "load skipToSync hitTest assign clear contains", "visible varibleKeys"),
    ]{
        script.push_str(&format!("receiver={expr};\n"));
        let emote=matches!(class,"EmotePlayer"|"D3DEmotePlayer");
        if emote||class=="Player"{script.push_str("receiver.play('rest');\n");}
        for key in methods.split_whitespace().chain(if emote{EMOTE_METHODS}else{""}.split_whitespace()){
            script.push_str(&format!("if(typeof receiver.{key}!='Object')throw new Exception('{class}.{key}');\n"));
        }
        for key in properties.split_whitespace().chain(if emote{EMOTE_PROPERTIES}else{""}.split_whitespace()){
            script.push_str(&format!("memberValue=receiver.{key};\n"));
        }
    }
    script.push_str("Debug.message('motion-surface-ok');");
    let (_d, mut runtime) = fixture(&script, Some(&timeline_model()));
    run_until(&mut runtime, "motion-surface-ok");
}
