// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Self-authored layerExDraw/layerExVector/layerExGdiPlus/layerExPerspective
//! scripts -> shared vector scene and image workers -> resources.
use crysirror_core::{service::InputFrame, state::ClientId};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
fn fixture(source: &str) -> (tempfile::TempDir, Runtime) {
    fixture_with_record(source, None)
}
fn fixture_with_record(source: &str, record: Option<&[u8]>) -> (tempfile::TempDir, Runtime) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    if let Some(record) = record {
        std::fs::write(d.path().join("assets/plain.emf"), record).unwrap();
    }

    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255])).save(d.path().join("assets/tex.png")).unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255])).save(d.path().join("assets/blue.png")).unwrap();
    std::fs::write(d.path().join("assets/box.svg"), r#"<svg><rect x="0" y="0" width="4" height="4" style="fill:red"/></svg>"#).unwrap();
    std::fs::write(d.path().join("assets/startup.tjs"), source).unwrap();
    let p=serde_json::from_value(json!({"schema":2,"name":"vector plugin","content_revision":"1","canvas":[32,32],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-vector","config":{"canvas":[32,32]}}]})).unwrap();
    let path = d.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut a = AdapterRegistry::default();
    crysirror_krkr::register(&mut a).unwrap();
    let r = Runtime::with_registry(p, &path, &d.path().join("state"), a).unwrap();
    (d, r)
}
#[test]
fn ordered_brushes_affine_append_and_path_bounds_use_shared_vector_workers() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('layerExDraw.dll');if(Plugins.getStatus('layerExDraw.dll').kind!='engine_facade')throw new Exception('fake facade');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(12,12);l.clear(0);
 var app=new GdiPlus.Appearance();app.addBrush(0xffff0000,0,0);app.addBrush(0xff0000ff,1,0);
 var bad=false;
 l.scaleTransform(2,2);l.translateTransform(1,1);l.translateViewTransform(0,1);
 var a=l.drawRectangle(app,1,1,2,2);
 if(a.x!=3||a.y!=4||a.width!=6||a.height!=4||a.right!=9||a.bottom!=8)throw new Exception('native bounds/order');
 l.resetTransform();l.resetViewTransform();l.smoothingMode=2;if(l.smoothingMode!=2)throw new Exception('mode state');
 bad=false;try{l.smoothingMode=7;}catch(e){bad=true;}if(!bad||l.smoothingMode!=2)throw new Exception('mode rejection');
 app.clear();app.addBrush(0xff00ff00,0,0);var p=new GdiPlus.Path();p.drawRectangle(0,0,3,3);p.drawRectangle(1,1,1,1);
 var b=l.drawPath(app,p);if(b.x!=0||b.y!=0||b.width!=3||b.height!=3)throw new Exception('path bounds');
 var line=new GdiPlus.Path();line.startFigure();line.drawLine(0,9,2,9);line.drawLine(2,9,2,11);line.closeFigure();
 var c=l.drawPath(app,line);if(c.x!=0||c.y!=9||c.width!=2||c.height!=2)throw new Exception('connected line figure');
 Debug.message('shared-vectors-complete');
 "#,
    );
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        if r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("shared-vectors-complete")
        {
            break;
        }
        assert!(std::time::Instant::now() < end);
        std::thread::yield_now()
    }
    let surface=r.host.engine.canvases.surface(ClientId(1),2).unwrap();
    let [crysirror_scene::canvas::CanvasNode::Draw{layer}]=surface.nodes.as_slice() else{panic!("expected shared immutable drawing")};
    let crysirror_scene::layer::Paint::Image{asset,..}=&layer.paint else{panic!("expected resource publication")};
    let p = r
        .assets
        .surface(ClientId(1), asset)
        .unwrap();
    let at = |x: usize, y: usize| &p.rgba[(y * 12 + x) * 4..(y * 12 + x) * 4 + 4];
    assert_eq!(at(3, 4), &[255, 0, 0, 255]);
    assert_eq!(at(5, 4), &[0, 0, 255, 255]);
    assert_eq!(at(8, 7), &[0, 0, 255, 255]);
    assert_eq!(at(9, 7), &[0; 4]);
    assert_eq!(at(0, 0), &[0, 255, 0, 255]);
    assert_eq!(at(1, 1), &[0; 4]);
    assert!(at(1, 9)[3] > 0);
    assert_eq!(
        r.inspect()["sessions"][0]["native"]["owns_framebuffer"],
        false
    );
}
#[test]
fn native_invalidation_releases_appearance_state_even_with_script_finalizer() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('layerExDraw.dll');
 for(var i=0;i<300;i++){var a=new GdiPlus.Appearance();a.addBrush(0xffffffff,0,0);a.finalize=function(){};invalidate a;}
 var app=new GdiPlus.Appearance();app.addBrush(0xff123456,0,0);
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);var calls=0;l.update=function(){calls++;};
 l.clear(0);if(calls!=1)throw new Exception('script update bypassed');
 Debug.message('appearance-release-ok');
 "#,
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(
        r.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("appearance-release-ok")
    );
}

