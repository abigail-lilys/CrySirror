// SPDX-License-Identifier: MIT
//! Synthetic anchors for the Bishop audio wiring (07.1).
//!
//! Every fixture is built by the test: a one-entry `embed.bsa` carrying a
//! minimal `boot.lua`, a `BSXScript 3.3` container in the frozen §02.10.6
//! layout, and one-entry `bgm.bsa`/`sesys.bsa`/`Voice01.bsa` volumes whose
//! entries carry synthetic bytes. No game data is stored in the repository and
//! the retail `data/` is never read. The payloads are not decoded: the anchors
//! check the shared command stream and the mounted `Mount::Asset` paths the
//! host mixer would read.

use crysirror_bishop::adapter::BishopVm;
use crysirror_bishop::audio::{AudioCatalog, AudioRole, BGM_CHANNEL, SE_CHANNEL, VOICE_CHANNEL};
use crysirror_bishop::title_scene::{TITLE_CANCEL_SE, TITLE_CONFIRM_SE, TITLE_MOVE_SE, TitleMenu};
use crysirror_bishop::vm::{
    BOOT_ARCHIVE, BOOT_SCRIPT, CANVAS, Config, Machine, SCRIPT_PACK,
};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{FileSystem, HostServices, InputFrame, buttons};
use crysirror_core::state::{ClientId, Command, Limits, SceneState};
use crysirror_core::vm::VmAdapter;
use crysirror_core::vfs::{VfsProvider, strip_mount};
use std::sync::Arc;

const CLIENT: ClientId = ClientId(21);
const NOW: u64 = 9_000;

const BGM_VOLUME: &str = "data/bgm.bsa";
const SE_VOLUME: &str = "data/sesys.bsa";
const VOICE_VOLUME: &str = "data/Voice01.bsa";

/// The minimal boot script shape: the machine only needs a loadable chunk.
const BOOT: &str = "CommonData = {};\n";

// ---- synthetic containers --------------------------------------------------

/// A version 3 `BSA`: 16-byte header, data area, index at the tail, then the
/// name area the index refers to (`ArcBSA.cs`; see `tests/archive.rs`).
fn build_bsa(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let index_size = count * 12;
    let mut data = Vec::new();
    let mut offsets = Vec::with_capacity(count);
    for (_, body) in entries {
        offsets.push(16 + data.len() as u32);
        data.extend_from_slice(body);
    }
    let index_offset = (16 + data.len()) as u32;
    let names_base = index_offset as usize + index_size;
    let mut names = Vec::new();
    let mut records = Vec::with_capacity(index_size);
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        records.extend_from_slice(&(names.len() as i32).to_le_bytes());
        records.extend_from_slice(&offset.to_le_bytes());
        records.extend_from_slice(&(body.len() as u32).to_le_bytes());
        names.extend_from_slice(name.as_bytes());
        names.push(0);
    }
    let mut volume = Vec::with_capacity(names_base + names.len());
    volume.extend_from_slice(b"BSA");
    volume.push(b'r');
    volume.extend_from_slice(b"c\0");
    volume.extend_from_slice(&[0, 0]);
    volume.extend_from_slice(&3i16.to_le_bytes());
    volume.extend_from_slice(&(count as i16).to_le_bytes());
    volume.extend_from_slice(&index_offset.to_le_bytes());
    volume.extend_from_slice(&data);
    volume.extend_from_slice(&records);
    volume.extend_from_slice(&names);
    volume
}

