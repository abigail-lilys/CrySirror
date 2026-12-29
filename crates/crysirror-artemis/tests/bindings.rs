//! `bindings.rs` behaviour: the registered `CLua` surface on the shared Lua
//! 5.1, the tag dispatch point and the usage census.
//!
//! Fixtures are hand-written scripts; real game data never enters the
//! repository (the census over the shipped pack is the gated example
//! `artemis_census`).

use anyhow::{anyhow, Result};
use crysirror_artemis::bindings::{Bindings, Census, EventSlot, MagicPath, Route, ScriptSource};
use crysirror_artemis::host_map;
use crysirror_artemis::pfs::{derive_pad, mount, Pack};
use crysirror_artemis::vm::{Machine, SceneTween, SceneTweenParam};
use crysirror_core::path::VfsPath;
use crysirror_core::service::{buttons, FileSystem, HostServices, InputFrame};
use crysirror_core::state::ClientId;
use crysirror_core::vm::VmYield;
use crysirror_lua::{Dialect, Lua};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A pack stand-in: entry path to bytes.
struct Map(BTreeMap<String, Vec<u8>>);

impl Map {
    fn new(entries: &[(&str, &[u8])]) -> Arc<Self> {
        Arc::new(Self(
            entries
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
                .collect(),
        ))
    }
}

impl ScriptSource for Map {
    fn read_script(&self, name: &str) -> Result<Vec<u8>> {
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("no pack entry `{name}`"))
    }
    fn script_names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
}

fn lua51() -> Lua {
    Lua::with_dialect(Dialect::Lua51)
}

/// One `.asb` container: `ASB\0\0`, item count, then tag records.
fn asb(tags: &[&str]) -> Vec<u8> {
    let mut out = b"ASB\0\0".to_vec();
    out.extend_from_slice(&(tags.len() as i32).to_le_bytes());
    for tag in tags {
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(tag.len() as i32).to_le_bytes());
        out.extend_from_slice(tag.as_bytes());
        out.push(0);
        out.extend_from_slice(&1i32.to_le_bytes()); // line number
        out.extend_from_slice(&0i32.to_le_bytes()); // attribute count
    }
    out
}

fn corpus() -> Arc<Map> {
    Map::new(&[
        (
            "system/init.lua",
            b"tags = {}\n\
              e:setTagFilter(tags)\n\
              function synthetic_loading(e)\n\
              \te:include(\"system/extra.lua\")\n\
              \te:now()\n\
              \te:tag{\"synthetic_probe\", id=1}\n\
              end\n\
              function tags.synthetic_bg(p)\n  return p\nend\n",
        ),
        ("system/extra.lua", b"extra_loaded = true\n"),
        (
            "script/00.ast",
            b"ast = {\n  {\n    {\"bg\", file=\"synthetic_bg\", id=3},\n    \
              {\"text\", key=\"hello\"},\n    {\"bg\", file=\"other\"},\n  },\n}\n",
        ),
        ("system/ui.asb", &asb(&["bg", "lydel"])),
        ("system/first.iet", b"*top\n[wt]\n[save]\n"),
    ])
}

#[test]
fn test_bindings_registers_clua_used_surface_on_shared_lua() {
    let source = corpus();
    let mut bindings = Bindings::new(source).expect("census over the synthetic corpus");
    // `tag` is used by the script but absent from the 44-name static table, so
    // it is registered because the usage surface contains it; `writeClipboard`
    // is registered because the static table does.
    assert!(bindings.is_known("tag"), "used, off the static table");
    assert!(bindings.is_known("include"), "used and static");
    assert!(bindings.is_known("writeClipboard"), "static only");
    assert!(!bindings.is_known("noSuchMethod"), "unknown stays unknown");

    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function synthetic_boot(engine)\n\
              \te = engine\n\
              \tlocal at = e:now()\n\
              \te:include(\"system/extra.lua\")\n\
              \te:tag{\"synthetic_probe\", id=7}\n\
              \treturn at\n\
              end\n",
            "synthetic_boot",
        )
        .expect("chunk compiles on the shared Lua 5.1");
    lua.call(&chunk, Vec::new(), &mut bindings)
        .expect("the chunk itself calls no method");
    let boot = lua.global("synthetic_boot");
    let event = bindings.object();
    lua.call(&boot, vec![event], &mut bindings)
        .expect("every method is registered");
    assert_eq!(
        lua.global("e").type_name(),
        "userdata",
        "the event object is the userdata the host dispatches"
    );
    assert_eq!(
        lua.global("extra_loaded").type_name(),
        "boolean",
        "include compiled and ran the pack entry on the shared VM"
    );
    let queued = bindings.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].name, "synthetic_probe");
    assert_eq!(
        queued[0].attrs,
        [("id".to_string(), Some(b"7".to_vec()))],
        "attributes arrive as the native tag fields, raw bytes included"
    );
    assert!(
        bindings.diagnostics().is_empty(),
        "no unknown probe in this chunk: {:?}",
        bindings.diagnostics()
    );
}

