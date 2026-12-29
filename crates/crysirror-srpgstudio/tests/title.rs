//! Title/menu frames: the scene the port enters at start-up, the draw calls its
//! scripts make, and the one `host.submit` per frame (task 06.10).
//!
//! The synthetic side drives the port's own frame driver through hand-written
//! script units and a hand-built data section; the gated side reads one retail
//! copy only through `SRPG_CENSUS_GAME` and never writes or copies anything
//! under it. Every fixture byte here is built from the grammar the port
//! documents, not from game data.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crysirror_core::path::VfsPath;
use crysirror_core::service::{
    FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState,
    HostServices, InputFrame, SIMPLE_TEXT_LAYOUT, UploadedImage, buttons,
};
use crysirror_core::state::{ClientId, Command, Limits, SceneState, VisualNode};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory};
use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET,
    VERSION,
};
use crysirror_srpgstudio::crypto::{decrypt_record, derive_data_schedule};

/// The 16-byte key copy a fixture section starts with. The real section carries
/// `system.dat[8..24]`; a fixture only has to be self-consistent.
const MATERIAL: [u8; 16] = [
    0x53, 0x52, 0x50, 0x47, 0x2D, 0x74, 0x69, 0x74, 0x6C, 0x65, 0x2D, 0x66, 0x69, 0x78, 0x74, 0x75,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = utf16(text);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// One name-indexed store: `u32 count`, then `{name_len, UTF-16LE name+NUL,
/// data_len, data}` per record.
fn store(records: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for (name, data) in records {
        let name = utf16z(name);
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
    }
    bytes
}

/// Header with the store run at `HEADER_LEN`, all 35 group entries pointing at
/// the same run.
fn header() -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    for index in 0..GROUP_TABLE_LEN {
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((HEADER_LEN - DATA_BASE) as u32).to_le_bytes());
    }
    let name = utf16z("genndai32W");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// One event command record of type 0 (`MessageShow`, `0x486A60`): the stored
/// index, the type tag, the flag word, the condition flag, the command word,
/// then four words and one text.
fn command(index: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, 0, 0, 0, 0]);
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

/// One event page (data class 501): the list index, the condition flag, then
/// the tagged command list.
fn page(index: u32, commands: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = words(&[index, 0]);
    bytes.extend_from_slice(&(commands.len() as u32).to_le_bytes());
    for command in commands {
        bytes.extend_from_slice(command);
    }
    bytes
}

/// The event record tail after the pages: name text, eight bytes, the event
/// name, one more text, then the word the structural scan requires next.
fn page_list(pages: &[Vec<u8>], event_name: &str) -> Vec<u8> {
    let mut bytes = (pages.len() as u32).to_le_bytes().to_vec();
    for page in pages {
        bytes.extend_from_slice(page);
    }
    bytes.extend_from_slice(&text("record-name"));
    bytes.extend_from_slice(&words(&[1, 2]));
    bytes.extend_from_slice(&text(event_name));
    bytes.extend_from_slice(&text("tail"));
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes
}

/// A plaintext data section: key copy, leading word, then the page list.
fn section() -> Vec<u8> {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&238u32.to_le_bytes());
    let copy = vec![words(&[1, 2, 3, 4]), text("title fixture")];
    bytes.extend_from_slice(&page_list(&[page(0, &[command(0, &copy)])], "fixture-event"));
    bytes
}

/// A whole `data.dts`: header, one store run of script units, then the
/// encrypted section.
fn container(units: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = header();
    bytes.extend_from_slice(&store(units));
    let end = (bytes.len() as u64 - DATA_BASE) as u32;
    bytes[0x14..0x18].copy_from_slice(&end.to_le_bytes());
    let stored = decrypt_record(&derive_data_schedule(), &section()).expect("RC4 is symmetric");
    bytes.extend_from_slice(&stored);
    bytes
}

/// `SDAT` + version + the section's key material.
fn system() -> Vec<u8> {
    let mut bytes = b"SDAT".to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&MATERIAL);
    bytes
}

/// A synthetic installed copy, removed on drop.
struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str, units: &[(&str, &[u8])]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "srpg-title-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("fixture directory");
        std::fs::write(dir.join("data.dts"), container(units)).expect("fixture data.dts");
        std::fs::write(dir.join("system.dat"), system()).expect("fixture system.dat");
        Self { dir }
    }

    fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("data.dts"));
        let _ = std::fs::remove_file(self.dir.join("system.dat"));
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// The published face aliases: every listed engine name resolves to itself,
/// like the Android host's system-face aliases.
struct Faces {
    published: &'static [&'static str],
}

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported(
            "title fixture font registration",
        ))
    }
    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported(
            "title fixture font status",
        ))
    }
    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok(self.published.contains(&name).then(|| name.to_string()))
    }
}

/// A host that applies submitted commands to a shared `SceneState`, records
/// the arrival order and keeps the substitution log, so the title frame is
/// measured on what was submitted.
struct TitleHost {
    clock: u64,
    /// The published face catalogue; `None` is a host without a font library.
    faces: Option<&'static [&'static str]>,
    /// Whether the encoded-image upload exists; the fill asset needs it.
    image_upload: bool,
    /// Every `upload_encoded_image` call: the slot, the logical name, the bytes
    /// and the path the host minted.
    uploads: Vec<(u32, String, Vec<u8>, VfsPath)>,
    logs: Vec<String>,
    scene: SceneState,
    submitted: Vec<Vec<Command>>,
    /// Asset providers the adapter mounted (the sound provider).
    providers: Vec<std::sync::Arc<dyn crysirror_core::vfs::VfsProvider>>,
}

impl Default for TitleHost {
    fn default() -> Self {
        Self {
            clock: 0,
            faces: Some(&["srpg-ui", "srpg-default"]),
            image_upload: false,
            uploads: Vec::new(),
            logs: Vec::new(),
            scene: SceneState::default(),
            submitted: Vec::new(),
            providers: Vec::new(),
        }
    }
}

impl FileSystem for TitleHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for TitleHost {
    fn submit(
        &mut self,
        client: ClientId,
        commands: &[Command],
    ) -> crysirror_core::Result<()> {
        self.scene
            .apply_batch(client, commands, Limits::default())?;
        self.submitted.push(commands.to_vec());
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
    fn font_library(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn FontLibrary>> {
        match self.faces {
            Some(published) => Ok(std::sync::Arc::new(Faces { published })),
            None => Err(crysirror_core::Error::Unsupported(
                "title fixture font catalogue",
            )),
        }
    }
    fn append_log(
        &mut self,
        client: ClientId,
        message: &str,
    ) -> crysirror_core::Result<crysirror_core::service::LogReceipt> {
        self.logs.push(message.to_string());
        Ok(crysirror_core::service::LogReceipt {
            client,
            sequence: self.logs.len() as u64,
        })
    }
    fn mount_asset_provider(
        &mut self,
        _client: ClientId,
        _point: &str,
        provider: std::sync::Arc<dyn crysirror_core::vfs::VfsProvider>,
    ) -> crysirror_core::Result<()> {
        self.providers.push(provider);
        Ok(())
    }
    /// The fill asset path: decode through the crate's shared-decoder route,
    /// so the host's answer (size, opacity) is the decoder's, not the test's.
    fn upload_encoded_image(
        &mut self,
        _client: ClientId,
        id: u32,
        name: &str,
        bytes: &[u8],
    ) -> crysirror_core::Result<UploadedImage> {
        if !self.image_upload {
            return Err(crysirror_core::Error::Unsupported(
                "title fixture encoded image upload",
            ));
        }
        let surface = crysirror_srpgstudio::media::decode_image(
            &crysirror_image::DecoderRegistry::default(),
            bytes,
        )
        .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))?;
        let path = VfsPath::new(
            crysirror_core::path::Mount::Asset,
            &format!("__crysirror/{id}-{}-{}.png", surface.width, surface.height),
        )?;
        let opaque = surface.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        self.uploads
            .push((id, name.to_string(), bytes.to_vec(), path.clone()));
        Ok(UploadedImage {
            path,
            size: [surface.width, surface.height],
            opaque,
        })
    }
    fn storage(
        &mut self,
        _client: ClientId,
    ) -> crysirror_core::Result<std::sync::Arc<dyn crysirror_core::service::ClientStorage>> {
        struct EmptyStorage;
        impl crysirror_core::service::ClientStorage for EmptyStorage {
            fn read(&self, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
                Err(crysirror_core::Error::NotFound)
            }
            fn write_atomic(&self, _path: &VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn remove(&self, _path: &VfsPath) -> crysirror_core::Result<()> {
                Err(crysirror_core::Error::ReadOnly)
            }
            fn list(
                &self,
                _mount: crysirror_core::path::Mount,
                _dir: &str,
            ) -> crysirror_core::Result<Vec<String>> {
                Ok(Vec::new())
            }
        }
        Ok(std::sync::Arc::new(EmptyStorage))
    }
}

impl TitleHost {
    /// Publish only `faces`, so a name outside the list exercises the
    /// substitution path.
    fn with_faces(mut self, faces: &'static [&'static str]) -> Self {
        self.faces = Some(faces);
        self
    }
    /// Implement the fill asset's upload path (default hosts do not have it).
    fn with_image_upload(mut self) -> Self {
        self.image_upload = true;
        self
    }

    /// A host without a font library: a text draw then fails by name.
    fn without_font_catalogue(mut self) -> Self {
        self.faces = None;
        self
    }
    /// Substitution messages the commit appended.
    fn logs(&self) -> &[String] {
        &self.logs
    }
    /// Visuals the scene holds and the number of `PutVisual` commands received.
    fn visuals(&self) -> (&BTreeMap<crysirror_core::state::ObjectId, VisualNode>, usize) {
        let puts = self
            .submitted
            .iter()
            .flatten()
            .filter(|command| matches!(command, Command::PutVisual { .. }))
            .count();
        (self.scene.visuals(), puts)
    }
}

fn spec(dir: &Path) -> ClientSpec {
    serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": dir, "screen": [640, 480]},
    }))
    .expect("client spec")
}

fn empty_input() -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    }
}

/// The unit the synthetic title draws with: Enter/Move/Draw as the engine's
/// `executive-scriptcall.js` declares them, drawing one title line through the
/// graphics manager.
const TITLE_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        manager.drawTextRange(20, 30, 220, 24, 1, 'TITLE', -1, 0xffffff, 255,
            { name: 'srpg-ui', size: 16 });
    }
}
"#;

