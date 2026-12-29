//! WIN32Dialog.messageBox on the engine's modal dialog (no game data): the
//! caller suspends until a button is chosen through engine input and gets
//! the Win32 result id.
use crysirror_core::service::{InputFrame, buttons};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;

fn fixture(source: &str) -> (tempfile::TempDir, Runtime) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/startup.tjs"), source).unwrap();
    let project = serde_json::from_value(json!({"schema":2,"name":"dialog","content_revision":"1","canvas":[640,480],"assets":"assets","clients":[{"name":"native","adapter":"krkr","game":"synthetic-dialog","config":{"canvas":[640,480]}}]})).unwrap();
    let path = dir.path().join("project.json");
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let runtime =
        Runtime::with_registry(project, &path, &dir.path().join("state"), registry).unwrap();
    (dir, runtime)
}
fn log(r: &Runtime) -> String {
    r.inspect()["sessions"][0]["native"]["log_tail"].to_string()
}
fn press(r: &mut Runtime, key: u64) {
    r.tick(
        16,
        InputFrame {
            buttons_pressed: key,
            buttons_down: key,
            ..Default::default()
        },
    )
    .unwrap();
    r.tick(16, InputFrame::default()).unwrap();
}

#[test]
fn system_confirm_waits_inside_nested_startup_and_resumes_with_the_answer() {
    let (dir, mut r) = fixture(
        r#"
Scripts.execStorage("first-run.tjs");
Debug.message("startup finished");
"#,
    );
    std::fs::write(
        dir.path().join("assets/first-run.tjs"),
        r#"
var declined = System.confirm("First question", "Startup");
var accepted = System.confirm("Second question");
if (declined !== 0 || accepted !== 1) throw "wrong confirmation result";
Debug.message("answers verified");
"#,
    )
    .unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let dialog = r.host.engine.ui.dialogs.get(1).expect("startup dialog");
    assert_eq!(dialog.title, "Startup");
    assert_eq!(dialog.message, "First question");
    assert_eq!(dialog.default, 0);
    assert!(!r.presentation_pending());
    assert!(!log(&r).contains("startup finished"));
    press(&mut r, buttons::ESCAPE);
    assert_eq!(
        r.host.engine.ui.dialogs.get(1).unwrap().message,
        "Second question"
    );
    press(&mut r, buttons::LEFT);
    press(&mut r, buttons::ENTER);
    assert!(r.host.engine.ui.dialogs.is_empty());
    assert!(log(&r).contains("answers verified"), "{}", log(&r));
    assert!(log(&r).contains("startup finished"), "{}", log(&r));
}

#[test]
fn edit_template_dispatches_script_overrides_and_returns_text_only_on_ok() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Edit extends WIN32Dialog {
            var answer, clicks=0;
            function Edit() {
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["title"=>"test"]);
                var e=new WIN32Dialog.Items(); e.store(%["windowClass"=>129,"id"=>7]);
                var a=new WIN32Dialog.Items(); a.store(%["windowClass"=>128,"id"=>1,"title"=>"OK"]);
                var c=new WIN32Dialog.Items(); c.store(%["windowClass"=>128,"id"=>2,"title"=>"Cancel"]);
                makeTemplate(h,e,a,c);
            }
            function onInit(m,w,l) {
                setItemText(7,"old");
                sendItemMessage(7,0xb1,0,-1);
            }
            function onCommand(m,w,l) {
                clicks++;
                if (w==1) answer=getItemText(7);
                close(w);
            }
            function open() { var id=super.open();return id==1 ? answer : void; }
        }
        var d=new Edit();
        var accepted=d.open(), cancelled=d.open();
        if (accepted!=="备注" || cancelled!==void || d.clicks!=2) throw "dialog result";
        Debug.message("edit-template-verified");
    "#,
    );
    r.tick(0, InputFrame::default()).unwrap();
    r.tick(16, InputFrame::default()).unwrap(); // publish onInit's initial text
    let field = r.host.engine.ui.focus.expect("editor focused");
    assert_eq!(
        r.host.engine.ui.get(field.owner, field.id).unwrap().text,
        "old"
    );
    let input = serde_json::from_value(json!({"ui":[{"op":"insert_text","text":"备注"}]})).unwrap();
    r.host
        .engine
        .submit(crysirror_core::state::ClientId(field.owner), &input)
        .unwrap();
    // 640x480 canvas: the dialog's OK button is in the lower right of the panel.
    let x = 552;
    let y = 304;
    r.tick(
        16,
        InputFrame {
            pointer_x: x,
            pointer_y: y,
            buttons_down: buttons::MOUSE_LEFT,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        },
    )
    .unwrap();
    r.tick(
        16,
        InputFrame {
            pointer_x: x,
            pointer_y: y,
            ..Default::default()
        },
    )
    .unwrap();
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    press(&mut r, buttons::ESCAPE);
    assert!(log(&r).contains("edit-template-verified"), "{}", log(&r));
}

#[test]
fn message_box_suspends_until_an_engine_dialog_button_is_chosen() {
    let (_dir, mut r) = fixture(
        r#"
Plugins.link("win32dialog.dll");
var a = WIN32Dialog.messageBox(null, "終了しますか？", "確認", WIN32Dialog.MB_YESNO | WIN32Dialog.MB_ICONQUESTION);
Debug.message("first " + a);
var b = WIN32Dialog.messageBox(null, "続けますか？", "", WIN32Dialog.MB_OKCANCEL);
Debug.message("second " + b);
"#,
    );
    r.tick(0, InputFrame::default()).unwrap();
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    let dialog = r
        .host
        .engine
        .ui
        .dialogs
        .get(1)
        .expect("dialog open")
        .clone();
    assert!(
        !r.presentation_pending(),
        "the owner must be able to see and answer the modal"
    );
    assert_eq!(dialog.title, "確認");
    assert_eq!(
        dialog.buttons.iter().map(|b| b.id).collect::<Vec<_>>(),
        [6, 7]
    );
    assert!(!log(&r).contains("first"));
    // YES/NO has no Cancel: Escape is ignored, as in Win32.
    press(&mut r, buttons::ESCAPE);
    assert!(r.host.engine.ui.dialogs.get(1).is_some());
    press(&mut r, buttons::RIGHT);
    press(&mut r, buttons::ENTER);
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("first 7"), "{}", log(&r));
    // OK/CANCEL: Escape answers IDCANCEL.
    assert_eq!(
        r.host
            .engine
            .ui
            .dialogs
            .get(1)
            .expect("second dialog")
            .buttons
            .len(),
        2
    );
    press(&mut r, buttons::ESCAPE);
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("second 2"), "{}", log(&r));
    assert!(r.host.engine.ui.dialogs.is_empty());
}

#[test]
fn user_close_runs_on_close_query_and_closes_only_when_accepted() {
    let (_dir, mut r) = fixture(
        r#"
Plugins.link("win32dialog.dll");
class MainWin extends Window {
    var asked = 0;
    function MainWin() { super.Window(); }
    function onCloseQuery(canclose) {
        asked++;
        var a = WIN32Dialog.messageBox(this, "終了しますか？", "確認", WIN32Dialog.MB_YESNO);
        Debug.message("answer " + a);
        super.onCloseQuery(a == WIN32Dialog.IDYES);
    }
}
var w = new MainWin();
// A program close whose handler refuses does not close.
class Refuse extends Window {
    function Refuse() { super.Window(); }
    function onCloseQuery(canclose) { super.onCloseQuery(false); }
}
Debug.message("ready");
"#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("ready"), "{}", log(&r));
    assert!(r.request_close(), "the krkr game handles the close request");
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(
        r.host.engine.ui.dialogs.get(1).is_some(),
        "close confirmation open"
    );
    press(&mut r, buttons::RIGHT); // いいえ
    press(&mut r, buttons::ENTER);
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("answer 7"), "{}", log(&r));
    assert!(
        !r.vm_sessions_halted(),
        "refused close keeps the game running"
    );
    assert!(r.request_close());
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    press(&mut r, buttons::ENTER); // はい (default)
    for _ in 0..4 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("answer 6"), "{}", log(&r));
    assert!(r.vm_sessions_halted(), "accepted close halts the game");
}