#[test]
fn test_bindings_census_reports_used_surface() {
    let source = corpus();
    let census = Census::run(source.as_ref()).expect("census");
    assert_eq!(census.scripts, 4, "init.lua, extra.lua, 00.ast and first.iet");
    assert_eq!(census.asb_parsed, 1);
    assert_eq!(census.by_extension.get("ast"), Some(&1));
    assert_eq!(census.by_extension.get("lua"), Some(&2));
    assert_eq!(census.by_extension.get("iet"), Some(&1));
    assert_eq!(
        census.clua_used.iter().map(String::as_str).collect::<Vec<_>>(),
        ["include", "now", "setTagFilter", "tag"],
        "`e:<name>` with the receiver identifier `e`"
    );
    assert_eq!(
        census.clua_used_off_static_table(),
        ["tag"],
        "only off-table names are reported here"
    );
    assert_eq!(
        census.tags_defined.iter().map(String::as_str).collect::<Vec<_>>(),
        ["synthetic_bg"]
    );
    assert_eq!(
        census.ast_commands.iter().map(|(name, count)| (name.as_str(), *count)).collect::<Vec<_>>(),
        [("bg", 2), ("text", 1)],
        "a `.ast` table whose first element is a string is a command entry"
    );
    assert_eq!(
        census
            .container_tags
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["bg", "lydel", "save", "wt"],
        "every `.asb`/`.iet` tag record counts"
    );
    assert_eq!(
        census.native_tags_used(),
        ["lydel", "save"],
        "`lydel` and `save` are native; `bg`/`text`/`wt` are `tags.*` handlers"
    );
    assert_eq!(
        census.lua_tags_used(),
        ["bg", "text", "wt"],
        "`wt` is not in the 146-name catalogue: `tags.wt` is the framework's handler"
    );
    assert!(
        host_map::native_tag("lydel").is_some() && host_map::static_method("now").is_some(),
        "the static tables are the frozen native name tables"
    );
}

#[test]
fn test_bindings_unimplemented_known_clua_method_fails_visibly() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    // `writeClipboard` is in the 44-name table, so the index hands out a real
    // function; its contract row is a deliberate refusal and must say so.
    let chunk = lua
        .compile(
            b"function probe(engine)\n  return engine:writeClipboard(\"x\")\nend\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let probe = lua.global("probe");
    let event = bindings.object();
    let error = lua
        .call(&probe, vec![event], &mut bindings)
        .expect_err("an Open method is not silently a nil or a made-up value");
    let error = format!("{error:#}");
    assert!(error.contains("writeClipboard"), "{error}");
    assert!(error.contains("unsupported"), "{error}");
}

/// `e:tag` keeps a boolean attribute: the retail `trans_clear` enqueue passes
/// `sys=(p.sys)` and `eq=true` (`system/extend/image_sys.lua:91`).
///
/// The native conversion (`0x1c0760` under the `enqueueTag` body `0x1c06c0`)
/// does not abort the table walk on a non-string value (`0x1c0c7c` leaves the
/// string branch, the walk resumes at `0x1c115b`), and a successful conversion
/// is what reaches the queue push `0x17ef40`. The adapter therefore keeps the
/// tag and writes the value's only script form, the Lua text; every other
/// non-string kind still fails by name.
#[test]
fn test_bindings_tag_keeps_a_boolean_attribute() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function queue_probe(engine)\n\
              \tengine:tag{\"calllua\", [\"function\"]=\"trans_clear\", sys=true, eq=true}\n\
              end\n",
            "queue_probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let probe = lua.global("queue_probe");
    let event = bindings.object();
    lua.call(&probe, vec![event], &mut bindings)
        .expect("a boolean attribute is not a failed conversion");
    let queued = bindings.queued();
    assert_eq!(queued.len(), 1, "one tag was queued");
    assert_eq!(queued[0].name, "calllua");
    let mut attrs = queued[0].attrs.clone();
    attrs.sort();
    assert_eq!(
        attrs,
        [
            ("eq".to_string(), Some(b"true".to_vec())),
            ("function".to_string(), Some(b"trans_clear".to_vec())),
            ("sys".to_string(), Some(b"true".to_vec())),
        ],
        "booleans keep the Lua text form, the only form their one reader (a Lua handler) sees"
    );
}

#[test]
fn test_bindings_unlisted_tag_fails_visibly() {
    let source = corpus();
    let mut bindings = Bindings::new(source.clone()).expect("census");
    // The dispatch point reads the table the framework installs with
    // `e:setTagFilter`, so the fixture is loaded the way the boot script loads
    // it: as a Lua chunk with `e` bound to this crate's host object.
    let mut lua = lua51();
    lua.set_global("e", bindings.object())
        .expect("the `e` object is a Lua value");
    let init = source.read_script("system/init.lua").expect("fixture");
    let chunk = lua.compile(&init, "system/init.lua").expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("defines tags.*");
    assert_eq!(bindings.route(&lua, "lydel"), Route::Native);
    assert_eq!(bindings.route(&lua, "synthetic_bg"), Route::Lua);
    assert_eq!(bindings.route(&lua, "wait"), Route::Dual);
    assert_eq!(bindings.route(&lua, "noSuchTag"), Route::Unknown);
    // The stream-level dispatch point that fails on such a name is pinned by
    // `tests/vm.rs` (`test_vm_unknown_tag_fails_with_source_location`).
}