#[test]
fn srpg_title_scene_draws_after_enter_and_move() -> anyhow::Result<()> {
    // `store` carries UTF-16LE units (the container's own grammar), so the
    // synthetic script is encoded the same way the retail store is.
    let unit = utf16(TITLE_UNIT);
    let fixture = Fixture::new("scene", &[("base\\base-top.js", &unit)]);
    let mut vm = Factory.create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut yields = Vec::new();
    for _ in 0..64 {
        let yielded = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        yields.push(yielded);
        if yielded == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    assert_eq!(
        yields.last(),
        Some(&VmYield::WaitForInput),
        "the title settles and waits for the player: {yields:?}"
    );
    assert!(
        yields.iter().any(|yielded| matches!(yielded, VmYield::WaitUntil(_))),
        "the frame driver hands the host a boundary: {yields:?}"
    );

    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    assert_eq!(diagnostics["scene"], 0, "the stack top is the title: {diagnostics}");
    assert_eq!(diagnostics["scene_entered"], true, "{diagnostics}");

    let (visuals, puts) = host.visuals();
    assert_eq!(visuals.len(), 1, "the title line is on screen: {visuals:?}");
    assert!(puts >= 1, "at least one PutVisual arrived");
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Text(run) => {
            assert_eq!(run.text, "TITLE");
            assert_eq!(run.bounds.x, 20);
            assert_eq!(run.bounds.y, 30);
            assert_eq!(run.bounds.width, 220);
            assert_eq!(run.font, "srpg-ui");
            assert_eq!(run.size_px, 16);
        }
        other => panic!("the title line is text, got {other:?}"),
    }
    println!("title_scene=0");
    println!("title_draws={}", visuals.len());
    Ok(())
}

/// [`TITLE_UNIT`] with the face the manager draw requests.
fn title_unit(font: &str) -> String {
    TITLE_UNIT.replace("'srpg-ui'", &format!("'{font}'"))
}

/// Step `vm` until the title settles on `WaitForInput` or a step fails.
fn settle(vm: &mut dyn VmAdapter, host: &mut TitleHost) -> anyhow::Result<VmYield> {
    let mut last = VmYield::WaitForInput;
    for _ in 0..64 {
        last = vm
            .step(host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        if last == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    Ok(last)
}

/// Boot the synthetic title whose manager draw requests `font`; the fixture
/// stays alive as long as the returned VM drops it.
fn face_vm(name: &str, font: &str) -> anyhow::Result<(Fixture, Box<dyn VmAdapter>)> {
    let unit = utf16(&title_unit(font));
    let fixture = Fixture::new(name, &[("base\\base-top.js", &unit)]);
    let vm = Factory
        .create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok((fixture, vm))
}

/// A published face is drawn verbatim: the fallback only fires when the
/// catalogue has no answer, and a bound name logs no substitution.
#[test]
fn srpg_title_published_face_draws_verbatim() -> anyhow::Result<()> {
    let (_fixture, mut vm) = face_vm("face-published", "srpg-default")?;
    let mut host = TitleHost::default().with_faces(&["srpg-default"]);
    assert_eq!(
        settle(vm.as_mut(), &mut host)?,
        VmYield::WaitForInput,
        "the title settles with the published face"
    );
    let (visuals, _) = host.visuals();
    assert_eq!(visuals.len(), 1, "the title line is on screen: {visuals:?}");
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Text(run) => {
            assert_eq!(run.font, "srpg-default", "the published alias is used verbatim");
            assert_eq!(run.layout_profile, SIMPLE_TEXT_LAYOUT);
        }
        other => panic!("the title line is text, got {other:?}"),
    }
    assert!(
        host.logs().is_empty(),
        "a bound alias logs no substitution: {:?}",
        host.logs()
    );
    println!("title_face=srpg-default");
    Ok(())
}

/// An unpublished face draws with the host `default` face and logs the
/// replacement; the shared layout profile is not touched.
#[test]
fn srpg_title_unpublished_face_falls_back_to_host_default() -> anyhow::Result<()> {
    let (_fixture, mut vm) = face_vm("face-fallback", "srpg-default")?;
    // The Android host publishes the system face `default`, not the engine's
    // name; this is the retail delivery shape.
    let mut host = TitleHost::default().with_faces(&["default"]);
    assert_eq!(
        settle(vm.as_mut(), &mut host)?,
        VmYield::WaitForInput,
        "the unbound face still draws the title"
    );
    let (visuals, _) = host.visuals();
    assert_eq!(visuals.len(), 1, "the title line is on screen: {visuals:?}");
    match &visuals.values().next().expect("one visual").visual {
        crysirror_core::state::Visual::Text(run) => {
            assert_eq!(run.font, "default", "the unbound face uses the host default");
            assert_eq!(
                run.layout_profile, SIMPLE_TEXT_LAYOUT,
                "the advance stays with the shared layout"
            );
        }
        other => panic!("the title line is text, got {other:?}"),
    }
    assert!(
        host.logs().iter().any(|line| line.contains("no published alias")),
        "the substitution is logged, never silent: {:?}",
        host.logs()
    );
    println!("title_face=default");
    Ok(())
}

/// A host without a font library stops the commit by name; nothing is
/// submitted and no face is invented.
#[test]
fn srpg_title_text_without_font_catalogue_fails_by_name() -> anyhow::Result<()> {
    let (_fixture, mut vm) = face_vm("face-missing", "srpg-default")?;
    let mut host = TitleHost::default().without_font_catalogue();
    let error = settle(vm.as_mut(), &mut host)
        .expect_err("a text draw cannot commit without a font library");
    let message = error.to_string();
    assert!(
        message.contains("font catalogue"),
        "the refusal names the missing capability: {message}"
    );
    let (visuals, puts) = host.visuals();
    assert!(visuals.is_empty(), "no visual was fabricated: {visuals:?}");
    assert_eq!(puts, 0, "nothing was submitted");
    println!("title_face=none");
    Ok(())
}

/// The negative anchor: a title hook that reaches an `Open` member stops the
/// frame by name instead of drawing an empty object or empty text.
const OPEN_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        manager.drawTextRange(0, 0, 64, 16, 0, root.queryUI('gamelogo_frame').getName(),
            -1, 0xffffff, 255, { name: 'srpg-ui', size: 16 });
        manager.drawTextRange(0, 0, 64, 16, 0, 'after', -1, 0xffffff, 255,
            { name: 'srpg-ui', size: 16 });
    }
}
"#;

#[test]
fn srpg_title_unanswered_member_fails_with_name() -> anyhow::Result<()> {
    let unit = utf16(OPEN_UNIT);
    let fixture = Fixture::new("open", &[("base\\base-top.js", &unit)]);
    let mut vm = Factory.create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..64 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    let error = last.expect_err("the Open member stops the frame");
    let message = error.to_string();
    assert!(
        message.contains("queryUI"),
        "the failure names the unanswered member: {message}"
    );
    let (visuals, _) = host.visuals();
    assert!(visuals.is_empty(), "no visual was fabricated: {visuals:?}");
    println!("title_unanswered=queryUI");
    Ok(())
}

/// The retail copy, or a named skip when the run has none.
///
/// The gated title/menu tests read one installed copy only through
/// `SRPG_CENSUS_GAME`. Without it the run prints the skip by name and returns
/// `Ok`, so a machine without the copy does not report a green retail path
/// either way.
fn retail_dir_or_skip(what: &str) -> Option<PathBuf> {
    match std::env::var_os("SRPG_CENSUS_GAME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => {
            eprintln!("{what}: SRPG_CENSUS_GAME is not set, skipping");
            None
        }
    }
}

/// The title's published scrollbar state (`title_menu` in the diagnostics).
fn title_menu_of(vm: &dyn VmAdapter) -> anyhow::Result<serde_json::Value> {
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    Ok(diagnostics["title_menu"].clone())
}

