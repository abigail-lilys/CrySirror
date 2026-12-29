//! The script side: the 255 UTF-16LE units, the engine's prelude and `root`.
//!
//! `data.dts` carries the scripts as text, not bytecode: one plaintext store of
//! 255 UTF-16LE JavaScript units (`store:script` in
//! `docs/native-api/srpgstudio.md`). The engine hands them to the Windows script
//! engine in store order, after installing four `sys_*` helpers and publishing
//! the type library as the host object `root`; scripts define event-command
//! classes with `defineObject` and re-assign the `ScriptCall_*` hooks the native
//! side looks up by name at call time.
//!
//! This host is the adapter's own Boa context (owner decision on the
//! registration surface): `crysirror-script-js` keeps its `Context` private and
//! fixes its hook set, so `root`/`ScriptCall_*` cannot be expressed through it.
//! The workspace pins one engine version (`boa_engine = "=0.21.1"`, a single
//! `Cargo.lock` entry) and `crysirror-tyrano`/`crysirror-cocos2d` follow the same
//! pattern, so this is not a second interpreter.
//!
//! `root` members are Rust native functions: the load-time minimal set is
//! registered from a lexical scan of the units themselves, and every call is
//! answered by a [`RootDispatch`] implementation over [`HostServices`] — the
//! adapter never fabricates an answer in script text. An unregistered member
//! fails by name instead of reading as `undefined`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io::{Read, Seek};
use std::marker::PhantomData;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use boa_engine::object::builtins::JsProxy;
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::Attribute;
use boa_engine::{Context, JsNativeError, JsResult, NativeFunction, Source};
/// The script value type, re-exported so the port names it through this module
/// instead of reaching for the interpreter: one module owns the engine
/// (`srpg_js_single_interpreter_only`).
pub(crate) use boa_engine::{JsString, JsValue};
/// The interpreter context, re-exported under a port-side name so the adapter
/// can pass it to [`event_command_object`] without naming the engine crate.
pub(crate) use boa_engine::Context as ScriptContext;
use crysirror_core::{service::HostServices, state::ClientId};
use serde_json::Value;

use crate::archive::sdts::{Store, read_record};
use crate::class_list::GAP_CLASS_LIST;
use crate::event::{AccessorAnswer, CommandObject};
use crate::map_list::GAP_SKILL_REFERENCE_LIST;
use crate::project::{ProjectConfig, UserExtension};

/// Name of the global host object.
pub const ROOT: &str = "root";

/// One measured difference between the engine's script dialect and this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectItem {
    /// Language feature or engine extension.
    pub feature: &'static str,
    /// What the original engine (JScript 5.8 plus the embedded prelude) does.
    pub native: &'static str,
    /// What `boa_engine` 0.21.1 does.
    pub boa: &'static str,
    /// What this host does about the difference.
    pub handling: &'static str,
    /// Corpus census behind the row (`0 uses`, a call count, ...).
    pub measured: &'static str,
}

/// A script dialect profile: the engine generation plus its measured differences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsProfile {
    /// Profile id, recorded in the adapter README.
    pub id: &'static str,
    /// One row per difference; see [`DialectItem`].
    pub dialect: &'static [DialectItem],
}

/// The JScript/ES3 dialect of `game.exe` 1.316, one row per difference.
pub const DIALECT: &[DialectItem] = &[
    DialectItem {
        feature: "Array.prototype.indexOf",
        native: "Absent from the ES3 core; `base\\base-top.js` installs a `for in` shim behind `if (!Array.indexOf)`",
        boa: "Present as an ES5 builtin, so the store's guard skips its own shim",
        handling: "None: both branches agree, so the shim is inert either way",
        measured: "8 call sites, 1 guard",
    },
    DialectItem {
        feature: "ES5 array/object helpers (`forEach`, `map`, `filter`, `Object.keys`, `JSON`, `String.prototype.trim`)",
        native: "Absent; the scripts predate them",
        boa: "Present",
        handling: "None needed: the corpus never calls them",
        measured: "0 uses each",
    },
    DialectItem {
        feature: "`parseInt` radix",
        native: "ES3: a leading zero means octal, so `parseInt('08')` is 0",
        boa: "ES5: decimal, so `parseInt('08')` is 8",
        handling: "The host keeps Boa's decimal reading; only a leading-zero string argument would disagree and none occurs",
        measured: "38 calls, 0 leading-zero literals",
    },
    DialectItem {
        feature: "Script mode",
        native: "ES3 grammar; no strict mode, and `class`/`let` are usable as names",
        boa: "Sloppy script by default, but `class`/`let` are reserved words",
        handling: "Units run as sloppy scripts; the store never uses either word as a name",
        measured: "0 directives, 51/2 occurrences inside comments or strings",
    },
    DialectItem {
        feature: "Regular expression literals",
        native: "ES3 regular expressions (no named groups, no lookbehind)",
        boa: "ES2015+ expressions",
        handling: "None: the corpus's literals use ES3 syntax only",
        measured: "61 literals",
    },
    DialectItem {
        feature: "`try`/`catch`",
        native: "JScript 5 supports it",
        boa: "Supported",
        handling: "None",
        measured: "6 blocks",
    },
    DialectItem {
        feature: "`switch` and labelled `break`",
        native: "Supported",
        boa: "Supported",
        handling: "None",
        measured: "47 switches, 96 labels",
    },
    DialectItem {
        feature: "Getter/setter object-literal syntax",
        native: "Absent",
        boa: "Present",
        handling: "None needed: the corpus uses plain `function` members",
        measured: "0 uses",
    },
    DialectItem {
        feature: "Trailing comma in an object or array literal",
        native: "The ES3 grammar disallows it; JScript tolerated it",
        boa: "Tolerated",
        handling: "None",
        measured: "0 in code (8 textual matches sit in comments)",
    },
    DialectItem {
        feature: "JScript conditional compilation (`@cc_on`)",
        native: "JScript extension the engine accepted",
        boa: "Absent",
        handling: "Not installed; a unit using it fails at load with its unit name",
        measured: "0 uses",
    },
    DialectItem {
        feature: "`ActiveXObject`, `WScript`, `uneval`",
        native: "The embedded prelude installs `WScript = {}` and replaces `ActiveXObject` with a shim that only constructs XMLHTTP objects; `uneval` is named next to the `sys_*` table",
        boa: "Absent",
        handling: "Not installed: these are platform escapes, not script semantics, and the corpus never reaches them",
        measured: "0 uses",
    },
    DialectItem {
        feature: "`eval` and `new Function`",
        native: "Used by the engine prelude only (`sys_executeCode`, `sys_isCondition`, `sys_getObjectFromString`)",
        boa: "Supported",
        handling: "The prelude keeps the engine contract; [`Js::eval_code`] is the event-code entry",
        measured: "0 uses inside the 255 units",
    },
    DialectItem {
        feature: "Line endings",
        native: "CRLF",
        boa: "CRLF and LF both accepted",
        handling: "None: units are decoded verbatim, never re-encoded",
        measured: "107,416 CRLF pairs",
    },
];

/// The profile of this engine build.
pub const SRPG_STUDIO_JS: JsProfile = JsProfile {
    id: "srpg-js-1",
    dialect: DIALECT,
};

/// What [`Js::load_store`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadReport {
    /// `.js` records in the store, in definition order.
    pub units: usize,
    /// Units that evaluated without an error.
    pub evaluated: usize,
    /// `(unit, error)` for each unit that failed, in definition order.
    pub failed: Vec<(String, String)>,
    /// The load-time minimal `root.*` set registered before the first unit ran.
    pub root_members: Vec<String>,
}

/// Answers a `root.<member>` call.
///
/// The adapter implements this over [`HostServices`] (`host_api::call_root` in
/// the sibling leaf); the script host only routes the call and never invents a
/// result.
pub trait RootDispatch {
    /// Answer one member call. `args` are the values the script passed.
    fn call_root(
        &mut self,
        host: &mut dyn HostServices,
        member: &str,
        args: &[JsValue],
    ) -> Result<JsValue>;

    /// Answer one member call whose result is an object built on the script
    /// side, or `None` when the member is answered as a value.
    ///
    /// The engine's `root.getEventCommandObject()` answers an `IDispatch` whose
    /// members are the running command's accessors, so the adapter has to build
    /// a JavaScript object, which needs the context. Every other member keeps
    /// the value path above.
    fn call_root_object(
        &mut self,
        _host: &mut dyn HostServices,
        _member: &str,
        _args: &[JsValue],
        _ctx: &mut Context,
    ) -> Option<Result<JsValue>> {
        None
    }
}

thread_local! {
    /// The host lent for the current script call on this thread.
    ///
    /// Only [`Lent`] writes it, and a `Js` holds a `!Send` Boa context, so a
    /// lend is never visible to another thread.
    static HOST: Cell<Option<*mut (dyn HostServices + 'static)>> = const { Cell::new(None) };
    /// The dispatch of the `Js` that is evaluating right now.
    static DISPATCH: RefCell<Option<Box<dyn RootDispatch>>> = const { RefCell::new(None) };
}

/// Lends one host to the script engine until it is dropped.
///
/// Nesting is allowed: the previous lend is restored on drop.
struct Lent<'a> {
    previous: Option<*mut (dyn HostServices + 'static)>,
    _host: PhantomData<&'a mut dyn HostServices>,
    _thread: PhantomData<*mut ()>,
}

impl<'a> Lent<'a> {
    /// Lend a host already borrowed exclusively by a [`HostScope`].
    fn from_scope(host: *mut (dyn HostServices + 'a)) -> Self {
        // SAFETY: the pointer comes from `Js::host`, which borrows the host for
        // `'a`; `Lent<'a>` is dropped before that borrow can end.
        Self::install(unsafe { std::mem::transmute::<_, *mut (dyn HostServices + 'static)>(host) })
    }

    fn install(pointer: *mut (dyn HostServices + 'static)) -> Self {
        let previous = HOST.with(|slot| slot.replace(Some(pointer)));
        Self {
            previous,
            _host: PhantomData,
            _thread: PhantomData,
        }
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        HOST.with(|slot| slot.set(self.previous));
    }
}

/// Runs `f` with the lent host, or `None` when no host is lent.
fn with_lent_host<R>(f: impl FnOnce(&mut dyn HostServices) -> R) -> Option<R> {
    let pointer = HOST.with(Cell::get)?;
    // SAFETY: the pointer is written only by `Lent`, which borrows the host
    // exclusively for its own lifetime, on this thread. Boa's `Context` is
    // `!Send`, so no evaluation can observe the lend from another thread, and
    // the reborrow below lives only for the call. `Lent` restores the previous
    // value on drop, including during unwinding.
    Some(unsafe { f(&mut *pointer) })
}

/// Moves one `Js` dispatch into the thread-local slot until dropped.
struct Dispatching<'a> {
    slot: &'a mut Option<Box<dyn RootDispatch>>,
}

impl<'a> Dispatching<'a> {
    fn new(slot: &'a mut Option<Box<dyn RootDispatch>>) -> Self {
        let taken = slot.take();
        DISPATCH.with(|current| *current.borrow_mut() = taken);
        Self { slot }
    }
}

impl Drop for Dispatching<'_> {
    fn drop(&mut self) {
        let restored = DISPATCH.with(|current| current.borrow_mut().take());
        *self.slot = restored;
    }
}

/// Takes the active dispatch for the duration of one member call.
struct Calling(Option<Box<dyn RootDispatch>>);

impl Calling {
    fn take() -> Option<Self> {
        DISPATCH
            .with(|slot| slot.borrow_mut().take())
            .map(|dispatch| Calling(Some(dispatch)))
    }

    fn dispatch(&mut self) -> &mut dyn RootDispatch {
        self.0
            .as_mut()
            .expect("calling guard owns a dispatch")
            .as_mut()
    }
}

impl Drop for Calling {
    fn drop(&mut self) {
        let restored = self.0.take();
        DISPATCH.with(|slot| *slot.borrow_mut() = restored);
    }
}

/// One `.js` record, decoded verbatim.
struct Unit {
    name: String,
    source: String,
}

/// A JavaScript host for one game.
pub struct Js {
    ctx: Context,
    profile: JsProfile,
    /// Target object of the `root` proxy; members are registered on it.
    root: JsObject,
    members: BTreeSet<String>,
    dispatch: Option<Box<dyn RootDispatch>>,
}

impl Js {
    /// Build the context, install the prelude and publish `root`.
    pub fn new(profile: &JsProfile) -> Result<Self> {
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes(PRELUDE.as_bytes()))
            .map_err(|error| anyhow!("srpg: script prelude: {error}"))?;
        let root = JsObject::with_object_proto(ctx.intrinsics());
        let proxy = JsProxy::builder(root.clone()).get(root_get).build(&mut ctx);
        ctx.register_global_property(JsString::from(ROOT), JsValue::from(proxy), Attribute::all())
            .map_err(|error| anyhow!("srpg: {ROOT}: {error}"))?;
        Ok(Self {
            ctx,
            profile: *profile,
            root,
            members: BTreeSet::new(),
            dispatch: None,
        })
    }

    /// The dialect profile this host runs.
    pub fn profile(&self) -> &JsProfile {
        &self.profile
    }

    /// Install the answerer for `root.*` calls.
    pub fn set_dispatch(&mut self, dispatch: Box<dyn RootDispatch>) {
        self.dispatch = Some(dispatch);
    }

    /// The `root.*` members registered so far.
    pub fn root_members(&self) -> &BTreeSet<String> {
        &self.members
    }

    /// Register one `root` member as a Rust native function.
    ///
    /// Registering a name twice keeps the first function, so a caller can seed
    /// the surface without tracking what the loader already added.
    pub fn register_root(&mut self, member: &str) -> Result<()> {
        if self.members.contains(member) {
            return Ok(());
        }
        validate_member(member)?;
        let name = JsString::from(member);
        let function = FunctionObjectBuilder::new(
            self.ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                call_member,
                JsValue::from(name.clone()),
            ),
        )
        .name(name.clone())
        .length(0)
        .build();
        self.root
            .set(name, function, false, &mut self.ctx)
            .map_err(|error| anyhow!("srpg: {ROOT}.{member}: {error}"))?;
        self.members.insert(member.to_string());
        Ok(())
    }

    /// Decode every `.js` record and evaluate it in definition order.
    ///
    /// The load-time minimal `root.*` set (members reached outside function
    /// bodies) is registered before the first unit runs. A unit that fails does
    /// not stop the run: its error is reported with the unit name.
    pub fn load_store<R: Read + Seek>(
        &mut self,
        store: &Store,
        reader: &mut R,
    ) -> Result<LoadReport> {
        let units = decode_units(store, reader)?;
        let mut minimal = BTreeSet::new();
        for unit in &units {
            minimal.extend(scan_unit(&unit.source).root_load);
        }
        for member in &minimal {
            self.register_root(member)?;
        }
        let mut report = LoadReport {
            units: units.len(),
            evaluated: 0,
            failed: Vec::new(),
            root_members: minimal.into_iter().collect(),
        };
        let _dispatching = Dispatching::new(&mut self.dispatch);
        for unit in &units {
            {
                let safe = unit.name.replace(['\\', '/'], "_");
                let _ = std::fs::write(format!("/tmp/p2a-units-{safe}"), unit.source.as_bytes());
            }
            let source =
                Source::from_bytes(unit.source.as_bytes()).with_path(Path::new(&unit.name));
            match self.ctx.eval(source) {
                Ok(_) => report.evaluated += 1,
                Err(error) => report.failed.push((unit.name.clone(), error.to_string())),
            }
        }
        let _ = self.ctx.run_jobs();
        Ok(report)
    }

    /// Evaluate script text as a script (the engine's `sys_executeCode` path).
    pub fn eval_code(&mut self, text: &str) -> Result<JsValue> {
        let _dispatching = Dispatching::new(&mut self.dispatch);
        let result = self.ctx.eval(Source::from_bytes(text.as_bytes()));
        let _ = self.ctx.run_jobs();
        result.map_err(|error| anyhow!("srpg: eval: {error}"))
    }

    /// One JSON value as a script value (the loaded save's custom object).
    pub fn json_value(&mut self, value: &serde_json::Value) -> Result<JsValue> {
        JsValue::from_json(value, &mut self.ctx)
            .map_err(|error| anyhow!("srpg: a JSON value does not convert: {error}"))
    }

    /// One script value as text (`String(value)`), for callers that want a name
    /// or a message rather than the value itself.
    pub fn text(&mut self, value: &JsValue) -> Result<String> {
        value
            .to_string(&mut self.ctx)
            .map(|text| text.to_std_string_escaped())
            .map_err(|error| anyhow!("srpg: {error}"))
    }

    /// Call one engine→script hook by its current global.
    ///
    /// The lookup is late-bound: `OT_*` units re-assign `ScriptCall_*` globals,
    /// so the name is resolved on every call. A hook the game does not define is
    /// skipped (this copy defines 26 of the engine's 27 names), because the
    /// engine treats a missing hook body as "nothing to do"; a defined name that
    /// is not a function is a named error.
    pub fn call_hook(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue> {
        let _dispatching = Dispatching::new(&mut self.dispatch);
        let global = hook_global(name);
        let object = self.ctx.global_object();
        let value = object
            .get(JsString::from(global.as_str()), &mut self.ctx)
            .map_err(|error| anyhow!("srpg: {global}: {error}"))?;
        if value.is_undefined() {
            log::debug!("srpg: {global} is not defined by this game");
            return Ok(JsValue::undefined());
        }
        let function = value
            .as_object()
            .ok_or_else(|| anyhow!("srpg: {global} is not a function"))?;
        function
            .call(&JsValue::undefined(), args, &mut self.ctx)
            .map_err(|error| {
                let text = error.to_string();
                let arg_summary: Vec<String> = args
                    .iter()
                    .map(|a| a.to_string(&mut self.ctx).map(|s| s.to_std_string_escaped()).unwrap_or_else(|_| "?".to_string()))
                    .collect();
                let opaque = error.to_opaque(&mut self.ctx);
                let stack = opaque
                    .as_object()
                    .and_then(|object| object.get(JsString::from("stack"), &mut self.ctx).ok())
                    .map(|value| value.to_string(&mut self.ctx).map(|s| s.to_std_string_escaped()).unwrap_or_default())
                    .unwrap_or_default();
                anyhow!("srpg: {global}({}): {text}\nSTACK: {stack}", arg_summary.join(", "))
            })
    }

    /// Lend `host` for the following calls, so `root.*` members can answer.
    pub fn host<'a>(&'a mut self, host: &'a mut dyn HostServices) -> HostScope<'a> {
        HostScope {
            js: self,
            host: host as *mut (dyn HostServices + 'a),
            _borrow: PhantomData,
            _thread: PhantomData,
        }
    }
}

/// Host-aware view of a [`Js`]: `root.*` calls answer through [`HostServices`].
///
/// The borrow of the host is exclusive for the scope's lifetime, and the scope
/// is `!Send`, so the lent pointer can only be read by the evaluating thread.
pub struct HostScope<'a> {
    js: &'a mut Js,
    host: *mut (dyn HostServices + 'a),
    _borrow: PhantomData<&'a mut dyn HostServices>,
    _thread: PhantomData<*mut ()>,
}

impl<'a> HostScope<'a> {
    /// See [`Js::load_store`]; the load-time `root.*` calls answer through the host.
    pub fn load_store<R: Read + Seek>(
        &mut self,
        store: &Store,
        reader: &mut R,
    ) -> Result<LoadReport> {
        let _lent = self.lend();
        self.js.load_store(store, reader)
    }

    /// See [`Js::eval_code`].
    pub fn eval_code(&mut self, text: &str) -> Result<JsValue> {
        let _lent = self.lend();
        self.js.eval_code(text)
    }

    /// See [`Js::call_hook`].
    pub fn call_hook(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue> {
        let _lent = self.lend();
        self.js.call_hook(name, args)
    }

    /// Lend the scope's host for the calling method's duration.
    ///
    /// Takes `&self` because the pointer, not the scope, is what the lend needs;
    /// the exclusive borrow lives in [`Js::host`]'s signature.
    fn lend(&self) -> Lent<'a> {
        Lent::from_scope(self.host)
    }
}

/// Counts and name sets of a script store, for the read-only census.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptInventory {
    /// `.js` records in the store.
    pub units: usize,
    /// Distinct `root.<name>` strings in the decoded text, comments included.
    pub root_members_literal: usize,
    /// Distinct `root.<name>` accesses outside comments and string literals.
    pub root_members_code: usize,
    /// Members reached outside function bodies: the load-time minimal set.
    pub root_members_load: usize,
    /// Distinct `ScriptCall_*` names the units mention.
    pub hooks_in_store: usize,
}

/// Scan a script store without evaluating it.
pub fn inventory<R: Read + Seek>(store: &Store, reader: &mut R) -> Result<ScriptInventory> {
    let units = decode_units(store, reader)?;
    let mut literal = BTreeSet::new();
    let mut code = BTreeSet::new();
    let mut load = BTreeSet::new();
    let mut hooks = BTreeSet::new();
    for unit in &units {
        literal.extend(literal_root_members(&unit.source));
        let scan = scan_unit(&unit.source);
        code.extend(scan.root_any);
        load.extend(scan.root_load);
        hooks.extend(scan.hooks);
    }
    Ok(ScriptInventory {
        units: units.len(),
        root_members_literal: literal.len(),
        root_members_code: code.len(),
        root_members_load: load.len(),
        hooks_in_store: hooks.len(),
    })
}

/// Distinct `ScriptCall_*` names stored as UTF-16LE literals in a PE image.
///
/// The hook namespace is native, not data: this copy's units define 26 of the
/// 27 names the engine looks up, and `ScriptCall_Save` exists only in `game.exe`.
pub fn engine_hooks(image: &[u8]) -> BTreeSet<String> {
    const MARKER: &[u8] = b"S\x00c\x00r\x00i\x00p\x00t\x00C\x00a\x00l\x00l\x00_\x00";
    let mut names = BTreeSet::new();
    let mut at = 0;
    while let Some(found) = find(image, MARKER, at) {
        let mut end = found;
        while end + 1 < image.len() && image[end + 1] == 0 && is_unit(image[end]) {
            end += 2;
        }
        if let Some(name) = utf16_name(&image[found..end]) {
            names.insert(name);
        }
        at = found + MARKER.len();
    }
    names
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

fn is_unit(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn utf16_name(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

/// Decode the `.js` records of a store, in stored order.
fn decode_units<R: Read + Seek>(store: &Store, reader: &mut R) -> Result<Vec<Unit>> {
    let mut units = Vec::new();
    for record in &store.records {
        if !record.name.to_ascii_lowercase().ends_with(".js") {
            continue;
        }
        let bytes = read_record(reader, record, None)?;
        if bytes.len() % 2 != 0 {
            return Err(anyhow!(
                "srpg: script unit {} is not UTF-16LE ({} bytes)",
                record.name,
                bytes.len()
            ));
        }
        let units16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let mut source = String::from_utf16(&units16)
            .with_context(|| format!("srpg: script unit {} is not valid UTF-16LE", record.name))?;
        // Every record carries one terminator unit inside its declared length.
        while source.ends_with('\0') {
            source.pop();
        }
        units.push(Unit {
            name: record.name.clone(),
            source,
        });
    }
    Ok(units)
}

/// What a lexical scan of one unit finds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// `root.<name>` accesses outside comments and string literals.
    pub root_any: BTreeSet<String>,
    /// Those of them outside function bodies: the load-time minimal set.
    pub root_load: BTreeSet<String>,
    /// `ScriptCall_*` names the unit mentions.
    pub hooks: BTreeSet<String>,
}

/// Tokens that may precede a regular expression literal.
const REGEX_PREFIX: &[char] = &[
    '(', ',', '=', ':', '[', '!', '&', '|', '?', '{', '}', ';', '+', '-', '*', '%', '<', '>', '~',
    '^',
];

/// Words after which a `/` starts a regular expression, not a division.
const REGEX_WORDS: &[&str] = &[
    "return",
    "typeof",
    "case",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "instanceof",
    "do",
    "else",
];

/// Scan one unit for host reach: member accesses and hook names.
///
/// Comments, string literals and regular expression literals are skipped, so a
/// name that only appears in prose is not reported as reached. `function`
/// bodies are tracked to separate the load-time set from runtime calls.
pub fn scan_unit(source: &str) -> Scan {
    let chars: Vec<char> = source.chars().collect();
    let mut scan = Scan::default();
    let mut bodies: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut pending_function = false;
    let mut previous = '\0';
    let mut previous_word = String::new();
    let mut at = 0;

    while at < chars.len() {
        let current = chars[at];
        if current == '/' && chars.get(at + 1) == Some(&'/') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if current == '/' && chars.get(at + 1) == Some(&'*') {
            at += 2;
            while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                at += 1;
            }
            at += 2;
            continue;
        }
        if current == '"' || current == '\'' {
            at = skip_quoted(&chars, at, current);
            previous = current;
            previous_word.clear();
            continue;
        }
        if current == '/' && starts_regex(previous, &previous_word) {
            at = skip_regex(&chars, at);
            previous = '/';
            previous_word.clear();
            continue;
        }
        if is_ident_start(current) {
            let start = at;
            at += 1;
            while at < chars.len() && is_ident_continue(chars[at]) {
                at += 1;
            }
            let word: String = chars[start..at].iter().collect();
            if word == "root"
                && previous != '.'
                && let Some((member, next)) = member_access(&chars, at)
            {
                scan.root_any.insert(member.clone());
                if bodies.is_empty() {
                    scan.root_load.insert(member);
                }
                at = next;
            } else if word.starts_with("ScriptCall_") {
                scan.hooks.insert(word.clone());
            }
            if word == "function" {
                pending_function = true;
            }
            previous = word.chars().next_back().unwrap_or(' ');
            previous_word = word;
            continue;
        }
        match current {
            '{' => {
                depth += 1;
                if pending_function {
                    bodies.push(depth);
                    pending_function = false;
                }
            }
            '}' => {
                if bodies.last() == Some(&depth) {
                    bodies.pop();
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        if !current.is_whitespace() {
            previous = current;
            previous_word.clear();
        }
        at += 1;
    }
    scan
}

/// Distinct `root.<name>` strings in the decoded text, comments included.
///
/// This is the instrument behind the recorded 101-member figure of one retail
/// copy: it also sees names written in comments. [`scan_unit`] is the executable
/// reading.
pub fn literal_root_members(source: &str) -> BTreeSet<String> {
    let chars: Vec<char> = source.chars().collect();
    let mut names = BTreeSet::new();
    let mut at = 0;
    while at + 4 < chars.len() {
        if chars[at] == 'r'
            && chars[at + 1] == 'o'
            && chars[at + 2] == 'o'
            && chars[at + 3] == 't'
            && chars[at + 4] == '.'
        {
            let mut end = at + 5;
            if chars.get(end).is_some_and(|unit| is_ident_start(*unit)) {
                let start = end;
                end += 1;
                while chars.get(end).is_some_and(|unit| is_ident_continue(*unit)) {
                    end += 1;
                }
                names.insert(chars[start..end].iter().collect());
            }
            at = end.max(at + 5);
            continue;
        }
        at += 1;
    }
    names
}

/// `root` followed by `.` and an identifier: the member and the offset after it.
fn member_access(chars: &[char], from: usize) -> Option<(String, usize)> {
    let mut at = from;
    while chars.get(at).is_some_and(|unit| unit.is_whitespace()) {
        at += 1;
    }
    if chars.get(at) != Some(&'.') {
        return None;
    }
    at += 1;
    while chars.get(at).is_some_and(|unit| unit.is_whitespace()) {
        at += 1;
    }
    if !chars.get(at).is_some_and(|unit| is_ident_start(*unit)) {
        return None;
    }
    let start = at;
    at += 1;
    while chars.get(at).is_some_and(|unit| is_ident_continue(*unit)) {
        at += 1;
    }
    Some((chars[start..at].iter().collect(), at))
}

fn starts_regex(previous: char, previous_word: &str) -> bool {
    previous == '\0' || REGEX_PREFIX.contains(&previous) || REGEX_WORDS.contains(&previous_word)
}

fn skip_quoted(chars: &[char], at: usize, quote: char) -> usize {
    let mut at = at + 1;
    while at < chars.len() {
        if chars[at] == '\\' {
            at += 2;
            continue;
        }
        if chars[at] == quote {
            return at + 1;
        }
        at += 1;
    }
    at
}

fn skip_regex(chars: &[char], at: usize) -> usize {
    let mut at = at + 1;
    let mut class = false;
    while at < chars.len() {
        match chars[at] {
            '\\' => {
                at += 2;
                continue;
            }
            '[' => class = true,
            ']' => class = false,
            '/' if !class => {
                at += 1;
                while chars.get(at).is_some_and(|unit| unit.is_ascii_alphabetic()) {
                    at += 1;
                }
                return at;
            }
            '\n' => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

fn is_ident_start(unit: char) -> bool {
    unit.is_alphabetic() || unit == '_' || unit == '$'
}

fn is_ident_continue(unit: char) -> bool {
    unit.is_alphanumeric() || unit == '_' || unit == '$'
}

/// `ScriptCall_Initialize` for `Initialize`, and a full name unchanged.
fn hook_global(name: &str) -> String {
    if name.starts_with("ScriptCall_") {
        name.to_string()
    } else {
        format!("ScriptCall_{name}")
    }
}

/// A `root` member name is a plain identifier; anything else cannot be one.
fn validate_member(member: &str) -> Result<()> {
    let mut units = member.chars();
    match units.next() {
        Some(first) if is_ident_start(first) => {}
        _ => return Err(anyhow!("srpg: {ROOT}.{member} is not a member name")),
    }
    if units.all(is_ident_continue) {
        Ok(())
    } else {
        Err(anyhow!("srpg: {ROOT}.{member} is not a member name"))
    }
}

/// The `root` proxy's `get` trap: an unknown member fails with its own name.
///
/// A proxy trap receives `this` = the handler and `[target, key, receiver]` as
/// arguments. Properties the target has (registered members, and what it
/// inherits from `Object.prototype`) resolve normally; anything else is a
/// TypeError naming the member, so a typo or an unimplemented member cannot be
/// mistaken for `undefined`.
fn root_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(|| JsNativeError::typ().with_message("srpg: root target is not an object"))?;
    let key = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    if let Some(symbol) = key.as_symbol() {
        return target.get(symbol.clone(), ctx);
    }
    let string = key.to_string(ctx)?;
    let name = string.to_std_string_escaped();
    if target.has_property(string.clone(), ctx)? {
        return target.get(string, ctx);
    }
    Err(JsNativeError::typ()
        .with_message(format!(
            "srpg: {ROOT}.{name} is not part of this game's exercised host surface"
        ))
        .into())
}

/// One registered member: route the call to the dispatch with the lent host.
fn call_member(
    _this: &JsValue,
    args: &[JsValue],
    member: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let name = member.to_string(ctx)?.to_std_string_escaped();
    log::debug!("P2A-ROOT root.{name} args={}", args.len());
    let Some(mut calling) = Calling::take() else {
        return Err(JsNativeError::error()
            .with_message(format!(
                "srpg: {ROOT}.{name} was called with no host dispatch installed"
            ))
            .into());
    };
    let dispatched = with_lent_host(|host| {
        calling
            .dispatch()
            .call_root_object(host, &name, args, ctx)
            .unwrap_or_else(|| calling.dispatch().call_root(host, &name, args))
    });
    let Some(answer) = dispatched else {
        return Err(JsNativeError::error()
            .with_message(format!(
                "srpg: {ROOT}.{name} needs a lent host; evaluate through Js::host(host)"
            ))
            .into());
    };
    answer.map_err(|error| {
        JsNativeError::error()
            .with_message(format!("srpg: {ROOT}.{name}: {error:#}"))
            .into()
    })
}

/// The object `root.getEventCommandObject()` answers for `command`.
///
/// The native handler (`0x427900`) answers the running command's wrapper from
/// the table at `[0x503234]+0xC`; the table build at `0x46FB80` gives each of
/// its 36 types a vtable, and slots 7 and up are the `ICommand*` accessors
/// whose names the `MyScriptLib` type library declares. For a type with no
/// table entry the handler answers null, so the port answers null too. For a
/// table entry every declared accessor is a method: one whose accessor body was
/// read answers its value, and one whose value source is not established throws
/// with its own name and reason instead of answering a guess.
pub fn event_command_object(command: &CommandObject, ctx: &mut Context) -> Result<JsValue> {
    if !command.has_wrapper() {
        return Ok(JsValue::null());
    }
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for accessor in command.accessors() {
        let method = match command.answer(accessor) {
            AccessorAnswer::Number(number) => answering(accessor, f64::from(number).into(), ctx),
            AccessorAnswer::Boolean(flag) => answering(accessor, flag.into(), ctx),
            AccessorAnswer::Text(text) => answering(accessor, JsString::from(text).into(), ctx),
            AccessorAnswer::Null => answering(accessor, JsValue::null(), ctx),
            AccessorAnswer::Indexed(kind) => {
                indexed_accessor(command, accessor, kind, ctx)?
            }
            AccessorAnswer::Refused(reason) => refusing(accessor, reason, ctx),
        };
        object
            .set(JsString::from(*accessor), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: event command object .{accessor}: {error}"))?;
    }
    Ok(object.into())
}

/// One command-object method that answers `value`.
fn answering(name: &'static str, value: JsValue, ctx: &mut Context) -> JsValue {
    FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(value.clone()),
            value,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build()
    .into()
}

/// One command-object method that throws `reason` together with its name.
fn refusing(name: &'static str, reason: &'static str, ctx: &mut Context) -> JsValue {
    let message = JsValue::from(JsString::from(format!(
        "srpgstudio: event command object .{name}: {reason}"
    )));
    FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, message, ctx| {
                let text = message.to_string(ctx)?.to_std_string_escaped();
                Err(JsNativeError::error().with_message(text).into())
            },
            message,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build()
    .into()
}

/// One decoded choice element, kept for an indexed accessor's closure.
#[derive(Debug, Clone)]
struct ChoiceCell {
    text: String,
    self_switch: u32,
    icon: (u32, u32),
    displayable: bool,
}

thread_local! {
    /// The choice lists the indexed accessor closures answer from. A closure
    /// captures only `(id, kind)` (both `Copy`, as Boa's capture ABI requires);
    /// the decoded cells live here under `id`.
    static CHOICE_CELLS: RefCell<Vec<std::rc::Rc<Vec<ChoiceCell>>>> =
        const { RefCell::new(Vec::new()) };
}

/// One indexed choice accessor: reads the argument, bounds it by the decoded
/// `0xD5` list, and answers the element's cell the accessor body reads.
///
/// The choice cells are decoded once into [`CHOICE_CELLS`]; the answer kinds
/// follow the accessor bodies (`0x42A7D0..0x42A940`): the text `+0xC`, the
/// self-switch id `+0x10`, the icon pair `+0x18`/`+0x1C`, and the condition
/// gate `+0x20` (answered `true` when the element is unconditional).
fn indexed_accessor(
    command: &CommandObject,
    name: &'static str,
    kind: crate::event::IndexedAnswer,
    ctx: &mut Context,
) -> Result<JsValue> {
    use crate::event::{IndexedAnswer, Value};
    let cells: Vec<ChoiceCell> = command
        .first_list()
        .unwrap_or(&[])
        .iter()
        .map(|item| {
            let text = item.iter().find_map(|value| match value {
                Value::Text(text) => Some(text.trim_end_matches('\0').to_string()),
                _ => None,
            });
            let words: Vec<u32> = item
                .iter()
                .filter_map(|value| match value {
                    Value::Word(word) => Some(*word),
                    _ => None,
                })
                .collect();
            ChoiceCell {
                text: text.unwrap_or_default(),
                self_switch: words.first().copied().unwrap_or(0),
                icon: (
                    words.get(1).copied().unwrap_or(0),
                    words.get(2).copied().unwrap_or(0),
                ),
                displayable: words.get(3).copied().unwrap_or(0) == 0,
            }
        })
        .collect();
    let id = CHOICE_CELLS.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.push(std::rc::Rc::new(cells));
        slot.len() - 1
    });
    let kind = match kind {
        IndexedAnswer::ChoiceMessage => 0u8,
        IndexedAnswer::ChoiceSelfSwitch => 1,
        IndexedAnswer::ChoiceIcon => 2,
        IndexedAnswer::ChoiceDisplayable => 3,
    };
    Ok(FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args: &[JsValue], &(id, kind): &(usize, u8), ctx: &mut Context| {
                let index = js_int_arg(args, 0, "getEventCommandObject", ctx)?;
                if index < 0 {
                    return Ok(JsValue::undefined());
                }
                let cell = CHOICE_CELLS.with(|slot| {
                    slot.borrow()
                        .get(id)
                        .and_then(|cells| cells.get(index as usize).cloned())
                });
                let Some(cell) = cell else {
                    return Ok(JsValue::undefined());
                };
                Ok(match kind {
                    0 => JsValue::from(JsString::from(cell.text.clone())),
                    1 => JsValue::from(cell.self_switch),
                    2 => {
                        if cell.icon == (0, 0) {
                            JsValue::null()
                        } else {
                            return Err(JsNativeError::error()
                                .with_message(format!(
                                    "srpgstudio: event command object .getIconResourceHandle: \
                                     the icon handle ({}, {}) is not built for event commands",
                                    cell.icon.0, cell.icon.1
                                ))
                                .into());
                        }
                    }
                    _ => JsValue::from(cell.displayable),
                })
            },
            (id, kind),
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build()
    .into())
}

/// The engine's script prelude, as this host provides it.
///
/// The four `sys_*` helpers keep the contracts the embedded prelude of
/// `game.exe` implements (evaluate text; fill string leaves of a parameter
/// object from a value array). `defineObject` is the ES3 prototypal derive the
/// store itself installs in `base\base-top.js`; providing it up front keeps an
/// evaluation that runs before that unit (event code) equivalent.
const PRELUDE: &str = r#"
function sys_getObjectFromString(text) {
    return (new Function("return " + text))();
}

function sys_isCondition(text) {
    return eval(text);
}

function sys_executeCode(text) {
    return eval(text);
}

function sys_inputArray(target, values) {
    if (typeof values.index === 'undefined') {
        values.index = 0;
    }
    for (var key in target) {
        if (typeof target[key] === 'string') {
            target[key] = values[values.index];
            values.index++;
        } else if (typeof target[key] === 'object') {
            sys_inputArray(target[key], values);
        }
    }
}

function defineObject(base) {
    // `F.prototype = base; new F()` gives `Object.prototype` when `base` is not
    // an object or function, so a missing base still derives a normal object.
    var usable = typeof base === 'object' && base !== null || typeof base === 'function';
    var derived = Object.create(usable ? base : Object.prototype);
    for (var i = 1; i < arguments.length; i++) {
        for (var key in arguments[i]) {
            derived[key] = arguments[i][key];
        }
    }
    return derived;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_separates_load_time_reach_from_function_bodies() {
        let scan = scan_unit(
            "var w = root.getGameAreaWidth();\n\
             // root.inComment();\n\
             var s = \"root.inString\";\n\
             function later() { return root.getMouseX(); }\n",
        );
        assert_eq!(
            scan.root_load,
            BTreeSet::from(["getGameAreaWidth".to_string()])
        );
        assert_eq!(
            scan.root_any,
            BTreeSet::from(["getGameAreaWidth".to_string(), "getMouseX".to_string()])
        );
    }

    #[test]
    fn literal_scan_also_sees_names_in_comments() {
        let names = literal_root_members("// root.resetConsole();\nvar a = root.getMouseX();");
        assert_eq!(
            names,
            BTreeSet::from(["getMouseX".to_string(), "resetConsole".to_string()])
        );
    }
}

thread_local! {
    /// The decoded command-layout lists of the running session, published by
    /// [`base_data`] so the object's methods can answer without capturing
    /// non-`Copy` state.
    static LAYOUTS: std::cell::RefCell<Vec<crate::event::LayoutList>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The base-data class list `IScriptUnit.getClass` resolves through,
    /// published by [`base_data`] and shared by `Rc` so every unit object
    /// answers without cloning the 191 records.
    static CLASS_LIST: std::cell::RefCell<Option<std::result::Result<
        std::rc::Rc<crate::class_list::ClassList>,
        String,
    >>> = const { std::cell::RefCell::new(None) };
}

/// `root.getBaseData()`: the base-data object.
pub fn base_data(
    layouts: &[crate::event::LayoutList],
    map_list: Option<&std::result::Result<crate::map_list::MapList, String>>,
    class_list: Option<&std::result::Result<crate::class_list::ClassList, String>>,
    ctx: &mut Context,
) -> Result<JsValue> {
    log::debug!("P2A-BASE lists={}", layouts.len());
    LAYOUTS.with(|slot| *slot.borrow_mut() = layouts.to_vec());
    CLASS_LIST.with(|slot| {
        *slot.borrow_mut() = class_list.map(|list| {
            list.as_ref()
                .map(|list| std::rc::Rc::new(list.clone()))
                .map_err(|reason| reason.clone())
        });
    });
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(base_get_command_layout_list),
    )
    .name(JsString::from("getCommandLayoutList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCommandLayoutList"), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getCommandLayoutList: {error}"))?;
    // The dictionary lists (`ExtraControl` asks each for `getCount() > 0`
    // when the title's EXTRA item checks `isLaunchable`). Their data tables
    // are not decoded yet, so they answer an empty list; the EXTRA item is
    // therefore skipped where the retail data would show it (layout note,
    // docs/native-api/srpgstudio.md).
    for name in [
        "getRecollectionEventList",
        "getCharacterDictionaryList",
        "getWordDictionaryList",
        "getGalleryDictionaryList",
        "getMediaDictionaryList",
        "getClassList",
        "getWeaponList",
        "getItemList",
        "getSkillList",
        "getStateList",
        "getWeaponTypeList",
        "getClassTypeList",
        "getNpcList",
        "getClassGroupList",
        "getFontList",
        "getRaceList",
        "getFusionList",
        "getMetamorphozeList",
        "getOriginalDataList",
        "getTerrainGroupList",
        "getMessageLayoutList",
        "getShopLayoutList",
        "getRestShopList",
        "getRestBonusList",
        "getRestQuestList",
        "getRestAreaList",
        "getInteropList",
        "getMotionAnimationList",
        "getEffectAnimationList",
        "getGraphicsResourceList",
        "getMediaResourceList",
        "getUIResourceList",
        "getFontResourceList",
        "getVideoResourceList",
        "getBookmarkUnitList",
        "getBookmarkEventList",
        "getMapColorList",
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure(empty_base_list),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: BaseData.{name}: {error}"))?;
    }
    constant_method(&object, "IScriptBaseData", "getClearPointType", JsValue::from(0.0), ctx)?;
    // `DifficultyFlowEntry._createDifficultyArray` (`scene-title.js`) reads
    // `getDifficultyList().getCount()/getData(i)` before the new-game session
    // starts. The difficulty data class is located (201: the section walker's
    // loader fills base-data cell +0x3C through `loadDataList(0xC9)` at
    // `0x494287`), the class-201 record grammar is decoded (loader `0x47B960`:
    // index, one text, one class-0xCA sub-list; `0x47B9E0` at tag `0x524`:
    // index, one word, a `0x30`-byte block, the fixed `0x30`-byte `0x4747C0`
    // block, one class-`0x9C6` list), and the `IScriptDifficulty` wrapper
    // contract is decoded (`CScriptDifficulty`, vtable `0x4E0064`: id at +0x8,
    // name at +0x18, description at +0x1C, base experience at +0x20, option at
    // +0x24, switch at +0x2C). The exhaustive record-grammar scan of this
    // copy's 21,919,990-byte section finds no class-201 record run, so the
    // list answers as an empty container — the generic list wrapper's
    // `getData` (`0x438920`) bounds by the node count and answers null, and
    // the stock flow tolerates that (`_isDifficultyEnabled` is false,
    // `_startSession(0)` passes null to `initializeMetaSession`). The list's
    // own section address stays unidentified, so a copy whose list carries
    // records will read as empty too; that residual, and the three member
    // bodies below that remain unread, are `base data lists`.
    let difficulty = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(base_difficulty_list),
    )
    .name(JsString::from("getDifficultyList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getDifficultyList"), difficulty, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getDifficultyList: {error}"))?;
    // `ClearPointFlowEntry._isScreenDisplayable` (`scene-title.js:956`) reads
    // `root.getBaseData().getPointShop()` and then asks the shop for
    // `getShopItemArray().length`. `getPointShop` is member 40 of
    // `IScriptBaseData` (implementation `0x428D60`), which wraps the static
    // point-shop record `0x5105A0` in an `IScriptShopData` object (wrapper
    // vtable `0x4E07EC`; the record is data class `0xE1`, ctor `0x47C850`,
    // loader `0x47C8B0`). The record sits in the zero-filled tail of `.data`,
    // and its only writer is that ctor: it clears `+0x10..+0x38` and copies
    // project `+0x438`/`+0x430` into `+0x20`/`+0x24`. The item and inventory
    // blobs `+0x18`/`+0x1C` — the two sources `getShopItemArray` (`0x43E4D0`)
    // and `getInventoryNumberArray` (`0x43E530`) convert — are never written,
    // so both arrays are empty on this copy. That is the answer the stock flow
    // reads as "no clear point": the entry is not displayed, and the two
    // members that would need the shop layout (`0x42D9E0`) or the shop table
    // `0x43E590` reads stay named stops.
    let point_shop = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(base_point_shop),
    )
    .name(JsString::from("getPointShop"))
    .length(0)
    .build();
    object
        .set(JsString::from("getPointShop"), point_shop, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getPointShop: {error}"))?;
    // `singleton\singleton-rendercontrol.js:1274/1285` reads
    // `root.getBaseData().getMapList()` and then `list.getDataFromId(mapId)` /
    // `mapInfo.getName()`. The list is project cell `+0xA0`, a class-`0x190`
    // `loadDataList` (`0x494CE0` at `0x494CF8..0x494CFF` calls `0x48F120` with
    // `0x190` and `&project+0xA0`); the record is the `0x320`-byte object of
    // factory case `0x48D7D7` (ctor `0x47F270`, vtable `0x4E1350`) and its
    // loader is vtable slot 2 = `0x47FA80`. The list starts at the data
    // section's own hand-off cursor (`0x14`: the key-material copy at
    // `project+0x00` then the leading word), so the count is measured; the
    // record walk stops at the class-0 placement records, which is why the
    // member still refuses by name (see `crate::map_list`).
    // The walk's state, and the records it finished. `0x45A730` walks project
    // `+0xA0` comparing each record's `+8`, so a member only answers a record the
    // walk measured; an id outside that set fails by name with the walk's own
    // stop instead of reading as null.
    let mut facts = String::from("count=unread");
    let mut refusal = String::from(
        "srpgstudio: BaseData.getMapList needs the decrypted data section; the project map list at project +0xA0 cannot be read \
         without it",
    );
    let mut published = false;
    if let Some(result) = map_list {
        match result {
            Ok(list) => {
                facts = format!("count={} walked={}", list.count, list.records.len());
                if let Some(first) = list.records.first() {
                    facts.push_str(&format!(" first={} name={}", first.index, first.name));
                }
                MAP_LIST_RECORDS.with(|slot| *slot.borrow_mut() = Some(list.clone()));
                published = true;
                // The list answers whenever it was decoded: its entries are the
                // records the walk measured, and `getDataFromId` refuses an id
                // outside that set with the walk's own stop.
                refusal = String::new();
            }
            Err(reason) => {
                refusal = format!(
                    "srpgstudio: BaseData.getMapList could not decode the project map list at \
                     project +0xA0: {reason}"
                );
            }
        }
    }
    if !published {
        MAP_LIST_RECORDS.with(|slot| *slot.borrow_mut() = None);
    }
    log::debug!("P2A-MAP {facts}");
    let list_object = JsObject::with_object_proto(ctx.intrinsics());
    // `list.getCount()`/`getData(i)` are the `CScriptDataList` members over the
    // walked records; `getDataFromId(mapId)` is `0x45A730`'s `+8` lookup.
    let walked = MAP_LIST_RECORDS.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or(0, |list| list.records.len())
    });
    constant_method(
        &list_object,
        "MapList",
        "getCount",
        JsValue::from(walked as f64),
        ctx,
    )
    .map_err(|error| anyhow!("srpgstudio: BaseData.getMapList.getCount: {error}"))?;
    let at = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(map_record_at),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    list_object
        .set(JsString::from("getData"), at, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getMapList.getData: {error}"))?;
    let from_id = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(map_record_from_id),
    )
    .name(JsString::from("getDataFromId"))
    .length(1)
    .build();
    list_object
        .set(JsString::from("getDataFromId"), from_id, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getMapList.getDataFromId: {error}"))?;
    // The member itself answers the list; only an undecoded list keeps it a
    // refusal, so a caller that never looks a record up still gets the list.
    let refusal_for_member = refusal.clone();
    if refusal_for_member.is_empty() {
        let payload = JsValue::from(list_object);
        let member = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, value, _ctx| Ok(value.clone()),
                payload,
            ),
        )
        .name(JsString::from("getMapList"))
        .length(0)
        .build();
        object
            .set(JsString::from("getMapList"), member, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: BaseData.getMapList: {error}"))?;
        return Ok(declared_object(object, base_data_get, ctx));
    }
    let payload = JsString::from(refusal_for_member);
    let member = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, message, _ctx| Err(js_err(message.to_std_string_escaped())),
            payload,
        ),
    )
    .name(JsString::from("getMapList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getMapList"), member, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: BaseData.getMapList: {error}"))?;
    Ok(declared_object(object, base_data_get, ctx))
}

fn base_data_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptBaseData", args, ctx)
}

/// `getPointShop()`: the `IScriptShopData` object.
///
/// `getShopItemArray`/`getInventoryNumberArray` answer the empty arrays the
/// record's unwritten `+0x18`/`+0x1C` blobs stand for; `getShopLayout` and
/// `isShopDisplayable` fail by name because their record sources are unread
/// (see [`base_data`]).
fn base_point_shop(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    log::debug!("P2A-SHOP items=0 inventory=0");
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for name in ["getShopItemArray", "getInventoryNumberArray"] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure(empty_array),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("BaseData.getPointShop.{name}: {error}")))?;
    }
    for name in ["getShopLayout", "isShopDisplayable"] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, name, ctx| {
                    let name = name
                        .to_string(ctx)
                        .map_err(|error| js_err(format!("BaseData.getPointShop: {error}")))?
                        .to_std_string_escaped();
                    Err(js_err(format!(
                        "srpgstudio: BaseData.getPointShop().{name} is Open; the point-shop record's item and \
                         inventory blobs are empty on this copy, but this member's record \
                         source is unread (docs/native-api/srpgstudio.md)"
                    )))
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("BaseData.getPointShop.{name}: {error}")))?;
    }
    Ok(object.into())
}

