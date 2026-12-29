use crate::{
    expression::{self, Value},
    program::{self, Instruction, Program},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
mod arrays;
mod banks;
mod checkpoint;
mod context;
pub use context::{ExecutionContext, ThreadKind};

/// Every object kind the reader factory declares (6E6AD0). The save/restore
/// coverage matrix is derived from this list: a kind the factory can declare
/// but restore cannot rebuild would silently drop saved fields, so both sides
/// read the same set.
pub(crate) const DECLARED_KINDS: &[&str] = &[
    "int", "str", "obj", "null", "img", "msg", "btn", "bar", "simg", "sbtn", "file",
    "list", "table", "theora", "timer", "sys", "dat", "sdat", "snd", "dsnd", "eff",
    "scsr", "csr", "log", "cam", "camex", "rep", "path", "mdat", "tdat", "slog",
    "flog", "math", "cfg", "misc", "inp", "skey", "clip", "dlgs", "reg", "twitter",
    "ppngpool", "ext",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Frame {
    pub path: String,
    pub pc: usize,
    ///Native reader file remains stable while imported library code executes.
    #[serde(default)]
    pub reader_path: String,
    #[serde(default)]
    pub call_label: String,
    ///6E98CC records the caller's active label in the return block; named
    ///ret searches this destination, not the called routine's entry label.
    #[serde(default)]
    pub return_label: String,
    ///Original subr captures only the native result banks, not all globals.
    #[serde(default)]
    pub call_results: Option<BTreeMap<String, Value>>,
    ///Native routine+12 owns its16 selected objects independently of calls.
    #[serde(default)]
    pub selection: Vec<String>,
    pub locals: BTreeMap<String, Value>,
    pub loops: BTreeSet<usize>,
    pub cases: Vec<(Value, bool, usize)>,
    pub inline: bool,
    pub arrays: BTreeMap<String, usize>,
    pub array_types: BTreeMap<String, String>,
    #[serde(default)]
    pub array_shapes: BTreeMap<String, Vec<usize>>,
    pub thread: ThreadKind,
    pub source_thread: Option<ThreadKind>,
    /// Cross-thread calls restore the invoking thread's selected object.
    pub return_scope: Option<String>,
}
struct IncludePath {
    frames: Vec<(String, usize)>,
    crosses_once: bool,
}

pub struct Machine {
    pub programs: BTreeMap<String, Arc<Program>>,
    pub frame: Frame,
    pub stack: Vec<Frame>,
    pub globals: BTreeMap<String, Value>,
    pub object_types: BTreeMap<String, String>,
    pub arrays: BTreeMap<String, usize>,
    pub array_types: BTreeMap<String, String>,
    pub array_shapes: BTreeMap<String, Vec<usize>>,
    system_bank: banks::ValueBank,
    shared_bank: banks::ValueBank,
    initial_bank: banks::ValueBank,
    pub scope: String,
    pub executed: u64,
    next_object: u32,
    transient: BTreeSet<String>,
    /// Undeclared `\garr` names already reported; answering zero extents is a
    /// compatibility choice, not something to log on every loop iteration.
    undeclared_arrays_warned: BTreeSet<String>,
    next_transient: u64,
    suspended_game: Option<ExecutionContext>,
    /// Armed around a single native/object instruction so the first result-bank
    /// write clears all three result banks (`ResultStr`/`ResultInt`/`ResultObj`)
    /// before populating the command's outputs, matching native `ClearResult`.
    pending_result_clear: bool,
}
impl Machine {
    pub fn new(programs: BTreeMap<String, Arc<Program>>, entry: &str) -> Result<Self> {
        let path = program::canonical(entry)?;
        let p = programs.get(&path).context("QLIE startup.s missing")?;
        let pc = p
            .labels
            .get("@@top")
            .or_else(|| p.labels.get("@@!top"))
            .copied()
            .unwrap_or(0);
        let mut m = Self {
            programs,
            frame: Frame {
                reader_path: path.clone(),
                call_label: "@@top".into(),
                path,
                pc,
                ..Default::default()
            },
            stack: Vec::new(),
            globals: BTreeMap::new(),
            object_types: BTreeMap::new(),
            arrays: BTreeMap::new(),
            array_types: BTreeMap::new(),
            array_shapes: BTreeMap::new(),
            system_bank: Default::default(),
            shared_bank: Default::default(),
            initial_bank: Default::default(),
            scope: String::new(),
            executed: 0,
            next_object: 0,
            transient: BTreeSet::new(),
            undeclared_arrays_warned: BTreeSet::new(),
            next_transient: 0,
            suspended_game: None,
            pending_result_clear: false,
        };
        //6E460F..6E4738: general banks have16 slots, callback/subroutine
        //banks4. These extents are observable through native garr/sarr.
        for (prefix, count) in [
            ("resultint", 16),
            ("resultstr", 16),
            ("resultobj", 16),
            ("resultbtnstr", 4),
            ("resultbtnint", 4),
            ("resultsubstr", 4),
            ("resultsubint", 4),
        ] {
            m.arrays.insert(prefix.into(), count);
            m.array_types.insert(
                prefix.into(),
                if prefix.ends_with("str") {
                    "str"
                } else if prefix == "resultobj" {
                    "obj"
                } else {
                    "int"
                }
                .into(),
            );
            for n in 0..count {
                m.globals.insert(
                    format!("{prefix}[{n}]"),
                    if prefix.ends_with("str") {
                        Value::Text(String::new())
                    } else {
                        Value::Int(0)
                    },
                );
            }
        }
        for builtin in [
            "sys", "cfg", "skey", "inp", "dat", "sdat", "mdat", "eff", "rep", "log", "flog", "llog",
            "misc", "math", "cam", "camex", "dlgs", "tdat", "path", "csr", "scsr", "clip", "reg",
            "twitter", "ppngpool", "ext", "show",
        ] {
            m.globals
                .insert(builtin.into(), Value::Text(builtin.into()));
            m.object_types.insert(builtin.into(), builtin.into());
        }
        for prefix in ["snd", "dsnd", "ssnd"] {
            m.arrays.insert(prefix.into(), 64);
            m.array_types.insert(prefix.into(), "snd".into());
            for n in 0..64 {
                let key = format!("{prefix}[{n}]");
                m.globals.insert(key.clone(), Value::Text(key.clone()));
                m.object_types.insert(key, "snd".into());
            }
        }
        for name in context::CONTEXT_BUILTINS {
            m.object_types
                .insert(format!("system/{name}"), (*name).into());
        }
        m.globals.insert("resultbtnobj".into(), Value::Int(0));
        m.globals.insert("resultstopint".into(), Value::Int(0));
        m.globals.insert("resultclkint".into(), Value::Int(0));
        m.globals.insert("resultbtn".into(), Value::Int(0));
        // Native TImoScript.Initialize constant registration (not host keycodes).
        for (name, value) in [
            ("_lkMinimize", 1),
            ("_lkScreen", 2),
            ("_lkSave", 4),
            ("_lkLoad", 8),
            ("_lkConfig", 16),
            ("_lkLog", 32),
            ("_lkView", 64),
            ("_lkAuto", 128),
            ("_lkSkip", 256),
            ("_lkJump", 512),
            ("_lkMenu", 1024),
            ("_lkReset", 2048),
            ("_stSE", 0),
            ("_stBGM", 1),
            ("_stVOICE", 2),
            //6E4E0A..6E4F05 initialize the public names, independently of
            //the numeric animation-key dispatch at5CFB7C.
            ("_mmStep", 0),
            ("_mmLinear", 1),
            ("_mmOutQuart", 3),
            ("_mmInQuart", 4),
            ("_mmOutInQuart", 7),
            ("_mmInOutQuart", 8),
            ("_mmSquare", 12),
            ("_mmTriangle", 13),
            ("_mmSin", 14),
            ("_mmOutElastic", 15),
            ("_mmInElastic", 16),
            ("_mmOutBack", 17),
            ("_mmInBack", 18),
            ("_mmOutBounce", 19),
            ("_mmInBounce", 20),
            ("_mmDivide", 21),
        ] {
            m.globals
                .insert(name.to_ascii_lowercase(), Value::Int(value));
        }
        // Native TImoScript.Initialize also registers the reserved save slot
        // names. `backup/main.s` reads `_BackUpSaveFilename` before any game
        // script declares or assigns it; a missing native constant aborts the
        // whole VM at boot.
        for (name, value) in [
            ("_SelectSaveFilename", "SelectSaveData.svd"),
            ("_BackUpSaveFilename", "BackUpSaveData.svd"),
            ("_QuickSaveFilename", "QuickSaveData.svd"),
        ] {
            m.globals
                .insert(name.to_ascii_lowercase(), Value::Text(value.into()));
        }
        // Each native calculator registers its own builtins before System's
        // shared (svar) bank is linked to Game's; gvar remains per-thread.
        m.system_bank = banks::ValueBank {
            values: m.globals.clone(),
            arrays: m.arrays.clone(),
            array_types: m.array_types.clone(),
            array_shapes: m.array_shapes.clone(),
        };
        m.initial_bank = m.system_bank.clone();
        Ok(m)
    }
    pub fn current(&self) -> Result<Option<Instruction>> {
        Ok(self
            .programs
            .get(&self.frame.path)
            .context("QLIE current module")?
            .code
            .get(self.frame.pc)
            .cloned())
    }
    pub fn value(&self, name: &str) -> Result<Value> {
        let name = self.indexed_key(&self.frame, &name.to_ascii_lowercase())?;
        if let Some(value) = self.frame.locals.get(&name) {
            return Ok(value.clone());
        }
        if self.frame.arrays.get(&name).is_some_and(|count| *count > 0) {
            if let Some(value) = self.frame.locals.get(&format!("{name}[0]")) {
                return Ok(value.clone());
            }
        }
        if let Some(id) = Self::context_builtin(&name, self.source_thread_kind()) {
            return Ok(Value::Text(id));
        }
        if let Some(value) = self.global_value(&name) {
            return Ok(value.clone());
        }
        if self
            .global_array_extent(&name)
            .is_some_and(|count| count > 0)
        {
            if let Some(value) = self.global_value(&format!("{name}[0]")) {
                return Ok(value.clone());
            }
        }
        if name.starts_with("paramstr[") {
            return Ok(Value::Text(String::new()));
        }
        if name.starts_with("paramint[") {
            return Ok(Value::Int(0));
        }
        match name.as_str() {
            "true" => Ok(Value::Int(1)),
            // TImoScript.Initialize registers #quot as a string constant.
            "#quot" => Ok(Value::Text("\"".into())),
            "false" | "null" | "nil" => Ok(Value::Int(0)),
            "self" => Ok(Value::Text(self.reader_path().to_owned())),
            "selffilename" | "selffilepath" => {
                // Generated ET/NT commands execute in their lexical reader;
                // their temporary module names are not native script files.
                let reader = if self.transient.contains(self.reader_path()) {
                    self.stack
                        .iter()
                        .rev()
                        .map(Self::frame_reader_path)
                        .find(|path| !self.transient.contains(*path))
                        .unwrap_or_else(|| self.reader_path())
                } else {
                    self.reader_path()
                };
                Ok(Value::Text(if name == "selffilepath" {
                    reader
                        .rsplit_once('/')
                        .map(|(path, _)| format!("{path}/"))
                        .unwrap_or_default()
                } else {
                    reader.to_owned()
                }))
            }
            "selfthreadname" => Ok(Value::Text(self.thread_kind().native_name().into())),
            _ => bail!("undefined QLIE variable {name}"),
        }
    }
    pub fn eval(&self, s: &str) -> Result<Value> {
        if s.trim().is_empty() {
            return Ok(Value::Text(String::new()));
        }
        expression::evaluate(s, |name| self.value(name))
    }
    /// Native 6E9000: a raw `@@...` label argument (length > 2, starting with
    /// `@@`) bypasses the expression calculator and is returned verbatim, so
    /// label names containing operator characters such as `-` (e.g. `@@a-b@`
    /// or `@@a-b`) are never tokenized as arithmetic. Variables, quoted
    /// literals, concatenations, and empty/`@@` inputs evaluate normally.
    pub fn eval_label(&self, s: &str) -> Result<String> {
        let trimmed = s.trim();
        if trimmed.starts_with("@@") && trimmed.len() > 2 {
            return Ok(trimmed.to_owned());
        }
        Ok(self.eval(s)?.text())
    }
    pub(crate) fn call_parameter(&self, s: &str) -> Result<Value> {
        // Native call parameters enable plain-string mode in Calculation.
        // Defined variables and expressions still evaluate normally. A bare
        // literal stays a raw token (6DE63C type 4): ParamStr keeps its text
        // ("00"), ParamInt its StrToIntDef value.
        let token = s.trim();
        if token.starts_with("@@") && token.len() > 2 {
            return Ok(Value::Text(token.to_owned()));
        }
        if !token.is_empty()
            && (token.bytes().all(|b| b.is_ascii_digit())
                || token.strip_prefix('$').is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return Ok(Value::Text(token.to_owned()));
        }
        if token.is_empty() {
            return Ok(Value::Text(String::new()));
        }
        match expression::evaluate_checked(s, |name| self.value(name)) {
            Ok(value) => Ok(value),
            Err(_) => Ok(Value::Text(s.to_owned())),
        }
    }
    /// Execute generated native commands in the caller's local scope. Only
    /// this temporary command stream is owned here; image/text work remains
    /// with the normal semantic adapter and shared services.
    pub fn inject(&mut self, source: &str, bindings: BTreeMap<String, Value>) -> Result<()> {
        ensure!(
            source.len() <= 1024 * 1024 && self.transient.len() < 256,
            "QLIE dynamic command budget"
        );
        self.next_transient = self
            .next_transient
            .checked_add(1)
            .context("QLIE dynamic command id")?;
        let directory = self
            .frame
            .path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or("");
        let name = if directory.is_empty() {
            format!("__qlie_eval_{}.s", self.next_transient)
        } else {
            format!("{directory}/__qlie_eval_{}.s", self.next_transient)
        };
        let mut program = Program::parse_inline(&name, source)?;
        program.labels.insert("@@top".into(), 0);
        program.includes.push(self.frame.path.clone());
        for ins in &mut program.code {
            ins.preprocess = false;
        }
        let reader_path = self.reader_path().to_owned();
        let selection = self.frame.selection.clone();
        let call_label = self.frame.call_label.clone();
        let arrays = self.frame.arrays.clone();
        let array_types = self.frame.array_types.clone();
        let array_shapes = self.frame.array_shapes.clone();
        let mut locals = self.frame.locals.clone();
        locals.extend(bindings);
        self.programs.insert(name.clone(), Arc::new(program));
        self.transient.insert(name.clone());
        if let Err(error) = self.jump("@@top", Some(&name), Some(vec![]), false) {
            self.transient.remove(&name);
            self.programs.remove(&name);
            return Err(error);
        }
        self.frame.locals = locals;
        self.frame.reader_path = reader_path;
        self.frame.selection = selection;
        self.frame.call_label = call_label;
        self.scope = self.frame.selection.first().cloned().unwrap_or_default();
        self.frame.arrays = arrays;
        self.frame.array_types = array_types;
        self.frame.array_shapes = array_shapes;
        self.frame.inline = true;
        Ok(())
    }
    pub fn key(&self, s: &str) -> Result<String> {
        let s = s.trim();
        if let Some((name, tail)) = s.split_once('[') {
            let index = tail.strip_suffix(']').context("QLIE array name")?;
            let indices = program::arguments(index)?
                .iter()
                .map(|part| {
                    if part.is_empty() {
                        Ok("0".into())
                    } else {
                        self.eval(part)?.integer().map(|v| v.to_string())
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            self.indexed_key(
                &self.frame,
                &format!("{}[{}]", name.to_ascii_lowercase(), indices.join(",")),
            )
        } else {
            Ok(s.to_ascii_lowercase())
        }
    }
    /// Native calculator declarations have a first element even when their
    /// source omitted array syntax. `scalar[0]` addresses that same cell; it
    /// must not create a new array or bypass an actual local array binding.
    fn canonical_binding_key(&self, frame: &Frame, name: &str) -> String {
        let Some(base) = name.strip_suffix("[0]") else {
            return name.into();
        };
        if frame.locals.contains_key(name) {
            return name.into();
        }
        if frame.locals.contains_key(base) {
            return base.into();
        }
        if frame.arrays.contains_key(base) {
            return name.into();
        }
        if self.global_value_for(frame.thread, name).is_some() {
            return name.into();
        }
        if self.global_value_for(frame.thread, base).is_some() {
            return base.into();
        }
        name.into()
    }
    pub fn assign(&mut self, name: &str, value: Value) -> Result<()> {
        let mut key = self.key(name)?;
        if !self.frame.locals.contains_key(&key)
            && (self.frame.arrays.get(&key).is_some_and(|count| *count > 0)
                || (!self.global_contains(&key)
                    && self
                        .global_array_extent(&key)
                        .is_some_and(|count| count > 0)))
        {
            key = format!("{key}[0]");
        }
        ensure!(
            self.frame.locals.contains_key(&key) || self.global_contains(&key),
            "assignment to undefined QLIE variable {key}"
        );
        //532DA0 preserves the destination declaration kind before storing a
        //calculator record. This applies to scalar cells as well as arrays.
        let base = key.split_once('[').map_or(key.as_str(), |(base, _)| base);
        let kind = if self.frame.locals.contains_key(&key) {
            self.frame.array_types.get(base)
        } else {
            self.global_array_kind(base)
        };
        let value = match kind.map(String::as_str) {
            Some("int") => Value::Int(value.integer()?),
            Some("str") => Value::Text(value.text()),
            _ => value,
        };
        if self.frame.locals.contains_key(&key) {
            self.frame.locals.insert(key, value);
        } else {
            self.set_global_value(key, value);
        }
        Ok(())
    }
    /// Native `ClearResult` resets all 16 slots of `ResultStr`, `ResultInt`,
    /// and `ResultObj` on the active thread before a query writes its outputs.
    pub fn clear_results(&mut self) {
        self.pending_result_clear = false;
        let globals = self.thread_globals_mut();
        for index in 0..16 {
            globals.insert(format!("resultstr[{index}]"), Value::Text(String::new()));
            globals.insert(format!("resultint[{index}]"), Value::Int(0));
            globals.insert(format!("resultobj[{index}]"), Value::Int(0));
        }
    }
    pub fn arm_result_clear(&mut self) {
        self.pending_result_clear = true;
    }
    pub fn disarm_result_clear(&mut self) {
        self.pending_result_clear = false;
    }
    fn flush_result_clear(&mut self) {
        if self.pending_result_clear {
            self.clear_results();
        }
    }
    pub fn result(&mut self, n: usize, value: Value) {
        self.flush_result_clear();
        let prefix = if matches!(value, Value::Text(_)) {
            "resultstr"
        } else {
            "resultint"
        };
        self.thread_globals_mut()
            .insert(format!("{prefix}[{n}]"), value);
    }
    pub fn result_text(&mut self, n: usize, value: impl Into<String>) {
        self.flush_result_clear();
        self.thread_globals_mut()
            .insert(format!("resultstr[{n}]"), Value::Text(value.into()));
    }
    pub fn result_obj(&mut self, n: usize, value: Value) {
        self.flush_result_clear();
        self.thread_globals_mut()
            .insert(format!("resultobj[{n}]"), value);
    }
    pub fn cal(&mut self, source: &str) -> Result<()> {
        for assignment in program::arguments(source)? {
            if assignment.trim().is_empty() {
                continue;
            }
            if let Some(name) = assignment.strip_suffix("++") {
                let n = self.eval(name)?.integer()?.wrapping_add(1);
                self.assign(name, Value::Int(n))?;
            } else if let Some(name) = assignment.strip_suffix("--") {
                let n = self.eval(name)?.integer()?.wrapping_sub(1);
                self.assign(name, Value::Int(n))?;
            } else {
                let Some((name, expr)) = assignment_parts(&assignment) else {
                    let value = self.eval(&assignment)?;
                    self.result(0, value);
                    continue;
                };
                let value = self.eval(expr)?;
                self.assign(name, value)?;
            }
        }
        Ok(())
    }
    fn declare(&mut self, op: &str, args: &[String]) -> Result<()> {
        let kind = args
            .first()
            .context("QLIE variable type")?
            .to_ascii_lowercase();
        ensure!(
            //6E6AD0's original built-in factory is also available to
            //declarations, not just startup's pre-created managers.
            DECLARED_KINDS.contains(&kind.as_str()),
            "unsupported QLIE variable type {kind}"
        );
        let global = op != "var";
        for declaration in &args[1..] {
            let (name, count) = if let Some((base, tail)) = declaration.split_once('[') {
                let shape = self
                    .eval_array_shape(tail.strip_suffix(']').context("QLIE array declaration")?)?;
                let count = Self::array_element_count(&shape)?;
                let name = base.to_ascii_lowercase();
                if op == "var" {
                    self.frame.array_shapes.insert(name.clone(), shape);
                } else if op == "svar" {
                    self.shared_bank.array_shapes.insert(name.clone(), shape);
                } else if self.thread_kind() == ThreadKind::System {
                    self.system_bank.array_shapes.insert(name.clone(), shape);
                } else {
                    self.array_shapes.insert(name.clone(), shape);
                }
                (name, Some(count))
            } else {
                (declaration.to_ascii_lowercase(), None)
            };
            //The existing serialized type map also retains scalar types.
            //Native scalars own element0; omitting array syntax must not erase
            //their int/str/obj declaration or make later assignment dynamic.
            if global {
                let types = if op == "svar" {
                    &mut self.shared_bank.array_types
                } else if self.thread_kind() == ThreadKind::System {
                    &mut self.system_bank.array_types
                } else {
                    &mut self.array_types
                };
                types.entry(name.clone()).or_insert_with(|| kind.clone());
            } else {
                self.frame.array_types.entry(name.clone()).or_insert_with(|| kind.clone());
            }
            if let Some(n) = count {
                if global {
                    if op == "svar" {
                        self.shared_bank.arrays.insert(name.clone(), n);
                        self.shared_bank
                            .array_types
                            .insert(name.clone(), kind.clone());
                    } else if self.thread_kind() == ThreadKind::System {
                        self.system_bank.arrays.insert(name.clone(), n);
                        self.system_bank
                            .array_types
                            .insert(name.clone(), kind.clone());
                    } else {
                        self.arrays.insert(name.clone(), n);
                        self.array_types.insert(name.clone(), kind.clone());
                    }
                } else {
                    self.frame.arrays.insert(name.clone(), n);
                    self.frame.array_types.insert(name.clone(), kind.clone());
                }
            }
            for i in 0..count.unwrap_or(1) {
                let key = if count.is_some() {
                    format!("{name}[{i}]")
                } else {
                    name.clone()
                };
                if (if global {
                    if op == "svar" {
                        &self.shared_bank.values
                    } else {
                        self.thread_globals()
                    }
                } else {
                    &self.frame.locals
                })
                .contains_key(&key)
                {
                    continue;
                }
                ensure!(
                    self.globals.len()
                        + self.system_bank.values.len()
                        + self.shared_bank.values.len()
                        + self.frame.locals.len()
                        < 131072,
                    "QLIE variable count limit"
                );
                let value = match kind.as_str() {
                    "int" => Value::Int(0),
                    "str" | "obj" => Value::Text(String::new()),
                    _ => {
                        self.next_object = self
                            .next_object
                            .checked_add(1)
                            .context("QLIE object identity exhausted")?;
                        let id = format!("object/{}", self.next_object);
                        self.object_types.insert(id.clone(), kind.clone());
                        Value::Text(id)
                    }
                };
                if global {
                    if op == "svar" {
                        self.shared_bank.values.insert(key, value);
                    } else {
                        self.thread_globals_mut().insert(key, value);
                    }
                } else {
                    self.frame.locals.insert(key, value);
                }
            }
        }
        Ok(())
    }
    pub fn frame_reader_path(frame: &Frame) -> &str {
        if frame.reader_path.is_empty() {
            &frame.path
        } else {
            &frame.reader_path
        }
    }
    pub fn reader_path(&self) -> &str {
        Self::frame_reader_path(&self.frame)
    }
    /// 703B9C TImoPath self-path callback: ExtractFilePath of the reader's
    /// current file (6BC87C). Jumping into an included library label seeks
    /// the reader to that file (6BC830), so this is the executing code's file
    /// rather than the file that first opened the reader.
    pub fn source_code_path(&self) -> &str {
        if self.thread_kind() == ThreadKind::System && self.source_thread_kind() == ThreadKind::Game
        {
            if let Some(game) = &self.suspended_game {
                return &game.frame.path;
            }
        }
        &self.frame.path
    }
    pub fn resolve_file(&self, file: &str) -> Result<String> {
        self.resolve_file_from(self.reader_path(), file)
    }
    fn resolve_file_from(&self, source: &str, file: &str) -> Result<String> {
        // Validate the request before joining, but resolve parent components
        // only after the reader directory is known. `..\\value.s` from
        // scenario/ks_01/start.s stays inside the asset capability.
        ensure!(
            !file.is_empty() && file.len() <= 65536
                && !file.starts_with(['/', '\\'])
                && !file.contains(':') && !file.contains('\0'),
            "QLIE relative script path"
        );
        let prefix = source
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or("");
        let resolve_one = |candidate: &str| -> Result<Option<String>> {
            if let Ok(direct) = program::canonical(candidate) {
                if self.programs.contains_key(&direct) {
                    return Ok(Some(direct));
                }
            }
            let joined = if prefix.is_empty() {
                candidate.to_owned()
            } else {
                format!("{prefix}/{candidate}")
            };
            let relative = program::canonical(&joined)?;
            Ok(self.programs.contains_key(&relative).then_some(relative))
        };
        if let Some(found) = resolve_one(file)? {
            return Ok(found);
        }
        if !file.is_ascii() {
            for transcoded in [program::gbk_filename(file), program::sjis_filename(file)]
                .into_iter()
                .flatten()
            {
                if let Some(found) = resolve_one(&transcoded)? {
                    return Ok(found);
                }
            }
        }
        anyhow::bail!("QLIE script module absent: {file}")
    }
    fn find_label(
        &self,
        path: &str,
        label: &str,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<(String, usize)>> {
        if !seen.insert(path.into()) {
            return Ok(None);
        }
        ensure!(seen.len() <= 1024, "QLIE include graph limit");
        let p = self
            .programs
            .get(path)
            .context("QLIE included module absent")?;
        if let Some(pc) = p.labels.get(&label.to_ascii_lowercase()) {
            return Ok(Some((path.into(), *pc)));
        }
        for inc in &p.includes {
            let resolved = self.resolve_file_from(path, inc)?;
            if let Some(found) = self.find_label(&resolved, label, seen)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
    ///6D648C lexs queries the source reader's label/include tree without
    ///advancing the executing reader or creating a call frame.
    pub fn source_label_exists(&self, label: &str) -> Result<bool> {
        let (frame, stack) = if self.source_thread_kind() == ThreadKind::Game
            && self.thread_kind() == ThreadKind::System
        {
            let game = self
                .suspended_game
                .as_ref()
                .context("QLIE source Game reader absent")?;
            (&game.frame, &game.stack)
        } else {
            (&self.frame, &self.stack)
        };
        let mut seen = BTreeSet::new();
        if self
            .find_label(Self::frame_reader_path(frame), label, &mut seen)?
            .is_some()
        {
            return Ok(true);
        }
        for caller in stack.iter().rev() {
            if self
                .find_label(Self::frame_reader_path(caller), label, &mut seen)?
                .is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn jump(
        &mut self,
        label: &str,
        file: Option<&str>,
        call: Option<Vec<Value>>,
        clear: bool,
    ) -> Result<()> {
        let file = file.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("self"));
        let path = if let Some(file) = file {
            self.resolve_file(file)?
        } else if self.frame.inline && self.transient.contains(&self.frame.path) {
            self.frame.path.clone()
        } else {
            self.reader_path().to_owned()
        };
        let reader_path = if file.is_some() {
            path.clone()
        } else {
            self.reader_path().to_owned()
        };
        let label = if label.is_empty() { "@@top" } else { label };
        let key = label.to_ascii_lowercase();
        let mut seen = BTreeSet::new();
        let p = self.programs.get(&path).context("QLIE jump module absent")?;
        // Ordinary and once-only sites share one source order. Prefer a local
        // label, then traverse both types of edges in a single bounded walk.
        let mut chain = Vec::new();
        let mut found = if let Some(pc) = p.labels.get(&key) {
            Some((path.clone(), *pc))
        } else if let Some(target) = self.include_path(&path, &key, &mut BTreeSet::new(), 0)? {
            let (module, pc) = target.frames.last().context("QLIE empty include path")?;
            // A library routine explicitly returning to its caller needs no
            // synthetic return frames. An EOF must resume at the include site.
            if target.crosses_once && !reaches_module_eof(&self.programs[module], *pc) {
                Some((module.clone(), *pc))
            } else {
                chain = target.frames;
                chain.first().cloned()
            }
        } else if let Some(target) = self.find_label(&path, label, &mut seen)? {
            Some(target)
        } else if p.inline_includes
            && label.eq_ignore_ascii_case("@@top")
            && !p.labels.contains_key("@@top")
        {
            Some((path.clone(), 0))
        } else {
            None
        };
        // Library routines imported by one script share that script's include
        // scope. A routine can call a sibling module without importing it again.
        // Explicit file-qualified calls remain confined to that selected file.
        if found.is_none() && file.is_none() {
            for caller in self.stack.iter().rev() {
                found = self.find_label(Self::frame_reader_path(caller), label, &mut seen)?;
                if found.is_some() {
                    break;
                }
            }
        }
        let (path, pc) = found.with_context(|| format!("QLIE label not found {path}:{label}"))?;
        if let Some(parameters) = call {
            ensure!(self.stack.len() < 256, "QLIE call stack limit");
            let mut frame = Frame {
                path,
                pc,
                reader_path,
                call_label: label.to_ascii_lowercase(),
                return_label: self.frame.call_label.clone(),
                thread: self.thread_kind(),
                source_thread: self.frame.source_thread,
                ..Default::default()
            };
            frame
                .locals
                .insert("paramcount".into(), Value::Int(parameters.len() as i32));
            for (i, value) in parameters.into_iter().enumerate() {
                frame
                    .locals
                    .insert(format!("paramstr[{i}]"), Value::Text(value.text()));
                frame.locals.insert(
                    format!("paramint[{i}]"),
                    Value::Int(value.integer().unwrap_or(0)),
                );
            }
            self.frame.pc += 1;
            self.stack.push(std::mem::replace(&mut self.frame, frame));
            self.scope.clear();
        } else {
            if clear {
                for frame in self.stack.drain(..) {
                    if frame.path != path && self.transient.remove(&frame.path) {
                        self.programs.remove(&frame.path);
                    }
                }
                if self.frame.path != path && self.transient.remove(&self.frame.path) {
                    self.programs.remove(&self.frame.path);
                }
                self.frame.locals.clear();
                self.frame.arrays.clear();
                self.frame.array_types.clear();
                self.frame.array_shapes.clear();
                self.frame.loops.clear();
                self.frame.cases.clear();
                self.frame.inline = false;
                self.frame.return_scope = None;
                self.frame.selection.clear();
                self.scope.clear();
            } else {
                // Native inline command strings (rep/exop) and textual includes
                // do not create real call frames. A non-call jump that leaves
                // the current inline module unwinds its synthetic frames so the
                // enclosing routine is not stranded on the stack.
                while self.frame.inline
                    && (file.is_some() || self.frame.path != path)
                    && !self.stack.is_empty()
                {
                    self.return_frame(false)?;
                }
                if self.stack.is_empty() {
                    if self.frame.path != path && self.transient.remove(&self.frame.path) {
                        self.programs.remove(&self.frame.path);
                    }
                    self.frame.inline = false;
                }
                if self.frame.path != path {
                    // Reader-local block addresses cannot survive a non-call
                    // transfer to another script's instruction array.
                    self.frame.loops.clear();
                    self.frame.cases.clear();
                }
            }
            if self.frame.path != path && self.transient.remove(&self.frame.path) {
                // A non-call transfer leaves the generated module; its code is
                // no longer reachable from any frame. Retiring it here keeps
                // repeated `^selectjmp`/`^branchjmp` expansions bounded.
                self.programs.remove(&self.frame.path);
            }
            self.frame.path = path;
            self.frame.reader_path = reader_path;
            self.frame.call_label = label.to_ascii_lowercase();
            if clear {
                self.frame.call_results = None;
                self.frame.return_label.clear();
            }
            self.frame.pc = pc;
            self.frame.loops.clear();
            self.frame.cases.clear();
        }
        for (path, pc) in chain.into_iter().skip(1) {
            self.push_inline(path, pc)?;
        }
        Ok(())
    }
    /// Parent PCs point just after each include. The last PC is the label.
    fn include_path(
        &self,
        path: &str,
        key: &str,
        seen: &mut BTreeSet<String>,
        depth: usize,
    ) -> Result<Option<IncludePath>> {
        if !seen.insert(path.into()) {
            return Ok(None);
        }
        ensure!(seen.len() <= 1024, "QLIE include graph limit");
        ensure!(depth < 32, "QLIE inline include depth limit");
        let p = self.programs.get(path).context("QLIE included module absent")?;
        // At equal resume PCs a normal include precedes any following
        // once-only directives, which emit no instruction of their own.
        let mut once = p.once_include_sites.iter().peekable();
        let instructions = if p.inline_includes { &p.code[..] } else { &[] };
        let mut normal = instructions.iter().enumerate().filter_map(|(i, ins)| {
            if ins.op != "include" {
                return None;
            }
            Some((i + 1, ins.args.first()?))
        }).peekable();
        while once.peek().is_some() || normal.peek().is_some() {
            let is_once = match (once.peek(), normal.peek()) {
                (Some((a, _)), Some((b, _))) => a < b,
                (Some(_), None) => true,
                _ => false,
            };
            let (resume_pc, file) = if is_once {
                let (pc, file) = once.next().unwrap();
                (*pc, file)
            } else {
                normal.next().unwrap()
            };
            let Ok(module) = self.resolve_file_from(path, file) else { continue };
            let Some(m) = self.programs.get(&module) else { continue };
            if let Some(pc) = m.labels.get(key) {
                return Ok(Some(IncludePath {
                    frames: vec![(path.into(), resume_pc), (module, *pc)],
                    crosses_once: is_once,
                }));
            }
            if let Some(mut rest) = self.include_path(&module, key, seen, depth + 1)? {
                rest.frames.insert(0, (path.into(), resume_pc));
                rest.crosses_once |= is_once;
                return Ok(Some(rest));
            }
        }
        Ok(None)
    }
    fn push_inline(&mut self, path: String, pc: usize) -> Result<()> {
        ensure!(self.stack.len() < 256, "QLIE inline include stack limit");
        let frame = Frame {
            reader_path: self.reader_path().to_owned(),
            path,
            pc,
            locals: self.frame.locals.clone(),
            arrays: self.frame.arrays.clone(),
            array_types: self.frame.array_types.clone(),
            array_shapes: self.frame.array_shapes.clone(),
            inline: true,
            thread: self.thread_kind(),
            source_thread: self.frame.source_thread,
            selection: self.frame.selection.clone(),
            call_label: self.frame.call_label.clone(),
            ..Default::default()
        };
        self.stack.push(std::mem::replace(&mut self.frame, frame));
        Ok(())
    }
    /// A textual include may add frames above the native routine. Its result
    /// bank belongs to the routine that an explicit return unwinds to.
    pub(crate) fn set_call_results(&mut self, caller_depth: usize, results: BTreeMap<String, Value>) {
        let routine = self.stack.get_mut(caller_depth + 1).unwrap_or(&mut self.frame);
        routine.call_results = Some(results);
    }
    pub(crate) fn capture_call_results(&self) -> BTreeMap<String, Value> {
        let mut result = BTreeMap::new();
        for (prefix, count) in [
            ("resultint", 16),
            ("resultstr", 16),
            ("resultobj", 16),
            ("resultbtnint", 4),
            ("resultbtnstr", 4),
            ("resultsubint", 4),
            ("resultsubstr", 4),
        ] {
            for index in 0..count {
                let key = format!("{prefix}[{index}]");
                if let Some(value) = self.global_value_for(self.thread_kind(), &key) {
                    result.insert(key, value.clone());
                }
            }
        }
        for name in ["resultbtnobj", "resultclkint", "resultstopint"] {
            if let Some(value) = self.global_value_for(self.thread_kind(), name) {
                result.insert(name.into(), value.clone());
            }
        }
        result
    }
    pub fn return_named(&mut self, label: Option<&str>) -> Result<bool> {
        let Some(label) = label.filter(|label| !label.is_empty()) else {
            //Native inline command strings/includes do not create routines.
            //An explicit ret exits their containing native call as a whole.
            while self.frame.inline && !self.stack.is_empty() {
                self.return_frame(false)?;
            }
            return self.return_call();
        };
        let current = self.thread_kind();
        let target = self.stack.iter().enumerate().rev();
        let target = std::iter::once((self.stack.len(), &self.frame))
            .chain(target)
            .take_while(|(_, frame)| frame.thread == current)
            .find(|(_, frame)| !frame.inline && frame.return_label.eq_ignore_ascii_case(label))
            .map(|(index, _)| index)
            .context("QLIE named return routine absent")?;
        ensure!(target > 0, "QLIE named return outside subroutine");
        while self.stack.len() > target {
            self.return_frame(false)?;
        }
        self.return_frame(true)
    }
    pub fn return_call(&mut self) -> Result<bool> {
        self.return_frame(true)
    }
    fn return_frame(&mut self, restore_results: bool) -> Result<bool> {
        if let Some(mut frame) = self.stack.pop() {
            if restore_results {
                if let Some(results) = self.frame.call_results.take() {
                    self.thread_globals_mut().extend(results);
                }
            }
            let return_scope = self.frame.return_scope.take();
            if self.frame.inline {
                frame.locals = std::mem::take(&mut self.frame.locals);
                frame.arrays = std::mem::take(&mut self.frame.arrays);
                frame.array_types = std::mem::take(&mut self.frame.array_types);
                frame.array_shapes = std::mem::take(&mut self.frame.array_shapes);
                frame.selection = std::mem::take(&mut self.frame.selection);
            }
            self.scope = return_scope
                .unwrap_or_else(|| frame.selection.first().cloned().unwrap_or_default());
            if self.transient.remove(&self.frame.path) {
                self.programs.remove(&self.frame.path);
            }
            self.frame = frame;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    /// true: native interpreter consumed the instruction. false: pending syscall.
    pub fn control(&mut self, ins: &Instruction) -> Result<bool> {
        // A jmp can leave a lexical block without visiting its end opcode.
        // Discard its runtime control record before another for/brk/case
        // observes it, while retaining records at their own loop header.
        let pc = self.frame.pc;
        if trace_enabled() {
            eprintln!(
                "QLIE {:?} {}:{} d={}{} \\{} {:?}",
                self.thread_kind(),
                self.frame.path,
                ins.line + 1,
                self.stack.len(),
                if self.frame.inline { " inline" } else { "" },
                ins.op,
                ins.args
            );
        }
        let program = self
            .programs
            .get(&self.frame.path)
            .context("QLIE control program")?;
        self.frame.loops.retain(|start| {
            *start <= pc
                && program
                    .code
                    .get(*start)
                    .and_then(|ins| ins.end)
                    .is_some_and(|end| pc < end)
        });
        self.frame
            .cases
            .retain(|(_, _, end)| case_active_at(&program.code, pc, *end));
        let a = &ins.args;
        match ins.op.as_str() {
            "var" | "gvar" | "svar" => self.declare(&ins.op, a)?,
            "init" => {
                for name in a {
                    let key = self.key(name)?;
                    let count = self
                        .frame
                        .arrays
                        .get(&key)
                        .or_else(|| self.global_arrays().get(&key))
                        .or_else(|| self.shared_bank.arrays.get(&key))
                        .copied();
                    for i in 0..count.unwrap_or(1) {
                        let key = if count.is_some() {
                            format!("{key}[{i}]")
                        } else {
                            key.clone()
                        };
                        // `init` resets a declared cell to its type default. A
                        // name that no bank declares is not resettable, and
                        // native runs it without complaint: the Snow Woman game
                        // avg/avgsystem_value.s resets Game_RouteFlag, which no
                        // script in any of its eight packs declares or reads.
                        // Skipping it also keeps a later `gvar,str` free to
                        // declare the real kind, which a fabricated int cell
                        // would pin to int.
                        let Some(value) = (match self.value(&key) {
                            Ok(value) => Some(value),
                            Err(error) if is_undefined_variable(&error) => None,
                            Err(error) => return Err(error),
                        }) else {
                            continue;
                        };
                        ensure!(
                            !matches!(&value,Value::Text(id) if self.object_types.contains_key(id)),
                            "QLIE object init requires its semantic method"
                        );
                        self.assign(
                            &key,
                            if matches!(value, Value::Text(_)) {
                                Value::Text(String::new())
                            } else {
                                Value::Int(0)
                            },
                        )?;
                    }
                }
            }
            "cal" => self.cal(&a.join(","))?,
            "vget" | "vset" => {
                ensure!(a.len() == 2, "QLIE cross-thread value ABI");
                let (destination, source) = if ins.op == "vget" {
                    (
                        self.value(&self.key(&a[0])?)?,
                        self.game_value(&self.game_key(&a[1])?)?,
                    )
                } else {
                    (self.game_value(&self.game_key(&a[0])?)?, self.eval(&a[1])?)
                };
                if [&destination, &source]
                    .iter()
                    .any(|v| matches!(v,Value::Text(id) if self.object_types.contains_key(id)))
                {
                    return Ok(false);
                }
                ensure!(
                    std::mem::discriminant(&destination) == std::mem::discriminant(&source),
                    "QLIE cross-thread value type mismatch"
                );
                if ins.op == "vget" {
                    self.assign(&a[0], source)?;
                } else {
                    self.assign_game(&a[0], source)?;
                }
            }
            "include" => {
                let path = self.resolve_file(a.first().context("QLIE inline module")?)?;
                self.frame.pc += 1;
                self.push_inline(path, 0)?;
                return Ok(true);
            }
            "if" => {
                if !self.eval(a.first().context("QLIE if condition")?)?.truth() {
                    self.frame.pc = ins.alternate.or(ins.end).context("QLIE if target")?;
                    return Ok(true);
                }
            }
            "else" => {
                let end = ins.end.context("QLIE else target")?;
                if self
                    .frame
                    .cases
                    .last()
                    .is_some_and(|(_, _, case_end)| *case_end == end)
                {
                    if self.frame.cases.last().unwrap().1 {
                        self.frame.cases.pop();
                        self.frame.pc = end;
                        return Ok(true);
                    }
                    self.frame.cases.last_mut().unwrap().1 = true;
                } else {
                    self.frame.pc = end;
                    return Ok(true);
                }
            }
            "for" => {
                ensure!(a.len() <= 3, "QLIE for ABI");
                if a.len() == 1 {
                    let cond = &a[0];
                    if !cond.is_empty() {
                        self.frame.loops.insert(self.frame.pc);
                        if !self.eval(cond)?.truth() {
                            self.frame.loops.remove(&self.frame.pc);
                            self.frame.pc = ins.end.context("QLIE for end")?;
                            return Ok(true);
                        }
                    } else {
                        self.frame.loops.insert(self.frame.pc);
                    }
                } else {
                    if self.frame.loops.insert(self.frame.pc) {
                        if let Some(initial) = a.first() {
                            self.cal(initial)?;
                        }
                    }
                    if a.get(1).is_some_and(|condition| !condition.is_empty())
                        && !self.eval(&a[1])?.truth()
                    {
                        self.frame.loops.remove(&self.frame.pc);
                        self.frame.pc = ins.end.context("QLIE for end")?;
                        return Ok(true);
                    }
                }
            }
            "end" | "fi" | "next" => {
                let start = ins.end.context("QLIE block start")?;
                let begin = self
                    .programs
                    .get(&self.frame.path)
                    .and_then(|program| program.code.get(start))
                    .context("QLIE block start out of range")?;
                if begin.op == "for" {
                    if let Some(increment) = begin.args.get(2).cloned() {
                        self.cal(&increment)?;
                    }
                    self.frame.pc = start;
                    return Ok(true);
                } else if begin.op == "case" {
                    self.frame.cases.pop();
                }
            }
            "brk" | "cnt" => {
                let start = self
                    .frame
                    .loops
                    .iter()
                    .rev()
                    .find(|&&start| start < self.frame.pc)
                    .copied()
                    .context("QLIE loop control outside for")?;
                let begin = self
                    .programs
                    .get(&self.frame.path)
                    .and_then(|program| program.code.get(start))
                    .context("QLIE loop start out of range")?;
                let end = begin.end.context("QLIE loop end")?;
                if ins.op == "brk" {
                    self.frame.loops.remove(&start);
                    self.frame.pc = end;
                } else {
                    self.frame.pc = end.checked_sub(1).context("QLIE loop end")?;
                }
                // cnt/brk can cross nested case blocks without executing
                //their end instruction. Retire only those lexical cases.
                let target = self.frame.pc;
                let code = &self
                    .programs
                    .get(&self.frame.path)
                    .context("QLIE control program")?
                    .code;
                self.frame
                    .cases
                    .retain(|(_, _, end)| case_active_at(code, target, *end));
                return Ok(true);
            }
            "case" => {
                let value = self.eval(a.first().context("QLIE case expression")?)?;
                self.frame
                    .cases
                    .push((value, false, ins.end.context("QLIE case end")?));
            }
            "of" | "ans" => {
                let (value, matched, end) = self
                    .frame
                    .cases
                    .last()
                    .cloned()
                    .context("QLIE case branch outside case")?;
                if matched {
                    self.frame.cases.pop();
                    self.frame.pc = end;
                    return Ok(true);
                }
                let matches = a
                    .iter()
                    .map(|arg| self.eval(arg))
                    .collect::<Result<Vec<_>>>()?
                    .contains(&value);
                if matches {
                    self.frame.cases.last_mut().unwrap().1 = true;
                } else {
                    let p = self
                        .programs
                        .get(&self.frame.path)
                        .context("QLIE case program absent")?;
                    let has_closer = p
                        .code
                        .get(end.saturating_sub(1))
                        .is_some_and(|ins| matches!(ins.op.as_str(), "end" | "fi" | "next"));
                    let scan_end = if has_closer { end - 1 } else { end };
                    let mut depth = 0;
                    let mut target = scan_end;
                    for pc in self.frame.pc.saturating_add(1)..scan_end {
                        let Some(op) = p.code.get(pc).map(|ins| ins.op.as_str()) else {
                            break;
                        };
                        if matches!(op, "if" | "for" | "case") {
                            depth += 1;
                        } else if matches!(op, "end" | "fi" | "next") {
                            depth -= 1;
                        } else if depth == 0 && matches!(op, "of" | "ans" | "else") {
                            target = pc;
                            break;
                        }
                    }
                    self.frame.pc = target;
                    return Ok(true);
                }
            }
            "sub" | "subp" | "subr" | "jmp" | "go" => {
                ensure!(!a.is_empty(), "QLIE jump arguments");
                let label = self.eval_label(&a[0])?;
                let mut file = a.get(1)
                    .map(|s| self.call_parameter(s).map(|v| v.text()))
                    .transpose()?;
                // Calls can omit the file slot: ^select expands to a sub with
                // option captions immediately after the label. An empty selector
                // (including an empty variable) still occupies the file slot.
                let is_call = matches!(ins.op.as_str(), "sub" | "subp" | "subr");
                let mut start = 2;
                if is_call && file.as_deref().is_some_and(|name| {
                    !name.is_empty() && !name.eq_ignore_ascii_case("self")
                        && self.resolve_file(name).is_err()
                }) {
                    file = None;
                    start = 1;
                }
                let call = if ins.op == "subp" {
                    Some(if a.len() > start {
                        vec![self.call_parameter(
                            &a.iter().skip(start).cloned().collect::<Vec<_>>().join(","),
                        )?]
                    } else {
                        vec![]
                    })
                } else if matches!(ins.op.as_str(), "sub" | "subr") {
                    Some(
                        a.iter()
                            .skip(start)
                            .map(|s| self.call_parameter(s))
                            .collect::<Result<_>>()?,
                    )
                } else {
                    None
                };
                let caller_depth = self.stack.len();
                let results = (ins.op == "subr").then(|| self.capture_call_results());
                self.jump(&label, file.as_deref(), call, ins.op == "go")?;
                if let Some(results) = results {
                    self.set_call_results(caller_depth, results);
                }

                return Ok(true);
            }
            "ret" => {
                let label = a
                    .first()
                    .filter(|label| !label.is_empty())
                    .map(|label| self.eval_label(label))
                    .transpose()?;
                ensure!(
                    self.return_named(label.as_deref())?,
                    "QLIE ret outside subroutine"
                );
                return Ok(true);
            }
            "vexs" => {
                let raw = a.first().context("QLIE vexs argument")?;
                // Native `\vexs` queries the active `\srct` source thread's
                // declaration banks and writes ResultInt[0] on the caller.
                let exists = if self.thread_kind() == ThreadKind::System
                    && self.source_thread_kind() == ThreadKind::Game
                {
                    if let Some(game) = self.suspended_game.as_ref() {
                        let key = self.game_key(raw)?;
                        game.frame.locals.contains_key(&key)
                            || game.frame.arrays.contains_key(&key)
                            || self.global_value_for(ThreadKind::Game, &key).is_some()
                            || self.arrays.contains_key(&key)
                            || self.shared_bank.arrays.contains_key(&key)
                    } else {
                        let key = self.key(raw)?;
                        self.frame.locals.contains_key(&key)
                            || self.global_contains(&key)
                            || self.global_array_extent(&key).is_some()
                            || self.frame.arrays.contains_key(&key)
                    }
                } else {
                    let key = self.key(raw)?;
                    self.frame.locals.contains_key(&key)
                        || self.global_contains(&key)
                        || self.global_array_extent(&key).is_some()
                        || self.frame.arrays.contains_key(&key)
                };
                self.clear_results();
                self.result(0, Value::Int(i32::from(exists)));
            }
            "sarr" => {
                for declaration in a {
                    let (base, tail) = declaration
                        .split_once('[')
                        .context("QLIE resize array name")?;
                    let base = base.trim().to_ascii_lowercase();
                    let shape = self.eval_array_shape(
                        tail.strip_suffix(']')
                            .context("QLIE resize array dimension")?,
                    )?;
                    let count = Self::array_element_count(&shape)?;
                    let local = self.frame.arrays.contains_key(&base);
                    let old = *(if local {
                        self.frame.arrays.get(&base)
                    } else {
                        self.global_arrays()
                            .get(&base)
                            .or_else(|| self.shared_bank.arrays.get(&base))
                    })
                    .context("QLIE resize undeclared array")?;
                    let kind = (if local {
                        self.frame.array_types.get(&base)
                    } else {
                        self.global_array_kind(&base)
                    })
                    .context("QLIE array element type absent")?
                    .clone();
                    if count > old {
                        ensure!(
                            self.globals.len()
                                + self.system_bank.values.len()
                                + self.shared_bank.values.len()
                                + self.frame.locals.len()
                                + count
                                - old
                                <= 131072,
                            "QLIE variable count limit"
                        );
                        for index in old..count {
                            let value = match kind.as_str() {
                                "int" => Value::Int(0),
                                "str" | "obj" => Value::Text(String::new()),
                                _ => {
                                    self.next_object = self
                                        .next_object
                                        .checked_add(1)
                                        .context("QLIE object identity exhausted")?;
                                    let id = format!("object/{}", self.next_object);
                                    self.object_types.insert(id.clone(), kind.clone());
                                    Value::Text(id)
                                }
                            };
                            let key = format!("{base}[{index}]");
                            if local {
                                self.frame.locals.insert(key, value);
                            } else {
                                self.set_global_array_value(&base, index, value);
                            }
                        }
                    } else {
                        for index in count..old {
                            let key = format!("{base}[{index}]");
                            if local {
                                self.frame.locals.remove(&key);
                            } else {
                                self.remove_global_value(&key);
                            }
                        }
                    }
                    if local {
                        self.frame.arrays.insert(base.clone(), count);
                        self.frame.array_shapes.insert(base, shape);
                    } else {
                        self.set_global_array_shape(&base, shape);
                        self.set_global_array_extent(base, count);
                    }
                }
            }
            "garr" => {
                ensure!(a.len() == 1, "QLIE array extent query ABI");
                let key = a[0].split('[').next().unwrap().trim().to_ascii_lowercase();
                // A query, not a declaration: the shipped callers test the
                // result to decide whether the array exists (common.s does
                // `\garr,DelButton` then `ResultInt[0]>0`, and no script in
                // Snow Woman's eight packs ever declares DelButton). An
                // undeclared name therefore answers zero extents instead of
                // aborting the save screen.
                let shape = self.frame_array_shape(&self.frame, &key);
                // Preserve the unit padding of declared dimensions and scalar variables.
                let declared = shape.is_some() || self.frame.locals.contains_key(&key)
                    || self.global_contains(&key) || self.global_array_extent(&key).is_some();
                if !declared && self.undeclared_arrays_warned.insert(key.clone()) {
                    // Evidence: Snow Woman's `save/common.s` queries DelButton
                    // before any script declares it. The answer stays zero
                    // extents, but each distinct undeclared name is logged
                    // once so a missing declaration that matters is visible.
                    let line = self
                        .programs
                        .get(&self.frame.path)
                        .and_then(|p| p.code.get(self.frame.pc))
                        .map(|i| i.line)
                        .unwrap_or(0);
                    log::warn!(
                        "QLIE {}:{line} pc={}: \\garr {key} is undeclared; answering zero extents",
                        self.frame.path,
                        self.frame.pc
                    );
                }
                self.clear_results();
                for index in 0..4 {
                    // Extent 0 reports "not an array" to the caller's `>0`
                    // test. A fabricated 1 would claim a one-slot array and
                    // send the save screen down the wrong branch.
                    self.result(
                        index,
                        Value::Int(
                            shape
                                .as_ref()
                                .and_then(|s| s.iter().rev().nth(index).copied())
                                .unwrap_or(usize::from(declared)) as i32,
                        ),
                    );
                }
            }
            _ => return Ok(false),
        }
        self.frame.pc += 1;
        self.executed += 1;
        Ok(true)
    }
}

/// True while `pc` lies inside a lexical `case` block ending at `end`
/// (either explicitly closed by `\end`/`\fi`/`\next` or auto-closed at EOF).
fn case_active_at(code: &[Instruction], pc: usize, end: usize) -> bool {
    match code.get(end.saturating_sub(1)).and_then(|ins| ins.end) {
        Some(start) => start <= pc && pc < end,
        None => pc < end,
    }
}

/// True when an error is this crate's "variable is not declared" report.
fn is_undefined_variable(error: &anyhow::Error) -> bool {
    error.to_string().starts_with("undefined QLIE variable ")
}

/// Returns true if execution starting at `start_pc` can fall off the end of
/// `program` without hitting a routine/thread terminator (`\ret`, `\go`,
/// `\stop`, or an external `\jmp`).
fn reaches_module_eof(program: &Program, start_pc: usize) -> bool {
    let code = &program.code;
    let mut worklist = vec![start_pc];
    let mut visited = BTreeSet::new();
    while let Some(pc) = worklist.pop() {
        if pc >= code.len() {
            return true;
        }
        if !visited.insert(pc) {
            continue;
        }
        let ins = &code[pc];
        match ins.op.as_str() {
            "ret" | "go" | "stop" | "brk" | "cnt" => {}
            "jmp" => {
                let same_file = ins.args.len() == 1
                    || ins.args.get(1).is_some_and(|file| {
                        let trimmed = file.trim().trim_matches('"');
                        trimmed.is_empty() || trimmed.eq_ignore_ascii_case("self")
                    });
                if same_file {
                    if let Some(target) = ins.args.first() {
                        let key = target.trim().trim_matches('"').to_ascii_lowercase();
                        if let Some(&target_pc) = program.labels.get(&key) {
                            worklist.push(target_pc);
                        }
                    }
                }
            }
            "if" => {
                worklist.push(pc + 1);
                worklist.push(ins.alternate.or(ins.end).unwrap_or(code.len()));
            }
            "else" => {
                worklist.push(ins.end.unwrap_or(code.len()));
            }
            "for" => {
                worklist.push(pc + 1);
                worklist.push(ins.end.unwrap_or(code.len()));
            }
            "case" => {
                let end = ins.end.unwrap_or(code.len());
                let has_closer = code
                    .get(end.saturating_sub(1))
                    .is_some_and(|ins| matches!(ins.op.as_str(), "end" | "fi" | "next"));
                let scan_end = if has_closer { end - 1 } else { end };
                let mut depth = 0usize;
                let mut has_else = false;
                for child in pc + 1..scan_end {
                    let op = code[child].op.as_str();
                    if matches!(op, "if" | "for" | "case") {
                        depth += 1;
                    } else if matches!(op, "end" | "fi" | "next") {
                        depth = depth.saturating_sub(1);
                    } else if depth == 0 && matches!(op, "of" | "ans" | "else") {
                        if op == "else" {
                            has_else = true;
                        }
                        worklist.push(child + 1);
                    }
                }
                if !has_else {
                    worklist.push(end);
                }
            }
            "of" | "ans" => {
                // Reached only by falling through from a matched preceding
                // branch, which exits the enclosing `case` block.
                let mut depth = 0usize;
                let mut exit = code.len();
                for next_pc in pc + 1..code.len() {
                    let op = code[next_pc].op.as_str();
                    if matches!(op, "if" | "for" | "case") {
                        depth += 1;
                    } else if matches!(op, "end" | "fi" | "next") {
                        if depth == 0 {
                            exit = next_pc + 1;
                            break;
                        }
                        depth -= 1;
                    }
                }
                worklist.push(exit);
            }
            _ => worklist.push(pc + 1),
        }
    }
    false
}

/// Assignment is a single top-level '='. Native cal also accepts ordinary
/// comparisons (the shipped auto-selection script contains ResultInt[0]==0),
/// and '=' inside a quoted string or array expression is never a store.
fn assignment_parts(source: &str) -> Option<(&str, &str)> {
    let mut quoted = false;
    let mut depth = 0usize;
    let bytes = source.as_bytes();
    for (at, c) in source.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '(' | '[' if !quoted => depth += 1,
            ')' | ']' if !quoted => depth = depth.saturating_sub(1),
            '=' if !quoted && depth == 0 => {
                let previous = at.checked_sub(1).and_then(|i| bytes.get(i)).copied();
                if bytes.get(at + 1) == Some(&b'=')
                    || previous.is_some_and(|c| matches!(c, b'=' | b'!' | b'<' | b'>'))
                {
                    continue;
                }
                return Some((&source[..at], &source[at + 1..]));
            }
            _ => {}
        }
    }
    None
}
/// `QLIE_TRACE=1` prints every interpreted instruction with its call depth.
fn trace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("QLIE_TRACE").is_some())
}

#[cfg(test)]
mod sub_parameter_tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn startup(source: &str) -> Machine {
        let p = Program::parse_text("startup.s", source).unwrap();
        Machine::new(BTreeMap::from([(p.path.clone(), Arc::new(p))]), "startup.s").unwrap()
    }

    #[test]
    fn subr_restores_results_when_returning_from_a_textual_include() {
        let mut m = startup("@@@events.s\n@@!top\n\t\\subr,@@!event\n\t\\stop\n");
        let p = Program::parse_text("events.s", "@@!event\n\t\\ret\n").unwrap();
        m.programs.insert(p.path.clone(), Arc::new(p));
        m.jump("@@!top", None, None, true).unwrap();
        m.result_text(0, "caller");
        let call = m.current().unwrap().unwrap();
        assert!(m.control(&call).unwrap());
        assert_eq!(m.frame.path, "events.s");
        m.result_text(0, "changed");
        let ret = m.current().unwrap().unwrap();
        assert!(m.control(&ret).unwrap());
        assert_eq!(m.value("resultstr[0]").unwrap().text(), "caller");
        assert_eq!(m.current().unwrap().unwrap().op, "stop");
    }

    #[test]
    fn explicit_file_jumps_reject_a_missing_module_even_with_a_local_label() {
        let mut m = startup("@@Top\n\t\\ret\n@@target\n\t\\ret\n");
        assert!(m.reset_to("missing.s", "@@target").unwrap_err().to_string().contains("missing.s"));

        for op in ["jmp", "go"] {
            let mut m = startup(&format!("@@Top\n\t\\{op},@@target,filename\n@@target\n\t\\ret\n"));
            m.frame.locals.insert("filename".into(), Value::Text("missing.s".into()));
            let ins = m.current().unwrap().unwrap();
            assert!(m.control(&ins).unwrap_err().to_string().contains("missing.s"));
            assert_eq!(m.current().unwrap().unwrap().op, op);
        }
    }

    #[test]
    fn an_empty_filename_variable_preserves_the_first_call_parameter() {
        for op in ["sub", "subp", "subr"] {
            let mut m = startup(&format!("@@Top\n\t\\{op},@@fn,filename,41\n\t\\ret\n@@fn\n\t\\ret\n"));
            m.frame.locals.insert("filename".into(), Value::Text(String::new()));
            let ins = m.current().unwrap().unwrap();
            assert!(m.control(&ins).unwrap());
            assert_eq!(m.frame.locals["paramcount"].integer().unwrap(), 1, "{op}");
            assert_eq!(m.frame.locals["paramstr[0]"].text(), "41", "{op}");
        }
    }

    #[test]
    fn a_loaded_filename_variable_selects_the_named_reader() {
        let mut m = startup("@@Top\n\t\\sub,@@choice,filename,41\n@@choice\n\t\\ret\n");
        let p = Program::parse_text("other.s", "@@choice\n\t\\ret\n").unwrap();
        m.programs.insert(p.path.clone(), Arc::new(p));
        m.frame.locals.insert("filename".into(), Value::Text("other.s".into()));
        let ins = m.current().unwrap().unwrap();
        assert!(m.control(&ins).unwrap());
        assert_eq!(m.frame.path, "other.s");
        assert_eq!(m.frame.locals["paramcount"].integer().unwrap(), 1);
        assert_eq!(m.frame.locals["paramstr[0]"].text(), "41");
    }

    /// `^select,a,b` expands to `\sub,@@!Avg_SelectExcute,a,b`: the option
    /// captions occupy the file slot of the jump instruction. Undefined
    /// names are plain parameters there, leaving the call in the current reader.
    #[test]
    fn sub_option_captions_do_not_need_a_script_file() {
        let program = Program::parse_text(
            "scenario/本編/01com_040.s",
            "@@Top\n\t\\sub,@@!Avg_SelectExcute,脱がせる,やめておく\n\t\\ret\n@@!Avg_SelectExcute\n\t\\ret\n",
        )
        .unwrap();
        let mut machine = Machine::new(
            BTreeMap::from([(program.path.clone(), Arc::new(program))]),
            "scenario/本編/01com_040.s",
        )
        .unwrap();
        let ins = machine.current().unwrap().unwrap();
        assert!(machine.control(&ins).unwrap());
        assert_eq!(machine.frame.locals["paramstr[0]"].text(), "脱がせる");
        assert_eq!(machine.frame.locals["paramstr[1]"].text(), "やめておく");
        assert_eq!(machine.frame.locals["paramcount"].integer().unwrap(), 2);
    }
}

#[cfg(test)]
mod playable_loop_qlie_tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn startup(source: &str) -> Machine {
        let program = Program::parse_text("startup.s", source).unwrap();
        Machine::new(
            BTreeMap::from([(program.path.clone(), Arc::new(program))]),
            "startup.s",
        )
        .unwrap()
    }

    fn drive_control(machine: &mut Machine) -> Result<()> {
        while let Some(ins) = machine.current()? {
            ensure!(machine.control(&ins)?, "test drives control instructions only");
        }
        Ok(())
    }

    fn branch_program() -> Machine {
        let mut machine = startup(
            "@@Top\n\t\\gvar,int,tick,landed\n\t\\jmp,@@!entry,startup.s\n@@!entry\n\t\\cal,tick=tick+1\n@@!branch\n\t\\cal,landed=1\n",
        );
        machine
            .jump("@@top", Some("startup.s"), None, true)
            .unwrap();
        let declare = machine.current().unwrap().unwrap();
        assert!(machine.control(&declare).unwrap());
        machine
            .jump("@@!entry", Some("startup.s"), None, true)
            .unwrap();
        machine
    }

    /// Expands a text line shaped like `avg/include_route.s` `^selectjmp`:
    /// the generated module jumps into the caller's script. The synthetic
    /// module is retired as soon as the non-call transfer leaves it, so its
    /// table entry does not accumulate across a long play session.
    fn inject_branch_jump(machine: &mut Machine) -> Result<()> {
        machine.inject("\\jmp,@@!branch,startup.s", BTreeMap::new())?;
        let injected = machine.frame.path.clone();
        ensure!(machine.frame.inline, "injected frame not inline");
        ensure!(machine.transient.contains(&injected), "injected module not tracked");
        drive_control(machine)?;
        ensure!(
            machine.transient.is_empty(),
            "transient table retained {:?}",
            machine.transient
        );
        ensure!(
            machine.programs.len() == 1,
            "program table grew to {}",
            machine.programs.len()
        );
        ensure!(
            !machine.frame.inline && machine.stack.is_empty(),
            "synthetic inline frame must unwind on non-call jump"
        );
        ensure!(!machine.return_call()?, "stranded caller frame on stack");
        Ok(())
    }

    #[test]
    fn long_play_injected_branch_jumps_stay_bounded() {
        let mut machine = branch_program();
        for cycle in 0..1000 {
            machine
                .jump("@@!entry", Some("startup.s"), None, true)
                .unwrap();
            inject_branch_jump(&mut machine).unwrap();
            assert_eq!(
                machine.value("landed").unwrap().integer().unwrap(),
                1,
                "cycle {cycle}"
            );
            assert!(machine.transient.is_empty(), "cycle {cycle}");
            assert_eq!(machine.programs.len(), 1, "cycle {cycle}");
            assert!(machine.stack.is_empty(), "cycle {cycle}");
        }
    }

    fn save_screen_churn(machine: &mut Machine, cycle: usize) -> Option<Vec<u8>> {
        machine
            .declare("gvar", &["int".into(), "_m".into(), "_bh".into()])
            .unwrap();
        machine.cal("_m=50").unwrap();
        machine.cal("_bh=120").unwrap();
        machine
            .declare(
                "gvar",
                &["btn".into(), "Button[_m]".into(), "DelButton[_m]".into()],
            )
            .unwrap();
        // common.s Common_SetupButton: `\garr,DelButton` (dmode) and
        // Common_MovePos / Common_Setup: `\garr,Button`.
        for name in ["DelButton", "Button"] {
            machine.frame.pc = 0;
            let ins = Instruction {
                op: "garr".into(),
                args: vec![name.into()],
                line: cycle + 1,
                end: None,
                alternate: None,
                preprocess: false,
            };
            assert!(machine.control(&ins).unwrap());
            assert_eq!(
                machine.value("resultint[0]").unwrap().integer().unwrap(),
                50,
                "garr {name} cycle {cycle}"
            );
            assert_eq!(
                machine.value("resultint[1]").unwrap().integer().unwrap(),
                1,
                "garr {name} axis cycle {cycle}"
            );
        }
        let checkpoint = (cycle == 0)
            .then(|| machine.game_checkpoint(false).unwrap());
        // adapter delete: `\del,Button,DelButton`, `\del,_m,_bh`.
        for base in ["button", "delbutton"] {
            for index in 0..50 {
                machine.remove_global_value(&format!("{base}[{index}]"));
            }
            machine.remove_global_array(base);
        }
        for name in ["_m", "_bh"] {
            machine.remove_global_value(name);
            machine.remove_global_array(name);
        }
        // adapter collect_objects reachability prune of declared objects.
        let dead = machine
            .object_types
            .keys()
            .filter(|id| id.starts_with("object/"))
            .cloned()
            .collect::<Vec<_>>();
        for id in &dead {
            machine.object_types.remove(id);
        }
        checkpoint
    }

    #[test]
    fn save_screen_array_churn_and_checkpoint_round_trip() {
        let source = "@@Top\n\t\\jmp,@@!cycle,startup.s\n@@!cycle\n\t\\ret\n";
        let mut machine = startup(source);
        machine
            .jump("@@!cycle", Some("startup.s"), None, true)
            .unwrap();
        let base_globals = machine.globals.len();
        let base_arrays = machine.arrays.len();
        let base_types = machine.array_types.len();
        let base_shapes = machine.array_shapes.len();
        let base_objects = machine.object_types.len();
        let mut checkpoint_len = 0usize;
        for cycle in 0..400 {
            if let Some(bytes) = save_screen_churn(&mut machine, cycle) {
                checkpoint_len = bytes.len();
                let program = Program::parse_text("startup.s", source).unwrap();
                let mut restored = Machine::new(
                    BTreeMap::from([(program.path.clone(), Arc::new(program))]),
                    "startup.s",
                )
                .unwrap();
                restored.restore_game_checkpoint(&bytes).unwrap();
                assert!(restored
                    .value("button[7]")
                    .unwrap()
                    .text()
                    .starts_with("object/"));
                assert_eq!(restored.value("_m").unwrap().integer().unwrap(), 50);
            }
            assert_eq!(machine.globals.len(), base_globals, "cycle {cycle}");
            assert_eq!(machine.arrays.len(), base_arrays, "cycle {cycle}");
            assert_eq!(machine.array_types.len(), base_types, "cycle {cycle}");
            assert_eq!(machine.array_shapes.len(), base_shapes, "cycle {cycle}");
            assert_eq!(machine.object_types.len(), base_objects, "cycle {cycle}");
            assert_eq!(machine.frame.locals.len(), 0, "cycle {cycle}");
        }
        assert!(checkpoint_len > 0 && checkpoint_len < 2 * 1024 * 1024);
    }

    #[test]
    fn rejects_unbounded_transient_and_missing_module_without_panic() {
        // 300 expansions exceed the 256 active-module budget the old leak
        // exhausted; with retirement they remain bounded.
        let mut machine = branch_program();
        for _ in 0..300 {
            machine
                .jump("@@!entry", Some("startup.s"), None, true)
                .unwrap();
            inject_branch_jump(&mut machine).unwrap();
        }
        assert!(machine.transient.is_empty());
        assert_eq!(machine.programs.len(), 1);

        // Missing modules and damaged block metadata are returned errors.
        let mut missing = startup("@@Top\n\t\\ret\n");
        missing.frame.path = "ghost.s".into();
        let end = Instruction {
            op: "end".into(),
            args: vec![],
            line: 1,
            end: Some(0),
            alternate: None,
            preprocess: false,
        };
        assert!(missing.control(&end).is_err());

        // A control record whose start index is beyond the module code is a
        // named error, not a raw index panic.
        let mut damaged = Program::parse_text("ghost.s", "@@Top\n\\if,1\n\\end\n").unwrap();
        damaged.code[1].end = Some(77);
        let mut machine_damaged = Machine::new(
            BTreeMap::from([(damaged.path.clone(), Arc::new(damaged))]),
            "ghost.s",
        )
        .unwrap();
        machine_damaged
            .jump("@@top", Some("ghost.s"), None, true)
            .unwrap();
        let condition = machine_damaged.current().unwrap().unwrap();
        assert!(machine_damaged.control(&condition).unwrap());
        let end = machine_damaged.current().unwrap().unwrap();
        assert!(machine_damaged.control(&end).is_err());

        // A case branch whose end lies beyond the code stops scanning
        // instead of indexing past the instruction vector.
        let mut program =
            Program::parse_text("ghost.s", "@@Top\n\\case,1\n\\of,2\n\\end\n").unwrap();
        program.code[0].end = Some(program.code.len());
        let mut damaged = Machine::new(
            BTreeMap::from([(program.path.clone(), Arc::new(program))]),
            "ghost.s",
        )
        .unwrap();
        damaged
            .jump("@@top", Some("ghost.s"), None, true)
            .unwrap();
        let case = damaged.current().unwrap().unwrap();
        assert!(damaged.control(&case).unwrap());
        let branch = damaged.current().unwrap().unwrap();
        assert!(damaged.control(&branch).unwrap());
        assert!(damaged.frame.pc < damaged.programs[&damaged.frame.path].code.len() + 100);
    }
}

#[cfg(test)]
mod init_cell_tests {
    use super::*;

    fn machine(source: &str) -> Machine {
        let program = Program::parse_text("test.s", source).expect("parse");
        let programs = BTreeMap::from([("test.s".to_owned(), Arc::new(program))]);
        Machine::new(programs, "test.s").expect("machine")
    }

    fn declare(machine: &mut Machine, op: &str, kind: &str, name: &str) {
        machine
            .control(&Instruction {
                op: op.into(),
                args: vec![kind.into(), name.into()],
                line: 1,
                end: None,
                alternate: None,
                preprocess: true,
            })
            .expect("declare");
    }

    fn init(machine: &mut Machine, name: &str) -> Result<()> {
        let key = machine.key(name)?;
        machine
            .control(&Instruction {
                op: "init".into(),
                args: vec![key],
                line: 1,
                end: None,
                alternate: None,
                preprocess: true,
            })
            .map(|_| ())
    }

    /// 《雪女》 declares every name it resets except Game_RouteFlag, which no
    /// script in the whole game declares or reads. `init` resets declared cells
    /// to their type default and leaves such a stray name alone.
    #[test]
    fn init_resets_declared_cells_and_ignores_unknown_ones() {
        let mut m = machine("@@top\n\ret\n");
        declare(&mut m, "gvar", "str", "_Route");
        declare(&mut m, "gvar", "int", "_Count");
        m.cal("_Route=\"a/b.s\",_Count=7").expect("seed values");

        init(&mut m, "_Route").expect("route init");
        init(&mut m, "Game_RouteFlag").expect("stray init");
        init(&mut m, "_Count").expect("count init");

        assert_eq!(m.value("_Route").expect("route"), Value::Text(String::new()));
        assert_eq!(m.value("_Count").expect("count"), Value::Int(0));
        assert!(is_undefined_variable(&m.value("Game_RouteFlag").unwrap_err()));
    }

    /// The stray name must not pin a kind: a later `gvar,str` still declares a
    /// string, which a fabricated int cell from `init` would have shadowed.
    #[test]
    fn an_ignored_name_still_takes_its_real_kind_later() {
        let mut m = machine("@@top\n\ret\n");
        init(&mut m, "Game_RouteFlag").expect("init");
        declare(&mut m, "gvar", "str", "Game_RouteFlag");
        assert_eq!(
            m.value("Game_RouteFlag").expect("value"),
            Value::Text(String::new())
        );
    }

    /// The native constant table also registers the reserved save slot names.
    /// `backup/main.s` reads `_BackUpSaveFilename` before any script assigns
    /// it, so the VM must answer the native text value instead of reporting an
    /// undefined variable and aborting the tick.
    #[test]
    fn native_save_slot_filenames_are_predefined() {
        let m = machine("@@top\n\ret\n");
        assert_eq!(
            m.value("_SelectSaveFilename").expect("select slot"),
            Value::Text("SelectSaveData.svd".into())
        );
        assert_eq!(
            m.value("_BackUpSaveFilename").expect("backup slot"),
            Value::Text("BackUpSaveData.svd".into())
        );
        assert_eq!(
            m.value("_QuickSaveFilename").expect("quick slot"),
            Value::Text("QuickSaveData.svd".into())
        );
    }

    /// The cursor objects are native builtins: the AVG system selects `csr`
    /// and `scsr` before any script declares them.
    #[test]
    fn native_cursor_objects_are_predefined() {
        let m = machine("@@top\n\ret\n");
        assert_eq!(m.value("csr").expect("cursor"), Value::Text("csr".into()));
        assert_eq!(
            m.value("scsr").expect("system cursor"),
            Value::Text("scsr".into())
        );
    }

    fn garr(machine: &mut Machine, name: &str) -> [i32; 4] {
        machine
            .control(&Instruction {
                op: "garr".into(),
                args: vec![name.into()],
                line: 1,
                end: None,
                alternate: None,
                preprocess: true,
            })
            .expect("garr");
        std::array::from_fn(|i| machine.value(&format!("ResultInt[{i}]")).unwrap().integer().unwrap())
    }

    /// save/common.s asks `\garr,DelButton` and then branches on
    /// `ResultInt[0]>0`, and no script declares DelButton. A query has to
    /// answer "no extent" there rather than abort the save screen.
    #[test]
    fn an_undeclared_array_extent_is_zero() {
        let mut m = machine("@@top\n\ret\n");
        assert_eq!(garr(&mut m, "DelButton"), [0, 0, 0, 0]);
    }

    /// A declared array keeps reporting its real extent.
    #[test]
    fn a_declared_array_extent_is_unchanged() {
        let mut m = machine("@@top\n\ret\n");
        m.control(&Instruction {
            op: "gvar".into(),
            args: vec!["int".into(), "Flag[8]".into()],
            line: 1,
            end: None,
            alternate: None,
            preprocess: true,
        })
        .expect("declare array");
        assert_eq!(garr(&mut m, "Flag"), [8, 1, 1, 1]);
    }

    /// Only this crate's own "not declared" report is recoverable; every other
    /// failure must still surface from `init`.
    #[test]
    fn only_the_declaration_report_is_recoverable() {
        let missing = anyhow::anyhow!("undefined QLIE variable game_routeflag");
        assert!(is_undefined_variable(&missing));

        let other = anyhow::anyhow!("unsupported QLIE variable type obj");
        assert!(!is_undefined_variable(&other));
        let io = anyhow::anyhow!("QLIE script_fileloaderror: x.png");
        assert!(!is_undefined_variable(&io));
    }

    #[test]
    fn machine_registers_sdat_builtin_singleton() {
        let m = machine("@@top\n\\ret\n");
        assert_eq!(m.value("sdat").expect("sdat global"), Value::Text("sdat".into()));
        assert_eq!(m.object_types.get("sdat").map(String::as_str), Some("sdat"));
    }

    #[test]
    fn machine_registers_minor_builtin_singletons() {
        let m = machine("@@top\n\\ret\n");
        for name in ["twitter", "ppngpool", "ext", "clip", "reg"] {
            assert_eq!(
                m.value(name).expect("builtin global"),
                Value::Text(name.into())
            );
            assert_eq!(
                m.object_types.get(name).map(String::as_str),
                Some(name)
            );
        }
    }

    fn run_control(m: &mut Machine, limit: usize) {
        for _ in 0..limit {
            let Some(ins) = m.current().expect("current instruction") else {
                return;
            };
            if ins.op == "ret" {
                return;
            }
            assert!(
                m.control(&ins).expect("control execution"),
                "unexpected non-control op {}",
                ins.op
            );
        }
        panic!("step limit {limit} exceeded");
    }

    #[test]
    fn if_else_fi_and_for_next_execute_correctly() {
        let mut m = machine(
            "\
@@top
\\var,int,a,b,sum,k
\\if,1
\\cal,a=10
\\else
\\cal,a=99
\\fi
\\if,0
\\cal,b=99
\\else
\\cal,b=20
\\fi
\\for,k=0,k<3,k++
\\cal,sum=sum+k+1
\\next
\\ret
",
        );
        run_control(&mut m, 100);
        assert_eq!(m.value("a").unwrap(), Value::Int(10));
        assert_eq!(m.value("b").unwrap(), Value::Int(20));
        assert_eq!(m.value("sum").unwrap(), Value::Int(6));
    }

    #[test]
    fn one_arg_for_condition_loop_iterates_and_skips_when_false() {
        let mut m = machine(
            "\
@@top
\\var,int,i,acc,zero_iters
\\cal,i=0,acc=0,zero_iters=0
\\for,i<3
\\cal,acc=acc+10,i++
\\next
\\for,i<3
\\cal,zero_iters=1
\\next
\\ret
",
        );
        run_control(&mut m, 100);
        assert_eq!(m.value("i").unwrap(), Value::Int(3));
        assert_eq!(m.value("acc").unwrap(), Value::Int(30));
        assert_eq!(m.value("zero_iters").unwrap(), Value::Int(0));
    }

    #[test]
    fn case_branch_scan_respects_nested_fi_and_next() {
        let mut m = machine(
            "\
@@top
\\var,int,sel,out,k
\\cal,sel=2,out=0
\\case,sel
\\ans,1
\\if,1
\\cal,out=11
\\fi
\\for,k=0,k<2,k++
\\cal,out=out+1
\\next
\\ans,2
\\if,1
\\cal,out=22
\\fi
\\else
\\cal,out=99
\\end
\\ret
",
        );
        run_control(&mut m, 100);
        assert_eq!(m.value("out").unwrap(), Value::Int(22));
    }

    #[test]
    fn unclosed_if_and_case_at_eof_execute_cleanly() {
        // (a) Unclosed \if at EOF with false condition skips cleanly to EOF
        let mut m_false = machine(
            "\
@@top
\\var,int,a
\\cal,a=7
\\if,0
\\cal,a=99
",
        );
        for _ in 0..50 {
            let Some(ins) = m_false.current().expect("current") else {
                break;
            };
            assert!(m_false.control(&ins).expect("control"), "op {}", ins.op);
        }
        assert_eq!(m_false.value("a").unwrap(), Value::Int(7));

        // (b) Unclosed \if returning via \ret and unclosed \case at EOF
        let mut m = machine(
            "\
@@top
\\var,int,a,b
\\cal,a=0,b=0
\\sub,@@helper,self,1
\\cal,a=ResultInt[0]
\\case,a
\\ans,99
\\cal,b=999
\\ans,42
\\cal,b=b+100
\\jmp,@@done
@@helper
\\var,int,v
\\if,ParamInt[0]
\\cal,v=42
\\cal,ResultInt[0]=v
\\ret
@@done
",
        );
        for _ in 0..100 {
            let Some(ins) = m.current().expect("current") else {
                break;
            };
            assert!(m.control(&ins).expect("control"), "op {}", ins.op);
        }
        assert_eq!(m.value("a").unwrap(), Value::Int(42));
        assert_eq!(m.value("b").unwrap(), Value::Int(100));
    }

    fn machine_with_modules(modules: &[(&str, &str)], entry: &str) -> Machine {
        let mut programs = BTreeMap::new();
        for (path, source) in modules {
            let p = Program::parse_text(path, source).expect("parse program");
            programs.insert(p.path.clone(), Arc::new(p));
        }
        Machine::new(programs, entry).expect("machine")
    }

    fn run_until_halt(m: &mut Machine, limit: usize) {
        for _ in 0..limit {
            match m.current().expect("current") {
                Some(ins) => {
                    assert!(
                        m.control(&ins).expect("control"),
                        "unexpected non-control op {}",
                        ins.op
                    );
                }
                None => {
                    if !m.return_call().expect("return_call") {
                        return;
                    }
                }
            }
        }
        panic!("step limit {limit} exceeded");
    }

    #[test]
    fn first_source_site_wins_across_both_include_kinds() {
        let mut m = machine_with_modules(&[
            ("root.s", "@@Top\n"),
            ("scene.s", "@@@!first.s\n@@@second.s\n"),
            ("first.s", "@@Top\n\\cal,x=1\n"),
            ("second.s", "@@Top\n\\cal,x=2\n"),
        ], "root.s");
        m.jump("@@Top", Some("scene.s"), None, false).unwrap();
        assert_eq!(m.frame.path, "first.s");

        let mut other = machine_with_modules(&[
            ("root.s", "@@Top\n"),
            ("scene.s", "@@@second.s\n@@@!first.s\n"),
            ("first.s", "@@Top\n"),
            ("second.s", "@@Top\n"),
        ], "root.s");
        other.jump("@@Top", Some("scene.s"), None, false).unwrap();
        assert_eq!(other.frame.path, "second.s");
    }

    #[test]
    fn once_include_fallthrough_header_runs_before_body_even_with_inline_footer() {
        let modules = [
            (
                "root.s",
                "\
@@Top
\\gvar,int,header_ran,lib_ran,body_ran,footer_ran
\\jmp,@@Top,\"scene.s\"
",
            ),
            (
                "scene.s",
                "\
@@@!header.s
@@MAIN
\\cal,body_ran=header_ran*10+1
@@@footer.s
",
            ),
            (
                "header.s",
                "\
@@@!lib.s
@@Top
\\sub,@@!Lib_Init
\\cal,header_ran=lib_ran+1
",
            ),
            (
                "lib.s",
                "\
@@!Lib_Init
\\cal,lib_ran=1
\\ret
",
            ),
            (
                "footer.s",
                "\
\\cal,footer_ran=body_ran+1
",
            ),
        ];

        // (a) Entered via \jmp,@@Top,"scene.s"
        let mut m = machine_with_modules(&modules, "root.s");
        let mut saw_lib_depth = None;
        for _ in 0..100 {
            match m.current().expect("current") {
                Some(ins) => {
                    if m.frame.path == "lib.s" {
                        saw_lib_depth = Some(m.stack.len());
                    }
                    assert!(m.control(&ins).expect("control"), "op {}", ins.op);
                }
                None => {
                    if !m.return_call().expect("return_call") {
                        break;
                    }
                }
            }
        }
        assert_eq!(m.value("lib_ran").unwrap(), Value::Int(1));
        assert_eq!(m.value("header_ran").unwrap(), Value::Int(2));
        assert_eq!(m.value("body_ran").unwrap(), Value::Int(21));
        assert_eq!(m.value("footer_ran").unwrap(), Value::Int(22));
        // Stack in lib.s is [scene.s, header.s] — no extra inline frames for lib.s.
        assert_eq!(saw_lib_depth, Some(2));

        // (b) Entered via \sub,@@Top,"scene.s"
        let sub_modules = [
            (
                "root.s",
                "\
@@Top
\\gvar,int,header_ran,lib_ran,body_ran,footer_ran,after_sub
\\sub,@@Top,\"scene.s\"
\\cal,after_sub=footer_ran+1
",
            ),
            modules[1],
            modules[2],
            modules[3],
            modules[4],
        ];
        let mut m_sub = machine_with_modules(&sub_modules, "root.s");
        run_until_halt(&mut m_sub, 100);
        assert_eq!(m_sub.value("footer_ran").unwrap(), Value::Int(22));
        assert_eq!(m_sub.value("after_sub").unwrap(), Value::Int(23));
    }

    #[test]
    fn once_include_non_fallthrough_top_runs_without_inline_frame_or_inline_fallback() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,int,header_ran,body_ran,footer_ran
\\jmp,@@Top,\"scene.s\"
",
                ),
                (
                    "scene.s",
                    "\
@@@!header_jmp.s
\\cal,body_ran=999
@@Start
\\cal,body_ran=header_ran+1
@@@footer.s
",
                ),
                (
                    "header_jmp.s",
                    "\
@@Top
\\cal,header_ran=5
\\jmp,@@Start
",
                ),
                (
                    "footer.s",
                    "\
\\cal,footer_ran=body_ran+1
",
                ),
            ],
            "root.s",
        );
        let mut saw_header_depth = None;
        for _ in 0..100 {
            match m.current().expect("current") {
                Some(ins) => {
                    if m.frame.path == "header_jmp.s" {
                        saw_header_depth = Some(m.stack.len());
                    }
                    assert!(m.control(&ins).expect("control"), "op {}", ins.op);
                }
                None => {
                    if !m.return_call().expect("return_call") {
                        break;
                    }
                }
            }
        }
        assert_eq!(saw_header_depth, Some(0));
        assert_eq!(m.value("header_ran").unwrap(), Value::Int(5));
        assert_eq!(m.value("body_ran").unwrap(), Value::Int(6));
        assert_eq!(m.value("footer_ran").unwrap(), Value::Int(7));
    }

    #[test]
    fn inline_include_prelude_without_top_still_falls_back_to_pc_zero() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,int,prelude_ran,body_ran
\\jmp,@@Top,\"scene.s\"
",
                ),
                (
                    "scene.s",
                    "\
@@@prelude.s
\\cal,body_ran=prelude_ran+1
",
                ),
                (
                    "prelude.s",
                    "\
\\cal,prelude_ran=3
",
                ),
            ],
            "root.s",
        );
        run_until_halt(&mut m, 100);
        assert_eq!(m.value("prelude_ran").unwrap(), Value::Int(3));
        assert_eq!(m.value("body_ran").unwrap(), Value::Int(4));
    }

    #[test]
    fn injected_jmp_unwinds_inline_frame_and_keeps_selffilename_current_across_scenes() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,int,scene1_runs,scene2_runs,done,trigger