#[test]
fn program_close_asks_on_close_query_synchronously() {
    let (_dir, mut r) = fixture(
        r#"
class Refuse extends Window {
    function Refuse() { super.Window(); }
    function onCloseQuery(canclose) { Debug.message("query " + canclose); super.onCloseQuery(false); }
}
var w = new Refuse();
w.close();
Debug.message("still running");
"#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(
        log(&r).contains("query 1") && log(&r).contains("still running"),
        "{}",
        log(&r)
    );
    assert!(!r.vm_sessions_halted());
}

#[test]
fn compressed_avi_cancel_and_codec_choices_resume_with_boolean_results() {
    use crysirror_core::{
        path::{Mount, VfsPath},
        service::HostServices,
        state::ClientId,
    };
    for (choose_second, codec) in [(false, "mjpeg"), (true, "wmv3")] {
        let (_dir, mut r) = fixture(
            r#"
            Plugins.link("layerExAVI.dll");
            var w=new Window(),layer=new Layer(w,null);
            layer.setImageSize(32,16);
            if(layer.openCompressedAVI("savedata/cancel.avi",25)!==0) throw "cancel";
            if(layer.openCompressedAVI("savedata/chosen.avi",25)!==1) throw "choose";
            layer.fillRect(0,0,32,16,0xffff0000);
            layer.recordAVI(0);
            layer.recordAVI(0);
            layer.fillRect(0,0,32,16,0xff0000ff);
            layer.recordAVI(2);
            layer.closeAVI();
            if(!Storages.isExistentStorage("savedata/chosen.avi")) throw "write";
            Debug.message("avi-complete");
        "#,
        );
        r.tick(0, InputFrame::default()).unwrap();
        assert_eq!(r.host.engine.ui.dialogs.get(1).unwrap().default, 1);
        press(&mut r, buttons::ESCAPE);
        if choose_second {
            press(&mut r, buttons::RIGHT);
        }
        press(&mut r, buttons::ENTER);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !log(&r).contains("avi-complete") {
            assert!(std::time::Instant::now() < deadline, "{}", log(&r));
            r.tick(1, InputFrame::default()).unwrap();
            std::thread::yield_now();
        }
        let storage = r.host.storage(ClientId(1)).unwrap();
        assert!(!storage.exists(&VfsPath::new(Mount::Save, "cancel.avi").unwrap()));
        let bytes = storage
            .read(&VfsPath::new(Mount::Save, "chosen.avi").unwrap())
            .unwrap();
        let mut movie =
            crysirror_video::avi::stream::Movie::open(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(movie.codec().unwrap(), codec);
        for (pts, channel) in [(0, 0), (80, 2)] {
            let f = movie.next_picture(|| false).unwrap().unwrap();
            assert_eq!(f.pts_ms, pts);
            assert!(f.rgba[channel] > 230);
        }
        assert!(movie.next_picture(|| false).unwrap().is_none());
    }
}

#[test]
fn template_with_multiple_fields_checks_choices_and_custom_ids() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["title"=>"Form","cx"=>200,"cy"=>140]);
                var a=new WIN32Dialog.Items(); a.store(%["windowClass"=>129,"id"=>10,"x"=>3,"y"=>1,"cx"=>80,"cy"=>16]);
                var b=new WIN32Dialog.Items(); b.store(%["windowClass"=>"EDIT","id"=>11,"x"=>3,"y"=>22,"cx"=>80,"cy"=>16,"style"=>32]);
                var c=new WIN32Dialog.Items(); c.store(%["windowClass"=>128,"id"=>12,"x"=>3,"y"=>46,"cx"=>80,"cy"=>16,"style"=>3]);
                var d=new WIN32Dialog.Items(); d.store(%["windowClass"=>133,"id"=>13,"x"=>3,"y"=>70,"cx"=>80,"cy"=>16]);
                makeTemplate(h,a,b,c,d);
            }
            function onInit(m,w,l){
                setItemText(10,"first"); setItemText(11,"second");
                sendItemMessage(12,0xf1,1,0);
                sendItemMessage(13,0x143,0,"slot");
                sendItemMessage(13,0x14e,0,0);
                if(getItemText(10)!="first" || getItemText(11)!="second" || !sendItemMessage(12,0xf0) || getItemText(13)!="slot") throw "form";
                close(42);
            }
        }
        var form=new Form();
        if(form.open()!=42) throw "form result";
        Debug.message("multi-form-ok");
    "#,
    );
    for _ in 0..5 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("multi-form-ok"));
}

#[test]
fn modeless_window_geometry_and_close_are_independent_of_main_window() {
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var mainWin = new Window();
        mainWin.visible = true;
        var secondary = new Window();
        secondary.setInnerSize(120, 80);
        secondary.setPos(30, 45);
        secondary.borderStyle = 2;
        secondary.visible = true;
        if (secondary.left != 30 || secondary.top != 45) throw "position";
        if (secondary.ncHitTest(35, 50) != 1 || secondary.ncHitTest(40, 38) != 2)
            throw "client and caption";
        secondary.sendToBack();
        secondary.bringToFront();
        secondary.close();
        if (secondary.visible || !mainWin.visible) throw "secondary close";
        Debug.message("modeless-ok");
        "#,
    );
    runtime.tick(0, InputFrame::default()).unwrap();
    assert!(log(&runtime).contains("modeless-ok"), "{}", log(&runtime));
}

#[test]
fn dialog_controls_tabs_scroll_and_bitmap() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var mainWindow=new Window();
        var sourceLayer=new Layer(mainWindow,null);
        sourceLayer.setImageSize(8,8);
        sourceLayer.fillRect(0,0,8,8,0xff3366ee);
        class Panel extends WIN32Dialog {
            function Panel(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["title"=>"Panel","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items(); a.store(%["windowClass"=>"SysTabControl32","id"=>6,"cx"=>100,"cy"=>14]);
                var b=new WIN32Dialog.Items(); b.store(%["windowClass"=>132,"id"=>7,"y"=>22,"cx"=>100,"cy"=>16]);
                var c=new WIN32Dialog.Items(); c.store(%["windowClass"=>130,"id"=>8,"y"=>40,"cx"=>16,"cy"=>16]);
                makeTemplate(h,a,b,c);
            }
            function onInit(m,w,l){
                if(!isValid||!HWND)throw "handle";
                setPos(10,20);setSize(300,200);
                var place=getPlacement();
                if(place.right!=310||getClientRect().bottom!=170)throw "position";
                if(!maximize()||!restoreMaximize()||getWindowRect().top!=20)throw "maximize";
                insertTab(6,0,"first");
                if(SIZEOF_TC_ITEM!=28||SIZEOF_TC_ITEMHEADER!=24)throw "ABI";
                var blob=new WIN32Dialog.Blob(SIZEOF_TC_ITEM);
                blob.setDWord(0,1);blob.setText(12,"second");
                sendItemMessage(6,0x133e,1,blob.pointer);
                if(setCurSel(6,1)!=0||getCurSel(6)!=1||getItemText(6)!="second")throw "tabs";
                deleteTab(6,0);
                if(getCurSel(6)!=0||getItemText(6)!="second")throw "remove";
                setScrollInfo(7,100,10,100,11);
                var s=getScrollInfo(7);
                if(s.pos!=90||s.page!=11||s.min!=10||s.max!=100)throw "scroll";
                if(!lockItemUpdate(8)||lockItemUpdate(8))throw "lock";
                setItemText(8,"test");
                if(!unlockItemUpdate()||!invalidateAll(1)||!invalidateRect(getClientRect(),0))throw "refresh";
                setItemLong(8,-21,123);
                if(getItemLong(8,-21)!=123)throw "data";
                setItemBitmap(8,new WIN32Dialog.Bitmap(global.sourceLayer));
                close(88);
            }
        }
        var panel=new Panel();
        if(panel.open()!=88)throw "close";
        Debug.message("controls-ok");
    "#,
    );
    for _ in 0..6 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("controls-ok"), "{}", log(&r));
}

