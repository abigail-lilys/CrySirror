//! Adapter registration and the syscall inventory contract.
//!
//! The fixture scripts are synthesized here; the inventory half reads
//! `docs/native-api/aoi.md`, so the table and the code cannot drift apart.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crysirror_aoi::RecordingHost;
use crysirror_aoi::adapter::Config;
use crysirror_aoi::archive::Script;
use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC};
use crysirror_aoi::native::{OfficeKey, SaveMode, TitlePhase};
use crysirror_aoi::save::{
    GROUND_BLOCK_LEN, RED_MAGIC, RecordContainer, RedSave, SLOT_XOR_KEY, SessionSave, SlotContainer,
    write_slot,
};
use crysirror_aoi::syscalls::{INVENTORY, Status};
use crysirror_aoi::ui::{Ground, MenuAction};
use crysirror_aoi::vm::Machine;
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    ClientStorage, FileSystem, FontLibrary, HostServices, InputFrame, LogReceipt,
    SIMPLE_TEXT_LAYOUT, buttons,
};
use crysirror_core::state::{ClientId, Command, Limits, SceneState, Sprite, Visual};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::AdapterRegistry;

const CLIENT: ClientId = ClientId(1);
const NO_INPUT: InputFrame = InputFrame {
    buttons_down: 0,
    buttons_pressed: 0,
    pointer_x: 0,
    pointer_y: 0,
};

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn script_body(code: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SCRIPT_MAGIC);
    put_u32(&mut out, code.len() as u32);
    put_u32(&mut out, strings.len() as u32);
    out.extend_from_slice(code);
    for text in strings {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    out
}

fn synthetic(code: &[u8], strings: &[&str]) -> Script {
    Script::parse("synthetic", &script_body(code, strings)).expect("parse the synthetic script")
}

/// Minimal uncompressed IPH: `RIFF` + `IPH\0` magic, the `bmp ` subtype marker
/// at `0x38`, width/height at `0x40`, 16-bit Bgr555 rows from `0x58`.
fn iph_body(width: u16, height: u16, pixels: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; 0x58];
    out[..4].copy_from_slice(b"RIFF");
    out[8..12].copy_from_slice(b"IPH\0");
    out[0x38..0x3c].copy_from_slice(b"bmp ");
    out[0x40..0x42].copy_from_slice(&width.to_le_bytes());
    out[0x42..0x44].copy_from_slice(&height.to_le_bytes());
    out[0x50..0x52].copy_from_slice(&16u16.to_le_bytes());
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

/// Every submitted sprite that names one of the `Title` task's entries.
fn title_sprites(commands: &[Command]) -> Vec<&Sprite> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite)
                    if crysirror_aoi::native::TITLE_ENTRIES.contains(&published_entry(sprite)) =>
                {
                    Some(sprite)
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Entry half of a published asset path (`__aoi/<stem>/<entry>`).
fn published_entry(sprite: &Sprite) -> &str {
    let relative = sprite.asset.relative();
    relative
        .rsplit_once('/')
        .map_or(relative, |(_, entry)| entry)
}

/// Fold every recorded command into the host's scene model.
///
/// `RecordingHost` only records; `SceneState::apply_batch` is what a host does
/// with the batch. The fold therefore answers "what is drawn now", not "what
/// was published at some point" — a `RemoveVisual` drops its id.
fn scene_of(host: &RecordingHost) -> SceneState {
    let mut scene = SceneState::default();
    scene
        .apply_batch(CLIENT, host.commands(), Limits::default())
        .expect("the recorded commands apply to the scene model");
    scene
}

/// Sprite asset paths the scene draws, in draw order.
fn scene_entries(scene: &SceneState) -> Vec<String> {
    scene
        .draw_order()
        .iter()
        .filter_map(|(_, node)| match &node.visual {
            Visual::Sprite(sprite) => Some(sprite.asset.relative().to_string()),
            _ => None,
        })
        .collect()
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crysirror-aoi-adapter-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

/// One BOX8 container holding one `AOIEV8` entry (body XOR-`0x5F`).
fn box_container(entry: &str, code: &[u8], strings: &[&str]) -> Vec<u8> {
    let mut script = script_body(code, strings)
        .iter()
        .map(|byte| byte ^ BOX8_XOR_KEY)
        .collect::<Vec<u8>>();
    let mut container = Vec::new();
    container.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut container, 1);
    container.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..entry.len()].copy_from_slice(entry.as_bytes());
    container.extend_from_slice(&name);
    put_u32(&mut container, 40);
    put_u32(&mut container, script.len() as u32);
    container.append(&mut script);
    container
}

/// A mounted game directory holding `t.box/t0.txt` with the given code, plus
/// every extra top-level entry the test needs.
fn game_dir_with(tag: &str, code: &[u8], strings: &[&str], extra: &[(&str, &[u8])]) -> PathBuf {
    let dir = fixture_dir(tag);
    let container = box_container("t0.txt", code, strings);
    let mut entries: Vec<(&str, &[u8])> = vec![("t.box", &container)];
    entries.extend_from_slice(extra);
    fs::write(dir.join("test.vfs"), vfs_bytes(&entries)).expect("write the fixture archive");
    dir
}

/// A VFS (`VF`, version `0x0101`, stride 32) holding the given entries.
fn vfs_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let data = 16 + 32 * entries.len();
    let mut vfs = Vec::new();
    vfs.extend_from_slice(b"VF");
    vfs.extend_from_slice(&0x0101u16.to_le_bytes());
    vfs.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    vfs.extend_from_slice(&32u16.to_le_bytes());
    put_u32(&mut vfs, data as u32);
    put_u32(&mut vfs, 0);
    let mut offset = data;
    for (name, body) in entries {
        assert!(name.len() < 19, "the 19-byte VFS row holds {name}");
        let mut row = [0u8; 19];
        row[..name.len()].copy_from_slice(name.as_bytes());
        vfs.extend_from_slice(&row);
        put_u32(&mut vfs, offset as u32);
        put_u32(&mut vfs, body.len() as u32);
        put_u32(&mut vfs, body.len() as u32);
        vfs.push(0);
        offset += body.len();
    }
    assert_eq!(vfs.len(), data, "the row table fills the header gap");
    for (_, body) in entries {
        vfs.extend_from_slice(body);
    }
    let len = vfs.len() as u32;
    vfs[12..16].copy_from_slice(&len.to_le_bytes());
    vfs
}

/// A mounted game directory holding `t.box/t0.txt` with the given code.
fn game_dir(tag: &str, code: &[u8], strings: &[&str]) -> PathBuf {
    game_dir_with(tag, code, strings, &[])
}

#[test]
fn test_register_adds_aoi_factory_to_registry() {
    let mut registry = AdapterRegistry::default();
    let before = registry.names().len();
    crysirror_aoi::adapter::register(&mut registry).expect("register the aoi factory");
    let names = registry.names();
    assert!(
        names.contains(&"aoi"),
        "the registry holds {names:?} but no aoi factory"
    );
    assert_eq!(names.len(), before + 1, "exactly one factory was added");
    let error = registry
        .register("aoi", std::sync::Arc::new(DuplicateFactory))
        .expect_err("a second factory under the same id is rejected");
    assert!(format!("{error}").contains("duplicate"), "{error}");
}

/// A factory that must never be used: it only proves the duplicate guard fires.
struct DuplicateFactory;

impl crysirror_runtime::runtime::VmFactory for DuplicateFactory {
    fn create(
        &self,
        _client: ClientId,
        _spec: &crysirror_runtime::model::ClientSpec,
    ) -> anyhow::Result<Box<dyn crysirror_core::vm::VmAdapter>> {
        anyhow::bail!("duplicate factory must not be constructed")
    }
}

/// `0xe1` is `_CTaskMoviePlay@16`. A movie that resolves nowhere fails by
/// name and the script stays on the instruction: the opcode never pretends the
/// cutscene ended. `crates/crysirror-aoi/tests/movie.rs` covers the playback,
/// skip and decoder-failure paths.
#[test]
fn test_movie_with_no_asset_fails_by_name_and_does_not_advance() {
    // `0xe1 <string 0>` over a mount that carries no movie file.
    let code = [0xe1u8, 0x04, 0x00, 0x00];
    let dir = game_dir("movie-missing", &code, &["dragon.avi"]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    config.validate().expect("the fixture config is valid");
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 2)
        .expect_err("a missing movie must not advance the script");

    let text = format!("{error}");
    assert!(text.contains("movie 'dragon.avi'"), "{text}");
    assert!(text.contains("dragon.ogv"), "{text}");
    assert!(text.contains("transcode_aoi_iv50_movies"), "{text}");
    assert_eq!(vm.machine().unit(), 0, "0xe1 did not advance");
    assert_eq!(vm.machine().pc(), 4, "only the operand bytes were read");
    assert!(vm.machine().movie().is_none(), "no movie task was left behind");
    assert!(host.commands().is_empty(), "no cutscene node was published");
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&vm.diagnostics()).expect("diagnostics are JSON");
    assert_eq!(
        diagnostics["movie"],
        serde_json::Value::Null,
        "no movie task is running"
    );
    assert!(
        vm.last_error().is_some_and(|text| text.contains("dragon.avi")),
        "the failure is retained for diagnostics"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The generic invariant keeps a carrier: an opcode the profile's byte map
/// leaves undefined still fails visibly instead of being skipped.
#[test]
fn test_undefined_opcode_fails_by_name() {
    // `0x08` has no handler and no operand layout in this profile, so
    // `record_layout` bails before reading any operand byte.
    let code = [0x08u8];
    let dir = game_dir("undefined-opcode", &code, &[]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    config.validate().expect("the fixture config is valid");
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 8)
        .expect_err("an opcode outside the table must not advance");
    fs::remove_dir_all(&dir).ok();
    match error {
        crysirror_core::Error::Io(text) => {
            assert!(
                text.contains("opcode 0x08 at unit 0 (pc 0x0000) is not in this profile's \
                               instruction table"),
                "{text}"
            );
            assert!(text.contains("index 0x7 is undefined"), "{text}");
        }
        other => panic!("expected the named failure, got {other:?}"),
    }
    let recorded = vm.last_error().expect("the failure is retained for diagnostics");
    assert!(recorded.contains("0x405476"), "{recorded}");
}

#[test]
fn test_syscall_inventory_covers_all_profile_entries() {
    // The 47 opcodes the 352 retail scripts use (03.1 census histogram).
    const USED: [u8; 47] = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0a, 0x0b, 0x20, 0x21, 0x23, 0x24, 0x25, 0x26,
        0x27, 0x28, 0x30, 0x31, 0x32, 0x33, 0x38, 0x39, 0x40, 0x41, 0x42, 0x4a, 0x50, 0x52, 0x53,
        0x60, 0x61, 0x62, 0x66, 0x70, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x80, 0x81, 0xe0, 0xe1,
        0xe2, 0xe3,
    ];
    let doc = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/native-api/aoi.md"),
    )
    .expect("read docs/native-api/aoi.md");

    let mut seen: Vec<&str> = Vec::new();
    let mut counts = [0usize; 4];
    for call in INVENTORY {
        assert!(
            !seen.contains(&call.id),
            "duplicate inventory id {}",
            call.id
        );
        seen.push(call.id);
        assert!(!call.purpose.is_empty(), "{} has no purpose", call.id);
        assert!(!call.host.is_empty(), "{} has no host note", call.id);
        assert!(
            (0x401000..0x442000).contains(&call.at),
            "{} records {:#x}, which is not in Dragon.exe .text",
            call.id,
            call.at
        );
        counts[match call.status {
            Status::Handled => 0,
            Status::Recorded => 1,
            Status::Open => 2,
            Status::OriginalNoop => 3,
        }] += 1;
        // The document must state the same status for the same call.
        let row = format!("| `{}` |", call.id);
        let line = doc
            .lines()
            .find(|line| line.starts_with(&row))
            .unwrap_or_else(|| panic!("{} is missing from docs/native-api/aoi.md", call.id));
        assert!(
            line.contains(call.status.code()),
            "{} is {} in code but the document row is {line}",
            call.id,
            call.status.code()
        );
        for token in call.reached.split_whitespace() {
            if let Some(hex) = token.strip_prefix("0x") {
                let opcode = u8::from_str_radix(hex, 16).expect("opcode hex");
                assert!(
                    crysirror_aoi::vm::is_defined(opcode),
                    "{} claims opcode {opcode:#04x}, which the profile's byte map leaves undefined",
                    call.id
                );
            }
        }
    }
    assert_eq!(
        INVENTORY.len(),
        63,
        "the inventory holds {} of the 63 script-reachable AGS.dll exports",
        INVENTORY.len()
    );
    // The fail-by-name form has no carrier any more: `0xe1` plays through the
    // shared media service (and fails by name when its asset is missing or the
    // decoder reports `Failed`) and every other gap is captured. A call that
    // needs the refusal form adds itself here.
    assert_eq!(counts[2], 0, "{counts:?}");
    assert!(
        counts[0] > 0 && counts[1] > 0 && counts[3] > 0,
        "{counts:?}"
    );
    for opcode in USED {
        assert!(
            crysirror_aoi::vm::is_defined(opcode),
            "the used opcode {opcode:#04x} has no handler"
        );
    }
    eprintln!(
        "aoi syscalls: {} entries: Handled {} Recorded {} Open {} OriginalNoop {}",
        INVENTORY.len(),
        counts[0],
        counts[1],
        counts[2],
        counts[3]
    );
    // `0x07` is the only opcode that yields a wait, and its syscall is handled.
    let wait = INVENTORY
        .iter()
        .find(|call| call.id == "_CTaskWait")
        .expect("the wait syscall is in the inventory");
    assert_eq!(wait.status, Status::Handled);
    assert!(wait.reached.contains("0x07"));
    let _ = NO_INPUT;
}

/// The native title task draws through the shared decoder, not a script.
///
/// Gated on `AOI_CENSUS_GAME`: the retail copy is read, never copied.
#[test]
fn test_native_boot_reaches_title_task() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the native-boot replay");
            return;
        }
    };
    let mount =
        crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the retail copy");
    let script = crysirror_aoi::native::game_start(&mount).expect("the GameStart script");
    assert!(
        script.label.contains(crysirror_aoi::native::BOOT_CONTAINER),
        "GameStart opens {} (0x422d72), found {}",
        crysirror_aoi::native::BOOT_CONTAINER,
        script.label
    );
    let mut host = RecordingHost::new();
    let frame = crysirror_aoi::native::boot_title(&mount, &mut host, CLIENT, 1)
        .expect("the title task draws an entry the copy carries");
    eprintln!(
        "aoi native: title drawn {} {}x{}",
        frame.entry, frame.width, frame.height
    );
    assert!(frame.width > 0 && frame.height > 0, "{frame:?}");
    assert!(
        matches!(host.commands().first(), Some(Command::PutVisual { .. })),
        "the presenter receives the title frame: {:?}",
        host.commands()
    );
    eprintln!(
        "aoi native: GameStart opened {}, {} title entries listed, drawn {}",
        script.label,
        crysirror_aoi::native::TITLE_ENTRIES.len(),
        frame.entry
    );
}

