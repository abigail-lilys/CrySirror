// SPDX-License-Identifier: MIT
//! Adapter contracts: host registration, configuration refusal, factory
//! independence and the document contract of the crate README.
//!
//! Every fixture is synthetic and no game byte is read: the session tests stop
//! at the configuration gate, and the first step is driven against a host that
//! holds no assets, so the machine's own boot failure is the only thing that
//! runs.

use crysirror_bishop::adapter::{Config, Factory, ENGINE_ID, SNAPSHOT_SCHEMA, register};
use crysirror_bishop::vm::{BOOT_ARCHIVE, CANVAS, DIALECT, SCRIPT_PACK};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_runtime::model::{Action, ClientSpec};
use crysirror_runtime::runtime::{AdapterRegistry, VmFactory};
use serde_json::json;
use std::path::PathBuf;

const CLIENT: ClientId = ClientId(11);
const NOW: u64 = 5_000;

fn config() -> Config {
    Config {
        archives: vec![BOOT_ARCHIVE.to_owned(), SCRIPT_PACK.to_owned()],
        canvas: CANVAS,
    }
}

fn spec() -> ClientSpec {
    ClientSpec {
        name: "game".to_owned(),
        adapter: ENGINE_ID.to_owned(),
        game: "local-installed".to_owned(),
        asset_prefix: String::new(),
        config: json!({"archives": [BOOT_ARCHIVE, SCRIPT_PACK], "canvas": CANVAS}),
        program: Vec::new(),
        systems: None,
    }
}

/// A host with no assets: every read is `NotFound`, every write `ReadOnly`.
struct NoAssets;

impl FileSystem for NoAssets {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }

    fn write_atomic(
        &mut self,
        _: ClientId,
        _: &VfsPath,
        _: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for NoAssets {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        NOW
    }
}

fn crate_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// The host registration, the factory gate and the refusal of a data-VM
/// program. This is the consumer path `crysirror-launch` takes.
#[test]
fn bishop_factory_registers_bishop_engine() {
    let mut registry = AdapterRegistry::default();
    assert!(
        !registry.names().contains(&ENGINE_ID),
        "the registry starts without a Bishop factory"
    );

    register(&mut registry).expect("registering Bishop");
    assert!(
        registry.names().contains(&ENGINE_ID),
        "the registry holds {:?}",
        registry.names()
    );

    // One process runs one factory per engine: a second registration is a
    // configuration error, not a silent replacement.
    assert!(
        register(&mut registry).is_err(),
        "a duplicate Bishop registration must be refused"
    );
    assert_eq!(
        registry
            .names()
            .iter()
            .filter(|name| **name == ENGINE_ID)
            .count(),
        1,
        "the engine is registered exactly once"
    );

    let vm = Factory.create(CLIENT, &spec()).expect("a valid spec creates a session");
    assert_eq!(vm.engine_id(), ENGINE_ID);
    assert_eq!(vm.snapshot_schema(), SNAPSHOT_SCHEMA);
    // The session is built on the shared Lua VM in the profile's dialect, not
    // on a private interpreter.
    let config: Config = serde_json::from_value(spec().config).expect("the config round-trips");
    let session = crysirror_bishop::adapter::BishopVm::new(CLIENT, config).expect("a session");
    assert_eq!(session.machine().dialect(), DIALECT);

    // Bishop runs its native BSXScript flow; data-VM actions have no interpreter
    // here and are refused before a session exists.
    let mut program = spec();
    program.program = vec![Action::Sprite {
        id: 0,
        asset: "a.png".to_owned(),
        rect: [0, 0, 1, 1],
        z: 0,
        tint: [255, 255, 255, 255],
    }];
    assert!(
        Factory.create(CLIENT, &program).is_err(),
        "Bishop does not execute data-VM actions"
    );
}

/// Every configuration the machine cannot run fails before a session exists.
#[test]
fn bishop_invalid_config_is_rejected() {
    let message = |config: Config| {
        format!(
            "{:#}",
            config.validate().expect_err("the configuration must be refused")
        )
    };

    assert!(
        message(Config {
            archives: Vec::new(),
            canvas: CANVAS,
        })
        .contains("empty"),
        "an empty archive list is refused"
    );
    Config {
        archives: vec!["data/bgm.bsa".to_owned()],
        canvas: CANVAS,
    }
    .validate()
    .expect("programs without Lua list no boot volume");
    assert!(
        message(Config {
            archives: vec!["../embed.bsa".to_owned()],
            canvas: CANVAS,
        })
        .contains("parent traversal"),
        "a path that leaves the asset root is refused"
    );
    assert!(
        message(Config {
            archives: vec!["./data/embed.bsa".to_owned()],
            canvas: CANVAS,
        })
        .contains("not canonical"),
        "a non-canonical archive path is refused"
    );
    assert!(
        message(Config {
            archives: vec![BOOT_ARCHIVE.to_owned()],
            canvas: [0, 768],
        })
        .contains("out of range"),
        "an empty canvas is refused"
    );

    // The factory surfaces the same refusals: no session is built from an
    // invalid spec, and an unknown key is not ignored.
    let mut empty = spec();
    empty.config = json!({"archives": [], "canvas": CANVAS});
    assert!(Factory.create(CLIENT, &empty).is_err());
    let mut extra = spec();
    extra.config = json!({"archives": [BOOT_ARCHIVE], "canvas": CANVAS, "boot": "boot.lua"});
    assert!(
        Factory.create(CLIENT, &extra).is_err(),
        "an unknown configuration key is refused"
    );
    let mut missing = spec();
    missing.config = json!({"archives": [BOOT_ARCHIVE]});
    assert!(Factory.create(CLIENT, &missing).is_err(), "canvas is required");

    assert!(config().validate().is_ok(), "the sample configuration runs");
}