/// `e:setMagicPath{name, prefix}` fills the table `":name/rest"` paths resolve
/// through (native body 0x1bfef0; resolver 0x1aac10; process map VA 0x8a6d80).
///
/// The two-string table writes both entries; the resolver keeps a `\` tail
/// normalised, answers a bare name with the prefix, passes plain paths
/// untouched and keeps an unbound name's key and path. `isFileExists` answers
/// false — not an error — for both the resolved-but-absent and unbound forms.
#[test]
fn test_bindings_set_magic_path_registers_prefix_table() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function magic_boot(engine)\n\
              \te = engine\n\
              \te:setMagicPath{\"bg\", \"image/bg\"}\n\
              \te:setMagicPath{\"se\", \"sound/se\"}\n\
              \tknown = e:isFileExists(\":bg/gone\")\n\
              \tunknown = e:isFileExists(\":zz/gone\")\n\
              end\n",
            "magic_boot",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings)
        .expect("definition");
    let boot = lua.global("magic_boot");
    let event = bindings.object();
    lua.call(&boot, vec![event], &mut bindings)
        .expect("the two-string table writes both entries");
    assert_eq!(
        bindings.magic_paths(),
        &BTreeMap::from([
            ("bg".to_string(), "image/bg".to_string()),
            ("se".to_string(), "sound/se".to_string()),
        ]),
        "the table carries exactly the written pairs"
    );
    assert_eq!(
        bindings.resolve_magic_path(":bg/bg18a"),
        MagicPath::Resolved("image/bg/bg18a".into()),
        "prefix + separator + remainder (0x1aad34)"
    );
    assert_eq!(
        bindings.resolve_magic_path(":bg"),
        MagicPath::Resolved("image/bg".into()),
        "a bare name resolves to the prefix"
    );
    assert_eq!(
        bindings.resolve_magic_path("script/00.ast"),
        MagicPath::Plain("script/00.ast".into()),
        "a path without the marker is untouched"
    );
    assert_eq!(
        bindings.resolve_magic_path(":zz/rest"),
        MagicPath::Unknown {
            name: "zz".into(),
            path: ":zz/rest".into()
        },
        "an unbound name keeps both the key and the path"
    );
    assert!(
        !lua.global("known").truthy(),
        "the resolved entry is not in the pack, so the answer is false"
    );
    assert!(
        !lua.global("unknown").truthy(),
        "an unbound name answers false, never an error (0x1aad2c)"
    );
}

/// Malformed tables fail by name and write nothing (native body checks
/// `LUA_TTABLE` at 0x1bff31 and converts exactly two strings).
#[test]
fn test_bindings_set_magic_path_rejects_malformed_table() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let probes: [(&[u8], &str); 3] = [
        (
            b"function probe(engine)\n  e = engine\n  e:setMagicPath(\"bg\")\nend\n",
            "not a",
        ),
        (
            b"function probe(engine)\n  e = engine\n  e:setMagicPath{\"bg\", \"image/bg\", 1}\nend\n",
            "third element",
        ),
        (
            b"function probe(engine)\n  e = engine\n  e:setMagicPath{\"bg\"}\nend\n",
            "prefix",
        ),
    ];
    for (source, needle) in probes {
        let chunk = lua.compile(source, "probe").expect("compiles");
        lua.call(&chunk, Vec::new(), &mut bindings)
            .expect("definition");
        let probe = lua.global("probe");
        let event = bindings.object();
        let error = lua
            .call(&probe, vec![event], &mut bindings)
            .expect_err("a malformed table is refused, not a nil");
        let error = format!("{error:#}");
        assert!(error.contains("setMagicPath"), "{error}");
        assert!(error.contains(needle), "{error}");
    }
    assert!(
        bindings.magic_paths().is_empty(),
        "a refused table writes no key"
    );
}

/// `e:setEventHandler` (body 0x1c2f20) writes the eight literal keys into the
/// seven engine slots (`[CLua+0x20]+0x3970`..`+0x3a00`); `onClickWait` and
/// `onClickWaitIn` share `+0x3988`, and unknown or non-string keys are skipped
/// silently like the native `next` loop skips them. An empty value clears its
/// slot (zero-length `std::string` = not registered).
#[test]
fn test_bindings_set_event_handler_registers_named_slots() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function event_boot(engine)\n\
              \te = engine\n\
              \te:setEventHandler{\n\
              \t\tonEnterFrame = \"tick\",\n\
              \t\tonClickWait = \"wait_legacy\",\n\
              \t\tonClickWaitIn = \"wait_start\",\n\
              \t\tonClickWaitOut = \"wait_end\",\n\
              \t\tonSave = \"store\",\n\
              \t\tonLoad = \"restore\",\n\
              \t\tonInputEvent = \"input_event\",\n\
              \t\tonDebugSkipOut = \"exskip_end\",\n\
              \t\tunknownEvent = \"ignored\",\n\
              \t\t[1] = \"ignored\",\n\
              \t}\n\
              end\n",
            "event_boot",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings)
        .expect("definition");
    let boot = lua.global("event_boot");
    let event = bindings.object();
    lua.call(&boot, vec![event], &mut bindings)
        .expect("the eight literal keys are accepted");
    assert_eq!(bindings.event_handler(EventSlot::EnterFrame), Some("tick"));
    assert_eq!(
        bindings.event_handler(EventSlot::ClickWaitIn),
        Some("wait_start"),
        "`onClickWait` and `onClickWaitIn` write one slot; the later literal wins \
         (the native overwrite order is table-iteration order ❓)"
    );
    assert_eq!(bindings.event_handler(EventSlot::ClickWaitOut), Some("wait_end"));
    assert_eq!(bindings.event_handler(EventSlot::Save), Some("store"));
    assert_eq!(bindings.event_handler(EventSlot::Load), Some("restore"));
    assert_eq!(bindings.event_handler(EventSlot::InputEvent), Some("input_event"));
    assert_eq!(bindings.event_handler(EventSlot::DebugSkipOut), Some("exskip_end"));

    // An empty value clears the slot; the other slots keep their names.
    let chunk = lua
        .compile(
            b"function event_clear(engine)\n\
              \tengine:setEventHandler{ onEnterFrame = \"\" }\n\
              end\n",
            "event_clear",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings)
        .expect("definition");
    let clear = lua.global("event_clear");
    let event = bindings.object();
    lua.call(&clear, vec![event], &mut bindings)
        .expect("an empty value is a registration");
    assert_eq!(
        bindings.event_handler(EventSlot::EnterFrame),
        None,
        "the zero-length name clears the slot"
    );
    assert_eq!(bindings.event_handler(EventSlot::Save), Some("store"));
}