/// `0x409d51`: the `Title` task owns the session once the boot script halts.
///
/// The fixture's entry script is one `0x01` (advance only), so it runs off its
/// code section on the second instruction: exactly the halt a real boot ends
/// with. The title entry is a synthetic IPH, so the frame can only reach the
/// host if the shared decoder produced it. The next frame is the scroll
/// segment's first `PointAdjust(0, 10)`, which repaints the same scene id.
#[test]
fn aoi_session_reaches_title_frame_after_script_halt() {
    let code = [0x01u8];
    let title = iph_body(2, 3, &[0x7c00u16; 6]);
    let dir = game_dir_with("title", &code, &[], &[("tit_a00.iph", &title)]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let yielded = vm
        .step(&mut host, NO_INPUT, 8)
        .expect("the halting entry script hands over to the title task");
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "the session stays on the title, not {:?}",
        yielded
    );
    let drawn = title_sprites(host.commands());
    assert_eq!(drawn.len(), 1, "the title task draws once: {drawn:?}");
    assert_eq!(
        drawn[0].asset.relative(),
        "__aoi/test/tit_a00.iph",
        "the node carries the host mount point of the fixture's test.vfs"
    );
    assert_eq!(
        (drawn[0].bounds.width, drawn[0].bounds.height),
        (2, 3),
        "the bounds are the shared decoder's surface, not a guess: {:?}",
        drawn[0]
    );

    // The scroll segment repaints the *same* scene id with
    // `_AgsTerritoryPointAdjust(0, n*10)`: one territory node replaced with a
    // new offset, not a second title frame and not a session end.
    let yielded = vm
        .step(&mut host, NO_INPUT, 8)
        .expect("the first scroll frame");
    assert_eq!(yielded, VmYield::WaitForInput);
    assert_eq!(
        host.commands().len(),
        2,
        "the scroll repaints the territory: {:?}",
        host.commands()
    );
    match (&host.commands()[0], &host.commands()[1]) {
        (
            Command::PutVisual {
                id: first,
                node: before,
            },
            Command::PutVisual {
                id: second,
                node: after,
            },
        ) => {
            assert_eq!(first, second, "the scroll keeps one scene id");
            let (Visual::Sprite(before), Visual::Sprite(after)) = (&before.visual, &after.visual)
            else {
                panic!("the scroll node is a sprite");
            };
            assert_eq!(
                after.bounds.y, -10,
                "PointAdjust(0, n*10) moves the territory up 10 px per frame"
            );
            assert_eq!(
                (after.bounds.width, after.bounds.height),
                (2, 3),
                "the repaint carries the same decoded surface"
            );
            assert_eq!(
                (before.bounds.width, before.bounds.height),
                (2, 3),
                "the paint and the repaint agree on the surface"
            );
        }
        other => panic!("two PutVisual commands expected, got {other:?}"),
    }
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x409d74`: the `Title` task's images live in its literal pool
/// (`0x469b4`–`0x46b44`), not in a script string heap. A copy carrying none of
/// the 29 listed entries must fail by name instead of presenting no title.
#[test]
fn aoi_title_task_reports_missing_literal_entries() {
    // The same halting entry script the positive anchor uses; the fixture's VFS
    // simply carries no `tit_*` or `logoani.iph` entry.
    let code = [0x01u8];
    let dir = game_dir("title-missing", &code, &[]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 8)
        .expect_err("a copy with no literal-pool entry cannot draw a title");
    let text = format!("{error}");
    assert!(
        text.contains("tit_a00.iph"),
        "the failure names the first missing literal-pool entry: {text}"
    );
    assert!(
        text.contains(&format!(
            "none of its {} literal-pool entries",
            crysirror_aoi::native::TITLE_ENTRIES.len()
        )),
        "the failure reports the whole pool was searched: {text}"
    );
    assert!(
        host.commands().is_empty(),
        "a missing title is never presented as a drawn frame: {:?}",
        host.commands()
    );
    assert!(
        vm.last_error()
            .is_some_and(|recorded| recorded.contains("tit_a00.iph")),
        "the session keeps the named failure: {:?}",
        vm.last_error()
    );
    fs::remove_dir_all(&dir).ok();
}

/// Each scene node publishes the host mount point of the archive that owns its
/// entry: `__aoi/<stem>/<entry>`, the shape `crysirror-launch`'s `detect/aoi.rs`
/// mounts. Two archives, one entry each, so a bare name cannot resolve to the
/// right mount by accident. The `DrawCall` bookkeeping keeps the bare name.
#[test]
fn aoi_asset_paths_carry_the_host_mount_prefix() {
    let dir = fixture_dir("mount-prefix");
    let image_a = iph_body(2, 2, &[0x7c00u16; 4]);
    let image_b = iph_body(3, 1, &[0x03e0u16; 3]);
    fs::write(dir.join("a.vfs"), vfs_bytes(&[("ta.iph", &image_a)])).expect("write archive a");
    fs::write(dir.join("b.vfs"), vfs_bytes(&[("tb.iph", &image_b)])).expect("write archive b");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount both archives");
    assert_eq!(
        mount.owner_stem("ta.iph").expect("a.vfs owns ta.iph"),
        "a",
        "the owning archive is the one the entry actually lives in"
    );
    assert_eq!(
        mount.owner_stem("tb.iph").expect("b.vfs owns tb.iph"),
        "b",
        "the owning archive is the one the entry actually lives in"
    );

    // `0x05` (advance), two `0x52 <text n> <x> <y> <z>` draws, `0x07` wait.
    let mut code = vec![0x05];
    for (text, z) in [(0u16, 8u32), (1, 9)] {
        code.push(0x52);
        code.push(0x04);
        code.extend_from_slice(&text.to_le_bytes());
        for value in [4u32, 5, z] {
            code.push(0x10);
            code.extend_from_slice(&value.to_le_bytes());
        }
    }
    code.extend_from_slice(&[0x07, 0x10, 0x64, 0x00, 0x00, 0x00]);
    code.push(0x06);
    let script = synthetic(&code, &["ta.iph", "tb.iph"]);
    let mut machine = Machine::load(script).expect("load the draw script");
    let mut host = RecordingHost::new();
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("both drawn entries decode through the shared decoder");
    fs::remove_dir_all(&dir).ok();

    let paths: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        paths,
        ["__aoi/a/ta.iph", "__aoi/b/tb.iph"],
        "each node names its own archive's mount point, not a bare entry"
    );
    let assets: Vec<&str> = machine
        .draws()
        .iter()
        .map(|draw| draw.asset.as_str())
        .collect();
    assert_eq!(
        assets,
        ["ta.iph", "tb.iph"],
        "the DrawCall bookkeeping stays the bare entry"
    );
}

/// `0x42` synthesizes `se%03d.wav` from a number, so the name has no script
/// spelling to resolve. A name exactly one archive carries must publish that
/// archive's mount point; a name no archive carries stays bare (the host root
/// lookup is the only place it could live); a name several archives carry is
/// refused exactly as `read` refuses it.
#[test]
fn aoi_audio_paths_carry_the_host_mount_prefix() {
    let dir = fixture_dir("audio-prefix");
    let wave = b"not decoded by 0x42";
    fs::write(
        dir.join("a.vfs"),
        vfs_bytes(&[("se001.wav", wave), ("se020.wav", wave)]),
    )
    .expect("write archive a");
    fs::write(
        dir.join("b.vfs"),
        vfs_bytes(&[("se010.wav", wave), ("se020.wav", wave)]),
    )
    .expect("write archive b");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount both archives");

    // `0x42 <number>`: one wave only `a.vfs` carries, one only `b.vfs` carries,
    // one no archive carries.
    let mut code = vec![0x05];
    for number in [1u32, 10, 999] {
        code.push(0x42);
        code.push(0x10);
        code.extend_from_slice(&number.to_le_bytes());
    }
    let mut machine = Machine::load(synthetic(&code, &[])).expect("load the audio script");
    let mut host = RecordingHost::new();
    machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect("the three playable waves submit");
    let played: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PlayAudio { voice, .. } => Some(voice.asset.relative()),
            _ => None,
        })
        .collect();
    assert_eq!(
        played,
        ["__aoi/a/se001.wav", "__aoi/b/se010.wav", "se999.wav"],
        "owned names carry the owning archive's mount point; an unbacked name stays bare"
    );

    // The same name in two archives: no precedence is guessed.
    let mut code = vec![0x42, 0x10];
    code.extend_from_slice(&20u32.to_le_bytes());
    let mut machine = Machine::load(synthetic(&code, &[])).expect("load the ambiguous script");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("two carriers must not resolve to whichever sorts first");
    let read_error = mount
        .read("se020.wav")
        .expect_err("read refuses the same name the same way");
    assert_eq!(
        format!("{error}"),
        format!("{read_error}"),
        "the audio path and read share one resolution rule"
    );
    let message = format!("{error}");
    assert!(
        message.contains("a.vfs") && message.contains("b.vfs"),
        "the refusal names both archives: {message}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The retail copy's synthesized SE names resolve through the same mount.
///
/// Gated on `AOI_CENSUS_GAME`; the copy is read, never written. Every number
/// the scripts can pass takes `0x42`'s exact spelling `se%03d.wav`, so this
/// walks the addressable range and counts the three outcomes. The copy carries
/// 178 names in that spelling (183 `se*.wav` including five suffixed variants),
/// all inside `se.vfs`, none carried by a second archive.
#[test]
fn aoi_real_se_names_resolve_to_their_archive() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real SE name replay");
            return;
        }
    };
    let mount =
        crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the retail copy");
    let mut resolved = 0usize;
    let mut unbacked = 0usize;
    let mut ambiguous = 0usize;
    let mut example = None;
    for number in 0..1000 {
        let name = format!("se{number:03}.wav");
        match mount.audio_path(&name) {
            Ok(path) if path.relative().starts_with("__aoi/") => {
                assert!(
                    path.relative().ends_with(&format!("/{name}")),
                    "{name} resolved to {}",
                    path.relative()
                );
                resolved += 1;
                example.get_or_insert_with(|| path.relative().to_string());
            }
            Ok(_) => unbacked += 1,
            Err(_) => ambiguous += 1,
        }
    }
    eprintln!(
        "se_resolved={resolved} se_unbacked={unbacked} se_ambiguous={ambiguous} example={}",
        example.as_deref().unwrap_or("none")
    );
    assert!(
        resolved > 0,
        "the copy carries no addressable se%03d.wav name"
    );
    assert_eq!(
        ambiguous, 0,
        "a name two archives carry must not resolve to whichever sorts first"
    );
}

/// The same hand-over against the retail copy, gated on `AOI_CENSUS_GAME`.
///
/// The copy is read, never written. The boot script here is a retail script
/// that ends immediately (`end000.box/end000.txt` is two `0x06`), because a
/// 03.12 finding fixes `pro.box/pro00.txt` as the `GameStart` script, not a
/// boot: the native startup chains the `Title` task without running a script,
/// so the adapter's boot script only has to run off its code section. The
/// title chain then paints the first of the `Title` task's literal pool
/// (`0x469b4`). Recorded dimensions: `tit_a00.iph`,
/// 640x1440.
#[test]
fn aoi_native_title_after_real_entry_halt() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real-entry halt replay");
            return;
        }
    };
    let config = Config {
        root: dir.display().to_string(),
        container: "end000.box".to_string(),
        entry: "end000.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail copy");
    let mut host = RecordingHost::new();
    let mut steps = 0;
    // A script-level `0x07` now yields `WaitForInput`, so the halt is the
    // machine state, not the yield: the loop runs until `pro00.txt` is over.
    while !vm.machine().halted() {
        assert!(
            steps < 400,
            "the entry script has not halted after {steps} steps (pc {:#x}, {} executed)",
            vm.machine().pc(),
            vm.machine().executed()
        );
        steps += 1;
        let yielded = vm
            .step(&mut host, NO_INPUT, 100_000)
            .expect("the retail entry script runs without an unsupported call");
        assert!(
            matches!(
                yielded,
                VmYield::WaitForInput | VmYield::WaitUntil(_) | VmYield::BudgetExhausted
            ),
            "the entry script must wait or halt, not yield {yielded:?}"
        );
    }
    // The `Title` chain: 48 scroll frames, one background frame, one assembly
    // frame, then the poll segment.
    let mut frames = 0;
    while vm
        .machine()
        .title()
        .map(crysirror_aoi::native::TitleTask::phase)
        != Some(TitlePhase::Poll)
    {
        assert!(
            frames < 80,
            "the title chain has not reached its poll segment after {frames} frames"
        );
        frames += 1;
        assert_eq!(
            vm.step(&mut host, NO_INPUT, 100_000)
                .expect("the title chain runs"),
            VmYield::WaitForInput
        );
    }
    let title = vm.machine().title().expect("the title task runs");
    assert_eq!(title.scroll_frames(), 48, "0x1e0 px at 10 px per frame");
    assert_eq!(
        title.territory().entry,
        "tit_a00.iph",
        "the first entry of the literal pool (0x469b4)"
    );
    assert_eq!(
        (title.territory().width, title.territory().height),
        (640, 1440),
        "the decoded title surface: {:?}",
        title.territory()
    );
    assert_eq!(
        title.panel().entries().len(),
        crysirror_aoi::ui::PANEL_SLOTS,
        "the twelve `_MTaskAgsexButtonEntrySp` slots are materialised"
    );
    assert!(
        title.panel().active() >= 1,
        "the retail ground creates the first title button: {:?}",
        title.panel().entries()
    );
    eprintln!(
        "aoi native: title chain on tit_a00.iph 640x1440, {} scroll frames, panel {} of {} slots \
         after the entry script halted in {steps} steps",
        title.scroll_frames(),
        title.panel().active(),
        title.panel().entries().len()
    );
}

/// A fixture with every entry the title chain names: `tit_a00` (scroll),
/// `tit_b00`/`tit_b01` (scenery pair 0), `tit_a01`..`a04` (the retail ground
/// creates the first four; `tit_a05` needs `ground+0x1a1 != 0`) and a
/// `pro.box/pro00.txt` whose first `0x52` draws `game.iph`.
fn title_menu_fixture(tag: &str) -> PathBuf {
    let code = [0x01u8];
    let scroll = iph_body(2, 3, &[0x7c00u16; 6]);
    let flat = iph_body(2, 2, &[0x7c00u16; 4]);
    // `0x05` (advance), `0x52 <text 0> <4> <5> <8>` — one draw, then the end.
    let mut game_code = vec![0x05, 0x52, 0x04, 0x00, 0x00];
    for value in [4u32, 5, 8] {
        game_code.push(0x10);
        game_code.extend_from_slice(&value.to_le_bytes());
    }
    let pro_box = box_container("pro00.txt", &game_code, &["game.iph"]);
    game_dir_with(
        tag,
        &code,
        &[],
        &[
            ("tit_a00.iph", &scroll),
            ("tit_b00.iph", &flat),
            ("tit_b01.iph", &flat),
            ("tit_a01.iph", &flat),
            ("tit_a02.iph", &flat),
            ("tit_a03.iph", &flat),
            ("tit_a04.iph", &flat),
            ("pro.box", &pro_box),
            ("game.iph", &flat),
            ("ofc_a00.iph", &flat),
        ],
    )
}

/// Boot a title fixture and step the chain until the poll segment runs.
fn drive_title_to_poll(vm: &mut crysirror_aoi::AoiVm, host: &mut dyn HostServices) -> u32 {
    let mut frames = 0;
    while vm
        .machine()
        .title()
        .map(crysirror_aoi::native::TitleTask::phase)
        != Some(TitlePhase::Poll)
    {
        frames += 1;
        assert!(
            frames < 80,
            "the title chain did not reach its poll segment"
        );
        assert_eq!(
            vm.step(host, NO_INPUT, 8).expect("one title frame"),
            VmYield::WaitForInput
        );
    }
    frames
}

/// `0x409d92`..`0x40a1a9`: the title task chain opens its menu and the poll
/// segment dispatches the first entry to `GameStart`.
///
/// The fixture's entry script halts, the scroll runs 48 `PointAdjust(0, n*10)`
/// frames to `0x1e0`, the assembly materialises the twelve
/// `_MTaskAgsexButtonEntrySp` slots (the retail ground binds four of them),
/// and a pointer on the first entry plus a confirm trigger opens
/// `pro.box/pro00.txt` (`0x422ce0`), whose first frame reaches the presenter.
#[test]
fn aoi_title_menu_opens_after_scroll_and_dispatches_game_start() {
    let dir = title_menu_fixture("menu");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let _machine: &Machine = vm.machine();
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    let frames = drive_title_to_poll(&mut vm, &mut host);
    assert_eq!(
        frames, 50,
        "48 scroll frames, one background frame and one assembly frame"
    );
    let title = vm.machine().title().expect("the title task runs");
    assert_eq!(title.scroll_frames(), 48, "0x1e0 px at 10 px per frame");
    assert_eq!(
        title.panel().entries().len(),
        12,
        "the twelve EntrySp slots are materialised"
    );
    assert_eq!(
        title.panel().active(),
        4,
        "ground+0x19e==0 creates tit_a02, ground+0x1a1==0 skips tit_a05"
    );
    let first = &title.panel().entries()[0];
    assert_eq!(first.sprite.as_deref(), Some("tit_a01.iph"));
    assert_eq!(first.action, Some(MenuAction::GameStart));
    assert_eq!(
        (
            first.extent.x,
            first.extent.y,
            first.extent.width,
            first.extent.height
        ),
        (0, 0, 2, 2),
        "the entry extent is the decoded surface: {first:?}"
    );
    eprintln!(
        "aoi native: title menu after {frames} frames ({} scroll), panel {} of {} slots, \
         first entry {:?} bound to {:?}",
        title.scroll_frames(),
        title.panel().active(),
        title.panel().entries().len(),
        first.sprite,
        first.action
    );

    // The pointer lands on the first entry; the confirm trigger dispatches.
    let press = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    let yielded = vm
        .step(&mut host, press, 16)
        .expect("the poll segment dispatches GameStart");
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "03.12: the GameStart hand-over keeps the session alive, not {:?}",
        yielded
    );
    assert!(
        vm.machine().script().label.contains("pro.box"),
        "the GameStart script is the one running: {}",
        vm.machine().script().label
    );
    let visuals: Vec<String> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative().to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        visuals.iter().any(|asset| asset == "__aoi/test/game.iph"),
        "GameStart's first frame reached the presenter: {visuals:?}"
    );
    assert!(
        visuals
            .iter()
            .any(|asset| asset == "__aoi/test/ofc_a00.iph"),
        "the Office init drew the in-game territory: {visuals:?}"
    );
    assert!(
        vm.machine().office().is_some(),
        "the GameStart chain allocated the Office task"
    );
    eprintln!(
        "aoi native: first entry dispatched GameStart, {} drew {} and the office territory",
        vm.machine().script().label,
        "__aoi/test/game.iph"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x40a1d9` frees the `Title` task, whose teardown `0x409d74` deletes the
/// task's own territory: the title's layers leave the scene at the hand-over.
///
/// Negative anchor: while the title runs, the folded scene draws the scroll
/// territory, the background pair, the assembly backdrop and the four retail
/// buttons, so the positive half cannot pass vacuously. Positive anchor: after
/// the `GameStart` dispatch the scene draws no `tit_*` sprite at all, only the
/// in-game layers. Device frame 09.4 showed the SYS/SAVE/LOAD/system/exit
/// bitmaps still over the first in-game screen.
#[test]
fn aoi_title_layers_leave_the_scene_on_hand_over() {
    let dir = title_menu_fixture("title-layer-teardown");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    let during = scene_entries(&scene_of(&host));
    for entry in [
        "__aoi/test/tit_a00.iph",
        "__aoi/test/tit_b00.iph",
        "__aoi/test/tit_b01.iph",
        "__aoi/test/tit_a01.iph",
        "__aoi/test/tit_a04.iph",
    ] {
        assert!(
            during.iter().any(|drawn| drawn == entry),
            "the title scene draws {entry}: {during:?}"
        );
    }
    let layers = vm
        .machine()
        .title()
        .expect("the title task runs")
        .visuals()
        .to_vec();
    assert_eq!(
        layers.len(),
        7,
        "the territory, the background pair, the assembly backdrop and four buttons: {layers:?}"
    );
    // Schema `AOIVMS11` carries the ids (`AOIVMS10`) and the panel's key
    // selection, so a restored title removes the same layers a live one does;
    // the reader consumes exactly what the writer wrote.
    let bytes = vm.snapshot().expect("snapshot the title machine");
    let mut restored = Machine::load(vm.machine().script().clone()).expect("load the same script");
    restored
        .restore(&bytes)
        .expect("restore the title snapshot");
    assert_eq!(
        restored
            .title()
            .expect("the title survives the snapshot")
            .visuals(),
        layers.as_slice(),
        "a restored title keeps the ids it published"
    );
    let press = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    assert_eq!(
        vm.step(&mut host, press, 16)
            .expect("the poll segment dispatches GameStart"),
        VmYield::WaitForInput
    );
    assert!(vm.machine().title().is_none(), "0x40a1d9 freed the title");
    let after = scene_entries(&scene_of(&host));
    let left: Vec<&String> = after
        .iter()
        .filter(|entry| {
            entry
                .rsplit_once('/')
                .map_or(entry.as_str(), |(_, name)| name)
                .starts_with("tit_")
        })
        .collect();
    assert!(
        left.is_empty(),
        "no title layer may survive the hand-over: {left:?}"
    );
    for entry in ["__aoi/test/game.iph", "__aoi/test/ofc_a00.iph"] {
        assert!(
            after.iter().any(|drawn| drawn == entry),
            "the in-game scene draws {entry}: {after:?}"
        );
    }
    eprintln!(
        "aoi native: the title's {} layers left the scene; the game scene draws {after:?}",
        layers.len()
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x40a1a9`: a title frame without a hit dispatches nothing.
///
/// The device regression was `VM game: unsupported: GameSave 0x421b10` while
/// the title ticked: the poll must reach `0x421b10` only when the pointer is
/// over the `tit_a02` entry **and** a `0x1403` trigger fires in the same
/// frame. Continuously ticking the title (pointer parked, and then resting
/// inside the second entry's band without a press) keeps the session
/// Waiting, never opens the load window and never reports an error.
#[test]
fn aoi_title_boot_ticks_without_dispatch() {
    let dir = office_save_fixture("title-boot-ticks", &[], false, false);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = SaveHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    // The pointer is parked at (0,0) with no trigger for 55 poll frames.
    for frame in 0..55 {
        assert_eq!(
            vm.step(&mut host, NO_INPUT, 8)
                .expect("a title poll frame without a hit"),
            VmYield::WaitForInput,
            "frame {frame}"
        );
    }
    // The pointer rests over the second entry (`tit_a02`) with no press: the
    // hit is established, the trigger is not, so nothing may dispatch.
    let title = vm.machine().title().expect("the title task runs");
    let second = &title.panel().entries()[1];
    assert_eq!(second.sprite.as_deref(), Some("tit_a02.iph"));
    assert_eq!(second.action, Some(MenuAction::GameSave));
    let (x, y) = rect_center(&second.extent);
    let hover = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: x,
        pointer_y: y,
    };
    for frame in 0..10 {
        assert_eq!(
            vm.step(&mut host, hover, 8)
                .expect("a hover over tit_a02 without a trigger"),
            VmYield::WaitForInput,
            "frame {frame}"
        );
    }
    let title = vm.machine().title().expect("the title task still runs");
    assert_eq!(title.phase(), TitlePhase::Poll);
    assert!(
        title.save().is_none(),
        "no 0x421b10 window may open without a trigger"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x40a1a9` entry `+0x08` → `0x421b10(0)`: the title's load window.
///
/// A press on `tit_a02` with the `0x1403` trigger opens the same `SaveTask`
/// the Office `ofc_c03` key opens, in load mode; the window owns the following
/// frames, and `_AgsKeyTrg & 0x1002` returns it to the title poll. Before this
/// fix the hit reached `Error::Unsupported("GameSave 0x421b10")` (the device
/// r6 title tick regression).
#[test]
fn aoi_title_load_entry_opens_gamesave_0() {
    let dir = office_save_fixture("title-load-entry", &[], false, false);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = SaveHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    let title = vm.machine().title().expect("the title task runs");
    let second = &title.panel().entries()[1];
    assert_eq!(second.sprite.as_deref(), Some("tit_a02.iph"));
    assert_eq!(second.action, Some(MenuAction::GameSave));
    let (x, y) = rect_center(&second.extent);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the tit_a02 hit opens GameSave(0)"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .title()
        .and_then(crysirror_aoi::native::TitleTask::save)
        .expect("the title load window opened");
    assert_eq!(save.mode(), SaveMode::Load);
    assert_eq!(save.slots().len(), 10, "one page holds ten slot bands");
    assert_eq!(save.tabs().len(), 10, "the ten page tabs");
    assert_eq!(vm.last_error(), None);
    // The window owns the frame while open.
    for frame in 0..5 {
        assert_eq!(
            vm.step(&mut host, NO_INPUT, 8)
                .expect("the open window keeps the frame"),
            VmYield::WaitForInput,
            "frame {frame}"
        );
    }
    assert!(
        vm.machine()
            .title()
            .is_some_and(|title| title.save().is_some()),
        "no title frame may close the window"
    );
    // `0x1002`: the window returns and the title poll resumes.
    assert_eq!(
        vm.step(&mut host, right_click(), 8)
            .expect("the 0x1002 return closes the window"),
        VmYield::WaitForInput
    );
    let title = vm.machine().title().expect("the title task runs again");
    assert_eq!(title.phase(), TitlePhase::Poll);
    assert!(title.save().is_none(), "the window closed");
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// One frame the title's port-declared keys are read from.
///
/// The pointer stays off every fixture entry (`native::TitleTask` reads the
/// pointer row first, so a parked pointer would take the engine path).
fn title_key(buttons: u64) -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons,
        pointer_x: 600,
        pointer_y: 400,
    }
}

/// Port extension (`native::PORT_TITLE_FORWARD`/`PORT_TITLE_BACK`): the
/// delivery frame's D-pad steps the title panel's bound rows.
///
/// The engine's title poll reads only the pointer and `_AgsKeyTrg & 0x1403`,
/// and the script census finds no direction consumer in any of the 352
/// `AOIEV8` bodies, so before this the phone's D-pad had no consumer on the
/// title at all. The port declares the AGS direction rows itself: the first
/// edge selects the first (forward) or last (backward) row, every later edge
/// moves exactly one row and wraps.
#[test]
fn aoi_title_arrows_move_the_menu_selection() {
    let dir = title_menu_fixture("title-arrows");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    let actions = vm
        .machine()
        .title()
        .expect("the title task runs")
        .panel()
        .actions();
    assert_eq!(
        actions,
        vec![
            MenuAction::GameStart,
            MenuAction::GameSave,
            MenuAction::SystemWnd,
            MenuAction::SystemEnd
        ],
        "the fixture binds tit_a01..tit_a04; tit_a05 waits for the omake flag"
    );
    assert_eq!(
        vm.machine()
            .title()
            .and_then(crysirror_aoi::native::TitleTask::selection),
        None,
        "no row is selected until a direction edge arrives"
    );
    let steps: &[(u64, Option<MenuAction>)] = &[
        (buttons::DOWN, Some(MenuAction::GameStart)),
        (buttons::RIGHT, Some(MenuAction::GameSave)),
        (buttons::DOWN, Some(MenuAction::SystemWnd)),
        (buttons::DOWN, Some(MenuAction::SystemEnd)),
        (buttons::DOWN, Some(MenuAction::GameStart)),
        (buttons::UP, Some(MenuAction::SystemEnd)),
        (buttons::LEFT, Some(MenuAction::SystemWnd)),
        (buttons::UP, Some(MenuAction::GameSave)),
    ];
    for &(key, wanted) in steps {
        assert_eq!(
            vm.step(&mut host, title_key(key), 8)
                .expect("a direction frame on the poll segment"),
            VmYield::WaitForInput,
            "a direction edge alone dispatches nothing"
        );
        assert_eq!(
            vm.machine()
                .title()
                .and_then(crysirror_aoi::native::TitleTask::selection),
            wanted,
            "host {key:#x} steps the selection"
        );
    }
    // The selection is script state: a restored title dispatches the same row
    // (`AOIVMS11`), instead of silently dropping back to no selection.
    let bytes = vm.machine().snapshot();
    let mut restored = Machine::load(vm.machine().script().clone()).expect("load the same script");
    restored.restore(&bytes).expect("restore the title snapshot");
    assert_eq!(
        restored
            .title()
            .and_then(crysirror_aoi::native::TitleTask::selection),
        Some(MenuAction::GameSave),
        "a restored title keeps the row the direction edges selected"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// Port extension (`native::PORT_TITLE_CONFIRM`): Enter or a left press runs
/// the row a direction edge selected, through the same panel action a pointer
/// hit dispatches.
#[test]
fn aoi_title_enter_runs_the_selected_entry() {
    let dir = office_save_fixture("title-selected-dispatch", &[], false, false);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = SaveHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    // One direction edge lands on `tit_a02` (`GameSave`, the load window).
    vm.step(&mut host, title_key(buttons::DOWN), 8)
        .expect("the first direction edge selects tit_a01");
    vm.step(&mut host, title_key(buttons::DOWN), 8)
        .expect("the second direction edge selects tit_a02");
    assert_eq!(
        vm.machine()
            .title()
            .and_then(crysirror_aoi::native::TitleTask::selection),
        Some(MenuAction::GameSave)
    );
    assert_eq!(
        vm.step(&mut host, title_key(buttons::ENTER), 8)
            .expect("Enter dispatches the selected row"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .title()
        .and_then(crysirror_aoi::native::TitleTask::save)
        .expect("the selected GameSave row opened 0x421b10(0)");
    assert_eq!(save.mode(), SaveMode::Load);
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// Port extension (`native::PORT_TITLE_CANCEL`): the phone's back key leaves
/// the title through the panel's own `SystemEnd` entry (`+0x10`,
/// `_AgsexSystemEnd`), which the engine reaches only by pointer.
#[test]
fn aoi_title_escape_dispatches_the_exit_entry() {
    let dir = title_menu_fixture("title-escape");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    assert_eq!(
        vm.step(&mut host, title_key(buttons::ESCAPE), 8)
            .expect("the cancel row dispatches the exit entry"),
        VmYield::Halted,
        "_AgsexSystemEnd ends the session"
    );
    assert_eq!(
        vm.machine()
            .title()
            .and_then(crysirror_aoi::native::TitleTask::dispatched),
        Some(MenuAction::SystemEnd),
        "the dispatched row is the panel's own exit entry"
    );
    assert_eq!(
        vm.step(&mut host, title_key(0), 8)
            .expect("the ended session stays ended"),
        VmYield::Halted
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// The engine row on top of [`aoi_title_escape_dispatches_the_exit_entry`]:
/// an open `GameSave(0)` window reads `_AgsKeyTrg & 0x1002` (`0x42275f`), and
/// the host's ESCAPE bit is AGS bit 12, so ESC closes the window before the
/// port's title ladder ever sees it.
#[test]
fn aoi_escape_closes_the_save_window() {
    let dir = office_save_fixture("title-escape-save", &[], false, false);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = SaveHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    vm.step(&mut host, title_key(buttons::DOWN), 8)
        .expect("select tit_a01");
    vm.step(&mut host, title_key(buttons::DOWN), 8)
        .expect("select tit_a02");
    vm.step(&mut host, title_key(buttons::ENTER), 8)
        .expect("open the load window");
    assert!(
        vm.machine()
            .title()
            .is_some_and(|title| title.save().is_some()),
        "the load window owns the frame"
    );
    assert_eq!(
        vm.step(&mut host, title_key(buttons::ESCAPE), 8)
            .expect("ESC returns the window"),
        VmYield::WaitForInput,
        "the window closes and the title stays up"
    );
    let title = vm.machine().title().expect("the title task still runs");
    assert!(title.save().is_none(), "0x1002 closed the window");
    assert_eq!(title.phase(), TitlePhase::Poll);
    assert_eq!(
        title.selection(),
        Some(MenuAction::GameSave),
        "the port's selection survives the window"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// Negative: a direction edge only moves the selection. Without a confirm the
/// poll dispatches nothing, so a phone D-pad cannot start the game by
/// scrolling past the first row.
#[test]
fn aoi_title_selection_needs_a_confirm() {
    let dir = title_menu_fixture("title-selection-no-confirm");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    // No selection yet: the confirm row is the engine's own no-hit path.
    assert_eq!(
        vm.step(&mut host, title_key(buttons::ENTER), 8)
            .expect("an Enter frame without a selection"),
        VmYield::WaitForInput
    );
    assert!(vm.machine().title().is_some(), "the title still runs");
    for key in [buttons::DOWN, buttons::RIGHT, buttons::LEFT, buttons::UP] {
        assert_eq!(
            vm.step(&mut host, title_key(key), 8)
                .expect("a direction frame"),
            VmYield::WaitForInput
        );
        assert_eq!(
            vm.machine()
                .title()
                .and_then(crysirror_aoi::native::TitleTask::dispatched),
            None,
            "host {key:#x} selected a row but must not dispatch it"
        );
    }
    fs::remove_dir_all(&dir).ok();
}

/// Negative: the engine's pointer row keeps priority. ESC over a hovered
/// entry still dispatches that entry (`_AgsKeyTrg & 0x1403` under the pointer,
/// measured), so it must not be stolen by the port's exit ladder.
#[test]
fn aoi_title_hovered_escape_keeps_the_engine_dispatch() {
    let dir = title_menu_fixture("title-hovered-escape");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    drive_title_to_poll(&mut vm, &mut host);
    let first = vm
        .machine()
        .title()
        .map(|title| title.panel().entries()[0].extent)
        .expect("the title task runs");
    let (x, y) = rect_center(&first);
    let escape_on_hover = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ESCAPE,
        pointer_x: x,
        pointer_y: y,
    };
    assert_eq!(
        vm.step(&mut host, escape_on_hover, 8)
            .expect("the hovered entry dispatches through 0x1403"),
        VmYield::WaitForInput,
        "GameStart keeps the session; the exit ladder would have halted it"
    );
    assert!(
        vm.machine().title().is_none(),
        "the title task left at the GameStart hand-over"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// Negative: the port's keys are poll-segment rows. Before the panel is
/// assembled there is no row to select, and a direction edge must not invent
/// one.
#[test]
fn aoi_title_arrows_before_the_poll_segment_do_not_select() {
    let dir = title_menu_fixture("title-arrows-early");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    vm.step(&mut host, title_key(0), 8)
        .expect("the halting entry script hands over to the title task");
    let mut pressed = Vec::new();
    while vm
        .machine()
        .title()
        .map(crysirror_aoi::native::TitleTask::phase)
        != Some(TitlePhase::Poll)
    {
        let key = [buttons::DOWN, buttons::UP, buttons::LEFT, buttons::RIGHT]
            [pressed.len() % 4];
        pressed.push(key);
        assert!(
            pressed.len() < 80,
            "the title chain did not reach its poll segment"
        );
        assert_eq!(
            vm.step(&mut host, title_key(key), 8)
                .expect("a title frame"),
            VmYield::WaitForInput
        );
        assert_eq!(
            vm.machine()
                .title()
                .and_then(crysirror_aoi::native::TitleTask::selection),
            None,
            "{} direction frames before the poll must not select",
            pressed.len()
        );
    }
    assert!(
        pressed.len() >= 48,
        "the scroll segment is 48 frames, so the early keys were exercised"
    );
    fs::remove_dir_all(&dir).ok();
}


/// The native startup chains the `Title` task without running a script
/// (`0x9d32` -> `0x409d47` -> `0x409d51`); `0x422d72` opens
/// `pro.box/pro00.txt` only when the poll dispatches `GameStart`. A boot
/// configuration that names that script therefore parks it: the title menu
/// opens first and the dispatch is what executes `pro00`.
///
/// The fixture's `pro00` draws `game.iph`, so a startup replay would present
/// that draw before the title; on the retail copy the same replay runs
/// `0x38`-opened `pro03` into its `0x70` ground-record rows (delivery boot
/// error). Both halves are pinned here without game data.
#[test]
fn aoi_game_start_script_waits_for_the_title_dispatch() {
    let dir = title_menu_fixture("deferred-start");
    let config = Config {
        root: dir.display().to_string(),
        container: "pro.box".to_string(),
        entry: "pro00.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the native startup hands the session to the title"),
        VmYield::WaitForInput
    );
    assert_eq!(
        vm.machine().executed(),
        0,
        "the GameStart script must not execute before the title"
    );
    assert!(vm.machine().halted(), "the parked script owns no frame");
    let title = vm.machine().title().expect("the title task runs");
    assert_eq!(title.phase(), TitlePhase::Scroll);
    let visuals: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        visuals,
        ["__aoi/test/tit_a00.iph"],
        "the first frame is the title scroll paint, nothing from pro00"
    );

    let frames = drive_title_to_poll(&mut vm, &mut host);
    assert_eq!(
        frames, 50,
        "48 scroll frames, one background frame and one assembly frame"
    );
    let press = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    assert_eq!(
        vm.step(&mut host, press, 16)
            .expect("the poll dispatches GameStart, which runs pro00"),
        VmYield::WaitForInput
    );
    assert_eq!(
        vm.machine().executed(),
        2,
        "pro00's advance and its 0x52 draw ran after the dispatch"
    );
    assert!(
        vm.machine().office().is_some(),
        "the GameStart chain allocated the Office task"
    );
    let visuals: Vec<String> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative().to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        visuals.iter().any(|asset| asset == "__aoi/test/game.iph"),
        "the dispatched GameStart ran pro00's draw: {visuals:?}"
    );
    eprintln!(
        "aoi native: parked GameStart script, title menu after {frames} frames, then pro00 ran"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// The halted session still consumes pointer and keys (03.11 gate §4).
///
/// A `0x07 <3>` wait is woken by a `_AgsKeyTrg` bit inside `0x1403` and by a
/// `_AgsKeyCnt` bit inside `0x2000`, but not by the pointer; the `+0x14` gate
/// lock swallows the whole block (keys read 0, pointer -1) until it clears.
/// The same block drives the title menu: the pointer selects, the trigger
/// confirms, and a locked click never dispatches.
#[test]
fn aoi_halted_input_consumes_pointer_and_key_masks() {
    // The machine half: a synthetic `0x07 <3>` budget then `0x06` and the end.
    let code = [0x07u8, 0x10, 0x03, 0x00, 0x00, 0x00, 0x06];
    let dir = game_dir("halted-input", &code, &[]);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let script = synthetic(&code, &[]);
    let pointer = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 40,
        pointer_y: 30,
    };
    let press = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ESCAPE,
        pointer_x: 40,
        pointer_y: 30,
    };
    let hold = InputFrame {
        buttons_down: buttons::CTRL,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };

    let mut machine = Machine::load(script.clone()).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
            .expect("the `0x07` installs its budget"),
        VmYield::WaitForInput
    );
    assert_eq!(
        machine
            .step(&mut host, pointer, 8, &mount, CLIENT)
            .expect("a pointer frame is not a wait mask"),
        VmYield::WaitForInput
    );
    assert_eq!(
        machine.wait().map(|wait| wait.counter),
        Some(1),
        "the pointer frame consumed one tick"
    );
    assert_eq!(
        machine
            .step(&mut host, press, 8, &mount, CLIENT)
            .expect("a 0x1403 trigger cancels the budget"),
        VmYield::Halted
    );

    let mut machine = Machine::load(script.clone()).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
            .expect("install"),
        VmYield::WaitForInput
    );
    assert_eq!(
        machine
            .step(&mut host, hold, 8, &mount, CLIENT)
            .expect("a 0x2000 hold cancels the budget"),
        VmYield::Halted
    );

    let mut machine = Machine::load(script.clone()).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
            .expect("install"),
        VmYield::WaitForInput
    );
    machine.input_mut().set_lock(true);
    assert_eq!(
        machine
            .step(&mut host, press, 8, &mount, CLIENT)
            .expect("the +0x14 lock swallows the trigger"),
        VmYield::WaitForInput
    );
    assert_eq!(
        machine
            .step(&mut host, hold, 8, &mount, CLIENT)
            .expect("and the hold"),
        VmYield::WaitForInput
    );
    assert_eq!(
        machine.input().mouse(),
        (-1, -1),
        "the locked pointer reads -1"
    );
    assert_eq!(machine.wait().map(|wait| wait.counter), Some(2));
    machine.input_mut().set_lock(false);
    assert_eq!(
        machine
            .step(&mut host, press, 8, &mount, CLIENT)
            .expect("the same trigger wakes it once the lock clears"),
        VmYield::Halted
    );
    fs::remove_dir_all(&dir).ok();

    // The halted title session: pointer selects, trigger confirms, lock eats.
    let dir = title_menu_fixture("halted-input-menu");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the boot hands over"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    let over = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 1,
        pointer_y: 1,
    };
    assert_eq!(
        vm.step(&mut host, over, 8).expect("the pointer frame"),
        VmYield::WaitForInput,
        "selection alone never dispatches"
    );
    assert!(vm.machine().title().expect("title").dispatched().is_none());
    let away = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 100,
        pointer_y: 100,
    };
    assert_eq!(
        vm.step(&mut host, away, 8)
            .expect("the trigger outside every entry"),
        VmYield::WaitForInput,
        "a trigger outside every entry hits nothing"
    );
    assert!(vm.machine().title().expect("title").dispatched().is_none());
    vm.machine_mut().input_mut().set_lock(true);
    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    assert_eq!(
        vm.step(&mut host, click, 8).expect("the locked click"),
        VmYield::WaitForInput,
        "the +0x14 lock swallows pointer and trigger together"
    );
    assert!(vm.machine().title().expect("title").dispatched().is_none());
    vm.machine_mut().input_mut().set_lock(false);
    assert_eq!(
        vm.step(&mut host, click, 16)
            .expect("the same click dispatches once the lock clears"),
        VmYield::WaitForInput,
        "03.12: the GameStart hand-over keeps the session alive"
    );
    assert!(
        vm.machine().script().label.contains("pro.box"),
        "the unlocked click opened GameStart: {}",
        vm.machine().script().label
    );
    fs::remove_dir_all(&dir).ok();
}

/// A BOX8 container holding several `AOIEV8` entries, in index order.
fn box_container_entries(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let bodies: Vec<Vec<u8>> = entries
        .iter()
        .map(|(_, body)| body.iter().map(|byte| byte ^ BOX8_XOR_KEY).collect())
        .collect();
    let mut container = Vec::new();
    container.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut container, entries.len() as u32);
    container.extend_from_slice(&[0u8; 4]);
    let mut offset = 16 + 24 * entries.len() as u32;
    for ((entry, _), body) in entries.iter().zip(&bodies) {
        let mut name = [0u8; 16];
        name[..entry.len()].copy_from_slice(entry.as_bytes());
        container.extend_from_slice(&name);
        put_u32(&mut container, offset);
        put_u32(&mut container, body.len() as u32);
        offset += body.len() as u32;
    }
    for body in &bodies {
        container.extend_from_slice(body);
    }
    container
}

/// The 03.12 fixture: a halting boot script, the title chain's entries, a
/// four-entry `pro.box`, an `ev0000.box` and every `ofc_*` entry the Office
/// frame names.
///
/// `pro00.txt` registers `ev0000.box` in slot 0 (`0x4a 0 "ev0000.box"`), then
/// opens `pro.box` entry 1 with an absent container (`0x38 1 absent`), which
/// is `pro01.txt` because the current script lives in `pro.box`.
fn main_flow_fixture(tag: &str, with_office_entry: bool) -> PathBuf {
    let boot = [0x01u8];
    let scroll = iph_body(2, 3, &[0x7c00u16; 6]);
    let flat = iph_body(2, 2, &[0x7c00u16; 4]);
    // `0x4a <slot 0> <text 0 "ev0000.box">`, `0x38 <entry 1> <absent>`.
    let mut pro00 = vec![0x4a, 0x10, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00];
    pro00.extend_from_slice(&[0x38, 0x10, 0x01, 0x00, 0x00, 0x00, 0x01]);
    let pro00 = script_body(&pro00, &["ev0000.box"]);
    // `0x05`, `0x52 <text 0 "pro01.iph"> <0> <0> <5>`: one draw, then the end.
    let mut pro01 = vec![0x05, 0x52, 0x04, 0x00, 0x00];
    for value in [0u32, 0, 5] {
        pro01.push(0x10);
        pro01.extend_from_slice(&value.to_le_bytes());
    }
    let pro01 = script_body(&pro01, &["pro01.iph"]);
    let pro02 = script_body(&[0x06], &[]);
    let pro03 = script_body(&[0x06], &[]);
    let pro_box = box_container_entries(&[
        ("pro00.txt", pro00),
        ("pro01.txt", pro01),
        ("pro02.txt", pro02),
        ("pro03.txt", pro03),
    ]);
    // `ev0000.txt`: `0x05`, `0x52 <text 0 "slot.iph"> <0> <0> <6>`.
    let mut event = vec![0x05, 0x52, 0x04, 0x00, 0x00];
    for value in [0u32, 0, 6] {
        event.push(0x10);
        event.extend_from_slice(&value.to_le_bytes());
    }
    let event = script_body(&event, &["slot.iph"]);
    let ev_box = box_container_entries(&[("ev0000.txt", event)]);
    let mut extra: Vec<(&str, &[u8])> = vec![
        ("tit_a00.iph", &scroll),
        ("tit_b00.iph", &flat),
        ("tit_b01.iph", &flat),
        ("tit_a01.iph", &flat),
        ("tit_a02.iph", &flat),
        ("tit_a03.iph", &flat),
        ("tit_a04.iph", &flat),
        ("pro.box", &pro_box),
        ("ev0000.box", &ev_box),
        ("pro01.iph", &flat),
        ("slot.iph", &flat),
    ];
    if with_office_entry {
        extra.push(("ofc_a00.iph", &flat));
    }
    for entry in crysirror_aoi::native::OFFICE_PANEL {
        extra.push((entry, &flat));
    }
    game_dir_with(tag, &boot, &[], &extra)
}

/// Boot a fixture, reach the title poll segment and clear the recorded title
/// visuals so the dispatch step can be inspected alone.
fn boot_to_poll(vm: &mut crysirror_aoi::AoiVm, host: &mut RecordingHost) {
    assert_eq!(
        vm.step(host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(vm, host);
    host.take();
}

/// `0x422ce0`: `GameStart` is a three-frame chain, and the session survives
/// the `pro00` script ending.
///
/// The fixture's title poll dispatches `GameStart`; frame 1 resets the ground
/// block, frame 2 opens `pro.box/pro00.txt`, frame 3 allocates `Office`. The
/// `pro00` script registers `ev0000.box` in slot 0 and opens `pro01.txt`
/// through an absent container (the current container, `pro.box`); the Office
/// init paints the 640×480 territory with `ofc_a00.iph` and binds the
/// `ofc_b00..b09` panel, and the Office second frame resolves `0xffff0000`
/// through the slot table to `ev0000.box/ev0000.txt`. Every image reaches the
/// host through the shared `aoi/iph` decoder, and the session stays up
/// (`WaitForInput`) instead of halting.
#[test]
fn aoi_game_start_hands_over_to_office_and_first_scene() {
    let dir = main_flow_fixture("main-flow", true);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    boot_to_poll(&mut vm, &mut host);

    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    let yielded = vm
        .step(&mut host, click, 64)
        .expect("the poll segment dispatches GameStart");
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "the session survives the pro00 halt, not {:?}",
        yielded
    );
    assert!(
        !vm.machine().halted() || vm.machine().office().is_some(),
        "the hand-over left the session with a task"
    );

    // Frame 1: the ground reset and the three stores.
    let ground = vm.machine().ground();
    assert!(
        ground.records().is_empty(),
        "0x422d0e clears the record table: {:?}",
        ground.records()
    );
    assert_eq!(ground.at_4704c(), 0x0a, "ground+0x4704c");
    assert_eq!(ground.at_47298(), 2, "ground+0x47298");
    assert_eq!(ground.at_475fc(), 1, "ground+0x475fc");

    // Frames 2 and 3 plus the Office second frame.
    assert!(
        vm.machine()
            .opened()
            .iter()
            .any(|label| label.ends_with("pro.box/pro01.txt")),
        "0x38 1 absent opened the current container's entry 1: {:?}",
        vm.machine().opened()
    );
    assert!(
        vm.machine()
            .opened()
            .iter()
            .any(|label| label.ends_with("ev0000.box/ev0000.txt")),
        "the numeric slot opened ev0000.box entry 0: {:?}",
        vm.machine().opened()
    );
    assert!(
        vm.machine()
            .slots()
            .get(&0)
            .is_some_and(|name| name == "ev0000.box"),
        "pro00's 0x4a wrote slot 0: {:?}",
        vm.machine().slots()
    );
    let office = vm.machine().office().expect("the Office task runs");
    assert_eq!(
        office.phase(),
        crysirror_aoi::native::OfficePhase::Waiting,
        "the second frame chained to the (open) poll segment"
    );
    assert_eq!(
        office.entries().len(),
        crysirror_aoi::native::OFFICE_PANEL.len(),
        "the init bound every ofc_b00..b09 panel entry"
    );
    assert!(office.opened(), "the second frame opened its slot script");
    assert_eq!(office.entries()[0].slot, 0x28);
    assert_eq!(
        office.entries().last().map(|entry| entry.slot),
        Some(0x31),
        "0x4211c0 binds i + 0x28"
    );

    // The first in-game frame reached the presenter through the shared
    // decoder, together with the slot script's and the absent-container
    // script's draws.
    let visuals: Vec<(String, u32, u32)> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some((
                    sprite.asset.relative().to_string(),
                    sprite.bounds.width,
                    sprite.bounds.height,
                )),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert!(
        visuals
            .iter()
            .any(|(asset, width, height)| asset == "__aoi/test/ofc_a00.iph"
                && (*width, *height) == (640, 480)),
        "the 640x480 territory carries ofc_a00.iph: {visuals:?}"
    );
    assert!(
        visuals
            .iter()
            .any(|(asset, _, _)| asset == "__aoi/test/pro01.iph"),
        "pro01.txt's draw reached the presenter: {visuals:?}"
    );
    assert!(
        visuals
            .iter()
            .any(|(asset, _, _)| asset == "__aoi/test/slot.iph"),
        "ev0000.txt's draw reached the presenter: {visuals:?}"
    );
    eprintln!(
        "aoi native: GameStart handed over to Office, {} visuals, opened {:?}",
        visuals.len(),
        vm.machine().opened()
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// A missing `ofc_a00.iph` fails by name, never as an empty session.
///
/// The hand-over freed the title task and started `pro00`; when the Office
/// init cannot open the 640×480 territory entry, the dispatch step fails with
/// the entry's name, no in-game visual is published, and the session ends
/// (a second step is `Halted`, not a live empty loop).
#[test]
fn aoi_game_start_missing_office_entry_fails_by_name() {
    let dir = main_flow_fixture("main-flow-missing", false);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    boot_to_poll(&mut vm, &mut host);

    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    let error = vm
        .step(&mut host, click, 64)
        .expect_err("a missing office territory entry must not open an empty session");
    let text = format!("{error:#}");
    assert!(
        text.contains("ofc_a00.iph"),
        "the failure names the missing entry: {text}"
    );
    // `pro00`'s own draws before the hand-over are real; no in-game Office
    // frame (territory or panel) is published for the refused hand-over.
    let office_visuals: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                _ => None,
            },
            _ => None,
        })
        .filter(|asset| asset.contains("ofc_") || asset.ends_with("/slot.iph"))
        .collect();
    assert!(
        office_visuals.is_empty(),
        "no office frame is published for a refused hand-over: {office_visuals:?}"
    );
    assert!(
        vm.last_error()
            .is_some_and(|recorded| recorded.contains("ofc_a00.iph")),
        "the session keeps the named failure: {:?}",
        vm.last_error()
    );
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the session is over, not silently empty"),
        VmYield::Halted
    );
    fs::remove_dir_all(&dir).ok();
}
///
/// A title menu command before the panel is assembled fails by name.
///
/// `0x70` writes a ground record row (`ground+0x33a0`); the record table is
/// the session's ground block but the opcode acts in a menu context the
/// `Title` assembly creates, so a script that reaches the command before that
/// task ran has no context to touch. The refusal names the opcode and the
/// missing panel instead of inventing an empty table or advancing silently.
#[test]
fn aoi_menu_command_before_panel_build_fails_visibly() {
    // `0x70 <text 0> <imm 1> <imm 2> <imm 3>`.
    let mut code = vec![0x70, 0x04, 0x00, 0x00];
    for value in [1u32, 2, 3] {
        code.push(0x10);
        code.extend_from_slice(&value.to_le_bytes());
    }
    let dir = game_dir("menu-early", &code, &["menu.item"]);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    let error = vm
        .step(&mut host, NO_INPUT, 8)
        .expect_err("a menu command before the panel build must not dispatch");
    let text = format!("{error}");
    assert!(
        text.contains("0x70"),
        "the refusal names the opcode: {text}"
    );
    assert!(
        text.contains("no title panel is assembled"),
        "the refusal names the missing panel: {text}"
    );
    assert!(
        host.commands().is_empty(),
        "nothing is presented for a refused menu command: {:?}",
        host.commands()
    );
    assert!(
        vm.machine().title().is_none(),
        "the refusal does not fabricate a title task"
    );
    assert!(
        vm.last_error()
            .is_some_and(|recorded| recorded.contains("0x70")),
        "the session keeps the named failure: {:?}",
        vm.last_error()
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x30`/`0x33`/`0x31`: the message window publishes the buffered text
/// through the shared text service, and the confirmation resumes the script.
///
/// The fixture is `0x05`, two `0x33` (a restore address, the option text and
/// two absent values), `0x30` (the prompt line) and `0x31`; the opcode sits at
/// `0x19`, so `code_base + cursor - 1` (`0x403df3`) names `0x19` and the
/// script continues at the follower once the window closes. The rows reach
/// the host as `Visual::Text` under the shared layout profile, never as
/// adapter pixels.
const MESSAGE_FIXTURE_STRINGS: [&str; 3] = ["opt one", "opt two", "line one"];
const MESSAGE_RESTORE: usize = 0x19;

fn message_fixture_code() -> Vec<u8> {
    // 0x05; 0x33 <target 0x1a> <text 0> <absent> <absent>;
    // 0x33 <target 0x1b> <text 1> <absent> <absent>; 0x30 <text 2>; 0x31;
    // 0x06; 0x06.
    let mut code = vec![0x05u8];
    for (target, text) in [(0x001au32, 0u16), (0x001b, 1)] {
        code.push(0x33);
        code.extend_from_slice(&target.to_le_bytes());
        code.push(0x04);
        code.extend_from_slice(&text.to_le_bytes());
        code.push(0x01);
        code.push(0x01);
    }
    code.push(0x30);
    code.push(0x04);
    code.extend_from_slice(&2u16.to_le_bytes());
    assert_eq!(
        code.len(),
        MESSAGE_RESTORE,
        "the 0x31 starts at the restore address"
    );
    code.push(0x31);
    code.push(0x06);
    code.push(0x06);
    code
}

fn message_text_fonts(host: &RecordingHost) -> Vec<(String, String, String)> {
    host.commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some((
                    run.text.clone(),
                    run.font.clone(),
                    run.layout_profile.clone(),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn aoi_first_line_message_window_shows_prompt_and_advances() {
    let code = message_fixture_code();
    let strings = MESSAGE_FIXTURE_STRINGS;
    const RESTORE: usize = MESSAGE_RESTORE;

    let dir = game_dir("message", &code, &strings);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let script = synthetic(&code, &strings);
    let mut machine = Machine::load(script).expect("load the message script");
    let mut host = RecordingHost::new();

    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
            .expect("the script reaches its message window"),
        VmYield::WaitForInput,
        "the window owns the frame until a confirmation"
    );
    let message = machine
        .message()
        .expect("0x31 allocated the MessageWnd task");
    assert_eq!(message.restore(), RESTORE as u32, "code_base + cursor - 1");
    assert_eq!(
        message.markup(),
        "<u>line one\n",
        "0x30 appends `<u>`+line+newline; the 0x33 labels join the separate option buffer \
         (`0x403d9d`/`0x403f26`)"
    );
    assert_eq!(message.lines(), ["line one"], "the 0x30 lines only");
    assert_eq!(
        message.choices().len(),
        2,
        "two 0x33 entries: {:?}",
        message.choices()
    );
    assert_eq!(message.choices()[0].address, 0x001a);
    assert_eq!(
        (message.choices()[0].v2, message.choices()[0].v3),
        (0, 1),
        "absent v2/v3 take the native 0/1 defaults"
    );
    assert_eq!(message.choices()[1].address, 0x001b);
    assert!(message.speaker().is_none() && message.voice().is_none());
    let restore = message.restore();
    let choices: Vec<u32> = message
        .choices()
        .iter()
        .map(|choice| choice.address)
        .collect();

    let texts = message_text_fonts(&host);
    assert_eq!(
        texts
            .iter()
            .map(|(text, _, _)| text.as_str())
            .collect::<Vec<_>>(),
        ["line one", "opt one", "opt two"],
        "the text rows and the option rows reach the host through the shared text service"
    );
    for (_, font, layout) in &texts {
        assert_eq!(
            font, "default",
            "no host face answers {MESSAGE_FACE}; the draw falls back to the host default",
            MESSAGE_FACE = crysirror_aoi::native::MESSAGE_FACE
        );
        assert_eq!(layout, SIMPLE_TEXT_LAYOUT, "the shared simple layout");
    }
    assert!(
        host.logs().iter().any(|line| line.contains("no published alias")),
        "the substitution is logged, never silent: {:?}",
        host.logs()
    );

    // A pointer tap is `MK_LBUTTON` (1), inside the `0x1403` confirm mask.
    let tap = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::MOUSE_LEFT,
        pointer_x: 0,
        pointer_y: 0,
    };
    assert_eq!(
        machine
            .step(&mut host, tap, 16, &mount, CLIENT)
            .expect("the confirmation resumes the script"),
        VmYield::Halted,
        "the confirmation closes the window and the script runs on"
    );
    assert!(machine.message().is_none());
    assert_eq!(
        machine.pc(),
        code.len(),
        "the script continued past the restore address's instruction"
    );
    let removals = host
        .commands()
        .iter()
        .filter(|command| matches!(command, Command::RemoveVisual { .. }))
        .count();
    assert_eq!(removals, texts.len(), "the window's rows leave the scene");
    eprintln!(
        "aoi message: window restore={restore:#x} rows={} choices={choices:?}",
        texts.len()
    );
    fs::remove_dir_all(&dir).ok();
}

/// The OP-prompt fixture: `pro00`'s window and the `0x38` its first option
/// continues into, plus an `ev0000.box` and an `open.box`.
///
/// The layout mirrors the retail `pro00` ([`OP_RESTORE`] = the repo's `0x18d`):
/// the two `0x33` targets are absolute offsets in *this* script's code, and
/// the first one is the `0x38` that opens `open.box/open00.txt`. The retail
/// fall-through equals the first target; here it is a second window so a
/// cursor written into the wrong frame stays observable.
const OP_RESTORE: usize = 0x22;
const OP_FALLTHROUGH: usize = 0x23;
const OP_OPEN_TARGET: usize = 0x29;
const OP_END_TARGET: usize = 0x33;
const OP_PROMPT_STRINGS: [&str; 6] = [
    "ev0000.box",
    "open",
    "end",
    "prompt",
    "fallthrough",
    "open.box",
];

fn op_prompt_script() -> Vec<u8> {
    let mut code = vec![0x05u8];
    // 0x4a <slot 0> <text 0 "ev0000.box">.
    code.push(0x4a);
    code.extend_from_slice(&[0x10, 0x00, 0x00, 0x00, 0x00]);
    code.push(0x04);
    code.extend_from_slice(&0u16.to_le_bytes());
    assert_eq!(code.len(), 0x0a, "the slot store ends here");
    // Two 0x33 entries: option 0 opens `open.box`, option 1 ends the script.
    for (target, text) in [(OP_OPEN_TARGET as u32, 1u16), (OP_END_TARGET as u32, 2)] {
        code.push(0x33);
        code.extend_from_slice(&target.to_le_bytes());
        code.push(0x04);
        code.extend_from_slice(&text.to_le_bytes());
        code.push(0x01);
        code.push(0x01);
    }
    assert_eq!(code.len(), 0x1e, "the two 0x33 entries end here");
    // 0x30 <text 3 "prompt">, 0x31.
    code.push(0x30);
    code.push(0x04);
    code.extend_from_slice(&3u16.to_le_bytes());
    assert_eq!(code.len(), OP_RESTORE, "the 0x31 starts at the restore address");
    code.push(0x31);
    assert_eq!(code.len(), OP_FALLTHROUGH);
    // Fall-through: a second window, then the end.
    code.push(0x30);
    code.push(0x04);
    code.extend_from_slice(&4u16.to_le_bytes());
    code.push(0x31);
    code.push(0x06);
    assert_eq!(code.len(), OP_OPEN_TARGET);
    // 0x38 <entry 0> <text 5 "open.box">, 0x06.
    code.push(0x38);
    code.extend_from_slice(&[0x10, 0x00, 0x00, 0x00, 0x00]);
    code.push(0x04);
    code.extend_from_slice(&5u16.to_le_bytes());
    code.push(0x06);
    assert_eq!(code.len(), OP_END_TARGET);
    code.push(0x06);
    code
}

/// A mounted OP-prompt game directory: `t.box/t0.txt` is the `pro00`
/// stand-in, `ev0000.box` the numeric slot `0x41f74d` opens and `open.box`
/// the container the first option's `0x38` names.
fn op_prompt_fixture(tag: &str) -> (PathBuf, Vec<u8>) {
    let code = op_prompt_script();
    let ev_box = box_container_entries(&[("ev0000.txt", script_body(&[0x06], &[]))]);
    let open_box = box_container_entries(&[("open00.txt", script_body(&[0x06], &[]))]);
    let dir = game_dir_with(
        tag,
        &code,
        &OP_PROMPT_STRINGS,
        &[("ev0000.box", &ev_box), ("open.box", &open_box)],
    );
    (dir, code)
}

/// Step a fresh machine into the OP window and push `ev0000` above it the
/// way `Office`'s second frame does (`0x41f74d` -> `0x402334` -> slot 0).
fn op_prompt_with_ev0000(
    code: &[u8],
    mount: &crysirror_aoi::archive::Mount,
    host: &mut RecordingHost,
) -> Machine {
    let mut machine = Machine::load(synthetic(code, &OP_PROMPT_STRINGS)).expect("load the prompt");
    assert_eq!(
        machine
            .step(host, NO_INPUT, 32, mount, CLIENT)
            .expect("the script reaches its OP window"),
        VmYield::WaitForInput,
        "the window owns the frame until a confirmation"
    );
    let message = machine.message().expect("0x31 allocated the MessageWnd task");
    assert_eq!(message.restore(), OP_RESTORE as u32, "code_base + cursor - 1");
    let targets: Vec<u32> = message
        .choices()
        .iter()
        .map(|choice| choice.address)
        .collect();
    assert_eq!(
        targets,
        [OP_OPEN_TARGET as u32, OP_END_TARGET as u32],
        "the 0x33 targets are offsets in this script"
    );
    assert!(
        machine
            .open_numeric_script(0xffff_0000, 0, mount)
            .expect("slot 0 opens ev0000"),
        "pro00 registered ev0000.box in slot 0"
    );
    assert_eq!(machine.depth(), 2, "ev0000 sits above pro00");
    assert!(
        machine.script().label.ends_with("ev0000.txt"),
        "the top frame is the numeric slot script: {}",
        machine.script().label
    );
    machine
}

/// The OP prompt keeps its own frame after `ev0000` enters: the confirmation
/// rewrites the producing script's cursor (`0x403006`), not the top frame.
///
/// `0x31` stores `code_base + cursor - 1` (`0x403df3`) and `0x33` stores
/// absolute offsets; both belong to the script task that allocated the
/// `MessageWnd`. `Office`'s second frame opens the numeric slot script while
/// the window waits (`0x41f74d`), so the top frame differs from the producer.
/// Retail evidence: `pro00`'s targets `0x18e`/`0x1a0` decode in `ev0000` as
/// the value tag `0x00` at `ev0000[0x192]` (after the `0x40` at `0x191`) and
/// the undefined opcode `0x00` at `ev0000[0x1a0]`.
///
/// A tap on the window (outside every option row) confirms index 0, so the
/// script continues at its own first target — the `0x38` that opens
/// `open.box/open00.txt`. The `AOIVMS8` snapshot carries the producing
/// frame, so a restore confirms into the same frame.
#[test]
fn aoi_op_prompt_advances_after_ev0000_enters() {
    let (dir, code) = op_prompt_fixture("op-advance");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut host = RecordingHost::new();
    let mut machine = op_prompt_with_ev0000(&code, &mount, &mut host);
    let bytes = machine.snapshot();

    // A pointer tap is `MK_LBUTTON` (1), inside the `0x1403` confirm mask;
    // (0,0) is outside every row, so the default index 0 applies.
    let tap = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::MOUSE_LEFT,
        pointer_x: 0,
        pointer_y: 0,
    };
    assert_eq!(
        machine
            .step(&mut host, tap, 64, &mount, CLIENT)
            .expect("the confirmation resumes pro00 at its own option target"),
        VmYield::Halted,
        "pro00 ran its 0x38 and the code section out; ev0000 was not rerouted"
    );
    assert_eq!(machine.depth(), 1, "ev0000 ends and pops back to pro00");
    assert!(machine.halted());
    assert!(
        machine
            .opened()
            .iter()
            .any(|label| label.ends_with("open.box/open00.txt")),
        "the confirmation continued at pro00's 0x29 target, not the fall-through: {:?}",
        machine.opened()
    );

    // `AOIVMS8` serializes the window's producing frame: the restored machine
    // confirms into pro00 instead of the frame pushed above it.
    let mut restored = Machine::load(synthetic(&code, &OP_PROMPT_STRINGS)).expect("load again");
    let mut restored_host = RecordingHost::new();
    assert_eq!(
        restored
            .step(&mut restored_host, NO_INPUT, 32, &mount, CLIENT)
            .expect("the replay reaches the window"),
        VmYield::WaitForInput
    );
    assert!(
        restored
            .open_numeric_script(0xffff_0000, 0, &mount)
            .expect("the replay opens ev0000")
    );
    restored.restore(&bytes).expect("restore the mid-window snapshot");
    let message = restored.message().expect("the window survives the restore");
    assert_eq!(message.restore(), OP_RESTORE as u32);
    assert_eq!(message.owner(), 0, "the producing frame is serialized");
    assert_eq!(
        restored
            .step(&mut restored_host, tap, 64, &mount, CLIENT)
            .expect("the restored confirmation resumes pro00"),
        VmYield::Halted
    );
    assert!(
        restored
            .opened()
            .iter()
            .any(|label| label.ends_with("open.box/open00.txt")),
        "the restored machine continued at pro00's target: {:?}",
        restored.opened()
    );
    eprintln!(
        "aoi message: OP prompt advanced after ev0000 entered at restore {OP_RESTORE:#x}, \
         opened {:?}",
        machine.opened()
    );
    fs::remove_dir_all(&dir).ok();
}

/// A row hit follows the same rule: option 1 is the retail `0x1a0` end target
/// in the producing script, so it stops `pro00` even with `ev0000` above it.
#[test]
fn aoi_op_choice_row_targets_the_producing_frame() {
    let (dir, code) = op_prompt_fixture("op-choice");
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut host = RecordingHost::new();
    let mut machine = op_prompt_with_ev0000(&code, &mount, &mut host);
    let rows = machine
        .message()
        .expect("the window is open")
        .option_rows()
        .to_vec();
    let (x, y) = rect_center(&rows[1]);
    assert_eq!(
        machine
            .step(&mut host, press(x, y), 64, &mount, CLIENT)
            .expect("the row hit resumes pro00 at its own option target"),
        VmYield::Halted,
        "pro00 continued at its 0x33 target (0x06) instead of the fall-through window"
    );
    assert!(machine.halted());
    assert!(
        !machine
            .opened()
            .iter()
            .any(|label| label.ends_with("open.box/open00.txt")),
        "the end option does not open open.box: {:?}",
        machine.opened()
    );
    eprintln!("aoi message: OP row 1 hit ended pro00 at {OP_END_TARGET:#x}");
    fs::remove_dir_all(&dir).ok();
}

/// A host face published under [`MESSAGE_FACE`] is used verbatim: the
/// fallback only fires when the catalogue has no answer.
#[test]
fn aoi_message_face_resolves_the_published_alias() {
    let code = message_fixture_code();
    let strings = MESSAGE_FIXTURE_STRINGS;
    let dir = game_dir("message-face", &code, &strings);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut machine = Machine::load(synthetic(&code, &strings)).expect("load");
    let face = crysirror_aoi::native::MESSAGE_FACE;
    let mut host = RecordingHost::new().with_face(face);
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
            .expect("the script reaches its message window"),
        VmYield::WaitForInput
    );
    let texts = message_text_fonts(&host);
    assert!(!texts.is_empty(), "the window published its rows");
    for (_, font, _) in &texts {
        assert_eq!(font, face, "the published catalogue alias is drawn");
    }
    assert!(
        host.logs().is_empty(),
        "a bound alias logs no substitution: {:?}",
        host.logs()
    );
    fs::remove_dir_all(&dir).ok();
}

/// A host without a font catalogue fails by name when the window opens —
/// the adapter never invents a face.
#[test]
fn aoi_message_face_without_font_catalogue_fails_by_name() {
    let code = message_fixture_code();
    let strings = MESSAGE_FIXTURE_STRINGS;
    let dir = game_dir("message-no-catalogue", &code, &strings);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut machine = Machine::load(synthetic(&code, &strings)).expect("load");
    let mut host = RecordingHost::new().without_font_catalogue();
    let error = machine
        .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
        .expect_err("the window must not open without a face");
    let text = format!("{error:#}");
    assert!(
        text.contains("font catalogue"),
        "the refusal names the missing capability: {text}"
    );
    assert!(machine.message().is_none());
    fs::remove_dir_all(&dir).ok();
}

/// `0x31` with no accumulated text fails by name; no empty window opens.
///
/// The native `0x31` takes the buffer, speaker and voice handles the earlier
/// instructions filled (`0x407b0d`–`0x407b21`); with none, a window would be
/// a fabricated frame, so the machine names the opcode, the task and the
/// empty buffer instead.
#[test]
fn aoi_message_window_without_text_fails_by_name() {
    let code = [0x31u8];
    let dir = game_dir("message-empty", &code, &[]);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut machine = Machine::load(synthetic(&code, &[])).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 8, &mount, CLIENT)
        .expect_err("0x31 must not fabricate an empty message window");
    let text = format!("{error:#}");
    assert!(
        text.contains("0x31"),
        "the refusal names the opcode: {text}"
    );
    assert!(
        text.contains("MessageWnd"),
        "the refusal names the task: {text}"
    );
    assert!(
        text.contains("no accumulated text"),
        "the refusal names the empty buffer: {text}"
    );
    assert!(machine.message().is_none());
    assert!(
        host.commands().is_empty(),
        "no window is presented: {:?}",
        host.commands()
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x05`, two `0x33` options and one `0x30` line, then a `0x31` window whose
/// option targets run different audio commands:
///
/// * option 0 (`0x1a`) jumps to `0x29`: `0x41` stops BGM (channel 0);
/// * option 1 (`0x1f`) jumps to `0x2f`: `0x42` plays SE 7 (channel 1).
///
/// Both paths end at the `0x06 0x06` pair at `0x3b`, so the resumed address
/// is observable from the commands alone.
fn choice_dispatch_fixture_code() -> Vec<u8> {
    let mut code = vec![0x05u8];
    for (target, text) in [(0x001au32, 0u16), (0x001f, 1)] {
        code.push(0x33);
        code.extend_from_slice(&target.to_le_bytes());
        code.push(0x04);
        code.extend_from_slice(&text.to_le_bytes());
        code.push(0x01);
        code.push(0x01);
    }
    code.push(0x30);
    code.push(0x04);
    code.extend_from_slice(&2u16.to_le_bytes());
    assert_eq!(code.len(), 0x19, "the 0x31 starts at 0x19");
    code.push(0x31);
    assert_eq!(code.len(), 0x1a, "option 0 resumes at 0x1a");
    code.push(0x02);
    code.extend_from_slice(&0x0029u32.to_le_bytes());
    assert_eq!(code.len(), 0x1f, "option 1 resumes at 0x1f");
    code.push(0x02);
    code.extend_from_slice(&0x002fu32.to_le_bytes());
    assert_eq!(code.len(), 0x24, "the fall-through jump starts at 0x24");
    code.push(0x02);
    code.extend_from_slice(&0x003bu32.to_le_bytes());
    assert_eq!(code.len(), 0x29, "the stop path starts at 0x29");
    code.push(0x41);
    code.push(0x02);
    code.extend_from_slice(&0x003bu32.to_le_bytes());
    assert_eq!(code.len(), 0x2f, "the play path starts at 0x2f");
    code.push(0x42);
    code.push(0x10);
    code.extend_from_slice(&7u32.to_le_bytes());
    code.push(0x02);
    code.extend_from_slice(&0x003bu32.to_le_bytes());
    assert_eq!(code.len(), 0x3a, "the shared terminator starts at 0x3b");
    code.push(0x06);
    code.push(0x06);
    code.push(0x06);
    code
}

const CHOICE_FIXTURE_STRINGS: [&str; 3] = ["opt one", "opt two", "line one"];

fn left_tap(x: i32, y: i32) -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::MOUSE_LEFT,
        pointer_x: x,
        pointer_y: y,
    }
}

/// Boot one choice fixture and open its message window; the caller keeps the
/// fixture directory for cleanup.
fn open_choice_window(
    tag: &str,
) -> (
    PathBuf,
    Vec<u8>,
    crysirror_aoi::archive::Mount,
    Machine,
    RecordingHost,
) {
    let code = choice_dispatch_fixture_code();
    let strings = CHOICE_FIXTURE_STRINGS;
    let dir = game_dir(tag, &code, &strings);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut machine = Machine::load(synthetic(&code, &strings)).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 16, &mount, CLIENT)
            .expect("the script reaches its message window"),
        VmYield::WaitForInput
    );
    (dir, code, mount, machine, host)
}

