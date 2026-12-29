use crysirror_core::{
    service::{buttons, InputFrame},
    state::ClientId,
};
use crysirror_scene::{
    ui::{UiCommand, WidgetSpec},
    EngineSystems, ServiceBatch,
};
fn widget(value: serde_json::Value) -> UiCommand {
    UiCommand::Put {
        widget: serde_json::from_value::<WidgetSpec>(value).unwrap(),
    }
}
#[test]
fn image_layer_controls_receive_pointer_without_paints_or_keyboard_focus_and_edges_are_stable() {
    let mut engine = EngineSystems::default();
    let batch = ServiceBatch {
        ui: vec![
            widget(
                serde_json::json!({"id":1,"rect":[0,0,50,20],"kind":"text_field","text":"edit","font":"engine-font"}),
            ),
            widget(
                serde_json::json!({"id":2,"rect":[60,0,50,20],"kind":"button","interaction_only":true,"keyboard_focusable":false}),
            ),
            UiCommand::Focus { id: 1 },
        ],
        ..Default::default()
    };
    engine.submit(ClientId(7), &batch).unwrap();
    engine
        .tick(
            0,
            InputFrame {
                pointer_x: 70,
                pointer_y: 5,
                ..Default::default()
            },
            [200, 100],
        )
        .unwrap();
    assert_eq!(engine.ui.focus.unwrap().id, 1);
    assert!(engine.ui.interaction(7, 2).unwrap().hovered);
    assert!(engine.frame([200, 100]).unwrap().iter().all(|p| p.id != 2));
    engine
        .tick(
            1,
            InputFrame {
                pointer_x: 70,
                pointer_y: 5,
                buttons_down: buttons::MOUSE_LEFT,
                buttons_pressed: buttons::MOUSE_LEFT,
                ..Default::default()
            },
            [200, 100],
        )
        .unwrap();
    assert_eq!(engine.ui.focus.unwrap().id, 1);
    assert!(engine.ui.interaction(7, 2).unwrap().pressed);
    engine
        .tick(
            1,
            InputFrame {
                pointer_x: 70,
                pointer_y: 5,
                ..Default::default()
            },
            [200, 100],
        )
        .unwrap();
    let activation = engine.ui.interaction(7, 2).unwrap();
    assert!(activation.activated && activation.activation_serial > 0);
    assert_eq!(
        engine.ui.interaction(7, 2).unwrap(),
        activation,
        "observation does not consume or replay an edge"
    );
    let restored: EngineSystems =
        serde_json::from_slice(&serde_json::to_vec(&engine).unwrap()).unwrap();
    assert!(
        !restored.ui.interaction(7, 2).unwrap().activated,
        "input edge is not a saved action"
    );
    engine
        .tick(
            1,
            InputFrame {
                pointer_x: 70,
                pointer_y: 5,
                ..Default::default()
            },
            [200, 100],
        )
        .unwrap();
    assert!(!engine.ui.interaction(7, 2).unwrap().activated);
    assert_eq!(engine.ui.interaction(7, 2).unwrap().activation_serial, 0);
    assert!(
        engine.ui.interaction(8, 2).is_none(),
        "client capability boundary"
    );
}

#[test]
fn losing_window_focus_cancels_capture_without_activating_the_modal_button() {
    let mut engine = EngineSystems::default();
    engine
        .submit(
            ClientId(7),
            &ServiceBatch {
                ui: vec![widget(serde_json::json!({
                    "id": 5, "rect": [10, 10, 80, 40], "kind": "button", "modal": true,
                    "key_events": [{"buttons": buttons::MOUSE_LEFT, "edge": "release", "event": "up"}]
                }))],
                ..Default::default()
            },
        )
        .unwrap();
    for (focused, down, pressed, active) in [
        (true, buttons::MOUSE_LEFT, buttons::MOUSE_LEFT, false),
        (false, 0, 0, false),
        (false, buttons::ENTER, buttons::ENTER, false),
        (true, buttons::ENTER, 0, false),
        (true, 0, 0, false),
        (true, buttons::MOUSE_LEFT, buttons::MOUSE_LEFT, false),
        (true, 0, 0, true),
    ] {
        engine.ui.pointer_window_focused = Some(focused);
        engine
            .tick(
                8,
                InputFrame {
                    pointer_x: 30,
                    pointer_y: 20,
                    buttons_down: down,
                    buttons_pressed: pressed,
                },
                [100, 60],
            )
            .unwrap();
        let state = engine.ui.interaction(7, 5).unwrap();
        assert_eq!(state.activated, active, "focus={focused}, down={down}");
        let events = engine.ui.drain_subtree_events(7, 5);
        if active {
            let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
            assert_eq!(kinds, ["up", "activate"]);
        } else {
            assert!(
                events.is_empty(),
                "input leaked after focus loss: {events:?}"
            );
        }
    }
}

#[test]
fn context_menu_survives_deactivation_without_accepting_the_pending_press() {
    let mut engine = EngineSystems::default();
    let menu = serde_json::from_value(serde_json::json!({
        "id": 8, "rect": [0, 0, 100, 24], "font": "default", "context": true,
        "items": [{"id": 19, "label": "Resume"}]
    }))
    .unwrap();
    engine
        .submit(
            ClientId(7),
            &ServiceBatch {
                ui: vec![
                    UiCommand::SetMenu { menu },
                    UiCommand::OpenMenu {
                        id: 8,
                        item: None,
                        position: Some([20., 20.]),
                    },
                ],
                ..Default::default()
            },
        )
        .unwrap();

    for (focused, down) in [
        (true, true),
        (false, false),
        (true, false),
        (true, true),
        (true, false),
    ] {
        assert!(engine.ui.events.is_empty());
        engine.ui.pointer_window_focused = Some(focused);
        let frame = InputFrame {
            pointer_x: 28,
            pointer_y: 28,
            buttons_down: if down { buttons::MOUSE_LEFT } else { 0 },
            ..Default::default()
        };
        engine.tick(8, frame, [640, 360]).unwrap();
    }
    assert_eq!(engine.ui.events.len(), 1);
    let activation = &engine.ui.events[0];
    assert_eq!(activation.kind, "menu_activate");
    assert_eq!(activation.menu_bar, Some(8));
    assert_eq!(activation.widget.id, 19);
}