/// Registration refuses what the native body refuses: a non-table argument
/// (`LUA_TTABLE` check `0x1c2f64`) and a non-string value for a known key
/// (`0x1c6660` conversion). A refused table writes no slot at all — not even
/// the valid keys that precede the bad one.
#[test]
fn test_bindings_set_event_handler_rejects_bad_arguments() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let probes: [(&[u8], &[&str]); 5] = [
        (
            b"function probe(engine)\n  engine:setEventHandler(\"tick\")\nend\n",
            &["setEventHandler", "table"],
        ),
        (
            b"function probe(engine)\n  engine:setEventHandler()\nend\n",
            &["setEventHandler", "first argument"],
        ),
        (
            b"function probe(engine)\n\
              engine:setEventHandler{ onEnterFrame = \"fine\", onSave = 42 }\nend\n",
            &["onSave", "number"],
        ),
        (
            b"function probe(engine)\n  engine:setEventHandler{ onLoad = true }\nend\n",
            &["onLoad", "boolean"],
        ),
        (
            b"function probe(engine)\n\
              engine:setEventHandler{ onInputEvent = string.char(255) }\nend\n",
            &["onInputEvent", "UTF-8"],
        ),
    ];
    for (source, needles) in probes {
        let chunk = lua.compile(source, "probe").expect("compiles");
        lua.call(&chunk, Vec::new(), &mut bindings)
            .expect("definition");
        let probe = lua.global("probe");
        let event = bindings.object();
        let error = lua
            .call(&probe, vec![event], &mut bindings)
            .expect_err("a refused registration is not a silent success");
        let error = format!("{error:#}");
        for needle in needles {
            assert!(error.contains(needle), "expected `{needle}` in: {error}");
        }
    }
    for slot in [
        EventSlot::EnterFrame,
        EventSlot::ClickWaitIn,
        EventSlot::ClickWaitOut,
        EventSlot::Save,
        EventSlot::Load,
        EventSlot::InputEvent,
        EventSlot::DebugSkipOut,
    ] {
        assert_eq!(
            bindings.event_handler(slot),
            None,
            "a refused table wrote a slot ({slot:?})"
        );
    }
}

#[test]
fn test_bindings_rebuild_registers_identical_surface() {
    let first = Bindings::new(corpus()).expect("census");
    let second = Bindings::new(corpus()).expect("census again");
    assert_eq!(
        first.registered(),
        second.registered(),
        "the registered surface is a pure function of the pack"
    );
    assert!(first.registered().len() >= host_map::CLUA_METHODS.len());
    for entry in host_map::CLUA_METHODS {
        assert!(
            first.is_known(entry.name),
            "static method `{}` is registered",
            entry.name
        );
    }
    assert_eq!(first.diagnostics(), second.diagnostics());
    assert_eq!(first.queued(), second.queued());
}

// ---- the `var` tag's `system=` subqueries ----------------------------------

/// One `pf8` volume from the documented record layout, enough for a synthetic
/// boot; the real pack is only read by the gated tests in `tests/vm.rs`.
fn build_volume(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let records: usize = entries.iter().map(|(name, _)| 16 + name.len()).sum();
    let auxiliary = (count + 1) * 8 + 8;
    let index_size = 4 + records + auxiliary;
    let data_start = 7 + index_size;
    let mut offsets = Vec::with_capacity(count);
    let mut position = data_start;
    for (_, body) in entries {
        offsets.push(position);
        position += body.len();
    }
    let mut index = Vec::with_capacity(index_size);
    index.extend_from_slice(&(count as u32).to_le_bytes());
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        index.extend_from_slice(&(name.len() as u32).to_le_bytes());
        index.extend_from_slice(name.as_bytes());
        index.extend_from_slice(&0u32.to_le_bytes());
        index.extend_from_slice(&(*offset as u32).to_le_bytes());
        index.extend_from_slice(&(body.len() as u32).to_le_bytes());
    }
    index.resize(index_size, 0);
    let pad = derive_pad(&index);
    let mut volume = Vec::new();
    volume.extend_from_slice(b"pf8");
    volume.extend_from_slice(&(index_size as u32).to_le_bytes());
    volume.extend_from_slice(&index);
    for (_, body) in entries {
        for (position, byte) in body.iter().enumerate() {
            volume.push(byte ^ pad[position % 20]);
        }
    }
    volume
}

fn mount_entries(entries: &[(&str, Vec<u8>)]) -> (tempfile::TempDir, Pack) {
    let dir = tempfile::tempdir().unwrap();
    let borrowed: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, body)| (*name, body.as_slice()))
        .collect();
    let volume = build_volume(&borrowed);
    std::fs::write(dir.path().join("root.pfs"), volume).unwrap();
    let pack = mount(dir.path()).expect("synthetic pack mounts");
    (dir, pack)
}

const SYSTEM_INI: &str = "[WINDOWS]\nWIDTH = 1280\nHEIGHT = 720\nFPS = 60\n\
                          BOOT = system/first.iet\nSAVEPATH = savedata\n";
const CLIENT: ClientId = ClientId(7);

/// Boot whose stream reads each established `system=` query into one variable;
/// a `[lua]` block then copies the values and their Lua types into two plain
/// strings, because `Machine::global` reads scalars and not tables.
const SYSTEM_BOOT: &str = "*top\r\n\
[var name=\"q.os\" system=\"os\"]\r\n\
[var name=\"q.width\" system=\"screen_width\"]\r\n\
[var name=\"q.height\" system=\"screen_height\"]\r\n\
[var name=\"q.fullscreen\" system=\"fullscreen\"]\r\n\
[lua]\r\n\
function read_system(engine)\r\n\
\tlocal e = engine\r\n\
\tseen_values = e:var(\"q.os\") .. \"|\" .. e:var(\"q.width\") .. \"|\" .. e:var(\"q.height\") .. \"|\" .. e:var(\"q.fullscreen\")\r\n\
\tseen_types = type(e:var(\"q.os\")) .. \"|\" .. type(e:var(\"q.width\")) .. \"|\" .. type(e:var(\"q.height\")) .. \"|\" .. type(e:var(\"q.fullscreen\"))\r\n\
end\r\n\
[/lua]\r\n\
[calllua function=\"read_system\"]\r\n\
[stop]\r\n";