/// Two creations from one spec are two independent sessions, and a failure in
/// one does not reach the other.
#[test]
fn bishop_factory_create_is_repeatable() {
    let spec = spec();
    let first = Factory.create(CLIENT, &spec).expect("the first session");
    let second = Factory.create(CLIENT, &spec).expect("the second session");
    assert_eq!(first.engine_id(), ENGINE_ID);
    assert_eq!(second.engine_id(), ENGINE_ID);
    assert_eq!(
        first.diagnostics(),
        second.diagnostics(),
        "the same spec boots the same state"
    );

    // Drive one session against a host without assets: it fails by name at its
    // own boot, and only its own diagnostics carry the failure.
    let mut first = first;
    let second = second;
    let mut host = NoAssets;
    let error = first
        .step(&mut host, InputFrame::default(), 1024)
        .expect_err("a host without data cannot boot the volume");
    let text = format!("{error:?}");
    assert!(
        text.contains("data/embed.bsa"),
        "the boot failure names the volume: {text}"
    );
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&first.diagnostics()).expect("diagnostics are JSON");
    assert!(
        diagnostics["error"].is_string(),
        "the failing session records its error"
    );
    let other: serde_json::Value =
        serde_json::from_slice(&second.diagnostics()).expect("diagnostics are JSON");
    assert!(
        other["error"].is_null(),
        "the second session is untouched: {other}"
    );

    // The snapshot contract is refused by name rather than faked.
    let unsupported = format!(
        "{:?}",
        second.snapshot().expect_err("no snapshot is produced")
    );
    assert!(unsupported.contains("snapshot"), "{unsupported}");
}

/// The platform matrix is four-state per cell, and no platform is dropped.
#[test]
fn bishop_platform_matrix_uses_four_states() {
    const STATES: [&str; 4] = [
        "not connected",
        "source implemented",
        "release compiled",
        "behavior observed",
    ];
    let readme = crate_file("README.md");
    let matrix = readme
        .split("## Platform matrix")
        .nth(1)
        .expect("README.md has a platform matrix");

    for state in STATES {
        assert!(
            matrix.contains(state),
            "the platform matrix never uses the state {state}"
        );
    }
    for target in [
        "Desktop (macOS",
        "Desktop (Windows",
        "Desktop (Linux",
        "PS Vita",
        "Switch",
        "Headless replay",
    ] {
        assert!(
            matrix.contains(target),
            "the platform matrix has no {target} row"
        );
    }
    // Every cell of the matrix table names one of the four states: no blank
    // cell, no free-text evidence class.
    let mut cells = 0usize;
    for line in matrix.lines() {
        let Some(row) = line.strip_prefix("| ") else {
            continue;
        };
        if row.starts_with("---") || row.starts_with("Target") {
            continue;
        }
        for cell in row.split('|').skip(1) {
            let cell = cell.trim();
            if cell.is_empty() {
                continue;
            }
            cells += 1;
            assert!(
                STATES.iter().any(|state| cell.contains(state)),
                "the platform matrix cell `{cell}` is not one of the four states"
            );
        }
    }
    assert!(cells >= 18, "only {cells} matrix cells were checked");
}

/// The README states the mode, the profiles, the entry, the mounts, the
/// writable namespace, the encoding policy, the matrix and the open gaps.
#[test]
fn bishop_readme_records_adopt_mode_and_profile() {
    let readme = crate_file("README.md");
    for required in [
        "Mode: `adopt`",
        "## Entry",
        "## Mounts",
        "## Writable namespace",
        "## Encoding policy",
        "## Limits and remaining gaps",
        "## Platform matrix",
        "bishop-bsa-v3",
        "bishop-bsa-v1",
        "bishop-bsx-3.3",
        "bishop-packed",
        "data/embed.bsa",
        "bsxx.dat",
    ] {
        assert!(
            readme.contains(required),
            "README.md does not mention {required}"
        );
    }
    // The mode is a capability claim: the README must say which side owns the
    // decoders and the clock.
    for service in ["crysirror-lua", "crysirror_resource", "crysirror-image"] {
        assert!(
            readme.contains(service),
            "README.md names no shared service {service}"
        );
    }
    assert!(
        readme
            .to_lowercase()
            .contains("no pixel or pcm decoder exists in this crate"),
        "README.md states that the crate owns no decoder"
    );
    // The retail stall is stated, not implied.
    assert!(
        readme.contains("LoadExScript"),
        "README.md names the boot stall"
    );
    assert!(
        readme.contains("未观察") || readme.contains("not observed"),
        "README.md separates what was not observed"
    );
}