fn put(value: u32, out: &mut [u8], at: usize) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// The `BSXScript 3.3` container in the frozen layout: the 0xA8-byte header,
/// the code block at 0x100, the label index and the UTF-16LE name area, plus
/// the descriptor 2/3 object-name table the audio names index.
fn build_program(code: &[u8], labels: &[(&str, u32)], names: &[&str]) -> Vec<u8> {
    let code_offset = 0x100usize;
    let index_offset = code_offset + code.len();
    let names_offset = index_offset + labels.len() * 8;
    let mut out = vec![0u8; names_offset];
    out[..10].copy_from_slice(b"BSXScript ");
    out[10..10 + 3].copy_from_slice(b"3.3");
    put(0x400, &mut out, 0x10);
    put(3, &mut out, 0x14);
    put(0x56, &mut out, 0x18);
    put(1, &mut out, 0x1C);
    put(0xA8, &mut out, 0x20);
    put(0, &mut out, 0x24);
    put(0, &mut out, 0x28);
    put(code_offset as u32, &mut out, 0x2C);
    put(code.len() as u32, &mut out, 0x30);
    put(0, &mut out, 0x34);
    put(index_offset as u32, &mut out, 0x38);
    put((labels.len() * 8) as u32, &mut out, 0x3C);
    put(names_offset as u32, &mut out, 0x40);

    let mut label_blob = Vec::new();
    let mut label_offsets = Vec::with_capacity(labels.len());
    for (name, _) in labels {
        label_offsets.push((label_blob.len() / 2) as u32);
        for unit in name.encode_utf16() {
            label_blob.extend_from_slice(&unit.to_le_bytes());
        }
        label_blob.extend_from_slice(&[0, 0]);
    }
    put(label_blob.len() as u32, &mut out, 0x44);

    out[code_offset..code_offset + code.len()].copy_from_slice(code);
    for (id, (_, code_off)) in labels.iter().enumerate() {
        put(*code_off, &mut out, index_offset + 8 * id);
        put(label_offsets[id], &mut out, index_offset + 8 * id + 4);
    }
    out.extend_from_slice(&label_blob);

    // Descriptor 2/3: a u32 index of UTF-16 code-unit offsets into a
    // NUL-terminated UTF-16LE blob (the audio names are descriptor 2/3 ids).
    let index_at = out.len() as u32;
    let mut blob = Vec::new();
    let mut offsets = Vec::with_capacity(names.len());
    for entry in names {
        offsets.push((blob.len() / 2) as u32);
        for unit in entry.encode_utf16() {
            blob.extend_from_slice(&unit.to_le_bytes());
        }
        blob.extend_from_slice(&[0, 0]);
    }
    for offset in &offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    put(index_at, &mut out, 0x38 + 2 * 8);
    put((offsets.len() * 4) as u32, &mut out, 0x38 + 2 * 8 + 4);
    put(out.len() as u32, &mut out, 0x38 + 3 * 8);
    put(blob.len() as u32, &mut out, 0x38 + 3 * 8 + 4);
    out.extend_from_slice(&blob);
    out
}

/// One `0x38 <id>` label marker.
fn marker(id: u32) -> Vec<u8> {
    let mut bytes = vec![0x38];
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes
}

/// One `0x12` mov with the measured operand layout: destination kind/id at
/// +6/+8, source kind/value at +12/+14, constant 1 at +7 and +13.
fn mov18(dest_kind: u8, dest_id: u32, source_kind: u8, source_value: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 18];
    bytes[0] = 0x12;
    bytes[6] = dest_kind;
    bytes[7] = 1;
    bytes[8..12].copy_from_slice(&dest_id.to_le_bytes());
    bytes[12] = source_kind;
    bytes[13] = 1;
    bytes[14..18].copy_from_slice(&source_value.to_le_bytes());
    bytes
}

/// The audio program: BGM/SE/voice plays followed by their stops.
fn audio_program(bgm_name: u32) -> Vec<u8> {
    let mut code = marker(0);
    // 0x2C: BGM play, arg1 = 5 (native fade-in 0.5 s), arg2 = the BGM name.
    code.extend(mov18(4, 1, 0, 5));
    code.extend(mov18(4, 2, 1, bgm_name));
    code.push(0x2C);
    // 0x2E: SE play, arg1 = name id 1.
    code.extend(mov18(4, 1, 1, 1));
    code.push(0x2E);
    // 0x30: voice play, arg1 = name id 2.
    code.extend(mov18(4, 1, 1, 2));
    code.push(0x30);
    // 0x2D: BGM stop, arg1 = 5 (native fade 0.5 s).
    code.extend(mov18(4, 1, 0, 5));
    code.push(0x2D);
    // 0x2F: SE stop, arg1 = -1.
    code.extend(mov18(4, 1, 0, 0xFFFF_FFFF));
    code.push(0x2F);
    // 0x31: voice stop, arg1 = -1.
    code.extend(mov18(4, 1, 0, 0xFFFF_FFFF));
    code.push(0x31);
    let end = code.len() as u32;
    code.extend(marker(1));
    build_program(
        &code,
        &[("boot", 0), ("end", end)],
        &["bgm04", "se09232", "03_03999_008", "missing"],
    )
}

// ---- recording host --------------------------------------------------------

struct AudioHost {
    assets: Vec<(String, Vec<u8>)>,
    /// Asset providers the machine mounted, newest first (the runtime's own
    /// order), so the test reads an audio path through the mount.
    providers: Vec<(String, Arc<dyn VfsProvider>)>,
    commands: Vec<Command>,
    scene: SceneState,
    now: u64,
}

impl AudioHost {
    fn new(assets: &[(&str, Vec<u8>)]) -> Self {
        Self {
            assets: assets
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
                .collect(),
            providers: Vec::new(),
            commands: Vec::new(),
            scene: SceneState::default(),
            now: NOW,
        }
    }

    fn plays(&self) -> Vec<(u32, String, bool)> {
        self.commands
            .iter()
            .filter_map(|command| match command {
                Command::PlayAudio { channel, voice } => Some((
                    *channel,
                    voice.asset.relative().to_owned(),
                    voice.looping,
                )),
                _ => None,
            })
            .collect()
    }
}