#[test]
fn dialog_progress_widgets() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var d=new WIN32Dialog();
        var h=new WIN32Dialog.Header();h.store(%["title"=>"Loading"]);
        var bar=new WIN32Dialog.Items();bar.store(%["windowClass"=>"msctls_progress32","id"=>20,"cx"=>40,"cy"=>10]);
        d.makeTemplate(h,bar);
        if(!d.openProgress(20)||!d.progress)throw "open";
        d.progressValue=42;
        if(d.progressValue!=42||d.progressCanceled)throw "progress";
        d.progressCanceled=1;
        if(!d.progressCanceled)throw "cancel";
        d.closeProgress();
        if(d.progress)throw "close";
        Debug.message("dialog-progress-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("dialog-progress-ok"), "{}", log(&r));
}

#[test]
fn dialog_property_sheet_pages() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var steps="";
        class Page extends WIN32Dialog {
            var n;
            function Page(i) {
                super.WIN32Dialog(null);
                n=i;
                var h=new WIN32Dialog.Header();
                h.store(%["title"=>"Test","cx"=>130,"cy"=>90]);
                makeTemplate(h);
            }
            function onInit(m,w,l) {
                if(!propsheet) throw "state";
                global.steps+=n;
                if(n==1) propSheetMessage(0x465,1,0);
                else propSheetMessage(0x471,3,0);
            }
        }
        var pages=[new Page(1),new Page(2)];
        var res=WIN32Dialog.openPropertySheet(null,pages,%["page"=>0,"caption"=>"test"]);
        if(res!=1||steps!="12") throw "sheet";
        Debug.message("sheet-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("sheet-ok"), "{}", log(&r));
}

#[test]
fn dialog_color_accept_and_cancel() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var value=WIN32Dialog.chooseColor(null,%["color"=>0x123456]);
        if(value!==0x123456) throw "accept";
        value=WIN32Dialog.chooseColor(null,%["color"=>0x654321]);
        if(value!==void) throw "cancel";
        Debug.message("color-ok");
    "#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    r.tick(
        16,
        InputFrame {
            pointer_x: 370,
            pointer_y: 367,
            buttons_down: buttons::MOUSE_LEFT,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        },
    )
    .unwrap();
    for _ in 0..3 {
        r.tick(
            16,
            InputFrame {
                pointer_x: 370,
                pointer_y: 367,
                ..Default::default()
            },
        )
        .unwrap();
    }
    press(&mut r, buttons::ESCAPE);
    assert!(log(&r).contains("color-ok"), "{}", log(&r));
}

#[test]
fn dialog_modeless_tab_lifecycle() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Page extends WIN32Dialog {
            var ready=0;
            function Page() {
                super.WIN32Dialog(null);
                modeless=1;
                var h=new WIN32Dialog.Header();
                h.store(%["title"=>"Page","cx"=>180,"cy"=>130]);
                var tab=new WIN32Dialog.Items();
                tab.store(%["windowClass"=>"SysTabControl32","id"=>9,"cx"=>150,"cy"=>100]);
                makeTemplate(h,tab);
            }
            function onInit(m,w,l) {
                ready=1;
                insertTab(9,0,"page");
            }
        }
        var a=new Page(), b=new Page();
        if(a.open()!=0||b.open()!=0||!a.ready||!b.ready||!a.isValid||!b.isValid)throw "modeless";
        a.selectTab(9,b);
        if(b.width>300||!b.HWND)throw "fit";
        a.close(2);
        if(a.isValid||b.isValid)throw "stale";
        Debug.message("modeless-ok");
    "#,
    );
    for _ in 0..4 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("modeless-ok"), "{}", log(&r));
}

#[test]
fn dialog_owner_draw_and_notify() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var win=new Window();
        var img=new Layer(win,null);
        img.setImageSize(8,8);
        img.fillRect(0,0,8,8,0xff123456);
        var paints=0;
        class Controls extends WIN32Dialog {
            function Controls(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["cx"=>200,"cy"=>100]);
                var t=new WIN32Dialog.Items();
                t.store(%["windowClass"=>"SysTabControl32","id"=>6,"cx"=>150,"cy"=>18]);
                var box=new WIN32Dialog.Items();
                box.store(%["windowClass"=>130,"style"=>13,"id"=>7,"y"=>32,"cx"=>25,"cy"=>25]);
                makeTemplate(h,t,box);
            }
            function onInit(m,w,l){
                insertTab(6,0,"One");
                insertTab(6,1,"Two");
                setCurSel(6,1);
            }
            function onDrawItem(id,d){
                if(id!=7||d.ctrlType!=5||d.ctrlID!=7||d.itemRect.w!=50||d.hwndItem!=getItem(7))throw "draw";
                d.draw(new WIN32Dialog.Bitmap(global.img),1,2);
                global.paints++;
            }
            function onNotify(id,n){
                if(getCurSel(6)!=0||getItemText(6)!="One")throw "selection";
                if(id!=6||n.getDWord(0)!=getItem(6)||n.getWord(4)!=6||n.getDWord(8)!=0xfffffdd9||n.code!=n.getDWord(8))throw "NMHDR";
                close(91);
            }
        }
        var controls=new Controls();
        if(controls.open()!=91||paints!=1)throw "callbacks";
        Debug.message("callbacks-ok");
    "#,
    );
    for _ in 0..4 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    r.tick(
        16,
        InputFrame {
            pointer_x: 185,
            pointer_y: 171,
            buttons_down: buttons::MOUSE_LEFT,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        },
    )
    .unwrap();
    for _ in 0..3 {
        r.tick(
            16,
            InputFrame {
                pointer_x: 185,
                pointer_y: 171,
                ..Default::default()
            },
        )
        .unwrap();
    }
    assert!(log(&r).contains("callbacks-ok"), "{}", log(&r));
}