/// `0x4084cd`–`0x4087be`: each `0x33` label is its own panel row; a left
/// press on row `i` sends `i` to the parent (`0x4087e5`) and the script
/// resumes at `interp+0xf0[i]` (`0x403006`).
#[test]
fn aoi_message_choice_rows_resume_at_the_tapped_option() {
    for (index, stop_expected) in [(0usize, true), (1, false)] {
        let (dir, _code, mount, mut machine, mut host) =
            open_choice_window(&format!("choice-{index}"));
        let message = machine.message().expect("the window opened");
        assert_eq!(
            message.option_rows().len(),
            2,
            "one model row per 0x33 label"
        );
        let rows: Vec<String> = message
            .choices()
            .iter()
            .map(|choice| choice.text.clone())
            .collect();
        assert_eq!(rows, ["opt one", "opt two"]);
        let row = message.option_rows()[index];
        host.take();
        assert_eq!(
            machine
                .step(&mut host, left_tap(row.x + 2, row.y + 2), 16, &mount, CLIENT)
                .expect("the row tap resumes the script"),
            VmYield::Halted,
            "the option target runs to the shared terminator"
        );
        assert!(machine.message().is_none(), "the window closed");
        let stopped = host
            .commands()
            .iter()
            .any(|command| matches!(command, Command::StopAudio { channel: 0 }));
        let played = host.commands().iter().any(|command| {
            matches!(
                command,
                Command::PlayAudio {
                    channel: 1,
                    ..
                }
            )
        });
        assert_eq!(
            (stopped, played),
            (stop_expected, !stop_expected),
            "option {index} resumed at its own address; commands: {:?}",
            host.commands()
        );
        fs::remove_dir_all(&dir).ok();
    }
}

