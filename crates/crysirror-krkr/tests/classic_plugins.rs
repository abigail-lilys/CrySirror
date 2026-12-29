// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! KiriKiri classic plugin calls through Plugins.link.
use crysirror_core::service::InputFrame;
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
fn run(script: &str) {
    run_files(script, |_| {});
}
fn run_files(script: &str, setup: impl FnOnce(&std::path::Path)) {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("assets")).unwrap();
    setup(&d.path().join("assets"));
    std::fs::write(d.path().join("assets/startup.tjs"), script).unwrap();
    let p=serde_json::from_value(json!({"schema":2,"name":"classic plugins","content_revision":"1","canvas":[1920,1080],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-classic","config":{"canvas":[1920,1080]}}]})).unwrap();
    let path = d.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&p).unwrap()).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut runtime = Runtime::with_registry(p, &path, &d.path().join("state"), registry).unwrap();
    for _ in 0..100 {
        runtime.tick(1, InputFrame::default()).unwrap();
        if runtime.inspect()["sessions"][0]["native"]["log_tail"]
            .to_string()
            .contains("classic-ok")
        {
            let log = runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string();
            if script.contains("wmrStartDump") {
                assert!(log.contains("Message: msg=0000007B"));
                assert!(!log.contains("Message: msg=00000159"));
            }
            if script.contains("irr-log-hint") {
                assert!(log.contains("irr-log-hint: detail"), "{log}");
                assert!(!log.contains("irr-ignored"), "{log}");
            }
            if script.contains("displayTopic") {
                assert!(log.contains("Help page"));
                assert!(!log.contains("forbidden"));
            }
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!(
        "script did not finish {:?}",
        runtime.inspect()["sessions"][0]["native"]["log_tail"]
    );
}
#[test]
fn file_and_character_codecs() {
    run(r#"
Plugins.link('base64.dll');Plugins.link('encode.dll');
var file=System.dataPath+"buffer.bin";
if(Base64.decode("YWJj",file)!="900150983cd24fb0d6963f7d28e17f72")throw new Exception("digest");
if(Base64.encode(file)!="YWJj")throw new Exception("file");
var codes=["Shift_JIS","EUC-JP","UTF-8"];
for(var i=0;i<3;i++){
var data=Encode.encode("日本",codes[i]);
if(data.length!=(i==2?6:4)||Encode.decode(data,codes[i])!="日本")throw new Exception("encoding");
}
Debug.message("classic-ok");"#)
}

#[test]
fn qr_bmp_and_display() {
    run(r#"
Plugins.link('qrcode.dll');Plugins.link("imgsav.dll");Plugins.link("adjustmoni.dll");
var w=new Window();var base=new Layer(w,null);var l=new Layer(w,base);
if(l.drawQRCode("ABC",0,1,false,2)!==void||l.imageWidth!=29||l.imageHeight!=29)throw new Exception("qr");
if(l.getMainPixel(4,4)!=0||l.getMainPixel(3,4)!=0xffffff)throw new Exception("margin");
if(l.drawQRCode("",0,1,false,2)===void)throw new Exception("empty");
saveLayerImage(l,System.dataPath+"test.bmp","bmp");
Plugins.link("base64.dll");
if(Base64.encode(System.dataPath+"test.bmp").substr(0,2)!="Qk")throw new Exception("bmp");
var m=AdjustMoni(%[window:w]);var p=AdjustMoni(%[window:w,left2:-2,top2:m.bottom,width2:20,height2:20]);
if(m.right!=System.screenWidth||p.x!=0||p.y!=m.bottom-20)throw new Exception("display");
Debug.message("classic-ok");"#)
}
#[test]
fn registry_and_scripts() {
    run(r#"
Plugins.link("registory.dll");Plugins.link("getabout.dll");Plugins.link("wsh.dll");
var path="HKEY_CURRENT_USER\\Software\\Game";
System.writeRegValue(path+"\\Name","Title");
System.writeRegValue(path+"2\\N",5);
if(System.readRegValue(path+"\\name")!="Title")throw new Exception("lookup");
System.deleteRegKey(path);
if(System.readRegValue(path+"\\name")!==void||System.readRegValue(path+"2\\N")!=5)throw new Exception("key");
System.deleteRegValue(path+"2\\N");
if(System.readRegValue(path+"2\\N")!==void)throw new Exception("value");
if(!System.getAboutString().length||Scripts.execWSH("21*2","JScript")!=42)throw new Exception("js");
Debug.message("classic-ok");"#)
}
#[test]
fn drawing_devices() {
    run(r#"
Plugins.link("drawdevice.dll"); Plugins.link("drawdeviced3d.dll");
Plugins.link("DrawDeviceZ.dll");Plugins.link("drawdevicez_d3d9.dll"); Plugins.link("ogre.dll");
var w=new Window(); w.setInnerSize(640,360);
var d=new DrawDeviceD3D(320,180);w.drawDevice=d.interface; w.visible=true;
var l=new Layer(w,null);
if(d.width!=320||d.destWidth!=640||l.width!=320||!d.getVisible(0))throw new Exception("device size");
d.defaultVisible=false;
var l2=new Layer(w,null);
if(d.getVisible(1))throw new Exception("default");
d.setVisible(1,true);d.setVisible(0,false);d.setSize(640,360);d.width=500;
if(!d.getVisible(1)||d.getVisible(0)||d.width!=500||d.height!=360)throw new Exception("device state");
var w2=new Window();w2.drawDevice=new PluggedDrawDevice();w2.drawDevice=new OgreDrawDevice();
var z=new DrawDeviceZ();w2.drawDevice=z.interface;z.recreate();
Debug.message("classic-ok");"#)
}
#[test]
fn window_messages_audio_and_regex() {
    run(r#"
Plugins.link("psdfile.dll");var originalPSD=PSD;Plugins.link("psd.dll");
if(PSD!==originalPSD)throw new Exception("psd global");
Plugins.link("wutcwf.dll");Plugins.link("tasktray.dll");Plugins.link("wmrdump.dll");
Plugins.link("messenger.dll");Plugins.link("htmlhelp.dll");
Plugins.link("utf8hack.dll");Plugins.link("oniguruma.dll");Plugins.link("xpressive.dll");
var re=new RegExp("a[bc]+");if(!re.test("xab"))throw new Exception("regex");
var w=new Window();var w2=new Window();
w.tasktrayEnable=1;w.tasktrayHint="hello";
if(!w.tasktrayEnable||w2.tasktrayEnable||w.tasktrayHint!="hello")throw new Exception("tray");
w.popupTasktrayInfo(1,"","hello",1500);
wmrStartDump(w);w2.sendUserMessage(123,44,55);wmrStopDump(w);
w2.sendUserMessage(345,44,55);
Debug.message("classic-ok");"#)
}
#[test]
fn magick_geometry_color_layer_and_storage() {
    run(r#"
Plugins.link("Magick++.dll");
var w=new Window();var l=new Layer(w,null);
var g=new MagickPP.Geometry("3x2");
var c=MagickPP.Color.RGB(1,0,0);
var im=MagickPP.Image._ctor(g,c);im.rotate(90);im.negate(false);
im.display(l);
if(l.imageWidth!=2||l.imageHeight!=3||l.getMainPixel(0,0)!=0xffff)throw new Exception("display");
var snap=MagickPP.Image._layer(l);
snap.resize(new MagickPP.Geometry("5x4!"));
var path=System.dataPath+"m.png";snap.write(path);
var copy=new MagickPP.Image();copy.read(path);
if(copy.columns!=5||copy.rows!=4||im.columns!=2)throw new Exception("snapshot");
Debug.message("classic-ok");"#)
}

#[test]
fn pocket_layer() {
    use pocket_package::{bundle::fnv1a64, package_format::*};
    fn package(script: &str) -> Vec<u8> {
        let terminated = format!("{script}\0");
        let js = terminated.as_bytes();
        let mut data = vec![0; 80];
        for (offset, n) in [
            (0, BUNDLE_MAGIC),
            (4, BUNDLE_VERSION),
            (8, 12),
            (12, 1),
            (64, SECTION_JS),
            (72, 80),
            (76, js.len() as u32),
        ] {
            data[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
        }
        data[16..24].copy_from_slice(&fnv1a64(&[js]).to_le_bytes());
        data.extend_from_slice(js);
        data.resize(data.len().next_multiple_of(16), 0);
        data.extend_from_slice(&fnv1a64(&[&data]).to_le_bytes());
        data
    }
    let bytes = package(
        r#"ui.svcOpen("pocket.overlay");globalThis.frame=(buttons,a,b,c,d,e,f,g,h,p)=>{
ui.svcSend(ui.svcPoll().trim()+buttons+":"+p.x);ui.setProp(1,64,0xff0000ff);
};"#,
    );
    run_files(
        r#"
Plugins.link("krkrpocket.dll");
var w=new Window();var l=new Layer(w,null);l.setImageSize(640,360);
var ui=new PocketUI(l,"test.pkb","");
ui.buttons=PocketUI.BUTTON_DOWN;ui.setPointer(22,33,true);ui.post("abc");
ui.transparent=true;ui.gpuRecord=true;
if(ui.width!=640||ui.height!=360||!ui.tick()||ui.receive()!="abc64:22"||ui.receive()!==void)throw new Exception("input");
if(l.getMainPixel(2,3)!=0xff0000)throw new Exception("pixels");
var dest=new Layer(w,l);dest.setImageSize(12,12);
var gc=new GLCompositor(w);
gc.capture(dest,function(width,height){
 if(!ui.drawGPU(2,2,0.01))throw new Exception("canvas submit");
},void,0xff000000);
if(!ui.gpuItems||dest.getMainPixel(3,3)!=0xff0000||dest.getMainPixel(0,0)!=0)throw new Exception("canvas pixel");
Debug.message("classic-ok");
"#,
        |assets| std::fs::write(assets.join("test.pkb"), bytes).unwrap(),
    );
}
#[test]
fn irrlicht_scene_and_textures() {
    run(r#"
Plugins.link("krrlicht.dll");
var w=new Window();var l=new Layer(w,null);
var device=new Irrlicht.SimpleDevice(w,64,64);
var color=new Irrlicht.SColor(0xff123456);color.red=20;
if(color.red!=20||color.green!=52)throw new Exception("color");
var drv=device.videoDriver;
var mgr=device.sceneManager;
var cube=mgr.addCubeSceneNode(3);
mgr.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-8),new Irrlicht.vector3df(0,0,0));
mgr.drawAll();
var im=drv.createScreenShot();var tex=drv.addTexture2("shot",im);
if(drv.getTextureCount()!=1||drv.findTexture("shot")!=tex)throw new Exception("texture");
l.copyITexture(tex);
if(l.imageWidth!=64||l.getMainPixel(32,32)==0)throw new Exception("scene");
mgr.clear();mgr.drawAll();drv.draw2DImage(tex,new Irrlicht.position2di(0,0));
device.updateToLayer(l,16,16,32,32);
if(l.imageWidth!=32||l.getMainPixel(16,16)==0)throw new Exception("copy");
var child=new Irrlicht.Window(w,0,0,64,64);
child.sceneManager.addSphereSceneNode(2);child.sceneManager.drawAll();
child.setPos(4,3);if(child.left!=4||child.top!=3)throw new Exception("position");
var dd=new Irrlicht.DrawDevice(64,64);w.drawDevice=dd.interface;
dd.sceneManager.addCubeSceneNode(3);dd.sceneManager.drawAll();
if(l.children.count!=2||l.children[0].left!=4||!l.children[1].visible||l.children[1].getMainPixel(32,32)==0)throw new Exception("window scene");
var old=l.children[1];w.drawDevice=new Window.BasicDrawDevice();
if(old.visible)throw new Exception("stale device");
Debug.message("classic-ok");"#)
}

#[test]
fn static_help() {
    run_files(
        r#"Plugins.link("htmlhelp.dll");HtmlHelp.displayTopic("help.htm");Debug.message("classic-ok");"#,
        |assets| {
            std::fs::write(
                assets.join("help.htm"),
                b"<p>Help page</p><script>forbidden()</script>",
            )
            .unwrap()
        },
    );
}

#[test]
fn extended_patterns() {
    run(r##"
Plugins.link("oniguruma.dll");
var re=new RegExp("(?<=#)([a-z])\\1","ig");
if(!re.test("😀#aa#bb")||re.index!=3||re.start!=5||re.lastParen!="a"||re.rightContext!="#bb")throw new Exception("context");
if(re.exec("😀#aa#bb")[1]!="b"||RegExp.last!=re)throw new Exception("exec");
if("#aa#bb".replace(re,function(m){return "["+m[1]+"]";})!="#[a]#[b]")throw new Exception("callback");
var sep=new RegExp(":(?=[0-9])");
if("a:2:b:3".split(sep).join("|")!="a|2:b|3")throw new Exception("split");
if([].split(sep,"a:2:b:3").count!=3)throw new Exception("array");
Plugins.link("xpressive.dll");
if(/(ab)\1/g.replace("abab_abab","!")!="!_!")throw new Exception("literal");
Debug.message("classic-ok");"##)
}

#[test]
fn wsh_jscript_storage_and_inline_share_the_same_context() {
    run_files(
        r#"
        Plugins.link("wsh.dll");
        var testValue = 6;
        Scripts.execWSH("var factor = 7;", "JScript");
        if (Scripts.execStorageWSH("scale.JS") != 42 || testValue != 42) throw "JS storage";
        Scripts.addProgId("calc", "JScript");
        if (Scripts.execStorageWSH("read.calc") != 43) throw "JS alias";
        if (Scripts.execStorageWSH("read.calc", "js") != 44) throw "explicit JS";
        if (Scripts.execWSH("kirikiri.testValue", "JScript") != 44) throw "JS global";
        Debug.message("classic-ok");
        "#,
        |assets| {
            std::fs::write(assets.join("scale.JS"), "kirikiri.testValue *= factor;").unwrap();
            std::fs::write(assets.join("read.calc"), "++kirikiri.testValue;").unwrap();
        },
    );
}

#[test]
fn wsh_ruby_storage_and_global_dispatch() {
    run_files(r#"
Plugins.link("wsh.dll");
var testValue=9;
function twice(v) { return v*2; }
Scripts.execStorageWSH("test.rb");
if(testValue!=18)throw "ruby global";
if(Scripts.execWSH("$n += 1; kirikiri.testValue + $n", "RubyScript")!=22)throw "ruby persistence";
Scripts.addProgId("custom","RubyScript");
if(Scripts.execWSH("6 * 7","custom")!=42)throw "ruby alias";
Debug.message("classic-ok");"#,
        |assets| std::fs::write(assets.join("test.rb"), "$n = 3; $kirikiri.testValue = kirikiri.twice(kirikiri.testValue)").unwrap());
}

#[test]
fn wsh_vbs_storage_shared_environment() {
    run_files(
        r#"
Plugins.link("wsh.dll");
var testValue = "";
Scripts.execStorageWSH("test.vbs");
if(testValue!="A-B-C:6")throw new Exception("storage "+testValue);
Scripts.execWSH("Call Inc(total)\nkirikiri.testValue = Twice(total)", "VBScript");
if(testValue!=14)throw new Exception("scope "+testValue);
Scripts.execWSH("kirikiri.testValue = kirikiri.testValue + 1", "JScript");
if(testValue!=15)throw new Exception("js alias");
Scripts.addProgId("sCr", "VBScript");
Scripts.execStorageWSH("sample.SCR");
if(testValue!=16)throw "storage alias";
Scripts.addProgId("scr","{F414C260-6AC0-11CF-B6D1-00AA00BBBB58}");
Scripts.execWSH("kirikiri.testValue += 3", "SCR");
if(testValue!=19)throw "override";
Debug.message("classic-ok");"#,
        |assets| {
            std::fs::write(
                assets.join("sample.SCR"),
                "kirikiri.testValue = kirikiri.testValue + 1",
            )
            .unwrap();
            std::fs::write(
                assets.join("test.vbs"),
                r#"Option Explicit
Dim total, parts, i
Sub Inc(ByRef n)
  n = n + 1
End Sub
Function Twice(ByVal x)
  Twice = x * 2
End Function
parts = Split("a,b,c", ",")
total = 0
For i = 0 To UBound(parts)
  parts(i) = UCase(parts(i))
  total = total + i + 1
Next
If total > 0 Then
  kirikiri.testValue = Join(parts, "-") & ":" & CStr(total)
End If
"#,
            )
            .unwrap();
        },
    );
}

#[test]
fn magick_drawable_lists() {
    run(r#"Plugins.link("Magick++.dll");
var w=new Window();var l=new Layer(w,null);
var im=MagickPP.Image._ctor(new MagickPP.Geometry("12x12"),MagickPP.Color.RGB(1,0,0));
var d=MagickPP.Drawable;
im.fillColor=MagickPP.Color.RGB(0,1,0);
im.draw([d.PushGraphicContext(),d.Translation(3,4),d.FillColor(MagickPP.Color.RGB(0,0,1)),d.Rectangle(0,0,4,4),d.PopGraphicContext(),d.Point(0,1)]);
im.display(l);
if(l.getMainPixel(0,1)!=0xff00||l.getMainPixel(4,5)!=0xff||l.getMainPixel(1,1)!=0xff0000)throw new Exception("context");
im.draw([d.PushPattern("p",0,0,2,2),d.Point(0,0),d.PopPattern(),d.FillPattern("p"),d.Rectangle(0,0,12,12)]);
im.display(l);
if(l.getMainPixel(8,8)!=0xff00||l.getMainPixel(9,9)!=0xff0000)throw new Exception("pattern");
Debug.message("classic-ok");"#)
}

#[test]
fn tray_owner_callbacks() {
    run(
        r#"Plugins.link("tasktray.dll");Plugins.link("messenger.dll");
var w=new Window(),sender=new Window(),events="";
w.tasktrayEnable=1;
w.onTasktrayMouseDown=function(x,y,b,s){events+="d"+b;};
w.onTasktrayMouseUp=function(x,y,b,s){events+="u"+b;};
w.onTasktrayDoubleClick=function(x,y,b,s){events+="c"+b;};
sender.sendUserMessage(0x8a1f,0,0x201);
sender.sendUserMessage(0x8a1f,0,0x202);
sender.sendUserMessage(0x8a1f,0,0x206);
w.tasktrayEnable=0;
sender.sendUserMessage(0x8a1f,0,0x207);
if(events!="d0u0c1")throw new Exception("tray "+events);
Debug.message("classic-ok");"#,
    )
}

#[test]
fn irrlicht_obj() {
    run_files(
        r#"Plugins.link("krrlicht.dll");
var w=new Window(),l=new Layer(w,null);
var device=new Irrlicht.SimpleDevice(w,64,64),mgr=device.sceneManager;
var mesh=mgr.getMesh("test.obj");
if(mesh.getMeshType()!=Irrlicht.EAMT_OBJ||mesh.getFrameCount()!=1)throw new Exception("obj");
var node=mgr.addAnimatedMeshSceneNode(mesh,null,7);
node.name="model";
if(node!=mgr.getSceneNodeFromId(7)||node!=mgr.getSceneNodeFromName("model")||!node.setFrameLoop(0,0))throw new Exception("node");
node.setMaterialFlag(Irrlicht.EMF_LIGHTING,false);
mgr.drawAll();device.updateToLayer(l,0,0,64,64);
if(l.getMainPixel(32,32)!=0xffffff||l.getMainPixel(0,0)!=0)throw new Exception("render");
var fly=mgr.createFlyCircleAnimator(new Irrlicht.vector3df(0,0,0),2,0,new Irrlicht.vector3df(0,1,0));
node.addAnimator(fly);mgr.drawAll();
if(node.position.x!=-2)throw new Exception("fly");
node.removeAnimator(fly);
node.addAnimator(mgr.createDeleteAnimator(0));mgr.drawAll();device.updateToLayer(l,0,0,64,64);
if(l.getMainPixel(32,32)!=0)throw new Exception("remove");
Debug.message("classic-ok");"#,
        |assets| {
            std::fs::write(
                assets.join("test.obj"),
                b"v -3 -3 0\nv 3 -3 0\nv 3 3 0\nv -3 3 0\nf -4 -3 -2 -1\n",
            )
            .unwrap();
        },
    );
}

#[test]
fn xml_xpath_and_adjacent_text() {
    run(r#"Plugins.link("win32ole.dll");
var doc=new WIN32OLE("Msxml2.DOMDocument.6.0");
if(!doc.loadXML("<root xmlns:s='urn:test'><s:book n='1'>A</s:book><s:book n='2'>Book B</s:book></root>"))throw new Exception("xml");
var b=doc.selectSingleNode("//s:book[@n>1 and starts-with(.,'Book')]");
if(b.text!="Book B"||b.selectSingleNode("preceding-sibling::*[1]").text!="A")throw new Exception("predicate");
if(doc.selectNodes("//s:book[1] | //s:book[2]").length!=2)throw new Exception("union");
doc.setProperty("SelectionLanguage","XPath");
doc.setProperty("SelectionNamespaces","xmlns:alias='urn:test'");
if(doc.getProperty("SelectionNamespaces")!="xmlns:alias='urn:test'"||doc.documentElement.selectNodes("alias:book").length!=2)throw "namespace";
var a=b.firstChild,x=doc.createTextNode("!"),y=doc.createTextNode("?");
b.appendChild(x);b.appendChild(y);
x.nodeValue="-";
if(b.childNodes.length!=3||a.text!="Book B"||y.text!="?"||b.text!="Book B-?")throw new Exception("alias");
var copied=b.cloneNode(true);
if(copied.childNodes.length!=3||copied.text!="Book B-?")throw "clone";
b.removeChild(x);
if(b.text!="Book B?"||x.parentNode!=null||b.childNodes.length!=2)throw new Exception("detach");
var rx=new WIN32OLE("VBScript.RegExp");
rx.Pattern="(?<=:)([A-Z])\\1";
if(!rx.Test(":BB")||rx.Replace(":BB","$1")!=":B")throw new Exception("ole regex");
Debug.message("classic-ok");"#)
}

#[test]
fn wsh_class_scope() {
    run_files(
        r#"Plugins.link("wsh.dll");
var sum=0;
Scripts.execStorageWSH("counter.vbs");
if(sum!=43)throw new Exception("class "+sum);
Debug.message("classic-ok");"#,
        |assets| {
            std::fs::write(
                assets.join("counter.vbs"),
                r#"Option Explicit
Class Counter
    Private current
    Private Sub Class_Initialize()
        current = 1
    End Sub
    Public Property Get Amount()
        Amount = current
    End Property
    Public Property Let Amount(ByVal value)
        current = value
    End Property
    Public Function Increase(ByVal n)
        current = current + n
        Increase = Me.Amount
    End Function
End Class
Dim one, two
Set one = New Counter
Set two = New Counter
one.Amount = 40
kirikiri.sum = one.Increase(2) + two.Amount
"#,
            )
            .unwrap();
        },
    );
}

#[test]
fn dialog_resources_and_scoped_blobs() {
    use crysirror_resource::pe::{PeData, PeRawResource, PeResourceName as Key};
    let mut pe = vec![0u8; 1024];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    for (at, value) in [(0x84, 0x14cu16), (0x86, 1), (0x94, 224), (0x98, 0x10b)] {
        pe[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    for (at, value) in [
        (0x3c, 0x80u32),
        (0xb4, 0x400000),
        (0xd0, 0x2000),
        (0xd4, 512),
        (0xf4, 16),
        (0x108, 0x1000),
        (0x10c, 512),
        (0x180, 512),
        (0x184, 0x1000),
        (0x188, 512),
        (0x18c, 512),
    ] {
        pe[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    pe[0x178..0x17d].copy_from_slice(b".rsrc");

    let words = [
        0u16, 0, 0, 0, 1, 0, 0, 180, 70, 0, 0, 65, 0, 0, 0, 0, 0, 0x5000, 1, 2, 40, 10, 7, 0xffff,
        129, 66, 0, 0,
    ];
    let row = PeRawResource {
        name: Key::Id(101),
        language: 0,
        bytes: words.into_iter().flat_map(u16::to_le_bytes).collect(),
    };
    let image = PeData::parse(&pe)
        .unwrap()
        .with_resources(&[(Key::Id(5), row)])
        .unwrap();
    run_files(
        r#"Plugins.link("win32dialog.dll");
var d=new WIN32Dialog();
d.loadResource("res.bin",101);
if(d.getItemClassName(7)!="Edit")throw new Exception("resource");
var b=new WIN32Dialog.Blob(24);
b.setDWord(0,0x12345678);
b.setDWordLong(4,0x123456789);
b.setText(12,"日本語");
var r=WIN32Dialog.Blob.ReferPointer(b.pointer);
if(r.getByte(0)!=0x78||r.getWord(1)!=0x3456||r.getDWordLong(4)!=0x123456789||r.getText(12)!="日本語")throw new Exception("blob");
var p=WIN32Dialog.getStringAddress("テスト");
b.setDWord(12,p);
if(b.getText(12)!="テスト"||WIN32Dialog.Blob.ReferPointer(p).getWord(6)!=0)throw "text ticket";
var oct=WIN32Dialog.getOctetAddress(<% 12 34 56 %>);
if(WIN32Dialog.Blob.ReferPointer(oct).getWord(0)!=0x3412)throw "byte ticket";
var caught=false;try{b.getDWord(21);}catch(e){caught=true;}
if(!caught)throw new Exception("bounds");
Debug.message("classic-ok");"#,
        |assets| std::fs::write(assets.join("res.bin"), image).unwrap(),
    );
}

#[test]
fn irrlicht_collision_response() {
    run(r#"
Plugins.link("krrlicht.dll");
var window=new Window();
var dev=new Irrlicht.SimpleDevice(window,32,32);
var mgr=dev.sceneManager;
var floor=mgr.addCubeSceneNode(10);
var body=mgr.addEmptySceneNode(null,23);
body.position.y=10;
var world=mgr.createTriangleSelectorFromBoundingBox(floor);
var zero=new Irrlicht.vector3df(0,0,0);
var a=mgr.createCollisionResponseAnimator(world,body,new Irrlicht.vector3df(1,2,1),zero,zero,0.001);
body.addAnimator(a);
body.position.y=-20;
body.position.x=2;
mgr.drawAll();
if(body.position.y<6.99||body.position.y>7.02||body.position.x<1.99||a.isFalling())throw "collision";
if(a.world!=world||mgr.getGUIEnvironment()!=dev.guiEnvironment)throw "services";
body.removeAnimator(a);
body.position.y=-20;
mgr.drawAll();
if(body.position.y!=-20)throw "removed";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_driver_target_and_clip() {
    run(r#"
Plugins.link("krrlicht.dll");
var window=new Window(), layer=new Layer(window,null);
var dev=new Irrlicht.SimpleDevice(window,32,32), drv=dev.videoDriver;
var tex=drv.createRenderTargetTexture(new Irrlicht.dimension2di(16,16),"scratch");
if(!drv.setRenderTarget(tex,1,1,new Irrlicht.SColor(0xff123456)))throw "target";
if(drv.getCurrentRenderTargetSize().width!=16||drv.getScreenSize().height!=32)throw "size";
var origin=new Irrlicht.position2di(0,0);
var center=new Irrlicht.position2di(8,8);
drv.draw2DLine(origin,center,new Irrlicht.SColor(0xffffffff));
drv.draw2DPolygon(center,5,new Irrlicht.SColor(0xff00ff00),6);
drv.setRenderTarget(null,1,1,new Irrlicht.SColor(0xff000000));
drv.renameTexture(tex,"renamed");
if(drv.findTexture("renamed")!=tex||drv.findTexture("scratch")===tex)throw "rename";
drv.viewport=new Irrlicht.recti(1,1,12,12);
drv.draw2DImage2(tex,origin,new Irrlicht.recti(0,0,16,16),new Irrlicht.recti(2,1,16,16),new Irrlicht.SColor(0xffffffff),1);
layer.copyIImage(drv.createScreenShot());
if(layer.getMainPixel(1,5)!=0||layer.getMainPixel(11,1)!=0x123456||layer.getMainPixel(12,1)!=0)throw "clip";
drv.makeColorKeyTexture2(tex,new Irrlicht.position2di(15,15));
layer.copyITexture(tex);
if(layer.getMaskPixel(15,15)!=0)throw "alpha";
drv.makeNormalMapTexture(tex,1);
layer.copyITexture(tex);
if((layer.getMainPixel(15,15)&255)<250)throw "normal";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_matrix_and_bounds() {
    run(r#"
Plugins.link("krrlicht.dll");
var a=new Irrlicht.vector3df(3,4,0),b=new Irrlicht.vector3df(0,1,0);
if(a.length!=5||a.lengthSQ!=25||a.crossProduct(b).z!=3||a.dotProduct(b)!=4)throw "vectors";
var m=new Irrlicht.matrix4(),inv=new Irrlicht.matrix4();
m.setTranslation(a);
if(!m.getInverse(inv)||inv.getTranslation().y!=-4)throw "inverse";
var bb=new Irrlicht.aabbox3df();
m.transformBoxEx(bb);
if(!bb.isPointInside(a)||bb.getCenter().y!=4||bb.getExtent().x!=2)throw "bounds";
var c=new Irrlicht.vector2df(4,3);
c.length=10;
if(c.x!=8||c.y!=6)throw "length";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_node_tree_and_camera() {
    run(r#"
Plugins.link("krrlicht.dll");
var window=new Window(),dev=new Irrlicht.SimpleDevice(window,32,32);
var mgr=dev.sceneManager, p=mgr.addEmptySceneNode(),cube=mgr.addCubeSceneNode(2);
if(p.parent!=mgr.getRootSceneNode())throw "root";
p.position.x=3;
p.addChild(cube);
cube.position.z=2;
if(cube.getAbsolutePosition().x!=3||cube.getAbsoluteTransformation().getTranslation().z!=2)throw "position";
if(cube.getTransformedBoundingBox().minEdge.x!=2||cube.getBoundingBox().maxEdge.y!=1)throw "bbox";
cube.getMaterial(0).lighting=0;
if(cube.getMaterial(0).lighting)throw "material";
var cam=mgr.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-10),new Irrlicht.vector3df(0,0,0));
if(mgr.activeCamera!=cam||cam.getViewMatrix().getTranslation().z!=10)throw "camera";
cam.fov=1.0;mgr.drawAll();
if(!p.removeChild(cube)||p.removeChild(cube))throw "detach";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_procedural_meshes() {
    run(r#"
Plugins.link("krrlicht.dll");
var win=new Window(),dev=new Irrlicht.SimpleDevice(win,32,32);
var m=dev.sceneManager, d=dev.videoDriver;
var dim=new Irrlicht.dimension2di(4,4);
var ball=m.addSphereMesh("ball",1,8,8);
if(ball!=m.getMesh("ball")||ball.getMeshBufferCount()!=1||!ball.getMeshBuffer(0))throw "cache";
var hills=m.addHillPlaneMesh("hills",new Irrlicht.dimension2df(1,1),dim,null,0.4);
var water=m.addWaterSurfaceSceneNode(hills,0.3,100,5);
var arrow=m.addArrowMesh("arrow");
var terrain=m.addTerrainMesh("terrain",null,d.createImage(0,dim),new Irrlicht.dimension2df(1,1),2);
m.addMeshSceneNode(arrow);
m.addMeshSceneNode(terrain);
m.addMeshSceneNode(ball);
if(water.getBoundingBox().getExtent().x!=4)throw "size";
m.drawAll();
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_visible_lights_billboard_and_fog() {
    run(r#"
Plugins.link("krrlicht.dll");
var win=new Window(), l=new Layer(win,null), dev=new Irrlicht.SimpleDevice(win,64,64);
var m=dev.sceneManager,d=dev.videoDriver;
var red=new Irrlicht.SColor(0xffff0000), blue=new Irrlicht.SColor(0xff0000ff);
var color=new Irrlicht.SColorf(red);
color.setColorComponentValue(1,0.5);
if(color.toSColor().color!=0xffff7f00||blue.getInterpolated(red,0).color!=red.color)throw "color";
var b=m.addBillboardSceneNode(null,new Irrlicht.dimension2df(4,4),new Irrlicht.vector3df(0,0,0),44,red,blue);
var a=new Irrlicht.SColor(0),z=new Irrlicht.SColor(0);
b.getColor(a,z);
if(b.id!=44||a.color!=red.color||z.color!=blue.color||b.getBoundingBox().getExtent().x!=4)throw "billboard";
var cam=m.addCameraSceneNode(null,new Irrlicht.vector3df(8,0,0),new Irrlicht.vector3df(0,0,0));
m.drawAll(); l.copyIImage(d.createScreenShot());
if((l.getMainPixel(32,26)>>16)<=128||(l.getMainPixel(32,38)&255)<=128)throw "facing";
b.setColor2(blue);m.drawAll();l.copyIImage(d.createScreenShot());
if(l.getMainPixel(32,32)!=255)throw "uniform";
b.visible=false;
var cube=m.addCubeSceneNode(3),light=m.addLightSceneNode(null,new Irrlicht.vector3df(5,0,0),[1,0,0,1],20,42);
m.ambientLight=[0,0,0,1];
if(light.id!=42||light.getLightData().radius!=20)throw "light";
m.drawAll(); l.copyIImage(d.createScreenShot());
if((l.getMainPixel(32,32)>>16)<120||(l.getMainPixel(32,32)&65535)!=0)throw "point";
light.visible=false;m.drawAll();l.copyIImage(d.createScreenShot());
if(l.getMainPixel(32,32)!=0)throw "hidden";
var idx=d.addDynamicLight(light.getLightData());
if(d.getDynamicLight(idx).radius!=20||d.getMaximalDynamicLightAmount()<1)throw "dynamic";
m.drawAll();l.copyIImage(d.createScreenShot());
if(l.getMainPixel(32,32)==0)throw "driver light";
d.deleteAllDynamicLights();
cube.setMaterialFlag(Irrlicht.EMF_FOG_ENABLE,true);d.setFog(blue,true,0,2);
m.drawAll();l.copyIImage(d.createScreenShot());
if(l.getMainPixel(32,32)!=255)throw "fog";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_driver_world_clip_lines_and_mesh() {
    run(r#"
Plugins.link("krrlicht.dll");
var win=new Window(), l=new Layer(win,null), dev=new Irrlicht.SimpleDevice(win,64,64);
var m=dev.sceneManager,d=dev.videoDriver;
m.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-8),new Irrlicht.vector3df(0,0,0));
m.drawAll();
var a=new Irrlicht.vector3df(-50,0,0), b=new Irrlicht.vector3df(50,0,0), z=new Irrlicht.vector3df(0,1,0);
var plane=new Irrlicht.plane3df(new Irrlicht.vector3df(1,0,0),0);
if(!d.setClipPlane(0,plane,true))throw "plane";
d.draw3DLine(a,b,0xffff0000);l.copyIImage(d.createScreenShot());
if(l.getMaskPixel(16,32)!=0||l.getMaskPixel(50,32)==0)throw "line";
d.enableClipPlane(0,false);
d.draw3DTriangle(new Irrlicht.triangle3df(a,b,z),0xff00ff00);
d.draw3DBox(new Irrlicht.aabbox3df(),0xff0000ff);
l.copyIImage(d.createScreenShot());
if(l.getMaskPixel(16,32)==0)throw "triangle";
m.drawAll();
var mat=new Irrlicht.matrix4();mat.setTranslation(new Irrlicht.vector3df(2,0,0));
d.setTransform(Irrlicht.ETS_WORLD,mat);
if(d.getTransform(Irrlicht.ETS_WORLD).getTranslation().x!=2)throw "transform";
var ball=m.addSphereMesh("ball",1,12,12);
d.setMaterial(new Irrlicht.SMaterial());
d.drawMeshBuffer(ball.getMeshBuffer(0)); l.copyIImage(d.createScreenShot());
if(l.getMaskPixel(32,32)!=0||l.getMaskPixel(46,32)==0)throw "buffer";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_clone_and_subtree_search() {
    run(r#"
Plugins.link("krrlicht.dll");
var win=new Window(),dev=new Irrlicht.SimpleDevice(win,64,64),m=dev.sceneManager;
var root=m.addEmptySceneNode(null,8),ball=m.addSphereMesh("sphere",2,10,10);
var first=m.addSceneNode("cube"), child=m.addMeshSceneNode(ball,root,19);
first.name="match";child.name="match";
if(m.getSceneNodeFromName("match")!=child||m.getSceneNodeFromName("match",first)!=first)throw "graph order";
if(m.getSceneNodeFromType(first.getType(),root)!=null||m.getSceneNodeTypeName(child.getType())!="mesh")throw "type";
var cam=m.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-8),new Irrlicht.vector3df(0,0,0),50);
var empty=m.createNewSceneManager(false);
if(empty.getSceneNodeFromId(19)!=null||empty.getMesh("sphere")!=ball)throw "cache";
var other=m.createNewSceneManager(true),copy=other.getSceneNodeFromId(19);
if(copy==child||copy.parent==root||copy.parent.id!=8||other.activeCamera.id!=50||other.getMeshCache()!=m.getMeshCache())throw "copy";
copy.position.x=10;
if(child.position.x!=0)throw "alias";
m.clear();
other.drawAll();
if(other.getSceneNodeFromId(19)!=copy)throw "cleared";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_landscape_and_direct_animator() {
    run_files(
        r#"
Plugins.link("krrlicht.dll");
var win=new Window(), layer=new Layer(win,null), dev=new Irrlicht.SimpleDevice(win,64,64);
var m=dev.sceneManager,d=dev.videoDriver;
var origin=new Irrlicht.vector3df(0,0,0);
var t=m.addTerrainSceneNode("height.png",null,17,origin);
var bounds=t.getBoundingBox();
if(bounds.maxEdge.x!=4 || bounds.minEdge.z!=0 || bounds.maxEdge.z!=4 || bounds.maxEdge.y<199)throw "height";
if(m.getSceneNodeTypeName(t.getType())!="terrain"||!m.createTerrainTriangleSelector(t,0))throw "terrain";
var water=m.addWaterSurfaceSceneNode(m.addHillPlaneMesh("plane",new Irrlicht.dimension2df(1,1),new Irrlicht.dimension2di(2,2)),0.25,300,2,null,18);
if(m.getSceneNodeTypeName(water.getType())!="waterSurface")throw "wave type";
var cam=m.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-8),new Irrlicht.vector3df(0,0,0),19);
var emit=m.addSceneNode("particleSystem",water),off=m.addParticleSystemSceneNode(false,null,35);
if(emit.parent!=water || emit.getType()!=off.getType() || emit.getMaterialCount()!=1 || off.getBoundingBox().getExtent().x!=5)throw "emitter";
var sky=m.addSkyDomeSceneNode(d.getTexture("blue.png"),24,12,1,2,null,20);
t.visible=false;water.visible=false;
m.drawAll();layer.copyIImage(d.createScreenShot());
if(layer.getMainPixel(32,32)!=255)throw "sky";
var copy=m.createNewSceneManager(true);
if(copy.getSceneNodeFromType(sky.getType()).id!=20 || copy.getSceneNodeFromId(17).getBoundingBox().maxEdge.x!=4)throw "copy";
var cube=copy.addCubeSceneNode(2);
cube.setMaterialFlag(3,false);
copy.drawAll();layer.copyIImage(d.createScreenShot());
if(layer.getMainPixel(32,32)!=0xffffff || layer.getMainPixel(4,4)!=255)throw "sky depth";
cube.setMaterialTexture(0,d.getTexture("blue.png"));
cube.setMaterialTexture(1,d.getTexture("gray.png"));
cube.setMaterialType(2);
copy.drawAll();layer.copyIImage(d.createScreenShot());
if(layer.getMainPixel(32,32)!=96)throw "lightmap";
cube.setMaterialType(4);
copy.drawAll();layer.copyIImage(d.createScreenShot());
if(layer.getMainPixel(32,32)!=192)throw "2x";
cube.setMaterialType(3);
copy.drawAll();layer.copyIImage(d.createScreenShot());
if(layer.getMainPixel(32,32)!=0x6060ff)throw "add";
var anim=copy.createFlyStraightAnimator(origin,new Irrlicht.vector3df(10,0,0),100,false);
anim.animateNode(cube,2000);
if(cube.position.x!=10||anim.getType()!=1)throw "direct";
Debug.message("classic-ok");"#,
        |dir| {
            for (file, color) in [
                ("height.png", [200u8, 200, 200, 255]),
                ("blue.png", [0, 0, 255, 255]),
                ("gray.png", [96, 96, 96, 255]),
            ] {
                let mut rgba = color.repeat(25);
                if file == "height.png" {
                    rgba[..3].fill(0);
                }
                let pixels = crysirror_image::ImageSurface {
                    width: 5,
                    height: 5,
                    rgba,
                };
                std::fs::write(
                    dir.join(file),
                    crysirror_image::encode_png(&pixels).unwrap(),
                )
                .unwrap();
            }
        },
    )
}

#[test]
fn irrlicht_files_and_logger() {
    run_files(
        r#"
Plugins.link("krrlicht.dll");
var win=new Window(),dev=new Irrlicht.SimpleDevice(win,32,32);
var fs=dev.fileSystem,other=new Irrlicht.SimpleDevice(win,32,32);
dev.logger.logLevel=1;
dev.logger.log("irr-ignored",0);
dev.logger.logHint("irr-log-hint","detail",2);
if(!fs.addFolderFileArchive("mesh",true,true)||!fs.existFile("triangle.obj"))throw "folder";
var obj=dev.sceneManager.getMesh("triangle.obj");
if(!obj || obj.getFrameCount()!=1) throw "mounted mesh";
if(!fs.changeWorkingDirectoryTo("mesh") || fs.getWorkingDirectory()!="/mesh" || other.fileSystem.getWorkingDirectory()!="/")throw "cwd";
if(!fs.createFileList() || !fs.changeWorkingDirectoryTo("..") || fs.changeWorkingDirectoryTo(".."))throw "root";
if(!fs.addPakFileArchive("test.pak",true,true))throw "pak";
var p=fs.createAndOpenFile("A.bin");
if(!p||p.getSize()!=3||!p.seek(2,false)||!p.seek(-1,true)||p.getPos()!=1||p.seek(-3,true))throw "stream";
if(!fs.addZipFileArchive("test.zip",true,true))throw "zip";
var z=fs.createAndOpenFile("a.bin");
if(z.getFileName()!="a.bin" || z.getSize()!=5 || other.fileSystem.existFile("a.bin"))throw "precedence";
if(fs.createAndOpenFile("nothing")!=null||fs.addPakFileArchive("test.zip"))throw "missing";
var saved=System.dataPath+"out.bin";
var out=fs.createAndWriteFile(saved,false);
if(!out || out.getPos()!=0 || !out.seek(5,false) || out.getPos()!=5)throw "write";
Debug.message("classic-ok");"#,
        |dir| {
            use crysirror_resource::zip;
            std::fs::create_dir(dir.join("mesh")).unwrap();
            std::fs::write(
                dir.join("mesh/Triangle.OBJ"),
                b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
            )
            .unwrap();
            let mut z = zip::Writer::new();
            z.add(b"inside/A.bin", b"12345", zip::Method::Store, (0, 0), true)
                .unwrap();
            std::fs::write(dir.join("test.zip"), z.finish().unwrap()).unwrap();
            let mut pak = b"PACK".to_vec();
            pak.extend(15u32.to_le_bytes());
            pak.extend(64u32.to_le_bytes());
            pak.extend(b"123path/a.bin");
            pak.resize(71, 0);
            pak.extend(12u32.to_le_bytes());
            pak.extend(3u32.to_le_bytes());
            std::fs::write(dir.join("test.pak"), pak).unwrap();
        },
    )
}

#[test]
fn irrlicht_append_buffer_updates_shared_mesh_and_bounds() {
    run(r#"
Plugins.link("krrlicht.dll");
var dev=new Irrlicht.SimpleDevice(new Window(),64,64),m=dev.sceneManager;
var tiles=new Irrlicht.dimension2di(2,2);
var plane=m.addHillPlaneMesh("small",new Irrlicht.dimension2df(1,1),tiles);
var other=m.addHillPlaneMesh("large",new Irrlicht.dimension2df(4,3),tiles);
var f=plane.getMesh(0),b=f.getMeshBuffer(0),src=other.getMeshBuffer(0);
if(b.getVertexType()!=0||b.getIndexCount()!=24||b.getVertexCount()!=9)throw "before";
if(f.boundingBox.getExtent().x!=2||b.boundingBox.getExtent().z!=2)throw "before bounds";
b.getMaterial().wireframe=true;
if(!b.getMaterial().wireframe)throw "material";
var n=m.addMeshSceneNode(plane);
b.append(src);b.append(b);
if(b.getVertexCount()!=18||b.getIndexCount()!=48||src.getIndexCount()!=24)throw "after";
if(plane.getMeshBuffer(0).getIndexCount()!=48||b.boundingBox.getExtent().z!=6||n.getBoundingBox().getExtent().x!=8)throw "after bounds";
m.drawAll();
Debug.message("classic-ok");"#)
}

fn write_ms3d(dir: &std::path::Path) {
    let mut b = b"MS3D000000".to_vec();
    b.extend(3u32.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
        b.push(0);
        b.extend(p.into_iter().flat_map(f32::to_le_bytes));
        b.extend([0; 2]);
    }
    b.extend([1u16, 0, 0, 1, 2].into_iter().flat_map(u16::to_le_bytes));
    b.extend([0; 66]);
    b.extend(10f32.to_le_bytes());
    b.extend([0; 4]);
    b.extend(11u32.to_le_bytes());
    b.extend([1, 0, 0]);
    b.extend(b"root");
    b.extend([0; 86]);
    b.extend([2, 0]);
    b.extend(
        [0f32, 0., 0., 0., 1., 10., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    std::fs::write(dir.join("tri.ms3d"), b).unwrap();
}
#[test]
fn irrlicht_ms3d_joint_pose_skin_and_end_callback() {
    run_files(
        r#"
Plugins.link("krrlicht.dll");
var dev=new Irrlicht.SimpleDevice(new Window(),64,64),m=dev.sceneManager;
var mesh=m.getMesh("tri.ms3d"),n=m.addAnimatedMeshSceneNode(mesh);
if(mesh.getFrameCount()!=11)throw "frame count";
n.setAnimationSpeed(0);n.setCurrentFrame(5);n.animateJoints(true);
var bone=n.getJointNode("root");
if(bone!=n.getJointNode2(0)||bone!=n.getMS3DJointNode("root")||n.getJointNode("oops")!=null)throw "joint lookup";
if(bone.getBoneName()!="root"||bone.position.x!=5||n.getBoundingBox().minEdge.x!=5)throw "joint key";
n.setJointMode(2);bone.position.x=9;
if(n.getBoundingBox().minEdge.x!=9)throw "skin";
var done=0;
n.setAnimationEndCallback(function(actor){if(actor==n)done++;});
n.setLoopMode(false);n.setCurrentFrame(10);n.setAnimationSpeed(10);
m.drawAll();m.drawAll();
if(done!=1)throw "animation end";
Debug.message("classic-ok");"#,
        write_ms3d,
    )
}

#[test]
fn irrlicht_scene_files_and_mesh_exports() {
    run_files(
        r#"
Plugins.link("krrlicht.dll");
var dev=new Irrlicht.SimpleDevice(new Window(),64,64),m=dev.sceneManager,fs=dev.fileSystem;
var p=m.addDummyTransformationSceneNode(null,101);
p.name="A&B<\"hi\">";
p.getRelativeTransformationMatrix().setTranslation(new Irrlicht.vector3df(7,1,4));
var sphere=m.addSphereSceneNode(4,16,p,102);
sphere.position.x=1;sphere.visible=false;
sphere.addAnimator(m.createRotationAnimator(new Irrlicht.vector3df(0,2,0)));
sphere.addAnimator(m.createFlyStraightAnimator(new Irrlicht.vector3df(1,2,3),new Irrlicht.vector3df(9,8,7),1000,false));
var plane=m.addHillPlaneMesh("plane",new Irrlicht.dimension2df(3,2),new Irrlicht.dimension2di(1,1));
var n=m.addMeshSceneNode(plane,p,103);
var cam=m.addCameraSceneNode(null,new Irrlicht.vector3df(0,1,-5),new Irrlicht.vector3df(0,0,0),104);
cam.farValue=250;
var file=System.dataPath+"demo.irr";
if(!m.saveScene(file))throw "save";
m.clear();
if(!m.loadScene(file))throw "load";
var c=m.getSceneNodeFromId(102),base=m.getSceneNodeFromId(101);
if(c.parent!=base||base.name!="A&B<\"hi\">"||c.visible||c.position.x!=1)throw "fields";
var animations=c.__animators;
if(animations.count!=2||animations[0].getType()!=3||animations[1].getType()!=1)throw "scene animators";
animations[0].animateNode(c,animations[0].__start+100);
animations[1].animateNode(c,animations[1].__start+500);
if(c.rotation.y!=20||c.position.x!=5||c.position.z!=5)throw "motion after reload";
if(!m.loadScene("spline.irr"))throw "spline";
var spline=m.getSceneNodeFromId(205),s=spline.__animators[0];
s.animateNode(spline,s.__start+500);
if(s.getType()!=2||spline.position.x!=6)throw "spline motion";
var cloned=m.createNewSceneManager(true).getSceneNodeFromId(205);
var follow=cloned.__animators[0];
follow.animateNode(cloned,follow.__start+1000);
if(cloned.position.x!=10||spline.position.x!=6)throw "spline clone";
if(base.getRelativeTransformationMatrix().getTranslation().x!=7||m.activeCamera.farValue!=250)throw "matrix";
if(m.getSceneNodeFromId(103).getBoundingBox().getExtent().x!=3)throw "scene mesh";
var out=fs.createAndWriteFile(file,false);
if(!m.saveSceneFile(out)||out.getPos()<100)throw "saveSceneFile";
m.clear();
var inp=fs.createAndOpenFile(file);
if(!m.loadSceneFile(inp)||inp.getPos()!=inp.getSize()||!m.getSceneNodeFromId(101))throw "loadSceneFile";
var failed=false;
try{m.loadScene("bad.irr");}catch(e){failed=true;}
if(!failed||m.getSceneNodeFromId(999)!=null||m.getSceneNodeFromId(102)==null)throw "rollback";
if(m.createMeshWriter(17)!=null)throw "bad type";
var path=System.dataPath+"mesh.irrmesh";
var f=fs.createAndWriteFile(path,false);
if(!m.createMeshWriter(Irrlicht.EMWT_IRR_MESH).writeMesh(f,plane.getMesh(0),0))throw "write mesh";
var loaded=m.getMesh(path);
if(loaded.getMeshBuffer(0).getIndexCount()!=6||loaded.boundingBox.getExtent().x!=3)throw "read mesh";
f=fs.createAndWriteFile(System.dataPath+"bin.stl",false);
if(!m.createMeshWriter(Irrlicht.EMWT_STL).writeMesh(f,plane,2)||f.getPos()!=184)throw "stl";
f=fs.createAndWriteFile(System.dataPath+"plain.stl",false);
if(!m.createMeshWriter(Irrlicht.EMWT_STL).writeMesh(f,plane,0)||f.getPos()<130)throw "ascii";
f=fs.createAndWriteFile(System.dataPath+"scene.dae",false);
if(!m.createMeshWriter(Irrlicht.EMWT_COLLADA).writeMesh(f,plane,0)||f.getPos()<500)throw "collada";
Debug.message("classic-ok");"#,
        |dir| {
            std::fs::write(dir.join("spline.irr"),r#"<irr_scene><node type="cube"><attributes><int name="Id" value="205"/></attributes><animators><attributes><string name="Type" value="followSpline"/><float name="Speed" value="1"/><float name="Tightness" value="0.5"/><vector3d name="Point1" value="2,0,0"/><vector3d name="Point2" value="10,0,0"/></attributes></animators></node></irr_scene>"#).unwrap();
            std::fs::write(dir.join("bad.irr"),r#"<irr_scene><node type="cube"><attributes><int name="Id" value="999"/></attributes></node><node type="bad"/></irr_scene>"#).unwrap();
        },
    )
}

#[test]
fn irrlicht_render_services() {
    run(r#"
Plugins.link("krrlicht.dll");
var w=new Window(),dev=new Irrlicht.SimpleDevice(w,64,64),m=dev.sceneManager,d=dev.videoDriver;
var cam=m.addCameraSceneNode(null,new Irrlicht.vector3df(0,0,-8),new Irrlicht.vector3df(0,0,0));
cam.inputReceiverEnabled=true;
cam.onEvent=function(e){return e.value==101;};
var event=new Irrlicht.SEvent();event.value=101;
if(!m.postEventFromUser(event))throw "event";
cam.inputReceiverEnabled=false;
if(m.postEventFromUser(event))throw "disable";
cam.farValue=100;
var fr=cam.getViewFrustum();
if(fr.boundingBox.getExtent().z<99||fr.boundingBox.getExtent().z>101)throw "frustum";
if(m.getMeshManipulator()!=d.getMeshManipulator())throw "manipulator";
var mat=new Irrlicht.SMaterial();mat.wireframe=true;
var attrs=d.createAttributesFromMaterial(mat);
var back=new Irrlicht.SMaterial();
d.fillMaterialStructureFromAttributes(back,attrs);
if(!back.wireframe)throw "attributes";
d.setTextureCreationFlag(1,true);
if(!d.getTextureCreationFlag(1)||d.getTextureCreationFlag(2))throw "texture flags";
var volume=[new Irrlicht.vector3df(-1,-1,0.5),new Irrlicht.vector3df(1,-1,0.5),new Irrlicht.vector3df(0,1,0.5)];
d.clearZBuffer();d.drawStencilShadowVolume(volume,3,false);
d.drawStencilShadow(true,0xffff0000,0xffff0000,0xffff0000,0xffff0000);
var l=new Layer(w,null);l.copyIImage(d.createScreenShot());
if(l.getMainPixel(32,32)!=0xff0000||l.getMainPixel(1,1)==0xff0000)throw "stencil";
var cube=m.addCubeSceneNode(3);
if(!m.registerNodeForRendering(cube,1))throw "render pass";
m.drawAll();
if(d.getPrimitiveCountDrawn(0)<=0||d.getPrimitiveCountDrawn(2)<=0)throw "stats";
Debug.message("classic-ok");"#)
}

#[test]
fn wsh_dictionary_enumeration_err_and_string_options() {
    run_files(
        r#"
Plugins.link("wsh.dll");
var summary="";
Scripts.execStorageWSH("cases.vbs");
if(summary!="A3B4|457:42:manual:0|Ab:Cd|AaA|5|2|日本")throw "vb "+summary;
Debug.message("classic-ok");"#,
        |dir| {
            std::fs::write(dir.join("cases.vbs"),r#"Option Explicit
Dim d, k, output, values, code, what
Set d = CreateObject("Scripting.Dictionary")
d("A") = 3
d.Item("C") = 4
d.Key("C") = "B"
output = ""
For Each k In d
  output = output & k & d(k)
Next
On Error Resume Next
d.Add "A", 0
code = Err.Number
Err.Clear
Err.Raise 42, "test", "manual"
what = Err.Number & ":" & Err.Description
Err.Clear
On Error GoTo 0
values = Split("AbxCdXef", "X", 3, vbTextCompare)
kirikiri.summary = output & "|" & code & ":" & what & ":" & Err.Number & "|" & Join(Filter(values, "ef", False), ":") & "|" & Replace("0aaA", "a", "A", 2, 1) & "|" & InStrRev("日a本aA", "a", -1, vbTextCompare) & "|" & Round(2.5) & "|" & StrReverse("本日")
"#).unwrap();
        },
    );
}

#[test]
fn wsh_indexed_default_property_and_shell_overlay() {
    run_files(
        r#"
Plugins.link("wsh.dll");Plugins.link("win32ole.dll");Plugins.link("registory.dll");
var summary="";
Scripts.execStorageWSH("cases.vbs");
if(summary!="12|33|42")throw "vb "+summary;
var path="HKEY_CURRENT_USER\\Software\\Script\\Value";
if(System.readRegValue(path)!=42)throw "registry";
var shell=new WIN32OLE("WScript.Shell");
if(shell.invoke("RegRead","HKCU\\Software\\Script\\Value")!=42)throw "shell";
shell.RegDelete("HKCU\\Software\\Script\\");
if(System.readRegValue(path)!==void)throw "delete";
Debug.message("classic-ok");"#,
        |dir| {
            std::fs::write(
                dir.join("cases.vbs"),
                r#"Option Explicit
Class Numbers
  Private values(2)
  Public Default Property Get Value(ByVal i)
    Value = values(i)
  End Property
  Public Property Let Value(ByVal i, ByVal n)
    values(i) = n
  End Property
End Class
Dim a, sh
Set a = New Numbers
a(1) = 12
a.Value(2) = 33
Set sh = CreateObject("WScript.Shell")
sh.RegWrite "HKCU\Software\Script\Value", 42, "REG_DWORD"
Kirikiri.summary = a.Value(1) & "|" & a(2) & "|" & sh.RegRead("HKCU\Software\Script\Value")
"#,
            )
            .unwrap();
        },
    )
}

#[test]
fn wsh_automation_calendar_intervals() {
    run_files(
        r#"
Plugins.link("wsh.dll");
var calendarResult="";
Scripts.execStorageWSH("dates.vbs");
if(calendarResult!="29|1|5|23:58|2|1|True" && calendarResult!="29|1|5|23:58|2|1|-1")throw "calendar "+calendarResult;
Debug.message("classic-ok");"#,
        |dir| {
            std::fs::write(
                dir.join("dates.vbs"),
                r#"Option Explicit
Dim d, x, s
d = DateSerial(2024,3,0)
x = DateAdd("m",1,#1/31/2024#)
s = Day(x) & "|" & DateDiff("d", d, #3/1/2024#) & "|" & Weekday(d)
s = s & "|" & FormatDateTime(TimeSerial(23,58,59),vbShortTime)
s = s & "|" & Month(d) & "|" & DatePart("q",x) & "|" & IsDate(Now)
Kirikiri.calendarResult = s
"#,
            )
            .unwrap();
        },
    )
}

#[test]
fn irrlicht_registered_accessors_and_subtree_clone() {
    run(r#"
Plugins.link("krrlicht.dll");
var win=new Window(),dev=new Irrlicht.SimpleDevice(win,64,64),m=dev.sceneManager;
var root=m.addEmptySceneNode(null,8),ball=m.addSphereMesh("sphere",2,10,10);
var child=m.addMeshSceneNode(ball,root,19);
child.setName("part");child.setPosition(new Irrlicht.vector3df(2,3,4));
var copy=root.clone(m.getRootSceneNode(),m),twin=m.getSceneNodeFromId(19,copy);
if(copy==root||twin==child||twin.getName()!="part"||twin.getParent()!=copy||twin.getMesh()!=ball)throw "clone";
var attrs=new Irrlicht.IAttributes(),opt=new Irrlicht.SAttributeReadWriteOptions();
child.serializeAttributes(attrs,opt);child.position.x=9;
if(twin.getPosition().x!=2)throw "shared transform";
twin.setVisible(0);twin.setName("test");twin.position.x=1;
twin.deserializeAttributes(attrs,opt);
if(!twin.isVisible()||twin.getPosition().x!=2||twin.getName()!="part")throw "attributes";
ball.setMaterialFlag(0,1);child.setReadOnlyMaterials(1);
var mat=child.getMaterial(0);mat.wireframe=0;
if(!child.getMaterial(0).wireframe||twin.getMaterial(0).wireframe)throw "readonly";
if(dev.getSceneManager()!=m||dev.getLogger()!=dev.logger||dev.getFileSystem()!=dev.fileSystem||dev.getGUIEnvironment()!=dev.guiEnvironment)throw "device";
var alt=m.addSphereMesh("alt",1,8,8);twin.setMesh(ball);
if(!twin.getMaterial(0).wireframe)throw "copy materials";
twin.mesh=alt;
if(twin.getMesh()!=alt||twin.getMaterial(0).wireframe||twin.getBoundingBox().maxEdge.y!=1)throw "replace mesh";
var driver=dev.getVideoDriver();driver.setViewPort(new Irrlicht.recti(4,5,12,15));
if(driver.getViewPort().getArea()!=80)throw "viewport";
Debug.message("classic-ok");"#)
}
#[test]
fn irrlicht_registered_geometry_and_matrix_transforms() {
    run(r#"
Plugins.link("krrlicht.dll");
var r=new Irrlicht.recti(0,0,8,10);r.setLeft(2);
if(r.getArea()!=80||r.getCenter().x!=6||!r.constrainTo(new Irrlicht.recti(0,0,9,12))||r.getLeft()!=1)throw "rect";
r.clipAgainst(new Irrlicht.recti(3,3,7,7));
if(!r.isValid()||r.getArea()!=16)throw "clip";
var c=new Irrlicht.SColor(0xff112233);c.setGreen(127);
if(c.getGreen()!=127||c.getRed()!=17)throw "rgb";
var m=new Irrlicht.matrix4();m.buildNDCToDCMatrix(new Irrlicht.recti(0,0,16,10),1);
if(m.getTranslation().x!=7.5||m.getScale().x!=7.625)throw "ndc";
var a=new Irrlicht.vector2df(0,0);m.buildTextureTransform(0,a,a,new Irrlicht.vector2df(2,3));
if(m.getScale().x!=2||m.getScale().y!=3)throw "texture";
var p=new Irrlicht.plane3df(new Irrlicht.vector3df(0,1,0),-2);
m.makeIdentity();m.setTranslation(new Irrlicht.vector3df(0,5,0));m.transformPlane_new(p);
if(p.d!=-7)throw "plane";
m.buildShadowMatrix(new Irrlicht.vector3df(4,2,0),p,1);
if(m.getTranslation().x!=28)throw "shadow";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_original_class_exports_and_constants() {
    run(r#"
Plugins.link("krrlicht.dll");
var names="IAnimatedMesh IAnimatedMeshSceneNode IAnimationEndCallBack IAttributes IBillboardSceneNode IBoneSceneNode ICameraSceneNode IDummyTransformationSceneNode IFileList IFileSystem IGUIEnvironment IGUIFont IImage ILightSceneNode ILogger IMesh IMeshBuffer IMeshCache IMeshManipulator IMeshSceneNode IMeshWriter IParticleSystemSceneNode IReadFile ISceneCollisionManager ISceneManager ISceneNode ISceneNodeAnimator ISceneNodeAnimatorCollisionResponse ISceneNodeAnimatorFactory ISceneNodeFactory IShadowVolumeSceneNode ITerrainSceneNode ITextSceneNode ITexture ITriangleSelector IVideoDriver IWriteFile SViewFrustum";
var types=[].split(" ",names);
if(types.count!=38)throw "interface count";
for(var i=0;i<types.count;i++){
 var cls=Irrlicht[types[i]];
 var instance=new cls();
 if(!(instance instanceof types[i]))throw "type "+types[i];
}
types.split(" ","dimension2di dimension2df position2di position2df vector2df vector3df recti SColor SColorf SLight SMaterial triangle3df plane3df matrix4 aabbox3df SEvent SShader SAttributeReadWriteOptions SimpleDevice DrawDevice Window");
if(types.count!=21)throw "value count";
for(var i=0;i<types.count;i++)if(typeof Irrlicht[types[i]]=="undefined")throw types[i];
if(Irrlicht.ELL_INFORMATION!==0||Irrlicht.ELL_WARNING!=1||Irrlicht.ELL_ERROR!=2||Irrlicht.ELL_NONE!=3)throw "logger levels";
types.split(" ","ATTACH DETACH EVENT BEFORE_SCENE AFTER_SCENE BEFORE_GUI AFTER_GUI");
for(var i=0;i<7;i++)if(Irrlicht["EMASK_"+types[i]]!=(1<<i))throw "mask";
var detached=new Irrlicht.IVideoDriver(),bad=0;
try {detached.getFPS();}catch(e){bad++;}
if(bad!=1)throw "unbound driver";
var dev=new Irrlicht.SimpleDevice(new Window(),32,32);
var get=(Irrlicht.IVideoDriver.getFPS incontextof dev.videoDriver);
if(get()!=dev.videoDriver.getFPS())throw "class call";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_constructor_and_overload_contracts() {
    run(r#"
Plugins.link("krrlicht.dll");
var w=new Window(),dev=new Irrlicht.SimpleDevice(w,32,32),mesh=dev.sceneManager.addSphereMesh("ball",2,8,8),bad=0;
try{new Irrlicht.vector3df(1,2);}catch(e){bad++;}
try{dev.logger.log("x");}catch(e){bad++;}
try{dev.logger.logHint("x","y");}catch(e){bad++;}
try{mesh.getMeshBuffer2();}catch(e){bad++;}
try{mesh.getMeshBuffer2(0);}catch(e){bad++;}
try{new Irrlicht.SimpleDevice(w,31,32,true);}catch(e){bad++;}
if(bad!=6)throw "minimum counts "+bad;
var buf=mesh.getMeshBuffer(0);
if(mesh.getMeshBuffer2(buf.getMaterial())!=buf)throw "same material";
var other=new Irrlicht.SMaterial();other.wireframe=1;
if(mesh.getMeshBuffer2(other)!=null)throw "different material";
mesh.setMaterialFlag(0,1);
if(mesh.getMeshBuffer2(other)!=buf)throw "match";
Debug.message("classic-ok");"#)
}

#[test]
fn irrlicht_lifecycle_masks_and_nonterminal_events() {
    run(r#"
Plugins.link("krrlicht.dll");
var w=new Window(),l=new Layer(w,null),dev=new Irrlicht.SimpleDevice(w,32,32);
var seq="";
if(dev.eventMask!=3)throw "initial mask";
dev.eventMask=127;
dev.onAttach=function(self){if(self!=dev)throw "self";seq+="A";};
dev.onDetach=function(self){seq+="D";};
dev.onBeforeScene=function(self){seq+="B";};
dev.onAfterScene=function(self){seq+="C";};
dev.onBeforeGUI=function(self){seq+="G";self.eventMask&=~Irrlicht.EMASK_AFTER_GUI;};
dev.onAfterGUI=function(self){
 seq+="H";
 self.videoDriver.draw2DLine(new Irrlicht.position2di(1,4),new Irrlicht.position2di(15,4),new Irrlicht.SColor(0xff00ff00));
};
dev.onEvent=function(self,e){seq+="E";return self==dev&&e.value==91;};
dev.updateToLayer(l);
if(seq!="ABCG")throw "phase "+seq;
var evt=new Irrlicht.SEvent();evt.value=91;
if(!dev.guiEnvironment.postEventFromUser(evt))throw "input";
dev.eventMask=Irrlicht.EMASK_DETACH|Irrlicht.EMASK_AFTER_GUI;
if(dev.guiEnvironment.postEventFromUser(evt))throw "mask";
dev.updateToLayer(l);
if(l.getMainPixel(8,4)!=0x00ff00)throw "GUI overlay pixels";
invalidate dev;
if(seq!="ABCGEHD")throw "final "+seq;
var dd=new Irrlicht.DrawDevice(32,32),old=w.drawDevice;
dd.onAttach=function(d){seq+="X";};dd.onDetach=function(d){seq+="Y";};
w.drawDevice=dd.interface;w.drawDevice=dd.interface;w.drawDevice=old;
if(seq!="ABCGEHDXY")throw "draw device "+seq;
Debug.message("classic-ok");"#)
}

// Native receiver, positional arity and returned object/primitive are checked
// through script dispatch. krkr2 dec49af9 Main.cpp:800-1318 and irrlicht/include.
#[test]
fn irrlicht_receiver_signatures_and_results() {
    run_files(include_str!("fixtures/irrlicht_receivers.tjs"), write_ms3d);
}

#[test]
fn core_native_receivers() {
    run(include_str!("fixtures/core_receivers.tjs"));
}

#[test]
fn core_tjs_behavior() {
    run_files(include_str!("fixtures/core_behavior.tjs"), |dir| {
        std::fs::write(dir.join("expr.tjs"), "6*7").unwrap();
        std::fs::write(
            dir.join("script.tjs"),
            "function f(n){return n*7;} global.compiledValue=f(11);",
        )
        .unwrap();
        std::fs::write(dir.join("sjis.txt"), b"\"\x93\xfa\x96\x7b\"").unwrap();
    });
}
#[test]
fn core_layer_buffers() {
    run(include_str!("fixtures/core_buffers.tjs"));
}

#[test]
fn irrlicht_live_interfaces() {
    run_files(include_str!("fixtures/irrlicht_live.tjs"), |dir| {
        write_ms3d(dir);
        let pixels = crysirror_image::ImageSurface {
            width: 5,
            height: 5,
            rgba: vec![200; 100],
        };
        std::fs::write(
            dir.join("height.png"),
            crysirror_image::encode_png(&pixels).unwrap(),
        )
        .unwrap();
    });
}

#[test]
fn core_offline_plugin_receivers() {
    run(include_str!("fixtures/offline_receivers.tjs"));
}

#[cfg(all(
    feature = "flash",
    not(any(target_arch = "wasm32", target_os = "vita", target_os = "horizon"))
))]
#[test]
fn core_flash_receivers() {
    run(include_str!("fixtures/flash_receivers.tjs"));
}

#[path = "fixtures/rig_samples.rs"]
mod rig_samples;

#[test]
fn irrlicht_b3d_and_directx_rigs_apply_keys_skin_and_manual_joints() {
    run_files(include_str!("fixtures/irrlicht_rig.tjs"), rig_samples::write);
}

#[test]
fn magick_edits_colors_geometry_and_sequence() {
    run_files(include_str!("fixtures/magick_edits.tjs"), |dir| {
        let profiles = crysirror_image::pixel_edit::profiles::Profiles {
            exif: vec![73, 73, 42, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ..Default::default()
        };
        let png = profiles.png(&crysirror_image::ImageSurface {
            width: 1,
            height: 1,
            rgba: vec![255; 4],
        }).unwrap();
        std::fs::write(dir.join("metadata.png"), png).unwrap();
    });
}

#[test]
fn pocket_layer_bytecode_worker_and_pointer() {
    use pocket_package::{bundle::fnv1a64, bytecode::encode, package_format::*};
    // ESP-IDF QuickJS-NG 0.14.0, from PocketJS's generated pocket_quickjs_abi.h.
    let abi = [
        0x1e,0x60,0x24,0xf0,0x84,0xb7,0x8a,0x5c,0x68,0xbc,0x0c,0x43,0x5f,0xbd,0x01,0x17,
        0x4b,0xdd,0x0f,0x62,0xe4,0x52,0xfe,0x74,0xf7,0xc9,0xce,0x89,0x39,0x0e,0xf5,0x67,
    ];
    let ui = encode(&abi, include_bytes!("../../crysirror-pocket/guest/ui.bc"));
    let worker = encode(&abi, include_bytes!("../../crysirror-pocket/guest/worker.bc"));
    let plan = br#"{"domains":{"worker":{"entry":"worker.ts"}},"features":{"runtime.worker":true}}"#;
    let mut bytes = vec![0; 112];
    for (i, v) in [BUNDLE_MAGIC, BUNDLE_VERSION, 12, 3].into_iter().enumerate() {
        bytes[4*i..4*i+4].copy_from_slice(&v.to_le_bytes());
    }
    bytes[16..24].copy_from_slice(&fnv1a64(&[plan,&ui,&worker]).to_le_bytes());
    for (index, (tag, data)) in [(SECTION_PLAN,plan.as_slice()), (SECTION_BYTECODE,&ui), (SECTION_WORKER_BYTECODE,&worker)].into_iter().enumerate() {
        let start = 64+index*16;
        for (offset, v) in [(0,tag),(8,bytes.len() as u32),(12,data.len() as u32)] {
            bytes[start+offset..start+offset+4].copy_from_slice(&v.to_le_bytes());
        }
        bytes.extend_from_slice(data);
        bytes.resize(bytes.len().next_multiple_of(16),0);
    }
    bytes.extend_from_slice(&fnv1a64(&[&bytes]).to_le_bytes());
    run_files(concat!(include_str!("fixtures/pocket_input.tjs"), r#"
        host.onMouseDown(22,33,0,0);
        host.onMouseUp(23,33,0,0);
        Debug.message("classic-ok");
    "#), |assets| std::fs::write(assets.join("app.pkb"), bytes).unwrap());
}

#[test]
fn wsh_perl_storage_and_global_dispatch() {
    run_files(r#"
        Plugins.link("wsh.dll");
        var testValue=8;
        function twice(v) {return v*2;}
        Scripts.execStorageWSH("test.pls");
        if(testValue!=22)throw "PerlScript global "+testValue;
        if(Scripts.execWSH("$n += 2; $n * 2", "PerlScript")!=10) throw "PerlScript state";
        Scripts.addProgId("calc","PerlScript");
        if(Scripts.execWSH("my $a=6; $a * 7", "calc")!=42)throw "perl alias";
        var bad=false;
        try { Scripts.execWSH("my @x;", "pl"); } catch(e) { bad=true; }
        if(!bad)throw "unsupported PerlScript syntax";
        if(Scripts.execWSH('my $x = "n=$n"; $x . "!"', "pl")!="n=5!")throw "perl interpolation";
        if(Scripts.execWSH("$x", "pl")!==void)throw "lexical variable escaped";
        bad=false;
        try { Scripts.execWSH("$n / 0", "pls"); } catch(e) { bad=true; }
        if(!bad||Scripts.execWSH("$n", "pl")!=5)throw "PerlScript error recovery";
        Debug.message("classic-ok");
    "#, |assets| {
        std::fs::write(assets.join("test.pls"),
            "our $n = 3; $kirikiri->{testValue} = $kirikiri->twice($kirikiri->testValue + $n);").unwrap();
    });
}