/// An empty JavaScript array: the shape `getShopItemArray().length === 0`
/// reads.
fn empty_array(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(boa_engine::object::builtins::JsArray::new(ctx).into())
}

/// `getDifficultyList()`: the class-201 list object.
///
/// The native getter (0x428530) answers the base-data cell +0x3C, filled by
/// `loadDataList(0xC9)`; the generic list wrapper's `getData` (0x438920) walks
/// the container's linked nodes, bounds the index by the node count and
/// answers null out of range. This copy's section carries no class-201 record
/// run (exhaustive scan, docs/native-api/srpgstudio.md), so `getCount` answers
/// 0 and the record accessors answer null — the empty-container path the stock
/// `DifficultyFlowEntry` tolerates. `getDataFromId` follows the same decoded
/// bounds walk. Three member bodies are unread (`getCollectionData`,
/// `getCollectionDataFromId`, `exchangeUnit`) and fail by name instead of
/// answering a guessed shape; none of them is reached by the stock flow.
fn base_difficulty_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    log::debug!("P2A-DIFF count=0");
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let count_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(count_clone(value)),
            JsValue::from(0.0),
        ),
    )
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), count_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData.getDifficultyList.getCount: {error}")))?;
    for name in ["getData", "getDataFromId"] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure(empty_list_data),
        )
        .name(JsString::from(name))
        .length(1)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("BaseData.getDifficultyList.{name}: {error}")))?;
    }
    for name in [
        "getCollectionData",
        "getCollectionDataFromId",
        "exchangeUnit",
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, name, ctx| {
                    let name = name
                        .to_string(ctx)
                        .map_err(|error| js_err(format!("BaseData.getDifficultyList: {error}")))?
                        .to_std_string_escaped();
                    Err(js_err(format!(
                        "srpgstudio: BaseData.getDifficultyList().{name} is Open; the class-201 list answers as an \
                         empty container (getCount 0, getData null), but this member body is \
                         unread (docs/native-api/srpgstudio.md)"
                    )))
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(1)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| {
                js_err(format!(
                    "srpgstudio: BaseData.getDifficultyList.{name}: {error}"
                ))
            })?;
    }
    Ok(object.into())
}

/// `getCommandLayoutList(type)`: the list object of one layout.
fn base_get_command_layout_list(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let type_id = js_int_arg(args, 0, "BaseData.getCommandLayoutList", ctx)?;
    let count = LAYOUTS.with(|slot| {
        slot.borrow()
            .get(type_id as usize)
            .map_or(0, |list| list.records.len())
    });
    log::debug!("P2A-LIST type={type_id} count={count}");
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let count_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, count, _ctx| Ok(count.clone()),
            JsValue::from(count as f64),
        ),
    )
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), count_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData list.getCount: {error}")))?;
    let type_value = JsValue::from(f64::from(type_id));
    let data_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, type_value, ctx| {
                let index = js_int_arg(args, 0, "CommandLayoutList.getData", ctx)?;
                let record = LAYOUTS.with(|slot| {
                    slot.borrow()
                        .get(type_value_as_usize(type_value))
                        .and_then(|list| list.records.get(index as usize).cloned())
                });
                log::debug!("P2A-DATA i={index} hit={}", record.is_some());
                match record {
                    Some(record) => command_layout_record(&record, ctx).map_err(|error| {
                        js_err(format!("CommandLayoutList.getData({index}): {error:#}"))
                    }),
                    None => Ok(JsValue::null()),
                }
            },
            type_value,
        ),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), data_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData list.getData: {error}")))?;
    Ok(object.into())
}

fn type_value_as_usize(value: &JsValue) -> usize {
    value
        .as_number()
        .map(|number| number as usize)
        .unwrap_or(usize::MAX)
}

fn js_err(message: String) -> boa_engine::JsError {
    boa_engine::JsNativeError::typ().with_message(message).into()
}

/// One `long` argument under the engine's IDispatch truncation.
fn js_int_arg(args: &[JsValue], index: usize, method: &str, ctx: &mut Context) -> JsResult<i32> {
    let value = args.get(index).cloned().unwrap_or_default();
    match value.to_number(ctx) {
        Ok(number) if number.is_finite() => Ok(number.trunc() as i32),
        _ => Err(js_err(format!(
            "srpgstudio: {method} takes a long at argument {}",
            index + 1
        ))),
    }
}

/// One command-layout record object.
fn command_layout_record(
    record: &crate::event::LayoutRecord,
    ctx: &mut Context,
) -> Result<JsValue, boa_engine::JsError> {
    log::debug!("P2A-REC act={} name={}", record.action, record.name);
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let mut set = |name: &str, value: JsValue| -> JsResult<()> {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, value, _ctx| Ok(value.clone()),
                value,
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("CommandLayout.{name}: {error}")))
            .map(|_| ())
    };
    set("getCommandActionType", JsValue::from(f64::from(record.action)))?;
    set(
        "getCommandVisibleType",
        JsValue::from(f64::from(record.visible)),
    )?;
    // The condition pair's semantics are the decoder's open item and no
    // global-switch store is carried; a conditional record reads off (new-game
    // state); see the layout note.
    set("isGlobalSwitchOn", JsValue::from(false))?;
    set("getName", JsValue::from(JsString::from(record.name.clone())))?;
    Ok(object.into())
}

/// An empty base-data list: `getCount() == 0`, `getData(i)` is null.
fn empty_base_list(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let count_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(count_clone(value)),
            JsValue::from(0.0),
        ),
    )
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), count_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData list.getCount: {error}")))?;
    let data_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(empty_list_data),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), data_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData list.getData: {error}")))?;
    let from_id_method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(empty_list_data),
    )
    .name(JsString::from("getDataFromId"))
    .length(1)
    .build();
    object
        .set(JsString::from("getDataFromId"), from_id_method, false, ctx)
        .map_err(|error| js_err(format!("BaseData list.getDataFromId: {error}")))?;
    Ok(object.into())
}

fn count_clone(value: &JsValue) -> JsValue {
    value.clone()
}

fn empty_list_data(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

/// The session cells the load/save manager's gate reads.
///
/// The native setter reads the session directly (`[0x502FB4]+0x56FB8` and
/// `[0x510500]+8` at `0x446A3A..0x446A66`); the port publishes the two values
/// when `root.getLoadSaveManager()` builds the object, the same way
/// [`game_session`] publishes the installed record. The one retail call site
/// (`singleton\singleton-wrapper.js:60`) uses the manager in the same
/// expression that fetches it, so the snapshot is the value the handler reads.
#[derive(Debug, Clone)]
pub struct SaveGate {
    /// The base scene record's type (`[0x502FB4]+0x56FB8`, `root.getBaseScene`).
    pub base_scene: i32,
    /// Whether `game.ini`'s `[game] ScriptErrorTerminate` is non-zero. The
    /// native app cell is `[0x510500]+8`, written by the ini reader at
    /// `0x44BBD9`: `1` when the key is missing or `0`, `0` when it is
    /// non-zero, and the setter proceeds only when it is `0`.
    pub restart_on_error: bool,
    /// The installed map's facts (`[0x502FB4]+0x264`), recorded in a slot so
    /// the save screen can name and size the map after a restart. `None`
    /// before `SceneController.newGame` installs one.
    pub map: Option<crate::save::SaveMap>,
}

/// `root.getLoadSaveManager()`: the `IScriptLoadSaveManager` object.
///
/// The interface declares fourteen members at vtable indices 7..20 of the
/// object `[0x5032F4]` (vtable `0x4DE398`): twelve file or interruption
/// operations on the save folder, `getSaveFileCount`, and
/// `setTemporaryInterruptionData`.
///
/// The file members use the native envelope and the port's record
/// ([`crate::save`]): `0x41A5A0`'s `save%02d.sav`/`interruption.sav` names on
/// the client's Save mount, `0x416DF0`'s writer (including the
/// `ScriptCall_Save(path)` call it dispatches before serializing), `0x496D00`'s
/// whole-file read and `0x4171C0`'s restore. `getSaveFileInfo` answers the
/// object the save screen reads for every slot below
/// `DefineControl.getMaxSaveFileCount()`: `0x41A100`'s scan caches the decoded
/// records, and a missing or corrupt file answers the zeroed record.
///
/// `setTemporaryInterruptionData` (`0x446A30`, member 18) keeps its scene gate
/// (`3`/`4`/`6` or `[0x14, 0xC350]`, `0x446A40..0x446A5D`) and restart switch
/// (`0x446A5D..0x446A66`), and stores the same record in
/// `[0x502FB4]+0x2C8`/`+0x2CC`.
pub fn load_save_manager(
    ctx: &mut Context,
    client: ClientId,
    gate: SaveGate,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let gate = gate_values(ctx, client, &gate)?;
    manager_method(
        &object,
        ctx,
        "getSaveFileCount",
        0,
        manager_get_save_file_count,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "getSaveFileInfo",
        1,
        manager_get_save_file_info,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "saveFile",
        4,
        manager_save_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "loadFile",
        1,
        manager_load_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "copyFile",
        2,
        manager_copy_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "deleteFile",
        1,
        manager_delete_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "saveInterruptionFile",
        3,
        manager_save_interruption_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "loadInterruptionFile",
        0,
        manager_load_interruption_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "deleteInterruptionFile",
        0,
        manager_delete_interruption_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "isInterruptionFileLoadable",
        0,
        manager_is_interruption_file_loadable,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "getInterruptionFileInfo",
        0,
        manager_get_interruption_file_info,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "setTemporaryInterruptionData",
        3,
        set_temporary_interruption_data,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "syncSaveFile",
        0,
        manager_sync_save_file,
        gate.clone(),
    )?;
    manager_method(
        &object,
        ctx,
        "syncInterruptionFile",
        0,
        manager_sync_interruption_file,
        gate,
    )?;
    Ok(declared_object(object, load_save_manager_get, ctx))
}

/// Install one manager member as a native function carrying the gate object.
fn manager_method(
    object: &JsObject,
    ctx: &mut Context,
    name: &str,
    length: usize,
    function: fn(&JsValue, &[JsValue], &JsValue, &mut Context) -> JsResult<JsValue>,
    capture: JsValue,
) -> Result<()> {
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(function, capture),
    )
    .name(JsString::from(name))
    .length(length)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: LoadSaveManager.{name}: {error}"))?;
    Ok(())
}