/// `0x403ff1` (`interp+0x118 >= 0x0a`): the choice table holds ten entries;
/// an eleventh `0x33` fails by name instead of growing the table.
#[test]
fn aoi_message_choice_table_over_the_limit_fails_by_name() {
    let strings: Vec<String> = (0..11).map(|index| format!("opt {index}")).collect();
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let mut code = vec![0x05u8];
    for (index, _) in strings.iter().enumerate() {
        code.push(0x33);
        code.extend_from_slice(&(0x0100u32 + index as u32).to_le_bytes());
        code.push(0x04);
        code.extend_from_slice(&(index as u16).to_le_bytes());
        code.push(0x01);
        code.push(0x01);
    }
    let dir = game_dir("choice-limit", &code, &refs);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount");
    let mut machine = Machine::load(synthetic(&code, &refs)).expect("load");
    let mut host = RecordingHost::new();
    let error = machine
        .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
        .expect_err("an 11th choice must not enter the table");
    let text = format!("{error:#}");
    assert!(text.contains("11th choice"), "{text}");
    assert!(text.contains("0x403ff1"), "the refusal cites the bound: {text}");
    assert!(machine.message().is_none());
    fs::remove_dir_all(&dir).ok();
}

/// `0x408484`–`0x4084aa`: a held skip key — `_AgsKeyCnt & 0x2000` (Ctrl) or
/// `_AgsKeyCnt & 0x2` (right button) — closes the window with the clamped
/// default index 0; no separate skip state exists.
#[test]
fn aoi_held_skip_keys_close_the_message_window() {
    // Ctrl held: `_AgsKeyCnt & 0x2000`.
    let (dir, _code, mount, mut machine, mut host) = open_choice_window("skip-ctrl");
    let ctrl = InputFrame {
        buttons_down: buttons::CTRL,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };
    host.take();
    assert_eq!(
        machine
            .step(&mut host, ctrl, 16, &mount, CLIENT)
            .expect("the held Ctrl closes the window"),
        VmYield::Halted,
        "the default option 0 resumes at 0x1a and ends"
    );
    assert!(machine.message().is_none());
    assert!(
        host.commands()
            .iter()
            .any(|command| matches!(command, Command::StopAudio { channel: 0 })),
        "the clamped default index 0 resumed: {:?}",
        host.commands()
    );
    assert!(
        !host.commands().iter().any(|command| matches!(
            command,
            Command::PlayAudio {
                channel: 1,
                ..
            }
        )),
        "index 1 was not selected: {:?}",
        host.commands()
    );
    fs::remove_dir_all(&dir).ok();

    // Right button held: `_AgsKeyCnt & 0x2`.
    let (dir, _code, mount, mut machine, mut host) = open_choice_window("skip-right");
    let right = InputFrame {
        buttons_down: buttons::MOUSE_RIGHT,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };
    assert_eq!(
        machine
            .step(&mut host, right, 16, &mount, CLIENT)
            .expect("the held right button closes the window"),
        VmYield::Halted
    );
    assert!(machine.message().is_none());
    fs::remove_dir_all(&dir).ok();
}