#[test]
fn window_overlay_freezes_only_rgb_at_client_position() {
    use crysirror_core::state::ClientId;
    let (_dir, mut rt) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var win=new Window();
        win.visible=true;
        var root=new Layer(win,null);
        var src=new Layer(win,root);
        src.setImageSize(14,9);
        src.setPos(12,17,14,9);
        src.fillRect(0,0,14,9,0x7f123456);
        win.setOverlayBitmap(src);
        src.fillRect(0,0,14,9,0xffabcdef);
        src.setPos(30,35);
        if(root.children.count!=1)throw "overlay leaked";
        System.confirm("overlay");
        win.setOverlayBitmap();
        Debug.message("overlay-hidden");
    "#,
    );
    rt.tick(0, InputFrame::default()).unwrap();
    let client = ClientId(1);
    let layers = &rt.host.engine.layers;
    assert_eq!(layers.get(client, 6).unwrap().rect, [12., 17., 14., 9.]);
    use crysirror_scene::{
        canvas::CanvasNode,
        layer::{Blend, Paint},
    };
    let surface = rt.host.engine.canvases.surface(client, 3).unwrap();
    let [CanvasNode::Draw { layer }] = surface.nodes.as_slice() else {
        panic!("missing overlay draw")
    };
    let Paint::Snapshot { layers, .. } = &layer.paint else {
        panic!("expected isolated copy")
    };
    assert!(layers.iter().any(|l| matches!(
        l.paint,
        Paint::Solid {
            color: [0, 0, 0, 255]
        }
    )));
    assert!(
        layers.iter().any(|l| matches!(
            l.paint,
            Paint::Solid {
                color: [0x12, 0x34, 0x56, 0x7f]
            }
        ) && matches!(l.blend, Blend::AtopCopy)),
        "{layers:?}"
    );
    press(&mut rt, buttons::ESCAPE);
    assert!(log(&rt).contains("overlay-hidden"), "{}", log(&rt));
    assert!(rt.host.engine.layers.get(client, 6).is_none());
    assert!(rt.host.engine.canvases.surface(client, 3).is_none());
}

#[test]
fn list_visible_owner_draw_rows_and_multiselect() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        var win=new Window(),img=new Layer(win,null),painted=0;
        img.setImageSize(9,9);
        class Rows extends WIN32Dialog {
            function Rows(){
                super.WIN32Dialog(null);
                var head=new WIN32Dialog.Header();head.store(%["cx"=>200,"cy"=>100]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>131,"id"=>8,"cx"=>100,"cy"=>45,"style"=>0x59]);
                makeTemplate(head,a);
            }
            function onInit(m,w,l){
                sendItemMessage(8,0x1a0,0,30);
                for(var i=0;i<30;i++)sendItemMessage(8,0x180,0,"row"+i);
                sendItemMessage(8,0x19a,5,456);
                sendItemMessage(8,0x185,1,5);
                sendItemMessage(8,0x197,4,0);
                var b=new WIN32Dialog.Blob(24);
                if(sendItemMessage(8,0x18b)!=30||sendItemMessage(8,0x1a1)!=30||sendItemMessage(8,0x18e)!=4)throw "dimensions";
                if(sendItemMessage(8,0x1a2,-1,"ROW5")!=5||sendItemMessage(8,0x189,5,b.pointer)!=4||b.getWord(0)!=114||b.getWord(6)!=53||b.getWord(8)!=0)throw "text";
            }
            function onDrawItem(id,d){
                if(d.itemID!=4+global.painted||d.itemRect.y!=30*global.painted||d.itemRect.h!=30||d.ctrlType!=2)throw "row";
                if((d.itemState&1)!=(d.itemID==5)||d.itemID==5&&d.itemData!=456)throw "selection";
                global.img.fillRect(0,0,9,9,0xff123400+d.itemID);
                d.draw(new WIN32Dialog.Bitmap(global.img),0,d.itemRect.y);
                global.painted++;
            }
            function onCommand(m,w,l){
                if(w!=65544||sendItemMessage(8,0x188)!=6||sendItemMessage(8,0x190)!=2||!sendItemMessage(8,0x187,5))throw "select";
                if(sendItemMessage(8,0x182,0)!=29||sendItemMessage(8,0x199,4)!=456)throw "delete";
                close(9);
            }
        }
        var dialog=new Rows();
        if(dialog.open()!=9||painted!=3)throw "rows";
        Debug.message("rows-ok");
    "#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    r.tick(
        16,
        InputFrame {
            pointer_x: 185,
            pointer_y: 228,
            buttons_down: buttons::MOUSE_LEFT,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        },
    )
    .unwrap();
    for _ in 0..4 {
        r.tick(
            16,
            InputFrame {
                pointer_x: 185,
                pointer_y: 228,
                ..Default::default()
            },
        )
        .unwrap();
    }
    assert!(log(&r).contains("rows-ok"), "{}", log(&r));
}

#[test]
fn combo_drops_down_and_selects_visible_entry() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Drop extends WIN32Dialog {
            function Drop(){
                super.WIN32Dialog(null);
                var head=new WIN32Dialog.Header();head.store(%["cx"=>200,"cy"=>100]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>133,"id"=>8,"cx"=>100,"cy"=>60,"style"=>0x103]);
                makeTemplate(head,a);
            }
            function onInit(m,w,l){
                sendItemMessage(8,0x143,0,"zebra");
                sendItemMessage(8,0x143,0,"horse");
                sendItemMessage(8,0x143,0,"cat");
                if(sendItemMessage(8,0x14c,-1,"HOR")!=1)throw "sort";
                sendItemMessage(8,0x14e,0);
            }
            function onCommand(m,w,l){
                if(w==458760) {
                    if(!sendItemMessage(8,0x157)||getItemText(8)!="cat")throw "open";
                    return;
                }
                if(w!=65544||sendItemMessage(8,0x157)||getItemText(8)!="zebra"||sendItemMessage(8,0x147)!=2)throw "selected";
                close(9);
            }
        }
        var dialog=new Drop();
        if(dialog.open()!=9)throw "drop";
        Debug.message("combo-ok");
    "#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    for y in [168, 235] {
        r.tick(
            16,
            InputFrame {
                pointer_x: 185,
                pointer_y: y,
                buttons_down: buttons::MOUSE_LEFT,
                buttons_pressed: buttons::MOUSE_LEFT,
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..3 {
            r.tick(
                16,
                InputFrame {
                    pointer_x: 185,
                    pointer_y: y,
                    ..Default::default()
                },
            )
            .unwrap();
        }
    }
    assert!(log(&r).contains("combo-ok"), "{}", log(&r));
}

#[test]
fn window_ex_commands_queries_and_saved_placement() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var win=new Window(), events="";
        win.visible=true;
        class Tool extends Window {
            var veto=true;
            function Tool(){super.Window();}
            function onMaximizeQuery(){global.events+="?";return veto;}
            function onMaximize(){global.events+="+";}
            function onMinimize(){global.events+="-";}
            function onShow(){global.events+="!";}
            function onStartKeyMenu(k,l){if(k==65)global.events+="k";return true;}
        }
        var t=new Tool(),root=new Layer(t,null);
        t.setInnerSize(160,90);t.setPos(34,52);t.borderStyle=2;t.visible=true;
        if(!t.maximizeBox||!t.minimizeBox||t.ncHitTest(165,40)!=9||t.ncHitTest(140,40)!=8)throw "buttons";
        t.minimizeBox=false;
        if(t.ncHitTest(140,40)!=2)throw "disabled";
        t.maximize();
        if(t.maximized||events!="?")throw "veto";
        t.veto=false;
        t.maximized=true;
        if(!t.maximized||t.innerWidth!=640||t.getNormalRect().w!=160)throw "bounds";
        t.minimize();
        if(!t.minimized||t.maximized||t.getNormalRect().x!=34||t.ncHitTest(36,470)!=9)throw "minimized";
        t.showRestore();
        t.focusMenuByKey(65);
        if(t.minimized||t.maximized||t.left!=34||t.top!=52||t.innerHeight!=90||events!="??+-!k")throw "restore";
        Debug.message("placement-ok");
    "#,
    );
    r.tick(0, InputFrame::default()).unwrap();
    assert!(log(&r).contains("placement-ok"), "{}", log(&r));
}