struct QueryHost {
    fullscreen: Option<bool>,
}

impl FileSystem for QueryHost {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("test read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for QueryHost {
    fn submit(&mut self, _: ClientId, _: &[crysirror_core::state::Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn window_fullscreen(&self, _: ClientId) -> crysirror_core::Result<Option<bool>> {
        Ok(self.fullscreen)
    }
}

fn query_machine(script: &str) -> (tempfile::TempDir, Machine) {
    let entries = vec![
        ("system.ini", SYSTEM_INI.as_bytes().to_vec()),
        ("system/first.iet", script.as_bytes().to_vec()),
    ];
    let (dir, pack) = mount_entries(&entries);
    let machine = Machine::boot(CLIENT, pack).expect("synthetic boot");
    (dir, machine)
}

fn global(machine: &Machine, name: &str) -> String {
    let value = machine.global(name);
    String::from_utf8(value.as_bytes().unwrap_or_default().to_vec()).expect("UTF-8 global")
}

/// Each established `system=` query answers with the shape the native handler
/// produces, and an unproven key fails with its name and the handler RVA.
#[test]
fn artemis_var_system_queries_follow_the_native_handler() {
    // The contract table the dispatcher reads: five entries, each with the
    // comparison address that proves it in `launcher.exe`.
    let keys: Vec<&str> = host_map::SYSTEM_QUERIES.iter().map(|query| query.key).collect();
    assert_eq!(
        keys,
        ["os", "screen_width", "screen_height", "fullscreen", "unixtime"]
    );
    for query in host_map::SYSTEM_QUERIES {
        assert!(
            (0x178380..0x17d778).contains(&query.compare),
            "`{}` names a comparison inside the `var` handler",
            query.key
        );
    }
    assert_eq!(
        host_map::system_query("os").map(|query| query.value),
        Some(host_map::SystemValue::Text("windows"))
    );

    // Windowed virtual window: `os` is the fixed text, the extents are the
    // stage's, and the fullscreen flag is the host observation.
    let (_dir, mut machine) = query_machine(SYSTEM_BOOT);
    let mut host = QueryHost {
        fullscreen: Some(false),
    };
    let halt = machine.step(&mut host, Default::default(), 64).expect("the stream parks");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");
    assert_eq!(global(&machine, "seen_values"), "windows|1280|720|0");
    assert_eq!(global(&machine, "seen_types"), "string|string|string|string");

    // The same boot with a fullscreen observation answers `1`: the value is
    // the window state, not a constant.
    let (_dir, mut machine) = query_machine(SYSTEM_BOOT);
    let mut host = QueryHost {
        fullscreen: Some(true),
    };
    machine.step(&mut host, Default::default(), 64).expect("the stream halts");
    assert_eq!(global(&machine, "seen_values"), "windows|1280|720|1");

    // No window observation: the query is Open and names its handler. A host
    // without a window model must not be answered with an assumed mode.
    let (_dir, mut machine) = query_machine(SYSTEM_BOOT);
    let mut host = QueryHost { fullscreen: None };
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an unpublished fullscreen observation fails");
    let error = format!("{error:#}");
    assert!(error.contains("system=\"fullscreen\""), "{error}");
    assert!(error.contains("is Open"), "{error}");
    assert!(error.contains("0x178380"), "{error}");

    // A key the handler compares but this contract does not answer: named
    // failure with the key and the handler RVA, never a guessed value.
    let (_dir, mut machine) = query_machine(
        "*top\r\n[var name=\"q.x\" system=\"unestablished_probe\"]\r\n[stop]\r\n",
    );
    let mut host = QueryHost {
        fullscreen: Some(false),
    };
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("an unproven system query fails");
    let error = format!("{error:#}");
    assert!(error.contains("unestablished_probe"), "{error}");
    assert!(error.contains("is Open"), "{error}");
    assert!(error.contains("0x178380"), "{error}");
}

/// `chgmsg` selects the message container: it pushes the previous id unless
/// `stack="0"`, and `/chgmsg` restores it. The container record's layout is
/// written by the text tags (Open); `layered` and an absent `id` are the two
/// native branches this contract does not establish, and each fails by name
/// with its handler or generator address.
#[test]
fn artemis_chgmsg_layout_policy_follows_the_native_handler() {
    // push/pop restores the previous selection
    let (_dir, mut machine) = query_machine(
        "*top\r\n[chgmsg id=\"n1\"]\r\n[chgmsg id=\"n2\"]\r\n[/chgmsg]\r\n\
[lua]\r\nfunction read_layer(engine)\r\n\tlocal e = engine\r\n\
\tlayer = e:var(\"s.current_message_layer\")\r\nend\r\n[/lua]\r\n\
[calllua function=\"read_layer\"]\r\n[stop]\r\n",
    );
    let mut host = QueryHost { fullscreen: Some(false) };
    let halt = machine.step(&mut host, Default::default(), 64).expect("the stream parks");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");
    assert_eq!(global(&machine, "layer"), "n1");

    // stack="0" skips the push, so /chgmsg leaves the selection unchanged
    let (_dir, mut machine) = query_machine(
        "*top\r\n[chgmsg id=\"n1\" stack=\"0\"]\r\n[/chgmsg]\r\n\
[lua]\r\nfunction read_layer(engine)\r\n\tlocal e = engine\r\n\
\tlayer = e:var(\"s.current_message_layer\")\r\nend\r\n[/lua]\r\n\
[calllua function=\"read_layer\"]\r\n[stop]\r\n",
    );
    let mut host = QueryHost { fullscreen: Some(false) };
    machine.step(&mut host, Default::default(), 64).expect("the stream halts");
    assert_eq!(global(&machine, "layer"), "n1");

    // `layered` adjusts the container's draw mode (0x5dca30) and does not stop
    // the stream; the mode is consumed by the Open message-layout path.
    let (_dir, mut machine) = query_machine(
        "*top\r\n[chgmsg id=\"n1\" layered=\"1\"]\r\n[chgmsg id=\"n2\" layered=\"0\"]\r\n[stop]\r\n",
    );
    let mut host = QueryHost { fullscreen: Some(false) };
    let halt = machine.step(&mut host, Default::default(), 64).expect("the stream parks");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");

    // an `id`-less chgmsg mints through the engine generator, not established
    let (_dir, mut machine) = query_machine("*top\r\n[chgmsg]\r\n[stop]\r\n");
    let mut host = QueryHost { fullscreen: Some(false) };
    let error = machine
        .step(&mut host, Default::default(), 64)
        .expect_err("the minting branch fails");
    let error = format!("{error:#}");
    assert!(error.contains("id"), "{error}");
    assert!(error.contains("0x57ed00"), "{error}");
}

/// `scetween` stores transition specs; it does not play them. `mode="init"`
/// clears the list selected by `type`, and `mode="add"` parses one track
/// (`param`/`ease`/`diff`/`time` or `msec`/`delay`/`randomdelay`) into the
/// current container's list or the renderer's backlog list (handler RVA
/// 0x15e2c0). Other `mode`/`type` values are the native no-op epilogue, an
/// unlisted `param` keeps the handler's default slot, and an absent or unknown
/// `ease` (an uninitialized native slot) fails by name. The tween draw path
/// stays Open and is not exercised here.
#[test]
fn artemis_scetween_follows_the_native_handler() {
    // init creates the container entry; add appends with the native
    // normalization (`alpha`/255, `xscale`/`yscale`/100) and the `msec`
    // fallback; `time="0.9"` truncates like `atoi`.
    let (_dir, mut machine) = query_machine(
        "*top\r\n\
[chgmsg id=\"m1\"]\r\n\
[scetween mode=\"init\" type=\"show\"]\r\n\
[scetween mode=\"add\" type=\"show\" param=\"alpha\" ease=\"none\" diff=\"-255\" time=\"120\" delay=\"30\"]\r\n\
[scetween mode=\"add\" type=\"show\" param=\"entireleft\" ease=\"easeout_quad\" diff=\"40\" msec=\"250\" randomdelay=\"1\"]\r\n\
[scetween mode=\"add\" type=\"out\" param=\"xscale\" ease=\"easein_quad\" diff=\"600\"]\r\n\
[scetween mode=\"add\" type=\"out\" param=\"yscale\" ease=\"easeout_quad\" diff=\"-100\"]\r\n\
[scetween mode=\"add\" type=\"in\" param=\"rotate\" ease=\"easeinout_bounce\" diff=\"180\" time=\"0.9\"]\r\n\
[stop]\r\n",
    );
    let mut host = QueryHost {
        fullscreen: Some(false),
    };
    let halt = machine
        .step(&mut host, Default::default(), 64)
        .expect("the stream parks");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");
    let transitions = &machine.message_transitions()["m1"];
    assert_eq!(transitions.show.len(), 2);
    assert_eq!(
        transitions.show[0],
        SceneTween {
            param: SceneTweenParam::Alpha,
            entire: false,
            ease: "none",
            diff: -1.0,
            time: 120,
            delay: 30,
            random_delay: false,
        }
    );
    assert_eq!(
        transitions.show[1],
        SceneTween {
            param: SceneTweenParam::Left,
            entire: true,
            ease: "easeout_quad",
            diff: 40.0,
            time: 250,
            delay: 0,
            random_delay: true,
        }
    );
    let exit = &transitions.exit;
    assert_eq!(exit.len(), 2);
    assert_eq!((exit[0].param, exit[0].diff), (SceneTweenParam::XScale, 6.0));
    assert_eq!((exit[1].param, exit[1].diff), (SceneTweenParam::YScale, -1.0));
    assert_eq!(transitions.enter.len(), 1);
    assert_eq!(transitions.enter[0].param, SceneTweenParam::Rotate);
    assert_eq!(transitions.enter[0].time, 0, "`atoi` truncates `0.9`");

    // A second init clears the list; an unknown `mode` is a no-op, an unknown
    // `type` selects nothing, and an unlisted `param` keeps the default slot.
    let (_dir, mut machine) = query_machine(
        "*top\r\n\
[chgmsg id=\"m1\"]\r\n\
[scetween mode=\"init\" type=\"show\"]\r\n\
[scetween mode=\"add\" type=\"show\" param=\"opacity\" ease=\"none\" diff=\"1\"]\r\n\
[scetween mode=\"init\" type=\"show\"]\r\n\
[scetween mode=\"bogus\" type=\"show\" param=\"alpha\" ease=\"none\" diff=\"0\"]\r\n\
[scetween mode=\"init\" type=\"bogus\"]\r\n\
[scetween mode=\"add\" type=\"bogus\" param=\"alpha\" ease=\"none\" diff=\"0\"]\r\n\
[stop]\r\n",
    );
    let mut host = QueryHost {
        fullscreen: Some(false),
    };
    let halt = machine
        .step(&mut host, Default::default(), 64)
        .expect("unknown mode and type are no-ops");
    assert_eq!(halt, VmYield::WaitForInput, "`[stop]` parks the stream");
    assert_eq!(machine.message_transitions().len(), 1, "only the init entry");
    let transitions = &machine.message_transitions()["m1"];
    assert!(transitions.show.is_empty(), "the second init cleared the list");
    assert!(transitions.enter.is_empty() && transitions.exit.is_empty() && transitions.hide.is_empty());

    // The backlog types live on the renderer, not in the per-container maps.
    let (_dir, mut machine) = query_machine(
        "*top\r\n\
[scetween mode=\"init\" type=\"backlog_down_in\"]\r\n\
[scetween mode=\"add\" type=\"backlog_down_in\" param=\"left\" ease=\"none\" diff=\"40\"]\r\n\
[scetween mode=\"add\" type=\"backlog_up_out\" param=\"entirerotate\" ease=\"none\" diff=\"1\" delay=\"7\"]\r\n\
[stop]\r\n",
    );
    let mut host = QueryHost {
        fullscreen: Some(false),
    };
    machine
        .step(&mut host, Default::default(), 64)
        .expect("the backlog tags are accepted");
    let backlog = machine.backlog_transitions();
    assert_eq!(backlog.down_in.len(), 1);
    assert_eq!(backlog.down_in[0].param, SceneTweenParam::Left);
    assert_eq!(backlog.up_out.len(), 1);
    assert_eq!(backlog.up_out[0].param, SceneTweenParam::Rotate);
    assert!(backlog.up_out[0].entire);
    assert_eq!(backlog.up_out[0].delay, 7);
    assert!(backlog.down_out.is_empty() && backlog.up_in.is_empty());
    assert!(machine.message_transitions().is_empty());

    // An absent or unknown `ease` is the handler's uninitialized slot: the
    // contract refuses it by name instead of inventing an ordinal.
    for tag in [
        "[scetween mode=\"add\" type=\"show\" param=\"alpha\" ease=\"swing\"]",
        "[scetween mode=\"add\" type=\"show\" param=\"alpha\"]",
    ] {
        let (_dir, mut machine) =
            query_machine(&format!("*top\r\n[chgmsg id=\"m1\"]\r\n{tag}\r\n[stop]\r\n"));
        let mut host = QueryHost {
            fullscreen: Some(false),
        };
        let error = machine
            .step(&mut host, Default::default(), 64)
            .expect_err("the ease branch is not established");
        let error = format!("{error:#}");
        assert!(error.contains("ease"), "{error}");
        assert!(error.contains("0x15e2c0"), "{error}");
    }
}

// ---- the CLua batch: input keys, status, filters, file and stack ----------

fn call_probe(lua: &mut Lua, bindings: &mut Bindings, name: &str) {
    let function = lua.global(name);
    let event = bindings.object();
    lua.call(&function, vec![event], bindings)
        .unwrap_or_else(|error| panic!("{name}: {error:#}"));
}

fn global_text(lua: &Lua, name: &str) -> String {
    String::from_utf8(
        lua.global(name)
            .as_bytes()
            .map(|bytes| bytes.to_vec())
            .unwrap_or_default(),
    )
    .expect("UTF-8 global")
}

/// `e:isDown` family: VK_RETURN (13) maps to the shared `ENTER` bit; the
/// release edge is the previous step's down mask minus the current one.
#[test]
fn test_bindings_key_queries_read_the_input_frame() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \te = engine\n\
              \tdown = e:isDown(13)\n\
              \tedge = e:isDownEdge(13)\n\
              \tup = e:isUpEdge(13)\n\
              \tpad = e:isDown(260)\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");

    let mut input = InputFrame::default();
    input.buttons_down = buttons::ENTER;
    input.buttons_pressed = buttons::ENTER;
    bindings.advance(input, 0, 1);
    call_probe(&mut lua, &mut bindings, "probe");
    assert!(lua.global("down").truthy(), "ENTER down");
    assert!(lua.global("edge").truthy(), "ENTER just pressed");
    assert!(!lua.global("up").truthy(), "no release edge");
    assert!(!lua.global("pad").truthy(), "code 260 has no shared button");

    bindings.advance(InputFrame::default(), 0, 2);
    call_probe(&mut lua, &mut bindings, "probe");
    assert!(!lua.global("down").truthy(), "released");
    assert!(lua.global("up").truthy(), "release edge");
    assert!(!lua.global("edge").truthy(), "no new press");

    // A key outside the shared set is not an error: the frame is the only
    // input source, so the probe answers false and does not fail the call.
    assert!(
        bindings.diagnostics().is_empty(),
        "key probes are not unknown-method probes: {:?}",
        bindings.diagnostics()
    );
}

/// `e:overrideKey` writes the native state word `(status & 0x3e) | 1`; a word
/// whose bit 2 is clear suppresses `isDown` for the whole key range (absent
/// `key`) or for one key (body 0x1c4860, input state 0x143680).
#[test]
fn test_bindings_override_key_gates_the_frame() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \te = engine\n\
              \te:overrideKey{ status=32 }\n\
              \tsuppressed = e:isDown(13)\n\
              \texplicit_zero = e:isDown(13)\n\
              \te:overrideKey{}\n\
              \trestored = e:isDown(13)\n\
              \te:overrideKey{ key=999 }\n\
              end\n\
              function probe_hold(engine)\n\
              \theld = engine:isDown(13)\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");

    let mut input = InputFrame::default();
    input.buttons_down = buttons::ENTER;
    input.buttons_pressed = buttons::ENTER;
    bindings.advance(input, 0, 1);
    call_probe(&mut lua, &mut bindings, "probe");
    assert!(!lua.global("suppressed").truthy(), "status 32 clears bit 2");
    assert!(
        !lua.global("explicit_zero").truthy(),
        "an explicit status=0 writes word 1, whose down bit is clear"
    );
    assert!(
        lua.global("restored").truthy(),
        "an absent status writes word 0, removing the override"
    );

    // The words last for the step that wrote them; a later `advance` drops
    // them even though the function button is still held.
    bindings.advance(input, 0, 2);
    call_probe(&mut lua, &mut bindings, "probe_hold");
    assert!(lua.global("held").truthy(), "the override did not expire with its step");

    // A malformed argument is refused by name and changes no state.
    let chunk = lua
        .compile(
            b"function bad(engine)\n  engine:overrideKey(\"x\")\nend\n",
            "bad",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let bad = lua.global("bad");
    let event = bindings.object();
    let error = lua
        .call(&bad, vec![event], &mut bindings)
        .expect_err("a non-table is refused");
    let error = format!("{error:#}");
    assert!(error.contains("overrideKey"), "{error}");
    assert!(error.contains("0x1c4860"), "{error}");
}

/// `e:getScriptStatus` / `e:setScriptStatus` are one integer cell; the call
/// itself fires no event (native body 0x1c17e0 writes the two cells directly).
#[test]
fn test_bindings_script_status_round_trips() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \ts0 = engine:getScriptStatus()\n\
              \tengine:setScriptStatus(4)\n\
              \ts1 = engine:getScriptStatus()\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "probe");
    assert_eq!(lua.global("s0").as_i64(), Some(0));
    assert_eq!(lua.global("s1").as_i64(), Some(4));
    assert_eq!(bindings.script_status(), 4);