#[test]
fn native_method_override_before_plugin_link_is_not_mistaken_for_builtin_update() {
    let (_d,mut r)=fixture(r#"
    var original=Layer.update;Layer.update=Layer.fillRect;
    Plugins.link('layerExDraw.dll');var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);
    var bad=false;try{l.clear(0);}catch(e){bad=true;}if(!bad)throw new Exception('native override bypassed');
    Layer.update=original;l.clear(0);Debug.message('pre-link-override-ok');
    "#);
    r.tick(0,InputFrame::default()).unwrap();
    assert!(r.inspect()["sessions"][0]["native"]["log_tail"].to_string().contains("pre-link-override-ok"));
}

fn run_until(r: &mut Runtime, marker: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        r.tick(1, InputFrame::default()).unwrap();
        let log = r.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if log.contains(marker) {
            break;
        }
        assert!(std::time::Instant::now() < end, "timeout: {log}");
        std::thread::yield_now()
    }
}
/// RGBA of the image published for layer slot `slot` (12x12 unless `w`).
fn pixels(r: &Runtime, slot: u32) -> (Vec<u8>, u32) {
    let surface = r.host.engine.canvases.surface(ClientId(1), slot).unwrap();
    let [crysirror_scene::canvas::CanvasNode::Draw { layer }] = surface.nodes.as_slice() else { panic!("expected one drawing") };
    let crysirror_scene::layer::Paint::Image { asset, .. } = &layer.paint else { panic!("expected an image") };
    let p = r.assets.surface(ClientId(1), asset).unwrap();
    (p.rgba.to_vec(), p.width)
}
fn px(p: &(Vec<u8>, u32), x: u32, y: u32) -> [u8; 4] {
    let i = ((y * p.1 + x) * 4) as usize;
    p.0[i..i + 4].try_into().unwrap()
}
#[test]
fn pens_ellipses_dashes_gradients_and_matrices() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('layerExDraw.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(32,32);l.clear(0);
 var pen=new GdiPlus.Appearance();pen.addPen(0xffff0000,%[width:2,dashStyle:GdiPlus.DashStyleDash],0,0);
 var b=l.drawLine(pen,0,1,30,1);
 if(b.x!=0||b.y!=0||b.width!=30||b.height!=2)throw new Exception('pen bounds '+b.x+','+b.y+','+b.width+','+b.height);
 var fill=new GdiPlus.Appearance();
 fill.addBrush(%[type:GdiPlus.BrushTypeLinearGradient,point1:[0,0],point2:[16,0],color1:0xff000000,color2:0xff0000ff],0,0);
 l.drawRectangle(fill,0,4,16,4);
 var hatch=new GdiPlus.Appearance();
 hatch.addBrush(%[type:GdiPlus.BrushTypeHatchFill,hatchStyle:GdiPlus.HatchStyleVertical,foreColor:0xff00ff00,backColor:0xff000000],0,0);
 l.drawRectangle(hatch,16,4,16,4);
 var e=new GdiPlus.Appearance();e.addBrush(0xffffffff,0,0);
 var eb=l.drawEllipse(e,0,10,20,10);
 if(eb.width<19.9||eb.width>20.1||eb.height<9.9||eb.height>10.1)throw new Exception('ellipse bounds');
 var m=new GdiPlus.Matrix();m.Translate(10,0);m.Scale(2,1);
 if(m.OffsetX()!=10)throw new Exception('prepend order');
 var bad=new GdiPlus.Matrix(0,0,0,0,0,0);if(bad.Invert()!=GdiPlus.InvalidParameter||bad.GetLastStatus()!=GdiPlus.InvalidParameter||bad.GetLastStatus()!=GdiPlus.Ok)throw new Exception('matrix status');
 var p=new GdiPlus.Path();p.drawLine(0,0,1,0);var q=new GdiPlus.Path();q.drawLine(2,0,3,0);p.drawPath(q,true);
 var r1=new GdiPlus.RectF(0,0,2,2);var r2=r1.Clone();r2.Offset(1,1);
 if(!r1.IntersectsWith(r2)||r2.right!=3||r1.Equals(r2))throw new Exception('rect methods');
 l.setTransform(m);var mb=l.drawRectangle(e,0,22,1,1);l.resetTransform();
 if(mb.x!=10||mb.width!=2)throw new Exception('matrix transform '+mb.x+' '+mb.width);
 Debug.message('vector-draw-done');
 "#,
    );
    run_until(&mut r, "vector-draw-done");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 3, 1), [255, 0, 0, 255]); // first dash 0..6
    assert_eq!(px(&p, 7, 1), [0; 4]); // gap 6..8
    let left = px(&p, 0, 5);
    let right = px(&p, 15, 5);
    assert!(left[2] < 30 && right[2] > 220 && left[3] == 255, "gradient {left:?} {right:?}");
    assert_eq!(px(&p, 16, 5), [0, 255, 0, 255]); // hatch column 0
    assert_eq!(px(&p, 17, 5), [0, 0, 0, 255]);
    assert_eq!(px(&p, 10, 15), [255; 4]); // ellipse centre
    assert_eq!(px(&p, 0, 10), [0; 4]); // outside the ellipse corner
    assert_eq!(px(&p, 11, 22), [255; 4]); // translated and scaled rectangle
}
#[test]
fn image_draws_perspective_copy_and_gdiplus_members() {
    let (d, mut r) = fixture(
        r#"
 Plugins.link('layerExDraw.dll');Plugins.link('layerExPerspective.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(32,32);l.clear(0);
 var img=new GdiPlus.Image('tex.png');if(img.GetWidth()!=4||img.GetHeight()!=4)throw new Exception('image size');
 if(img.GetPixelFormat()!=0x26200a || (img.GetFlags()&18)!=18)throw 'image metadata';
 if(img.GetHorizontalResolution()!=96 || img.GetVerticalResolution()!=96)throw 'image default dpi';
 var b=l.drawImage(2,3,img);if(b.x!=2||b.y!=3||b.width!=4||b.height!=4)throw new Exception('image bounds');
 l.drawImageStretch(10,0,8,8,'tex.png',0,0,4,4);
 var src=new Layer(w,root);src.setImageSize(4,4);src.fillRect(0,0,4,4,0xff00ff00);
 var dst=new Layer(w,root);dst.setImageSize(16,16);dst.fillRect(0,0,16,16,0);
 dst.perspectiveCopy(src,0,0,4,4, 2,2, 10,2, 2,10, 10,10);
 Plugins.link('layerExGdiPlus.dll');
 var g=new Layer(w,root);g.setImageSize(16,16);g.fillRect(0,0,16,16,0);
 var br=new Layer.Brush(0xff0000ff);g.fillRectangle(br,0,0,4,4);
 var pn=new Layer.Pen(0xffffffff,2);g.drawLine(pn,0,8,16,8);
 g.fillEllipse(new Layer.Brush(),0,0,16,16);
 g.drawImage('tex.png',12,12);
 Debug.message('image-draw-done');
 "#,
    );
    let _ = &d;
    run_until(&mut r, "image-draw-done");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 2, 3), [255, 0, 0, 255]);
    assert_eq!(px(&p, 5, 6), [255, 0, 0, 255]);
    assert_eq!(px(&p, 1, 3), [0; 4]);
    assert_eq!(px(&p, 13, 4)[0], 255); // stretched copy
    let q = pixels(&r, 4);
    assert_eq!(px(&q, 5, 5), [0, 255, 0, 255]);
    assert_eq!(px(&q, 0, 0), [0; 4]);
    let g = pixels(&r, 5);
    assert_eq!(px(&g, 1, 1), [0, 0, 255, 255]);
    assert_eq!(px(&g, 8, 8), [255; 4]);
    assert_eq!(px(&g, 8, 12), [0; 4]); // a colourless Brush draws nothing
    assert_eq!(px(&g, 13, 13), [255, 0, 0, 255]); // layerExGdiPlus drawImage replaced the member
}
#[test]
fn layer_ex_vector_surface_differs_from_layer_ex_draw() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('layerExVector.dll');
 if(typeof GdiPlus.BrushTypeHatchFill!='undefined')throw new Exception('hatch enum');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(12,12);l.clear(0);
 var app=new GdiPlus.Appearance();app.addBrush(0xff123456);app.addPen(0xffffffff,2);
 var b=l.drawRectangle(app,2,2,4,4);if(b.x!=1||b.width!=6)throw new Exception('vector pen bounds '+b.x+' '+b.width);
 var img=new GdiPlus.Image();if(img.isLoaded)throw new Exception('empty image');
 var bad=false;try{l.drawPathString;l.measureString(null,'');}catch(e){bad=true;}if(!bad)throw new Exception('no measureString');
 Debug.message('vector-flavor-done');
 "#,
    );
    run_until(&mut r, "vector-flavor-done");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 4, 4), [0x12, 0x34, 0x56, 255]);
    assert_eq!(px(&p, 2, 4), [255; 4]);
}
#[test]
fn agg_primitives_redraw_the_layer_from_svg_and_transforms() {
    let (d, mut r) = fixture(
        r#"
 Plugins.link('layerExAgg.dll');Plugins.link('layerExCairo.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(20,20);l.fillRect(0,0,20,20,0xffffffff);
 var bad=false;try{new AGGPrimitive(l,'Basic');}catch(e){bad=e.message.indexOf('failed to create Basic')>=0;}if(!bad)throw new Exception('type');
 var p=new AGGPrimitive(l,'SVG','box.svg');
 if(p.x!==void)throw new Exception('getter');
 p.setPos(10,0);
 Debug.message('agg-done');
 "#,
    );
    let _ = &d;
    run_until(&mut r, "agg-done");
    let p = pixels(&r, 2);
    // The rect (0..4, 0..4) is drawn rotated by the default 1 degree about its
    // centre and moved 10 px right; the layer was cleared to transparent.
    assert_eq!(px(&p, 12, 2), [255, 0, 0, 255]);
    assert_eq!(px(&p, 2, 2), [0; 4]);
    assert_eq!(px(&p, 18, 18), [0; 4]);
}

#[test]
fn repeated_texture_after_another_brush_preserves_native_paint_order() {
    let (_d, mut r) = fixture(r#"
 Plugins.link('layerExDraw.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(12,4);l.clear(0);
 var a=new GdiPlus.Appearance();
 a.addBrush(%[type:GdiPlus.BrushTypeTextureFill,image:'tex.png'],0,0);
 a.addBrush(0xff00ff00,2,0);
 a.addBrush(%[type:GdiPlus.BrushTypeTextureFill,image:'blue.png'],4,0);
 a.addBrush(%[type:GdiPlus.BrushTypeTextureFill,image:'tex.png'],6,0);
 l.drawRectangle(a,0,0,4,4);
 Debug.message('multitexture-complete');
 "#);
    run_until(&mut r, "multitexture-complete");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 1, 1), [255, 0, 0, 255]);
    assert_eq!(px(&p, 3, 1), [0, 255, 0, 255]);
    assert_eq!(px(&p, 5, 1), [0, 0, 255, 255]);
    assert_eq!(px(&p, 7, 1), [255, 0, 0, 255]);
}

#[test]
fn recorded_paths_replay_with_the_current_view_and_survive_storage() {
    let (_d, mut r) = fixture(r#"
        Plugins.link('layerExDraw.dll');
        var w=new Window(),root=new Layer(w,null),l=new Layer(w,root);
        l.setImageSize(12,12);l.clear(0);
        if(l.record||l.redrawRecord()||l.getRecordImage()!==void)throw "disabled";
        l.record=true;
        var a=new GdiPlus.Appearance();a.addBrush(0xff336699,0,0);
        l.drawRectangle(a,1,1,4,4);
        l.drawImage(1,7,new GdiPlus.Image("tex.png"));
        var img=l.getRecordImage();
        if(!l.saveRecord("savedata/record.emf"))throw "save";
        l.clear(0);l.record=false;
        l.drawImage(0,0,img);
        var disk=new GdiPlus.Image("savedata/record.emf");
        if(disk.GetWidth()!=12||disk.GetHeight()!=12)throw "metafile size";
        l.loadRecord("savedata/record.emf");
        if(!l.record)throw "load";
        l.translateViewTransform(5,0);
        if(!l.redrawRecord())throw "replay";
        Debug.message("record-ok");
    "#);
    run_until(&mut r,"record-ok");
    let p=pixels(&r,2);
    assert_eq!(px(&p,2,2)[3],0);
    assert_eq!(px(&p,7,2),[0x33,0x66,0x99,255]);
    assert_eq!(px(&p,7,8),[255,0,0,255]);
}

#[test]
fn plain_gdi_record_loads_as_layer_and_image() {
    let mut words = [
        1, 88, 0, 0, 11, 11, 0, 0, 318, 318, 0x464d4520, 0x10000, 0, 6, 2, 0, 0, 0, 960, 960, 254, 254,
        37, 12, 0x80000008, // NULL_PEN
        39, 24, 1, 0, 0x00996633, 0, // solid brush, COLORREF
        37, 12, 1,
        43, 24, 1, 1, 5, 5,
        14, 20, 0, 16, 20,
    ];
    words[12] = words.len() as u32 * 4;
    let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    let (_d, mut r) = fixture_with_record(
        r#"
        Plugins.link('layerExDraw.dll');
        var w=new Window(),root=new Layer(w,null),l=new Layer(w,root);
        l.setImageSize(12,12);l.clear(0);
        var img=new GdiPlus.Image("plain.emf");
        if(img.GetWidth()!=12||img.GetHeight()!=12)throw "GDI image size";
        l.loadRecord("plain.emf");
        if(!l.record)throw "GDI load";
        if(!l.saveRecord("savedata/gdi-resaved.emf"))throw "GDI save";
        l.clear(0);l.record=false;
        l.loadRecord("savedata/gdi-resaved.emf");
        if(!l.redrawRecord())throw "GDI replay";
        Debug.message("gdi-record-ok");
        "#,
        Some(&bytes),
    );
    run_until(&mut r, "gdi-record-ok");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 2, 2), [0x33, 0x66, 0x99, 255]);
    assert_eq!(px(&p, 7, 2)[3], 0);
}