#[test]
fn caption_icon_uses_client_image_assets() {
    use crysirror_core::state::ClientId;
    use crysirror_scene::layer::Paint;
    let (dir, mut r) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var win=new Window(), tool=new Window(),root=new Layer(tool,null);
        tool.borderStyle=2;tool.setPos(48,80);tool.setInnerSize(180,60);tool.visible=true;
        tool.setWindowIcon("button.ico",true);
        tool.resetWindowIcon();
        System.confirm("first");
        tool.setWindowIcon("");
        System.setApplicationIcon("");
        Debug.message("icon-cleared");
    "#,
    );
    image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 145, 206, 255]))
        .save(dir.path().join("assets/button.ico"))
        .unwrap();
    r.tick(0, InputFrame::default()).unwrap();
    let icon = r.host.engine.layers.get(ClientId(1), 0x47050001).unwrap();
    assert!(icon.visible && matches!(&icon.paint,Paint::Image{asset,..} if asset=="button.ico"));
    press(&mut r, buttons::ESCAPE);
    assert!(log(&r).contains("icon-cleared"));
    assert!(
        !r.host
            .engine
            .layers
            .get(ClientId(1), 0x47050001)
            .unwrap()
            .visible
    );
}

#[test]
fn dialog_only_tab_headers() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Tabs extends WIN32Dialog {
            function Tabs(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["cx"=>200,"cy"=>100]);
                var t=new WIN32Dialog.Items();
                t.store(%["windowClass"=>"SysTabControl32","id"=>6,"cx"=>150,"cy"=>100]);
                makeTemplate(h,t);
            }
            function onInit(m,w,l) {
                insertTab(6,0,"One");
                insertTab(6,1,"Two");
            }
            function onNotify(id,n) {
                if(getCurSel(6)!=1||getItemText(6)!="Two")throw "wrong header";
                close(81);
            }
        }
        var dlg=new Tabs();
        if(dlg.open()!=81)throw "cancel";
        Debug.message("tabs-ok");
    "#,
    );
    for _ in 0..4 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    for x in [185, 316] {
        r.tick(
            16,
            InputFrame {
                pointer_x: x,
                pointer_y: 171,
                buttons_down: buttons::MOUSE_LEFT,
                buttons_pressed: buttons::MOUSE_LEFT,
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..3 {
            r.tick(
                16,
                InputFrame {
                    pointer_x: x,
                    pointer_y: 171,
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert_eq!(log(&r).contains("tabs-ok"), x == 316, "{}", log(&r));
    }
}

#[test]
fn dialog_native_ranges_dispatch_by_control_class() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Panel extends WIN32Dialog {
            function Panel(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["title"=>"Panel","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items(); a.store(%["windowClass"=>"msctls_progress32","id"=>6,"cx"=>100,"cy"=>14]);
                var b=new WIN32Dialog.Items(); b.store(%["windowClass"=>"msctls_trackbar32","id"=>7,"y"=>20,"cx"=>100,"cy"=>20]);
                var c=new WIN32Dialog.Items(); c.store(%["windowClass"=>"scrollbar","id"=>8,"y"=>44,"cx"=>100,"cy"=>20]);
                makeTemplate(h,a,b,c);
            }
            function onInit(*) {
                sendItemMessage(6,0x406,10,210);
                sendItemMessage(6,0x402,30);
                if(sendItemMessage(6,0x404,15)!=10||sendItemMessage(6,0x405)!=30||sendItemMessage(6,0x408)!=45)throw "progress";
                if(sendItemMessage(6,0x410,3)!=1||sendItemMessage(6,0x411)!=3)throw "state";
                sendItemMessage(7,0x406,1,0x0032ffce);
                sendItemMessage(7,0x405,1,-20);
                if(sendItemMessage(7,0x400)!=-20||sendItemMessage(7,0x401)!=-50||sendItemMessage(7,0x402)!=50)throw "signed range";
                sendItemMessage(7,0x405,1,60);
                if(getScrollInfo(7).pos!=50)throw "clamp";
                setScrollInfo(8,120,20,200,11);
                if(sendItemMessage(8,0xe1)!=120||sendItemMessage(8,0xe0,200,1)!=120||getScrollInfo(8).pos!=190)throw "scroll";
                close(77);
            }
        }
        var panel=new Panel();
        if(panel.open()!=77)throw "close";
        Debug.message("dialog-ranges-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("dialog-ranges-ok"), "{}", log(&r));
}

#[test]
fn dialog_edit_selection_messages_and_undo() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header(); h.store(%["title"=>"Editor","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items(); a.store(%["windowClass"=>"edit","style"=>4,"id"=>9,"cx"=>140,"cy"=>40]);
                makeTemplate(h,a);
            }
            function onInit(*) {
                sendItemMessage(9,0xc,0,"猫A\r\n日本");
                if(sendItemMessage(9,0xe)!=6||sendItemMessage(9,0xba)!=2||sendItemMessage(9,0xbb,1)!=4)throw "lines";
                sendItemMessage(9,0xb1,1,2);
                if(sendItemMessage(9,0xb0)!=0x20001)throw "sel";
                sendItemMessage(9,0xc2,1,"123");
                if(getItemText(9)!="猫123\r\n日本"||!sendItemMessage(9,0xb8)||!sendItemMessage(9,0xc6))throw "replace";
                if(!sendItemMessage(9,0xc7)||getItemText(9)!="猫A\r\n日本")throw "undo";
                var b=new WIN32Dialog.Blob(32);
                if(sendItemMessage(9,0xd,3,b.pointer)!=2||b.getWord(2)!=65||b.getWord(4)!=0)throw "blob";
                sendItemMessage(9,0xcf,1);
                sendItemMessage(9,0xc2,1,"blocked");
                if(sendItemMessage(9,0xe)!=6)throw "locked";
                sendItemMessage(9,0xcf,0);
                sendItemMessage(9,0xc5,7);
                sendItemMessage(9,0xb1,0,-1);
                sendItemMessage(9,0xc2,1,"abcdefghijk");
                if(getItemText(9)!="abcdefg")throw "limit";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("dialog-edit-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("dialog-edit-ok"), "{}", log(&r));
}

#[test]
fn dialog_listview_columns_text_and_selection() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Table","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysListView32","style"=>1,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var col=new WIN32Dialog.Blob(32);
                col.setDWord(0,6);col.setDWord(8,80);col.setText(12,"Heading");
                if(sendItemMessage(8,0x1061,0,col.pointer)!=0||sendItemMessage(8,0x101d,0)!=80)throw "insert col";
                var it=new WIN32Dialog.Blob(48);
                it.setDWord(0,5);it.setDWord(4,0);it.setText(20,"東京");it.setDWord(32,456);
                if(sendItemMessage(8,0x104d,0,it.pointer)!=0)throw "insert";
                var buf=new WIN32Dialog.Blob(24);
                it.setDWord(20,buf.pointer);it.setDWord(24,12);it.setDWord(32,0);
                if(sendItemMessage(8,0x1073,0,it.pointer)!=2||buf.getWord(0)!=0x6771)throw "text";
                if(!sendItemMessage(8,0x104b,0,it.pointer)||it.getDWord(32)!=456)throw "param";
                it.setDWord(12,3);it.setDWord(16,3);
                sendItemMessage(8,0x102b,0,it.pointer);
                if(sendItemMessage(8,0x1032)!=1||sendItemMessage(8,0x100c,-1,2)!=0)throw "selection";
                var find=new WIN32Dialog.Blob(24);
                find.setDWord(0,10);find.setText(4,"東");
                if(sendItemMessage(8,0x1053,-1,find.pointer)!=0)throw "find partial";
                var hit=new WIN32Dialog.Blob(24);
                hit.setDWord(0,3);hit.setDWord(4,25);
                if(sendItemMessage(8,0x1039,0,hit.pointer)!=0||hit.getDWord(8)!=4)throw "hit";
                if(!sendItemMessage(8,0x100e,0,hit.pointer)||hit.getDWord(4)!=22)throw "rect";
                var stable=sendItemMessage(8,0x10b4,0);
                if(!sendItemMessage(8,0x10b6,0))throw "visible";
                col.setText(12,"Next");col.setDWord(8,120);
                if(sendItemMessage(8,0x1061,1,col.pointer)!=1)throw "second";
                hit.setDWord(0,1);hit.setDWord(4,0);
                if(!sendItemMessage(8,0x103a,2,hit.pointer)||!sendItemMessage(8,0x1038,0,hit.pointer)||hit.getDWord(0)!=120)throw "reordered rect";
                if(!sendItemMessage(8,0x1008,0)||sendItemMessage(8,0x1004)!=0||sendItemMessage(8,0x10b5,stable)!=-1)throw "delete";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("listview-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("listview-ok"), "{}", log(&r));
}

#[test]
fn dialog_treeview_hierarchy() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysTreeView32","style"=>7,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(48);
                a.setDWord(0,0xffff0000);a.setDWord(4,0xffff0002);a.setDWord(8,5);
                a.setText(24,"Folder");
                var folder=sendItemMessage(8,0x1132,0,a.pointer);
                a.setDWord(0,folder);a.setDWord(44,42);a.setText(24,"File");
                var file=sendItemMessage(8,0x1132,0,a.pointer);
                if(!folder||!file||sendItemMessage(8,0x1105)!=2)throw "insert";
                if(sendItemMessage(8,0x110a,4,folder)!=file||sendItemMessage(8,0x110a,3,file)!=folder)throw "hierarchy";
                if(sendItemMessage(8,0x110a,6,folder)!=0||!sendItemMessage(8,0x110b,9,file))throw "select";
                if(sendItemMessage(8,0x110a,6,folder)!=file||sendItemMessage(8,0x110a,9)!=file)throw "visible";
                var item=new WIN32Dialog.Blob(40),buf=new WIN32Dialog.Blob(20);
                item.setDWord(0,13);item.setDWord(4,file);item.setDWord(12,2);item.setDWord(16,buf.pointer);item.setDWord(20,10);
                if(!sendItemMessage(8,0x113e,0,item.pointer)||item.getDWord(36)!=42||item.getDWord(8)!=2||buf.getWord(0)!=70)throw "item";
                if(!sendItemMessage(8,0x1101,0,folder)||sendItemMessage(8,0x1105)||sendItemMessage(8,0x110a,9))throw "delete";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("treeview_hierarchy-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("treeview_hierarchy-ok"), "{}", log(&r));
}

#[test]
fn dialog_tab_fields_and_hit_testing() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysTabControl32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                insertTab(8,0,"One");
                var a=new WIN32Dialog.Blob(28);
                a.setDWord(0,9);a.setText(12,"Two");a.setDWord(24,321);
                if(sendItemMessage(8,0x133e,1,a.pointer)!=1)throw "add";
                a.setText(12,"Title");
                if(!sendItemMessage(8,0x133d,1,a.pointer))throw "set";
                var buf=new WIN32Dialog.Blob(24);
                a.setDWord(12,buf.pointer);a.setDWord(16,12);a.setDWord(24,0);
                if(!sendItemMessage(8,0x133c,1,a.pointer)||a.getDWord(24)!=321||buf.getWord(2)!=105)throw "get";
                sendItemMessage(8,0x1329,0,0x140040);
                if(!sendItemMessage(8,0x130a,1,buf.pointer)||buf.getDWord(0)!=64||buf.getDWord(12)!=20)throw "rect";
                if(sendItemMessage(8,0x130d,0,buf.pointer)!=1)throw "hit";
                if(!sendItemMessage(8,0x1308,0)||getItemText(8)!="Title")throw "delete";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("tab_fields_and_hit_testing-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(
        log(&r).contains("tab_fields_and_hit_testing-ok"),
        "{}",
        log(&r)
    );
}

#[test]
fn dialog_ipv4() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysIPAddress32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var b=new WIN32Dialog.Blob(8);
                sendItemMessage(8,1125,0,0x7f000001);
                if(getItemText(8)!="127.0.0.1"||sendItemMessage(8,1126,0,b.pointer)!=4||b.getDWord(0)!=0x7f000001)throw "packed address";
                sendItemMessage(8,1127,3,0x1002);
                if(sendItemMessage(8,1126,0,b.pointer)!=4||b.getDWord(0)!=0x7f000002)throw "field clamp";
                sendItemMessage(8,1124);
                if(!sendItemMessage(8,1129))throw "not blank";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("ipv4-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("ipv4-ok"), "{}", log(&r));
}

#[test]
fn dialog_spin() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"msctls_updown32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(4),b=new WIN32Dialog.Blob(4);
                sendItemMessage(8,1135,-50,500000);
                sendItemMessage(8,1136,a.pointer,b.pointer);
                if(a.getWord(0)!=65486||b.getDWord(0)!=500000)throw "range";
                sendItemMessage(8,1137,0,700000);
                if(sendItemMessage(8,1138)!=500000||sendItemMessage(8,1137,0,-5)!=500000||sendItemMessage(8,1138)!=-5)throw "position";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("spin-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("spin-ok"), "{}", log(&r));
}

#[test]
fn dialog_status() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"msctls_statusbar32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(16);
                a.setDWord(0,90);a.setDWord(4,-1);
                if(!sendItemMessage(8,1028,2,a.pointer))throw "parts";
                sendItemMessage(8,1035,1,"東京");
                if(sendItemMessage(8,1037,1,a.pointer)!=2||a.getWord(0)!=0x6771)throw "status";
                if(!sendItemMessage(8,1034,1,a.pointer)||a.getDWord(0)!=90)throw "rect";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("status-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("status-ok"), "{}", log(&r));
}

#[test]
fn dialog_month() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysMonthCal32","style"=>2,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(32);
                a.setDWord(0,2*65536+2024);a.setDWord(4,28*65536);
                a.setDWord(16,2*65536+2024);a.setDWord(20,29*65536);
                if(!sendItemMessage(8,4102,0,a.pointer))throw "set selection";
                a.setWord(16,0);
                if(!sendItemMessage(8,4101,0,a.pointer)||a.getWord(16)!=2024||a.getWord(20)!=4)throw "date";
                a.setWord(22,30);
                if(sendItemMessage(8,4102,0,a.pointer))throw "invalid date";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("month-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("month-ok"), "{}", log(&r));
}

#[test]
fn dialog_extended_combo() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"ComboBoxEx32","style"=>3,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(36),txt=new WIN32Dialog.Blob(24);
                a.setDWord(0,35);a.setDWord(4,-1);a.setText(8,"犬");a.setDWord(16,4);a.setDWord(32,88);
                if(sendItemMessage(8,1035,0,a.pointer)!=0)throw "insert";
                a.setDWord(4,0);a.setDWord(8,txt.pointer);a.setDWord(12,12);a.setDWord(16,0);a.setDWord(32,0);
                if(!sendItemMessage(8,1037,0,a.pointer)||a.getDWord(32)!=88||a.getDWord(16)!=4||txt.getWord(0)!=0x72ac)throw "combo";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("extended_combo-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("extended_combo-ok"), "{}", log(&r));
}

#[test]
fn dialog_date() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysDateTimePick32","style"=>2,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(16);
                a.setDWord(0,2*65536+2024);a.setDWord(4,29*65536);a.setDWord(8,20*65536+13);
                if(!sendItemMessage(8,4098,0,a.pointer)||getItemText(8)!="2024-02-29")throw "set date";
                if(sendItemMessage(8,4097,0,a.pointer)!=0||a.getWord(8)!=13)throw "get date";
                if(!sendItemMessage(8,4146,0,"yyyy'/'MM'/'dd HH:mm tt")||getItemText(8)!="2024/02/29 13:20 PM")throw "format";
                if(!sendItemMessage(8,4098,1)||sendItemMessage(8,4097,0,a.pointer)!=1)throw "reset";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("date-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("date-ok"), "{}", log(&r));
}

#[test]
fn dialog_hotkey() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"msctls_hotkey32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                sendItemMessage(8,1025,0x341);
                if(sendItemMessage(8,1026)!=0x341||getItemText(8)!="Ctrl+Shift+A")throw "key";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("hotkey-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("hotkey-ok"), "{}", log(&r));
}

#[test]
fn dialog_header() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysHeader32","style"=>2,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(40),b=new WIN32Dialog.Blob(32);
                a.setDWord(0,11);a.setDWord(4,101);a.setText(8,"One");a.setDWord(24,42);
                if(sendItemMessage(8,4618,0,a.pointer)!=0||sendItemMessage(8,4608)!=1)throw "column";
                a.setDWord(8,b.pointer);a.setDWord(16,16);a.setDWord(24,0);
                if(!sendItemMessage(8,4619,0,a.pointer)||a.getDWord(24)!=42||b.getWord(0)!=79)throw "get";
                if(!sendItemMessage(8,4615,0,a.pointer)||a.getDWord(8)!=101)throw "rect";
                if(!sendItemMessage(8,4610,0)||sendItemMessage(8,4608)!=0)throw "remove";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("header-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("header-ok"), "{}", log(&r));
}

#[test]
fn dialog_toolbar() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"ToolbarWindow32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(40);
                a.setDWord(4,54);a.setDWord(8,4);a.setText(16,"Previous");
                a.setDWord(24,33);a.setDWord(28,4);a.setText(36,"Next");
                if(!sendItemMessage(8,1092,2,a.pointer)||sendItemMessage(8,1048)!=2)throw "insert";
                if(sendItemMessage(8,1049,33)!=1||!sendItemMessage(8,1033,54))throw "index";
                sendItemMessage(8,1025,54,0);
                if(sendItemMessage(8,1033,54)||sendItemMessage(8,1099,33,a.pointer)!=4||a.getWord(0)!=78)throw "state";
                if(!sendItemMessage(8,1046,0)||sendItemMessage(8,1049,33)!=0)throw "delete";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("toolbar-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("toolbar-ok"), "{}", log(&r));
}

#[test]
fn dialog_link() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysLink","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var a=new WIN32Dialog.Blob(4280);
                setItemText(8,"Read <a id='ref' href='local'>guide</a>");
                a.setDWord(0,15);a.setDWord(12,7);
                if(!sendItemMessage(8,1795,0,a.pointer)||a.getDWord(8)!=2||a.getWord(16)!=114||a.getWord(112)!=108)throw "link";
                a.setDWord(0,9);a.setWord(112,26085);a.setWord(114,0);
                if(!sendItemMessage(8,1794,0,a.pointer))throw "set url";
                a.setDWord(0,15);a.setWord(112,0);
                if(!sendItemMessage(8,1795,0,a.pointer)||a.getWord(16)!=114||a.getWord(112)!=26085||a.getWord(114)!=0)throw "new url";
                a.setDWord(0,3);a.setDWord(8,6);
                if(!sendItemMessage(8,1794,0,a.pointer))throw "set state";
                a.setDWord(8,0);
                if(!sendItemMessage(8,1795,0,a.pointer)||a.getDWord(8)!=6)throw "get state";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("link-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("link-ok"), "{}", log(&r));
}

#[test]
fn dialog_pager() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysPager","style"=>1,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                sendItemMessage(8,5126,0,3);
                sendItemMessage(8,5130,0,24);
                if(sendItemMessage(8,5127)!=3||sendItemMessage(8,5131)!=24)throw "pager";
                if(sendItemMessage(8,5121,0,999)!=0)throw "unknown window";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("pager-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("pager-ok"), "{}", log(&r));
}

#[test]
fn dialog_rebar() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"ReBarWindow32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var b=new WIN32Dialog.Blob(80);
                b.setDWord(0,80);b.setDWord(4,356);b.setText(20,"First");b.setDWord(40,22);b.setDWord(44,72);b.setDWord(52,444);
                if(!sendItemMessage(8,1034,-1,b.pointer)||sendItemMessage(8,1036)!=1||sendItemMessage(8,1040,444)!=0)throw "insert";
                if(!sendItemMessage(8,1033,0,b.pointer)||b.getDWord(8)!=72||b.getDWord(12)!=22)throw "band dimensions";
                sendItemMessage(8,1059,0,0);
                if(sendItemMessage(8,1037)!=0||!sendItemMessage(8,1026,0)||sendItemMessage(8,1036)!=0)throw "hide";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("rebar-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("rebar-ok"), "{}", log(&r));
}

#[test]
fn dialog_tips() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"tooltips_class32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                var b=new WIN32Dialog.Blob(44);
                b.setDWord(0,44);b.setDWord(12,111);b.setText(36,"help");
                if(!sendItemMessage(8,1074,0,b.pointer)||sendItemMessage(8,1037)!=1)throw "add tool";
                b.setText(36,"other");sendItemMessage(8,1080,0,b.pointer);
                if(b.getText(36)!="help"||!sendItemMessage(8,1041,1,b.pointer))throw "tip text";
                if(!sendItemMessage(8,1075,0,b.pointer)||sendItemMessage(8,1037)!=0)throw "delete";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("tips-ok");
    "#,
    );
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("tips-ok"), "{}", log(&r));
}

#[test]
fn dialog_avi_clip() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Form extends WIN32Dialog {
            function Form(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["title"=>"Test","cx"=>220,"cy"=>140]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysAnimate32","style"=>0,"id"=>8,"cx"=>140,"cy"=>70]);
                makeTemplate(h,a);
            }
            function onInit(*){
                if(!sendItemMessage(8,1127,0,"test.avi")||sendItemMessage(8,1128))throw "open";
                if(!sendItemMessage(8,1125,-1,65536)||!sendItemMessage(8,1128))throw "play";
                if(!sendItemMessage(8,1126)||sendItemMessage(8,1128))throw "stop";
                if(!sendItemMessage(8,1127,0,0)||sendItemMessage(8,1125,-1,-1))throw "close";
                close(77);
            }
        }
        var panel=new Form();
        if(panel.open()!=77)throw "close";
        Debug.message("avi_clip-ok");
    "#,
    );
    let mut movie = crysirror_video::avi_writer::AviWriter::new(4, 4, 10, None).unwrap();
    movie.push_rgba(0, [255, 0, 0, 255].repeat(16)).unwrap();
    movie.push_rgba(1, [0, 0, 255, 255].repeat(16)).unwrap();
    std::fs::write(_dir.path().join("assets/test.avi"), movie.finish()).unwrap();
    for _ in 0..8 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("avi_clip-ok"), "{}", log(&r));
}