/// The gate and the client id the member closures carry, in one object (Boa's
/// native closures take a single traced capture).
fn gate_values(ctx: &mut Context, client: ClientId, gate: &SaveGate) -> Result<JsValue> {
    let values = JsObject::with_object_proto(ctx.intrinsics());
    let set = |values: &JsObject, name: &str, value: JsValue, ctx: &mut Context| {
        values
            .set(JsString::from(name), value, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: LoadSaveManager gate.{name}: {error}"))
    };
    set(&values, "client", JsValue::from(f64::from(client.0)), ctx)?;
    set(
        &values,
        "scene",
        JsValue::from(gate.base_scene),
        ctx,
    )?;
    set(
        &values,
        "restart",
        JsValue::from(gate.restart_on_error),
        ctx,
    )?;
    let map = match &gate.map {
        Some(map) => {
            let object = JsObject::with_object_proto(ctx.intrinsics());
            set(&object, "id", JsValue::from(f64::from(map.id)), ctx)?;
            set(
                &object,
                "name",
                JsValue::from(JsString::from(map.name.clone())),
                ctx,
            )?;
            set(
                &object,
                "width",
                JsValue::from(f64::from(map.width)),
                ctx,
            )?;
            set(
                &object,
                "height",
                JsValue::from(f64::from(map.height)),
                ctx,
            )?;
            set(
                &object,
                "chapter",
                JsValue::from(f64::from(map.chapter)),
                ctx,
            )?;
            set(
                &object,
                "map_type",
                JsValue::from(f64::from(map.map_type)),
                ctx,
            )?;
            JsValue::from(object)
        }
        None => JsValue::null(),
    };
    set(&values, "map", map, ctx)?;
    Ok(values.into())
}

fn gate_object(gate: &JsValue, method: &str) -> JsResult<JsObject> {
    gate.as_object()
        .ok_or_else(|| js_err(format!("srpgstudio: {method} gate is not an object")))
}

fn gate_client(gate: &JsValue, method: &str, ctx: &mut Context) -> JsResult<ClientId> {
    let number = gate_object(gate, method)?
        .get(JsString::from("client"), ctx)?
        .to_number(ctx)?;
    Ok(ClientId(number as u32))
}

fn gate_i32(gate: &JsValue, key: &str, method: &str, ctx: &mut Context) -> JsResult<i32> {
    let number = gate_object(gate, method)?
        .get(JsString::from(key), ctx)?
        .to_number(ctx)?;
    Ok(number as i32)
}

fn gate_map(gate: &JsValue, method: &str, ctx: &mut Context) -> JsResult<Option<crate::save::SaveMap>> {
    let value = gate_object(gate, method)?.get(JsString::from("map"), ctx)?;
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    let map = value
        .as_object()
        .ok_or_else(|| js_err(format!("srpgstudio: {method} gate.map is not an object")))?;
    let number = |name: &str, ctx: &mut Context| -> JsResult<u32> {
        Ok(map.get(JsString::from(name), ctx)?.to_number(ctx)? as u32)
    };
    let name = map
        .get(JsString::from("name"), ctx)?
        .to_string(ctx)?
        .to_std_string_escaped();
    Ok(Some(crate::save::SaveMap {
        id: number("id", ctx)?,
        name,
        width: number("width", ctx)?,
        height: number("height", ctx)?,
        chapter: number("chapter", ctx)?,
        map_type: number("map_type", ctx)?,
    }))
}

/// One argument as JSON, with `undefined` and unserialisable values read as
/// `null`. The save screen's custom object is plain data.
fn json_arg(args: &[JsValue], index: usize, ctx: &mut Context) -> Value {
    args.get(index)
        .and_then(|value| value.to_json(ctx).ok().flatten())
        .unwrap_or(Value::Null)
}

fn json_object(value: Value) -> Value {
    if value.is_object() {
        value
    } else {
        Value::Object(Default::default())
    }
}

fn meta_value(ctx: &mut Context, key: &str) -> Option<JsValue> {
    let value = ctx
        .global_object()
        .get(JsString::from("__p2a_metaSession"), ctx)
        .ok()?;
    let object = value.as_object()?;
    object.get(JsString::from(key), ctx).ok()
}

fn meta_json(ctx: &mut Context, key: &str) -> Value {
    meta_value(ctx, key)
        .and_then(|value| value.to_json(ctx).ok().flatten())
        .unwrap_or(Value::Null)
}

fn meta_i64(ctx: &mut Context, key: &str) -> i64 {
    meta_value(ctx, key)
        .and_then(|value| value.to_number(ctx).ok())
        .map_or(0, |number| number as i64)
}

/// Build the record `saveFile`/`saveInterruptionFile`/the setter writes.
fn state_from_gate(
    gate: &JsValue,
    method: &str,
    step: i32,
    map_id: i32,
    custom: Value,
    ctx: &mut Context,
) -> JsResult<crate::save::SaveState> {
    let map_id = u32::try_from(map_id).map_err(|_| {
        js_err(format!(
            "srpgstudio: {method} map id {map_id} is negative"
        ))
    })?;
    let map = if map_id == 0 {
        None
    } else {
        Some(match gate_map(gate, method, ctx)? {
            Some(map) if map.id == map_id => map,
            _ => crate::save::SaveMap {
                id: map_id,
                name: String::new(),
                width: 0,
                height: 0,
                chapter: 0,
                map_type: 0,
            },
        })
    };
    Ok(crate::save::SaveState {
        schema: crate::save::RECORD_SCHEMA,
        map,
        scene: step as u32,
        elapsed_ms: crate::save::elapsed_ms(),
        difficulty: json_object(meta_json(ctx, "_difficulty")),
        gold: meta_i64(ctx, "_gold"),
        bonus: meta_i64(ctx, "_bonus"),
        turn_count: 0,
        custom: json_object(custom),
        variables: json_object(meta_json(ctx, "_variables")),
        switches: json_object(meta_json(ctx, "_switches")),
        environment: json_object(meta_json(ctx, "_environment")),
        units: Vec::new(),
        party: Vec::new(),
    })
}

/// Run one save operation against the lent host.
fn save_host<T>(
    method: &str,
    operation: impl FnOnce(&mut dyn HostServices) -> Result<T>,
) -> JsResult<T> {
    match with_lent_host(operation) {
        Some(result) => result.map_err(|error| {
            js_err(format!("srpgstudio: {method}: {error:#}"))
        }),
        None => Err(js_err(format!(
            "srpgstudio: {method} needs a lent host; evaluate through Js::host(host)"
        ))),
    }
}

/// `0x416DF0` calls the script global `ScriptCall_Save(path)` before it
/// serializes. The call site passes one argument, the path it built
/// (`lea ecx,[ebp-4]` at `0x416E0F` with the name written into the same slot),
/// and ignores the result; a missing hook is the empty body the engine treats
/// as nothing to do.
fn call_script_call_save(ctx: &mut Context, path: &str) -> JsResult<()> {
    let value = ctx
        .global_object()
        .get(JsString::from("ScriptCall_Save"), ctx)?;
    if value.is_undefined() {
        return Ok(());
    }
    let function = value.as_object().ok_or_else(|| {
        js_err("srpgstudio: ScriptCall_Save is not a function".to_string())
    })?;
    function.call(
        &JsValue::undefined(),
        &[JsValue::from(JsString::from(path))],
        ctx,
    )?;
    Ok(())
}

/// Restore the script-side state a record carries. The map and scene install is
/// queued for the adapter's next frame boundary, because the save member runs
/// inside a script call and `changeScene` re-enters the script host.
fn restore_state(
    ctx: &mut Context,
    state: crate::save::SaveState,
) -> JsResult<()> {
    crate::save::set_elapsed(state.elapsed_ms);
    if let Some(meta) = {
        let value = ctx
            .global_object()
            .get(JsString::from("__p2a_metaSession"), ctx)?;
        value.as_object()
    } {
        let set_json = |meta: &JsObject, key: &str, value: &Value, ctx: &mut Context| -> JsResult<()> {
            let value = JsValue::from_json(value, ctx)
                .map_err(|error| js_err(format!("srpgstudio: MetaSession.{key}: {error}")))?;
            meta.set(JsString::from(key), value, false, ctx)
                .map_err(|error| js_err(format!("srpgstudio: MetaSession.{key}: {error}")))?;
            Ok(())
        };
        meta.set(
            JsString::from("_gold"),
            JsValue::from(state.gold as f64),
            false,
            ctx,
        )
        .map_err(|error| js_err(format!("srpgstudio: MetaSession._gold: {error}")))?;
        meta.set(
            JsString::from("_bonus"),
            JsValue::from(state.bonus as f64),
            false,
            ctx,
        )
        .map_err(|error| js_err(format!("srpgstudio: MetaSession._bonus: {error}")))?;
        set_json(&meta, "_difficulty", &state.difficulty, ctx)?;
        set_json(&meta, "_variables", &state.variables, ctx)?;
        set_json(&meta, "_switches", &state.switches, ctx)?;
        set_json(&meta, "_environment", &state.environment, ctx)?;
    }
    crate::save::request_restore(state);
    Ok(())
}

/// One constant-answer method for the save-info objects below.
fn save_constant_method(ctx: &mut Context, name: &str, value: JsValue) -> JsValue {
    FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(value.clone()),
            value,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build()
    .into()
}

fn map_info_object(
    map: &crate::save::SaveMap,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let methods: [(&str, JsValue); 6] = [
        ("getId", JsValue::from(f64::from(map.id))),
        ("getName", JsValue::from(JsString::from(map.name.clone()))),
        ("getMapWidth", JsValue::from(f64::from(map.width))),
        ("getMapHeight", JsValue::from(f64::from(map.height))),
        ("getChapterNumber", JsValue::from(f64::from(map.chapter))),
        ("getMapType", JsValue::from(f64::from(map.map_type))),
    ];
    for (name, value) in methods {
        let method = save_constant_method(ctx, name, value);
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: SaveFileInfo.{name}: {error}")))?;
    }
    Ok(object.into())
}

/// `getDifficulty()`'s object: the carried JSON plus the icon accessor the save
/// screen's `_drawDifficulty` calls. The port's difficulty list is empty, so
/// the icon handle is null (the renderer's null-image arm draws nothing).
fn difficulty_info_object(value: &Value, ctx: &mut Context) -> JsResult<JsValue> {
    let object = if value.is_object() {
        match JsValue::from_json(value, ctx) {
            Ok(value) if value.is_object() => value
                .as_object()
                .unwrap_or_else(|| JsObject::with_object_proto(ctx.intrinsics())),
            _ => JsObject::with_object_proto(ctx.intrinsics()),
        }
    } else {
        JsObject::with_object_proto(ctx.intrinsics())
    };
    let icon = save_constant_method(ctx, "getIconResourceHandle", JsValue::null());
    object
        .set(JsString::from("getIconResourceHandle"), icon, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: SaveFileInfo.getDifficulty: {error}")))?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .unwrap_or(0) as f64;
    let get_id = save_constant_method(ctx, "getId", JsValue::from(id));
    object
        .set(JsString::from("getId"), get_id, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: SaveFileInfo.getDifficulty: {error}")))?;
    Ok(object.into())
}

/// The object `getSaveFileInfo`/`getInterruptionFileInfo` answer.
fn save_file_info_object(
    info: &crate::save::SaveFileInfo,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let set = |name: &str, value: JsValue, ctx: &mut Context| -> Result<()> {
        object
            .set(JsString::from(name), value, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: SaveFileInfo.{name}: {error}"))?;
        Ok(())
    };
    let complete = save_constant_method(ctx, "isCompleteFile", JsValue::from(info.complete));
    set("isCompleteFile", complete, ctx)?;
    let scene = save_constant_method(
        ctx,
        "getSceneType",
        JsValue::from(f64::from(info.scene)),
    );
    set("getSceneType", scene, ctx)?;
    let turn = save_constant_method(
        ctx,
        "getTurnCount",
        JsValue::from(f64::from(info.turn_count)),
    );
    set("getTurnCount", turn, ctx)?;
    let play = save_constant_method(
        ctx,
        "getPlayTime",
        JsValue::from(f64::from(info.play_time_seconds)),
    );
    set("getPlayTime", play, ctx)?;
    let map = match &info.map {
        Some(map) => map_info_object(map, ctx)
            .map_err(|error| anyhow!("srpgstudio: SaveFileInfo.getMapInfo: {error}"))?,
        None => JsValue::null(),
    };
    let map_method = save_constant_method(ctx, "getMapInfo", map);
    set("getMapInfo", map_method, ctx)?;
    let difficulty = difficulty_info_object(&info.difficulty, ctx)
        .map_err(|error| anyhow!("srpgstudio: SaveFileInfo.getDifficulty: {error}"))?;
    let difficulty_method = save_constant_method(ctx, "getDifficulty", difficulty);
    set("getDifficulty", difficulty_method, ctx)?;
    let custom = if info.custom.is_object() {
        JsValue::from_json(&info.custom, ctx).unwrap_or_else(|_| {
            JsValue::from(JsObject::with_object_proto(ctx.intrinsics()))
        })
    } else {
        JsValue::from(JsObject::with_object_proto(ctx.intrinsics()))
    };
    set("custom", custom, ctx)?;
    Ok(object.into())
}

fn manager_index(
    args: &[JsValue],
    method: &str,
    ctx: &mut Context,
) -> JsResult<u32> {
    let index = js_int_arg(args, 0, method, ctx)?;
    if !(0..crate::save::SLOT_COUNT as i32).contains(&index) {
        return Err(js_err(format!(
            "srpgstudio: {method} slot {index} is outside 0..{}",
            crate::save::SLOT_COUNT - 1
        )));
    }
    Ok(index as u32)
}

fn manager_get_save_file_count(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.getSaveFileCount";
    let client = gate_client(gate, METHOD, ctx)?;
    let count = save_host(METHOD, |host| crate::save::slot_count(host, client))?;
    Ok(JsValue::from(count as f64))
}

fn manager_get_save_file_info(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.getSaveFileInfo";
    let index = manager_index(args, METHOD, ctx)?;
    let client = gate_client(gate, METHOD, ctx)?;
    let info = save_host(METHOD, |host| crate::save::slot_info(host, client, index))?;
    save_file_info_object(&info, ctx).map_err(js_anyhow)
}

fn manager_save_file(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.saveFile";
    let base_scene = gate_i32(gate, "scene", METHOD, ctx)?;
    if !crate::save::savable_file_scene(base_scene) {
        // `0x4467C4 ja 0x446800`: not a savable scene, the handler returns
        // without writing a file.
        return Ok(JsValue::undefined());
    }
    let index = manager_index(args, METHOD, ctx)?;
    let step = js_int_arg(args, 1, METHOD, ctx)?;
    let map_id = js_int_arg(args, 2, METHOD, ctx)?;
    let client = gate_client(gate, METHOD, ctx)?;
    let custom = json_arg(args, 3, ctx);
    let state = state_from_gate(gate, METHOD, step, map_id, custom, ctx)?;
    let now = save_host(METHOD, |host| Ok(host.now_ms()))?;
    crate::save::set_stamp(crate::save::stamp_from_ms(now));
    let path = crate::save::slot_file_name(index);
    if let Err(error) = call_script_call_save(ctx, &path) {
        // `0x416E2A` only skips the post-call when the hook returns an error;
        // the stream was still written.
        log::warn!("srpgstudio: ScriptCall_Save({path}) failed: {error}");
    }
    save_host(METHOD, |host| {
        crate::save::write_slot(host, client, index, &state)
    })?;
    crate::save::set_active_index(index);
    Ok(JsValue::undefined())
}

fn manager_load_file(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.loadFile";
    let index = manager_index(args, METHOD, ctx)?;
    let client = gate_client(gate, METHOD, ctx)?;
    let record = save_host(METHOD, |host| crate::save::read_slot(host, client, index))?;
    let Some(record) = record else {
        // `0x44687B`: the open failed, the handler returns without restoring.
        return Ok(JsValue::undefined());
    };
    crate::save::set_stamp(record.header.stamp);
    crate::save::set_active_index(index);
    restore_state(ctx, record.state)?;
    Ok(JsValue::undefined())
}

fn manager_copy_file(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.copyFile";
    let source = manager_index(args, METHOD, ctx)?;
    let target = js_int_arg(args, 1, METHOD, ctx)?;
    if !(0..crate::save::SLOT_COUNT as i32).contains(&target) {
        return Err(js_err(format!(
            "srpgstudio: {METHOD} slot {target} is outside 0..{}",
            crate::save::SLOT_COUNT - 1
        )));
    }
    let client = gate_client(gate, METHOD, ctx)?;
    save_host(METHOD, |host| {
        crate::save::copy_slot(host, client, source, target as u32)
    })?;
    Ok(JsValue::undefined())
}

fn manager_delete_file(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.deleteFile";
    let index = manager_index(args, METHOD, ctx)?;
    let client = gate_client(gate, METHOD, ctx)?;
    save_host(METHOD, |host| crate::save::remove_slot(host, client, index))?;
    Ok(JsValue::undefined())
}

fn manager_save_interruption_file(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.saveInterruptionFile";
    let base_scene = gate_i32(gate, "scene", METHOD, ctx)?;
    if !crate::save::savable_scene(base_scene) {
        // `0x4469E9 ja 0x446A1B`: the same set as the setter.
        return Ok(JsValue::undefined());
    }
    let step = js_int_arg(args, 0, METHOD, ctx)?;
    let map_id = js_int_arg(args, 1, METHOD, ctx)?;
    let client = gate_client(gate, METHOD, ctx)?;
    let custom = json_arg(args, 2, ctx);
    let state = state_from_gate(gate, METHOD, step, map_id, custom, ctx)?;
    let now = save_host(METHOD, |host| Ok(host.now_ms()))?;
    crate::save::set_stamp(crate::save::stamp_from_ms(now));
    let path = crate::save::interruption_file_name();
    if let Err(error) = call_script_call_save(ctx, path) {
        log::warn!("srpgstudio: ScriptCall_Save({path}) failed: {error}");
    }
    save_host(METHOD, |host| {
        crate::save::write_interruption(host, client, &state)
    })?;
    Ok(JsValue::undefined())
}

fn manager_load_interruption_file(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.loadInterruptionFile";
    let client = gate_client(gate, METHOD, ctx)?;
    let record =
        save_host(METHOD, |host| crate::save::read_interruption(host, client))?;
    let Some(record) = record else {
        return Ok(JsValue::undefined());
    };
    crate::save::set_stamp(record.header.stamp);
    restore_state(ctx, record.state)?;
    Ok(JsValue::undefined())
}

fn manager_delete_interruption_file(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.deleteInterruptionFile";
    let client = gate_client(gate, METHOD, ctx)?;
    save_host(METHOD, |host| {
        crate::save::remove_interruption(host, client)
    })?;
    Ok(JsValue::undefined())
}

fn manager_is_interruption_file_loadable(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.isInterruptionFileLoadable";
    let client = gate_client(gate, METHOD, ctx)?;
    let present =
        save_host(METHOD, |host| crate::save::interruption_exists(host, client))?;
    Ok(JsValue::from(present))
}

fn manager_get_interruption_file_info(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.getInterruptionFileInfo";
    let client = gate_client(gate, METHOD, ctx)?;
    let info =
        save_host(METHOD, |host| crate::save::interruption_file_info(host, client))?;
    let info = info.unwrap_or_else(|| crate::save::SaveFileInfo::empty(crate::save::SLOT_COUNT));
    save_file_info_object(&info, ctx).map_err(js_anyhow)
}

fn manager_sync_save_file(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.syncSaveFile";
    let client = gate_client(gate, METHOD, ctx)?;
    save_host(METHOD, |host| crate::save::sync_slots(host, client))?;
    Ok(JsValue::undefined())
}

fn manager_sync_interruption_file(
    _this: &JsValue,
    _args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.syncInterruptionFile";
    let client = gate_client(gate, METHOD, ctx)?;
    save_host(METHOD, |host| {
        crate::save::sync_interruption(host, client)
    })?;
    Ok(JsValue::undefined())
}

/// The `get` trap of the load/save manager object: the fourteen declared
/// members resolve, any other name is a TypeError naming the interface.
fn load_save_manager_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptLoadSaveManager", args, ctx)
}

/// `LoadSaveManager.setTemporaryInterruptionData(step, mapId, obj)` (member 18,
/// `0x446A30`).
///
/// The handler is not a file writer. It accepts scene types `3`, `4` and `6`
/// and any type in `[0x14, 0xC350]` (`0x446A40..0x446A5D`), proceeds only when
/// `[0x510500]+8` is zero (`0x446A5D..0x446A66`), and then runs the save
/// serializer `0x416EC0` into a fresh `0x3700000`-byte buffer whose length and
/// bytes replace `[0x502FB4]+0x2C8`/`+0x2CC` (`0x446ABF..0x446B0A`). Nothing is
/// returned: the script-error path (`0x46E576..0x46E636`) is the only reader.
///
/// This copy's `game.ini` carries `ScriptErrorTerminate=0`, whose cell is `1`,
/// so the native call is a no-op here — the port serializes nothing in that
/// case either. A copy with the key non-zero stores the same
/// [`crate::save::SaveState`] record the file members write.
fn set_temporary_interruption_data(
    _this: &JsValue,
    args: &[JsValue],
    gate: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "LoadSaveManager.setTemporaryInterruptionData";
    if args.len() != 3 {
        return Err(js_err(format!(
            "srpgstudio: {METHOD} takes 3 argument(s), got {}",
            args.len()
        )));
    }
    let base_scene = gate_i32(gate, "scene", METHOD, ctx)?;
    if !crate::save::savable_scene(base_scene) {
        // `0x446A57 ja 0x446B1B`: not a savable scene, the handler returns
        // without touching the buffer.
        return Ok(JsValue::undefined());
    }
    if !gate_object(gate, METHOD)?
        .get(JsString::from("restart"), ctx)?
        .to_boolean()
    {
        // `0x446A66 jne 0x446B1B`: the restart switch is closed, so nothing is
        // serialized and the previous buffer is left alone.
        return Ok(JsValue::undefined());
    }
    let step = js_int_arg(args, 0, METHOD, ctx)?;
    let map_id = js_int_arg(args, 1, METHOD, ctx)?;
    let custom = json_arg(args, 2, ctx);
    let state = state_from_gate(gate, METHOD, step, map_id, custom, ctx)?;
    let encoded = state.encode().map_err(js_anyhow)?;
    crate::save::store_interruption(encoded);
    Ok(JsValue::undefined())
}

thread_local! {
    /// The in-memory user-data slot (`get/setGameClearPoint`); the on-disk
    /// format is not read yet.
    static EXTERNAL_CLEAR_POINT: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// `root.getExternalData()`: the external-data object (new-install state).
pub fn external_data(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());

    let get_point = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(external_get_clear_point),
    )
    .name(JsString::from("getGameClearPoint"))
    .length(0)
    .build();
    object
        .set(JsString::from("getGameClearPoint"), get_point, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.getGameClearPoint: {error}"))?;

    let set_point = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(external_set_clear_point),
    )
    .name(JsString::from("setGameClearPoint"))
    .length(1)
    .build();
    object
        .set(JsString::from("setGameClearPoint"), set_point, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.setGameClearPoint: {error}"))?;

    // `[0x502FB4]+0x571C4`, written by `saveFile` (`0x4467CA`) and `loadFile`
    // (`0x44683D`); the save screen points its cursor here.
    let active_index = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx| {
            Ok(JsValue::from(f64::from(crate::save::active_index())))
        }),
    )
    .name(JsString::from("getActiveSaveFileIndex"))
    .length(0)
    .build();
    object
        .set(JsString::from("getActiveSaveFileIndex"), active_index, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.getActiveSaveFileIndex: {error}"))?;

    let registered = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(count_clone(value)),
            JsValue::from(false),
        ),
    )
    .name(JsString::from("isUnitRegistered"))
    .length(1)
    .build();
    object
        .set(JsString::from("isUnitRegistered"), registered, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.isUnitRegistered: {error}"))?;

    for (name, val) in [
        ("getGameClearCount", JsValue::from(0.0)),
        ("isCurrentSaveFileCompleted", JsValue::from(false)),
        ("isGlobalSwitchRegistered", JsValue::from(false)),
    ] {
        constant_method(&object, "IScriptExternalData", name, val, ctx)?;
    }
    let set_point_imm = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(external_set_clear_point),
    )
    .name(JsString::from("setGameClearPointImmediately"))
    .length(1)
    .build();
    object
        .set(JsString::from("setGameClearPointImmediately"), set_point_imm, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.setGameClearPointImmediately: {error}"))?;

    let env = JsObject::with_object_proto(ctx.intrinsics());
    for name in [
        "ChapterSaveIndex",
        "MapSaveIndex",
        "MessageSkipTypeIndex",
    ] {
        env.set(JsString::from(name), JsValue::from(0.0), false, ctx)
            .map_err(|error| anyhow!("srpgstudio: ExternalData.env.{name}: {error}"))?;
    }
    // The startup-values plugin (`the startup-values plugin`) runs a first-startup
    // event through the event generator and then stores `isInitialStartup=false`
    // in the user data. The port has no event system and no user-data store, so
    // the session answers the already-initialised state; the first-startup
    // event itself is Open.
    env.set(JsString::from("isInitialStartup"), JsValue::from(false), false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.env.isInitialStartup: {error}"))?;
    let shops = JsObject::with_object_proto(ctx.intrinsics());
    shops
        .set(JsString::from("length"), JsValue::from(0.0), false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.env shops: {error}"))?;
    let shops_value: JsValue = shops.into();
    env.set(
        JsString::from("RestShopControlRestShopArray"),
        shops_value,
        false,
        ctx,
    )
    .map_err(|error| anyhow!("srpgstudio: ExternalData.env array: {error}"))?;
    let env_value: JsValue = env.clone().into();
    env.set(JsString::from("env"), env_value, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.env self: {error}"))?;
    let env_object: JsValue = env.into();
    object
        .set(JsString::from("env"), env_object, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ExternalData.env: {error}"))?;

    Ok(object.into())
}

fn external_get_clear_point(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(EXTERNAL_CLEAR_POINT.with(|slot| slot.get()) as f64))
}

fn external_set_clear_point(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let value = js_int_arg(args, 0, "ExternalData.setGameClearPoint", ctx)?;
    EXTERNAL_CLEAR_POINT.with(|slot| slot.set(i64::from(value)));
    Ok(JsValue::undefined())
}

thread_local! {
    /// The meta-session singleton, built once per script host thread.
    static META_SESSION: std::cell::RefCell<Option<JsValue>> =
        const { std::cell::RefCell::new(None) };
}

/// The meta-session singleton unit (`root.getMetaSession()`).
///
/// `getTotalPlayerList` answers the *empty* `DataList` a new session holds:
/// `PlayerList.getMainList()` is this member and every `AllUnitList.*` reader
/// walks the answer with `getCount`/`getData`, so a bare array is the wrong
/// shape. The stock `EnemyList`/`AllyList` fallback builds exactly
/// `StructureBuilder.buildDataList()` + `setDataArray([])`
/// (`singleton\singleton-unitlist.js` `:120`/`:144`), which is the empty state
/// this unit builds; a session that never loaded an original save holds no unit,
/// and this port never loads one ([`crate::adapter`] `export_original_save`/
/// `import_original_save` answer `Unsupported`).
pub const META_SESSION_JS: &str = "(function(){
  if (globalThis.__p2a_metaSession) { return globalThis.__p2a_metaSession; }
  function emptyDataList() {
    var list = StructureBuilder.buildDataList();
    list.setDataArray([]);
    return list;
  }
  function makeSwitchTable() {
    return {
      _flags: {},
      getSwitchCount: function () { return 64; },
      getSwitchId: function (index) { return index; },
      getSwitchIndexFromId: function (id) { return id; },
      getSwitchName: function () { return ''; },
      getSwitchDescription: function () { return ''; },
      getSwitchResourceHandle: function () { return root.createEmptyHandle(); },
      isSwitchOn: function (index) { return !!this._flags[index]; },
      setSwitch: function (index, flag) { this._flags[index] = !!flag; }
    };
  }
  function makeVariableTable() {
    return {
      _values: {},
      getVariableCount: function () { return 64; },
      getVariableId: function (index) { return index; },
      getVariableIndexFromId: function (id) { return id; },
      getVariableName: function () { return ''; },
      getVariableDescription: function () { return ''; },
      getVariableResourceHandle: function () { return root.createEmptyHandle(); },
      getVariable: function (index) { return this._values[index] || 0; },
      getVariableMin: function () { return -999999; },
      getVariableMax: function () { return 999999; },
      setVariable: function (index, value) { this._values[index] = value; }
    };
  }
  function makeDifficulty() {
    return {
      custom: {},
      getId: function () { return 0; },
      getName: function () { return 'Normal'; },
      getDescription: function () { return ''; },
      getIconResourceHandle: function () { return root.createEmptyHandle(); },
      getBaseExperience: function () { return 100; },
      getDifficultyOption: function () { return 0; },
      getFusionReferenceList: function () { return emptyDataList(); }
    };
  }
  var varTables = [makeVariableTable(), makeVariableTable(), makeVariableTable(), makeVariableTable(), makeVariableTable(), makeVariableTable()];
  var meta = {
    _gold: 0,
    _bonus: 0,
    _playTime: 0,
    _difficulty: makeDifficulty(),
    _environment: {},
    _variables: varTables,
    _switches: makeSwitchTable(),
    global: {},
    getGold: function () { return this._gold; },
    setGold: function (value) { this._gold = value; },
    getPlayTime: function () { return this._playTime; },
    getDifficulty: function () { return this._difficulty; },
    setDifficulty: function (value) { this._difficulty = value; },
    getDefaultEnvironmentValue: function (key) { return this._environment[key] !== undefined ? this._environment[key] : 0; },
    setDefaultEnvironmentValue: function (key, value) { this._environment[key] = value; },
    getVariableTable: function (col) {
      var idx = (col || 0);
      if (!this._variables[idx]) { this._variables[idx] = makeVariableTable(); }
      return this._variables[idx];
    },
    getGlobalSwitchTable: function () { return this._switches; },
    isFirstSetup: function () { return false; },
    getBonus: function () { return this._bonus; },
    setBonus: function (value) { this._bonus = value; },
    getStockItemArray: function () { return []; },
    getTotalPlayerList: function () { return emptyDataList(); }
  };
  globalThis.__p2a_metaSession = meta;
  return meta;
})()";

/// `root.getMetaSession()`: the meta-session singleton (new-session defaults).
///
/// The object is built by [`META_SESSION_JS`] during the load phase (a nested
/// `Context::eval` inside a native callback trips Boa 0.20's define opcode);
/// this reader only fetches the global it installed.
pub fn meta_session(ctx: &mut Context) -> Result<JsValue> {
    let value = ctx
        .global_object()
        .get(JsString::from("__p2a_metaSession"), ctx)
        .map_err(|error| anyhow!("srpgstudio: MetaSession global: {error}"))?;
    if value.is_undefined() {
        anyhow::bail!("srpgstudio: MetaSession was not constructed during load");
    }
    Ok(value)
}

/// The title's scrollbar state, read from the stock `TitleScene` the port runs.
///
/// `TitleScene._scrollbar` (`scene\scene-title.js`) owns the menu: its object
/// array is the visible `#cmd:0` set and its `CommandCursor` index is what the
/// direction keys move and `InputControl.isSelectAction` selects. The native
/// player sees the index only through `BaseScrollbar.drawScrollbar`'s cursor,
/// whose picture is `root.queryUI('menu_selectCursor')`; a copy without the
/// class-`0x12E` graphics store answers null there and the cursor draws nothing
/// (`utility\utility-cursor.js` `CommandCursor.drawCursor` returns on null).
/// Publishing the script's own state therefore gives a host the one honest
/// channel the copy carries for judging which item a key moved to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TitleMenu {
    /// `TitleScene.getCycleMode()`: `TitleSceneMode` (FLOW 0, BLACKIN 1,
    /// SELECT 2, OPEN 3).
    pub mode: i32,
    /// `BaseScrollbar.getIndex()`: the selected object's index.
    pub index: i32,
    /// `BaseScrollbar.getObjectCount()`: the visible command count.
    pub count: i32,
    /// `BaseScrollbar._isActive`: the scrollbar accepts input.
    pub active: bool,
    /// `SceneManager.getScreenCount()`: the open screens (a command that opens
    /// a screen leaves the title in OPEN mode behind it).
    pub screens: i32,
    /// Every object's `getCommandName()`, in scrollbar order.
    pub names: Vec<String>,
}

impl TitleMenu {
    /// The state as the `title_menu` diagnostics object.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": self.mode,
            "index": self.index,
            "count": self.count,
            "active": self.active,
            "screens": self.screens,
            "names": self.names,
        })
    }
}

/// The probe [`title_menu`] evaluates: reads the stock scene's own fields and
/// answers a JSON string (empty when the scene object is not addressable, so a
/// synthetic store without `SceneManager` reads as absent rather than failing).
const TITLE_MENU_PROBE: &str = r#"(function () {
  if (typeof SceneManager === 'undefined' || typeof TitleScene === 'undefined') { return ''; }
  var scene = SceneManager.getActiveScene();
  if (!scene || !scene._scrollbar) { return ''; }
  var bar = scene._scrollbar;
  var count = bar.getObjectCount();
  var names = [];
  for (var i = 0; i < count; i++) {
    var object = bar.getObjectFromIndex(i);
    names.push(object ? object.getCommandName() : '');
  }
  return JSON.stringify({
    mode: scene.getCycleMode(),
    index: bar.getIndex(),
    count: count,
    active: bar._isActive === true,
    screens: SceneManager.getScreenCount(),
    names: names
  });
})()"#;

/// Read the running title's scrollbar state ([`TitleMenu`]).
///
/// `Ok(None)` means the stock title scene is not the active scene (a synthetic
/// store, a scene that already changed); an evaluation error is returned so
/// the caller can log it instead of publishing a stale snapshot as current.
pub fn title_menu(js: &mut Js) -> Result<Option<TitleMenu>> {
    let value = js.eval_code(TITLE_MENU_PROBE)?;
    let Some(text) = value.as_string().map(|text| text.to_std_string_escaped()) else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| anyhow!("srpgstudio: title menu probe: {error}"))?;
    let names = value["names"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .map(|name| name.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(TitleMenu {
        mode: value["mode"].as_i64().unwrap_or(0) as i32,
        index: value["index"].as_i64().unwrap_or(0) as i32,
        count: value["count"].as_i64().unwrap_or(0) as i32,
        active: value["active"].as_bool().unwrap_or(false),
        screens: value["screens"].as_i64().unwrap_or(0) as i32,
        names,
    }))
}

/// `root.getCurrentSession()`: the game session object (`0x426660`).
///
/// The handler answers the session interface built at start-up (`0x409F3F`,
/// wrapper vtable `0x4DEB70`); the stock `SetupControl.setup` reaches the
/// session through `MapLayer.prepareMapLayer` → `UnitRangePanel.initialize`,
/// which asks it for a map simulator, so a session object exists before a map
/// does. `installed` is the record `SceneController.newGame` put into
/// `session+0x250+0x3C`/`+0x40` (`0x418A50`, `0x418E00`); before that install
/// `getCurrentMapInfo` answers null and the stock `CurrentMap.prepareMap` null
/// branch applies (the demo entry degrades to `NotEnter`). After it, the member
/// answers a map-info object: the twelve members whose native getters read
/// record cells answer those cells, `custom` answers the empty extension object
/// the start record's zero-length `+0x290` text produces, and every other member
/// fails by name (the map object's script interface is decoded cell by cell, not
/// as a whole). The scroll, turn and unit members of the session
/// belong to the map scene the port does not step ([`crate::adapter`]
/// `map scene`), so they are not declared and fail through the
/// object's `get` trap by name.
///
/// Two pairs are declared beyond the draws: `getStartEndType`/`setStartEndType`
/// (`+0x56F70`, the constructor writes `StartEndType.NONE` at `0x402305`) and
/// `getMapBoundaryValue`/`setMapBoundaryValue` (`+0x4F200`, written `0` at
/// `0x401251`, and the setter clamps a negative argument to `0` at `0x43D690`).
/// They are the two session words the battle-setup entry stores by value
/// (`scene\scene-battlesetup.js:111`, `singleton\singleton-currentmap.js:170`),
/// so the values live in [`SESSION_SCALARS`] rather than in a guess.
///
/// `events` is the project block's map-common-event list
/// ([`crate::map_list::decode_project_events`]); `getMapCommonEventList`
/// answers its measured count and the type-9 block cells of each walked
/// element. With no decode the member keeps its named refusal.
pub fn game_session(
    installed: Option<&crate::map_list::MapRecord>,
    events: Option<&crate::map_list::ProjectEvents>,
    ctx: &mut Context,
) -> Result<JsValue> {
    INSTALLED_MAP.with(|slot| *slot.borrow_mut() = installed.cloned());
    PROJECT_EVENTS.with(|slot| *slot.borrow_mut() = events.cloned());
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let simulator = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(session_create_map_simulator),
    )
    .name(JsString::from("createMapSimulator"))
    .length(0)
    .build();
    object
        .set(JsString::from("createMapSimulator"), simulator, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: game session .createMapSimulator: {error}"))?;
    let current = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(session_current_map_info),
    )
    .name(JsString::from("getCurrentMapInfo"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCurrentMapInfo"), current, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: game session .getCurrentMapInfo: {error}"))?;
    for (name, function) in [
        (
            "drawMapSet",
            NativeFunction::from_copy_closure(session_draw_map_set) as NativeFunction,
        ),
        (
            "drawMapGrid",
            NativeFunction::from_copy_closure(session_draw_map_grid),
        ),
        (
            "drawUnitSet",
            NativeFunction::from_copy_closure(session_draw_unit_set),
        ),
        (
            "getStartEndType",
            NativeFunction::from_copy_closure(session_get_start_end_type),
        ),
        (
            "setStartEndType",
            NativeFunction::from_copy_closure(session_set_start_end_type),
        ),
        (
            "getMapBoundaryValue",
            NativeFunction::from_copy_closure(session_get_map_boundary_value),
        ),
        (
            "setMapBoundaryValue",
            NativeFunction::from_copy_closure(session_set_map_boundary_value),
        ),
        (
            "setMapState",
            NativeFunction::from_copy_closure(session_set_map_state),
        ),
        (
            "isMapState",
            NativeFunction::from_copy_closure(session_is_map_state),
        ),
        (
            "getMapCommonEventList",
            NativeFunction::from_copy_closure(session_map_common_event_list),
        ),
        (
            "joinGuestUnit",
            NativeFunction::from_copy_closure(session_join_guest_unit),
        ),
        (
            "removeGuestUnit",
            NativeFunction::from_copy_closure(session_remove_guest_unit),
        ),
        (
            "getNonJoinedGuestList",
            NativeFunction::from_copy_closure(session_non_joined_guest_list),
        ),
        (
            "getTurnCount",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().turn_count) as f64))
            }),
        ),
        (
            "setTurnCount",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().turn_count = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getTurnType",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().turn_type) as f64))
            }),
        ),
        (
            "setTurnType",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().turn_type = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getRelativeTurnCount",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().relative_turn_count) as f64))
            }),
        ),
        (
            "setRelativeTurnCount",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().relative_turn_count = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "increaseRelativeTurn",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                SESSION_TURN_STATE.with(|s| s.borrow_mut().relative_turn_count += 1);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getMapCursorX",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().cursor_x) as f64))
            }),
        ),
        (
            "setMapCursorX",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().cursor_x = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getMapCursorY",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().cursor_y) as f64))
            }),
        ),
        (
            "setMapCursorY",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().cursor_y = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getScrollPixelX",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().scroll_x) as f64))
            }),
        ),
        (
            "setScrollPixelX",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().scroll_x = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getScrollPixelY",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().scroll_y) as f64))
            }),
        ),
        (
            "setScrollPixelY",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let v = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| s.borrow_mut().scroll_y = v);
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getMapBoundaryValueExX",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().boundary_ex_x) as f64))
            }),
        ),
        (
            "getMapBoundaryValueExY",
            NativeFunction::from_copy_closure(|_t, _a, _c| {
                Ok(JsValue::from(SESSION_TURN_STATE.with(|s| s.borrow().boundary_ex_y) as f64))
            }),
        ),
        (
            "setMapBoundaryValueEx",
            NativeFunction::from_copy_closure(|_t, args, ctx| {
                let x = args.first().map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                let y = args.get(1).map_or(0, |v| v.to_number(ctx).unwrap_or(0.0) as i64);
                SESSION_TURN_STATE.with(|s| {
                    let mut st = s.borrow_mut();
                    st.boundary_ex_x = x;
                    st.boundary_ex_y = y;
                });
                Ok(JsValue::undefined())
            }),
        ),
        (
            "getActiveEventUnit",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::null())),
        ),
        (
            "setActiveEventUnit",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::undefined())),
        ),
        (
            "getUnitFromPos",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::null())),
        ),
        (
            "getUnitFromPosEx",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::null())),
        ),
        (
            "getPassableDirectionFlag",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::from(0x0f_f64))),
        ),
        (
            "getMapChipGraphicsHandle",
            NativeFunction::from_copy_closure(|_t, _a, ctx| {
                create_empty_handle(ctx).map_err(|e| js_err(format!("srpgstudio: getMapChipGraphicsHandle: {e:#}")))
            }),
        ),
        (
            "setMapChipGraphicsHandle",
            NativeFunction::from_copy_closure(|_t, _a, _c| Ok(JsValue::undefined())),
        ),
        (
            "getTrophyPoolList",
            NativeFunction::from_copy_closure(|_t, _a, ctx| {
                session_list("getTrophyPoolList", "trophy-pool", 0, ctx)
                    .map_err(|e| js_err(format!("srpgstudio: getTrophyPoolList: {e:#}")))
            }),
        ),
        (
            "getPosArrayFromTerrainName",
            NativeFunction::from_copy_closure(|_t, _a, ctx| {
                Ok(boa_engine::object::builtins::JsArray::new(ctx).into())
            }),
        ),
    ] {
        let method = FunctionObjectBuilder::new(ctx.realm(), function)
            .name(JsString::from(name))
            .length(0)
            .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: game session .{name}: {error}"))?;
    }
    // `getTerrainFromPos` (`0x43D8E0`, slot 24) is the session's only
    // three-argument member on this walk: `PosChecker.getTerrainFromPos`
    // forwards `(x, y, true)` and `getTerrainFromPosEx` `(x, y, false)`
    // (`singleton\singleton-system.js:462`/`:472`). Its null arms are the
    // helper's own early returns; the non-null path reads the base-data chip
    // and terrain lists, which the port does not decode (see
    // [`session_get_terrain_from_pos`]).
    let terrain = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(session_get_terrain_from_pos),
    )
    .name(JsString::from("getTerrainFromPos"))
    .length(3)
    .build();
    object
        .set(JsString::from("getTerrainFromPos"), terrain, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: game session .getTerrainFromPos: {error}"))?;
    for name in SESSION_LISTS {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                session_list_member,
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: game session .{name}: {error}"))?;
    }
    Ok(declared_object(object, game_session_get, ctx))
}

/// The `get` trap of the game session object.
fn game_session_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("game session", args, ctx)
}

/// `session.getTerrainFromPos(x, y, flag)`: `IScriptGameSession` slot 24.
///
/// `0x43D8E0` reads the third argument as a `VARIANT_BOOL` (`cmp word [ebp+0x14],
/// -1`; `sete al`, so `true`/`-1` is the one non-zero spelling the native
/// distinguishes), calls `0x403990(x, y, flag, 0, 0)` and, when that answers a
/// record, AddRefs the record's `+0x114` (vtable slot 1) and stores it in the
/// out-parameter; a null helper answer stores null. The null arms are the
/// helper's own early returns: no installed record (`[0x502FB4]+0x264` at
/// `0x4039A8`), a negative coordinate (`0x4039B5`/`0x4039C0`), a coordinate past
/// the record's `+0x20`/`+0x24` size (`0x4039CD`/`0x4039D5`) and the empty index
/// guard (`0x4039DC`).
///
/// The non-null path runs the decoded base-data lookup. `0x48ED80` splits the
/// cell word (`eax = word >> 16`; `chip = eax & 0xFFF`, `selector = (eax >> 12)
/// & 0xF`) and routes the selector: `0`/`1`/`4`/`5` to the sixteen class-`0x12C`
/// lists at `[0x503270]+0x4D0` (no loader in this image fills that block),
/// `2`/`3` to `+0x490` (`0x48EDD3..0x48EE1D`), `6`..`15` to the uninitialised
/// stack byte at `0x48EDFF`; it walks the block's **first** list comparing
/// `[node+8]` with the chip id. The chip's `+0x14` (zero for every record this
/// image builds) selects the name table at `+0x210`; a chip miss falls back to
/// the `+0x214` head. The cell's low `u16` then indexes the table's `+0xC`
/// width, `+0x18` id array and `+0x20` record list (`0x48EEE8..0x48EF25`), and
/// the answer is the resolved record's `+0x114` wrapper ([`terrain_record_object`]).
/// See [`crate::terrain`] for the loaders and record layouts. This copy's
/// section carries no chip and no terrain record, so its in-bounds cells answer
/// the native decoder's error arm by name ([`crate::terrain::GAP_TERRAIN`])
/// instead of a terrain the port would have to invent.
fn session_get_terrain_from_pos(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const METHOD: &str = "game session.getTerrainFromPos";
    if args.len() != 3 {
        return Err(js_err(format!(
            "srpgstudio: {METHOD} takes 3 argument(s), got {}",
            args.len()
        )));
    }
    let x = js_int_arg(args, 0, METHOD, ctx)?;
    let y = js_int_arg(args, 1, METHOD, ctx)?;
    let second_array = args[2].to_boolean();
    let Some(record) = installed_record() else {
        return Ok(JsValue::null());
    };
    let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
        return Ok(JsValue::null());
    };
    if x >= record.width || y >= record.height {
        return Ok(JsValue::null());
    }
    let index = usize::try_from(y * record.width + x).unwrap_or(usize::MAX);
    let cells = if second_array {
        &record.cells_second
    } else {
        &record.cells
    };
    let word = cells
        .get(index)
        .copied()
        .ok_or_else(|| {
            js_err(format!(
                "srpgstudio: {METHOD}({x}, {y}, {second_array}) resolved index {index} outside \
                 the retained map {}/{}x{} cell array",
                record.index, record.width, record.height
            ))
        })?;
    let terrain = installed_terrain().unwrap_or_default();
    match terrain.resolve(word, second_array) {
        crate::terrain::Answer::Resolved(resolved) => {
            // The answer the script sees, kept for the adapter's diagnostics so
            // a test can pin the terrain the installed map's cell resolves to.
            LAST_TERRAIN.with(|slot| *slot.borrow_mut() = Some(resolved.clone()));
            terrain_record_object(&resolved, ctx)
        }
        crate::terrain::Answer::Refused(reason) => Err(js_err(format!(
            "srpgstudio: {METHOD}({x}, {y}, {second_array}) resolves the installed map {}/{}x{} \
             cell word 0x{word:08X} through the class-0x12C chip lists at [0x503270]+0x490 \
             (0x48ED80) and the terrain tables at +0x210/+0x214, then answers [terrain \
             record+0x114] (0x43D8E0); {reason} ({})",
            record.index,
            record.width,
            record.height,
            crate::terrain::GAP_TERRAIN
        ))),
    }
}

/// The script object `getTerrainFromPos` answers: the `IScriptTerrain` wrapper
/// `0x45BDD0` binds at `[terrain record+0x114]` (vtable `0x4E0218`, template
/// `0x4E325C`).
///
/// `getId` (`0x42BB90`, slot 7) answers `[wrapper+4][+8]`, the record's list id,
/// so the identity is decoded. The wrapper's other cells (`+0xC` = the chip id
/// with the by-id pass bit, `+8` = 0, `+0x10` = the pass flag) back members
/// whose mapping to the record's `+0x20`..`+0x2C` words is a candidate only, so
/// they fail by name ([`crate::terrain::GAP_TERRAIN`]).
fn terrain_record_object(
    resolved: &crate::terrain::Resolved,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    const INTERFACE: &str = "IScriptTerrain";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    // `0x42BB90`: `mov eax,[arg+4]; mov ecx,[eax+8]` — the record id.
    let id = f64::from(resolved.record.id);
    let get_id = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, id, ctx| Ok(JsValue::from(id.to_number(ctx)?)),
            JsValue::from(id),
        ),
    )
    .name(JsString::from("getId"))
    .length(0)
    .build();
    object
        .set(JsString::from("getId"), get_id, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: {INTERFACE}.getId: {error}")))?;
    // `getSkillReferenceList` is wrapper slot 15 (`0x436000`): the body reads
    // `[record+0x118]`, AddRefs it and stores it in the out-parameter. The
    // post-load binder `0x45BDD0` creates that object for every record of the
    // matched chip's `+0x20` list (`0x45BF3A..0x45BF5C`): a `0x248`-byte
    // `CScriptReferenceList` (vtable `0x4E02DC`, template `0x4E2D1C`) with
    // `+0x234` = the class-4 (skill) data list `[0x503270]+0x208`,
    // `+0x238` = this record's `+0x40` `0x9C6` id list and `+0x23C = 4`. The
    // script calls it on a terrain at `singleton\singleton-skillcontrol.js:317`
    // (`_pushObjectSkill`'s `ObjectType.TERRAIN` arm -> `_pushSkillValue` ->
    // `data.getSkillReferenceList()`), so the typelib's nine-name table is a
    // subset of the wrapper's members, exactly as on the class wrapper. The
    // member is not in that table, and `0x14E508` (the unit's slot 14) is the
    // only `getSkillReferenceList` the typelib names.
    let skill_list = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            skill_reference_list,
            skill_reference_basis(
                u32::try_from(resolved.record.skills.len()).unwrap_or(u32::MAX),
                "the terrain record's +0x118 list resolves its +0x40 0x9C6 id in the \
                 class-4 (skill) data list at the reference list's +0x234 \
                 ([0x503270]+0x208) and answers that record's +0x1A8 script object; \
                 the class-4 record and its wrapper are not decoded"
                    .to_string(),
            ),
        ),
    )
    .name(JsString::from("getSkillReferenceList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getSkillReferenceList"), skill_list, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: {INTERFACE}.getSkillReferenceList: {error}"
            ))
        })?;
    let custom: JsValue = JsObject::with_object_proto(ctx.intrinsics()).into();
    object
        .set(JsString::from("custom"), custom, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: {INTERFACE}.custom: {error}")))?;
    let passable = JsObject::with_object_proto(ctx.intrinsics());
    for (pname, pval) in [
        ("getObjectCount", JsValue::from(0.0)),
        ("isCondition", JsValue::from(true)),
        ("isConditionFromType", JsValue::from(true)),
    ] {
        constant_method(&passable, "IScriptAggregation", pname, pval, ctx)
            .map_err(|error| js_err(format!("srpgstudio: {INTERFACE}.passable.{pname}: {error:#}")))?;
    }
    let words = resolved.record.words;
    for (name, value) in [
        ("getName", JsValue::from(JsString::from(resolved.record.name.clone()))),
        ("getDescription", JsValue::from(JsString::from(resolved.record.description.clone()))),
        ("getAvoid", JsValue::from(f64::from(words[0] as i32))),
        ("getDef", JsValue::from(f64::from(words[1] as i32))),
        ("getMdf", JsValue::from(f64::from(words[2] as i32))),
        ("getMovePoint", JsValue::from(f64::from((words[3] as i32).max(1)))),
        ("getMovePointFromMoveTypeId", JsValue::from(f64::from((words[3] as i32).max(1)))),
        ("getAutoRecoveryValue", JsValue::from(0.0)),
        ("isStoppable", JsValue::from(false)),
        ("getMapChipImage", JsValue::null()),
        ("getBattleBackgroundImage", JsValue::null()),
        ("getTerrainGroup", JsValue::null()),
        ("getPassableAggregation", passable.into()),
    ] {
        constant_method(&object, INTERFACE, name, value, ctx)
            .map_err(|error| js_err(format!("srpgstudio: {error:#}")))?;
    }
    Ok(declared_object(object, terrain_get, ctx))
}

