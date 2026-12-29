// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Original-style TJS2 scripts -> public engine services. Self-authored
//! scripts and generated images only; no game data, fonts or GPU.
use crysirror_core::{
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Runtime};
use crysirror_scene::layer::Paint;
use serde_json::json;

fn png(path: &std::path::Path, w: u32, h: u32, rgba: [u8; 4]) {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
    img.save(path).unwrap();
}
fn canvas_image_asset(runtime:&Runtime,id:u32)->String {
    let surface=runtime.host.engine.canvases.surface(ClientId(1),id).unwrap();
    let [crysirror_scene::canvas::CanvasNode::Draw{layer}]=surface.nodes.as_slice() else{panic!("expected one immutable image draw")};
    let Paint::Image{asset,..}=&layer.paint else{panic!("expected shared image")};
    asset.clone()
}

fn fixture(startup: &str, extra: &[(&str, &str)]) -> (tempfile::TempDir, Runtime) {
    let t = tempfile::tempdir().unwrap();
    let game = t.path().join("assets/game");
    std::fs::create_dir_all(game.join("system")).unwrap();
    std::fs::create_dir_all(game.join("image")).unwrap();
    std::fs::write(game.join("startup.tjs"), startup).unwrap();
    for (name, body) in extra {
        std::fs::write(game.join(name), body).unwrap();
    }
    png(&game.join("image/Chara.png"), 40, 20, [200, 30, 30, 255]);
    let p: crysirror_runtime::Project = serde_json::from_value(json!({
        "schema": 2, "name": "krkr bridge", "content_revision": "1", "canvas": [640, 480],
        "assets": "assets",
        "clients": [{"name": "native", "adapter": "krkr", "game": "synthetic",
            "config": {"root": "game", "canvas": [640, 480]}}]
    }))
    .unwrap();
    std::fs::write(
        t.path().join("project.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let r = Runtime::with_registry(
        p,
        &t.path().join("project.json"),
        &t.path().join("state"),
        registry,
    )
    .unwrap();
    (t, r)
}

fn wait_for_startup_log(rt: &mut Runtime, pointer: InputFrame, marker: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        rt.tick(0, pointer).unwrap();
        let diag = &rt.inspect()["sessions"][0]["native"];
        if diag["log_tail"].to_string().contains(marker) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "startup did not reach {marker}: {diag}");
        std::thread::yield_now();
    }
}

#[test]
fn layer_modulate_keeps_pixels_outside_the_drawing_clip() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("layerExImage.dll");
        var w = new Window(), root = new Layer(w, null);
        var original = new Layer(w, root), sprite = new Layer(w, root);
        original.loadImages("image/Chara.png");
        sprite.assignImages(original);
        sprite.setClip(4, 5, 2, 2);
        sprite.modulate(0, -100, 0);
        if (sprite.getMainPixel(4, 5) != 0x737373) throw "clipped pixel was not modulated";
        if (sprite.getMainPixel(4, 4) != 0xc81e1e) throw "modulate changed the row above the clip";
        if (sprite.getMainPixel(6, 5) != 0xc81e1e) throw "modulate changed a pixel beside the clip";
        sprite.setClip();
        sprite.modulate(0, -100, 0);
        if (sprite.getMainPixel(6, 5) != 0x737373) throw "reset clip did not cover the whole image";
        Debug.message("modulate clip complete");
    "#, &[]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "modulate clip complete");
}

#[test]
fn exb_aliases_are_recursive_editable_and_independent_of_saved_copies() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("KAGParserExb.dll");
        var p = new KAGParser();
        p.ignoreCR = true;
        p.attribNameMacros.tint = "shade";
        p.loadScenario("aliases.ks");
        var row = p.getNextTag();
        if (row.color != "blue" || row.tint !== void) throw "alias chain";
        var save = p.store();
        p.attribNameMacros.shade = "other";
        if (save.AttribNameMacros.shade != "color") throw "shared save";
        var q = new KAGParser();
        q.ignoreCR = true;
        q.restore(save);
        if (q.attribNameMacros.tint != "shade") throw "restore alias";
        row = p.getNextTag();
        if (row.tint != "green") throw "erase alias";
        p.attribNameMacros.a = "b";
        p.attribNameMacros.b = "a";
        var caught = false;
        try { p.getNextTag(); } catch (e) { caught = true; }
        if (!caught) throw "cyclic aliases";
        Debug.message("exb aliases ok");
    "#, &[("aliases.ks", "*start\n@amacro name=shade target=color\n@item tint=blue\n@eraseamacro name=tint\n@item tint=green\n@item a=1\n")]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "exb aliases ok");
}

#[test]
fn ext_return_reloads_changed_caller_or_runs_owner_fallback() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("ExtKAGParser.dll");
        var p = new KAGParser(), changed = false;
        p.ignoreCR = true;
        p.onScenarioLoad = function(n) {
            if(n=="main.ks")return changed ? "*start\n; added\n[call storage=sub.ks][done]" : "*start\n[call storage=sub.ks][done]";
        };
        p.returnErrorStorage = "fallback.ks";
        p.loadScenario("main.ks");
        if (p.getNextTag().tagname != "sub") throw "missing call";
        changed = true;
        p.fuzzyReturn = true;
        if (p.getNextTag().tagname != "done") throw "lost relocated return";
        changed = false;
        p.loadScenario("main.ks");
        if (p.getNextTag().tagname != "sub") throw "missing second call";
        p.fuzzyReturn = false;
        changed = true;
        if (p.getNextTag().tagname != "lost" || p.callStackDepth != 1) throw "fallback";
        Debug.message("ext return ok");
    "#, &[("sub.ks", "[sub][return]"), ("fallback.ks", "[lost]")]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "ext return ok");
}

#[test]
fn wamsoft_ex_parameter_pairs_and_semicolon_continuations() {
    let (_dir, mut rt) = fixture(r#"
        var classic = new KAGParser();
        Plugins.link("KAGParserEx.dll");
        var p = new KAGParser();
        if (p.multiLineTagEnabled || p.mp !== null) throw "Ex defaults";
        var aliasMissing = false, classicMissing = false;
        try { var aliases = p.attribNameMacros; } catch(e) { aliasMissing = true; }
        try { var oldTable = classic.paramMacros; } catch(e) { classicMissing = true; }
        if (!aliasMissing || !classicMissing) throw "parser profiles";
        p.ignoreCR = true;
        p.multiLineTagEnabled = true;
        var table = p.paramMacros;
        table.tint = ["x", "1", "x", "2", "z", "&6*7"];
        table.nested = ["tint", "ignored"];
        p.loadScenario("wamsoft.ks");
        var row = p.getNextTag();
        if (row.tagname != "item" || row.x != "3" || row.z != "42" || row.y != "ok")
            throw "pair values";
        if (row.taglist.join(",") != "tagname,x,x,z,x,y") throw "pair order";
        if (table.style[0] != "x" || table.style[1] != "3") throw "pmacro array";
        var save = p.store();
        if (save.AttribNameMacros !== void || save.LocalVariables !== void ||
            save.paramMacros.tint[1] != "1") throw "Ex save shape";
        var copy = new KAGParser();
        copy.assign(p);
        if (copy.multiLineTagEnabled || copy.paramMacros === table ||
            copy.paramMacros.tint !== table.tint) throw "shallow assign";
        table.tint[1] = "changed";
        if (save.paramMacros === table || save.paramMacros.tint[1] != "changed")
            throw "store must copy only the dictionary";
        var restored = new KAGParser();
        restored.ignoreCR = true;
        restored.multiLineTagEnabled = true;
        restored.restore(save);
        if (restored.paramMacros.tint !== table.tint || !restored.multiLineTagEnabled)
            throw "restore";
        row = p.getNextTag();
        if (row.tagname != "panel" || row.a != "left" || row.b != "right") throw "brackets";
        if (p.getNextTag().tagname != "done" || table.style !== void) throw "trailing text or erase";
        var bad = new KAGParser();
        bad.multiLineTagEnabled = true;
        bad.loadScenario("missing.ks");
        var rejected = false;
        try { bad.getNextTag(); } catch(e) { rejected = true; }
        if (!rejected) throw "missing semicolon accepted";
        Debug.message("wamsoft-ex-ok");
    "#, &[
        ("wamsoft.ks", "*scene\n@pmacro name=style x=3\n@item nested \\\r\n; style \\\r\n; y=ok\n[panel a=left \\\n; b=right][discard]\n@erasepmacro name=style\n@done\n"),
        ("missing.ks", "@item a=1 \\\n b=2\n"),
    ]);
    rt.tick(16, InputFrame::default()).unwrap();
    assert!(rt.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("wamsoft-ex-ok"));
}

#[test]
fn exb_multiline_and_native_parameter_macro_save_round_trip() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("KAGParserExb.dll");
        var p = new KAGParser();
        p.ignoreCR = true;
        p.multiLineTagEnabled = true;
        p.macros.missing = void;
        p.loadScenario("exb.ks");
        var row = p.getNextTag();
        if (row.tagname != "item" || row.value != "painted" || row.tail != "line")
            throw "multiline parameter expansion";
        var save = p.store();
        if (save.paramMacros.quick[0] != "value" || save.paramMacros.quick[1] != "painted")
            throw "original Exb macro pair array";
        if (save.LocalVariables !== void || save.whileStack !== void)
            throw "ExtKAGParser fields leaked into Exb save";
        if (save.callStack.count != 1 || save.callStack[0].LocalVariablesCount !== void)
            throw "Exb call frame layout";
        var restored = new KAGParser();
        restored.ignoreCR = true;
        restored.multiLineTagEnabled = true;
        restored.restore(save);
        row = restored.getNextTag();
        if (row.tagname != "item" || row.value != "painted")
            throw "Exb restore did not rewind to scene label";
        row = restored.getNextTag();
        if (row.tagname != "done" || restored.callStackDepth != 0)
            throw "Exb call frame did not resume";
        Debug.message("exb save passed");
    "#, &[
        ("exb.ks", "*scene\n@pmacro name=quick value=painted\n@call storage=exb-callee.ks target=*inside\n@done\n"),
        ("exb-callee.ks", "*inside\n@item quick \\\n tail=line\n@return\n"),
    ]);
    rt.tick(16, InputFrame::default()).unwrap();
    assert!(rt.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("exb save passed"));
}

#[test]
fn reparenting_precedes_same_tick_subtree_invalidation() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(), root = new Layer(w, null);
        var oldParent = new Layer(w, root), nextParent = new Layer(w, root);
        var child = new Layer(w, oldParent);
        child.parent = nextParent;
        invalidate oldParent;
        invalidate child;
    "#, &[]);
    rt.tick(16, InputFrame::default()).unwrap();
}