\\gvar,str,seen_scene1,seen_scene2
\\jmp,@@Top,\"scene1.s\"
@@scene1_end
\\jmp,@@Top,\"scene2.s\"
@@scene2_end
\\cal,done=1
",
                ),
                (
                    "route.s",
                    "\
@@!route_jump
\\jmp,@@choice_0
",
                ),
                (
                    "scene1.s",
                    "\
@@@!route.s
@@Top
\\cal,scene1_runs=scene1_runs+1
\\cal,seen_scene1=SelfFileName
\\cal,trigger=1
\\cal,scene1_runs=999
@@choice_0
\\jmp,@@scene1_end,\"root.s\"
",
                ),
                (
                    "scene2.s",
                    "\
@@Top
\\cal,scene2_runs=scene2_runs+1
\\cal,seen_scene2=SelfFileName
\\if,SelfFileName==\"scene1.s\"
\\jmp,@@scene1_end,\"root.s\"
\\fi
\\if,SelfFileName==\"scene2.s\"
\\jmp,@@scene2_end,\"root.s\"
\\fi
",
                ),
            ],
            "root.s",
        );

        let mut injected = false;
        for _ in 0..100 {
            match m.current().expect("current") {
                Some(ins) => {
                    assert!(m.control(&ins).expect("control"), "op {}", ins.op);
                    if !injected && m.value("trigger").ok() == Some(Value::Int(1)) {
                        injected = true;
                        m.inject("\\jmp,@@!route_jump,self,", BTreeMap::new())
                            .expect("inject");
                    }
                }
                None => {
                    if !m.return_call().expect("return_call") {
                        break;
                    }
                }
            }
        }

        assert_eq!(m.value("scene1_runs").unwrap(), Value::Int(1));
        assert_eq!(m.value("scene2_runs").unwrap(), Value::Int(1));
        assert_eq!(m.value("done").unwrap(), Value::Int(1));
        assert_eq!(m.value("seen_scene1").unwrap(), Value::Text("scene1.s".into()));
        assert_eq!(m.value("seen_scene2").unwrap(), Value::Text("scene2.s".into()));
        assert!(m.stack.is_empty(), "stack should not retain inline caller");
        assert!(m.transient.is_empty(), "transient eval module should be cleaned up");
        assert!(!m.frame.inline);
    }

    #[test]
    fn intra_module_jmp_inside_inline_header_still_falls_through_to_includer() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,int,header_ran,body_ran,body_runs