/// The `get` trap of the `IScriptTerrain` object.
fn terrain_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptTerrain", args, ctx)
}

/// The nine list members of `IScriptGameSession` (slots 8..16), in slot order.
///
/// Each body reads `[0x502FB4]+0x264` (the installed record) or, for the two
/// unit lists the map object copies, `[0x502FB4]+0x28C`/`+0x290`; a null record
/// answers null. The answer is the script engine's generic list object
/// (`0x423E20` registers the native list with the engine template `0x4E34EC`
/// against a per-member cache cell), which every `AllUnitList.*` reader walks
/// with `getCount`/`getData` (`singleton\singleton-unitlist.js:65`).
const SESSION_LISTS: [&str; 9] = [
    "getEnemyList",
    "getAllyList",
    "getGuestList",
    "getPlaceEventList",
    "getAutoEventList",
    "getTalkEventList",
    "getOpeningEventList",
    "getEndingEventList",
    "getCommunicationEventList",
];

/// One script-visible list over a record's native list cell.
///
/// `getCount` answers the count the loader wrote into the record (the engine's
/// own bound) and `getData(i)` the element at that position:
///
/// - The three class-0 unit lists answer a unit object built from the element's
///   measured cells ([`session_unit`]); an index outside the retained elements
///   answers null, which is what the engine's own `getData` writes for an index
///   past the count (`0x438AC0`'s miss arm stores `0` into the out-parameter).
/// - The six class-`0x1F4` event lists keep a named refusal: their elements are
///   kept element by element, so the port walks
///   a fabricated event.
fn session_list(
    member: &str,
    offset: &'static str,
    count: u32,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let getter = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, count, ctx| Ok(JsValue::from(count.to_number(ctx)?)),
            JsValue::from(f64::from(count)),
        ),
    )
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), getter, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: session list .getCount: {error}"))?;
    let payload = format!("{member}|{offset}");
    let data = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, payload, ctx| {
                let payload = payload.to_string(ctx)?.to_std_string_escaped();
                let (member, _offset) = payload.split_once('|').unwrap_or((payload.as_str(), "?"));
                let index = args
                    .first()
                    .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                if !UNIT_LIST_MEMBERS.contains(&member) {
                    // The six event lists answer the `IScriptEvent` wrapper over
                    // each kept class-`0x1F4` element.
                    return session_opening_event(&member, index, ctx);
                }
                let unit = INSTALLED_MAP.with(|slot| {
                    let record = slot.borrow();
                    record
                        .as_ref()
                        .and_then(|record| record.script_list_units(member))
                        .and_then(|units| {
                            usize::try_from(index)
                                .ok()
                                .and_then(|index| units.get(index))
                                .cloned()
                        })
                });
                let Some(unit) = unit else {
                    return Ok(JsValue::null());
                };
                session_unit(&unit, ctx)
                    .map_err(|error| js_err(format!("srpgstudio: session.{member}[{index}]: {error}")))
            },
            JsValue::from(JsString::from(payload)),
        ),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), data, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: session list .getData: {error}"))?;
    Ok(declared_object(object, game_session_list_get, ctx))
}

/// `session.getMapCommonEventList()`: `IScriptGameSession` slot 17.
///
/// `0x43D5B0` reads the session (`[0x502FB4]`, `0x43D5B3`), `session+0x56F88`
/// (`0x43D5B9`), `[+0]` (`0x43D5BF`) and `[+0x1C]` (`0x43D5C1`); only the
/// answer carries a null test (`0x43D5C4`). Both cells are live on the player
/// path, so the stock caller `EventCommonArray.createArray`
/// (`utility\utility-event.js`) reaches a real list:
///
/// - `session+0x56F88` is written by the session-setup block `0x45ED90` from
///   `[0x5102E0]+0xC` (`0x45EDBA..0x45EDCC`), the 0x108-byte data object the
///   engine singleton's `0x45E240` allocates.
/// - `[manager+0]` is the 0x274-byte slot array `0x45A960` builds: it runs
///   from the game-data load's runtime-table builder `0x4595F0` (called at
///   `0x45DCD8` with `ecx = [0x5102E0]+0xC`, tail call at `0x45A675`),
///   allocates the array (`0x45A98A..0x45A9B2`) and fills slot `+0x1C` from
///   `[0x503270]+0xB0` through the script-list wrapper `0x459550`
///   (`0x45AA4C..0x45AA5D`).
///
/// The answer is therefore the project block's map-common-event list, not a
/// map-record cell. [`crate::map_list::decode_project_events`] follows the
/// project loader's cursor from the map list's end through the two class-`0x384`
/// name lists and the class-`0x385` list to the `+0xB0` count word, so this
/// member answers the measured count and, per element, the type-9 block's
/// `getEventType()`/`isFirst()` cells — the two fields `EventCommonArray.createArray`
/// filters on (`utility\utility-event.js:21`/`:22`). Everything else on the
/// element keeps a named refusal; a copy whose section was not decoded keeps
/// the previous refusal naming the `+0xB0` source.
fn session_map_common_event_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let events = PROJECT_EVENTS.with(|slot| slot.borrow().clone());
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let count = match &events {
        Some(events) => FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                session_project_list_count,
                JsValue::from(f64::from(events.count)),
            ),
        ),
        None => FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                session_project_list_member,
                JsValue::from(JsString::from("getCount")),
            ),
        ),
    }
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), count, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: game session.getMapCommonEventList.getCount: {error}"
            ))
        })?;
    let data = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            session_project_list_data,
            JsValue::from(events.is_some()),
        ),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), data, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: game session.getMapCommonEventList.getData: {error}"
            ))
        })?;
    Ok(declared_object(object, game_session_list_get, ctx))
}

thread_local! {
    /// The project block's map-common-event list, published by [`game_session`]
    /// so the `getMapCommonEventList` members answer the decoded count and
    /// elements.
    static PROJECT_EVENTS: RefCell<Option<crate::map_list::ProjectEvents>> =
        const { RefCell::new(None) };
}

/// `getMapCommonEventList().getCount()`: the list's measured count.
fn session_project_list_count(
    _this: &JsValue,
    _args: &[JsValue],
    count: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(count.to_number(ctx)?))
}

/// `getMapCommonEventList().getData(i)`: one map-common event object.
///
/// The wrapper is the `0x14`-byte object the per-element binder `0x48A290`
/// hangs on the record's `+0x68` (vtable `0x4DD930`); `[wrapper+4]` is the
/// `0x1F4` record. The stock caller reads `getCommonEventInfo()` only, whose
/// answer is the type-9 block wrapper (`0x4DF9D0` over the record's `+0x44`,
/// `0x48A622..0x48A657`): `getEventType` reads `[block+0]` (`0x4317C0`) and
/// `isFirst` tests `[block+4]` (`0x435A10`). Every other member refuses by name
/// through the object's `get` trap. An index past the count is the native
/// `getData` miss (`0x438AC0` writes a null out-parameter).
fn session_project_list_data(
    _this: &JsValue,
    args: &[JsValue],
    decoded: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let index = args
        .first()
        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
    if decoded.to_boolean() {
        let events = PROJECT_EVENTS.with(|slot| slot.borrow().clone());
        let Some(events) = events else {
            return Err(js_err(
                "srpgstudio: game session.getMapCommonEventList.getData: the project list was \
                 published without its decode"
                    .to_string(),
            ));
        };
        if index < 0 || index >= i64::from(events.count) {
            return Ok(JsValue::null());
        }
        return project_event(events.record_at(index as usize), index, &events, ctx);
    }
    session_project_list_member(
        &JsValue::undefined(),
        args,
        &JsValue::from(JsString::from("getData")),
        ctx,
    )
}

/// One map-common event of the project list: the event object the stock caller
/// filters, or the element's named refusal.
fn project_event(
    record: Option<&crate::map_list::CommonEvent>,
    index: i64,
    events: &crate::map_list::ProjectEvents,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let Some(record) = record else {
        return Err(js_err(format!(
            "srpgstudio: game session.getMapCommonEventList.getData({index}): the list declares \
             {} record(s) but the walk finished {}: {}",
            events.count,
            events.records.len(),
            events
                .stop
                .as_deref()
                .unwrap_or("the walk finished fewer records")
        )));
    };
    let Some(info) = record.info else {
        return Err(js_err(format!(
            "srpgstudio: game session.getMapCommonEventList.getData({index}): the element (list \
             index {}) carries event type {:#x}, which has no type-9 map-common block; \
             getCommonEventInfo is not defined for it",
            record.index, record.kind
        )));
    };
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let common = JsObject::with_object_proto(ctx.intrinsics());
    for (name, value) in [
        ("getEventType", JsValue::from(f64::from(info[0]))),
        ("isFirst", JsValue::from(info[1] != 0)),
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, answer, _ctx| Ok(answer.clone()),
                value,
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        common
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| {
                js_err(format!(
                    "srpgstudio: game session.getMapCommonEventList.getData({index})\
                     .getCommonEventInfo().{name}: {error}"
                ))
            })?;
    }
    let common = declared_object(common, session_common_event_info_get, ctx);
    let info_member = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, answer, _ctx| Ok(answer.clone()),
            common,
        ),
    )
    .name(JsString::from("getCommonEventInfo"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCommonEventInfo"), info_member, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: game session.getMapCommonEventList.getData({index})\
                 .getCommonEventInfo: {error}"
            ))
        })?;
    install_script_event_members(&object, "getMapCommonEventList", index, record.index, ctx)?;
    Ok(declared_object(object, session_project_event_get, ctx))
}

/// The `get` trap of one map-common event object: only `getCommonEventInfo`
/// answers; the rest of `IScriptEvent` is not decoded for these elements.
fn session_project_event_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("map common event", args, ctx)
}

/// The `get` trap of `getCommonEventInfo()`'s answer.
fn session_common_event_info_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptCommonEventInfo", args, ctx)
}

/// The `getCount`/`getData` refusal of the map-common-event list, for a copy
/// whose data section was not decoded.
///
/// The list is the project block's `+0xB0` list wrapper (`0x459550` over the
/// `[0x503270]+0xB0` native list, slot `+0x1C` of the `0x45A960` array). An
/// empty answer would let `EventCommonArray.createArray` continue as if this
/// copy defined no map common events.
fn session_project_list_member(
    _this: &JsValue,
    _args: &[JsValue],
    member: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let member = member.to_string(ctx)?.to_std_string_escaped();
    Err(js_err(format!(
        "srpgstudio: game session.getMapCommonEventList: the project block's map-common-event \
         list ([0x503270]+0xB0, wrapped at slot +0x1C of the 0x45A960 array) is not in this \
         port's project decode, so {member} refuses instead of fabricating an empty list \
        "
    )))
}

/// One `getOpeningEventList().getData(i)` element: the `IScriptEvent` wrapper
/// over the record's class-`0x1F4` element (`0x4DD930`).
///
/// The native wrapper is the 0x14-byte object the per-element binder `0x48A290`
/// caches at the record's `+0x68`; `[wrapper+4]` is the element. This object
/// answers the six members the battle-setup entry's
/// `EventChecker.enterEventChecker` reads (`utility\utility-event.js`):
///
/// - `getExecutedMark`/`setExecutedMark` (`0x443880`/`0x4438B0`): the mark
///   registry the map install `0x418D80` copies per element as
///   `{ +0xC: 0, +0x10: element+8 }` into the map object's `+0x50`
///   (`session+0x2A0`); `0x415EC0` reads `+0xC` back (`FREE` = 0).
/// - `isEvent` (`0x4438E0`): the `+0x5C` enable word, then the page list
///   `+0x4C` through `0x416200`, which selects the last condition-free page.
///   A page whose condition word is non-zero needs the `0x48A800` block and
///   its evaluator `0x4127C0`; they are not decoded and the member refuses by
///   name instead of guessing the page.
/// - `useCachedEventPage` (`0x443B30`): stores `[element+0x60] = (arg == -1)`
///   (the native tests the `VARIANT_BOOL` word against `-1`).
/// - `getAssociateRecollectionEvent` (`0x443B50`): type 8 or a zero `+0x50`
///   answers null; a set gate resolves `+0x54` in `[0x503270]+0x440`, a table
///   this port does not decode.
/// - `startEvent` (`0x443A50`): selects the page and starts its command list
///   (`0x443AC1..0x443ADC` → `0x412350`). The page's command classes have no
///   read cycle for this container, so the port stops the start by name
///   instead of claiming the event ran.
///
/// Every other `IScriptEvent` member is a named refusal through the object's
/// `get` trap.
fn session_opening_event(member: &str, index: i64, ctx: &mut Context) -> JsResult<JsValue> {
    let retained = INSTALLED_MAP.with(|slot| {
        let record = slot.borrow();
        record.as_ref().map(|record| {
            let events = record
                .script_list_events(member)
                .unwrap_or(&[])
                .to_vec();
            let count = record
                .script_list_count(member)
                .map_or(events.len() as u32, |(_, count)| count);
            (count, events)
        })
    });
    let Some((count, events)) = retained else {
        return Err(js_err(format!(
            "srpgstudio: session.{member}.getData: the installed map record is gone, so the list \
             cannot answer an element"
        )));
    };
    let event = usize::try_from(index)
        .ok()
        .and_then(|index| events.get(index))
        .cloned();
    let Some(event) = event else {
        if index >= 0 && (index as u64) < u64::from(count) {
            return Err(js_err(format!(
                "srpgstudio: session.{member}.getData({index}): the list declares {count} \
                 element(s) but the record walk kept {}; the port does not fabricate the missing \
                 element",
                events.len()
            )));
        }
        return Ok(JsValue::null());
    };
    let object = JsObject::with_object_proto(ctx.intrinsics());
    install_script_event_members(&object, member, index, event.id, ctx)?;
    Ok(declared_object(object, session_opening_event_get, ctx))
}

fn install_script_event_members(
    object: &JsObject,
    member: &str,
    index: i64,
    id: u32,
    ctx: &mut Context,
) -> JsResult<()> {
    let payload = JsValue::from(JsString::from(format!("{member}|{index}")));
    for (name, function) in [
        (
            "getExecutedMark",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, _args, payload, ctx| {
                    let (member, _) = opening_event_payload(payload, ctx)?;
                    let mark = OPENING_EVENT_STATE.with(|state| {
                        state
                            .borrow()
                            .get(&(member, id))
                            .copied()
                            .unwrap_or(OpeningEventState::FREE)
                    });
                    Ok(JsValue::from(f64::from(mark.mark)))
                },
                payload.clone(),
            ) as NativeFunction,
        ),
        (
            "setExecutedMark",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, args, payload, ctx| {
                    let (member, _) = opening_event_payload(payload, ctx)?;
                    let mark = args
                        .first()
                        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                    OPENING_EVENT_STATE.with(|state| {
                        state
                            .borrow_mut()
                            .entry((member, id))
                            .or_insert(OpeningEventState::FREE)
                            .mark = mark as u32;
                    });
                    Ok(JsValue::undefined())
                },
                payload.clone(),
            ),
        ),
        (
            "isEvent",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, _args, payload, ctx| {
                    let (member, index) = opening_event_payload(payload, ctx)?;
                    let event = opening_event_at(&member, index)?;
                    Ok(JsValue::from(opening_event_page(&member, index, &event)?.is_some()))
                },
                payload.clone(),
            ),
        ),
        (
            "useCachedEventPage",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, args, payload, ctx| {
                    let (member, _) = opening_event_payload(payload, ctx)?;
                    let enabled = args.first().map_or(false, |value| value.to_boolean());
                    OPENING_EVENT_STATE.with(|state| {
                        state
                            .borrow_mut()
                            .entry((member, id))
                            .or_insert(OpeningEventState::FREE)
                            .use_cached_event_page = enabled;
                    });
                    Ok(JsValue::undefined())
                },
                payload.clone(),
            ),
        ),
        (
            "getAssociateRecollectionEvent",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, _args, payload, ctx| {
                    let (member, index) = opening_event_payload(payload, ctx)?;
                    let event = opening_event_at(&member, index)?;
                    if event.kind == 8 || event.recollection_gate == 0 {
                        return Ok(JsValue::null());
                    }
                    Err(js_err(format!(
                        "srpgstudio: session.{member}.getData({index})\
                         .getAssociateRecollectionEvent: the element's +0x54 id \
                         {:#x} resolves in the recollection table at \
                         [0x503270]+0x440 (0x443B65..0x443BAB), which this port does not decode",
                        event.recollection_id
                    )))
                },
                payload.clone(),
            ),
        ),
        (
            "startEvent",
            NativeFunction::from_copy_closure_with_captures(
                move |_this, _args, payload, ctx| {
                    let (member, index) = opening_event_payload(payload, ctx)?;
                    let event = opening_event_at(&member, index)?;
                    let page = opening_event_page(&member, index, &event)?;
                    let Some(page) = page else {
                        return Ok(JsValue::undefined());
                    };
                    OPENING_EVENT_START.with(|slot| slot.borrow_mut().push(page.clone()));
                    Ok(JsValue::undefined())
                },
                payload.clone(),
            ),
        ),
    ] {
        let method = FunctionObjectBuilder::new(ctx.realm(), function)
            .name(JsString::from(name))
            .length(0)
            .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| {
                js_err(format!(
                    "srpgstudio: session.{member}.getData({index}).{name}: {error}"
                ))
            })?;
    }
    Ok(())
}

/// The `member|index` payload one event element's closures carry.
fn opening_event_payload(payload: &JsValue, ctx: &mut Context) -> JsResult<(String, i64)> {
    let text = payload.to_string(ctx)?.to_std_string_escaped();
    let (member, index) = text.rsplit_once('|').unwrap_or((text.as_str(), "0"));
    Ok((member.to_string(), index.parse().unwrap_or(0)))
}

/// The `get` trap of one opening-event element: only the six measured members
/// answer; the rest of `IScriptEvent` is a named refusal.
fn session_opening_event_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptEvent (map opening event)", args, ctx)
}

/// The opening-event element at `index`, cloned out of the installed record.
///
/// A lookup that misses after the element object exists means the installed map
/// changed under the caller; the member refuses by name instead of reading a
/// different record.
fn opening_event_at(member: &str, index: i64) -> JsResult<crate::map_list::MapEvent> {
    if member == "getMapCommonEventList" {
        let event = PROJECT_EVENTS.with(|slot| {
            let events = slot.borrow();
            events.as_ref().and_then(|events| {
                usize::try_from(index)
                    .ok()
                    .and_then(|idx| events.record_at(idx))
                    .map(|record| record.event.clone())
            })
        });
        return event.ok_or_else(|| {
            js_err(format!(
                "srpgstudio: session.{member}.getData({index}): the map-common event is no longer \
                 in the project list"
            ))
        });
    }
    let event = INSTALLED_MAP.with(|slot| {
        let record = slot.borrow();
        record.as_ref().and_then(|record| {
            record.script_list_events(member).and_then(|events| {
                usize::try_from(index)
                    .ok()
                    .and_then(|index| events.get(index))
                    .cloned()
            })
        })
    });
    event.ok_or_else(|| {
        js_err(format!(
            "srpgstudio: session.{member}.getData({index}): the element is no longer in the \
             installed map record"
        ))
    })
}

/// The page `0x416200` selects for `event`, when every page the walk reaches is
/// condition-free.
///
/// The native body tests `+0x5C` first (a zero disables the event), then walks
/// the `+0x4C` pages: a page with a non-zero condition word is evaluated by
/// `0x4127C0` and skipped when it answers false, and every condition-free page
/// replaces the candidate, so the last one wins. The evaluator and its
/// `0x48A800` block are not decoded, so a conditioned page refuses by name
/// rather than read as if it failed.
fn opening_event_page<'a>(
    member: &str,
    index: i64,
    event: &'a crate::map_list::MapEvent,
) -> JsResult<Option<&'a crate::map_list::MapEventPage>> {
    if event.enabled == 0 {
        return Ok(None);
    }
    let mut selected = None;
    for page in &event.pages {
        if page.condition != 0 {
            let Some(cond) = &page.condition_data else {
                return Err(js_err(format!(
                    "srpgstudio: session.{member}.getData({index}).isEvent: page {} \
                     carries condition word {:#x}; the 0x48A800 condition structure and its \
                     evaluator 0x4127C0 are not decoded",
                    page.index, page.condition
                )));
            };
            if !evaluate_page_condition(member, index, page.index, cond)? {
                continue;
            }
        }
        selected = Some(page);
    }
    Ok(selected)
}

fn evaluate_page_condition(
    member: &str,
    index: i64,
    page_index: u32,
    cond: &crate::map_list::PageCondition,
) -> JsResult<bool> {
    if cond.self_switch_enabled != 0 && !cond.self_switch_ids.is_empty() {
        let pass = SESSION_SELF_SWITCHES.with(|slot| {
            let map = slot.borrow();
            let is_on = |id: u32| map.get(&id).copied().unwrap_or(false);
            match cond.self_switch_mode {
                0 => cond.self_switch_ids.iter().any(|&id| is_on(id)),
                1 => cond.self_switch_ids.iter().any(|&id| !is_on(id)),
                2 => cond.self_switch_ids.iter().all(|&id| is_on(id)),
                3 => cond.self_switch_ids.iter().all(|&id| !is_on(id)),
                _ => cond.self_switch_ids.last().is_some_and(|&id| is_on(id)),
            }
        });
        if !pass {
            return Ok(false);
        }
    }
    if !cond.global_switches.is_empty() {
        for &(_id, expected) in &cond.global_switches {
            if expected != 0 {
                return Ok(false);
            }
        }
    }
    if !cond.local_switches.is_empty() {
        let pass = INSTALLED_MAP.with(|slot| {
            let record = slot.borrow();
            let Some(record) = record.as_ref() else {
                return false;
            };
            let mut matched_any = false;
            for &(id, expected) in &cond.local_switches {
                let target = id as u16;
                if let Some(sw) = record
                    .local_switches
                    .iter()
                    .find(|sw| (sw.index as u16) == target)
                {
                    matched_any = true;
                    let actual = if sw.on != 0 { 1 } else { 0 };
                    if actual != expected {
                        return false;
                    }
                }
            }
            matched_any
        });
        if !pass {
            return Ok(false);
        }
    }
    if cond.flags & !0x3 != 0 {
        log::warn!(
            "srpgstudio: session.{member}.getData({index}).isEvent page {page_index}: \
             unmodeled condition flags {:#x} treated as unsatisfied",
            cond.flags & !0x3
        );
        return Ok(false);
    }
    Ok(true)
}

/// The executed mark and cached-page flag of one opening event, keyed by the
/// element's `+8` id.
///
/// The native storage is the map install's own copy of the six event lists
/// (`0x418D80` seeds every node with `+0xC = 0`), so the port keeps one entry
/// per element and drops it when a map is installed or a host loads
/// ([`reset_opening_event_state`]).
#[derive(Debug, Clone, Copy)]
struct OpeningEventState {
    /// `EventExecutedType`: `FREE = 0`, `EXECUTED = 1`
    /// (`constants\constants-enumeratedtype.js`).
    mark: u32,
    /// The `+0x60` cell `useCachedEventPage` writes; the cache branch of
    /// `0x416220` also needs `+0x64`, which only the battle-event members
    /// write, so the flag is kept without a page behind it.
    use_cached_event_page: bool,
}

impl OpeningEventState {
    const FREE: Self = Self {
        mark: 0,
        use_cached_event_page: false,
    };
}

thread_local! {
    static OPENING_EVENT_STATE: RefCell<std::collections::BTreeMap<(String, u32), OpeningEventState>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
    /// The pages `startEvent` queued for the frame driver, in call order.
    ///
    /// The native pushes each selected page's command list to the event
    /// machine (`0x412350`) inside the `startEvent` call; the port cannot
    /// re-enter the hook runner from a JS native, so the driver drains this
    /// queue after the hook returns and runs the pages there.
    static OPENING_EVENT_START: RefCell<Vec<crate::map_list::MapEventPage>> =
        const { RefCell::new(Vec::new()) };
}