/// The skip masks are exactly `0x2000`/`0x2`: another held key (Shift,
/// `_AgsKeyCnt & 0x200`) leaves the window up. The native close tests the
/// three readings (`_AgsKeyTrg & 0x401`, `Cnt & 0x2000`, `Cnt & 0x2`), not
/// any held key.
#[test]
fn aoi_held_shift_does_not_close_the_message() {
    let (dir, _code, mount, mut machine, mut host) = open_choice_window("skip-shift");
    let shift = InputFrame {
        buttons_down: buttons::SHIFT,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };
    host.take();
    assert_eq!(
        machine
            .step(&mut host, shift, 16, &mount, CLIENT)
            .expect("an unrelated hold is consumed"),
        VmYield::WaitForInput
    );
    assert!(machine.message().is_some(), "the window stays up");
    assert!(host.commands().is_empty(), "nothing was resumed");
    fs::remove_dir_all(&dir).ok();
}

/// Build a message script with `lines` `0x30` rows and its `0x31` window.
fn backlog_script(lines: usize) -> (Vec<u8>, Vec<String>) {
    let strings: Vec<String> = (0..lines).map(|index| format!("line {index:02}")).collect();
    let mut code = vec![0x05u8];
    for index in 0..lines {
        code.push(0x30);
        code.push(0x04);
        code.extend_from_slice(&(index as u16).to_le_bytes());
    }
    code.push(0x31);
    (code, strings)
}

/// Boot a backlog fixture, open its message window and click the `mes_a05`
/// log button; returns the machine with the `LogWnd` open.
fn open_backlog_window(
    tag: &str,
    lines: usize,
) -> (PathBuf, crysirror_aoi::archive::Mount, Machine, RecordingHost) {
    let (code, strings) = backlog_script(lines);
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let dir = game_dir(tag, &code, &refs);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut machine = Machine::load(synthetic(&code, &refs)).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 64, &mount, CLIENT)
            .expect("the script reaches its message window"),
        VmYield::WaitForInput
    );
    let button = crysirror_aoi::native::MESSAGE_LOG_BUTTON;
    host.take();
    assert_eq!(
        machine
            .step(
                &mut host,
                left_tap(button.x + 4, button.y + 4),
                16,
                &mount,
                CLIENT
            )
            .expect("the log button opens 0x401217"),
        VmYield::WaitForInput,
        "the log window owns the frame"
    );
    (dir, mount, machine, host)
}

fn host_text_rows(host: &RecordingHost) -> Vec<String> {
    host.commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// `0x401217` (`LogWnd`): the `mes_a05` hit opens the session history, the
/// first page shows `0x14` rows and the message window stays underneath; the
/// `AOIVMS8` snapshot carries the open window and the history.
#[test]
fn aoi_backlog_window_pages_the_session_history() {
    let (dir, _mount, mut machine, mut host) = open_backlog_window("backlog", 25);
    assert_eq!(
        machine.ground().log().len(),
        26,
        "25 0x30 rows plus the 0x446810 spacer"
    );
    assert_eq!(
        machine.ground().log()[0], "line 00",
        "0x408859 appends the window's rows at open"
    );
    let window = machine.log_window().expect("0x401217 opened");
    assert_eq!(window.top(), 0);
    assert_eq!(
        window.visible().len(),
        crysirror_aoi::native::LOG_VISIBLE_LINES
    );
    assert_eq!(window.visible()[0], "line 00");
    let rows = host_text_rows(&host);
    assert_eq!(
        rows.len(),
        crysirror_aoi::native::LOG_VISIBLE_LINES,
        "one shared-text row per visible line: {rows:?}"
    );
    assert_eq!(rows[0], "line 00");
    assert!(
        machine.message().is_some(),
        "the MessageWnd stays open under the log window"
    );

    // The AOIVMS8 snapshot carries the history and the open window.
    let bytes = machine.snapshot();
    let mut restored =
        Machine::load(machine.script().clone()).expect("load the same script again");
    restored
        .restore(&bytes)
        .expect("restore the mid-window snapshot");
    let window = restored.log_window().expect("the log window survives");
    assert_eq!(window.top(), 0);
    assert_eq!(window.visible()[0], "line 00");
    assert_eq!(restored.ground().log().len(), 26);

    // The native close is `_AgsKeyTrg & 0x1002` (`0x401bc7`).
    host.take();
    let close = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::MOUSE_RIGHT,
        pointer_x: 0,
        pointer_y: 0,
    };
    assert_eq!(
        machine
            .step(&mut host, close, 16, &_mount, CLIENT)
            .expect("the right/Esc trigger closes the log window"),
        VmYield::WaitForInput,
        "the close frame belongs to the log window"
    );
    assert!(machine.log_window().is_none());
    assert!(
        machine.message().is_some(),
        "the message window re-reads the next frame"
    );
    assert_eq!(
        host.commands()
            .iter()
            .filter(|command| matches!(command, Command::RemoveVisual { .. }))
            .count(),
        crysirror_aoi::native::LOG_VISIBLE_LINES,
        "the page rows leave the scene at 0x401253"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The log button is a left-press target: the same pointer without a trigger
/// opens nothing.
#[test]
fn aoi_backlog_button_needs_a_left_press() {
    let (code, strings) = backlog_script(3);
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let dir = game_dir("backlog-no-press", &code, &refs);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount");
    let mut machine = Machine::load(synthetic(&code, &refs)).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 32, &mount, CLIENT)
            .expect("the message opens"),
        VmYield::WaitForInput
    );
    let button = crysirror_aoi::native::MESSAGE_LOG_BUTTON;
    let over = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: button.x + 4,
        pointer_y: button.y + 4,
    };
    host.take();
    assert_eq!(
        machine
            .step(&mut host, over, 16, &mount, CLIENT)
            .expect("the idle frame is consumed"),
        VmYield::WaitForInput
    );
    assert!(machine.log_window().is_none(), "no window without a press");
    assert!(
        host.commands().is_empty(),
        "the idle frame submits nothing: {:?}",
        host.commands()
    );
    fs::remove_dir_all(&dir).ok();
}

/// The `mes_a05` hit rectangle is the `MESSAGE_LOG_BUTTON` model (canvas
/// 552..640 x 312..336); a left press one pixel outside confirms the window
/// instead of opening `0x401217` (`0x408052`: the close mask runs after the
/// button dispatch chain).
#[test]
fn aoi_log_key_misses_just_outside_the_button_rect() {
    let (code, strings) = backlog_script(3);
    let refs: Vec<&str> = strings.iter().map(String::as_str).collect();
    let dir = game_dir("backlog-outside", &code, &refs);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount");
    let mut machine = Machine::load(synthetic(&code, &refs)).expect("load");
    let mut host = RecordingHost::new();
    assert_eq!(
        machine
            .step(&mut host, NO_INPUT, 32, &mount, CLIENT)
            .expect("the message opens"),
        VmYield::WaitForInput
    );
    assert!(machine.message().is_some());
    let button = crysirror_aoi::native::MESSAGE_LOG_BUTTON;
    let outside = left_tap(button.x - 1, button.y + button.height as i32 / 2);
    machine
        .step(&mut host, outside, 16, &mount, CLIENT)
        .expect("the press confirms the message window");
    assert!(
        machine.log_window().is_none(),
        "a press outside the rect opens nothing"
    );
    assert!(
        machine.message().is_none(),
        "the same press is the 0x1403 confirm"
    );
    fs::remove_dir_all(&dir).ok();
}

/// The history struct `0x4010de` fills round-trips through the `0x44450`
/// block at `+0x3f5ec`: the save image carries the lines, so a load restores
/// the save-time history instead of the live one.
#[test]
fn aoi_ground_block_round_trips_the_history() {
    let mut ground = Ground::default();
    ground.append_log("第一行 (first)");
    ground.append_log("second line");
    ground.append_log(" ");
    let block = ground.to_block().expect("the block serialises");
    let saved = Ground::from_block(&block).expect("the block reads back");
    assert_eq!(
        saved.log(),
        ground.log(),
        "the characters, cursor and offset table survive the image"
    );

    let empty = Ground::default();
    let restored = Ground::from_block(&empty.to_block().expect("empty block")).expect("empty read");
    assert!(
        restored.log().is_empty(),
        "no append leaves the marker and table zeroed"
    );

    // A later append on the live ground must not leak into the saved image:
    // the load restores the rows the image carried.
    ground.append_log("third line");
    let restored = Ground::from_block(&block).expect("the earlier image reads back");
    assert_eq!(restored.log().len(), 3, "three saved lines, not the live four");
}

/// `0x422d0e` frame 1 (`arg == -1`) clears the `0x11114` dwords from
/// `ground+0x33a0` (`0x422db0`), which covers the history struct at
/// `ground+0x3f5ec`: a new game starts with an empty log.
#[test]
fn aoi_new_game_clears_the_history() {
    let mut ground = Ground::default();
    ground.append_log("stale line");
    assert_eq!(ground.log(), ["stale line"]);
    ground.reset_for_new_game();
    assert!(
        ground.log().is_empty(),
        "0x422db0 clears the history together with the record table"
    );
}

/// `0x401d7e`/`0x401dbf`: the `log_a03` page keys scroll `0x14` lines and
/// the arrow keys scroll one line (`log_a05`/`log_a06`).
#[test]
fn aoi_backlog_page_keys_scroll_by_the_native_step() {
    let (dir, mount, mut machine, mut host) = open_backlog_window("backlog-page", 45);
    assert_eq!(machine.ground().log().len(), 46, "45 rows plus the spacer");
    let page_down = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::PAGE_DOWN,
        pointer_x: 0,
        pointer_y: 0,
    };
    let page_up = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::PAGE_UP,
        pointer_x: 0,
        pointer_y: 0,
    };
    let line_down = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::DOWN,
        pointer_x: 0,
        pointer_y: 0,
    };
    let line_up = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::UP,
        pointer_x: 0,
        pointer_y: 0,
    };
    let top = |machine: &Machine| machine.log_window().expect("open").top();

    machine
        .step(&mut host, page_down, 16, &mount, CLIENT)
        .expect("one page down");
    assert_eq!(top(&machine), crysirror_aoi::native::LOG_PAGE_STEP);
    assert_eq!(
        machine.log_window().expect("open").visible()[0],
        "line 20",
        "the page lands on the native 0x14 step"
    );
    machine
        .step(&mut host, page_up, 16, &mount, CLIENT)
        .expect("one page up");
    assert_eq!(top(&machine), 0);
    machine
        .step(&mut host, line_down, 16, &mount, CLIENT)
        .expect("one line down");
    assert_eq!(top(&machine), 1);
    assert_eq!(machine.log_window().expect("open").visible()[0], "line 01");
    machine
        .step(&mut host, line_up, 16, &mount, CLIENT)
        .expect("one line up");
    assert_eq!(top(&machine), 0);
    fs::remove_dir_all(&dir).ok();
}

/// `_AgsexScroolBarPoint` (`0x10002f50`) clamps the top line to
/// `0..=total-visible`; over-scrolling holds the edge and never shows more
/// than `LOG_VISIBLE_LINES` rows.
#[test]
fn aoi_backlog_scroll_clamps_at_the_history_edges() {
    let (dir, mount, mut machine, mut host) = open_backlog_window("backlog-clamp", 45);
    let page_down = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::PAGE_DOWN,
        pointer_x: 0,
        pointer_y: 0,
    };
    let page_up = InputFrame {
        buttons_down: 0,
        buttons_pressed: crysirror_core::service::buttons::PAGE_UP,
        pointer_x: 0,
        pointer_y: 0,
    };
    for _ in 0..3 {
        machine
            .step(&mut host, page_down, 16, &mount, CLIENT)
            .expect("page down");
        assert_eq!(
            machine.log_window().expect("open").visible().len(),
            crysirror_aoi::native::LOG_VISIBLE_LINES
        );
    }
    assert_eq!(
        machine.log_window().expect("open").top(),
        26,
        "46 history rows - 20 visible"
    );
    assert_eq!(machine.log_window().expect("open").visible()[0], "line 26");
    for _ in 0..2 {
        machine
            .step(&mut host, page_up, 16, &mount, CLIENT)
            .expect("page up");
    }
    assert_eq!(machine.log_window().expect("open").top(), 0);
    machine
        .step(&mut host, page_up, 16, &mount, CLIENT)
        .expect("the top edge holds");
    assert_eq!(machine.log_window().expect("open").top(), 0);
    assert_eq!(machine.log_window().expect("open").visible()[0], "line 00");
    fs::remove_dir_all(&dir).ok();
}

/// `0x409d92` installs `_AgsTerritoryChangeEffect(0xb, 0xffff)`; the family
/// `0xa` fade ramps its strength by 2 per frame to `0xf` (`0x100120a3`) and
/// the territory tint carries the alpha, so the scroll fades in over eight
/// frames and holds.
#[test]
fn aoi_title_transition_ramps_the_territory_fade() {
    let dir = title_menu_fixture("transition");
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the boot hands over to the title"),
        VmYield::WaitForInput
    );
    host.take();
    let mut alphas = Vec::new();
    while vm
        .machine()
        .title()
        .map(crysirror_aoi::native::TitleTask::phase)
        == Some(TitlePhase::Scroll)
    {
        assert!(
            alphas.len() < 48,
            "the scroll runs 0x1e0 px at 10 px per frame"
        );
        assert_eq!(
            vm.step(&mut host, NO_INPUT, 8)
                .expect("one scroll frame"),
            VmYield::WaitForInput
        );
        let alpha = host
            .commands()
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::PutVisual { node, .. } => match &node.visual {
                    Visual::Sprite(sprite) if published_entry(sprite) == "tit_a00.iph" => {
                        Some(sprite.tint.0[3])
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("the scroll frame repaints the territory");
        alphas.push(alpha);
        host.take();
    }
    assert_eq!(alphas.len(), 48);
    assert_eq!(alphas[0], 0, "strength 0 on the first frame");
    assert_eq!(alphas[1], 34, "strength 2 of 0xf after one step");
    assert_eq!(alphas[7], 238, "strength 14 of 0xf on the eighth frame");
    assert_eq!(alphas[8], 255, "the ramp finished at 0xf");
    assert!(
        alphas.windows(2).all(|pair| pair[0] <= pair[1]),
        "the fade never steps back: {alphas:?}"
    );
    assert!(
        alphas[8..].iter().all(|&alpha| alpha == 255),
        "the fade holds once finished: {alphas:?}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// Only family `0xa` digit 1 is measured (`0x10011ff1`/`0x10012011`); other
/// effect words fail by name instead of guessing a fade.
#[test]
fn aoi_transition_rejects_unmeasured_effects() {
    use crysirror_aoi::native::Transition;
    let error = Transition::from_effect(0x14, 0xffff).expect_err("family 0x14 is not modelled");
    let text = format!("{error:#}");
    assert!(text.contains("family 0x14"), "{text}");
    let error = Transition::from_effect(0x0c, 0xffff).expect_err("digit 2 is not measured");
    let text = format!("{error:#}");
    assert!(text.contains("digit 2"), "{text}");
    let error = Transition::from_effect(-1, 0).expect_err("a negative effect word is refused");
    let text = format!("{error:#}");
    assert!(text.contains("negative"), "{text}");
}

/// The retail message heaps decode as GBK and the first-line references
/// resolve; the copy is read, never written.
///
/// Gated on `AOI_CENSUS_GAME`. No retail string is copied into this
/// repository: the assertions are structural (no replacement characters, one
/// fullwidth-space/fullwidth-question-mark prompt, the `!`-prefixed voice
/// reference resolving to an `.aog` entry).
#[test]
fn aoi_real_message_heaps_decode_as_gbk() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real message-heap replay");
            return;
        }
    };
    let mount =
        crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the retail copy");

    // `pro00.txt` carries the frozen OP prompt and its two options.
    let pro00 = mount
        .script("pro.box", "pro00.txt")
        .expect("the boot script pro.box/pro00.txt");
    let mut non_ascii = 0usize;
    let mut prompt = false;
    let mut containers = 0usize;
    for index in 0..pro00.strings.len() as u32 {
        let text = pro00.text(index).expect("every heap index resolves");
        assert!(
            !text.contains('\u{FFFD}'),
            "pro00 string {index} decodes with replacement characters"
        );
        if pro00.strings[index as usize].is_ascii() {
            if text == "open.box" {
                containers += 1;
            }
        } else {
            non_ascii += 1;
            if text.starts_with('\u{3000}') && text.ends_with('\u{FF1F}') {
                prompt = true;
            }
        }
    }
    assert!(
        non_ascii >= 3,
        "the OP prompt and both options are non-ASCII: {non_ascii}"
    );
    assert!(prompt, "no fullwidth prompt string in pro00's heap");
    assert_eq!(containers, 1, "the OP container name stays ASCII");

    // `ev0000.box` entry 2 is `ev0002.txt`: speaker lines plus `!`-prefixed
    // voice references the mount resolves to `.aog` entries.
    let ev0002 = mount
        .script_at("ev0000.box", 2)
        .expect("ev0002.txt is entry 2 of ev0000.box");
    let mut voice = None;
    for index in 0..ev0002.strings.len() as u32 {
        let text = ev0002.text(index).expect("every heap index resolves");
        assert!(
            !text.contains('\u{FFFD}'),
            "ev0002 string {index} decodes with replacement characters"
        );
        if text.starts_with('!') {
            voice.get_or_insert(text);
        }
    }
    let voice = voice.expect("ev0002 carries voice references");
    let path = mount
        .voice_path(&voice)
        .expect("the voice reference resolves");
    assert!(
        path.relative().starts_with("__aoi/") && path.relative().ends_with(".aog"),
        "the voice resolves to its archived .aog entry: {}",
        path.relative()
    );
    eprintln!(
        "aoi message: pro00 non_ascii={non_ascii} prompt={prompt} ev0002 voice={} -> {}",
        voice,
        path.relative()
    );
}

/// The retail `GameStart` chain reaches `pro00`'s `MessageWnd`: the frozen OP
/// prompt stands with its two option restore addresses.
///
/// Gated on `AOI_CENSUS_GAME`; the copy is read, never written. The title
/// chain runs first from `end000.box/end000.txt`, the first entry dispatches
/// `GameStart`, and the same adapter step runs `pro00`/`pro03` into the `0x31`
/// window. The prompt text itself is not copied into this repository; its
/// decoded spelling is asserted structurally in
/// `aoi_real_message_heaps_decode_as_gbk`.
#[test]
fn aoi_real_game_start_reaches_the_op_prompt() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the real OP-prompt replay");
            return;
        }
    };
    let config = Config {
        root: dir.display().to_string(),
        container: "end000.box".to_string(),
        entry: "end000.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail copy");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting boot script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    let (tx, ty) = rect_center(&vm.machine().title().expect("title").panel().entries()[0].extent);
    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: tx,
        pointer_y: ty,
    };
    let yielded = vm
        .step(&mut host, click, 100_000)
        .expect("GameStart runs pro00/pro03 into the 0x31 window");
    assert_eq!(
        yielded,
        VmYield::WaitForInput,
        "the window owns the session"
    );
    let message = vm
        .machine()
        .message()
        .expect("pro00 allocated the MessageWnd task");
    assert_eq!(
        message.restore(),
        0x18d,
        "pro00's 0x31 offset (code_base + cursor - 1)"
    );
    assert_eq!(
        message.choices().len(),
        2,
        "two 0x33 entries: {:?}",
        message.choices()
    );
    assert_eq!(message.choices()[0].address, 0x18e);
    assert_eq!(message.choices()[1].address, 0x1a0);
    assert_eq!(
        message.lines().len(),
        1,
        "the prompt is the only 0x30 row; the two option labels live in their own buffer \
         (0x403f26): {:?}",
        message.lines()
    );
    assert!(
        message
            .lines()
            .last()
            .is_some_and(|line| line.starts_with('\u{3000}')),
        "the prompt keeps its fullwidth opening space"
    );
    eprintln!(
        "aoi message: retail GameStart reached the MessageWnd at restore {:#x}, {} rows, \
         options {:?}",
        message.restore(),
        message.lines().len(),
        message
            .choices()
            .iter()
            .map(|choice| choice.address)
            .collect::<Vec<_>>()
    );
}

/// The retail delivery configuration boots the title first: detection names
/// the native `GameStart` script (`pro.box/pro00.txt`), which frame 2 of
/// `GameStart` opens (`0x422d72`), not a startup script. The session hands
/// over to the `Title` task, and the poll's dispatch runs `pro00`, whose
/// `0x38` opens `pro03`; its three `0x70` ground-record rows then write the
/// session table and the OP `MessageWnd` opens.
///
/// Before this pin the adapter replayed `pro00` at startup, `pro03` reached
/// `0x70` before the title session existed and the boot died with the
/// named "no title panel" refusal. Gated on `AOI_CENSUS_GAME`; the copy is
/// read, never written.
#[test]
fn aoi_retail_boot_config_starts_at_the_title() {
    let dir = match crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the retail boot-config replay");
            return;
        }
    };
    let config = Config {
        root: dir.display().to_string(),
        container: "pro.box".to_string(),
        entry: "pro00.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail copy");
    let mut host = RecordingHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 100_000)
            .expect("the native startup hands the session to the title"),
        VmYield::WaitForInput
    );
    assert_eq!(
        vm.machine().executed(),
        0,
        "pro00 must not execute before the title"
    );
    assert!(vm.machine().halted());
    let title = vm.machine().title().expect("the title task runs");
    assert_eq!(title.phase(), TitlePhase::Scroll);
    assert_eq!(title.territory().entry, "tit_a00.iph");
    assert_eq!(
        (title.territory().width, title.territory().height),
        (640, 1440),
        "the decoded title surface: {:?}",
        title.territory()
    );
    let frames = drive_title_to_poll(&mut vm, &mut host);

    let (tx, ty) = rect_center(&vm.machine().title().expect("title").panel().entries()[0].extent);
    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: tx,
        pointer_y: ty,
    };
    assert_eq!(
        vm.step(&mut host, click, 100_000)
            .expect("GameStart runs pro00/pro03 after the title session"),
        VmYield::WaitForInput,
        "the OP window owns the session"
    );
    assert_eq!(
        vm.machine().ground().records().len(),
        3,
        "pro03's three 0x70 rows write the session ground table: {:?}",
        vm.machine().ground().records()
    );
    let message = vm
        .machine()
        .message()
        .expect("pro00 allocated the MessageWnd task");
    assert_eq!(
        message.restore(),
        0x18d,
        "pro00's 0x31 offset (code_base + cursor - 1)"
    );
    assert_eq!(
        message
            .choices()
            .iter()
            .map(|choice| choice.address)
            .collect::<Vec<_>>(),
        [0x18e, 0x1a0],
        "the frozen OP options"
    );
    eprintln!(
        "aoi native: retail boot config parked pro00, title after {frames} frames, then \
         pro00/pro03 wrote {} ground rows and opened the window at {:#x}",
        vm.machine().ground().records().len(),
        message.restore()
    );
}

/// A synthesized `0x44450` ground block with a position-dependent pattern, so
/// a shifted or truncated copy cannot compare equal.
fn synthetic_ground() -> Vec<u8> {
    (0..GROUND_BLOCK_LEN)
        .map(|index| {
            ((index as u32).wrapping_mul(37) ^ (index as u32) >> 7).wrapping_add(index as u32 / 3)
                as u8
        })
        .collect()
}

/// In-memory `ClientStorage` double. `write_atomic` swaps one file in a single
/// step; `reject_after(n)` refuses every write after the first `n`, which is
/// how a host-side failure mid-export is modelled.
#[derive(Default)]
struct SessionSaveStorage {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    reject_limit: Mutex<Option<usize>>,
}

impl SessionSaveStorage {
    fn bytes(&self, relative: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .expect("test storage lock")
            .get(relative)
            .cloned()
    }

