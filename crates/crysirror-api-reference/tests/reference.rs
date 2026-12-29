// SPDX-License-Identifier: MPL-2.0
use crysirror_api_reference::*;
use crysirror_engine::{
    api_doc::{self, sample, ApiInput, DataType},
    builtin,
    object::ClassRegistry,
    services::COMMAND_API,
};
use crysirror_scene::{canvas, components as c, layer, material, physics, ui, view, world};
use crysirror_vfx as vfx;
use serde::de::DeserializeOwned;
use serde_json::json;


#[test]
fn api_reference_is_current_and_every_signature_change_is_logged() {
    let docs = generate();
    let dir = root().join("docs/api");
    let files = [
        ("api.json", &docs.json),
        ("crysirror.d.ts", &docs.typescript),
    ];
    if std::env::var_os("CRYSIRROR_BLESS").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        for (f, s) in files {
            std::fs::write(dir.join(f), s).unwrap();
        }
    }
    let mut stale = Vec::new();
    for (f, s) in files {
        if std::fs::read_to_string(dir.join(f)).ok().as_deref() != Some(s.as_str()) {
            stale.push(f);
        }
    }
    assert!(
        stale.is_empty(),
        "docs/api {stale:?} are stale; run CRYSIRROR_BLESS=1 cargo test -p crysirror-engine --test api_docs"
    );
}

#[test]
fn every_class_property_and_method_is_documented() {
    let mut classes = ClassRegistry::default();
    builtin::register(&mut classes).unwrap();
    let missing = api_doc::undocumented(&classes);
    assert!(missing.is_empty(), "undocumented API: {missing:?}");
}