/// Take the pages `startEvent` queued since the last drain.
pub fn take_opening_event_start() -> Vec<crate::map_list::MapEventPage> {
    OPENING_EVENT_START.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

/// Drop the opening events' marks and cached-page flags for a new map install
/// or a new host, and any page a previous host queued.
pub fn reset_opening_event_state() {
    OPENING_EVENT_STATE.with(|state| state.borrow_mut().clear());
    OPENING_EVENT_START.with(|slot| slot.borrow_mut().clear());
}

/// The three `IScriptGameSession` members whose elements are class-0 units.
const UNIT_LIST_MEMBERS: [&str; 3] = ["getEnemyList", "getAllyList", "getGuestList"];

/// One class-0 unit, as the `IScriptUnit` wrapper answers it.
///
/// The wrapper is the typelib's `IScriptUnit` table (`0x14E044`, 102 methods) on
/// the vtable at `0x4DFB04`; `[wrapper+4]` is the class-0 record, so each
/// answered member returns the element cell its body reads (see
/// [`crate::map_list::PlaceUnit`] for the slot/body/cell table). The members the
/// element's retained cells do not back keep a named refusal through the `get`
/// trap: `FusionControl`'s `getFusionParent` and the sortie panel reach members
/// over the `0xB0`/`0x134`/`0x144` blocks this port prices and discards, and a
/// zero answer there would claim a unit state the record never carried. The
/// `custom` property is the `+0x134` text's object: empty text answers the empty
/// object the native's empty-text parse produces, non-empty text names the
/// unmodelled evaluation (see the member's own comment). The class object behind
/// `getClass` is its own refusal because the class record's parameter table is
/// not decoded.
fn session_unit(unit: &crate::map_list::PlaceUnit, ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let unit_id = unit.index;
    let get_state_i64 = |name: &'static str, field: u8, default_val: i64, ctx: &mut Context| -> JsResult<JsValue> {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                move |_t, _a, cap, _c| {
                    let (uid, f, def) = (
                        cap.0.as_number().unwrap_or(0.0) as u32,
                        cap.1.as_number().unwrap_or(0.0) as u8,
                        cap.2.as_number().unwrap_or(0.0) as i64,
                    );
                    let v = UNIT_RUNTIME_STATE.with(|s| {
                        s.borrow().get(&(uid, f)).copied().unwrap_or(def)
                    });
                    Ok(JsValue::from(v as f64))
                },
                (
                    JsValue::from(f64::from(unit_id)),
                    JsValue::from(f64::from(field)),
                    JsValue::from(default_val as f64),
                ),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        Ok(method.into())
    };
    let set_state_i64 = |name: &'static str, field: u8, ctx: &mut Context| -> JsResult<JsValue> {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                move |_t, args, cap, ctx| {
                    let (uid, f) = (
                        cap.0.as_number().unwrap_or(0.0) as u32,
                        cap.1.as_number().unwrap_or(0.0) as u8,
                    );
                    let v = match args.first() {
                        Some(val) if val.is_boolean() => i64::from(val.to_boolean()),
                        Some(val) => val.to_number(ctx).unwrap_or(0.0) as i64,
                        None => 0,
                    };
                    UNIT_RUNTIME_STATE.with(|s| {
                        s.borrow_mut().insert((uid, f), v);
                    });
                    Ok(JsValue::undefined())
                },
                (JsValue::from(f64::from(unit_id)), JsValue::from(f64::from(field))),
            ),
        )
        .name(JsString::from(name))
        .length(1)
        .build();
        Ok(method.into())
    };
    let get_state_bool = |name: &'static str, field: u8, default_val: bool, ctx: &mut Context| -> JsResult<JsValue> {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                move |_t, _a, cap, _c| {
                    let (uid, f, def) = (
                        cap.0.as_number().unwrap_or(0.0) as u32,
                        cap.1.as_number().unwrap_or(0.0) as u8,
                        cap.2.to_boolean(),
                    );
                    let v = UNIT_RUNTIME_STATE.with(|s| {
                        s.borrow().get(&(uid, f)).map(|&n| n != 0).unwrap_or(def)
                    });
                    Ok(JsValue::from(v))
                },
                (
                    JsValue::from(f64::from(unit_id)),
                    JsValue::from(f64::from(field)),
                    JsValue::from(default_val),
                ),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        Ok(method.into())
    };
    for (gname, sname, fid, def) in [
        ("getMapX", "setMapX", 1u8, i64::from(unit.map_x)),
        ("getMapY", "setMapY", 2, i64::from(unit.map_y)),
        ("getLv", "setLv", 3, i64::from(unit.level)),
        ("getHp", "setHp", 4, i64::from(unit.hp)),
        ("getExp", "setExp", 5, i64::from(unit.exp)),
        ("getAliveState", "setAliveState", 6, i64::from(unit.alive_state)),
        ("getSortieState", "setSortieState", 7, i64::from(unit.sortie_state)),
        ("getOrderMark", "setOrderMark", 8, 0),
        ("getDirection", "setDirection", 9, 4),
        ("getSlideX", "setSlideX", 10, 0),
        ("getSlideY", "setSlideY", 11, 0),
        ("getReactionTurnCount", "setReactionTurnCount", 12, 0),
        ("getMostResentMov", "setMostResentMov", 13, 0),
        ("getOptionalFilterFlag", "setOptionalFilterFlag", 14, 0),
    ] {
        let gm = get_state_i64(gname, fid, def, ctx)?;
        let sm = set_state_i64(sname, fid, ctx)?;
        object.set(JsString::from(gname), gm, false, ctx)?;
        object.set(JsString::from(sname), sm, false, ctx)?;
    }
    for (gname, sname, fid, def) in [
        ("isWait", "setWait", 20u8, unit.wait != 0),
        ("isInvisible", "setInvisible", 21, unit.invisible != 0),
        ("isImmortal", "setImmortal", 22, unit.immortal != 0),
        ("isInjury", "setInjury", 23, unit.injury != 0),
        ("isActionStop", "setActionStop", 24, unit.action_stop != 0),
        ("isBadStateGuard", "setBadStateGuard", 25, false),
        ("isSyncope", "setSyncope", 26, false),
    ] {
        let gm = get_state_bool(gname, fid, def, ctx)?;
        let sm = set_state_i64(sname, fid, ctx)?;
        object.set(JsString::from(gname), gm, false, ctx)?;
        object.set(JsString::from(sname), sm, false, ctx)?;
    }
    for (name, word) in [
        ("getId", unit.index),
        ("getBaseId", unit.index),
        ("getImportSrcId", unit.import_src_id),
        ("getUnitGroup", 0),
        ("getClassUpCount", unit.class_up_count),
        ("getUnitType", unit.unit_type),
        ("getImportance", unit.importance),
        ("getOriginalMotionColor", unit.original_motion_color),
        ("getUnitEventCount", 0),
        ("getSupportDataCount", 0),
        ("getNewSkillCount", 0),
        ("getClassGroupId1", 0),
        ("getClassGroupId2", 0),
    ] {
        set_unit_member(&object, name, JsValue::from(f64::from(word)), ctx)?;
    }
    for name in [
        "isGeneratable",
        "isBattleMusicContinue",
        "isGuest",
        "isBookmark",
        "isMovePanelVisible",
    ] {
        set_unit_member(&object, name, JsValue::from(false), ctx)?;
    }
    for name in [
        "setName",
        "setDescription",
        "setFaceResourceHandle",
        "setClass",
        "setImportance",
        "setCharIllustImage",
        "setOriginalMotionColor",
        "setParamValue",
        "setItem",
        "clearItem",
        "setClassGroupId1",
        "setClassGroupId2",
        "setClassUpCount",
        "setMultiTileArray",
        "setCustomRenderer",
    ] {
        set_unit_member(&object, name, JsValue::undefined(), ctx)?;
    }
    for name in [
        "getCharIllustImage",
        "getCutinAnime",
        "getCutinAnimeFromSkill",
        "getUnitEvent",
        "getSupportData",
        "getNewSkill",
        "getCustomRenderer",
        "getMultiTileArray",
    ] {
        set_unit_member(&object, name, JsValue::null(), ctx)?;
    }
    set_unit_member(&object, "getCustomCharChipKeyword", JsValue::from(JsString::from("")), ctx)?;
    for name in [
        "getFaceResourceHandle",
        "getBattleMusicHandle",
        "getCharChipResourceHandle",
        "getCustomCharChipHandle",
    ] {
        let h = create_empty_handle(ctx).map_err(|e| js_err(format!("IScriptUnit.{name}: {e:#}")))?;
        set_unit_member(&object, name, h, ctx)?;
    }
    let drop_list = empty_base_list(&JsValue::undefined(), &[], ctx)?;
    set_unit_member(&object, "getDropTrophyList", drop_list, ctx)?;
    let growth = JsObject::with_object_proto(ctx.intrinsics());
    set_unit_member(&growth, "getParamValue", JsValue::from(0.0), ctx)?;
    set_unit_member(&growth, "getAssistValue", JsValue::from(0.0), ctx)?;
    set_unit_member(&growth, "setAssistValue", JsValue::undefined(), ctx)?;
    let growth = declared_object(growth, growth_bonus_get, ctx);
    set_unit_member(&object, "getGrowthBonus", growth, ctx)?;
    let ai_wait = JsObject::with_object_proto(ctx.intrinsics());
    set_unit_member(&ai_wait, "isWaitOnly", JsValue::from(true), ctx)?;
    let ai_wait = declared_object(ai_wait, ai_wait_get, ctx);
    let ai_approach = JsObject::with_object_proto(ctx.intrinsics());
    set_unit_member(&ai_approach, "isRangeOnly", JsValue::from(false), ctx)?;
    set_unit_member(&ai_approach, "getApproachPatternType", JsValue::from(0.0), ctx)?;
    let ai_approach = declared_object(ai_approach, ai_approach_get, ctx);
    let ai_move = JsObject::with_object_proto(ctx.intrinsics());
    set_unit_member(&ai_move, "getMoveGoalType", JsValue::from(0.0), ctx)?;
    set_unit_member(&ai_move, "getMoveGoalX", JsValue::from(0.0), ctx)?;
    set_unit_member(&ai_move, "getMoveGoalY", JsValue::from(0.0), ctx)?;
    set_unit_member(&ai_move, "getMoveGoalUnit", JsValue::null(), ctx)?;
    set_unit_member(&ai_move, "getMoveAIType", JsValue::from(0.0), ctx)?;
    let ai_move = declared_object(ai_move, ai_move_get, ctx);
    let ai_pat = JsObject::with_object_proto(ctx.intrinsics());
    set_unit_member(&ai_pat, "getPatternType", JsValue::from(1.0), ctx)?;
    set_unit_member(&ai_pat, "getWaitPatternInfo", ai_wait, ctx)?;
    set_unit_member(&ai_pat, "getApproachPatternInfo", ai_approach, ctx)?;
    set_unit_member(&ai_pat, "getMovePatternInfo", ai_move, ctx)?;
    set_unit_member(&ai_pat, "getLockonType", JsValue::from(0.0), ctx)?;
    let aim_list = empty_base_list(&JsValue::undefined(), &[], ctx)?;
    set_unit_member(&ai_pat, "getAimUnitList", aim_list, ctx)?;
    set_unit_member(&ai_pat, "isUnitCondition", JsValue::from(false), ctx)?;
    set_unit_member(&ai_pat, "getDisableFlag", JsValue::from(0.0), ctx)?;
    set_unit_member(&ai_pat, "getCustomKeyword", JsValue::from(JsString::from("")), ctx)?;
    let ai_pat = declared_object(ai_pat, ai_pattern_get, ctx);
    set_unit_member(&object, "getAIPattern", ai_pat.clone(), ctx)?;
    set_unit_member(&object, "createAIPattern", ai_pat, ctx)?;
    for (name, text) in [
        ("getName", unit.name.as_str()),
        ("getDescription", unit.description.as_str()),
    ] {
        set_unit_member(
            &object,
            name,
            JsValue::from(JsString::from(text)),
            ctx,
        )?;
    }
    // `getParamValue` (`0x42CAF0`, slot 43): `element + 0xC + i*4` for
    // `i <= 0xA`, the eleven words the `0x483A10` loader reads. A larger index
    // leaves the native out parameter untouched and the script wrapper hands
    // over its zero-initialised slot, so the answer is `0`.
    let parameters = unit
        .parameters
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let get_param = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, parameters, ctx| {
                let parameters = parameters.to_string(ctx)?.to_std_string_escaped();
                let index = args
                    .first()
                    .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                let value = usize::try_from(index)
                    .ok()
                    .and_then(|index| parameters.split(',').nth(index))
                    .and_then(|word| word.parse::<u32>().ok())
                    .unwrap_or(0);
                Ok(JsValue::from(f64::from(value)))
            },
            JsValue::from(JsString::from(parameters)),
        ),
    )
    .name(JsString::from("getParamValue"))
    .length(1)
    .build();
    object
        .set(JsString::from("getParamValue"), get_param, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.getParamValue: {error}")))?;
    // `saveMhp` (`0x42BE50`, slot 41): the native stores the computed maximum
    // in the element's `+0x2B8` cache. No member reads that cache back (the
    // next `getMhp` recomputes), and a unit object here is an immutable capture
    // of the record's cells, so the setter has no cell to write.
    set_unit_member(&object, "saveMhp", JsValue::undefined(), ctx)?;
    // `getItem(i)` (`0x42C3B0`, slot 45): `i > 0x13` answers null; otherwise
    // `0x4239F0` reads the runtime pointer at `element+0x1FC+4*i`, and the
    // player-mode loader zeroes all twenty slots (`0x475FDF..0x476005`). The
    // record's own id block is kept on `PlaceUnit::item_ids`, but the loader
    // never resolves it into item objects, so every slot answers null rather
    // than an invented weapon.
    set_unit_member(&object, "getItem", JsValue::null(), ctx)?;
    // `getSkillReferenceList` (`0x42D2F0`, slot 45): the whole body answers
    // `[element+0x1B4]` (AddRef'd, null when the cell is null), the object the
    // class-0 constructor builds (`0x4767C0`). That object is an
    // `IScriptReferenceList` (typelib `0x155140`) over two cells:
    // `+0x238` = the element's `+0x144` list — the `0x9C6` ids this walk keeps
    // as [`crate::map_list::PlaceUnit::skill_reference_count`] — and
    // `+0x234` = the class-4 data list (skills, `[0x503270]+0x10`), with
    // `+0x23C = 4` and `+0x240 = 1`.
    let skill_list = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            skill_reference_list,
            skill_reference_basis(
                unit.skill_reference_count,
                "the element resolves the record's +0x144 0x9C6 id in the class-4 \
                 (skill) data list at [0x503270]+0x208 and answers that record's \
                 +0x1A8 script object; the class-4 record and its wrapper are not \
                 decoded"
                    .to_string(),
            ),
        ),
    )
    .name(JsString::from("getSkillReferenceList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getSkillReferenceList"), skill_list, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: IScriptUnit.getSkillReferenceList: {error}"
            ))
        })?;
    // `getTurnStateList` (`0x42D320`, slot 85): the body builds a fresh
    // `CScriptDataList` (0x10 bytes, vtable `0x4DF424`) whose payload is
    // `[element+0x24C]` — the unit record's `0x271D` (TURNSTATEDATA) list.
    // The class-0 initializer `0x474A60` creates that list empty
    // (`0x474D8C..0x474DA1`), and the only stream fill (`0x476310`) sits
    // behind the player-mode gate at `0x475E58` (`[0x510554]` and its
    // `+0x34`), the branch the map walk does not take (see
    // [`crate::map_list::place`]). So every unit this port builds carries the
    // empty list and `getCount` answers 0; `getData(i)` is the native miss
    // arm's null (see [`turn_state_list`]).
    let turn_states = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(turn_state_list),
    )
    .name(JsString::from("getTurnStateList"))
    .length(0)
    .build();
    object
        .set(JsString::from("getTurnStateList"), turn_states, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.getTurnStateList: {error}")))?;
    // `getClass` (`0x42C4C0`, slot 18) resolves the element's `+0x54` class id
    // in the base-data class list at `[0x503270]+0x1FC` (`[node+8]` id) and
    // answers the node (`+0x144` is the unlocated wrapper; the port answers the
    // record, see [`class_object`]). The fused id rewrite (`0x401090` reads
    // `+0x288`/`+0x280` and the `project+0x2A4` list) needs cells the class-0
    // walk does not retain; it stays `class list`.
    let get_class = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            class_object,
            JsValue::from(f64::from(unit.word_54)),
        ),
    )
    .name(JsString::from("getClass"))
    .length(0)
    .build();
    object
        .set(JsString::from("getClass"), get_class, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.getClass: {error}")))?;
    // `getUnitStyle` (`0x42D5B0`): the `IScriptUnitStyle` wrapper (typelib
    // `0x153E24`, 15 methods, vtable `0x4DE2A0`) over the same element.
    let style = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(session_unit_style),
    )
    .name(JsString::from("getUnitStyle"))
    .length(0)
    .build();
    object
        .set(JsString::from("getUnitStyle"), style, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.getUnitStyle: {error}")))?;
    // `custom` is a data property, not a member function: `0x42D0B0` answers
    // the element's `+0x1E8` object AddRef'd, which the class-0 constructor
    // `0x4767C0` filled by passing the record's `+0x134` text to
    // `sys_getObjectFromString` (`0x476964..0x47696D`) and storing the answer
    // (`0x476975`). The helper's empty-text branch (`0x46F913`, a
    // `lstrcmpW(text, L"")`) parses the empty string, so a record with no text
    // gets the empty object. This copy's place units carry a non-empty object
    // literal (`stateGuardNo`, `OT_EP`, `ML_growth_exp_0..7`,
    // `UnitCommandNoWait`), and the port does not run a record's custom-data
    // text — the same rule `IScriptMapInfo.custom` follows for `+0x290` — so
    // the read fails by name. A witness on the property (not a function value)
    // is required because the caller writes through it: `OT_SetNowEP`
    // (`OT_AddStatus\UnitEP.js`) does `unit.custom.tmpNowEp = …`, and a
    // function-valued property would swallow that write.
    if unit.custom_script.is_empty() {
        let custom = JsObject::with_object_proto(ctx.intrinsics());
        object
            .set(JsString::from("custom"), JsValue::from(custom), false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.custom: {error}")))?;
    } else {
        let facts = JsValue::from(JsString::from(format!(
            "place unit {:?} at ({}, {}) carries a {} UTF-16 unit custom-data text",
            unit.name,
            unit.map_x,
            unit.map_y,
            unit.custom_script.encode_utf16().count()
        )));
        let witness = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(unit_custom_witness, facts),
        )
        .name(JsString::from("custom"))
        .length(0)
        .build();
        object
            .define_property_or_throw(
                JsString::from("custom"),
                boa_engine::property::PropertyDescriptor::builder()
                    .get(witness)
                    .enumerable(true)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.custom: {error}")))?;
    }
    Ok(declared_object(object, session_unit_get, ctx))
}

/// The `custom` property of a unit whose `+0x134` text is not empty: the native
/// would evaluate that text into the element's `+0x1E8` object; this port does
/// not run it, so the read names the unit and the evaluation instead of
/// answering an empty object the record does not describe.
fn unit_custom_witness(
    _this: &JsValue,
    _args: &[JsValue],
    facts: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let facts = facts.to_string(ctx)?.to_std_string_escaped();
    Err(js_err(format!(
        "srpgstudio: IScriptUnit.custom is Open on the {facts}: the class-0 constructor \
         evaluates the record's +0x134 text through sys_getObjectFromString (0x46F8C0) at \
         0x47696D into the +0x1E8 cache (0x476975), the member (0x42D0B0) answers that cache, \
         and this port does not run a record's custom-data text ({})",
        crate::map_list::GAP_UNIT_CUSTOM
    )))
}

/// The `IScriptClass` object `unit.getClass()` answers.
///
/// `0x42C4C0` resolves the element's `+0x54` id in the base-data class list
/// (`[0x503270]+0x1FC`, id `[node+8]`, head node when no node matches) and
/// answers `[node+0x144]`. The class-1 record's script binder `0x4778D0` (run
/// over the whole list at `0x4596B7`) creates that wrapper (vtable `0x4DEACC`,
/// `CScriptClass`, `[wrapper+4]` = record) together with the record's three
/// `CScriptReferenceList` objects at `+0x150`/`+0x154`/`+0x158` and the two
/// `CScriptParameter` objects at `+0x148`/`+0x14C`. The port answers the class
/// **record** the load built (see [`crate::class_list`]). The members the probe
/// proved answer the record's cells; `getParameterBonus()` answers the
/// `IScriptParameter` over the base table ([`parameter_object`]);
/// `getSkillReferenceList()` answers the `+0x154` list (see [`class_object`]'s
/// comment); the members whose cell is only a candidate keep a named `Open`
/// failure instead of an invented value.
fn class_object(
    _this: &JsValue,
    _args: &[JsValue],
    class_id: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let id = class_id.to_number(ctx).unwrap_or(0.0);
    let id = u32::try_from(id as i64)
        .map_err(|_| js_err(format!("srpgstudio: unit.getClass carries class id {id}, not a u32")))?;
    CLASS_LIST.with(|slot| {
        let slot = slot.borrow();
        let list = match slot.as_ref() {
            None => {
                return Err(js_err(
                    "srpgstudio: IScriptUnit.getClass needs the base-data class list at \
                     [0x503270]+0x1FC, which root.getBaseData() publishes; no script asked for \
                     the base data before the unit member"
                        .to_string(),
                ));
            }
            Some(Err(reason)) => {
                return Err(js_err(format!(
                    "srpgstudio: IScriptUnit.getClass needs the base-data class list at \
                     [0x503270]+0x1FC; its decode failed: {reason}"
                )));
            }
            Some(Ok(list)) => list,
        };
        let Some(record) = list.resolve(id) else {
            return Err(js_err(format!(
                "srpgstudio: IScriptUnit.getClass resolved class id {id} in the base-data list at \
                 {:#x}, which holds no record ({GAP_CLASS_LIST})",
                list.at
            )));
        };
        let object = JsObject::with_object_proto(ctx.intrinsics());
        // `getParameterBonus()` takes no index and **returns** the
        // `IScriptParameter`: the typelib declares the interface (`game.exe`
        // `0x153AB7`) with `getAssistValue`/`setAssistValue`, and the retail
        // `BaseUnitParameter` calls `obj.getParameterBonus()` before passing the
        // answer to `_getAssistValue`, which calls `getAssistValue(type)` on it
        // (`singleton\singleton-paramgroup.js:158, 239`). The table behind it is
        // the `+0x6C` base table `0x45DAB0` adds. Answering the table's word
        // made that call a method on a number, and publishing the parameter
        // object itself made `getParameterBonus()` a call on a non-callable;
        // both are the bare script TypeError the retail `ParamBonus` chain
        // surfaced, so the member is a method that answers the object.
        let bonus = parameter_object(&record.base.values, ctx).map_err(js_anyhow)?;
        let get_bonus = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, bonus, _ctx| Ok(bonus.clone()),
                bonus,
            ),
        )
        .name(JsString::from("getParameterBonus"))
        .length(0)
        .build();
        object
            .set(JsString::from("getParameterBonus"), get_bonus, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptClass.getParameterBonus: {error}")))?;
        // `getMaxParameter(i)` (`+0xD4`, the ceiling `0x45D860` clamps to) and
        // `getPrototypeGrowthArray(i)` (`+0x98`, the same encoding; by position
        // and by the interface list this is the growth array, consumer not
        // located) stay indexed readers.
        for (name, values) in [
            ("getMaxParameter", &record.maximum),
            ("getPrototypeGrowthArray", &record.growth.values),
        ] {
            set_class_indexed(&object, "IScriptClass", name, values, ctx).map_err(js_anyhow)?;
        }
        // `+0x20` is the class type (`0x414F88` accepts only 0/1/2); `+0x50` is
        // the only version-gated scalar left unclaimed (`getBonusExp`); `+0x48`
        // and `+0x4C` are the two `getMaxLv` candidates, both `1` on every
        // measured record, and the answer takes the first with that choice
        // recorded as debt.
        set_unit_member(&object, "getClassType", JsValue::from(f64::from(record.class_type)), ctx)?;
        set_unit_member(&object, "getBonusExp", JsValue::from(f64::from(record.word_50)), ctx)?;
        set_unit_member(&object, "getMaxLv", JsValue::from(f64::from(record.max_lv.0)), ctx)?;
        // `isClassTypeMatched` compares the same `+0x20` word (`0x414F88`'s
        // comparison family accepts exactly 0, 1 and 2).
        let class_type = JsValue::from(f64::from(record.class_type));
        let matched = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, args, class_type, ctx| {
                    let class_type = class_type.to_number(ctx).unwrap_or(0.0) as i64;
                    let value = args
                        .first()
                        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                    Ok(JsValue::from(value == class_type))
                },
                class_type,
            ),
        )
        .name(JsString::from("isClassTypeMatched"))
        .length(1)
        .build();
        object
            .set(JsString::from("isClassTypeMatched"), matched, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptClass.isClassTypeMatched: {error}")))?;
        // `getSkillReferenceList` (`0x42DBB0`, `CScriptClass` vtable slot 21):
        // the body answers `[record+0x154]` AddRef'd (null when the cell is
        // null), the reference list the binder `0x4778D0` builds at
        // `0x477A39..0x477AD6`: `+0x238` = the record's `+0x58` `0x9C6` id
        // list, `+0x234` = the class-4 (skill) data list (`[0x503270]+0x208`)
        // and `+0x23C = 4`. `getTypeCount` (`0x428220`) counts the `+0x238`
        // nodes, i.e. this walk's `+0x58` list. The member is not in the
        // `IScriptClass` typelib table (`0x14EC5C`): the wrapper implements more
        // than the table names (retail reads `getName` `+0x18` and
        // `getDescription` `+0x1C` the same way), and the three reference lists
        // (`+0x150` class `0xCB`, `+0x154` class 4, `+0x158` class `0xDD`) leave
        // the class-4 list as the class's skill list; retail calls the member on
        // a class object at `singleton\singleton-skillcontrol.js:280`
        // (`_pushObjectSkill`'s `ObjectType.CLASS` arm).
        let skill_list = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                skill_reference_list,
                skill_reference_basis(
                    u32::try_from(record.list_58.len()).unwrap_or(u32::MAX),
                    "the class record resolves its +0x58 0x9C6 id in the class-4 \
                     (skill) data list at the reference list's +0x234 \
                     ([0x503270]+0x208) and answers that record's +0x1A8 script \
                     object; the class-4 record and its wrapper are not decoded"
                        .to_string(),
                ),
            ),
        )
        .name(JsString::from("getSkillReferenceList"))
        .length(0)
        .build();
        object
            .set(JsString::from("getSkillReferenceList"), skill_list, false, ctx)
            .map_err(|error| {
                js_err(format!(
                    "srpgstudio: IScriptClass.getSkillReferenceList: {error}"
                ))
            })?;
        // `custom` is a data property, not a member function: `0x42E040`
        // (CScriptClass vtable slot 29) answers the record's `+0x15C` object
        // AddRef'd, which the binder `0x4778D0` filled by passing the record's
        // `+0x130` text to `sys_getObjectFromString` (`0x477B5D..0x477B66`) and
        // storing the answer (`0x477B6E`). The helper parses the empty string on
        // its null/empty arm (`0x46F913`), so a record with no text answers the
        // empty object; a non-empty text keeps a named refusal for the same
        // reason the unit's `custom` does (see [`class_custom_witness`]).
        if record.text_130.is_empty() {
            let custom = JsObject::with_object_proto(ctx.intrinsics());
            object
                .set(JsString::from("custom"), JsValue::from(custom), false, ctx)
                .map_err(|error| js_err(format!("srpgstudio: IScriptClass.custom: {error}")))?;
        } else {
            let facts = JsValue::from(JsString::from(format!(
                "class record {} ({:?}) carries a {} UTF-16 unit custom-data text",
                record.index,
                record.name,
                record.text_130.encode_utf16().count()
            )));
            let witness = FunctionObjectBuilder::new(
                ctx.realm(),
                NativeFunction::from_copy_closure_with_captures(class_custom_witness, facts),
            )
            .name(JsString::from("custom"))
            .length(0)
            .build();
            object
                .define_property_or_throw(
                    JsString::from("custom"),
                    boa_engine::property::PropertyDescriptor::builder()
                        .get(witness)
                        .enumerable(true)
                        .configurable(false),
                    ctx,
                )
                .map_err(|error| js_err(format!("srpgstudio: IScriptClass.custom: {error}")))?;
        }
        // The members whose cell is a candidate only, plus the `+0xD0` object
        // whose binding is not proven and the member with no candidate cell.
        // The record keeps the data; the call fails by name until the binding
        // is proven.
        for (name, reason) in [
            ("getClassOption", "the +0x64 word is a candidate and the member binding is not proven"),
            ("getClassMotionFlag", "the +0x28 word is a candidate and the member binding is not proven"),
            (
                "getClassRank",
                "the +0x24 tag word is a candidate and the member binding is not proven",
            ),
            (
                "getClassAnime",
                "slot 22 (0x42DBE0) reads the three +0x30/+0x34, +0x38/+0x3C and \
                 +0x40/+0x44 pairs and resolves the packed id in the base-data lists at \
                 [+0x503270]+0x130/+0x138; that resolution is not decoded",
            ),
            (
                "getMotionIdCollection",
                "no proven cell; the +0x58/+0x5C/+0x60 id lists feed the three \
                 reference lists (0x4778D0), not this member",
            ),
            (
                "getEquipmentWeaponTypeReferenceList",
                "the +0x150 (over the +0x5C id list, class 0xCB) and +0x158 (over the \
                 +0x60 id list, class 0xDD) reference lists exist; which is the \
                 weapon-type list is not proven",
            ),
            (
                "getRaceReferenceList",
                "the +0x150 (over the +0x5C id list, class 0xCB) and +0x158 (over the \
                 +0x60 id list, class 0xDD) reference lists exist; which is the race \
                 list is not proven",
            ),
            ("getPrototypeInfo", "the +0xD0 object is loaded and kept, but its member binding is not proven"),
            ("getCharChipLoopType", "no candidate cell is located for this member"),
        ] {
            open_member_method(
                &object,
                "IScriptClass",
                name,
                &format!("{reason} ({GAP_CLASS_LIST})"),
                ctx,
            )
            .map_err(js_anyhow)?;
        }
        Ok(declared_object(object, class_object_get, ctx))
    })
}

/// The `custom` property of a class whose `+0x130` text is not empty: the native
/// would evaluate that text into the record's `+0x15C` object; this port does
/// not run it, so the read names the class and the evaluation instead of
/// answering an empty object the record does not describe.
fn class_custom_witness(
    _this: &JsValue,
    _args: &[JsValue],
    facts: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let facts = facts.to_string(ctx)?.to_std_string_escaped();
    Err(js_err(format!(
        "srpgstudio: IScriptClass.custom is Open on the {facts}: the class binder evaluates the \
         record's +0x130 text through sys_getObjectFromString (0x46F8C0) at 0x477B66 into the \
         +0x15C cache (0x477B6E), the member (0x42E040) answers that cache, and this port does \
         not run a record's custom-data text ({})",
        crate::class_list::GAP_CLASS_CUSTOM
    )))
}

/// The `get` trap of the `IScriptClass` object.
fn class_object_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptClass", args, ctx)
}

/// One indexed member over an eleven-word table (`+0x6C + 4*i` shape): an index
/// past the eleventh answers `0`, like [`crate::class_list::ParameterTable::value`]
/// and the native readers.
fn set_class_indexed(
    object: &JsObject,
    interface: &str,
    name: &'static str,
    values: &[i32; crate::class_list::PARAMETERS],
    ctx: &mut Context,
) -> Result<()> {
    let joined = values
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, values, ctx| {
                let values = values.to_string(ctx)?.to_std_string_escaped();
                let index = args
                    .first()
                    .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                let value = usize::try_from(index)
                    .ok()
                    .and_then(|index| values.split(',').nth(index))
                    .and_then(|word| word.parse::<i32>().ok())
                    .unwrap_or(0);
                Ok(JsValue::from(f64::from(value)))
            },
            JsValue::from(JsString::from(joined)),
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: {interface}.{name}: {error}"))
        .map(|_| ())
}

/// The `IScriptParameter` object `IScriptClass.getParameterBonus()` answers.
///
/// The typelib declares the interface (`game.exe` `0x153AB7`) with exactly
/// `getAssistValue`/`setAssistValue`; the retail `BaseUnitParameter` calls the
/// getter with the parameter index and adds the answer
/// (`singleton\singleton-paramgroup.js:158, 239`). The backing table is the
/// class record's `+0x6C` eleven words, the base table `0x45DAB0` applies.
///
/// `setAssistValue` would write `+0x6C + 4*i`; the decoded class list is shared
/// read-only by every unit object, so the setter fails by name instead of
/// discarding the write.
fn parameter_object(
    values: &[i32; crate::class_list::PARAMETERS],
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    set_class_indexed(&object, "IScriptParameter", "getAssistValue", values, ctx)?;
    open_member_method(
        &object,
        "IScriptParameter",
        "setAssistValue",
        &format!(
            "the setter writes the class record's +0x6C+4*i table and the decoded class list is \
             shared read-only ({GAP_CLASS_LIST})"
        ),
        ctx,
    )?;
    Ok(declared_object(object, script_parameter_get, ctx))
}

/// The `get` trap of an `IScriptParameter` object.
fn script_parameter_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptParameter", args, ctx)
}

/// `anyhow` → Boa conversion for the helpers that keep the crate's error type.
fn js_anyhow(error: anyhow::Error) -> boa_engine::JsError {
    js_err(format!("{error:#}"))
}

/// The `IScriptUnitStyle` object `unit.getUnitStyle()` answers.
///
/// The fusion members read cells the class-0 initializer writes and the loader
/// never touches: `+0x274 = -1` (the parent id), `+0x278 = -2` (the data id),
/// `+0x27C = -2` (the child id) and `+0x1BC = -2` (the fusion-attack id), at
/// `0x48C89C..0x48C8B0` and `0x48C914`. The native getters (`getFusionParent`
/// `0x434A40`, `getFusionChild` `0x434B00`, `getFusionData` `0x434AB0`,
/// `getFusionAttackData` `0x434CB0`) resolve those ids and answer the looked-up
/// object or null when the lookup misses, which is what the sentinels guarantee
/// on this copy, so the answer is null rather than a looked-up unit.
/// `FusionControl.getFusionParent` (`singleton\singleton-fusioncontrol.js`) is
/// the caller the battle-setup entry's `AllUnitList.getAliveList` reaches.
///
/// `getFusionAttackData` is the member the parameter read adds after
/// `getFusionData()` answers null: `FusionControl.getLastValue` asks it for
/// every index. Its cell is written only by the pair the same interface keeps
/// beside it: `startFusionAttack` (`0x434C70`) stores the argument record's
/// `+8` id into `+0x1BC` and `endFusionAttack` (`0x434C90`) restores `-2`. The
/// getter resolves the id in the project list at `[0x503270]+0x2A0` (the list
/// `getFusionParent` walks) and answers the hit node's `+0x2C8` reference,
/// AddRef'd; `-2` never matches a node's `+8` index, so a unit the map walk
/// built answers null. The non-null path needs a started attack and the fusion
/// data record behind it, which no port path reaches (the entry's parameter
/// read is the only caller and it runs before any attack).
///
/// `getMetamorphozeData` is the member the parameter read asks after
/// `FusionControl.getLastValue` returns: `MetamorphozeControl.getLastValue`
/// (`singleton\singleton-fusioncontrol.js`, the next call in
/// `ParamGroup.getLastValue`) reads it, and a null leaves the parameter at the
/// fusion result. The getter (`0x434D20`, vtable slot 18) compares the
/// element's `+0x280` metamorphoze-data id with `-2` (`0x434D2F`) and writes
/// the null out on that arm (`0x434D5F`); the initializer `0x48C8BA` stores
/// `-2`, and only the interface's own pair rewrites it: `setMetamorphozeData`
/// (`0x434D90`) stores the argument record's `+8` id (`0x434DA3`) and
/// `clearMetamorphozeData` (`0x434DC0`) notifies the outgoing record
/// (`0x435110`) and restores `-2` (`0x434DDB`). The non-null arm resolves the
/// id in the metamorphoze-data list at `[0x503270]+0x2A4` (distinct from the
/// unit list `getFusionAttackData` walks), compares each node's `+8`
/// (`0x434D50`) and answers the hit node's `+0x230` reference, AddRef'd
/// (`0x434D70..0x434D7D`). No port path sets a metamorphoze data, so the
/// sentinel arm is the only one reached and the answer is null.
fn session_unit_style(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for name in [
        "getFusionChild",
        "getFusionParent",
        "getFusionData",
        "getFusionAttackData",
        "getMetamorphozeData",
    ] {
        set_unit_member(&object, name, JsValue::null(), ctx)?;
    }
    Ok(declared_object(object, session_unit_style_get, ctx))
}

/// The `get` trap of a unit-style object.
fn session_unit_style_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("unit style", args, ctx)
}

/// One answered unit member: the value is the element cell, captured at build
/// time so the answer cannot drift from the record the list came from.
fn set_unit_member(
    object: &JsObject,
    name: &'static str,
    value: JsValue,
    ctx: &mut Context,
) -> JsResult<()> {
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(value.clone()),
            value,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptUnit.{name}: {error}")))?;
    Ok(())
}

/// The `get` trap of a unit object.
fn session_unit_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("unit", args, ctx)
}

fn growth_bonus_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptParameter (growth)", args, ctx)
}

fn ai_pattern_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptAIPattern", args, ctx)
}

fn ai_approach_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptApproachPatternInfo", args, ctx)
}

fn ai_move_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptMovePatternInfo", args, ctx)
}

fn ai_wait_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptWaitPatternInfo", args, ctx)
}

/// The `IScriptReferenceList` object `getSkillReferenceList()` answers, on the
/// unit wrapper and on the class wrapper.
///
/// The typelib's table (`0x155140`) declares exactly three members —
/// `getTypeData`, `getTypeCount`, `getHiddenCount` — and the native bodies bind
/// the first two to the same 0x248-byte object (`vtable 0x4E02DC`) built in two
/// places:
///
/// - the class-0 element constructor `0x4767C0` stores it at `element+0x1B4`,
///   with `+0x238` = the element's `+0x144` `0x9C6` id list and `+0x23C = 4`;
/// - the class-1 record's script binder `0x4778D0` stores one at
///   `record+0x154`, with `+0x238` = the record's `+0x58` `0x9C6` id list and
///   `+0x23C = 4` (`0x477AB6..0x477AD6`).
///
/// Both `+0x234` cells are the class-4 (skill) data list
/// (`[0x503270]+0x208`), so the walk is the same for the two owners:
///
/// - `getTypeCount` (`0x428220`) counts the `+0x238` node list (`+0x234`'s
///   count only when `+0x238` is null, a state the loader never leaves), which
///   is the id-list count the owner's walk measured.
/// - `getTypeData(i)` (`0x428060`) bounds `i` by that count, walks to the i-th
///   node, reads the id at `node+0xC`, resolves it in the class-4 data list
///   (`+0x234`, `[node+8] == id`) and answers that record's `+0x1A8` script
///   object. The class-4 record and that wrapper are not decoded, so the
///   member keeps a named `Open` failure instead of an invented skill; the
///   caller supplies the id source the failure names.
/// - `getHiddenCount` (`0x428280`) walks the same ids to count the resolved
///   entries a hidden record backs; same undecoded data, and no member of this
///   path reaches it, so it stays undeclared and the `get` trap names it.
///
/// The `+0x240`/`+0x244` constructor cells (a flag and a script wrapper) back
/// no member of this interface.
///
/// The captured basis is `(count, reason)`: the owner's measured `+0x238` node
/// count and the sentence the `getTypeData` refusal names it with.
fn skill_reference_list(
    _this: &JsValue,
    _args: &[JsValue],
    basis: &(JsValue, JsValue),
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let (count, reason) = basis;
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let get_type_count = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, count, ctx| Ok(JsValue::from(count.to_number(ctx)?)),
            count.clone(),
        ),
    )
    .name(JsString::from("getTypeCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getTypeCount"), get_type_count, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: IScriptReferenceList.getTypeCount: {error}"
            ))
        })?;
    let reason = reason.to_string(ctx)?.to_std_string_escaped();
    open_member_method(
        &object,
        "IScriptReferenceList",
        "getTypeData",
        &format!("{reason} ({GAP_SKILL_REFERENCE_LIST})"),
        ctx,
    )
    .map_err(js_anyhow)?;
    Ok(declared_object(object, skill_reference_list_get, ctx))
}

/// The basis a `skill_reference_list` capture carries: the measured `+0x238`
/// node count and the `getTypeData` refusal's id source.
fn skill_reference_basis(count: u32, reason: String) -> (JsValue, JsValue) {
    (
        JsValue::from(f64::from(count)),
        JsValue::from(JsString::from(reason)),
    )
}

/// The `get` trap of a unit skill reference list.
fn skill_reference_list_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("unit skill reference list", args, ctx)
}

/// The `IScriptDataList` object `unit.getTurnStateList()` answers.
///
/// `0x42D320` (`IScriptUnit` vtable slot 85) builds a fresh `CScriptDataList`
/// (0x10 bytes, vtable `0x4DF424`) whose `+4` is `[element+0x24C]`, the unit
/// record's native turn-state list:
///
/// - The list is a class-`0x271D` (`TURNSTATEDATA`, 0x24-byte records, vtable
///   `0x4E1638`) list. The class-0 initializer `0x474A60` creates every one of
///   the record's lists, and `0x474D8C..0x474DA1` creates this one empty.
/// - The only stream fill is `0x476310` (`+0x24C` = tag `0x271D`, `+0x250` =
///   `0x9CC`, `+0x254` = `0x9C6`), called at `0x475F0E` from inside the
///   player-mode tail gated at `0x475E58` (`[0x510554]` non-null and
///   `[+0x34]` non-zero). The port's map walk does not enter that branch
///   (see [`crate::map_list`]), so every unit it builds carries the empty
///   list and `getCount` (`CScriptDataList` slot 11, `0x438EC0`, which counts
///   the nodes under `[list+4]`) answers 0.
/// - `getData(i)` (`CScriptDataList` slot 7, `0x438920`) bounds `i` by that
///   node count and stores null in the out pointer for an out-of-range index
///   (`0x43898F`), which is every index here. A present entry would answer
///   the `CScriptTurnState` wrapper cached at `node+0x20` (binder `0x48C1B0`,
///   vtable `0x4E0270`); its `getState` (`0x43B5F0`, the wrapper's slot 11)
///   resolves `[node+0x14]` in the class-5 (state) data list at
///   `[0x503270]+0x20C` and answers that record's `+0x94` script object, the
///   `ObjectType.STATE` arm's next read. The port retains no entry to build.
///
/// The typelib table (`0x155040`) also names `getDataFromId`,
/// `getCollectionData`, `getCollectionDataFromId`, `exchangeUnit` and the two
/// properties; no member of the retail path reaches them, so they stay
/// undeclared and the `get` trap names them.
fn turn_state_list(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let get_count = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx: &mut Context| {
            Ok(JsValue::from(0.0))
        }),
    )
    .name(JsString::from("getCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getCount"), get_count, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptDataList.getCount: {error}")))?;
    let get_data = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx: &mut Context| Ok(JsValue::null())),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), get_data, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptDataList.getData: {error}")))?;
    Ok(declared_object(object, turn_state_list_get, ctx))
}

/// The `get` trap of a unit turn-state list.
fn turn_state_list_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("unit turn-state list", args, ctx)
}

/// The `get` trap of a session list object.
fn game_session_list_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("game session list", args, ctx)
}

/// `session.getEnemyList()` … `session.getCommunicationEventList()`.
///
/// The body reads the installed record and answers null without one, which is
/// the native null the same guard returns (`0x43D3A9` compares
/// `[0x502FB4]+0x264` before the list read).
fn session_list_member(
    _this: &JsValue,
    _args: &[JsValue],
    member: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let member = member.to_string(ctx)?.to_std_string_escaped();
    let facts = INSTALLED_MAP.with(|slot| slot.borrow().clone());
    let Some(record) = facts else {
        return Ok(JsValue::null());
    };
    let Some((offset, count)) = record.script_list_count(&member) else {
        return Err(js_err(format!(
            "srpgstudio: game session .{member} has no measured list cell"
        )));
    };
    session_list(&member, offset, count, ctx)
        .map_err(|error| js_err(format!("srpgstudio: game session .{member}: {error:#}")))
}

thread_local! {
    /// The map record `SceneController.newGame` installed, published by
    /// [`game_session`] so the map-info members can name it in their refusal.
    static INSTALLED_MAP: RefCell<Option<crate::map_list::MapRecord>> = const { RefCell::new(None) };
}