impl FileSystem for AudioHost {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(client, CLIENT);
        if path.mount() == Mount::Asset {
            for (point, provider) in &self.providers {
                let Some(rest) = strip_mount(point, path.relative()) else {
                    continue;
                };
                match provider.read(rest) {
                    Ok(bytes) => return Ok(bytes),
                    Err(crysirror_core::Error::NotFound) => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        self.assets
            .iter()
            .find(|(name, _)| name == path.relative())
            .map(|(_, bytes)| bytes.clone())
            .ok_or(crysirror_core::Error::NotFound)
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

impl HostServices for AudioHost {
    fn mount_asset_provider(
        &mut self,
        client: ClientId,
        point: &str,
        provider: Arc<dyn VfsProvider>,
    ) -> crysirror_core::Result<()> {
        assert_eq!(client, CLIENT);
        self.providers.insert(0, (point.to_owned(), provider));
        Ok(())
    }

    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        assert_eq!(client, CLIENT);
        self.scene
            .apply_batch(client, commands, Limits::default())?;
        self.commands.extend_from_slice(commands);
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.now
    }
}

fn config() -> Config {
    Config {
        archives: vec![
            BOOT_ARCHIVE.to_owned(),
            BGM_VOLUME.to_owned(),
            SE_VOLUME.to_owned(),
            VOICE_VOLUME.to_owned(),
            SCRIPT_PACK.to_owned(),
        ],
        canvas: CANVAS,
    }
}

fn audio_assets() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())]),
        ),
        (SCRIPT_PACK, audio_program(0)),
        (BGM_VOLUME, build_bsa(&[("bgm04.ogg", b"OggS-bgm")])),
        (SE_VOLUME, build_bsa(&[("se09232.ogg", b"OggS-se")])),
        (
            VOICE_VOLUME,
            build_bsa(&[("03999/03_03999_008.ogg", b"OggS-voice")]),
        ),
    ]
}

// ---- anchors ---------------------------------------------------------------

/// Anchor: `0x2C`/`0x2E`/`0x30` emit `PlayAudio` on the BGM/SE/voice channels
/// with the mounted asset paths, and their stop opcodes emit `StopAudio`; the
/// native BGM fade reaches the shared surface as one `SetAudioGain 0` before
/// the stop of a live channel.
#[test]
fn bishop_audio_commands_reach_the_shared_channels() {
    let mut machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    let mut host = AudioHost::new(&audio_assets());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot tick mounts the audio volumes");
    assert_eq!(
        machine.audio().archives().len(),
        3,
        "bgm/sesys/Voice01 are the declared audio volumes"
    );
    let roles: Vec<AudioRole> = machine
        .audio()
        .archives()
        .iter()
        .map(|archive| archive.role)
        .collect();
    assert_eq!(
        roles,
        vec![AudioRole::Bgm, AudioRole::Se, AudioRole::Voice]
    );
    let bytes = host
        .read(
            CLIENT,
            &VfsPath::new(Mount::Asset, "bgm04.ogg").expect("canonical asset path"),
        )
        .expect("the BGM entry is served by the mounted volume");
    assert_eq!(bytes, b"OggS-bgm");

    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy");
    let yielded = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the audio program executes");
    assert_eq!(yielded, crysirror_core::vm::VmYield::Halted);

    assert_eq!(
        host.plays(),
        vec![
            (BGM_CHANNEL, "bgm04.ogg".to_owned(), true),
            (SE_CHANNEL, "se09232.ogg".to_owned(), true),
            (VOICE_CHANNEL, "03999/03_03999_008.ogg".to_owned(), true),
        ],
        "0x2C, 0x2E and 0x30 all loop, and every path resolves through the mount"
    );
    assert_eq!(
        host.scene.voices().len(),
        0,
        "the three stop opcodes remove every channel from the shared scene"
    );
    let stops: Vec<u32> = host
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::StopAudio { channel } => Some(*channel),
            _ => None,
        })
        .collect();
    assert_eq!(stops, vec![BGM_CHANNEL, SE_CHANNEL, VOICE_CHANNEL]);
    let gains: Vec<(u32, u16)> = host
        .commands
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
        vec![(BGM_CHANNEL, 0)],
        "the live BGM stop applies the native fade target once"
    );
    assert!(machine.audio().misses().is_empty());
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("audio")),
        "the executed audio sites record their channels"
    );
}

