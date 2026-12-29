// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! OS menu presenters call the same shared activation method exercised here.
//! No window, operating-system event injection, game files or font is required.
use crysirror_core::service::InputFrame;
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;

fn fixture(script: &str) -> (tempfile::TempDir, Runtime) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets/startup.tjs"), script).unwrap();
    let project: crysirror_runtime::Project = serde_json::from_value(json!({
        "schema":2,"name":"native-menu","content_revision":"1",
        "canvas":[640,480],"assets":"assets",
        "clients":[{"name":"game","game":"synthetic","adapter":"krkr",
            "config":{"canvas":[640,480]}}]
    }))
    .unwrap();
    std::fs::write(
        dir.path().join("project.json"),
        serde_json::to_vec(&project).unwrap(),
    )
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let runtime = Runtime::with_registry(
        project,
        &dir.path().join("project.json"),
        &dir.path().join("state"),
        registry,
    )
    .unwrap();
    (dir, runtime)
}

#[test]
fn host_menu_selection_reaches_tjs_callback_without_canvas_pointer_input() {
    let (_dir, mut runtime) = fixture(
        r#"
        var w = new Window(); w.visible = true;
        var file = new MenuItem(w, "File"); w.menu.add(file);
        class Action extends MenuItem {
            function Action(w, name) { super.MenuItem(w, name); }
            function onClick() { Debug.message("host_callback", caption, checked); }
        }
        var first = new Action(w, "First"); first.radio = true;
        first.group = 1; first.checked = true; file.add(first);
        var second = new Action(w, "Second"); second.radio = true;
        second.group = 1; file.add(second);
    "#,
    );
    runtime.tick(0, InputFrame::default()).unwrap();
    runtime.host.engine.ui.menus.set_native_bars(true);
    let menu = runtime.host.engine.ui.menus.get(1, 1).unwrap();
    let second = menu.items[0].children[1].id;
    runtime
        .host
        .engine
        .ui
        .activate_menu_item(1, 1, second)
        .unwrap();
    runtime.tick(16, InputFrame::default()).unwrap();
    let report = runtime.inspect();
    let log = report["sessions"][0]["native"]["log_tail"].to_string();
    assert!(log.contains("host_callback, Second, 1"), "{log}");
    let menu = runtime.host.engine.ui.menus.get(1, 1).unwrap();
    assert!(!menu.items[0].children[0].checked);
    assert!(menu.items[0].children[1].checked);
}

#[test]
fn empty_popup_ex_is_not_reported_as_a_cancelled_selection() {
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var w = new Window();
        var menu = new MenuItem(w, "Popup");
        menu.popupEx(0, 10, 20, w, null, []);
        Debug.message("popup_was_falsely_acknowledged");
    "#,
    );
    let error = runtime.tick(0, InputFrame::default()).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("MenuItem.popupEx"), "{text}");
    assert!(
        text.contains("empty popup menu"),
        "{text}"
    );
    let log = runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(!log.contains("popup_was_falsely_acknowledged"), "{log}");
}

#[test]
fn popup_ex_resumes_with_the_original_item_and_cancel_returns_void() {
    let (_dir, mut runtime) = fixture(r#"
        Plugins.link("windowEx.dll");
        var w = new Window(), root = new MenuItem(w, "Options");
        var choice = new MenuItem(w, "Load");
        root.add(choice);
        if (root.popupEx(0,10,20,w,null,[choice]) !== choice) throw "wrong popup result";
        Debug.message("picked-choice");
        if (root.popupEx(0,10,20,w) !== void) throw "cancel";
        Debug.message("cancelled-popup");
    "#);
    runtime.tick(0, InputFrame::default()).unwrap();
    let menus = &runtime.host.engine.ui.menus;
    let bar = (32769..=33792).find(|&id| menus.context_open(1,id) == Some(true)).unwrap();
    let first = menus.get(1,bar).unwrap().items[0].id;
    runtime.host.engine.ui.activate_menu_item(1,bar,first).unwrap();
    runtime.tick(16, InputFrame::default()).unwrap();
    assert!(runtime.inspect().to_string().contains("picked-choice"));
    runtime.host.engine.ui.menus.close(1,bar).unwrap();
    runtime.tick(32, InputFrame::default()).unwrap();
    assert!(runtime.inspect().to_string().contains("cancelled-popup"));
}

#[test]
fn caption_system_menu_delivers_original_object_and_restore() {
    use crysirror_core::service::buttons;
    let (_dir, mut runtime) = fixture(
        r#"
        Plugins.link("windowEx.dll");
        var main=new Window();main.visible=true;
        var entry=%["caption"=>"Details"],events="";
        class Tool extends Window {
            function Tool(){super.Window();}
            function onEnterMenuLoop(){global.events+="[";}
            function onExitMenuLoop(){global.events+="]";}
            function onExSystemMenuSelected(obj){
                if(obj!==global.entry||global.events!="[]") throw "menu argument";
                Debug.message("received-details");
            }
            function onMaximize(){Debug.message("system-max");}
        }
        var t=new Tool();t.setPos(60,96);t.setInnerSize(200,90);t.borderStyle=2;
        var layer=new Layer(t,null);
        t.exSystemMenu=[entry];t.resetExSystemMenu();t.visible=true;
    "#,
    );
    runtime.tick(0, InputFrame::default()).unwrap();
    for item in ["Details", "Maximize"] {
        for down in [buttons::MOUSE_RIGHT, 0, 0] {
            runtime
                .tick(
                    16,
                    InputFrame {
                        buttons_pressed: down,
                        buttons_down: down,
                        pointer_x: 75,
                        pointer_y: 81,
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let menus = &runtime.host.engine.ui.menus;
        let bar = (32769..=33792)
            .find(|&id| menus.context_open(1, id) == Some(true))
            .expect("caption menu");
        let pick = menus
            .get(1, bar)
            .unwrap()
            .items
            .iter()
            .find(|v| v.label == item)
            .unwrap()
            .id;
        runtime
            .host
            .engine
            .ui
            .activate_menu_item(1, bar, pick)
            .unwrap();
        for _ in 0..2 {
            runtime.tick(16, InputFrame::default()).unwrap();
        }
    }
    let log = runtime.inspect()["sessions"][0]["native"]["log_tail"].to_string();
    assert!(
        log.contains("received-details") && log.contains("system-max"),
        "{log}"
    );
}