    fn reject_after(&self, writes: usize) {
        *self.reject_limit.lock().expect("test storage lock") = Some(writes);
    }
}

impl ClientStorage for SessionSaveStorage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.bytes(path.relative())
            .ok_or(crysirror_core::Error::Unsupported("test storage read"))
    }

    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        let mut limit = self.reject_limit.lock().expect("test storage lock");
        if let Some(remaining) = limit.as_mut() {
            if *remaining == 0 {
                return Err(crysirror_core::Error::ReadOnly);
            }
            *remaining -= 1;
        }
        drop(limit);
        self.files
            .lock()
            .expect("test storage lock")
            .insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }

    fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
        self.files
            .lock()
            .expect("test storage lock")
            .remove(path.relative());
        Ok(())
    }

    fn list(&self, _mount: Mount, _dir: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// `dragon.dat` and the container inside `dragon.red` are the slot container
/// without the `0x94` XOR and without the `0x44450` length: the header is the
/// same 13 bytes, and the `ARead8\0\0` magic plus two header words precede the
/// `dragon.red` container.
#[test]
fn aoi_native_record_containers_roundtrip_dragon_dat_and_red() {
    let payload: Vec<u8> = (0..0x1234u32)
        .map(|index| (index.wrapping_mul(31) >> 3) as u8)
        .collect();
    let file = RecordContainer::encode(&payload).expect("encode the synthetic payload");
    assert_eq!(
        &file[..4],
        &(payload.len() as u32).to_le_bytes(),
        "the record container is not XORed"
    );
    let records = RecordContainer::decode(&file).expect("decode the record container");
    assert_eq!(records.payload(), payload.as_slice(), "byte-for-byte roundtrip");
    assert_eq!(records.header().decoded_len as usize, payload.len());
    assert_eq!(records.header().total_len as usize, file.len());
    assert_eq!(records.header().block_size as usize, 0x400);

    let red = RedSave::new([220, 200], records);
    let bytes = red.encode().expect("encode dragon.red");
    assert_eq!(&bytes[..8], RED_MAGIC.as_slice(), "ARead8 version marker");
    let back = RedSave::decode(&bytes).expect("decode dragon.red");
    assert_eq!(back.header, [220, 200], "the header words are preserved");
    assert_eq!(back.records().payload(), payload.as_slice());

    let session = SessionSave {
        dat: RecordContainer::from_payload(vec![0x33; 233]).expect("dragon.dat container"),
        red: back,
    };
    let round = session.round_trip().expect("the bundle round-trips");
    assert_eq!(round.dat.payload(), session.dat.payload());
    assert_eq!(round.red.header, session.red.header);
}

/// A corrupted or unsupported `dragon.red`/`dragon.dat` fails by name instead
/// of yielding a payload: the magic, the container length and the block
/// sub-codes are all checked.
#[test]
fn aoi_native_session_import_rejects_corruption_by_name() {
    let bundle = RedSave::new(
        [1, 2],
        RecordContainer::from_payload(vec![7u8; 100]).expect("container"),
    );
    let mut red = bundle.encode().expect("encode");
    red[0] = b'B';
    let error = RedSave::decode(&red).expect_err("the magic is checked first");
    assert!(
        format!("{error:#}").contains("ARead8"),
        "the failure names the version marker: {error:#}"
    );

    let truncated = &red[..10];
    let error = RedSave::decode(truncated).expect_err("ten bytes are not a header");
    assert!(format!("{error:#}").contains("16-byte ARead8 header"));

    // A block stream that runs past the container: `total_len` must equal the
    // file length (`0x4381c4`).
    let mut short = Vec::new();
    put_u32(&mut short, 0x339c);
    put_u32(&mut short, 20);
    put_u32(&mut short, 0x339c);
    short.push(0);
    short.push(0);
    let error = RecordContainer::decode(&short).expect_err("the declared total is wrong");
    assert!(format!("{error:#}").contains("declares 20 bytes"), "{error:#}");

    // The retail `dragon.dat`/`dragon.red` blocks use sub-codes 1 and 2, whose
    // bodies are unported; the decoder names the block and the sub-code.
    let mut compressed = Vec::new();
    put_u32(&mut compressed, 0x339c);
    put_u32(&mut compressed, 13 + 5 + 4);
    put_u32(&mut compressed, 0x339c);
    compressed.push(0);
    put_u32(&mut compressed, 4);
    compressed.push(1);
    compressed.extend_from_slice(&[0u8; 4]);
    let error = RecordContainer::decode(&compressed).expect_err("sub-code 1 is not ported");
    assert!(
        format!("{error:#}").contains("sub-code 1"),
        "the failure names the sub-code: {error:#}"
    );
}

/// The two session files commit one artifact at a time through the host's
/// atomic write; a rejected second write leaves the previous `dragon.dat`
/// untouched instead of truncating it.
#[test]
fn aoi_native_session_export_is_atomic_per_file() {
    let storage = SessionSaveStorage::default();
    let first = SessionSave {
        dat: RecordContainer::from_payload(vec![1u8; 64]).expect("dat"),
        red: RedSave::new(
            [220, 200],
            RecordContainer::from_payload(vec![2u8; 96]).expect("red"),
        ),
    };
    first.write(&storage).expect("first export");
    let old_dat = storage
        .bytes("dragon.sav/dragon.dat")
        .expect("dragon.dat is written");
    assert!(storage.bytes("dragon.sav/dragon.red").is_some());

    storage.reject_after(1);
    let second = SessionSave {
        dat: RecordContainer::from_payload(vec![9u8; 64]).expect("dat"),
        red: RedSave::new(
            [1, 1],
            RecordContainer::from_payload(vec![8u8; 96]).expect("red"),
        ),
    };
    let error = second.write(&storage).expect_err("the dat write is rejected");
    assert!(
        format!("{error:#}").contains("dragon.dat"),
        "the failure names the artifact: {error:#}"
    );
    assert_eq!(
        storage.bytes("dragon.sav/dragon.dat"),
        Some(old_dat),
        "a rejected write never clobbers the previous file"
    );
    let committed = storage
        .bytes("dragon.sav/dragon.red")
        .expect("the red write committed first");
    let decoded = RedSave::decode(&committed).expect("the committed red decodes");
    assert_eq!(decoded.header, [1, 1], "red committed in the same export");
}

/// A slot export goes through the same atomic path; a ground block of the
/// wrong length fails before any file is created.
#[test]
fn aoi_save_slot_export_is_atomic_and_rejects_a_bad_block() {
    let storage = SessionSaveStorage::default();
    let ground = synthetic_ground();
    let path = write_slot(&storage, 4, &ground).expect("write slot 4");
    assert_eq!(path.relative(), "dragon.sav/dragon04.dat");
    let stored = storage
        .bytes("dragon.sav/dragon04.dat")
        .expect("the slot file exists");
    assert_eq!(
        SlotContainer::decode(&stored).expect("decode").ground(),
        ground.as_slice()
    );

    let error = write_slot(&storage, 5, &ground[..16]).expect_err("a short block is refused");
    assert!(
        format!("{error:#}").contains("0x44450"),
        "the failure names the block length: {error:#}"
    );
    assert!(
        storage.bytes("dragon.sav/dragon05.dat").is_none(),
        "nothing is written for a rejected encode"
    );

    let error =
        SlotContainer::decode(&stored[..stored.len() - 1]).expect_err("a truncated slot");
    assert!(
        format!("{error:#}").contains("declares"),
        "the failure names the length mismatch: {error:#}"
    );
}

fn xor94(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|byte| byte ^ SLOT_XOR_KEY).collect()
}

/// A slot file is the container image XOR-`0x94` (write `0x408e38`, read
/// `0x408fca`); the stored form (`0x435450`) and the raw-copy block stream
/// (`0x438408`) both decode back to the ground block byte for byte.
///
/// The 13-byte header `{0x44450, total, block_size, flags}` is read at
/// `0x4381aa`; `total` is the file length (`0x4381c4`) and `0x409001`
/// requires the decoded length to be `0x44450`.
#[test]
fn aoi_save_slot_container_roundtrips_the_ground_block() {
    let ground = synthetic_ground();
    let file = SlotContainer::encode(&ground).expect("encode the synthetic ground block");
    assert_ne!(
        &file[..13],
        &ground[..13],
        "the on-disk image is XORed, not the plaintext header"
    );
    let slot = SlotContainer::decode(&file).expect("decode the encoded slot");
    assert_eq!(slot.ground(), ground.as_slice(), "byte-for-byte roundtrip");
    assert_eq!(slot.header().decoded_len as usize, GROUND_BLOCK_LEN);
    assert_eq!(slot.header().total_len as usize, file.len());
    assert_eq!(slot.header().block_size as usize, 0x400);
    assert_eq!(
        slot.header().flags,
        0,
        "raw blocks need no auxiliary buffer"
    );
    // `0x400`-byte raw-copy blocks cover the ground block: 273 full + 80.
    assert_eq!(file.len(), 13 + 274 * 5 + GROUND_BLOCK_LEN);

    // The native stored form (`0x435450`) carries the payload with no block
    // headers and decodes through the same entry point.
    let mut plain = Vec::with_capacity(13 + GROUND_BLOCK_LEN);
    plain.extend_from_slice(&(GROUND_BLOCK_LEN as u32).to_le_bytes());
    plain.extend_from_slice(&((13 + GROUND_BLOCK_LEN) as u32).to_le_bytes());
    plain.extend_from_slice(&0u32.to_le_bytes());
    plain.push(1);
    plain.extend_from_slice(&ground);
    let stored = SlotContainer::decode(&xor94(&plain)).expect("decode the stored form");
    assert_eq!(stored.ground(), ground.as_slice());
    assert_eq!(stored.header().flags, 1);
}

/// Structural mismatches fail by name instead of decoding garbage or writing
/// a half slot: header shorter than 13 bytes, `total_len` not the file
/// length (`0x4381c4`), a decoded length other than `0x44450` (`0x409001`),
/// header flag bits `0x438130` does not read, a stored payload of the wrong
/// size, and block sub-codes the adapter does not port.
#[test]
fn aoi_save_slot_container_rejects_foreign_header() {
    let error = SlotContainer::decode(&[0u8; 4]).expect_err("a 4-byte file has no header");
    let text = format!("{error:#}");
    assert!(text.contains("13-byte header"), "{text}");

    let header = |decoded: u32, total: u32, block_size: u32, flags: u8| {
        let mut plain = Vec::new();
        plain.extend_from_slice(&decoded.to_le_bytes());
        plain.extend_from_slice(&total.to_le_bytes());
        plain.extend_from_slice(&block_size.to_le_bytes());
        plain.push(flags);
        plain
    };

    // Declared total length must be the actual stream length.
    let error = SlotContainer::decode(&xor94(&header(GROUND_BLOCK_LEN as u32, 14, 0, 0)))
        .expect_err("a mismatched total_len must be rejected");
    let text = format!("{error:#}");
    assert!(
        text.contains("declares 14 bytes but the file holds 13"),
        "{text}"
    );

    // The decoded length must be the one ground block.
    let error = SlotContainer::decode(&xor94(&header(0x1234, 13, 0, 0)))
        .expect_err("a foreign decoded length must be rejected");
    let text = format!("{error:#}");
    assert!(text.contains("0x44450"), "{text}");

    // Only flags bits 0/1 are read by the native decoder.
    let error = SlotContainer::decode(&xor94(&header(GROUND_BLOCK_LEN as u32, 13, 0, 0x40)))
        .expect_err("unknown header flag bits must be rejected");
    let text = format!("{error:#}");
    assert!(text.contains("flags 0x40"), "{text}");

    // A stored payload that is not the ground block fails by name.
    let mut stored = header(GROUND_BLOCK_LEN as u32, 17, 0, 1);
    stored.extend_from_slice(&[0u8; 4]);
    let error = SlotContainer::decode(&xor94(&stored)).expect_err("a short stored payload");
    let text = format!("{error:#}");
    assert!(
        text.contains("stored save slot container holds 4"),
        "{text}"
    );

    // A compressed block names its sub-code instead of being decoded.
    let block = |flags: u8| {
        let mut plain = header(GROUND_BLOCK_LEN as u32, 13 + 5 + 3, 0x400, 0);
        plain.extend_from_slice(&3u32.to_le_bytes());
        plain.push(flags);
        plain.extend_from_slice(&[0u8; 3]);
        plain
    };
    let error = SlotContainer::decode(&xor94(&block(1))).expect_err("sub-code 1 is not ported");
    let text = format!("{error:#}");
    assert!(text.contains("sub-code 1"), "{text}");
    let error =
        SlotContainer::decode(&xor94(&block(0x20))).expect_err("the 0x20 variant is not ported");
    let text = format!("{error:#}");
    assert!(text.contains("flag 0x20"), "{text}");
    let error =
        SlotContainer::decode(&xor94(&block(0x10))).expect_err("the auxiliary path is not ported");
    let text = format!("{error:#}");
    assert!(text.contains("auxiliary buffer"), "{text}");
}

/// A `RecordingHost` that also owns a client save namespace, the way a desktop
/// host answers `HostServices::storage`. The map is shared through an `Arc`, so
/// a test can read a slot file back after the adapter wrote it.
#[derive(Default)]
struct SaveHost {
    inner: RecordingHost,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl SaveHost {
    fn new() -> Self {
        Self::default()
    }

    fn take(&mut self) -> Vec<Command> {
        self.inner.take()
    }

    fn commands(&self) -> &[Command] {
        self.inner.commands()
    }

    fn logs(&self) -> &[String] {
        self.inner.logs()
    }

    fn files(&self) -> Arc<Mutex<BTreeMap<String, Vec<u8>>>> {
        self.files.clone()
    }
}

struct SaveStorage {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl ClientStorage for SaveStorage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.relative().to_string(), data.to_vec());
        Ok(())
    }

    fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
        self.files.lock().unwrap().remove(path.relative());
        Ok(())
    }

    fn list(&self, _mount: Mount, _dir: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

impl FileSystem for SaveHost {
    fn read(&mut self, _client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(
        &mut self,
        _client: ClientId,
        path: &VfsPath,
        data: &[u8],
    ) -> crysirror_core::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.relative().to_string(), data.to_vec());
        Ok(())
    }
}

impl HostServices for SaveHost {
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.inner.submit(client, commands)
    }

    fn now_ms(&self) -> u64 {
        self.inner.now_ms()
    }

    fn font_library(
        &mut self,
        client: ClientId,
    ) -> crysirror_core::Result<Arc<dyn FontLibrary>> {
        self.inner.font_library(client)
    }

    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<LogReceipt> {
        self.inner.append_log(client, message)
    }

    fn storage(&mut self, _client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Ok(Arc::new(SaveStorage {
            files: self.files.clone(),
        }))
    }
}

/// The 03.15 fixture: the 03.12 main flow (halting boot script, title chain,
/// `pro.box` with `pro00..pro03`, `ev0000.box`) plus the Office c-bar keys,
/// every `sav_*` sprite of both `GameSave` windows and a `mut.box` whose
/// `mut00.txt` writes a second ground row. `omit` drops named entries so the
/// negative anchor can pin the named failure; `bar_iph` switches the c-bar
/// keys to the retail `ofc_c*.iph` spelling; `window_iph` switches the
/// `sav_*` sprites and adds the 33 `sys_*` sprites with the retail `.iph`
/// spelling, so the 03.17 anchor proves both window families resolve through
/// the shared candidates. The defaults keep the gate text's bare names the
/// 03.15b anchors already exercise.
fn office_save_fixture(tag: &str, omit: &[&str], bar_iph: bool, window_iph: bool) -> PathBuf {
    let boot = [0x01u8];
    let scroll = iph_body(2, 3, &[0x7c00u16; 6]);
    let flat = iph_body(2, 2, &[0x7c00u16; 4]);
    // pro00: `0x4a <0> <text "ev0000.box">`, `0x4a <1> <text "mut.box">`,
    // `0x38 <entry 1> <absent>` (the current container's `pro01.txt`).
    let mut pro00 = vec![0x4a, 0x10, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00];
    pro00.extend_from_slice(&[0x4a, 0x10, 0x01, 0x00, 0x00, 0x00, 0x04, 0x01, 0x00]);
    pro00.extend_from_slice(&[0x4a, 0x10, 0x02, 0x00, 0x00, 0x00, 0x04, 0x02, 0x00]);
    pro00.extend_from_slice(&[0x38, 0x10, 0x01, 0x00, 0x00, 0x00, 0x01]);
    let pro00 = script_body(&pro00, &["ev0000.box", "mut.box", "msg.box"]);
    // pro01: `0x05`, `0x70 <text "row.before"> 1 2 3`,
    // `0x81 <text "status.saved">`, `0x52 <text "pro01.iph"> 0 0 5`.
    let mut pro01 = vec![0x05u8, 0x70, 0x04, 0x00, 0x00];
    for value in [1u32, 2, 3] {
        pro01.push(0x10);
        pro01.extend_from_slice(&value.to_le_bytes());
    }
    pro01.extend_from_slice(&[0x81, 0x04, 0x01, 0x00]);
    pro01.extend_from_slice(&[0x52, 0x04, 0x02, 0x00]);
    for value in [0u32, 0, 5] {
        pro01.push(0x10);
        pro01.extend_from_slice(&value.to_le_bytes());
    }
    let pro01 = script_body(&pro01, &["row.before", "status.saved", "pro01.iph"]);
    let pro02 = script_body(&[0x06], &[]);
    let pro03 = script_body(&[0x06], &[]);
    let pro_box = box_container_entries(&[
        ("pro00.txt", pro00),
        ("pro01.txt", pro01),
        ("pro02.txt", pro02),
        ("pro03.txt", pro03),
    ]);
    // mut00: `0x05`, `0x70 <text "row.after"> 4 3 2`,
    // `0x81 <text "status.after">`, `0x06`.
    let mut mut00 = vec![0x05u8, 0x70, 0x04, 0x00, 0x00];
    for value in [4u32, 3, 2] {
        mut00.push(0x10);
        mut00.extend_from_slice(&value.to_le_bytes());
    }
    mut00.extend_from_slice(&[0x81, 0x04, 0x01, 0x00]);
    mut00.push(0x06);
    let mut00 = script_body(&mut00, &["row.after", "status.after"]);
    let mut_box = box_container_entries(&[("mut00.txt", mut00)]);
    // ev0000.txt: `0x05`, `0x52 <text "slot.iph"> 0 0 6`.
    let mut event = vec![0x05, 0x52, 0x04, 0x00, 0x00];
    for value in [0u32, 0, 6] {
        event.push(0x10);
        event.extend_from_slice(&value.to_le_bytes());
    }
    let event = script_body(&event, &["slot.iph"]);
    let ev_box = box_container_entries(&[("ev0000.txt", event)]);
    // msg00: `0x05`, `0x30 <text "history line">`, `0x31` — one `0x31`
    // window whose open appends the line to the ground history.
    let msg00 = script_body(&[0x05u8, 0x30, 0x04, 0x00, 0x00, 0x31], &["history line"]);
    let msg_box = box_container_entries(&[("msg00.txt", msg00)]);
    let c00 = iph_body(4, 5, &[0x7c00u16; 20]);
    let c02 = iph_body(6, 3, &[0x7c00u16; 18]);
    let c03 = iph_body(5, 4, &[0x7c00u16; 20]);
    let sav = iph_body(4, 3, &[0x7c00u16; 12]);
    let window_suffix = if window_iph { ".iph" } else { "" };
    let window_entry = |stem: &str| -> &'static str {
        Box::leak(format!("{stem}{window_suffix}").into_boxed_str())
    };
    let mut extra: Vec<(&str, &[u8])> = vec![
        ("tit_a00.iph", &scroll),
        ("tit_b00.iph", &flat),
        ("tit_b01.iph", &flat),
        ("tit_a01.iph", &flat),
        ("tit_a02.iph", &flat),
        ("tit_a03.iph", &flat),
        ("tit_a04.iph", &flat),
        ("pro.box", &pro_box),
        ("ev0000.box", &ev_box),
        ("mut.box", &mut_box),
        ("msg.box", &msg_box),
        ("pro01.iph", &flat),
        ("slot.iph", &flat),
        ("ofc_a00.iph", &flat),
        (window_entry("sav_a00"), &sav),
        (window_entry("sav_a01"), &sav),
        (window_entry("sav_c00"), &sav),
        (window_entry("sav_c11"), &sav),
        (window_entry("sav_c12"), &sav),
        (window_entry("sav_b00"), &sav),
        (window_entry("sav_b11"), &sav),
        (window_entry("sav_b12"), &sav),
    ];
    for (name, body) in [("ofc_c00", &c00), ("ofc_c02", &c02), ("ofc_c03", &c03)] {
        let name: &str = if bar_iph {
            Box::leak(format!("{name}.iph").into_boxed_str())
        } else {
            name
        };
        extra.push((name, body));
    }
    for entry in crysirror_aoi::native::OFFICE_PANEL {
        extra.push((entry, &flat));
    }
    for index in 1..=10 {
        extra.push((window_entry(&format!("sav_c{index:02}")), &sav));
        extra.push((window_entry(&format!("sav_b{index:02}")), &sav));
    }
    if window_iph {
        // The 03.17 anchor: the `sys_*` rows exist only under the retail
        // `.iph` spelling, so a bare-name read would miss all of them.
        extra.push((window_entry("sys_a00"), &flat));
        for index in 0..crysirror_aoi::native::SYSTEM_B_SIZE {
            extra.push((window_entry(&format!("sys_b{index:02}")), &flat));
        }
        for index in 0..crysirror_aoi::native::SYSTEM_C_SIZE {
            extra.push((window_entry(&format!("sys_c{index:02}")), &flat));
        }
        for index in 0..crysirror_aoi::native::SYSTEM_D_SIZE {
            extra.push((window_entry(&format!("sys_d{index:02}")), &flat));
        }
    }
    let extra: Vec<(&str, &[u8])> = extra
        .into_iter()
        .filter(|(name, _)| !omit.contains(name))
        .collect();
    game_dir_with(tag, &boot, &[], &extra)
}

fn press(x: i32, y: i32) -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::MOUSE_LEFT,
        pointer_x: x,
        pointer_y: y,
    }
}

fn right_click() -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::MOUSE_RIGHT,
        pointer_x: 0,
        pointer_y: 0,
    }
}

fn rect_center(rect: &crysirror_core::state::Rect) -> (i32, i32) {
    (
        rect.x + rect.width as i32 / 2,
        rect.y + rect.height as i32 / 2,
    )
}

/// Boot the fixture, run the title chain, dispatch `GameStart` and step until
/// every script task halted; the Office poll chain owns the session.
fn boot_to_office(
    tag: &str,
    omit: &[&str],
    bar_iph: bool,
    window_iph: bool,
) -> (PathBuf, crysirror_aoi::AoiVm, SaveHost) {
    let dir = office_save_fixture(tag, omit, bar_iph, window_iph);
    let config = Config {
        root: dir.display().to_string(),
        container: "t.box".to_string(),
        entry: "t0.txt".to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the fixture");
    let mut host = SaveHost::new();
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the halting entry script hands over to the title task"),
        VmYield::WaitForInput
    );
    drive_title_to_poll(&mut vm, &mut host);
    let click = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ENTER,
        pointer_x: 1,
        pointer_y: 1,
    };
    assert_eq!(
        vm.step(&mut host, click, 64)
            .expect("the title poll dispatches GameStart"),
        VmYield::WaitForInput
    );
    let mut frames = 0;
    while !vm.machine().halted() {
        frames += 1;
        assert!(frames < 20, "the script tasks have not halted");
        vm.step(&mut host, NO_INPUT, 64)
            .expect("a script frame after the hand-over");
    }
    assert_eq!(
        vm.machine().office().map(|office| office.phase()),
        Some(crysirror_aoi::native::OfficePhase::Waiting),
        "the Office poll chain owns the session"
    );
    host.take();
    (dir, vm, host)
}