/// A BGM name with a leading `*` plays once, and a `0x2E` whose effect already
/// loops starts nothing until a stop.
#[test]
fn bishop_audio_start_forms_follow_the_engine() {
    let mut code = marker(0);
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 1, 0));
    code.push(0x2C);
    let mut effect = |stop: bool| {
        code.extend(mov18(4, 1, 1, 1));
        code.push(0x2E);
        if stop {
            code.extend(mov18(4, 1, 0, 0xFFFF_FFFF));
            code.push(0x2F);
        }
    };
    effect(false);
    effect(true);
    effect(false);
    let mut assets = audio_assets();
    assets[1].1 = build_program(&code, &[("boot", 0)], &["*bgm04", "se09232"]);
    let mut machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    let mut host = AudioHost::new(&assets);
    for _ in 0..2 {
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the program runs");
    }
    assert_eq!(
        host.plays(),
        vec![
            (BGM_CHANNEL, "bgm04.ogg".to_owned(), false),
            (SE_CHANNEL, "se09232.ogg".to_owned(), true),
            (SE_CHANNEL, "se09232.ogg".to_owned(), true),
        ]
    );
}

/// Anchor (negative): a name the mounted volumes do not carry is a visible
/// recorded miss, not a session stop and not a silent `PlayAudio` of a
/// nonexistent path.
#[test]
fn bishop_audio_missing_entry_is_a_visible_miss() {
    let mut assets = audio_assets();
    assets[1].1 = audio_program(3); // name id 3 = "missing"
    let mut machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    let mut host = AudioHost::new(&assets);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot tick mounts the audio volumes");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy");
    let yielded = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("a missing SE/BGM name does not stop the flow");
    assert_eq!(yielded, crysirror_core::vm::VmYield::Halted);
    let plays = host.plays();
    assert!(
        plays.iter().all(|(_, path, _)| path != "missing.ogg"),
        "no PlayAudio is submitted for a nonexistent asset: {plays:?}"
    );
    assert_eq!(
        plays.len(),
        2,
        "the SE and voice names still resolve; only the BGM name misses: {plays:?}"
    );
    let misses = machine.audio().misses();
    assert_eq!(misses.len(), 1, "{misses:?}");
    assert!(misses[0].contains("missing"), "{misses:?}");
    assert!(misses[0].contains("audio"), "{misses:?}");
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("does not play") && note.contains("missing")),
        "{:?}",
        machine.execution_notes()
    );
}

/// Anchor: the rewritten title menu emits the `sesys.bsa` system sounds on the
/// SE channel for a cursor move, a confirm and a cancel.
#[test]
fn bishop_title_menu_emits_system_se() {
    let mut host = AudioHost::new(&[
        (TITLE_MOVE_SE, b"OggS-check".to_vec()),
        (TITLE_CONFIRM_SE, b"OggS-done".to_vec()),
        (TITLE_CANCEL_SE, b"OggS-cancel".to_vec()),
    ]);
    let mut menu = TitleMenu::new();
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the menu prepares without a graphics volume");
    assert!(host.plays().is_empty(), "preparing a frame is silent");
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        &mut host,
    )
    .expect("down moves the cursor");
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        &mut host,
    )
    .expect("confirm lists the rewritten save store");
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            ..Default::default()
        },
        &mut host,
    )
    .expect("cancel resets the menu");
    assert_eq!(
        host.plays(),
        vec![
            (SE_CHANNEL, TITLE_MOVE_SE.to_owned(), false),
            (SE_CHANNEL, TITLE_CONFIRM_SE.to_owned(), false),
            (SE_CHANNEL, TITLE_CANCEL_SE.to_owned(), false),
        ]
    );
}

/// Anchor: the adapter path (`VmAdapter::step`) carries the same audio commands
/// and exposes the mounted volumes and misses in its diagnostics.
#[test]
fn bishop_adapter_emits_audio_and_reports_it() {
    let mut vm = BishopVm::new(CLIENT, config()).expect("the session builds");
    let mut host = AudioHost::new(&audio_assets());
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot tick");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the audio program");
    assert_eq!(
        host.plays(),
        vec![
            (BGM_CHANNEL, "bgm04.ogg".to_owned(), true),
            (SE_CHANNEL, "se09232.ogg".to_owned(), true),
            (VOICE_CHANNEL, "03999/03_03999_008.ogg".to_owned(), true),
        ]
    );
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&vm.diagnostics()).expect("diagnostics JSON");
    assert_eq!(
        diagnostics["audio"]["archives"]
            .as_array()
            .expect("audio archives")
            .len(),
        3
    );
    assert!(
        diagnostics["audio"]["misses"]
            .as_array()
            .expect("audio misses")
            .is_empty()
    );
}

/// Anchor: the catalog's gain command is the shared per-mille control and
/// refuses an out-of-range value before a batch is submitted.
#[test]
fn bishop_audio_gain_is_bounded() {
    assert_eq!(
        AudioCatalog::gain_command(AudioRole::Voice, 640).expect("a legal gain"),
        Command::SetAudioGain {
            channel: VOICE_CHANNEL,
            gain_milli: 640
        }
    );
    assert!(AudioCatalog::gain_command(AudioRole::Bgm, 1001).is_err());
}