/// Boot the retail title and run it to `TitleSceneMode.SELECT`
/// (`scene\scene-title.js:154-158`: the black-in ends, the scrollbar turns
/// active). Returns the VM, the host and the SELECT-state snapshot.
fn retail_title_select(
    dir: &Path,
    what: &str,
) -> anyhow::Result<(Box<dyn VmAdapter>, TitleHost, serde_json::Value)> {
    let mut vm = Factory
        .create(ClientId(1), &spec(dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default().with_image_upload();
    // The title enters SELECT after its black-in; the frame cadence drains
    // here, not at the first WaitForInput (the transition is still running).
    for _ in 0..2048 {
        let menu = title_menu_of(vm.as_ref())?;
        if menu["mode"].as_i64() == Some(2) && menu["active"].as_bool() == Some(true) {
            return Ok((vm, host, menu));
        }
        vm.step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{what}: {error:#}"))?;
        host.clock += 16;
    }
    anyhow::bail!("{what}: the retail title never entered SELECT with the scrollbar active");
}

/// One host tap: the held word runs a drawn frame (the title's direction state
/// reads `root.isInputState`, `singleton-inputcontrol.js:101-173`), the release
/// frame clears the action table. Returns the `title_menu` read after it.
fn tap_title(
    vm: &mut dyn VmAdapter,
    host: &mut TitleHost,
    button: u64,
) -> anyhow::Result<serde_json::Value> {
    let mut pressed = empty_input();
    pressed.buttons_down = button;
    pressed.buttons_pressed = button;
    // The first step schedules the next 16 ms boundary; the second runs the
    // frame with the held word, which is what `getDirectionState` samples.
    vm.step(host, pressed, 64)
        .map_err(|error| anyhow::anyhow!("{error:#}"))?;
    host.clock += 16;
    vm.step(host, pressed, 64)
        .map_err(|error| anyhow::anyhow!("{error:#}"))?;
    host.clock += 16;
    vm.step(host, empty_input(), 64)
        .map_err(|error| anyhow::anyhow!("{error:#}"))?;
    host.clock += 16;
    title_menu_of(vm)
}

/// Run `frames` empty frames.
fn run_frames(
    vm: &mut dyn VmAdapter,
    host: &mut TitleHost,
    frames: u32,
) -> anyhow::Result<()> {
    for _ in 0..frames {
        vm.step(host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        host.clock += 16;
    }
    Ok(())
}

/// Step frames until the committed text set is non-empty and differs from
/// `previous`, returning it (`previous` empty reads the first drawn set).
fn wait_for_text(
    vm: &mut dyn VmAdapter,
    host: &mut TitleHost,
    previous: &[String],
) -> anyhow::Result<Vec<String>> {
    for _ in 0..240 {
        vm.step(host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        host.clock += 16;
        let texts = visual_texts(host);
        if !texts.is_empty() && texts != previous {
            return Ok(texts);
        }
    }
    Ok(visual_texts(host))
}

/// ENTER the NewGame row and run its command flow to the opening event scene.
/// Returns the frame count the flow took after the tap.
fn enter_title_new_game(
    vm: &mut dyn VmAdapter,
    host: &mut TitleHost,
) -> anyhow::Result<u32> {
    let opened = tap_title(vm, host, buttons::ENTER)?;
    anyhow::ensure!(
        opened["mode"].as_i64() == Some(3),
        "ENTER opens the selected command (TitleSceneMode.OPEN): {opened}"
    );
    for frame in 0..1200 {
        let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
        if diagnostics["scene"].as_i64()
            == Some(i64::from(crysirror_srpgstudio::scene::EVENT_SCENE))
        {
            return Ok(frame);
        }
        vm.step(host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        host.clock += 16;
    }
    anyhow::bail!("the NewGame command never reached the opening event scene");
}

/// The title menu is the project's `CommandLayoutType.TITLE` list the stock
/// `CommandMixer.mixCommand` walks (`utility\utility-commandlayout.js:18-67`),
/// not the three commands `_configureTitleItem` pushes: this copy's list
/// carries a fourth `CONFIG` row that the mixer supplies from
/// `BaseTitleCommand` + its screen launcher. The direction keys move the
/// scrollbar's own index (`utility-cursor.js:33-57` over
/// `InputControl.getDirectionState`), and this copy has no
/// `menu_selectCursor` picture (the cursor draw returns on null,
/// `utility-cursor.js:59-66`), so `title_menu` is the honest read of the move.
#[test]
fn srpg_menu_direction_moves_the_title_selection_index() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_menu_direction_moves_the_title_selection_index")
    else {
        return Ok(());
    };
    let (mut vm, mut host, menu) = retail_title_select(&dir, "srpg_menu_direction_moves")?;
    eprintln!("title_menu_select={menu}");
    anyhow::ensure!(
        menu["index"].as_i64() == Some(0),
        "no save file exists, so the first index is NewGame: {menu}"
    );
    anyhow::ensure!(
        menu["count"].as_i64() == Some(4),
        "this copy's TITLE layout carries four commands: {menu}"
    );
    anyhow::ensure!(
        menu["names"]
            == serde_json::json!(["label_0", "label_1", "label_2", "label_3"]),
        "the published names are the project's TITLE layout labels in order: {menu}"
    );
    let down = tap_title(vm.as_mut(), &mut host, buttons::DOWN)?;
    anyhow::ensure!(
        down["index"].as_i64() == Some(1),
        "DOWN moves the scrollbar index to the Continue row: {down}"
    );
    anyhow::ensure!(
        down["names"] == menu["names"],
        "the move keeps the published command list: {down}"
    );
    let up = tap_title(vm.as_mut(), &mut host, buttons::UP)?;
    anyhow::ensure!(
        up["index"].as_i64() == Some(0),
        "UP moves the index back to the NewGame row: {up}"
    );
    println!("title_menu_count={}", up["count"]);
    println!("title_menu_names={}", up["names"]);
    Ok(())
}

/// ENTER on the selected row runs that row's command: `BaseScrollbar.moveInput`
/// turns the frame's BTN1 action into `ScrollbarInput.SELECT`
/// (`base-scrollbar.js:31-37`), `_moveSelect` calls `object.openCommand`
/// (`scene-title.js:163-176`), and the NewGame command's black-out flow ends in
/// `root.getSceneController().newGame()` (`scene-title.js:413-418`), which
/// installs the start map and enters the battle setup / opening event.
#[test]
fn srpg_menu_enter_on_the_default_item_starts_the_new_game() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_menu_enter_on_the_default_item_starts_the_new_game")
    else {
        return Ok(());
    };
    let (mut vm, mut host, menu) =
        retail_title_select(&dir, "srpg_menu_enter_on_the_default_item")?;
    anyhow::ensure!(
        menu["index"].as_i64() == Some(0),
        "the default selection is the NewGame row: {menu}"
    );
    let frames = enter_title_new_game(vm.as_mut(), &mut host)?;
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    anyhow::ensure!(
        diagnostics["scene"].as_i64()
            == Some(i64::from(crysirror_srpgstudio::scene::EVENT_SCENE)),
        "ENTER on the NewGame row installs the start map and enters the event scene; the run \
         stopped at scene {} with title_menu {}",
        diagnostics["scene"],
        diagnostics["title_menu"]
    );
    anyhow::ensure!(
        diagnostics["installed_map"]["index"].as_u64() == Some(1),
        "the installed start map is record +8 index 1: {}",
        diagnostics["installed_map"]
    );
    anyhow::ensure!(
        diagnostics["title_menu"].is_null(),
        "the session left the title behind the event scene: {}",
        diagnostics["title_menu"]
    );
    println!("menu_enter_new_game_scene={}", diagnostics["scene"]);
    println!("menu_enter_new_game_frame={frames}");
    Ok(())
}

/// The disabled Continue row proves the ENTER is the selected command's own
/// gate, not a generic "start the game" key: `TitleCommand.Continue.isSelectable`
/// is `getSaveFileCount() > 0` (`scene-title.js:446-448`), this copy has no
/// save, and `_moveSelect` opens nothing when `isSelectable` is false
/// (`scene-title.js:163-176`).
#[test]
fn srpg_menu_enter_on_the_disabled_continue_item_keeps_the_title() -> anyhow::Result<()> {
    let Some(dir) =
        retail_dir_or_skip("srpg_menu_enter_on_the_disabled_continue_item_keeps_the_title")
    else {
        return Ok(());
    };
    let (mut vm, mut host, _menu) =
        retail_title_select(&dir, "srpg_menu_enter_on_the_disabled_continue")?;
    let down = tap_title(vm.as_mut(), &mut host, buttons::DOWN)?;
    anyhow::ensure!(
        down["index"].as_i64() == Some(1)
            && down["names"][1].as_str() == Some("label_1"),
        "DOWN lands on the Continue row: {down}"
    );
    let after = tap_title(vm.as_mut(), &mut host, buttons::ENTER)?;
    run_frames(vm.as_mut(), &mut host, 120)?;
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    anyhow::ensure!(
        diagnostics["scene"].as_i64() == Some(0),
        "the disabled Continue row must not open the game: ENTER left the session at scene {} \
         (title_menu {})",
        diagnostics["scene"],
        diagnostics["title_menu"]
    );
    anyhow::ensure!(
        diagnostics["installed_map"].is_null(),
        "the disabled Continue row installs no map: {}",
        diagnostics["installed_map"]
    );
    anyhow::ensure!(
        diagnostics["title_menu"]["index"].as_i64() == Some(1),
        "the selection stays on the Continue row that refused to open: {}",
        diagnostics["title_menu"]
    );
    println!("menu_disabled_continue_mode={}", after["mode"]);
    Ok(())
}

/// The story crossing: the opening event's first line is drawn by the event
/// layer, and the next ENTER edge (the select action, `isSelectAction` →
/// `root.isInputAction(BTN1)`) ends the waiting `MessageShow`
/// (`utility-messageview.js:37-46` → `moveMessageAnalyzer`) and the machine
/// advances to the next beat. The line's text is the copy's `0xB140` record
/// (`THE_FIRST_LINE`).
#[test]
fn srpg_story_enter_advances_the_drawn_line() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_story_enter_advances_the_drawn_line") else {
        return Ok(());
    };
    let (mut vm, mut host, _menu) = retail_title_select(&dir, "srpg_story_enter_advances")?;
    enter_title_new_game(vm.as_mut(), &mut host)?;
    let first = wait_for_text(vm.as_mut(), &mut host, &[])?;
    anyhow::ensure!(
        first.iter().any(|text| text == "THE_FIRST_LINE"),
        "the opening event's first line is drawn before the confirm: {first:?}"
    );
    let _ = tap_title(vm.as_mut(), &mut host, buttons::ENTER)?;
    let second = wait_for_text(vm.as_mut(), &mut host, &first)?;
    anyhow::ensure!(
        second != first,
        "ENTER advances the waiting message to its next beat: {first:?} -> {second:?}"
    );
    println!("story_first={first:?}");
    println!("story_second={second:?}");
    Ok(())
}

/// The advance is an edge, not a held key: the engine's action table sets an
/// entry only on the up→down transition (`singleton-inputcontrol.js:43-45`,
/// `root.isInputAction`), so keeping ENTER down after the confirm must not end
/// the next message.
#[test]
fn srpg_story_held_enter_does_not_advance_the_next_line() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_story_held_enter_does_not_advance_the_next_line")
    else {
        return Ok(());
    };
    let (mut vm, mut host, _menu) = retail_title_select(&dir, "srpg_story_held_enter")?;
    enter_title_new_game(vm.as_mut(), &mut host)?;
    let first = wait_for_text(vm.as_mut(), &mut host, &[])?;
    anyhow::ensure!(
        first.iter().any(|text| text == "THE_FIRST_LINE"),
        "the opening event's first line is drawn before the held key: {first:?}"
    );
    // One down transition, then the key stays down: the engine's action table
    // sets BTN1 only on the up→down transition, so only the first frame of the
    // hold may end a message.
    let mut held = empty_input();
    held.buttons_down = buttons::ENTER;
    held.buttons_pressed = buttons::ENTER;
    vm.step(&mut host, held, 64)
        .map_err(|error| anyhow::anyhow!("{error:#}"))?;
    host.clock += 16;
    held.buttons_pressed = 0;
    let mut second = first.clone();
    for _ in 0..240 {
        vm.step(&mut host, held, 64)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        host.clock += 16;
        let texts = visual_texts(&host);
        if !texts.is_empty() && texts != first {
            second = texts;
            break;
        }
    }
    anyhow::ensure!(
        second != first && !second.is_empty(),
        "the down transition drew the next beat before the hold: {first:?} -> {second:?}"
    );
    for _ in 0..120 {
        vm.step(&mut host, held, 64)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
        host.clock += 16;
    }
    let after = visual_texts(&host);
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    anyhow::ensure!(
        after == second,
        "a held ENTER has no new action edge, so the next line stays: {second:?} -> {after:?}"
    );
    anyhow::ensure!(
        diagnostics["scene"].as_i64()
            == Some(i64::from(crysirror_srpgstudio::scene::EVENT_SCENE)),
        "the held key did not end the event scene: scene {}",
        diagnostics["scene"]
    );
    println!("story_held_line={second:?}");
    Ok(())
}

#[test]
fn srpg_title_real_copy_commits_title_frame() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_title_real_copy_commits_title_frame") else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let mut vm = Factory.create(ClientId(1), &spec(&dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..512 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    if let Err(error) = &last {
        anyhow::bail!(
            "the retail title path stops before a frame: {error} (stage C decodes the project \
             UI/text UI/command layout tables and the remaining title members)"
        );
    }
    let (visuals, _) = host.visuals();
    anyhow::ensure!(!visuals.is_empty(), "the retail title frame is empty");
    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    anyhow::ensure!(
        diagnostics["scene"] == 0,
        "the session is on the title: {diagnostics}"
    );
    println!("title_scene=0");
    println!("title_draws={}", visuals.len());
    Ok(())
}