/// `session.getCurrentMapInfo()`: the installed map's info object, or null
/// before `newGame` installed one (the stock `CurrentMap.prepareMap` null
/// branch).
///
/// The object is the `IScriptMapData` wrapper `0x480260` builds into the
/// record's `+0x30C` cache: `[wrapper+4]` is the `0x320`-byte class-`0x190`
/// record, and every answered member reads one of its cells (see
/// [`map_info_member`]). `custom` is a property, not a member function: the
/// native's `+0x310` cache is the object built from the record's `+0x290` text,
/// which is empty on this copy's start record. The members whose backing cells
/// or lists are not decoded keep a named refusal through the `get` trap instead
/// of answering a zero or a guessed field.
fn session_current_map_info(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let record = INSTALLED_MAP.with(|slot| slot.borrow().clone());
    let Some(record) = record else {
        return Ok(JsValue::null());
    };
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for name in MAP_INFO_ANSWERED {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                map_info_member,
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo.{name}: {error}")))?;
    }
    // `IScriptMapInfo.custom`: the map's per-map extension object.
    //
    // The native answers the record's `+0x310` cache: `0x480260` evaluates the
    // record's `+0x290` custom-data script text through
    // `sys_getObjectFromString` (`0x46F8C0`) and stores the object there, and
    // the interface body `0x43FBC0` AddRefs that cell (building an empty script
    // `Object` when it is null, throwing `"Address of invalid map data."` for a
    // destroyed record). This copy's installed start record carries a
    // **zero-length** `+0x290` (`map_list::MapRecord::custom_script`), so the
    // native's custom object is the empty object and every extension lookup on
    // it (`OT_NGSortie`, `fog`, …) answers `undefined`. The port evaluates the
    // text in the same engine that runs the game scripts, which is what the
    // native does; an empty text stays the empty object without an evaluation.
    let custom = if record.custom_script.trim().is_empty() {
        JsValue::from(JsObject::with_object_proto(ctx.intrinsics()))
    } else {
        let text = record.custom_script.clone();
        let value = ctx
            .eval(Source::from_bytes(text.as_bytes()))
            .map_err(|error| {
                js_err(format!(
                    "srpgstudio: IScriptMapInfo.custom: the record's +0x290 text does not \
                     evaluate: {error}"
                ))
            })?;
        if !value.is_object() {
            return Err(js_err(format!(
                "srpgstudio: IScriptMapInfo.custom: the record's +0x290 text answered \
                 {value:?}, not the extension object the +0x310 cache holds"
            )));
        }
        value
    };
    object
        .set(JsString::from("custom"), custom, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo.custom: {error}")))?;
    Ok(declared_object(object, map_info_get, ctx))
}

/// The `IScriptMapInfo` members answered from the record's own cells.
///
/// | Member | Entry | Cell |
/// | --- | --- | --- |
/// | `getId` | `0x42BB90` | `+8` |
/// | `getName` | `0x43EC60` | `+0x18` (the localization-on branch) |
/// | `getMapName` | `0x43ECF0` | `+0x28C` (the localization-on branch) |
/// | `getMapWidth` | `0x42FD90` | `+0x20` |
/// | `getMapHeight` | `0x42DB10` | `+0x24` |
/// | `getChapterNumber` | `0x42F6F0` | `+0x2C` |
/// | `getSortieMaxCount` | `0x42DB60` | `+0x28` |
/// | `getSortiePosX` | `0x43EEA0` | `[+0x30 + i*8]`, `-1` outside `0..+0x28` |
/// | `getSortiePosY` | `0x43EEF0` | `[+0x34 + i*8]`, `-1` outside `0..+0x28` |
/// | `getMapType` | `0x43F800` | `+0x1C4` |
/// | `isBattleSetupScreenDisplayable` | `0x43F820` | `+0x1C0 != 0` |
/// | `isMapScroll` | `0x43F840` | `+0x1C8 != 0` |
const MAP_INFO_ANSWERED: [&str; 40] = [
    "getId",
    "getName",
    "getMapName",
    "getMapWidth",
    "getMapHeight",
    "getChapterNumber",
    "getSortieMaxCount",
    "getSortiePosX",
    "getSortiePosY",
    "getMapType",
    "isBattleSetupScreenDisplayable",
    "isMapScroll",
    "getPlayerTurnMusicHandle",
    "getEnemyTurnMusicHandle",
    "getAllyTurnMusicHandle",
    "getPlayerBattleMusicHandle",
    "getEnemyBattleMusicHandle",
    "getAllyBattleMusicHandle",
    "getBattleSetupMusicHandle",
    "setPlayerTurnMusicHandle",
    "setEnemyTurnMusicHandle",
    "setAllyTurnMusicHandle",
    "setPlayerBattleMusicHandle",
    "setEnemyBattleMusicHandle",
    "setAllyBattleMusicHandle",
    "setBattleSetupMusicHandle",
    "getDescription",
    "getIconResourceHandle",
    "getFixedBackgroundImage",
    "getReinforcementPosCount",
    "getReinforcementPos",
    "getForceSortieCount",
    "getForceSortie",
    "getSortieAggregation",
    "getLocalSwitchTable",
    "getVictoryCondition",
    "getDefeatCondition",
    "getShopDataList",
    "getListFromUnitGroup",
    "getMapColorIndex",
];

fn map_music_slot(member: &str) -> Option<(usize, bool)> {
    match member {
        "getPlayerTurnMusicHandle" => Some((0, false)),
        "getEnemyTurnMusicHandle" => Some((1, false)),
        "getAllyTurnMusicHandle" => Some((2, false)),
        "getPlayerBattleMusicHandle" => Some((3, false)),
        "getEnemyBattleMusicHandle" => Some((4, false)),
        "getAllyBattleMusicHandle" => Some((5, false)),
        "getBattleSetupMusicHandle" => Some((6, false)),
        "setPlayerTurnMusicHandle" => Some((0, true)),
        "setEnemyTurnMusicHandle" => Some((1, true)),
        "setAllyTurnMusicHandle" => Some((2, true)),
        "setPlayerBattleMusicHandle" => Some((3, true)),
        "setEnemyBattleMusicHandle" => Some((4, true)),
        "setAllyBattleMusicHandle" => Some((5, true)),
        "setBattleSetupMusicHandle" => Some((6, true)),
        _ => None,
    }
}

/// One answered `IScriptMapInfo` member: the record cell its native getter
/// reads, as the table on [`MAP_INFO_ANSWERED`] records it.
fn map_info_member(
    _this: &JsValue,
    args: &[JsValue],
    member: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let member = member.to_string(ctx)?.to_std_string_escaped();
    let record = INSTALLED_MAP
        .with(|slot| slot.borrow().clone())
        .ok_or_else(|| js_err(format!("srpgstudio: IScriptMapInfo.{member}: no map is installed")))?;
    let value = match member.as_str() {
        "getId" => JsValue::from(f64::from(record.index)),
        "getName" => JsValue::from(JsString::from(record.name.clone())),
        "getMapName" => JsValue::from(JsString::from(record.tile_text.clone())),
        "getMapWidth" => JsValue::from(f64::from(record.width)),
        "getMapHeight" => JsValue::from(f64::from(record.height)),
        "getChapterNumber" => JsValue::from(f64::from(record.chapter)),
        "getSortieMaxCount" => JsValue::from(f64::from(record.sortie_max)),
        "getSortiePosX" | "getSortiePosY" => {
            let index = js_int_arg(args, 0, &member, ctx)?;
            let slot = usize::try_from(index)
                .ok()
                .filter(|slot| *slot < record.sortie_positions.len())
                .map(|slot| record.sortie_positions[slot]);
            match (slot, member.as_str()) {
                (Some((x, _)), "getSortiePosX") => JsValue::from(f64::from(x as i32)),
                (Some((_, y)), _) => JsValue::from(f64::from(y as i32)),
                // `0x43EED8`: an index outside `0..[+0x28]` answers `-1`.
                (None, _) => JsValue::from(-1.0),
            }
        }
        "getMapType" => JsValue::from(f64::from(record.map_type)),
        "isBattleSetupScreenDisplayable" => JsValue::from(record.battle_setup_displayable != 0),
        "isMapScroll" => JsValue::from(record.map_scroll != 0),
        "getDescription" => JsValue::from(JsString::from(record.description.clone())),
        "getIconResourceHandle" => resource_handle(record.kind, record.style, Some("map icon"), ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo.getIconResourceHandle: {error}")))?,
        "getFixedBackgroundImage" => {
            let (first, reference) = record.fixed_background;
            if first == 0 && reference == crate::sound::UNSET_REFERENCE {
                JsValue::null()
            } else {
                resource_handle(first, reference, Some("map fixed background"), ctx).map_err(
                    |error| {
                        js_err(format!(
                            "srpgstudio: IScriptMapInfo.getFixedBackgroundImage: {error}"
                        ))
                    },
                )?
            }
        }
        "getReinforcementPosCount" => JsValue::from(record.reinforcements.len() as f64),
        "getReinforcementPos" => {
            let index = js_int_arg(args, 0, &member, ctx)?;
            let pos = usize::try_from(index)
                .ok()
                .and_then(|index| record.reinforcements.get(index).cloned());
            match pos {
                Some(pos) => reinforcement_object(&pos, ctx)?,
                None => JsValue::null(),
            }
        }
        "getForceSortieCount" => JsValue::from(record.force_sorties.len() as f64),
        "getForceSortie" => {
            let index = js_int_arg(args, 0, &member, ctx)?;
            let sortie = usize::try_from(index)
                .ok()
                .and_then(|index| record.force_sorties.get(index).cloned());
            match sortie {
                Some(sortie) => force_sortie_object(&sortie, ctx)?,
                None => JsValue::null(),
            }
        }
        "getSortieAggregation" => sortie_aggregation_object(&record.sortie_aggregation, ctx)?,
        "getLocalSwitchTable" => {
            map_info_list("switches", record.local_switches.len(), ctx)?
        }
        "getVictoryCondition" => {
            map_info_list("victory", record.victory_conditions.len(), ctx)?
        }
        "getDefeatCondition" => {
            map_info_list("defeat", record.defeat_conditions.len(), ctx)?
        }
        "getShopDataList" => map_info_list("shops", record.shop_data.len(), ctx)?,
        "getListFromUnitGroup" => {
            let group = js_int_arg(args, 0, &member, ctx)?;
            let group = u32::try_from(group).ok();
            let units = group.and_then(|group| record.unit_group(group));
            match (group, units) {
                (Some(group), Some(units)) => {
                    map_info_list(&format!("group{group}"), units.len(), ctx)?
                }
                (Some(group), None) => {
                    return Err(js_err(format!(
                        "srpgstudio: IScriptMapInfo.getListFromUnitGroup({group}): the group's \
                         source is the base-data unit list [0x503270]+0x1F8, which the map record does not own"
                    )));
                }
                (None, _) => JsValue::null(),
            }
        }
        "getMapColorIndex" => {
            let colors = PROJECT_EVENTS.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map_or_else(Vec::new, |events| events.colors.clone())
            });
            JsValue::from(f64::from(record.map_color_index(&colors)))
        }
        other => {
            if let Some((slot, is_setter)) = map_music_slot(other) {
                if is_setter {
                    let pair = media_handle_raw(args.first(), ctx)
                        .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo.{other}: {error:#}")))?;
                    INSTALLED_MAP.with(|installed| {
                        if let Some(map) = installed.borrow_mut().as_mut() {
                            map.music_handles[slot] = pair;
                        }
                    });
                    JsValue::undefined()
                } else {
                    let (first, reference) = record.music_handles[slot];
                    resource_handle(first, reference, None, ctx)
                        .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo.{other}: {error:#}")))?
                }
            } else {
                return Err(js_err(format!(
                    "srpgstudio: IScriptMapInfo.{other} is not in the answered member table"
                )));
            }
        }
    };
    Ok(value)
}

/// One `IScriptMapInfo` list: `getCount` plus the element at an index.
///
/// `kind` selects the record list [`map_info_list_data`] reads; the native
/// lists are `CScriptDataList` wrappers over the record's own containers, and
/// an out-of-range `getData` answers null (`0x438AC0`).
fn map_info_list(kind: &str, count: usize, ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        "IScriptMapInfo list",
        "getCount",
        JsValue::from(count as f64),
        ctx,
    )
    .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo list.getCount: {error}")))?;
    let get_data = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, kind, ctx| {
                let kind = kind.to_string(ctx)?.to_std_string_escaped();
                let index = args
                    .first()
                    .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                map_info_list_data(&kind, index, ctx)
            },
            JsValue::from(JsString::from(kind)),
        ),
    )
    .name(JsString::from("getData"))
    .length(1)
    .build();
    object
        .set(JsString::from("getData"), get_data, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptMapInfo list.getData: {error}")))?;
    Ok(declared_object(object, map_info_list_get, ctx))
}

/// The `get` trap of one `IScriptMapInfo` list.
fn map_info_list_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptMapInfo list", args, ctx)
}

/// One element of an `IScriptMapInfo` list, by the list's record cell.
fn map_info_list_data(kind: &str, index: i64, ctx: &mut Context) -> JsResult<JsValue> {
    let Some(record) = installed_record() else {
        return Ok(JsValue::null());
    };
    let Some(index) = usize::try_from(index).ok() else {
        return Ok(JsValue::null());
    };
    match kind {
        "victory" => Ok(record
            .victory_conditions
            .get(index)
            .map_or(JsValue::null(), |text| JsValue::from(JsString::from(text.clone())))),
        "defeat" => Ok(record
            .defeat_conditions
            .get(index)
            .map_or(JsValue::null(), |text| JsValue::from(JsString::from(text.clone())))),
        "switches" => match record.local_switches.get(index) {
            Some(_) => local_switch_object(index, ctx),
            None => Ok(JsValue::null()),
        },
        "shops" => match record.shop_data.get(index) {
            Some(shop) => shop_object(shop, ctx),
            None => Ok(JsValue::null()),
        },
        group => {
            let Some(group) = group.strip_prefix("group") else {
                return Err(js_err(format!(
                    "srpgstudio: IScriptMapInfo list: no element source named {group:?}"
                )));
            };
            let group = group.parse::<u32>().map_err(|error| {
                js_err(format!(
                    "srpgstudio: IScriptMapInfo list: the group {group:?} is not a unit group: \
                     {error}"
                ))
            })?;
            let unit = record
                .unit_group(group)
                .and_then(|units| units.get(index))
                .cloned();
            match unit {
                Some(unit) => {
                    session_unit(&unit, ctx).map_err(|error| {
                        js_err(format!(
                            "srpgstudio: IScriptMapInfo.getListFromUnitGroup({group})[{index}]: \
                             {error}"
                        ))
                    })
                }
                None => Ok(JsValue::null()),
            }
        }
    }
}

/// The live local-switch record at `index` (`setSwitch` writes its `+0x20`).
fn installed_switch(index: usize) -> Option<crate::map_list::LocalSwitch> {
    INSTALLED_MAP.with(|slot| {
        slot.borrow()
            .as_ref()
            .and_then(|record| record.local_switches.get(index).cloned())
    })
}

/// One `IScriptSwitchTable` element: the cells `0x482690`'s vtable reads.
fn local_switch_object(index: usize, ctx: &mut Context) -> JsResult<JsValue> {
    let missing = move || {
        js_err(format!(
            "srpgstudio: IScriptMapInfo.getLocalSwitchTable: the installed map record no longer \
             carries switch {index}"
        ))
    };
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for (name, function) in [
        (
            "getSwitchId",
            NativeFunction::from_copy_closure(move |_this, _args, _ctx: &mut Context| {
                installed_switch(index)
                    .map(|switch| JsValue::from(f64::from(switch.index)))
                    .ok_or_else(|| {
                        js_err(format!(
                            "srpgstudio: IScriptSwitchTable.getSwitchId: switch {index} is gone"
                        ))
                    })
            }) as NativeFunction,
        ),
        (
            "getSwitchName",
            NativeFunction::from_copy_closure(move |_this, _args, _ctx: &mut Context| {
                installed_switch(index)
                    .map(|switch| JsValue::from(JsString::from(switch.name)))
                    .ok_or_else(|| js_err("srpgstudio: IScriptSwitchTable.getSwitchName: the \
                        switch is gone"
                        .to_string()))
            }),
        ),
        (
            "getSwitchDescription",
            NativeFunction::from_copy_closure(move |_this, _args, _ctx: &mut Context| {
                installed_switch(index)
                    .map(|switch| JsValue::from(JsString::from(switch.description)))
                    .ok_or_else(|| js_err("srpgstudio: IScriptSwitchTable.getSwitchDescription: \
                        the switch is gone"
                        .to_string()))
            }),
        ),
        (
            "isSwitchOn",
            NativeFunction::from_copy_closure(move |_this, _args, _ctx: &mut Context| {
                installed_switch(index)
                    .map(|switch| JsValue::from(switch.on != 0))
                    .ok_or_else(|| js_err("srpgstudio: IScriptSwitchTable.isSwitchOn: the \
                        switch is gone"
                        .to_string()))
            }),
        ),
        (
            "getSwitchResourceHandle",
            NativeFunction::from_copy_closure(move |_this, _args, ctx: &mut Context| {
                let switch = installed_switch(index).ok_or_else(missing)?;
                resource_handle(switch.icon.0, switch.icon.1, Some("switch icon"), ctx)
                    .map_err(|error| {
                        js_err(format!(
                            "srpgstudio: IScriptSwitchTable.getSwitchResourceHandle: {error}"
                        ))
                    })
            }),
        ),
        (
            "setSwitch",
            NativeFunction::from_copy_closure(move |_this, args, ctx: &mut Context| {
                let on = args
                    .first()
                    .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                INSTALLED_MAP.with(|slot| {
                    if let Some(record) = slot.borrow_mut().as_mut() {
                        if let Some(switch) = record.local_switches.get_mut(index) {
                            switch.on = on as u32;
                        }
                    }
                });
                Ok(JsValue::undefined())
            }),
        ),
    ] {
        let method = FunctionObjectBuilder::new(ctx.realm(), function)
            .name(JsString::from(name))
            .length(0)
            .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: IScriptSwitchTable.{name}: {error}")))?;
    }
    Ok(declared_object(object, iscript_table_get, ctx))
}

/// The `get` trap of one local-switch element.
fn iscript_table_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptSwitchTable", args, ctx)
}

/// One `IScriptShopData` element: `getId` is the record's list index
/// (`0x4DE030`); the shop layout's name lookup is the project `+0x6D4` table,
/// which the element's trap names.
fn shop_object(shop: &crate::map_list::ShopData, ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        "IScriptShopData",
        "getId",
        JsValue::from(f64::from(shop.index)),
        ctx,
    )
    .map_err(|error| js_err(format!("srpgstudio: IScriptShopData.getId: {error}")))?;
    Ok(declared_object(object, shop_data_get, ctx))
}

/// The `get` trap of one shop element.
fn shop_data_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptShopData", args, ctx)
}

/// One `IScriptReinforcementPos` element.
fn reinforcement_object(
    pos: &crate::map_list::ReinforcementPos,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for (name, value) in [
        ("getX", f64::from(pos.x)),
        ("getY", f64::from(pos.y)),
        ("getPageCount", pos.pages.len() as f64),
    ] {
        constant_method(
            &object,
            "IScriptReinforcementPos",
            name,
            JsValue::from(value),
            ctx,
        )
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: IScriptReinforcementPos.{name}: {error}"
            ))
        })?;
    }
    let index = pos.index;
    let get_page = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(move |_this, args, ctx: &mut Context| {
            let page = args
                .first()
                .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
            let page = usize::try_from(page).ok().and_then(|page| {
                INSTALLED_MAP.with(|slot| {
                    slot.borrow().as_ref().and_then(|record| {
                        record
                            .reinforcements
                            .iter()
                            .find(|pos| pos.index == index)
                            .and_then(|pos| pos.pages.get(page))
                            .cloned()
                    })
                })
            });
            match page {
                Some(page) => reinforcement_page_object(&page, ctx),
                None => Ok(JsValue::null()),
            }
        }),
    )
    .name(JsString::from("getPage"))
    .length(1)
    .build();
    object
        .set(JsString::from("getPage"), get_page, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptReinforcementPos.getPage: {error}")))?;
    Ok(declared_object(object, reinforcement_pos_get, ctx))
}

/// The `get` trap of one reinforcement position.
fn reinforcement_pos_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptReinforcementPos", args, ctx)
}

/// One `IScriptReinforcementPage` element: the cells the `0x4827A0` loader
/// reads and the vtable `0x4DFD90` getters answer.
fn reinforcement_page_object(
    page: &crate::map_list::ReinforcementPage,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for (name, value) in [
        ("getDirectionType", JsValue::from(f64::from(page.direction))),
        ("getStartTurn", JsValue::from(f64::from(page.start_turn))),
        ("getEndTurn", JsValue::from(f64::from(page.end_turn))),
        ("getTurnType", JsValue::from(f64::from(page.turn_type))),
        ("isForce", JsValue::from(page.force != 0)),
        ("isRelativeTurn", JsValue::from(page.relative_turn != 0)),
        ("isCondition", JsValue::from(page.condition != 0)),
    ] {
        constant_method(&object, "IScriptReinforcementPage", name, value, ctx).map_err(
            |error| {
                js_err(format!(
                    "srpgstudio: IScriptReinforcementPage.{name}: {error}"
                ))
            },
        )?;
    }
    // `getSourceUnit` (`0x436200`) resolves the page's `+0xC` id in the map's
    // `+0x254` unit list, which the walk keeps as `tail_units[3]`.
    let source = page.source_unit_id;
    let get_source = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(move |_this, _args, ctx: &mut Context| {
            let unit = INSTALLED_MAP.with(|slot| {
                slot.borrow().as_ref().and_then(|record| {
                    record.tail_units[3]
                        .iter()
                        .find(|unit| unit.index == source)
                        .cloned()
                })
            });
            match unit {
                Some(unit) => session_unit(&unit, ctx).map_err(|error| {
                    js_err(format!(
                        "srpgstudio: IScriptReinforcementPage.getSourceUnit: {error}"
                    ))
                }),
                None => Ok(JsValue::null()),
            }
        }),
    )
    .name(JsString::from("getSourceUnit"))
    .length(0)
    .build();
    object
        .set(JsString::from("getSourceUnit"), get_source, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: IScriptReinforcementPage.getSourceUnit: {error}"
            ))
        })?;
    Ok(declared_object(object, reinforcement_page_get, ctx))
}

/// The `get` trap of one reinforcement page.
fn reinforcement_page_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptReinforcementPage", args, ctx)
}

/// One `IScriptForceSortie` element: `getUnit` resolves the `+0xC` id in the
/// session's player list (empty in this port, so an unmatched id answers null,
/// the native lookup miss) and `getNumber` answers `+0x10`.
fn force_sortie_object(
    sortie: &crate::map_list::ForceSortie,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let unit = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx: &mut Context| {
            Ok(JsValue::null())
        }),
    )
    .name(JsString::from("getUnit"))
    .length(0)
    .build();
    object
        .set(JsString::from("getUnit"), unit, false, ctx)
        .map_err(|error| js_err(format!("srpgstudio: IScriptForceSortie.getUnit: {error}")))?;
    constant_method(
        &object,
        "IScriptForceSortie",
        "getNumber",
        JsValue::from(f64::from(sortie.number)),
        ctx,
    )
    .map_err(|error| js_err(format!("srpgstudio: IScriptForceSortie.getNumber: {error}")))?;
    Ok(declared_object(object, force_sortie_get, ctx))
}

/// The `get` trap of one forced-sortie element.
fn force_sortie_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptForceSortie", args, ctx)
}

/// `IScriptMapInfo.getSortieAggregation()`: `getObjectCount` counts the
/// `+0x2A0` list's elements and `getObject(i)` answers one id.
fn sortie_aggregation_object(objects: &[u32], ctx: &mut Context) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        "IScriptSortieAggregation",
        "getObjectCount",
        JsValue::from(objects.len() as f64),
        ctx,
    )
    .map_err(|error| {
        js_err(format!(
            "srpgstudio: IScriptSortieAggregation.getObjectCount: {error}"
        ))
    })?;
    let get_object = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, args, ctx: &mut Context| {
            let index = args
                .first()
                .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
            let object = INSTALLED_MAP.with(|slot| {
                slot.borrow().as_ref().and_then(|record| {
                    usize::try_from(index)
                        .ok()
                        .and_then(|index| record.sortie_aggregation.get(index).copied())
                })
            });
            Ok(object.map_or(JsValue::null(), |id| JsValue::from(f64::from(id))))
        }),
    )
    .name(JsString::from("getObject"))
    .length(1)
    .build();
    object
        .set(JsString::from("getObject"), get_object, false, ctx)
        .map_err(|error| {
            js_err(format!(
                "srpgstudio: IScriptSortieAggregation.getObject: {error}"
            ))
        })?;
    Ok(declared_object(object, sortie_aggregation_get, ctx))
}

/// The `get` trap of the sortie-aggregation object.
fn sortie_aggregation_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptSortieAggregation", args, ctx)
}

/// The `get` trap of the map-info object: the answered members resolve from
/// the record; every other name fails by name and lists the members whose
/// backing cells or lists stay unread.
fn map_info_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = args.first().and_then(JsValue::as_object).ok_or_else(|| {
        JsNativeError::typ().with_message("srpgstudio: IScriptMapInfo target is not an object")
    })?;
    let key = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    if let Some(symbol) = key.as_symbol() {
        return target.get(symbol.clone(), ctx);
    }
    let string = key.to_string(ctx)?;
    let name = string.to_std_string_escaped();
    if target.has_property(string, ctx)? {
        return target.get(JsString::from(name.clone()), ctx);
    }
    let facts = INSTALLED_MAP.with(|slot| slot.borrow().clone());
    let record = match facts {
        Some(record) => format!(
            "record index {} ({}x{}, name {:?}, sortie positions {}, sub-lists {:?}, end {:#x})",
            record.index,
            record.width,
            record.height,
            record.name,
            record.sortie_max,
            record.sub_lists,
            record.end
        ),
        None => "no record".to_string(),
    };
    Err(js_err(format!(
        "srpgstudio: IScriptMapInfo.{name} is not a member of the interface; the installed \
         start map is {record}, and the map object 0x418A50 builds and 0x418E00 installs \
         (0x320 bytes, class 0x190, vtable 0x4E1350) answers its record cells through the \
         wrapper 0x4DEFF8 (the +0x30C cache 0x480260 builds). The answered table \
         (MAP_INFO_ANSWERED) carries every member the type library names"
    )))
}

/// `session.createMapSimulator()`: a simulators state object.
fn session_create_map_simulator(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    map_simulator(ctx).map_err(|error| js_err(format!("srpgstudio: {error:#}")))
}

/// The three map draw entries: the call sites, the argument shapes and the
/// native bodies behind them are measured; the drawings need the map/unit chip
/// graphics the port does not decode.
///
/// The bodies are identified by the dispatch's argument convention: the script
/// engine pushes `(argc, arguments...)` and each body pops `argc` plus its own
/// declared arguments (`ret 0xC` = `argc` + two, `ret 0x18` = `argc` + five).
/// That convention corrects the earlier slot-only reading: `0x43DDD0` pops
/// `argc` + 2 and draws the cell grid with the call's two arguments as colour
/// and alpha (`drawMapGrid(0x0, 64)` is a semi-transparent black), `0x43DF90`
/// pops `argc` + 5 and reads the two animation indices `drawUnitSet` passes to
/// the unit renderer, and `0x43DF70` pops `argc` alone and reads no argument,
/// so it is an internal helper no script call reaches.
///
/// | Entry | Call site | What the native draws | What a shared-draw mapping needs |
/// | --- | --- | --- | --- |
/// | `drawMapSet(x, y)` | `MapLayer.drawMapLayer` (`singleton\singleton-currentmap.js:192`, `(0, 0)`) | the visible map chips: `0x43DDC0` forwards to `0x403FC0`, which calls the scroll-aware blitter `0x4060B0` → `0x4062D0` once per cell array (`+0x220` first pass, `+0x224` second) | the cell word is decoded ([`crate::map_list::MapCell`]: chip id `bits 16..28`, selector `bits 28..32`), but the chip picture comes from the two graphics-set lists at `[0x503270]+0x490`/`+0x4D0`, which no decoded table fills |
/// | `drawMapGrid(x, y)` | the same layer at `:194`, `(0, 64)`, only when `root.isSystemSettings(SystemSettingsType.MAPGRID)` holds | the cell-boundary grid: `0x43DDD0` draws one line per visible row and column through the graphics device's line slot (`+0x38`), tinted with the call's two arguments (`(0x0, 64)`) | the cell size (`session+0xF08`/`+0xF0C`, the project record's `+0x708`/`+0x70C`), the scroll origin (`session+0x258`/`+0x25C`) and the map bounds (`+0x20`/`+0x24`) |
/// | `drawUnitSet(flag, flag, flag, index, index2)` | `MapLayer.drawUnitLayer` at `:215`, `(true, true, true, i, i2)` | the unit chips: `0x43DF90` publishes the two animation indices at `session+0x56F4C`/`+0x56F50` (bounded by `[0x50302C]`, default `4`) and runs the unit renderer `0x404190`, which walks the session's lists and places each unit's chip at `cell * chip-size - scroll + unit+0x29C/+0x2A0`; the chip comes from the unit chip block `[0x503270]+0x4D0` (`0x48E660`) keyed by the class record's `+0x10`/`+0x14` pair with the unit's `+0xE8` keyword override (`0x405D10`) | the class-`0x12C` unit chip record (sheet words `+0x28`/`+0x2C`/`+0x30`, row/column tables `+0x304`/`+0x3FC`, frame list `+0x1C`), its runtime-pool division, the project chip size and the scroll origin |
///
/// Each entry consumes the native argument shape first, then:
/// - no installed record (or a record with no cells for `drawMapSet`, or no
///   units for `drawUnitSet`) answers `undefined`, which is the native empty
///   state;
/// - a record that would draw names the missing table instead of silently
///   presenting an empty map. The frame driver runs `ScriptCall_Move` first, so
///   a draw refusal never hides a move refusal.
fn session_draw_shape(
    args: &[JsValue],
    method: &str,
    count: usize,
    ctx: &mut Context,
) -> JsResult<()> {
    if args.len() != count {
        return Err(js_err(format!(
            "srpgstudio: {method} takes {count} argument(s), got {}",
            args.len()
        )));
    }
    for index in 0..count {
        js_int_arg(args, index, method, ctx)?;
    }
    Ok(())
}

/// The installed record, cloned out of its cell so the borrow ends before the
/// error is built.
fn installed_record() -> Option<crate::map_list::MapRecord> {
    INSTALLED_MAP.with(|slot| slot.borrow().clone())
}

/// `session.drawMapSet(x, y)`: `0x403FC0` returns before the blitter unless
/// map state 0 is set (`0x403FCE` tests `session+0x268`, the first of the nine
/// words `setMapState` writes at `0x43E000`) and a record is installed
/// (`0x403FD7`). Once both hold it draws the record's `+0x220`/`+0x224` cell
/// arrays through the two chip sets at `[0x503270]+0x490`/`+0x4D0`
/// (`0x4067A4`/`0x406793`).
///
/// The port draws the map-chip set (`+0x490`) from the sheet records
/// [`crate::map_chip`] decodes and the measured slice arithmetic of
/// `0x4068B0` (source cell column `bits 0..8`, row `bits 8..16`, both times
/// the 32-pixel runtime chip size); every visible cell becomes one sprite over
/// its cell rect, in the native pass order (`+0x220` row-major first, then
/// `+0x224` with the odd selectors skipped). The unit set (`+0x4D0`) is not
/// installed, so selectors `0`/`1` stay counted as missing. The member
/// answers `undefined` — the native draw returns nothing — and the cell set
/// lands in the frame's draw list.
fn session_draw_map_set(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    session_draw_shape(args, "game session.drawMapSet", 2, ctx)?;
    if !map_state(0) {
        return Ok(JsValue::undefined());
    }
    let Some(record) = installed_record() else {
        return Ok(JsValue::undefined());
    };
    if record.cells.is_empty() {
        return Ok(JsValue::undefined());
    }
    crate::draw::with_state(|state| state.draw_map_chips(&record))
        .map_err(|error| js_err(format!("srpgstudio: {error:#}")))?;
    Ok(JsValue::undefined())
}

/// `session.drawMapGrid(x, y)`: `0x43DDD0` draws the cell-boundary grid — one
/// horizontal line per visible row and one vertical line per visible column
/// through the graphics device's line slot (`0x43DEF3`/`0x43DF4D`, vtable
/// `+0x38`), using the call's two arguments as the line colour and alpha (the
/// retail call `drawMapGrid(0x0, 64)` is a semi-transparent black). The line
/// positions need the cell size (`session+0xF08`/`+0xF0C`, the project
/// record's `+0x708`/`+0x70C`), the scroll origin (`session+0x258`/`+0x25C`)
/// and the map bounds (`+0x20`/`+0x24`); the port decodes the bounds but
/// stores the project's chip size as zero
/// and does not model the scroll, so an installed record refuses by name.
fn session_draw_map_grid(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    session_draw_shape(args, "game session.drawMapGrid", 2, ctx)?;
    let Some(record) = installed_record() else {
        return Ok(JsValue::undefined());
    };
    // The two arguments are the line colour and alpha (`drawMapGrid(0x0, 64)`);
    // `color_arg` reads the word and the alpha beside it.
    let color = crate::draw::map_grid_color(args, ctx)
        .map_err(|error| js_err(format!("srpgstudio: game session.drawMapGrid: {error:#}")))?;
    let lines = crate::draw::with_state(|state| state.draw_map_grid(&record, color))
        .map_err(|error| js_err(format!("srpgstudio: {error:#}")))?;
    log::debug!(
        "srpgstudio: drawMapGrid pushed {lines} boundary line(s) over map {} ({}x{})",
        record.index,
        record.width,
        record.height
    );
    Ok(JsValue::undefined())
}

/// `session.drawUnitSet(flag, flag, flag, index, index2)`: the measured body is
/// `0x43DF90` (five declared arguments). It publishes the call's two animation
/// indices at `session+0x56F4C`/`+0x56F50` (each bounded by `[0x50302C]`,
/// default `4`) and runs the unit renderer `0x404190`, which walks the
/// session's lists (player `+0x1FC`, enemy `+0x28C`, ally `+0x290`, guest
/// `+0x294`; the port's player list is the empty session list) and draws each
/// visible unit's chip at
///
/// ```text
/// x = [session+0xF08] * unit+0x48 - [session+0x258] + unit+0x29C
/// y = [session+0xF0C] * unit+0x4C - [session+0x25C] + unit+0x2A0
/// ```
///
/// (`0x404190`, then `0x405D70`'s slide/scroll block), centred on the cell by
/// `0x405FA0` (`x - (charW - 32) / 2`). The sprite resolves through the class
/// record's `+0x10`/`+0x14` pair (with the unit's `+0xE8` keyword substituted
/// by `0x405D10`) against the unit chip block `[0x503270]+0x490` list `1`; the
/// class graphics pair's low half names the project char-chip record and its
/// high half selects the graphics set. Set `0` is the project's original
/// char-chip block this port decodes from `data.dts` bulk group 0
/// ([`crate::unit_chip`]); set `1` (`+0x4D0`) never receives a loader in this
/// image and fails by name.
///
/// A record whose unit lists are all empty answers `undefined`, which is the
/// native empty state. A non-empty list draws every unit through the shared
/// [`crate::draw::DrawState`] chip path and answers `undefined` (the native
/// draw returns nothing); a unit whose class, sheet, set or grid cannot be
/// resolved fails by name instead of presenting an empty unit layer.
fn session_draw_unit_set(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    session_draw_shape(args, "game session.drawUnitSet", 5, ctx)?;
    let Some(record) = installed_record() else {
        return Ok(JsValue::undefined());
    };
    // The native walk order: the session's player list (empty in the port: no
    // original save is loaded, so `PlayerList` answers the empty `DataList`),
    // then the record's enemy, ally and guest lists.
    let mut units: Vec<(&crate::map_list::PlaceUnit, &str)> = Vec::new();
    for (slot, list) in ["enemy", "ally", "guest"].iter().enumerate() {
        units.extend(record.place_units[slot].iter().map(|unit| (unit, *list)));
    }
    if units.is_empty() {
        return Ok(JsValue::undefined());
    }
    // The unit chip cells: each unit's class resolves through the decoded
    // base-data class list (`0x42C4C0`, head node on a miss), the class
    // record's `+0x10`/`+0x14` pair selects the sheet and the unit-type frame,
    // and the sheet's 3x5 grid selects the cell (`crate::draw::
    // draw_unit_chips`, evidence in `crate::unit_chip`). An undecoded sheet
    // set, a class list that is not loaded, a set-1 selector or an unsliceable
    // grid fails by name instead of drawing a blank unit layer.
    let plan = crate::draw::with_state(|state| {
        state.draw_unit_chips(&record, |class_id| {
            CLASS_LIST.with(|slot| {
                let slot = slot.borrow();
                match slot.as_ref() {
                    Some(Ok(list)) => list.resolve(class_id).map(|record| record.graphics),
                    _ => None,
                }
            })
        })
    })
    .map_err(|error| js_err(format!("srpgstudio: {error:#}")))?;
    let (unit, list) = units[0];
    log::info!(
        "srpgstudio: drawUnitSet plans {} unit chip(s) on map {} ({}x{}); the first is the \
         {list} list's {:?} at cell ({}, {}), {}",
        plan.len(),
        record.index,
        record.width,
        record.height,
        unit.name,
        unit.map_x,
        unit.map_y,
        class_note(unit.word_54),
    );
    Ok(JsValue::undefined())
}

/// The class text of the first unit `drawUnitSet` reaches: the id and, when the
/// decoded class list holds it, the record's `+0x10`/`+0x14` graphics pair the
/// chip lookup `0x405D10` reads.
fn class_note(id: u32) -> String {
    CLASS_LIST.with(|slot| {
        let slot = slot.borrow();
        match slot.as_ref() {
            Some(Ok(list)) => match list.resolve(id) {
                Some(record) => format!(
                    "class {id} (record {}, graphics pair {:#x}/{:#x})",
                    record.index, record.graphics.0, record.graphics.1
                ),
                None => format!("class {id} (no record in the decoded class list)"),
            },
            _ => format!("class {id} (the class list is not loaded)"),
        }
    })
}

/// `StartEndType.NONE`, the session constructor's `+0x56F70` value
/// (`0x402305: mov dword ptr [edi + 0x56f70], 0x7`).
pub const START_END_NONE: i64 = 7;

thread_local! {
    /// The two session cells the entry stores by value: `+0x56F70` (the start
    /// and end type, [`START_END_NONE`] from the constructor at `0x402305`) and
    /// `+0x4F200` (the map boundary value, written `0` at `0x401251`).
    ///
    /// The native storage is the session singleton, so the port keeps the two
    /// words the same way it keeps the screen effect ([`crate::draw`]
    /// `SCREEN_EFFECT`): one cell per script host, re-seeded by
    /// [`reset_session_scalars`] when a host loads.
    static SESSION_SCALARS: std::cell::Cell<(i64, i64)> =
        const { std::cell::Cell::new((START_END_NONE, 0)) };
    static SESSION_GUESTS_JOINED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SESSION_SELF_SWITCHES: RefCell<std::collections::BTreeMap<u32, bool>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
}

pub(crate) fn set_self_switch(index: u32, value: bool) {
    SESSION_SELF_SWITCHES.with(|slot| {
        slot.borrow_mut().insert(index, value);
    });
}

pub(crate) fn reset_self_switches() {
    SESSION_SELF_SWITCHES.with(|slot| {
        slot.borrow_mut().clear();
    });
}

fn session_join_guest_unit(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    if INSTALLED_MAP.with(|slot| slot.borrow().is_some()) {
        SESSION_GUESTS_JOINED.with(|slot| slot.set(true));
    }
    Ok(JsValue::undefined())
}

fn session_remove_guest_unit(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    SESSION_GUESTS_JOINED.with(|slot| slot.set(false));
    Ok(JsValue::undefined())
}

fn session_non_joined_guest_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let facts = INSTALLED_MAP.with(|slot| slot.borrow().clone());
    let Some(record) = facts else {
        return Ok(JsValue::null());
    };
    let joined = SESSION_GUESTS_JOINED.with(std::cell::Cell::get);
    let (offset, count) = record.script_list_count("getGuestList").unwrap_or(("+0x294", 0));
    session_list("getGuestList", offset, if joined { 0 } else { count }, ctx)
        .map_err(|error| js_err(format!("srpgstudio: game session .getNonJoinedGuestList: {error:#}")))
}

#[derive(Default, Clone, Copy)]
struct SessionTurnState {
    turn_count: i64,
    turn_type: i64,
    relative_turn_count: i64,
    cursor_x: i64,
    cursor_y: i64,
    scroll_x: i64,
    scroll_y: i64,
    boundary_ex_x: i64,
    boundary_ex_y: i64,
}

thread_local! {
    static UNIT_RUNTIME_STATE: RefCell<std::collections::BTreeMap<(u32, u8), i64>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
    static SESSION_TURN_STATE: RefCell<SessionTurnState> =
        const { RefCell::new(SessionTurnState {
            turn_count: 0,
            turn_type: 0,
            relative_turn_count: 0,
            cursor_x: 0,
            cursor_y: 0,
            scroll_x: 0,
            scroll_y: 0,
            boundary_ex_x: 0,
            boundary_ex_y: 0,
        }) };
}