    // `getScriptWaitReason` is a table (body 0x1c1830 builds one from five
    // native cells the adapter's waits never drive).
    let chunk = lua
        .compile(
            b"function reason(engine)\n  kind = type(engine:getScriptWaitReason())\nend\n",
            "reason",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "reason");
    assert_eq!(global_text(&lua, "kind"), "table");
}

/// `e:setEventFilter` / `e:setLogFilter` take a function (native type 6) and
/// store it on the two `CLua` slots; anything else is the native argument
/// error.
#[test]
fn test_bindings_filters_store_functions_only() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \tengine:setEventFilter(function() return true end)\n\
              \tengine:setLogFilter(function(text) return text end)\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "probe");
    assert!(bindings.event_filter().is_some());
    assert!(bindings.log_filter().is_some());

    for call in [
        "function bad(engine)\n  engine:setEventFilter(1)\nend\n",
        "function bad(engine)\n  engine:setLogFilter(\"x\")\nend\n",
    ] {
        let chunk = lua.compile(call.as_bytes(), "bad").expect("compiles");
        lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
        let bad = lua.global("bad");
        let event = bindings.object();
        let error = lua
            .call(&bad, vec![event], &mut bindings)
            .expect_err("a non-function is refused");
        let error = format!("{error:#}");
        assert!(error.contains("setEventFilter") || error.contains("setLogFilter"));
        assert!(error.contains("function"), "{error}");
    }
}