#[test]
fn layer_ex_draw_directed_pen_constants_and_coverage() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('layerExDraw.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(32,32);l.clear(0);
 var a=new GdiPlus.Appearance();
 a.addPen(0xffff0000,%[width:3,alignment:GdiPlus.PenAlignmentLeft],0,0);
 var b=new GdiPlus.Appearance();
 b.addPen(0xff00ff00,%[width:3,alignment:GdiPlus.PenAlignmentRight],0,0);
 var left=l.drawLine(a,2,10,26,10);var right=l.drawLine(b,2,10,26,10);
 if(left.y!=7||right.y!=10||left.height!=3||right.height!=3)throw new Exception('directed bounds');
 Debug.message('directed-ok');
 "#,
    );
    run_until(&mut r, "directed-ok");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 10, 8), [255, 0, 0, 255]);
    assert_eq!(px(&p, 10, 11), [0, 255, 0, 255]);
}

#[test]
fn overridden_update_observes_draw_bounds_before_script_resumes() {
    let (_dir, mut runtime) = fixture(
        r#"
    Plugins.link('layerExDraw.dll');
    var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);
    l.setSize(12,12);l.setImageSize(12,12);
    var calls=0;var seenX=-1;var seenW=-1;
    l.update=function(x,y,w,h){calls++;seenX=x;seenW=w;};
    var app=new GdiPlus.Appearance();app.addBrush(0xffff0000,0,0);
    l.clear(0);
    var box=l.drawRectangle(app,2,3,4,5);
    if(calls!=2||seenX!=2||seenW!=4||box.width!=4)throw new Exception('draw callback '+calls+' '+seenX+' '+seenW+' '+box.width);
    l.updateWhenDraw=false;
    l.drawRectangle(app,1,1,3,3);
    if(calls!=2) throw new Exception('disabled update');
    l.clear(0);
    if(calls!=3) throw new Exception('clear must always update');
    Debug.message('script-update-ok');
    "#,
    );
    run_until(&mut runtime, "script-update-ok");
}