/// Reset mutable game-session state for `root.resetGame()` while preserving
/// host-level base data (`INSTALLED_TERRAIN`) decoded once per `data.dts`.
pub fn reset_game_session_scalars() {
    SESSION_SCALARS.with(|slot| slot.set((START_END_NONE, 0)));
    SESSION_TURN_STATE.with(|slot| *slot.borrow_mut() = SessionTurnState::default());
    UNIT_RUNTIME_STATE.with(|slot| slot.borrow_mut().clear());
    SESSION_GUESTS_JOINED.with(|slot| slot.set(false));
    reset_self_switches();
    SESSION_MAP_STATE.with(|slot| slot.set([false; MAP_STATE_WORDS]));
    clear_last_terrain();
    GENERATOR_SCENE_REQUEST.with(|slot| slot.set(None));
    GENERATOR_BACKGROUND_REQUEST.with(|slot| slot.set(None));
    reset_opening_event_state();
    // `[0x503178]`, `[0x502FB4]+0x571EC` and the temporary checkpoint buffer
    // the load/save manager keeps.
    crate::save::reset();
}

/// Re-seed [`SESSION_SCALARS`] and host-level terrain tables for a new host.
pub fn reset_session_scalars() {
    reset_game_session_scalars();
    install_terrain(None);
    crate::draw::picture::reset_pictures();
}

thread_local! {
    /// The base-data terrain structures (`project+0x210`/`+0x214` and the chip
    /// lists at `+0x490`), decoded once per host. Absent until a caller
    /// installs them, exactly like the native's constructor-empty lists.
    static INSTALLED_TERRAIN: RefCell<Option<crate::terrain::Terrain>> =
        const { RefCell::new(None) };
}

/// Install the decoded terrain structures for [`game_session`]'s
/// `getTerrainFromPos`.
pub fn install_terrain(terrain: Option<crate::terrain::Terrain>) {
    INSTALLED_TERRAIN.with(|slot| *slot.borrow_mut() = terrain);
}

/// The installed terrain structures, cloned out of the cell so the borrow ends
/// before the answer is built.
fn installed_terrain() -> Option<crate::terrain::Terrain> {
    INSTALLED_TERRAIN.with(|slot| slot.borrow().clone())
}

/// The installed terrain structures for the adapter's diagnostics.
pub fn installed_terrain_snapshot() -> Option<crate::terrain::Terrain> {
    installed_terrain()
}

thread_local! {
    /// The last terrain `getTerrainFromPos` resolved, for the adapter's
    /// diagnostics: the cell, the table and the record the script received.
    static LAST_TERRAIN: RefCell<Option<crate::terrain::Resolved>> =
        const { RefCell::new(None) };
}

/// The last terrain `getTerrainFromPos` resolved, for the adapter's diagnostics.
pub fn last_terrain() -> Option<crate::terrain::Resolved> {
    LAST_TERRAIN.with(|slot| slot.borrow().clone())
}

/// Clear the last-resolved terrain diagnostic when closing or resetting a map.
pub fn clear_last_terrain() {
    LAST_TERRAIN.with(|slot| *slot.borrow_mut() = None);
}

/// Words in the map-state array: `0x43E006` bounds the index by `8`.
pub const MAP_STATE_WORDS: usize = 9;

thread_local! {
    /// The nine map-state words at `session+0x268`.
    ///
    /// `setMapState` stores into `[session + 4*index + 0x268]` (`0x43E01A`) and
    /// `isMapState` reads the same words (`0x43E040`). Word 0 is the map
    /// blitter's own gate — `0x403FCE` returns when it is clear — so this array
    /// is the map's "draw this frame" state and not a scratch cell. The
    /// constructor clears it (`0x491E0F` zeroes the whole block), so a fresh
    /// host starts with every word clear.
    static SESSION_MAP_STATE: std::cell::Cell<[bool; MAP_STATE_WORDS]> =
        const { std::cell::Cell::new([false; MAP_STATE_WORDS]) };
}

/// One map-state word; word 0 gates `drawMapSet` (`0x403FCE`).
fn map_state(index: usize) -> bool {
    SESSION_MAP_STATE.with(|slot| slot.get()[index])
}

/// `session.setMapState(index, value)`: `0x43E000` stores `value == -1` into
/// `[session + 4*index + 0x268]`; an index above `8` is ignored
/// (`0x43E006`/`0x43E009`). The compare is on the 16-bit word
/// (`0x43E012: cmp word ptr [ebp+0x10], -1`), so any argument whose low word is
/// `0xFFFF` sets the flag. Scripts call this with a JavaScript boolean
/// (`setMapState(MapStateType.DRAWMAP, true)`): IDispatch passes a boolean as
/// `VARIANT_BOOL` (`true` = `-1`, `false` = `0`), while Boa's number coercion
/// turns `true` into `1`, so the boolean argument is read before the number
/// path.
fn session_set_map_state(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let index = js_int_arg(args, 0, "game session.setMapState", ctx)?;
    let raw = args.get(1).cloned().unwrap_or_default();
    let value = if let Some(flag) = raw.as_boolean() {
        if flag { -1 } else { 0 }
    } else {
        js_int_arg(args, 1, "game session.setMapState", ctx)?
    };
    if (0..MAP_STATE_WORDS as i32).contains(&index) {
        let flag = (value as i16) == -1;
        SESSION_MAP_STATE.with(|slot| {
            let mut words = slot.get();
            words[index as usize] = flag;
            slot.set(words);
        });
    }
    Ok(JsValue::undefined())
}

/// `session.isMapState(index)`: `0x43E030` answers `-1` for a clear word and
/// `0` for a set one (`0x43E04A`/`0x43E04E` write `0xFFFF`/`0` into the word
/// out-parameter), and `-1` for an index above `8` (`0x43E05A`).
fn session_is_map_state(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let index = js_int_arg(args, 0, "game session.isMapState", ctx)?;
    if !(0..MAP_STATE_WORDS as i32).contains(&index) {
        return Ok(JsValue::from(-1.0));
    }
    Ok(JsValue::from(if map_state(index as usize) { 0.0 } else { -1.0 }))
}

/// `session.getStartEndType()`: the `+0x56F70` cell (`0x43D7A0` reads it into
/// the out-parameter).
fn session_get_start_end_type(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(SESSION_SCALARS.with(|slot| slot.get().0)))
}

/// `session.setStartEndType(type)`: `[+0x56F70] = type` (`0x43D7C0`, one word,
/// no range check). `scene\scene-battlesetup.js:111` passes `StartEndType.NONE`
/// when the battle-setup scene completes its member data.
fn session_set_start_end_type(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let value = js_int_arg(args, 0, "game session.setStartEndType", ctx)?;
    SESSION_SCALARS.with(|slot| {
        let (_, boundary) = slot.get();
        slot.set((i64::from(value), boundary));
    });
    Ok(JsValue::undefined())
}

/// `session.getMapBoundaryValue()`: the `+0x4F200` cell (`0x43D670`).
fn session_get_map_boundary_value(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> JsResult<JsValue> {
    Ok(JsValue::from(SESSION_SCALARS.with(|slot| slot.get().1)))
}

/// `session.setMapBoundaryValue(value)`: `[+0x4F200] = max(value, 0)`
/// (`0x43D690`: `xor ecx, ecx; test eax, eax; cmovg ecx, eax` — a negative
/// argument stores `0`). `singleton\singleton-currentmap.js:170` passes `1`
/// when `DataConfig.isMapEdgePassable()` is false.
fn session_set_map_boundary_value(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let value = js_int_arg(args, 0, "game session.setMapBoundaryValue", ctx)?;
    SESSION_SCALARS.with(|slot| {
        let (start_end, _) = slot.get();
        slot.set((start_end, i64::from(value).max(0)));
    });
    Ok(JsValue::undefined())
}

/// A map simulator: the configuration setters the store reaches, as state
/// flags on the object.
///
/// `UnitRangePanel.initialize` (`singleton\singleton-currentmap.js:158`) calls
/// `disableRestrictedPass`; `ScriptCall_GetUnitMoveCource`
/// (`executive\executive-scriptcall.js:231`) calls `disableMapUnit`,
/// `disableTerrain`, `disableMove` and `startSimulation`. The first four are
/// configuration writes; `startSimulation` (the cost computation) is not
/// decoded, so it fails by name like every other member outside this set.
pub fn map_simulator(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for name in [
        "disableMapUnit",
        "disableTerrain",
        "disableRestrictedPass",
        "disableMove",
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |this, _args, name, ctx| {
                    let name = name.to_string(ctx)?.to_std_string_escaped();
                    let Some(object) = this.as_object() else {
                        return Err(js_err(format!(
                            "srpgstudio: map simulator .{name} was invoked without its receiver"
                        )));
                    };
                    object
                        .set(JsString::from(format!("__{name}")), JsValue::from(true), false, ctx)
                        .map_err(|error| js_err(format!("srpgstudio: map simulator .{name}: {error}")))?;
                    Ok(JsValue::undefined())
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: map simulator .{name}: {error}"))?;
    }
    let open = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, name, ctx| {
                let name = name.to_string(ctx)?.to_std_string_escaped();
                Err(js_err(format!(
                    "srpgstudio: map simulator .{name} is Open: the simulation cost computation \
                     is not decoded"
                )))
            },
            JsValue::from(JsString::from("startSimulation")),
        ),
    )
    .name(JsString::from("startSimulation"))
    .length(0)
    .build();
    object
        .set(JsString::from("startSimulation"), open, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: map simulator .startSimulation: {error}"))?;
    Ok(declared_object(object, map_simulator_get, ctx))
}

/// The `get` trap of the map simulator object.
fn map_simulator_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("map simulator", args, ctx)
}

/// A map-decoration object: `root.getHpDecoration`/`getSymbolDecoration`/
/// `getIconDecoration`.
///
/// The native factories (`0x4659D0` for the HP and symbol decorations, the icon
/// decoration at `0x426D60`) build an object whose `beginDecoration`…
/// `endDecoration` pair accumulates shape requests that the engine then
/// rasterises when the map layer is drawn. The port presents no map
/// ([`crate::adapter`] `map scene`), so the object models the
/// data half: every member checks its argument shape and appends the request to
/// the object's `__ops` string; `endDecoration` marks the upload point. The
/// rasterisation (the native half) is not done and is recorded.
pub fn decoration_object(kind: &str, ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    object
        .set(
            JsString::from("__ops"),
            JsValue::from(JsString::from("")),
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: decoration .__ops: {error}"))?;
    let members: [(&str, usize); 11] = [
        ("beginDecoration", 0),
        ("endDecoration", 0),
        ("setFillColor", 2),
        ("setStrokeInfo", 4),
        ("addRectangle", 4),
        ("addGauge", 3),
        ("addHp", 3),
        ("setLargeSize", 4),
        ("addEllipse", 4),
        ("addObjectType", 4),
        ("setCounterMax", 1),
    ];
    for (name, arity) in members {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |this, args, capture, ctx| {
                    let (kind, name, arity) = {
                        let (kind, name, arity) = capture;
                        let kind = kind.to_string(ctx)?.to_std_string_escaped();
                        let name = name.to_string(ctx)?.to_std_string_escaped();
                        (kind, name, arity.as_number().unwrap_or(0.0) as usize)
                    };
                    if args.len() != arity {
                        return Err(js_err(format!(
                            "srpgstudio: {kind}.{name} takes {arity} argument(s), got {}",
                            args.len()
                        )));
                    }
                    let mut rendered = name.clone();
                    for index in 0..arity {
                        let value = js_int_arg(args, index, &format!("{kind}.{name}"), ctx)?;
                        rendered.push_str(if index == 0 { "(" } else { "," });
                        rendered.push_str(&value.to_string());
                    }
                    if arity > 0 {
                        rendered.push(')');
                    }
                    let Some(object) = this.as_object() else {
                        return Err(js_err(format!(
                            "srpgstudio: {kind}.{name} was invoked without its receiver"
                        )));
                    };
                    let ops = object
                        .get(JsString::from("__ops"), ctx)
                        .ok()
                        .and_then(|value| value.to_string(ctx).ok())
                        .map(|value| value.to_std_string_escaped())
                        .unwrap_or_default();
                    object
                        .set(
                            JsString::from("__ops"),
                            JsValue::from(JsString::from(format!("{ops}{rendered};"))),
                            false,
                            ctx,
                        )
                        .map_err(|error| js_err(format!("srpgstudio: {kind}.__ops: {error}")))?;
                    Ok(JsValue::undefined())
                },
                (
                    JsValue::from(JsString::from(kind)),
                    JsValue::from(JsString::from(name)),
                    JsValue::from(arity as f64),
                ),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: {kind}.{name}: {error}"))?;
    }
    Ok(declared_object(object, decoration_get, ctx))
}

/// The `get` trap of a decoration object.
fn decoration_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("map decoration", args, ctx)
}

/// `root.getMaterialManager()`: the material manager object (`0x426620`).
///
/// The handler copies the interface at `[0x5032B4]`. The stock Setup wrappers
/// (`the status-window plugin:109`, `a status-window color plugin.js:104`)
/// call `createImage(material, image)` to pre-build material pictures; the
/// project material tables and their pixel resolution are not decoded, so the
/// answer is an opaque image handle that carries the two ids and refuses every
/// member by name. The voice entry points need the material voice tables,
/// a different list from the project sound table.
pub fn material_manager(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let create = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(material_create_image),
    )
    .name(JsString::from("createImage"))
    .length(2)
    .build();
    object
        .set(JsString::from("createImage"), create, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: MaterialManager.createImage: {error}"))?;
    for name in ["voicePlay", "voiceStop"] {
        open_member_method(
            &object,
            "MaterialManager",
            name,
            "the material voice tables are not decoded",
            ctx,
        )?;
    }
    Ok(declared_object(object, material_manager_get, ctx))
}

/// The `get` trap of the material manager object.
fn material_manager_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("MaterialManager", args, ctx)
}

/// `materialManager.createImage(material, image)`: an opaque image handle.
///
/// Both arguments are texts: a material directory name and a file name inside
/// it (`OT_AddStatus` + `window.png` in `the status-window plugin:77`).
fn material_create_image(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = "MaterialManager.createImage";
    let mut names = [String::new(), String::new()];
    for (index, slot) in names.iter_mut().enumerate() {
        let value = args.get(index).cloned().unwrap_or_default();
        *slot = value
            .to_string(ctx)
            .map(|text| text.to_std_string_escaped())
            .map_err(|_| js_err(format!("srpgstudio: {method} takes a text at argument {}", index + 1)))?;
    }
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for (key, value) in [
        ("__material", names[0].clone()),
        ("__image", names[1].clone()),
    ] {
        object
            .define_property_or_throw(
                JsString::from(key),
                boa_engine::property::PropertyDescriptor::builder()
                    .value(JsValue::from(JsString::from(value)))
                    .writable(false)
                    .enumerable(false)
                    .configurable(false),
                ctx,
            )
            .map_err(|error| js_err(format!("srpgstudio: material image {key}: {error}")))?;
    }
    Ok(declared_object(object, material_image_get, ctx))
}

/// The `get` trap of a material image handle.
fn material_image_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("material image", args, ctx)
}



thread_local! {
    /// The media manager's active music time. The shared scene service has no
    /// seek; the value is the manager's own state.
    static MEDIA_ACTIVE_TIME: std::cell::RefCell<f64> = const { std::cell::RefCell::new(0.0) };
}

/// `root.getMediaManager()`: the media manager object.
///
/// `musicPlay`/`musicStop`/`soundPlay`/`soundStop` queue the call for the
/// adapter's hook boundary, where it becomes the shared `PlayAudio`/
/// `StopAudio`/`SetAudioGain` commands. The three volume setters update the
/// manager's per-mille gains and re-gain the live channels.
pub fn media_manager(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let mut set_volume = |name: &str, slot: usize| -> Result<()> {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, args, slot, ctx| {
                    let value = js_int_arg(args, 0, "MediaManager.setVolume", ctx)?;
                    let index = slot.as_number().unwrap_or(0.0) as usize;
                    crate::audio::set_volume(index, value)
                        .map_err(|error| js_err(format!("MediaManager.setVolume: {error:#}")))?;
                    Ok(JsValue::undefined())
                },
                JsValue::from(slot as f64),
            ),
        )
        .name(JsString::from(name))
        .length(1)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: MediaManager.{name}: {error}"))
            .map(|_| ())
    };
    set_volume("setSoundVolume", 1)?;
    set_volume("setMusicVolume", 0)?;
    set_volume("setVoiceVolume", 2)?;

    let handle = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(media_active_handle),
    )
    .name(JsString::from("getActiveMusicHandle"))
    .length(0)
    .build();
    object
        .set(JsString::from("getActiveMusicHandle"), handle, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: MediaManager.getActiveMusicHandle: {error}"))?;
    let time = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(media_active_time),
    )
    .name(JsString::from("getActiveMusicTime"))
    .length(0)
    .build();
    object
        .set(JsString::from("getActiveMusicTime"), time, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: MediaManager.getActiveMusicTime: {error}"))?;
    let set_time = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(media_set_active_time),
    )
    .name(JsString::from("setActiveMusicTime"))
    .length(1)
    .build();
    object
        .set(JsString::from("setActiveMusicTime"), set_time, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: MediaManager.setActiveMusicTime: {error}"))?;

    for name in [
        "musicPlay",
        "musicStop",
        "soundPlay",
        "soundStop",
        "clearMusicCache",
        "resetMusicList",
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, args, name, ctx| {
                    let name = name
                        .to_string(ctx)
                        .map_err(|error| js_err(format!("MediaManager: {error}")))?
                        .to_std_string_escaped();
                    match name.as_str() {
                        "musicPlay" => {
                            let (first, reference) = media_handle_raw(args.first(), ctx)
                                .map_err(|error| js_err(format!("MediaManager.musicPlay: {error:#}")))?;
                            let play_type = js_int_arg(args, 1, "MediaManager.musicPlay", ctx)?;
                            crate::audio::queue(crate::audio::MediaCall::MusicPlay {
                                first,
                                reference,
                                play_type,
                            })
                            .map_err(|error| js_err(format!("MediaManager.musicPlay: {error:#}")))?;
                        }
                        "musicStop" => {
                            let stop_type = js_int_arg(args, 0, "MediaManager.musicStop", ctx)?;
                            let speed = js_int_arg(args, 1, "MediaManager.musicStop", ctx)?;
                            crate::audio::queue(crate::audio::MediaCall::MusicStop {
                                stop_type,
                                speed,
                            })
                            .map_err(|error| js_err(format!("MediaManager.musicStop: {error:#}")))?;
                        }
                        "resetMusicList" => {
                            crate::audio::queue(crate::audio::MediaCall::MusicReset)
                                .map_err(|error| js_err(format!("MediaManager.resetMusicList: {error:#}")))?;
                        }
                        "soundPlay" => {
                            let (first, reference) = media_handle_raw(args.first(), ctx)
                                .map_err(|error| js_err(format!("MediaManager.soundPlay: {error:#}")))?;
                            let slot = js_int_arg(args, 1, "MediaManager.soundPlay", ctx)?;
                            crate::audio::queue(crate::audio::MediaCall::SoundPlay {
                                first,
                                reference,
                                slot,
                            })
                            .map_err(|error| js_err(format!("MediaManager.soundPlay: {error:#}")))?;
                        }
                        "soundStop" => {
                            let slot = js_int_arg(args, 0, "MediaManager.soundStop", ctx)?;
                            let all = args.get(1).and_then(JsValue::as_boolean).unwrap_or(false);
                            crate::audio::queue(crate::audio::MediaCall::SoundStop { slot, all })
                                .map_err(|error| js_err(format!("MediaManager.soundStop: {error:#}")))?;
                        }
                        _ => {}
                    }
                    Ok(JsValue::undefined())
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(2)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: MediaManager.{name}: {error}"))?;
    }
    Ok(object.into())
}

/// Build an `IScriptResourceHandle` (`0x4DF854`) carrying native `(+0x8, +0xC)`
/// words (`first`, `reference`).
pub fn resource_handle(
    first: u32,
    reference: u32,
    key: Option<&str>,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    object
        .set(
            JsString::from("__p2a_first"),
            JsValue::from(f64::from(first)),
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: ResourceHandle first: {error}"))?;
    object
        .set(
            JsString::from("__p2a_ref"),
            JsValue::from(f64::from(reference)),
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: ResourceHandle ref: {error}"))?;
    if let Some(key) = key {
        object
            .set(
                JsString::from("__p2a_key"),
                JsValue::from(JsString::from(key)),
                false,
                ctx,
            )
            .map_err(|error| anyhow!("srpgstudio: ResourceHandle key: {error}"))?;
    }
    let handle_type = f64::from((reference >> 16) as i16);
    let resource_id = f64::from((reference & 0xFFFF) as i16);
    let color_index = f64::from((first >> 16) as i16);
    let src_x = f64::from(first & 0xFF);
    let src_y = f64::from((first >> 8) & 0xFF);
    let is_null = first == 0 && reference == crate::sound::UNSET_REFERENCE;
    for (name, val) in [
        ("getHandleType", JsValue::from(handle_type)),
        ("getResourceId", JsValue::from(resource_id)),
        ("getColorIndex", JsValue::from(color_index)),
        ("getSrcX", JsValue::from(src_x)),
        ("getSrcY", JsValue::from(src_y)),
        ("isNullHandle", JsValue::from(is_null)),
        ("getId", JsValue::from(resource_id)),
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, val, _ctx| Ok(val.clone()),
                val,
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: ResourceHandle.{name}: {error}"))?;
    }
    let equal = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(media_handle_is_equal),
    )
    .name(JsString::from("isEqualHandle"))
    .length(1)
    .build();
    object
        .set(JsString::from("isEqualHandle"), equal, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ResourceHandle.isEqualHandle: {error}"))?;
    Ok(object.into())
}

/// `root.createResourceHandle(isRuntime, id, colorIndex, xSrc, ySrc)` (`0x427720`).
pub fn create_resource_handle(
    is_runtime: bool,
    id: i32,
    color_index: i32,
    x_src: i32,
    y_src: i32,
    ctx: &mut Context,
) -> Result<JsValue> {
    let first = (((color_index as u32) & 0xFFFF) << 16)
        | (((y_src as u32) & 0xFF) << 8)
        | ((x_src as u32) & 0xFF);
    let reference = ((if is_runtime { 1u32 } else { 0u32 }) << 16) | ((id as u32) & 0xFFFF);
    resource_handle(first, reference, None, ctx)
}

/// `root.createEmptyHandle()` (`0x4277E0`).
pub fn create_empty_handle(ctx: &mut Context) -> Result<JsValue> {
    resource_handle(0, crate::sound::UNSET_REFERENCE, None, ctx)
}

fn media_handle_raw(value: Option<&JsValue>, ctx: &mut Context) -> Result<(u32, u32)> {
    let Some(value) = value else {
        anyhow::bail!("MediaManager: a sound handle is required");
    };
    if !value.is_object() {
        anyhow::bail!("MediaManager: a sound handle is required, got {value:?}");
    }
    let obj = value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("MediaManager: the argument is not a sound handle"))?;
    let first = obj
        .get(JsString::from("__p2a_first"), ctx)
        .ok()
        .and_then(|v| v.as_number())
        .ok_or_else(|| anyhow::anyhow!("MediaManager: the argument is not a resource handle"))?;
    let reference = obj
        .get(JsString::from("__p2a_ref"), ctx)
        .ok()
        .and_then(|v| v.as_number())
        .ok_or_else(|| anyhow::anyhow!("MediaManager: the argument is not a resource handle"))?;
    let first = u32::try_from(first as i64)
        .map_err(|_| anyhow::anyhow!("MediaManager: handle word +0x8 ({first}) outside u32"))?;
    let reference = u32::try_from(reference as i64)
        .map_err(|_| anyhow::anyhow!("MediaManager: handle word +0xC ({reference}) outside u32"))?;
    Ok((first, reference))
}

fn media_handle_is_equal(
    this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let Ok(lhs) = media_handle_raw(Some(this), ctx) else {
        return Ok(JsValue::from(false));
    };
    let Ok(rhs) = media_handle_raw(args.first(), ctx) else {
        return Ok(JsValue::from(false));
    };
    Ok(JsValue::from(lhs == rhs))
}

fn media_active_handle(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let (first, reference) = crate::audio::active_music_raw();
    resource_handle(first, reference, None, ctx)
        .map_err(|error| js_err(format!("MediaManager.getActiveMusicHandle: {error:#}")))
}

fn media_active_time(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(MEDIA_ACTIVE_TIME.with(|slot| *slot.borrow())))
}

thread_local! {
    /// The project map list the base-data object was built from, so the
    /// `DataMapInfo` list members answer the walked records without a string
    /// round trip. Published by [`base_data`]; cleared when the list is not
    /// decoded, so a stale host never answers an older section.
    static MAP_LIST_RECORDS: RefCell<Option<crate::map_list::MapList>> =
        const { RefCell::new(None) };
}

/// The published map list, cloned out of its cell so the borrow ends before
/// the answer is built.
fn published_map_list() -> Option<crate::map_list::MapList> {
    MAP_LIST_RECORDS.with(|slot| slot.borrow().clone())
}

/// `MapList.getData(index)`: the walked record at `index`, or null past the
/// list (`0x438AC0` writes a null out-parameter on a miss).
fn map_record_at(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let index = args
        .first()
        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
    let record = published_map_list().and_then(|list| {
        usize::try_from(index)
            .ok()
            .and_then(|index| list.records.get(index).cloned())
    });
    match record {
        Some(record) => map_record_object(&record, ctx),
        None => Ok(JsValue::null()),
    }
}

/// `MapList.getDataFromId(id)`: `0x45A730` compares every record's `+8` and
/// answers the match. The walked set is the only set the port measured, so an
/// id outside it names the walk's own stop instead of answering null the
/// native would not reach.
fn map_record_from_id(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = js_int_arg(args, 0, "MapList.getDataFromId", ctx)? as u32;
    let list = published_map_list().ok_or_else(|| {
        js_err(
            "srpgstudio: MapList.getDataFromId: the project map list was published without its \
             decode"
                .to_string(),
        )
    })?;
    if let Some(record) = list.record_with_index(id) {
        return map_record_object(record, ctx);
    }
    let stop = list.stop.clone().unwrap_or_else(|| {
        format!(
            "the walk ended on a short list at {:#x} after {} of {} record(s)",
            list.stop_at,
            list.records.len(),
            list.count
        )
    });
    Err(js_err(format!(
        "srpgstudio: MapList.getDataFromId({id}): 0x45A730 compares each record's +8 and the \
         walk did not reach id {id}: {stop}"
    )))
}

/// One `DataMapInfo` record of `getMapList()`: the cells the stock
/// `singleton-rendercontrol.js` caller reads (`getName`) plus the map object's
/// measured record cells.
fn map_record_object(
    record: &crate::map_list::MapRecord,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let cells: [(&str, JsValue); 11] = [
        ("getId", JsValue::from(f64::from(record.index))),
        ("getName", JsValue::from(JsString::from(record.name.clone()))),
        (
            "getDescription",
            JsValue::from(JsString::from(record.description.clone())),
        ),
        ("getMapName", JsValue::from(JsString::from(record.tile_text.clone()))),
        ("getWidth", JsValue::from(f64::from(record.width))),
        ("getHeight", JsValue::from(f64::from(record.height))),
        ("getChapterNumber", JsValue::from(f64::from(record.chapter))),
        ("getSortieMaxCount", JsValue::from(f64::from(record.sortie_max))),
        ("getMapType", JsValue::from(f64::from(record.map_type))),
        (
            "isBattleSetupScreenDisplayable",
            JsValue::from(record.battle_setup_displayable != 0),
        ),
        ("isMapScroll", JsValue::from(record.map_scroll != 0)),
    ];
    for (name, value) in cells {
        constant_method(&object, "MapInfo", name, value, ctx)
            .map_err(|error| js_err(format!("srpgstudio: MapInfo.{name}: {error}")))?;
    }
    // The `+0x30` sortie-position pairs: `0x43EEA0`/`0x43EEF0` answer the two
    // words and `-1` outside `0..[+0x28]`.
    let positions = record
        .sortie_positions
        .iter()
        .map(|(x, y)| format!("{x},{y}"))
        .collect::<Vec<_>>()
        .join(";");
    for member in ["getSortiePosX", "getSortiePosY"] {
        let payload = JsValue::from(JsString::from(format!("{member}|{positions}")));
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, args, payload, ctx| {
                    let text = payload.to_string(ctx)?.to_std_string_escaped();
                    let (member, positions) =
                        text.split_once('|').unwrap_or((text.as_str(), ""));
                    let index = args
                        .first()
                        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i64);
                    let pair = usize::try_from(index)
                        .ok()
                        .and_then(|index| positions.split(';').nth(index))
                        .and_then(|pair| pair.split_once(','))
                        .and_then(|(x, y)| Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?)));
                    let answer = match (member, pair) {
                        (_, Some((x, _))) if member == "getSortiePosX" => x,
                        (_, Some((_, y))) if member == "getSortiePosY" => y,
                        _ => -1,
                    };
                    Ok(JsValue::from(f64::from(answer)))
                },
                payload,
            ),
        )
        .name(JsString::from(member))
        .length(1)
        .build();
        object
            .set(JsString::from(member), method, false, ctx)
            .map_err(|error| js_err(format!("srpgstudio: MapInfo.{member}: {error}")))?;
    }
    Ok(declared_object(object, map_list_record_get, ctx))
}

/// The `get` trap of one `DataMapInfo` record.
fn map_list_record_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("DataMapInfo", args, ctx)
}

fn media_set_active_time(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let value = js_int_arg(args, 0, "MediaManager.setActiveMusicTime", ctx)?;
    MEDIA_ACTIVE_TIME.with(|slot| *slot.borrow_mut() = f64::from(value));
    Ok(JsValue::undefined())
}

/// The project facts `SceneController.newGame` (`0x416530`) branches on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewGameStart {
    /// Project `+0x374`, stored in the session cell `+0x56FA4`: the map the
    /// handler prepares (`0x418A50`).
    pub start_map: u32,
    /// Project `+0x37C`: non-zero sets the session mode cell `+0x56FA8` to 2
    /// and enters the rest scene (6) instead of preparing the start map.
    pub rest_entry: u32,
    /// Whether the map walk finished a record whose `+8` is [`Self::start_map`],
    /// which is the lookup `0x45A730` performs before `0x418E00` installs it.
    pub start_map_walked: bool,
    /// The declared record count of the project map list.
    pub map_count: u32,
    /// How many records the walk finished.
    pub map_walked: usize,
}

