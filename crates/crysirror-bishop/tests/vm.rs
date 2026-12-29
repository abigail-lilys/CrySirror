// SPDX-License-Identifier: MIT
//! Synthetic fixtures for the Bishop start-up sequence, the `BSXScript 3.3`
//! bytecode program and the Enigma record VM.
//!
//! Everything here is built by the test: a one-entry `embed.bsa` carrying a
//! `boot.lua` whose shape mirrors the shipped one (`math.randomseed`, the key
//! constants, `split`, `CommonData`/`PrivateData`), a `BSXScript 3.3` container
//! in the frozen §02.10.6 layout (0xA8 header, 14 descriptors, code block at
//! 0x100, label index, UTF-16 name area), and record streams for the Enigma
//! seam. No game data is stored in the repository, and the retail `data/` is
//! never read.
//!
//! Section one (`bishop_boot_lua_runs_on_shared_lua_vm`) also drives the
//! record seam: after the boot script completes, the install program reaches
//! the record machine and fails by name with its program counter. The two
//! 02.10c anchors drive the six rewritten units through `LoadExScript` entry
//! tables; the 02.10d/02.10e anchors decode the bytecode program, execute its
//! label markers and refuse every unproven opcode by name.

use crysirror_bishop::adapter::{
    BishopVm, IN_GAME_LOAD_KEY, IN_GAME_MENU_KEY, IN_GAME_SAVE_KEY,
};
use crysirror_bishop::config;
use crysirror_bishop::entry::{EntryKind, Scene, SceneManager};
use crysirror_bishop::image::EyecatchTimeline;
use crysirror_bishop::layout;
use crysirror_bishop::title_scene::{
    BACKGROUND_ASSET, CONFIG_ANIMATION_ASSET, CONFIG_ARCHIVE, CONFIG_LAYOUT_ASSET,
    CONFIG_VISUAL_BASE, ChannelLiveness, DIAGNOSTIC_VISUAL_ID, GRAPHICS_ARCHIVE, MENU,
    MENU_VISUAL_BASE, MUSEUM_VISUAL_ID, MenuAction, MuseumReading, TitleEvent, TitleMenu,
};
use crysirror_bishop::script::{CODE_CHUNK, PROFILE, BsxEdge, BsxProgram, open_script_pack};
use crysirror_bishop::units::{EntryStatus, UNITS, Unit};
use crysirror_bishop::vm::{
    AUTO_STATUS_VISUAL_ID, BACKLOG_VISUAL_ID, BOOT_ARCHIVE, BOOT_SCRIPT, CANVAS, Config, DIALECT,
    DISPATCH, MESSAGE_VISUAL_ID, Machine, OPCODE_CATALOG, OPCODE_RANGES, OpcodeGrade, SCRIPT_PACK,
    SELECT_VISUAL_ID, SPEAKER_VISUAL_ID, ScriptValue, TEXT_FACE, UNDISPATCHED_GAPS,
};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::image_processing::ImageResource;
use crysirror_core::service::{
    ClientStorage, FileSystem, HostServices, InputFrame, SIMPLE_TEXT_LAYOUT, UploadedImage,
    buttons,
};
use crysirror_core::state::{
    AudioVoice, ClientId, Color, Command, Limits, Rect, SceneState, TextRun, Visual, VisualNode,
};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_lua::{Dialect, Lua, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

const CLIENT: ClientId = ClientId(11);
const NOW: u64 = 7_000;
/// Census record length: 0xC header plus three 0x14-byte slots (E21-7).
const RECORD_LEN: usize = 0x48;

// ---- synthetic boot volume -------------------------------------------------

/// A version 3 `BSA`: 16-byte header, data area, index at the tail, then the
/// name area the index refers to (`ArcBSA.cs`, and `tests/archive.rs`).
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

// ---- synthetic script pack -------------------------------------------------

fn put(value: u32, out: &mut [u8], at: usize) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A `BSXScript 3.3` container in the frozen §02.10.6 layout: the 0xA8-byte
/// header (14 descriptors at 0x38), the code block at 0x100, the label index
/// and the UTF-16LE name area after it.
///
/// `labels` are `(name, code offset)` in id order; the id is the index. Every
/// label entry must point at a `0x38 <id>` marker, as the decoder enforces.
fn build_program(version: &[u8], code: &[u8], labels: &[(&str, u32)]) -> Vec<u8> {
    build_program_with_tables(version, code, labels, &[], &[])
}

/// The same container plus the descriptor 2/3 object-name table and the
/// descriptor 6/7 script-variable table the `0x12` operand forms index.
fn build_program_with_tables(
    version: &[u8],
    code: &[u8],
    labels: &[(&str, u32)],
    names: &[&str],
    variables: &[&str],
) -> Vec<u8> {
    let code_offset = 0x100usize;
    let index_offset = code_offset + code.len();
    let names_offset = index_offset + labels.len() * 8;
    let mut out = vec![0u8; names_offset];
    out[..10].copy_from_slice(b"BSXScript ");
    out[10..10 + version.len()].copy_from_slice(version);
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
    // Descriptor 0: the label index; descriptor 1: the UTF-16LE name area.
    put(index_offset as u32, &mut out, 0x38);
    put((labels.len() * 8) as u32, &mut out, 0x3C);
    put(names_offset as u32, &mut out, 0x40);

    let mut names_blob = Vec::new();
    let mut name_offsets = Vec::with_capacity(labels.len());
    for (name, _) in labels {
        name_offsets.push((names_blob.len() / 2) as u32);
        for unit in name.encode_utf16() {
            names_blob.extend_from_slice(&unit.to_le_bytes());
        }
        names_blob.extend_from_slice(&[0, 0]);
    }
    put(names_blob.len() as u32, &mut out, 0x44);

    out[code_offset..code_offset + code.len()].copy_from_slice(code);
    for (id, (_, code_off)) in labels.iter().enumerate() {
        put(*code_off, &mut out, index_offset + 8 * id);
        put(name_offsets[id], &mut out, index_offset + 8 * id + 4);
    }
    out.extend_from_slice(&names_blob);

    // Descriptor 2/3 (object names) and 6/7 (script variables).
    append_name_table(&mut out, 2, 3, names);
    append_name_table(&mut out, 6, 7, variables);
    out
}

/// Appends one `(u32 index, UTF-16LE blob)` descriptor pair to a synthetic
/// `BSXScript 3.3` container.
fn append_name_table(
    out: &mut Vec<u8>,
    index_descriptor: usize,
    blob_descriptor: usize,
    entries: &[&str],
) {
    let index_at = out.len() as u32;
    let mut blob = Vec::new();
    let mut offsets = Vec::with_capacity(entries.len());
    for entry in entries {
        offsets.push((blob.len() / 2) as u32);
        for unit in entry.encode_utf16() {
            blob.extend_from_slice(&unit.to_le_bytes());
        }
        blob.extend_from_slice(&[0, 0]);
    }
    for offset in &offsets {
        out.extend_from_slice(&offset.to_le_bytes());
    }
    put(index_at, out, 0x38 + index_descriptor * 8);
    put(
        (offsets.len() * 4) as u32,
        out,
        0x38 + index_descriptor * 8 + 4,
    );
    put(out.len() as u32, out, 0x38 + blob_descriptor * 8);
    put(blob.len() as u32, out, 0x38 + blob_descriptor * 8 + 4);
    out.extend_from_slice(&blob);
}

// ---- bytecode fixtures (design §02.10.6) -----------------------------------

/// The same container plus the descriptor 10/11 speaker-name table and the
/// descriptor 12/13 message pool: each a `u32` index of UTF-16 code-unit
/// offsets into a NUL-terminated UTF-16LE block (the layout 09.1e extracts and
/// the `0x1d` operands index).
fn build_program_with_messages(
    version: &[u8],
    code: &[u8],
    labels: &[(&str, u32)],
    names: &[&str],
    variables: &[&str],
    speakers: &[&str],
    messages: &[&str],
) -> Vec<u8> {
    let mut out = build_program_with_tables(version, code, labels, names, variables);
    append_name_table(&mut out, 10, 11, speakers);
    append_name_table(&mut out, 12, 13, messages);
    out
}

/// One `0x1d variant 0` display-message instruction (6 bytes: message index at
/// +2, no speaker field).
fn message_line(message: u32) -> Vec<u8> {
    let mut bytes = vec![0x1D, 0];
    bytes.extend_from_slice(&message.to_le_bytes());
    bytes
}

/// One `0x1d variant 1` display-message instruction: message index at +2, the
/// speaker-name index at +6 (10 bytes).
fn message_line_with_speaker(message: u32, speaker: u32) -> Vec<u8> {
    let mut bytes = vec![0x1D, 1];
    bytes.extend_from_slice(&message.to_le_bytes());
    bytes.extend_from_slice(&speaker.to_le_bytes());
    bytes
}

/// One 12-byte unary form (`0x1A`–`0x1C`/`0x3D`) with the measured operand
/// layout: destination kind at +6, width at +7, id at +8.
fn unary12(op: u8, kind: u8, width: u8, id: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 12];
    bytes[0] = op;
    bytes[6] = kind;
    bytes[7] = width;
    bytes[8..12].copy_from_slice(&id.to_le_bytes());
    bytes
}

/// One `0x38 <id>` label marker.
fn marker(id: u32) -> Vec<u8> {
    let mut bytes = vec![0x38];
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes
}

/// One 5-byte label/offset operand instruction.
fn operand(op: u8, value: u32) -> Vec<u8> {
    let mut bytes = vec![op];
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes
}

/// The 18-byte operator form (`0x12` mov in the sample): a length with an
/// unproven operand layout.
fn operator_18(op: u8) -> Vec<u8> {
    let mut bytes = vec![op];
    bytes.extend_from_slice(&[0u8; 17]);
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

/// One record in the census form: `op` @0, `target` @4, `args` @8, then three
/// slots whose `kind` defaults to a continuation marker (0x8F) with width 32.
fn record(op: u32, target: u32, args: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; RECORD_LEN];
    put(op, &mut bytes, 0x00);
    put(target, &mut bytes, 0x04);
    put(args, &mut bytes, 0x08);
    for slot in 0..3 {
        let at = 0x0C + slot * 0x14;
        put(0x8F, &mut bytes, at);
        bytes[at + 0x0D] = 32;
    }
    bytes
}

// ---- recording host --------------------------------------------------------

struct FixtureHost {
    assets: Vec<(String, Vec<u8>)>,
    now: u64,
    /// The shared command stream the machine submitted, in order: the
    /// observable frame the 02.10c anchors inspect.
    commands: Vec<Command>,
    /// The shared scene model the same batches were applied to. It is the
    /// validator the device runs (`crysirror_core::state`), so a frame the
    /// runtime would refuse fails here instead of being recorded.
    scene: SceneState,
    /// The sizes of the image resources the title scene published.
    published: Vec<[u32; 2]>,
    /// The client Save mount's files: the rewritten save store, shared across
    /// a restart (a second host/machine) in the round-trip test.
    saves: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl FixtureHost {
    fn new(assets: &[(&str, Vec<u8>)]) -> Self {
        Self::new_with_saves(assets, Arc::new(Mutex::new(BTreeMap::new())))
    }

    fn new_with_saves(
        assets: &[(&str, Vec<u8>)],
        saves: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    ) -> Self {
        Self {
            assets: assets
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.clone()))
                .collect(),
            now: NOW,
            commands: Vec::new(),
            scene: SceneState::default(),
            published: Vec::new(),
            saves,
        }
    }
}

/// The client Save mount as an in-memory map. The rewritten save writes
/// `bishop/rewrite/no###`; a test can plant a corrupt file at the same path.
struct SaveStore(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

impl ClientStorage for SaveStore {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }

    fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
        self.0
            .lock()
            .unwrap()
            .remove(path.relative())
            .map(|_| ())
            .ok_or(crysirror_core::Error::NotFound)
    }

    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
        assert_eq!(mount, Mount::Save);
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .filter_map(|path| path.strip_prefix(&prefix))
            .filter(|rest| !rest.contains('/'))
            .map(str::to_owned)
            .collect())
    }
}

impl FileSystem for FixtureHost {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(client, CLIENT);
        assert_eq!(path.mount(), Mount::Asset);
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

impl HostServices for FixtureHost {
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        assert_eq!(client, CLIENT);
        // The device's own acceptance: `invalid: text style` (empty face, zero
        // size, empty layout), an empty rectangle, the batch and text budgets.
        self.scene
            .apply_batch(client, commands, Limits::default())?;
        self.commands.extend_from_slice(commands);
        Ok(())
    }

    fn now_ms(&self) -> u64 {
        self.now
    }

    fn publish_image_resource(
        &mut self,
        client: ClientId,
        id: u32,
        image: std::sync::Arc<dyn ImageResource>,
    ) -> crysirror_core::Result<UploadedImage> {
        assert_eq!(client, CLIENT);
        let size = image.size();
        let path = VfsPath::new(
            Mount::Asset,
            &format!("__image_resource/{}-{id}", self.published.len()),
        )?;
        self.published.push(size);
        Ok(UploadedImage {
            path,
            size,
            opaque: image.opaque(),
        })
    }

    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(Arc::new(SaveStore(self.saves.clone())))
    }
}

fn config() -> Config {
    Config {
        archives: vec![BOOT_ARCHIVE.to_string()],
        canvas: CANVAS,
    }
}

/// A machine whose boot volume carries `boot` and whose post-boot stream is a
/// synthetic Enigma record program (the `with_record_program` seam; the
/// production `data/bsxx.dat` is bytecode, not a record stream).
fn machine_with(boot: &str, code: &[u8]) -> (Machine, FixtureHost) {
    let host = FixtureHost::new(&[(
        BOOT_ARCHIVE,
        build_bsa(&[(BOOT_SCRIPT, boot.as_bytes())]),
    )]);
    let machine = Machine::with_record_program(CLIENT, config(), code.to_vec())
        .expect("synthetic config validates");
    (machine, host)
}

/// A production machine whose `data/bsxx.dat` asset is the synthetic
/// `BSXScript 3.3` container.
fn machine_with_pack(boot: &str, pack: Vec<u8>) -> (Machine, FixtureHost) {
    let host = FixtureHost::new(&[
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, boot.as_bytes())]),
        ),
        (SCRIPT_PACK, pack),
    ]);
    let machine = Machine::new(CLIENT, config()).expect("synthetic config validates");
    (machine, host)
}

/// The shipped `boot.lua` shape: random seed, key constants, `split`, the two
/// save tables, plus observations this suite pins.
const BOOT: &str = r#"
math.randomseed( 0 );
KEY_A	= 0x41;
KEY_B	= 0x42;
function split( s, delim )
	delim	= delim or ",";
	if string.find( s, delim ) == nil then
		return { s };
	end
	local	result	= {};
	local	pattern	= "(.-)" .. delim .. "()";
	local	last;
	for token, pos in string.gmatch( s, pattern ) do
		result[#result + 1]	= token;
		last	= pos;
	end
	result[#result + 1]	= string.sub( s, last );
	return result;
end
CommonData	= CommonData or {};
PrivateData	= PrivateData or {};

-- The shipped boot.lua's save helpers (design §02.10.10): the rewritten save
-- calls the script's own helpers, whose OutputData/InputData bindings record
-- the request.
function StoreCommonData( _out )
	OutputData( _out, CommonData );
end
function RestoreCommonData( _in )
	InputData( _in, CommonData );
end
function StorePrivateData( _out )
	OutputData( _out, PrivateData );
end
function RestorePrivateData( _in )
	InputData( _in, PrivateData );
end

boot_seen	= "shared-lua";
boot_tokens	= #split( "a,b,c" );
boot_number	= math.type( 1 );
"#;

fn error_text(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

/// The dialect control needs a host that never runs: a pure Lua chunk reaches
/// no binding.
struct Silent;

impl crysirror_lua::Host for Silent {
    fn call(
        &mut self,
        _: &mut Lua,
        id: u32,
        _: Vec<Value>,
    ) -> anyhow::Result<Vec<Value>> {
        panic!("the dialect control calls no host binding, got id {id}")
    }
}

// ---- the five frozen anchors ----------------------------------------------

/// The boot script runs on the shared Lua VM in the profile dialect, then the
/// Enigma record program reaches the record machine and fails with its pc.
#[test]
fn bishop_boot_lua_runs_on_shared_lua_vm() {
    // One record the engine's dispatcher never reaches (0x62 falls through the
    // comparison chain back to the main loop) is enough to prove the machine
    // reads the record stream: it must name the opcode and the program
    // counter, never decode it as something else.
    // The fixture hands the test the concrete machine the adapter boots, not a
    // test double: the annotation is the check.
    let (mut machine, mut host): (Machine, FixtureHost) = machine_with(BOOT, &record(0x62, 0, 0));
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the synthetic boot script runs on the shared VM");
    assert!(
        matches!(yielded, VmYield::WaitUntil(deadline) if deadline == NOW + 16),
        "the boot tick yields one frame boundary, got {yielded:?}"
    );
    assert!(machine.boot_chain().is_empty(), "the fixture loads no unit");
    // Globals the script defines are visible to the host: this is a Lua VM, not
    // a reimplementation, and the real `split` body works unchanged.
    assert!(machine.global("boot_seen").raw_eq(&Value::str("shared-lua")));
    assert!(machine.global("boot_tokens").raw_eq(&Value::Int(3)));
    assert!(matches!(machine.global("split"), Value::Function(_)));
    assert!(matches!(machine.global("CommonData"), Value::Table(_)));
    assert!(machine.global("KEY_A").raw_eq(&Value::Int(0x41)));

    // The record stream then fails by name with its pc.
    let error = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect_err("an opcode outside every census table is never executed");
    let text = error_text(&error);
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("0x62"), "{text}");
    assert_eq!(machine.pc(), 0, "a refused record does not advance the pc");

    // The census native-call form names its target instead.
    let (mut machine, mut host) = machine_with(BOOT, &record(0x231, 0x7D98A8, 0x10));
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an unbound native call is refused"),
    );
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("native call 0x007d98a8"), "{text}");
}

/// An exhausted instruction budget is a yield, not an error: the host keeps the
/// tick and decides when to resume.
#[test]
fn bishop_budget_exhaustion_yields() {
    let (mut machine, mut host) = machine_with("while true do end\n", &[]);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 200)
        .expect("budget exhaustion is reported as a yield");
    assert_eq!(yielded, VmYield::BudgetExhausted);
    assert!(!machine.halted());
    assert_eq!(machine.pc(), 0, "the stream was never admitted");
    // Deterministic: the same allowance reports the same yield again.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 200)
            .expect("repeat"),
        VmYield::BudgetExhausted
    );
}

/// The dialect comes from the profile constant, and that constant has an
/// observable effect: Lua 5.3 compiles `1` as an integer, Lua 5.1 as a float.
#[test]
fn bishop_dialect_comes_from_profile_constant() {
    assert_eq!(DIALECT, Dialect::Lua51);
    let (mut machine, mut host) = machine_with(BOOT, &[]);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot");
    assert_eq!(machine.dialect(), DIALECT);
    assert!(
        machine.global("boot_number").raw_eq(&Value::str("float")),
        "a Lua 5.1 literal is a float, got {:?}",
        machine.global("boot_number")
    );
    // Control: the same source under the default 5.3 dialect reports an integer,
    // so the observation above really distinguishes the two.
    let mut lua53 = Lua::with_dialect(Dialect::Lua53);
    let chunk = lua53
        .compile(b"return math.type( 1 )", "dialect control")
        .expect("control chunk compiles");
    let values = lua53
        .call(&chunk, Vec::new(), &mut Silent)
        .expect("control chunk runs");
    assert!(values[0].raw_eq(&Value::str("integer")));
}

/// Two boots of the same inputs reach the same state: nothing runs in
/// `Machine::new`, so a reboot cannot inherit a previous run.
#[test]
fn bishop_machine_reboot_reaches_same_boot_state() {
    let (mut first, mut first_host) = machine_with(BOOT, &[]);
    let (mut second, mut second_host) = machine_with(BOOT, &[]);
    let before = (first.dialect(), first.boot_chain().to_vec(), first.pc(), first.halted());
    assert_eq!(first.pc(), 0);
    let first_yield = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("first boot");
    let second_yield = second
        .step(&mut second_host, InputFrame::default(), 4_096)
        .expect("second boot");
    assert_eq!(first_yield, second_yield);
    for name in ["boot_seen", "boot_tokens", "boot_number", "KEY_A"] {
        assert!(
            first.global(name).raw_eq(&second.global(name)),
            "global {name} differs across boots"
        );
    }
    assert_eq!(first.boot_chain(), second.boot_chain());
    assert_eq!(first.pc(), second.pc());
    assert_eq!(first.halted(), second.halted());
    // The reboot started clean: a fresh machine before its first step carries
    // no boot state at all.
    let (fresh, _host) = machine_with(BOOT, &[]);
    assert_eq!(
        (fresh.dialect(), fresh.boot_chain().to_vec(), fresh.pc(), fresh.halted()),
        before
    );
    // With no records the record stream reports the end of the program.
    let ended = first
        .step(&mut first_host, InputFrame::default(), 4_096)
        .expect("an empty record stream ends the program");
    assert_eq!(ended, VmYield::Halted);
}

/// Only the supported profiles open; every other container fails by name, both at the
/// container entry point and through a machine boot.
#[test]
fn bishop_unsupported_bsx_profile_fails() {
    let pack = open_script_pack(&build_program(b"3.3", &[], &[]))
        .expect("the supported profile opens");
    assert_eq!(pack.profile, PROFILE);
    assert_eq!(pack.chunk(CODE_CHUNK), Some(&[][..]));
    for (version, id) in [(b"3.1", "bishop-bsx-3.1"), (b"3.2", "bishop-bsx-3.2")] {
        let pack = open_script_pack(&build_program(version, &[], &[])).expect("an older profile");
        assert_eq!(pack.profile, id);
    }

    let error = open_script_pack(&build_program(b"3.0", &[], &[]))
        .expect_err("an unclassified BSXScript version is refused");
    let text = error_text(&error);
    assert!(text.contains("unsupported BSXScript profile 3.0"), "{text}");

    let error = open_script_pack(b"BSA-not-a-script-pack")
        .expect_err("a foreign container is refused");
    assert!(
        error_text(&error).contains("BSXScript signature mismatch"),
        "{error:#}"
    );

    let (mut machine, mut host) = machine_with_pack(BOOT, build_program(b"3.0", &[], &[]));
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("the machine refuses a 3.0 pack"),
    );
    assert!(text.contains("unsupported BSXScript profile 3.0"), "{text}");
    assert!(text.contains(SCRIPT_PACK), "{text}");
}

/// An install without `embed.bsa` (the 2014 to 2020 programs have no Lua) boots
/// straight into its container.
#[test]
fn bishop_boots_without_a_lua_boot_volume() {
    let pack = build_program(b"3.1", &marker(0), &[("boot", 0)]);
    let mut host = FixtureHost::new(&[(SCRIPT_PACK, pack)]);
    let mut config = config();
    config.archives = vec!["data/define.bsa".to_owned()];
    let mut machine = Machine::new(CLIENT, config).expect("the config needs no boot volume");
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the container opens without boot.lua");
    assert!(machine.boot_chain().is_empty());
    let ended = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the program runs");
    assert_eq!(ended, VmYield::Halted);
    assert_eq!(machine.current_label(), Some(0));
}

#[test]
fn bishop_bsx31_alias_table_starts_at_header_end_when_0x20_is_variable_count() {
    let mut pack = build_program_with_tables(
        b"3.1",
        &marker(0),
        &[("boot", 0)],
        &[],
        &["#day", "#time", "#select_type"],
    );
    // Header @0x20 holds the variable count (3 < 0xA8); the alias table itself
    // begins directly after the 14 descriptors at HEADER_END (0xA8).
    put(3, &mut pack, 0x20);
    put(1, &mut pack, 0x28);
    let alias_at = crysirror_bishop::script::HEADER_END;
    pack[alias_at..alias_at + 2].copy_from_slice(&1000u16.to_le_bytes());
    pack[alias_at + 2..alias_at + 4].copy_from_slice(&0x0103u16.to_le_bytes());
    put(2, &mut pack, alias_at + 4);

    let program = BsxProgram::open(&pack).expect("BSXScript 3.1 with @0x20 < 0xA8 opens");
    assert_eq!(program.profile(), "bishop-bsx-3.1");
    let alias = program.alias(1000).expect("alias id 1000 decoded at 0xA8");
    assert_eq!(alias.kind, 0x0103);
    assert_eq!(alias.slot, 2);
}

#[test]
fn bishop_is_background_object_accepts_four_and_five_digit_forms() {
    assert!(crysirror_bishop::image::is_background_object("bg04001ab"));
    assert!(crysirror_bishop::image::is_background_object("bg01001bb"));
    assert!(crysirror_bishop::image::is_background_object("bg0100b"));
    assert!(crysirror_bishop::image::is_background_object("bg0302a"));
    assert!(!crysirror_bishop::image::is_background_object("bg010b"));
    assert!(!crysirror_bishop::image::is_background_object("bg01001"));
    assert!(!crysirror_bishop::image::is_background_object("ch0100b"));
}

// ---- record machine fixtures (design §02.10.5) -----------------------------
//
// Each record below is built in the materialised 0x48 form the engine's loader
// produces: op @0, flag mask or native target @4, argument word @8, then three
// 0x14-byte slots (kind @+0, refA @+4, refB @+8, reloc @+0xC, width @+0xD,
// observed byte @+0xE, stride @+0xF, addend @+0x10). The handler RVAs in the
// comments are the dispatch entries of design §02.10.5.

/// The dword accessors of the 53-entry register table.
const EAX_FULL: u32 = 37;
const ECX_FULL: u32 = 38;
const EDX_FULL: u32 = 39;
const EBX_FULL: u32 = 40;
const ESP_FULL: u32 = 41;
const EBP_FULL: u32 = 42;
const ESI_FULL: u32 = 43;
const EDI_FULL: u32 = 44;
/// AL: byte 0 of dword 0; DL byte 0 of dword 2; SI the low word of dword 6.
const AL: u32 = 1;
const DL: u32 = 3;
const SI: u32 = 27;
/// r10/r11, the string cursors (dwords 10 and 11).
const STRING_SOURCE_REG: u32 = 47;
const STRING_TARGET_REG: u32 = 48;

const CF: u32 = 0x1;
const PF: u32 = 0x4;
const AF: u32 = 0x10;
const ZF: u32 = 0x40;
const SF: u32 = 0x80;
const DF: u32 = 0x400;
const OF: u32 = 0x800;

#[derive(Clone, Copy)]
struct Operand {
    kind: u32,
    ref_a: u32,
    ref_b: u32,
    reloc: bool,
    width: u8,
    stride: u8,
    addend: u32,
}

impl Operand {
    fn nil(width: u8) -> Self {
        Self {
            kind: 0,
            ref_a: 0,
            ref_b: 0,
            reloc: false,
            width,
            stride: 0,
            addend: 0,
        }
    }

    fn reg(accessor: u32, width: u8) -> Self {
        Self {
            kind: 0x8C,
            ref_a: accessor,
            ..Self::nil(width)
        }
    }

    fn imm(value: u32, width: u8) -> Self {
        Self {
            kind: 0x8F,
            addend: value,
            ..Self::nil(width)
        }
    }

    /// Kind 0x90 immediate: the `0x2B`/`0x60` jump-and-call form.
    fn immediate(value: u32, width: u8) -> Self {
        Self {
            kind: 0x90,
            addend: value,
            ..Self::nil(width)
        }
    }

    fn mem(ref_a: u32, ref_b: u32, stride: u8, addend: u32, width: u8) -> Self {
        Self {
            kind: 0x8D,
            ref_a,
            ref_b,
            reloc: false,
            width,
            stride,
            addend,
        }
    }
}

const NIL: Operand = Operand {
    kind: 0,
    ref_a: 0,
    ref_b: 0,
    reloc: false,
    width: 32,
    stride: 0,
    addend: 0,
};

fn ins(op: u32, target: u32, args: u32, slots: [Operand; 3]) -> Vec<u8> {
    let mut bytes = vec![0u8; RECORD_LEN];
    put(op, &mut bytes, 0x00);
    put(target, &mut bytes, 0x04);
    put(args, &mut bytes, 0x08);
    for (index, operand) in slots.iter().enumerate() {
        let at = 0x0C + index * 0x14;
        put(operand.kind, &mut bytes, at);
        put(operand.ref_a, &mut bytes, at + 4);
        put(operand.ref_b, &mut bytes, at + 8);
        bytes[at + 0x0C] = u8::from(operand.reloc);
        bytes[at + 0x0D] = operand.width;
        bytes[at + 0x0E] = 0x20;
        bytes[at + 0x0F] = operand.stride;
        put(operand.addend, &mut bytes, at + 0x10);
    }
    bytes
}

fn program(records: &[Vec<u8>]) -> Vec<u8> {
    records.concat()
}

/// INC dword EAX without a flag mask.
fn inc_eax() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL])
}

fn inc_ecx() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL])
}

fn inc_edx() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(EDX_FULL, 32), NIL, NIL])
}

fn inc_al() -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(AL, 8), NIL, NIL])
}

fn dec_al() -> Vec<u8> {
    ins(0x01, 0, 0, [Operand::reg(AL, 8), NIL, NIL])
}

fn dec_cursor(accessor: u32) -> Vec<u8> {
    ins(0x01, 0, 0, [Operand::reg(accessor, 32), NIL, NIL])
}

fn inc_cursor(accessor: u32) -> Vec<u8> {
    ins(0x02, 0, 0, [Operand::reg(accessor, 32), NIL, NIL])
}

fn nop() -> Vec<u8> {
    ins(0x03, 0, 0, [NIL, NIL, NIL])
}

fn booted(code: &[u8]) -> (Machine, FixtureHost) {
    let (mut machine, mut host) = machine_with(BOOT, code);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot tick runs");
    assert_eq!(yielded, VmYield::WaitUntil(NOW + 16));
    (machine, host)
}

/// Boots and runs the record stream to its end.
fn run(code: &[u8]) -> Machine {
    let (mut machine, mut host) = booted(code);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the fixture records execute");
    assert_eq!(yielded, VmYield::Halted, "the fixture program ends");
    machine
}

/// Boots and returns the named refusal of the record stream.
fn refused(code: &[u8]) -> String {
    let (mut machine, mut host) = booted(code);
    let error = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect_err("the record stream is refused");
    error_text(&error)
}

/// Boots, refuses the record stream, and hands back the machine so the frozen
/// effects performed before the refusal stay observable.
fn refused_with_state(code: &[u8]) -> (Machine, String) {
    let (mut machine, mut host) = booted(code);
    let error = machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect_err("the record stream is refused");
    (machine, error_text(&error))
}

/// Runs one Jcc and reports whether the fall-through marker executed: `true`
/// means the branch was not taken. The jump marker (EDX) proves the taken
/// target was reachable; the fall-through marker is dword 12, which none of the
/// flag setups touch.
fn jcc_case(op: u32, setup: Vec<Vec<u8>>) -> bool {
    let index = setup.len() as u32;
    let mut records = setup;
    records.push(ins(
        op,
        0,
        0,
        [Operand::immediate(index + 2, 32), NIL, NIL],
    ));
    records.push(ins(0x02, 0, 0, [Operand::reg(49, 32), NIL, NIL])); // r12
    records.push(inc_edx()); // jump-target marker
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[2], 1,
        "opcode 0x{op:02x}: the jump-target record is always reachable"
    );
    machine.registers()[12] == 1
}

/// Runs one SETcc after the setup records and reports the dword EAX it wrote.
fn setcc_case(op: u32, setup: Vec<Vec<u8>>) -> u32 {
    let mut records = setup;
    records.push(ins(op, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]));
    run(&program(&records)).registers()[0]
}

/// MOV (0x52) in the plain sub-form: slot 0 receives slot 1.
fn mov(slot0: Operand, slot1: Operand) -> Vec<u8> {
    ins(0x52, 0, 0, [slot0, slot1, NIL])
}

/// MOV register ← immediate.
fn mov_imm(target: Operand, value: u32) -> Vec<u8> {
    mov(target, Operand::imm(value, target.width))
}

/// NEG of 0x80000000 sets OF: build EAX = 0x80000000 with BSWAP, then negate.
fn negated_int_min() -> Vec<Vec<u8>> {
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x06, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]));
    records.push(ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]));
    records
}

// ---- anchor: the positive opcode map ---------------------------------------

/// The control-and-basics range 0x00..=0x39 evaluates exactly as design
/// §02.10.5 froze it. Each block names the opcode and its handler RVA; the
/// whole dispatch table at 0x753B90 (58 entries) is covered by the arithmetic,
/// string, flag, shift and branch cases below.
#[test]
fn bishop_opcode_map_covers_basics() {
    // 0x01 DEC (0x756D1B), 0x02 INC (0x756C71), 0x03 NOP (0x753D87). Mask
    // 0x9E selects PF/AF/ZF/SF/OF (INC/DEC keep CF).
    let machine = run(&program(&[
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x01, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        nop(),
    ]));
    assert_eq!(machine.registers()[0], 1, "INC, INC, DEC, NOP");
    assert_eq!(machine.flags(), 0, "DEC 2 -> 1 clears every selected flag");
    let machine = run(&program(&[ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFF, "DEC 0 wraps");
    assert_eq!(
        machine.flags(),
        PF | AF | SF,
        "DEC 0: even parity, borrow, sign"
    );

    // 0x06 BSWAP (0x753E9D): byte order of the 32-bit slot value.
    let machine = run(&program(&[
        inc_eax(),
        ins(0x06, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0x0100_0000);

    // 0x04 SHLD (0x753D8D) and 0x05 SHRD (0x753E15): the (v1:v0) pair shifted
    // by v2 & 0x1F, low half back to slot 0. A 16-bit slot uses 16-bit halves.
    let machine = run(&program(&[
        inc_eax(),
        inc_ecx(),
        ins(
            0x04,
            0,
            0,
            [
                Operand::reg(EAX_FULL, 16),
                Operand::reg(ECX_FULL, 16),
                Operand::imm(15, 16),
            ],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000, "SHLD 1:1 by 15");
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        inc_ecx(),
        ins(
            0x05,
            0,
            0,
            [
                Operand::reg(EAX_FULL, 16),
                Operand::reg(ECX_FULL, 16),
                Operand::imm(1, 16),
            ],
        ),
    ]));
    assert_eq!(machine.registers()[0] & 0xffff, 0x8001, "SHRD 2:1 by 1");

    // 0x09 IMUL (0x754239), one operand: AL x v0 -> AX, overflow sets CF/OF.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x09, 0, 0, [Operand::imm(5, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 15, "3 x 5 fits AX");
    assert_eq!(machine.flags() & (CF | OF), 0);
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x09, 0, 0, [Operand::imm(2, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[0] & 0xffff,
        0xFF00,
        "-128 x 2 = -256 in AX"
    );
    assert_eq!(machine.flags(), CF | OF, "IMUL overflow sets CF and OF");

    // 0x0A MUL (0x7545D8): high half non-zero sets CF/OF.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x0A, 0, 0, [Operand::imm(5, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 15);
    assert_eq!(machine.flags(), 0);
    let mut records = Vec::new();
    for _ in 0..128 {
        records.push(inc_al());
    }
    records.push(ins(0x0A, 0, 0, [Operand::imm(2, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xffff, 256);
    assert_eq!(machine.flags(), CF | OF);

    // 0x07 IDIV (0x753EFF) and 0x08 DIV (0x754098), 8-bit: AX implicit
    // dividend, quotient -> AL, remainder -> AH.
    let mut records = Vec::new();
    for _ in 0..100 {
        records.push(inc_eax());
    }
    records.push(ins(0x08, 0, 0, [Operand::imm(7, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0], 0x020E, "100 / 7 = 14 r 2");
    let mut records = Vec::new();
    for _ in 0..7 {
        records.push(inc_eax());
    }
    records.push(ins(0x07, 0, 0, [Operand::imm(0xFE, 8), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(
        machine.registers()[0],
        0x01FD,
        "7 idiv -2 = -3 r 1 (AL = 0xFD, AH = 0x01)"
    );

    // 16-bit divisions: DX:AX implicit dividend, quotient -> AX, remainder -> DX.
    let mut records = Vec::new();
    for _ in 0..100 {
        records.push(inc_eax());
    }
    records.push(ins(0x08, 0, 0, [Operand::imm(7, 16), NIL, NIL]));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0], 14, "quotient in AX");
    assert_eq!(machine.registers()[2], 2, "remainder in DX");

    // 32-bit MUL: EAX x v0 -> EDX:EAX; 2^16 x 2^16 overflows the low dword.
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(16, 32), NIL],
        ),
        ins(0x0A, 0, 0, [Operand::imm(0x1_0000, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0);
    assert_eq!(machine.registers()[2], 1);
    assert_eq!(machine.flags() & (CF | OF), CF | OF);

    // 32-bit IMUL: 1 x -1 = -1 fits EAX, so no overflow.
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x09,
            0,
            0,
            [Operand::imm(0xFFFF_FFFF, 32), NIL, NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFF);
    assert_eq!(machine.registers()[2], 0xFFFF_FFFF);
    assert_eq!(machine.flags() & (CF | OF), 0);

    // 0x0B NEG (0x754829) and 0x0C NOT (0x7548D0).
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFE);
    assert_eq!(machine.flags(), CF | AF | SF, "0 - 2");
    let machine = run(&program(&[
        inc_eax(),
        inc_eax(),
        ins(0x0C, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFD);
    assert_eq!(machine.flags(), 0, "NOT touches no flag");

    // 0x1C..=0x1F STC/CLC/STD/CLD (0x754E2E/46/5E/76), 0x21 CMC (0x754EB1),
    // 0x20 CDQ (0x754E8E).
    assert_eq!(run(&program(&[ins(0x1C, 0, 0, [NIL, NIL, NIL])])).flags(), CF);
    assert_eq!(run(&program(&[ins(0x1E, 0, 0, [NIL, NIL, NIL])])).flags(), DF);
    assert_eq!(
        run(&program(&[
            ins(0x1C, 0, 0, [NIL, NIL, NIL]),
            ins(0x21, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CMC flips CF"
    );
    assert_eq!(
        run(&program(&[
            ins(0x1E, 0, 0, [NIL, NIL, NIL]),
            ins(0x1F, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CLD clears DF"
    );
    assert_eq!(
        run(&program(&[
            ins(0x1C, 0, 0, [NIL, NIL, NIL]),
            ins(0x1D, 0, 0, [NIL, NIL, NIL]),
        ]))
        .flags(),
        0,
        "CLC clears CF"
    );
    let machine = run(&program(&[
        ins(0x01, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x20, 0, 0, [NIL, NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[2], 0xFFFF_FFFF, "CDQ sign-fills EDX");

    // 0x0D..=0x1B string family (0x754950): STOS/LODS at byte width, then
    // CMPSB and SCASB at the same addresses.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 3, EDI = 1
    records.push(inc_al()); // AL = 4
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 4, EDI = 2
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // AL = [0], ESI = 1
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // AL = [1], ESI = 2
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 4);
    assert_eq!(machine.registers()[10], 2, "string ESI");
    assert_eq!(machine.registers()[11], 2, "string EDI");
    records.push(dec_cursor(STRING_SOURCE_REG)); // 2 -> 1
    records.push(dec_cursor(STRING_SOURCE_REG)); // 1 -> 0
    records.push(dec_cursor(STRING_TARGET_REG)); // 2 -> 1
    records.push(ins(0x16, 0, 0, [NIL, NIL, NIL])); // CMPSB [0]-[1] = 3-4
    let machine = run(&program(&records));
    assert_eq!(machine.flags(), CF | PF | AF | SF, "3 - 4");
    assert_eq!(machine.registers()[10], 1);
    assert_eq!(machine.registers()[11], 2);
    records.push(dec_cursor(STRING_TARGET_REG)); // 2 -> 1
    records.push(ins(0x19, 0, 0, [NIL, NIL, NIL])); // SCASB AL(4)-[1](4)
    let machine = run(&program(&records));
    assert_eq!(machine.flags(), PF | ZF, "equal operands");
    assert_eq!(machine.registers()[11], 2);

    // 0x22..=0x29 rotates and shifts (0x754EDC/0x755167/0x7553DE/0x755657/
    // 0x75592F/0x755BF1/0x755EB2). In-loop CF/OF are observable even with a
    // zero mask.
    let machine = run(&program(&[
        inc_eax(),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(
            0x22,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000_0000, "RCR 1 through CF");
    assert_eq!(machine.flags(), CF | OF);
    let machine = run(&program(&[
        inc_eax(),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(
            0x23,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 3, "RCL 1 through CF");
    assert_eq!(machine.flags(), 0);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x10, "SHL by 4");
    assert_eq!(machine.flags(), AF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
        ins(
            0x29,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 1, "SHR by 4");
    assert_eq!(machine.flags(), AF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(31, 32), NIL],
        ),
        ins(
            0x25,
            0x9F,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xF800_0000, "SAR by 4 sign-fills");
    assert_eq!(machine.flags(), CF | PF | SF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x24,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(31, 32), NIL],
        ),
        inc_eax(),
        ins(
            0x26,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 3, "ROL 0x80000001 by 1");
    assert_eq!(machine.flags(), CF | OF);
    let machine = run(&program(&[
        inc_eax(),
        ins(
            0x27,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x8000_0000, "ROR 1 by 1");
    assert_eq!(machine.flags(), CF | OF);

    // 0x2A LOOP (0x756136) and 0x2B JMP (0x756153): slot 0's addend is the
    // target record index (the native esi).
    let machine = run(&program(&[
        inc_ecx(),
        ins(0x2A, 0, 0, [Operand::immediate(0, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[1], 0, "LOOP falls through at zero");
    let machine = run(&program(&[
        inc_ecx(),
        inc_ecx(),
        ins(0x2A, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(),
    ]));
    assert_eq!(machine.registers()[1], 1, "LOOP decremented ECX");
    assert_eq!(machine.registers()[2], 1, "LOOP jumped to record 3");
    let machine = run(&program(&[
        ins(0x2B, 0, 0, [Operand::immediate(2, 32), NIL, NIL]),
        inc_ecx(),
        inc_edx(),
    ]));
    assert_eq!(machine.registers()[1], 0, "JMP skipped record 1");
    assert_eq!(machine.registers()[2], 1);

    // 0x2C..=0x39 Jcc: every condition is exercised on a flag word built by
    // the records above (0x7561D8..0x756402). The setup records leave the flag
    // word the condition reads; `jcc_case` returns whether the fall-through
    // marker ran (branch not taken).
    let zero_flags: Vec<Vec<u8>> = vec![];
    let zf_set: Vec<Vec<u8>> = vec![
        inc_ecx(),
        ins(0x01, 0x9E, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ];
    let even_parity: Vec<Vec<u8>> = vec![
        inc_ecx(),
        inc_ecx(),
        inc_ecx(),
        inc_ecx(),
        ins(0x01, 0x9E, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ];
    let sign_set: Vec<Vec<u8>> = vec![ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(ECX_FULL, 32), NIL, NIL],
    )];
    let carry_set: Vec<Vec<u8>> = vec![
        inc_eax(),
        ins(0x0B, 0x9F, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ];
    assert!(jcc_case(0x2C, zero_flags.clone()), "JZ falls through on ZF=0");
    assert!(!jcc_case(0x2C, zf_set.clone()), "JZ taken on ZF=1");
    assert!(!jcc_case(0x2D, zero_flags.clone()), "JNZ taken on ZF=0");
    assert!(jcc_case(0x2D, zf_set.clone()), "JNZ falls through on ZF=1");
    assert!(jcc_case(0x2E, zero_flags.clone()), "JS falls through on SF=0");
    assert!(!jcc_case(0x2E, sign_set.clone()), "JS taken on SF=1");
    assert!(!jcc_case(0x2F, zero_flags.clone()), "JNS taken on SF=0");
    assert!(
        !jcc_case(0x30, even_parity.clone()),
        "JP taken on even parity (3 has two bits)"
    );
    assert!(!jcc_case(0x31, zero_flags.clone()), "JNP taken on odd parity");
    assert!(
        jcc_case(0x31, even_parity.clone()),
        "JNP falls through on even parity"
    );
    assert!(!jcc_case(0x32, negated_int_min()), "JO taken on NEG INT_MIN");
    assert!(!jcc_case(0x33, zero_flags.clone()), "JNO taken on OF=0");
    assert!(!jcc_case(0x34, sign_set.clone()), "JL taken on SF != OF");
    assert!(!jcc_case(0x35, zero_flags.clone()), "JGE taken on SF == OF");
    assert!(
        jcc_case(0x35, sign_set.clone()),
        "JGE falls through on SF != OF"
    );
    assert!(!jcc_case(0x36, sign_set.clone()), "JLE taken on SF != OF");
    assert!(
        !jcc_case(0x37, negated_int_min()),
        "JG taken on SF == OF with ZF=0"
    );
    assert!(!jcc_case(0x38, carry_set.clone()), "JB taken on CF=1");
    assert!(jcc_case(0x38, zero_flags.clone()), "JB falls through on CF=0");
    assert!(!jcc_case(0x39, zero_flags.clone()), "JAE taken on CF=0");
    assert!(jcc_case(0x39, carry_set), "JAE falls through on CF=1");
}

// ---- anchor: the negative opcode surface -----------------------------------

/// Everything the decoded range does not cover still fails by name: unknown
/// opcodes, dispatched-but-undecoded opcodes, the frozen open items, and the
/// malformed slot, accessor, memory and division shapes.
#[test]
fn bishop_unknown_opcode_is_refused() {
    let text = refused(&program(&[ins(0x62, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("unknown BSXScript instruction 0x62"), "{text}");

    // 0x61/RET-YIELD is dispatched by the engine but returns to the host; the
    // continuation contract of that return value is not decoded.
    let text = refused(&program(&[ins(0x61, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("RET/YIELD"), "{text}");
    assert!(text.contains("host continuation"), "{text}");

    // 0x52 with a non-zero sub-form byte loads or stores through the x86 VM
    // data segment, whose FS base is not determined.
    let text = refused(&program(&[ins(
        0x52,
        0,
        0x4900,
        [Operand::reg(EAX_FULL, 32), Operand::imm(0, 32), NIL],
    )]));
    assert!(text.contains("VM data segment"), "{text}");
    assert!(text.contains("0x752980"), "{text}");

    // A POP with ESP at zero address space no record wrote fails by name.
    let text = refused(&program(&[ins(
        0x5B,
        0,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert!(text.contains("unmapped"), "{text}");

    // The table's open items: the 0x00 placeholder, BSWAP-16 and the 32-bit
    // signed divides.
    let text = refused(&program(&[ins(0x00, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("opcode 0x00"), "{text}");
    let text = refused(&program(&[ins(
        0x06,
        0,
        0,
        [Operand::reg(EAX_FULL, 16), NIL, NIL],
    )]));
    assert!(text.contains("BSWAP"), "{text}");
    assert!(text.contains("16-bit"), "{text}");
    let text = refused(&program(&[ins(
        0x07,
        0,
        0,
        [Operand::imm(2, 32), NIL, NIL],
    )]));
    assert!(text.contains("IDIV"), "{text}");
    assert!(text.contains("32-bit"), "{text}");
    let text = refused(&program(&[ins(
        0x08,
        0,
        0,
        [Operand::imm(2, 64), NIL, NIL],
    )]));
    assert!(text.contains("DIV"), "{text}");
    assert!(text.contains("32-bit"), "width 64 reads as 32: {text}");

    // A shift count past the operand width reaches an x86 pre-shift the
    // handler leaves undefined; it is refused rather than zero-filled.
    let text = refused(&program(&[ins(
        0x28,
        0,
        0,
        [Operand::reg(EAX_FULL, 8), Operand::imm(9, 8), NIL],
    )]));
    assert!(text.contains("shift count 9"), "{text}");
    assert!(text.contains("8-bit"), "{text}");

    // A relocated slot belongs to the VM data-segment operand path (base cell
    // 0x7D98B0) and stays refused until that leaf lands.
    let mut slot = Operand::mem(0, 0, 0, 0x100, 32);
    slot.reloc = true;
    let text = refused(&program(&[ins(0x02, 0, 0, [slot, NIL, NIL])]));
    assert!(text.contains("reloc"), "{text}");
    assert!(text.contains("0x7D98B0"), "{text}");

    // Malformed slots and accessors never resolve to a silent nil.
    let mut unknown = Operand::reg(EAX_FULL, 32);
    unknown.kind = 0x7E;
    let text = refused(&program(&[ins(0x02, 0, 0, [unknown, NIL, NIL])]));
    assert!(text.contains("slot kind 0x7e"), "{text}");
    let text = refused(&program(&[ins(
        0x02,
        0,
        0,
        [Operand::reg(60, 32), NIL, NIL],
    )]));
    assert!(text.contains("accessor 60"), "{text}");

    // Unwritten guest memory fails with its address.
    let text = refused(&program(&[ins(
        0x02,
        0,
        0,
        [Operand::mem(0, 0, 0, 0x1000, 32), NIL, NIL],
    )]));
    assert!(text.contains("0x1000"), "{text}");
    assert!(text.contains("unmapped"), "{text}");

    // Divide by zero and the host-exit continuation stay named.
    let text = refused(&program(&[ins(
        0x08,
        0,
        0,
        [Operand::imm(0, 8), NIL, NIL],
    )]));
    assert!(text.contains("divides by zero"), "{text}");
    let text = refused(&program(&[ins(
        0x2B,
        0,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert!(text.contains("exits to the host"), "{text}");

    // A jump outside the record stream is refused with both indices.
    let text = refused(&program(&[ins(
        0x2B,
        0,
        0,
        [Operand::immediate(9, 32), NIL, NIL],
    )]));
    assert!(text.contains("jump target record 9"), "{text}");
    assert!(text.contains("1-record stream"), "{text}");

    // IMUL forms outside the frozen one-operand catalogue.
    let text = refused(&program(&[ins(
        0x09,
        0,
        0,
        [Operand::nil(16), NIL, NIL],
    )]));
    assert!(text.contains("destination slot"), "{text}");
    let text = refused(&program(&[ins(
        0x09,
        0,
        0,
        [Operand::reg(EAX_FULL, 16), Operand::reg(ECX_FULL, 16), NIL],
    )]));
    assert!(text.contains("two/three-operand"), "{text}");
}

// ---- anchor: record decoding is stable -------------------------------------

/// `vm.rs#Record::decode` reads the same bytes into the same fields on every
/// step and every boot: two machines driven one record at a time stay
/// identical, a changed mask byte changes the flag effect, and a truncated
/// record or an out-of-range operand width fails by name instead of decoding.
#[test]
fn bishop_record_decode_is_stable() {
    let records = vec![
        inc_eax(),
        ins(0x02, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        nop(),
        ins(0x01, 0x9E, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
    ];
    let code = program(&records);
    let (mut first, mut first_host) = booted(&code);
    let (mut second, mut second_host) = booted(&code);
    for step in 0..records.len() {
        let one = first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("first machine decodes");
        let two = second
            .step(&mut second_host, InputFrame::default(), 1)
            .expect("second machine decodes");
        assert_eq!(one, two, "step {step}");
        assert_eq!(first.pc(), (step + 1) * RECORD_LEN, "step {step}");
        assert_eq!(first.registers(), second.registers(), "step {step}");
        assert_eq!(first.flags(), second.flags(), "step {step}");
    }
    assert_eq!(
        first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("the stream ends"),
        VmYield::Halted
    );
    assert_eq!(first.registers(), second.registers());
    assert_eq!(
        first.flags(),
        0,
        "INC, then DEC, then INC, then DEC 2 -> 1 clears the selected flags"
    );

    // One byte of the record changes the decoded field: the mask 0x9F also
    // selects CF, 0x9E does not.
    let without_carry = run(&program(&[ins(
        0x01,
        0x9E,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    let with_carry = run(&program(&[ins(
        0x01,
        0x9F,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert_eq!(without_carry.flags(), PF | AF | SF);
    assert_eq!(with_carry.flags(), CF | PF | AF | SF);

    let mut short = inc_eax();
    short.truncate(RECORD_LEN - 1);
    let text = refused(&short);
    assert!(text.contains("truncated record"), "{text}");
    assert!(text.contains("pc 0x0"), "{text}");

    let mut wide = inc_eax();
    wide[0x0C + 0x0D] = 10;
    let text = refused(&wide);
    assert!(text.contains("operand width 10"), "{text}");
}

// ---- string REP continuations ----------------------------------------------

/// The REP prefixes 0xF2/0xF3 run one iteration per budget unit, decrement
/// ECX, move the r10/r11 cursors by DF and stop on the CMPS/SCAS condition.
#[test]
fn bishop_string_family_repeats_and_stops() {
    // REP MOVSB: [0] = 3 copied over [1] and [2].
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 3, EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x0D, 0, 0xF3, [NIL, NIL, NIL])); // MOVSB REP
    records.push(ins(0x13, 0, 0, [NIL, NIL, NIL])); // LODSB from [2]
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 3, "the copy reached [2]");
    assert_eq!(machine.registers()[1], 0, "REP counted ECX down");
    assert_eq!(machine.registers()[10], 3, "source cursor advanced twice");
    assert_eq!(machine.registers()[11], 3, "target cursor advanced twice");

    // REPE CMPSB stops on the first unequal pair: [0] = 3, [1] = 5.
    let mut records = vec![inc_al(), inc_al(), inc_al()];
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL]));
    records.push(inc_al());
    records.push(inc_al());
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 5, EDI = 2
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x16, 0, 0xF3, [NIL, NIL, NIL])); // CMPSB REPE
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[1], 1, "the REP stopped after one CMPSB");
    assert_eq!(machine.registers()[10], 1);
    assert_eq!(machine.registers()[11], 2);
    assert_eq!(machine.flags(), CF | AF | SF, "3 - 5 = 0xFE");

    // REPNE SCASB continues while ZF=0 and stops on [2] = AL = 3.
    let mut records = vec![];
    for _ in 0..5 {
        records.push(inc_al());
    }
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [0] = 5, EDI = 1
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [1] = 5, EDI = 2
    records.push(dec_al());
    records.push(dec_al()); // AL = 3
    records.push(ins(0x10, 0, 0, [NIL, NIL, NIL])); // [2] = 3, EDI = 3
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 2
    records.push(dec_cursor(STRING_TARGET_REG)); // EDI = 1
    records.push(inc_ecx());
    records.push(inc_ecx());
    records.push(ins(0x19, 0, 0xF2, [NIL, NIL, NIL])); // SCASB REPNE
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[1], 0, "the REP ran both iterations");
    assert_eq!(machine.registers()[11], 3);
    assert_eq!(machine.flags(), PF | ZF, "the second SCASB matched");

    // DF moves the cursors backwards, CLD restores forward movement.
    let records = vec![
        inc_cursor(STRING_TARGET_REG), // EDI = 1
        ins(0x1E, 0, 0, [NIL, NIL, NIL]), // STD
        inc_al(),
        inc_al(), // AL = 2
        ins(0x10, 0, 0, [NIL, NIL, NIL]), // [1] = 2, EDI = 0
        ins(0x1F, 0, 0, [NIL, NIL, NIL]), // CLD
        inc_cursor(STRING_SOURCE_REG), // ESI = 1
        ins(0x13, 0, 0, [NIL, NIL, NIL]), // AL = [1] = 2, ESI = 2
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[0] & 0xff, 2);
    assert_eq!(machine.registers()[10], 2);
    assert_eq!(machine.registers()[11], 0);
    assert_eq!(machine.flags(), 0, "CLD cleared DF");
}

// ---- anchors: the flag-and-data range 0x3A..=0x5F --------------------------

/// ADC/ADD/SBB/SUB/CMP `0x4C..=0x50` follow the handler's flag helper: the
/// addition mode carries out on `result < v0` (0x753845–0x7538C2), the
/// subtraction mode borrows on `result > v0` (0x753947–0x75399F), ADC/SBB fold
/// CF in, and CMP computes without writing back (0x757028 resolves the slots,
/// subtracts, and calls the helper only). All five handlers (0x756A08/
/// 0x756BCF/0x756DC5/0x756F86/0x757028) compute at slot 0's width and hand
/// the record target mask to the helper unchanged.
#[test]
fn bishop_arithmetic_flags_follow_x86() {
    let mask = 0x9F;

    // ADD dword: 0xFFFFFFF0 + 0x20 wraps to 0x10 and carries out.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0xFFFF_FFF0),
        ins(
            0x4D,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0x20, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x10);
    assert_eq!(machine.flags(), CF, "carry out, no other flag");

    // ADD byte: only AL changes; the upper dword bytes survive.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0x1234_5600),
        ins(
            0x4D,
            mask,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x20, 8), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x1234_5620);
    assert_eq!(machine.flags(), 0);

    // Byte overflow: 0x90 + 0x90 = 0x20 with CF and OF.
    let machine = run(&program(&[
        mov_imm(Operand::reg(AL, 8), 0x90),
        ins(
            0x4D,
            mask,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x90, 8), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0x20);
    assert_eq!(machine.flags(), CF | OF);

    // ADC folds CF in: STC then 0xFFFFFFFF + 0 + 1 wraps to zero.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0xFFFF_FFFF),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(
            0x4C,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0);
    assert_eq!(
        machine.flags(),
        CF | PF | AF | ZF,
        "carry, even parity, half-carry, zero"
    );

    // Without the carry the same operands keep CF clear.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0xFFFF_FFFF),
        ins(
            0x4C,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFFF);
    assert_eq!(machine.flags(), PF | SF, "no carry, even parity, sign");

    // SUB dword: 0x10 - 0x20 borrows.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0x10),
        ins(
            0x4F,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0x20, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0xFFFF_FFF0);
    assert_eq!(machine.flags(), CF | PF | SF, "borrow, even parity, sign");

    // SBB folds CF in: STC then 0x10 - 0x0F - 1 = 0 without a borrow.
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x10),
        ins(
            0x4E,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0x0F, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 0);
    assert_eq!(machine.flags(), PF | AF | ZF, "no borrow, equal operands");

    // SBB without the carry: 0x10 - 0x0F = 1 borrows into the half-carry only.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 0x10),
        ins(
            0x4E,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(0x0F, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 1);
    assert_eq!(machine.flags(), AF);

    // CMP computes the flags of 5 - 5 and leaves the slot alone.
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 5),
        ins(
            0x50,
            mask,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(5, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 5, "CMP does not write back");
    assert_eq!(machine.flags(), PF | ZF);

    // CMP with the branch mask 0x8 updates ZF only: the CF from STC survives.
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(EAX_FULL, 32), 5),
        ins(
            0x50,
            0x8,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(5, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 5);
    assert_eq!(machine.flags(), CF | ZF);
}

/// The record target mask selects which flags the helper rewrites (0x75358C):
/// low bits 0x1/0x2/0x4/0x8/0x10/0x80 compute CF/PF/AF/ZF/SF/OF, 0x100..0x8000
/// force-clear them and 0x10000..0x800000 force-set them, in the flag order
/// CF, PF, AF, ZF, SF, ctx+0x100, DF, OF. Flags the mask does not mention keep
/// their previous value.
#[test]
fn bishop_flag_mask_selects_updates() {
    // Mask 0x8 (the CMP-before-branch form): only ZF is rewritten; CF from
    // STC survives and 5 - 4 does not borrow.
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(ECX_FULL, 32), 5),
        ins(
            0x4F,
            0x8,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.flags(), CF, "ZF cleared, CF untouched");

    // Force-clear CF (0x100): the subtraction would borrow, but CF is forced
    // clear and no other flag is selected.
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(ECX_FULL, 32), 0),
        ins(
            0x4F,
            0x100,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(1, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[1], 0xFFFF_FFFF);
    assert_eq!(machine.flags(), 0, "forced clear, nothing selected");

    // Force-set CF (0x10000) together with the ZF select: 5 - 5 sets both.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ECX_FULL, 32), 5),
        ins(
            0x4F,
            0x10008,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(5, 32), NIL],
        ),
    ]));
    assert_eq!(machine.flags(), CF | ZF);

    // Force-clear DF (0x4000): STD then a masked subtraction drops DF.
    let machine = run(&program(&[
        ins(0x1E, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(ECX_FULL, 32), 5),
        ins(
            0x4F,
            0x4000,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(4, 32), NIL],
        ),
    ]));
    assert_eq!(machine.flags(), 0, "DF cleared, nothing selected");

    // The logic mask 0x811A force-clears CF and OF, selects PF/ZF/SF and
    // leaves DF alone: 0xF0 ^ 0x0F = 0xFF (even parity, sign set).
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(0x1E, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(AL, 8), 0xF0),
        ins(
            0x56,
            0x811A,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x0F, 8), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0] & 0xff, 0xFF);
    assert_eq!(machine.flags(), PF | SF | DF, "CF/OF cleared, DF kept");

    // AND 0x811A: 0xF0 & 0x0F is zero, so PF and ZF are set.
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(0x1E, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(AL, 8), 0xF0),
        ins(
            0x57,
            0x811A,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x0F, 8), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0] & 0xff, 0);
    assert_eq!(machine.flags(), PF | ZF | DF);

    // TEST computes the same flags without writing back; OR writes back.
    let machine = run(&program(&[
        mov_imm(Operand::reg(AL, 8), 0x10),
        ins(
            0x58,
            0x811A,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x01, 8), NIL],
        ),
    ]));
    assert_eq!(
        machine.registers()[0] & 0xff,
        0x10,
        "TEST leaves the slot alone"
    );
    assert_eq!(machine.flags(), PF | ZF);
    let machine = run(&program(&[
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(0x1E, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(AL, 8), 0x10),
        ins(
            0x59,
            0x811A,
            0,
            [Operand::reg(AL, 8), Operand::imm(0x01, 8), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0] & 0xff, 0x11);
    assert_eq!(machine.flags(), PF | DF, "CF/OF cleared, DF kept");
}

/// The slot resolver 0x753244 reads the same bytes into the same operands on
/// every step: register, memory (`refA + refB*stride + addend`, stride 0 as 1)
/// and immediate slots, at the slot widths. LEA (0x51) takes the `0x8D`
/// address without reading it (handlers 0x75334D–0x75335A), while MOV (0x52)
/// resolves every slot before writing.
#[test]
fn bishop_slot_resolution_is_stable() {
    let records = vec![
        mov_imm(Operand::reg(ESP_FULL, 32), 0x114),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x100),
        mov_imm(Operand::reg(ECX_FULL, 32), 2),
        mov_imm(Operand::reg(EDX_FULL, 32), 0x1122_3344),
        // Seed [0x110] so the store below reads a mapped address first.
        ins(0x5A, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        // Store EDX at EAX + ECX*8 + 0 = 0x110.
        mov(
            Operand::mem(EAX_FULL, ECX_FULL, 8, 0, 32),
            Operand::reg(EDX_FULL, 32),
        ),
        // Load it back through the same slot computation.
        mov(
            Operand::reg(ESI_FULL, 32),
            Operand::mem(EAX_FULL, ECX_FULL, 8, 0, 32),
        ),
        // LEA returns the address 0x114, which no record wrote: a read would
        // fail by name, so reaching the assertion proves it did not happen.
        ins(
            0x51,
            0,
            0,
            [
                Operand::reg(EBX_FULL, 32),
                Operand::mem(EAX_FULL, ECX_FULL, 8, 4, 32),
                NIL,
            ],
        ),
        // A zero stride acts as one: 0x100 + 2*1 + 0 = 0x102.
        ins(
            0x51,
            0,
            0,
            [
                Operand::reg(EBP_FULL, 32),
                Operand::mem(EAX_FULL, ECX_FULL, 0, 0, 32),
                NIL,
            ],
        ),
        // Byte and word reads stop at the slot width.
        mov_imm(Operand::reg(EDX_FULL, 32), 0x1122_3300),
        mov(
            Operand::reg(DL, 8),
            Operand::mem(EAX_FULL, ECX_FULL, 8, 0, 8),
        ),
        mov_imm(Operand::reg(ESI_FULL, 32), 0x1122_0000),
        mov(
            Operand::reg(SI, 16),
            Operand::mem(EAX_FULL, ECX_FULL, 8, 0, 16),
        ),
    ];
    let code = program(&records);
    let (mut first, mut first_host) = booted(&code);
    let (mut second, mut second_host) = booted(&code);
    for step in 0..records.len() {
        let one = first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("first machine resolves");
        let two = second
            .step(&mut second_host, InputFrame::default(), 1)
            .expect("second machine resolves");
        assert_eq!(one, two, "step {step}");
        assert_eq!(first.registers(), second.registers(), "step {step}");
    }
    assert_eq!(
        first
            .step(&mut first_host, InputFrame::default(), 1)
            .expect("the stream ends"),
        VmYield::Halted
    );
    let registers = first.registers();
    assert_eq!(registers[0], 0x100, "EAX refA");
    assert_eq!(registers[1], 2, "ECX refB");
    assert_eq!(registers[2], 0x1122_3344, "byte load into DL");
    assert_eq!(registers[3], 0x114, "LEA took the 0x8D address");
    assert_eq!(registers[4], 0x110, "PUSH moved ESP");
    assert_eq!(registers[5], 0x102, "stride 0 acted as one");
    assert_eq!(registers[6], 0x1122_3344, "word load into SI");
    assert_eq!(first.flags(), 0, "no record here touches the flag word");
}

/// JBE/JA `0x3A`/`0x3B`, the sixteen SETcc forms `0x3C..=0x4B`, MOVZX/MOVSX
/// `0x53`/`0x54`, XCHG `0x55`, PUSH/POP `0x5A`/`0x5B` (including the args-0x49
/// SEH sub-form), PUSHF/POPF `0x5C`/`0x5D` and PUSHSTATE/POPSTATE `0x5E`/`0x5F`,
/// each against the handler named in its block.
#[test]
fn bishop_flag_and_data_forms_evaluate() {
    // 0x3A JBE (0x756424) and 0x3B JA (0x75645A), built from the same flag
    // word the Jcc 0x2C..=0x39 cases read.
    let cf_only: Vec<Vec<u8>> = vec![ins(0x1C, 0, 0, [NIL, NIL, NIL])];
    let zf_only: Vec<Vec<u8>> = vec![ins(
        0x50,
        0x8,
        0,
        [Operand::reg(ECX_FULL, 32), Operand::imm(0, 32), NIL],
    )];
    let mut cf_zf = cf_only.clone();
    cf_zf.extend(zf_only.clone());
    assert!(jcc_case(0x3A, vec![]), "JBE falls through without CF/ZF");
    assert!(!jcc_case(0x3A, cf_only.clone()), "JBE taken on CF");
    assert!(!jcc_case(0x3A, zf_only.clone()), "JBE taken on ZF");
    assert!(!jcc_case(0x3A, cf_zf.clone()), "JBE taken on CF and ZF");
    assert!(!jcc_case(0x3B, vec![]), "JA taken without CF/ZF");
    assert!(jcc_case(0x3B, cf_only.clone()), "JA falls through on CF");
    assert!(jcc_case(0x3B, zf_only.clone()), "JA falls through on ZF");
    assert!(jcc_case(0x3B, cf_zf), "JA falls through on CF and ZF");

    // SETcc 0x3C..=0x4B: slot 0 receives 1 when the condition holds.
    let none = || -> Vec<Vec<u8>> { vec![] };
    let zf = || -> Vec<Vec<u8>> {
        vec![ins(
            0x50,
            0x9F,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(0, 32), NIL],
        )]
    };
    let cf = || -> Vec<Vec<u8>> { vec![ins(0x1C, 0, 0, [NIL, NIL, NIL])] };
    let sign = || -> Vec<Vec<u8>> {
        vec![ins(
            0x50,
            0x9F,
            0,
            [Operand::reg(ECX_FULL, 32), Operand::imm(1, 32), NIL],
        )]
    };
    assert_eq!(setcc_case(0x3C, none()), 0, "SETZ (0x756490)");
    assert_eq!(setcc_case(0x3C, zf()), 1, "SETZ");
    assert_eq!(setcc_case(0x3D, zf()), 0, "SETNZ (0x7564DE)");
    assert_eq!(setcc_case(0x3D, none()), 1, "SETNZ");
    assert_eq!(setcc_case(0x3E, sign()), 1, "SETS (0x75652C)");
    assert_eq!(setcc_case(0x3F, sign()), 0, "SETNS (0x75657A)");
    assert_eq!(setcc_case(0x40, zf()), 1, "SETP (0x7565C8)");
    assert_eq!(setcc_case(0x41, zf()), 0, "SETNP (0x756616)");
    assert_eq!(setcc_case(0x42, negated_int_min()), 1, "SETO (0x756664)");
    assert_eq!(setcc_case(0x43, negated_int_min()), 0, "SETNO (0x7566B2)");
    assert_eq!(setcc_case(0x44, sign()), 1, "SETL (0x756700)");
    assert_eq!(setcc_case(0x45, sign()), 0, "SETGE (0x756760)");
    assert_eq!(setcc_case(0x46, sign()), 1, "SETLE (0x7567C0)");
    assert_eq!(setcc_case(0x47, sign()), 0, "SETG (0x756834)");
    assert_eq!(setcc_case(0x48, cf()), 1, "SETB (0x7568A8)");
    assert_eq!(setcc_case(0x48, none()), 0, "SETB");
    assert_eq!(setcc_case(0x49, cf()), 0, "SETAE (0x7568F6)");
    assert_eq!(setcc_case(0x49, none()), 1, "SETAE");
    assert_eq!(setcc_case(0x4A, cf()), 1, "SETBE (0x756944)");
    assert_eq!(setcc_case(0x4B, cf()), 0, "SETA (0x7569A6)");
    assert_eq!(setcc_case(0x4B, none()), 1, "SETA");

    // Seed [0x110] = 0x80 as a byte through the stack, then extend it.
    let seed = vec![
        mov_imm(Operand::reg(ESP_FULL, 32), 0x111),
        mov_imm(Operand::reg(AL, 8), 0x80),
        ins(0x5A, 0, 0, [Operand::reg(AL, 8), NIL, NIL]),
    ];
    // MOVZX (0x53, 0x757240) byte -> dword.
    let mut records = seed.clone();
    records.push(ins(
        0x53,
        0,
        0,
        [
            Operand::reg(EDX_FULL, 32),
            Operand::mem(ESP_FULL, 0, 0, 0, 8),
            NIL,
        ],
    ));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0x80);
    // MOVSX (0x54, 0x7572D1) byte -> dword sign-extends.
    records.push(ins(
        0x54,
        0,
        0,
        [
            Operand::reg(EDX_FULL, 32),
            Operand::mem(ESP_FULL, 0, 0, 0, 8),
            NIL,
        ],
    ));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0xFFFF_FF80);
    // A 16-bit destination keeps the upper half zero (the handler's `mov word`
    // into the zeroed resolver cell): 0xFF80, not 0xFFFFFF80.
    records.pop();
    records.push(ins(
        0x54,
        0,
        0,
        [
            Operand::reg(EDX_FULL, 16),
            Operand::mem(ESP_FULL, 0, 0, 0, 8),
            NIL,
        ],
    ));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0xFF80);

    // MOVZX into a word register leaves the other dword bytes alone.
    let mut records = seed.clone();
    records.push(mov_imm(Operand::reg(ESI_FULL, 32), 0x1122_0000));
    records.push(ins(
        0x53,
        0,
        0,
        [
            Operand::reg(SI, 16),
            Operand::mem(ESP_FULL, 0, 0, 0, 8),
            NIL,
        ],
    ));
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[6], 0x1122_0080);

    // MOVZX dword <- word (0x53 with a 16-bit source).
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x112),
        mov_imm(Operand::reg(21, 16), 0xFF80), // AX
        ins(0x5A, 0, 0, [Operand::reg(21, 16), NIL, NIL]),
        ins(
            0x53,
            0,
            0,
            [
                Operand::reg(EDX_FULL, 32),
                Operand::mem(ESP_FULL, 0, 0, 0, 16),
                NIL,
            ],
        ),
    ]));
    assert_eq!(machine.registers()[2], 0xFF80);

    // XCHG (0x55, 0x757360) swaps register slots ...
    let machine = run(&program(&[
        mov_imm(Operand::reg(EAX_FULL, 32), 1),
        mov_imm(Operand::reg(ECX_FULL, 32), 2),
        ins(
            0x55,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::reg(ECX_FULL, 32), NIL],
        ),
    ]));
    assert_eq!(machine.registers()[0], 2);
    assert_eq!(machine.registers()[1], 1);

    // ... and register against memory.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x114),
        mov_imm(Operand::reg(EAX_FULL, 32), 0xAABB_CCDD),
        ins(0x5A, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x1122_3344),
        ins(
            0x55,
            0,
            0,
            [
                Operand::reg(EAX_FULL, 32),
                Operand::mem(ESP_FULL, 0, 0, 0, 32),
                NIL,
            ],
        ),
        ins(0x5B, 0, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[0], 0xAABB_CCDD);
    assert_eq!(machine.registers()[1], 0x1122_3344);
    assert_eq!(machine.registers()[4], 0x114, "stack balanced");

    // PUSH/POP byte width moves ESP by one byte.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        mov_imm(Operand::reg(AL, 8), 0x7F),
        ins(0x5A, 0, 0, [Operand::reg(AL, 8), NIL, NIL]),
        ins(0x5B, 0, 0, [Operand::reg(DL, 8), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[2] & 0xff, 0x7F);
    assert_eq!(machine.registers()[4], 0x200);

    // The args byte-1 SEH sub-form moves the ctx+0x40 cell instead of a slot.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x1234_5678),
        ins(0x5A, 0, 0, [Operand::reg(EAX_FULL, 32), NIL, NIL]),
        ins(0x5B, 0, 0x4900, [NIL, NIL, NIL]), // SEH head <- [0x1FC]
        ins(0x5A, 0, 0x4900, [NIL, NIL, NIL]), // [0x1FC] <- SEH head
        ins(0x5B, 0, 0, [Operand::reg(ECX_FULL, 32), NIL, NIL]),
    ]));
    assert_eq!(machine.registers()[1], 0x1234_5678);
    assert_eq!(machine.registers()[4], 0x200);

    // PUSHF (0x757736) / POPF (0x757751) round-trip the ctx+0x50 word.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        ins(0x1C, 0, 0, [NIL, NIL, NIL]),
        ins(0x5C, 0, 0, [NIL, NIL, NIL]),
        ins(0x1D, 0, 0, [NIL, NIL, NIL]),
        ins(0x5D, 0, 0, [NIL, NIL, NIL]),
    ]));
    assert_eq!(machine.flags(), CF);
    assert_eq!(machine.registers()[4], 0x200);

    // PUSHSTATE (0x75776C) saves EAX, ECX, EDX, EBX, the saved SP, EBP, ESI
    // and EDI; POPSTATE (0x757820) restores them and the saved SP.
    let machine = run(&program(&[
        mov_imm(Operand::reg(ESP_FULL, 32), 0x300),
        mov_imm(Operand::reg(EAX_FULL, 32), 1),
        mov_imm(Operand::reg(ECX_FULL, 32), 2),
        mov_imm(Operand::reg(EDX_FULL, 32), 3),
        mov_imm(Operand::reg(EBX_FULL, 32), 4),
        mov_imm(Operand::reg(EBP_FULL, 32), 5),
        mov_imm(Operand::reg(ESI_FULL, 32), 6),
        mov_imm(Operand::reg(EDI_FULL, 32), 7),
        ins(0x5E, 0, 0, [NIL, NIL, NIL]),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x99),
        mov_imm(Operand::reg(ECX_FULL, 32), 0x99),
        mov_imm(Operand::reg(EDX_FULL, 32), 0x99),
        mov_imm(Operand::reg(EBX_FULL, 32), 0x99),
        mov_imm(Operand::reg(EBP_FULL, 32), 0x99),
        mov_imm(Operand::reg(ESI_FULL, 32), 0x99),
        mov_imm(Operand::reg(EDI_FULL, 32), 0x99),
        ins(0x5F, 0, 0, [NIL, NIL, NIL]),
    ]));
    let registers = machine.registers();
    assert_eq!(
        &registers[..8],
        &[1, 2, 3, 4, 0x300, 5, 6, 7],
        "the state block restores all eight saved dwords and SP"
    );
}

// ---- anchor: the call and misc forms are frozen ----------------------------

/// The payload base the `0x60`/`0x61`/`0x232` handlers add when they
/// materialise host pointers (`[0x7D98B0]`, and `[0x7D98AC]` for the inline
/// `0x231`): 0x5FD000 in the dumped image, runtime-confirmed by the 02.8
/// round125 VMCALL probe (`0x00022764 + 0x005FD000 = 0x0061F764`, continuation
/// `0x69C95E + 0x5FD000 = 0xC9995E`).
const PAYLOAD_BASE: u32 = 0x005F_D000;

/// The call-and-misc range as design §02.10.5 froze it: JECXZ-16/32
/// (`0x65`/`0x66`, 0x756193/0x7561B6) test CX and the full ECX; PUSHARG+JMP
/// (`0x232`, 0x757935) pushes slot 1's value plus the payload base and
/// continues at slot 0's raw record index; CALLHOST (`0x60`, 0x7578D4)
/// materialises target and token and pushes the token before the host exit;
/// RET/YIELD (`0x61`, 0x757979) returns slot 0's addend plus the base; the
/// inline NATIVECALL (`0x231`, 0x753B4D) names its materialised target and its
/// argument block at record+8. With no host or native binding, the exit forms
/// stay named refusals that carry the frozen values.
#[test]
fn bishop_call_and_misc_forms_are_frozen() {
    // 0x65 JECXZ-16 (0x756193) tests the low word only: ECX = 0x0001_0000
    // has CX = 0 and jumps over the trap.
    let records = vec![
        mov_imm(Operand::reg(ECX_FULL, 32), 0x0001_0000),
        ins(0x65, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(), // fall-through trap
        inc_eax(), // jump marker
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0, "0x65 jumps on CX=0");
    assert_eq!(machine.registers()[0], 1, "the jump marker ran");

    // ... and falls through once CX is non-zero.
    let records = vec![
        mov_imm(Operand::reg(ECX_FULL, 32), 1),
        ins(0x65, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(),
        inc_eax(),
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 1, "0x65 falls through on CX=1");
    assert_eq!(machine.registers()[0], 1);

    // 0x66 JECXZ-32 (0x7561B6) tests the full dword: 0x0001_0000 is not zero.
    let records = vec![
        mov_imm(Operand::reg(ECX_FULL, 32), 0x0001_0000),
        ins(0x66, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(),
        inc_eax(),
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 1, "0x66 falls through on ECX=0x10000");
    let records = vec![
        mov_imm(Operand::reg(ECX_FULL, 32), 0),
        ins(0x66, 0, 0, [Operand::immediate(3, 32), NIL, NIL]),
        inc_edx(),
        inc_eax(),
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0, "0x66 jumps on ECX=0");
    assert_eq!(machine.registers()[0], 1);

    // 0x232 PUSHARG+JMP (0x757935): the continuation token is slot 1's value
    // plus the payload base; the stream continues at slot 0's raw record
    // index. Round125's stack canary `00C9995E` is 0x69C95E + 0x5FD000.
    let token = 0x0069_C95E;
    let records = vec![
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        ins(
            0x232,
            0,
            0,
            [Operand::immediate(3, 32), Operand::imm(token, 32), NIL],
        ),
        inc_edx(), // fall-through trap
        ins(0x5B, 0, 0, [Operand::reg(EBX_FULL, 32), NIL, NIL]),
        inc_eax(), // jump marker
    ];
    let machine = run(&program(&records));
    assert_eq!(machine.registers()[2], 0, "0x232 jumps over the trap");
    assert_eq!(
        machine.registers()[3],
        token.wrapping_add(PAYLOAD_BASE),
        "0x232 pushed slot 1 + the payload base"
    );
    assert_eq!(machine.registers()[4], 0x200, "the POP balanced the push");
    assert_eq!(machine.registers()[0], 1, "the jump marker ran");
    assert_eq!(machine.flags(), 0, "no record here touches the flag word");

    // 0x60 CALLHOST (0x7578D4): a 0x90 slot 0 materialises `addend + base`
    // (0x22764 + 0x5FD000 = 0x61F764, the round125 form loader), slot 1's
    // value plus the base is pushed (0x757915–0x75792D) before the exit, and
    // the unbound host target then fails by name.
    let records = vec![
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        ins(
            0x60,
            0,
            0,
            [Operand::immediate(0x0002_2764, 32), Operand::imm(token, 32), NIL],
        ),
    ];
    let (machine, text) = refused_with_state(&program(&records));
    assert!(text.contains("CALLHOST target 0x0061f764"), "{text}");
    assert!(text.contains("0x7D98B0"), "{text}");
    assert!(text.contains("argument token 0x00c9995e"), "{text}");
    assert!(text.contains("not bound"), "{text}");
    assert_eq!(
        machine.registers()[4],
        0x1FC,
        "the frozen argument push happened before the host exit"
    );
    assert!(text.contains("pc 0x48"), "the refusal names the call record: {text}");
    assert_eq!(machine.pc(), 0x48, "the refused record does not advance the pc");

    // A variable slot 0 (0x8C/0x8D) is a dynamic target: the value is not
    // re-based, and the token is still pushed.
    let records = vec![
        mov_imm(Operand::reg(ESP_FULL, 32), 0x200),
        mov_imm(Operand::reg(EAX_FULL, 32), 0x0061_F764),
        ins(
            0x60,
            0,
            0,
            [Operand::reg(EAX_FULL, 32), Operand::imm(token, 32), NIL],
        ),
    ];
    let (machine, text) = refused_with_state(&program(&records));
    assert!(text.contains("variable slot kind 0x8c"), "{text}");
    assert!(text.contains("target 0x0061f764"), "{text}");
    assert!(text.contains("argument token 0x00c9995e"), "{text}");
    assert_eq!(machine.registers()[4], 0x1FC);

    // Slot kinds outside the census forms are refused before the push.
    let records = vec![ins(0x60, 0, 0, [NIL, NIL, NIL])];
    let (machine, text) = refused_with_state(&program(&records));
    assert!(text.contains("not a census form"), "{text}");
    assert_eq!(machine.registers()[4], 0, "a non-census target pushes nothing");

    // 0x61 RET/YIELD (0x757979): the value is slot 0's raw addend plus the
    // payload base; the host continuation contract is not decoded, and the
    // record has no stack effect.
    let records = vec![ins(0x61, 0, 0, [Operand::imm(token, 32), NIL, NIL])];
    let (machine, text) = refused_with_state(&program(&records));
    assert!(text.contains("RET/YIELD returns 0x00c9995e"), "{text}");
    assert!(text.contains("host continuation"), "{text}");
    assert_eq!(machine.registers()[4], 0, "RET/YIELD pushes nothing");
    assert_eq!(machine.pc(), 0);

    // 0x231 NATIVECALL (inline 0x753B4D): the target is record+4 plus the
    // payload base (0x2724 + 0x5FD000 = 0x5FF724, the `native:1ff724` row),
    // the argument block starts at record+8, and the native binding is absent.
    let records = vec![ins(0x231, 0x0000_2724, 0x10, [NIL, NIL, NIL])];
    let (machine, text) = refused_with_state(&program(&records));
    assert!(text.contains("native call 0x00002724"), "{text}");
    assert!(text.contains("= 0x005ff724"), "{text}");
    assert!(text.contains("args @0x8"), "{text}");
    assert!(text.contains("0x7D98AC"), "{text}");
    assert_eq!(machine.pc(), 0);

    // 0x2B through a non-immediate slot still exits to the host with an
    // undecoded continuation (design §02.10.5 open item).
    let text = refused(&program(&[ins(
        0x2B,
        0,
        0,
        [Operand::reg(EAX_FULL, 32), NIL, NIL],
    )]));
    assert!(text.contains("exits to the host"), "{text}");
}

// ---- anchor: undispatched opcodes are refused -------------------------------

/// Values outside the frozen dispatch census fail as unknown instructions:
/// `0x233` has no handler (the comparison chain's `sub eax,0x1cc; je` covers
/// only `0x232`), so it must not be reported as an engine handler, and the
/// other gaps in the comparison chain and the inline range behave the same.
#[test]
fn bishop_undispatched_opcode_is_refused() {
    let text = refused(&program(&[ins(0x233, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("unknown BSXScript instruction 0x233"), "{text}");
    assert!(!text.contains("reaches an engine handler"), "{text}");
    assert_eq!(
        DISPATCH
            .iter()
            .filter(|&&(low, high)| (low..=high).contains(&0x233))
            .count(),
        0,
        "0x233 is not dispatched"
    );
    for op in [0x62_u32, 0x63, 0x64, 0x67, 0x230, 0x234] {
        let text = refused(&program(&[ins(op, 0, 0, [NIL, NIL, NIL])]));
        assert!(
            text.contains(&format!("unknown BSXScript instruction 0x{op:x}")),
            "0x{op:02x}: {text}"
        );
        assert!(!text.contains("reaches an engine handler"), "0x{op:02x}: {text}");
    }
}

// ---- anchor: the dispatch table is stable ----------------------------------

/// `vm.rs#DISPATCH` is the frozen census of design §02.10.5: three jump tables
/// (58 + 21 + 10 entries), the comparison chain's `0x5B`/`0x60`/`0x61`/
/// `0x65`/`0x66`/`0x232` entries and the inline `0x231` — 102 reachable
/// values, ascending and non-overlapping, with `0x233` outside the table.
#[test]
fn bishop_dispatch_table_is_stable() {
    assert_eq!(
        DISPATCH,
        &[
            (0x00, 0x39),
            (0x3A, 0x3A),
            (0x3B, 0x4F),
            (0x50, 0x50),
            (0x51, 0x5A),
            (0x5B, 0x5B),
            (0x5C, 0x5F),
            (0x60, 0x61),
            (0x65, 0x66),
            (0x231, 0x232),
        ],
        "the ten census ranges, 0x233 excluded"
    );
    let mut previous: Option<u32> = None;
    let mut reachable = 0u32;
    for &(low, high) in DISPATCH {
        assert!(low <= high, "range 0x{low:x}..=0x{high:x} is inverted");
        if let Some(previous) = previous {
            assert!(
                low > previous,
                "range 0x{low:x} overlaps or precedes 0x{previous:x}"
            );
        }
        previous = Some(high);
        reachable += high - low + 1;
    }
    assert_eq!(reachable, 102, "design §02.10.5 freezes 102 reachable values");
    // The boundary pair: 0x232 dispatches, 0x233 starts the unknown gap.
    assert!(DISPATCH.iter().any(|&(low, high)| (low..=high).contains(&0x232)));
    assert!(!DISPATCH.iter().any(|&(low, high)| (low..=high).contains(&0x233)));
    // A dispatched value still reaches its decoded form (0x66 runs; a bad jump
    // is reported as a jump-target failure, not as an unknown opcode).
    let text = refused(&program(&[ins(
        0x66,
        0,
        0,
        [Operand::immediate(9, 32), NIL, NIL],
    )]));
    assert!(text.contains("jump target record 9"), "{text}");
    assert!(!text.contains("unknown BSXScript instruction"), "{text}");
}

// ---- anchor: the catalogue grades every dispatch range ---------------------

/// `DISPATCH`, `OPCODE_RANGES` and `OPCODE_CATALOG` are one census in three
/// shapes: the ten ranges (10 区间) with their design §02.10.1 grade, the 102
/// per-value entries with a handler RVA or 02.8 round record, and the
/// `未解码` gaps the comparison chain never reaches. Every dispatched value is
/// `已证语义`; exactly the design's eight local ❓ shapes stay open.
#[test]
fn bishop_opcode_catalog_grades_all_dispatch_ranges() {
    // The range table is the DISPATCH census, bounds and order included.
    let ranges: Vec<(u32, u32)> = OPCODE_RANGES
        .iter()
        .map(|range| (range.low, range.high))
        .collect();
    assert_eq!(
        ranges,
        DISPATCH.to_vec(),
        "the graded ranges are the dispatch census"
    );
    assert_eq!(OPCODE_RANGES.len(), 10, "the freeze has ten ranges");

    // The three labels are the design's vocabulary, not prose.
    assert_eq!(OpcodeGrade::Proven.label(), "已证语义");
    assert_eq!(OpcodeGrade::FormOnly.label(), "仅形态");
    assert_eq!(OpcodeGrade::Undecoded.label(), "未解码");

    // Every value of every range appears exactly once, ascending, with the
    // range's grade and a non-empty evidence anchor.
    let mut expected = Vec::new();
    for range in OPCODE_RANGES {
        assert!(
            !range.evidence.trim().is_empty(),
            "range 0x{:x}..=0x{:x} has no evidence",
            range.low,
            range.high
        );
        expected.extend(range.low..=range.high);
    }
    let ops: Vec<u32> = OPCODE_CATALOG.iter().map(|entry| entry.op).collect();
    assert_eq!(
        ops, expected,
        "the catalogue covers every dispatched value exactly once"
    );
    for entry in OPCODE_CATALOG {
        let range = OPCODE_RANGES
            .iter()
            .find(|range| (range.low..=range.high).contains(&entry.op))
            .expect("every entry sits in a dispatch range");
        assert_eq!(
            entry.grade, range.grade,
            "0x{:x} grade differs from its range",
            entry.op
        );
        assert!(
            !entry.evidence.trim().is_empty(),
            "0x{:x} has no evidence",
            entry.op
        );
        assert!(
            entry.evidence.contains("0x") || entry.evidence.contains("round"),
            "0x{:x} evidence is not a handler RVA or round record: {}",
            entry.op,
            entry.evidence
        );
    }

    // All 102 dispatched values are proven; the ❓ set is exactly the design's
    // eight local shapes, and each one names its supplementary evidence.
    let proven = OPCODE_CATALOG
        .iter()
        .filter(|entry| entry.grade == OpcodeGrade::Proven)
        .count();
    assert_eq!(proven, 102, "the frozen census is 已证语义");
    let open: Vec<u32> = OPCODE_CATALOG
        .iter()
        .filter(|entry| !entry.open.is_empty())
        .map(|entry| entry.op)
        .collect();
    assert_eq!(
        open,
        vec![0x00, 0x06, 0x07, 0x08, 0x2b, 0x52, 0x55, 0x61],
        "the ❓ set is the design's local shapes"
    );
    for entry in OPCODE_CATALOG
        .iter()
        .filter(|entry| !entry.open.is_empty())
    {
        assert_eq!(
            entry.grade,
            OpcodeGrade::Proven,
            "0x{:x}: a local ❓ shape does not demote the value",
            entry.op
        );
        assert!(
            entry.open.contains("0x"),
            "0x{:x} ❓ shape names no evidence address: {}",
            entry.op,
            entry.open
        );
    }

    // The census gaps are 未解码, disjoint from DISPATCH, and together they
    // tile the whole 32-bit opcode space with no hole and no overlap.
    for gap in UNDISPATCHED_GAPS {
        assert_eq!(
            gap.grade,
            OpcodeGrade::Undecoded,
            "gap 0x{:x} is not 未解码",
            gap.low
        );
        assert!(!gap.evidence.trim().is_empty());
        for &(low, high) in DISPATCH {
            assert!(
                gap.high < low || gap.low > high,
                "gap 0x{:x}..=0x{:x} overlaps dispatch 0x{low:x}..=0x{high:x}",
                gap.low,
                gap.high
            );
        }
    }
    let mut covered: Vec<(u32, u32)> = DISPATCH
        .iter()
        .copied()
        .chain(UNDISPATCHED_GAPS.iter().map(|gap| (gap.low, gap.high)))
        .collect();
    covered.sort_unstable();
    assert_eq!(
        covered.first(),
        Some(&(0x00, 0x39)),
        "the opcode space starts at 0x00"
    );
    assert_eq!(
        covered.last(),
        Some(&(0x234, u32::MAX)),
        "the opcode space ends at u32::MAX"
    );
    for pair in covered.windows(2) {
        assert_eq!(
            pair[0].1.checked_add(1),
            Some(pair[1].0),
            "coverage hole between 0x{:x} and 0x{:x}",
            pair[0].1,
            pair[1].0
        );
    }

    // 0x233 carries the comparison-chain evidence the census correction rests
    // on: the chain's tail has no entry for it.
    let fallback = UNDISPATCHED_GAPS
        .iter()
        .find(|gap| (gap.low..=gap.high).contains(&0x233))
        .expect("0x233 is a census gap");
    assert!(
        fallback.evidence.contains("0x753d5e") && fallback.evidence.contains("0x753d86"),
        "{}",
        fallback.evidence
    );
    assert!(!DISPATCH
        .iter()
        .any(|&(low, high)| (low..=high).contains(&0x233)));
}

// ---- anchor: undecoded effects fail by name --------------------------------

/// The catalogue's ❓ shapes stay named refusals rather than guesses: a `0x00`
/// placeholder record (in-place redispatch, no observed effect model) and a
/// `0x52` record with the VM data-segment sub-form both fail with the program
/// counter, the opcode/sub-form and the gap, and the catalogue pins the
/// same values as open.
#[test]
fn bishop_opcode_undecoded_effect_fails_by_name() {
    // 0x00: the loop-top placeholder. The refusal names the opcode, the pc and
    // the gap; the catalogue carries the same value as an open shape.
    let text = refused(&program(&[ins(0x00, 0, 0, [NIL, NIL, NIL])]));
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("opcode 0x00"), "{text}");
    assert!(text.contains("no observed effect model"), "{text}");
    assert!(text.contains("design §02.10.5"), "{text}");
    assert!(text.contains("opcodes"), "{text}");
    let entry = OPCODE_CATALOG
        .iter()
        .find(|entry| entry.op == 0x00)
        .expect("0x00 is catalogued");
    assert!(entry.open.contains("0x753b36"), "{}", entry.open);
    let range = OPCODE_RANGES
        .iter()
        .find(|range| (range.low..=range.high).contains(&0x00))
        .expect("0x00 sits in range 0x00-0x39");
    assert_eq!(
        range.grade,
        OpcodeGrade::Proven,
        "the placeholder sits in a proven range and stays a named refusal"
    );

    // 0x52 with args byte 1 = 0x49: the handler's VM data-segment sub-form,
    // whose fs: base is undetermined. The refusal names the sub-form and the
    // gap before any slot resolution.
    let record = ins(
        0x52,
        0,
        0x0000_4900,
        [Operand::reg(EAX_FULL, 32), Operand::imm(0, 32), NIL],
    );
    let text = refused(&program(&[record]));
    assert!(text.contains("pc 0x0"), "{text}");
    assert!(text.contains("MOV sub-form byte 0x49"), "{text}");
    assert!(text.contains("args 0x00004900"), "{text}");
    assert!(text.contains("data segment"), "{text}");
    assert!(text.contains("design §02.10.5"), "{text}");
    assert!(text.contains("opcodes"), "{text}");
    let entry = OPCODE_CATALOG
        .iter()
        .find(|entry| entry.op == 0x52)
        .expect("0x52 is catalogued");
    assert!(entry.open.contains("0x752980"), "{}", entry.open);
    assert!(OPCODE_RANGES
        .iter()
        .any(|range| (range.low..=range.high).contains(&0x52)));
}

// ---- anchors: the six rewritten units (design §02.10.3) ---------------------

/// The retail `boot.lua` shape after 02.10c: the six `LoadExScript` calls in
/// their verbatim order, then the fixture keeps the returned entry tables and
/// drives the two units with implemented minimal entries (the retail script
/// discards the returns; the missing pack records are what would call them in
/// the engine, so the fixture plays that caller).
const BOOT_UNITS: &str = r#"
math.randomseed( 0 );
scroll		= LoadExScript( "ScrollBar" );
info		= LoadExScript( "CHInfoWindow" );
territory	= LoadExScript( "territory" );
training	= LoadExScript( "training" );
day_result	= LoadExScript( "day_result" );
check		= LoadExScript( "check_achievement" );
scroll.show( true );
scroll.place( 80, 600, 16, 120 );
scroll.set_range( 0, 3, 1 );
boot_offset	= scroll.scroll( 1 );
info.show( string.char( 0x54, 0x00, 0x49, 0x00, 0x54, 0x00, 0x4c, 0x00, 0x45, 0x00 ), 0 );
"#;

/// The UTF-16LE body of the fixture's info-window text (`TITLE`).
const TITLE_UTF16LE: [i64; 10] = [0x54, 0x00, 0x49, 0x00, 0x54, 0x00, 0x4c, 0x00, 0x45, 0x00];

/// A wait loop the title frame sits in: `0x2B` (JMP) to record 0, itself. The
/// record machine consumes one budget unit per iteration and yields, so the
/// frame stays observable while the host keeps presenting the tick.
fn title_wait_loop() -> Vec<u8> {
    program(&[ins(
        0x2B,
        0,
        0,
        [Operand::immediate(0, 32), NIL, NIL],
    )])
}

/// The frame the command stream carries: one shared text visual with the
/// fixture's decoded title text.
fn assert_title_frame(commands: &[Command]) -> &crysirror_core::state::TextRun {
    let [Command::PutVisual { node, .. }] = commands else {
        panic!("expected one PutVisual title frame, got {commands:?}");
    };
    let Visual::Text(run) = &node.visual else {
        panic!("expected a shared text visual, got {:?}", node.visual);
    };
    assert_eq!(run.text, "TITLE", "the UTF-16LE body decodes to the title text");
    assert_eq!(
        run.font, TEXT_FACE,
        "the frame names the host face; an empty face is `invalid: text style` at the shared state"
    );
    assert_eq!(
        run.layout_profile, SIMPLE_TEXT_LAYOUT,
        "the unit publishes through the shared text layout profile"
    );
    assert!(
        run.bounds.width > 0 && run.bounds.height > 0,
        "the frame carries a non-empty text range"
    );
    run
}

/// Anchor (α⁺): the six rewritten units register through `LoadExScript` with
/// their verbatim names and the first frame after boot is an observable title
/// frame — a shared text command stream the host presents — with the scroll
/// bar and the timed info window following on the shared input/timer.
#[test]
fn bishop_rewritten_units_reach_title_frame() {
    let (mut machine, mut host): (Machine, FixtureHost) =
        machine_with(BOOT_UNITS, &title_wait_loop());
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the six units load and the fixture drives them");
    assert_eq!(
        yielded,
        VmYield::WaitUntil(NOW + 16),
        "boot ends on the title frame boundary"
    );

    // The registry: six verbatim names, in boot.lua call order.
    let names = [
        "ScrollBar",
        "CHInfoWindow",
        "territory",
        "training",
        "day_result",
        "check_achievement",
    ];
    let chain: Vec<&str> = machine.boot_chain().iter().map(String::as_str).collect();
    assert_eq!(chain, names.to_vec(), "every LoadExScript call is recorded");
    assert_eq!(machine.units().loaded(), names.to_vec(), "all six units register");
    assert_eq!(UNITS.map(Unit::script_name), names, "the registry names are verbatim");
    assert_eq!(Unit::from_script_name("scrollbar"), None, "names are case-sensitive");

    // The entry tables: ScrollBar and CHInfoWindow carry the implemented
    // minimal entries; the other four declare `Open` entries only.
    for unit in UNITS {
        let implemented = unit
            .entries()
            .iter()
            .filter(|entry| entry.status == EntryStatus::Implemented)
            .count();
        match unit {
            Unit::ScrollBar => assert_eq!(implemented, 5, "ScrollBar entries"),
            Unit::ChInfoWindow => assert_eq!(implemented, 2, "CHInfoWindow entries"),
            Unit::Territory | Unit::Training | Unit::DayResult | Unit::CheckAchievement => {
                assert_eq!(
                    implemented,
                    0,
                    "`{}` promises no entry the minimal path cannot serve",
                    unit.script_name()
                );
            }
        }
    }

    // The title frame: one shared text visual, the frame the host presents
    // after the boot script completes. This is a fixture-driven title path: the
    // retail title composition sits in the `data/bsxx.dat` bytecode whose
    // operand semantics are undecoded, so no
    // retail frame is claimed.
    assert_title_frame(&host.commands);
    assert_eq!(machine.units().info_text(), Some("TITLE"));
    assert!(machine.units().info_visible());
    assert!(machine.global("boot_offset").raw_eq(&Value::Int(1)));

    // The title frame is the frame the machine waits in: the record seam's
    // wait loop consumes the tick budget and yields.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 8)
            .expect("the title wait loop yields"),
        VmYield::BudgetExhausted
    );
    assert_eq!(host.commands.len(), 1, "a still frame submits no new command");

    // Pointer drag inside the placed track: the height ratio maps onto the
    // range (y = 690 over 600..720 across positions 0..3 -> offset 2), the
    // scroll-offset event the message window pages with.
    let drag = InputFrame {
        buttons_down: 1,
        buttons_pressed: 1,
        pointer_x: 88,
        pointer_y: 690,
    };
    assert_eq!(
        machine
            .step(&mut host, drag, 8)
            .expect("the drag tick runs"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.units().scroll_offset(), 2);
    assert_eq!(machine.units().scroll_event(), Some(2));

    // A second LoadExScript of a loaded unit is idempotent: same entry table,
    // same state, the boot chain records the repeat.
    let (mut machine, mut host) = machine_with(
        r#"
		a = LoadExScript( "ScrollBar" );
		b = LoadExScript( "ScrollBar" );
		boot_same = a == b;
		"#,
        &[],
    );
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the idempotent second load runs");
    assert!(
        machine.global("boot_same").raw_eq(&Value::Bool(true)),
        "the second load returns the same entry table"
    );
    assert_eq!(
        machine
            .boot_chain()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["ScrollBar", "ScrollBar"],
        "both calls are recorded"
    );
    assert_eq!(machine.units().loaded(), vec!["ScrollBar"]);

    // The timed info window hides on the owner clock: still visible one
    // millisecond before the deadline, removed at it.
    let timed = format!(
        r#"
		info = LoadExScript( "CHInfoWindow" );
		info.show( string.char( {} ), 500 );
		"#,
        TITLE_UTF16LE
            .iter()
            .map(|value| format!("0x{value:02x}"))
            .collect::<Vec<_>>()
            .join( ", " )
    );
    let (mut machine, mut host) = machine_with(&timed, &title_wait_loop());
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the timed window boots");
    assert!(machine.units().info_visible());
    host.now = NOW + 499;
    machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the tick before the deadline");
    assert!(machine.units().info_visible(), "the window stays until 500 ms");
    host.now = NOW + 500;
    machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the deadline tick");
    assert!(!machine.units().info_visible(), "the timed window hides at 500 ms");
    assert_eq!(host.commands.len(), 2, "show + hide make two commands");
    assert!(
        matches!(&host.commands[1], Command::RemoveVisual { .. }),
        "the hide removes the shared text layer: {:?}",
        host.commands[1]
    );
}

/// Anchor (α⁻): every hole of the rewritten units is a named refusal — an
/// unknown unit name, an unknown entry, a declared `Open` entry, a wrong
/// parameter and an undecodable/empty UTF-16LE body — and each names its gap
/// instead of returning nil or drawing a blank panel.
#[test]
fn bishop_rewritten_units_unknown_entry_fails_by_name() {

    // Unknown unit name: case-sensitive verbatim match, the refusal lists the
    // six names and the registry key.
    let (mut machine, mut host) = machine_with(r#"LoadExScript( "scrollbar" );"#, &[]);
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an unknown unit name is refused"),
    );
    assert!(text.contains("`scrollbar`"), "{text}");
    assert!(text.contains("six rewritten units"), "{text}");
    assert!(text.contains("ScrollBar"), "{text}");
    assert!(text.contains("script registry"), "{text}");
    assert!(machine.units().loaded().is_empty(), "nothing registers");

    // Unknown entry name: the metatable `__index` fails with the unit, the
    // entry and the declared entries, never nil.
    let (mut machine, mut host) = machine_with(
        r#"local s = LoadExScript( "ScrollBar" ); s.no_such_entry();"#,
        &[],
    );
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an unknown entry is refused"),
    );
    assert!(text.contains("`ScrollBar` has no entry `no_such_entry`"), "{text}");
    assert!(text.contains("show, place, set_range, scroll, offset"), "{text}");
    assert!(text.contains("unit entries"), "{text}");
    assert_eq!(machine.units().loaded(), vec!["ScrollBar"], "the load itself succeeded");

    // A declared but unimplemented entry fails as `Open` with its purpose.
    let (mut machine, mut host) =
        machine_with(r#"LoadExScript( "territory" ).enter( 1 );"#, &[]);
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an Open entry is refused"),
    );
    assert!(text.contains("`territory` entry `enter` is Open"), "{text}");
    assert!(text.contains("not reached by the minimal path"), "{text}");
    assert!(text.contains("unit entries"), "{text}");

    // A wrong parameter type is named before the window is shown.
    let (mut machine, mut host) =
        machine_with(r#"LoadExScript( "CHInfoWindow" ).show( 42, 0 );"#, &[]);
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("a wrong parameter is refused"),
    );
    assert!(text.contains("`CHInfoWindow` entry `show`"), "{text}");
    assert!(text.contains("parameter `text`"), "{text}");
    assert!(text.contains("unit parameters"), "{text}");
    assert!(!machine.units().info_visible(), "the window is not shown");
    assert!(host.commands.is_empty(), "no frame is submitted");

    // An odd UTF-16LE body and an empty body are refused by name too.
    let (mut machine, mut host) =
        machine_with(r#"LoadExScript( "CHInfoWindow" ).show( string.char( 0x54 ), 0 );"#, &[]);
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an odd UTF-16LE body is refused"),
    );
    assert!(text.contains("odd text bytes"), "{text}");
    assert!(text.contains("UTF-16LE"), "{text}");
    assert!(text.contains("unit parameters"), "{text}");

    let (mut machine, mut host) =
        machine_with(r#"LoadExScript( "CHInfoWindow" ).show( string.char(), 0 );"#, &[]);
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("an empty body is refused"),
    );
    assert!(text.contains("empty text"), "{text}");
    assert!(text.contains("blank window"), "{text}");
    assert!(text.contains("unit parameters"), "{text}");
    assert!(!machine.units().info_visible());
}

// ---- anchors: the BSXScript program (design §02.10.6; 02.10d/02.10e) --------

/// The real-shaped label table: ids 0–6 with `boot`/`boot_end`/`title`/
/// `opening`/`L00_001` at the sample's relative positions.
const TITLE_LABELS: [(&str, u32); 7] = [
    ("init_variable", 0),
    ("init_position", 5),
    ("boot", 10),
    ("boot_end", 20),
    ("title", 25),
    ("opening", 30),
    ("L00_001", 40),
];

/// The matching code: seven markers, the boot→boot_end `0x08` edge and the
/// opening→L00_001 `0x09` edge (the sample's only two edges of the minimal
/// graph).
fn title_code() -> Vec<u8> {
    program(&[
        marker(0),
        marker(1),
        marker(2),
        operand(0x08, 3),
        marker(3),
        marker(4),
        marker(5),
        operand(0x09, 6),
        marker(6),
    ])
}

/// Boots a one-label program (marker `0`, then `code`) and returns the named
/// refusal of the instruction after the marker.
fn refused_bytecode(code: Vec<u8>) -> String {
    let pack = build_program(b"3.3", &code, &[("boot", 0)]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the program boots");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the boot marker executes"),
        VmYield::BudgetExhausted
    );
    error_text(
        &machine
            .step(&mut host, InputFrame::default(), 1)
            .expect_err("the unproven instruction is refused"),
    )
}

/// Anchor (α⁺): the container decodes into the frozen layout — 2,010-entry
/// mapping rule, instruction boundaries, the label names area and the two
/// label-graph edges; every label entry is its own `0x38 <id>` marker.
#[test]
fn bishop_bsx_program_maps_labels_to_marker_entries() {
    let program =
        BsxProgram::open(&build_program(b"3.3", &title_code(), &TITLE_LABELS))
            .expect("the synthetic program decodes");
    assert_eq!(program.code_offset(), 0x100, "the sample's code base");
    assert_eq!(program.code().len(), 45);
    assert_eq!(program.labels().len(), 7);
    let boot = program.label(2).expect("label 2 is boot");
    assert_eq!(boot.name, "boot");
    assert_eq!(boot.code_offset, 10);
    assert_eq!(program.label_named("opening").map(|label| label.id), Some(5));
    assert_eq!(
        program.label_named("L00_001").map(|label| label.code_offset),
        Some(40)
    );
    assert_eq!(program.label_named("no_such_label"), None);

    assert_eq!(program.instructions().len(), 9);
    assert_eq!(
        program.instruction_at(10).map(|instruction| (instruction.op, instruction.length)),
        Some((0x38, 5))
    );
    assert_eq!(program.instruction_at(15).map(|instruction| instruction.op), Some(0x08));
    assert_eq!(program.instruction_at(16), None, "0x10 is not a boundary");
    for label in program.labels() {
        let instruction = program
            .instruction_at(label.code_offset)
            .expect("every label entry is an instruction boundary");
        assert_eq!(instruction.op, 0x38, "label {} entry is a marker", label.id);
        assert_eq!(
            program.instruction_operand(instruction),
            Some(label.id),
            "the marker's operand is the label's own id"
        );
    }

    assert_eq!(
        program.label_edges(),
        &[
            BsxEdge {
                op: 0x08,
                at: 15,
                target: 3,
            },
            BsxEdge {
                op: 0x09,
                at: 35,
                target: 6,
            },
        ]
    );
    // boot(2) → boot_end(3) is the only label edge out of boot; title(4) and
    // opening(5) carry zero label-edge references.
    assert_eq!(program.label_closure(2).unwrap(), BTreeSet::from([2, 3]));
    assert_eq!(program.label_closure(4).unwrap(), BTreeSet::from([4]));
    assert_eq!(program.label_closure(5).unwrap(), BTreeSet::from([5, 6]));
    assert!(!program
        .label_edges()
        .iter()
        .any(|edge| matches!(edge.target, 4 | 5)));
}

/// Anchor (α⁻): a byte outside the frozen length table is never skipped or
/// guessed; the decoder names the opcode and its code offset.
#[test]
fn bishop_bsx_unlisted_opcode_fails_by_name() {
    let mut code = marker(0);
    code.push(0x62);
    let error = BsxProgram::open(&build_program(
        b"3.3",
        &code,
        &[("boot", 0)],
    ))
    .expect_err("an opcode outside the length table is refused");
    let text = error_text(&error);
    assert!(text.contains("opcode 0x62"), "{text}");
    assert!(text.contains("code offset 0x5"), "{text}");
    assert!(text.contains("length table"), "{text}");
}

/// A label entry that is not an instruction boundary fails by name (the
/// mapping rule is `label id → boundary → 0x38 <id>`).
#[test]
fn bishop_bsx_program_misaligned_label_fails_by_name() {
    let mut code = marker(0);
    code.extend(operand(0x04, 0));
    let error = BsxProgram::open(&build_program(
        b"3.3",
        &code,
        &[("boot", 7)],
    ))
    .expect_err("a label inside an instruction is refused");
    let text = error_text(&error);
    assert!(text.contains("label 0"), "{text}");
    assert!(text.contains("0x7"), "{text}");
    assert!(text.contains("instruction boundary"), "{text}");
}

/// The variable-length forms decode with the frozen formulas: `0x1D =
/// 4×v2 + v1 + 6` for v2 0/1/2, `0x3E = 5 + 4×n`, and the fixed 13/5-byte
/// payloads (`0x33`, `0x34`/`0x36` with the `0xFFFFFFFF` sentinel).
#[test]
fn bishop_bsx_lengths_cover_variable_forms() {
    let mut code = marker(0);
    // 0x1D v2 = 0: op + variant + one u32.
    code.extend([0x1D, 0x00]);
    code.extend_from_slice(&1u32.to_le_bytes());
    // 0x1D v2 = 1: op + variant + two u32.
    code.extend([0x1D, 0x01]);
    code.extend_from_slice(&0x2Bu32.to_le_bytes());
    code.extend_from_slice(&3u32.to_le_bytes());
    // 0x1D v2 = 2 (the sample's shape): op + variant + 8 bytes + count + 4×n.
    code.extend([0x1D, 0x02]);
    code.extend_from_slice(&[0u8; 8]);
    code.extend_from_slice(&1u32.to_le_bytes());
    code.extend_from_slice(&0x073Eu32.to_le_bytes());
    // 0x3E with n = 2: 5 + 4×2.
    code.extend([0x3E]);
    code.extend_from_slice(&2u32.to_le_bytes());
    code.extend_from_slice(&1u32.to_le_bytes());
    code.extend_from_slice(&2u32.to_le_bytes());
    // 0x33: 13 bytes.
    code.extend([0x33]);
    code.extend_from_slice(&[0u8; 12]);
    // 0x34 and 0x36 carry the 0xFFFFFFFF sentinel.
    code.extend(operand(0x34, 0xFFFF_FFFF));
    code.extend(operand(0x36, 0xFFFF_FFFF));

    let program = BsxProgram::open(&build_program(b"3.3", &code, &[("boot", 0)]))
        .expect("the variable-length forms decode");
    let lengths: Vec<(u8, u32)> = program
        .instructions()
        .iter()
        .map(|instruction| (instruction.op, instruction.length))
        .collect();
    assert_eq!(
        lengths,
        vec![
            (0x38, 5),
            (0x1D, 6),
            (0x1D, 10),
            (0x1D, 18),
            (0x3E, 13),
            (0x33, 13),
            (0x34, 5),
            (0x36, 5),
        ]
    );
}

/// The sample never shows a `0x1D` variant outside 0..=2 and the decoder does
/// not extrapolate one.
#[test]
fn bishop_bsx_message_variant_three_fails_by_name() {
    let mut code = marker(0);
    code.extend([0x1D, 0x03]);
    let error = BsxProgram::open(&build_program(b"3.3", &code, &[("boot", 0)]))
        .expect_err("variant 3 is outside the frozen set");
    let text = error_text(&error);
    assert!(text.contains("message variant 3"), "{text}");
    assert!(text.contains("code offset 0x5"), "{text}");
}

/// Anchor (α⁺): the boot path of the bytecode program — the `boot` label is
/// entered by its exact name, its `0x38` marker executes, the `0x08` guard
/// enters the block it precedes, and the engine-entry seam reaches the
/// `title`(4)/`opening`(5) entries, which carry zero label-edge references
/// (`opening` holds the only edge to the first scene).
#[test]
fn bishop_bsx_boot_path_reaches_title_entries() {
    let pack = build_program(b"3.3", &title_code(), &TITLE_LABELS);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot script runs and the program opens");
    assert_eq!(yielded, VmYield::WaitUntil(NOW + 16));
    assert_eq!(
        machine.current_label(),
        Some(2),
        "the boot label is entered"
    );
    assert_eq!(machine.pc(), 10, "the program starts at the boot marker");
    let program = machine
        .program()
        .expect("the production path opened a program")
        .clone();
    assert_eq!(program.label_closure(2).unwrap(), BTreeSet::from([2, 3]));
    assert!(
        !program
            .label_edges()
            .iter()
            .any(|edge| matches!(edge.target, 4 | 5)),
        "title/opening have zero label-edge references"
    );

    // The boot marker executes, the guarded 0x08 enters its block (here the
    // target marker follows directly), and the next marker executes.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the boot marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(2));
    assert_eq!(machine.pc(), 15);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the guard enters the block"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 20);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the boot_end marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(3));
    assert_eq!(machine.pc(), 25);

    // The label-edge opcode that follows the title/opening markers is still
    // refused by name, and a refused instruction does not advance the pc.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the title marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(4));
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the opening marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(5));
    assert_eq!(machine.pc(), 35);
    // The 0x09 call enters L00_001's marker entry and records its return
    // address; the marker itself is the next instruction to execute.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the opening call enters L00_001"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 40, "the call lands on the label's marker entry");
    assert_eq!(
        machine.current_label(),
        Some(5),
        "the label changes only when its marker runs"
    );
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the L00_001 marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(6));
    assert_eq!(machine.pc(), 45);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the program ends at the code block end"),
        VmYield::Halted
    );

    // The engine-entry seam selects the title/opening entries by exact name;
    // entering one executes its marker.
    assert_eq!(machine.entry("title").expect("title entry").id, 4);
    assert_eq!(machine.entry("opening").expect("opening entry").id, 5);
    assert_eq!(machine.enter("title").expect("enter title"), 4);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the title marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(
        machine.current_label(),
        Some(4),
        "the title entry is reached"
    );
    assert_eq!(machine.enter("opening").expect("enter opening"), 5);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the opening marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.current_label(), Some(5));
    assert_eq!(program.label_closure(5).unwrap(), BTreeSet::from([5, 6]));
}

/// Anchor: `0x0A` restores the caller's label word from the call frame.
///
/// Fetch 0x44A139 reads the target id and calls 0x44BD30, which stores the
/// post-call pc and then `CScript+0x1B0` on the script stack before setting
/// the pc to the target entry; the return 0x44A14F → 0x44B230 pops the label
/// word back into `+0x1B0` before the pc. The callee's own `0x38` marker is
/// what makes the word the callee's while it runs, so a command after the
/// return sees the caller's label, not the callee's.
#[test]
fn bishop_bsx_return_restores_the_caller_label() {
    let mut code = marker(0);
    code.extend(operand(0x09, 1));
    let tail = code.len();
    code.push(0x39); // the named stop after the return
    let helper = code.len();
    code.extend(marker(1));
    code.push(0x0A);
    let labels = [("boot", 0), ("helper", helper as u32)];
    let pack = build_program(b"3.3", &code, &labels);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("boot").expect("enter boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect_err("the 0x39 after the return keeps its named stop"),
    );
    assert!(text.contains("opcode 0x39"), "{text}");
    assert_eq!(
        machine.current_label(),
        Some(0),
        "the 0x0A restored the caller's label (`boot`), not the callee's (`helper`)"
    );
    assert_eq!(machine.pc(), tail, "the return resumed after the call");
}

/// The retail `boot` body at its measured code offsets (0xd8c..0xf48): the
/// marker, `mov engine,-1`, the `0x08 boot_end` guard, and then
/// `0x1e(black,1) 0x27(1,5) 0x1e(warning,1) 0x27(26,20) 0x35(0,150)
/// 0x1e(black,1) 0x27(1,10)`, the `boot_end` body `0x1e(black,1) 0x27(0,0)`
/// and the `title` body (three variable movs, the staged `title` name, `0x37`).
fn retail_boot_body() -> Vec<u8> {
    let mut code = vec![0u8; 0xf48];
    let put_at = |code: &mut Vec<u8>, at: usize, bytes: &[u8]| {
        code[at..at + bytes.len()].copy_from_slice(bytes);
    };
    put_at(&mut code, 0xd8c, &marker(0));
    // mov engine, -1  (0xd91); 0x08 boot_end (0xda3)
    put_at(&mut code, 0xd91, &mov18(2, 0, 0, 0xFFFF_FFFF));
    put_at(&mut code, 0xda3, &operand(0x08, 1));
    // 0x1e(black, 1)  (0xda8..0xdcc)
    put_at(&mut code, 0xda8, &mov18(4, 1, 1, 0));
    put_at(&mut code, 0xdba, &mov18(4, 2, 0, 1));
    code[0xdcc] = 0x1E;
    // 0x27(1, 5)  (0xdcd..0xdf1)
    put_at(&mut code, 0xdcd, &mov18(4, 1, 0, 1));
    put_at(&mut code, 0xddf, &mov18(4, 2, 0, 5));
    code[0xdf1] = 0x27;
    // 0x1e(warning, 1)  (0xdf2..0xe16)
    put_at(&mut code, 0xdf2, &mov18(4, 1, 1, 1));
    put_at(&mut code, 0xe04, &mov18(4, 2, 0, 1));
    code[0xe16] = 0x1E;
    // 0x27(26, 20)  (0xe17..0xe3b)
    put_at(&mut code, 0xe17, &mov18(4, 1, 0, 26));
    put_at(&mut code, 0xe29, &mov18(4, 2, 0, 20));
    code[0xe3b] = 0x27;
    // 0x35(0, 150)  (0xe3c..0xe60)
    put_at(&mut code, 0xe3c, &mov18(4, 1, 0, 0));
    put_at(&mut code, 0xe4e, &mov18(4, 2, 0, 150));
    code[0xe60] = 0x35;
    // 0x1e(black, 1)  (0xe61..0xe85)
    put_at(&mut code, 0xe61, &mov18(4, 1, 1, 0));
    put_at(&mut code, 0xe73, &mov18(4, 2, 0, 1));
    code[0xe85] = 0x1E;
    // 0x27(1, 10)  (0xe86..0xeaa), then boot_end and its body.
    put_at(&mut code, 0xe86, &mov18(4, 1, 0, 1));
    put_at(&mut code, 0xe98, &mov18(4, 2, 0, 10));
    code[0xeaa] = 0x27;
    put_at(&mut code, 0xeab, &marker(1));
    put_at(&mut code, 0xeb0, &mov18(4, 1, 1, 0));
    put_at(&mut code, 0xec2, &mov18(4, 2, 0, 1));
    code[0xed4] = 0x1E;
    put_at(&mut code, 0xed5, &mov18(4, 1, 0, 0));
    put_at(&mut code, 0xee7, &mov18(4, 2, 0, 0));
    code[0xef9] = 0x27;
    // title (0xefa): three variable movs, the staged name, 0x37 at 0xf47.
    put_at(&mut code, 0xefa, &marker(2));
    put_at(&mut code, 0xeff, &mov18(3, 0xa1, 0, 0));
    put_at(&mut code, 0xf11, &mov18(3, 0xa2, 0, 0));
    put_at(&mut code, 0xf23, &mov18(3, 0, 0, 0xFFFF_FFFF));
    put_at(&mut code, 0xf35, &mov18(4, 1, 1, 2));
    code[0xf47] = 0x37;
    code
}

/// Anchor: the retail boot body executes its five commands under the declared
/// mapping — `0x1E` starts the named object's mounted timeline, `0x27` commits
/// and goes on, `0x35` waits — then falls through `boot_end` into the `title`
/// body and stops at the `0x37` named form:
/// `bishop_bsx_boot_reaches=title:0xf47:0x37`.
#[test]
fn bishop_bsx_boot_reaches_title() {
    /// `define.bsa`'s `eyecatch_black.txt` shape (fps 29.97, frames 0–150,
    /// opacity 0 → 100); `interval_ms()` rounds to 33 ms.
    const BLACK: &str = concat!(
        "<layer fps=\"29.97\" begin=\"0\" end=\"150\" continue=\"true\">\n",
        "\t<frame no=\"0\" opacity=\"0\" pos=\"512 384\"/>\n",
        "\t<frame no=\"135\" opacity=\"0\"/>\n",
        "\t<frame no=\"150\" opacity=\"100\"/>\n",
        "</layer>\n"
    );
    let labels = [("boot", 0xd8c), ("boot_end", 0xeab), ("title", 0xefa)];
    let variables: Vec<String> = (0..163).map(|id| format!("#v{id}")).collect();
    let variable_refs: Vec<&str> = variables.iter().map(String::as_str).collect();
    let pack = build_program_with_tables(
        b"3.3",
        &retail_boot_body(),
        &labels,
        &["black", "warning", "title"],
        &variable_refs,
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine.mount_eyecatch(
        "black",
        EyecatchTimeline::parse(BLACK.as_bytes()).expect("the black timeline parses"),
    );
    machine.mount_eyecatch(
        "warning",
        EyecatchTimeline::parse(BLACK.as_bytes()).expect("the warning fixture parses"),
    );
    assert_eq!(machine.eyecatch(), None, "nothing plays before the script");

    // The boot tick runs `boot.lua` and opens the program, then yields one
    // machine frame; the program itself starts on the next tick.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the boot script runs and the program opens"),
        VmYield::WaitUntil(NOW + 16)
    );
    host.now = NOW + 16;

    // Tick 1: marker, mov, guard, the two argument movs and 0x1e at 0xdcc
    // start the black playback; 0x27(1, 5) at 0xdf1 starts a half-second
    // transition and ends the tick without holding the script.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the first command block runs"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), 0xdf2, "the commit is consumed once (pc past it)");
    assert_eq!(machine.current_label(), Some(0), "the guard stays in boot");
    assert_eq!(machine.script_engine(), Some(ScriptValue::Integer(-1)));
    let playback = machine.eyecatch().expect("0x1e started the black track");
    assert_eq!(playback.object(), "black");
    assert_eq!(playback.mode(), 1);
    assert_eq!(playback.frame(), 0);
    assert_eq!(playback.opacity(), Some(0));
    assert_eq!(playback.pos(), Some((512, 384)));
    let commit = machine.last_timed().expect("0x27 recorded its transition");
    assert_eq!((commit.op, commit.mode, commit.tenths), (0x27, 1, 5));
    assert_eq!(commit.until_ms, host.now + 500);

    // Tick 2, one frame later: 0x1e(warning, 1) replaces the playback and
    // 0x27(26, 20) starts a two-second transition.
    host.now += 16;
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the second commit yields"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), 0xe3c);
    let playback = machine.eyecatch().expect("0x1e started the warning track");
    assert_eq!((playback.object(), playback.mode()), ("warning", 1));
    let commit = machine.last_timed().expect("0x27 recorded its transition");
    assert_eq!(commit.until_ms, host.now + 2_000);

    // Tick 3: 0x35(0, 150) holds the script for 15 seconds, polled per frame.
    host.now += 16;
    let start = host.now;
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the 0x35 wait yields"),
        VmYield::WaitUntil(start + 16)
    );
    assert_eq!(machine.pc(), 0xe61);
    let wait = machine.last_timed().expect("0x35 recorded its wait");
    assert_eq!((wait.op, wait.mode, wait.tenths), (0x35, 0, 150));
    assert_eq!(wait.until_ms, start + 15_000);
    host.now = start + 14_999;
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the wait still holds"),
        VmYield::WaitUntil(start + 15_000)
    );
    assert_eq!(machine.pc(), 0xe61, "the script stays held");

    // Tick 4: the wait completed; 0x1e(black, 1) restarts black and
    // 0x27(1, 10) commits.
    host.now = start + 15_000;
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the black restart and its commit");
    assert_eq!(machine.pc(), 0xeab);
    let playback = machine.eyecatch().expect("black restarted");
    assert_eq!((playback.object(), playback.frame()), ("black", 0));

    // Tick 5: boot_end's 0x1e(black, 1) restarts black again and 0x27(0, 0)
    // is a cut.
    host.now += 16;
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot_end commit yields");
    assert_eq!(machine.pc(), 0xefa);
    assert_eq!(machine.current_label(), Some(1), "boot_end executed");
    let commit = machine.last_timed().expect("the boot_end commit");
    assert_eq!((commit.op, commit.mode, commit.tenths), (0x27, 0, 0));
    assert_eq!(commit.until_ms, host.now);
    host.now += 16;

    // Tick 6 (refrozen by 02.10g, design §02.10.8.1): the title body's four
    // movs execute and the entry-body `0x37` hands off — the machine suspends
    // at the site instead of refusing it. The evidence string below is
    // unchanged; the assertion moved from "0x37 refused" to "0x37 handoff".
    let yielded = machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the title body hands off at 0x37");
    assert_eq!(
        yielded,
        VmYield::WaitUntil(host.now + 16),
        "the handoff tick is a frame wait"
    );
    assert!(machine.suspended(), "the title handoff suspends the machine");
    assert_eq!(machine.pc(), 0xf47, "the handoff does not advance the pc");
    let handoff = machine
        .take_entry_handoff()
        .expect("the title handoff is recorded");
    assert_eq!(handoff.label, "title");
    assert_eq!(handoff.kind, EntryKind::Title);
    assert_eq!((handoff.name_id, handoff.name.as_str()), (2, "title"));
    assert_eq!(handoff.pc, 0xf47);
    assert_eq!(machine.current_label(), Some(2), "the title marker executed");
    assert_eq!(machine.script_variable(0xa1), Some(ScriptValue::Integer(0)));
    assert_eq!(machine.script_variable(0xa2), Some(ScriptValue::Integer(0)));
    assert_eq!(machine.script_variable(0), Some(ScriptValue::Integer(-1)));
    assert_eq!(
        machine.script_argument(1),
        Some(ScriptValue::Name(2)),
        "the staged title name"
    );

    let reached = format!(
        "bishop_bsx_boot_reaches={}:0x{:x}:0x{:02x}",
        machine
            .program()
            .unwrap()
            .label(machine.current_label().unwrap())
            .unwrap()
            .name,
        machine.pc(),
        machine.program().unwrap().code()[machine.pc()]
    );
    assert_eq!(reached, "bishop_bsx_boot_reaches=title:0xf47:0x37");
}

/// `0x35` ends on a click, waits for the running transition in mode 2, and is
/// refused for the modes that need engine state the machine does not model.
#[test]
fn bishop_bsx_wait_modes() {
    let timed = |code: &mut Vec<u8>, op: u8, first: u32, tenths: u32| {
        code.extend(mov18(4, 1, 0, first));
        code.extend(mov18(4, 2, 0, tenths));
        code.push(op);
    };
    let mut code = marker(0);
    timed(&mut code, 0x35, 1, 50);
    let clicked = code.len();
    timed(&mut code, 0x27, 1, 5);
    timed(&mut code, 0x35, 2, 1);
    timed(&mut code, 0x35, 3, 0);
    let refused = code.len() - 1;
    let pack = build_program(b"3.3", &code, &[("boot", 0)]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    let step = |machine: &mut Machine, host: &mut FixtureHost, buttons_pressed| {
        machine.step(
            host,
            InputFrame {
                buttons_pressed,
                ..Default::default()
            },
            4_096,
        )
    };
    step(&mut machine, &mut host, 0).expect("boot opens the program");
    step(&mut machine, &mut host, 0).expect("the timed wait starts");
    host.now += 16;
    step(&mut machine, &mut host, 0).expect("the timed wait holds");
    assert_eq!(machine.pc(), clicked);
    // A click ends it; the commit after it starts a 500 ms transition.
    step(&mut machine, &mut host, buttons::MOUSE_LEFT).expect("the click ends the wait");
    let end = host.now + 500;
    assert_eq!(machine.last_timed().map(|timed| timed.until_ms), Some(end));
    host.now += 16;
    step(&mut machine, &mut host, 0).expect("mode 2 waits for the transition");
    let wait = machine.last_timed().expect("the wait is recorded");
    assert_eq!((wait.op, wait.mode, wait.until_ms), (0x35, 2, end));
    host.now = end;
    let text = error_text(&step(&mut machine, &mut host, 0).expect_err("mode 3 is refused"));
    assert!(text.contains("0x35 wait mode 3"), "{text}");
    assert_eq!(machine.pc(), refused);
}

/// The declared mapping's negative edges: the playback samples the track on
/// the owner clock (opacity 100 and the held position on the last frame), an
/// object without a mounted track plays with no keyframes instead of failing,
/// and a `0x27` with an unwritten argument register is refused by name.
#[test]
fn bishop_bsx_eyecatch_sampling_and_named_edges() {
    const BLACK: &str = concat!(
        "<layer fps=\"29.97\" begin=\"0\" end=\"150\" continue=\"true\">\n",
        "\t<frame no=\"0\" opacity=\"0\" pos=\"512 384\"/>\n",
        "\t<frame no=\"135\" opacity=\"0\"/>\n",
        "\t<frame no=\"150\" opacity=\"100\"/>\n",
        "</layer>\n"
    );
    // 0x1e(black, 1) then 0x35(0, 0) so the tick ends on a wait, while the
    // playback stays observable across later ticks. The trailing mov keeps the
    // stream open, so a zero-budget tick is a budget yield, not a halt.
    let mut code = marker(0);
    code.extend(mov18(4, 1, 1, 0));
    code.extend(mov18(4, 2, 0, 1));
    code.push(0x1E);
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 0, 0));
    code.push(0x35);
    code.extend(mov18(4, 1, 0, 7));
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &["black"], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine.mount_eyecatch(
        "black",
        EyecatchTimeline::parse(BLACK.as_bytes()).expect("the black timeline parses"),
    );
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot opens the program");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("0x1e executes"),
        VmYield::WaitUntil(NOW)
    );
    assert_eq!(machine.pc(), 79, "the whole block runs in one tick");

    // The owner clock is the timeline clock: 150 frames after the start.
    host.now += 150 * 33;
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 0)
            .expect("a zero budget only samples"),
        VmYield::BudgetExhausted
    );
    let playback = machine.eyecatch().expect("the playback survives the tick");
    assert_eq!(playback.frame(), 150);
    assert_eq!(playback.opacity(), Some(100), "the last keyframe value");
    assert_eq!(playback.pos(), Some((512, 384)), "one position key holds");
    assert!(playback.finished(), "the track ends on its last frame");

    // An object without a mounted track is a measured state, not an error.
    let mut code = marker(0);
    code.extend(mov18(4, 1, 1, 1));
    code.extend(mov18(4, 2, 0, 1));
    code.push(0x1E);
    let pack = build_program_with_tables(
        b"3.3",
        &code,
        &[("boot", 0)],
        &["black", "warning"],
        &[],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot opens the program");
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("0x1e executes for an unmounted object");
    let playback = machine.eyecatch().expect("the playback exists");
    assert_eq!(playback.object(), "warning");
    assert!(playback.track().is_none());
    assert_eq!(playback.opacity(), None);
    assert_eq!(playback.pos(), None);

    // 0x27 with no staged arguments stops by name before the mapping runs.
    let mut code = marker(0);
    code.push(0x27);
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("boot opens the program");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect_err("the unwritten argument register is refused"),
    );
    assert!(text.contains("pc 0x5"), "{text}");
    assert!(text.contains("argument register 1"), "{text}");
    assert!(text.contains("before any 0x12 mov wrote it"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert_eq!(machine.pc(), 5, "a refused instruction does not advance");
}

/// Anchor: the retail `title` body (0xeff..0xf47) executes its four `0x12`
/// movs — two museum rates, `#day = -1`, and the staged `#result` argument —
/// and stops at the `0x37` single-byte form:
/// `bishop_bsx_title_reaches=title:0xf47:0x37`.
#[test]
fn bishop_bsx_title_reaches_the_single_byte_stop() {
    let variables: Vec<String> = (0..163).map(|id| format!("#v{id}")).collect();
    let variable_refs: Vec<&str> = variables.iter().map(String::as_str).collect();
    let mut code = vec![0u8; 0xf48];
    code[..5].copy_from_slice(&marker(0));
    code[5..0x17].copy_from_slice(&mov18(3, 2, 0, 0));
    code[0xefa..0xeff].copy_from_slice(&marker(1));
    code[0xeff..0xf11].copy_from_slice(&mov18(3, 0xa1, 0, 0));
    code[0xf11..0xf23].copy_from_slice(&mov18(3, 0xa2, 0, 0));
    code[0xf23..0xf35].copy_from_slice(&mov18(3, 0, 0, 0xFFFF_FFFF));
    // The 4th mov is the retail bytes @0xf35: `0x12` source kind 1 (name),
    // value 2 — `arg1 = name[2] title`, the measured `0x37` operand shape.
    code[0xf35..0xf47].copy_from_slice(&mov18(4, 1, 1, 2));
    code[0xf47] = 0x37;
    let labels = [("boot", 0), ("title", 0xefa)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["black", "warning", "title"], &variable_refs);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot script runs and the program opens");
    machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the boot marker executes");
    machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the boot body seeds #v2");
    assert_eq!(machine.pc(), 0x17);

    assert_eq!(machine.enter("title").expect("enter title"), 1);
    assert_eq!(machine.pc(), 0xefa);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the title marker executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 0xeff);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 4)
            .expect("the four title movs execute"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 0xf47);
    assert_eq!(machine.script_variable(0xa1), Some(ScriptValue::Integer(0)));
    assert_eq!(machine.script_variable(0xa2), Some(ScriptValue::Integer(0)));
    assert_eq!(machine.script_variable(0), Some(ScriptValue::Integer(-1)));
    // The retail 4th mov stages `name[2] title` (bytes @0xf35, source kind 1).
    assert_eq!(machine.script_argument(1), Some(ScriptValue::Name(2)));

    // Refrozen by 02.10g (design §02.10.8.1): the entry-body `0x37` hands off
    // and suspends the machine at the site; the evidence string below is
    // unchanged and the assertion moved from "0x37 refused" to "0x37 handoff".
    let yielded = machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the title body hands off at 0x37");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    assert!(machine.suspended());
    assert_eq!(machine.pc(), 0xf47, "the handoff does not advance the pc");
    let handoff = machine
        .take_entry_handoff()
        .expect("the title handoff is recorded");
    assert_eq!((handoff.label.as_str(), handoff.name.as_str()), ("title", "title"));
    assert_eq!(handoff.kind, EntryKind::Title);
    let reached = format!(
        "bishop_bsx_title_reaches={}:0x{:x}:0x{:02x}",
        "title",
        machine.pc(),
        machine.program().unwrap().code()[machine.pc()]
    );
    assert_eq!(reached, "bishop_bsx_title_reaches=title:0xf47:0x37");
}

/// The `0x12` operand layout refuses every shape outside the measured set:
/// unknown destination/source kinds, out-of-range ids, the `true` constant
/// carrying anything but 1, and reading an unset temp cell. Reading a script
/// variable is no longer a refusal: the variable file is initialized to the
/// measured engine state (cell 0 `-1`, every other cell `0`).
#[test]
fn bishop_bsx_mov_operand_misuse_fails_by_name() {
    let labels = [("boot", 0)];
    let names = ["black", "warning"];
    let variables = ["#day", "#time", "#result"];
    let mut cases = Vec::new();
    cases.push((
        mov18(5, 0, 0, 0),
        "destination kind 5 is not a measured form",
    ));
    cases.push((mov18(3, 0, 2, 0), "source kind 2 is not a measured form"));
    cases.push((mov18(3, 3, 0, 0), "outside the 3-entry descriptor 6/7 table"));
    cases.push((mov18(3, 0, 1, 2), "outside the 2-entry descriptor 2/3 table"));
    cases.push((
        mov18(3, 0, 5, 3),
        "outside the 3-entry temp file the runtime carries",
    ));
    cases.push((
        mov18(3, 0, 5, 1),
        "before any executed instruction wrote it",
    ));
    cases.push((mov18(4, 5, 0, 0), "argument register 5 is outside 1..=4"));
    for (instruction, expected) in cases {
        let pack = build_program_with_tables(
            b"3.3",
            &program(&[marker(0), instruction]),
            &labels,
            &names,
            &variables,
        );
        let (mut machine, mut host) = machine_with_pack(BOOT, pack);
        machine
            .step(&mut host, InputFrame::default(), 4_096)
            .expect("the program boots");
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the boot marker executes");
        let text = error_text(
            &machine
                .step(&mut host, InputFrame::default(), 1)
                .expect_err("the misuse is refused"),
        );
        assert!(text.contains("0x12 mov"), "{expected}: {text}");
        assert!(text.contains(expected), "{expected}: {text}");
        assert!(text.contains("BSX semantics"), "{text}");
        assert_eq!(machine.pc(), 5, "a refused mov does not advance");
    }
}

/// The descriptor 2/3, 6/7 and 10/11 tables decode into object names, script
/// variables and speaker names; an index entry outside the blob fails by name.
#[test]
fn bishop_bsx_symbol_tables_decode() {
    let mut pack = build_program_with_tables(
        b"3.3",
        &program(&[marker(0)]),
        &[("boot", 0)],
        &["black", "warning", "title"],
        &["#day", "#time"],
    );
    append_name_table(&mut pack, 10, 11, &["？？？", "日本史教師", "\\B"]);
    let decoded = BsxProgram::open(&pack).expect("the symbol tables decode");
    assert_eq!(decoded.names(), ["black", "warning", "title"]);
    assert_eq!(decoded.name(1), Some("warning"));
    assert_eq!(decoded.name(3), None);
    assert_eq!(decoded.variables(), ["#day", "#time"]);
    assert_eq!(decoded.variable(0), Some("#day"));
    assert_eq!(decoded.variable(2), None);
    assert_eq!(decoded.speakers(), ["？？？", "日本史教師", "\\B"]);
    assert_eq!(decoded.speaker(0), Some("？？？"));
    assert_eq!(decoded.speaker(1), Some("日本史教師"));
    assert_eq!(decoded.speaker(2), Some("\\B"));
    assert_eq!(decoded.speaker(3), None);

    let mut broken = build_program_with_tables(
        b"3.3",
        &program(&[marker(0)]),
        &[("boot", 0)],
        &["black"],
        &[],
    );
    // The object index sits right after the label index and names area; point
    // its single entry past the name blob.
    let code_len = 5;
    let index_offset = 0x100 + code_len;
    let names_offset = index_offset + 8;
    let object_index = names_offset + "boot".len() * 2 + 2;
    broken[object_index] = 0xFF;
    let error = BsxProgram::open(&broken).expect_err("an out-of-range name is refused");
    let text = error_text(&error);
    assert!(text.contains("object 0"), "{text}");
    assert!(text.contains("outside the"), "{text}");
}

/// Anchor (α⁻): every unproven bytecode family is a named refusal — the
/// remaining 18-byte operators, the compact engine-command family, the
/// conditional jump forms, the select-end form and the list form — naming the
/// opcode, its code offset and the gap instead of guessing an effect.
#[test]
fn bishop_bsx_unproven_operator_fails_by_name() {

    let text = refused_bytecode(program(&[marker(0), operator_18(0x0C)]));
    assert!(text.contains("opcode 0x0c"), "{text}");
    assert!(text.contains("pc 0x5"), "{text}");
    assert!(text.contains("18-byte operator family"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    let mut flow = marker(0);
    flow.push(0x1F);
    let text = refused_bytecode(flow);
    assert!(text.contains("opcode 0x1f"), "{text}");
    assert!(text.contains("pc 0x5"), "{text}");
    assert!(text.contains("engine-command"), "{text}");
    assert!(text.contains("4 argument register(s)"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    // 0x39 is a command form with no sample site: the refusal says so instead
    // of claiming an arity.
    let text = refused_bytecode(program(&[marker(0), vec![0x39]]));
    assert!(text.contains("opcode 0x39"), "{text}");
    assert!(text.contains("no sample site"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    let text = refused_bytecode(program(&[marker(0), operand(0x34, 0xFFFF_FFFF)]));
    assert!(text.contains("opcode 0x34"), "{text}");
    assert!(text.contains("select-end form"), "{text}");
    assert!(text.contains("Game-scene execution policy"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    let mut list = marker(0);
    list.push(0x3E);
    list.extend_from_slice(&2u32.to_le_bytes());
    list.extend_from_slice(&1u32.to_le_bytes());
    list.extend_from_slice(&2u32.to_le_bytes());
    let text = refused_bytecode(list);
    assert!(text.contains("opcode 0x3e"), "{text}");
    assert!(text.contains("2 items"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    // The conditional jump forms stay refused until the 18-byte operator
    // family that produces their condition is decoded.
    let text = refused_bytecode(program(&[marker(0), operand(0x06, 0)]));
    assert!(text.contains("opcode 0x06"), "{text}");
    assert!(text.contains("false jump"), "{text}");
    assert!(text.contains("18-byte operator"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    let text = refused_bytecode(program(&[marker(0), operand(0x05, 0)]));
    assert!(text.contains("opcode 0x05"), "{text}");
    assert!(text.contains("true jump"), "{text}");
}

/// Anchor (α⁺): the transfer family executes with the evidence the sample
/// fixes — `0x09` pushes its return address and enters the label marker,
/// `0x0A` returns to it, `0x03` gotos to the label entry and `0x04` jumps to
/// the decoder-validated offset operand.
#[test]
fn bishop_bsx_call_returns_and_goto_jump_transfer() {
    // 0x00 boot marker; 0x05 call sub; 0x0A marker 1 (the call's return
    // address); 0x0F goto done; 0x14 sub marker; 0x19 return; 0x1A done
    // marker. Offsets are absolute so every operand is a boundary.
    let code = program(&[
        marker(0),
        operand(0x09, 2),
        marker(1),
        operand(0x03, 3),
        marker(2),
        vec![0x0A],
        marker(3),
    ]);
    let labels = [("boot", 0u32), ("ret", 10), ("sub", 20), ("done", 26)];
    let pack = build_program(b"3.3", &code, &labels);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the program boots");
    let step = |machine: &mut Machine, host: &mut FixtureHost| {
        machine
            .step(host, InputFrame::default(), 1)
            .expect("the transfer executes")
    };
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.pc(), 5, "the boot marker advances");
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.pc(), 20, "the call enters the sub label");
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.current_label(), Some(2));
    assert_eq!(machine.pc(), 25);
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.pc(), 10, "the return lands on the recorded address");
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.current_label(), Some(1));
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.pc(), 26, "the goto jumps to the label entry");
    assert_eq!(step(&mut machine, &mut host), VmYield::BudgetExhausted);
    assert_eq!(machine.current_label(), Some(3));
    assert_eq!(step(&mut machine, &mut host), VmYield::Halted);
}

/// Anchor (α⁻): a `0x0A` return without a live call frame is refused by name
/// instead of guessing a target.
#[test]
fn bishop_bsx_return_without_call_fails_by_name() {
    let text = refused_bytecode(program(&[marker(0), vec![0x0A]]));
    assert!(text.contains("opcode 0x0a") || text.contains("0x0A return"), "{text}");
    assert!(text.contains("no matching 0x09 call frame"), "{text}");
    assert!(text.contains("pc 0x5"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
}

/// Anchor (α⁺): the unconditional jump `0x04` moves to its boundary-validated
/// offset operand.
#[test]
fn bishop_bsx_jump_moves_to_the_operand_offset() {
    let code = program(&[marker(0), operand(0x04, 10), marker(1)]);
    let labels = [("boot", 0u32), ("land", 10)];
    let pack = build_program(b"3.3", &code, &labels);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the program boots");
    machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the boot marker executes");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the jump executes"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 10, "the jump lands on the operand offset");
    machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the landing marker executes");
    assert_eq!(machine.current_label(), Some(1));
}

/// Anchor (α⁻): a refused compact command names its measured argument
/// registers and the values the preceding movs wrote. `0x1F` stays refused (it
/// is outside the declared `0x1E`/`0x27`/`0x35` mapping).
#[test]
fn bishop_bsx_command_names_its_measured_arguments() {
    let mut code = marker(0);
    // arg1 = name[0] "black"; arg2..arg4 = integers; 0x1F is a four-argument
    // command in the measured arity table.
    code.extend(mov18(4, 1, 1, 0));
    code.extend(mov18(4, 2, 0, 5));
    code.extend(mov18(4, 3, 0, 1));
    code.extend(mov18(4, 4, 0, 2));
    code.push(0x1F);
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &["black"], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the program boots");
    machine
        .step(&mut host, InputFrame::default(), 5)
        .expect("the marker and the four movs execute");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 1)
            .expect_err("the command effect stays undecoded"),
    );
    assert!(text.contains("opcode 0x1f"), "{text}");
    assert!(text.contains("engine-command"), "{text}");
    assert!(text.contains("4 argument register(s)"), "{text}");
    assert!(text.contains("arg1 = name[0] `black`"), "{text}");
    assert!(text.contains("arg2 = 5"), "{text}");
    assert!(text.contains("different opcode space"), "{text}");
}

// ---- 02.10g: entry-body handoffs and the scene manager ---------------------

/// The four entry bodies (`title`@+0x21, `opening`, `staffroll`, `map_main`)
/// hand off by current label under the declared mapping, and a `0x37` inside a
/// non-entry label keeps the 02.10f named stop. Offsets are fixture-local.
fn entry_bodies_program() -> Vec<u8> {
    let goto = |code: &mut Vec<u8>, at: usize, label: u32| {
        code[at] = 0x03;
        code[at + 1..at + 5].copy_from_slice(&label.to_le_bytes());
    };
    // boot (0x00): marker, goto title (operand patched below).
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    // title (0x0a): marker, staged name[0] "title", 0x37.
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    // opening (0x22): marker, staged name[1] "op", 0x37, goto prologue.
    code.extend(marker(2));
    code.extend(mov18(4, 1, 1, 1));
    code.push(0x37);
    let opening_goto = code.len();
    code.extend([0x03, 0, 0, 0, 0]);
    // prologue (0x3f): marker only.
    code.extend(marker(3));
    // staffroll (0x44): marker, staged name[2] "staffroll", 0x37 (body tail).
    code.extend(marker(4));
    code.extend(mov18(4, 1, 1, 2));
    code.push(0x37);
    // map_main (0x5c): marker, staged name[3] "custom map", 0x37, an 18-byte
    // operator and a branch shape that must never execute (suspended).
    code.extend(marker(5));
    code.extend(mov18(4, 1, 1, 3));
    code.push(0x37);
    code.extend(operator_18(0x11));
    code.extend([0x06, 0, 0, 0, 0]);
    // eyecatch_l00 (0x86): marker, staged expression string, 0x37 (non-entry).
    code.extend(marker(6));
    code.extend(mov18(4, 1, 1, 4));
    code.push(0x37);
    goto(&mut code, 0x05, 1);
    goto(&mut code, opening_goto, 3);
    code
}

/// Anchor: an entry-body `0x37` hands off by its current label (design
/// §02.10.8.1): `title` suspends the machine at the site, `opening` records a
/// named skip and resumes past the one-byte command, `staffroll`/`map_main`
/// record a named `Open` and stay suspended, and a `0x37` in a non-entry label
/// keeps the named refusal.
#[test]
fn bishop_entry_bodies_hand_off_by_label() {
    let labels = [
        ("boot", 0x00),
        ("title", 0x0a),
        ("opening", 0x22),
        ("prologue", 0x3f),
        ("staffroll", 0x44),
        ("map_main", 0x5c),
        ("eyecatch_l00", 0x8b),
    ];
    let names = ["title", "op", "staffroll", "custom map", "is animeted #result , 1"];
    let pack = build_program_with_tables(b"3.3", &entry_bodies_program(), &labels, &names, &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot script runs and the program opens");

    // title: the body's 0x37 records the handoff and suspends the machine.
    machine.enter("title").expect("enter title");
    let yielded = machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the title body hands off");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    assert!(machine.suspended());
    assert_eq!(machine.pc(), 0x21, "the handoff does not advance the pc");
    assert_eq!(machine.current_label(), Some(1));
    let title = machine
        .take_entry_handoff()
        .expect("the title handoff is recorded");
    assert_eq!(
        (title.label.as_str(), title.kind, title.name_id),
        ("title", EntryKind::Title, 0)
    );
    assert_eq!((title.name.as_str(), title.pc), ("title", 0x21));
    let mut scenes = SceneManager::new();
    scenes.on_handoff(&mut machine, title).expect("title handoff applies");
    assert_eq!(scenes.scene(), &Scene::Title, "title moves the scene to Title");
    assert!(machine.suspended(), "the title body leaves the machine suspended");
    // A suspended step executes nothing and does not fall into the next body.
    let before = machine.pc();
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 8)
            .expect("a suspended step is a frame wait"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), before);
    assert_eq!(machine.current_label(), Some(1), "no other marker executes");

    // opening: named skip, the machine resumes after the one-byte site and
    // follows `0x03 goto prologue`.
    machine.enter("opening").expect("enter opening");
    machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the opening body hands off");
    assert_eq!(machine.pc(), 0x39);
    let opening = machine
        .take_entry_handoff()
        .expect("the opening handoff is recorded");
    assert_eq!(opening.kind, EntryKind::Opening);
    assert_eq!((opening.name_id, opening.name.as_str()), (1, "op"));
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, opening)
        .expect("opening handoff applies");
    let diagnostic = scenes.diagnostics().join("\n");
    assert!(diagnostic.contains("op.mpg"), "{diagnostic}");
    assert!(diagnostic.contains("measured continuation"), "{diagnostic}");
    assert!(diagnostic.contains("entry rewrite"), "{diagnostic}");
    assert!(!machine.suspended(), "the opening handoff resumes the machine");
    assert_eq!(machine.pc(), 0x3a, "the pc advanced past the one-byte site");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 1)
            .expect("the goto after the handoff runs"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), 0x3f, "the goto lands on the prologue marker");
    machine
        .step(&mut host, InputFrame::default(), 1)
        .expect("the prologue marker executes");
    assert_eq!(machine.current_label(), Some(3));

    // staffroll: named Open, the machine stays suspended at the site.
    machine.enter("staffroll").expect("enter staffroll");
    machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the staffroll body hands off");
    let staffroll = machine
        .take_entry_handoff()
        .expect("the staffroll handoff is recorded");
    assert_eq!(staffroll.kind, EntryKind::Staffroll);
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, staffroll)
        .expect("staffroll handoff applies");
    assert_eq!(scenes.scene(), &Scene::Boot, "no scene change for staffroll");
    assert!(machine.suspended());
    assert_eq!(machine.pc(), 0x5b);
    let diagnostic = scenes.diagnostics().join("\n");
    assert!(diagnostic.contains("staffroll"), "{diagnostic}");
    assert!(diagnostic.contains("Open"), "{diagnostic}");

    // A non-entry 0x37 site keeps the 02.10f named refusal (22 sites).
    machine.enter("eyecatch_l00").expect("enter eyecatch_l00");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 8)
            .expect_err("a non-entry 0x37 stays refused"),
    );
    assert!(text.contains("opcode 0x37"), "{text}");
    assert!(text.contains("engine-command"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert!(!machine.suspended());
}

/// Anchor: the `title` handoff's measured continuation starts the scene body.
///
/// The staged name is the scene key (`title`, id 0 in this fixture); the
/// handoff records the post-site pc. Confirming the title command on the title menu resumes
/// there, runs the `opening` body's first command, meets its own `op` movie
/// handoff (a named skip in the rewrite), follows `0x03 goto prologue`, and
/// reaches the first `0x1d` line and its input wait.
#[test]
fn bishop_bsxx_title_handoff_starts_the_scene_body() {
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let title_site = code.len() - 1;
    let opening = code.len();
    code.extend(marker(2));
    code.extend(mov18(4, 1, 1, 1));
    code.push(0x37);
    let op_site = code.len() - 1;
    let goto = code.len();
    code.extend([0x03, 0, 0, 0, 0]);
    let prologue = code.len();
    code.extend(marker(3));
    let line = code.len();
    code.extend(message_line(0));
    code[0x06..0x0a].copy_from_slice(&1u32.to_le_bytes());
    code[goto + 1..goto + 5].copy_from_slice(&3u32.to_le_bytes());
    let labels = [
        ("boot", 0),
        ("title", title as u32),
        ("opening", opening as u32),
        ("prologue", prologue as u32),
    ];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title", "op"],
        &[],
        &[],
        &["the first measured line"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot body reaches the title handoff");
    assert!(machine.suspended());
    assert_eq!(machine.pc(), title_site);
    let handoff = machine
        .take_entry_handoff()
        .expect("the title handoff is recorded");
    assert_eq!(
        (
            handoff.kind,
            handoff.name_id,
            handoff.name.as_str(),
            handoff.pc,
            handoff.continuation,
        ),
        (
            EntryKind::Title,
            0,
            "title",
            title_site,
            title_site as u32 + 1
        ),
        "the staged name keys the scene and the post-site pc is its continuation"
    );
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, handoff)
        .expect("title handoff applies");
    assert_eq!(scenes.scene(), &Scene::Title);
    assert!(machine.suspended(), "the title scene keeps the machine suspended");

    // The title confirm: the measured continuation is the opening body, not a label seam.
    scenes
        .start_game(&mut machine)
        .expect("the title confirm resumes the measured continuation");
    assert_eq!(scenes.scene(), &Scene::Game);
    assert_eq!(
        machine.pc(),
        title_site + 1,
        "the continuation is the opening marker"
    );
    assert!(!machine.suspended());

    // The opening body's first commands run into its own `op` handoff.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the opening body runs to its op handoff"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert!(machine.suspended());
    assert_eq!(machine.pc(), op_site);
    let op = machine
        .take_entry_handoff()
        .expect("the op handoff is recorded");
    assert_eq!(
        (
            op.kind,
            op.label.as_str(),
            op.name_id,
            op.name.as_str(),
            op.pc,
            op.continuation,
        ),
        (
            EntryKind::Opening,
            "opening",
            1,
            "op",
            op_site,
            op_site as u32 + 1
        )
    );
    scenes
        .on_handoff(&mut machine, op)
        .expect("the op movie handoff is a named skip");
    assert!(!machine.suspended(), "the op skip resumes the machine");
    assert_eq!(machine.pc(), op_site + 1);
    let diagnostic = scenes.diagnostics().join("\n");
    assert!(diagnostic.contains("op.mpg"), "{diagnostic}");
    assert!(diagnostic.contains("measured continuation"), "{diagnostic}");

    // goto prologue, the marker, then the first 0x1d line and its wait.
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("prologue displays the first line"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert!(machine.message_wait());
    let message = machine.message().expect("the first measured line").clone();
    assert_eq!(
        (message.index, message.text.as_str(), message.pc),
        (0, "the first measured line", line as u32),
        "the first line is the measured continuation's own 0x1d site"
    );
    assert_eq!(scenes.scene(), &Scene::Game);
}

/// Negative: a `0x37` entry-body site whose staged name is unknown fails by
/// name and records no handoff. A name id
/// outside the descriptor 2/3 table is already refused by the `0x12` mov that
/// stages it; a valid descriptor name outside the four measured scene names is
/// refused by the handoff itself.
#[test]
fn bishop_bsxx_title_handoff_rejects_an_unknown_scene_name() {
    // A name id outside the descriptor 2/3 table.
    let mut code = marker(0);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 7));
    code.push(0x37);
    let labels = [("boot", 0), ("title", title as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("title").expect("enter title");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect_err("an unknown name id fails by name"),
    );
    assert!(text.contains("0x12 mov source names object 7"), "{text}");
    assert!(text.contains("outside the 1-entry descriptor 2/3 table"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert!(!machine.suspended(), "no handoff is recorded");
    assert!(machine.take_entry_handoff().is_none());

    // A valid name that is not one of the four measured scene names.
    let mut code = marker(0);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 1));
    code.push(0x37);
    let labels = [("boot", 0), ("title", title as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title", "black"], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("title").expect("enter title");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect_err("a non-scene name fails by name"),
    );
    assert!(text.contains("stages name 1 `black`"), "{text}");
    assert!(
        text.contains("not one of the four measured scene names"),
        "{text}"
    );
    assert!(text.contains("`title`, `op`, `staffroll` or `custom map`"), "{text}");
    assert!(text.contains("entry rewrite"), "{text}");
    assert!(!machine.suspended(), "no handoff is recorded");
    assert!(machine.take_entry_handoff().is_none());
}

/// Anchor (negative): `map_main`'s entry body is `Open` in the minimal
/// rewrite — the handoff is recorded by name, the machine stays suspended at
/// the site (⊘ resume into the 18-byte operator and branch that follow) and a
/// second take reports no handoff.
#[test]
fn bishop_map_main_entry_is_open() {
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    let map_main = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    code.extend(operator_18(0x11));
    code.extend([0x06, 0, 0, 0, 0]);
    code[0x06..0x0a].copy_from_slice(&1u32.to_le_bytes());
    let labels = [("boot", 0), ("map_main", map_main as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["custom map"], &[]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 4_096)
        .expect("the boot script runs and the program opens");
    machine
        .step(&mut host, InputFrame::default(), 2)
        .expect("the boot body jumps to map_main");
    let yielded = machine
        .step(&mut host, InputFrame::default(), 8)
        .expect("the map_main body hands off");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    let site = machine.pc();
    assert_eq!(site, map_main + 5 + 18);
    let handoff = machine
        .take_entry_handoff()
        .expect("the map_main handoff is recorded");
    assert_eq!(handoff.kind, EntryKind::MapMain);
    assert_eq!(handoff.label, "map_main");
    assert_eq!(handoff.name, "custom map");
    assert!(
        machine.take_entry_handoff().is_none(),
        "a handoff is recorded once"
    );
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, handoff)
        .expect("map_main handoff applies");
    assert_eq!(scenes.scene(), &Scene::Boot, "map_main stays Open");
    assert!(machine.suspended(), "the map_main body stays suspended");
    let diagnostic = scenes.diagnostics().join("\n");
    assert!(diagnostic.contains("map_main"), "{diagnostic}");
    assert!(diagnostic.contains("Open"), "{diagnostic}");
    assert!(diagnostic.contains("entry rewrite"), "{diagnostic}");
    assert!(
        machine
            .step(&mut host, InputFrame::default(), 8)
            .expect("a suspended step is a frame wait")
            == VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), site, "the machine never resumes into the branch");
}

// ---- the measured title body and the delivery's title mode ----------------

/// Walks one label body and returns its opcode bytes in stream order.
fn body_opcodes(program: &BsxProgram, body: crysirror_bishop::script::LabelBody) -> Vec<u8> {
    let mut ops = Vec::new();
    let mut at = body.entry;
    while at < body.end {
        let instruction = program
            .instruction_at(at)
            .unwrap_or_else(|| panic!("0x{at:x} is not an instruction boundary"));
        ops.push(instruction.op);
        at += instruction.length;
    }
    ops
}

/// Anchor (retail census, read-only): the script's `title` body carries no
/// menu, so no title item is script-provided and the delivery's title face is
/// the adapter's rewritten menu.
///
/// Measured on `data/bsxx.dat` (4,573,162 B): label 4 `title` at code 0xefa
/// (file 0xffa) holds the marker, `#museum_cg_rate`/`#museum_st_rate` ← 0,
/// `#day` ← -1, argument register 1 ← name 2 `title` and the `0x37` — six
/// instructions, no `0x33` select option and no `0x1d` line. The 86 `0x33`
/// sites of the whole program sit in 43 story `*_select` bodies, and the
/// 2,010-entry table names no `config`/`save`/`backlog`/`auto`/`skip`/`menu`
/// label. The three resets run through the machine on the way to the handoff,
/// which is the true-VM half of the title.
#[test]
fn bishop_bsxx_title_menu_is_not_script_provided() {
    let Some(root) = retail_game_root() else {
        eprintln!(
            "skip bishop_bsxx_title_menu_is_not_script_provided: PC2A_BISHOP_GAME is unset \
             (read-only retail run)"
        );
        return;
    };
    let pack = std::fs::read(root.join(SCRIPT_PACK)).expect("the retail script pack reads");
    let program = BsxProgram::open(&pack).expect("the retail script decodes");
    let body = program
        .label_body("title")
        .expect("the title body is in the label table");
    assert_eq!(
        (body.label, body.entry, body.end),
        (4, 0xefa, 0xf48),
        "the title body is label 4 at code 0xefa, up to the opening marker"
    );
    assert_eq!(
        (body.instructions, body.options, body.messages),
        (6, 0, 0),
        "the title body carries no select option and no display-message"
    );
    assert_eq!(
        body_opcodes(&program, body),
        vec![0x38, 0x12, 0x12, 0x12, 0x12, 0x37],
        "marker, three variable resets, the name stage and the entry command"
    );
    assert_eq!(
        instruction_bytes(&program, 0xf23),
        "12 00 00 00 00 00 03 01 00 00 00 00 00 01 ff ff ff ff",
        "0xf23 is the `0x12` that resets `#day` (variable 0) to -1"
    );
    assert_eq!(
        instruction_bytes(&program, 0xf35),
        "12 00 00 00 00 00 04 01 01 00 00 00 01 01 02 00 00 00",
        "0xf35 stages argument register 1 with name 2 `title`"
    );
    assert_eq!(
        instruction_bytes(&program, 0xf47),
        "37",
        "the body's last instruction is the one-byte entry command"
    );

    // Every `0x33` site of the program is a story `*_select` body.
    let mut options = 0usize;
    let mut select_bodies = BTreeSet::new();
    for instruction in program.instructions() {
        if instruction.op != 0x33 {
            continue;
        }
        options += 1;
        let label = program
            .label_at(instruction.offset)
            .expect("every site sits in a label body");
        assert!(
            label.name.ends_with("_select"),
            "0x33 at 0x{:x} sits in `{}`, not a `*_select` story body",
            instruction.offset,
            label.name
        );
        select_bodies.insert(label.id);
    }
    assert_eq!(options, 86, "the program carries 86 select-option sites");
    assert_eq!(select_bodies.len(), 43, "in 43 two-option story menus");
    assert!(
        !select_bodies.contains(&body.label),
        "the title body is not one of them"
    );

    // No label the rewritten menu would need to jump to exists in the copy.
    assert_eq!(program.labels().len(), 2_010, "the label table size");
    for absent in ["config", "save", "backlog", "auto", "skip", "menu"] {
        assert!(
            program.label_named(absent).is_none(),
            "the copy names no `{absent}` label"
        );
        let text = error_text(
            &program
                .label_body(absent)
                .expect_err("an absent label has no body"),
        );
        assert!(text.contains(&format!("has no label `{absent}`")), "{text}");
    }

    // The true-VM half: the boot chain runs the title body's own resets before
    // the handoff, and the scene manager then names the delivery's mode.
    let boot = std::fs::read(root.join(BOOT_ARCHIVE)).expect("the retail boot volume reads");
    let mut host = FixtureHost::new(&[(BOOT_ARCHIVE, boot), (SCRIPT_PACK, pack)]);
    let mut machine = Machine::new(CLIENT, config()).expect("the synthetic config validates");
    let mut steps = 0;
    while !machine.suspended() {
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the retail boot chain runs");
        host.now += 16;
        steps += 1;
        assert!(steps < 2_000, "the boot did not reach the title handoff");
    }
    assert_eq!(
        machine.script_variable(161),
        Some(ScriptValue::Integer(0)),
        "the title body reset `#museum_cg_rate`"
    );
    assert_eq!(
        machine.script_variable(162),
        Some(ScriptValue::Integer(0)),
        "the title body reset `#museum_st_rate`"
    );
    assert_eq!(
        machine.script_variable(0),
        Some(ScriptValue::Integer(-1)),
        "the title body reset `#day` to the new-game sentinel"
    );
    let title = machine
        .take_entry_handoff()
        .expect("the title body hands off");
    assert_eq!(
        (title.kind, title.pc, title.continuation),
        (EntryKind::Title, 0xf47, 0xf48)
    );
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, title)
        .expect("the title handoff applies");
    assert_eq!(scenes.scene(), &Scene::Title);
    assert_eq!(scenes.title_body(), Some(body), "the measured body is recorded");
    let diagnostic = scenes.diagnostics().join("\n");
    assert!(
        diagnostic.contains("label 4 0xefa..0xf48 with 6 instruction(s), 0 0x33 option site(s)"),
        "{diagnostic}"
    );
    assert!(
        diagnostic.contains("rewritten title menu as the documented fallback"),
        "{diagnostic}"
    );
    // 開始 still resumes the measured continuation, not a label seam.
    scenes
        .start_game(&mut machine)
        .expect("開始 resumes the measured continuation");
    assert_eq!(machine.pc(), 0xf48, "the opening marker");
}

/// Anchor (negative): a title body that carries a player surface of its own is
/// never silently covered by the rewritten menu. A `0x1d` line in the body
/// stops the handoff by name; a `0x33` option site stops the machine earlier,
/// at the site, because the select family needs the Game-scene execution
/// policy the title scene does not turn on.
#[test]
fn bishop_bsxx_title_menu_script_surface_stops_by_name() {
    // A `0x1d` line inside the title body: the handoff refuses the body.
    let mut code = marker(0);
    let title = code.len();
    code.extend(marker(1));
    code.extend(message_line(0));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let labels = [("boot", 0), ("title", title as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &[],
        &[],
        &["the title line"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("title").expect("enter title");
    let mut steps = 0;
    while !machine.suspended() {
        machine
            .step(
                &mut host,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
                100_000,
            )
            .expect("the title body's line advances");
        steps += 1;
        assert!(steps < 10, "the title body reaches its entry command");
    }
    let handoff = machine
        .take_entry_handoff()
        .expect("the title handoff is recorded");
    let mut scenes = SceneManager::new();
    let error = scenes
        .on_handoff(&mut machine, handoff)
        .expect_err("a title body with a line stops by name");
    let text = error_text(&error);
    assert!(text.contains("title body label 1"), "{text}");
    assert!(text.contains("0 0x33 select-option site(s)"), "{text}");
    assert!(text.contains("1 0x1d display-message site(s)"), "{text}");
    assert!(text.contains("would mask it"), "{text}");
    assert!(text.contains("title scene"), "{text}");
    assert_eq!(
        scenes.scene(),
        &Scene::Boot,
        "the refused handoff changes no scene"
    );

    // A `0x33` option site: the machine refuses it at the site, before any
    // handoff exists, with the select-family evidence.
    let mut code = marker(0);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 0, (-2i32) as u32));
    code.extend(mov18(4, 2, 0, 1));
    code.extend(select_option(0, 1, 0));
    code.extend(select_end());
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let option_site = title + 5 + 18 + 18;
    let labels = [("boot", 0), ("title", title as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &[],
        &[],
        &["option caption"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("title").expect("enter title");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect_err("0x33 outside the Game policy keeps the named stop"),
    );
    assert!(text.contains(&format!("pc 0x{option_site:x}")), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert!(
        machine.take_entry_handoff().is_none(),
        "no handoff is recorded for a refused body"
    );
}

/// Anchor: consecutive `0x1d` lines advance one per confirm.
///
/// The display-message form waits for input (handler 0x44A825 → host command
/// 3, 0x40F428); a confirm clears the wait and the next instruction executes in
/// the same tick, which is the next line when the program carries a run of
/// them. A frame with no input keeps the line and the pc.
#[test]
fn bishop_bsxx_message_advance_steps_one_line_per_confirm() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    code.extend(message_line(0));
    code.extend(message_line(1));
    code.extend(message_line_with_speaker(2, 1));
    let done = code.len();
    code.extend(marker(2));
    let labels = [
        ("boot", 0),
        ("scene", scene as u32),
        ("done", done as u32),
    ];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &[],
        &[],
        &["unused", "speaker"],
        &["line one", "line two", "line three"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("scene").expect("enter the message run");

    // Line 1.
    machine
        .step(&mut host, InputFrame::default(), 100)
        .expect("the first line displays");
    assert!(machine.message_wait());
    assert_eq!(machine.message().map(|line| line.index), Some(0));

    // A held frame does not advance.
    let pc = machine.pc();
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("a held line is a frame wait"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), pc);
    assert!(machine.message_wait());

    // One confirm per line, exactly one new line each.
    for (expected, speaker) in [(1u32, None), (2, Some(1))] {
        let before = host.commands.len();
        machine
            .step(
                &mut host,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
                100,
            )
            .expect("the confirm advances one line");
        assert!(machine.message_wait(), "the next line waits again");
        let line = machine.message().expect("a displayed line").clone();
        assert_eq!(line.index, expected, "one confirm, one line");
        assert_eq!(line.character, speaker);
        if expected == 2 {
            assert_eq!(
                line.character_name.as_deref(),
                Some("speaker"),
                "the variant-1 line names its speaker from the descriptor 10/11 table"
            );
        }
        assert_eq!(
            line.translation_key(),
            format!("bishop:bsxx.dat#msg:{expected}")
        );
        let drawn = host.commands[before..]
            .iter()
            .filter(|command| {
                matches!(command, Command::PutVisual { id, .. } if *id == MESSAGE_VISUAL_ID)
            })
            .count();
        assert_eq!(drawn, 1, "the advance publishes one line, not a batch");
    }

    // The confirm after the last line runs the following instruction.
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            100,
        )
        .expect("the run leaves the message family");
    assert!(!machine.message_wait());
    assert_eq!(machine.current_label(), Some(2), "the run reaches `done`");
    assert!(machine.halted(), "the body ends at the code-block end");
}

/// The named negatives the title menu rests on: a body the label table does
/// not carry has no measurement, and the machine's named entry seam names the
/// same absence. `title scene` on the body side,
/// `subset arrival` on the entry side.
#[test]
fn bishop_bsxx_absent_title_labels_fail_by_name() {
    let mut code = marker(0);
    code.push(0x0A);
    let labels = [("boot", 0)];
    let pack = build_program(b"3.3", &code, &labels);
    let program = BsxProgram::open(&pack).expect("the fixture decodes");
    for absent in ["config", "save", "backlog", "auto", "skip", "menu", "opening"] {
        assert!(program.label_named(absent).is_none());
        let text = error_text(
            &program
                .label_body(absent)
                .expect_err("an absent label has no body"),
        );
        assert!(text.contains(&format!("has no label `{absent}`")), "{text}");
        assert!(text.contains("title scene"), "{text}");
    }
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    for absent in ["config", "save", "backlog", "auto", "skip"] {
        let text = error_text(
            &machine
                .enter(absent)
                .expect_err("an absent label is not an entry"),
        );
        assert!(text.contains(&format!("has no entry label `{absent}`")), "{text}");
        assert!(text.contains("subset arrival"), "{text}");
    }
}

// ---- 02.10h: the rewritten title menu --------------------------------------

/// An uncompressed 32-bit `BSS-Graphics` frame filled with one pixel (stored
/// BGRA, rows bottom-up; the payload is one row).
fn bsg_flat(width: u16, height: u16, rgba: [u8; 4]) -> Vec<u8> {
    let unpacked = width as usize * height as usize * 4;
    let mut file = vec![0u8; 0x40];
    file[..13].copy_from_slice(b"BSS-Graphics\0");
    file[0x12..0x16].copy_from_slice(&(unpacked as i32).to_le_bytes());
    file[0x16..0x18].copy_from_slice(&width.to_le_bytes());
    file[0x18..0x1A].copy_from_slice(&height.to_le_bytes());
    file[0x30] = 0;
    file[0x31] = 0;
    file[0x32..0x36].copy_from_slice(&(0x40i32).to_le_bytes());
    file[0x36..0x3A].copy_from_slice(&(unpacked as i32).to_le_bytes());
    let mut data = vec![0u8; unpacked];
    for pixel in data.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
    }
    file.extend_from_slice(&data);
    file
}

/// A `Graphics.bsa` in the retail shape: the six `title_menu_*.bsg` entries in
/// index order plus the decodable background.
fn graphics_bsa() -> Vec<u8> {
    let background = bsg_flat(4, 3, [0x20, 0x30, 0x40, 0xFF]);
    let menu: &[u8] = b"menu";
    build_bsa(&[
        (BACKGROUND_ASSET, &background),
        (MENU[0].asset, menu),
        (MENU[1].asset, menu),
        (MENU[2].asset, menu),
        (MENU[3].asset, menu),
        (MENU[4].asset, menu),
        (MENU[5].asset, menu),
    ])
}

/// Anchor: the six readable `Graphics.bsa` items map onto the menu (item order
/// = archive index order, captions = the adapter string table) and only 开始 is
/// implemented; the background reaches the screen through the shared
/// `Visual::Sprite` after publication.
#[test]
fn bishop_title_menu_maps_readable_items_to_scenes() {
    // The item set is the readable title entries, in the retail index order.
    let assets: Vec<&str> = MENU.iter().map(|item| item.asset).collect();
    assert_eq!(
        assets,
        vec![
            "system/title/title_menu_start.bsg",
            "system/title/title_menu_load.bsg",
            "system/title/title_menu_config.bsg",
            "system/title/title_menu_museum.bsg",
            "system/title/title_menu_opening.bsg",
            "system/title/title_menu_quit.bsg",
        ]
    );
    let captions: Vec<&str> = MENU.iter().map(|item| item.caption).collect();
    assert_eq!(captions, vec!["开始", "读取", "设置", "博物馆", "开场", "退出"]);
    let actions: Vec<MenuAction> = MENU.iter().map(|item| item.action).collect();
    assert_eq!(
        actions,
        vec![
            MenuAction::Start,
            MenuAction::Load,
            MenuAction::Config,
            MenuAction::Museum,
            MenuAction::Opening,
            MenuAction::Quit,
        ]
    );

    let mut host = FixtureHost::new(&[(GRAPHICS_ARCHIVE, graphics_bsa())]);
    let mut menu = TitleMenu::new();
    assert_eq!(
        menu.tick(CLIENT, InputFrame::default(), &mut host)
            .expect("the menu prepares"),
        TitleEvent::Idle
    );
    for (index, item) in MENU.iter().enumerate() {
        assert_eq!(
            menu.item_present(index),
            Some(true),
            "`{}` is readable in the fixture index",
            item.asset
        );
    }
    assert!(menu.asset_diagnostics().is_empty(), "no decorative miss");

    // The background: one published layer drawn as a full-canvas sprite.
    assert_eq!(host.published, vec![[4, 3]]);
    let sprites: Vec<_> = host
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite),
                Visual::Text(_) => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(sprites.len(), 1, "one background layer");
    assert_eq!(sprites[0].bounds.width, CANVAS[0]);
    assert_eq!(sprites[0].bounds.height, CANVAS[1]);
    assert_eq!(sprites[0].asset.relative(), "__image_resource/0-13701120");

    // The six text items, cursor on the start item.
    let texts: Vec<(&str, [u8; 4])> = host
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some((run.text.as_str(), run.color.0)),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 6);
    assert_eq!(texts[0].0, "▶ 开始", "the cursor marks the selected item");
    assert_eq!(texts[1].0, "  读取");
    assert_eq!(texts[5].0, "  退出");
    assert_ne!(texts[0].1, texts[1].1, "selection is highlighted");

    // Directions cycle the cursor; 开始 and 读取 are the implemented items.
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        &mut host,
    )
    .expect("down moves the cursor");
    assert_eq!(menu.cursor(), 1);
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::UP,
            ..Default::default()
        },
        &mut host,
    )
    .expect("up moves the cursor back");
    assert_eq!(menu.cursor(), 0);
    assert_eq!(
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::UP,
                ..Default::default()
            },
            &mut host,
        )
        .expect("up wraps to the last item"),
        TitleEvent::Idle
    );
    assert_eq!(menu.cursor(), 5, "the cursor cycles");
}

/// Anchor (07.4): all six readable title items are active. 设置 opens the
/// adapter's settings overlay and commits its file on close, 博物馆 shows the
/// measured counters and numbered CG slots, 开场 reports its event and 退出
/// reports `Quit`.
#[test]
fn bishop_title_menu_items_are_all_reachable() {
    let mut host = FixtureHost::new(&[(GRAPHICS_ARCHIVE, graphics_bsa())]);
    let mut menu = TitleMenu::new();
    menu.set_museum_reading(MuseumReading {
        cg_rate: Some(3),
        st_rate: Some(4),
        museum_state: Some(1),
    });
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the menu prepares");

    // 设置 (index 2): the overlay opens, draws its rows, and ESC closes it
    // after committing `bishop/config/settings.json`.
    for _ in 0..2 {
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            &mut host,
        )
        .expect("down moves to 设置");
    }
    assert_eq!(menu.cursor(), 2);
    assert_eq!(MENU[2].action, MenuAction::Config);
    assert_eq!(
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            &mut host,
        )
        .expect("设置 opens its overlay"),
        TitleEvent::Idle
    );
    assert_eq!(menu.overlay_name(), "config");
    assert_eq!(menu.config_settings(), Some(config::Settings::default()));
    assert!(
        host.commands.iter().any(|command| matches!(
            command,
            Command::PutVisual { id, .. } if *id == CONFIG_VISUAL_BASE
        )),
        "the settings header is drawn through the shared text surface"
    );
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            ..Default::default()
        },
        &mut host,
    )
    .expect("ESC closes 设置");
    assert_eq!(menu.overlay_name(), "none");
    assert!(
        host.saves
            .lock()
            .unwrap()
            .contains_key(config::CONFIG_PATH),
        "the settings commit goes to the adapter's save namespace"
    );

    // 博物馆 (index 3): the panel carries the measured counters and numbered
    // CG slots, and ESC removes it.
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        &mut host,
    )
    .expect("down moves to 博物馆");
    assert_eq!(menu.cursor(), 3);
    assert_eq!(
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            &mut host,
        )
        .expect("博物馆 opens"),
        TitleEvent::Idle
    );
    assert_eq!(menu.overlay_name(), "museum");
    let museum = host
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::PutVisual { id, node } if *id == MUSEUM_VISUAL_ID => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .expect("the museum panel is drawn");
    assert!(museum.contains("CG 解锁计数 (#museum_cg_rate): 3"), "{museum}");
    assert!(museum.contains("剧情解锁计数 (#museum_st_rate): 4"), "{museum}");
    assert!(museum.contains("@museum_state: 1"), "{museum}");
    assert!(museum.contains("No.001"), "{museum}");
    assert!(museum.contains("No.003"), "{museum}");
    let before = host.commands.len();
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            ..Default::default()
        },
        &mut host,
    )
    .expect("ESC closes 博物馆");
    assert_eq!(menu.overlay_name(), "none");
    assert!(
        host.commands[before..].iter().any(|command| matches!(
            command,
            Command::RemoveVisual { id } if *id == MUSEUM_VISUAL_ID
        )),
        "the museum panel is removed from the surface"
    );

    // 开场 (index 4) reports its event; 退出 (index 5) reports Quit.
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        &mut host,
    )
    .expect("down moves to 开场");
    assert_eq!(menu.cursor(), 4);
    assert_eq!(MENU[4].action, MenuAction::Opening);
    assert_eq!(
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            &mut host,
        )
        .expect("开场 confirms"),
        TitleEvent::Opening
    );
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        &mut host,
    )
    .expect("down moves to 退出");
    assert_eq!(menu.cursor(), 5);
    assert_eq!(MENU[5].action, MenuAction::Quit);
    assert_eq!(
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            &mut host,
        )
        .expect("退出 confirms"),
        TitleEvent::Quit
    );
}

/// The `define.bsa` fixture: the settings layout, its base/button images, and
/// the declared sibling playlist with one flat image per layer.
fn define_bsa() -> Vec<u8> {
    let layout = br#"
    {
        base: "panel_base"
        buttons: [
            { name: "config_ok", max_state: 1, pos: [20, 30], hit_region: [20, 30, 30, 10] }
        ]
    }
    "#;
    let animation = br#"<layer fps="10" begin="0" end="2" continue="false" count="0">
        <frame no="0" layer="0"/>
        <frame no="1" layer="1"/>
        <frame no="2" layer="2"/>
    </layer>"#;
    let base_image = bsg_flat(4, 3, [0x10, 0x20, 0x30, 0xFF]);
    let button_image = bsg_flat(30, 10, [0x40, 0x50, 0x60, 0xFF]);
    let frame0 = bsg_flat(4, 3, [0x70, 0x80, 0x90, 0xFF]);
    let frame1 = bsg_flat(8, 6, [0xA0, 0xB0, 0xC0, 0xFF]);
    let frame2 = bsg_flat(2, 2, [0xD0, 0xE0, 0xF0, 0xFF]);
    build_bsa(&[
        (CONFIG_LAYOUT_ASSET, &layout[..]),
        ("panel_base.bsg", &base_image[..]),
        ("config_ok.bsg", &button_image[..]),
        (CONFIG_ANIMATION_ASSET, &animation[..]),
        ("system_config_ex_anim_sc_0.bsg", &frame0[..]),
        ("system_config_ex_anim_sc_1.bsg", &frame1[..]),
        ("system_config_ex_anim_sc_2.bsg", &frame2[..]),
    ])
}

/// Anchor (07.4/07.5): the settings overlay publishes the parsed
/// `system_config_ex.layout` panel and the declared playlist as shared layers;
/// a gain row submits `SetAudioGain` on a live channel and the value persists
/// in `bishop/config/settings.json`; advancing the owner clock advances the
/// published animation frame; ESC removes every overlay layer.
#[test]
fn bishop_title_config_panel_and_animation_advance_shared_layers() {
    let assets = vec![
        (GRAPHICS_ARCHIVE, graphics_bsa()),
        (CONFIG_ARCHIVE, define_bsa()),
    ];
    let mut host = FixtureHost::new(&assets);
    // A live BGM voice so the shared mixer accepts the gain.
    host.submit(
        CLIENT,
        &[Command::PlayAudio {
            channel: 0,
            voice: AudioVoice {
                asset: VfsPath::new(Mount::Asset, "bgm01.ogg").expect("asset path"),
                looping: true,
                gain_milli: 1000,
            },
        }],
    )
    .expect("the live BGM voice exists");
    let mut menu = TitleMenu::new();
    menu.set_channel_liveness(ChannelLiveness {
        bgm: true,
        se: false,
        voice: false,
    });
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the menu prepares");
    for _ in 0..2 {
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            &mut host,
        )
        .expect("down moves to 设置");
    }
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        &mut host,
    )
    .expect("设置 opens");
    assert_eq!(menu.overlay_name(), "config");
    let panel_sprites: Vec<&crysirror_core::state::Sprite> = host
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { id, node }
                if (layout::PANEL_VISUAL_BASE..layout::ANIMATION_VISUAL_BASE).contains(id) =>
            {
                match &node.visual {
                    Visual::Sprite(sprite) => Some(sprite),
                    Visual::Text(_) => None,
                }
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        panel_sprites.len(),
        2,
        "the panel base and its button are shared sprites"
    );
    assert_eq!(panel_sprites[0].bounds.width, CANVAS[0]);
    assert_eq!(panel_sprites[0].bounds.height, CANVAS[1]);
    assert_eq!(
        (panel_sprites[1].bounds.x, panel_sprites[1].bounds.y),
        (20, 30),
        "the button sits at the layout's `pos`"
    );
    assert_eq!(
        (
            panel_sprites[1].bounds.width,
            panel_sprites[1].bounds.height
        ),
        (30, 10),
        "the button extent is measured from the mounted `.bsg`"
    );

    // The first overlay tick publishes animation frame 0; the next owner tick
    // (100 ms at fps=10) advances to frame 1 and replaces the sprite.
    let animation_assets = |host: &FixtureHost| -> Vec<String> {
        host.commands
            .iter()
            .filter_map(|command| match command {
                Command::PutVisual { id, node } if *id == layout::ANIMATION_VISUAL_BASE => {
                    match &node.visual {
                        Visual::Sprite(sprite) => Some(sprite.asset.relative().to_owned()),
                        Visual::Text(_) => None,
                    }
                }
                _ => None,
            })
            .collect()
    };
    host.now += 100;
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the settings overlay ticks");
    let first = animation_assets(&host);
    assert_eq!(first.len(), 1, "frame 0 is published: {first:?}");
    host.now += 100;
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the animation advances");
    let frames = animation_assets(&host);
    assert_eq!(frames.len(), 2, "frame 1 replaced frame 0: {frames:?}");
    assert_ne!(frames[0], frames[1], "the published image handle changed");

    // LEFT lowers the BGM row from 100 to 95 and applies it to live channel 0.
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::LEFT,
            ..Default::default()
        },
        &mut host,
    )
    .expect("the BGM gain steps down");
    assert_eq!(
        menu.config_settings().map(|settings| settings.bgm_gain),
        Some(95)
    );
    assert!(
        host.commands.iter().any(|command| matches!(
            command,
            Command::SetAudioGain {
                channel: 0,
                gain_milli: 950
            }
        )),
        "the live BGM channel receives the gain"
    );

    // ESC removes the panel, the animation and the settings rows, and commits
    // the settings file.
    let before = host.commands.len();
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            ..Default::default()
        },
        &mut host,
    )
    .expect("ESC closes 设置");
    assert_eq!(menu.overlay_name(), "none");
    for id in [
        layout::PANEL_VISUAL_BASE,
        layout::PANEL_VISUAL_BASE + 1,
        layout::ANIMATION_VISUAL_BASE,
    ] {
        assert!(
            host.commands[before..].iter().any(|command| matches!(
                command,
                Command::RemoveVisual { id: removed } if *removed == id
            )),
            "visual 0x{id:x} is removed"
        );
    }
    let stored = host
        .saves
        .lock()
        .unwrap()
        .get(config::CONFIG_PATH)
        .cloned()
        .expect("the settings file is written");
    let stored: config::Settings = serde_json::from_slice(&stored).expect("settings JSON");
    assert_eq!(stored.bgm_gain, 95);

    // Reopening loads the committed value.
    menu.tick(
        CLIENT,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        &mut host,
    )
    .expect("设置 reopens");
    assert_eq!(
        menu.config_settings().map(|settings| settings.bgm_gain),
        Some(95),
        "the overlay reads the persisted settings"
    );
}

/// Anchor: every text layer the rewrite draws names the crate's host face, and
/// the recording host applies the same `SceneState` the device does — so the
/// `font: ""` frame r2 refused (`invalid: text style`) is red offline.
#[test]
fn bishop_text_layers_name_the_host_face() {
    let mut host = FixtureHost::new(&[(GRAPHICS_ARCHIVE, graphics_bsa())]);
    let mut menu = TitleMenu::new();
    menu.tick(CLIENT, InputFrame::default(), &mut host)
        .expect("the menu prepares");
    for button in [buttons::DOWN, buttons::ENTER] {
        menu.tick(
            CLIENT,
            InputFrame {
                buttons_pressed: button,
                ..Default::default()
            },
            &mut host,
        )
        .expect("down then confirm lists the empty rewritten save store");
    }
    assert_eq!(menu.cursor(), 1, "读取 is selected and lists no slot");

    // The accepted frame, not the command log: the shared scene model holds
    // what the presenter would compose.
    let texts: Vec<(u32, &TextRun)> = host
        .scene
        .visuals()
        .iter()
        .filter_map(|(id, node)| match &node.visual {
            Visual::Text(run) => Some((id.local, run)),
            Visual::Sprite(_) => None,
        })
        .collect();
    assert_eq!(texts.len(), MENU.len() + 1, "six captions and the diagnostic");
    assert!(texts.iter().any(|(id, _)| *id == DIAGNOSTIC_VISUAL_ID));
    for (id, run) in texts {
        assert_eq!(run.font, TEXT_FACE, "text layer 0x{id:x} names the host face");
    }

    // Teeth: the batch the host just accepted is refused without the face.
    let frame = |font: &str| Command::PutVisual {
        id: MENU_VISUAL_BASE,
        node: VisualNode {
            z: 0,
            visual: Visual::Text(TextRun {
                text: "開始".to_owned(),
                font: font.to_owned(),
                size_px: 32,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 320,
                    height: 40,
                },
                color: Color([0xFF, 0xFF, 0xFF, 0xFF]),
                layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
            }),
        },
    };
    let mut scene = SceneState::default();
    let error = scene
        .apply_batch(CLIENT, &[frame("")], Limits::default())
        .expect_err("the empty face the r2 build drew is refused");
    assert_eq!(error.to_string(), "invalid: text style");
    scene
        .apply_batch(CLIENT, &[frame(TEXT_FACE)], Limits::default())
        .expect("the named face is accepted");
}

/// Anchor: 开始 enters the Game scene at `prologue`; the machine runs the
/// implemented operations up to `main`'s `0x1B`, which becomes a visible
/// `Blocked` diagnostic through the shared text surface — the session stays
/// alive (design §02.10.8.2).
#[test]
fn bishop_title_start_enters_game_scene() {
    // boot → title (handoff); prologue calls init_variable/init_position and
    // jumps to main, whose first `0x1B` (12-byte unary form) stops by name.
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let prologue = code.len();
    code.extend(marker(2));
    for label in [3u32, 4] {
        code.push(0x09);
        code.extend(label.to_le_bytes());
    }
    code.push(0x03);
    code.extend(5u32.to_le_bytes());
    let init_variable = code.len();
    code.extend(marker(3));
    code.extend(mov18(3, 0, 0, 0));
    code.push(0x0A);
    let init_position = code.len();
    code.extend(marker(4));
    code.extend(mov18(3, 1, 0, 1));
    code.push(0x0A);
    let main = code.len();
    code.extend(marker(5));
    // 02.10.9: the Game-scene execution policy runs the 0x1b timer form
    // (`init_position` wrote #time = 1, so it advances to 2), then the
    // no-site control byte 0x39 keeps its named stop (0x00 is the reset form
    // and no longer stops the Game flow).
    code.extend(unary12(0x1B, 3, 1, 1));
    code.push(0x39);
    code[0x06..0x0a].copy_from_slice(&1u32.to_le_bytes());
    let labels = [
        ("boot", 0x00),
        ("title", title as u32),
        ("prologue", prologue as u32),
        ("init_variable", init_variable as u32),
        ("init_position", init_position as u32),
        ("main", main as u32),
    ];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day", "#time"]);

    let mut host = FixtureHost::new(&[
        (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
        (SCRIPT_PACK, pack),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ]);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");

    // Boot script, then the boot body's goto runs the title body's handoff.
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot body reaches the title handoff");
    assert_eq!(vm.scenes().scene(), &Scene::Title);
    assert!(vm.machine().suspended(), "Title keeps the machine suspended");
    assert_eq!(vm.machine().pc(), title + 5 + 18);

    // The Title tick eats the input: the menu prepares and draws.
    let before = host.commands.len();
    vm.step(&mut host, InputFrame::default(), 100)
        .expect("the title menu draws");
    assert!(
        host.commands[before..]
            .iter()
            .any(|command| matches!(command, Command::PutVisual { id, .. } if *id == MENU_VISUAL_BASE)),
        "the menu text reaches the shared surface"
    );

    // 开始: the Game scene starts at `prologue` and the title layers leave.
    let before = host.commands.len();
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the game");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    // The title confirm resumes the script at the title handoff's measured continuation:
    // the pc already points at the prologue marker, and the marker executes on
    // the next Game tick (the old `enter("prologue")` seam set the label
    // immediately; the measured path does not).
    assert_eq!(
        vm.machine().pc(),
        title + 5 + 18 + 1,
        "the measured continuation is the prologue marker"
    );
    assert!(!vm.machine().suspended());
    assert!(
        host.commands[before..].iter().any(|command| matches!(
            command,
            Command::RemoveVisual { id } if *id == MENU_VISUAL_BASE
        )),
        "the title layers are removed on the scene change"
    );

    // The Game tick runs prologue → main: the 02.10.9 policy executes the
    // 0x1b timer form (#time 1 → 2), then the no-site control byte 0x39 keeps
    // its named stop and becomes a visible Blocked diagnostic; the session
    // survives.
    let before = host.commands.len();
    let yielded = vm
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the outside-table stop is a visible Blocked state");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    assert_eq!(
        vm.machine().script_variable(1),
        Some(ScriptValue::Integer(2)),
        "the 0x1b timer form advanced #time under the execution policy"
    );
    match vm.scenes().scene() {
        Scene::Blocked { message } => {
            assert!(message.contains("opcode 0x39"), "{message}");
            assert!(message.contains("pc 0x"), "{message}");
            assert!(message.contains("BSX semantics"), "{message}");
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
    let drawn: Vec<String> = host.commands[before..]
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { id, node } if *id == DIAGNOSTIC_VISUAL_ID => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(drawn.len(), 1, "the Blocked message is drawn once");
    assert!(drawn[0].contains("opcode 0x39"));
    assert!(
        host.commands[before..].iter().all(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => run.font == TEXT_FACE,
                Visual::Sprite(_) => true,
            },
            _ => true,
        }),
        "the Blocked diagnostic names the host face"
    );
    // Blocked ticks are frame waits; the session stays alive.
    assert_eq!(
        vm.step(&mut host, InputFrame::default(), 100)
            .expect("a blocked tick stays alive"),
        VmYield::WaitUntil(host.now + 16)
    );
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&vm.diagnostics()).expect("diagnostics are JSON");
    assert_eq!(diagnostics["scene"], "blocked");
    assert_eq!(diagnostics["game_execution"], true);
    assert!(
        diagnostics["game_execution_notes"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row.as_str().is_some_and(|text| text.contains("timer advance")))),
        "the timer definition is kept in diagnostics"
    );
    assert!(
        diagnostics["scene_diagnostics"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row.as_str().is_some_and(|text| text.contains("opcode 0x39")))),
        "the stop is kept in diagnostics"
    );
}

// ---- 02.10c: the game text and the 0x1b unary form --

/// Anchor: `0x1d` is executed. The message-pool line reaches the shared text
/// surface as `Visual::Text`, the machine waits for input and a confirm or a
/// direction advances to the next line; the 12-byte `0x1b` after the lines keeps
/// its named stop and names its measured operand (`game scene`,
/// `BSX semantics`).
#[test]
fn bishop_message_line_reaches_shared_text() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    let first = code.len();
    code.extend(message_line(0));
    code.extend(message_line_with_speaker(1, 1));
    // 02.10.9: #time = 1 written, the timer form advances it; the no-site
    // 0x39 control byte then keeps the named stop (0x00 is the reset form).
    code.extend(mov18(3, 1, 0, 1));
    code.extend(unary12(0x1B, 3, 1, 1));
    code.push(0x39);
    let labels = [("boot", 0x00), ("scene", scene as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["black", "warning"],
        &["#day", "#time"],
        &["？？？", "ナナコ"],
        &["最初の行です。", "二番目の行です。"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    assert_eq!(machine.pc(), 0, "the boot label");

    let site = machine
        .begin_declared_game_text()
        .expect("the declared game text starts");
    assert_eq!(site as usize, first, "the first 0x1d site in code order");
    assert!(machine.text_started());
    assert_eq!(
        machine.begin_declared_game_text().expect_err("a second start is refused").to_string(),
        "Bishop declared game text already started; the retail flow selection stays undecoded, \
         so a restart would need a new decision"
    );

    // The first line: the pool text goes onto the shared surface and the machine
    // waits for the player.
    let before = host.commands.len();
    machine
        .step(&mut host, InputFrame::default(), 100)
        .expect("the first line displays");
    assert!(machine.message_wait());
    let line = machine.message().expect("a displayed line").clone();
    assert_eq!(line.index, 0);
    assert_eq!(line.variant, 0);
    assert_eq!(line.character, None);
    assert_eq!(line.text, "最初の行です。");
    assert_eq!(line.translation_key(), "bishop:bsxx.dat#msg:0");
    assert_eq!(line.pc as usize, first);
    let drawn: Vec<(u32, String)> = host.commands[before..]
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { id, node } => match &node.visual {
                Visual::Text(run) => Some((*id, run.text.clone())),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        drawn,
        vec![(MESSAGE_VISUAL_ID, "最初の行です。".to_string())],
        "the pool line reaches the shared text surface"
    );
    assert!(
        host.commands[before..].iter().all(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => run.font == TEXT_FACE,
                Visual::Sprite(_) => true,
            },
            _ => true,
        }),
        "the message line names the host face"
    );
    assert_eq!(
        host.commands[before..]
            .iter()
            .filter_map(|command| match command {
                Command::PutVisual { node, .. } => match &node.visual {
                    Visual::Text(run) => Some(run.layout_profile.as_str()),
                    Visual::Sprite(_) => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![SIMPLE_TEXT_LAYOUT]
    );

    // No input: the same line holds and the pc does not move.
    let pc = machine.pc();
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("a held line is a frame wait"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(machine.pc(), pc);
    assert!(machine.message_wait());

    // Confirm advances to the speaker-bearing second line.
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            100,
        )
        .expect("the confirm advances the line");
    let line = machine.message().expect("the second line").clone();
    assert_eq!(line.index, 1);
    assert_eq!(line.variant, 1);
    assert_eq!(line.character, Some(1));
    assert_eq!(line.character_name.as_deref(), Some("ナナコ"));
    assert_eq!(line.translation_key(), "bishop:bsxx.dat#msg:1");

    // A direction advances too; the next instructions are the timer form
    // (which advances #time to 2 under the execution policy) and the
    // no-sample-site 0x39 control byte, which keeps the named stop in both
    // policies (0x00 is the reset-to-`boot` form and no longer stops the Game
    // flow; the reset has its own anchor).
    let error = machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            100,
        )
        .expect_err("the 0x39 form keeps the named stop");
    let text = format!("{error:#}");
    assert!(text.contains("opcode 0x39"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(2)),
        "the timer form advanced #time from 1 to 2"
    );
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("timer advance")),
        "{:?}",
        machine.execution_notes()
    );
    assert!(!machine.halted(), "a named refusal does not halt silently");
}

/// Anchor: the Game scene's first line reaches the shared text surface.
///
/// 开始 enters `prologue` unchanged; the prologue path stops at `main`'s `0x1b`
/// and becomes `Blocked`; confirming that stop starts the declared game text at
/// the program's first `0x1d` site and draws the message-pool line through the
/// shared text surface, with confirm/direction/cancel advancing the line.
#[test]
fn bishop_game_scene_first_line_reaches_shared_text() {
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let prologue = code.len();
    code.extend(marker(2));
    for label in [3u32, 4] {
        code.push(0x09);
        code.extend(label.to_le_bytes());
    }
    code.push(0x03);
    code.extend(5u32.to_le_bytes());
    let init_variable = code.len();
    code.extend(marker(3));
    code.extend(mov18(3, 0, 0, 0));
    code.push(0x0A);
    let init_position = code.len();
    code.extend(marker(4));
    code.extend(mov18(3, 1, 0, 1));
    code.push(0x0A);
    let main = code.len();
    code.extend(marker(5));
    // 02.10.9: #time = 1 is written, the timer form advances it to 2, and the
    // no-site control byte 0x39 keeps its named stop (the Blocked leg; 0x00 is
    // the reset-to-`boot` form).
    code.extend(mov18(3, 1, 0, 1));
    code.extend(unary12(0x1B, 3, 1, 1));
    code.push(0x39);
    let scene = code.len();
    code.extend(marker(6));
    let first = code.len();
    code.extend(message_line(0));
    code.extend(message_line_with_speaker(1, 1));
    code.extend(unary12(0x1B, 3, 1, 1));
    code.push(0x39);
    code[0x06..0x0a].copy_from_slice(&1u32.to_le_bytes());
    let labels = [
        ("boot", 0x00),
        ("title", title as u32),
        ("prologue", prologue as u32),
        ("init_variable", init_variable as u32),
        ("init_position", init_position as u32),
        ("main", main as u32),
        ("L00_001_replay_begin", scene as u32),
    ];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &["#day", "#time"],
        &["？？？", "ナナコ"],
        &["最初の行です。", "二番目の行です。"],
    );

    let mut host = FixtureHost::new(&[
        (BOOT_ARCHIVE, build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())])),
        (SCRIPT_PACK, pack),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ]);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");

    // Boot, the title handoff and the menu frame.
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot body reaches the title handoff");
    vm.step(&mut host, InputFrame::default(), 100)
        .expect("the title menu draws");
    assert_eq!(vm.scenes().scene(), &Scene::Title);

    // 开始 → Game; the 02.10.9 policy runs the prologue path, advances #time
    // through the 0x1b timer form, and stops on the no-site control byte 0x39.
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the game");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    // Correction (measured): the title confirm resumes the pc at the title handoff's
    // recorded continuation (the `prologue` marker) and does not execute it,
    // so the label word `CScript+0x1B0` still holds the last `0x38` marker
    // that ran, `title` (id 1). The earlier `enter("prologue")` seam set id 2
    // before any instruction ran; the native marker handler 0x44AA76 writes
    // the word only when the marker executes, and the `0x0A` return
    // 0x44A14F → 0x44B230 restores it from the call frame.
    assert_eq!(
        vm.machine().pc(),
        prologue,
        "the continuation is the prologue marker"
    );
    assert_eq!(
        vm.machine().current_label(),
        Some(1),
        "title is still the last marker that ran; the prologue marker is next"
    );
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the prologue path runs to its named stop");
    assert_eq!(
        vm.machine().current_label(),
        Some(5),
        "the prologue's calls returned to it and the goto then ran main's marker"
    );
    assert!(
        matches!(vm.scenes().scene(), Scene::Blocked { message } if message.contains("opcode 0x39")),
        "{:?}",
        vm.scenes().scene()
    );
    assert_eq!(
        vm.machine().script_variable(1),
        Some(ScriptValue::Integer(2)),
        "the main-line timer form advanced #time to 2"
    );
    assert!(!vm.machine().text_started());

    // The confirm that starts the game text; the same tick draws the first line.
    let before = host.commands.len();
    assert_eq!(
        vm.step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            100_000
        )
        .expect("confirming the stop starts the declared game text"),
        VmYield::WaitUntil(host.now + 16)
    );
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert!(vm.machine().text_started());
    assert_eq!(vm.machine().message().map(|line| line.index), Some(0));
    assert_eq!(
        vm.machine().message().map(|line| line.pc as usize),
        Some(first),
        "the declared start is the program's first 0x1d site"
    );
    let drawn: Vec<String> = host.commands[before..]
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { id, node } if *id == MESSAGE_VISUAL_ID => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        drawn,
        vec!["最初の行です。".to_string()],
        "the game scene's first line is the message-pool text"
    );

    // Directions advance the line inside the Game scene.
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::RIGHT,
            ..Default::default()
        },
        100,
    )
    .expect("a direction advances the line");
    assert_eq!(
        vm.machine().message().map(|line| line.translation_key()),
        Some("bishop:bsxx.dat#msg:1".to_string())
    );

    // Cancel advances as well; the program's next instruction is the timer
    // form (it advances #time), then the no-site 0x39 returns the scene to the
    // visible Blocked state instead of dying.
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            ..Default::default()
        },
        100,
    )
    .expect("a cancel advances the line");
    assert!(
        matches!(vm.scenes().scene(), Scene::Blocked { .. }),
        "{:?}",
        vm.scenes().scene()
    );
    assert_eq!(
        vm.machine().script_variable(1),
        Some(ScriptValue::Integer(3)),
        "the scene-tail timer form advanced #time to 3"
    );
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&vm.diagnostics()).expect("diagnostics are JSON");
    assert_eq!(diagnostics["text_started"], true);
    assert_eq!(diagnostics["game_execution"], true);
    assert!(
        diagnostics["game_execution_notes"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row.as_str().is_some_and(|text| text.contains("timer advance")))),
        "the timer definition is kept in diagnostics"
    );
    assert_eq!(diagnostics["message"]["index"], 1);
    assert_eq!(diagnostics["message"]["key"], "bishop:bsxx.dat#msg:1");
    assert!(
        diagnostics["message"]["pc"].as_u64().is_some(),
        "the line records the 0x1d site"
    );
    // The session stays alive after the Blocked return.
    assert_eq!(
        vm.step(&mut host, InputFrame::default(), 100)
            .expect("a blocked tick stays alive"),
        VmYield::WaitUntil(host.now + 16)
    );
}

/// The negative anchor of the message path: a `0x1d` naming an index outside
/// the container's message pool fails by name with the index and the pool size,
/// never with a blank line.
#[test]
fn bishop_message_outside_pool_fails_by_name() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    code.extend(message_line(5));
    let labels = [("boot", 0x00), ("scene", scene as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &[],
        &["#day"],
        &[],
        &["唯一の行です。"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_declared_game_text()
        .expect("the declared game text starts");
    let error = machine
        .step(&mut host, InputFrame::default(), 100)
        .expect_err("message 5 is outside the one-entry pool");
    let text = format!("{error:#}");
    assert!(
        text.contains("message 5 is outside the 1-entry message table"),
        "{text}"
    );
    assert!(text.contains("bishop:bsxx.dat#msg:5"), "{text}");
    assert!(text.contains("game scene"), "{text}");
}

/// Positive regression: `0x1D` variant `>= 1` resolves its speaker index via
/// descriptor 10/11 (`program.speaker(id)`) rather than descriptor 2/3
/// (`program.name(id)`), so distinct tables never collide on `"black"` /
/// `"warning"` instead of `"？？？"` / `"日本史教師"`.
#[test]
fn bishop_speaker_name_resolves_from_descriptor_10_11() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    code.extend(message_line_with_speaker(0, 0));
    code.extend(message_line_with_speaker(1, 1));
    let labels = [("boot", 0x00), ("scene", scene as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["black", "warning", "title"],
        &[],
        &["？？？", "日本史教師"],
        &["台詞一", "台詞二"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_declared_game_text()
        .expect("the declared game text starts");

    let speaker_visual_text = |commands: &[Command]| -> String {
        commands
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::PutVisual { id, node } if *id == SPEAKER_VISUAL_ID => match &node.visual {
                    Visual::Text(run) => Some(run.text.clone()),
                    Visual::Sprite(_) => None,
                },
                _ => None,
            })
            .expect("the speaker visual layer is submitted")
    };

    // Speaker 0 resolves to descriptor 10/11[0] = "？？？", not descriptor 2/3[0] = "black".
    let before = host.commands.len();
    machine
        .step(&mut host, InputFrame::default(), 100)
        .expect("the first speaker line displays");
    let line0 = machine.message().expect("first displayed line");
    assert_eq!(line0.character, Some(0));
    assert_eq!(line0.character_name.as_deref(), Some("？？？"));
    assert_eq!(speaker_visual_text(&host.commands[before..]), "？？？");

    // Speaker 1 resolves to descriptor 10/11[1] = "日本史教師", not descriptor 2/3[1] = "warning".
    let before = host.commands.len();
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            100,
        )
        .expect("confirming advances to the second speaker line");
    let line1 = machine.message().expect("second displayed line");
    assert_eq!(line1.character, Some(1));
    assert_eq!(line1.character_name.as_deref(), Some("日本史教師"));
    assert_eq!(speaker_visual_text(&host.commands[before..]), "日本史教師");
}

/// Negative regression: a `0x1D` speaker index that is in bounds of descriptor
/// 2/3 (3 entries) but outside descriptor 10/11 (2 entries) must fail by name
/// citing `game scene` and `descriptor 10/11`.
#[test]
fn bishop_speaker_outside_descriptor_10_11_fails_by_name() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    code.extend(message_line_with_speaker(0, 2));
    let labels = [("boot", 0x00), ("scene", scene as u32)];
    let pack = build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["black", "warning", "title"],
        &[],
        &["？？？", "日本史教師"],
        &["唯一の台詞"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_declared_game_text()
        .expect("the declared game text starts");
    let error = machine
        .step(&mut host, InputFrame::default(), 100)
        .expect_err("speaker 2 is outside the two-entry descriptor 10/11 table");
    let text = format!("{error:#}");
    assert!(
        text.contains("0x1d speaker name 2 is outside the 2-entry descriptor 10/11 table"),
        "{text}"
    );
    assert!(text.contains("descriptor 10/11"), "{text}");
    assert!(text.contains("game scene"), "{text}");
}

// ---- 02.10.9: the Game-scene execution rewrite --

/// One 18-byte comparison form with the runtime operand layout
/// (`bsx-runtime-opcodes.tsv`): destTemp 0 at +2, first operand kind 0x103
/// at +6 with the variable id at +8, second operand kind 0x100 at +0xC with
/// the literal at +0xE (design §02.10.9.6).
fn compare18(op: u8, variable: u32, value: i32) -> Vec<u8> {
    let mut bytes = mov18(3, variable, 0, value as u32);
    bytes[0] = op;
    bytes
}

/// One 18-byte operator in the runtime layout (`bsx-runtime-opcodes.tsv`):
/// opcode at +0, `u32 destTemp` at +2, first operand `u16 kind`/`u32 value` at
/// +6/+8, second at +0xC/+0xE (design §02.10.9.6).
fn binary18(op: u8, dest_temp: u32, kind1: u16, v1: u32, kind2: u16, v2: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; 18];
    bytes[0] = op;
    bytes[2..6].copy_from_slice(&dest_temp.to_le_bytes());
    bytes[6..8].copy_from_slice(&kind1.to_le_bytes());
    bytes[8..12].copy_from_slice(&v1.to_le_bytes());
    bytes[12..14].copy_from_slice(&kind2.to_le_bytes());
    bytes[14..18].copy_from_slice(&v2.to_le_bytes());
    bytes
}

/// The 02.10.9 execution-table fixture: `main` advances `#time`, branches to
/// `morning` on the first tick, `morning` calls a two-line scene, and the
/// scene returns into the loop (so the timer runs repeatedly).
fn execution_arc_program() -> Vec<u8> {
    let mut code = marker(0);
    code.extend([0x03, 0, 0, 0, 0]);
    let prologue = code.len();
    code.extend(marker(1));
    code.extend(mov18(3, 0, 0, 1)); // #day = 1
    code.extend(mov18(3, 1, 0, 0)); // #time = 0
    let prologue_goto = code.len();
    code.extend([0x03, 0, 0, 0, 0]);
    let main = code.len();
    code.extend(marker(2));
    code.extend(unary12(0x1B, 3, 1, 1)); // #time += 1 (declared)
    code.extend(compare18(0x11, 1, 1)); // #time == 1 (declared)
    let morning_jump = code.len();
    code.extend([0x06, 0, 0, 0, 0]);
    code.push(0x09);
    code.extend(3u32.to_le_bytes()); // call morning
    let loop_at = code.len();
    code.push(0x03);
    code.extend(2u32.to_le_bytes()); // goto main
    let morning = code.len();
    code.extend(marker(3));
    code.extend(compare18(0x11, 0, 1)); // #day == 1 (declared)
    let morning_skip = code.len();
    code.extend([0x06, 0, 0, 0, 0]);
    code.push(0x09);
    code.extend(4u32.to_le_bytes()); // call scene
    let morning_return = code.len();
    code.push(0x0A);
    let scene = code.len();
    code.extend(marker(4));
    code.extend(message_line(0));
    code.extend(message_line_with_speaker(1, 1));
    code.push(0x0A);
    // Patch the operand bytes of the four 5-byte forms. The decoder's edge
    // rule splits them: `0x03`/`0x09` name label ids, the `0x05`/`0x06`
    // conditional jumps name code-block offsets (design §02.10.6).
    code[6..10].copy_from_slice(&1u32.to_le_bytes()); // goto prologue (label 1)
    code[prologue_goto + 1..prologue_goto + 5].copy_from_slice(&2u32.to_le_bytes()); // goto main (label 2)
    code[morning_jump + 1..morning_jump + 5].copy_from_slice(&(loop_at as u32).to_le_bytes());
    code[morning_skip + 1..morning_skip + 5].copy_from_slice(&(morning_return as u32).to_le_bytes());
    let labels = [
        ("boot", 0x00),
        ("prologue", prologue as u32),
        ("main", main as u32),
        ("morning", morning as u32),
        ("scene", scene as u32),
    ];
    build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &["#day", "#time"],
        &["？？？", "ナナコ"],
        &["最初の行です。", "二番目の行です。"],
    )
}

/// Anchor (α⁺, 02.10.9): the Game-scene execution policy advances `main`'s
/// `0x1B` timer, the declared comparisons select `morning`, the scene's two
/// pool lines reach the shared text surface, and the flow returns into the
/// loop and advances the timer again. Every definition records one note per
/// site.
#[test]
fn bishop_game_execution_advances_the_main_loop() {
    let pack = execution_arc_program();
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("prologue").expect("prologue resolves by name");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert!(machine.game_execution());

    let mut messages: Vec<(u32, String)> = Vec::new();
    let mut last_pc = None;
    for _ in 0..400 {
        let input = if machine.message_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        machine
            .step(&mut host, input, 64)
            .expect("the execution policy advances the game flow");
        host.now += 16;
        if let Some(line) = machine.message() {
            if last_pc != Some(line.pc) {
                last_pc = Some(line.pc);
                messages.push((line.index, line.text.clone()));
            }
        }
        if machine
            .script_variable(1)
            .is_some_and(|value| matches!(value, ScriptValue::Integer(n) if n >= 3))
        {
            break;
        }
    }

    assert_eq!(
        messages,
        vec![
            (0, "最初の行です。".to_string()),
            (1, "二番目の行です。".to_string()),
        ],
        "the scene's pool lines reached the shared text surface"
    );
    // The step budget runs several loop turns, so the tick count is whatever
    // the budget allowed: the claim is that the timer kept advancing after the
    // scene returned, not a fixed count.
    assert!(
        matches!(
            machine.script_variable(1),
            Some(ScriptValue::Integer(tick)) if tick >= 3
        ),
        "the 0x1B timer advanced #time 0 -> 1 (morning) and kept ticking after the scene: {:?}",
        machine.script_variable(1)
    );
    let notes = machine.execution_notes();
    // Both declared comparison sites ran: `main`'s `#time == 1` and
    // `morning`'s `#day == 1` (one note per site).
    assert_eq!(
        notes
            .iter()
            .filter(|note| note.contains("comparison 0x11"))
            .count(),
        2,
        "main and morning each ran their declared comparison: {notes:?}"
    );
    assert_eq!(
        notes
            .iter()
            .filter(|note| note.contains("timer advance"))
            .count(),
        1,
        "the timer site records one note although it ran three times: {notes:?}"
    );
    assert!(
        notes.iter().any(|note| note.contains("comparison 0x11")),
        "the comparison table use is recorded: {notes:?}"
    );
    assert!(
        notes.iter().all(|note| note.contains("game execution")),
        "{notes:?}"
    );
}

/// Anchor (α⁺, 02.10.9): the arithmetic operator computes into the runtime
/// temp file (design §02.10.9.6, handler 0x44A166), the `0x12` source kind 5
/// reads the cell back, the compact commands are still recorded no-ops, and
/// the `0x37` non-entry site stops being a refusal inside the policy.
///
/// Refrozen 2026-12-09: the 02.10.9 definition read these forms as recorded
/// no-ops (the `#day`-untouched assertion below was its product). The runtime
/// dump settled `0x13`–`0x19`/`0x3A`–`0x3C` as arithmetic into `temp[dest]`
/// and `0x12` kind 5 as a temp read, so the assertions now pin that chain.
#[test]
fn bishop_game_execution_defines_unread_operators() {
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 1)); // #time = 1
    code.extend(unary12(0x1B, 3, 1, 1)); // step up: 1 -> 2, temp[0] = 2
    code.extend(mov18(3, 0, 0, 9)); // #day = 9
    // 9 % 7 -> temp[1] = 2 (the runtime `idiv` remainder path).
    code.extend(binary18(0x19, 1, 0x0103, 0, 0x0100, 7));
    code.extend(mov18(3, 0, 5, 1)); // #day = temp[1] = 2
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 0, 0));
    code.push(0x26); // compact command: recorded
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 0, 0));
    code.push(0x26); // a second site: its own note
    code.extend(mov18(4, 1, 1, 0)); // stage name[0] for the 0x37
    code.push(0x37); // non-entry 0x37: recorded
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &["black"], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("the operators advance the pc"),
        VmYield::Halted,
        "the fixture ends after the recorded operators"
    );
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(2)),
        "the step form advanced #time"
    );
    assert_eq!(
        machine.script_variable(0),
        Some(ScriptValue::Integer(2)),
        "9 % 7 = 2 reached #day through temp[1] and the kind-5 mov"
    );
    let notes = machine.execution_notes();
    let count = |needle: &str| notes.iter().filter(|note| note.contains(needle)).count();
    assert_eq!(count("timer advance"), 1, "{notes:?}");
    assert_eq!(count("operator 0x19"), 1, "{notes:?}");
    assert_eq!(count("compact command 0x26"), 2, "one note per site: {notes:?}");
    assert_eq!(count("compact command 0x37"), 1, "{notes:?}");
    assert!(
        notes.iter().all(|note| note.contains("game execution")),
        "{notes:?}"
    );
}

/// Anchor (α⁺, 02.10.9): the six comparison forms follow the runtime
/// directions (design §02.10.9.6: opcode table 0x44AC98 dispatches
/// `setg`/`setl`/`setge`/`setle`/`setne`/`sete`), not the 02.10.9 declared
/// table.
///
/// `#time` = 5 is compared with 4, 5 and 6 under every form; the three
/// outcomes identify each direction (`0x0C` `>` 1/0/0, `0x0D` `<` 0/0/1,
/// `0x0E` `>=` 1/1/0, `0x0F` `<=` 0/1/1, `0x10` `!=` 1/0/1, `0x11` `==`
/// 0/1/0), a matrix the 02.10.9 table (`0x0C` ≥, `0x0D` >, `0x0E` ≤, no
/// `0x0F`) cannot produce.
#[test]
fn bishop_game_execution_comparisons_follow_the_runtime_directions() {
    let ops = [0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11];
    let literals = [4i32, 5, 6];
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 5)); // #time = 5
    // Each comparison writes temp[0]; a kind-5 mov copies it into the next
    // script variable.
    let mut slot = 2u32;
    for op in ops {
        for literal in literals {
            code.extend(compare18(op, 1, literal));
            code.extend(mov18(3, slot, 5, 0));
            slot += 1;
        }
    }
    let expected = [
        [1, 0, 0], // 0x0C >
        [0, 0, 1], // 0x0D <
        [1, 1, 0], // 0x0E >=
        [0, 1, 1], // 0x0F <=
        [1, 0, 1], // 0x10 !=
        [0, 1, 0], // 0x11 ==
    ];
    let mut variables: Vec<String> = vec!["#day".to_string(), "#time".to_string()];
    variables.extend((0..18).map(|index| format!("#c{index:02}")));
    let names: Vec<&str> = variables.iter().map(String::as_str).collect();
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &names);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("the comparison matrix executes"),
        VmYield::Halted
    );
    for (op_index, op) in ops.iter().enumerate() {
        for (literal_index, literal) in literals.iter().enumerate() {
            let slot = 2 + op_index * 3 + literal_index;
            assert_eq!(
                machine.script_variable(slot as u32),
                Some(ScriptValue::Integer(expected[op_index][literal_index])),
                "0x{op:02x} against {literal} (`#time` = 5)"
            );
        }
    }
    let notes = machine.execution_notes();
    for op in ops {
        assert!(
            notes
                .iter()
                .any(|note| note.contains(&format!("comparison 0x{op:02x}"))),
            "{notes:?}"
        );
    }
}

/// Anchor (α⁺, 02.10.9): `0x1B` steps its script variable up and `0x1C` steps
/// it down, with 32-bit wrapping and the new value mirrored into
/// `temp[destTemp]` (handler 0x44A513, `cmp byte [edi], 0x1b` at 0x44A559;
/// design §02.10.9.6). The 02.10.9 definition executed only `0x1B` and
/// refused `0x1C`.
#[test]
fn bishop_game_execution_steps_up_and_down() {
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 5)); // #time = 5
    code.extend(unary12(0x1B, 3, 1, 1)); // 5 -> 6, temp[0] = 6
    code.extend(mov18(3, 0, 5, 0)); // #day = temp[0] = 6
    code.extend(unary12(0x1C, 3, 1, 1)); // 6 -> 5, temp[0] = 5
    code.extend(mov18(3, 2, 5, 0)); // #down = temp[0] = 5
    // 32-bit wrapping: i32::MAX + 1 is i32::MIN in the native handler.
    code.extend(mov18(3, 1, 0, 0x7FFF_FFFF));
    code.extend(unary12(0x1B, 3, 1, 1));
    code.extend(mov18(3, 3, 5, 0)); // #wrap = temp[0]
    let variables = ["#day", "#time", "#down", "#wrap"];
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &variables);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("the step forms execute"),
        VmYield::Halted
    );
    assert_eq!(
        machine.script_variable(0),
        Some(ScriptValue::Integer(6)),
        "the step-up form mirrored 5 -> 6 into temp[0]"
    );
    assert_eq!(
        machine.script_variable(2),
        Some(ScriptValue::Integer(5)),
        "the step-down form ran 6 -> 5"
    );
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(i32::MIN)),
        "#time wrapped from i32::MAX"
    );
    assert_eq!(
        machine.script_variable(3),
        Some(ScriptValue::Integer(i32::MIN)),
        "the wrap reached temp[0] too"
    );
    let notes = machine.execution_notes();
    assert!(
        notes
            .iter()
            .any(|note| note.contains("timer advance: script variable 1 `#time` 5 -> 6")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains("timer step down: script variable 1 `#time` 6 -> 5")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|note| note
            .contains("timer advance: script variable 1 `#time` 2147483647 -> -2147483648")),
        "{notes:?}"
    );
}

/// Anchor (α⁺, 02.10.9): the arithmetic/logic family computes into the temp
/// file (shared handler 0x44A166, opcode table 0x44AC98, design §02.10.9.6),
/// where the 02.10.9 definition recorded these forms as recorded no-ops. The
/// operands cover all three runtime kinds the corpus carries (0x100 integer,
/// 0x103 script variable, 0x105 temp), the destination slot, the `cl & 31`
/// shift count and the sign rules of native `idiv`.
#[test]
fn bishop_game_execution_arithmetic_writes_the_temp_file() {
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 261)); // #time = 0x105
    // temp[1] = 41 + 1 through the temp destination slot ...
    code.extend(binary18(0x15, 0, 0x0100, 41, 0x0100, 1));
    // ... then temp[1] = temp[0] + 8: the kind-0x105 operand.
    code.extend(binary18(0x15, 1, 0x0105, 0, 0x0100, 8));
    code.extend(mov18(3, 2, 5, 1)); // #temp_operand = temp[1] = 50
    let ops = [0x13u8, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x3A, 0x3B, 0x3C];
    for (index, op) in ops.iter().enumerate() {
        // #time (kind 0x103) <op> 7 (kind 0x100) -> temp[0].
        code.extend(binary18(*op, 0, 0x0103, 1, 0x0100, 7));
        code.extend(mov18(3, 3 + index as u32, 5, 0));
    }
    // Shift counts are the low five bits (shl/sar esi, cl): 33 -> 1.
    code.extend(binary18(0x3B, 0, 0x0100, 1, 0x0100, 33));
    code.extend(mov18(3, 13, 5, 0)); // #shl33 = 2
    code.extend(binary18(0x3C, 0, 0x0100, 16, 0x0100, 33));
    code.extend(mov18(3, 14, 5, 0)); // #sar33 = 8
    // idiv truncates toward zero and the remainder keeps the dividend's sign.
    code.extend(binary18(0x18, 0, 0x0100, (-7i32) as u32, 0x0100, 2));
    code.extend(mov18(3, 15, 5, 0)); // #quot = -3
    code.extend(binary18(0x19, 0, 0x0100, (-7i32) as u32, 0x0100, 2));
    code.extend(mov18(3, 16, 5, 0)); // #rem = -1
    let variables = [
        "#day",
        "#time",
        "#temp_operand",
        "#or",
        "#and",
        "#add",
        "#sub",
        "#mul",
        "#div",
        "#mod",
        "#xor",
        "#shl",
        "#sar",
        "#shl33",
        "#sar33",
        "#quot",
        "#rem",
    ];
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &variables);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("the arithmetic family executes"),
        VmYield::Halted
    );
    assert_eq!(
        machine.script_variable(2),
        Some(ScriptValue::Integer(50)),
        "the kind-0x105 operand and the temp[1] destination"
    );
    // 261 against 7 through the runtime opcode table.
    let expected = [
        (3u32, 263, "0x13 or"),
        (4, 5, "0x14 and"),
        (5, 268, "0x15 add"),
        (6, 254, "0x16 sub"),
        (7, 1827, "0x17 imul"),
        (8, 37, "0x18 idiv quotient"),
        (9, 2, "0x19 idiv remainder"),
        (10, 258, "0x3a xor"),
        (11, 33408, "0x3b shl"),
        (12, 2, "0x3c sar"),
        (13, 2, "0x3b shl with count 33"),
        (14, 8, "0x3c sar with count 33"),
        (15, -3, "0x18 truncates -7 / 2 toward zero"),
        (16, -1, "0x19 keeps the dividend's sign"),
    ];
    for (slot, value, form) in expected {
        assert_eq!(
            machine.script_variable(slot),
            Some(ScriptValue::Integer(value)),
            "{form}"
        );
    }
    let notes = machine.execution_notes();
    assert!(
        notes.iter().any(|note| note.contains("operator 0x13 or")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains("operator 0x19 idiv remainder")),
        "{notes:?}"
    );
}

/// Anchor (α⁺, 02.10.9): the 12-byte value forms `0x1A` (negate, handler
/// 0x44A451) and `0x3D` (complement, 0x44A5BE) compute into the temp file
/// over the script-variable and temp operand kinds (design §02.10.9.6). The
/// 02.10.9 definition refused both.
#[test]
fn bishop_game_execution_unary_value_forms() {
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 5)); // #time = 5
    code.extend(unary12(0x1A, 3, 1, 1)); // temp[0] = -5
    code.extend(mov18(3, 0, 5, 0)); // #neg = -5
    code.extend(unary12(0x3D, 3, 1, 1)); // temp[0] = ~5 = -6
    code.extend(mov18(3, 2, 5, 0)); // #not = -6
    code.extend(unary12(0x1A, 5, 1, 0)); // temp[0] = -temp[0] = 6
    code.extend(mov18(3, 3, 5, 0)); // #neg2 = 6
    code.extend(unary12(0x3D, 5, 1, 0)); // temp[0] = ~6 = -7
    code.extend(mov18(3, 4, 5, 0)); // #not2 = -7
    let variables = ["#neg", "#time", "#not", "#neg2", "#not2"];
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &variables);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100)
            .expect("the unary value forms execute"),
        VmYield::Halted
    );
    for (slot, value) in [(0u32, -5), (2, -6), (3, 6), (4, -7)] {
        assert_eq!(
            machine.script_variable(slot),
            Some(ScriptValue::Integer(value)),
            "temp read-back after the value form at slot {slot}"
        );
    }
    let notes = machine.execution_notes();
    assert!(
        notes.iter().any(|note| note.contains("operator 0x1a neg")),
        "{notes:?}"
    );
    assert!(
        notes.iter().any(|note| note.contains("operator 0x3d not")),
        "{notes:?}"
    );
}

/// Anchor (α⁻, 02.10.9): the two `idiv` traps raise #DE in the native
/// handler (`cdq; idiv ecx` at 0x44A33B/0x44A33C), which has no script value
/// — a zero divisor and `i32::MIN / -1` fail by name (design §02.10.9.6),
/// never a fabricated value.
#[test]
fn bishop_game_execution_division_edges_fail_by_name() {
    // Zero divisor on the quotient form.
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 6)); // #time = 6
    code.extend(binary18(0x18, 0, 0x0103, 1, 0x0100, 0));
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("a zero divisor is refused"),
    );
    assert!(text.contains("operator 0x18 divides 6 by zero"), "{text}");
    assert!(text.contains("#DE"), "{text}");
    assert!(text.contains("game execution"), "{text}");

    // i32::MIN / -1 overflows the quotient form.
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 0x8000_0000)); // #time = i32::MIN
    code.extend(binary18(0x18, 0, 0x0103, 1, 0x0100, 0xFFFF_FFFF));
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("the overflowing quotient is refused"),
    );
    assert!(text.contains("operator 0x18 overflows 32-bit `idiv`"), "{text}");
    assert!(text.contains("game execution"), "{text}");

    // The remainder form has the same #DE trap.
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 0x8000_0000));
    code.extend(binary18(0x19, 0, 0x0103, 1, 0x0100, 0xFFFF_FFFF));
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("the overflowing remainder is refused"),
    );
    assert!(text.contains("operator 0x19 overflows 32-bit `idiv`"), "{text}");
    assert!(text.contains("game execution"), "{text}");
}


/// Anchor (α⁻, 02.10.9): the executed table is a closed set. The `0x39` stub
/// host command, a conditional jump over an unwritten `temp[0]`, a `0x33`
/// site whose staged argument movs are absent and — with the policy off — the
/// `0x1B` itself stay named refusals;
/// the forms the 02.10.9 definition refused (`0x1C` step-down) execute now
/// that the runtime table carries them.
///
/// Refrozen 2026-12-09: the 02.10.9 definition refused `0x1A`/`0x1C`/`0x3D`
/// and read a jump as a missing "pending comparison condition". The runtime
/// dump settled `0x1C` as the step-down twin of `0x1B` (handler 0x44A513) and
/// the jump as a read of `temp[0]` (0x44A10C/0x44A11A), so the refusal set
/// shrank to the forms the runtime table does not cover, and the jump's
/// refusal now names the unwritten cell.
///
/// Refrozen 2026-12-10 (02.12): `0x00` left the refusal set. Its handler is
/// decoded (0x44A7CB → 0x449F80 re-initialisation → host command 0 / 0x40E4E3
/// scene callback), so the first case now pins a form that is still outside
/// the table in both policies — the `0x39` stub host command.
#[test]
fn bishop_game_execution_unknown_operator_fails_by_name() {
    // The 0x39 stub host command is outside the executed table inside the
    // policy too (it has no sample site, so the rewrite keeps the refusal).
    let mut code = marker(0);
    code.push(0x39);
    let pack = build_program(b"3.3", &code, &[("boot", 0)]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("0x39 stays refused"),
    );
    assert!(text.contains("opcode 0x39"), "{text}");
    assert!(text.contains("stub host command"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    // A conditional jump reads temp[0]; with no executed writer the cell is
    // unset, and the rewrite refuses it instead of reading zero.
    let mut code = marker(0);
    code.extend(operand(0x06, 0));
    let pack = build_program(b"3.3", &code, &[("boot", 0)]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("a jump over an unwritten temp[0] is refused"),
    );
    assert!(text.contains("false jump 0x06 reads temp[0]"), "{text}");
    assert!(text.contains("game execution"), "{text}");

    // 0x1C was the 02.10.9 definition's refusal; the runtime step-down
    // handler makes it execute now.
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 5)); // #time = 5
    code.extend(unary12(0x1C, 3, 1, 1)); // #time 5 -> 4, temp[0] = 4
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 10)
        .expect("the runtime 0x1c step-down executes");
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(4)),
        "the step-down form ran where the 02.10.9 definition refused"
    );
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("timer step down: script variable 1 `#time` 5 -> 4")),
        "{:?}",
        machine.execution_notes()
    );

    // A 0x33 site without the staged argument movs the measured form carries
    // is refused by the handler's own precondition instead of executing.
    let mut code = marker(0);
    code.push(0x33);
    code.extend([0u8; 12]);
    let pack = build_program(b"3.3", &code, &[("boot", 0)]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("the zero-operand 0x33 site is refused"),
    );
    assert!(text.contains("0x33 reads argument register 1"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");

    // Without the policy the 0x1B keeps the 02.10c named stop: the table is a
    // Game-scene boundary, not a global VM change.
    let mut code = marker(0);
    code.extend(unary12(0x1B, 3, 1, 1));
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    let text = error_text(
        &machine
            .step(&mut host, InputFrame::default(), 10)
            .expect_err("the strict VM keeps the 0x1b refusal"),
    );
    assert!(text.contains("opcode 0x1b"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    assert!(!machine.game_execution());
}

/// Anchor (α⁺, 02.10.9): the true jump `0x05` branches on the `temp[0]` the
/// comparison wrote, and the cell is not consumed — the following step form
/// rewrites `temp[0]`, and the next `0x06` reads the rewritten cell and falls
/// through instead of being refused.
///
/// Refrozen 2026-12-09: the 02.10.9 definition had the comparison leave a
/// one-shot `condition` that `0x05`/`0x06` consumed and every other form
/// cleared, so a stale jump was refused by name (that refusal was its
/// product). The runtime dump settled the jumps as plain reads of `temp[0]`
/// (0x44A10C/0x44A11A) with no clearing, so the anchor keeps its 02.10.9
/// name and the assertions pin the persistent cell.
#[test]
fn bishop_game_execution_true_jump_consumes_the_condition() {
    let mut code = marker(0);
    code.extend(mov18(3, 1, 0, 1)); // #time = 1
    code.extend(compare18(0x11, 1, 1)); // #time == 1 -> temp[0] = 1
    let true_jump = code.len();
    code.extend([0x05, 0, 0, 0, 0]); // true jump -> taken
    code.push(0x00); // the fall-through the true branch must skip
    let taken = code.len();
    code.extend(unary12(0x1B, 3, 1, 1)); // #time 1 -> 2, temp[0] = 2
    let stale_jump = code.len();
    code.extend([0x06, 0, 0, 0, 0]); // reads temp[0] = 2: not taken
    code[true_jump + 1..true_jump + 5].copy_from_slice(&(taken as u32).to_le_bytes());
    code[stale_jump + 1..stale_jump + 5].copy_from_slice(&(taken as u32).to_le_bytes());
    let pack = build_program_with_tables(b"3.3", &code, &[("boot", 0)], &[], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 10)
            .expect("the 0x05 branches and the 0x06 reads the rewritten cell"),
        VmYield::Halted,
        "the 0x05 branch was taken, and the 0x06 fell through to the end"
    );
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(2)),
        "the true branch reached the step form and skipped the 0x00 fall-through"
    );
    let notes = machine.execution_notes();
    assert!(
        notes.iter().any(|note| note.contains("comparison 0x11")),
        "{notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains("timer advance: script variable 1 `#time` 1 -> 2")),
        "the true branch executed the step form: {notes:?}"
    );
}

/// Anchor (α⁺, refrozen 2026-12-10): the script-variable file starts from
/// the measured engine state — cell 0 (`#day`) `-1`, every other cell `0` —
/// so a variable no executed instruction wrote reads as `0` and the branch
/// over it runs. Evidence: the runtime dump of the 168-dword CScript variable
/// array (0x3F82EA8) reads `-1, 0, 0, …`; the program's own `init_variable`
/// leaves `#idea` untouched and `night` only ever steps it with `0x1B`, so
/// the engine must define the cell before the first read. An unset temp cell
/// keeps its refusal (the dump's temp file is not all-zero, so no initial
/// value is claimed for it).
#[test]
fn bishop_game_execution_variable_file_starts_from_the_measured_state() {
    // boot marker; `#time == 1` (writes temp[0] = 0); false jump over the
    // first `#day` comparison; `0x1b #idea` (0 -> 1); `#day == -1`.
    let mut code = marker(0);
    code.extend(compare18(0x11, 1, 1));
    let jump_at = code.len();
    code.extend([0x06, 0, 0, 0, 0]);
    code.extend(compare18(0x11, 0, -1)); // skipped by the taken branch
    let step_at = code.len();
    code.extend(unary12(0x1B, 3, 1, 2));
    code.extend(compare18(0x11, 0, -1));
    code[jump_at + 1..jump_at + 5].copy_from_slice(&(step_at as u32).to_le_bytes());
    let pack = build_program_with_tables(
        b"3.3",
        &code,
        &[("boot", 0)],
        &[],
        &["#day", "#time", "#idea"],
    );
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");

    // The measured initial file: #day = -1, #time = 0, #idea = 0.
    assert_eq!(machine.script_variable(0), Some(ScriptValue::Integer(-1)));
    assert_eq!(machine.script_variable(1), Some(ScriptValue::Integer(0)));
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(0)));

    machine
        .step(&mut host, InputFrame::default(), 100)
        .expect("the initialized file reaches the operators");
    let notes = machine.execution_notes().join("\n");
    assert!(
        notes.contains("script variable 1 `#time` = 0 == integer 1 -> temp[0] = 0"),
        "{notes}"
    );
    assert!(
        notes.contains("timer advance: script variable 2 `#idea` 0 -> 1"),
        "{notes}"
    );
    assert!(
        notes.contains("script variable 0 `#day` = -1 == integer -1 -> temp[0] = 1"),
        "{notes}"
    );
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(1)));
    assert_eq!(machine.pc(), code.len(), "the whole arm ran to its end");

    // The taken branch skipped the first `#day` comparison: one note only.
    assert_eq!(
        notes
            .lines()
            .filter(|line| line.contains("script variable 0 `#day`"))
            .count(),
        1,
        "{notes}"
    );
}

/// One `0x33` select-option instruction (13 bytes: u32 slot at +1, value at
/// +5, message at +9; the handler's measured record fields).
fn select_option(slot: u32, value: u32, message: u32) -> Vec<u8> {
    let mut bytes = vec![0x33];
    bytes.extend_from_slice(&slot.to_le_bytes());
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes.extend_from_slice(&message.to_le_bytes());
    bytes
}

/// One `0x34` select-end instruction with the measured `-1` operand.
fn select_end() -> Vec<u8> {
    let mut bytes = vec![0x34];
    bytes.extend_from_slice(&u32::MAX.to_le_bytes());
    bytes
}

/// The select fixture: a two-option menu whose post-select comparison
/// (`#select_type == 1`, the variable the container alias table maps API id
/// 1000 to) takes one of two arms. The header alias table carries the entry
/// the retail container carries at file+0xA8: id 1000, kind 0x0103, slot 4.
fn select_program() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(mov18(4, 1, 0, (-2i32) as u32)); // arg1 = -2 (the measured mode)
    code.extend(mov18(4, 2, 0, 1)); // arg2 = 1
    code.extend(select_option(0, 1, 0));
    code.extend(mov18(4, 1, 0, (-2i32) as u32));
    code.extend(mov18(4, 2, 0, 2));
    code.extend(select_option(1, 2, 1));
    code.extend(select_end());
    code.extend(compare18(0x11, 4, 1)); // #select_type == 1
    let jump_at = code.len();
    code.extend([0x06, 0, 0, 0, 0]);
    code.extend(mov18(3, 2, 0, 10)); // #result = 10 (option 1)
    let goto_at = code.len();
    code.extend([0x04, 0, 0, 0, 0]);
    let second = code.len() as u32;
    code.extend(mov18(3, 2, 0, 20)); // #result = 20 (option 2)
    let done = code.len() as u32;
    code.extend(marker(1)); // the shared arm tail; the jump lands on it
    code[jump_at + 1..jump_at + 5].copy_from_slice(&second.to_le_bytes());
    code[goto_at + 1..goto_at + 5].copy_from_slice(&done.to_le_bytes());
    let mut pack = build_program_with_messages(
        b"3.3",
        &code,
        &[("boot", 0), ("done", done as u32)],
        &[],
        &["#day", "#time", "#result", "#select_value", "#select_type"],
        &[],
        &["option A", "option B"],
    );
    // The header alias table: offset 0xA8 (@0x20), one entry (@0x28).
    pack[0x28..0x2C].copy_from_slice(&1u32.to_le_bytes());
    pack[0xA8..0xAA].copy_from_slice(&1000u16.to_le_bytes());
    pack[0xAA..0xAC].copy_from_slice(&0x0103u16.to_le_bytes());
    pack[0xAC..0xB0].copy_from_slice(&4u32.to_le_bytes());
    pack
}

/// Anchor (α⁺, 2026-12-10): the select family executes. `0x33` registers the
/// two options (slot, value, message text), `0x34` surfaces the menu and
/// waits, and the pick is written into the API variable the container alias
/// table maps id 1000 to (`#select_type`, slot 4) — so the caller's own
/// `#select_type == 1` comparison selects its arm. The write-back is the
/// engine's path (0x44B2F0 matches the record by value and stores the record
/// value at 0x44B41D; the sample alias table resolves 1000 → 4).
#[test]
fn bishop_game_execution_select_menu_branches() {
    let pack = select_program();
    let (mut machine, mut host) = machine_with_pack(BOOT, pack.clone());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let yielded = machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the menu registers its options and waits");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    assert!(machine.choice_wait());
    assert_eq!(machine.choice_focus(), 0);
    let choices = machine.choices().to_vec();
    assert_eq!(choices.len(), 2);
    assert_eq!(
        (choices[0].slot, choices[0].value, choices[0].message),
        (0, 1, 0)
    );
    assert_eq!(choices[0].text, "option A");
    assert_eq!(choices[0].translation_key(), "bishop:bsxx.dat#msg:0");
    assert_eq!(
        (choices[1].slot, choices[1].value, choices[1].message),
        (1, 2, 1)
    );
    assert_eq!(choices[1].text, "option B");
    let menu_visuals = host
        .commands
        .iter()
        .filter(|command| {
            matches!(
                command,
                Command::PutVisual { id, .. } if *id == SELECT_VISUAL_ID
            )
        })
        .count();
    assert_eq!(menu_visuals, 1, "the menu published one visual");
    let notes = machine.execution_notes().join("\n");
    assert!(notes.contains("select option: slot 0, value 1, message 0"), "{notes}");
    assert!(notes.contains("select menu: 2 option(s)"), "{notes}");

    // A save cannot be taken with the menu pending (the schema carries no
    // options); the refusal names the reason instead of dropping the menu.
    let text = error_text(&machine.session_state().expect_err("pending menu is not savable"));
    assert!(text.contains("select menu waits"), "{text}");

    // Confirm option 1: #select_type = 1, the == 1 comparison takes its arm.
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            1_000,
        )
        .expect("the pick executes and the arm runs");
    assert!(!machine.choice_wait());
    assert!(machine.choices().is_empty());
    assert_eq!(machine.script_variable(4), Some(ScriptValue::Integer(1)));
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(10)));
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("select: pick value 1 -> script variable 4 `#select_type`")),
        "{:?}",
        machine.execution_notes()
    );
    assert!(
        host.commands
            .iter()
            .any(|command| matches!(command, Command::RemoveVisual { id } if *id == SELECT_VISUAL_ID)),
        "the menu visual is removed after the pick"
    );

    // Focus movement and the other arm: DOWN highlights option 2, confirm
    // writes value 2, the == 1 comparison falls to the false arm.
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the menu waits");
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            1_000,
        )
        .expect("the direction moves the cursor");
    assert_eq!(machine.choice_focus(), 1);
    assert!(machine.choice_wait(), "a direction key keeps the menu");
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            1_000,
        )
        .expect("the second pick executes");
    assert_eq!(machine.script_variable(4), Some(ScriptValue::Integer(2)));
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(20)));
}

/// The other two `0x33` forms: argument 1 = -1 takes the value from argument 2,
/// and 0 or more makes the second operand a label the pick jumps to without
/// writing a variable.
#[test]
fn bishop_select_option_modes_follow_the_engine() {
    let mut code = marker(0);
    code.extend(mov18(4, 1, 0, u32::MAX));
    code.extend(mov18(4, 2, 0, 7));
    code.extend(select_option(0, 1, 0));
    code.extend(mov18(4, 1, 0, 0));
    code.extend(select_option(1, 1, 1));
    code.extend(select_end());
    let after = code.len();
    code.extend(mov18(3, 2, 0, 10));
    code.push(0x00);
    let target = code.len();
    code.extend(marker(1));
    code.extend(mov18(3, 2, 0, 20));
    let mut pack = build_program_with_messages(
        b"3.3",
        &code,
        &[("boot", 0), ("target", target as u32)],
        &[],
        &["#day", "#time", "#result", "#select_value", "#select_type"],
        &[],
        &["value", "jump"],
    );
    pack[0x28..0x2C].copy_from_slice(&1u32.to_le_bytes());
    pack[0xA8..0xAA].copy_from_slice(&1000u16.to_le_bytes());
    pack[0xAA..0xAC].copy_from_slice(&0x0103u16.to_le_bytes());
    pack[0xAC..0xB0].copy_from_slice(&4u32.to_le_bytes());

    let menu = || {
        let (mut machine, mut host) = machine_with_pack(BOOT, pack.clone());
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the boot script runs");
        machine
            .begin_game_execution()
            .expect("the Game-scene execution policy starts after boot");
        machine
            .step(&mut host, InputFrame::default(), 1_000)
            .expect("the menu waits");
        assert!(machine.choice_wait());
        (machine, host)
    };
    let press = |machine: &mut Machine, host: &mut FixtureHost, buttons_pressed, budget| {
        machine
            .step(
                host,
                InputFrame {
                    buttons_pressed,
                    ..Default::default()
                },
                budget,
            )
            .expect("the input is taken")
    };

    let (mut machine, mut host) = menu();
    assert_eq!(machine.choices()[0].value, 7, "argument 2, not the operand");
    assert_eq!(machine.choices()[1].jump, Some(target as u32));
    press(&mut machine, &mut host, buttons::ENTER, 1);
    assert_eq!(machine.script_variable(4), Some(ScriptValue::Integer(7)));
    assert_eq!(machine.pc(), after + 18, "the script goes on after the menu");

    let (mut machine, mut host) = menu();
    press(&mut machine, &mut host, buttons::DOWN, 1_000);
    press(&mut machine, &mut host, buttons::ENTER, 1_000);
    assert_eq!(machine.current_label(), Some(1), "the pick jumped to its label");
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(20)));
    assert_eq!(
        machine.script_variable(4),
        Some(ScriptValue::Integer(0)),
        "a jump writes no selection"
    );
}

/// FNV-1a over the line's UTF-8 bytes: retail dialogue stays out of the
/// repository while the pin keeps the exact content.
fn line_digest(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The select fixture whose program ends on a marker right after the pick, so
/// the declared `#select_value`/`#result` write-back is observable before a
/// story arm overwrites `#result`. The container carries the retail alias
/// entry (`1000 → kinds 0x0103, slot 4`).
fn select_cells_program() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(mov18(4, 1, 0, (-2i32) as u32));
    code.extend(mov18(4, 2, 0, 1));
    code.extend(select_option(0, 1, 0));
    code.extend(mov18(4, 1, 0, (-2i32) as u32));
    code.extend(mov18(4, 2, 0, 2));
    code.extend(select_option(1, 2, 1));
    code.extend(select_end());
    let done = code.len();
    code.extend(marker(1));
    let mut pack = build_program_with_messages(
        b"3.3",
        &code,
        &[("boot", 0), ("done", done as u32)],
        &[],
        &["#day", "#time", "#result", "#select_value", "#select_type"],
        &[],
        &["選択肢A", "選択肢B"],
    );
    pack[0x28..0x2C].copy_from_slice(&1u32.to_le_bytes());
    pack[0xA8..0xAA].copy_from_slice(&1000u16.to_le_bytes());
    pack[0xAA..0xAC].copy_from_slice(&0x0103u16.to_le_bytes());
    pack[0xAC..0xB0].copy_from_slice(&4u32.to_le_bytes());
    pack
}

/// Anchor (07.4): the pick writes the engine's alias cell (`#select_type`,
/// variable 4) and the declared adapter cells `#select_value` (the picked
/// value) and `#result` (the picked row's zero-based index), all in the
/// machine's script-variable store.
#[test]
fn bishop_select_menu_writes_select_value_and_result() {
    let pack = select_cells_program();
    let (mut machine, mut host) = machine_with_pack(BOOT, pack.clone());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the menu waits");
    assert!(machine.choice_wait());
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            1_000,
        )
        .expect("the first pick executes");
    assert_eq!(
        machine.script_variable(3),
        Some(ScriptValue::Integer(1)),
        "#select_value carries the picked value"
    );
    assert_eq!(
        machine.script_variable(2),
        Some(ScriptValue::Integer(0)),
        "#result carries the zero-based picked row"
    );
    assert_eq!(
        machine.script_variable(4),
        Some(ScriptValue::Integer(1)),
        "#select_type keeps the engine alias path"
    );
    let notes = machine.execution_notes().join("\n");
    assert!(
        notes.contains("declared write-back #select_value = 1, #result = 0"),
        "{notes}"
    );

    // The second row: DOWN then confirm writes value 2 and row index 1.
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the menu waits");
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            1_000,
        )
        .expect("the direction moves the cursor");
    machine
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            1_000,
        )
        .expect("the second pick executes");
    assert_eq!(machine.script_variable(3), Some(ScriptValue::Integer(2)));
    assert_eq!(machine.script_variable(2), Some(ScriptValue::Integer(1)));
    assert_eq!(machine.script_variable(4), Some(ScriptValue::Integer(2)));
}

/// Three `0x1d` lines (the middle one with a speaker) followed by a marker:
/// the text/UI fixture for the backlog, the auto/skip toggles and the wheel.
fn text_ui_pack() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(message_line(0));
    code.extend(message_line_with_speaker(1, 0));
    code.extend(message_line(2));
    let done = code.len();
    code.extend(marker(1));
    build_program_with_messages(
        b"3.3",
        &code,
        &[("boot", 0), ("done", done as u32)],
        &[],
        &[],
        &["ナナ"],
        &["一行目", "二行目", "三行目"],
    )
}

fn press(machine: &mut Machine, host: &mut FixtureHost, button: u64) {
    machine
        .step(
            host,
            InputFrame {
                buttons_pressed: button,
                ..Default::default()
            },
            100_000,
        )
        .expect("the UI input tick runs");
}

/// Anchor (07.4): the six-unit text/input consumption path. The message
/// window publishes every line and a separate speaker layer, the backlog opens
/// on TAB/wheel and pages on PAGE_UP/DOWN, auto advances on the owner clock,
/// skip advances on the next tick, and the status layer names the modes.
#[test]
fn bishop_text_ui_consumes_backlog_auto_and_skip() {
    let (mut machine, mut host) = machine_with_pack(BOOT, text_ui_pack());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the first line displays");
    assert!(machine.message_wait());
    assert_eq!(machine.history().len(), 1);
    assert!(host.commands.iter().any(|command| matches!(
        command,
        Command::PutVisual { id, .. } if *id == MESSAGE_VISUAL_ID
    )));
    assert!(
        !host.commands.iter().any(|command| matches!(
            command,
            Command::PutVisual { id, .. } if *id == SPEAKER_VISUAL_ID
        )),
        "a speaker-less line draws no name layer"
    );

    // The second line carries a speaker name on its own layer.
    press(&mut machine, &mut host, buttons::ENTER);
    assert_eq!(machine.history().len(), 2);
    let speaker = host
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::PutVisual { id, node } if *id == SPEAKER_VISUAL_ID => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .expect("the speaker layer is drawn");
    assert_eq!(speaker, "ナナ");

    // TAB opens the backlog page; PAGE_UP and WHEEL_DOWN page it; ESC closes.
    press(&mut machine, &mut host, buttons::TAB);
    assert!(machine.backlog_open());
    let backlog = host
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::PutVisual { id, node } if *id == BACKLOG_VISUAL_ID => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                Visual::Sprite(_) => None,
            },
            _ => None,
        })
        .expect("the backlog page is drawn");
    assert!(backlog.contains("一行目"), "{backlog}");
    assert!(backlog.contains("二行目"), "{backlog}");
    assert!(backlog.contains("ナナ：二行目"), "{backlog}");
    press(&mut machine, &mut host, buttons::PAGE_UP);
    assert!(machine.backlog_open(), "paging keeps the page open");
    press(&mut machine, &mut host, buttons::WHEEL_DOWN);
    assert!(machine.backlog_open());
    let before = host.commands.len();
    press(&mut machine, &mut host, buttons::ESCAPE);
    assert!(!machine.backlog_open());
    assert!(
        host.commands[before..].iter().any(|command| matches!(
            command,
            Command::RemoveVisual { id } if *id == BACKLOG_VISUAL_ID
        )),
        "ESC removes the backlog layer"
    );

    // The third line has no speaker: the previous name is removed.
    press(&mut machine, &mut host, buttons::ENTER);
    assert_eq!(machine.history().len(), 3);
    assert!(
        host.commands.iter().rev().any(|command| matches!(
            command,
            Command::RemoveVisual { id } if *id == SPEAKER_VISUAL_ID
        )),
        "a speaker-less line removes the previous name"
    );

    // KEY_A toggles auto and the status layer names it; the next line advances
    // on the owner clock after AUTO_ADVANCE_MS.
    press(&mut machine, &mut host, buttons::KEY_A);
    assert!(machine.auto_advance());
    assert!(host.commands.iter().rev().any(|command| matches!(
        command,
        Command::PutVisual { id, .. } if *id == AUTO_STATUS_VISUAL_ID
    )));
    host.now += crysirror_bishop::vm::AUTO_ADVANCE_MS + 1;
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("auto advances the waiting line");
    assert!(!machine.message_wait(), "auto advanced past the last line");

    // Skip mode advances on the next tick without waiting for the clock.
    let (mut machine, mut host) = machine_with_pack(BOOT, text_ui_pack());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the first line displays");
    press(&mut machine, &mut host, buttons::CTRL);
    assert!(machine.skip_mode());
    assert_eq!(
        machine.history().len(),
        2,
        "the skip toggle advances the waiting line on the same tick"
    );
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("skip advances the waiting line");
    assert_eq!(machine.history().len(), 3, "skip displayed the next line");

    // A wheel-up with a history opens the backlog without a key press.
    let (mut machine, mut host) = machine_with_pack(BOOT, text_ui_pack());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the first line displays");
    press(&mut machine, &mut host, buttons::WHEEL_UP);
    assert!(machine.backlog_open(), "wheel-up opens the backlog");
}

/// Read-only retail evidence for the 02.10.9 arc: `BISHOP_CENSUS_GAME` names
/// the installed copy, the real `boot.lua` chain reaches the title handoff,
/// and starting at `prologue` under the execution policy crosses `main` →
/// `morning` → `L07_001`'s seven pool lines → the next story segment
/// `L02_000`'s first line, then reports the farthest stop. The game root is
/// never written.
#[test]
fn bishop_retail_game_flow_crosses_a_scene() {
    let Some(root) = std::env::var_os("BISHOP_CENSUS_GAME") else {
        eprintln!(
            "skip bishop_retail_game_flow_crosses_a_scene: BISHOP_CENSUS_GAME is unset (read-only retail run)"
        );
        return;
    };
    let game = std::path::PathBuf::from(&root);
    let boot = std::fs::read(game.join(BOOT_ARCHIVE)).expect("the retail boot volume reads");
    let pack = std::fs::read(game.join(SCRIPT_PACK)).expect("the retail script pack reads");
    let mut host = FixtureHost::new(&[(BOOT_ARCHIVE, boot), (SCRIPT_PACK, pack)]);
    let mut machine = Machine::new(CLIENT, config()).expect("the synthetic config validates");

    // The retail boot chain: boot.lua, the rewritten units, the boot body with
    // its frame waits, then the title entry-body handoff.
    let mut steps = 0;
    while !machine.suspended() {
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the retail boot chain runs");
        host.now += 16;
        steps += 1;
        assert!(steps < 2_000, "the retail boot did not reach the title handoff");
    }
    let handoff = machine
        .take_entry_handoff()
        .expect("the title body records its handoff");
    assert_eq!(handoff.label, "title");
    assert_eq!(machine.current_label(), Some(handoff_label_id(&machine, "title")));

    // 开始 → Game under the declared execution table.
    machine.enter("prologue").expect("prologue resolves by name");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let mut lines: Vec<(String, u32, String)> = Vec::new();
    let mut last_pc = None;
    let mut stop: Option<String> = None;
    let mut crossed = false;
    for step in 0..4_000 {
        let input = if machine.message_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        match machine.step(&mut host, input, 100_000) {
            Ok(_) => {}
            Err(error) => {
                stop = Some(format!("{error:#}"));
                break;
            }
        }
        host.now += 16;
        if let Some(line) = machine.message() {
            if last_pc != Some(line.pc) {
                last_pc = Some(line.pc);
                let label = machine
                    .current_label()
                    .and_then(|id| machine.program().and_then(|program| program.label(id)))
                    .map(|label| label.name.clone())
                    .unwrap_or_default();
                lines.push((label, line.index, line.text.clone()));
                if lines.len() >= 8 {
                    crossed = true;
                }
            }
        }
        if crossed {
            break;
        }
        assert!(step < 3_999, "the retail flow did not reach the next segment");
    }

    // L07_001's seven lines, in order, then L02_000's first line. The pins
    // are digests so the retail dialogues stay out of the repository.
    let expected: [u64; 7] = [
        0x8d0c_d26a_8746_a871,
        0x48b3_0296_9029_b547,
        0x0dda_3939_28e6_6671,
        0x01a9_f05f_9ff7_409a,
        0x4ed9_e400_2ce0_ca31,
        0x8a76_0ebf_cd1d_5d07,
        0xb115_e9b8_3afa_6d05,
    ];
    let digests: Vec<(String, u32, u64)> = lines
        .iter()
        .map(|(label, index, text)| (label.clone(), *index, line_digest(text)))
        .collect();
    let l07: Vec<&(String, u32, u64)> = digests
        .iter()
        .filter(|entry| entry.0 == "L07_001")
        .collect();
    assert_eq!(l07.len(), 7, "L07_001 displayed its seven lines: {digests:?}");
    for (index, digest) in expected.iter().enumerate() {
        assert_eq!(l07[index].2, *digest, "L07_001 line {index}");
    }
    assert_eq!(l07[0].1, 36939, "the first L07_001 pool index");
    let next = digests
        .iter()
        .find(|entry| entry.0 == "L02_000")
        .unwrap_or_else(|| panic!("the flow crossed into the next story segment: {digests:?}"));
    assert_eq!(
        next.2, 0x1d2c_51b2_d13c_74c4,
        "L02_000's first pool line is the crossing evidence: {digests:?}"
    );
    assert_eq!(next.1, 8808, "the first L02_000 pool index");
    assert!(machine.game_execution());
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("timer advance")),
        "the timer definition is recorded"
    );

    // Continue to the farthest stop so the report carries its original text.
    let mut farther = 0;
    while stop.is_none() && !machine.halted() && farther < 6_000 {
        let input = if machine.message_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        match machine.step(&mut host, input, 100_000) {
            Ok(_) => {}
            Err(error) => stop = Some(format!("{error:#}")),
        }
        host.now += 16;
        farther += 1;
    }
    // The gate's own record: every displayed line with its label and pool
    // index, the declared-semantics notes, then the farthest stop's text.
    for (label, index, text) in &lines {
        println!("retail_line={label} pool:{index} {text}");
    }
    for note in machine.execution_notes() {
        println!("retail_note={note}");
    }
    println!(
        "retail_game_flow=lines:{} notes:{} stop:{}",
        lines.len(),
        machine.execution_notes().len(),
        stop.as_deref().unwrap_or("<none>")
    );
}

/// The installed copy the read-only retail probes may read.
///
/// `PC2A_BISHOP_GAME` is the gate the OpenSpec 02.12 leaf names; the earlier
/// census used `BISHOP_CENSUS_GAME` for the same directory, so both
/// names reach the same copy and neither is guessed. A probe skips (named in
/// its skip line) when neither is set; the game root is never written.
fn retail_game_root() -> Option<std::path::PathBuf> {
    ["PC2A_BISHOP_GAME", "BISHOP_CENSUS_GAME"]
        .iter()
        .find_map(|name| std::env::var_os(name))
        .map(std::path::PathBuf::from)
}

/// The instruction bytes of one decoded instruction, hex, as the file carries
/// them (`pc` is a code-block offset and `code_offset()` the block's file
/// offset).
fn instruction_bytes(program: &BsxProgram, offset: u32) -> String {
    let instruction = program
        .instruction_at(offset)
        .unwrap_or_else(|| panic!("0x{offset:x} is not an instruction boundary"));
    let start = offset as usize;
    let end = (start + instruction.length as usize).min(program.code().len());
    program.code()[start..end]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The label whose body contains `offset`, as `name(entry=0x..)` for the
/// probe record.
fn label_around(program: &BsxProgram, offset: u32) -> String {
    program
        .label_at(offset)
        .map(|label| format!("{}(entry=0x{:x})", label.name, label.code_offset))
        .unwrap_or_else(|| "<no label>".to_string())
}

/// The command context around one site: the four instructions before it and
/// the two after, as `0xoffset:0xop`. The compact commands are the ones that
/// consume the `0x12` argument-register run, so the run shows up here.
fn instruction_context(program: &BsxProgram, offset: u32) -> String {
    let instructions = program.instructions();
    let index = instructions.partition_point(|candidate| candidate.offset < offset);
    let start = index.saturating_sub(4);
    let end = (index + 2).min(instructions.len());
    instructions[start..end]
        .iter()
        .map(|candidate| {
            format!(
                "{}{}",
                if candidate.offset == offset { "*" } else { "" },
                format_args!("0x{:x}:0x{:02x}", candidate.offset, candidate.op)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// 02.12 probe: walk the retail scenario from `prologue` under the Game-scene
/// execution policy across the first `0x00` script end, then print the reset
/// target and the entry handoff the walk reaches. The walk records the
/// `map_main` `custom map` scene switch at 0x504a and resumes at its measured
/// continuation under a declared scene return (the map scene is not
/// implemented); the natural title path stops there and is measured by
/// `bishop_bsxx_retail_probe_title_path_reaches_the_first_message`. Read-only:
/// `PC2A_BISHOP_GAME` (or the older `BISHOP_CENSUS_GAME` name) points at the
/// installed copy and the copy is never written. The walk proves the measured
/// continuation (0x449F80 resumes at label `boot`); a later refusal is printed
/// and fails the anchor.
#[test]
fn bishop_bsxx_retail_probe_crosses_the_script_end() {
    let Some(game) = retail_game_root() else {
        eprintln!(
            "skip bishop_bsxx_retail_probe_crosses_the_script_end: PC2A_BISHOP_GAME is unset (read-only retail run)"
        );
        return;
    };
    let boot = std::fs::read(game.join(BOOT_ARCHIVE)).expect("the retail boot volume reads");
    let pack = std::fs::read(game.join(SCRIPT_PACK)).expect("the retail script pack reads");
    let mut host = FixtureHost::new(&[(BOOT_ARCHIVE, boot), (SCRIPT_PACK, pack)]);
    let mut machine = Machine::new(CLIENT, config()).expect("the synthetic config validates");

    let mut boot_steps = 0;
    while !machine.suspended() {
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the retail boot chain runs");
        host.now += 16;
        boot_steps += 1;
        assert!(boot_steps < 2_000, "the retail boot did not reach the title handoff");
    }
    let _ = machine.take_entry_handoff();
    machine.enter("prologue").expect("prologue resolves by name");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");

    let limit = 120_000;
    let mut stop: Option<String> = None;
    let mut lines = 0usize;
    let mut last_line = None;
    let mut menus = 0usize;
    let mut in_menu = false;
    let mut steps = 0usize;
    let mut handoff = None;
    let mut map_scene = None;
    for step in 0..limit {
        steps = step + 1;
        let input = if machine.message_wait() || machine.choice_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        if let Err(error) = machine.step(&mut host, input, 100_000) {
            stop = Some(format!("{error:#}"));
            break;
        }
        host.now += 16;
        if machine.halted() {
            break;
        }
        if let Some(scene) = machine.take_entry_handoff() {
            if scene.kind == EntryKind::Title {
                handoff = Some(scene);
                break;
            }
            // Declared scene return: the map scene is not implemented, so the
            // walk resumes at the measured continuation as if it had ended.
            map_scene = Some((
                scene.kind,
                scene.label.clone(),
                scene.name.clone(),
                scene.name_id,
                scene.pc,
                scene.continuation,
            ));
            machine
                .advance_past_handoff()
                .expect("the declared scene return resumes at the continuation");
        }
        if let Some(line) = machine.message() {
            if last_line != Some(line.pc) {
                last_line = Some(line.pc);
                lines += 1;
            }
        }
        if machine.choice_wait() && !in_menu {
            menus += 1;
        }
        in_menu = machine.choice_wait();
    }

    let end_record = machine.script_end().cloned();
    let program = machine.program().expect("the retail program is open");
    let pc = machine.pc() as u32;
    let op = program.code().get(pc as usize).copied().unwrap_or_default();
    println!(
        "probe_progress=boot_steps:{boot_steps} steps:{steps} lines:{lines} menus:{menus} notes:{}",
        machine.execution_notes().len()
    );
    println!(
        "probe_site=pc:0x{pc:x} file:0x{:x} label:{} end:0x{:x}",
        program.code_offset() + pc,
        label_around(program, pc),
        program.code_offset() + program.code().len() as u32
    );
    println!("probe_opcode=0x{op:02x} len:{}", program.instruction_at(pc).map_or(0, |i| i.length));
    println!("probe_bytes={}", instruction_bytes(program, pc));
    println!("probe_context={}", instruction_context(program, pc));
    let mut sites = BTreeMap::new();
    for instruction in program.instructions() {
        *sites.entry(instruction.op).or_insert(0usize) += 1;
    }
    println!(
        "probe_control_sites={}",
        [0x00u8, 0x01, 0x02, 0x07, 0x0B, 0x36, 0x39, 0x3E]
            .iter()
            .map(|op| format!("0x{op:02x}:{}", sites.get(op).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!(
        "probe_top_sites={}",
        {
            let mut ranked = sites.iter().collect::<Vec<_>>();
            ranked.sort_by(|a, b| b.1.cmp(a.1));
            ranked
                .iter()
                .take(8)
                .map(|(op, count)| format!("0x{op:02x}:{count}"))
                .collect::<Vec<_>>()
                .join(" ")
        }
    );
    println!(
        "probe_script_end_sites={}",
        program
            .instructions()
            .iter()
            .filter(|instruction| instruction.op == 0x00)
            .map(|instruction| format!(
                "0x{:x}[{}]",
                instruction.offset,
                label_around(program, instruction.offset)
            ))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let replay: Vec<u32> = program
        .instructions()
        .iter()
        .filter(|instruction| instruction.op == 0x36)
        .map(|instruction| instruction.offset)
        .collect();
    println!(
        "probe_replay_sites=count:{} first:0x{:x}[{}] last:0x{:x}[{}]",
        replay.len(),
        replay.first().copied().unwrap_or_default(),
        replay
            .first()
            .map(|offset| label_around(program, *offset))
            .unwrap_or_default(),
        replay.last().copied().unwrap_or_default(),
        replay
            .last()
            .map(|offset| label_around(program, *offset))
            .unwrap_or_default(),
    );
    let operands: Vec<u32> = replay
        .iter()
        .map(|offset| {
            let at = *offset as usize + 1;
            u32::from_le_bytes(program.code()[at..at + 4].try_into().unwrap())
        })
        .collect();
    println!(
        "probe_replay_operands=sentinel:{} other:{} lowest:0x{:x} highest:0x{:x}",
        operands.iter().filter(|value| **value == u32::MAX).count(),
        operands.iter().filter(|value| **value != u32::MAX).count(),
        operands.iter().copied().min().unwrap_or_default(),
        operands.iter().copied().max().unwrap_or_default(),
    );
    for note in machine.execution_notes().iter().rev().take(3).rev() {
        println!("probe_note={note}");
    }
    println!("probe_stop={}", stop.as_deref().unwrap_or("<none>"));
    assert!(
        stop.is_none(),
        "the retail walk reached a refused instruction again: {}",
        stop.unwrap_or_default()
    );
    // The pinned crossing: the walk executes the 0x00 script end at
    // 0x3d34 (label `map_begin`, entry 0x3b0c), runs the measured reset
    // (0x449F80 → 0x44B280 with the UTF-16 constant `boot`), and advances
    // through `boot`/`boot_end` into `title`'s 0x37 handoff at 0xf47 instead
    // of halting at the end site. Before 02.12 the 0x00 site was a refusal;
    // the previous 02.12 batch recorded it and halted.
    assert!(
        !machine.halted(),
        "the Game policy crosses the script end instead of halting"
    );
    let end = end_record.expect("the script end is recorded");
    assert_eq!(end.pc, 0x3d34, "the measured script-end site");
    assert_eq!(end.label, "map_begin");
    assert_eq!(
        program
            .label_named("map_begin")
            .map(|label| label.code_offset),
        Some(0x3b0c)
    );
    let boot = program
        .label_named("boot")
        .expect("the reset target exists");
    let handoff = handoff.expect("the reset run reaches the title handoff");
    assert_eq!(
        (handoff.label.as_str(), handoff.pc, handoff.name_id),
        ("title", 0xf47, 2),
        "boot → boot_end → title handoff, staged name 2"
    );
    let (scene_kind, scene_label, scene_name, scene_id, scene_pc, scene_continuation) =
        map_scene.expect("the walk meets the map_main scene switch");
    assert_eq!(
        (
            scene_kind,
            scene_label.as_str(),
            scene_name.as_str(),
            scene_id,
            scene_pc,
            scene_continuation,
        ),
        (EntryKind::MapMain, "map_main", "custom map", 68, 0x504a, 0x504b),
        "the map_main body's 0x37 names the custom map scene"
    );
    println!(
        "probe_scene_switch={scene_label}:{scene_name} id:{scene_id} pc:0x{scene_pc:x} continuation:0x{scene_continuation:x}"
    );
    assert_eq!(
        machine.pc(),
        0xf47,
        "the machine suspends on the title 0x37 site"
    );
    assert!(machine.suspended());
    assert_eq!(
        program.code().get(0xf47).copied(),
        Some(0x37),
        "the site holds the 0x37 entry command"
    );
    assert_eq!(boot.code_offset, 0xd8c, "the measured `boot` entry");
    println!(
        "probe_after_end=boot:0x{:x} title_handoff:0x{:x} name:{} stopped_at:{}",
        boot.code_offset, handoff.pc, handoff.name, end.pc
    );
    assert!(
        steps > 1_000,
        "the walk crossed the whole story flow: {steps} steps"
    );
    assert_eq!(lines, 10_931, "the walk crossed {lines} displayed lines");
    assert_eq!(
        sites[&0x00], 12,
        "the script-end form: 12 sites, one per scene body"
    );
    assert_eq!(
        sites[&0x36], 83,
        "the replay host command: 83 sites, one per replay body"
    );
    assert_eq!(
        operands.iter().filter(|value| **value == u32::MAX).count(),
        1,
        "one sentinel site (`scene_replay_end`)"
    );
    assert_eq!(
        operands
            .iter()
            .filter(|value| **value != u32::MAX)
            .all(|value| (0x745..=0x7D7).contains(value)),
        true,
        "the other 82 sites name a label id in 0x745..=0x7D7"
    );
    assert!(
        operands
            .iter()
            .filter(|value| **value != u32::MAX)
            .all(|value| program.label(*value).is_some()),
        "every replay label id resolves in the 2,010-entry label table"
    );
}

/// 02.12 probe: the measured title path. Boot to the `title` handoff, confirm
/// The title command (which resumes the recorded continuation 0xf48 = the `opening` body),
/// meet the `op` movie handoff at 0x108f (a named skip), and walk the game flow
/// until the first `0x1d` message state and the next scene handoff. Read-only:
/// `PC2A_BISHOP_GAME` (or `BISHOP_CENSUS_GAME`) points at the installed copy;
/// the copy is never written. A refusal is printed and fails the anchor.
#[test]
fn bishop_bsxx_retail_probe_title_path_reaches_the_first_message() {
    let Some(game) = retail_game_root() else {
        eprintln!(
            "skip bishop_bsxx_retail_probe_title_path_reaches_the_first_message: PC2A_BISHOP_GAME is unset (read-only retail run)"
        );
        return;
    };
    let boot = std::fs::read(game.join(BOOT_ARCHIVE)).expect("the retail boot volume reads");
    let pack = std::fs::read(game.join(SCRIPT_PACK)).expect("the retail script pack reads");
    let mut host = FixtureHost::new(&[(BOOT_ARCHIVE, boot), (SCRIPT_PACK, pack)]);
    let mut machine = Machine::new(CLIENT, config()).expect("the synthetic config validates");

    let mut boot_steps = 0;
    while !machine.suspended() {
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the retail boot chain runs");
        host.now += 16;
        boot_steps += 1;
        assert!(boot_steps < 2_000, "the retail boot did not reach the title handoff");
    }
    let title = machine
        .take_entry_handoff()
        .expect("the retail boot reaches the title handoff");
    assert_eq!(
        (
            title.kind,
            title.label.as_str(),
            title.pc,
            title.name_id,
            title.name.as_str(),
            title.continuation,
        ),
        (EntryKind::Title, "title", 0xf47, 2, "title", 0xf48),
        "the title entry names scene id 2 and records the post-site pc"
    );
    let mut scenes = SceneManager::new();
    scenes
        .on_handoff(&mut machine, title)
        .expect("the title handoff shows the title scene");
    assert_eq!(scenes.scene(), &Scene::Title);
    assert!(machine.suspended(), "the title scene holds the script");
    scenes
        .start_game(&mut machine)
        .expect("the title confirm resumes the measured continuation");
    assert_eq!(scenes.scene(), &Scene::Game);
    assert_eq!(machine.pc(), 0xf48, "the opening marker");
    assert!(!machine.suspended());

    let limit = 120_000;
    let mut stop: Option<String> = None;
    let mut steps = 0usize;
    let mut lines = 0usize;
    let mut last_line = None;
    let mut menus = 0usize;
    let mut in_menu = false;
    let mut first_message = None;
    let mut op_handoff = None;
    let mut next_handoff = None;
    for step in 0..limit {
        steps = step + 1;
        let input = if machine.message_wait() || machine.choice_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        if let Err(error) = machine.step(&mut host, input, 100_000) {
            stop = Some(format!("{error:#}"));
            break;
        }
        host.now += 16;
        if machine.halted() {
            break;
        }
        if let Some(handoff) = machine.take_entry_handoff() {
            let entry = (
                handoff.kind,
                handoff.label.clone(),
                handoff.name.clone(),
                handoff.name_id,
                handoff.pc,
                handoff.continuation,
            );
            if entry.0 == EntryKind::Opening && op_handoff.is_none() {
                op_handoff = Some(entry);
            } else {
                next_handoff = Some(entry);
            }
            scenes
                .on_handoff(&mut machine, handoff)
                .expect("the scene manager applies the handoff");
            if machine.suspended() {
                break;
            }
        }
        if let Some(line) = machine.message() {
            if first_message.is_none() {
                first_message = Some(line.clone());
            }
            if last_line != Some(line.pc) {
                last_line = Some(line.pc);
                lines += 1;
            }
        }
        if machine.choice_wait() && !in_menu {
            menus += 1;
        }
        in_menu = machine.choice_wait();
    }

    println!(
        "probe_title_path=boot_steps:{boot_steps} steps:{steps} lines:{lines} menus:{menus} stop:{}",
        stop.as_deref().unwrap_or("<none>")
    );
    let (op_kind, op_label, op_name, op_id, op_pc, op_continuation) =
        op_handoff.expect("the measured continuation reaches the op movie handoff");
    println!(
        "probe_title_op={op_label}:{op_name} id:{op_id} pc:0x{op_pc:x} continuation:0x{op_continuation:x} kind:{op_kind:?}"
    );
    let message = first_message.expect("the measured path reaches a message");
    println!(
        "probe_title_first_message=pc:0x{:x} index:{} variant:{} key:{} text:{}",
        message.pc,
        message.index,
        message.variant,
        message.translation_key(),
        message.text
    );
    if let Some((kind, label, name, id, pc, continuation)) = &next_handoff {
        println!(
            "probe_title_next_handoff={label}:{name} id:{id} pc:0x{pc:x} continuation:0x{continuation:x} kind:{kind:?}"
        );
    }
    assert!(stop.is_none(), "the walk reached a refusal: {}", stop.unwrap_or_default());
    assert_eq!(
        (op_kind, op_label.as_str(), op_name.as_str(), op_id, op_pc, op_continuation),
        (EntryKind::Opening, "opening", "op", 3, 0x108f, 0x1090),
        "the opening body's own 0x37 names the op movie and records 0x1090"
    );
    assert_eq!(
        (message.pc, message.index, message.variant),
        (0x37b35, 0, 2),
        "the measured title path reaches the program's first 0x1d site"
    );
    assert_eq!(
        message.translation_key(),
        "bishop:bsxx.dat#msg:0",
        "the first line is message-pool entry 0"
    );
    assert!(!message.text.is_empty(), "the pool carries the line text");
    let (kind, label, name, id, pc, continuation) =
        next_handoff.expect("the flow reaches the next scene switch");
    assert_eq!(
        (kind, label.as_str(), name.as_str(), id, pc, continuation),
        (EntryKind::MapMain, "map_main", "custom map", 68, 0x504a, 0x504b),
        "the next stop is the map_main custom map scene switch"
    );
    assert!(machine.suspended(), "the map scene stays Open in the rewrite");
    assert_eq!(machine.pc(), 0x504a);
    assert_eq!(scenes.scene(), &Scene::Game, "the map switch stays in Game");
    assert_eq!(lines, 1_941, "the measured path displayed {lines} lines");
    assert_eq!(menus, 2, "the measured path crossed {menus} select menus");
    assert!(steps > 100, "the walk crossed the opening body: {steps} steps");
}

/// Anchor (retail, read-only): confirming advances the measured message run one
/// line per confirm.
///
/// The first `0x1d` in code order (0x37b35, message pool entry 0) opens a run of
/// nine consecutive display-message sites — 0x37b35, 0x37b47, 0x37b4d,
/// 0x37b53, 0x37b59, 0x37b6b, 0x37b7d, 0x37b8f, 0x37ba1 (pool entries 0–8) —
/// then two `0x12` stages and `0x2c`. Each confirm clears the wait (handler
/// 0x44A825 → host command 3, 0x40F428) and the next instruction executes in
/// the same tick, so exactly one new line appears per confirm; the run then
/// crosses the audio command (a visible miss on this fixture: no audio volume
/// is declared, so it records and advances) and the frame waits to the next
/// line at 0x37ca4 (pool entry 9) (`game scene`,
/// `audio`).
#[test]
fn bishop_bsxx_message_advance_walks_the_measured_run() {
    let Some(root) = retail_game_root() else {
        eprintln!(
            "skip bishop_bsxx_message_advance_walks_the_measured_run: PC2A_BISHOP_GAME is unset \
             (read-only retail run)"
        );
        return;
    };
    let boot = std::fs::read(root.join(BOOT_ARCHIVE)).expect("the retail boot volume reads");
    let pack = std::fs::read(root.join(SCRIPT_PACK)).expect("the retail script pack reads");
    let mut host = FixtureHost::new(&[(BOOT_ARCHIVE, boot), (SCRIPT_PACK, pack)]);
    let mut machine = Machine::new(CLIENT, config()).expect("the synthetic config validates");
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the retail boot script runs");
    let site = machine
        .begin_declared_game_text()
        .expect("the declared game text starts at the first 0x1d");
    assert_eq!(site, 0x37b35, "the first display-message site in code order");

    // The first line draws without input and waits.
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the first line displays");
    assert!(machine.message_wait());
    let measured = [
        (0x37b35u32, 0u32),
        (0x37b47, 1),
        (0x37b4d, 2),
        (0x37b53, 3),
        (0x37b59, 4),
        (0x37b6b, 5),
        (0x37b7d, 6),
        (0x37b8f, 7),
        (0x37ba1, 8),
    ];
    for (step, (pc, index)) in measured.iter().enumerate() {
        let line = machine.message().expect("a displayed line").clone();
        assert_eq!(
            (line.pc, line.index),
            (*pc, *index),
            "line {step} is the measured site and pool entry"
        );
        assert_eq!(line.translation_key(), format!("bishop:bsxx.dat#msg:{index}"));
        assert!(!line.text.is_empty(), "the pool carries the line text");
        assert!(machine.message_wait(), "each line waits for the player");
        let before = host.commands.len();
        machine
            .step(
                &mut host,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
                100_000,
            )
            .expect("the confirm advances the run");
        if !machine.message_wait() {
            // The display lands on the step that executes the next 0x1d when the
            // confirm only closed the previous wait; run one empty frame.
            machine
                .step(&mut host, InputFrame::default(), 100_000)
                .expect("the next line displays");
        }
        let drawn = host.commands[before..]
            .iter()
            .filter(|command| {
                matches!(command, Command::PutVisual { id, .. } if *id == MESSAGE_VISUAL_ID)
            })
            .count();
        assert_eq!(drawn, 1, "one confirm publishes exactly one line");
    }

    // The run leaves the message family: two `0x12` stages, the `0x2c` BGM
    // command (a recorded miss on this fixture, which declares no audio
    // volume) and the frame waits carry the flow to the next line at 0x37ca4.
    let mut frames = 0usize;
    while machine.message().map(|line| line.pc) != Some(0x37ca4) {
        let input = if machine.message_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        machine
            .step(&mut host, input, 100_000)
            .expect("the flow continues to the next measured line");
        host.now += 16;
        frames += 1;
        assert!(frames < 10_000, "the flow reaches the next display-message");
    }
    let line = machine.message().expect("the tenth line").clone();
    assert_eq!(
        (line.pc, line.index),
        (0x37ca4, 9),
        "the next line is pool entry 9 at 0x37ca4"
    );
}

/// The `0x00` script-end form: the runtime handler 0x44A7CB re-initialises
/// the script object (0x449F80) and runs the scene's `vtable+0x114` callback
/// (host command index 0, 0x40E4E3). The rewrite records the end at the site
/// and halts; the pc stays on the `0x00` byte, the note carries the handler
/// addresses, and `enter` clears the record for a fresh body.
#[test]
fn bishop_bsxx_script_end_records_and_halts() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    code.extend(mov18(3, 1, 0, 7));
    let end = code.len();
    code.push(0x00);
    let labels = [("boot", 0x00), ("scene", scene as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("scene").expect("scene resolves by name");

    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 16)
            .expect("the marker, the mov and the script end run"),
        VmYield::Halted
    );
    let record = machine.script_end().expect("the script end is recorded");
    assert_eq!(record.pc as usize, end);
    assert_eq!(record.label, "scene");
    assert_eq!(machine.pc(), end, "the end leaves the pc on its byte");
    assert!(machine.halted());
    assert!(
        machine.execution_notes().iter().any(|note| {
            note.contains(&format!("pc 0x{end:x}: script end"))
                && note.contains("0x44a7cb")
                && note.contains("0x449f80")
                && note.contains("0x44b280")
                && note.contains("strict face")
                && note.contains("BSX semantics")
        }),
        "{:?}",
        machine.execution_notes()
    );
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 16)
            .expect("a halted stream stays halted"),
        VmYield::Halted
    );

    machine.enter("scene").expect("re-entry is allowed");
    assert!(machine.script_end().is_none(), "enter clears the end record");
    assert!(!machine.halted());
}

/// Anchor: under the Game-scene execution policy the `0x00` script end runs the
/// measured reset — 0x449F80 zeroes the variable array and the stack pointer,
/// clears the label/pending/guard fields and resumes the pc at the label named
/// by the UTF-16 constant `boot` (0x574604, lookup 0x44B280) — instead of
/// halting. The fixture proves the reset: the ended body wrote `#day = 9` /
/// `#time = 7`, the reset zeroes both, and the `boot` body that runs next
/// rewrites `#day = 42` while `#time` stays 0.
#[test]
fn bishop_bsxx_game_script_end_restarts_at_boot() {
    let mut code = Vec::new();
    let scene = code.len();
    code.extend(marker(0));
    code.extend(mov18(3, 0, 0, 9)); // #day = 9
    code.extend(mov18(3, 1, 0, 7)); // #time = 7
    let end = code.len();
    code.push(0x00);
    let boot = code.len();
    code.extend(marker(1));
    code.extend(mov18(3, 0, 0, 42)); // #day = 42, after the reset
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 0, 0));
    code.push(0x27); // a cut: the reset tick yields here
    let after_wait = code.len();
    let labels = [("scene", scene as u32), ("boot", boot as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day", "#time"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 100_000)
            .expect("the boot script runs"),
        VmYield::WaitUntil(NOW + 16)
    );
    host.now = NOW + 16;
    machine.enter("scene").expect("scene resolves by name");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    assert_eq!(
        machine.script_variable(0),
        Some(ScriptValue::Integer(-1)),
        "the measured variable file starts #day at -1"
    );

    let yielded = machine
        .step(&mut host, InputFrame::default(), 1_000)
        .expect("the script end resets and the boot body runs");
    assert_eq!(
        yielded,
        VmYield::WaitUntil(host.now + 16),
        "the boot body's commit ends the tick"
    );
    let record = machine.script_end().expect("the end site is recorded");
    assert_eq!(record.label, "scene");
    assert_eq!(record.pc as usize, end);
    assert!(!machine.halted(), "the reset resumes the stream");
    assert_eq!(
        machine.pc(),
        after_wait,
        "the tick ran through the boot commit"
    );
    assert_eq!(machine.current_label(), Some(1), "the boot marker ran");
    assert_eq!(
        machine.script_variable(0),
        Some(ScriptValue::Integer(42)),
        "the boot body rewrote #day after the reset"
    );
    assert_eq!(
        machine.script_variable(1),
        Some(ScriptValue::Integer(0)),
        "the reset zeroed the #time the ended body had written"
    );
    assert!(
        machine
            .execution_notes()
            .iter()
            .any(|note| note.contains("resumes at label `boot`")
                && note.contains("0x449f80")
                && note.contains("0x44b280")
                && note.contains("BSX semantics")),
        "{:?}",
        machine.execution_notes()
    );
}

/// The negative anchor of the reset: after `0x00` the machine really resumes
/// in the `boot` body, so the body's next unproven opcode fails by name at its
/// own site (not at the ended body). The fixture's `boot` body starts with a
/// marker and then the zero-site `0x39` stub, which no policy executes.
#[test]
fn bishop_bsxx_game_script_end_resumes_into_named_refusal() {
    let mut code = marker(0);
    let scene = code.len() - 5;
    let end = code.len();
    code.push(0x00);
    let boot = code.len();
    code.extend(marker(1));
    let stub = code.len();
    code.push(0x39);
    let labels = [("scene", scene as u32), ("boot", boot as u32)];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("scene").expect("scene resolves by name");
    machine
        .begin_game_execution()
        .expect("the Game-scene execution policy starts after boot");
    let error = machine
        .step(&mut host, InputFrame::default(), 100)
        .expect_err("the boot body's unproven form fails by name");
    let text = format!("{error:#}");
    assert!(text.contains(&format!("pc 0x{stub:x}")), "{text}");
    assert!(text.contains("opcode 0x39"), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
    let record = machine.script_end().expect("the end site stays recorded");
    assert_eq!(record.pc as usize, end);
    assert!(!machine.halted(), "a named refusal does not halt silently");
}

/// The `0x07` guard alias: dispatch table 0x44AB14 maps `0x07` and `0x08` to
/// the same handler 0x44A0D8; the two differ only in the byte the handler
/// stores at `CScript+0x1B8`, which nothing inside the interpreter reads, so
/// both advance 5 and the machine executes `0x07` instead of refusing it.
#[test]
fn bishop_bsxx_guard_alias_advances_like_the_guard() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    let alias = code.len();
    code.extend(operand(0x07, 2));
    let after = code.len();
    code.extend(marker(2));
    code.push(0x00);
    let labels = [
        ("boot", 0x00),
        ("scene", scene as u32),
        ("after", after as u32),
    ];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day"]);
    let (mut machine, mut host) = machine_with_pack(BOOT, pack);
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine.enter("scene").expect("scene resolves by name");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 2)
            .expect("the marker and the 0x07 alias run"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), after, "the 0x07 form advances its 5 bytes");
    assert!(machine.script_end().is_none());
    assert!(
        machine
            .program()
            .expect("the program is open")
            .instruction_at(alias as u32)
            .is_some_and(|instruction| instruction.op == 0x07 && instruction.length == 5)
    );
}

/// The `0x36` replay host command: Fetch handler 0x44AA2D advances 5 and host
/// command 27 (0x40F354) reads the `u32` operand. A non-negative operand is a
/// label id that resolver 0x403EC0 turns into the label's name for
/// `(scene+0x558)`'s `vtable+0x10` (the 82 sample sites carry ids 0x745–0x7D7);
/// `0xFFFFFFFF` calls the scene's `vtable+0x34` (0x40F35E; one sample site,
/// `scene_replay_end`). Under the Game-scene policy the machine records the
/// operand and the resolved label and advances; the strict face keeps the
/// named refusal.
#[test]
fn bishop_bsxx_replay_command_records_operand_and_advances() {
    let mut code = marker(0);
    let scene = code.len();
    code.extend(marker(1));
    let replay = code.len();
    code.extend(operand(0x36, 2));
    let after = code.len();
    code.extend(marker(2));
    let sentinel = code.len();
    code.extend(operand(0x36, 0xFFFF_FFFF));
    let after_sentinel = code.len();
    code.extend(marker(3));
    code.push(0x00);
    let labels = [
        ("boot", 0x00),
        ("scene", scene as u32),
        ("after", after as u32),
        ("done", after_sentinel as u32),
    ];
    let pack = build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day"]);

    let (mut machine, mut host) = machine_with_pack(BOOT, pack.clone());
    machine
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    machine
        .begin_game_execution()
        .expect("the Game-scene policy starts after boot");
    machine.enter("scene").expect("scene resolves by name");
    assert_eq!(
        machine
            .step(&mut host, InputFrame::default(), 2)
            .expect("the marker and the replay command run"),
        VmYield::BudgetExhausted
    );
    assert_eq!(machine.pc(), after, "the replay form advances its 5 bytes");
    assert!(
        machine.execution_notes().iter().any(|note| {
            note.contains(&format!("pc 0x{replay:x}:"))
                && note.contains("replay host command with operand 0x00000002")
                && note.contains("label id 2 `after`")
                && note.contains("0x44aa2d")
                && note.contains("0x40f354")
                && note.contains("0x403ec0")
        }),
        "{:?}",
        machine.execution_notes()
    );

    // The sentinel site takes the scene's vtable+0x34 path (0x40F35E).
    machine
        .step(&mut host, InputFrame::default(), 2)
        .expect("the after marker and the sentinel replay command run");
    assert_eq!(machine.pc(), after_sentinel);
    assert!(
        machine.execution_notes().iter().any(|note| {
            note.contains(&format!("pc 0x{sentinel:x}:"))
                && note.contains("operand 0xffffffff")
                && note.contains("vtable+0x34")
        }),
        "{:?}",
        machine.execution_notes()
    );

    let (mut strict, mut host) = machine_with_pack(BOOT, pack);
    strict
        .step(&mut host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    strict.enter("scene").expect("scene resolves by name");
    let error = strict
        .step(&mut host, InputFrame::default(), 2)
        .expect_err("outside the Game-scene policy the form keeps its named stop");
    let text = error_text(&error);
    assert!(text.contains("opcode 0x36"), "{text}");
    assert!(text.contains("replay host command"), "{text}");
    assert!(text.contains(&format!("pc 0x{replay:x}")), "{text}");
    assert!(text.contains("BSX semantics"), "{text}");
}

/// The runtime Fetch bounds its dispatch table at 0x41 (`cmp ecx, 0x41; ja`
/// at 0x44A0C8, the unknown-instruction error at 0x44AAE5 with the format
/// string at 0x578F44). The container decoder refuses the first value above
/// that bound by name, with its code offset and no execution.
#[test]
fn bishop_bsxx_unknown_opcode_fails_by_name_with_offset() {
    let mut code = marker(0);
    code.push(0x42);
    let error = BsxProgram::open(&build_program(b"3.3", &code, &[("boot", 0)]))
        .expect_err("0x42 is outside the runtime dispatch table");
    let text = error_text(&error);
    assert!(text.contains("opcode 0x42"), "{text}");
    assert!(text.contains("code offset 0x5"), "{text}");
    assert!(text.contains("length table"), "{text}");
}

/// The label id of one program label, for evidence assertions.
fn handoff_label_id(machine: &Machine, name: &str) -> u32 {
    machine
        .program()
        .expect("the retail program is open")
        .label_named(name)
        .expect("the named label exists")
        .id
}

/// Read-only retail evidence for the declared text start: `BISHOP_CENSUS_GAME`
/// names the installed copy, the container reports its 37,086-entry message
/// pool, the program's first `0x1d` site is code offset 0x37b35 inside the
/// `L00_001_replay_begin` label (entry 0x37a9c), and its operands name
/// `#msg:0` with a speaker index. The game root is never written.
#[test]
fn bishop_retail_first_message_is_message_pool_entry_zero() {
    let Some(root) = std::env::var_os("BISHOP_CENSUS_GAME") else {
        eprintln!(
            "skip bishop_retail_first_message_is_message_pool_entry_zero: BISHOP_CENSUS_GAME is unset (read-only retail census)"
        );
        return;
    };
    let path = std::path::Path::new(&root).join("data/bsxx.dat");
    let bytes = std::fs::read(&path).expect("the retail script pack reads");
    let program = BsxProgram::open(&bytes).expect("the retail container opens");
    assert_eq!(program.messages(), 37_086, "the message pool census");
    let site = program
        .first_message_site()
        .expect("the program carries display messages");
    assert_eq!(site, 0x37b35, "the first 0x1d site in code order");
    assert_eq!(
        program
            .label_named("L00_001_replay_begin")
            .map(|label| label.code_offset),
        Some(0x37a9c),
        "the site sits inside that label's body"
    );
    let instruction = program
        .instruction_at(site)
        .expect("an instruction boundary");
    let operands = program
        .message_operands(instruction)
        .expect("the measured 0x1d operands");
    assert_eq!(operands.message, 0, "the pool's first entry");
    assert!(operands.character.is_some(), "the site carries a speaker");
    let text = program.message(0).expect("message 0 decodes");
    assert!(!text.is_empty(), "message 0 is not empty");
    assert!(text.chars().count() > 1, "message 0 carries a line of text");
    assert_eq!(
        format!("bishop:bsxx.dat#msg:{}", operands.message),
        "bishop:bsxx.dat#msg:0"
    );

    // The 0x1b census: the 12-byte unary family's operand field is the 0x12
    // destination field at every site, and `main`'s head is the Game scene's
    // wall. The step effect is recovered from the runtime interpreter (handler
    // 0x44A513, design §02.10.9.6); outside the Game-scene execution policy the
    // form still keeps its named stop.
    let mut family = std::collections::BTreeMap::new();
    for instruction in program.instructions() {
        if matches!(instruction.op, 0x1A..=0x1C | 0x3D) {
            let operand = program.unary_operand(instruction);
            assert_eq!(instruction.length, 12, "the 12-byte form");
            assert_eq!(operand.kind, 3, "the script-variable kind");
            assert_eq!(operand.width, 1, "the sampled width byte");
            assert!(
                (operand.id as usize) < program.variables().len(),
                "variable id {} inside the {}-entry table",
                operand.id,
                program.variables().len()
            );
            assert!(program.variable(operand.id).is_some());
            *family.entry(instruction.op).or_insert(0usize) += 1;
        }
    }
    assert_eq!(
        family,
        std::collections::BTreeMap::from([(0x1B, 218usize), (0x1C, 1)]),
        "218 x 0x1b and 1 x 0x1c, no 0x1a/0x3d site"
    );
    assert_eq!(
        program.label_named("main").map(|label| label.code_offset),
        Some(0x1117),
        "main's entry"
    );
    let head = program.instruction_at(0x111c).expect("main's first body instruction");
    assert_eq!(head.op, 0x1B, "main's head is the 12-byte unary 0x1b");
    let head_operand = program.unary_operand(head);
    assert_eq!(program.variable(head_operand.id), Some("#time"));
    assert_eq!(program.label_named("prologue").map(|label| label.code_offset), Some(0x1095));
}

// ---- rewritten save (design §02.10.10) -------------------------------------

/// A synthetic program that reaches a stable Game point: `prologue` calls
/// `init_variable`/`init_position` (which write `#day`/`#time`), jumps to
/// `main`, stages argument registers 1–2 and waits on `0x27(0, 5)`. The pc
/// then sits on `end`'s marker with the script variables and registers live:
/// the rewritten-save anchor.
fn save_anchor_pack() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(operand(0x03, 1));
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let prologue = code.len();
    code.extend(marker(2));
    code.extend(operand(0x09, 3));
    code.extend(operand(0x09, 4));
    code.extend(operand(0x03, 5));
    let init_variable = code.len();
    code.extend(marker(3));
    code.extend(mov18(3, 0, 0, 7));
    code.push(0x0A);
    let init_position = code.len();
    code.extend(marker(4));
    code.extend(mov18(3, 1, 0, 3));
    code.push(0x0A);
    let main = code.len();
    code.extend(marker(5));
    code.extend(mov18(4, 1, 0, 0));
    code.extend(mov18(4, 2, 0, 5));
    code.push(0x27);
    let end = code.len();
    code.extend(marker(6));
    code.push(0x00);
    let labels = [
        ("boot", 0x00),
        ("title", title as u32),
        ("prologue", prologue as u32),
        ("init_variable", init_variable as u32),
        ("init_position", init_position as u32),
        ("main", main as u32),
        ("end", end as u32),
    ];
    build_program_with_tables(b"3.3", &code, &labels, &["title"], &["#day", "#time"])
}

fn save_assets(pack: Vec<u8>) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())]),
        ),
        (SCRIPT_PACK, pack),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ]
}

/// Boots one session to the Title handoff (two ticks).
fn boot_to_title(vm: &mut BishopVm, host: &mut FixtureHost) {
    vm.step(host, InputFrame::default(), 100_000)
        .expect("the boot script runs");
    vm.step(host, InputFrame::default(), 100_000)
        .expect("the boot body reaches the title handoff");
    assert_eq!(vm.scenes().scene(), &Scene::Title);
}

/// One tick of 开始 and one Game tick, leaving the machine at the `0x27` wait.
fn start_game_to_wait(vm: &mut BishopVm, host: &mut FixtureHost) {
    vm.step(
        host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the game");
    vm.step(host, InputFrame::default(), 100_000)
        .expect("prologue/main run to the 0x27 wait");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert_eq!(vm.machine().current_label(), Some(5), "main's marker");
}

/// Anchor (design §02.10.10): save at a stable Game point, drop the machine,
/// boot a fresh machine and load the slot. The script-variable table, the
/// program counter, the current label and the scene come back; the restored
/// point is live (its next step still executes the program).
#[test]
fn bishop_rewritten_save_round_trip_restores_variables_and_position() {
    let pack = save_anchor_pack();
    let saves = Arc::new(Mutex::new(BTreeMap::new()));
    let assets = save_assets(pack);
    let mut host = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    start_game_to_wait(&mut vm, &mut host);
    let pc = vm.machine().pc();
    let label = vm.machine().current_label();
    assert_eq!(vm.machine().script_variable(0), Some(ScriptValue::Integer(7)));
    assert_eq!(vm.machine().script_variable(1), Some(ScriptValue::Integer(3)));
    assert_eq!(vm.machine().script_argument(2), Some(ScriptValue::Integer(5)));

    vm.save_session(&mut host, 0)
        .expect("the rewritten save writes slot 0 through the script's own helper");
    assert!(
        saves
            .lock()
            .unwrap()
            .contains_key("bishop/rewrite/no000"),
        "the adapter path is separate from the native save/no### files: {:?}",
        saves.lock().unwrap().keys().collect::<Vec<_>>()
    );

    // Restart: a new host and a new machine over the same Save mount.
    let mut host2 = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm2 = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm2, &mut host2);
    assert_eq!(
        vm2.machine().script_variable(0),
        Some(ScriptValue::Integer(-1)),
        "the measured initial file: #day = -1"
    );
    assert_eq!(
        vm2.machine().script_variable(1),
        Some(ScriptValue::Integer(0)),
        "the measured initial file: #time = 0"
    );
    vm2.load_session(&mut host2, 0).expect("the slot loads");
    assert_eq!(vm2.scenes().scene(), &Scene::Game);
    assert_eq!(vm2.machine().pc(), pc);
    assert_eq!(vm2.machine().current_label(), label);
    assert_eq!(vm2.machine().script_variable(0), Some(ScriptValue::Integer(7)));
    assert_eq!(vm2.machine().script_variable(1), Some(ScriptValue::Integer(3)));
    assert_eq!(vm2.machine().script_argument(2), Some(ScriptValue::Integer(5)));
    assert!(vm2.machine().game_execution(), "the Game policy travels with the save");
    // The restored point is live: the next step executes `end`'s marker and
    // the 0x00 reset, resumes at `boot` and reaches `title`'s 0x37 handoff —
    // the same continuation the saved machine runs.
    vm2.step(&mut host2, InputFrame::default(), 100)
        .expect("the restored point crosses the script end");
    assert_eq!(vm2.scenes().scene(), &Scene::Title);
    assert!(vm2.machine().suspended(), "the title handoff suspends the machine");
    assert_eq!(
        vm2.machine().program().and_then(|program| program.code().get(vm2.machine().pc())),
        Some(&0x37),
        "the restored point resumed at `boot` and suspended on the title command"
    );
}

/// Anchor (design §02.10.10.3): the title 读取 item is reachable. With a save
/// present it lists the first slot, a second confirm loads it and removes the
/// title layers; the scene becomes Game with the saved state.
#[test]
fn bishop_title_load_item_lists_and_loads_the_first_slot() {
    let pack = save_anchor_pack();
    let saves = Arc::new(Mutex::new(BTreeMap::new()));
    let assets = save_assets(pack);
    let mut host = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    start_game_to_wait(&mut vm, &mut host);
    let pc = vm.machine().pc();
    vm.save_session(&mut host, 0).expect("the save exists");
    drop(vm);
    drop(host);

    let mut host = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("boot");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("title handoff");
    vm.step(&mut host, InputFrame::default(), 100)
        .expect("the title menu draws");
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        100,
    )
    .expect("down selects 读取");
    assert_eq!(vm.scenes().menu().cursor(), 1);

    let before = host.commands.len();
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("the first confirm lists the first slot");
    let diagnostic = vm
        .scenes()
        .menu()
        .diagnostic()
        .expect("the listing is visible")
        .to_owned();
    assert!(diagnostic.contains("no000"), "{diagnostic}");
    assert!(diagnostic.contains("save"), "{diagnostic}");
    assert_eq!(vm.scenes().menu().pending_load(), Some(0));
    assert_eq!(vm.scenes().scene(), &Scene::Title, "listing does not load");
    assert!(
        host.commands[before..].iter().any(
            |command| matches!(command, Command::PutVisual { id, .. } if *id == DIAGNOSTIC_VISUAL_ID)
        ),
        "the listed slot reaches the shared text surface"
    );

    let before = host.commands.len();
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("the second confirm loads the slot");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert_eq!(vm.machine().pc(), pc);
    assert_eq!(vm.machine().script_variable(0), Some(ScriptValue::Integer(7)));
    assert!(
        host.commands[before..].iter().any(
            |command| matches!(command, Command::RemoveVisual { id } if *id == MENU_VISUAL_BASE)
        ),
        "the title layers leave on the load"
    );
}

/// Anchor (negative, design §02.10.10.3): no save is a visible named
/// diagnostic in the Title scene and a named load error; nothing is loaded
/// silently and the session stays alive.
#[test]
fn bishop_rewritten_save_absent_is_named() {
    let pack = save_anchor_pack();
    let assets = save_assets(pack);
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    vm.step(&mut host, InputFrame::default(), 100).expect("menu draw");
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::DOWN,
            ..Default::default()
        },
        100,
    )
    .expect("down selects 读取");
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("confirming 读取 without a save is a diagnostic");
    let diagnostic = vm
        .scenes()
        .menu()
        .diagnostic()
        .expect("the absence is visible")
        .to_owned();
    assert!(diagnostic.contains("no rewritten save"), "{diagnostic}");
    assert!(diagnostic.contains("save"), "{diagnostic}");
    assert_eq!(vm.scenes().menu().pending_load(), None);
    assert_eq!(vm.scenes().scene(), &Scene::Title);

    let error = format!(
        "{:#}",
        vm.load_session(&mut host, 0)
            .expect_err("a missing slot must fail by name")
    );
    assert!(error.contains("holds no save"), "{error}");
    assert!(error.contains("save"), "{error}");
    assert_eq!(vm.scenes().scene(), &Scene::Title, "no state was applied");
}

/// Anchor (negative, design §02.10.10.2): truncated, mis-magicked,
/// mis-schema'd, checksum-broken and variable-count-broken slots fail by name
/// and leave the live session untouched.
#[test]
fn bishop_rewritten_save_corrupt_is_refused_by_name() {
    use crysirror_bishop::save::{decode_session, encode_session};

    let pack = save_anchor_pack();
    let saves = Arc::new(Mutex::new(BTreeMap::new()));
    let assets = save_assets(pack);
    let mut host = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    start_game_to_wait(&mut vm, &mut host);
    vm.save_session(&mut host, 0).expect("the good save exists");
    let good = saves
        .lock()
        .unwrap()
        .get("bishop/rewrite/no000")
        .cloned()
        .expect("the slot was written");

    let mut wrong_magic = good.clone();
    wrong_magic[0] ^= 0xFF;
    let mut wrong_schema = good.clone();
    wrong_schema[8..12].copy_from_slice(&(crysirror_bishop::adapter::SNAPSHOT_SCHEMA + 1).to_le_bytes());
    let mut wrong_checksum = good.clone();
    wrong_checksum[16] ^= 0xFF;
    let mut wrong_payload = good.clone();
    let last = wrong_payload.len() - 1;
    wrong_payload[last] ^= 0xFF;
    let mut wrong_variables = decode_session(&good).expect("the good payload decodes");
    wrong_variables.machine.variables.pop();
    let wrong_variables = encode_session(&wrong_variables).expect("the envelope re-encodes");
    let mut wrong_cursor = decode_session(&good).expect("the good payload decodes");
    wrong_cursor.title_cursor = MENU.len();
    let wrong_cursor = encode_session(&wrong_cursor).expect("the envelope re-encodes");

    let cases = [
        ("truncated", good[..good.len() - 1].to_vec(), "payload length"),
        ("magic", wrong_magic, "magic"),
        ("schema", wrong_schema, "schema"),
        ("checksum", wrong_checksum, "checksum"),
        ("payload", wrong_payload, "payload"),
        ("variables", wrong_variables, "script variables"),
        ("cursor", wrong_cursor, "title selection"),
    ];
    let pc = vm.machine().pc();
    let label = vm.machine().current_label();
    let scene = vm.scenes().scene().clone();
    for (name, bytes, expected) in cases {
        saves
            .lock()
            .unwrap()
            .insert("bishop/rewrite/no000".to_owned(), bytes);
        let error = format!(
            "{:#}",
            vm.load_session(&mut host, 0)
                .expect_err("a corrupt slot must fail by name")
        );
        assert!(error.contains("Bishop rewritten save"), "{name}: {error}");
        assert!(error.contains(expected), "{name}: {error}");
        assert!(error.contains("save"), "{name}: {error}");
        assert_eq!(vm.scenes().scene(), &scene, "{name}: no scene change");
        assert_eq!(vm.machine().pc(), pc, "{name}: no pc change");
        assert_eq!(vm.machine().current_label(), label, "{name}: no label change");
    }
}

/// Anchor (design §02.10.10.3): the script surface is the binding's own. The
/// adapter's save runs the shipped `StoreCommonData` helper, and a boot script
/// that calls the binding directly (before the session booted) or with a
/// non-slot argument fails by name instead of writing a guessed session.
#[test]
fn bishop_rewritten_save_script_binding_maps_to_store() {
    // (a) A boot script without the helper: the adapter refuses to invent it.
    let bare_boot = "boot_seen = 'no save helpers';";
    let assets = vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, bare_boot.as_bytes())]),
        ),
        (SCRIPT_PACK, save_anchor_pack()),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ];
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    start_game_to_wait(&mut vm, &mut host);
    let error = format!(
        "{:#}",
        vm.save_session(&mut host, 0)
            .expect_err("a boot script without the helper cannot save")
    );
    assert!(error.contains("defines no `StoreCommonData`"), "{error}");
    assert!(error.contains("save"), "{error}");

    // (b) The binding records a boot-time OutputData; the first post-boot tick
    // consumes it and refuses it by name (there is no Game session yet), so
    // the request is never dropped silently.
    let saving_boot = format!("{BOOT}\nOutputData( 0, CommonData );\n");
    let assets = vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, saving_boot.as_bytes())]),
        ),
        (SCRIPT_PACK, save_anchor_pack()),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ];
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    let error = format!(
        "{:#}",
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect_err("a boot-time save has no Game session")
    );
    assert!(error.contains("Game scene only"), "{error}");
    assert!(error.contains("save"), "{error}");

    // (c) A non-slot first argument is refused at the binding, not guessed.
    let table_slot_boot = format!("{BOOT}\nOutputData( {{}}, CommonData );\n");
    let assets = vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, table_slot_boot.as_bytes())]),
        ),
        (SCRIPT_PACK, save_anchor_pack()),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ];
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    let error = format!(
        "{:#}",
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect_err("a table slot is not a slot name")
    );
    assert!(error.contains("slot argument is table"), "{error}");
    assert!(error.contains("save"), "{error}");
}

// ---- in-game save entry and playable Game arc (07.2/07.3) ------------------

/// A synthetic program whose `main` loops a timer and a frame wait, so a
/// session left in Game has a live state a quick save can capture and a hot
/// load can replace: `prologue` writes `#time = 0` and jumps to `main`, which
/// steps `#time`, stages the `0x27(0, 5)` operand pair and waits.
fn in_game_save_pack() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(operand(0x03, 1));
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let prologue = code.len();
    code.extend(marker(2));
    code.extend(mov18(3, 1, 0, 0)); // #time = 0
    code.extend(operand(0x03, 3)); // goto main
    let main = code.len();
    code.extend(marker(3));
    code.extend(unary12(0x1B, 3, 1, 1)); // #time += 1
    code.extend(mov18(4, 1, 0, 0)); // arg1 = 0
    code.extend(mov18(4, 2, 0, 5)); // arg2 = 5 frames
    code.push(0x27);
    code.extend(operand(0x03, 3)); // goto main
    let labels = [
        ("boot", 0x00),
        ("title", title as u32),
        ("prologue", prologue as u32),
        ("main", main as u32),
    ];
    build_program_with_tables(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &["#day", "#time"],
    )
}

/// Anchor (07.2): the Game scene has an in-game save/load entry. `F5` commits
/// slot 0 through the script's own helper and the rewritten store without
/// advancing the script; a fresh session in Game starts from its own state and
/// `F9` replaces it with the saved one. Neither key reaches the script.
#[test]
fn bishop_in_game_save_keys_round_trip_the_session() {
    let pack = in_game_save_pack();
    let saves = Arc::new(Mutex::new(BTreeMap::new()));
    let assets = save_assets(pack);
    let mut host = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the game");
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("prologue/main reach the 0x27 wait");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert_eq!(
        vm.machine().script_variable(1),
        Some(ScriptValue::Integer(1)),
        "the first main pass stepped #time"
    );

    // Three more passes: the tick keeps the timer live.
    for _ in 0..3 {
        host.now += 1_000;
        vm.step(&mut host, InputFrame::default(), 100_000)
            .expect("main keeps advancing");
    }
    let saved_time = vm.machine().script_variable(1);
    assert_eq!(saved_time, Some(ScriptValue::Integer(4)));
    let pc = vm.machine().pc();
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: IN_GAME_SAVE_KEY,
            ..Default::default()
        },
        100,
    )
    .expect("F5 commits the slot");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert_eq!(vm.machine().pc(), pc, "the save frame does not advance the script");
    assert!(
        saves.lock().unwrap().contains_key("bishop/rewrite/no000"),
        "the in-game save wrote the adapter slot, not a native save/no### file"
    );

    // A second session enters Game from scratch and hot-loads the slot.
    let mut host2 = FixtureHost::new_with_saves(&assets, saves.clone());
    let mut vm2 = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm2, &mut host2);
    vm2.step(
        &mut host2,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the game");
    vm2.step(&mut host2, InputFrame::default(), 100_000)
        .expect("prologue/main reach the 0x27 wait");
    assert_eq!(
        vm2.machine().script_variable(1),
        Some(ScriptValue::Integer(1)),
        "the fresh session starts from its own prologue"
    );
    vm2.step(
        &mut host2,
        InputFrame {
            buttons_pressed: IN_GAME_LOAD_KEY,
            ..Default::default()
        },
        100,
    )
    .expect("F9 loads the slot in Game");
    assert_eq!(vm2.scenes().scene(), &Scene::Game);
    assert_eq!(vm2.machine().script_variable(1), saved_time);
    assert_eq!(vm2.machine().pc(), pc);
    assert!(vm2.last_error().is_none(), "{:?}", vm2.last_error());

    // A truncated/corrupt slot is refused in-game and leaves the loaded
    // session live: the load validates the envelope before any state changes.
    let mut truncated = saves
        .lock()
        .unwrap()
        .get("bishop/rewrite/no000")
        .cloned()
        .expect("the slot exists");
    truncated.truncate(10);
    saves
        .lock()
        .unwrap()
        .insert("bishop/rewrite/no000".to_owned(), truncated);
    vm2.step(
        &mut host2,
        InputFrame {
            buttons_pressed: IN_GAME_LOAD_KEY,
            ..Default::default()
        },
        100,
    )
    .expect("a corrupt in-game load keeps the session alive");
    assert_eq!(vm2.scenes().scene(), &Scene::Game);
    assert_eq!(vm2.machine().script_variable(1), saved_time);
    assert_eq!(vm2.machine().pc(), pc);
    let error = vm2
        .last_error()
        .expect("the corrupt slot is a visible named diagnostic")
        .to_owned();
    assert!(error.contains("envelope"), "{error}");
    assert!(error.contains("save"), "{error}");
}

/// A synthetic playable arc: `main` displays a line, steps the timer, compares
/// it and calls `morning` on the first pass; `morning` displays two more lines
/// and returns into the loop. Every opcode on the path is a Game-scene
/// operator (0x1d, 0x1b, 0x11, 0x06, 0x09, 0x0a, 0x03) and no label is
/// re-entered through a fresh entry, so a multi-scene advance must not stop.
fn playable_arc_pack() -> Vec<u8> {
    let mut code = marker(0);
    code.extend(operand(0x03, 1));
    let title = code.len();
    code.extend(marker(1));
    code.extend(mov18(4, 1, 1, 0));
    code.push(0x37);
    let prologue = code.len();
    code.extend(marker(2));
    code.extend(mov18(3, 0, 0, 1)); // #day = 1
    code.extend(mov18(3, 1, 0, 0)); // #time = 0
    code.extend(operand(0x03, 3)); // goto main
    let main = code.len();
    code.extend(marker(3));
    code.extend(message_line(0));
    code.extend(unary12(0x1B, 3, 1, 1)); // #time += 1
    code.extend(compare18(0x11, 1, 1)); // #time == 1
    let branch = code.len();
    code.extend([0x06, 0, 0, 0, 0]); // false jump over the call
    code.extend(operand(0x09, 4)); // call morning
    let skip = code.len();
    code.extend(operand(0x03, 3)); // goto main
    let morning = code.len();
    code.extend(marker(4));
    code.extend(message_line(1));
    code.extend(message_line_with_speaker(2, 1));
    code.push(0x0A);
    code[branch + 1..branch + 5].copy_from_slice(&(skip as u32).to_le_bytes());
    let labels = [
        ("boot", 0x00),
        ("title", title as u32),
        ("prologue", prologue as u32),
        ("main", main as u32),
        ("morning", morning as u32),
    ];
    build_program_with_messages(
        b"3.3",
        &code,
        &labels,
        &["title"],
        &["#day", "#time"],
        &["？？？", "ナナコ"],
        &["最初の行です。", "二番目の行です。", "三番目の行です。"],
    )
}

/// Anchor (07.3): advancing Game scenes across the playable BSXScript 3.3
/// opcodes and the script-variable store never yields the `Blocked` stop. The
/// flow crosses `main` -> `morning` -> `main`, the timer and the comparison
/// run, the three lines reach the text surface, and the scene stays `Game`
/// with no recorded failure.
#[test]
fn bishop_game_scenes_advance_without_a_blocked_stop() {
    let pack = playable_arc_pack();
    let assets = save_assets(pack);
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 enters the Game scene");
    // The declared text start sits on `main`'s first 0x1d; the tick that
    // opens it also displays the line.
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    let mut messages = Vec::new();
    let mut last_pc = None;
    let mut labels = BTreeSet::new();
    for _ in 0..40 {
        if vm
            .machine()
            .script_variable(1)
            .is_some_and(|value| matches!(value, ScriptValue::Integer(n) if n >= 2))
            && messages.len() >= 3
        {
            break;
        }
        let input = if vm.machine().message_wait() {
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            }
        } else {
            InputFrame::default()
        };
        vm.step(&mut host, input, 100)
            .expect("the Game tick runs; a stop would become Blocked instead");
        host.now += 16;
        if let Some(label) = vm.machine().current_label() {
            labels.insert(label);
        }
        if let Some(line) = vm.machine().message() {
            if last_pc != Some(line.pc) {
                last_pc = Some(line.pc);
                messages.push((line.index, line.text.clone()));
            }
        }
        assert_eq!(
            vm.scenes().scene(),
            &Scene::Game,
            "a routine playable opcode must not become a Blocked stop"
        );
    }
    let program = vm.machine().program().expect("the program is loaded");
    let main = program.label_named("main").expect("main").id;
    let morning = program.label_named("morning").expect("morning").id;
    assert!(
        labels.contains(&main) && labels.contains(&morning),
        "the flow crossed both labels: {labels:?}"
    );
    assert!(
        messages.iter().any(|(index, _)| *index == 0)
            && messages.iter().any(|(index, _)| *index == 1)
            && messages.iter().any(|(index, _)| *index == 2),
        "the three playable lines reached the text surface: {messages:?}"
    );
    let notes = vm.machine().execution_notes();
    assert!(
        notes.iter().any(|note| note.contains("timer advance")),
        "the 0x1b step ran under the Game policy: {notes:?}"
    );
    assert!(
        notes.iter().any(|note| note.contains("comparison 0x11")),
        "the comparison ran under the Game policy: {notes:?}"
    );
    assert!(vm.last_error().is_none(), "{:?}", vm.last_error());
}

/// Anchor (07.4): the Game→Title route. A right-click in the Game scene clears
/// the game text layers, re-enters the script's own `title` body to its
/// measured handoff and restores the interactive menu; 开始 then starts the
/// game again from the new handoff.
#[test]
fn bishop_game_returns_to_title_and_restarts() {
    let pack = save_anchor_pack();
    let assets = save_assets(pack);
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    start_game_to_wait(&mut vm, &mut host);

    let yielded = vm
        .step(
            &mut host,
            InputFrame {
                buttons_pressed: IN_GAME_MENU_KEY,
                ..Default::default()
            },
            100,
        )
        .expect("the in-game menu returns to Title");
    assert_eq!(yielded, VmYield::WaitUntil(host.now + 16));
    assert_eq!(vm.scenes().scene(), &Scene::Title);
    assert!(
        vm.machine().suspended(),
        "the title body reached its own 0x37 handoff"
    );
    assert!(
        vm.scenes()
            .diagnostics()
            .iter()
            .any(|note| note.contains("returned to Title")),
        "{:?}",
        vm.scenes().diagnostics()
    );

    // The menu is interactive again: its own tick re-prepares the layers and
    // 开始 starts the game from the new handoff.
    vm.step(&mut host, InputFrame::default(), 100)
        .expect("the title menu prepares");
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开始 starts the game again");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    vm.step(&mut host, InputFrame::default(), 100_000)
        .expect("the game flow resumes");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert!(vm.last_error().is_none(), "{:?}", vm.last_error());
}

/// Anchor (07.4): 开场 enters the script's own `opening` label instead of a
/// named dead item; the entry handoff's `op` movie skip stays the movie's
/// named absence.
#[test]
fn bishop_title_opening_enters_the_opening_label() {
    let labels = [
        ("boot", 0x00),
        ("title", 0x0a),
        ("opening", 0x22),
        ("prologue", 0x3f),
        ("staffroll", 0x44),
        ("map_main", 0x5c),
        ("eyecatch_l00", 0x8b),
    ];
    let names = ["title", "op", "staffroll", "custom map", "is animeted #result , 1"];
    let pack = build_program_with_tables(b"3.3", &entry_bodies_program(), &labels, &names, &[]);
    let assets = vec![
        (
            BOOT_ARCHIVE,
            build_bsa(&[(BOOT_SCRIPT, BOOT.as_bytes())]),
        ),
        (SCRIPT_PACK, pack),
        (GRAPHICS_ARCHIVE, graphics_bsa()),
    ];
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    for _ in 0..4 {
        vm.step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            100,
        )
        .expect("down moves to 开场");
    }
    assert_eq!(vm.scenes().menu().cursor(), 4);
    vm.step(
        &mut host,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
        100,
    )
    .expect("开场 enters the opening label");
    assert_eq!(vm.scenes().scene(), &Scene::Game);
    assert_eq!(vm.machine().pc(), 0x22, "the opening label's marker");
    assert!(vm.machine().game_execution());
    assert!(
        vm.scenes()
            .diagnostics()
            .iter()
            .any(|note| note.contains("开场") && note.contains("opening")),
        "{:?}",
        vm.scenes().diagnostics()
    );
}

/// Anchor (07.4): 退出 halts the session cleanly — the scene manager moves to
/// `Quit`, the adapter reports `Halted` and every later step stays halted.
#[test]
fn bishop_title_quit_halts_the_session() {
    let pack = save_anchor_pack();
    let assets = save_assets(pack);
    let mut host = FixtureHost::new(&assets);
    let mut vm = BishopVm::new(CLIENT, config()).expect("the synthetic config validates");
    boot_to_title(&mut vm, &mut host);
    for _ in 0..5 {
        vm.step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::DOWN,
                ..Default::default()
            },
            100,
        )
        .expect("down moves to 退出");
    }
    assert_eq!(vm.scenes().menu().cursor(), 5);
    assert_eq!(
        vm.step(
            &mut host,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
            100,
        )
        .expect("退出 confirms"),
        VmYield::Halted
    );
    assert_eq!(vm.scenes().scene(), &Scene::Quit);
    assert_eq!(
        vm.step(&mut host, InputFrame::default(), 100)
            .expect("a quit session stays halted"),
        VmYield::Halted
    );
}