/// Run one VM on `dir` until the title settles, with the step count and the
/// submitted command batches it took to get there.
fn run_title(
    dir: &Path,
) -> anyhow::Result<(Vec<VmYield>, Vec<Vec<Command>>, BTreeMap<crysirror_core::state::ObjectId, VisualNode>)> {
    let mut vm = Factory
        .create(ClientId(1), &spec(dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    let mut yields = Vec::new();
    for _ in 0..64 {
        let yielded = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        yields.push(yielded);
        if yielded == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    let visuals = host.scene.visuals().clone();
    Ok((yields, host.submitted, visuals))
}

#[test]
fn srpg_title_reboot_reaches_same_frame() -> anyhow::Result<()> {
    // The synthetic copy: the same container opened twice runs the same
    // deterministic frame driver, so the submitted batches and the visual set
    // must agree item by item.
    let unit = utf16(TITLE_UNIT);
    let fixture = Fixture::new("reboot", &[("base\\base-top.js", &unit)]);
    let (yields_a, batches_a, visuals_a) = run_title(fixture.dir())?;
    let (yields_b, batches_b, visuals_b) = run_title(fixture.dir())?;
    // Boot slicing is measured in wall time, so the two boots may hand the
    // host a different number of `BudgetExhausted` boundaries; the frame after
    // boot is what has to agree.
    assert_eq!(
        yields_a.last(),
        Some(&VmYield::WaitForInput),
        "the first boot settles at the title: {yields_a:?}"
    );
    assert_eq!(
        yields_b.last(),
        Some(&VmYield::WaitForInput),
        "the second boot settles at the title: {yields_b:?}"
    );
    assert_eq!(
        batches_a, batches_b,
        "the two boots submit the same command batches"
    );
    assert!(!visuals_a.is_empty(), "the title frame drew {visuals_a:?}");
    assert_eq!(
        visuals_a, visuals_b,
        "the two boots commit the same visual set"
    );
    println!("title_scene=0");
    println!("title_draws={}", visuals_a.len());
    Ok(())
}

/// The text runs the last committed frame holds, sorted for comparison.
fn visual_texts(host: &TitleHost) -> Vec<String> {
    let (visuals, _) = host.visuals();
    let mut texts: Vec<String> = visuals
        .values()
        .filter_map(|node| match &node.visual {
            crysirror_core::state::Visual::Text(run) => Some(run.text.clone()),
            _ => None,
        })
        .collect();
    texts.sort();
    texts
}

/// The input-action family the title's `InputControl.isSelectAction` wraps:
/// one unit drawing a line per query, so the committed frame shows which
/// answers were true.
const INPUT_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        if (root.isInputAction(4)) {
            manager.drawTextRange(0, 0, 100, 16, 1, 'ACT-ENTER', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isMouseAction(1)) {
            manager.drawTextRange(0, 16, 100, 16, 1, 'ACT-MOUSE', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isMouseAction(0)) {
            manager.drawTextRange(0, 32, 100, 16, 1, 'ACT-MOVED', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isMouseState(0)) {
            manager.drawTextRange(0, 48, 100, 16, 1, 'STATE-MOVED', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isInputState(4)) {
            manager.drawTextRange(0, 64, 100, 16, 1, 'STATE-ENTER', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isMouseAction(4)) {
            manager.drawTextRange(0, 80, 100, 16, 1, 'ACT-WHEEL-DOWN', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isMouseState(4)) {
            manager.drawTextRange(0, 96, 100, 16, 1, 'STATE-WHEEL-DOWN', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
        if (root.isInputAction(6)) {
            manager.drawTextRange(0, 112, 100, 16, 1, 'ACT-BTN3', -1, 0xffffff, 255,
                { name: 'srpg-ui', size: 16 });
        }
    }
}
"#;

/// One tap answers the next drawn frame even when the host carries no held
/// bit: the Android player sends `onKeyDown`/`onKeyUp` back to back, so the
/// edge arrives in the pressed word alone, joins that frame's held word and is
/// sampled once. The release after the frame clears the actions but keeps the
/// movement state latch, the same asymmetry the device's state and action
/// tables carry. A wheel press latches both its action and its state entry;
/// `InputType.BTN3` (6) has no host surface, so a host key outside the mapped
/// ids stays unanswered.
#[test]
fn srpg_title_input_actions_answer_the_pressed_frame() -> anyhow::Result<()> {
    let unit = utf16(INPUT_UNIT);
    let fixture = Fixture::new("input-actions", &[("base\\base-top.js", &unit)]);
    let mut vm = Factory
        .create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default();
    assert_eq!(
        settle(vm.as_mut(), &mut host)?,
        VmYield::WaitForInput,
        "the title settles before any input"
    );
    assert!(
        visual_texts(&host).is_empty(),
        "no query answers true before input: {:?}",
        visual_texts(&host)
    );

    let mut press = empty_input();
    // SPACE is a host key the engine's InputType table has no entry for; the
    // BTN3 line below proves it stays unanswered.
    press.buttons_pressed = buttons::ENTER | buttons::MOUSE_LEFT | buttons::SPACE;
    press.pointer_x = 5;
    press.pointer_y = 5;
    // The first step after a settle only schedules the next 16 ms boundary.
    let scheduled = vm
        .step(&mut host, press, 64)
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert!(
        matches!(scheduled, VmYield::WaitUntil(_)),
        "the press schedules the next frame: {scheduled:?}"
    );
    host.clock += 16;
    // The drawn frame arrives after the tap's release: no held bit and no
    // pressed word, only the latched edge. The frame itself carries the
    // pointer another cell, so it also holds a movement event.
    let mut press_frame = empty_input();
    press_frame.pointer_x = 6;
    press_frame.pointer_y = 6;
    let pressed_frame = vm
        .step(&mut host, press_frame, 64)
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert!(
        matches!(pressed_frame, VmYield::WaitUntil(_)),
        "the pressed frame commits and keeps the cadence: {pressed_frame:?}"
    );
    assert_eq!(
        visual_texts(&host),
        vec!["ACT-ENTER", "ACT-MOUSE", "ACT-MOVED", "STATE-ENTER", "STATE-MOVED"],
        "the latched tap answers the action family and reads held for one frame"
    );

    // A wheel press with no pointer delta: the action table answers the wheel
    // and the state table latches the same entry; the keyboard/mouse actions of
    // the previous frame are gone because that frame's pressed word is gone.
    let mut wheel = empty_input();
    wheel.buttons_pressed = buttons::WHEEL_DOWN;
    wheel.pointer_x = 6;
    wheel.pointer_y = 6;
    host.clock += 16;
    let wheel_frame = vm
        .step(&mut host, wheel, 64)
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert!(
        matches!(wheel_frame, VmYield::WaitUntil(_)),
        "the wheel frame commits: {wheel_frame:?}"
    );
    assert_eq!(
        visual_texts(&host),
        vec!["ACT-WHEEL-DOWN", "STATE-MOVED", "STATE-WHEEL-DOWN"],
        "the wheel answers its action and latches its state"
    );

    assert_eq!(
        settle(vm.as_mut(), &mut host)?,
        VmYield::WaitForInput,
        "the title settles again after the release"
    );
    assert_eq!(
        visual_texts(&host),
        vec!["STATE-MOVED", "STATE-WHEEL-DOWN"],
        "the release clears the actions and keeps the state latches"
    );
    println!("title_input_queries=8");
    Ok(())
}

/// The fill family the title's transition and the map layer's background
/// reach: a full-area `fill(color)` and a solid `fillRange`, whose alpha steps
/// once so the frame after it is measurable as a re-submission.
const FILL_UNIT: &str = r#"
var tick = 0;

function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    tick++;
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        var manager = root.getGraphicsManager();
        manager.fill(0x0);
        manager.fillRange(10, 20, 100, 24, 0x102030, tick < 2 ? 64 : 128);
    }
}
"#;

/// Boot the synthetic title whose draw unit is `unit`.
fn unit_vm(name: &str, unit: &str) -> anyhow::Result<(Fixture, Box<dyn VmAdapter>)> {
    let unit = utf16(unit);
    let fixture = Fixture::new(name, &[("base\\base-top.js", &unit)]);
    let vm = Factory
        .create(ClientId(1), &spec(fixture.dir()))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    Ok((fixture, vm))
}

/// `fill`/`fillRange` draw through one adapter-owned white texel: a single
/// upload serves every solid range as a tinted `Visual::Sprite`, the frame
/// that changes only the alpha re-submits, and the decoded constant really is
/// the claimed 1×1 opaque white pixel.
#[test]
fn srpg_title_fill_range_draws_tinted_sprites() -> anyhow::Result<()> {
    let (_fixture, mut vm) = unit_vm("fill", FILL_UNIT)?;
    let mut host = TitleHost::default().with_image_upload();
    assert_eq!(
        settle(vm.as_mut(), &mut host)?,
        VmYield::WaitForInput,
        "the fill frame settles once the alpha stops stepping"
    );
    assert_eq!(
        host.uploads.len(),
        1,
        "one upload serves every frame: {:?}",
        host.uploads.iter().map(|upload| &upload.1).collect::<Vec<_>>()
    );
    let (id, name, bytes, asset) = &host.uploads[0];
    assert_eq!(*id, 0x5346_4C00, "the fill asset slot");
    assert!(name.ends_with(".png"), "the shared PNG decoder is selected by the name: {name}");
    // The uploaded bytes decode through the same shared route the runtime
    // host uses: 1×1, opaque, white.
    let surface = crysirror_srpgstudio::media::decode_image(
        &crysirror_image::DecoderRegistry::default(),
        bytes,
    )?;
    assert_eq!((surface.width, surface.height), (1, 1), "the fill texel is 1×1");
    assert_eq!(surface.rgba, [255, 255, 255, 255], "the fill texel is opaque white");

    let (visuals, puts) = host.visuals();
    assert_eq!(visuals.len(), 2, "the screen fill and the range are on screen: {visuals:?}");
    assert!(puts >= 2, "the alpha step re-submitted the visuals: {puts}");
    let mut bounds: Vec<(i32, i32, u32, u32, [u8; 4], String)> = visuals
        .values()
        .map(|node| match &node.visual {
            crysirror_core::state::Visual::Sprite(sprite) => (
                sprite.bounds.x,
                sprite.bounds.y,
                sprite.bounds.width,
                sprite.bounds.height,
                sprite.tint.0,
                sprite.asset.relative().to_string(),
            ),
            other => panic!("a fill is a tinted sprite, got {other:?}"),
        })
        .collect();
    bounds.sort();
    assert_eq!(
        bounds,
        vec![
            // `fill(0x0)`: the whole game area, opaque black.
            (0, 0, 640, 480, [0, 0, 0, 255], asset.relative().to_string()),
            // `fillRange(10, 20, 100, 24, 0x102030, 128)`.
            (10, 20, 100, 24, [0x10, 0x20, 0x30, 128], asset.relative().to_string()),
        ],
        "the call colour is the sprite tint and the call rect is its bounds"
    );
    println!("title_fill=2");
    Ok(())
}

/// The named negative anchor: without the encoded-image upload the first fill
/// stops the frame by name, and nothing is submitted.
#[test]
fn srpg_title_fill_without_image_upload_fails_by_name() -> anyhow::Result<()> {
    let (_fixture, mut vm) = unit_vm("fill-no-upload", FILL_UNIT)?;
    let mut host = TitleHost::default();
    let error = settle(vm.as_mut(), &mut host)
        .expect_err("the fill asset needs the encoded-image upload");
    let message = error.to_string();
    assert!(
        message.contains("fill asset upload"),
        "the refusal names the missing step: {message}"
    );
    let (visuals, puts) = host.visuals();
    assert!(visuals.is_empty(), "no visual was fabricated: {visuals:?}");
    assert_eq!(puts, 0, "nothing was submitted");
    println!("title_fill=no-upload");
    Ok(())
}

/// A zero-extent range has no `Visual` shape: it fails by name at the call,
/// like a zero-extent text range.
#[test]
fn srpg_title_fill_range_zero_extent_fails_by_name() -> anyhow::Result<()> {
    const ZERO_UNIT: &str = r#"
function ScriptCall_Enter(sceneType, commandType) {
    return 0;
}

function ScriptCall_Move(sceneType, commandType) {
    return 800;
}

function ScriptCall_Draw(sceneType, layerNumber, commandType) {
    if (layerNumber === 1) {
        root.getGraphicsManager().fillRange(0, 0, 0, 24, 0xffffff, 255);
    }
}
"#;
    let (_fixture, mut vm) = unit_vm("fill-zero", ZERO_UNIT)?;
    let mut host = TitleHost::default().with_image_upload();
    let error = settle(vm.as_mut(), &mut host).expect_err("a zero width has no Visual shape");
    let message = error.to_string();
    assert!(
        message.contains("zero extent"),
        "the refusal names the shape rule: {message}"
    );
    assert!(host.uploads.is_empty(), "the frame fails before any upload");
    println!("title_fill=zero-extent");
    Ok(())
}

/// The gated retail continuation: holding Enter leaves the title's straight
/// flow and the black-in transition draws its full-game-area `fillRange`
/// every frame. The test pins that the solid range reaches the host through
/// the shared sprite path on the retail copy and records where the path stops
/// after it (a named stop is reported, never silently green).
///
/// The default entry's action calls `SceneController.newGame`, which installs
/// start map `1` and enters `SceneType.BATTLESETUP`; the entry stores the two
/// session words the port models, answers the map, unit and class members the
/// battle-setup entry reads, and names the unit member it cannot back instead
/// of drawing a battle-setup frame from invented fields
/// (the map object's `IScriptMapInfo` layer; see `crate::map_list`).
#[test]
fn srpg_title_real_copy_enter_draws_the_transition_fill() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_title_real_copy_enter_draws_the_transition_fill")
    else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let mut vm = Factory
        .create(ClientId(1), &spec(&dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default().with_image_upload();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..512 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    if let Err(error) = &last {
        anyhow::bail!("the retail title path stops before the Enter press: {error}");
    }
    // The stock title spends its first frames in the demo straight flow; the
    // select action ends it (`DemoFlowEntry.moveBackFlowEntry` reads
    // `InputControl.isSelectAction`), the released frames carry the black-in
    // (`SystemTransition`, state only in the port), and the scrollbar then
    // becomes active. One pressed frame, then a released hold, covers both
    // stages.
    let mut press = empty_input();
    press.buttons_down = buttons::ENTER;
    press.buttons_pressed = buttons::ENTER;
    let mut frames = 0u32;
    let step = |vm: &mut Box<dyn VmAdapter>,
                    host: &mut TitleHost,
                    input: InputFrame,
                    frames: &mut u32|
     -> Option<String> {
        match vm.step(host, input, 64) {
            Ok(_) => {
                *frames += 1;
                host.clock += 16;
                None
            }
            Err(error) => Some(format!("{error:#}")),
        }
    };
    // The scheduling step, then the pressed frame itself.
    let mut stop = step(&mut vm, &mut host, press, &mut frames);
    for index in 0..64 {
        if stop.is_some() {
            break;
        }
        let input = if index == 0 { press } else { empty_input() };
        stop = step(&mut vm, &mut host, input, &mut frames);
    }
    // The second press opens the default entry (NewGame while no save
    // exists); its black-out runs `FadeTransition.drawTransition` →
    // `fillRange` at the full game area every frame.
    let mut held = empty_input();
    held.buttons_down = buttons::ENTER;
    if stop.is_none() {
        stop = step(&mut vm, &mut host, press, &mut frames);
    }
    for _ in 0..600 {
        if stop.is_some() {
            break;
        }
        stop = step(&mut vm, &mut host, held, &mut frames);
    }
    // Every submitted batch: the full-game-area fill must appear through the
    // uploaded fill asset, with the transition's alpha carried as the tint.
    let fill_asset = host
        .uploads
        .first()
        .map(|upload| upload.3.relative().to_string());
    let mut fill_alphas: Vec<u8> = host
        .submitted
        .iter()
        .flatten()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                crysirror_core::state::Visual::Sprite(sprite)
                    if Some(&sprite.asset.relative().to_string()) == fill_asset.as_ref()
                        && sprite.bounds.x == 0
                        && sprite.bounds.y == 0
                        && sprite.bounds.width == 640
                        && sprite.bounds.height == 480 =>
                {
                    Some(sprite.tint.0[3])
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    anyhow::ensure!(
        !fill_alphas.is_empty(),
        "the held Enter never drew the transition fill (frames={frames}, stop={stop:?})"
    );
    let fill_uploads = host
        .uploads
        .iter()
        .filter(|upload| Some(&upload.3.relative().to_string()) == fill_asset.as_ref())
        .count();
    anyhow::ensure!(
        fill_uploads == 1,
        "the retail transition fill re-uploaded its asset {fill_uploads} time(s) (all uploads: {})",
        host.uploads.len()
    );
    fill_alphas.sort_unstable();
    fill_alphas.dedup();
    println!("title_enter_frames={frames}");
    println!("title_fill_alphas={fill_alphas:?}");
    match &stop {
        Some(stop) => {
            let first = stop.lines().next().unwrap_or("");
            println!("title_stop={first}");
            // A stop must name the member or data it misses, not surface as an
            // un-attributed script TypeError from a missing native member.
            anyhow::ensure!(
                !stop.contains("not a callable function"),
                "the retail path stopped on an unattributed member lookup: {stop}"
            );
            // The stop sits inside `ScriptCall_Enter` for scene 3: `newGame`
            // installed the start map and the reset stack entered BATTLESETUP;
            // the entry passes the map-info size cells, the map's empty custom
            // object and the two session words (`setStartEndType`,
            // `setMapBoundaryValue`), answers the enemy list's measured count
            // *and* its class-0 element (a unit object over the record's own
            // cells), reads the unit's parameters (`getParamValue`) and empty
            // item slots (`getItem`), answers the class's parameter bonus
            // through the decoded class list (`getClass` -> `getParameterBonus`
            // -> `getAssistValue`), answers the unit's
            // `getSkillReferenceList` -> `getTypeCount` (the record's `+0x144`
            // list is empty, so the entry's skill loop runs zero times), answers
            // the class's `getSkillReferenceList` -> `getTypeCount` (the class
            // record's `+0x58` list is empty on record 0, the class the enemy's
            // `+0x54` id resolves to), answers the unit's `getTurnStateList` ->
            // `getCount` (the record's `+0x24C` `0x271D` turn-state list is
            // created empty by the initializer and the map walk never fills it,
            // so `_pushObjectSkill`'s state loop runs zero times), resolves the
            // `ObjectType.TERRAIN` arm's cell through the loaded chip/terrain
            // tables (`0x43D8E0` -> `0x403990` -> `0x48ED80`), and enters the
            // unit parameter read: `FusionControl.getLastValue` asks
            // `getFusionData()` (null from the `+0x278` sentinel) and then
            // `getFusionAttackData()` (null from the `+0x1BC` sentinel),
            // `MetamorphozeControl.getLastValue` asks `getMetamorphozeData()`
            // (null from the `+0x280` sentinel), and the custom script's
            // `_checkUnitParameter` override (`OT_AddStatus\UnitEP.js`,
            // `OT_SetNowEP`/`OT_SetMaxEP`) writes through `unit.custom` (the
            // record's empty `+0x134` text, so the empty object answers), and
            // the EP pass's `OT_isEPCustom` then reads `unit.getClass().custom`,
            // which the class object does not declare. A run that stopped
            // anywhere else did not reach the scene the newGame branch selects.
            anyhow::ensure!(
                stop.contains("ScriptCall_Draw"),
                "the stop is the BATTLESETUP frame's Draw, not a later scene: {first}"
            );
            // The walk answers every member on the entry chain — sentinel
            // getters, custom properties, the save manager's checkpoint, the
            // project block's measured map-common list and the opening event
            // element/page — and the page's 0x579 (VICTORYMAP) command now
            // starts the event machine, so `ScriptCall_Enter` COMPLETES. The
            // scene then runs its first frame; its `ScriptCall_Draw` crosses
            // the host member `root.drawFadeLight` (accepted with its renderer
            // open) and stops at `session.drawUnitSet`, the unit renderer
            // `0x43DF90` → `0x404190`: the port measures the walk, the
            // placement (`cell * chip-size - scroll + slide`) and the unit
            // chip lookup `0x48E660` over `[0x503270]+0x4D0`, and names the
            // class-`0x12C` chip block this copy's section does not carry.
            anyhow::ensure!(
                stop.contains("drawUnitSet"),
                "the BATTLESETUP entry completes and the first frame's Draw \
                 stops at drawUnitSet: {first}"
            );
            anyhow::ensure!(
                stop.contains("[0x503270]+0x4D0"),
                "the drawUnitSet stop names the unit chip graphics block: {first}"
            );
        }
        None => println!("title_stop=none"),
    }
    Ok(())
}

/// The Enter continuation ends in `SceneController.newGame`'s start-map branch:
/// `0x418A50` looks project `+0x374` up in the project map list, `0x418E00`
/// installs the record, the stack resets to `SceneType.BATTLESETUP` (3) and
/// `0x46EF50(3, -1)` runs `ScriptCall_Enter(3, -1)`.
///
/// The two facts the driver leaves behind are observable without a log line:
/// the scene stack's top is 3 and `Session::installed_map` carries the retail
/// record (`+8` index 1, `25x18`, name `OP`). The entry then answers the map's
/// size cells, the map's empty custom object, the two session words
/// (`setStartEndType`, `setMapBoundaryValue`), the enemy list's measured count
/// (`session.getEnemyList` -> the record's `+0x228`, `sub_lists[3]` = 1 on this
/// copy) and that list's one class-0 element as a unit object over the record's
/// cells. The class object answers its base parameter bonus from the class list
/// (`getClass` -> `getParameterBonus` -> `getAssistValue`), the unit answers its
/// `getSkillReferenceList` -> `getTypeCount` (the record's `+0x144` id list is
/// empty, so `_pushSkillValue`'s loop runs zero times), the class answers the
/// same member (the class record's `+0x58` id list is empty on record 0), the
/// unit answers `getTurnStateList` -> `getCount` (the record's `+0x24C`
/// `0x271D` turn-state list is created empty and the map walk never fills it),
/// and the entry stops at the `ObjectType.TERRAIN` arm: `PosChecker` forwards
/// to `session.getTerrainFromPos(x, y, true)`, which the port declares with its
/// native null arms and refuses for the enemy's (10, 9) cell because the
/// class-`0x12C` chip lists at `[0x503270]+0x490`/`+0x4D0` and the terrain
/// tables at `+0x210`/`+0x214` behind `0x48ED80` are undecoded.
#[test]
fn srpg_title_real_copy_enter_installs_the_start_map_and_enters_battle_setup() -> anyhow::Result<()> {
    let Some(dir) =
        retail_dir_or_skip("srpg_title_real_copy_enter_installs_the_start_map_and_enters_battle_setup")
    else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let mut vm = Factory
        .create(ClientId(1), &spec(&dir))
        .map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let mut host = TitleHost::default().with_image_upload();
    let mut last = Ok(VmYield::WaitForInput);
    for _ in 0..512 {
        last = vm
            .step(&mut host, empty_input(), 64)
            .map_err(|error| anyhow::anyhow!("{error:?}"));
        match &last {
            Ok(VmYield::WaitForInput) => break,
            Ok(_) => host.clock += 16,
            Err(_) => break,
        }
    }
    if let Err(error) = &last {
        anyhow::bail!("the retail title path stops before the Enter press: {error}");
    }
    // The same two Enter presses the transition-fill test drives: the first
    // ends the demo straight flow, the second opens the default entry.
    let mut press = empty_input();
    press.buttons_down = buttons::ENTER;
    press.buttons_pressed = buttons::ENTER;
    let mut stop: Option<String> = None;
    for index in 0..64 {
        let input = if index == 0 { press } else { empty_input() };
        match vm.step(&mut host, input, 64) {
            Ok(_) => host.clock += 16,
            Err(error) => {
                stop = Some(format!("{error:#}"));
                break;
            }
        }
    }
    let mut held = empty_input();
    held.buttons_down = buttons::ENTER;
    for _ in 0..600 {
        if stop.is_some() {
            break;
        }
        match vm.step(&mut host, held, 64) {
            Ok(_) => host.clock += 16,
            Err(error) => {
                stop = Some(format!("{error:#}"));
                break;
            }
        }
    }
    // The entry and the frame loop run clean: the draw family resolves through
    // the port's shared draw state (the battle map's chips and the units'
    // char-chip cells both commit through it), so no member refuses and the
    // retail battle setup keeps its cadence.
    match &stop {
        Some(text) => {
            let first = text.lines().next().unwrap_or("");
            println!("battle_setup_stop={first}");
            anyhow::bail!("the BATTLESETUP frame loop must run clean: {first}");
        }
        None => println!("battle_setup_stop=none"),
    }
    // The size members and the map's empty custom object answer, so
    // `CurrentMap.prepareMap` finishes and `_completeSceneMemberData`
    // (`scene\scene-battlesetup.js:106`) stores the two session words, builds
    // the straight flows and enters `OpeningEventFlowEntry`; its
    // `_checkUnitParameter` walks `FilterControl.getAliveListArray`, which gets
    // the enemy list's one element as a unit object (`getAliveState` and
    // `getUnitStyle().getFusionParent()` answer from the record's own cells),
    // then `_resetUnit` -> `UnitProvider.setupFirstUnit` ->
    // `MapHpControl.updateHp` -> `ParamBonus.getMhp(unit)` walks the unit's
    // items (all twenty runtime slots are null, `0x475FDF..0x476005`) and its
    // eleven parameter words (`+0xC..+0x34`), adds the class's base parameter
    // bonus (`unit.getClass().getParameterBonus().getAssistValue(type)` over the
    // decoded class list), and then asks the unit's `getSkillReferenceList`
    // (`singleton\singleton-skillcontrol.js` `_pushObjectSkill` ->
    // `_pushSkillValue`): the member answers the `IScriptReferenceList` the
    // class-0 constructor builds at `element+0x1B4`, its `getTypeCount`
    // (`0x428220`) counts the record's `+0x144` id list (empty on this enemy),
    // so the loop runs zero times. The `ObjectType.CLASS` arm then answers the
    // same member on the class object (the port serves the `+0x154` list over
    // the class record's `+0x58` id list, which is empty on record 0), the
    // `ObjectType.STATE` arm asks `unit.getTurnStateList()` and its `getCount`
    // answers 0 (the record's `+0x24C` `0x271D` turn-state list is created
    // empty by the initializer `0x474A60` and the map walk never fills it), so
    // the state loop runs zero times, and the `ObjectType.TERRAIN` arm's cell
    // resolves through the loaded class-`0x12C` chip lists at
    // `[0x503270]+0x490`/`+0x4D0` and the terrain tables at `+0x210`/`+0x214`
    // (`0x43D8E0` -> `0x403990` -> `0x48ED80`). The walk then enters the unit
    // parameter read: `FusionControl.getLastValue` asks `getFusionData()` (null
    // from the `+0x278` sentinel) and `getFusionAttackData()` (null from the
    // `+0x1BC` sentinel), `MetamorphozeControl.getLastValue` asks
    // `getMetamorphozeData()` (null from the `+0x280` sentinel), and the custom
    // script's `_checkUnitParameter` override (`OT_AddStatus\UnitEP.js`) runs
    // its EP pass: `OT_SetMaxEP`/`OT_SetNowEP` write through `unit.custom` (the
    // empty object the record's empty `+0x134` text builds), both custom
    // properties answer, the save manager's `setTemporaryInterruptionData`
    // answers (this copy's `ScriptErrorTerminate=0` closes the native gate, a
    // no-op either way), and the walk advances into
    // `EventCommonArray.createArray`'s second arm: `root.getBaseScene()` is 3
    // (the newGame reset), so `session.getMapCommonEventList()` runs. The
    // member is live natively (`0x43D5B0` answers slot `+0x1C` of the 0x45A960
    // array built from `[0x503270]+0xB0`); the port decodes the project list
    // (3 records, none OPENING — the caller's filter yields nothing), so the
    // entry proceeds to the start map's opening event list, whose class-0x1F4

    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    println!("battle_setup_scene={}", diagnostics["scene"]);
    println!("battle_setup_installed_map={}", diagnostics["installed_map"]);
    // The entry completes and the opening event starts, so the stack has
    // advanced from BATTLESETUP into the event scene (0x0A).
    println!("battle_setup_scene_command={}", diagnostics["scene_command"]);
    anyhow::ensure!(
        diagnostics["scene"].as_i64() == Some(i64::from(
            crysirror_srpgstudio::scene::EVENT_SCENE
        )),
        "the driver left the scene stack on the opening event scene: {}",
        diagnostics["scene"]
    );
    // The event scene's running command is the measured opening page command
    // (type 0 on this copy's start event).
    anyhow::ensure!(
        diagnostics["scene_command"].as_i64() == Some(0),
        "the pushed event record runs its measured opening command (type 0): {}",
        diagnostics["scene_command"]
    );
    let map = &diagnostics["installed_map"];
    anyhow::ensure!(
        map["index"].as_u64() == Some(1),
        "the installed start map is record +8 index 1: {map}"
    );
    anyhow::ensure!(
        (map["width"].as_u64(), map["height"].as_u64()) == (Some(25), Some(18)),
        "the installed start map is the retail 25x18 record: {map}"
    );
    anyhow::ensure!(
        map["name"].as_str() == Some("OP"),
        "the installed start map is the retail OP record: {map}"
    );
    Ok(())
}

/// A hand-built chip sheet: `cells` cells of 32x32, each filled with one
/// distinct RGBA colour so a committed crop proves which cell it is.
fn chip_sheet(id: u32, name: &str, cells: [u32; 2]) -> crysirror_srpgstudio::draw::ChipSheet {
    let width = cells[0] * 32;
    let height = cells[1] * 32;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let cell = (y / 32) * cells[0] + (x / 32);
            let seed = id.wrapping_mul(31).wrapping_add(cell);
            rgba.extend_from_slice(&[
                (seed & 0xFF) as u8,
                ((seed >> 8) & 0xFF) as u8,
                ((seed >> 16) & 0xFF) as u8,
                0xFF,
            ]);
        }
    }
    crysirror_srpgstudio::draw::ChipSheet {
        id,
        name: name.to_string(),
        width,
        height,
        rgba,
    }
}

/// One map record over hand-built cell words; every other field is the empty
/// record's.
fn chip_map(width: u32, height: u32, cells: Vec<u32>, cells_second: Vec<u32>) -> crysirror_srpgstudio::map_list::MapRecord {
    crysirror_srpgstudio::map_list::MapRecord {
        index: 1,
        width,
        height,
        sortie_max: 0,
        sortie_positions: vec![],
        chapter: 0,
        battle_setup_displayable: 0,
        map_type: 0,
        map_scroll: 0,
        cells,
        cells_second,
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0,
        name: "chip fixture".to_string(),
        description: String::new(),
        sub_lists: [0; 6],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0,
        ..chip_map_defaults()
    }
}

/// The map-record fields [`chip_map`] leaves at their empty/zero value.
fn chip_map_defaults() -> crysirror_srpgstudio::map_list::MapRecord {
    crysirror_srpgstudio::map_list::MapRecord {
        index: 0,
        width: 0,
        height: 0,
        sortie_max: 0,
        sortie_positions: Vec::new(),
        chapter: 0,
        color_id: 0,
        battle_setup_displayable: 0,
        map_type: 0,
        map_scroll: 0,
        fixed_background: (0, crysirror_srpgstudio::sound::UNSET_REFERENCE),
        cells: Vec::new(),
        cells_second: Vec::new(),
        tile_text: String::new(),
        custom_script: String::new(),
        kind: 0,
        style: 0x20000,
        name: String::new(),
        description: String::new(),
        sub_lists: [0; 6],
        place_units: [Vec::new(), Vec::new(), Vec::new()],
        tail_events: [0; 6],
        events: Default::default(),
        local_switches: Vec::new(),
        reinforcements: Vec::new(),
        force_sorties: Vec::new(),
        sortie_aggregation: Vec::new(),
        victory_conditions: Vec::new(),
        defeat_conditions: Vec::new(),
        shop_data: Vec::new(),
        tail_units: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        music_handles: crysirror_srpgstudio::map_list::DEFAULT_MUSIC_HANDLES,
        end: 0,
    }
}

/// `drawMapSet`'s committed visual set on a synthetic map: the measured slice
/// arithmetic (`0x4068B0`: source cell column low byte, row next byte, times
/// the 32-pixel chip), the selector routing (`2`/`3` to the map chip set, only
/// the odd selectors skipped on the second pass, `4`/`5` drawing nothing, `0`/
/// `1` naming the uninstalled unit set) and one sprite per placement over its
/// cell rect — stable across two identical frames.
#[test]
fn srpg_session_draw_map_set_commits_the_chip_visuals() -> anyhow::Result<()> {
    use crysirror_core::state::Rect;
    use crysirror_srpgstudio::draw::{ChipPlacement, DrawState};

    let sheets = vec![chip_sheet(0, "sheet_outdoor", [2, 2]), chip_sheet(30, "sheet_indoor", [2, 2])];
    let record = chip_map(
        3,
        2,
        vec![
            0x2000_0000, // (0,0) chip 0 family, source (0,0)
            0x2000_0001, // (1,0) chip 0 family, source (1,0)
            0x201E_0100, // (2,0) chip 30 family, source (0,1)
            0x4000_0000, // (0,1) selector 4 draws nothing
            0x3000_0000, // (1,1) selector 3 draws, second pass skips
            0x1000_0000, // (2,1) selector 1 searches the uninstalled unit set
        ],
        vec![0x3000_0000; 6],
    );
    let mut draw = DrawState::new([96, 64]);
    draw.set_map_chip_size(crysirror_srpgstudio::map_chip::DEFAULT_CHIP_SIZE);
    draw.install_chip_sheets(Some(sheets));
    draw.begin_frame();
    let plan = draw.draw_map_chips(&record)?;
    assert_eq!(
        plan.placements,
        vec![
            ChipPlacement {
                sheet: 0,
                source: Rect { x: 0, y: 0, width: 32, height: 32 },
                bounds: Rect { x: 0, y: 0, width: 32, height: 32 },
            },
            ChipPlacement {
                sheet: 0,
                source: Rect { x: 32, y: 0, width: 32, height: 32 },
                bounds: Rect { x: 32, y: 0, width: 32, height: 32 },
            },
            ChipPlacement {
                sheet: 30,
                source: Rect { x: 0, y: 32, width: 32, height: 32 },
                bounds: Rect { x: 64, y: 0, width: 32, height: 32 },
            },
            ChipPlacement {
                sheet: 0,
                source: Rect { x: 0, y: 0, width: 32, height: 32 },
                bounds: Rect { x: 32, y: 32, width: 32, height: 32 },
            },
        ],
        "the first pass draws in row-major order with the measured slices"
    );
    assert_eq!(plan.missing_sheets, vec![0], "selector 1 names the unit set");
    assert_eq!(plan.second_pass_skipped, 6, "the second array's selector 3 skips");
    assert_eq!(plan.undefined_selectors, 0);
    assert_eq!(plan.out_of_sheet, 0);

    let mut host = TitleHost::default().with_image_upload();
    let mut draw = draw;
    assert!(draw.commit(&mut host, ClientId(1))?);
    assert_eq!(host.uploads.len(), 3, "one crop per distinct (sheet, source)");
    let (visuals, puts) = host.visuals();
    assert_eq!(puts, 4, "one sprite per placement");
    let mut rects: Vec<(i32, i32)> = visuals
        .values()
        .map(|node| match &node.visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                assert_eq!(sprite.bounds.width, 32);
                assert_eq!(sprite.bounds.height, 32);
                (sprite.bounds.x, sprite.bounds.y)
            }
            other => panic!("a chip cell is a sprite, got {other:?}"),
        })
        .collect();
    rects.sort();
    assert_eq!(rects, vec![(0, 0), (32, 0), (32, 32), (64, 0)]);
    let ids: Vec<_> = visuals.keys().copied().collect();
    let first_frame = visuals.clone();

    // A second identical frame commits no command: the visual set is stable.
    draw.begin_frame();
    draw.draw_map_chips(&record)?;
    assert!(!draw.commit(&mut host, ClientId(1))?, "an identical frame is a no-op");
    assert_eq!(host.uploads.len(), 3, "the crops are cached across frames");
    let (again, _) = host.visuals();
    assert_eq!(again, &first_frame, "the ids and nodes do not move");
    assert_eq!(ids, again.keys().copied().collect::<Vec<_>>());
    println!("map_set_placements=4 map_set_uploads=3");
    Ok(())
}

/// The retail start map through the real `session.drawMapSet`: the runtime
/// pool's seven sheets install, map state 0 gates the draw, and the OP record's
/// 25x18 cells commit a non-empty sprite set that is stable on the next frame.
#[test]
fn srpg_session_draw_map_set_real_copy_start_map() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_session_draw_map_set_real_copy_start_map") else {
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let system = std::fs::read(dir.join("system.dat"))?;
    let material = crysirror_srpgstudio::crypto::record_material(&system)?;
    let mut file = std::fs::File::open(dir.join("data.dts"))?;
    let header = crysirror_srpgstudio::archive::sdts::read_header(&mut file)?;
    let plaintext = crysirror_srpgstudio::archive::sdts::read_data_section(
        &mut file,
        &header,
        Some(&derive_data_schedule()),
    )?;
    let section = crysirror_srpgstudio::event::DataSection::open(plaintext, &material)?;
    let list = crysirror_srpgstudio::map_list::decode(&section, 0x524)?;
    let record = list
        .record_with_index(1)
        .ok_or_else(|| anyhow::anyhow!("the retail start map (index 1) walks"))?
        .clone();

    let pool = std::fs::read(dir.join("runtime.rts"))?;
    let sheets = crysirror_srpgstudio::map_chip::decode(&pool)?;
    let summary: Vec<(u32, String, u32, u32)> = sheets
        .iter()
        .map(|sheet| (sheet.id, sheet.name.clone(), sheet.width, sheet.height))
        .collect();
    println!("map_chip_sheets={summary:?}");
    anyhow::ensure!(sheets.len() == 7, "the pool's set-A slot 0 carries seven sheets");
    anyhow::ensure!(
        summary
            == vec![
                (0, "sheet_outdoor".to_string(), 320, 1408),
                (30, "sheet_indoor".to_string(), 288, 832),
                (60, "sheet_props".to_string(), 288, 512),
                (100, "sheet_sea".to_string(), 384, 288),
                (101, "sheet_water".to_string(), 160, 288),
                (102, "sheet_anim".to_string(), 96, 96),
                (103, "sheet_beach".to_string(), 288, 288),
            ],
        "the seven sheets carry the measured ids and sizes: {summary:?}"
    );

    struct StartMapSession {
        record: crysirror_srpgstudio::map_list::MapRecord,
    }
    impl crysirror_srpgstudio::script_js::RootDispatch for StartMapSession {
        fn call_root(
            &mut self,
            _host: &mut dyn HostServices,
            member: &str,
            _args: &[boa_engine::JsValue],
        ) -> anyhow::Result<boa_engine::JsValue> {
            anyhow::bail!("root.{member} is outside this fixture")
        }
        fn call_root_object(
            &mut self,
            _host: &mut dyn HostServices,
            member: &str,
            _args: &[boa_engine::JsValue],
            ctx: &mut boa_engine::Context,
        ) -> Option<anyhow::Result<boa_engine::JsValue>> {
            (member == "getCurrentSession").then(|| {
                crysirror_srpgstudio::script_js::game_session(Some(&self.record), None, ctx)
            })
        }
    }

    let mut js = crysirror_srpgstudio::script_js::Js::new(
        &crysirror_srpgstudio::script_js::SRPG_STUDIO_JS,
    )?;
    js.set_dispatch(Box::new(StartMapSession { record }));
    js.register_root("getCurrentSession")?;
    let mut host = TitleHost::default().with_image_upload();
    let draw = std::rc::Rc::new(std::cell::RefCell::new(
        crysirror_srpgstudio::draw::DrawState::new([640, 480]),
    ));
    draw.borrow_mut()
        .set_map_chip_size(crysirror_srpgstudio::map_chip::DEFAULT_CHIP_SIZE);
    draw.borrow_mut().install_chip_sheets(Some(sheets));
    // Map state 0 is the blitter's own gate (`0x403FCE`); set it the way the
    // script member does, then draw the frame with a cleared op list.
    {
        let _lend = crysirror_srpgstudio::draw::lend(std::rc::Rc::clone(&draw));
        let mut scope = js.host(&mut host);
        scope.eval_code("root.getCurrentSession().setMapState(0, -1)")?;
    }
    draw.borrow_mut().begin_frame();
    {
        let _lend = crysirror_srpgstudio::draw::lend(std::rc::Rc::clone(&draw));
        let mut scope = js.host(&mut host);
        scope.eval_code("root.getCurrentSession().drawMapSet(0, 0)")?;
    }
    assert!(draw.borrow_mut().commit(&mut host, ClientId(1))?);
    let (visuals, puts) = host.visuals();
    println!("map_set_visuals={} map_set_puts={puts}", visuals.len());
    anyhow::ensure!(
        visuals.len() > 0 && visuals.len() == puts,
        "the start map commits a non-empty sprite set: {}",
        visuals.len()
    );
    let bounds: Vec<(i32, i32)> = visuals
        .values()
        .map(|node| match &node.visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                anyhow::ensure!(
                    (sprite.bounds.width, sprite.bounds.height) == (32, 32),
                    "every chip is one cell: {sprite:?}"
                );
                Ok((sprite.bounds.x, sprite.bounds.y))
            }
            other => anyhow::bail!("a chip cell is a sprite, got {other:?}"),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    println!("map_set_bounds={bounds:?}");
    let first_frame = visuals.clone();

    // The next identical frame commits nothing: the cell set is stable.
    draw.borrow_mut().begin_frame();
    {
        let _lend = crysirror_srpgstudio::draw::lend(std::rc::Rc::clone(&draw));
        let mut scope = js.host(&mut host);
        scope.eval_code("root.getCurrentSession().drawMapSet(0, 0)")?;
    }
    anyhow::ensure!(
        !draw.borrow_mut().commit(&mut host, ClientId(1))?,
        "an identical map frame is a no-op"
    );
    let (again, _) = host.visuals();
    anyhow::ensure!(again == &first_frame, "the visual ids do not move");
    Ok(())
}

/// One unit char-chip sheet: a 3x5 grid of 64-pixel cells per colour frame.
/// `empty` marks the division the retail layout leaves empty (record 1 `unit_type_a`
/// carries an empty division 2; record 3 `unit_type_b` carries all four), and every
/// non-empty division is a whole encoded PNG so the draw decodes it with the
/// shared picture decoder.
fn unit_chip_sheet(
    id: u32,
    name: &str,
    empty: Option<u32>,
) -> crysirror_srpgstudio::draw::UnitChipSheet {
    let (width, height) = (192u32, 320u32);
    let mut frames = Vec::new();
    for frame in 0..4u32 {
        if empty == Some(frame) {
            frames.push(None);
            continue;
        }
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let cell = (y / 64) * 3 + (x / 64);
                let seed = id
                    .wrapping_mul(31)
                    .wrapping_add(frame * 7)
                    .wrapping_add(cell);
                rgba.extend_from_slice(&[
                    (seed & 0xFF) as u8,
                    ((seed >> 8) & 0xFF) as u8,
                    ((seed >> 16) & 0xFF) as u8,
                    0xFF,
                ]);
            }
        }
        let png = crysirror_image::encode_png_uncompressed(&crysirror_image::ImageSurface {
            width,
            height,
            rgba,
        })
        .expect("encode a unit chip division");
        frames.push(Some(png));
    }
    crysirror_srpgstudio::draw::UnitChipSheet {
        id,
        name: name.to_string(),
        width,
        height,
        frames,
    }
}

/// One placed unit with every field the fixture's record grammar carries.
fn placed_unit(
    name: &str,
    class: u32,
    map_x: u32,
    map_y: u32,
    unit_type: u32,
    wait: u32,
) -> crysirror_srpgstudio::map_list::PlaceUnit {
    crysirror_srpgstudio::map_list::PlaceUnit {
        index: 0,
        name: name.to_string(),
        description: String::new(),
        map_x,
        map_y,
        level: 1,
        word_54: class,
        unit_type,
        importance: 0,
        import_src_id: 0xFFFF_FFFF,
        original_motion_color: 0,
        hp: 10,
        exp: 0,
        sortie_state: 0,
        alive_state: 0,
        wait,
        invisible: 0,
        immortal: 0,
        injury: 0,
        action_stop: 0,
        class_up_count: 0,
        item_ids: [0xFFFF_FFFF; 20],
        parameters: [10, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        skill_reference_count: 0,
        custom_script: String::new(),
    }
}

/// `drawUnitSet`'s chip cells on a synthetic map: the class pair's record id
/// selects the sheet, the unit-type colour index selects the division
/// (enemy `1`, ally `2`, waiting `3`), the 3x5 grid selects row 4 (the
/// constructor's `DirectionType.NULL`) column 0 (`UnitCounter` frame 0), and
/// the 64-pixel cell is centred on the 32-pixel map cell by
/// `x - (64 - 32) / 2`.
#[test]
fn srpg_battle_map_units_draw_their_char_chip_cells() -> anyhow::Result<()> {
    use crysirror_core::state::Rect;
    use crysirror_srpgstudio::draw::{DrawState, UnitChipPlacement};

    // The retail start map's measured shape: enemy units are type 1 and ally
    // units type 2, and class 0 selects sheet 1 while class 3 selects sheet 3.
    let mut record = chip_map(7, 5, vec![0; 35], vec![0; 35]);
    record.place_units[0] = vec![placed_unit("unit_type_a", 0, 3, 2, 1, 0)];
    record.place_units[1] = vec![placed_unit("unit_type_b", 3, 5, 4, 2, 0)];
    record.place_units[2] = vec![placed_unit("idle", 3, 1, 1, 2, 1)];
    let mut draw = DrawState::new([640, 480]);
    draw.set_map_chip_size(crysirror_srpgstudio::map_chip::DEFAULT_CHIP_SIZE);
    draw.install_unit_chip_sheets(Some(vec![
        unit_chip_sheet(1, "unit_type_a", Some(2)),
        unit_chip_sheet(3, "unit_type_b", None),
    ]));
    draw.begin_frame();
    let graphics = |class_id: u32| match class_id {
        0 => Some((0, 1)),
        3 => Some((0, 3)),
        _ => None,
    };
    let plan = draw.draw_unit_chips(&record, graphics)?;
    let cell = Rect { x: 0, y: 256, width: 64, height: 64 };
    assert_eq!(
        plan,
        vec![
            UnitChipPlacement {
                sheet: 1,
                frame: 1,
                source: cell,
                bounds: Rect { x: 80, y: 48, width: 64, height: 64 },
            },
            UnitChipPlacement {
                sheet: 3,
                frame: 2,
                source: cell,
                bounds: Rect { x: 144, y: 112, width: 64, height: 64 },
            },
            UnitChipPlacement {
                sheet: 3,
                frame: 3,
                source: cell,
                bounds: Rect { x: 16, y: 16, width: 64, height: 64 },
            },
        ],
        "one 64-pixel chip per unit, centred on its map cell"
    );

    let mut host = TitleHost::default().with_image_upload();
    assert!(draw.commit(&mut host, ClientId(1))?);
    assert_eq!(
        host.uploads.len(),
        3,
        "one crop per distinct (sheet, division, cell)"
    );
    let (visuals, puts) = host.visuals();
    assert_eq!(puts, 3, "one sprite per unit");
    let mut rects: Vec<(i32, i32, u32, u32)> = visuals
        .values()
        .map(|node| match &node.visual {
            crysirror_core::state::Visual::Sprite(sprite) => {
                (sprite.bounds.x, sprite.bounds.y, sprite.bounds.width, sprite.bounds.height)
            }
            other => panic!("a unit chip is a sprite, got {other:?}"),
        })
        .collect();
    rects.sort();
    assert_eq!(rects, vec![(16, 16, 64, 64), (80, 48, 64, 64), (144, 112, 64, 64)]);
    println!("battle_map_units=3 unit_chip_uploads=3");
    Ok(())
}

/// A class whose graphics pair selects set `1` names the array that never
/// receives a loader in this image instead of drawing a blank unit layer.
#[test]
fn srpg_battle_map_units_name_an_unloaded_graphics_set() -> anyhow::Result<()> {
    use crysirror_srpgstudio::draw::DrawState;

    let mut record = chip_map(7, 5, vec![0; 35], vec![0; 35]);
    record.place_units[0] = vec![placed_unit("unit_x", 9, 2, 2, 1, 0)];
    let mut draw = DrawState::new([640, 480]);
    draw.set_map_chip_size(crysirror_srpgstudio::map_chip::DEFAULT_CHIP_SIZE);
    draw.install_unit_chip_sheets(Some(vec![unit_chip_sheet(1, "unit_type_a", Some(2))]));
    draw.begin_frame();
    // `0x405D10`'s second word packs the graphics set in its high half; set 1
    // lives at `[0x503270]+0x4D0`, which no loader fills in this image.
    let error = draw
        .draw_unit_chips(&record, |_| Some((0, 1 << 16)))
        .expect_err("an unloaded graphics set must fail by name")
        .to_string();
    println!("battle_map_units_set_error={error}");
    assert!(error.contains("graphics set 1"), "{error}");
    assert!(error.contains("+0x4D0"), "{error}");
    assert!(error.contains("unit chip"), "{error}");
    Ok(())
}

#[test]
fn srpg_retail_title_config_and_battle_map_continue() -> anyhow::Result<()> {
    let Some(dir) = retail_dir_or_skip("srpg_retail_title_config_and_battle_map_continue") else {
        return Ok(());
    };
    // 1. Open Config row (index 2: 環境) from title and return via ESC.
    let (mut vm, mut host, _) = retail_title_select(&dir, "srpg_retail_config_probe")?;
    tap_title(vm.as_mut(), &mut host, buttons::DOWN)?;
    run_frames(vm.as_mut(), &mut host, 15)?;
    let row2 = tap_title(vm.as_mut(), &mut host, buttons::DOWN)?;
    anyhow::ensure!(row2["index"].as_i64() == Some(2), "expected config row 2: {row2}");
    tap_title(vm.as_mut(), &mut host, buttons::ENTER)?;
    run_frames(vm.as_mut(), &mut host, 30)?;
    tap_title(vm.as_mut(), &mut host, buttons::ESCAPE)?;
    run_frames(vm.as_mut(), &mut host, 20)?;

    // 2. Enter New Game, advance through opening dialogue & map common events into battle map.
    let (mut vm2, mut host2, _) = retail_title_select(&dir, "srpg_retail_battle_probe")?;
    enter_title_new_game(vm2.as_mut(), &mut host2)?;
    for _ in 0..8 {
        tap_title(vm2.as_mut(), &mut host2, buttons::ENTER)?;
        run_frames(vm2.as_mut(), &mut host2, 30)?;
    }
    Ok(())
}
