// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Self-authored krkr_richtext scripts -> shared rich text -> layer pixels.
//! Text cases need a caller-supplied font (`CRYSIRROR_KRKR_FONT`); no font
//! files enter the repository.
use crysirror_core::{service::InputFrame, state::ClientId};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;

fn fixture(source: &str, font: Option<&std::path::Path>) -> (tempfile::TempDir, Runtime) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    if let Some(f) = font {
        std::fs::copy(f, d.path().join("assets/runtime.ttf")).unwrap();
    }
    std::fs::write(d.path().join("assets/startup.tjs"), source).unwrap();
    let p = serde_json::from_value(json!({"schema":2,"name":"richtext plugin","content_revision":"1","canvas":[64,32],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-richtext","config":{"canvas":[64,32]}}]})).unwrap();
    let path = d.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut a = AdapterRegistry::default();
    crysirror_krkr::register(&mut a).unwrap();
    let r = Runtime::with_registry(p, &path, &d.path().join("state"), a).unwrap();
    (d, r)
}

fn run_until(r: &mut Runtime, marker: &str) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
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
fn classes_constants_and_rect_drawing_reach_layer_pixels() {
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('krkr_richtext.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(64,32);
 if(RichText.HALIGN_JUSTIFY!=3||RichText.BREAK_BALANCED!=2||RichText.WRITING_VERTICAL_LR!=2||RichText.BIDI_DEFAULT_RTL!=3)throw new Exception('constants');
 var s=new RichText.Style();s.fontSize=30;s.fontWeight=700;s.italic=true;
 var c=s.clone();if(c.fontSize!=30||c.fontWeight!=700||!c.italic)throw new Exception('style clone');
 var a=new RichText.Appearance();if(!a.isEmpty)throw new Exception('empty appearance');
 a.addFill(0xffffffff);a.addStroke(0xff000000,2);a.setShadow(0x80000000,1,1);
 if(a.count!=3||a.clone().count!=3)throw new Exception('appearance count '+a.count);
 if(RichText.registerLocale('ja')!=1||RichText.registerLocale('en')!=2||RichText.registerLocale('ja')!=1)throw new Exception('locale');
 var p=new RichText.ParagraphLayout();p.lineSpacing=4;p.breakStrategy=RichText.BREAK_GREEDY;
 if(p.lineSpacing!=4||p.breakStrategy!=0||p.lineCount!=0)throw new Exception('paragraph props');
 var sl=new RichText.StyledLayout();sl.writingMode=RichText.WRITING_VERTICAL_RL;if(sl.writingMode!=1||sl.isValid)throw new Exception('styled props');
 l.drawRectEx(2,2,4,4,0xffff0000);
 l.drawRectEx(10,2,6,6,0xff0000ff,0xff00ff00,1);
 var atlas=new RichText.TextureAtlas(l);atlas.clear();
 var rr=new RichTextRender();rr.defaultFontSize=30;rr.defaultAlign=0;
 if(rr.defaultFontSize!=30||rr.defaultAlign!=0||rr.defaultColor!=0xffffff||rr.renderCount!=0)throw new Exception('render defaults');
 Debug.message('richtext-basic-done');
 "#,
        None,
    );
    run_until(&mut r, "richtext-basic-done");
    let p = pixels(&r, 2);
    assert_eq!(px(&p, 3, 3), [255, 0, 0, 255]);
    assert_eq!(px(&p, 7, 7)[3], 0);
    assert_eq!(px(&p, 13, 5), [0, 0, 255, 255]);
    // The 1px stroke is centred on the rectangle edge.
    let edge = px(&p, 10, 4);
    assert!(edge[1] > 100 && edge[0] == 0 && edge[3] == 255, "stroke {edge:?}");
}

#[test]
fn registered_font_draws_text_and_text_render_reports_characters() {
    let Some(font) = std::env::var_os("CRYSIRROR_KRKR_FONT") else {
        eprintln!("CRYSIRROR_KRKR_FONT unset: rich text font cases not run");
        return;
    };
    let (_d, mut r) = fixture(
        r#"
 Plugins.link('krkr_richtext.dll');
 var w=new Window();var root=new Layer(w,null);var l=new Layer(w,root);l.setImageSize(64,32);
 if(!RichText.registerFont('runtime.ttf','main'))throw new Exception('register');
 if(RichText.registerFont('missing.ttf','none'))throw new Exception('missing font registered');
 if(!RichText.registerCollection('ui',['main']))throw new Exception('collection');
 var s=new RichText.Style();s.setFonts(['main']);s.fontSize=20;
 var a=new RichText.Appearance();a.setColor(0xffffffff);
 var lay=new RichText.Layout();lay.layout('AB',s);
 if(lay.charCount!=2||lay.width<=0||lay.ascent>=0)throw new Exception('layout '+lay.width+' '+lay.ascent);
 var b=l.drawTextEx('A',2,24,s,a);
 if(b[2]<=0||b[3]<=0)throw new Exception('draw bounds');
 var p=new RichText.ParagraphLayout();p.layout('AB AB AB AB',30,s);
 if(p.lineCount<2)throw new Exception('wrap '+p.lineCount);
 var info=p.getLineInfo(0);if(info.startIndex!=0||info.width<=0)throw new Exception('line info');
 var sl=new RichText.StyledLayout();
 sl.layout('<start diff="10"/>a<b>b</b>c',200,100,0,0,%["default"=>s],%["default"=>a]);
 if(!sl.isValid||sl.totalCharCount!=3)throw new Exception('styled '+sl.totalCharCount);
 sl.resolveAllTimings(1,false);
 var t=sl.getResolvedTimings();if(t.count!=3||t[2].delay!=20)throw new Exception('timings');
 if(sl.calcShowCount(15)!=2)throw new Exception('show count');
 var l2=new Layer(w,root);l2.setImageSize(64,32);
 var atlas=new RichText.TextureAtlas(l2);
 if(!atlas.addStyledLayout(sl))throw new Exception('atlas add');
 atlas.commit();
 var rects=atlas.getCopyRects(sl,0,20);if(rects.count!=3||rects[1].delay!=10)throw new Exception('copy rects');
 var rr=new RichTextRender();
 rr.onEval=function(n){return n=='who'?'XY':'';};
 rr.setRenderSize(200,100);rr.setDefault(%[face:'main',fontsize:20]);rr.clear();
 rr.render('a$who;%lL;b%l;',0,10,0);rr.done();
 if(rr.renderCount!=4||rr.renderText!='aXYb')throw new Exception('render '+rr.renderCount+' '+rr.renderText);
 var cs=rr.getCharacters(0,0);if(cs[3].delay!=30||cs[3].link!=0||cs[3].linkName!='L')throw new Exception('characters');
 var names=rr.getLinkNames();if(names.count!=1||names[0]!='L')throw new Exception('links');
 var lr=rr.getLinkRects(0)[0];if(!rr.isLinkContains(0,lr.left+1,lr.top+1)||rr.getLinkOfPosition(lr.left+1,lr.top+1)!=0)throw new Exception('link hit');
 var d=rr.drawToLayer(l,32,0);if(d[2]<=0)throw new Exception('drawToLayer');
 Debug.message('richtext-font-done');
 "#,
        Some(std::path::Path::new(&font)),
    );
    run_until(&mut r, "richtext-font-done");
    let p = pixels(&r, 2);
    let lit = (0..32).flat_map(|y| (0..16).map(move |x| (x, y))).filter(|&(x, y)| px(&p, x, y)[3] > 128).count();
    assert!(lit > 10, "glyph coverage {lit}");
    let render = (0..32).flat_map(|y| (32..64).map(move |x| (x, y))).filter(|&(x, y)| px(&p, x, y)[3] > 128).count();
    assert!(render > 10, "drawToLayer coverage {render}");
    let a = pixels(&r, 3);
    let cells = (0..32).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| px(&a, x, y)[3] > 128).count();
    assert!(cells > 10, "atlas coverage {cells}");
}