#[test]
fn compressed_and_transformed_blits_survive_script_record_roundtrip() {
    let f = 1f32.to_bits();
    let mut words = vec![
        1, 88, 0, 0, 11, 11, 0, 0, 318, 318, 0x464d4520, 0x10000, 0, 4, 2, 0, 0, 0,
        960, 960, 254, 254,
    ];
    assert_eq!(words.len() * 4, 88);
    let mut record = |kind: u32, body: &[u32]| {
        words.extend([kind, 8 + body.len() as u32 * 4]);
        words.extend_from_slice(body);
    };
    // A single RLE8 strip in the middle of a bottom-up 2x3 bitmap.
    record(80, &[
        0,0,2,3,0,0,0,0,2,3,76,48,124,4,0,1,1,
        40,2,3,0x80001,1,4,0,0,2,0,0,0xff0000,0x01000102,
    ]);
    // A 2x1 source DC reflected about x = 1.
    record(77, &[
        0,3,2,4,0,3,2,1,0xcc0020,0,0,(-1f32).to_bits(),0,0,f,2f32.to_bits(),0,0,0,108,40,148,8,2,1,
        40,2,1,0x00200001,0,8,0,0,0,0,0xff0000,0x00ff00,
    ]);
    record(14, &[0,16,20]);
    words[12] = words.len() as u32*4;
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    let (_dir, mut runtime) = fixture_with_record(
        r#"
        Plugins.link('layerExDraw.dll');
        var w=new Window(),root=new Layer(w,null),l=new Layer(w,root);
        l.setImageSize(12,12);l.clear(0);
        var updates=0;
        l.update=function(){updates++;};
        l.loadRecord("plain.emf");
        if(!l.record || updates!=1)throw "missing first update";
        if(!l.saveRecord("savedata/bitmap.emf"))throw "failed to save embedded bitmaps";
        l.record=false;
        l.loadRecord("savedata/bitmap.emf");
        if(!l.redrawRecord()||updates!=3)throw "unexpected redraw count";
        Debug.message("bitmap-roundtrip-ok");
    "#,
        Some(&bytes),
    );
    run_until(&mut runtime, "bitmap-roundtrip-ok");
    let p = pixels(&runtime, 2);
    assert_eq!(px(&p, 0, 0)[3], 0);
    assert_eq!(px(&p, 0, 1), [255, 0, 0, 255]);
    assert_eq!(px(&p, 0, 2)[3], 0);
    assert_eq!(px(&p, 0, 3), [0, 255, 0, 255]);
    assert_eq!(px(&p, 1, 3), [255, 0, 0, 255]);
}