/// The retail `chip.vfs` spells the c-bar entries with the `.iph` suffix
/// (`ofc_c00.iph`, `ofc_c02.iph`, `ofc_c03.iph`; 03.16 measurement), so the
/// design-gate bare spellings never match an entry exactly.
///
/// The fixture's mount carries only `.iph` spellings for the three c keys;
/// after the Office second frame all three keys must exist, and a press on
/// `ofc_c02.iph` opens `GameSave(1)`.
#[test]
fn aoi_office_bar_assets_resolve_with_iph_suffix() {
    let (dir, mut vm, mut host) = boot_to_office("office-bar-iph", &[], true, false);
    let office = vm.machine().office().expect("the Office task runs");
    let sprites: Vec<&str> = office
        .bar()
        .iter()
        .map(|entry| entry.sprite.as_str())
        .collect();
    assert_eq!(
        sprites,
        ["ofc_c00.iph", "ofc_c02.iph", "ofc_c03.iph"],
        "every c key resolved through the .iph candidate"
    );
    assert!(
        office.bar_missing().is_empty(),
        "{:?}",
        office.bar_missing()
    );
    assert_eq!(
        office.entries().len(),
        crysirror_aoi::native::OFFICE_PANEL.len(),
        "the exact-hit panel spellings still resolve"
    );
    assert!(
        office
            .entries()
            .iter()
            .all(|entry| entry.sprite.ends_with(".iph")),
        "the panel keeps the archive's own entry spelling: {:?}",
        office.entries()
    );
    let save_key = office
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .expect("the save key is in the bar");
    let (x, y) = rect_center(&save_key.extent);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the ofc_c02.iph hit opens GameSave(1)"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened");
    assert_eq!(save.mode(), SaveMode::Save);
    assert_eq!(save.slots().len(), 10, "one page holds ten slots");
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// The Office sprite lookup tries exactly two spellings, in order: the
/// design-gate name and `<name>.iph` (the retail `chip.vfs` spelling). A third
/// shape — `.iphx`, `.ipx`, `.iph.bak` — is not a candidate: the c keys stay
/// uncreated and the missing list names their design-gate spellings.
///
/// The mount lookup itself is case-insensitive (`Mount::read` normalises both
/// sides), so a case variant of `.iph` is the same spelling rather than a
/// third one and is not the counter-case here.
#[test]
fn aoi_office_bar_candidates_are_bounded() {
    assert_eq!(
        crysirror_aoi::native::OFFICE_ENTRY_SUFFIXES,
        ["", ".iph"],
        "the candidate table is exactly the bare and .iph forms, in that order"
    );
    let flat = iph_body(2, 2, &[0x7c00u16; 4]);
    let c = iph_body(4, 3, &[0x7c00u16; 12]);
    let mut extra: Vec<(&str, &[u8])> = vec![
        ("ofc_a00.iph", &flat),
        ("ofc_c00.iphx", &c),
        ("ofc_c02.ipx", &c),
        ("ofc_c03.iph.bak", &c),
    ];
    for entry in crysirror_aoi::native::OFFICE_PANEL {
        extra.push((entry, &flat));
    }
    let dir = game_dir_with("office-bar-bounded", &[0x06], &[], &extra);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT)
        .expect("mount the third-spelling fixture");
    let mut host = RecordingHost::new();
    let ground = Ground::default();
    let mut next = 1u32;
    let office =
        crysirror_aoi::native::OfficeTask::start(&mut host, CLIENT, &mount, &ground, &mut next)
            .expect("the territory and panel resolve exactly");
    assert_eq!(
        office.entries().len(),
        crysirror_aoi::native::OFFICE_PANEL.len()
    );
    assert!(office.missing().is_empty(), "{:?}", office.missing());
    assert!(
        office.bar().is_empty(),
        "no c key resolves under a third spelling: {:?}",
        office.bar()
    );
    assert_eq!(
        office
            .bar_missing()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["ofc_c00", "ofc_c02", "ofc_c03"],
        "the missing list names the design-gate spellings"
    );
    let visuals: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(published_entry(sprite)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        visuals.len(),
        1 + crysirror_aoi::native::OFFICE_PANEL.len(),
        "only the territory and the panel are published: {visuals:?}"
    );
    assert!(
        visuals.iter().all(|entry| !entry.starts_with("ofc_c")),
        "no third-spelling c entry reaches the presenter: {visuals:?}"
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x41fc80`: the `+0x34` hit (`ofc_c02`) opens `GameSave(1)`.
///
/// The fixture's Office init creates the three c-bar keys; a pointer press on
/// `ofc_c02` plus a confirm trigger dispatches `0x421b10(1)`, whose window
/// decodes every `sav_c*` sprite through the shared `aoi/iph` decoder and
/// yields `WaitForInput`.
#[test]
fn aoi_office_save_button_opens_the_slot_window() {
    let (dir, mut vm, mut host) = boot_to_office("office-save-open", &[], false, false);
    let office = vm.machine().office().expect("the Office task runs");
    assert_eq!(
        office.bar().len(),
        3,
        "ofc_c00/c02/c03 are created: {:?}",
        office.bar()
    );
    assert!(office.bar_missing().is_empty(), "{:?}", office.bar_missing());
    let save_key = office
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .expect("the save key is in the bar");
    assert_eq!(save_key.sprite, "ofc_c02");
    let (x, y) = rect_center(&save_key.extent);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the ofc_c02 hit opens GameSave(1)"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened");
    assert_eq!(save.mode(), SaveMode::Save);
    assert_eq!(save.page(), 0, "ground+0x34 starts at page 0");
    assert_eq!(save.selected(), -2, "no slot is selected yet");
    assert_eq!(save.tabs().len(), 10, "the window holds ten page tabs");
    assert_eq!(save.slots().len(), 10, "one page holds ten rows");
    assert_eq!(
        save.slots()[0].x, 0x142,
        "0x421e59 places the row frames at (0x142, i*0x2b + 0x2a)"
    );
    let visuals: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    for entry in ["sav_a00", "sav_a01", "sav_c00", "sav_c11", "sav_c12"] {
        assert!(
            visuals.iter().any(|asset| asset.ends_with(&format!("/{entry}"))),
            "{entry} reached the presenter: {visuals:?}"
        );
    }
    assert!(
        host.logs()
            .iter()
            .any(|line| line.contains("0x1002") && line.contains("touch")),
        "the touch return trade-off is named: {:?}",
        host.logs()
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// The retail `chip.vfs` spells every `sav_*` and `sys_*` entry with the
/// `.iph` suffix (03.17 measurement), so the gate text's bare names never
/// match. The fixture's mount carries only `.iph` spellings for both window
/// families: the `ofc_c02.iph` hit must open `GameSave(1)` and publish the
/// fifteen `sav_*.iph` sprites (ten slots included), and the `ofc_c00.iph`
/// hit must draw `SystemWnd` from the 33 `sys_*.iph` entries.
#[test]
fn aoi_save_window_assets_resolve_with_iph_suffix() {
    let (dir, mut vm, mut host) = boot_to_office("office-window-iph", &[], true, true);
    let save_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .map(|entry| {
            assert_eq!(entry.sprite, "ofc_c02.iph");
            entry.extent
        })
        .expect("the save key");
    let (x, y) = rect_center(&save_key);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the ofc_c02.iph hit opens GameSave(1)"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened");
    assert_eq!(save.mode(), SaveMode::Save);
    assert_eq!(save.tabs().len(), 10, "the window holds ten page tabs");
    assert_eq!(save.slots().len(), 10, "one page holds ten rows");
    let sav_sprites: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(published_entry(sprite)),
                _ => None,
            },
            _ => None,
        })
        .filter(|entry| entry.starts_with("sav_"))
        .collect();
    let mut got = sav_sprites.clone();
    got.sort_unstable();
    let mut expected: Vec<String> = [
        "sav_a00.iph",
        "sav_a01.iph",
        "sav_c00.iph",
        "sav_c12.iph",
    ]
    .iter()
    .map(|stem| (*stem).to_string())
    .collect();
    for index in 1..=10 {
        expected.push(format!("sav_c{index:02}.iph"));
        // The ten row frames all carry the same `sav_%c11` entry.
        expected.push("sav_c11.iph".to_string());
    }
    expected.sort_unstable();
    assert_eq!(
        got,
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "every sav_* sprite resolved through the .iph candidate"
    );
    assert_eq!(vm.last_error(), None);
    vm.step(&mut host, right_click(), 8)
        .expect("the right button returns the save window");
    assert!(
        vm.machine()
            .office()
            .expect("the Office task stays")
            .save()
            .is_none(),
        "the save window teardown removed it"
    );
    host.take();
    let system_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::SystemWnd)
        .map(|entry| entry.extent)
        .expect("the SystemWnd key");
    let (x, y) = rect_center(&system_key);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the ofc_c00.iph hit opens SystemWnd"),
        VmYield::WaitForInput
    );
    assert!(
        vm.machine()
            .office()
            .expect("the Office task stays")
            .system()
            .is_some(),
        "the SystemWnd window opened"
    );
    assert_eq!(vm.last_error(), None);
    let sys_sprites: Vec<&str> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(published_entry(sprite)),
                _ => None,
            },
            _ => None,
        })
        .filter(|entry| entry.starts_with("sys_"))
        .collect();
    let mut got = sys_sprites.clone();
    got.sort_unstable();
    let mut expected: Vec<String> = vec!["sys_a00.iph".to_string()];
    for index in 0..crysirror_aoi::native::SYSTEM_B_SIZE {
        expected.push(format!("sys_b{index:02}.iph"));
    }
    for index in 0..crysirror_aoi::native::SYSTEM_C_SIZE {
        expected.push(format!("sys_c{index:02}.iph"));
    }
    for index in 0..crysirror_aoi::native::SYSTEM_D_SIZE {
        expected.push(format!("sys_d{index:02}.iph"));
    }
    expected.sort_unstable();
    assert_eq!(
        got,
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "every sys_* sprite resolved through the same candidate"
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x4228ec`/`0x4228af` through one gate: the `ofc_c02` key writes a slot to
/// the client save namespace and the `ofc_c03` key loads it back.
///
/// Both windows come from the same Office bar. The save confirm serialises
/// the live ground block (`0x4228ec` passes `ground+0x33a0`) through
/// `save::SlotContainer` into `dragon.sav/dragon00.dat`; `mut00.txt` then
/// adds a second row, and the load confirm (`0x4228af`) copies the staged
/// block back, frees the script tasks and runs `GameStart(0)`, which stores
/// `+0x475fc`/`+0x47602` and allocates a fresh `Office`.
#[test]
fn aoi_save_slot_roundtrip_restores_the_ground_block() {
    let (dir, mut vm, mut host) = boot_to_office("office-save-roundtrip", &[], false, false);
    assert_eq!(
        vm.machine().ground().records().len(),
        1,
        "pro01 wrote one ground row before Office: {:?}",
        vm.machine().ground().records()
    );
    assert_eq!(vm.machine().ground().status(), "status.saved");
    let save_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .map(|entry| entry.extent)
        .expect("the save key");
    let (x, y) = rect_center(&save_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c02 hit opens the save window");
    let slot = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened")
        .slots()[0];
    let (sx, sy) = rect_center(&slot);
    assert_eq!(
        vm.step(&mut host, press(sx, sy), 8)
            .expect("the first press selects the slot"),
        VmYield::WaitForInput
    );
    assert_eq!(
        vm.machine()
            .office()
            .and_then(|office| office.save())
            .map(|save| save.selected()),
        Some(0),
        "work+0xc names the selected slot"
    );
    assert_eq!(
        vm.step(&mut host, press(sx, sy), 8)
            .expect("the second press confirms the save"),
        VmYield::WaitForInput
    );
    let files = host.files();
    let written = files
        .lock()
        .unwrap()
        .get("dragon.sav/dragon00.dat")
        .cloned()
        .expect("the slot file is in the client save namespace");
    let decoded = SlotContainer::decode(&written).expect("the written container decodes");
    let saved = Ground::from_block(decoded.ground()).expect("the block image reads back");
    assert_eq!(
        saved.records(),
        vm.machine().ground().records(),
        "0x4228ec writes the live ground block"
    );
    assert_eq!(saved.status(), "status.saved");
    assert_eq!(
        vm.machine()
            .office()
            .and_then(|office| office.save())
            .map(|save| save.occupancy()[0]),
        Some(true),
        "the written slot is occupied"
    );
    // `_AgsKeyTrg & 0x1002`: the right button returns the window.
    vm.step(&mut host, right_click(), 8)
        .expect("the right button returns the window");
    assert!(
        vm.machine()
            .office()
            .expect("the Office task stays")
            .save()
            .is_none(),
        "the window teardown removed it"
    );

    // Mutate the live ground through a child script the slot table names
    // (`0x402472`), the way the native opens one.
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT)
        .expect("mount a second read-only copy of the fixture");
    assert!(
        vm.machine_mut()
            .open_numeric_script(0xffff_0001, 0, &mount)
            .expect("mut.box opens through slot 1")
    );
    let mut frames = 0;
    while !vm.machine().halted() {
        frames += 1;
        assert!(frames < 10, "mut00 has not halted");
        vm.step(&mut host, NO_INPUT, 64)
            .expect("mut00 writes row.after and status.after");
    }
    assert_eq!(
        vm.machine().ground().records().len(),
        2,
        "the live ground moved past the saved copy: {:?}",
        vm.machine().ground().records()
    );
    assert_eq!(vm.machine().ground().status(), "status.after");

    // The `ofc_c03` key opens `GameSave(0)`; the occupied slot stages the
    // file's block and the confirm applies it.
    let load_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Load)
        .map(|entry| entry.extent)
        .expect("the load key");
    let (lx, ly) = rect_center(&load_key);
    vm.step(&mut host, press(lx, ly), 8)
        .expect("the ofc_c03 hit opens the load window");
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the load window opened");
    assert_eq!(save.mode(), SaveMode::Load);
    let live_block = vm
        .machine()
        .ground()
        .to_block()
        .expect("the live ground block serialises");
    assert_eq!(
        save.snapshot(),
        live_block.as_slice(),
        "the page -1 staging starts from the live block"
    );
    assert_ne!(
        save.snapshot(),
        decoded.ground(),
        "the staged copy is not the slot the save window wrote earlier"
    );
    let slot = save.slots()[0];
    let (sx, sy) = rect_center(&slot);
    vm.step(&mut host, press(sx, sy), 8)
        .expect("the first press stages the occupied slot");
    assert_eq!(
        vm.machine()
            .office()
            .and_then(|office| office.save())
            .map(|save| save.snapshot().to_vec()),
        Some(decoded.ground().to_vec()),
        "0x422405 read the slot file"
    );
    // The AOIVMS5 snapshot carries the window's mode/page/slot/occupancy and
    // the staged block.
    let bytes = vm.snapshot().expect("snapshot the mid-window machine");
    let mut restored =
        Machine::load(vm.machine().script().clone()).expect("load the same script again");
    restored
        .restore(&bytes)
        .expect("restore the mid-window snapshot");
    let window = restored
        .office()
        .and_then(|office| office.save())
        .expect("the save window survives the snapshot");
    assert_eq!(window.mode(), SaveMode::Load);
    assert_eq!(window.selected(), 0);
    assert_eq!(window.occupancy()[0], true);
    assert_eq!(window.snapshot().len(), GROUND_BLOCK_LEN);
    assert_eq!(
        window.snapshot(),
        decoded.ground(),
        "the restored window stages the same block"
    );
    assert_eq!(
        vm.step(&mut host, press(sx, sy), 8)
            .expect("the second press confirms the load"),
        VmYield::WaitForInput
    );
    // `0x4228af`: the block is back, the script tasks ended, `GameStart(0)`
    // stored its two bytes and allocated the next `Office`.
    assert_eq!(
        vm.machine().ground().records(),
        saved.records(),
        "the saved row is back and row.after is gone"
    );
    assert_eq!(vm.machine().ground().status(), "status.saved");
    assert_eq!(vm.machine().ground().at_475fc(), 1, "0x422d0e arg 0");
    assert_eq!(
        vm.machine().ground().at_47602(),
        0,
        "0x422d0e arg 0 stored 1, then the fresh Office tail 0x41f8ba cleared it"
    );
    let office = vm.machine().office().expect("GameStart(0) allocated Office");
    assert_eq!(
        office.phase(),
        crysirror_aoi::native::OfficePhase::Waiting,
        "the fresh Office ran its init and second frames"
    );
    assert!(office.save().is_none(), "the load window is gone");
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// A `GameSave` window whose copy lacks `sav_c00`/`sav_c01` fails by name.
///
/// The required sprites are decoded before any node is published, so a
/// missing slot asset never opens an empty window and never leaves a half
/// frame in the scene.
#[test]
fn aoi_save_window_without_slot_assets_fails_by_name() {
    for missing in ["sav_c00", "sav_c01"] {
        let (dir, mut vm, mut host) =
            boot_to_office(&format!("office-save-missing-{missing}"), &[missing], false, false);
        let save_key = vm
            .machine()
            .office()
            .expect("the Office task runs")
            .bar()
            .iter()
            .find(|entry| entry.key == OfficeKey::Save)
            .map(|entry| entry.extent)
            .expect("the save key");
        let (x, y) = rect_center(&save_key);
        let error = vm
            .step(&mut host, press(x, y), 8)
            .expect_err("a save window without its slot assets must not open");
        let text = format!("{error:#}");
        assert!(
            text.contains(missing),
            "the failure names {missing}: {text}"
        );
        assert!(
            text.contains("0x421b10"),
            "the failure names the GameSave task: {text}"
        );
        assert!(
            vm.machine()
                .office()
                .expect("the Office task stays")
                .save()
                .is_none(),
            "no empty window opens"
        );
        let sav_visuals: Vec<&str> = host
            .commands()
            .iter()
            .filter_map(|command| match command {
                Command::PutVisual { node, .. } => match &node.visual {
                    Visual::Sprite(sprite) => Some(sprite.asset.relative()),
                    _ => None,
                },
                _ => None,
            })
            .filter(|asset| asset.contains("sav_"))
            .collect();
        assert!(
            sav_visuals.is_empty(),
            "no half window is presented: {sav_visuals:?}"
        );
        assert!(
            vm.last_error()
                .is_some_and(|recorded| recorded.contains(missing)),
            "the session keeps the named failure: {:?}",
            vm.last_error()
        );
        fs::remove_dir_all(&dir).ok();
    }
}

/// `0x4227c6`/`0x422354`/`0x4228ec` through one gate: the ten
/// `sav_c01..c10` page tabs page the hundred-slot table. A tab hit stores its
/// index in `ground+0x34` (`0x4227c6`), a row press selects `page*10 + row`
/// (`0x422354`, `work+0xc`) and the second press writes `dragon%02d.dat`
/// with that zero-based number (`0x4228ec` passes `work+0xc` through
/// `0x4491d8`).
#[test]
fn aoi_save_pages_switch_across_ten_page_tabs() {
    let (dir, mut vm, mut host) = boot_to_office("office-save-pages", &[], false, false);
    // The hundred-slot fixture: three occupied slots on pages 0, 1 and 9.
    let block = synthetic_ground();
    let file = SlotContainer::encode(&block).expect("encode a slot container");
    {
        let files = host.files();
        let mut files = files.lock().unwrap();
        for slot in [0usize, 15, 99] {
            files.insert(format!("dragon.sav/dragon{slot:02}.dat"), file.clone());
        }
    }
    let save_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .map(|entry| entry.extent)
        .expect("the save key");
    let (x, y) = rect_center(&save_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c02 hit opens the save window");
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened");
    assert_eq!(
        save.tabs().len(),
        crysirror_aoi::save::SLOT_PAGES,
        "sav_c01..c10 are the ten page tabs"
    );
    assert_eq!(
        save.slots().len(),
        crysirror_aoi::save::SLOT_SLOTS,
        "one page holds ten row frames"
    );
    assert!(
        save.tabs()[1].x > save.tabs()[0].x,
        "the tabs stack in creation order: {:?}",
        save.tabs()
    );
    let occupancy = *save.occupancy();
    assert_eq!(
        occupancy.len(),
        crysirror_aoi::save::SLOT_TOTAL,
        "work+0x10..work+0x74 is one byte per slot"
    );
    assert!(
        occupancy[0] && occupancy[15] && occupancy[99],
        "the seeded slots are occupied"
    );
    assert!(
        !occupancy[14] && !occupancy[16] && !occupancy[98],
        "empty slots stay empty: {occupancy:?}"
    );
    // `0x4227c6`: a tab hit stores its index in ground+0x34.
    let tab = save.tabs()[1];
    let (x, y) = rect_center(&tab);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the page tab hit switches the page"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window stays open");
    assert_eq!(save.page(), 1, "work+4 reloads ground+0x34");
    assert_eq!(
        vm.machine().ground().save_page(),
        1,
        "the page lives in the session ground block"
    );
    let tab = save.tabs()[9];
    let (x, y) = rect_center(&tab);
    vm.step(&mut host, press(x, y), 8)
        .expect("the tenth tab selects page 9");
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window stays open");
    assert_eq!(save.page(), 9);
    // `0x422354`: a row press selects `page*10 + row`.
    let row = save.slots()[0];
    let (x, y) = rect_center(&row);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("the first row press selects slot 90"),
        VmYield::WaitForInput
    );
    let save = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window stays open");
    assert_eq!(save.slot(), Some(0), "work+8 is the page-local row");
    assert_eq!(save.selected(), 90, "work+0xc is page*10 + row");
    // The second press writes dragon90.dat (the zero-based page*10+row).
    vm.step(&mut host, press(x, y), 8)
        .expect("the second press confirms the save");
    let written = host
        .files()
        .lock()
        .unwrap()
        .get("dragon.sav/dragon90.dat")
        .cloned()
        .expect("page 9 row 0 writes dragon90.dat");
    let decoded = SlotContainer::decode(&written).expect("the written container decodes");
    let saved = Ground::from_block(decoded.ground()).expect("the block image reads back");
    assert_eq!(
        saved.records(),
        vm.machine().ground().records(),
        "0x4228ec writes the live ground block"
    );
    assert_eq!(
        vm.machine()
            .office()
            .and_then(|office| office.save())
            .map(|save| save.occupancy()[90]),
        Some(true),
        "the hundred-byte occupancy table marks slot 90"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x421f23`/`0x422354`: a page outside the ten-page table fails by name —
/// the slot path builder refuses the same index and a window opened on such a
/// `ground+0x34` never draws a frame.
#[test]
fn aoi_save_page_out_of_range_fails_by_name() {
    let error = crysirror_aoi::save::slot_entry(crysirror_aoi::save::SLOT_TOTAL)
        .expect_err("slot 100 is outside the ten-page table");
    let text = format!("{error:#}");
    assert!(
        text.contains("ten-page") && text.contains("100-slot"),
        "{text}"
    );

    let dir = office_save_fixture("office-save-page-range", &[], false, false);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT).expect("mount the fixture");
    let mut ground = Ground::default();
    ground.set_save_page(crysirror_aoi::save::SLOT_PAGES as u32);
    let live = ground.to_block().expect("the live block serialises");
    let mut host = SaveHost::new();
    let mut next = 1u32;
    let error = match crysirror_aoi::native::SaveTask::open(
        &mut host,
        CLIENT,
        &mount,
        SaveMode::Save,
        ground.save_page(),
        live,
        &mut next,
    ) {
        Ok(_) => panic!("a page outside the table must not open a window"),
        Err(error) => error,
    };
    let text = format!("{error:#}");
    assert!(
        text.contains("ground+0x34") && text.contains("page 10"),
        "the failure names the page source: {text}"
    );
    assert!(
        host.commands().is_empty(),
        "no half-drawn window: {:?}",
        host.commands()
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x424794`..`0x42498a`: the proven volume items reach the shared audio
/// gain. `_AgsSoundBgmVolumeGet/Set(-1, v)` and
/// `_AgsSoundWaveVolumeSet(0x80000002, v)` clamp to `0..=0xf`
/// (`0x42498a`), and the adapter maps the level onto channel 0 (BGM) and
/// channel 1 (wave) with `gain_milli = v * 1000 / 0xf`.
#[test]
fn aoi_system_window_applies_proven_sound_options() {
    let (dir, mut vm, mut host) = boot_to_office("office-system-sound", &[], true, true);
    let system_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::SystemWnd)
        .map(|entry| entry.extent)
        .expect("the SystemWnd key");
    let (x, y) = rect_center(&system_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c00.iph hit opens SystemWnd");
    let system = vm
        .machine()
        .office()
        .and_then(|office| office.system())
        .expect("the SystemWnd window opened");
    assert_eq!(
        system.mode(),
        crysirror_aoi::native::SystemMode::Office,
        "0x41fcf6 opens 0x424013(1)"
    );
    assert_eq!(
        system.volumes(),
        (0x0f, 0x0f),
        "the adapter seeds the levels at the clamp top (no host volume getter)"
    );
    let gain = vm
        .set_system_sound_option(&mut host, 0, 9)
        .expect("the BGM volume item applies");
    assert_eq!(gain, 600, "9 * 1000 / 0xf is 600 milli");
    let gain = vm
        .set_system_sound_option(&mut host, 1, 3)
        .expect("the SE volume item applies");
    assert_eq!(gain, 200);
    let gain = vm
        .set_system_sound_option(&mut host, 0, 0x63)
        .expect("0x42498a clamps to 0xf");
    assert_eq!(gain, 1000, "the clamped level is the maximum");
    assert_eq!(
        vm.machine()
            .office()
            .and_then(|office| office.system())
            .map(|system| system.volumes()),
        Some((0x0f, 3)),
        "the applied levels stay on the window"
    );
    let gains: Vec<(u32, u16)> = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::SetAudioGain {
                channel,
                gain_milli,
            } => Some((*channel, *gain_milli)),
            _ => None,
        })
        .collect();
    assert_eq!(
        gains,
        [(0, 600), (1, 200), (0, 1000)],
        "each applied level reaches the shared gain of its channel"
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// An option code the `0x424794`..`0x424dd9` poll does not carry fails by
/// name instead of a silent no-op.
#[test]
fn aoi_system_window_unknown_option_fails_by_name() {
    let (dir, mut vm, mut host) = boot_to_office("office-system-unknown", &[], true, true);
    let system_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::SystemWnd)
        .map(|entry| entry.extent)
        .expect("the SystemWnd key");
    let (x, y) = rect_center(&system_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c00.iph hit opens SystemWnd");
    let error = vm
        .set_system_sound_option(&mut host, 2, 8)
        .expect_err("code 2 is not a proven volume item");
    let text = format!("{error:?}");
    assert!(
        text.contains("sound option code 2") && text.contains("0x424794"),
        "the failure names the code and the poll: {text}"
    );
    assert!(
        vm.last_error()
            .is_some_and(|recorded| recorded.contains("sound option code 2")),
        "the session keeps the named failure: {:?}",
        vm.last_error()
    );
    assert!(
        host.commands()
            .iter()
            .all(|command| !matches!(command, Command::SetAudioGain { .. })),
        "an unknown option emits no gain command"
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x424f95`/`0x42501d`: an Office-opened `SystemWnd` carries `sys_c01`
/// (`work+0x84`), whose confirm asks the return-to-title question and calls
/// `_AgsTaskFreeChildAll(0)`. The adapter ends the in-game session and
/// re-enters the `Title` chain — the re-entry model is named because the
/// decoded source only creates the title from the boot installer
/// (`0x409d51`'s single caller).
#[test]
fn aoi_system_window_office_exit_returns_to_title() {
    let (dir, mut vm, mut host) = boot_to_office("office-system-return", &[], true, true);
    let system_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::SystemWnd)
        .map(|entry| entry.extent)
        .expect("the SystemWnd key");
    let (x, y) = rect_center(&system_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c00.iph hit opens SystemWnd");
    let exit = vm
        .machine()
        .office()
        .and_then(|office| office.system())
        .expect("the SystemWnd window opened")
        .exits()
        .iter()
        .find(|(exit, _)| *exit == crysirror_aoi::native::SystemExit::TitleExit)
        .map(|(_, rect)| *rect)
        .expect("sys_c01 is bound");
    let (x, y) = rect_center(&exit);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("sys_c01 returns to the title"),
        VmYield::WaitForInput
    );
    assert!(
        vm.machine().office().is_none(),
        "the Office session is gone"
    );
    assert!(
        vm.machine().has_title(),
        "the Title chain owns the session again"
    );
    assert_eq!(
        vm.machine().ground().save_page(),
        0,
        "the ground block (and its page) is kept, no native clear is decoded"
    );
    assert_eq!(vm.last_error(), None);
    // The re-entered chain runs: the next step paints the scroll territory.
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8)
            .expect("the fresh Title scroll frame"),
        VmYield::WaitForInput
    );
    fs::remove_dir_all(&dir).ok();
}

/// `0x424fc9`/`0x425006`: the `sys_c02` end-game confirmation runs
/// `_AgsexSystemEnd`; the session ends (`Halted`, and a finished session stays
/// halted).
#[test]
fn aoi_system_window_end_game_halts_the_session() {
    let (dir, mut vm, mut host) = boot_to_office("office-system-end", &[], true, true);
    let system_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::SystemWnd)
        .map(|entry| entry.extent)
        .expect("the SystemWnd key");
    let (x, y) = rect_center(&system_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c00.iph hit opens SystemWnd");
    let exit = vm
        .machine()
        .office()
        .and_then(|office| office.system())
        .expect("the SystemWnd window opened")
        .exits()
        .iter()
        .find(|(exit, _)| *exit == crysirror_aoi::native::SystemExit::EndGame)
        .map(|(_, rect)| *rect)
        .expect("sys_c02 is bound");
    let (x, y) = rect_center(&exit);
    assert_eq!(
        vm.step(&mut host, press(x, y), 8)
            .expect("sys_c02 ends the session"),
        VmYield::Halted
    );
    assert_eq!(
        vm.step(&mut host, NO_INPUT, 8).expect("a finished session stays halted"),
        VmYield::Halted
    );
    assert_eq!(vm.last_error(), None);
    fs::remove_dir_all(&dir).ok();
}

/// `0x4228af`: a load restores the save-time history and frees the child
/// tree.
///
/// The history struct sits at `ground+0x3f5ec` — the appender `0x4010de`
/// (`0x408976`) and `0x401217` (`0x407fe2`) both use that base, not `ground`:
/// `+4` the characters, `+0x2fe0` the cursor, `+0x2fe4` the 500 offsets. The
/// base is inside the `0x44450` image `0x4228af` copies back into
/// `ground+0x33a0`, so a save carries the lines and a load restores the
/// save-time set. The adapter's unmodelled bytes used to stay zero, clearing
/// the table and leaving the `MessageWnd` log key (`0x407f85`/`0x407fe2`)
/// with nothing to page.
#[test]
fn aoi_load_restores_the_save_time_history() {
    let (dir, mut vm, mut host) = boot_to_office("office-load-history", &[], false, false);
    let mount = crysirror_aoi::archive::mount_archives(&dir, CLIENT)
        .expect("mount a second read-only copy of the fixture");
    // Slot 2 (`pro00`'s third `0x4a`) opens a `0x30`+`0x31` window, which
    // appends its line to the ground history when it opens.
    let open_message = |vm: &mut crysirror_aoi::AoiVm, host: &mut SaveHost| {
        assert!(
            vm.machine_mut()
                .open_numeric_script(0xffff_0002, 0, &mount)
                .expect("msg.box opens through slot 2")
        );
        assert_eq!(
            vm.step(host, NO_INPUT, 64).expect("the message window opens"),
            VmYield::WaitForInput
        );
        assert!(vm.machine().message().is_some(), "0x31 opened a window");
    };
    open_message(&mut vm, &mut host);
    assert_eq!(
        vm.machine().ground().log(),
        ["history line".to_string(), " ".to_string()],
        "0x408859 appended the window's line and the 0x446810 spacer"
    );
    // A left press outside the log key confirms the window (index 0).
    vm.step(&mut host, press(320, 240), 8)
        .expect("the confirm closes the window");
    assert!(vm.machine().message().is_none());

    // Save with those two lines in the live block.
    let save_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Save)
        .map(|entry| entry.extent)
        .expect("the save key");
    let (x, y) = rect_center(&save_key);
    vm.step(&mut host, press(x, y), 8)
        .expect("the ofc_c02 hit opens the save window");
    let slot = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window opened")
        .slots()[0];
    let (sx, sy) = rect_center(&slot);
    vm.step(&mut host, press(sx, sy), 8)
        .expect("the first press selects the slot");
    vm.step(&mut host, press(sx, sy), 8)
        .expect("the second press writes the slot");
    let esc = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::ESCAPE,
        pointer_x: 0,
        pointer_y: 0,
    };
    vm.step(&mut host, esc, 8)
        .expect("_AgsKeyTrg & 0x1002 returns the window");
    let saved = vm.machine().ground().log().to_vec();
    assert_eq!(saved.len(), 2, "the save block carries the two lines");

    // A window opened after the save appends the same line again; the load
    // must drop it and restore the save-time set.
    open_message(&mut vm, &mut host);
    assert_eq!(
        vm.machine().ground().log().len(),
        4,
        "the second window appended its own line"
    );
    let load_key = vm
        .machine()
        .office()
        .expect("the Office task runs")
        .bar()
        .iter()
        .find(|entry| entry.key == OfficeKey::Load)
        .map(|entry| entry.extent)
        .expect("the load key");
    let (lx, ly) = rect_center(&load_key);
    vm.step(&mut host, press(lx, ly), 8)
        .expect("the ofc_c03 hit opens the load window");
    let slot = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the load window opened")
        .slots()[0];
    let (sx, sy) = rect_center(&slot);
    vm.step(&mut host, press(sx, sy), 8)
        .expect("the first press stages the occupied slot");
    vm.step(&mut host, press(sx, sy), 8)
        .expect("the second press applies the load");
    assert_eq!(
        vm.machine().ground().log(),
        saved.as_slice(),
        "the history struct sits inside the 0x44450 block, so 0x4228af \
         restores the save-time lines"
    );
    assert!(
        vm.machine().message().is_none(),
        "the load freed the open window with its task"
    );

    // The `mes_a05` log key pages the restored history (canvas 552..640 x
    // 312..336; the delivered path taps this rect's centre).
    open_message(&mut vm, &mut host);
    let button = crysirror_aoi::native::MESSAGE_LOG_BUTTON;
    let (bx, by) = rect_center(&button);
    host.take();
    vm.step(&mut host, press(bx, by), 16)
        .expect("the log key opens 0x401217");
    let window = vm.machine().log_window().expect("0x401217 opened");
    assert_eq!(window.top(), 0);
    assert_eq!(
        window.visible(),
        ["history line", " ", "history line", " "],
        "the page rebuilds the save-time lines plus the window's own append"
    );
    let rows = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 4, "one shared-text row per visible line");
    fs::remove_dir_all(&dir).ok();
}

/// The delivered device path (`enter` → `first_line` → `save` → `load` →
/// `backlog`) on the retail archives, gated on `AOI_CENSUS_GAME`.
///
/// The r7c device run tapped the `MessageWnd` log key at canvas (596, 324)
/// and measured change=0.0000: the load left the history table zeroed, so
/// `Machine::step` opened no `LogWnd`. This replay pins the whole chain: the
/// staged block carries the save-time history (`ground+0x3f5ec` is inside the
/// `0x44450` image), the load restores it, the stale window leaves with its
/// task (`_AgsTaskFreeChildAll(0)`), the replay opens a fresh window, and the
/// log key opens `0x401217` over the restored rows.
#[test]
fn aoi_retail_load_then_log_key_opens_the_history_window() {
    let Ok(dir) = crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME"))
    else {
        eprintln!("skip: AOI_CENSUS_GAME is not set");
        return;
    };
    let config = Config {
        root: dir.display().to_string(),
        container: crysirror_aoi::native::BOOT_CONTAINER.to_string(),
        entry: crysirror_aoi::native::BOOT_ENTRY.to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail game");
    let mut host = SaveHost::new();
    vm.step(&mut host, NO_INPUT, 8).expect("the boot frame");
    drive_title_to_poll(&mut vm, &mut host);
    let (tx, ty) = rect_center(&vm.machine().title().expect("title").panel().entries()[0].extent);
    vm.step(&mut host, press(tx, ty), 64)
        .expect("the title poll dispatches GameStart");
    let mut frames = 0;
    while vm.machine().message().is_none() && frames < 60 {
        frames += 1;
        vm.step(&mut host, NO_INPUT, 64).expect("an in-game frame");
    }
    assert!(
        vm.machine().message().is_some(),
        "pro00 opened the OP prompt window"
    );
    // `first_line`: device (1200, 540) -> canvas (320, 240).
    vm.step(&mut host, press(320, 240), 64)
        .expect("the OP prompt advances");
    let bar: Vec<_> = vm.machine().office().expect("the Office runs").bar().to_vec();
    let key = |wanted: OfficeKey| {
        bar.iter()
            .find(|entry| entry.key == wanted)
            .map(|entry| entry.extent)
            .expect("the c-bar key")
    };
    // `save`: ofc_c02 -> slot 0 twice. `0x4228ec` writes the live block on
    // the second press, after the same tap's `0x1403` confirm advanced the
    // script, so the block carries the history as of that frame
    // (`ground+0x3f5ec` is inside the image).
    let (x, y) = rect_center(&key(OfficeKey::Save));
    vm.step(&mut host, press(x, y), 8).expect("ofc_c02");
    let slot = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the save window")
        .slots()[0];
    let (sx, sy) = rect_center(&slot);
    vm.step(&mut host, press(sx, sy), 8).expect("slot select");
    vm.step(&mut host, press(sx, sy), 8).expect("slot confirm");
    let saved_history: Vec<String> = vm.machine().ground().log().to_vec();
    assert!(
        !saved_history.is_empty(),
        "the delivered save carries the OP prompt and intro rows"
    );
    // `load`: Ctrl returns the window, ofc_c03 -> slot 0 twice.
    let ctrl = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::CTRL,
        pointer_x: 0,
        pointer_y: 0,
    };
    vm.step(&mut host, ctrl, 8).expect("the return key");
    let (lx, ly) = rect_center(&key(OfficeKey::Load));
    vm.step(&mut host, press(lx, ly), 8).expect("ofc_c03");
    let slot = vm
        .machine()
        .office()
        .and_then(|office| office.save())
        .expect("the load window")
        .slots()[0];
    let (sx, sy) = rect_center(&slot);
    vm.step(&mut host, press(sx, sy), 8).expect("load select");
    let history = vm.machine().ground().log().len();
    vm.step(&mut host, press(sx, sy), 8).expect("load confirm");
    assert_eq!(
        vm.machine().ground().log(),
        saved_history.as_slice(),
        "0x4228af restores the save-time history ({history} live lines before the load, \
         {} saved)",
        saved_history.len()
    );
    assert!(
        vm.machine().message().is_none(),
        "the load freed the open window with its task"
    );
    // `backlog`: the log key, device (1821, 729) -> canvas (596, 324).
    let mut frames = 0;
    while vm.machine().message().is_none() && frames < 8 {
        frames += 1;
        vm.step(&mut host, NO_INPUT, 64).expect("a post-load frame");
    }
    assert!(
        vm.machine().message().is_some(),
        "the replay opened a fresh window"
    );
    let button = crysirror_aoi::native::MESSAGE_LOG_BUTTON;
    let (bx, by) = rect_center(&button);
    host.take();
    vm.step(&mut host, press(bx, by), 16).expect("the log key");
    assert!(
        vm.machine().log_window().is_some(),
        "0x401217 opened over the session history"
    );
    let rows = host
        .commands()
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!rows.is_empty(), "the window published its visible rows");
    assert_eq!(
        rows[0], saved_history[0],
        "the first page starts at the restored save-time line"
    );
}

/// Boot the retail copy and open `0x401217` from the OP prompt's log button,
/// advancing the intro until the session history holds `want` rows.
///
/// The route is the delivery round's without its step-order fault: boot →
/// title poll → `GameStart` → the `pro00` intro → the `mes_a05` log button.
/// The intro is advanced the way a player does it (a confirm while a
/// `MessageWnd` owns the frame) and pumped with an empty frame while a `0x07`
/// wait or a script run owns it, so every `0x31` that opens appends its rows to
/// `ground+0x3f5ec` through `0x408859`.
fn retail_open_log_window(
    vm: &mut crysirror_aoi::AoiVm,
    host: &mut SaveHost,
    want: usize,
) -> Vec<String> {
    vm.step(host, NO_INPUT, 8).expect("the boot frame");
    drive_title_to_poll(vm, host);
    let (tx, ty) = rect_center(&vm.machine().title().expect("title").panel().entries()[0].extent);
    vm.step(host, press(tx, ty), 64)
        .expect("the title poll dispatches GameStart");
    let mut frames = 0;
    while vm.machine().message().is_none() && frames < 60 {
        frames += 1;
        vm.step(host, NO_INPUT, 64).expect("an in-game frame");
    }
    assert!(
        vm.machine().message().is_some(),
        "pro00 opened the OP prompt window"
    );
    let mut rounds = 0;
    while vm.machine().ground().log().len() < want && rounds < 80 {
        rounds += 1;
        let frame = if vm.machine().message().is_some() {
            press(320, 240)
        } else {
            NO_INPUT
        };
        vm.step(host, frame, 64).expect("an intro frame");
    }
    let mut guard = 0;
    while vm.machine().message().is_none() && guard < 200 {
        guard += 1;
        vm.step(host, NO_INPUT, 64).expect("a settling frame");
    }
    assert!(
        vm.machine().message().is_some(),
        "no message window carries the 0x401217 log button after {rounds} intro frames"
    );
    let (bx, by) = rect_center(&crysirror_aoi::native::MESSAGE_LOG_BUTTON);
    host.take();
    vm.step(host, press(bx, by), 16).expect("the log key");
    assert!(
        vm.machine().log_window().is_some(),
        "0x401217 opened over the session history"
    );
    vm.machine().ground().log().to_vec()
}

/// The retail scripts' own history window takes the direction rows
/// (`0x401bed`/`0x401c11`: `_AgsKeyTrg & 0x10`/`0x20`, one line each) and the
/// port maps the host D-pad onto those AGS rows (`vm::ags_button_bits`).
///
/// This is the engine consumer the direction census found: no script body
/// reads a key at all, the `LogWnd` poll is what turns `VK_UP`/`VK_DOWN`.
#[test]
fn aoi_log_window_arrows_scroll_on_the_retail_scripts() {
    let Ok(dir) = crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME"))
    else {
        eprintln!("skip: AOI_CENSUS_GAME is not set");
        return;
    };
    let config = Config {
        root: dir.display().to_string(),
        container: crysirror_aoi::native::BOOT_CONTAINER.to_string(),
        entry: crysirror_aoi::native::BOOT_ENTRY.to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail game");
    let mut host = SaveHost::new();
    let history = retail_open_log_window(&mut vm, &mut host, 24);
    let max_top = history
        .len()
        .saturating_sub(crysirror_aoi::native::LOG_VISIBLE_LINES);
    eprintln!(
        "aoi retail: 0x401217 paged {} history rows over {} visible",
        history.len(),
        crysirror_aoi::native::LOG_VISIBLE_LINES
    );
    assert!(
        max_top >= 2,
        "the retail intro history holds {} rows, so the top line can only reach {}; \
         two arrow steps need {}",
        history.len(),
        max_top,
        crysirror_aoi::native::LOG_VISIBLE_LINES + 2
    );
    let arrow = |bit: u64| InputFrame {
        buttons_down: 0,
        buttons_pressed: bit,
        pointer_x: 0,
        pointer_y: 0,
    };
    let top = |vm: &crysirror_aoi::AoiVm| vm.machine().log_window().expect("open").top();
    assert_eq!(top(&vm), 0);
    vm.step(&mut host, arrow(buttons::DOWN), 16)
        .expect("the down arrow");
    assert_eq!(top(&vm), 1, "0x401c11 steps one line down");
    vm.step(&mut host, arrow(buttons::DOWN), 16)
        .expect("the down arrow again");
    assert_eq!(top(&vm), 2);
    vm.step(&mut host, arrow(buttons::UP), 16)
        .expect("the up arrow");
    assert_eq!(top(&vm), 1, "0x401bed steps one line up");
    assert_eq!(vm.last_error(), None);
}

/// The `log_a03` page keys (`0x401d7e`/`0x401dbf`: `sub`/`add 0x14`) turn the
/// open retail history window by a page.
///
/// The adapter maps the host `PAGE_UP`/`PAGE_DOWN` onto those two buttons
/// (the AGS table has no page bit); the delivery round pressed them after the
/// window had closed, so this anchor presses them while `0x401217` owns the
/// frame.
#[test]
fn aoi_page_keys_turn_the_open_log_window() {
    let Ok(dir) = crysirror_aoi::census::require_game_dir(std::env::var_os("AOI_CENSUS_GAME"))
    else {
        eprintln!("skip: AOI_CENSUS_GAME is not set");
        return;
    };
    let config = Config {
        root: dir.display().to_string(),
        container: crysirror_aoi::native::BOOT_CONTAINER.to_string(),
        entry: crysirror_aoi::native::BOOT_ENTRY.to_string(),
    };
    let mut vm = crysirror_aoi::AoiVm::new(CLIENT, &config).expect("boot the retail game");
    let mut host = SaveHost::new();
    let step = crysirror_aoi::native::LOG_PAGE_STEP;
    let history = retail_open_log_window(&mut vm, &mut host, crysirror_aoi::native::LOG_VISIBLE_LINES + step + 1);
    let max_top = history.len().saturating_sub(crysirror_aoi::native::LOG_VISIBLE_LINES);
    // `_AgsexScroolBarPoint` clamps to `0..=total-visible`, so a page step lands
    // on `min(0x14, max_top)`; the whole page needs `max_top >= 0x14`.
    let landed = step.min(max_top);
    eprintln!(
        "aoi retail: 0x401d7e turns {step} rows of {} (max top {max_top}, lands {landed})",
        history.len()
    );
    assert!(
        landed >= 1,
        "the retail intro history holds {} rows, so the top line cannot move and the \
         page key would be unobservable",
        history.len()
    );
    let key = |bit: u64| InputFrame {
        buttons_down: 0,
        buttons_pressed: bit,
        pointer_x: 0,
        pointer_y: 0,
    };
    let top = |vm: &crysirror_aoi::AoiVm| vm.machine().log_window().expect("open").top();
    vm.step(&mut host, key(buttons::PAGE_DOWN), 16)
        .expect("one page down");
    assert_eq!(top(&vm), landed, "0x401dbf adds 0x14, clamped by 0x10002f50");
    assert_eq!(
        vm.machine().log_window().expect("open").visible().len(),
        crysirror_aoi::native::LOG_VISIBLE_LINES
    );
    vm.step(&mut host, key(buttons::PAGE_UP), 16)
        .expect("one page up");
    assert_eq!(top(&vm), 0, "0x401d7e subtracts 0x14");
    assert_eq!(vm.last_error(), None);
}
