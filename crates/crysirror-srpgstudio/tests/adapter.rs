//! Port tests: the registry link, config validation, the dormant factory and the
//! documents this leaf requires. No game data is read and no copy is written.
use crysirror_core::state::ClientId;
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory, register};
use serde_json::{Value, json};

fn spec(config: Value) -> ClientSpec {
    serde_json::from_value(json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": config,
    }))
    .expect("client spec")
}

#[test]
fn srpg_factory_registers_srpgstudio_engine() -> anyhow::Result<()> {
    let mut registry = AdapterRegistry::default();
    register(&mut registry)?;
    assert!(
        registry.names().contains(&ENGINE_ID),
        "the registry links {ENGINE_ID}: {:?}",
        registry.names()
    );
    let duplicate = register(&mut registry).expect_err("a second registration");
    assert!(
        duplicate.to_string().contains("duplicate"),
        "a duplicate registration is refused: {duplicate}"
    );

    let spec = spec(json!({"game_dir": "/nonexistent/srpg-studio", "screen": [640, 480]}));
    let vm = Factory.create(ClientId(3), &spec)?;
    assert_eq!(vm.engine_id(), ENGINE_ID);

    // A data-VM program is not this engine's shape: the game's own JavaScript is.
    let mut with_program = spec.clone();
    with_program.program = vec![serde_json::from_value(json!({"op": "halt"}))
        .unwrap_or_else(|_| panic!("the first action of the data VM"))];
    let refused = Factory
        .create(ClientId(3), &with_program)
        .err()
        .ok_or_else(|| anyhow::anyhow!("a program must be refused"))?;
    assert!(
        format!("{refused:#}").contains("program"),
        "the refusal names the program: {refused:#}"
    );
    Ok(())
}

#[test]
fn srpg_invalid_config_is_rejected() {
    for (config, wanted) in [
        (json!({"screen": [640, 480]}), "game_dir"),
        (json!({"game_dir": "relative/copy", "screen": [640, 480]}), "absolute"),
        (json!({"game_dir": "/copy", "screen": [0, 480]}), "game area"),
        (
            json!({"game_dir": "/copy", "language": "日本語", "screen": [640, 480]}),
            "language",
        ),
        (
            json!({"game_dir": "/copy", "screen": [640, 480], "extra": 1}),
            "extra",
        ),
    ] {
        let error = Factory
            .create(ClientId(1), &spec(config))
            .err()
            .expect("an invalid config is refused");
        let text = format!("{error:#}");
        assert!(text.contains(wanted), "expected {wanted:?} in {text}");
    }
}

#[test]
fn srpg_factory_create_is_repeatable() -> anyhow::Result<()> {
    // The directory does not exist: `create` opens nothing, so a dormant session
    // is built twice from one spec and both report their own state.
    let spec = spec(json!({"game_dir": "/nonexistent/srpg-studio", "screen": [640, 480]}));
    let first = Factory.create(ClientId(1), &spec)?;
    let second = Factory.create(ClientId(1), &spec)?;
    assert_eq!(first.engine_id(), second.engine_id());
    assert!(
        first.preparation_pending() && second.preparation_pending(),
        "both sessions are dormant until a container is opened"
    );
    let report: Value = serde_json::from_slice(&second.diagnostics())?;
    assert_eq!(report["engine"], ENGINE_ID);
    assert_eq!(report["phase"], "closed");
    assert!(
        report.get("parked").is_none(),
        "the obsolete parked field is gone: {report}"
    );
    // 06.10 replaced the parked/idle stop with the frame driver; a dormant
    // session has no event machine, so its event state is the finished one.
    assert_eq!(report["event_done"], true);
    assert_eq!(report["root_members"], 98);
    let first: Value = serde_json::from_slice(&first.diagnostics())?;
    assert_eq!(first["client"], 1);

    // An original save is not this port's format yet, so both directions refuse.
    let mut vm = Factory.create(ClientId(1), &spec)?;
    assert_eq!(
        vm.export_original_save().err().map(|error| error.to_string()),
        Some("unsupported: SRPG Studio save%02d.sav".to_string())
    );
    assert_eq!(
        vm.import_original_save(&[0; 4])
            .err()
            .map(|error| error.to_string()),
        Some("unsupported: SRPG Studio save%02d.sav".to_string())
    );
    Ok(())
}

#[test]
fn srpg_readme_records_adopt_mode_and_profile() {
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
        .expect("the crate README");
    for wanted in [
        "adopt",
        "## Mode and entry point",
        "srpg-exe-1.316",
        "srpg-dts-v1",
        "srpg-rts-v10",
        "srpg-sdat-v0",
        "srpg-script-store-v1",
        "srpg-js-host",
        "## Mounts",
        "## Writable namespace",
        "## Encoding",
        "## Remaining limits",
        "## Platform matrix",
    ] {
        assert!(readme.contains(wanted), "the README records {wanted:?}");
    }
    for state in [
        "not connected",
        "source implemented",
        "release compiled",
        "behaviour observed",
    ] {
        assert!(
            readme.contains(state),
            "the platform matrix distinguishes {state:?}"
        );
    }
}