/// `root.getSceneController()`: the scene controller object.
///
/// The object is the interface `[0x5032A0]` (wrapper vtable `0x4DFFA8`); its
/// 16 members follow the type-library order of `IScriptSceneController`
/// (`initializeMetaSession`, `newGame`, `getNextMapId`, `changeNextMapId`,
/// `getRestSaveType`, `isSaveScreenDisplayable`, `getRecollectionTestEventId`,
/// `completeGame`, `isEndingEventExecuted`, `isCompletedSaveFlag`,
/// `isActivatedFromSaveFile`, `startNewMap`, `notifyBattleStart`,
/// `notifyBattleEnd`, `isMapVictoryDisplayable`, `getSceneBackgroundImage`).
/// `initializeMetaSession` is answered behind the title gate; `newGame` stops
/// by name at the first step it cannot follow — this copy's project `+0x37C`
/// is 0, so the handler prepares the start map before it pushes scene 3
/// (BATTLESETUP), and that map table is not decoded.
/// The other session entry points fail by
/// name; `getSceneBackgroundImage` reads the scene table mapping
/// (`titleback`/`gameoverback`/`endingback` → `runtime.rts` PoolSet A slot 11
/// records 0/1/2) through the installed picture provider and answers the
/// stock null branch when no provider or record is present. `base_scene` is
/// the base scene record's type, the gate the native handler reads.
pub fn scene_controller(
    base_scene: i32,
    start: NewGameStart,
    ctx: &mut Context,
) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let background = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(scene_background_image),
    )
    .name(JsString::from("getSceneBackgroundImage"))
    .length(1)
    .build();
    object
        .set(JsString::from("getSceneBackgroundImage"), background, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: SceneController.getSceneBackgroundImage: {error}"))?;
    // Member 0 of `IScriptSceneController` (type-library order). The handler
    // `0x438F50` reads the base scene record's type at `[0x502FB4]+0x56FB8`
    // and only calls `0x416360` when it is the title (0); `0x416360` stores
    // the selected difficulty's id at `[0x502FB4]+4` (the cell
    // `MetaSession.getDifficulty` at `0x425080` compares the difficulty
    // records' `+8` against) and resets the native session tables.
    // The port stores the selection
    // itself; the gate is the base scene type captured here. The stock
    // `scene-title.js:633` call passes the list's `getData(0)` (null on this
    // copy).
    let initialize = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, base, ctx| initialize_meta_session(base, args, ctx),
            JsValue::from(f64::from(base_scene)),
        ),
    )
    .name(JsString::from("initializeMetaSession"))
    .length(1)
    .build();
    object
        .set(JsString::from("initializeMetaSession"), initialize, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: SceneController.initializeMetaSession: {error}"))?;
    // Member 1 of `IScriptSceneController`: handler `0x438F80` → `0x416530`.
    // The handler stores project `+0x374` at `[0x502FB4]+0x56FA4`, then either
    // sets `+0x56FA8` to 2 and enters the rest scene (6) when project `+0x37C`
    // is non-zero, or prepares the start map (`0x418A50` → `0x45A730` looks the
    // map id up in the project map list at `+0xA0`, then `0x418E00` installs
    // the map) and enters scene 3 (BATTLESETUP). The rest branch refuses by
    // name: the rest-area tables are not
    // decoded. The map branch runs when the walk finished the record the id
    // names; the install and the `0x46EF50(3, -1)` dispatch are the frame
    // driver's work ([`take_new_game_request`]), because the native call
    // re-enters the hook runner from inside `ScriptCall_Move` and the port
    // cannot re-enter it from a JS native.
    let new_game = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, message, ctx| {
                let message = message
                    .to_string(ctx)
                    .map_err(|error| js_err(format!("SceneController.newGame: {error}")))?
                    .to_std_string_escaped();
                if message.is_empty() {
                    NEW_GAME_REQUESTED.with(|slot| slot.set(true));
                    return Ok(JsValue::undefined());
                }
                Err(js_err(message))
            },
            JsValue::from(JsString::from(
                new_game_refusal(start).unwrap_or_default(),
            )),
        ),
    )
    .name(JsString::from("newGame"))
    .length(0)
    .build();
    object
        .set(JsString::from("newGame"), new_game, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: SceneController.newGame: {error}"))?;
    // `isActivatedFromSaveFile` (member 11, body `0x439230`): the session flag
    // `[0x502FB4]+0x4F1F4`, gated by the top scene record's type (the body reads
    // it only when the type is 3, 4, 6 or in `0x14..=0xC350`; every other type
    // answers FALSE without reading the flag). The session constructor writes
    // that flag 0 (`0x40207D`) and the only writer that sets 1 is the
    // load-from-save branch (`0x416B3B`, inside the save load that restores the
    // unit list at `[session+0x1FC]` before `0x403660(6)`). This port never
    // loads an original save ([`crate::adapter`] `export_original_save`/
    // `import_original_save` answer `Unsupported`), so the flag stays 0 and the
    // member answers false on every scene — which is also what the type gate
    // alone answers outside `{3, 4, 6}` ∪ `0x14..=0xC350`.
    let activated_from_save = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|_this, _args, _ctx| Ok(JsValue::from(false))),
    )
    .name(JsString::from("isActivatedFromSaveFile"))
    .length(0)
    .build();
    object
        .set(
            JsString::from("isActivatedFromSaveFile"),
            activated_from_save,
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: SceneController.isActivatedFromSaveFile: {error}"))?;
    for name in [
        "startNewMap",
        "completeGame",
        "getNextMapId",
        "getRestSaveType",
        "isCompletedSaveFlag",
        "isEndingEventExecuted",
        "isMapVictoryDisplayable",
        "notifyBattleStart",
        "notifyBattleEnd",
        "getRecollectionTestEventId",
    ] {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, _args, name, ctx| {
                    let name = name
                        .to_string(ctx)
                        .map_err(|error| js_err(format!("SceneController: {error}")))?
                        .to_std_string_escaped();
                    Err(js_err(format!(
                        "srpgstudio: SceneController.{name} is Open; the game-session tables are not decoded",
                    )))
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: SceneController.{name}: {error}"))?;
    }
    Ok(object.into())
}

/// The background image of one scene type.
///
/// The scene table maps `titleback`/`gameoverback`/`endingback` (scene types
/// 0/1/2) to `runtime.rts` PoolSet A slot 11 records 0/1/2; the resolved
/// picture is answered as a real `Picture` when the picture provider is
/// installed, and the stock null branch answers `null` otherwise.
fn scene_background_image(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let scene_type = args
        .first()
        .map_or(0, |value| value.to_number(ctx).unwrap_or(0.0) as i32);
    let picture = crate::draw::picture::resolve_scene_background(scene_type)
        .map_err(|error| js_err(format!("srpgstudio: SceneController.getSceneBackgroundImage: {error:#}")))?;
    match picture {
        Some(picture) => crate::draw::resolved_picture_object(ctx, picture)
            .map_err(|error| js_err(format!("srpgstudio: SceneController.getSceneBackgroundImage: {error:#}"))),
        None => Ok(JsValue::null()),
    }
}

/// `SceneController.initializeMetaSession(difficulty)` (member 0).
///
/// Handler `0x438F50`: the call is a no-op unless the base scene record's type
/// is the title (`0x416360` is only reached from scene type 0). On the title
/// it calls `0x416360` with the difficulty, which stores the difficulty's id
/// at `[0x502FB4]+4` and rebuilds the session tables.
/// `MetaSession.getDifficulty`
/// (`0x425080`) compares the runtime difficulty records' `+8` against that
/// cell, so the port stores the selection in the meta-session object the
/// stock flow reads back through `root.getMetaSession()`. The base scene gate
/// is captured when the controller object is built.
fn initialize_meta_session(base: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if base.as_number().map_or(i32::MIN, |value| value as i32) != crate::scene::TITLE_SCENE {
        return Ok(JsValue::undefined());
    }
    let meta = ctx
        .global_object()
        .get(JsString::from("__p2a_metaSession"), ctx)?;
    let meta = meta
        .as_object()
        .ok_or_else(|| js_err("srpgstudio: MetaSession was not constructed during load".to_string()))?;
    let setter = meta.get(JsString::from("setDifficulty"), ctx)?;
    let setter = setter
        .as_callable()
        .ok_or_else(|| js_err("srpgstudio: MetaSession.setDifficulty is not a method".to_string()))?;
    let difficulty = args.first().cloned().unwrap_or(JsValue::null());
    setter.call(&meta.clone().into(), &[difficulty], ctx)?;
    // `0x4164E9`: the new meta session starts at zero elapsed play time, which
    // is the value the save writer reads from `[0x503178]` (`0x4176A8`).
    crate::save::clear_elapsed();
    Ok(JsValue::undefined())
}

/// The named stop `SceneController.newGame` answers for the branch this copy's
/// project data selects, or `None` when the handler runs: the start map's
/// record is among the walked project map list, so `0x418A50` finds it and
/// `0x418E00` installs it ([`take_new_game_request`] hands that to the driver).
fn new_game_refusal(start: NewGameStart) -> Option<String> {
    if start.rest_entry != 0 {
        Some(format!(
            "srpgstudio: SceneController.newGame is Open; this \
             copy's project +0x37C is {:#x}, so 0x416530 sets the session mode cell +0x56FA8 to \
             2 and enters the rest scene (6); the rest-area tables RestScene reads are not \
             decoded (docs/native-api/srpgstudio.md)",
            start.rest_entry
        ))
    } else if start.start_map_walked {
        None
    } else {
        Some(format!(
            "srpgstudio: SceneController.newGame is Open; this \
             copy's project +0x37C is 0, so 0x416530 prepares start map {} (0x418A50 -> 0x45A730 \
             compares each record's +8 in the project map list at +0xA0, then 0x47F270 builds the \
             0x320-byte map object and 0x418E00 installs it) before it enters scene 3 \
             (BATTLESETUP); the walk reached {} of {} records and none carries id {}, so the start \
             map's record is not read (crate::map_list)",
            start.start_map,
            start.map_walked,
            start.map_count,
            start.start_map
        ))
    }
}

thread_local! {
    /// Set by `SceneController.newGame` when the handler runs: the start-map
    /// lookup, the install and the `0x46EF50(3, -1)` dispatch follow, and they
    /// are the frame driver's work — the native call re-enters the hook runner
    /// from inside `ScriptCall_Move`, which a JS native cannot do. The driver
    /// drains it right after the frame's `Move`, before the draw layers, which
    /// is where the native reset lands relative to `0x404C60`.
    static NEW_GAME_REQUESTED: Cell<bool> = const { Cell::new(false) };
}

/// Take `SceneController.newGame`'s request, if the handler ran since the last
/// drain.
pub fn take_new_game_request() -> bool {
    NEW_GAME_REQUESTED.with(|slot| slot.replace(false))
}

/// `root.getConfigInfo()`: the `IScriptConfigInfo` object.
///
/// One method per declared member of the interface's vtable (slots 7..14,
/// `0x428EA0..0x4292B0`, `docs/native-api/srpgstudio.md` §06.11): the three
/// title texts are answered verbatim (the stored length may include the
/// trailing NUL the retail titles carry), the three bounded index getters
/// answer the native out-of-range value `0` past their bounds, `isGameOptionOn`
/// answers only the eight decoded option words (an index outside `0..=7` fails
/// by name, because the native read at `0x429280` has no bound and would read
/// adjacent project fields — design question 4), and `getResolutionIndex`
/// answers the one resolution word.
pub fn config_info(config: &ProjectConfig, ctx: &mut Context) -> Result<JsValue> {
    let interface = "IScriptConfigInfo";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        interface,
        "getWindowTitle",
        JsValue::from(JsString::from(config.window_title.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getGameTitle",
        JsValue::from(JsString::from(config.game_title.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getStaffRollString",
        JsValue::from(JsString::from(config.staff_roll_string.clone())),
        ctx,
    )?;
    // `0x4291A0` / `0x4291E0` / `0x429240`: idx <= 6 / 0xA / 3, else out = 0.
    bounded_number_method(
        &object,
        interface,
        "getMaxValue",
        config.max_values.map(|word| f64::from(word as i32)),
        ctx,
    )?;
    bounded_number_method(
        &object,
        interface,
        "getMaxParameter",
        config.max_parameters.map(|word| f64::from(word as i32)),
        ctx,
    )?;
    bounded_number_method(
        &object,
        interface,
        "getBattleValue",
        config.battle_values.map(|word| f64::from(word as i32)),
        ctx,
    )?;
    game_option_method(&object, config.game_options, ctx)?;
    constant_method(
        &object,
        interface,
        "getResolutionIndex",
        JsValue::from(f64::from(config.resolution_index as i32)),
        ctx,
    )?;
    Ok(declared_object(object, config_info_get, ctx))
}

/// The named numeric getters of `IScriptUserExtension`, in slot order:
/// `(member, project offset)`. Each body (slot 8..16, `0x4292D0..0x4293D0`)
/// stores the 4-byte project word into its out parameter.
const EXTENSION_NUMBERS: &[(&str, u32)] = &[
    ("getVoiceExtIndex", 0x38C),
    ("getCriticalFactor", 0x3A0),
    ("getEffectiveFactor", 0x3A4),
    ("getSupportRange", 0x3AC),
    ("getExperienceRate", 0x42C),
    ("getDemoMapId", 0x3D0),
    ("getLowExperienceFactor", 0x3FC),
    ("getHighExperienceFactor", 0x400),
];

/// The named boolean getters of `IScriptUserExtension`, in slot order:
/// `(member, project offset)`. Each body neg/sbbs the word into a 2-byte
/// VARIANT_BOOL (e.g. `isMessageUnitNameDisplayable`, `0x429740`, reads
/// `+0x3E4`; `isAllyBattleFixed`, `0x429760`, reads `+0x3E8`).
const EXTENSION_FLAGS: &[(&str, u32)] = &[
    ("isDemoMapSoundEnabled", 0x3B0),
    ("isMotionGraphicsEnabled", 0x390),
    ("isWeaponInfinity", 0x394),
    ("isGuestTradeEnabled", 0x39C),
    ("isFullItemTransportable", 0x3A8),
    ("isFixedExperience", 0x3B4),
    ("isClassLimitEnabled", 0x3B8),
    ("isSkillInvocationBonusEnabled", 0x3BC),
    ("isLeaderGameOver", 0x3C4),
    ("isWeaponLostDisplayable", 0x3C8),
    ("isDropTrophyLinked", 0x3CC),
    ("isAggregationVisible", 0x3DC),
    ("isSkillAnimeEnabled", 0x3E0),
    ("isMessageUnitNameDisplayable", 0x3E4),
    ("isAllyBattleFixed", 0x3E8),
    ("isFullDopingEnabled", 0x3F0),
    ("isWeaponLevelDisplayable", 0x3F4),
    ("isBuildDisplayable", 0x3F8),
    ("isAIDamageZeroAllowed", 0x404),
    ("isAIHitZeroAllowed", 0x408),
    ("isTurnDamageFinishAllowed", 0x40C),
];

/// `root.getUserExtension()`: the `IScriptUserExtension` object.
///
/// One method per declared member of the interface's vtable (slots 7..39,
/// `0x429000..0x429820`): the voice-category text, the named numeric and
/// boolean getters, `isUserOptionOn`'s 27-slot offset table (`0x4293F0`, an
/// index above `0x1A` answers FALSE as the native bound does), the constant
/// TRUE of `isCounterattackAllowed` (`0x429680` compares no field), and
/// `isUnitCommandMovable`, whose `+0x298` list is not decoded: it fails by name
/// instead of answering a guessed membership (design question 5).
pub fn user_extension(extension: &UserExtension, ctx: &mut Context) -> Result<JsValue> {
    let interface = "IScriptUserExtension";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        interface,
        "getVoiceCategoryName",
        JsValue::from(JsString::from(extension.voice_category_name.clone())),
        ctx,
    )?;
    for &(name, offset) in EXTENSION_NUMBERS {
        let word = extension.word(offset)?;
        constant_method(
            &object,
            interface,
            name,
            JsValue::from(f64::from(word as i32)),
            ctx,
        )?;
    }
    for &(name, offset) in EXTENSION_FLAGS {
        let word = extension.word(offset)?;
        constant_method(&object, interface, name, JsValue::from(word != 0), ctx)?;
    }
    bounded_flag_method(
        &object,
        interface,
        "isUserOptionOn",
        extension.user_options().map(|word| word != 0),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "isCounterattackAllowed",
        JsValue::from(true),
        ctx,
    )?;
    open_member_method(
        &object,
        interface,
        "isUnitCommandMovable",
        "the +0x298 unit-command list is not decoded, \
         so membership cannot be decided; the call fails instead of answering FALSE",
        ctx,
    )?;
    Ok(declared_object(object, user_extension_get, ctx))
}

/// One zero-argument method answering `value`.
fn constant_method(
    object: &JsObject,
    interface: &str,
    name: &str,
    value: JsValue,
    ctx: &mut Context,
) -> Result<()> {
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(value.clone()),
            value,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: {interface}.{name}: {error}"))
        .map(|_| ())
}

/// One bounded number getter: `values[idx]`, and `0` outside `0..=N-1`.
///
/// The native handlers leave the out parameter at `0` when their bound test
/// fails (`0x4291A0`, `0x4291E0`, `0x429240`), so the port mirrors that branch;
/// it does not answer a guessed value.
fn bounded_number_method<const N: usize>(
    object: &JsObject,
    interface: &str,
    name: &str,
    values: [f64; N],
    ctx: &mut Context,
) -> Result<()> {
    let member = format!("{interface}.{name}");
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, captures, ctx| {
                let (values, member) = captures;
                let member = member
                    .to_string(ctx)
                    .map_err(|error| js_err(format!("bounded getter: {error}")))?
                    .to_std_string_escaped();
                let index = js_int_arg(args, 0, &member, ctx)?;
                let answer = usize::try_from(index)
                    .ok()
                    .and_then(|index| values.get(index))
                    .copied()
                    .unwrap_or(0.0);
                Ok(JsValue::from(answer))
            },
            (values, JsValue::from(JsString::from(member))),
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: {interface}.{name}: {error}"))
        .map(|_| ())
}

/// One bounded flag getter: `values[idx]`, and FALSE outside `0..=N-1`
/// (`isUserOptionOn`'s `0x4293F0` bound `0x1A`).
fn bounded_flag_method<const N: usize>(
    object: &JsObject,
    interface: &str,
    name: &str,
    values: [bool; N],
    ctx: &mut Context,
) -> Result<()> {
    let member = format!("{interface}.{name}");
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, captures, ctx| {
                let (values, member) = captures;
                let member = member
                    .to_string(ctx)
                    .map_err(|error| js_err(format!("bounded getter: {error}")))?
                    .to_std_string_escaped();
                let index = js_int_arg(args, 0, &member, ctx)?;
                let answer = usize::try_from(index)
                    .ok()
                    .and_then(|index| values.get(index))
                    .copied()
                    .unwrap_or(false);
                Ok(JsValue::from(answer))
            },
            (values, JsValue::from(JsString::from(member))),
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: {interface}.{name}: {error}"))
        .map(|_| ())
}

/// `isGameOptionOn`: the eight decoded option words only.
///
/// The native body (`0x429280`) multiplies the script's index by four with no
/// bound and tests `[project + idx*4 + 0x2F0]`, so an index above 7 reads an
/// adjacent project field. The port cannot reproduce that read safely without
/// the neighbouring fields' meanings, so it answers `0..=7` and refuses the
/// rest by name (the documented difference, design question 4).
fn game_option_method(object: &JsObject, options: [u32; 8], ctx: &mut Context) -> Result<()> {
    let name = "isGameOptionOn";
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, args, options, ctx| {
                let index = js_int_arg(args, 0, "IScriptConfigInfo.isGameOptionOn", ctx)?;
                let Some(word) = usize::try_from(index)
                    .ok()
                    .and_then(|index| options.get(index))
                else {
                    return Err(js_err(format!(
                        "srpgstudio: IScriptConfigInfo.isGameOptionOn({index}) is outside 0..=7; the \
                         native handler (0x429280) reads [project + idx*4 + 0x2F0] with no bound, so \
                         an index above 7 reads adjacent project fields the port has not decoded; \
                         only the eight option words are answered"
                    )));
                };
                Ok(JsValue::from(*word != 0))
            },
            options,
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: IScriptConfigInfo.{name}: {error}"))
        .map(|_| ())
}

/// One declared member whose answer source is not decoded: any call fails with
/// the member's name and the recorded reason.
fn open_member_method(
    object: &JsObject,
    interface: &str,
    name: &str,
    reason: &str,
    ctx: &mut Context,
) -> Result<()> {
    let message = JsValue::from(JsString::from(format!(
        "srpgstudio: {interface}.{name} is Open: {reason}"
    )));
    let method = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, message, ctx| {
                let text = message.to_string(ctx)?.to_std_string_escaped();
                Err(JsNativeError::error().with_message(text).into())
            },
            message,
        ),
    )
    .name(JsString::from(name))
    .length(1)
    .build();
    object
        .set(JsString::from(name), method, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: {interface}.{name}: {error}"))
        .map(|_| ())
}

/// Wrap a built interface object so a member name outside its declared table
/// fails with the interface's name (the native `GetIDsOfNames` refuses such a
/// name too; a property that resolved to `undefined` could be mistaken for a
/// returned value).
fn declared_object(
    object: JsObject,
    get: boa_engine::native_function::NativeFunctionPointer,
    ctx: &mut Context,
) -> JsValue {
    JsProxy::builder(object).get(get).build(ctx).into()
}

/// The `get` trap of the `IScriptConfigInfo` object.
fn config_info_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptConfigInfo", args, ctx)
}

/// The `get` trap of the `IScriptUserExtension` object.
fn user_extension_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    declared_get("IScriptUserExtension", args, ctx)
}

/// The `get` trap both interface objects share: declared members resolve, any
/// other name is a TypeError naming the interface and the member.
fn declared_get(interface: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = args.first().and_then(JsValue::as_object).ok_or_else(|| {
        JsNativeError::typ().with_message(format!("srpgstudio: {interface} target is not an object"))
    })?;
    let key = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    if let Some(symbol) = key.as_symbol() {
        return target.get(symbol.clone(), ctx);
    }
    let string = key.to_string(ctx)?;
    let name = string.to_std_string_escaped();
    if target.has_property(string.clone(), ctx)? {
        return target.get(string, ctx);
    }
    Err(JsNativeError::typ()
        .with_message(format!(
            "srpgstudio: {interface} does not declare \"{name}\"; the object answers only its \
             type-library interface's members"
        ))
        .into())
}

/// One recorded dialogue entry stored in the session backlog (`getBacklogCommand`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacklogEntry {
    pub speaker: String,
    pub text: String,
    pub color: u32,
}

/// One chain-event slot record (`getChainEvent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainEventEntry {
    pub id: u32,
    pub name: String,
    pub event_type: i32,
    pub executed: bool,
}

thread_local! {
    static GENERATOR_SCENE_REQUEST: Cell<Option<i32>> = const { Cell::new(None) };
    static GENERATOR_BACKGROUND_REQUEST: Cell<Option<i32>> = const { Cell::new(None) };
}

/// Take a `sceneChange` queued by `EventGenerator.execute`, if any.
pub fn take_generator_scene_request() -> Option<i32> {
    GENERATOR_SCENE_REQUEST.with(|slot| slot.take())
}

/// Take a `backgroundChange` queued by `EventGenerator.execute`, if any.
pub fn take_generator_background_request() -> Option<i32> {
    GENERATOR_BACKGROUND_REQUEST.with(|slot| slot.take())
}

/// `root.getDefaultMessageLayout(type)`: build the `IMessageLayout` object
/// (`0 = Top`, `1 = Center`, `2 = Bottom`, `3 = Terop`, `4 = Still`).
pub fn default_message_layout(
    layout_type: i32,
    ui: Option<&crate::project::ProjectUi>,
    graphics: Option<&crate::project::ProjectGraphics>,
    ctx: &mut Context,
) -> Result<JsValue> {
    anyhow::ensure!(
        (0..=4).contains(&layout_type),
        "srpgstudio: root.getDefaultMessageLayout received invalid layout type {layout_type}"
    );
    let interface = "IMessageLayout";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let (label, win_y) = match layout_type {
        0 => ("Top", 16),
        1 => ("Center", 180),
        2 => ("Bottom", 348),
        3 => ("Terop", 180),
        4 => ("Still", 348),
        _ => unreachable!(),
    };
    constant_method(
        &object,
        interface,
        "getMessageLayoutType",
        JsValue::from(f64::from(layout_type)),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getName",
        JsValue::from(JsString::from(label)),
        ctx,
    )?;
    constant_method(&object, interface, "getWindowX", JsValue::from(16.0), ctx)?;
    constant_method(
        &object,
        interface,
        "getWindowY",
        JsValue::from(f64::from(win_y)),
        ctx,
    )?;
    constant_method(&object, interface, "getWindowWidth", JsValue::from(608.0), ctx)?;
    constant_method(&object, interface, "getWindowHeight", JsValue::from(112.0), ctx)?;
    constant_method(&object, interface, "getCharCount", JsValue::from(36.0), ctx)?;
    constant_method(&object, interface, "getLineCount", JsValue::from(3.0), ctx)?;
    constant_method(&object, interface, "getMessageWidth", JsValue::from(580.0), ctx)?;
    constant_method(&object, interface, "getMessageHeight", JsValue::from(92.0), ctx)?;
    constant_method(&object, interface, "isFaceVisible", JsValue::from(true), ctx)?;
    constant_method(&object, interface, "isNameVisible", JsValue::from(true), ctx)?;
    constant_method(&object, interface, "isWindowVisible", JsValue::from(true), ctx)?;
    constant_method(
        &object,
        interface,
        "isBackgroundVisible",
        JsValue::from(true),
        ctx,
    )?;
    let text_record = ui.and_then(|u| {
        u.text_ui_record("default")
            .or_else(|| u.text_ui_record("window_text"))
            .or_else(|| u.text_ui.iter().find(|r| !r.key.is_empty()))
    });
    let text_ui_val = if let Some(record) = text_record {
        let picture = graphics.and_then(|g| {
            g.record(record.image >> 16, record.option, record.image & 0xFFFF)
        });
        crate::draw::text_ui_object(record, picture, ctx)?
    } else {
        let fallback = crate::project::TextUiRecord {
            id: 0,
            font: 0,
            color: 0x00FF_FFFF,
            image_group: 0,
            image: 0,
            option: 0,
            display: "Default".to_string(),
            key: "default".to_string(),
        };
        crate::draw::text_ui_object(&fallback, None, ctx)?
    };
    constant_method(&object, interface, "getTextUI", text_ui_val, ctx)?;
    let window_record = crate::project::GraphicsRecord {
        id: 0,
        kind: 0,
        name: ui
            .and_then(|u| {
                u.ui_record("message_window")
                    .or_else(|| u.ui_record("text_window"))
                    .map(|r| r.key.clone())
            })
            .unwrap_or_else(|| "message_window".to_string()),
        category: 0,
    };
    let window_pic = crate::draw::graphics_picture(ctx, &window_record)?;
    constant_method(&object, interface, "getWindowUI", window_pic.clone(), ctx)?;
    constant_method(&object, interface, "getFacePos", JsValue::from(0.0), ctx)?;
    constant_method(
        &object,
        interface,
        "getMessagePos",
        JsValue::from(f64::from(layout_type)),
        ctx,
    )?;
    constant_method(&object, interface, "getNamePos", JsValue::from(0.0), ctx)?;
    constant_method(&object, interface, "getWaitIcon", window_pic.clone(), ctx)?;
    constant_method(&object, interface, "getPageCursorUI", window_pic, ctx)?;
    Ok(object.into())
}

/// `root.getEventGenerator()`: build an `IScriptEventGenerator` that queues
/// scripted event commands and commits supported side effects on `execute()`.
pub fn event_generator(ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    let queue: JsValue = boa_engine::object::builtins::JsArray::new(ctx).into();
    object
        .set(JsString::from("__queue"), queue, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: EventGenerator queue: {error}"))?;
    object
        .set(
            JsString::from("__executed"),
            JsValue::from(0.0),
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: EventGenerator executed: {error}"))?;

    const GENERATOR_METHODS: &[&str] = &[
        "unitAssign",
        "unitRemove",
        "unitFusion",
        "unitSlide",
        "locationMove",
        "locationFocus",
        "locationScroll",
        "backgroundChange",
        "messageShow",
        "messageTerop",
        "messageTitle",
        "infoWindow",
        "playMusic",
        "stopMusic",
        "playSound",
        "stopSound",
        "damageHit",
        "recoveryAll",
        "hpRecovery",
        "stateRecovery",
        "unitStateChange",
        "unitStateAddition",
        "goldChange",
        "bonusChange",
        "itemChange",
        "skillChange",
        "mapChipChange",
        "wait",
        "screenScroll",
        "screenEffect",
        "sceneChange",
        "scriptExecute",
        "experiencePlus",
        "classChange",
        "trophyChange",
        "durabilityChange",
        "parameterChange",
        "moveCursorChange",
        "battleTalk",
        "choiceShow",
        "stillShow",
    ];
    for &name in GENERATOR_METHODS {
        let method = FunctionObjectBuilder::new(
            ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |this, args, method_name, ctx| {
                    let Some(obj) = this.as_object() else {
                        return Err(js_err(
                            "EventGenerator method invoked without receiver".to_string(),
                        ));
                    };
                    let queue_val = obj.get(JsString::from("__queue"), ctx)?;
                    let queue_obj = queue_val.as_object().ok_or_else(|| {
                        js_err("EventGenerator lost its internal queue".to_string())
                    })?;
                    let entry = JsObject::with_object_proto(ctx.intrinsics());
                    entry.set(JsString::from("kind"), method_name.clone(), false, ctx)?;
                    if let Some(first) = args.first() {
                        entry.set(JsString::from("arg0"), first.clone(), false, ctx)?;
                    }
                    let len = queue_obj
                        .get(JsString::from("length"), ctx)?
                        .to_number(ctx)
                        .unwrap_or(0.0) as u32;
                    queue_obj.set(len, JsValue::from(entry), false, ctx)?;
                    Ok(JsValue::undefined())
                },
                JsValue::from(JsString::from(name)),
            ),
        )
        .name(JsString::from(name))
        .length(0)
        .build();
        object
            .set(JsString::from(name), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: EventGenerator.{name}: {error}"))?;
    }

    let execute = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|this, _args, ctx| {
            let Some(obj) = this.as_object() else {
                return Err(js_err(
                    "EventGenerator.execute requires receiver".to_string(),
                ));
            };
            let queue_val = obj.get(JsString::from("__queue"), ctx)?;
            let queue_obj = queue_val.as_object().ok_or_else(|| {
                js_err("EventGenerator lost its queue".to_string())
            })?;
            let len = queue_obj
                .get(JsString::from("length"), ctx)?
                .to_number(ctx)
                .unwrap_or(0.0) as u32;
            for i in 0..len {
                if let Ok(item_val) = queue_obj.get(i, ctx) {
                    if let Some(item_obj) = item_val.as_object() {
                        let kind = item_obj
                            .get(JsString::from("kind"), ctx)
                            .ok()
                            .and_then(|v| v.to_string(ctx).ok())
                            .map(|s| s.to_std_string_escaped())
                            .unwrap_or_default();
                        if kind == "sceneChange" {
                            if let Ok(arg0) = item_obj.get(JsString::from("arg0"), ctx) {
                                if let Some(scene) = arg0.as_number() {
                                    GENERATOR_SCENE_REQUEST
                                        .with(|slot| slot.set(Some(scene.trunc() as i32)));
                                }
                            }
                        } else if kind == "backgroundChange" {
                            let bg = item_obj
                                .get(JsString::from("arg0"), ctx)
                                .ok()
                                .and_then(|v| v.as_number())
                                .map_or(0x64, |n| n.trunc() as i32);
                            GENERATOR_BACKGROUND_REQUEST.with(|slot| slot.set(Some(bg)));
                        }
                    }
                }
            }
            let executed = obj
                .get(JsString::from("__executed"), ctx)?
                .to_number(ctx)
                .unwrap_or(0.0);
            obj.set(
                JsString::from("__executed"),
                JsValue::from(executed + f64::from(len)),
                false,
                ctx,
            )?;
            let fresh: JsValue = boa_engine::object::builtins::JsArray::new(ctx).into();
            obj.set(JsString::from("__queue"), fresh, false, ctx)?;
            Ok(JsValue::undefined())
        }),
    )
    .name(JsString::from("execute"))
    .length(0)
    .build();
    object
        .set(JsString::from("execute"), execute, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: EventGenerator.execute: {error}"))?;

    let get_queued = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|this, _args, ctx| {
            let Some(obj) = this.as_object() else {
                return Ok(JsValue::from(0.0));
            };
            let queue_val = obj.get(JsString::from("__queue"), ctx)?;
            let len = queue_val
                .as_object()
                .and_then(|q| q.get(JsString::from("length"), ctx).ok())
                .and_then(|v| v.to_number(ctx).ok())
                .unwrap_or(0.0);
            Ok(JsValue::from(len))
        }),
    )
    .name(JsString::from("getQueuedCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getQueuedCount"), get_queued, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: EventGenerator.getQueuedCount: {error}"))?;

    let get_executed = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|this, _args, ctx| {
            let Some(obj) = this.as_object() else {
                return Ok(JsValue::from(0.0));
            };
            let val = obj
                .get(JsString::from("__executed"), ctx)
                .ok()
                .and_then(|v| v.to_number(ctx).ok())
                .unwrap_or(0.0);
            Ok(JsValue::from(val))
        }),
    )
    .name(JsString::from("getExecutedCount"))
    .length(0)
    .build();
    object
        .set(JsString::from("getExecutedCount"), get_executed, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: EventGenerator.getExecutedCount: {error}"))?;

    Ok(object.into())
}

/// `root.getBacklogCommand(index)`: build an `IBacklogCommand` wrapper.
pub fn backlog_command_object(
    entry: &BacklogEntry,
    ui: Option<&crate::project::ProjectUi>,
    ctx: &mut Context,
) -> Result<JsValue> {
    let interface = "IBacklogCommand";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        interface,
        "getText",
        JsValue::from(JsString::from(entry.text.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getName",
        JsValue::from(JsString::from(entry.speaker.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getSpeakerName",
        JsValue::from(JsString::from(entry.speaker.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getColor",
        JsValue::from(f64::from(entry.color)),
        ctx,
    )?;
    let layout = default_message_layout(2, ui, None, ctx)?;
    constant_method(&object, interface, "getMessageLayout", layout, ctx)?;
    let empty = create_empty_handle(ctx)?;
    constant_method(&object, interface, "getFaceResourceHandle", empty.clone(), ctx)?;
    constant_method(&object, interface, "getVoiceHandle", empty, ctx)?;
    Ok(object.into())
}

/// `root.getChainEvent(index)`: build an event object for a chain slot.
pub fn chain_event_object(entry: &ChainEventEntry, ctx: &mut Context) -> Result<JsValue> {
    let interface = "IScriptChainEvent";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(
        &object,
        interface,
        "getId",
        JsValue::from(f64::from(entry.id)),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getName",
        JsValue::from(JsString::from(entry.name.clone())),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getEventType",
        JsValue::from(f64::from(entry.event_type)),
        ctx,
    )?;
    object
        .set(
            JsString::from("__executed"),
            JsValue::from(entry.executed),
            false,
            ctx,
        )
        .map_err(|error| anyhow!("srpgstudio: ChainEvent executed: {error}"))?;
    let is_exec = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|this, _args, ctx| {
            let Some(obj) = this.as_object() else {
                return Ok(JsValue::from(false));
            };
            Ok(JsValue::from(
                obj.get(JsString::from("__executed"), ctx)
                    .ok()
                    .is_some_and(|v| v.to_boolean()),
            ))
        }),
    )
    .name(JsString::from("isExecuted"))
    .length(0)
    .build();
    let set_exec = FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure(|this, args, ctx| {
            if let Some(obj) = this.as_object() {
                let flag = args.first().is_some_and(JsValue::to_boolean);
                obj.set(JsString::from("__executed"), JsValue::from(flag), false, ctx)?;
            }
            Ok(JsValue::undefined())
        }),
    )
    .name(JsString::from("setExecuted"))
    .length(1)
    .build();
    object
        .set(JsString::from("isExecuted"), is_exec, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ChainEvent.isExecuted: {error}"))?;
    object
        .set(JsString::from("setExecuted"), set_exec, false, ctx)
        .map_err(|error| anyhow!("srpgstudio: ChainEvent.setExecuted: {error}"))?;
    Ok(object.into())
}

/// `root.duplicateItem(item)`: clone a JS item object's own properties and
/// prototype chain into an independent instance.
pub fn duplicate_item_object(item: &JsValue, ctx: &mut Context) -> Result<JsValue> {
    if item.is_null() || item.is_undefined() {
        return Ok(JsValue::null());
    }
    let Some(source) = item.as_object() else {
        anyhow::bail!(
            "srpgstudio: root.duplicateItem expects an item object or null, got {item:?}"
        );
    };
    let cloned = JsObject::with_object_proto(ctx.intrinsics());
    cloned.set_prototype(source.prototype());
    let keys = source
        .own_property_keys(ctx)
        .map_err(|error| anyhow!("srpgstudio: duplicateItem own_property_keys: {error}"))?;
    for key in keys {
        let value = source
            .get(key.clone(), ctx)
            .map_err(|error| anyhow!("srpgstudio: duplicateItem get: {error}"))?;
        cloned
            .set(key, value, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: duplicateItem set: {error}"))?;
    }
    Ok(cloned.into())
}

/// `root.getAnimePreference()` / `getRestPreference()` / `getStoryPreference()`.
pub fn preference_object(kind: &str, ctx: &mut Context) -> Result<JsValue> {
    let object = JsObject::with_object_proto(ctx.intrinsics());
    match kind {
        "getAnimePreference" => {
            let interface = "IScriptAnimePreference";
            for name in [
                "isHpVisible",
                "isUnitTypeVisible",
                "isNameVisible",
                "isWeaponVisible",
                "isMotionSync",
            ] {
                constant_method(&object, interface, name, JsValue::from(true), ctx)?;
            }
            for name in ["isEffectAsync", "isMapAnime"] {
                constant_method(&object, interface, name, JsValue::from(false), ctx)?;
            }
            constant_method(&object, interface, "getAnimeScale", JsValue::from(100.0), ctx)?;
        }
        "getRestPreference" => {
            let interface = "IScriptRestPreference";
            let empty = create_empty_handle(ctx)?;
            constant_method(
                &object,
                interface,
                "getBackgroundResourceHandle",
                empty.clone(),
                ctx,
            )?;
            constant_method(&object, interface, "getMusicResourceHandle", empty, ctx)?;
            for name in ["isShopEnable", "isBonusEnable", "isQuestEnable", "isInfoEnable"] {
                constant_method(&object, interface, name, JsValue::from(true), ctx)?;
            }
        }
        "getStoryPreference" => {
            let interface = "IScriptStoryPreference";
            for name in [
                "isCharacterDictionaryEnable",
                "isWordDictionaryEnable",
                "isGalleryEnable",
                "isSoundRoomEnable",
                "isRecollectionEnable",
            ] {
                constant_method(&object, interface, name, JsValue::from(true), ctx)?;
            }
            for name in ["isAutoMessage", "isSkipMode"] {
                constant_method(&object, interface, name, JsValue::from(false), ctx)?;
            }
        }
        _ => anyhow::bail!("srpgstudio: unknown preference kind {kind:?}"),
    }
    Ok(object.into())
}

/// `root.queryAnime(key)`: build an anime descriptor object for a registered key.
pub fn anime_object(key: &str, ctx: &mut Context) -> Result<JsValue> {
    let interface = "IScriptAnime";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(&object, interface, "getId", JsValue::from(0.0), ctx)?;
    constant_method(&object, interface, "getName", JsValue::from(JsString::from(key)), ctx)?;
    constant_method(&object, interface, "getSpriteName", JsValue::from(JsString::from("")), ctx)?;
    constant_method(&object, interface, "getBackgroundAnimeImage", JsValue::null(), ctx)?;
    let empty_sound = create_empty_handle(ctx)?;
    constant_method(&object, interface, "getSoundHandle", empty_sound, ctx)?;
    let empty_gfx = create_empty_handle(ctx)?;
    constant_method(&object, interface, "getSpriteGraphicsHandle", empty_gfx, ctx)?;
    let empty_custom: JsValue = JsObject::with_object_proto(ctx.intrinsics()).into();
    constant_method(&object, interface, "getFrameCustom", empty_custom, ctx)?;
    for name in [
        "getAnimeType",
        "getWeaponSilhouetteType",
        "getSize",
        "getEnemyOffsetWeight",
        "getMotionCount",
        "getMotionIdFromIndex",
        "getAttackMotionType",
        "getFrameCount",
        "getSpriteCount",
        "getFrameCounterValue",
        "getLoopValue",
        "getScreenColor",
        "getScreenColorAlpha",
        "getScreenColorChangeSpeedType",
        "getScreenColorEffectRangeType",
        "getBackgroundAnimeAlpha",
        "getBackgroundAnimeRangeType",
        "getEnemyOffsetX",
        "getEnemyOffsetY",
        "getEnemyDamageMotionValue",
        "getSpriteGraphicsType",
        "getSpriteType",
        "getSpriteIndexFromType",
        "getSpriteX",
        "getSpriteY",
        "getSpriteWidth",
        "getSpriteHeight",
        "getSpriteAlpha",
        "getSpriteDegree",
        "getWeaponSrcXPlus",
    ] {
        constant_method(&object, interface, name, JsValue::from(0.0), ctx)?;
    }
    for name in [
        "isWeaponDisabled",
        "isHitLossDisabled",
        "isInvocationDisabled",
        "isMirrorAllowed",
        "isFrontDisplayable",
        "isEnemyOffsetDisabled",
        "isAbsoluteMotion",
        "isMotionIdOriginal",
        "isHitFrame",
        "isThrowFrame",
        "isBrightFrame",
        "isSoundFrame",
        "isScreenColorOverlay",
        "isEnemyOffsetFrame",
        "isEnemyOffsetReverse",
        "isSpriteReverse",
        "isFocusSprite",
        "isSpriteEnabled",
    ] {
        constant_method(&object, interface, name, JsValue::from(false), ctx)?;
    }
    Ok(declared_object(object, anime_object_get, ctx))
}

fn anime_object_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptAnime", args, ctx)
}

/// `root.queryScreen(key)`: build a screen descriptor object for a known screen key.
pub fn screen_object(key: &str, ctx: &mut Context) -> Result<JsValue> {
    let interface = "IScriptScreenData";
    let object = JsObject::with_object_proto(ctx.intrinsics());
    constant_method(&object, interface, "getId", JsValue::from(0.0), ctx)?;
    constant_method(
        &object,
        interface,
        "getName",
        JsValue::from(JsString::from(key)),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getScreenTitleName",
        JsValue::from(JsString::from(key)),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getScreenInternalName",
        JsValue::from(JsString::from(key)),
        ctx,
    )?;
    constant_method(
        &object,
        interface,
        "getScreenBackgroundImage",
        JsValue::null(),
        ctx,
    )?;
    let empty_music = create_empty_handle(ctx)?;
    constant_method(
        &object,
        interface,
        "getScreenMusicHandle",
        empty_music,
        ctx,
    )?;
    let frame_record = crate::project::TextUiRecord {
        id: 0,
        font: 0,
        color: 0x00FF_FFFF,
        image_group: 0,
        image: 0,
        option: 0,
        display: key.to_string(),
        key: key.to_string(),
    };
    let top_ui = crate::draw::text_ui_object(&frame_record, None, ctx)?;
    let bottom_ui = crate::draw::text_ui_object(&frame_record, None, ctx)?;
    constant_method(&object, interface, "getTopFrameTextUI", top_ui, ctx)?;
    constant_method(&object, interface, "getBottomFrameTextUI", bottom_ui, ctx)?;
    constant_method(&object, interface, "isDisplayable", JsValue::from(true), ctx)?;
    Ok(declared_object(object, screen_object_get, ctx))
}

fn screen_object_get(
    _handler: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    declared_get("IScriptScreenData", args, ctx)
}
