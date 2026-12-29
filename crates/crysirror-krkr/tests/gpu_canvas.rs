// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Kirikiri Z GPU-mode Canvas scripts on the host's GPU program device and
//! on the CPU reference device. Self-authored fixtures only; the GPU tests
//! need an adapter and fail without one.
use crysirror_core::service::InputFrame;
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
use std::sync::Arc;

fn run(files: &[(&str, Vec<u8>)], gpu: bool, marker: &str) {
    run_with_library(files, gpu, marker, None).unwrap();
}

fn run_with_library(
    files: &[(&str, Vec<u8>)],
    gpu: bool,
    marker: &str,
    template: Option<crysirror_shaders::glsl_program::Program>,
) -> anyhow::Result<()> {
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("game");
    for (name, bytes) in files {
        let path = assets.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let project = serde_json::from_value(json!({"schema":2,"name":"gpu-canvas",
        "content_revision":"1","assets":"game","canvas":[64,64],
        "clients":[{"name":"game","game":"authored","adapter":"krkr","config":{"canvas":[64,64]}}]}))
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut rt =
        Runtime::with_asset_root(project, &assets, &temp.path().join("state"), registry).unwrap();
    if gpu {
        let gpu = pollster::block_on(crysirror_wgpu::Gpu::request(
            &wgpu::Instance::default(),
            None,
        ))
        .expect("these Canvas tests need a GPU adapter");
        eprintln!("program device GPU: {:?}", gpu.adapter.get_info());
        use crysirror_wgpu::program_device::ProgramDevices;
        rt.host.program_device = Some(if let Some(template) = template {
            let mut allowed = std::collections::HashSet::new();
            for (_, vs, fs) in crysirror_shaders::kzgpu::PROGRAMS {
                let p = crysirror_shaders::glsl_program::translate_console(vs, fs).unwrap();
                allowed.insert((p.vertex_wgsl, p.fragment_wgsl));
            }
            allowed.insert((template.vertex_wgsl, template.fragment_wgsl));
            ProgramDevices::precompiled(Arc::new(gpu), move |vs, fs| {
                allowed
                    .contains(&(vs.into(), fs.into()))
                    .then_some(())
                    .ok_or_else(|| "not cooked".into())
            })
            .unwrap()
        } else {
            ProgramDevices::new(Arc::new(gpu))
        });
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        rt.tick(1, InputFrame::default())?;
        let info = rt.inspect();
        if info["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains(marker)
        {
            return Ok(());
        }
        assert!(std::time::Instant::now() < deadline, "{info}");
        std::thread::yield_now();
    }
}

/// The built-in program scene of plugin_wrappers.rs on either device.
const BUILTIN_SCENE: &[u8] = br#"
    var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
    dest.setImageSize(8,8);
    var b=new Bitmap(2,2), k=new Bitmap(2,2);
    var px=[0xff0000,0x00ff00,0x0000ff,0xffffff];
    for(var i=0;i<4;i++){
        b.setPixel(i%2,i\2,0xff000000|px[i]); b.setMaskPixel(i%2,i\2,255);
        k.setPixel(i%2,i\2,0xff0000ff); k.setMaskPixel(i%2,i\2,255);
    }
    var t=new Texture(b), blue=new Texture(k), off=new Offscreen(2,2), shot=new Bitmap(2,2);
    t.stretchType=Texture.stNearest;
    var gc=new GLCompositor(w), c=gc.canvas;
    gc.capture(dest,function(width,height){
        c.fill(2,2,0xff102030);
        c.matrix.setTranslate(4,0);
        c.drawTexture(t);
        c.renderTarget=off;
        c.matrix.reset();
        c.fill(2,2,0xff00ff00);
        c.renderTarget=void;
        c.matrix.setTranslate(0,4);
        c.drawTexture(off);
        c.matrix.setTranslate(2,4);
        c.drawTransition(blue,blue,0.5);
        c.matrix.reset();
        c.capture(shot,4,0,2,2);
        c.beginStencilClip(t,6,6);
        c.fill(8,8,0xffaabbcc);
        c.endStencilClip();
        // Culling drops the clockwise copy of the quad.
        c.enableCulling=true;
        c.matrix.setTranslate(6,2);
        c.drawTexture(t);
        c.matrix.setTranslate(8,2); c.matrix.scale(-1,1);
        c.drawTexture(blue);
        c.enableCulling=false;
        c.matrix.reset();
        // Clip rectangle and additive blending.
        c.clipRect=new Rect(0,2,1,5); c.enableClipRect=true;
        c.blendMode=3;
        c.fill(8,8,0xff400000);
        c.enableClipRect=false; c.blendMode=2;
    },void,0xff000000);
    var at=function(x,y){return dest.getMainPixel(x,y)&0xffffff;};
    if(at(0,0)!=0x102030 || at(1,1)!=0x102030 || at(2,2)!=0 || at(3,3)!=0) throw "fill "+at(0,0)+" "+at(2,2);
    if(at(4,0)!=0xff0000 || at(5,0)!=0x00ff00 || at(4,1)!=0x0000ff || at(5,1)!=0xffffff) throw "texture "+at(4,0)+" "+at(5,0);
    if(at(1,4)!=0x00ff00 || at(1,5)!=0x00ff00) throw "offscreen "+at(1,4);
    if(at(2,4)!=0x0000ff) throw "transition "+at(2,4);
    if((shot.getPixel(1,0)&0xffffff)!=0x00ff00 || (shot.getPixel(0,1)&0xffffff)!=0x0000ff) throw "capture";
    if(at(6,6)!=0xaabbcc || at(7,7)!=0xaabbcc || at(5,6)!=0 || at(6,5)!=0) throw "stencil "+at(6,6)+" "+at(5,6);
    if(at(6,2)!=0xff0000 || at(7,3)!=0xffffff) throw "culling "+at(6,2)+" "+at(7,3);
    if(at(0,2)!=0x400000 || at(0,4)!=0x40ff00 || at(1,2)!=0 || at(0,5)!=0x00ff00) throw "clip "+at(0,2)+" "+at(0,4);
    Debug.message("builtin-scene-ok");
"#;

#[test]
fn builtin_programs_on_the_gpu_device() {
    run(&[("startup.tjs", BUILTIN_SCENE.to_vec())], true, "builtin-scene-ok");
}

#[test]
fn builtin_programs_on_the_cpu_reference_device() {
    run(&[("startup.tjs", BUILTIN_SCENE.to_vec())], false, "builtin-scene-ok");
}

/// A script program: custom vertex attributes from VertexBinders, float,
/// int and array uniforms, a sampler property and gl_FragCoord, drawn
/// into an Offscreen that is then sampled onto the screen.
const SCRIPT_PROGRAM: &[u8] = br#"
    var vs = "attribute vec2 a_pos; attribute vec4 a_tint;"
        + "uniform mat4 a_modelMat4; uniform vec2 a_size; varying vec4 v_tint; varying vec2 v_uv;"
        + "void main(){ mat4 ortho = mat4(vec4(2.0/a_size.x,0.0,0.0,0.0), vec4(0.0,-2.0/a_size.y,0.0,0.0),"
        + " vec4(0.0,0.0,-1.0,0.0), vec4(-1.0,1.0,0.0,1.0));"
        + " gl_Position = ortho * a_modelMat4 * vec4(a_pos,0.0,1.0); v_tint = a_tint; v_uv = a_pos / a_size; }";
    var fs = "precision mediump float; varying vec4 v_tint; varying vec2 v_uv;"
        + "uniform float u_gain; uniform int u_mode; uniform vec3 u_bias[2]; uniform sampler2D s_lut;"
        + "void main(){ vec4 t = texture2D(s_lut, vec2(0.25, 0.25));"
        + " float stripe = mod(floor(gl_FragCoord.x), 2.0);"
        + " float lower = step(2.0, gl_FragCoord.y);"
        + " if (u_mode == 3) gl_FragColor = vec4(v_tint.r * u_gain + u_bias[1].x, stripe, t.b * lower, 1.0);"
        + " else gl_FragColor = vec4(1.0, 0.0, 1.0, 1.0); }";
    var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
    dest.setImageSize(8,8);
    var k=new Bitmap(2,2);
    for(var i=0;i<4;i++){ k.setPixel(i%2,i\2,0xff0000ff); k.setMaskPixel(i%2,i\2,255); }
    var lut=new Texture(k), off=new Offscreen(4,4), shot=new Bitmap(4,4);
    var prog=new ShaderProgram(vs, fs, 0, 0);
    var pos=new VertexBuffer([0,0, 0,4, 4,0, 4,4], VertexBuffer.dtFloat, VertexBuffer.utStatic);
    var tint=new VertexBuffer([128,0,0,255, 128,0,0,255, 128,0,0,255, 128,0,0,255], VertexBuffer.dtUByte, VertexBuffer.utStatic);
    prog.a_pos=new VertexBinder(pos, 0, 2, 0, false);
    prog.a_tint=new VertexBinder(tint, 0, 4, 0, true);
    prog.u_gain=1.0;
    prog.u_mode=3;
    prog.u_bias=[0,0,0, 0.25,0,0];
    prog.s_lut=lut;
    var gc=new GLCompositor(w), c=gc.canvas;
    gc.capture(dest,function(width,height){
        c.renderTarget=off;
        c.clear(0);
        c.drawMesh(prog, 4, VertexBuffer.ptTriangleStrip, 0);
        c.capture(shot);
        c.renderTarget=void;
        c.blendMode=1;
        c.matrix.setTranslate(2,2);
        c.drawTexture(off);
    },void,0xff000000);
    // r = 128/255 * 1.0 + 0.25; g = x parity; b = texture blue on rows 2 and 3.
    var want=function(x,y){ return (((128/255+0.25)*255+0.5)\1)<<16 | (x%2 ? 0xff00 : 0) | (y>=2 ? 0xff : 0); };
    var near=function(a,b){ for(var s=0;s<24;s+=8){ var d=((a>>s)&255)-((b>>s)&255); if(d<-1||d>1) return false; } return true; };
    for(var y=0;y<4;y++) for(var x=0;x<4;x++) {
        var got=shot.getPixel(x,y)&0xffffff;
        if(!near(got, want(x,y))) throw "offscreen "+x+","+y+" "+got+" want "+want(x,y);
        var s=dest.getMainPixel(x+2,y+2)&0xffffff;
        if(!near(s, want(x,y))) throw "screen "+x+","+y+" "+s;
    }
    if((dest.getMainPixel(1,1)&0xffffff)!=0) throw "outside";
    Debug.message("script-program-ok");
"#;

#[test]
fn script_glsl_program_draws_into_an_offscreen_on_the_gpu() {
    run(&[("startup.tjs", SCRIPT_PROGRAM.to_vec())], true, "script-program-ok");
}

#[test]
fn script_glsl_program_fails_visibly_on_the_cpu_reference_device() {
    let script = br#"
        var vs = "attribute vec2 a_pos; varying vec2 v; void main(){ gl_Position = vec4(a_pos,0.0,1.0); v = a_pos; }";
        var fs = "precision mediump float; varying vec2 v; void main(){ gl_FragColor = vec4(v, 0.0, 1.0); }";
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(4,4);
        var prog=new ShaderProgram(vs, fs, 0, 0);
        prog.a_pos=new VertexBinder(new VertexBuffer([0,0,1,0,0,1], VertexBuffer.dtFloat, VertexBuffer.utStatic), 0, 2, 0, false);
        var gc=new GLCompositor(w), c=gc.canvas, failed="";
        gc.capture(dest,function(){ try { c.drawMesh(prog, 3); } catch(e) { failed=e.message; } },void,0);
        if(failed.indexOf("script ShaderProgram")<0) throw "not visible: "+failed;
        Debug.message("cpu-script-rejected");
    "#;
    run(&[("startup.tjs", script.to_vec())], false, "cpu-script-rejected");
}

/// Texture([w1,h1, ...], file) builds the level chain; a quarter-size draw
/// reads the last level, the average of the red and blue halves.
fn mipmap(gpu: bool) {
    let mut px = Vec::new();
    for _y in 0..4 {
        for x in 0..4 {
            px.extend_from_slice(if x < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
    }
    let png = crysirror_image::encode_png_pixels(4, 4, &px).unwrap();
    let script = br#"
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(4,4);
        var t=new Texture([2,2, 1,1], "halves.png");
        if(t.width!=4 || t.memoryWidth!=4) throw "size";
        var bad=false;
        var irregular=new Texture([3,3, 1,1], "halves.png");
        try { new Texture([3,3,4,1], "halves.png"); } catch(e) { bad=true; }
        if(!bad) throw "growing mip level accepted";
        var gc=new GLCompositor(w), c=gc.canvas;
        gc.capture(dest,function(){
            c.blendMode=1;
            c.matrix.setTranslate(1,1); c.matrix.scale(0.25,0.25);
            c.drawTexture(t);
            c.matrix.setTranslate(2,2); c.matrix.scale(0.25,0.25);
            c.drawTexture(irregular);
        },void,0xff000000);
        if(dest.getMainPixel(2,2)!=dest.getMainPixel(1,1)) throw "irregular mip";
        var p=dest.getMainPixel(1,1)&0xffffff, r=(p>>16)&255, b=p&255;
        if(r<120 || r>135 || b<120 || b>135 || (p&0xff00)!=0) throw "mip "+p;
        Debug.message("mipmap-ok");
    "#;
    run(&[("halves.png", png), ("startup.tjs", script.to_vec())], gpu, "mipmap-ok");
}
#[test]
fn mipmap_chains_sample_their_levels_on_the_gpu() {
    mipmap(true);
}
#[test]
fn mipmap_chains_sample_their_levels_on_the_cpu_reference_device() {
    mipmap(false);
}

/// A 2D mesh plug-in (LivLiv) and effect stages run as CPU edits of the
/// device surface between GPU draws; the stencil plane a draw wrote limits
/// the mesh edit, and planes edited on the CPU return to the device.
fn mesh_and_effects(gpu: bool) {
    let png = crysirror_image::encode_png_pixels(1, 1, &[230, 20, 60, 255]).unwrap();
    let model = br#"{
        "format":"livliv-model","version":4,"name":"red","canvas":[256,256],
        "anchors":{"head":{"cx":128,"cy":80,"rx":40,"ry":48},"face":[88,40,168,130],
            "neck_y":130,"top_y":20,"bottom_y":250,"hair_root_y":40},
        "layers":[{"id":"body","name":"body","group":"body","texture":"textures/red.png","x":64,"y":120,"w":128,"h":130}]
    }"#;
    let script = br#"
        Plugins.link("krkrlivliv.dll");
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(64,64);
        var p=new LivLivPlayer();
        p.load("avatar/model.json");
        p.progress(16);
        var m=new Bitmap(4,4);
        for(var i=0;i<16;i++){ m.setPixel(i%4,i\4,0xffffffff); m.setMaskPixel(i%4,i\4,255); }
        var mask=new Texture(m);
        var gc=new GLCompositor(w), c=gc.canvas;
        gc.capture(dest,function(width,height) {
            p.fit(0,0,32,64);
            c.beginStencilClip(mask, 44, 50);
            c.matrix.setTranslate(32,0);
            if(!p.render()) throw "render";
            c.matrix.reset();
            c.endStencilClip();
            c.beginEffect();
            c.fill(8,8,0xff4080c0);
            c.endEffect([%[cmd:"grayscale"]]);
            c.beginMaskClip();
            c.fill(16,16,0xff00ff00);
            c.endMaskClip(mask, 10, 10);
            c.beginStencilClip(mask, 20, 20);
            c.fill(64,64,0xff00ffff);
            c.endStencilClip();
        },null,0);
        // The mesh only lands inside the stencil square at (44, 50).
        var lit=0, outside=0;
        for(var y=0;y<64;y++) for(var x=0;x<64;x++) if(!(x<8&&y<8) && (dest.getMainPixel(x,y)&0xff0000)) { lit++; if(x<44||x>=48||y<50||y>=54) outside++; }
        if(lit!=16 || outside!=0) throw "mesh "+lit+" "+outside;
        var g=dest.getMainPixel(2,2)&0xffffff;
        if(g==0 || (g&255)!=((g>>8)&255) || (g&255)!=((g>>16)&255)) throw "effect "+g;
        if((dest.getMainPixel(11,11)&0xffffff)!=0x00ff00 || (dest.getMainPixel(15,9)&0xffffff)!=0) throw "mask clip "+dest.getMainPixel(11,11);
        if((dest.getMainPixel(21,21)&0xffffff)!=0x00ffff || (dest.getMainPixel(25,21)&0xffffff)!=0) throw "stencil";
        Debug.message("mesh-effects-ok");
    "#;
    run(
        &[("avatar/model.json", model.to_vec()), ("avatar/textures/red.png", png), ("startup.tjs", script.to_vec())],
        gpu,
        "mesh-effects-ok",
    );
}
#[test]
fn mesh_plugins_and_effects_on_the_gpu() {
    mesh_and_effects(true);
}
#[test]
fn mesh_plugins_and_effects_on_the_cpu_reference_device() {
    mesh_and_effects(false);
}

/// Canvas.drawText rasterizes through the engine font library. No font file
/// enters the repository: run with CRYSIRROR_TEST_FONT naming a TrueType
/// file.
fn draw_text(gpu: bool) {
    let font = std::fs::read(std::env::var("CRYSIRROR_TEST_FONT").expect("CRYSIRROR_TEST_FONT")).unwrap();
    let script = br#"
        Plugins.link('addFont.dll');
        if(System.addFont('runtime.ttf')!=1) throw "font registration";
        var f=new Font(); f.height=-16; f.face='unavailable family';
        var adv=f.getTextWidth('HH');
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(64,32);
        var gc=new GLCompositor(w), c=gc.canvas;
        gc.capture(dest,function(){
            c.drawText(f, 10, 4, 'HH', 0xffffffff);
            c.matrix.setTranslate(40,0);
            c.drawText(f, 0, 4, 'H', 0x80ff0000);
        },void,0xff000000);
        var lit=0, outside=0, red=0;
        for(var y=0;y<32;y++) for(var x=0;x<64;x++) {
            var p=dest.getMainPixel(x,y)&0xffffff;
            if(x<40 && p) { lit++; if(x<10||x>10+adv||y<4||y>4+32) outside++; }
            if(x>=40 && p) { red++; if(p&0xffff) throw "tint "+p; if(((p>>16)&255)>130) throw "opacity "+p; }
        }
        if(lit<20 || outside!=0 || red<10) throw "text "+lit+" "+outside+" "+red;
        // The stems of an H are fully covered.
        var full=0;
        for(var y=0;y<32;y++) for(var x=10;x<40;x++) if((dest.getMainPixel(x,y)&0xffffff)==0xffffff) full++;
        if(full<10) throw "coverage "+full;
        c.matrix.setTranslate(0,0);
        f.bold=true; f.underline=true; f.strikeout=true;
        gc.capture(dest,function(){ c.drawText(f,10,4,'HH',0xffffffff); },void,0xff000000);
        var styled=0;
        for(var y=0;y<32;y++) for(var x=0;x<64;x++) if(dest.getMainPixel(x,y)&0xffffff) styled++;
        if(styled<=lit) throw "missing bold or decorations";
        Debug.message("draw-text-ok");
    "#;
    run(&[("runtime.ttf", font), ("startup.tjs", script.to_vec())], gpu, "draw-text-ok");
}
#[test]
#[ignore = "requires CRYSIRROR_TEST_FONT; no font files enter the repository"]
fn draw_text_uses_the_engine_font_on_the_gpu() {
    draw_text(true);
}
#[test]
#[ignore = "requires CRYSIRROR_TEST_FONT; no font files enter the repository"]
fn draw_text_uses_the_engine_font_on_the_cpu_reference_device() {
    draw_text(false);
}

#[test]
fn window_draw_device_defers_creation_until_attached_and_paints_in_frame_order() {
    let script = br#"
        var w=new Window(), d=new Window.GPUDrawDevice();
        var ready=false, count=0;
        d.createCanvas();
        d.onInit=function(){
            if(d.window!=w || d.canvas===void || d.texture===void)throw "device initialization";
            ready=true;
        };
        d.onDraw=function(){
            if(!ready)throw "draw before init";
            d.canvas.fill(8,8,0xff123456);
            count++;
            if(count==2)Debug.message("device-draw-ok");
        };
        w.drawDevice=d;
        w.visible=true;
    "#;
    run(&[("startup.tjs", script.to_vec())], false, "device-draw-ok");
}

#[test]
fn native_library_binds_script_literals_and_rejects_uncooked_shader_structure() {
    let vs = "attribute vec2 a_pos; void main(){gl_Position=vec4(a_pos,0.0,1.0);}";
    let fs = "precision mediump float; void main(){gl_FragColor=vec4(0.5,0.0,0.0,1.0);}";
    let template = crysirror_shaders::glsl_program::translate_console_variant(vs, fs)
        .unwrap()
        .0;
    let script = r#"
        var vs = "VERTEX";
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(4,4);
        var pos=new VertexBuffer([-1,-1,1,-1,-1,1,1,1], VertexBuffer.dtFloat, VertexBuffer.utStatic);
        var gc=new GLCompositor(w), c=gc.canvas;
        var prog;
        function paint(red) {
            var fs="precision mediump float;void main(){gl_FragColor=vec4("+red+",0.0,0.0,1.0);}";
            prog=new ShaderProgram(vs,fs,0,0);
            prog.a_pos=new VertexBinder(pos,0,2,0,false);
            gc.capture(dest,function(){ c.drawMesh(prog,4,VertexBuffer.ptTriangleStrip,0); },void,0);
            return dest.getMainPixel(1,1)&0xffffff;
        }
        if(paint("1.0")!=0xff0000 || paint("0.0")!=0 || paint("0.25")!=0x400000)throw "literal binding";
        Debug.message("template-ok");
    "#.replace("VERTEX",vs);
    run_with_library(
        &[("startup.tjs", script.as_bytes().to_vec())],
        true,
        "template-ok",
        Some(template.clone()),
    )
    .unwrap();

    // Device work completes after the TJS call has returned. The error must
    // reach the host on the completion tick, before the marker is delivered.
    let missing = script.replace("paint(\"1.0\")", "paint(\"sin(0.2)\")");
    let error = run_with_library(
        &[("startup.tjs", missing.into_bytes())],
        true,
        "template-ok",
        Some(template),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("not cooked"), "{error:#}");
}