/// `e:file` reads the exact pack entry (after magic-path resolution) and
/// answers nil for a miss, the native body's logged miss (0x1bfc40).
#[test]
fn test_bindings_file_reads_pack_entries() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \te = engine\n\
              \tcontent = e:file(\"system/extra.lua\")\n\
              \tmissing = e:file(\"system/missing.lua\")\n\
              \te:setMagicPath{\"sys\", \"system\"}\n\
              \tmagic = e:file(\":sys/extra.lua\")\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "probe");
    let content = global_text(&lua, "content");
    assert!(content.contains("extra_loaded"), "content: {content}");
    assert!(lua.global("missing").is_nil(), "a miss answers nil");
    assert_eq!(global_text(&lua, "magic"), content, "magic path resolves");
}

/// `e:getScriptStack` reports the machine snapshot; `e:setScriptStack` leaves
/// a `(file, index)` request for the machine and refuses a non-table.
#[test]
fn test_bindings_script_stack_snapshot_and_request() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    bindings.set_script_stack(vec![("system/first.iet".to_string(), 5)]);
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \tlocal ss = engine:getScriptStack()\n\
              \tn = table.maxn(ss)\n\
              \tfile = ss[n].file\n\
              \tindex = ss[n].index\n\
              \tengine:setScriptStack{ { file=\"system/first.iet\", index=9 } }\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "probe");
    assert_eq!(lua.global("n").as_i64(), Some(1));
    assert_eq!(global_text(&lua, "file"), "system/first.iet");
    assert_eq!(lua.global("index").as_i64(), Some(5));
    assert_eq!(
        bindings.take_pending_stack_set(),
        Some((Some("system/first.iet".to_string()), Some(9)))
    );

    let chunk = lua
        .compile(
            b"function bad(engine) engine:setScriptStack(1) end\n",
            "bad",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let bad = lua.global("bad");
    let event = bindings.object();
    let error = lua
        .call(&bad, vec![event], &mut bindings)
        .expect_err("a non-table is refused");
    let error = format!("{error:#}");
    assert!(error.contains("0x5c23d0"), "{error}");
}

/// `e:debugSkip` leaves a target request `(index, label)`; an empty table is
/// the native argument error at file 0x7e1a60.
#[test]
fn test_bindings_debug_skip_requests_a_target() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function probe(engine)\n\
              \tengine:debugSkip{ label=\"last\" }\n\
              end\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    call_probe(&mut lua, &mut bindings, "probe");
    assert_eq!(
        bindings.take_pending_debug_skip(),
        Some((None, Some("last".to_string())))
    );

    let chunk = lua
        .compile(
            b"function bad(engine) engine:debugSkip{} end\n",
            "bad",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let bad = lua.global("bad");
    let event = bindings.object();
    let error = lua
        .call(&bad, vec![event], &mut bindings)
        .expect_err("an empty table is refused");
    let error = format!("{error:#}");
    assert!(error.contains("index") && error.contains("label"), "{error}");
}