#[test]
fn every_listed_data_type_has_source_docs_and_samples_where_given() {
    let docs = generate();
    assert!(
        !docs.markdown.contains("(no source declaration found)"),
        "a data type or adapter config was not found in source"
    );
    let v: serde_json::Value = serde_json::from_str(&docs.json).unwrap();
    // Specs given a minimal sample must parse it: a renamed field or a new
    // required field shows up here instead of as an empty defaults column.
    for name in [
        "Environment",
        "EntitySpec",
        "IrradianceVolumeSpec",
        "ColliderSpec",
        "WidgetSpec",
        "VfxSystemSpec",
        "VfxEmitterSpec",
        "VfxSpawnSpec",
        "VfxInitSpec",
        "VfxScalarBinding",
        "VfxVectorBinding",
        "VfxScalarCurve",
        "VfxVec2Curve",
        "VfxColorCurve",
        "VfxEventHandler",
        "VfxStats",
        "VfxWorldBudget",
    ] {
        let entry = v["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap();
        assert!(
            entry["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| !f["default"].is_null()),
            "{name}: sample did not parse"
        );
    }
}

#[test]
fn modular_vfx_reference_keeps_legacy_types_distinct_and_explains_wire_values() {
    let docs = generate();
    let value: serde_json::Value = serde_json::from_str(&docs.json).unwrap();
    let data = value["data"].as_array().unwrap();
    let entry = |name: &str| data.iter().find(|d| d["name"] == name).unwrap();
    let field = |name: &str, member: &str| {
        entry(name)["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == member)
            .unwrap()
    };
    for (_, alias) in VFX_ALIASES {
        assert!(
            !entry(alias)["fields"].as_array().unwrap().is_empty(),
            "{alias} has no source members"
        );
    }
    assert_eq!(
        field("EntitySpec", "vfx")["rust_type"],
        "Option<VfxSystemSpec>"
    );
    assert_eq!(
        field("VfxSystemSpec", "emitters")["rust_type"],
        "Vec<VfxEmitterSpec>"
    );
    assert_eq!(
        field("VfxSystemSpec", "parameters")["rust_type"],
        "BTreeMap<String, VfxParameterValue>"
    );
    assert_eq!(field("VfxEmitterSpec", "target")["default"], "cpu");
    assert_eq!(
        field("VfxEmitterSpec", "render")["default"]["kind"],
        "sprite"
    );
    assert_eq!(
        field("VfxParameterValue", "vector")["rust_type"],
        "value: [f32; 3]"
    );
    assert_eq!(
        field("VfxScalarValue", "Parameter")["rust_type"],
        "VfxScalarBinding"
    );
    assert!(field("VfxScalarValue", "Constant")["doc"]
        .as_str()
        .unwrap()
        .contains("without a variant tag"));
    assert_eq!(field("EmitterSpec", "rate")["rust_type"], "f32");
    assert!(docs.typescript.contains("class Vfx"));
    assert!(docs.typescript.contains("vfx: Vfx"));
}

#[test]
fn native_capabilities_and_config_are_in_public_reference() {
    let docs = generate();
    let metadata: serde_json::Value = serde_json::from_str(&docs.json).unwrap();
    let arguments = metadata["data"].as_array().unwrap().iter()
        .find(|spec| spec["name"] == "Printf32Argument").unwrap();
    for (name, ty) in [("Word", "u32"), ("Bytes", "&'a [u8]")] {
        let variant = arguments["fields"].as_array().unwrap().iter()
            .find(|field| field["name"] == name).unwrap();
        assert_eq!(variant["rust_type"], ty);
    }
    assert!(!docs.typescript.contains("class Printf32"));
    let requests = metadata["data"].as_array().unwrap().iter()
        .find(|spec| spec["name"] == "AudioRequest").unwrap();
    let stereo = requests["fields"].as_array().unwrap().iter()
        .find(|variant| variant["name"] == "SetStereoGain").unwrap();
    assert_eq!(stereo["rust_type"], "channel: u32, gains: [f32; 2], fade_ms: f32");
    assert!(!docs.typescript.contains("class AudioRequest"));
    let restore_status = metadata["data"].as_array().unwrap().iter()
        .find(|spec| spec["name"] == "OriginalRestoreStatus").unwrap();
    assert_eq!(restore_status["fields"].as_array().unwrap().iter()
        .find(|variant| variant["name"] == "Failed").unwrap()["rust_type"], "Error");
    assert!(!docs.typescript.contains("class OriginalRestore"));
    let seek = metadata["data"].as_array().unwrap().iter()
        .find(|spec| spec["name"] == "SourceSeekState").unwrap();
    assert_eq!(seek["fields"].as_array().unwrap().iter()
        .find(|variant| variant["name"] == "Failed").unwrap()["rust_type"], "String");
    let receipt=metadata["data"].as_array().unwrap().iter()
        .find(|spec|spec["name"]=="SourceSeekReceipt").unwrap();
    assert!(receipt["fields"].as_array().unwrap().is_empty(),"opaque Rust handle has no public payload");
    let metrics=metadata["data"].as_array().unwrap().iter()
        .find(|spec|spec["name"]=="FontMetrics").unwrap();
    assert_eq!(metrics["fields"].as_array().unwrap().len(),3);
    assert!(!docs.typescript.contains("class SourceSeekReceipt"));
    let seed_state=metadata["data"].as_array().unwrap().iter().find(|spec|spec["name"]=="SessionSeedState").unwrap();
    assert_eq!(seed_state["fields"].as_array().unwrap().iter().find(|field|field["name"]=="Ready").unwrap()["rust_type"],"SessionSeedMaterial");
    let blend=metadata["data"].as_array().unwrap().iter().find(|spec|spec["name"]=="RgbaBlendState").unwrap();
    assert_eq!(blend["fields"].as_array().unwrap().len(),11);
    let math=metadata["data"].as_array().unwrap().iter().find(|spec|spec["name"]=="ImageCompositeMath").unwrap();
    assert_eq!(math["fields"].as_array().unwrap().iter().find(|field|field["name"]=="Normalized").unwrap()["rust_type"],"crate::image_blend::RgbaBlendState");
    let specs=metadata["data"].as_array().unwrap();
    for (name,fields) in [("AdaptiveStepClock",8),("GlyphRasterOptions",10),("StyledGlyphImageSpec",2),
        ("GlyphImageCell",2),("GlyphImageBatchSpec",4),("FontFaceStyle",2)] {
        let spec=specs.iter().find(|spec|spec["name"]==name).unwrap();
        assert_eq!(spec["fields"].as_array().unwrap().len(),fields,"{name} actual declared fields");
    }
    let batch=specs.iter().find(|spec|spec["name"]=="GlyphImageBatchState").unwrap();
    for (variant,payload) in [("Ready","Arc<dyn GlyphImageBatchResource>"),("Failed","crate::Error")] {
        assert_eq!(batch["fields"].as_array().unwrap().iter().find(|field|field["name"]==variant).unwrap()["rust_type"],payload);
    }
    assert!(!docs.typescript.contains("class SessionSeed"));
    assert!(!docs.typescript.contains("class RgbaBlend"));
    for name in ["ChannelReplacementJob", "PreparedChannelReplacement", "ChannelReplacementCommit"] {
        let spec=metadata["data"].as_array().unwrap().iter().find(|spec|spec["name"]==name).unwrap();
        assert!(spec["fields"].as_array().unwrap().is_empty(), "{name} must stay opaque");
        assert!(!docs.typescript.contains(&format!("class {name}")));
    }
    for name in ["AudioReplacementState", "GlyphBoundsProgress"] {
        let spec=metadata["data"].as_array().unwrap().iter().find(|spec|spec["name"]==name).unwrap();
        assert_eq!(spec["fields"].as_array().unwrap().iter().find(|field|field["name"]=="Failed").unwrap()["rust_type"], if name=="AudioReplacementState" {"Error"} else {"crate::Error"});
    }

    for term in [
        "Canvases",
        "Media",
        "glyph_run",
        "GlyphReveal",
        "ordered_dither",
        "set_title",
        "set_cursor_visible",
        "text_field",
        "insert_text",
        "backspace",
        "focus",
        "font_alias",
        "start_scene",
    ] {
        assert!(docs.markdown.contains(term), "public API missing {term}");
    }
    for op in variants::<canvas::CanvasCommand>() {
        assert!(
            COMMAND_API
                .iter()
                .any(|(system, command, _)| *system == "canvas" && *command == op),
            "canvas command missing: {op}"
        );
    }
    let config = api_doc::parse_rust_items(&read("crates/crysirror-reallive/src/adapter.rs"))
        .into_iter()
        .find(|i| i.name == "Config")
        .expect("RealLive Config declaration");
    assert_eq!(
        config
            .members
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>(),
        [
            "root",
            "font_alias",
            "encoding",
            "start_scene",
            "optical_disc_check"
        ]
    );
}

#[test]
fn documented_text_input_methods_mutate_engine_owned_state_without_native_vm() {
    use crysirror_engine::{App, Value};
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&json!({
            "schema":2,"name":"ui-api","content_revision":"1","canvas":[64,64],"assets":"assets",
            "clients":[{"name":"main","adapter":"crysirror-script-v1","game":"test"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let mut app = App::new(
        crysirror_runtime::Runtime::load(
            &root.path().join("project.json"),
            &root.path().join("state"),
        )
        .unwrap(),
        "main",
    )
    .unwrap();
    app.init().unwrap();
    app.start().unwrap();
    let ui = app.context().singleton("Ui").unwrap();
    let mut call = |name: &str, args: serde_json::Value| {
        let args = args
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .map(Value::from_json)
            .collect::<Vec<_>>();
        app.context().call(ui, name, &args)
    };
    call(
        "put",
        json!([{"id":7,"rect":[0,0,60,20],"kind":"text_field","font":"default","max_length":2}]),
    )
    .unwrap();
    call("focusTextField", json!([7])).unwrap();
    call("insertText", json!(["あ😀x"])).unwrap();
    assert!(call("insertText", json!(["\n"])).is_err());
    call("backspace", json!([7])).unwrap();
    call("insertText", json!(["界"])).unwrap();
    call("setTitle", json!(["engine UI"])).unwrap();
    call("setCursorVisible", json!([false])).unwrap();
    let frozen = call("snapshotLayers", json!([7])).unwrap().to_json();
    assert!(frozen
        .as_array()
        .unwrap()
        .iter()
        .any(|layer| layer["paint"]["text"] == "あ界"));
    assert!(call("snapshotLayers", json!([999])).is_err());
    let ui = &app.runtime().unwrap().host.engine.ui;
    let owner = ui.focus.unwrap().owner;
    assert_eq!(ui.get(owner, 7).unwrap().text, "あ界");
    assert_eq!(ui.title, Some((owner, "engine UI".into())));
    assert_eq!(ui.cursor, Some((owner, false)));
}

#[test]
fn audio_transport_keeps_existing_three_argument_typescript_calls_compatible() {
    let ts = generate().typescript;
    assert!(ts.contains("scheduleVoiceResume(handle: Record<string, any>, delay_ms: number, fade_ms: number): void;"));
    assert!(ts.contains("scheduleVoiceResumeWithOptions(handle: Record<string, any>, delay_ms: number, fade_ms: number, options: Record<string, any>): void;"));
}

#[test]
fn documented_subtree_effect_is_engine_owned_without_a_native_vm() {
    use crysirror_engine::{App, Value};
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(root.path().join("project.json"),serde_json::to_vec(&json!({"schema":2,"name":"subtree-api","content_revision":"1","assets":"assets","canvas":[64,64],"clients":[{"name":"main","adapter":"crysirror-script-v1","game":"test"}]})).unwrap()).unwrap();
    let rt = crysirror_runtime::Runtime::load(
        &root.path().join("project.json"),
        &root.path().join("state"),
    )
    .unwrap();
    let mut app = App::new(rt, "main").unwrap();
    app.init().unwrap();
    app.start().unwrap();
    let cx = app.context();
    let layers = cx.singleton("Layers").unwrap();
    for (id, color) in [(1, [255, 0, 0, 255]), (2, [0, 0, 255, 255])] {
        cx.call(
            layers,
            "put",
            &[Value::from_json(
                json!({"id":id,"rect":[0,0,32,32],"paint":{"kind":"solid","color":color}}),
            )],
        )
        .unwrap();
    }
    let args = [
        Value::Int(1),
        Value::Int(2),
        Value::Int(1000),
        Value::from_json(json!({"kind":"blur","before":[2,1],"after":[0,2]})),
    ];
    cx.call(layers, "beginCrossfadeEffect", &args).unwrap();
    let status = cx
        .call(layers, "crossfadeStatus", &[Value::Int(1)])
        .unwrap()
        .to_json();
    assert_eq!(status["effect"]["kind"], "blur");
    assert_eq!(status["effect"]["before"], json!([2, 1]));
    assert_eq!(status["duration_ms"], 1000);
    cx.call(layers, "endCrossfade", &[Value::Int(1)]).unwrap();
    assert!(cx
        .call(layers, "crossfadeStatus", &[Value::Int(1)])
        .unwrap()
        .to_json()
        .is_null());
    let invalid = [
        Value::Int(1),
        Value::Int(2),
        Value::Int(1000),
        Value::from_json(json!({"kind":"blur","before":[129,1],"after":[0,2]})),
    ];
    assert!(cx.call(layers, "beginCrossfadeEffect", &invalid).is_err());
    assert!(cx
        .call(layers, "crossfadeStatus", &[Value::Int(1)])
        .unwrap()
        .to_json()
        .is_null());
}