#[test]
fn attached_overlays_follow_existing_absolute_siblings() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(); w.visible = true;
        var base = new Layer(w, null); base.visible = true;
        var portrait = new Layer(w, base); portrait.visible = true;
        var dialogue = new Layer(w, base); dialogue.visible = true;
        portrait.absolute = 1000;
        dialogue.absolute = 2000;
        var preview = new Layer(w, base); preview.visible = true;
        var stash = new Layer(w, base);
        var menu = new Layer(w, stash); menu.visible = true;
        menu.absolute = -20;
        if (preview.absolute != 2001 || preview.order != 2) throw "new preview was hidden behind the scene";
        preview.absolute = -50;
        preview.parent = base;
        if (preview.absolute != 2003 || preview.order != 3) throw "reattached preview did not rise";
        menu.parent = base;
        if (menu.absolute != 2004 || menu.order != 4) throw "moved menu was hidden behind the scene";
    "#, &[]);
    rt.tick(16, InputFrame::default()).unwrap();
    let layers = &rt.host.engine.layers;
    let order = |id| layers.get(ClientId(1), id).unwrap().order;
    assert!(order(4) < order(6));
    assert!(order(6) < order(8));
    assert!(order(8) < order(12));
}

#[test]
fn d2dm_destination_edges_are_scaled_once_in_canvas_coordinates() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(); w.visible = true;
        Plugins.link("DrawDeviceD2Dm.dll"); w.drawDevice = new DrawDeviceD2D();
        var primary = new Layer(w, null), view = new Layer(w, null);
        w.setZoom(3, 4); view.setSize(32, 16);
        view.viewState.setRect(3, 6, 51, 30, 0);
        view.viewState.order = -1; view.viewState.opacity = 128;
    "#, &[]);
    rt.tick(16, InputFrame::default()).unwrap();
    let main = rt.host.engine.layers.get(ClientId(1), 2).unwrap();
    let view = rt.host.engine.layers.get(ClientId(1), 4).unwrap();
    assert_eq!(view.rect, [4.0, 8.0, 32.0, 16.0]);
    assert_eq!((view.transform.scale_x, view.transform.scale_y), (2.0, 2.0));
    assert_eq!(view.opacity, 128);
    assert!(view.visible && view.order < main.order);
}

const SCENE: &str = r#"
Debug.message("boot", System.getTickCount());
Storages.addAutoPath("image/");
Scripts.execStorage("system/lib.tjs");
var win = new Window();
win.setInnerSize(640, 480);
var base = new Layer(win, null);
base.fillRect(0, 0, base.imageWidth, base.imageHeight, 0xff203040);
class Sprite extends Layer {
    var clicks = 0;
    function Sprite(w, p) { super.Layer(w, p); }
    function onClick(x, y) { clicks++; Debug.message("click", x, y, clicks); }
}
var chara = new Sprite(win, base);
chara.loadImages("chara");
chara.setPos(100, 50);
chara.visible = true;
chara.opacity = 200;
var panel = new Layer(win, base);
panel.setImageSize(120, 60);
panel.setSizeToImageSize();
panel.colorRect(0, 0, 120, 60, 0x00ff00, 128);
panel.setPos(300, 300);
panel.visible = true;
global.ticks = 0;
var t = new Timer(function() { ticks++; chara.left += 10; if (ticks == 3) t.enabled = false; }, "");
t.interval = 100;
t.enabled = true;
win.visible = true;
Debug.message("ready", helper(2));
"#;

#[test]
fn tjs_layers_timers_and_clicks_drive_engine_owned_nodes() {
    let (_t, mut r) = fixture(
        SCENE,
        &[("system/lib.tjs", "function helper(x) { return x * 21; }")],
    );
    wait_for_startup_log(&mut r, InputFrame::default(), "ready, 42");
    let diag = r.inspect()["sessions"][0]["native"].clone();
    let log = diag["log_tail"].to_string();
    assert!(log.contains("ready, 42"), "{diag}");
    assert_eq!(diag["layers"], 3);

    let client = ClientId(1);
    let layers = &r.host.engine.layers;
    // Primary container covers the window; chara and panel are its children.
    let primary = layers.get(client, 2).unwrap();
    assert_eq!(primary.rect, [0., 0., 640., 480.]);
    assert!(primary.visible);
    let chara = layers.get(client, 4).unwrap();
    assert_eq!(chara.parent, Some(2));
    assert_eq!(chara.rect, [100., 50., 40., 20.]);
    assert_eq!(chara.opacity, 200);
    assert!(chara.order[0] > primary.order[0]);
    // The image lives in an engine canvas surface, not a VM framebuffer.
    let surface = r.host.engine.canvases.surface(client, 2).unwrap();
    assert_eq!([surface.width, surface.height], [40, 20]);
    let json = serde_json::to_string(&surface.nodes).unwrap();
    assert!(json.contains("image/Chara.png"), "{json}");

    // Timer fires on the engine clock and is disabled by its own handler.
    for ms in [100, 200, 300, 400, 500] {
        r.tick(ms, InputFrame::default()).unwrap();
    }
    assert_eq!(r.host.engine.layers.get(client, 4).unwrap().rect[0], 130.);

    // A click inside the sprite reaches the script subclass with local coordinates.
    let at = |down| InputFrame {
        pointer_x: 135,
        pointer_y: 55,
        buttons_down: if down { buttons::MOUSE_LEFT } else { 0 },
        buttons_pressed: if down { buttons::MOUSE_LEFT } else { 0 },
        ..Default::default()
    };
    r.tick(600, at(true)).unwrap();
    r.tick(616, at(false)).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("click, 5, 5, 1"), "{log}");

    // Engine-owned state is editable without the VM.
    let fill = r.host.engine.layers.frame([640, 480]).unwrap();
    assert!(
        fill.iter()
            .any(|p| matches!(p.paint, Paint::Solid { color } if color == [0, 255, 0, 128]))
    );
}

#[test]
fn bad_async_image_remains_a_catchable_script_error() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(), root = new Layer(w, null), layer = new Layer(w, root);
        try { layer.loadImages("broken.png"); } catch (e) { Debug.message("caught-bad-image"); }
    "#, &[("broken.png", "invalid image")]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "caught-bad-image");
}