#[test]
fn dialog_link_click_sends_full_notify_record() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Page extends WIN32Dialog {
            function Page(){
                super.WIN32Dialog(null);
                var head=new WIN32Dialog.Header();head.store(%["cx"=>200,"cy"=>100]);
                var a=new WIN32Dialog.Items();a.store(%["windowClass"=>"SysLink","id"=>8,"cx"=>110,"cy"=>25]);
                makeTemplate(head,a);
            }
            function onInit(*){setItemText(8,"See <a id='note' href='guide'>details</a>");}
            function onNotify(id,n){
                if(id!=8||n.code!=4294967294||n.getDWord(16)!=0||n.getWord(28)!=110||n.getWord(124)!=103)throw "notice";
                close(29);
            }
        }
        var dlg=new Page();
        if(dlg.open()!=29)throw "link";
        Debug.message("link-click-ok");
    "#,
    );
    for _ in 0..3 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    for down in [buttons::MOUSE_LEFT, 0, 0, 0, 0] {
        r.tick(
            16,
            InputFrame {
                pointer_x: 185,
                pointer_y: 175,
                buttons_down: down,
                buttons_pressed: down,
                ..Default::default()
            },
        )
        .unwrap();
    }
    assert!(log(&r).contains("link-click-ok"), "{}", log(&r));
}