\\jmp,@@Top,\"scene.s\"
",
                ),
                (
                    "scene.s",
                    "\
@@@header.s
\\cal,body_runs=body_runs+1
\\cal,body_ran=header_ran+1
",
                ),
                (
                    "header.s",
                    "\
@@Top
\\jmp,@@tail
\\cal,header_ran=99
@@tail
\\cal,header_ran=7
",
                ),
            ],
            "root.s",
        );

        run_until_halt(&mut m, 100);
        assert_eq!(m.value("header_ran").unwrap(), Value::Int(7));
        assert_eq!(m.value("body_ran").unwrap(), Value::Int(8));
        assert_eq!(m.value("body_runs").unwrap(), Value::Int(1));
        assert!(m.stack.is_empty());
        assert!(!m.frame.inline);
    }

    #[test]
    fn selffilename_and_jmp_heal_stranded_inline_frame_from_saved_state() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,int,done
\\gvar,str,seen_name,seen_dir
@@scene2_end
\\cal,done=1
",
                ),
                ("dir/scene1.s", "@@Top\n"),
                (
                    "dir/scene2.s",
                    "\
@@Top
\\cal,seen_name=SelfFileName
\\cal,seen_dir=SelfFilePath
\\jmp,@@scene2_end,\"root.s\"
",
                ),
            ],
            "root.s",
        );
        // Declare globals in root.s before simulating a loaded save mid-scene2.
        for _ in 0..2 {
            let ins = m.current().unwrap().unwrap();
            assert!(m.control(&ins).unwrap());
        }
        m.stack.push(Frame {
            path: "dir/scene1.s".into(),
            reader_path: "dir/scene1.s".into(),
            pc: 1,
            inline: false,
            ..Default::default()
        });
        m.frame = Frame {
            path: "dir/scene2.s".into(),
            reader_path: "dir/scene2.s".into(),
            pc: 0,
            inline: true,
            ..Default::default()
        };

        run_until_halt(&mut m, 50);
        assert_eq!(
            m.value("seen_name").unwrap(),
            Value::Text("dir/scene2.s".into())
        );
        assert_eq!(m.value("seen_dir").unwrap(), Value::Text("dir/".into()));
        assert_eq!(m.value("done").unwrap(), Value::Int(1));
        assert!(m.stack.is_empty());
        assert!(!m.frame.inline);
    }

    #[test]
    fn eval_label_and_control_jumps_preserve_operator_chars_in_raw_labels() {
        let mut m = machine_with_modules(
            &[
                (
                    "root.s",
                    "\
@@Top
\\gvar,str,root_file,dyn_label,passed_param
\\gvar,int,reached_jmp,reached_sub,reached_go,reached_dyn
\\cal,root_file=\"root.s\"
\\cal,dyn_label=\"@@dyn-03@\"
\\sub,@@outer-01@,self,@@arg-02
\\jmp,@@ch09-02@,root_file
@@outer-01@
\\cal,passed_param=ParamStr[0]
\\sub,@@inner-01@
\\ret
@@inner-01@
\\cal,reached_sub=1
\\ret,@@outer-01@
@@ch09-02@
\\cal,reached_jmp=1
\\jmp,dyn_label,root_file
@@dyn-03@
\\cal,reached_dyn=1
\\go,@@end-04
@@end-04
\\cal,reached_go=1
",
                ),
            ],
            "root.s",
        );

        assert_eq!(m.eval_label("@@ch09-02@").unwrap(), "@@ch09-02@");
        assert_eq!(m.eval_label("@@ch09-02").unwrap(), "@@ch09-02");
        assert_eq!(m.eval_label("@@!a+b-1").unwrap(), "@@!a+b-1");
        assert_eq!(m.eval_label("\"@@\"+\"x-1@\"").unwrap(), "@@x-1@");
        assert_eq!(m.eval_label("").unwrap(), "");

        run_until_halt(&mut m, 100);
        assert_eq!(m.value("reached_sub").unwrap(), Value::Int(1));
        assert_eq!(
            m.value("passed_param").unwrap(),
            Value::Text("@@arg-02".into())
        );
        assert_eq!(m.value("reached_jmp").unwrap(), Value::Int(1));
        assert_eq!(m.value("reached_dyn").unwrap(), Value::Int(1));
        assert_eq!(m.value("reached_go").unwrap(), Value::Int(1));
    }
}