#[test]
fn wide_button_strip_can_be_resized_and_copied_from_its_last_cell() {
    let (_dir, mut rt) = fixture(r#"
        var w = new Window(), root = new Layer(w, null);
        var strip = new Layer(w, root), button = new Layer(w, root);
        strip.setImageSize(1664, 100);
        strip.imageWidth = 9984;
        strip.fillRect(8320, 0, 1664, 100, 0xff403020);
        button.setImageSize(1664, 100);
        button.copyRect(0, 0, strip, 8320, 0, 1664, 100);
        Debug.message("last-button-cell-copied");
    "#, &[]);
    rt.tick(16, InputFrame::default()).unwrap();
    let state = rt.inspect();
    assert!(state["sessions"][0]["native"]["log_tail"].to_string().contains("last-button-cell-copied"));
    let strip = rt.host.engine.canvases.surface(ClientId(1), 2).unwrap();
    assert_eq!([strip.width, strip.height], [9984, 100]);
}

#[test]
fn clipped_native_copy_keeps_shared_image_source_for_following_soft_light() {
    let (_dir,mut r)=fixture(r#"
        var w=new Window();var base=new Layer(w,null);
        var a=new Layer(w,base);a.setImageSize(4,4);a.fillRect(0,0,4,4,0x80402010);
        var b=new Layer(w,base);b.setImageSize(4,4);b.fillRect(0,0,4,4,0xffc08040);
        a.setClip(1,1,2,2);a.copyRect(0,0,b,0,0,4,4);a.setClip();
        a.setImageSize(4,4);a.setImageSize(5,5);a.setImageSize(4,4);
        a.fillRect(0,0,1,1,0x80602010);
        a.face=dfOpaque;a.holdAlpha=true;a.fillRect(0,0,1,1,0x00402010);a.face=dfAuto;
        a.holdAlpha=true;a.operateRect(0,0,b,0,0,4,4,20,128);
        Debug.message('clipped-soft-light-complete');
    "#,&[]);
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
    loop {
        r.tick(16,InputFrame::default()).unwrap();
        let state=r.inspect();
        if state["sessions"][0]["native"]["log_tail"].to_string().contains("clipped-soft-light-complete") {
            break;
        }
        assert!(std::time::Instant::now()<deadline,"native image worker failed to complete");
        std::thread::yield_now();
    }
    let surface=r.host.engine.canvases.surface(ClientId(1),2).unwrap();
    let [crysirror_scene::canvas::CanvasNode::Draw { layer }] = surface.nodes.as_slice() else {
        panic!("shared worker result must replace the native surface");
    };
    let Paint::Image { asset, .. } = &layer.paint else { panic!("processed image absent") };
    let image=r.assets.surface(ClientId(1),asset).expect("engine owns processed pixels");
    assert_eq!(image.rgba[3],128,"clipped copy changed pixels outside its clip");
    assert_eq!(image.rgba[(4+1)*4+3],255,"native clip was lost before SoftLight");
}

#[test]
fn copy_rect_resolves_native_faces_and_only_opaque_face_holds_alpha() {
    for (kind, face, hold, expected_alpha) in [
        (2, 0, true, 64), (2, 4, true, 64), (2, 128, true, 64),
        (13, 128, true, 64), (1, 128, true, 128),
        (2, 1, true, 128), (2, 1, false, 64),
    ] {
        let source = format!(r#"
            var w=new Window();var base=new Layer(w,null);
            var a=new Layer(w,base);a.setImageSize(1,1);a.fillRect(0,0,1,1,0x80000000);
            var b=new Layer(w,base);b.setImageSize(1,1);b.fillRect(0,0,1,1,0x40ff00ff);
            a.type={kind};a.face={face};a.holdAlpha={hold};
            a.copyRect(0,0,b,0,0,1,1);
            a.type=ltAlpha; // Inspect stored pixels through the shared straight-alpha worker.
            a.adjustGamma(2,0,255,2,0,255,2,0,255);
            Debug.message("face-copy-published");
        "#);
        let (_dir, mut r) = fixture(&source, &[]);
        let until=std::time::Instant::now()+std::time::Duration::from_secs(10);
        loop {
            r.tick(16,InputFrame::default()).unwrap();
            if r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("face-copy-published") {break;}
            assert!(std::time::Instant::now()<until);
            std::thread::yield_now();
        }
        let surface=r.host.engine.canvases.surface(ClientId(1),2).unwrap();
        let [crysirror_scene::canvas::CanvasNode::Draw { layer }] = surface.nodes.as_slice()
            else {panic!("image worker did not publish face={face}");};
        let Paint::Image {asset,..}=&layer.paint else {panic!("processed resource missing");};
        let image=r.assets.surface(ClientId(1),asset).unwrap();
        assert_eq!(&image.rgba[..],&[255,0,255,expected_alpha],
            "kind={kind},face={face},hold={hold}");
    }
}

fn failure(r: &mut Runtime) -> String {
    assert!(r.tick(0, InputFrame::default()).is_err());
    r.inspect()["sessions"][0]["native"]["error"].to_string()
}

#[test]
fn unsupported_natives_fail_visibly() {
    // Layer.getMainPixel is mapped (shared resident pixel lookup), so it no
    // longer serves as the unmapped-native example.
    let (_t, mut r) = fixture(r#"Plugins.link("nosuchplugin.dll");"#, &[]);
    let e = failure(&mut r);
    assert!(e.contains("native DLLs are never loaded"), "{e}");

    // The inner size is script state; only an impossible size fails.
    let (_t, mut r) = fixture(r#"var w = new Window(); w.setInnerSize(0, 500);"#, &[]);
    let e = failure(&mut r);
    assert!(e.contains("Window inner size"), "{e}");
    let (_t, mut r) = fixture(
        r#"var w = new Window(); w.innerWidth = 800; w.innerHeight = 500;
           if (w.innerWidth != 800 || w.innerHeight != 500) throw new Exception("inner size");"#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
}

#[test]
fn shift_jis_scripts_and_case_insensitive_storage() {
    let (sjis, _, _) = encoding_rs::SHIFT_JIS
        .encode("Debug.message(\"吉里吉里\", Storages.isExistentStorage(\"IMAGE/chara.PNG\"));");
    let t = tempfile::tempdir().unwrap();
    let game = t.path().join("assets/game");
    std::fs::create_dir_all(game.join("image")).unwrap();
    std::fs::write(game.join("startup.tjs"), &*sjis).unwrap();
    png(&game.join("image/Chara.png"), 2, 2, [0, 0, 0, 255]);
    let p: crysirror_runtime::Project = serde_json::from_value(json!({
        "schema": 2, "name": "krkr sjis", "content_revision": "1", "canvas": [640, 480], "assets": "assets",
        "clients": [{"name": "native", "adapter": "krkr", "game": "s", "config": {"root": "game", "canvas": [640, 480]}}]
    }))
    .unwrap();
    std::fs::write(
        t.path().join("project.json"),
        serde_json::to_vec(&p).unwrap(),
    )
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut r = Runtime::with_registry(
        p,
        &t.path().join("project.json"),
        &t.path().join("state"),
        registry,
    )
    .unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("吉里吉里, 1"), "{log}");
}

#[test]
fn nominal_font_height_uses_absolute_height_and_rejects_unmapped_styles() {
    let (_t, mut r) = fixture(
        r#"
        var w = new Window(); var l = new Layer(w, null);
        l.font.height = -37;
        Debug.message("heights", l.font.getTextHeight("A"), l.font.getTextHeight(""));
    "#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("heights, 37, 37"), "{log}");
    let (_t, mut r) = fixture(
        r#"
        var w = new Window(); var l = new Layer(w, null);
        l.font.italic = true; l.drawText(0, 0, "A", 0xffffff);
    "#,
        &[],
    );
    assert!(failure(&mut r).contains("Font.italic"));
}

#[test]
#[ignore = "requires licensed runtime font in CRYSIRROR_TEST_FONT; no font bundled"]
fn font_width_and_canvas_text_share_engine_font_resources() {
    let (_t, mut r) = fixture(
        r#"
        var w = new Window(); var l = new Layer(w, null);
        l.font.height = 24;
        Debug.message("width", l.font.getTextWidth("AVATAR"), l.font.getTextWidth(""));
        l.drawText(5, 10, "AVATAR", 0xffffff);
    "#,
        &[],
    );
    let bytes = std::fs::read(std::env::var_os("CRYSIRROR_TEST_FONT").unwrap()).unwrap();
    r.host.text.add_font("default", bytes.clone()).unwrap();
    r.assets.text.add_font("default", bytes).unwrap();
    let raster = r.assets.text.outline_em_metrics("default", 24.).unwrap();
    let expected = r
        .assets
        .text
        .measure_simple("default", raster.line_height, "AVATAR")
        .unwrap()
        .advance
        .round() as i64;
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains(&format!("width, {expected}, 0")), "{log}");
    let surface = r.host.engine.canvases.surface(ClientId(1), 1).unwrap();
    let nodes = serde_json::to_string(&surface.nodes).unwrap();
    assert!(nodes.contains("AVATAR"));
    assert!(nodes.contains("simple-horizontal-unwrapped-v1"));
    assert!(r.host.text_measurement(ClientId(999)).is_err());
}

#[test]
fn menu_plugin_routes_native_objects_to_shared_ui_and_dispatches_clicks() {
    let (_t, mut r) = fixture(
        r#"
        Plugins.link("plugin/MENU.dll"); Plugins.link("menu.dll");
        Debug.message("plugin",Plugins.getStatus("menu.dll").kind,Plugins.getList().count);
        var w=new Window();w.visible=true;
        var root=new MenuItem(w,"File(&F)");w.menu.add(root);
        class Choice extends MenuItem {
            function Choice(w,c) {super.MenuItem(w,c);}
            function onClick(){Debug.message("native_menu_click",caption,checked);}
        }
        var fast=new Choice(w,"Fast");fast.radio=true;fast.group=1;fast.checked=true;root.add(fast);
        var slow=new Choice(w,"Slow");slow.radio=true;slow.group=1;root.add(slow);
        var removed=new MenuItem(w,"Removed");root.add(removed);invalidate removed;
        Debug.message("children",root.children.count);
        Debug.message("unload",Plugins.unlink("menu.dll"));
    "#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
    let spec = r.host.engine.ui.menus.get(1, 1).unwrap();
    assert_eq!(spec.items[0].label, "File");
    assert!(spec.items[0].children[0].checked);
    assert!(!spec.items[0].children[1].checked);
    let click = |x, y| InputFrame {
        pointer_x: x,
        pointer_y: y,
        buttons_pressed: buttons::MOUSE_LEFT,
        ..Default::default()
    };
    r.tick(16, click(20, 10)).unwrap();
    r.tick(32, InputFrame::default()).unwrap();
    r.tick(48, click(20, 60)).unwrap();
    r.tick(64, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("plugin, engine_facade, 1"), "{log}");
    assert!(log.contains("children, 2"), "{log}");
    assert!(log.contains("native_menu_click, Slow, 1"), "{log}");
    assert!(log.contains("unload, 0"), "{log}");
    let spec = r.host.engine.ui.menus.get(1, 1).unwrap();
    assert!(!spec.items[0].children[0].checked);
    assert!(spec.items[0].children[1].checked);
}

#[test]
fn configured_plugin_shell_only_registers_and_never_exports_a_fake_capability() {
    let (t, _) = fixture(
        r#"
        Debug.message("available",CanLoadPlugin("optional.dll"),CanLoadPlugin("unknown.dll"));
        Plugins.link("optional.dll");
        Debug.message("shell",Plugins.getStatus("optional.dll").kind,Plugins.getStatus("optional.dll").capability);
        Debug.message("unlink",Plugins.unlink("optional.dll"),Plugins.unlink("optional.dll"));
        Debug.message("export",typeof global.OptionalRenderer);
    "#,
        &[],
    );
    let path = t.path().join("project.json");
    let mut p: crysirror_runtime::Project =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    p.clients[0].config["plugin_shells"] = json!(["OPTIONAL.dll"]);
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut r = Runtime::with_registry(p, &path, &t.path().join("state2"), registry).unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("available, 1, 0"), "{log}");
    assert!(log.contains("shell, registration_only"), "{log}");
    assert!(log.contains("unlink, 1, 0"), "{log}");
    assert!(log.contains("export, undefined"), "{log}");
}

#[test]
fn kag_parser_preserves_native_tags_callbacks_control_flow_and_shared_draws() {
    let (_t, mut r) = fixture(
        r#"
Plugins.link('KAGParser.dll');
global.score=7;
class P extends KAGParser {
 function P(){super.KAGParser();ignoreCR=true;}
 function onLabel(name,page){Debug.message('label',name);}
 function onScript(script,name,line){Scripts.exec(script,name,line);return true;}
}
var p=new P();p.loadScenario('first.ks');
var w=new Window();var l=new Layer(w,null);
var item=p.getNextTag();if(item.tagname!='item'||item.x!='9')throw new Exception('macro attribute');
item=p.getNextTag();if(item.x!='7')throw new Exception('expression attribute');
item=p.getNextTag();if(item.x!='sub')throw new Exception('call');
item=p.getNextTag();if(item.x!='after')throw new Exception('return');
if(p.getNextTag()!==void||score!=42)throw new Exception('script/EOF');
l.fillRect(0,0,l.imageWidth,l.imageHeight,0xff123456);
if(Plugins.getStatus('KAGParser.dll').kind!='engine_facade')throw new Exception('plugin status');
Debug.message('kag-native-ok');
"#,
        &[(
            "first.ks",
            "*start\n[macro name=m][item x=%value][endmacro]\n[m value=9]\n[if exp=\"score==7\"][item x=&score][else][item x=bad][endif]\n[call target=*sub]\n[item x=after]\n[jump target=*end]\n*sub\n[item x=sub][return]\n*end\n[iscript]\nscore=42;\n[endscript]\n",
        )],
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(
        r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("kag-native-ok")
    );
    assert!(r.host.engine.layers.get(ClientId(1), 2).is_some());
}

#[test]
fn kag_nested_load_callback_keeps_its_label_change_and_unknown_saves_fail_visibly() {
    let (_t, mut r) = fixture(
        r#"
 Plugins.link('KAGParser.dll');
 class P extends KAGParser {function P(){super.KAGParser();ignoreCR=true;} function onScenarioLoaded(name){goToLabel('*chosen');}}
 var p=new P();p.loadScenario('first.ks');
 if(p.getNextTag().value!='chosen')throw new Exception('nested label lost');
 var d=p.store();if(d.callStack.count!=0||d.macroArgs.count!=0||d.curLabel=='')throw new Exception('native store layout');
 Debug.message('kag-reentry-ok');
 "#,
        &[(
            "first.ks",
            "[item value=wrong]\n*chosen\n[item value=chosen]\n",
        )],
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(
        r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("kag-reentry-ok")
    );
}

#[test]
fn async_trigger_uses_shared_turn_fences_cached_posts_cancel_and_zero_interval_timer() {
    let (_t, mut r) = fixture(
        r#"
 global.n=0;
 var a=new AsyncTrigger(function(){n++;Debug.message('fire',n);if(n<3)a.trigger();},'');
 a.cached=true;a.trigger();a.trigger();
 var canceled=new AsyncTrigger(function(){throw new Exception('canceled delivered');},'');canceled.trigger();canceled.cancel();
 var t=new Timer(function(){throw new Exception('zero timer delivered');},'');t.interval=0;t.enabled=true;
 "#,
        &[],
    );
    for n in 1..=3 {
        r.tick(0, InputFrame::default()).unwrap();
        let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        assert!(log.contains(&format!("fire, {n}")));
        assert!(!log.contains(&format!("fire, {}", n + 1)));
    }
}

fn authored_wave() -> Vec<u8> {
    let mut b = b"RIFF".to_vec();
    b.extend(164u32.to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(8000u32.to_le_bytes());
    b.extend(16000u32.to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend(128u32.to_le_bytes());
    for _ in 0..64 {
        b.extend(8192i16.to_le_bytes());
    }
    b
}
#[test]
fn wave_live_seek_and_frequency_keep_the_voice_active() {
    let (dir, mut rt) = fixture(r#"
        var voice = new WaveSoundBuffer(new Window());
        voice.open("line.wav"); voice.looping = true; voice.play();
        voice.frequency = 12000;
        voice.samplePosition = 16;
        if (voice.frequency != 12000 || voice.status != "play") throw "live voice";
        voice.position = 2;
        voice.fade(10000, 180, 120);
        if (voice.volume != 100000) throw "early gain";
        voice.stopFade();
        if (voice.volume != 10000) throw "fade target";
        Debug.message("wave-controls-ready");
    "#, &[]);
    std::fs::write(dir.path().join("assets/game/line.wav"), authored_wave()).unwrap();
    wait_for_startup_log(&mut rt, InputFrame::default(), "wave-controls-ready");
}

#[test]
fn discarded_scripts_eval_runs_the_whole_voice_replay_command() {
    let (dir, mut runtime) = fixture(r#"
        var steps = []; var w = new Window(); var voice = new WaveSoundBuffer(w);
        function mark(n) { steps.add(n); }
        Scripts.eval("mark(1);voice.open('line.wav');voice.play() if true;mark(2);");
        Scripts.evalStorage("actions.tjs");
        Scripts.eval("mark(5) // no final semicolon");
        if (steps.join(",") != "1,2,3,4,5") throw new Exception("truncated replay: " + steps.join(","));
        if (Scripts.eval("20+22") != 42) throw new Exception("expression result missing");
        Debug.message("replay-complete");
    "#, &[]);
    std::fs::write(dir.path().join("assets/game/line.wav"), authored_wave()).unwrap();
    std::fs::write(dir.path().join("assets/game/actions.tjs"), "mark(3);mark(4);").unwrap();
    for _ in 0..240 {
        runtime.tick(16, InputFrame::default()).unwrap();
        if runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("replay-complete") { return; }
    }
    panic!("voice replay did not complete");
}

#[test]
fn held_ctrl_repeats_native_keydown_without_a_new_press_history_entry() {
    let (_dir, mut rt) = fixture(r#"
 class GameWindow extends Window {
   function GameWindow() { super.Window(); }
   function onKeyDown(key, shift) {
     if (key != VK_CONTROL) return;
     if (!(shift & ssCtrl) || !System.getKeyState(key)) throw 'Ctrl level missing';
     if (shift & ssRepeat) {
       if (System.getKeyState(key, false)) throw 'repeat leaked into press history';
       Debug.message('ctrl-held');
     } else {
       if (!System.getKeyState(key, false)) throw 'Ctrl press history missing';
       Debug.message('ctrl-pressed');
     }
   }
   function onKeyUp(key, shift) {
     if (key == VK_CONTROL) Debug.message('ctrl-released');
   }
 }
 var w = new GameWindow();
 w.visible = true;
 Debug.message('ctrl-ready');
 "#, &[]);
    let idle = InputFrame::default();
    let ctrl = InputFrame { buttons_down: buttons::CTRL, ..idle };
    wait_for_startup_log(&mut rt, idle, "ctrl-ready");
    rt.tick(16, ctrl).unwrap();
    rt.tick(480, ctrl).unwrap();
    let log = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log(&rt).matches("ctrl-pressed").count(), 1);
    assert!(!log(&rt).contains("ctrl-held"));
    rt.tick(32, ctrl).unwrap();
    rt.tick(32, ctrl).unwrap();
    assert_eq!(log(&rt).matches("ctrl-held").count(), 2);
    rt.tick(16, idle).unwrap();
    rt.tick(512, idle).unwrap();
    assert_eq!(log(&rt).matches("ctrl-released").count(), 1);
    assert_eq!(log(&rt).matches("ctrl-held").count(), 2);
    rt.tick(16, ctrl).unwrap();
    assert_eq!(log(&rt).matches("ctrl-pressed").count(), 2);
}

#[test]
fn native_sound_parks_the_original_caller_until_shared_resources_and_voice_are_ready() {
    let (d, mut r) = fixture(
        r#"
 var w=new Window();
 class Sound extends WaveSoundBuffer {function Sound(w){super.WaveSoundBuffer(w);}function onStatusChanged(){Debug.message('status',status);}}
 if(!System.getKeyState(17))throw new Exception('initial Ctrl press missing');
 var sound=new Sound(w);sound.open('tone.wav');
 if(System.getKeyState(17))throw new Exception('Ctrl release lost while sound was opening');
 if(!System.getKeyState(17,false) || System.getKeyState(17,false))throw new Exception('Ctrl press history');
 if(sound.totalSamples!=64||sound.frequency!=8000||sound.status!='stop')throw new Exception('open metadata');
 Debug.message('opened');sound.looping=true;sound.volume=50000;sound.play();
 if(sound.status!='play')throw new Exception('voice published early');
 Debug.message('native-audio-ready');
 "#,
        &[],
    );
    std::fs::write(d.path().join("assets/game/tone.wav"), authored_wave()).unwrap();
    r.set_audio_nonblocking(true);
    let pool = r.assets.io_tasks();
    let permits = (0..pool.stats().capacity)
        .map(|_| pool.reserve().unwrap())
        .collect::<Vec<_>>();
    r.tick(0, InputFrame { buttons_down: buttons::CTRL, ..Default::default() }).unwrap();
    let before = r.inspect();
    assert_eq!(before["sessions"][0]["native"]["suspended"], true);
    assert!(
        !before["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("opened")
    );
    for _ in 0..2 {
        r.tick(
            1,
            InputFrame {
                buttons_pressed: 1,
                ..Default::default()
            },
        )
        .unwrap();
    }
    assert_eq!(r.inspect()["sessions"][0]["native"]["queued_input"], 3);
    drop(permits);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut audible = false;
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        audible |= r
            .host
            .channel_audio
            .take_output()
            .iter()
            .any(|s| s[0].abs() > 0.01);
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("native-audio-ready")
            && audible
        {
            break;
        }
        assert!(std::time::Instant::now() < end, "{}", r.inspect());
        std::thread::yield_now();
    }
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log.matches("native-audio-ready").count(), 1);
    assert_eq!(log.matches("status, play").count(), 1);
    assert!(r.host.audio_info(ClientId(1), 0).unwrap().unwrap().looping);
}

#[test]
fn original_dictionary_save_struct_uses_atomic_save_capability_and_original_utf16_format() {
    let (_d, mut r) = fixture(
        r#"
 var data=%[number:42,text:'保存'];
 (Dictionary.saveStruct incontextof data)(System.dataPath+'state.ksd');
 if(!Storages.isExistentStorage(System.dataPath+'state.ksd'))throw new Exception('commit missing');
 var read=Scripts.evalStorage(System.dataPath+'state.ksd');
 if(read.number!=42||read.text!='保存')throw new Exception('original text save roundtrip');
 var denied=false;try{(Dictionary.saveStruct incontextof data)('startup.tjs');}catch(e){denied=true;}if(!denied)throw new Exception('asset write admitted');
 Debug.message('native-file-ready');
 "#,
        &[],
    );
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(0, InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("native-file-ready")
        {
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now();
    }
    let storage = r.host.storage(ClientId(1)).unwrap();
    let b = storage
        .read(
            &crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Save, "state.ksd")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(&b[..2], &[0xff, 0xfe]);
    assert!(
        storage
            .read(
                &crysirror_core::path::VfsPath::new(
                    crysirror_core::path::Mount::Asset,
                    "game/startup.tjs"
                )
                .unwrap()
            )
            .unwrap()
            .starts_with(b"\n var data")
    );
}

#[test]
fn parser_callback_can_commit_and_read_native_settings() {
    let (_dir, mut runtime) = fixture(r#"
        var parser = new KAGParser();
        parser.ignoreCR = true;
        parser.loadScenario('settings.ks');
        if (parser.getNextTag().tagname != 'done') throw 'parser continuation';
        if (!Storages.isExistentStorage(System.dataPath + 'settings.ksd')) throw 'callback not run';
        Debug.message('settings callback committed');
    "#, &[("settings.ks", r#"[iscript]
        var state = %[fullscreen:false];
        var path = System.dataPath + 'settings.ksd';
        (Dictionary.saveStruct incontextof state)(path, 'z');
        if (Scripts.evalStorage(path).fullscreen != false) throw 'settings not committed';
[endscript]
[done]
"#)]);
    runtime.tick(0, InputFrame::default()).unwrap();
    assert!(runtime.inspect()["sessions"][0]["native"]["log_tail"]
        .to_string().contains("settings callback committed"));
}

#[test]
fn parser_save_uses_original_dictionary_fields_and_reloads_a_label_instead_of_exact_runtime_cursor()
{
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('KAGParser.dll');var p=new KAGParser();p.ignoreCR=true;p.loadScenario('first.ks');
 var save=p.store();if(save.snapshot!==void||save.storageName!='first.ks'||save.macroArgs.count!=0||save.callStack.count!=0)throw new Exception('native layout');
 if(p.getNextTag().value!='first')throw new Exception('first');if(p.getNextTag().value!='second')throw new Exception('second');
 p.restore(save);if(p.getNextTag().value!='first')throw new Exception('native rewind');
 var m=p.macros;(Dictionary.assign incontextof m)(%[hello:'[item value=macro][macropop]']);
 if(p.getNextTag().value!='second')throw new Exception('second replay');
 if(p.getNextTag().value!='macro')throw new Exception('live macro dictionary');
 m.hello='[item value=updated][macropop]';
 if(p.getNextTag().value!='updated'||p.macros!==m)throw new Exception('updated macro dictionary');
 delete m.hello;
 if(p.getNextTag().tagname!='hello')throw new Exception('deleted macro definition still expanded');
 Debug.message('native-parser-save-ready');
 "#,
        &[(
            "first.ks",
            "*start\n[item value=first][item value=second][hello][hello][hello]\n",
        )],
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(
        r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("native-parser-save-ready")
    );
}

#[test]
fn native_regions_reparent_visibility_and_identity_gamma_use_shared_state() {
    let (_d, mut r) = fixture(
        r#"
    var w=new Window();var root=new Layer(w,null);
    var a=new Layer(w,root);var b=new Layer(w,root);var child=new Layer(w,a);
    root.visible=true;a.visible=true;b.visible=true;child.visible=true;
    b.left=100;child.setImageSize(40,40);child.setSizeToImageSize();
    child.face=dfProvince;child.fillRect(0,0,40,40,0);child.fillRect(2,3,8,9,7);
    if(child.getProvincePixel(3,4)!=7||child.getProvincePixel(0,0)!=0)throw new Exception('region mismatch');
    child.face=dfAuto;child.fillRect(0,0,40,40,0xff123456);
    child.parent=b;
    if(child.parent!==b||a.children.count!=0||b.children.count!=1)throw new Exception('reparent mismatch');
    if(!child.nodeVisible)throw new Exception('visible ancestry');
    b.visible=false;if(child.nodeVisible)throw new Exception('hidden ancestry');b.visible=true;
    b.enabled=false;if(child.nodeEnabled)throw new Exception('disabled ancestry');b.enabled=true;
    var bad=false;try{b.parent=child;}catch(e){bad=true;}if(!bad)throw new Exception('cycle admitted');
    child.adjustGamma();child.adjustGamma(1,0,255,1,0,255,1,0,255);
    bad=false;try{child.adjustGamma(0);}catch(e){bad=true;}if(!bad)throw new Exception('invalid gamma silently accepted');
    Debug.message('native-region-tree-ok');
    "#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(
        r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("native-region-tree-ok")
    );
    let child = r.host.engine.layers.get(ClientId(1), 8).unwrap();
    assert_eq!(child.parent, Some(6));
    assert!(child.visible);
}

#[test]
fn native_hit_filter_uses_super_work_flag_and_disabled_hit_blocks_fallthrough() {
    let (_d, mut r) = fixture(
        r#"
    global.block=false;global.presses=0;
    class W extends Window { function W(){super.Window();} function onKeyDown(k,s){block=true;global.top.enabled=false;} }
    class Button extends Layer {function Button(w,p){super.Layer(w,p);}function onMouseDown(x,y,b,s){presses++;Debug.message('background-press',presses);} }
    class Filter extends Layer {function Filter(w,p){super.Layer(w,p);}function onHitTest(x,y,b){super.onHitTest(x,y,block);return !block;} }
    var w=new W();var root=new Layer(w,null);root.visible=true;
    var back=new Button(w,root);back.setImageSize(40,40);back.setSizeToImageSize();back.fillRect(0,0,40,40,0xff000000);back.visible=true;
    var top=new Filter(w,root);top.setImageSize(40,40);top.setSizeToImageSize();top.fillRect(0,0,40,40,0xff000000);top.visible=true;
    w.visible=true;
    "#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
    let click = InputFrame {
        buttons_pressed: buttons::MOUSE_LEFT,
        pointer_x: 5,
        pointer_y: 5,
        ..Default::default()
    };
    r.tick(1, click).unwrap();
    let log = || r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log().contains("background-press, 1"));
    r.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            pointer_x: 5,
            pointer_y: 5,
            ..Default::default()
        },
    )
    .unwrap();
    r.tick(1, click).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(!log.contains("background-press, 2"));
}

#[test]
fn transparent_assets_stay_lazy_in_hidden_layers_and_prepare_before_real_alpha_hit(){
    let (d,mut r)=fixture(r#"
        global.presses=0;
        class Button extends Layer {function Button(w,p){super.Layer(w,p);}function onMouseDown(x,y,b,s){presses++;Debug.message('masked-press',presses);}}
        var w=new Window(),root=new Layer(w,null),held=[];
        for(var i=0;i<32;i++){var cached=new Layer(w,root);cached.loadImages('image/mask.png');held.add(cached);}
        var button=new Button(w,root);button.loadImages('image/mask.png');button.visible=true;button.hitType=0;button.hitThreshold=128;
        w.visible=true;Debug.message('hidden-cache-ready');
    "#,&[]);
    image::RgbaImage::from_raw(2,1,vec![255,0,0,255,0,0,0,0]).unwrap()
        .save(d.path().join("assets/game/image/mask.png")).unwrap();
    wait_for_startup_log(&mut r, InputFrame{pointer_x:20,pointer_y:20,..Default::default()}, "hidden-cache-ready");
    let inspect=r.inspect();
    let native=&inspect["sessions"][0]["native"];
    let waits = native["log_tail"].to_string().matches("TJS VM resource pending").count();
    assert!(waits <= 1, "the 32 hidden copies should share the first metadata preparation");
    assert_eq!(native["suspended"],false);
    r.tick(1,InputFrame{pointer_x:0,pointer_y:0,buttons_pressed:buttons::MOUSE_LEFT,..Default::default()}).unwrap();
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(3);
    loop{
        r.tick(1,InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("masked-press, 1"){break;}
        assert!(std::time::Instant::now()<deadline,"positive-alpha input receipt did not resume");
        std::thread::yield_now();
    }
    r.tick(1,InputFrame{pointer_x:1,pointer_y:0,buttons_pressed:buttons::MOUSE_LEFT,..Default::default()}).unwrap();
    let log=r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log.matches("masked-press, 1").count(),1,"input receipt was delivered more than once");
    assert!(!log.contains("masked-press, 2"),"transparent pixel must fall through");
}

#[test]
fn invalidation_releases_shared_native_voice_even_without_super_finalize() {
    let (d, mut r) = fixture(
        r#"
    class Sound extends WaveSoundBuffer {
      function Sound(){super.WaveSoundBuffer();}
      function finalize(){Debug.message('custom-finalize');}
    }
    var s=new Sound();s.open('tone.wav');s.looping=true;s.play();
    invalidate s;
    Debug.message('sound-invalidated');
    "#,
        &[],
    );
    std::fs::write(d.path().join("assets/game/tone.wav"), authored_wave()).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if log.contains("sound-invalidated") {
            assert!(log.contains("custom-finalize"));
            assert!(r.host.audio_info(ClientId(1), 0).unwrap().is_none());
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now();
    }
}

#[test]
fn native_image_filters_resume_original_tjs_and_publish_shared_resource_pixels() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;
    let (d, mut r) = fixture(
        r#"
    var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);
    l.loadImages('image/effects.png');l.face=dfProvince;l.fillRect(0,0,1,1,9);l.face=dfAuto;l.adjustGamma(2,0,255,2,0,255,2,0,255);
    Debug.message('gamma-ready');l.flipLR();if(l.getProvincePixel(1,0)!=9||l.getProvincePixel(0,0)!=0)throw new Exception('flip province');l.doGrayScale();
    l.visible=true;w.visible=true;Debug.message('shared-image-done');
    "#,
        &[],
    );
    image::RgbaImage::from_raw(2, 1, vec![128, 0, 0, 255, 0, 255, 0, 255])
        .unwrap()
        .save(d.path().join("assets/game/image/effects.png"))
        .unwrap();
    let pool = r.assets.cpu_tasks();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (tx, rx) = std::sync::mpsc::channel();
    let mut jobs = vec![];
    for _ in 0..pool.stats().workers {
        let gate = gate.clone();
        let tx = tx.clone();
        jobs.push(
            pool.spawn(move |_| {
                tx.send(())?;
                let (lock, wake) = &*gate;
                let (value, _) = wake
                    .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |v| !*v)
                    .unwrap();
                anyhow::ensure!(*value, "image gate timeout");
                Ok(())
            })
            .unwrap(),
        );
    }
    for _ in 0..jobs.len() {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    r.tick(0, InputFrame::default()).unwrap();
    let n = &r.inspect()["sessions"][0]["native"];
    assert_eq!(n["suspended"], true);
    assert!(!n["log_tail"].to_string().contains("gamma-ready"));
    r.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )
    .unwrap();
    {
        let (lock, wake) = &*gate;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }
    let end = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if log.contains("shared-image-done") {
            assert_eq!(log.matches("gamma-ready").count(), 1);
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now();
    }
    let asset=canvas_image_asset(&r,2);
    assert!(asset.starts_with("__image_resource/"));
    let surface = r
        .assets
        .surface(ClientId(1), &asset)
        .unwrap();
    assert_eq!(&*surface.rgba, &[182, 182, 182, 255, 38, 38, 38, 255]);
    assert_eq!(
        r.inspect()["sessions"][0]["native"]["owns_framebuffer"],
        false
    );
    let frozen=r.assets.freeze_surfaces();
    r.host.submit_engine(ClientId(1),1,&serde_json::to_vec(&json!({"canvases":[
        {"op":"hide","layer":5},{"op":"destroy","id":2}
    ]})).unwrap()).unwrap();
    r.tick(1,InputFrame::default()).unwrap();
    assert!(r.assets.surface(ClientId(1),&asset).is_none(),"destroyed logical image must release retired live catalog entry");
    assert_eq!(frozen.surface(ClientId(1),&asset).unwrap().rgba,surface.rgba,
        "already-admitted immutable view owns its old generation");
    drop(jobs);
}

#[test]
fn piled_copy_waits_for_on_paint_and_keeps_screen_layers_in_the_snapshot() {
    use crysirror_scene::layer::{Blend, Paint};
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link('layerExBTOA.dll');
        var w=new Window(), root=new Layer(w,null);
        var source=new Layer(w,root), child=new Layer(w,source);
        var mask=new Layer(w,root), screen=new Layer(w,source), dest=new Layer(w,root);
        w.visible=true;
        source.setSize(4,4);source.fillRect(0,0,4,4,0xff203040);
        child.setSize(4,4);child.fillRect(0,0,4,4,0xff123456);child.visible=true;
        mask.setSize(4,4);mask.fillRect(0,0,4,4,0x40ffffff);
        screen.setSize(4,4);screen.fillRect(0,0,4,4,0x80706050);
        screen.type=ltPsScreen;screen.visible=true;
        dest.setSize(4,4);dest.visible=true;dest.hitType=htProvince;
        global.paintSteps='';
        child.onPaint=function() {
            global.paintSteps+='before,';
            this.clipAlphaRect(0,0,mask,0,0,4,4,0);
            global.paintSteps+='after';
        };
        child.callOnPaint=true;
        dest.piledCopy(0,0,source,0,0,4,4);
        if(global.paintSteps!='before,after')throw new Exception('snapshot before paint completion or callback replay');
        Debug.message('painted-snapshot-complete');
        "#,
        &[],
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        runtime.tick(1, InputFrame::default()).unwrap();
        if runtime.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("painted-snapshot-complete")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "snapshot did not complete");
        std::thread::yield_now();
    }
    let asset = canvas_image_asset(&runtime, 3);
    let clipped = runtime.assets.surface(ClientId(1), &asset).unwrap();
    assert_eq!(&clipped.rgba[..4], &[0x12, 0x34, 0x56, 64]);
    assert!(runtime.host.engine.layers.frame([32, 32]).unwrap().iter().any(|primitive| {
        matches!(&primitive.paint, Paint::Snapshot { layers, .. }
            if layers.iter().any(|layer| layer.blend == Blend::AtopScreen))
    }), "frozen scene lost its screen layer");
}

#[test]
fn native_alpha_clip_resumes_once_and_uses_shared_pair_pixels(){
    let (_t,mut r)=fixture(r#"
        Plugins.link('layerExBTOA.dll');
        if(Plugins.getStatus('layerExBTOA.dll').kind!='engine_facade')throw new Exception('alpha clip facade absent');
        var w=new Window(),root=new Layer(w,null),d=new Layer(w,root),s=new Layer(w,root);
        d.setImageSize(3,1);d.fillRect(0,0,3,1,0x80123456);
        s.setImageSize(3,1);s.fillRect(0,0,3,1,0x40aabbcc);
        d.setClip(1,0,1,1);
        var result=d.clipAlphaRect(0,0,s,-1,0,4,1,0);
        if(result!==void)throw new Exception('clipAlphaRect result');
        Debug.message('native-alpha-pair-complete');
    "#,&[]);
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(3);
    loop{
        r.tick(1,InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("native-alpha-pair-complete"){break;}
        assert!(std::time::Instant::now()<deadline,"native pair did not complete");std::thread::yield_now();
    }
    let log=r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log.matches("native-alpha-pair-complete").count(),1);
    let asset=canvas_image_asset(&r,2);let image=r.assets.surface(ClientId(1),&asset).unwrap();
    assert_eq!(&*image.rgba,&[0x12,0x34,0x56,128,0x12,0x34,0x56,32,0x12,0x34,0x56,128]);
}

#[test]
fn layer_ex_raster_plugin_routes_real_copy_to_shared_image_worker() {
    let (d, mut r) = fixture(
        r#"
 Plugins.link('layerExRaster.dll');
 var w=new Window();var root=new Layer(w,null);var src=new Layer(w,root);src.loadImages('image/raster.png');
 var dst=new Layer(w,root);dst.setImageSize(5,2);dst.copyRaster(src,3,4,4,1);
 if(Plugins.getStatus('layerExRaster.dll').kind!='engine_facade')throw new Exception('fake raster plugin');
 Debug.message('raster-facade-ready');
 "#,
        &[],
    );
    let mut image = image::RgbaImage::new(5, 2);
    for (i, p) in image.pixels_mut().enumerate() {
        *p = image::Rgba([(i as u8 + 1) * 10, 0, 0, 255]);
    }
    image
        .save(d.path().join("assets/game/image/raster.png"))
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("raster-facade-ready")
        {
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now();
    }
    let asset=canvas_image_asset(&r,3);
    let image = r
        .assets
        .surface(ClientId(1), &asset)
        .unwrap();
    assert_eq!(
        image.rgba.chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>(),
        [20, 30, 40, 50, 255, 255, 255, 60, 70, 80]
    );
    assert_eq!(image.rgba[19], 0);
    assert_eq!(image.rgba[23], 0);
}

#[test]
fn native_default_directory_changes_scoped_resolution_and_rejects_unknown_media() {
    let (d, mut r) = fixture(
        r#"
    Storages.setDefaultPath('system/');
    if(Storages.getFullPath('local.tjs')!='file://./system/local.tjs')throw new Exception('default path');
    Scripts.execStorage('local.tjs');
    var bad=false;try{Storages.setDefaultPath('missing-delimiter');}catch(e){bad=true;}if(!bad)throw new Exception('delimiter');
    bad=false;try{Storages.setDefaultPath('bres://./');}catch(e){bad=true;}if(!bad)throw new Exception('unknown media');
    if(Storages.getFullPath('local.tjs')!='file://./system/local.tjs')throw new Exception('failed mutation');
    Storages.setDefaultPath('file://./');
    if(Storages.getFullPath('local.tjs')!='file://./local.tjs')throw new Exception('root reset');
    Debug.message('scoped-directory-done');
    "#,
        &[],
    );
    std::fs::create_dir_all(d.path().join("assets/game/system")).unwrap();
    std::fs::write(
        d.path().join("assets/game/system/local.tjs"),
        "Debug.message('relative-script-loaded');",
    )
    .unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("relative-script-loaded") && log.contains("scoped-directory-done"));
}

#[test]
fn native_archive_uris_resolve_only_previously_mounted_client_containers() {
    use crysirror_core::vfs::{MemoryProvider, VfsProvider};
    use std::sync::Arc;
    struct Container(MemoryProvider);
    impl VfsProvider for Container {
        fn kind(&self) -> &'static str {
            "synthetic-container"
        }
        fn container_source(&self) -> Option<&str> {
            Some("game/data.xp3")
        }
        fn read(&self, p: &str) -> crysirror_core::Result<Vec<u8>> {
            self.0.read(p)
        }
        fn exists(&self, p: &str) -> bool {
            self.0.exists(p)
        }
        fn list(&self) -> crysirror_core::Result<Vec<String>> {
            self.0.list()
        }
    }
    let (_d, mut r) = fixture(
        r#"
      Storages.setDefaultPath('data.xp3>');
      if(Storages.getFullPath('next.tjs')!='file://./data.xp3>next.tjs')throw new Exception('archive uri');
      Scripts.execStorage('next.tjs');
      var bad=false;try{Storages.setDefaultPath('file://./absent.xp3>');}catch(e){bad=true;}
      if(!bad)throw new Exception('unmounted archive admitted');
      Storages.setDefaultPath('file://./');Storages.addAutoPath('data.xp3>');Scripts.execStorage('next.tjs');
      Storages.removeAutoPath('data.xp3>');
      Debug.message('container-uris-done');
    "#,
        &[],
    );
    let mut provider = MemoryProvider::new();
    provider
        .insert("next.tjs", b"Debug.message('container-loaded');".to_vec())
        .unwrap();
    r.mount_provider(ClientId(1), "game/container", Arc::new(Container(provider)))
        .unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("container-uris-done"));
    assert_eq!(log.matches("container-loaded").count(), 2);
}

#[test]
fn layer_draw_text_filters_control_chars_and_keeps_multiline_rejection() {
    let (_t, mut r) = fixture(
        r#"
        var w = new Window();
        var root = new Layer(w, null);
        var l = new Layer(w, root);
        l.setImageSize(64, 32);
        l.setSizeToImageSize();
        l.font.bold = true;
        l.drawText(0, 0, "\x08", 0xffffff, 255, true, 128, 0x000000, 1, 1, 1);
        l.drawText(0, 0, "\x08", 0xffffff);
        Debug.message("krkr-ctrl-draw-ok");
    "#,
        &[],
    );
    r.tick(0, InputFrame::default()).unwrap();
    let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("krkr-ctrl-draw-ok"), "{log}");
    let surface = r.host.engine.canvases.surface(ClientId(1), 2).unwrap();
    let nodes = serde_json::to_string(&surface.nodes).unwrap();
    assert!(!nodes.contains("glyph_run") && !nodes.contains("\"text\""), "{nodes}");

    let (_t, mut bad) = fixture(
        r#"
        var w = new Window();
        var l = new Layer(w, null);
        l.drawText(0, 0, "A\nB", 0xffffff);
    "#,
        &[],
    );
    assert!(failure(&mut bad).contains("multiline Layer.drawText"));
}

#[test]
fn layer_draw_text_bold_and_shadow_strip_control_glyphs_before_scene_validation() {
    use crysirror_core::service::{SimpleTextPlacement, TextExtent, TextMeasurement};
    use crysirror_krkr::{host::KrkrHost, natives};
    use crysirror_scene::{EngineSystems, ServiceBatch, canvas::CanvasNode};
    use crysirror_tjs2::runtime::Runtime;
    use std::sync::{Arc, Mutex};

    struct RecordingMeasurement(Mutex<Vec<String>>);
    impl TextMeasurement for RecordingMeasurement {
        fn measure_simple(&self, _font: &str, size: f32, text: &str) -> crysirror_core::Result<TextExtent> {
            Ok(TextExtent {
                advance: text.chars().count() as f32 * size * 0.5,
                line_height: size.max(1.),
                ascent: size * 0.8,
                descent: -size * 0.2,
            })
        }
        fn position_simple(&self, _font: &str, size: u16, text: &str) -> crysirror_core::Result<Vec<SimpleTextPlacement>> {
            self.0.lock().unwrap().push(text.to_owned());
            let step = f32::from(size) * 0.5;
            Ok(text
                .chars()
                .enumerate()
                .map(|(i, character)| SimpleTextPlacement {
                    character,
                    baseline: [i as f32 * step, f32::from(size) * 0.8],
                })
                .collect())
        }
    }

    let seen = Arc::new(RecordingMeasurement(Mutex::new(Vec::new())));
    let mut host = KrkrHost::new([128, 64], "default".into());
    let measurement: Arc<dyn TextMeasurement> = seen.clone();
    host.text_measurement = Some(measurement);
    let mut rt = Runtime::with_host(host);
    natives::install(&mut rt);
    natives::run_source(
        &mut rt,
        "control-glyph.tjs",
        r#"
            var w = new Window();
            var root = new Layer(w, null);
            var l = new Layer(w, root);
            l.setImageSize(128, 64);
            l.setSizeToImageSize();
            l.font.bold = true;
            l.drawText(0, 0, "\x08", 0xffffff, 255, true, 128, 0x000000, 1, 1, 1);
            l.drawText(0, 0, "A" + "\x08" + "B", 0xffffff, 255, true, 128, 0x000000, 1, 1, 1);
        "#,
        None,
    )
    .unwrap();
    rt.host_mut().sync().unwrap();

    let mut engine = EngineSystems::default();
    for batch in std::mem::take(&mut rt.host_mut().batches) {
        let batch: ServiceBatch = serde_json::from_value(serde_json::to_value(&batch).unwrap()).unwrap();
        engine.submit(ClientId(1), &batch).unwrap();
    }

    assert_eq!(*seen.0.lock().unwrap(), vec!["AB".to_owned()]);
    let surface = engine.canvases.surface(ClientId(1), 2).unwrap();
    let runs: Vec<Vec<char>> = surface
        .nodes
        .iter()
        .filter_map(|node| match node {
            CanvasNode::Draw { layer } => match &layer.paint {
                Paint::GlyphRun { glyphs, .. } => {
                    Some(glyphs.iter().map(|g| g.character).collect())
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(runs.len(), 2, "shadow + main GlyphRun expected for AB");
    assert!(runs.iter().all(|chars| chars == &vec!['A', 'B']), "{runs:?}");
}

#[test]
fn storage_string_arguments_coerce_explicit_void_but_require_an_argument() {
    let (_t, mut r) = fixture(r#"
        if (Storages.chopStorageExt(void) !== "") throw "void extension";
        if (Storages.extractStorageExt(void) !== "") throw "void ext";
        if (Storages.extractStorageName(void) !== "") throw "void name";
        if (Storages.extractStoragePath(void) !== "") throw "void path";
        if (Storages.chopStorageExt("dir.ext/a.png") !== "dir.ext/a") throw "path";
        var rejected = false;
        try { Storages.chopStorageExt(); } catch (e) { rejected = true; }
        if (!rejected) throw "missing argument accepted";
        Debug.message("storage coercion passed");
    "#, &[]);
    r.tick(0, InputFrame::default()).unwrap();
    assert!(r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("storage coercion passed"));
}

#[test]
fn windowex_cursor_uses_engine_input_in_virtual_client_coordinates() {
    let (_t, mut r) = fixture(r#"
        Plugins.link("windowEx.dll");
        class TestWindow extends Window {
            function TestWindow() { super.Window(); setInnerSize(320, 240); visible = true; }
            function onMouseMove(x, y, shift) {
                if (x == 0 && y == 0) return;
                var p = System.getCursorPos();
                var rect = getClientRect();
                if (p.x !== 100 || p.y !== 60) throw "cursor scale";
                if (rect.x !== 0 || rect.y !== 0 || rect.w !== 320 || rect.h !== 240) throw "client geometry";
                Debug.message("cursor snapshot passed");
            }
        }
        var w = new TestWindow();
    "#, &[]);
    r.tick(0, InputFrame::default()).unwrap();
    r.tick(16, InputFrame { pointer_x: 200, pointer_y: 120, ..Default::default() }).unwrap();
    assert!(r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("cursor snapshot passed"));
}

#[test]
fn native_order_modes_preserve_siblings_and_publish_engine_order() {
    let (_t, mut r) = fixture(r#"
        var w = new Window(); w.visible = true;
        var base = new Layer(w, null); base.visible = true;
        var a = new Layer(w, base); a.visible = true;
        var b = new Layer(w, base); b.visible = true;
        var c = new Layer(w, base); c.visible = true;
        if (base.absoluteOrderMode || a.absolute != 0 || b.absolute != 1 || c.absolute != 2) throw "initial order";
        a.absolute = 20;
        if (!base.absoluteOrderMode || a.order != 2 || b.order != 0) throw "absolute order";
        c.absolute = 1;
        if (c.order != 0 || b.order != 1) throw "equal indices insert before";
        base.absoluteOrderMode = false;
        if (a.absolute != 2 || c.absolute != 0) throw "relative indices";
        a.order = 0;
        if (a.order != 0 || c.order != 1 || b.order != 2) throw "relative move";
        c.absolute = -10;
        if (!base.absoluteOrderMode || c.order != 0 || a.order != 1 || b.order != 2) throw "reenable absolute";
        Debug.message("order modes passed");
    "#, &[]);
    r.tick(0, InputFrame::default()).unwrap();
    let l = &r.host.engine.layers;
    assert!(l.get(ClientId(1), 8).unwrap().order < l.get(ClientId(1), 4).unwrap().order);
    assert!(l.get(ClientId(1), 4).unwrap().order < l.get(ClientId(1), 6).unwrap().order);
}


#[test]
fn native_crossfade_uses_engine_clock_and_exchanges_once() {
    let (_t, mut r) = fixture(r#"
        var w = new Window(); w.visible = true;
        var base = new Layer(w, null); base.visible = true;
        var count = 0;
        class Front extends Layer {
            function Front(w,p) { super.Layer(w,p); }
            function onTransitionCompleted(dest,src) {
                count++;
                if (count != 1) throw "completion count";
                if (dest !== a) throw "completion dest identity";
                if (src !== b) throw "completion src identity";
                if (a.inTransition || a.visible || !b.visible || a.order != 1 || b.order != 0) throw "exchange state";
                Debug.message("crossfade complete");
            }
        }
        var a = new Front(w,base); a.visible = true;
        var b = new Layer(w,base); b.visible = false;
        a.stopTransition();
        var rejected=false;
        try { a.beginTransition("unknown",true,b,%[time:100]); } catch(e) { rejected=true; }
        if (!rejected || a.inTransition) throw "unsupported mutated state";
        a.beginTransition("crossfade",true,b,%[time:100]);
        if (!a.inTransition) throw "transition did not start";
    "#, &[]);
    r.tick(0,InputFrame::default()).unwrap();
    assert_eq!(r.host.engine.layers.crossfade(ClientId(1),4).unwrap().elapsed_ms,0);
    r.tick(50,InputFrame::default()).unwrap();
    assert!(r.host.engine.layers.frame([640,480]).unwrap().iter().any(|p| p.composite.is_some()));
    r.tick(100,InputFrame::default()).unwrap();
    // Engine service clocks advance before the next VM owner poll.
    r.tick(101,InputFrame::default()).unwrap();
    r.tick(200,InputFrame::default()).unwrap();
    assert!(r.host.engine.layers.crossfade(ClientId(1),4).is_none());
    let log=r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log.matches("crossfade complete").count(),1,"{log}");
}

#[test]
fn built_in_scroll_defaults_to_left_and_accepts_stationary_source() {
    let (_dir, mut runtime) = fixture(r#"
        var w = new Window(), root = new Layer(w, null);
        var a = new Layer(w, root), b = new Layer(w, root);
        var c = new Layer(w, root), d = new Layer(w, root);
        a.visible = true; c.visible = true;
        a.beginTransition('scroll', true, b, %[time: 100]);
        c.beginTransition('scroll', true, d, %[time: 100, from: sttBottom, stay: ststStaySrc]);
    "#, &[]);
    runtime.tick(0, InputFrame::default()).unwrap();
    for (id, edge, stationary) in [(4, "left", None), (8, "bottom", Some("incoming"))] {
        let transition = runtime.host.engine.layers.crossfade(ClientId(1), id).unwrap();
        assert_eq!(serde_json::to_value(&transition.effect).unwrap(),
                   serde_json::json!({"kind":"scroll","from":edge,"stationary":stationary}));
    }
}

#[test]
fn extnagano_zoomfade_uses_the_native_percentage_options() {
    let (_dir, mut runtime) = fixture(r#"
        var w = new Window(), root = new Layer(w, null);
        var outgoing = new Layer(w, root), incoming = new Layer(w, root);
        Plugins.link('extNagano.dll');
        outgoing.visible = true;
        outgoing.beginTransition('zoomfade', true, incoming, %[time:100, zoom1:150]);
        if (!outgoing.inTransition) throw 'zoom fade did not begin';
    "#, &[]);
    runtime.tick(0, InputFrame::default()).unwrap();
    let transition = runtime.host.engine.layers.crossfade(ClientId(1), 4).unwrap();
    let effect = transition.effect.as_ref().unwrap();
    assert_eq!(effect.zoom_sample(0, 100), Some((0, [1.0, 0.5])));
    assert_eq!(effect.zoom_sample(100, 100), Some((255, [2.0 / 3.0, 1.0])));
}

#[test]
fn extrans_and_extnagano_transitions_select_shared_scanline_programs() {
    use crysirror_scene::layer::{LayerBlend, ScanlineProgram, SubtreeTransitionEffect};
    let program = |script: &str| {
        let (_dir, mut runtime) = fixture(&format!(r#"
            var w = new Window(), root = new Layer(w, null);
            var outgoing = new Layer(w, root), incoming = new Layer(w, root);
            outgoing.setSize(40, 30); incoming.setSize(40, 30);
            outgoing.setImageSize(48, 36); incoming.setImageSize(48, 36);
            outgoing.visible = true;
            {script}
            if (!outgoing.inTransition) throw 'transition did not begin';
        "#), &[]);
        runtime.tick(0, InputFrame::default()).unwrap();
        let transition = runtime.host.engine.layers.crossfade(ClientId(1), 4).unwrap();
        let Some(SubtreeTransitionEffect::Scanline { program }) = transition.effect.clone() else {
            panic!("expected a scanline program, got {:?}", transition.effect)
        };
        program
    };
    assert_eq!(
        program("Plugins.link('extrans.dll'); outgoing.type = ltAlpha; outgoing.beginTransition('wave', true, incoming, %[time:100, maxh:20, bgcolor1:0xff00ff]);"),
        ScanlineProgram::Wave { max_h: 20, max_omega: 0.2, bg1: 0xff00ff, bg2: 0, wave_type: 0, blend: LayerBlend::Alpha }
    );
    assert_eq!(
        program("Plugins.link('extrans.dll'); outgoing.beginTransition('rotatevanish', true, incoming, %[time:100]);"),
        ScanlineProgram::RotateZoom { factor: 1.0, target_factor: 0.0, accel: 2.0, twist: 2.0, twist_accel: 2.0, center: [20, 15], fix_src1: false }
    );
    assert_eq!(
        program("Plugins.link('extrans.dll'); outgoing.beginTransition('ripple', true, incoming, %[time:100, rwidth:32, maxdrift:8]);"),
        ScanlineProgram::Ripple { center: [20, 15], width: 32, roundness: 1.0, speed: 6.0, max_drift: 8 }
    );
    assert_eq!(
        program("Plugins.link('extNagano.dll'); outgoing.beginTransition('rgbfade', true, incoming, %[time:100, delayR:300, delayB:40]);"),
        ScanlineProgram::RgbFade { delay: [255, 0, 40, 0] }
    );
    assert_eq!(
        program("Plugins.link('extNagano.dll'); outgoing.beginTransition('spin', true, incoming, %[time:100, type2:3]);"),
        ScanlineProgram::Spin { type1: 0, type2: 3 }
    );
    // Native option errors, and names whose provider is not linked.
    for (script, text) in [
        ("Plugins.link('extrans.dll'); outgoing.beginTransition('ripple', true, incoming, %[time:100, rwidth:20]);", "rwidth must be 16, 32, 64 or 128"),
        ("Plugins.link('extrans.dll'); outgoing.beginTransition('ripple', true, incoming, %[time:100, maxdrift:35]);", "maxdrift must be lesser than both image width and height"),
        ("outgoing.beginTransition('wave', true, incoming, %[time:100]);", "wave"),
        ("Plugins.link('extrans.dll'); outgoing.beginTransition('scanline', true, incoming, %[time:100]);", "scanline"),
    ] {
        let (_dir, mut runtime) = fixture(&format!(r#"
            var w = new Window(), root = new Layer(w, null);
            var outgoing = new Layer(w, root), incoming = new Layer(w, root);
            outgoing.setSize(40, 30); incoming.setSize(40, 30);
            outgoing.setImageSize(48, 36); incoming.setImageSize(48, 36);
            try {{ {script} throw 'accepted'; }} catch (e) {{
                if (e.message.indexOf('{text}') < 0) throw 'wrong error: ' + e.message;
            }}
            Debug.message('declined-ok');
        "#), &[]);
        runtime.tick(0, InputFrame::default()).unwrap();
        assert!(runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("declined-ok"), "{script}");
    }
}

#[test]
fn image_only_native_transition_reuses_source_canvas_without_extra_surface(){
    let (_t,mut r)=fixture(r#"
        var w=new Window(),root=new Layer(w,null),a=new Layer(w,root),b=new Layer(w,root);
        a.setImageSize(2,2);b.setImageSize(2,2);
        a.fillRect(0,0,2,2,0xffff0000);b.fillRect(0,0,2,2,0xff0000ff);
        a.visible=true;b.visible=false;w.visible=true;
        a.beginTransition('crossfade',false,b,%[time:100]);
    "#,&[]);
    r.tick(0,InputFrame::default()).unwrap();
    let state=serde_json::to_value(&r.host.engine.canvases).unwrap();
    assert_eq!(state["clients"]["1"].as_object().unwrap().len(),3,
        "temporary transition presentation must not consume another shared surface");
    let temporary=state["presentations"]["1"].as_object().unwrap().iter()
        .find(|(id,p)|id.as_str()!="7" && p["source"]==3).unwrap().0.parse::<u32>().unwrap();
    assert!(r.host.engine.layers.get(ClientId(1),temporary).is_some());
    r.tick(100,InputFrame::default()).unwrap();
    r.tick(101,InputFrame::default()).unwrap();
    assert!(r.host.engine.layers.get(ClientId(1),temporary).is_none());
    let state=serde_json::to_value(&r.host.engine.canvases).unwrap();
    assert_eq!(state["clients"]["1"].as_object().unwrap().len(),3);
}

#[test]
fn image_color_keys_do_not_reuse_modified_asset_pixels() {
    let (_dir, mut rt) = fixture(r#"
        Storages.addAutoPath("image/");
        var w = new Window(); var l = new Layer(w, null);
        if (l.loadImages("chara", 0xc81e1e) !== null || l.getMaskPixel(0,0) !== 0) throw "RGB key";
        l.loadImages("chara", clAdapt);
        if (l.getMaskPixel(1,1) !== 0) throw "adaptive key";
        l.loadImages("chara", 0);
        if (l.getMaskPixel(0,0) !== 255) throw "keyed cache leaked";
        Debug.message("keyed-image-ready");
    "#, &[]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "keyed-image-ready");
}

#[test]
fn load_images_without_metainfo_returns_the_null_object() {
    let (_dir, mut runtime) = fixture(r#"
        Storages.addAutoPath("image/");
        var w = new Window(); var l = new Layer(w, null);
        var result = l.loadImages("chara");
        if(result !== null || result === void) throw new Exception("wrong image metainfo return");
        Debug.message("null-image-metainfo");
    "#, &[]);
    for _ in 0..1000 {
        runtime.tick(16, InputFrame::default()).unwrap();
        if runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("null-image-metainfo") { return; }
        std::thread::yield_now();
    }
    panic!("image worker did not complete");
}

#[test]
fn prerendered_font_binding_uses_async_engine_face_and_retained_text_nodes() {
    let (tmp,mut r)=fixture(r#"
        var mapped=new Font();mapped.face="Authored bitmap";mapped.height=24;
        mapped.mapPrerenderedFont("authored.tft");
        var win=new Window();win.visible=true;var layer=new Layer(win,null);
        var layerFont=layer.font;
        var holder=new Dictionary();
        &holder.nativeFace=&layerFont.face;
        var makeHook=function() {
            property faceHook {
                getter { return "Friendly name"; }
                setter(value) {
                    holder.nativeFace=value=="Friendly name" ? "Authored bitmap" : value;
                }
            }
            return &this.faceHook;
        } incontextof holder;
        &layerFont.face=makeHook() incontextof null;
        layerFont.face="Friendly name";layerFont.height=24;
        if(layerFont.face!="Friendly name") throw new Exception("script face alias");
        Debug.message("precomputed width",layer.font.getTextWidth("AA"));
        layer.drawText(1,1,"AA",0xffffff);
        mapped.unmapPrerenderedFont();
        Debug.message("precomputed done");
    "#,&[]);
    let mut data=b"TVP pre-rendered font\x1a".to_vec();data.extend([1,2]);data.extend(1u32.to_le_bytes());data.extend(36u32.to_le_bytes());data.extend(38u32.to_le_bytes());data.extend((b'A' as u16).to_le_bytes());data.extend(58u32.to_le_bytes());for v in [2i16,2,-1,2,3,0,4,0]{data.extend(v.to_le_bytes());}data.extend([32,0x43]);
    std::fs::write(tmp.path().join("assets/game/authored.tft"),data).unwrap();
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
    let mut tick=0u64;
    loop {
        r.tick(tick,InputFrame::default()).unwrap();tick+=16;
        if r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("precomputed done"){break;}
        assert!(std::time::Instant::now()<deadline,"font worker failed to resume");std::thread::yield_now();
    }
    let native=r.inspect()["sessions"][0]["native"].clone();let log=native["log_tail"].to_string();assert!(log.contains("precomputed width, 8"),"{log}");
    let canvas=r.host.engine.canvases.surface(ClientId(1),1).unwrap();let nodes=serde_json::to_string(&canvas.nodes).unwrap();assert!(nodes.contains("__font/1/"),"{nodes}");assert!(nodes.contains("AA"),"{nodes}");
    assert!(native["error"].is_null());
}

#[test]
fn bookmark_offset_modes_append_and_read_the_struct_behind_the_thumbnail() {
    let (d, mut r) = fixture(
        r#"
 var data=%[id:'SAVEID',number:42,text:'保存'];
 (Dictionary.saveStruct incontextof data)(System.dataPath+'bookmark.ksd','o6');
 var read=Scripts.evalStorage(System.dataPath+'bookmark.ksd','o6');
 if(read.id!='SAVEID'||read.number!=42||read.text!='保存')throw new Exception('offset evalStorage');
 var denied=false;try{Scripts.evalStorage(System.dataPath+'bookmark.ksd','o999999');}catch(e){denied=true;}
 if(!denied)throw new Exception('offset past end admitted');
 Debug.message('bookmark-offset-ready');
 "#,
        &[],
    );
    let save = d.path().join("state/krkr/synthetic/save");
    std::fs::create_dir_all(&save).unwrap();
    std::fs::write(save.join("bookmark.ksd"), b"BM0000").unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(0, InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("bookmark-offset-ready")
        {
            break;
        }
        assert!(std::time::Instant::now() < end, "{}", r.inspect());
        std::thread::yield_now();
    }
    let storage = r.host.storage(ClientId(1)).unwrap();
    let b = storage
        .read(
            &crysirror_core::path::VfsPath::new(
                crysirror_core::path::Mount::Save,
                "bookmark.ksd",
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(&b[..6], b"BM0000");
    assert_eq!(&b[6..8], &[0xff, 0xfe]);
}

#[test]
fn eval_storage_probes_binary_struct_at_the_requested_offset() {
    let (_dir, mut runtime) = fixture(
        r#"
        if (Scripts.evalStorage('plain.bin') != 42) throw new Exception('binary value');
        if (Scripts.evalStorage('bookmark.bin', 'o6') != 42) throw new Exception('prefixed binary value');
        var rejected = false;
        try { Scripts.evalStorage('plain.bin', 'o999999'); } catch (e) { rejected = true; }
        if (!rejected) throw new Exception('binary offset past EOF accepted');
        Debug.message('binary-offset-ready');
        "#,
        &[("plain.bin", "KBAD100\0*"), ("bookmark.bin", "BM0000KBAD100\0*")],
    );
    wait_for_startup_log(&mut runtime, InputFrame::default(), "binary-offset-ready");
}

#[test]
fn window_ex_can_consume_a_key_and_change_hooks_during_delivery() {
    let (_dir, mut rt) = fixture(r#"
        Plugins.link("windowEx.dll");
        class HookWindow extends Window {
            function HookWindow(){ super.Window(); setMessageHook(true, "KEYDOWN"); }
            function onWindowsMessageHook(msg, key, data, result) {
                if(msg!=0x100 || key!=13 || data!=1 || result!=0) throw "message";
                setMessageHook(false, msg);
                Debug.message("hook-called");
                return true;
            }
            function onKeyDown(k,s){ Debug.message("normal-down"); }
            function onKeyUp(k,s){ Debug.message("normal-up"); }
        }
        var win=new HookWindow(); win.visible=true;
        Debug.message("hook-ready");
    "#, &[]);
    let idle = InputFrame::default();
    wait_for_startup_log(&mut rt, idle, "hook-ready");
    for _ in 0..2 {
        rt.tick(16, InputFrame { buttons_down: buttons::ENTER, ..idle }).unwrap();
        rt.tick(16, idle).unwrap();
    }
    let log = rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert_eq!(log.matches("hook-called").count(), 1);
    assert_eq!(log.matches("normal-down").count(), 1);
    assert_eq!(log.matches("normal-up").count(), 2);
}

#[test]
fn irrlicht_window_routes_capture_camera_focus_and_transparent_clicks() {
    let (_dir, mut rt) = fixture(include_str!("fixtures/irrlicht_input.tjs"), &[]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "input-ready");
    for (x, down) in [(45, buttons::MOUSE_LEFT), (160, 0), (160, buttons::SHIFT),
                      (160, 0), (45, buttons::MOUSE_LEFT), (45, 0)] {
        rt.tick(16, InputFrame {
            pointer_x: x, pointer_y: 32, buttons_pressed: down, buttons_down: down, ..Default::default()
        }).unwrap();
    }
    let log = rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    for marker in ["child=0:15:12", "child=3:130:12", "camera-press", "key=16:1", "key=16:0", "parent=45:32"] {
        assert_eq!(log.matches(marker).count(), 1, "{marker} {log}");
    }
}

#[test]
fn scriptsex_native_flags_and_constant_only_storage() {
    let (_dir, mut rt) = fixture(include_str!("fixtures/scriptsex_native.tjs"), &[
        ("values.tjs", r#"(const)%["answer"=>42,"nested"=>(const)[-7,"text"]], 13"#),
        ("invalid.tjs", "0], global.danger=1, (const)[0"),
        ("call.tjs", "Scripts.eval('global.danger=2')"),
    ]);
    wait_for_startup_log(&mut rt, InputFrame::default(), "scriptsex-ok");
}