#[test]
fn message_box_help_keeps_owner_and_suspended_return() {
    let (_dir, mut r) = fixture(r#"
Plugins.link("win32dialog.dll");
Plugins.link("windowEx.dll");
class HelpWindow extends Window {
    function HelpWindow() { super.Window(); setMessageHook(true,"HELP"); }
    function onWindowsMessageHook(msg, key, data, result) {
        if (msg!=0x53 || key!=0 || data!=0) throw "bad help message";
        Debug.message("owner-help");
        return true;
    }
}
var w=new HelpWindow();
var code=WIN32Dialog.messageBox(w,"Ask","Title",WIN32Dialog.MB_OKCANCEL|WIN32Dialog.MB_HELP);
Debug.message("answered="+code);
"#);
    for _ in 0..4 { r.tick(16, InputFrame::default()).unwrap(); }
    let d = r.host.engine.ui.dialogs.get(1).unwrap().clone();
    assert_eq!(d.buttons.iter().map(|b| b.id).collect::<Vec<_>>(), [1,2,9]);
    press(&mut r, buttons::F1);
    press(&mut r, buttons::LEFT);
    press(&mut r, buttons::ENTER);
    assert_eq!(log(&r).matches("owner-help").count(), 2, "{}", log(&r));
    assert!(!log(&r).contains("answered="));
    assert_eq!(r.host.engine.ui.dialogs.get(1), Some(&d));
    press(&mut r, buttons::ESCAPE);
    for _ in 0..3 { r.tick(16, InputFrame::default()).unwrap(); }
    assert!(log(&r).contains("answered=2"), "{}", log(&r));
    assert!(r.host.engine.ui.dialogs.is_empty());
}

#[test]
fn dialog_calendar_page_and_leap_day_selection_notify_through_real_input() {
    for picker in [false, true] {
        let script = format!("global.picker={picker};\n{}", include_str!("fixtures/calendar.tjs"));
        let (_dir, mut r) = fixture(&script);
        for _ in 0..4 {
            r.tick(16, InputFrame::default()).unwrap();
        }
        assert!(log(&r).contains("calendar-ready"), "{}",log(&r));
        let mut click = |x,y| {
            for down in [buttons::MOUSE_LEFT,0,0,0] {
                r.tick(16,InputFrame {pointer_x:x,pointer_y:y,buttons_down:down,buttons_pressed:down,..Default::default()}).unwrap();
            }
        };
        if picker { click(160,127); }
        let top = if picker {139} else {115};
        click(340,top+12);
        click(260,top+159);
        assert!(log(&r).contains("calendar-ok"), "picker={picker} {}",log(&r));
    }
}

#[test]
fn custom_controls_keep_owner_draw_handles_and_route_pad_pointer_and_messages() {
    let source = include_str!("fixtures/custom_control.tjs");
    for mode in ["pad", "pointer", "cancel", "click", "disabled"] {
        let action = match mode {
            "click" => "sendItemMessage(32,245);",
            "disabled" => "sendItemMessage(32,10,0);sendItemMessage(32,245);",
            _ => "",
        };
        let (_dir, mut r) = fixture(&source.replace(
            "function onInit(m,w,l){",
            &format!("function onInit(m,w,l){{{action}"),
        ));
        for _ in 0..5 {
            r.tick(16, InputFrame::default()).unwrap();
        }
        assert!(log(&r).contains("custom-ready"), "{mode} {}", log(&r));
        match mode {
            "pad" => {
                press(&mut r, buttons::DOWN);
                press(&mut r, buttons::ENTER);
            }
            "pointer" => {
                for down in [buttons::MOUSE_LEFT, 0] {
                    r.tick(
                        16,
                        InputFrame {
                            pointer_x: 210,
                            pointer_y: 227,
                            buttons_down: down,
                            buttons_pressed: down,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                }
            }
            "click" => (),
            _ => press(&mut r, buttons::ESCAPE),
        }
        for _ in 0..5 {
            r.tick(16, InputFrame::default()).unwrap();
        }
        let result = if matches!(mode, "cancel" | "disabled") {
            2
        } else {
            32
        };
        assert!(
            log(&r).contains(&format!("custom-result={result}")),
            "{mode} {}",
            log(&r)
        );
    }
}

#[test]
fn custom_control_queued_activation_cycles_state_and_private_messages_fail() {
    let (_dir, mut r) = fixture(
        r#"
        Plugins.link("win32dialog.dll");
        class Three extends WIN32Dialog {
            var count=0;
            function Three(){
                super.WIN32Dialog(null);
                var h=new WIN32Dialog.Header();h.store(%["cx"=>180,"cy"=>100]);
                var c=new WIN32Dialog.Items();
                c.store(%["id"=>7,"windowClass"=>"GameChoice","style"=>6,"cx"=>96,"cy"=>15]);
                makeTemplate(h,c);
            }
            function onInit(m,w,l){
                var rejected=false;
                try{sendItemMessage(7,0x4444);}catch(e){rejected=true;}
                if(!rejected)throw "private class message";
                sendItemMessage(7,0x100,32);sendItemMessage(7,0x101,32);
                sendItemMessage(7,0xf5);sendItemMessage(7,0xf5);
            }
            function onCommand(m,w,l){
                ++count;
                if(w!=7||l!=getItem(7)||sendItemMessage(7,0xf0)!=count%3)throw "state";
                if(count==3)close(7);
            }
        }
        var form=new Three();
        if(form.open()!=7)throw "close";
        Debug.message("custom-cycle");
    "#,
    );
    for _ in 0..10 {
        r.tick(16, InputFrame::default()).unwrap();
    }
    assert!(log(&r).contains("custom-cycle"), "{}", log(&r));
}
