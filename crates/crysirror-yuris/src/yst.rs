// SPDX-License-Identifier: MPL-2.0
//! Native standalone loose YST subset. ERIS is a separate profile.
use super::{
    source, yssd,
    yst_input::Controls,
    yst_pointer::{Coverage, HitValue, Pointer},
    yst_raster::BitmapEdit,
    yst_syntax as syn,
    yst_ui::{Dialog, MenuDecl, Menus},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    image_processing::{ImageJob, ImageProcessState},
    path::{Mount, VfsPath},
    service::{
        CivilTime, CivilTimeQuery, CivilTimeState, ClientStorage, HostServices, InputFrame,
        SessionSeedQuery, SessionSeedSource, SessionSeedState, StorageWrite, StorageWriteState,
        buttons,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{model::ClientSpec, runtime::VmFactory};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
};

#[path = "yst_vars.rs"]
mod vars;
#[path = "yst_cg.rs"]
mod cg;
#[path = "yst_cg_act.rs"]
mod cg_act;
#[path = "yst_save.rs"]
mod saves;
#[path = "yst_window.rs"]
mod window;
#[path = "yst_font.rs"]
mod font;
#[path = "yst_sound.rs"]
mod sound;
#[path = "yst_tasks.rs"]
mod tasks;
#[path = "yst_product.rs"]
mod product;
#[path = "yst_movie.rs"]
mod movie;
#[path = "yst_misc.rs"]
mod misc;
#[path = "yst_options.rs"]
mod options;
#[path = "yst_emote.rs"]
mod emote_layers;

pub const YST_ENGINE_ID: &str = "yuris-yst";
pub const YST_PROJECT_CONFIG: &str = "config/projectconfig.txt";
pub const YST_SYSTEM_SOURCE: &str = "script/system.yst";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct YstConfig {
    pub scripts: Vec<String>,
    pub canvas: [u32; 2],
    pub sound: bool,
    /// Asset directory of a compiled `ysbin` project, instead of sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled: Option<String>,
}

impl YstConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(dir) = &self.compiled {
            source::relative(dir)?;
            ensure!(self.scripts.is_empty(), "compiled YU-RIS project lists sources");
            ensure!(
                self.canvas.iter().all(|v| (1..=8192).contains(v)),
                "YU-RIS canvas bounds"
            );
            return Ok(());
        }
        ensure!((1..=128).contains(&self.scripts.len()), "YST script count");
        ensure!(
            self.canvas == [0, 0] || self.canvas.iter().all(|v| (1..=8192).contains(v)),
            "YST canvas bounds"
        );
        let mut seen = BTreeSet::new();
        for path in &self.scripts {
            source::relative(path)?;
            ensure!(
                path.starts_with("script/")
                    && path.to_ascii_lowercase().ends_with(".yst")
                    && path.split('/').count() <= 8
                    && seen.insert(path.to_ascii_lowercase()),
                "duplicate or unsupported YST script path"
            );
        }
        ensure!(
            seen.contains(YST_SYSTEM_SOURCE),
            "missing YST system source"
        );
        Ok(())
    }
}

pub fn yst_project_settings(config: &[u8], system: &[u8]) -> Result<Option<([u32; 2], bool)>> {
    let code = source::decode(system)?;
    if !code
        .lines()
        .map(source::line_code)
        .map(str::trim)
        .any(|s| s.eq_ignore_ascii_case("#SYSTEM_START"))
    {
        return Ok(None);
    }
    let mut canvas = None;
    let mut sound = None;
    for line in source::decode(config)?
        .lines()
        .map(source::line_code)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (name, args, rest) = syn::command(line)?.context("YST SYSTEMMODE declaration")?;
        ensure!(
            name.eq_ignore_ascii_case("SYSTEMMODE") && rest.is_empty(),
            "expected YST SYSTEMMODE declaration"
        );
        let args = syn::args(args)?;
        for (k, v) in &args {
            match k.as_str() {
                "RX" => {
                    let w = v.parse::<u32>()?;
                    let h = args
                        .get("RY")
                        .context("YST canvas height")?
                        .parse::<u32>()?;
                    ensure!(
                        (w == 0 && h == 0) || ((1..=8192).contains(&w) && (1..=8192).contains(&h)),
                        "unsupported YST canvas ({w}, {h})"
                    );
                    ensure!(canvas.replace([w, h]).is_none(), "duplicate YST canvas");
                }
                "RY" => ensure!(args.contains_key("RX"), "YST canvas width"),
                "SOUND" => {
                    ensure!(
                        matches!(v.as_str(), "0" | "1"),
                        "unsupported YST audio option"
                    );
                    ensure!(
                        sound.replace(v == "1").is_none(),
                        "duplicate YST audio option"
                    );
                }
                // Authoring/thread configuration or native window title. The
                // CrySirror launcher still owns threading and window admission.
                "DEBUGMODE" | "TITLEBAR" | "THREAD" => {}
                _ => bail!("unsupported YST project option {k}"),
            }
        }
    }
    Ok(canvas.map(|size| (size, sound.unwrap_or(true))))
}

pub(super) struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "YST opens only original loose source"
        );
        let config: YstConfig = serde_json::from_value(spec.config.clone())?;
        config.validate()?;
        Ok(Box::new(Runtime::new(client, config)))
    }
}

#[derive(Clone)]
struct Line {
    path: String,
    number: usize,
    op: Op,
}

#[derive(Clone, Debug)]
enum Op {
    Label,
    Native(String, String),
    Assign(String),
    Text(String),
    SourceEnd,
    ErisReturn(String),
}

#[derive(Default)]
struct Program {
    code: Vec<Line>,
    labels: BTreeMap<String, usize>,
    pairs: BTreeMap<usize, usize>,
    branch_next: BTreeMap<usize, usize>,
    if_continue: BTreeMap<usize, usize>,
    inline_click: bool,
    macros: syn::Macros,
    loop_end: BTreeMap<usize, usize>,
    globals: Vec<Line>,
    /// Global save group and type by variable name (VARACT INIT, SAVE G_*).
    groups: BTreeMap<String, (u8, u8)>,
    /// Compiled script paths in `yst_list` order (`TASKINFO[FILENO]`).
    files: Vec<String>,
    /// Compiled system-variable slots (`ysv.ybn` ids below 1000).
    system: Vec<super::ybn::SystemVar>,
    compiled: bool,
    /// YSTB release of a compiled project (0 for loose sources).
    release: u32,
    /// Text lines of the compiled project (`@_TEXT_NUM`).
    text_lines: i64,
    entry: usize,
    /// IFBREAK pc to its enclosing IFEND pcs, innermost first.
    if_break: BTreeMap<usize, Vec<usize>>,
}

impl Program {
    fn load_compiled(storage: &dyn ClientStorage, dir: &str) -> Result<Self> {
        let mut bytes_left: usize = 256 * 1024 * 1024;
        let mut read = |name: &str| -> Result<Option<Vec<u8>>> {
            let path = VfsPath::new(Mount::Asset, &format!("{dir}/{name}"))?;
            if !storage.exists(&path) {
                return Ok(None);
            }
            let reader = storage.open_asset(&path)?;
            let n = usize::try_from(reader.len()?)?;
            ensure!(n <= bytes_left.min(64 * 1024 * 1024), "YBN size budget");
            bytes_left -= n;
            let mut bytes = vec![0; n];
            let mut at = 0;
            while at < n {
                let got = reader.read_at(at as u64, &mut bytes[at..])?;
                ensure!(got > 0 && got <= n - at, "incomplete YBN read");
                at += got;
            }
            Ok(Some(bytes))
        };
        let project = super::ybn::project(&mut read)?;
        // `@_TEXT_NUM`: the text-line count in the `yst.ybn` header
        // (dword 3; read by the 0.292 and 0.495 loaders).
        let text_lines = read("yst.ybn")?
            .filter(|b| b.len() >= 16 && b.starts_with(b"YSTD"))
            .map_or(0, |b| i64::from(u32::from_le_bytes([b[12], b[13], b[14], b[15]])));
        let mut p = Self { compiled: true, release: project.version, text_lines, system: project.system.clone(), groups: project.groups.clone(), ..Self::default() };
        // Number the declarations so runtime errors name the variable.
        for (i, line) in project.globals.iter().enumerate() {
            p.statements("ysbin/ysv.ybn", i + 1, line, true)?;
        }
        // Early TASKINFO[FILENO] reads the one-based YST index, including
        // holes for macro-only sources (0x42bfd7).
        p.files = project.source_paths;
        for (path, lines) in project.scripts {
            for (number, stmt) in lines {
                match stmt {
                    super::ybn::Stmt::Code(code) => p
                        .statements(&path, number, &code, false)
                        .with_context(|| {
                            let shown: String = code.chars().take(160).collect();
                            format!("lowered {path}:{number}: {shown}")
                        })?,
                    super::ybn::Stmt::Text(text) => {
                        p.push(Line { path: path.clone(), number, op: Op::Text(text) }, false)?
                    }
                }
            }
        }
        // Like loose sources, compiled projects enter at SYSTEM_START; a
        // project without it starts at compiled script 0.
        let entry = p.labels.get("SYSTEM_START").copied().unwrap_or(0);
        p.link_from(entry)?;
        Ok(p)
    }
    fn load(storage: &dyn ClientStorage, config: &YstConfig) -> Result<Self> {
        if let Some(dir) = &config.compiled {
            return Self::load_compiled(storage, dir);
        }
        let mut p = Self::default();
        let mut bytes_left = 2 * 1024 * 1024;
        let mut sources = Vec::new();
        for path in &config.scripts {
            let reader = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
            let n = usize::try_from(reader.len()?)?;
            ensure!(n <= bytes_left.min(256 * 1024), "YST source size budget");
            bytes_left -= n;
            let mut bytes = vec![0; n];
            let mut read = 0;
            while read < n {
                let got = reader.read_at(read as u64, &mut bytes[read..])?;
                ensure!(got > 0 && got <= n - read, "incomplete YST source read");
                read += got;
            }
            let text = source::decode(&bytes).with_context(|| format!("YST source {path}"))?;
            if path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("macro.yst"))
            {
                p.add(path, &text)?;
            } else {
                sources.push((path, text));
            }
        }
        for (path, text) in sources {
            p.add(path, &text)?;
            if config.canvas == [0, 0] && !path.eq_ignore_ascii_case("script/global.yst") {
                p.code.push(Line {
                    path: path.to_owned(),
                    number: text.lines().count(),
                    op: Op::SourceEnd,
                });
            }
        }
        p.link("SYSTEM_START")?;
        Ok(p)
    }
    fn add(&mut self, path: &str, text: &str) -> Result<()> {
        if path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("macro.yst"))
        {
            self.macros.read(text)?;
            self.inline_click = self.macros.is_click();
            return Ok(());
        }
        let global = path.eq_ignore_ascii_case("script/global.yst");
        for (idx, source) in text.lines().enumerate() {
            let original = super::source::line_code(source).trim();
            // Standalone source-level braces delimit structured authoring
            // blocks; the YST IF/LOOP opcodes still determine execution.
            if matches!(original, "{" | "}") {
                continue;
            }
            let expanded = self
                .macros
                .expand(original)
                .with_context(|| format!("YST macro {path}:{}", idx + 1))?;
            let source = expanded.as_deref().unwrap_or(original);
            self.statements(path, idx + 1, source, global)?;
        }
        Ok(())
    }
    fn statements(&mut self, path: &str, number: usize, mut source: &str, global: bool) -> Result<()> {
        {
            while !source.is_empty() {
                let op;
                if let Some(label) = source.strip_prefix('#') {
                    let label = label.trim_start_matches('=').trim();
                    let limit = match self.release { 220 => 32, 225 => 256, _ => 128 };
                    ensure!(
                        !label.is_empty() && label.chars().count() <= limit && !global,
                        "invalid YST label"
                    );
                    let label = self.label_key(syn::value(label));
                    ensure!(
                        self.labels.insert(label.clone(), self.code.len()).is_none(),
                        "duplicate YST label {label}"
                    );
                    op = Op::Label;
                    source = "";
                } else if let Some(label) = source
                    .strip_prefix(r"\ERIS.ON(")
                    .and_then(|v| v.strip_suffix(')'))
                {
                    op = Op::ErisReturn(crate::source::string(label.trim()).to_owned());
                    source = "";
                } else if let Some((name, args, tail)) = syn::command(source)? {
                    op = Op::Native(name.to_ascii_uppercase(), args.into());
                    source = tail.strip_prefix(';').map(str::trim_start).unwrap_or(tail);
                } else if source.starts_with(['@', '$']) {
                    let (assignment, tail) = syn::assignment(source)?;
                    op = Op::Assign(assignment.into());
                    source = tail;
                } else {
                    op = Op::Text(source.into());
                    source = "";
                }
                self.push(Line { path: path.into(), number, op }, global)?;
            }
        }
        Ok(())
    }
    /// Loose sources match labels case-insensitively. The original engine
    /// compares compiled label names exactly.
    fn label_key(&self, name: &str) -> String {
        if self.compiled {
            name.to_owned()
        } else {
            name.to_ascii_uppercase()
        }
    }
    fn push(&mut self, line: Line, global: bool) -> Result<()> {
        // Loose authoring sources and compiled ysbin projects differ in size.
        let budget = if self.compiled { 1 << 21 } else { 32768 };
        ensure!(
            self.code.len() + self.globals.len() <= budget,
            "YST line budget"
        );
        if global {
            self.globals.push(line);
        } else {
            self.code.push(line);
        }
        Ok(())
    }
    fn link(&mut self, entry: &str) -> Result<()> {
        let pc = *self
            .labels
            .get(entry)
            .with_context(|| format!("missing YST entry label {entry}"))?;
        self.link_from(pc)
    }
    fn link_from(&mut self, entry: usize) -> Result<()> {
        ensure!(entry < self.code.len().max(1), "YST entry outside program");
        self.entry = entry;
        let mut open_if = Vec::new();
        let mut loops = Vec::new();
        let mut breaks: Vec<Vec<usize>> = Vec::new();
        for (pc, line) in self.code.iter().enumerate() {
            // SOMETIMES subsection labels are placed in loops, so only the
            // original block boundaries, not labels, terminate scoping here.
            let Op::Native(name, _) = &line.op else {
                continue;
            };
            match name.as_str() {
                "IF" => {
                    open_if.push(vec![pc]);
                    breaks.push(Vec::new());
                }
                "IFBREAK" => {
                    ensure!(!breaks.is_empty(), "YST IFBREAK outside IF");
                    for level in &mut breaks {
                        level.push(pc);
                    }
                }
                "ELSE" => {
                    let chain = open_if.last_mut().context("YST ELSE outside IF")?;
                    let previous = *chain.last().unwrap();
                    ensure!(
                        chain.len() == 1
                            || matches!(&self.code[previous].op, Op::Native(_, cond) if !cond.is_empty()),
                        "YST ELSE after unconditional alternative"
                    );
                    chain.push(pc);
                }
                "IFEND" => {
                    let chain = open_if.pop().context("YST IFEND outside IF")?;
                    for b in breaks.pop().unwrap_or_default() {
                        self.if_break.entry(b).or_default().push(pc);
                    }
                    for (i, marker) in chain.iter().copied().enumerate() {
                        self.branch_next
                            .insert(marker, chain.get(i + 1).copied().unwrap_or(pc));
                        if i != 0 {
                            self.pairs.insert(marker, pc + 1);
                        }
                    }
                }
                "IFCONTINUE" => {
                    let chain = open_if.last().context("YST IFCONTINUE outside IF")?;
                    self.if_continue.insert(pc, chain[0]);
                }
                "LOOP" => loops.push(pc),
                "LOOPEND" => {
                    let start = loops.pop().context("YST LOOPEND outside LOOP")?;
                    self.pairs.insert(pc, start);
                    self.loop_end.insert(start, pc);
                }
                _ => {}
            }
        }
        ensure!(open_if.is_empty() && loops.is_empty(), "unclosed YST block");
        Ok(())
    }
}

#[derive(Clone)]
struct Layer {
    asset: Option<String>,
    solid: Option<[u8; 4]>,
    rect: [i32; 4],
    order: i32,
    explicit_order: bool,
    opacity: u16,
    transition: LayerTransition,
    /// `MODE` 0..=18 (manual `cg/cg.html`).
    mode: i64,
    shown: bool,
    rotate_deg: f64,
    clip_rotation: bool,
    text: Option<(String, String, i32)>,
}
impl Layer {
    fn new(order: i32) -> Self {
        Self {
            asset: None,
            solid: None,
            rect: [0, 0, 1, 1],
            order,
            explicit_order: false,
            opacity: 256,
            transition: LayerTransition::default(),
            mode: 0,
            shown: true,
            rotate_deg: 0.,
            clip_rotation: false,
            text: None,
        }
    }
}

#[derive(Clone, Copy)]
struct LayerTransition {
    phase: u16,
    precision: u16,
    rule: Option<u32>,
}
impl Default for LayerTransition {
    fn default() -> Self {
        Self {
            phase: 256,
            precision: 0,
            rule: None,
        }
    }
}
impl LayerTransition {
    fn render_opacity(self, layer_opacity: u16) -> u32 {
        let phase = if self.rule.is_some() && self.precision > 0 { 256 } else { self.phase };
        u32::from(layer_opacity) * u32::from(phase) * 255 / 65_536
    }
    /// The 0..=256 opacity after a fading (rule-less) transition.
    fn render_weight(self, layer_opacity: u16) -> u32 {
        let phase = if self.rule.is_some() && self.precision > 0 {
            256
        } else {
            self.phase
        };
        u32::from(layer_opacity) * u32::from(phase) / 256
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Repeat {
    start: usize,
    end: usize,
    call_depth: usize,
    counter: u32,
    count: Option<u32>,
}

#[derive(Clone)]
struct TextSpan {
    font: String,
    size: i32,
    color: [u8; 4],
    content: String,
}

#[derive(Clone, Copy)]
struct TextReveal {
    started: u64,
    delay_ms: u64,
    before: usize,
    count: usize,
    visible: usize,
    inline_click: bool,
}
impl TextReveal {
    fn at(self, now: u64, skip: bool) -> usize {
        if skip {
            self.count
        } else {
            self.count
                .min((now.saturating_sub(self.started) / self.delay_ms) as usize + 1)
        }
    }
}

struct Text {
    layer: u32,
    size: i32,
    font: String,
    color: [u8; 4],
    spans: Vec<TextSpan>,
    published_spans: usize,
    glyph_wait_ms: u64,
    reveal: Option<TextReveal>,
    auto_click: bool,
    auto_page: bool,
    auto_return: bool,
    clear_next: bool,
    content: String,
    source_text: String,
}
impl Default for Text {
    fn default() -> Self {
        Self {
            layer: 0,
            size: 24,
            font: "default".into(),
            color: [255; 4],
            spans: Vec::new(),
            published_spans: 0,
            glyph_wait_ms: 0,
            reveal: None,
            auto_click: false,
            auto_page: false,
            auto_return: false,
            clear_next: false,
            content: String::new(),
            source_text: String::new(),
        }
    }
}

fn rendered_glyphs(text: &str) -> usize {
    text.chars().filter(|c| !c.is_control()).count()
}

fn glyph_prefix(text: &str, left: &mut usize) -> usize {
    for (i, c) in text.char_indices() {
        if !c.is_control() {
            if *left == 0 {
                return i;
            }
            *left -= 1;
        }
    }
    text.len()
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum TaskId {
    Number(i32),
    Name(String),
}

/// Native position data is intentionally opaque to script text operations.
/// `SAVE[DNO SET=$pos]` stores it as a CrySirror-owned record (the
/// original stores its own interpreter pointers, which have no portable
/// meaning); `LOAD` restores it for `TASK[SCRIPTPOS]`.
#[derive(Clone, Deserialize, Serialize)]
struct ScriptPosition {
    pc: usize,
    repeats: Vec<Repeat>,
    calls: Vec<CallFrame>,
}
enum ScriptString {
    Text(String),
    Array(StringArray, Vec<usize>),
    Position(ScriptPosition),
}

/// A declared string array. Elements keep the declaration value until
/// written; only written elements are stored (commercial 0.555 builds
/// declare 21 × 11 × 15 × 250 tables of mostly empty strings).
#[derive(Clone, Debug)]
struct StringArray {
    len: usize,
    default: String,
    written: BTreeMap<usize, String>,
    /// Bytes held by the declaration value and written elements.
    bytes: usize,
}
impl StringArray {
    fn get(&self, i: usize) -> Option<&String> {
        (i < self.len).then(|| self.written.get(&i).unwrap_or(&self.default))
    }
    /// Write element `i` (bounds are the caller's check).
    fn set(&mut self, i: usize, value: String) -> Result<()> {
        ensure!(i < self.len, "YST string array index out of bounds");
        let old = self.written.get(&i).map_or(0, String::len);
        let bytes = self.bytes - old + value.len();
        ensure!(bytes <= 1 << 24 && (old > 0 || self.written.len() < ARRAY_ELEMENTS), "YST string array budget");
        if value == self.default {
            self.written.remove(&i);
            self.bytes -= old;
        } else {
            self.bytes = bytes;
            self.written.insert(i, value);
        }
        Ok(())
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct CallFrame {
    return_pc: usize,
    params: Params,
}

/// GOSUB parameters or RETURN results: 16 slots each of integers,
/// floats and strings, and whether any of the three was given per slot
/// (`@_PFLG`/`@_RFLG`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Params {
    ints: [i64; 16],
    floats: [f64; 16],
    strings: [String; 16],
    given: [bool; 16],
}
impl Params {
    /// Read `PINT…`/`PFLT…`/`PSTR…` (or `R…`) attributes; `prefix` is `P` or `R`.
    fn read(rt: &Runtime, a: &syn::Args, prefix: char, skip: &[&str]) -> Result<Self> {
        let mut out = Self::default();
        for (key, arg) in a.iter().filter(|(k, _)| !skip.contains(&k.as_str())) {
            let body = key.strip_prefix(prefix).with_context(|| format!("unsupported YST call argument {key}"))?;
            let (kind, suffix) = body.split_at_checked(3).with_context(|| format!("unsupported YST call argument {key}"))?;
            let slot = if suffix.is_empty() { 1 } else { suffix.parse::<usize>()? };
            ensure!((1..=16).contains(&slot), "YST call slot {key}");
            let i = slot - 1;
            match kind {
                "INT" => out.ints[i] = rt.value(arg)?.int(),
                "FLT" => out.floats[i] = rt.value(arg)?.f64(),
                "STR" => out.strings[i] = rt.string_expr(arg)?,
                _ => bail!("unsupported YST call argument {key}"),
            }
            out.given[i] = true;
        }
        Ok(out)
    }
}

/// Elements keep the declaration value until written; only written
/// elements are stored.
struct NumericArray {
    len: usize,
    default: syn::Value,
    written: BTreeMap<usize, syn::Value>,
    float: bool,
    /// Declared extents; element selectors are flattened row-major.
    dims: Vec<usize>,
}
impl NumericArray {
    fn get(&self, i: usize) -> Option<syn::Value> {
        (i < self.len).then(|| *self.written.get(&i).unwrap_or(&self.default))
    }
    /// Write element `i` (bounds are the caller's check).
    fn set(&mut self, i: usize, value: syn::Value) -> Result<()> {
        ensure!(i < self.len, "YST array index out of bounds");
        let value = value.as_type(self.float);
        if value == self.default {
            self.written.remove(&i);
        } else {
            ensure!(self.written.len() < ARRAY_ELEMENTS * 4 || self.written.contains_key(&i), "YST array element budget");
            self.written.insert(i, value);
        }
        Ok(())
    }
}

/// Elements across all declared numeric or string arrays of one scope.
const ARRAY_ELEMENTS: usize = 1 << 20;
/// String variables of one scope (commercial 0.555 builds declare ~1,300
/// globals).
const STRING_VARIABLES: usize = 16_384;
/// Extent of one declared array (elements are stored sparsely).
const STRING_ARRAY_EXTENT: usize = 1 << 26;

fn flat_index(dims: &[usize], selector: &[usize]) -> Option<usize> {
    if selector.len() != dims.len() {
        return None;
    }
    selector
        .iter()
        .zip(dims)
        .try_fold(0usize, |at, (&i, &n)| (i < n).then(|| at * n + i))
}

#[derive(Default)]
struct Fiber {
    pc: usize,
    nums: BTreeMap<String, syn::Value>,
    arrays: BTreeMap<String, NumericArray>,
    strings: BTreeMap<String, ScriptString>,
    /// Results of the last RETURN.
    returned: Params,
    repeats: Vec<Repeat>,
    calls: Vec<CallFrame>,
    last: String,
    text_tail: Option<String>,
    line: usize,
    wait_us: Option<u64>,
    wait_cursor_us: Option<u64>,
    click: bool,
    done: bool,
    priority: i32,
    /// `TASK[E=0]` parks the task.
    disabled: bool,
    /// `TASK[TINT…]` parameters (`@_TINT(n)`).
    tints: [i64; 16],
    /// `TASK[TFLT…]` / `TASK[TSTR…]` parameters (`@_TFLT(n)`, `$_TSTR(n)`).
    tflts: [f64; 16],
    tstrs: [String; 16],
    /// `TASK[A]` flag (kept for TASKINFO).
    task_a: i64,
    /// `TASK[RESTART]`: end this slice without waiting for a frame.
    yield_now: bool,
    /// Waiting at RETURNCODE until the engine text output finishes.
    text_wait: bool,
}

pub(crate) struct Runtime {
    /// Handles issued for `&@X` / `&$X(i)` reference operands.
    references: std::cell::RefCell<Vec<String>>,
    embedded: Option<Embedded>,
    id: ClientId,
    config: YstConfig,
    boot: Option<mpsc::Receiver<Result<Program>>>,
    program: Option<Program>,
    init: usize,
    globals: BTreeMap<String, syn::Value>,
    global_arrays: BTreeMap<String, NumericArray>,
    shared_strings: BTreeMap<String, ScriptString>,
    current: Fiber,
    current_id: Option<TaskId>,
    suspended_system: Option<Fiber>,
    tasks: BTreeMap<TaskId, Fiber>,
    menus: Menus,
    menu_code: i32,
    dialog: Option<Dialog>,
    ids: BTreeMap<String, u32>,
    layers: BTreeMap<u32, Layer>,
    published: BTreeSet<u32>,
    dirty: BTreeSet<u32>,
    text: Text,
    fps: u32,
    input: u64,
    mouse_enabled: bool,
    keyboard_enabled: bool,
    controller_enabled: bool,
    controls: Controls,
    controls_next: bool,
    seed: Option<Box<dyn SessionSeedQuery>>,
    random: Option<u64>,
    civil_request: Option<Box<dyn CivilTimeQuery>>,
    /// Compiled programs read local time synchronously: the latest host
    /// sample with the runtime clock at sampling, the boot sample, and
    /// the refresh query in flight.
    civil_clock: Option<(CivilTime, u64)>,
    civil_boot: Option<CivilTime>,
    civil_refresh: Option<Box<dyn CivilTimeQuery>>,
    civil_sample: Option<CivilTime>,
    pointer: Pointer,
    coverage: Coverage,
    /// ID layer tree of compiled (0.4xx+) projects.
    cg: Option<Box<cg::CgTree>>,
    cg_jobs: Vec<cg_act::CgJob>,
    cg_graphs: u64,
    saves: Option<Box<saves::SaveBook>>,
    windows: [window::WindowState; 4],
    font: font::FontState,
    /// FONT buffers selected by BNO (buffer 0 is `font`).
    font_banks: BTreeMap<i64, font::FontState>,
    text_output: font::TextOutput,
    /// Lines read by the last `TEXT[FILE]` (0.5xx `PRODUCT[COM=23]`).
    text_file_lines: i64,
    sounds: BTreeMap<String, sound::SoundLayer>,
    sounds_created: u32,
    /// `$_DROPFILE` table filled by `PRODUCT[COM=21/24]`.
    drop_files: Vec<String>,
    /// Package entry names in table order, by package path.
    package_index: BTreeMap<String, std::sync::Arc<Vec<String>>>,
    product_flags: product::ProductFlags,
    movie: movie::Movie,
    desktop: Option<misc::PendingDesktop>,
    /// 0.220 PRODUCT property dialog, COM=50 capture and pad selection.
    options: Option<options::OptionDialog>,
    com50: Option<options::PendingBitmap>,
    pad_select: i64,
    tray: misc::Tray,
    emote_settings: BTreeMap<String, f64>,
    /// E-mote players of `.psb` layers, by layer path.
    emotes: BTreeMap<String, emote_layers::EmoteLayer>,
    emote_load: Option<emote_layers::EmoteLoad>,
    emote_textures: u32,
    /// `.ymv` frame movies by layer path.
    ymvs: BTreeMap<String, std::sync::Arc<crysirror_image::ymv::Ymv>>,
    movie2: Option<movie::Movie2>,
    /// MSVC-style random state for CGACT DIFFUSION seeds.
    cg_rng: u32,
    clocks: product::Clocks,
    bitmap: Option<(u32, Layer, ImageJob)>,
    owned_bitmaps: BTreeSet<String>,
    save_write: Option<Box<dyn StorageWrite>>,
    /// Compiled-program file writes in flight: the engine's SAVE is
    /// synchronous, so later reads of a pending path see its bytes and
    /// the scheduler is not held while the host commits them.
    save_queue: Vec<(VfsPath, std::sync::Arc<[u8]>, Box<dyn StorageWrite>)>,
    /// Task whose pixel query is pending (its LET is written on resume).
    coverage_task: Option<TaskId>,
    pointer_sampled: Option<u64>,
    /// The fiber that just ran stopped at the statement cap, not at a wait.
    cap_hit: bool,
    #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
    flash: Option<FlashMovie>,
    host_os: Option<String>,
    monitor_window: bool,
    monitor_immediate_close: bool,
    halt: bool,
    start_ms: Option<u64>,
    now: u64,
}

#[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
const FLASH_LAYER: u32 = 0xf1a5_0000;

#[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
struct FlashMovie {
    player: crysirror_flash::InlineSwf,
    rect: [i32; 4],
    last_tick: Option<u64>,
    shown: bool,
    end_frame: i64,
}

struct Embedded {
    asset_root: String,
    locals: BTreeMap<u16, i32>,
    returned: Option<String>,
}

impl Runtime {
    #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
    fn flash_command(&mut self, name: &str, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        ensure!(
            self.current_id.is_none(),
            "YST FLASH commands require SYSTEM"
        );
        let a = syn::args(raw)?;
        match name {
            "FLASH" => {
                only(&a, &["FILE", "X", "Y", "SX", "SY", "PLAY", "ENDFRAME"])?;
                // 0.555 keeps ENDFRAME for FLASHINFO only; playback ignores it.
                let end_frame = a.get("ENDFRAME").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0);
                let asset = self.string_expr(a.get("FILE").context("YST FLASH needs FILE")?)?;
                source::relative(&asset)?;
                ensure!(
                    asset.to_ascii_lowercase().ends_with(".swf"),
                    "YST FLASH needs a loose SWF"
                );
                let x = a
                    .get("X")
                    .map(|v| self.integer(v, -8192, 8192))
                    .transpose()?
                    .unwrap_or(0);
                let y = a
                    .get("Y")
                    .map(|v| self.integer(v, -8192, 8192))
                    .transpose()?
                    .unwrap_or(0);
                let w = a
                    .get("SX")
                    .map(|v| self.integer(v, 1, 8192))
                    .transpose()?
                    .unwrap_or(self.config.canvas[0] as i32);
                let h = a
                    .get("SY")
                    .map(|v| self.integer(v, 1, 8192))
                    .transpose()?
                    .unwrap_or(self.config.canvas[1] as i32);
                let autoplay = a
                    .get("PLAY")
                    .map(|v| self.integer(v, 0, 1))
                    .transpose()?
                    .unwrap_or(0)
                    == 1;
                self.end_flash(host)?;
                let path = VfsPath::new(Mount::Asset, &asset)?;
                let storage = host.storage(self.id)?;
                ensure!(
                    storage.metadata(Mount::Asset, &asset)?.is_some(),
                    "missing YST SWF: {asset}"
                );
                let player =
                    crysirror_flash::InlineSwf::start(storage, path, autoplay)?;
                self.flash = Some(FlashMovie {
                    player,
                    rect: [x, y, w, h],
                    last_tick: None,
                    shown: false,
                    end_frame,
                });
                Ok(())
            }
            "FLASHEND" => {
                only(&a, &[])?;
                self.end_flash(host)
            }
            "FLASHINFO" => {
                let keys = ["PLAY", "FRAME", "TOTALFRAME", "X", "Y", "SX", "SY", "ENDFRAME"];
                only(
                    &a,
                    &["PLAY", "FRAME", "TOTALFRAME", "X", "Y", "SX", "SY", "ENDFRAME", "LET"],
                )?;
                let mut fields = keys.into_iter().filter(|key| a.contains_key(*key));
                let field = fields.next().context("missing YST FLASHINFO field")?;
                ensure!(fields.next().is_none(), "multiple YST FLASHINFO fields");
                self.arg(&a, field, 1, 1)?;
                if field == "ENDFRAME" && self.flash.is_none() {
                    return self.write_value(a.get("LET").context("missing YST FLASHINFO LET")?, 0.);
                }
                let film = self.flash.as_ref().context("YST FLASHINFO without movie")?;
                let value = match field {
                    "PLAY" => i32::from(film.player.position.playing),
                    "FRAME" => i32::from(film.player.position.frame),
                    "TOTALFRAME" => {
                        i32::from(film.player.total_frames().context("pending SWF timeline")?)
                    }
                    "X" => film.rect[0],
                    "Y" => film.rect[1],
                    "SX" => film.rect[2],
                    "SY" => film.rect[3],
                    "ENDFRAME" => film.end_frame as i32,
                    _ => unreachable!(),
                };
                self.write_value(
                    a.get("LET").context("missing YST FLASHINFO LET")?,
                    f64::from(value),
                )
            }
            _ => unreachable!(),
        }
    }
    #[cfg(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32"))]
    fn flash_command(&mut self, _: &str, _: &str, _: &mut dyn HostServices) -> Result<()> {
        bail!("YST embedded Flash is not supported on this target")
    }
    #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
    fn end_flash(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.flash.take().is_some_and(|film| film.shown) {
            self.layers.remove(&FLASH_LAYER);
            self.dirty.insert(FLASH_LAYER);
            host.release_surface(self.id, FLASH_LAYER)?;
        }
        Ok(())
    }
    fn flash_pending(&self) -> bool {
        #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
        return self.flash.as_ref().is_some_and(|film| !film.shown);
        #[cfg(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32"))]
        false
    }
    fn flash_tick(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
        {
            let Some(film) = self.flash.as_mut() else {
                return Ok(false);
            };
            let frame = film.player.poll()?;
            let now = self.now;
            let delta = film.last_tick.map_or(17, |last| now.saturating_sub(last));
            let playing = film.player.position.playing;
            if (!film.shown && frame.is_none() || playing)
                && delta > 0
                && film.player.tick(delta)?
            {
                film.last_tick = Some(now);
            }
            if let Some(frame) = frame {
                let path = host.present_surface(
                    self.id,
                    FLASH_LAYER,
                    frame.size[0],
                    frame.size[1],
                    &frame.rgba,
                )?;
                if self.config.sound && !frame.pcm.is_empty() {
                    host.submit_pcm(
                        self.id,
                        crysirror_flash::InlineSwf::SAMPLE_RATE,
                        &frame.pcm,
                    )?;
                }
                if !film.shown {
                    film.shown = true;
                    let mut layer = Layer::new(i32::MAX);
                    layer.rect = film.rect;
                    layer.asset = Some(path.relative().to_owned());
                    self.insert(FLASH_LAYER, layer)?;
                }
            }
            return Ok(playing);
        }
        #[cfg(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32"))]
        {
            let _ = host;
            Ok(false)
        }
    }
    fn new(id: ClientId, config: YstConfig) -> Self {
        Self {
            references: Default::default(),
            id,
            config,
            embedded: None,
            boot: None,
            program: None,
            init: 0,
            globals: BTreeMap::new(),
            global_arrays: BTreeMap::new(),
            shared_strings: BTreeMap::new(),
            current: Fiber {
                priority: 100,
                ..Default::default()
            },
            current_id: None,
            suspended_system: None,
            tasks: BTreeMap::new(),
            menus: Menus::default(),
            menu_code: 0,
            dialog: None,
            ids: BTreeMap::new(),
            layers: BTreeMap::new(),
            published: BTreeSet::new(),
            dirty: BTreeSet::new(),
            text: Text::default(),
            fps: 60,
            input: ADVANCE,
            mouse_enabled: true,
            keyboard_enabled: true,
            controller_enabled: true,
            controls: Controls::default(),
            controls_next: true,
            seed: None,
            random: None,
            civil_request: None,
            civil_clock: None,
            civil_boot: None,
            civil_refresh: None,
            civil_sample: None,
            pointer: Pointer::default(),
            coverage: Coverage::default(),
            cg: None,
            cg_jobs: Vec::new(),
            cg_graphs: 0,
            saves: None,
            windows: Default::default(),
            font: Default::default(),
            font_banks: BTreeMap::new(),
            text_output: Default::default(),
            text_file_lines: 0,
            sounds: BTreeMap::new(),
            sounds_created: 0,
            drop_files: Vec::new(),
            package_index: BTreeMap::new(),
            product_flags: Default::default(),
            movie: Default::default(),
            desktop: None,
            options: None,
            com50: None,
            pad_select: 0,
            tray: Default::default(),
            emote_settings: BTreeMap::new(),
            emotes: BTreeMap::new(),
            emote_load: None,
            emote_textures: 0,
            ymvs: BTreeMap::new(),
            movie2: None,
            cg_rng: 1,
            clocks: Default::default(),
            bitmap: None,
            owned_bitmaps: BTreeSet::new(),
            save_write: None,
            save_queue: Vec::new(),
            coverage_task: None,
            pointer_sampled: None,
            cap_hit: false,
            #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
            flash: None,
            host_os: None,
            monitor_window: false,
            monitor_immediate_close: false,
            halt: false,
            start_ms: None,
            now: 0,
        }
    }
    pub(crate) fn for_eris(
        host: &mut dyn HostServices,
        client: ClientId,
        root: &str,
        entry: &str,
        locals: BTreeMap<u16, i32>,
    ) -> Result<Self> {
        let storage = host.storage(client)?;
        let dir = format!("{root}/script/UserScript");
        let mut program = Program::default();
        let mut remaining = 256 * 1024;
        for name in storage.list(Mount::Asset, &dir)? {
            if !name.to_ascii_lowercase().ends_with(".yst") {
                continue;
            }
            let path = format!("{dir}/{name}");
            let input = storage.open_asset(&VfsPath::new(Mount::Asset, &path)?)?;
            let len = usize::try_from(input.len()?)?;
            ensure!(len > 0 && len <= remaining, "embedded YST source budget");
            remaining -= len;
            let mut data = vec![0; len];
            let mut pos = 0;
            while pos < len {
                let n = input.read_at(pos as u64, &mut data[pos..])?;
                ensure!(n > 0 && n <= len - pos, "short embedded YST read");
                pos += n;
            }
            program.add(&path, &source::decode(&data)?)?;
            program.code.push(Line {
                path,
                number: 0,
                op: Op::SourceEnd,
            });
        }
        let entry = source::normalize(entry);
        program.link(&entry)?;
        let mut vm = Self::new(
            client,
            YstConfig {
                scripts: vec![],
                canvas: crate::CANVAS,
                sound: true,
                compiled: None,
            },
        );
        vm.current.pc = program.labels[&entry];
        vm.program = Some(program);
        vm.embedded = Some(Embedded {
            asset_root: root.into(),
            locals,
            returned: None,
        });
        Ok(vm)
    }

    pub(crate) fn step_eris(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<(VmYield, Option<(String, BTreeMap<u16, i32>)>)> {
        let y = self.run(host, input, budget)?;
        let scope = self.embedded.as_mut().context("YST is not embedded")?;
        if let Some(label) = scope.returned.take() {
            // A normal return must not leave any owned drawing resources behind.
            ensure!(
                self.published.is_empty() && self.layers.is_empty(),
                "YST return with live layers"
            );
            return Ok((y, Some((label, std::mem::take(&mut scope.locals)))));
        }
        ensure!(!self.halt, "embedded YST halted without ERIS.ON");
        Ok((y, None))
    }

    /// Declare the compiled system-variable slots with their initial values.
    fn install_system(&mut self, system: &[super::ybn::SystemVar]) -> Result<()> {
        self.pointer.negative_idle = true;
        for v in system {
            let name = v.name.trim_start_matches(['@', '$']).to_ascii_uppercase();
            if v.kind == 3 {
                let value = v.initial.as_deref().map(|e| self.string_expr(e)).transpose()?.unwrap_or_default();
                let slot = if v.dims.is_empty() {
                    ScriptString::Text(value)
                } else {
                    let len = v.dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).unwrap_or(0);
                    ensure!(len > 0 && len <= STRING_ARRAY_EXTENT, "YSVR system string array extent");
                    let bytes = value.len();
                    ScriptString::Array(StringArray { len, default: value, written: BTreeMap::new(), bytes }, v.dims.clone())
                };
                self.shared_strings.insert(name, slot);
            } else {
                let float = v.kind == 2;
                let value = v.initial.as_deref().map(|e| self.value(e)).transpose()?.unwrap_or(syn::Value::Int(0)).as_type(float);
                if v.dims.is_empty() {
                    self.globals.insert(name, value);
                } else {
                    let len = v.dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).unwrap_or(0);
                    ensure!(len > 0 && len <= STRING_ARRAY_EXTENT, "YSVR system array extent");
                    self.global_arrays.insert(name, NumericArray { len, default: value, written: BTreeMap::new(), float, dims: v.dims.clone() });
                }
            }
        }
        Ok(())
    }

    fn boot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(receiver) = &self.boot {
            match receiver.try_recv() {
                Ok(found) => {
                    let p = found?;
                    self.current.pc = p.entry;
                    self.install_system(&p.system)?;
                    self.program = Some(p);
                    self.boot = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => bail!("YST source worker stopped"),
            }
        } else {
            self.host_os = host.host_information().ok().map(|info| info.os_name);
            let storage = host.storage(self.id)?;
            let cfg = self.config.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("crysirror-yst-source".into())
                .spawn(move || {
                    let _ = tx.send(Program::load(storage.as_ref(), &cfg));
                })?;
            self.boot = Some(rx);
        }
        Ok(())
    }
    fn expr(&self, raw: &str) -> Result<(f64, bool)> {
        self.value(raw).map(|v| (v.f64(), v.is_float()))
    }
    /// Exact evaluation: integers keep all 64 bits.
    fn value(&self, raw: &str) -> Result<syn::Value> {
        match syn::eval(raw, self)? {
            syn::Term::Num(v) => Ok(v),
            // Compiled code converts a string operand as `@(…)` does
            // (`@A(i) = ""` clears an element).
            syn::Term::Str(s) if self.id_layers() => Ok(syn::text_number(&s)),
            syn::Term::Str(_) => bail!("string value where YST expects a number: {raw}"),
        }
    }
    /// Compiled 0.4xx+ projects address CG layers by ID path.
    /// YSTB release of the compiled project (0 for loose sources).
    fn release(&self) -> u32 {
        self.program.as_ref().map_or(0, |p| p.release)
    }
    fn id_layers(&self) -> bool {
        self.program.as_ref().is_some_and(|p| p.compiled)
    }
    fn number_var(&self, name: &str, index: &[i64]) -> Result<syn::Value> {
        {
            // These describe CrySirror's virtual canvas, per-project sound
            // admission and writable save capability, not Windows APIs.
            let digital = |value: Option<i32>| {
                value
                    .map(|v| (f64::from(v), false))
                    .with_context(|| format!("unsupported YST input variable @{name}"))
            };
            match (name, index) {
                (name, []) if name.starts_with("_KEY_") => digital(self.controls.key(name)),
                ("_PAD_UP", [n]) => digital(self.controls.pad(*n, 17)),
                ("_PAD_DOWN", [n]) => digital(self.controls.pad(*n, 18)),
                ("_PAD_LEFT", [n]) => digital(self.controls.pad(*n, 19)),
                ("_PAD_RIGHT", [n]) => digital(self.controls.pad(*n, 20)),
                ("_PAD_BUTTON", [n, m]) if (0..17).contains(m) => {
                    digital(self.controls.pad(*n, *m as usize))
                }
                (name, _) if name.starts_with("_PAD_") => {
                    bail!("unsupported YST pad selector @{name}")
                }
                ("_TINT", [index @ 1..=16]) => Ok((self.current.tints[*index as usize - 1] as f64, false)),
                ("_TFLT", [index @ 1..=16]) => Ok((self.current.tflts[*index as usize - 1], true)),
                ("_PINT" | "_PFLT" | "_PFLG", [index @ 1..=16]) => {
                    let p = self.call_params()?;
                    let i = *index as usize - 1;
                    Ok(match name {
                        "_PINT" => (p.ints[i] as f64, false),
                        "_PFLT" => (p.floats[i], true),
                        _ => (f64::from(u8::from(p.given[i])), false),
                    })
                }
                ("_RINT" | "_RFLT" | "_RFLG", [index @ 1..=16]) => {
                    let p = &self.current.returned;
                    let i = *index as usize - 1;
                    Ok(match name {
                        "_RINT" => (p.ints[i] as f64, false),
                        "_RFLT" => (p.floats[i], true),
                        _ => (f64::from(u8::from(p.given[i])), false),
                    })
                }
                ("_SYSTEM_VERSION", []) if matches!(self.release(), 220 | 225) => Ok((self.release() as f64, false)),
                ("_RET", []) if matches!(self.release(), 220 | 225) => Ok((999., false)),
                ("_SCREEN_SIZE_X", []) if matches!(self.release(), 220 | 225) => Ok((f64::from(self.config.canvas[0]), false)),
                ("_SCREEN_SIZE_Y", []) if matches!(self.release(), 220 | 225) => Ok((f64::from(self.config.canvas[1]), false)),
                ("_SCREEN_COLOR", []) => Ok((32., false)),
                ("_OS_SOUND", []) => Ok((f64::from(u8::from(self.config.sound)), false)),
                ("_OS_VERSION", []) => {
                    let os = self.host_os.as_deref().context("YST host OS unavailable")?;
                    ensure!(os != "windows", "YST Windows OS version not attested");
                    // None of the pre-Vista Windows variants queried by this
                    // legacy script applies to an identified non-Windows host.
                    // Official @_OS_VERSION uses 255 for other systems.
                    Ok((255., false))
                }

                ("_INP", [code]) => digital(self.controls.code(*code)),
                // CrySirror runs projects in release mode.
                ("_DEBUGMODE", []) => Ok((0., false)),
                // Saves always live in the client save folder ($_SAVE_PATH).
                ("_SAVE_PATH_TYPE", []) => Ok((0., false)),
                ("_MEDIA_READONLY", []) => Ok((0., false)),
                ("_MOUSE_X", []) => Ok((f64::from(self.pointer.point[0]), false)),
                ("_MOUSE_Y", []) => Ok((f64::from(self.pointer.point[1]), false)),
                ("_MOUSE_L", []) => {
                    if self.pointer.left != 0 && std::env::var_os("CRYSIRROR_YURIS_TRACE_POS").is_some() {
                        eprintln!("yuris mouse_l {} task {:?} at {}:{} pt {:?}", self.pointer.left, self.current_id, self.current.last, self.current.line, self.pointer.point);
                    }
                    Ok((f64::from(self.pointer.left), false))
                }
                ("_MOUSE_R", []) => Ok((f64::from(self.pointer.right), false)),
                ("_MOUSELAST", []) => Ok((f64::from(self.pointer.last_button), false)),
                ("_KEYLAST", []) => Ok((f64::from(self.controls.last_key()), false)),

                ("_MENUCODE", []) => Ok((f64::from(self.menu_code), false)),
                ("_TEXT_NUM", []) if self.id_layers() => Ok((self.program.as_ref().map_or(0, |p| p.text_lines) as f64, false)),
                ("_PAI", []) => Ok((std::f64::consts::PI, true)),
                ("_LC", []) if matches!(self.release(), 220 | 225) && self.current.repeats.is_empty() => Ok((0., false)),
                ("_LC", []) => Ok((
                    f64::from(
                        self.current
                            .repeats
                            .last()
                            .context("YST @_LC outside loop")?
                            .counter,
                    ),
                    false,
                )),
                ("_TIME", [which @ (0 | 1), index]) if self.civil_clock.is_some() => {
                    let t = if *which == 0 {
                        let (t, at) = self.civil_clock.unwrap();
                        let ms = t.unix_ms + self.now.saturating_sub(at) as i64;
                        CivilTime::from_unix_ms(self.id, ms, t.utc_offset_seconds).context("YU-RIS local time")?
                    } else {
                        self.civil_boot.unwrap()
                    };
                    Ok((
                        match index {
                            0 => f64::from(t.year),
                            1 => f64::from(t.month),
                            2 => f64::from(t.day),
                            3 => f64::from(t.weekday().unwrap_or(0)),
                            4 => f64::from(t.hour),
                            5 => f64::from(t.minute),
                            6 => f64::from(t.second),
                            7 => f64::from(t.millisecond),
                            _ => 0.,
                        },
                        false,
                    ))
                }
                ("_TIME", [0, index]) => {
                    let t = self
                        .civil_sample
                        .context("YST host time sample unavailable")?;
                    Ok((f64::from(Self::civil_field(t, *index)?), false))
                }
                ("_OS_TIME", [0]) => Ok((self.now.saturating_sub(self.start_ms.unwrap_or(self.now)) as f64, false)),
                ("_OS_TIME", [clock @ 1..=4]) => {
                    let elapsed = self.now.saturating_sub(self.start_ms.unwrap_or(self.now));
                    Ok((self.clocks.read(*clock as usize - 1, elapsed) as f64, false))
                }
                ("_INT" | "_FLT", [handle, i]) if self.id_layers() => {
                    let (sigil, array, at) = self.dereference(*handle)?;
                    ensure!(sigil == '@', "YU-RIS @{name} through a string handle");
                    let at = at + usize::try_from(*i).context("YU-RIS indirect element")?;
                    let v = match self.numeric_array(&array) {
                        Some(a) => a.get(at).unwrap_or(syn::Value::Int(0)),
                        None if at == 0 => self.number_var(&array, &[])?,
                        None => syn::Value::Int(0),
                    };
                    Ok((v.f64(), matches!(v, syn::Value::Flt(_))))
                }
                ("_DROPFILE_NUM", []) => Ok((self.drop_files.len() as f64, false)),
                (_, []) => {
                    return self
                        .current
                        .nums
                        .get(name)
                        .or_else(|| self.globals.get(name))
                        .copied()
                        .with_context(|| format!("unbound YST variable @{name}"));
                }
                (_, selector) => {
                    let array = self
                        .current
                        .arrays
                        .get(name)
                        .or_else(|| self.global_arrays.get(name))
                        .with_context(|| format!("unbound YST array @{name}"))?;
                    let selector = selector
                        .iter()
                        .map(|&i| usize::try_from(i))
                        .collect::<Result<Vec<_>, _>>()?;
                    let value = flat_index(&array.dims, &selector)
                        .and_then(|i| array.get(i))
                        .with_context(|| {
                            format!("YST array index out of bounds: @{name}{selector:?}")
                        })?;
                    return Ok(value);
                }
            }
            .map(|(v, float)| syn::Value::from_pair(v, float))
        }
    }
    fn call_params(&self) -> Result<&Params> {
        if let Some(call) = self.current.calls.last() {
            return Ok(&call.params);
        }
        // 0.238 reads the parameter arrays at the task's current depth
        // (0x412e54 and the integer/float getters). A newly created task
        // has a zeroed depth-zero bank even before its first GOSUB.
        ensure!(self.release() == 238, "YST parameter outside GOSUB");
        static ROOT: std::sync::LazyLock<Params> = std::sync::LazyLock::new(Params::default);
        Ok(&ROOT)
    }
    fn string_var(&self, name: &str, index: &[i64]) -> Result<Vec<u8>> {
        let slot = |n: i64| -> Result<usize> {
            ensure!((1..=16).contains(&n), "YST parameter slot {n}");
            Ok(n as usize - 1)
        };
        Ok(match (name, index) {
            ("_CHR", [code]) => {
                ensure!((0..=255).contains(code), "YST $_CHR code {code}");
                vec![*code as u8]
            }
            ("_PSTR", [n]) => syn::cp932(
                &self.call_params()?.strings[slot(*n)?],
            ),
            ("_RSTR", [n]) => syn::cp932(&self.current.returned.strings[slot(*n)?]),
            ("_TEXT", []) if self.id_layers() => syn::cp932(&self.text_output.text),
            ("_TEXT_FLAG", []) if self.id_layers() => self.text_output.entries.iter().map(|e| e.code).collect(),
            ("_TEXT", []) => syn::cp932(&self.text.source_text),
            // `$_STR(handle, i)`: element i past a `&$X(…)` handle (0.555).
            ("_STR", [handle, i]) if self.id_layers() => {
                let i = usize::try_from(*i).context("YU-RIS $_STR element")?;
                syn::cp932(&self.handle_string(*handle, i)?.unwrap_or_default())
            }
            ("_TSTR", [n @ 1..=16]) => syn::cp932(&self.current.tstrs[*n as usize - 1]),
            ("_DROPFILE", [i]) => usize::try_from(*i).ok().and_then(|i| self.drop_files.get(i)).map(|s| syn::cp932(s)).unwrap_or_default(),
            // Capability paths stand in for the Windows folders: the game
            // root and its save folder (see FILEACT/FILEINFO/SAVE).
            ("_SYSTEM_PATH" | "_PROJECT_PATH", []) => Vec::new(),
            ("_SAVE_PATH", []) => b"save\\".to_vec(),
            ("_APPDATA_PATH" | "_PERSONAL_PATH", []) => b"save\\".to_vec(),
            (_, []) => match self.read_string(name)? {
                ScriptString::Text(text) => syn::cp932(text),
                ScriptString::Array(a, _) => syn::cp932(a.get(0).context("empty YST string array")?),
                ScriptString::Position(_) => bail!("YST script position is not displayable text"),
            },
            (_, selector) => {
                let ScriptString::Array(values, dims) = self.read_string(name)? else {
                    bail!("${name} is not a YST string array")
                };
                let selector = selector.iter().map(|&i| usize::try_from(i)).collect::<Result<Vec<_>, _>>()?;
                syn::cp932(flat_index(dims, &selector).and_then(|i| values.get(i)).with_context(|| format!("YST string array index out of bounds: ${name}{selector:?}"))?)
            }
        })
    }
    fn n(&self, raw: &str) -> Result<f64> {
        Ok(self.value(raw)?.f64())
    }
    fn integer(&self, raw: &str, min: i32, max: i32) -> Result<i32> {
        let x = if raw.trim_start().starts_with(['$', '"', '\'', '`']) {
            self.n(raw)? as i64
        } else {
            self.value(raw)?.int()
        };
        ensure!(
            (i64::from(min)..=i64::from(max)).contains(&x),
            "YST argument out of range: {raw}"
        );
        Ok(x as i32)
    }
    fn variable(raw: &str) -> Result<String> {
        let var = raw
            .trim()
            .strip_prefix('@')
            .context("expected YST numeric variable")?;
        ensure!(
            !var.is_empty()
                && var.len() <= 64
                && var.split('.').all(|part| {
                    !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                }),
            "unsupported YST numeric variable {raw}"
        );
        Ok(var.to_ascii_uppercase())
    }
    fn write(
        &mut self,
        variable: String,
        value: f64,
        hint: Option<bool>,
        global: bool,
    ) -> Result<()> {
        ensure!(value.is_finite(), "YST variable value range");
        self.write_num(variable, syn::Value::Flt(value), hint, global)
    }
    fn write_num(
        &mut self,
        variable: String,
        value: syn::Value,
        hint: Option<bool>,
        global: bool,
    ) -> Result<()> {
        // Compiled scripts write the live mouse counters (`@_MOUSE_L = 2`
        // marks a press consumed); the engine keeps counting from there.
        if self.id_layers() && hint.is_none() && matches!(variable.as_str(), "_MOUSE_L" | "_MOUSE_R") {
            let v = value.int().clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            if variable == "_MOUSE_L" { self.pointer.left = v } else { self.pointer.right = v }
            return Ok(());
        }
        if variable == "_MENUCODE" {
            ensure!(
                hint.is_none() && value.f64() == 0.,
                "YST may only clear the pending menu code"
            );
            self.menu_code = 0;
            return Ok(());
        }
        // System variables exist only as the compiled slots.
        ensure!(
            !variable.starts_with('_') || (hint.is_none() && self.globals.contains_key(&variable)),
            "YST assignment to system variable @{variable}"
        );
        let dest = if global
            || (hint.is_none()
                && !self.current.nums.contains_key(&variable)
                && self.globals.contains_key(&variable))
        {
            &mut self.globals
        } else {
            &mut self.current.nums
        };
        let float = hint
            .or_else(|| dest.get(&variable).map(|v| v.is_float()))
            .with_context(|| format!("YST assignment to undeclared variable @{variable} (task {:?})", self.current_id))?;
        ensure!(
            dest.len() < 65_536 || dest.contains_key(&variable),
            "YST variable budget"
        );
        dest.insert(variable, value.as_type(float));
        Ok(())
    }
    /// `left op= rhs` for the nine YU-RIS assignment operators.
    fn compound(&self, left: &str, op: &str, rhs: &str) -> Result<syn::Value> {
        let value = self.value(rhs)?;
        if op.is_empty() {
            return Ok(value);
        }
        self.value(left)?.binary(value, op)
    }
    fn assign_array(
        &mut self,
        left: &str,
        rhs: Option<&str>,
        op: &str,
        declare: Option<bool>,
        global: bool,
    ) -> Result<()> {
        let (name, index) = self.array_target(left)?;
        ensure!(
            op.is_empty() || declare.is_none(),
            "YST compound array declaration"
        );
        let value = match rhs {
            Some(rhs) => self.compound(left, op, rhs)?,
            None => syn::Value::Int(0),
        };
        ensure!(
            declare.is_some() || rhs.is_some(),
            "missing YST array assignment value"
        );
        self.write_array_num(name, index, value, declare, global)
    }
    /// Comma-separated element selectors or declared extents.
    fn selectors(&self, raw: &str) -> Result<Vec<usize>> {
        let mut out = Vec::new();
        let (mut depth, mut quote, mut start) = (0i32, syn::Quote::default(), 0);
        for (i, c) in raw.char_indices().chain([(raw.len(), ',')]) {
            if quote.step(c) {
                continue;
            }
            let quoted = quote.inside();
            match c {
                '(' if !quoted => depth += 1,
                ')' if !quoted => depth -= 1,
                ',' if !quoted && depth == 0 => {
                    ensure!(out.len() < 8, "YST array dimension budget");
                    out.push(self.integer(&raw[start..i], 0, ARRAY_ELEMENTS as i32)? as usize);
                    start = i + 1;
                }
                _ => {}
            }
        }
        Ok(out)
    }
    fn array_target(&self, raw: &str) -> Result<(String, Vec<usize>)> {
        let (name, selector) = raw
            .trim()
            .split_once('(')
            .context("missing YST array selector")?;
        let selector = selector
            .strip_suffix(')')
            .context("unclosed YST array selector")?;
        Ok((Self::variable(name)?, self.selectors(selector)?))
    }
    fn write_value(&mut self, raw: &str, value: f64) -> Result<()> {
        if raw.contains('(') {
            let (name, index) = self.array_target(raw)?;
            self.write_array(name, index, value, None, false)
        } else {
            self.write(Self::variable(raw)?, value, None, false)
        }
    }
    fn write_array(
        &mut self,
        name: String,
        index: Vec<usize>,
        value: f64,
        declare: Option<bool>,
        global: bool,
    ) -> Result<()> {
        ensure!(value.is_finite(), "YST array value range");
        self.write_array_num(name, index, syn::Value::Flt(value), declare, global)
    }
    fn write_array_num(
        &mut self,
        name: String,
        index: Vec<usize>,
        value: syn::Value,
        declare: Option<bool>,
        global: bool,
    ) -> Result<()> {
        let dest = if global
            || (declare.is_none()
                && !self.current.arrays.contains_key(&name)
                && self.global_arrays.contains_key(&name))
        {
            &mut self.global_arrays
        } else {
            &mut self.current.arrays
        };
        if let Some(float) = declare {
            let len = index.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).unwrap_or(0);
            ensure!(
                len > 0 && len <= STRING_ARRAY_EXTENT && (dest.len() < STRING_VARIABLES || dest.contains_key(&name)),
                "YST array allocation budget"
            );
            dest.insert(
                name,
                NumericArray { len, default: value.as_type(float), written: BTreeMap::new(), float, dims: index },
            );
        } else {
            let array = dest
                .get_mut(&name)
                .with_context(|| format!("unbound YST array @{name}"))?;
            let i = flat_index(&array.dims, &index)
                .filter(|i| *i < array.len)
                .with_context(|| format!("YST array index out of bounds: @{name}{index:?}"))?;
            let value = value.as_type(array.float);
            if value == array.default {
                array.written.remove(&i);
            } else {
                ensure!(array.written.len() < ARRAY_ELEMENTS * 4 || array.written.contains_key(&i), "YST array element budget");
                array.written.insert(i, value);
            }
        }
        Ok(())
    }
    fn assign(&mut self, raw: &str, declare: Option<bool>, global: bool) -> Result<()> {
        let Some((left, rhs)) = raw.split_once('=') else {
            if raw.contains('(') {
                return self.assign_array(raw, None, "", declare, global);
            }
            return self.write(Self::variable(raw)?, 0., declare, global);
        };
        let trimmed = left.trim_end();
        let (left, math) = ["+", "-", "*", "/", "%", "&", "|", "^"]
            .into_iter()
            .find_map(|op| trimmed.strip_suffix(op).map(|l| (l, op)))
            .unwrap_or((left, ""));
        if self.embedded.is_some() && left.trim().starts_with("@L.I(") {
            ensure!(
                !global && declare.is_none() && math.is_empty(),
                "unsupported ERIS local write"
            );
            let key = source::legacy_local(left.trim())?;
            let value = self.integer(rhs, i32::MIN, i32::MAX)?;
            let locals = &mut self.embedded.as_mut().unwrap().locals;
            ensure!(
                locals.len() < 4096 || locals.contains_key(&key),
                "ERIS local bank budget"
            );
            locals.insert(key, value);
            return Ok(());
        }
        if declare.is_none()
            && let Some(name) = left.trim().strip_prefix('@').and_then(|l| l.strip_suffix("()"))
        {
            // `@A() = v` writes every element (compiled 0.5xx).
            ensure!(math.is_empty(), "YU-RIS whole-array compound assignment");
            let value = self.value(rhs)?;
            let array = self.numeric_array_mut(&name.to_ascii_uppercase()).with_context(|| format!("unbound YU-RIS array @{name}"))?;
            array.default = value.as_type(array.float);
            array.written.clear();
            return Ok(());
        }
        if left.contains('(') {
            return self.assign_array(left, Some(rhs), math, declare, global);
        }
        let name = if left.trim().eq_ignore_ascii_case("@_MENUCODE") {
            "_MENUCODE".into()
        } else {
            Self::variable(left)?
        };
        let next = if rhs.trim_start().starts_with(['$', '"', '\'', '`']) {
            syn::Value::Flt(self.n(rhs)?)
        } else {
            self.compound(left, math, rhs)?
        };
        self.write_num(name, next, declare, global)
    }
    fn string_name(raw: &str) -> Result<String> {
        let var = raw
            .trim()
            .strip_prefix('$')
            .context("expected YST string variable")?;
        ensure!(
            !var.is_empty()
                && var.len() <= 64
                && var.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "unsupported YST string variable {raw}"
        );
        Ok(var.to_ascii_uppercase())
    }
    fn read_string(&self, name: &str) -> Result<&ScriptString> {
        self.current
            .strings
            .get(name)
            .or_else(|| self.shared_strings.get(name))
            .with_context(|| format!("unbound YST string ${name}"))
    }
    fn string_expr(&self, raw: &str) -> Result<String> {
        let bytes = match syn::eval(raw, self)? {
            syn::Term::Str(b) => b,
            syn::Term::Num(v) => return Ok(syn::number_text(v)),
        };
        ensure!(bytes.len() <= 1 << 20, "YST string budget");
        Ok(source::decode_bytes(&bytes))
    }
    fn put_string(&mut self, raw: &str, text: String, declare: bool, global: bool) -> Result<()> {
        self.put_string_value(raw, ScriptString::Text(text), declare, global)
    }
    fn put_string_value(
        &mut self,
        raw: &str,
        value: ScriptString,
        declare: bool,
        global: bool,
    ) -> Result<()> {
        let name = Self::string_name(raw)?;
        ensure!(
            (!name.starts_with('_') || (!declare && self.shared_strings.contains_key(&name)))
                && !matches!(&value, ScriptString::Text(s) if s.len() > 8192),
            "YST string assignment budget"
        );
        let dest = if global
            || (!declare
                && !self.current.strings.contains_key(&name)
                && self.shared_strings.contains_key(&name))
        {
            &mut self.shared_strings
        } else {
            &mut self.current.strings
        };
        ensure!(
            dest.contains_key(&name) || (declare && dest.len() < STRING_VARIABLES),
            "unbound YST string ${name}"
        );
        dest.insert(name, value);
        Ok(())
    }
    fn string_array_target(&self, raw: &str) -> Result<(String, Vec<usize>)> {
        let (name, selector) = raw
            .trim()
            .split_once('(')
            .context("expected YST string array")?;
        let selector = selector
            .strip_suffix(')')
            .context("unclosed YST string array selector")?;
        Ok((Self::string_name(name)?, self.selectors(selector)?))
    }
    fn assign_string(&mut self, raw: &str, declare: bool, global: bool) -> Result<()> {
        let (name, rhs) = raw
            .split_once('=')
            .map_or((raw, None), |(name, rhs)| (name, Some(rhs)));
        let mut value = rhs
            .map(|rhs| self.string_expr(rhs))
            .transpose()?
            .unwrap_or_default();
        // `$S += expr` appends (compiled 0.5xx).
        let name = match name.trim_end().strip_suffix('+') {
            Some(target) if !declare => {
                let target = target.trim_end();
                value = self.string_expr(target)? + &value;
                target
            }
            _ => name,
        };
        ensure!(
            rhs.is_some() || declare,
            "missing YST string assignment value"
        );
        self.store_string(name, value, declare, global)
    }
    /// Store `value` in a string variable or array element (`$S`, `$S(i)`).
    fn store_string(&mut self, name: &str, value: String, declare: bool, global: bool) -> Result<()> {
        // The engine text buffer (`0x4468e0` copies into it; the counts
        // stay until TEXT[CLEAR]); here the assignment replaces it.
        if !declare && self.id_layers() {
            match name.trim().to_ascii_uppercase().as_str() {
                "$_TEXT" => {
                    self.text_output.text = value;
                    return Ok(());
                }
                "$_TEXT_FLAG" => {
                    let codes: Vec<u8> = value.bytes().collect();
                    self.text_output.entries.truncate(codes.len());
                    for (e, c) in self.text_output.entries.iter_mut().zip(&codes) {
                        e.code = *c;
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        if !declare
            && let Some(array) = name.trim().strip_prefix('$').and_then(|l| l.strip_suffix("()"))
        {
            // `$A() = s` writes every element (compiled 0.5xx).
            let (a, _) = self.string_array_mut(&array.to_ascii_uppercase()).with_context(|| format!("unbound YU-RIS string array ${array}"))?;
            ensure!(value.len() <= 1 << 16, "YST string array budget");
            a.bytes = value.len();
            a.default = value;
            a.written.clear();
            return Ok(());
        }
        if name.contains('(') {
            let (name, slot) = self.string_array_target(name)?;
            ensure!(!name.starts_with('_') || (!declare && self.shared_strings.contains_key(&name)), "reserved YST string array");
            let dest = if global
                || (!declare
                    && !self.current.strings.contains_key(&name)
                    && self.shared_strings.contains_key(&name))
            {
                &mut self.shared_strings
            } else {
                &mut self.current.strings
            };
            if declare {
                let allocated: usize = dest
                    .iter()
                    .filter_map(|(k, v)| match v {
                        ScriptString::Array(a, _) if k != &name => Some(a.written.len() + 1),
                        _ => None,
                    })
                    .sum();
                let len = slot.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).unwrap_or(0);
                ensure!(
                    len > 0
                        && len <= STRING_ARRAY_EXTENT
                        && allocated <= ARRAY_ELEMENTS
                        && (dest.len() < STRING_VARIABLES || dest.contains_key(&name))
                        && value.len() <= 1 << 16,
                    "YST declared string array budget (${name}{slot:?}, {allocated} already, {} arrays)", dest.len()
                );
                let bytes = value.len();
                dest.insert(name, ScriptString::Array(StringArray { len, default: value, written: BTreeMap::new(), bytes }, slot));
            } else {
                let Some(ScriptString::Array(a, dims)) = dest.get_mut(&name) else {
                    bail!("unbound YST string array ${name}")
                };
                let at = flat_index(dims, &slot).filter(|i| *i < a.len);
                let i = at.context("YST string array index out of bounds")?;
                let old = a.written.get(&i).map_or(0, String::len);
                let bytes = a.bytes - old + value.len();
                ensure!(bytes <= 1 << 24 && (old > 0 || a.written.len() < ARRAY_ELEMENTS), "YST string array budget");
                a.bytes = bytes;
                if value == a.default {
                    a.written.remove(&i);
                } else {
                    a.written.insert(i, value);
                }
            }
            return Ok(());
        }
        self.put_string(name, value, declare, global)
    }
    fn layer_id(&mut self, args: &syn::Args, index: &str, name: &str) -> Result<u32> {
        match (args.get(index), args.get(name)) {
            (Some(no), None) => Ok(self.integer(no, 1, 16_777_215)? as u32),
            (no, Some(id)) => {
                let mut id = syn::value(id).to_ascii_uppercase();
                ensure!(!id.chars().any(char::is_control), "invalid YST layer name");
                if let Some(no) = no {
                    id.push('\0');
                    id.push_str(&self.integer(no, 1, 16_777_215)?.to_string());
                }
                ensure!(!id.is_empty() && id.len() <= 128, "YST invalid named layer");
                if let Some(no) = self.ids.get(&id) {
                    return Ok(*no);
                }
                ensure!(self.ids.len() < 512, "YST named layer budget");
                let no = 16_777_216 + self.ids.len() as u32;
                self.ids.insert(id, no);
                Ok(no)
            }
            _ => bail!("YST expects exactly one {index} or {name}"),
        }
    }
    fn asset(&self, host: &mut dyn HostServices, name: &str) -> Result<(String, [i32; 2])> {
        source::relative(name)?;
        let storage = host.storage(self.id)?;
        for ext in ["", ".png", ".jpg", ".bmp", ".gif"] {
            let key = match &self.embedded {
                Some(scope) => format!("{}/{name}{ext}", scope.asset_root),
                None => format!("{name}{ext}"),
            };
            if storage.metadata(Mount::Asset, &key)?.is_some() {
                let size = host.image_size(self.id, &key)?;
                ensure!(
                    size.iter().all(|v| (1..=8192).contains(v)),
                    "YST image bounds"
                );
                return Ok((key, size.map(|v| v as i32)));
            }
        }
        bail!("missing YST image: {name}")
    }
    fn insert(&mut self, id: u32, l: Layer) -> Result<()> {
        ensure!(
            self.layers.len() < 512 || self.layers.contains_key(&id),
            "YST live layer budget"
        );
        self.layers.insert(id, l);
        self.dirty.insert(id);
        self.dirty.extend(
            self.layers
                .iter()
                .filter_map(|(other, layer)| (layer.transition.rule == Some(id)).then_some(*other)),
        );
        Ok(())
    }
    fn publish(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut ops = vec![];
        let spans = if let Some(reveal) = self.text.reveal {
            let mut remaining = reveal.before + reveal.visible;
            Some(
                self.text
                    .spans
                    .iter()
                    .filter_map(|span| {
                        let end = glyph_prefix(&span.content, &mut remaining);
                        (end > 0).then(|| {
                            let mut visible = span.clone();
                            visible.content.truncate(end);
                            visible
                        })
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        let spans = spans.as_deref().unwrap_or(&self.text.spans);
        if self.dirty.contains(&self.text.layer) {
            const SPAN_BASE: u32 = 32_000_000;
            let count = spans.len().saturating_sub(1);
            if count > 0 {
                let l = self
                    .layers
                    .get(&self.text.layer)
                    .context("YST styled text layer missing")?;
                let origin_x = l.rect[0] as f32;
                let origin_y = l.rect[1] as f32;
                let (mut x, mut y) = (origin_x, origin_y);
                let mut line_height = 0.0_f32;
                let font_service = host.text_measurement(self.id)?;
                for (index, span) in spans.iter().enumerate() {
                    if index > 0 {
                        let rect = [
                            x,
                            y,
                            (l.rect[2] as f32 - (x - origin_x)).max(1.),
                            (l.rect[3] as f32 - (y - origin_y)).max(1.),
                        ];
                        ops.push(json!({"op":"put","layer":{
                            "id":SPAN_BASE+index as u32,"rect":rect,"order":[l.order,index],
                            "opacity":u32::from(l.opacity)*255/256,"visible":l.shown,
                            "paint":{"kind":"text","text":span.content,
                                     "font":span.font,"size":span.size,"color":span.color}
                        }}));
                    }
                    if index < count {
                        let mut lines = span.content.split('\n').peekable();
                        while let Some(fragment) = lines.next() {
                            if fragment.is_empty() && lines.peek().is_none() {
                                break;
                            }
                            let metrics = font_service.measure_simple(
                                &span.font,
                                span.size as f32,
                                fragment,
                            )?;
                            line_height = line_height.max(metrics.line_height);
                            if lines.peek().is_some() {
                                x = origin_x;
                                y += line_height;
                                line_height = 0.;
                            } else {
                                x += metrics.advance;
                            }
                        }
                    }
                }
            }
            for index in count + 1..=self.text.published_spans {
                ops.push(json!({"op":"remove","id":SPAN_BASE+index as u32}));
            }
            self.text.published_spans = count;
        }
        for id in std::mem::take(&mut self.dirty) {
            let Some(l) = self.layers.get(&id) else {
                if self.published.remove(&id) {
                    ops.push(json!({"op":"remove","id":id}));
                }
                continue;
            };
            let paint = if let Some(span) = spans.first().filter(|_| id == self.text.layer) {
                json!({"kind":"text","text":span.content,"font":span.font,"size":span.size,"color":span.color})
            } else if let Some((text, font, size)) = &l.text {
                json!({"kind":"text","text":text,"font":font,"size":size,"color":[255,255,255,255]})
            } else if let Some(asset) = &l.asset {
                json!({"kind":"image","asset":asset})
            } else if let Some(color) = l.solid {
                json!({"kind":"solid","color":color})
            } else {
                if self.published.remove(&id) {
                    ops.push(json!({"op":"remove","id":id}));
                }
                continue;
            };
            let opacity = l.transition.render_opacity(l.opacity);
            // Modes without a hardware blend state use the software
            // compositor's byte tables at the 0..=256 layer opacity.
            let (blend, opacity) = match cg::software_table(l.mode).filter(|_| !matches!(l.mode, 1 | 2 | 3 | 5)) {
                Some(b) => {
                    let weight = l.transition.render_weight(l.opacity).min(256);
                    (json!({"stored_byte":{"mode":{"table":{"blend":b,"opacity":weight,"alpha_channel":true}}}}), if weight > 0 { 255 } else { 0 })
                }
                None => (json!(["normal", "add", "subtract", "multiply", "normal", "screen"][l.mode.clamp(0, 5) as usize]), opacity),
            };
            let mut layer = json!({"id":id,"rect":l.rect,"order":[l.order,0],"paint":paint,"blend":blend,"visible":l.shown,"opacity":opacity});
            if let Some(rule_id) = l.transition.rule.filter(|_| l.transition.precision != 0) {
                let rule = self
                    .layers
                    .get(&rule_id)
                    .context("YST missing transition rule layer")?;
                let asset = rule
                    .asset
                    .as_ref()
                    .context("YST transition rule is not a loose image")?;
                ensure!(
                    rule.rect
                        == [
                            0,
                            0,
                            self.config.canvas[0] as i32,
                            self.config.canvas[1] as i32
                        ]
                        && rule.rotate_deg == 0.
                        && host.image_size(self.id, asset)? == self.config.canvas,
                    "YST transition needs a canvas-sized untransformed source rule"
                );
                // Use the owner's layer mask, not a global previous-frame
                // transition. T is directly script-controlled every frame.
                layer["filter"] = json!({"mask":{
                    "asset":asset, "channel":"red", "coverage":{
                        "progress":f32::from(l.transition.phase)/256.,
                        "feather":1.-f32::from(l.transition.precision)/256.,
                        "canvas":self.config.canvas
                    }
                }});
            }
            if l.rotate_deg != 0. {
                layer["transform"] = json!({"pivot_x":l.rect[2] as f64/2.,"pivot_y":l.rect[3] as f64/2.,"rotate":l.rotate_deg.to_radians()});
                if l.clip_rotation {
                    layer["viewport_clip"] = json!(l.rect);
                }
            }
            ops.push(json!({"op":"put","layer":layer}));
            self.published.insert(id);
        }
        ops.extend(self.cg_publish(host)?);
        if !ops.is_empty() {
            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
            let expired = self
                .owned_bitmaps
                .iter()
                .filter(|path| {
                    !self
                        .layers
                        .values()
                        .any(|layer| layer.asset.as_ref() == Some(*path))
                        && !self.cg.as_deref().is_some_and(|t| t.uses_image(path))
                })
                .cloned()
                .collect::<Vec<_>>();
            for path in expired {
                host.release_image_resource(self.id, &path)?;
                self.owned_bitmaps.remove(&path);
            }
        }
        self.emote_present(host)?;
        self.movie2_poll(host)?;
        Ok(())
    }
    fn canvas_layer(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.layer_id(&a, "NO", "ID")?;
        let mut l = self
            .layers
            .get(&id)
            .cloned()
            .unwrap_or_else(|| Layer::new(id.min(i32::MAX as u32) as i32));
        if let Some(file) = a.get("FILE") {
            l.solid = None;
            let file = if file.trim_start().starts_with('$') {
                self.string_expr(file)?
            } else {
                syn::value(file).to_owned()
            };
            if file.is_empty() {
                l.asset = None;
            } else {
                let (path, size) = self.asset(host, &file)?;
                l.asset = Some(path);
                l.rect[2..].copy_from_slice(&size);
            }
            l.rotate_deg = 0.;
            l.clip_rotation = false;
            l.text = None;
        }
        for (k, v) in a {
            match k.as_str() {
                "NO" | "ID" | "FILE" => {}
                "X" => l.rect[0] = self.integer(&v, -8192, 8192)?,
                "Y" => l.rect[1] = self.integer(&v, -8192, 8192)?,
                "X+" | "X-" | "Y+" | "Y-" => {
                    let component = usize::from(k.starts_with('Y'));
                    let delta = self.integer(&v, -8192, 8192)?;
                    let sign = if k.ends_with('+') { 1 } else { -1 };
                    let next = l.rect[component] + sign * delta;
                    ensure!(
                        (-8192..=8192).contains(&next),
                        "YST relative layer position range"
                    );
                    l.rect[component] = next;
                }
                "T" => l.transition.phase = self.integer(&v, 0, 256)? as u16,
                "T+" | "T-" => {
                    let delta = self.integer(&v, -256, 256)?;
                    let sign = if k.ends_with('+') { 1 } else { -1 };
                    l.transition.phase =
                        (i32::from(l.transition.phase) + sign * delta).clamp(0, 256) as u16;
                }
                "TA" => l.transition.precision = self.integer(&v, 0, 256)? as u16,
                "TNO" => {
                    let rule = self.integer(&v, 0, 16_777_215)? as u32;
                    ensure!(rule != id, "YST layer cannot use its own rule");
                    l.transition.rule = (rule != 0).then_some(rule);
                }
                "MODE" => l.mode = i64::from(self.integer(&v, 0, 18)?),
                "SX" => l.rect[2] = self.integer(&v, 1, 8192)?,
                "SY" => l.rect[3] = self.integer(&v, 1, 8192)?,
                "Z" => {
                    l.order = self.integer(&v, -16_777_216, 16_777_216)?;
                    l.explicit_order = true;
                }
                "A" => l.opacity = self.integer(&v, 0, 256)? as u16,
                "A+" | "A-" => {
                    let delta = self.integer(&v, -256, 256)?;
                    let sign = if k.ends_with('+') { 1 } else { -1 };
                    l.opacity = (i32::from(l.opacity) + sign * delta).clamp(0, 256) as u16;
                }
                "E" => l.shown = self.integer(&v, 0, 1)? != 0,
                _ => bail!("unsupported YST CG option {k}"),
            }
        }
        self.insert(id, l)
    }
    fn canvas_info(
        &mut self,
        mut a: syn::Args,
        legacy: bool,
        host: &mut dyn HostServices,
    ) -> Result<()> {
        if legacy {
            // The 0.203 release notice documents only the old RGB=1/MODE=1
            // query as equivalent to the new CGINFO ONMOUSE color probe.
            only(&a, &["NO", "ID", "MODE", "RGB", "X", "Y", "LET"])?;
            ensure!(
                a.contains_key("MODE") && a.contains_key("RGB"),
                "missing YST CGCOLOR mode or RGB selector"
            );
            self.arg(&a, "MODE", 1, 1)?;
            self.arg(&a, "RGB", 1, 1)?;
            a.remove("MODE");
            a.remove("RGB");
            let x = a.remove("X").context("missing YST CGCOLOR X")?;
            let y = a.remove("Y").context("missing YST CGCOLOR Y")?;
            a.insert("ONMOUSE".to_owned(), "1".to_owned());
            a.insert("SET".to_owned(), x);
            a.insert("SET2".to_owned(), y);
        }
        only(
            &a,
            &[
                "NO", "ID", "SX", "SY", "EXIST", "ONMOUSE", "ONMOUSE2", "SET", "SET2", "LET",
            ],
        )?;
        let dest = a.get("LET").context("missing YST CGINFO destination")?;
        let id = self.layer_id(&a, "NO", "ID")?;
        if a.contains_key("EXIST") {
            only(&a, &["NO", "ID", "EXIST", "LET"])?;
            self.arg(&a, "EXIST", 1, 1)?;
            return self.write_value(dest, f64::from(u8::from(self.layers.contains_key(&id))));
        }
        let l = self.layers.get(&id).context("missing YST CGINFO layer")?;
        let mut modes = ["SX", "SY", "ONMOUSE", "ONMOUSE2"]
            .into_iter()
            .filter(|k| a.contains_key(*k));
        let mode = modes.next().context("missing YST CGINFO mode")?;
        ensure!(modes.next().is_none(), "multiple YST CGINFO modes");
        self.arg(&a, mode, 1, 1)?;
        if let "SX" | "SY" = mode {
            ensure!(
                !a.contains_key("SET") && !a.contains_key("SET2"),
                "unexpected YST coordinate"
            );
            let component = if mode == "SX" { 2 } else { 3 };
            return self.write_value(dest, f64::from(l.rect[component]));
        }
        let [x, y] = match (a.get("SET"), a.get("SET2")) {
            (Some(x), Some(y)) => [
                self.integer(x, -16_777_216, 16_777_216)?,
                self.integer(y, -16_777_216, 16_777_216)?,
            ],
            (None, None) => self.pointer.point,
            _ => bail!("incomplete YST CGINFO point"),
        };
        ensure!(l.rotate_deg == 0., "YST CGINFO coverage on rotated layers");
        let x = x.saturating_sub(l.rect[0]);
        let y = y.saturating_sub(l.rect[1]);
        let kind = if mode == "ONMOUSE" {
            HitValue::Color
        } else {
            HitValue::Alpha
        };
        if x < 0 || y < 0 || x >= l.rect[2] || y >= l.rect[3] {
            self.write_value(dest, -1.)?;
        } else if let Some([r, g, b, alpha]) = l.solid {
            let sample = if mode == "ONMOUSE2" {
                i32::from(alpha)
            } else if alpha == 0 {
                -1
            } else {
                i32::from_be_bytes([0, r, g, b])
            };
            self.write_value(dest, f64::from(sample))?;
        } else {
            let asset = l.asset.as_ref().context("YST CGINFO has no source image")?;
            let size = host.image_size(self.id, asset)?;
            ensure!(
                size == [l.rect[2] as u32, l.rect[3] as u32],
                "YST CGINFO coverage on resized layers"
            );
            if let Some((dest, result)) = self.coverage.query(
                host,
                self.id,
                asset,
                dest.to_owned(),
                [x as u32, y as u32],
                kind,
            )? {
                self.write_value(&dest, f64::from(result))?;
            }
        }
        Ok(())
    }
    fn canvas_edit(&mut self, raw: &str, host: &mut dyn HostServices, at: usize) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.layer_id(&a, "NO", "ID")?;
        let src = self
            .layers
            .get(&id)
            .cloned()
            .context("unbound YST CG source")?;
        let dst = if a.contains_key("NO2") || a.contains_key("ID2") {
            self.layer_id(&a, "NO2", "ID2")?
        } else {
            id
        };
        let mut l = if dst == id {
            src.clone()
        } else {
            self.layers
                .get(&dst)
                .cloned()
                .unwrap_or_else(|| Layer::new(dst as i32))
        };
        if a.contains_key("RECTPAINT") || a.contains_key("RECTPAINT3") {
            only(&a, &["NO", "ID", "RECTPAINT", "RECTPAINT3", "SET"])?;
            let clear = a.contains_key("RECTPAINT3");
            ensure!(
                src.asset.is_none() && (clear || src.text.is_none()),
                "YST paint requires a standalone color or text canvas"
            );
            if clear {
                ensure!(
                    !a.contains_key("RECTPAINT"),
                    "multiple YST painting operations"
                );
                self.arg(&a, "RECTPAINT3", 1, 1)?;
                self.arg(&a, "SET", 0, 0)?;
                // The script clears the canvas pixels before painting each
                // frame-counter label; remove the previous text backing too.
                l.text = None;
                l.solid = Some([0; 4]);
            } else {
                self.arg(&a, "RECTPAINT", 1, 1)?;
                let [_, r, g, b] = self.arg(&a, "SET", 0, 0xffffff)?.to_be_bytes();
                l.solid = Some([r, g, b, 255]);
            }
            return self.insert(dst, l);
        }
        if a.contains_key("SWAP") {
            only(&a, &["NO", "ID", "NO2", "ID2", "SWAP"])?;
            self.arg(&a, "SWAP", 1, 1)?;
            ensure!(
                dst != id && self.layers.contains_key(&dst),
                "YST SWAP requires two distinct existing layers"
            );
            let mut src = src;
            // A default numeric-ID draw order belongs to the target slot;
            // an authored Z attribute follows its layer data.
            if !src.explicit_order {
                src.order = dst as i32;
            }
            if !l.explicit_order {
                l.order = id as i32;
            }
            self.insert(id, l)?;
            return self.insert(dst, src);
        }
        if a.contains_key("COPY") {
            only(&a, &["NO", "ID", "NO2", "ID2", "COPY"])?;
            self.arg(&a, "COPY", 1, 1)?;
            let mut src = src;
            if !src.explicit_order {
                src.order = dst as i32;
            }
            return self.insert(dst, src);
        }
        if let Some(operation) = [
            "SAIDO",
            "MEIDO",
            "AKARUSA",
            "REVERSE",
            "MONO",
            "MOSAIC",
            "DIFFUSION",
            "BLUR",
            "HORIZONTAL",
            "VERTICAL",
        ]
        .into_iter()
        .find(|key| a.contains_key(*key))
        {
            let mut keys = vec!["NO", "ID", "NO2", "ID2", operation];
            if !matches!(operation, "REVERSE" | "HORIZONTAL" | "VERTICAL") {
                keys.push("SET");
            }
            only(&a, &keys)?;
            self.arg(&a, operation, 1, 1)?;
            let edit = match operation {
                "SAIDO" => BitmapEdit::Saturation(self.arg(&a, "SET", 0, 256)?),
                "MEIDO" => {
                    let [_, r, g, b] = self.arg(&a, "SET", 0, 0xffffff)?.to_be_bytes();
                    BitmapEdit::Lightness([r, g, b].map(i32::from))
                }
                "AKARUSA" => BitmapEdit::Brightness(self.arg(&a, "SET", 0, 256)?),
                "MONO" => BitmapEdit::Monochrome(self.arg(&a, "SET", 0, 256)?),
                "MOSAIC" => BitmapEdit::Mosaic(self.arg(&a, "SET", 1, 1024)? as u16),
                "BLUR" => BitmapEdit::Blur(self.arg(&a, "SET", 0, 1024)?),
                "DIFFUSION" => {
                    let radius = self.arg(&a, "SET", 0, 1024)? as u16;
                    let Some(state) = self.random.as_mut() else {
                        self.seed = Some(
                            host.begin_session_seed(self.id, SessionSeedSource::Os { words: 2 })?,
                        );
                        self.current.pc = at;
                        return Ok(());
                    };
                    BitmapEdit::Diffusion {
                        radius,
                        seed: Self::random_word(state) as u32,
                    }
                }
                "HORIZONTAL" | "VERTICAL" => BitmapEdit::Flip {
                    horizontal: operation == "HORIZONTAL",
                },
                _ => BitmapEdit::Reverse,
            };
            ensure!(
                self.bitmap.is_none() && src.rotate_deg == 0.,
                "YST bitmap operation busy or transformed"
            );
            let asset = src
                .asset
                .as_deref()
                .context("YST raster source is not an image")?;
            let size = [u32::try_from(src.rect[2])?, u32::try_from(src.rect[3])?];
            let job = edit.begin(
                host,
                self.id,
                asset,
                size,
                self.owned_bitmaps.contains(asset),
            )?;
            l.rect[2..].copy_from_slice(&src.rect[2..]);
            l.solid = None;
            l.text = None;
            self.bitmap = Some((dst, l, job));
            return Ok(());
        }
        if a.contains_key("COPY2") {
            only(&a, &["NO", "ID", "NO2", "ID2", "COPY2"])?;
            self.arg(&a, "COPY2", 1, 1)?;
            ensure!(
                src.text.is_none() && src.rotate_deg == 0.,
                "YST COPY2 requires a plain image layer"
            );
            l.asset = src.asset;
            l.solid = src.solid;
            l.rect[2..].copy_from_slice(&src.rect[2..]);
            l.text = None;
            return self.insert(dst, l);
        }
        if a.contains_key("TEXT") {
            only(&a, &["ID", "NO", "TEXT", "SETSTR"])?;
            self.arg(&a, "TEXT", 1, 1)?;
            ensure!(
                src.asset.is_none(),
                "YST CGACT TEXT over an image is not supported"
            );
            l.text = Some((
                self.string_expr(a.get("SETSTR").context("missing YST CGACT text")?)?,
                self.text.font.clone(),
                self.text.size,
            ));
            return self.insert(dst, l);
        }
        match (
            a.contains_key("SIZE") || a.contains_key("SIZE2"),
            a.contains_key("ROTATION"),
            a.contains_key("RECTPAINT2"),
        ) {
            (true, false, false) => {
                let mode = if a.contains_key("SIZE2") {
                    "SIZE2"
                } else {
                    "SIZE"
                };
                only(&a, &["NO", "NO2", "ID", "ID2", mode, "SX", "SY"])?;
                self.arg(&a, mode, 1, 1)?;
                l.asset = src.asset;
                l.rect[2] = self.arg(&a, "SX", 1, 8192)?;
                l.rect[3] = self.arg(&a, "SY", 1, 8192)?;
                l.rotate_deg = 0.;
                l.clip_rotation = false;
            }
            (false, true, false) => {
                only(&a, &["NO", "NO2", "ID", "ID2", "ROTATION", "SET"])?;
                ensure!(
                    self.arg(&a, "ROTATION", 1, 1)? == 1
                        && src.asset.is_some()
                        && (dst == id || src.rotate_deg == 0.),
                    "unsupported YST ROTATION mode or source"
                );
                l.asset = src.asset;
                l.rect[2..].copy_from_slice(&src.rect[2..]);
                l.rotate_deg = self
                    .n(a.get("SET").context("missing YST angle")?)?
                    .rem_euclid(360.);
                l.clip_rotation = true;
            }
            (false, false, true) => {
                only(&a, &["NO", "ID", "RECTPAINT2", "SET"])?;
                ensure!(
                    self.arg(&a, "RECTPAINT2", 1, 1)? == 1
                        && self.arg(&a, "SET", 0, 0)? == 0
                        && src.asset.is_none(),
                    "unsupported alpha fill on YST layer"
                );
                // Empty transparent surfaces have no drawable backing.
            }
            _ => bail!("unsupported YST CGACT mode"),
        }
        self.insert(dst, l)
    }
    fn arg(&self, args: &syn::Args, key: &str, min: i32, max: i32) -> Result<i32> {
        self.integer(
            args.get(key)
                .with_context(|| format!("missing YST argument {key}"))?,
            min,
            max,
        )
    }
    fn civil_field(t: CivilTime, index: i64) -> Result<i32> {
        // Selectors used by the original date/time tutorial. Other fields
        // require version-specific documentation; they are not invented.
        Ok(i32::from(match index {
            1 => t.month,
            2 => t.day,
            4 => t.hour,
            5 => t.minute,
            6 => t.second,
            _ => bail!("unsupported YST local time selector {index}"),
        }))
    }
    fn prepare_civil_text(&mut self, line: &str, host: &mut dyn HostServices) -> Result<bool> {
        // Only numeric interpolation asks this bounded YST profile to
        // consult local time. No retained timestamp can leak across lines.
        self.civil_sample = None;
        let needs_civil = line
            .split("_[")
            .skip(1)
            .filter_map(|part| part.split_once(']').map(|(expr, _)| expr))
            .any(|expr| {
                expr.as_bytes()
                    .windows(7)
                    .any(|w| w.eq_ignore_ascii_case(b"@_TIME("))
            });
        if !needs_civil {
            return Ok(true);
        }
        ensure!(
            self.current_id.is_none(),
            "YST host time in a background task"
        );
        if self.civil_request.is_none() {
            let q = host.begin_civil_time(self.id)?;
            ensure!(q.client() == self.id, "foreign YST civil query");
            self.civil_request = Some(q);
        }
        match self.civil_request.as_mut().unwrap().poll()? {
            CivilTimeState::Pending => Ok(false),
            CivilTimeState::Failed(msg) => bail!("YST host local time: {msg}"),
            CivilTimeState::Ready(t) => {
                ensure!(t.client == self.id, "foreign YST civil time");
                self.civil_request = None;
                self.civil_sample = Some(t);
                Ok(true)
            }
        }
    }
    fn frame_deadline(&self, n: u64) -> u64 {
        let fps = u64::from(self.fps.max(1));
        let frame = (self.now.saturating_mul(1000) * fps + 500_000) / 1_000_000;
        ((frame + n) * 1_000_000).div_ceil(fps)
    }

    /// Wait `n` engine frames (WAIT[FRAME]); 0 does not wait.
    fn wait_frames(&mut self, n: u64) {
        if n == 0 {
            return;
        }
        if self.current_id.is_none() {
            self.controls_next = true;
        }
        let now = self.now.saturating_mul(1000);
        if self.id_layers() {
            // Compiled programs share one engine-frame grid: every task
            // advances once per engine frame, so a WAIT[FRAME=n] issued in
            // the same tick by different tasks ends in the same tick. ERIS
            // relies on it (the main task reads $_TEXT the frame after the
            // scenario task queued it and pauses that task before it moves
            // on). The current frame is the nearest grid point; the resume
            // check accepts a tick within half a frame of the deadline.
            self.current.wait_us = Some(self.frame_deadline(n));
            return;
        }
        // Carry sub-tick phase across consecutive WAITs
        // instead of rounding every 60 Hz frame to 17 ms.
        let base = self
            .current
            .wait_cursor_us
            .filter(|p| now.saturating_sub(*p) <= 100_000)
            .unwrap_or(now);
        self.current.wait_us = Some(base.saturating_add((n * 1_000_000).div_ceil(u64::from(self.fps))));
    }
    fn say(&mut self, line: &str) -> Result<()> {
        if self.text.clear_next {
            self.text.content.clear();
            self.text.spans.clear();
            self.text.clear_next = false;
        }
        let before = if self.text.glyph_wait_ms > 0 {
            rendered_glyphs(&self.text.content)
        } else {
            0
        };
        let mut tail = line;
        let mut s = String::new();
        let mut inline_click = false;
        loop {
            let inline_font = tail
                .as_bytes()
                .windows(5)
                .position(|w| w.eq_ignore_ascii_case(b"FONT["));
            let next = tail
                .find(r"_[")
                .into_iter()
                .chain(tail.find('\\'))
                .chain(inline_font)
                .min();
            let Some(i) = next else {
                s.push_str(tail);
                break;
            };
            s.push_str(&tail[..i]);
            tail = &tail[i..];
            if inline_font == Some(i) {
                let (raw, after) = tail[5..]
                    .split_once(']')
                    .context("unclosed YST inline FONT")?;
                let args = syn::args(raw)?;
                // Colour-only inline states preserve the native line metrics.
                // Mixed faces/sizes need an explicit shared baseline policy.
                only(&args, &["COLOR"])?;
                let [_, r, g, b] = self.arg(&args, "COLOR", 0, 0xffffff)?.to_be_bytes();
                self.text.content.push_str(&s);
                self.append_span(&s)?;
                s.clear();
                self.text.color = [r, g, b, 255];
                tail = after;
            } else if let Some(after) = tail.strip_prefix(r"\r") {
                s.push('\n');
                tail = after;
            } else if let Some(after) = tail.strip_prefix(r"\c")
                && self.program.as_ref().is_some_and(|p| p.inline_click)
                && after
                    .bytes()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphabetic())
            {
                self.current.text_tail = Some(after.to_owned());
                inline_click = true;
                break;
            } else if let Some(after) = tail.strip_prefix("_[") {
                let (expr, after) = after
                    .split_once(']')
                    .context("unclosed YST numeric interpolation")?;
                if expr.trim_start().starts_with('$') {
                    s.push_str(&self.string_expr(expr)?);
                } else {
                    s.push_str(&self.n(expr)?.to_string());
                }
                tail = after;
            } else {
                bail!("unsupported YST inline text command {tail}");
            }
        }
        self.text.content.push_str(&s);
        self.text.source_text = self.text.content.clone();
        if !inline_click && self.text.auto_return {
            self.text.content.push('\n');
        }
        if !inline_click && self.text.auto_return {
            s.push('\n');
        }
        self.append_span(&s)?;
        ensure!(
            self.text.content.chars().count() <= 1024,
            "YST text page budget"
        );
        ensure!(
            self.layers.contains_key(&self.text.layer),
            "YST text target is missing"
        );
        self.dirty.insert(self.text.layer);
        let delay_ms = self.text.glyph_wait_ms;
        if delay_ms > 0 {
            ensure!(
                self.current_id.is_none(),
                "paced YST dialogue from a background task"
            );
            let count = rendered_glyphs(&self.text.content) - before;
            if count > 1 {
                self.text.reveal = Some(TextReveal {
                    started: self.now,
                    delay_ms,
                    before,
                    count,
                    visible: 1,
                    inline_click,
                });
                return Ok(());
            }
        }
        self.finish_text(inline_click);
        Ok(())
    }
    fn finish_text(&mut self, inline_click: bool) {
        if inline_click {
            self.current.click = true;
        } else if self.text.auto_click {
            self.current.click = true;
            self.text.clear_next = self.text.auto_page;
        } else {
            self.current.wait_us = Some(self.now.saturating_mul(1000).saturating_add(1));
        }
    }
    fn append_span(&mut self, s: &str) -> Result<()> {
        if let Some(last) = self.text.spans.last_mut().filter(|t| {
            t.font == self.text.font && t.size == self.text.size && t.color == self.text.color
        }) {
            last.content.push_str(s);
        } else if !s.is_empty() {
            ensure!(self.text.spans.len() < 16, "YST styled text budget");
            self.text.spans.push(TextSpan {
                font: self.text.font.clone(),
                size: self.text.size,
                color: self.text.color,
                content: s.into(),
            });
        }
        Ok(())
    }
    fn text_mode(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        if a.contains_key("NO") || a.contains_key("ID") {
            self.text.layer = self.layer_id(&a, "NO", "ID")?;
        }
        for (key, val) in a {
            match key.as_str() {
                "ID" | "NO" => {}
                "PAGE" => {
                    self.integer(&val, 1, 1)?;
                    self.text.content.clear();
                    self.text.source_text.clear();
                    self.text.spans.clear();
                    self.text.clear_next = false;
                    self.dirty.insert(self.text.layer);
                }
                "CLICK" => {
                    self.integer(&val, 1, 1)?;
                    self.current.click = true;
                }
                "RETURN" => {
                    self.integer(&val, 1, 1)?;
                    ensure!(
                        self.text.content.chars().count() < 1024,
                        "YST text page budget"
                    );
                    self.text.content.push('\n');
                    self.text.source_text = self.text.content.clone();
                    self.append_span("\n")?;
                    self.dirty.insert(self.text.layer);
                }
                "AUTOCLICK" => self.text.auto_click = self.integer(&val, 0, 1)? != 0,
                "AUTOPAGE" => self.text.auto_page = self.integer(&val, 0, 1)? != 0,
                "AUTORETURN" => self.text.auto_return = self.integer(&val, 0, 1)? != 0,
                "OUTPUTMODE" => {
                    self.integer(&val, 1, 1)?;
                }
                "WAIT" => self.text.glyph_wait_ms = self.integer(&val, 0, 1000)? as u64,
                _ => bail!("unsupported YST TEXT option {key}"),
            }
        }
        Ok(())
    }
    fn save_id(raw: &str) -> Result<VfsPath> {
        let id = syn::value(raw);
        ensure!(
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
            "YST save id"
        );
        // Native-only schema, deliberately isolated from legacy .sd blobs.
        Ok(VfsPath::new(
            Mount::Save,
            &format!("crysirror-yst-numeric-v1-{}.json", id.to_ascii_lowercase()),
        )?)
    }
    fn save_values(
        storage: &dyn ClientStorage,
        path: &VfsPath,
    ) -> Result<Option<BTreeMap<u16, i32>>> {
        let Some(meta) = storage.metadata(Mount::Save, path.relative())? else {
            return Ok(None);
        };
        const MAX: u64 = 8192;
        ensure!(
            !meta.is_directory && meta.size.is_some_and(|n| (1..=MAX).contains(&n)),
            "YST native save size"
        );
        let reader = storage.open_read(path)?;
        let len = reader.len()?;
        ensure!((1..=MAX).contains(&len), "YST native save stream limit");
        let mut bytes = vec![0; len as usize];
        let mut offset = 0;
        while offset < bytes.len() {
            let n = reader.read_at(offset as u64, &mut bytes[offset..])?;
            ensure!(
                n > 0 && n <= bytes.len() - offset,
                "incomplete YST native save read"
            );
            offset += n;
        }
        let values: BTreeMap<u16, i32> = serde_json::from_slice(&bytes)?;
        ensure!(
            values.keys().all(|i| (1..=256).contains(i)),
            "invalid YST native save index"
        );
        Ok(Some(values))
    }
    fn process_save(&mut self, name: &str, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        ensure!(
            self.current_id.is_none(),
            "YST native saves from a background task"
        );
        let a = syn::args(raw)?;
        let file = a.get("FILE").context("missing YST save path")?;
        let storage = host.storage(self.id)?;
        if name == "FILEINFO" {
            only(&a, &["FILE", "EXIST", "LET"])?;
            self.arg(&a, "EXIST", 1, 1)?;
            let id = syn::value(file)
                .strip_prefix("save/")
                .and_then(|v| v.strip_suffix(".sd"))
                .context("YST FILEINFO outside native save index")?;
            let path = Self::save_id(id)?;
            let exists = storage
                .metadata(Mount::Save, path.relative())?
                .is_some_and(|v| !v.is_directory);
            return self.write(
                Self::variable(a.get("LET").context("missing YST FILEINFO destination")?)?,
                f64::from(u8::from(exists)),
                None,
                false,
            );
        }
        only(
            &a,
            if name == "SAVE" {
                &["FILE", "DNO", "SET"]
            } else {
                &["FILE", "DNO", "LET"]
            },
        )?;
        let path = Self::save_id(file)?;
        let index = self.arg(&a, "DNO", 1, 256)? as u16;
        let mut values = Self::save_values(storage.as_ref(), &path)?.unwrap_or_default();
        if name == "SAVE" {
            let value = self.arg(&a, "SET", i32::MIN, i32::MAX)?;
            values.insert(index, value);
            self.save_write =
                Some(storage.begin_write_atomic(&path, serde_json::to_vec(&values)?.into())?);
            Ok(())
        } else {
            let value = values.get(&index).context("missing YST native save slot")?;
            self.write(
                Self::variable(a.get("LET").context("missing YST LOAD destination")?)?,
                f64::from(*value),
                None,
                false,
            )
        }
    }
    fn run(
        &mut self,
        host: &mut dyn HostServices,
        mut input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        self.now = host.now_ms();
        self.start_ms.get_or_insert(self.now);
        if self.halt {
            return Ok(VmYield::Halted);
        }
        let mut consumed = host.ui_input_owned(self.id).unwrap_or(false);
        if let Some(dialog) = &self.dialog {
            let (result, text) = if dialog.input.is_some() {
                let Some(text) = Dialog::poll_input(host, self.id)? else {
                    return Ok(VmYield::WaitForInput);
                };
                (1, Some(text))
            } else {
                let Some(result) = dialog.poll(host, self.id)? else {
                    return Ok(VmYield::WaitForInput);
                };
                (result, None)
            };
            let dialog = self.dialog.take().unwrap();
            if let (Some(Some(target)), Some(text)) = (&dialog.input, text.clone())
                && target == product::COMMENT_TARGET
            {
                self.product_flags.comment = text;
            } else if let (Some(Some(target)), Some(text)) = (&dialog.input, text) {
                let target = target.clone();
                match &dialog.from_task {
                    Some(id) => {
                        let id = id.clone();
                        let task = self.tasks.get_mut(&id).context("missing YST dialog task")?;
                        std::mem::swap(&mut self.current, task);
                        let res = self.store_string(&target, text, false, false);
                        let task = self.tasks.get_mut(&id).unwrap();
                        std::mem::swap(&mut self.current, task);
                        res?;
                    }
                    None => self.store_string(&target, text, false, false)?,
                }
            }
            if let Some(var) = dialog.destination {
                if let Some(id) = dialog.from_task {
                    let task = self.tasks.get_mut(&id).context("missing YST dialog task")?;
                    std::mem::swap(&mut self.current, task);
                    let res = self.write(var, f64::from(result), None, false);
                    let task = self.tasks.get_mut(&id).unwrap();
                    std::mem::swap(&mut self.current, task);
                    res?;
                } else {
                    self.write(var, f64::from(result), None, false)?;
                }
            }
            // A modal result consumed this input edge.
            input.buttons_pressed = 0;
            consumed = true;
        }
        let pressed = input.buttons_pressed;
        let sources = match host.input_sources(self.id) {
            Ok(o) => Some(o.sources),
            Err(Error::Unsupported(_)) => None,
            Err(e) => return Err(e.into()),
        };
        self.controls.observe(
            input,
            sources.as_ref(),
            self.keyboard_enabled,
            self.controller_enabled,
            consumed,
        );
        if let Some(seed) = &mut self.seed {
            match seed.poll()? {
                SessionSeedState::Pending => return Ok(VmYield::BudgetExhausted),
                SessionSeedState::Ready(material) => {
                    ensure!(
                        material.client == self.id && material.words.len() == 2,
                        "wrong YST RNG seed"
                    );
                    self.random =
                        Some(u64::from(material.words[0]) | u64::from(material.words[1]) << 32);
                    self.seed = None;
                }
                SessionSeedState::Failed(msg) => bail!("YST RNG seed: {msg}"),
                SessionSeedState::Cancelled => bail!("YST RNG seed cancelled"),
            }
        }
        let mut i = 0;
        while i < self.save_queue.len() {
            match self.save_queue[i].2.poll()? {
                StorageWriteState::Pending => i += 1,
                StorageWriteState::Ready => {
                    self.save_queue.remove(i);
                }
                StorageWriteState::Failed(error) => bail!("YU-RIS file write {}: {error}", self.save_queue[i].0.relative()),
            }
        }
        if let Some(save) = &mut self.save_write {
            match save.poll()? {
                StorageWriteState::Pending => return Ok(VmYield::BudgetExhausted),
                StorageWriteState::Ready => self.save_write = None,
                StorageWriteState::Failed(error) => bail!("YST native save: {error}"),
            }
        }
        let flash_playing = self.flash_tick(host).context("YST embedded Flash")?;
        if self.flash_pending() {
            return Ok(VmYield::BudgetExhausted);
        }
        // A CG E-mote model load stops the scripts like the original's
        // synchronous load.
        if self.emote_pump(host)? {
            self.publish(host)?;
            return Ok(VmYield::WaitUntil(self.now.saturating_add(1)));
        }
        self.menus.poll(host, self.id)?;
        if self.menu_code == 0 {
            self.menu_code = self.menus.next().unwrap_or(0);
        }
        self.cg_pump(host, &[])?;
        if self.id_layers() {
            self.sound_pump(host)?;
            self.movie_poll(host)?;
            if self.desktop_pump()? || self.options_pump(pressed, host)? {
                return Ok(VmYield::BudgetExhausted);
            }
            if self.civil_refresh.is_none() {
                self.civil_refresh = Some(host.begin_civil_time(self.id)?);
            }
            match self.civil_refresh.as_mut().unwrap().poll()? {
                CivilTimeState::Pending => {}
                CivilTimeState::Failed(msg) => bail!("YU-RIS host local time: {msg}"),
                CivilTimeState::Ready(t) => {
                    ensure!(t.client == self.id, "foreign YU-RIS civil time");
                    self.civil_refresh = None;
                    self.civil_boot.get_or_insert(t);
                    self.civil_clock = Some((t, self.now));
                }
            }
            if self.civil_clock.is_none() {
                return Ok(VmYield::BudgetExhausted);
            }
        }
        if let Some((_, _, job)) = &mut self.bitmap {
            match job.poll()? {
                ImageProcessState::Pending => return Ok(VmYield::BudgetExhausted),
                ImageProcessState::Failed(error) => bail!("YST raster: {error}"),
                ImageProcessState::Ready(image) => {
                    let (id, mut layer, _) = self.bitmap.take().unwrap();
                    let result = host.publish_image_resource(self.id, id, image)?;
                    let path = result.path.relative().to_owned();
                    layer.asset = Some(path.clone());
                    self.owned_bitmaps.insert(path);
                    self.insert(id, layer)?;
                }
            }
        }
        let resuming_coverage = self.coverage.pending();
        if resuming_coverage {
            let Some((dest, alpha)) = self.coverage.poll()? else {
                return Ok(VmYield::BudgetExhausted);
            };
            match self.coverage_task.take() {
                Some(id) if self.tasks.contains_key(&id) => {
                    let task = self.tasks.get_mut(&id).unwrap();
                    std::mem::swap(&mut self.current, task);
                    let res = if self.id_layers() { self.store_number(&dest, syn::Value::Int(i64::from(alpha))) } else { self.write_value(&dest, f64::from(alpha)) };
                    let task = self.tasks.get_mut(&id).unwrap();
                    std::mem::swap(&mut self.current, task);
                    res?;
                }
                Some(_) => {}
                None if self.id_layers() => self.store_number(&dest, syn::Value::Int(i64::from(alpha)))?,
                None => self.write_value(&dest, f64::from(alpha))?,
            }
        }
        // Input counters advance once per host frame, not per step call
        // (a frame can take several steps when the budget runs out).
        if !resuming_coverage && self.pointer_sampled != Some(self.now) {
            self.pointer.sample(input, self.mouse_enabled);
            self.pointer_sampled = Some(self.now);
        }
        // Every task is listed; its enable flag is read when its turn comes.
        let mut order = self
            .tasks
            .iter()
            .map(|(k, f)| (f.priority, Some(k.clone())))
            .collect::<Vec<_>>();
        order.push((100, None));
        order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let share = budget.min(2048) / order.len() as u32;
        if share == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let mut next = VmYield::WaitForInput;
        for (_, id) in order {
            let result = if let Some(id) = id {
                // A higher-priority task can pause or resume it earlier in
                // the same frame: ERIS `es.TX.101` pauses the scenario task
                // before it resumes from RETURNCODE, and `es.TX.Final`
                // resumes it so that it empties the finished line at once.
                if self.tasks.get(&id).is_none_or(|t| t.disabled) {
                    continue;
                }
                let Some(task) = self.tasks.remove(&id) else {
                    continue;
                };
                self.suspended_system = Some(std::mem::replace(&mut self.current, task));
                self.current_id = Some(id.clone());
                let result = self.run_fiber(host, InputFrame::default(), share);
                let task =
                    std::mem::replace(&mut self.current, self.suspended_system.take().unwrap());
                self.current_id = None;
                if !task.done {
                    self.tasks.insert(id, task);
                }
                result?
            } else {
                self.run_fiber(host, input, share)?
            };
            next = match (next, result) {
                (VmYield::BudgetExhausted, _) | (_, VmYield::BudgetExhausted) => {
                    VmYield::BudgetExhausted
                }
                (VmYield::WaitUntil(a), VmYield::WaitUntil(b)) => VmYield::WaitUntil(a.min(b)),
                (VmYield::WaitUntil(a), _) | (_, VmYield::WaitUntil(a)) => VmYield::WaitUntil(a),
                _ => VmYield::WaitForInput,
            };
            // A task runs until it waits; the statement cap only returns
            // control to the host. Lower-priority tasks must not see the
            // state of a task cut off mid-run (SPIN compacts its button
            // table and refreshes the layer indices in one SYSTEM turn).
            if std::mem::take(&mut self.cap_hit) && self.id_layers() {
                break;
            }
            if self.halt
                || self.dialog.is_some()
                || self.coverage.pending()
                || self.bitmap.is_some()
                || self.seed.is_some()
                || self.civil_request.is_some()
                || self.save_write.is_some()
                || self.flash_pending()
            {
                break;
            }
        }
        self.publish(host)?;
        Ok(if self.halt {
            VmYield::Halted
        } else if self.dialog.is_some() {
            VmYield::WaitForInput
        } else if std::iter::once(&self.current)
            .chain(self.tasks.values().filter(|f| !f.disabled))
            .any(|f| !f.click && f.wait_us.is_none())
        {
            // A task created during this pass was not in its priority list.
            // A position write can also wake a fiber that already ran.
            VmYield::BudgetExhausted
        } else if flash_playing {
            let wake = self.now.saturating_add(1);
            match next {
                VmYield::WaitUntil(at) => VmYield::WaitUntil(wake.min(at)),
                _ => VmYield::WaitUntil(wake),
            }
        } else {
            next
        })
    }
    fn run_fiber(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.current_id.is_none() {
            if let Some(mut reveal) = self.text.reveal {
                let skip = self.keyboard_enabled
                    && (input.buttons_pressed | input.buttons_down) & buttons::CTRL != 0;
                let visible = reveal.at(self.now, skip);
                if visible != reveal.visible {
                    reveal.visible = visible;
                    self.dirty.insert(self.text.layer);
                }
                if visible < reveal.count {
                    self.text.reveal = Some(reveal);
                    return Ok(VmYield::BudgetExhausted);
                }
                self.text.reveal = None;
                self.finish_text(reveal.inline_click);
                return Ok(if self.current.click {
                    VmYield::WaitForInput
                } else {
                    VmYield::WaitUntil(self.now.saturating_add(1))
                });
            }
        }
        if self.current.click {
            if input.buttons_pressed & self.input == 0 {
                return Ok(VmYield::WaitForInput);
            }
            self.current.click = false;
            self.current.wait_cursor_us = None;
        }
        if let Some(at) = self.current.wait_us {
            // Compiled programs wait in engine frames: a host tick within
            // half a frame of the deadline is that frame, so 60 Hz waits
            // do not skip ticks when the host clock steps by whole ms.
            let slack = if self.id_layers() { 500_000 / u64::from(self.fps.max(1)) } else { 0 };
            let due = at.saturating_sub(slack);
            if self.now.saturating_mul(1000) < due {
                return Ok(VmYield::WaitUntil(due.div_ceil(1000)));
            }
            self.current.wait_us = None;
            self.current.wait_cursor_us = Some(at);
        }
        if self.current.text_wait {
            if self.current_id.is_none() && self.controls_next {
                self.controls.advance();
                self.controls_next = false;
            }
            if !self.text_output_step(host)? {
                self.wait_frames(1);
                let due = self.current.wait_us.unwrap_or(0);
                return Ok(VmYield::WaitUntil(due.div_ceil(1000)));
            }
            self.current.text_wait = false;
        }
        if self.current_id.is_none() && self.controls_next {
            self.controls.advance();
            self.controls_next = false;
        }
        if let Some(tail) = self.current.text_tail.take() {
            if !self
                .prepare_civil_text(&tail, host)
                .with_context(|| format!("YST {}:{}", self.current.last, self.current.line))?
            {
                self.current.text_tail = Some(tail);
                return Ok(VmYield::BudgetExhausted);
            }
            self.say(&tail)
                .with_context(|| format!("YST {}:{}", self.current.last, self.current.line))?;
            self.civil_sample = None;
            if self.text.reveal.is_some() {
                return Ok(VmYield::BudgetExhausted);
            }
            if self.current.click {
                return Ok(VmYield::WaitForInput);
            }
            if let Some(at) = self.current.wait_us {
                return Ok(VmYield::WaitUntil(at.div_ceil(1000)));
            }
        }
        // The engine runs a script until it waits; compiled ERIS start-up
        // loops execute tens of thousands of statements in one frame.
        let cap = if self.id_layers() { 50_000 } else { budget.min(2048) };
        if std::env::var_os("CRYSIRROR_YURIS_TRACE_POS").is_some() {
            eprintln!("yuris pos {:?} {}:{} t={}", self.current_id, self.current.last, self.current.line, self.now);
        }
        for _ in 0..cap {
            let p = self.program.as_ref().unwrap();
            let global = self.current_id.is_none() && self.init < p.globals.len();
            let at = self.current.pc;
            let line = if global {
                let line = p.globals[self.init].clone();
                self.init += 1;
                line
            } else {
                let line = p
                    .code
                    .get(at)
                    .context("YST reached script end without END")?
                    .clone();
                self.current.pc += 1;
                line
            };
            if let Some(spec) = std::env::var_os("CRYSIRROR_YURIS_TRACE_RANGE") {
                // "<from ms>:<to ms>:<task name or SYSTEM>"
                let spec = spec.to_string_lossy().into_owned();
                let mut it = spec.splitn(3, ':');
                let (from, to, task) = (it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0), it.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(u64::MAX), it.next().unwrap_or(""));
                let me = match &self.current_id { Some(TaskId::Name(n)) => n.clone(), Some(TaskId::Number(n)) => n.to_string(), None => "SYSTEM".into() };
                if self.now >= from && self.now <= to && (task.is_empty() || task == me) {
                    eprintln!("yuris stmt t={} {me} {}:{} {:?}", self.now, line.path, line.number, line.op);
                }
            }
            self.current.last = line.path;
            self.current.line = line.number;
            if let Op::Text(text) = &line.op {
                if !self
                    .prepare_civil_text(text, host)
                    .with_context(|| format!("YST {}:{}", self.current.last, self.current.line))?
                {
                    self.current.pc = at;
                    return Ok(VmYield::BudgetExhausted);
                }
            }
            self.execute(host, at, global, line.op)
                .with_context(|| format!("YST {}:{}", self.current.last, self.current.line))?;
            if std::mem::take(&mut self.current.yield_now) {
                return Ok(VmYield::BudgetExhausted);
            }
            self.civil_sample = None;
            if self.coverage.pending()
                || self.bitmap.is_some()
                || self.seed.is_some()
                || self.text.reveal.is_some()
                || self.save_write.is_some()
                || self.flash_pending()
            {
                return Ok(VmYield::BudgetExhausted);
            }
            if self.halt || self.current.done {
                return Ok(VmYield::Halted);
            }
            if self.dialog.is_some() {
                return Ok(VmYield::WaitForInput);
            }
            if self.current.click {
                return Ok(VmYield::WaitForInput);
            }
            if let Some(at) = self.current.wait_us {
                return Ok(VmYield::WaitUntil(at.div_ceil(1000)));
            }
        }
        self.cap_hit = true;
        Ok(VmYield::BudgetExhausted)
    }
    /// A label operand: a literal name, or in compiled programs a string
    /// expression such as `$S + ".OVER"`.
    fn label_target(&self, raw: &str) -> Result<String> {
        let p = self.program.as_ref().context("YST label before program load")?;
        let name = if p.compiled && raw.contains(['$', '"', '\'', '`']) && raw.contains('+')
            || p.compiled && raw.starts_with('$')
        {
            self.string_expr(raw)?
        } else {
            syn::value(raw).to_owned()
        };
        Ok(p.label_key(name.trim_start_matches('#')))
    }
    fn task_id(&self, a: &syn::Args) -> Result<Option<TaskId>> {
        Ok(match (a.get("ID"), a.get("NO")) {
            (Some(name), None) => {
                let id = syn::value(name).to_ascii_uppercase();
                ensure!(
                    !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control),
                    "invalid YST task ID"
                );
                (id != "SYSTEM").then_some(TaskId::Name(id))
            }
            (None, Some(v)) => {
                let no = self.integer(v, 0, 16_777_215)?;
                (no != 0).then_some(TaskId::Number(no))
            }
            (None, None) => self.current_id.clone(),
            (Some(_), Some(_)) => bail!("YST task accepts one of ID or NO"),
        })
    }
    fn task(&self, id: &Option<TaskId>) -> Result<&Fiber> {
        if id == &self.current_id {
            return Ok(&self.current);
        }
        match id {
            Some(id) => self.tasks.get(id),
            None => self.suspended_system.as_ref(),
        }
        .context("missing YST position target task")
    }
    fn task_mut(&mut self, id: &Option<TaskId>) -> Result<&mut Fiber> {
        if id == &self.current_id {
            return Ok(&mut self.current);
        }
        match id {
            Some(id) => self.tasks.get_mut(id),
            None => self.suspended_system.as_mut(),
        }
        .context("missing YST position target task")
    }
    fn task_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        only(&a, &["ID", "NO", "SCRIPTPOS", "LET"])?;
        self.arg(&a, "SCRIPTPOS", 1, 1)?;
        let task = self.task(&self.task_id(&a)?)?;
        // pc has advanced past TASKINFO already: restoring it must resume
        // at the next operation, not repeatedly execute the position query.
        let position = ScriptPosition {
            pc: task.pc,
            repeats: task.repeats.clone(),
            calls: task.calls.clone(),
        };
        self.put_string_value(
            a.get("LET").context("missing YST TASKINFO output")?,
            ScriptString::Position(position),
            false,
            false,
        )
    }
    fn start_task(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.task_id(&a)?;
        if let Some(var) = a.get("SCRIPTPOS") {
            only(&a, &["ID", "NO", "SCRIPTPOS"])?;
            let ScriptString::Position(pos) = self.read_string(&Self::string_name(var)?)? else {
                bail!("YST SCRIPTPOS needs saved position data");
            };
            let pos = pos.clone();
            let target = self.task_mut(&id)?;
            target.pc = pos.pc;
            target.repeats = pos.repeats;
            target.calls = pos.calls;
            target.click = false;
            target.text_tail = None;
            target.wait_us = None;
            target.wait_cursor_us = None;
            return Ok(());
        }
        only(&a, &["ID", "NO", "#", "Z"])?;
        let id = id.context("cannot create the YST SYSTEM task")?;
        ensure!(
            self.tasks.len() + usize::from(self.current_id.is_some()) < 16
                && self.current_id.as_ref() != Some(&id)
                && !self.tasks.contains_key(&id),
            "YST task admission denied"
        );
        let label = self.label_target(a.get("#").context("missing YST task label")?)?;
        let pc = *self
            .program
            .as_ref()
            .unwrap()
            .labels
            .get(&label)
            .with_context(|| format!("missing YST task label {label}"))?;
        let priority = a
            .get("Z")
            .map(|n| self.integer(n, -10000, 10000))
            .transpose()?
            .unwrap_or(1);
        self.tasks.insert(
            id,
            Fiber {
                pc,
                priority,
                ..Default::default()
            },
        );
        Ok(())
    }
    fn menu(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        only(&a, &["ID", "NAME", "E", "A", "Z", "CODE", "CHECK"])?;
        let get = |key: &str, default: i32, min: i32, max: i32| -> Result<i32> {
            a.get(key)
                .map(|v| self.integer(v, min, max))
                .transpose()
                .map(|v| v.unwrap_or(default))
        };
        let raw_id = a.get("ID").context("missing YST MENU id")?;
        let id: String = if self.id_layers() { self.cg_text(raw_id)? } else { syn::value(raw_id).into() };
        // Without NAME, MENU changes the given attributes of an existing
        // item (`MENU[ID="SAVE" A=0]` greys it out).
        let base = match a.get("NAME") {
            Some(name) => MenuDecl { id: id.clone(), label: self.string_expr(name)?, enabled: true, visible: true, checked: false, order: 0, code: None },
            None => self.menus.existing(&id).with_context(|| format!("YST MENU {id} without NAME does not exist"))?,
        };
        let d = MenuDecl {
            id,
            label: base.label,
            enabled: a.get("A").map(|v| self.integer(v, 0, 256)).transpose()?.map_or(base.enabled, |v| v != 0),
            visible: a.get("E").map(|v| self.integer(v, 0, 1)).transpose()?.map_or(base.visible, |v| v != 0),
            checked: a.get("CHECK").map(|v| self.integer(v, 0, 1)).transpose()?.map_or(base.checked, |v| v != 0),
            order: a.get("Z").map(|v| self.integer(v, -10000, 10000)).transpose()?.unwrap_or(base.order),
            code: a.get("CODE").map(|v| self.integer(v, 1, i32::MAX)).transpose()?.or(base.code),
        };
        let _ = get;
        self.menus.define(d)
    }
    fn dialog(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        if self.id_layers() {
            return self.dialog_compiled(&a, host);
        }
        only(&a, &["STR", "CAPTION", "YESNO", "LET", "DEFBUTTON"])?;
        let message = self.string_expr(a.get("STR").context("missing YST dialog text")?)?;
        let caption = a
            .get("CAPTION")
            .map(|s| self.string_expr(s))
            .transpose()?
            .unwrap_or_default();
        let yes_no = a
            .get("YESNO")
            .map(|v| self.integer(v, 0, 1))
            .transpose()?
            .unwrap_or(0)
            != 0;
        let default = a
            .get("DEFBUTTON")
            .map(|v| self.integer(v, 1, if yes_no { 2 } else { 1 }))
            .transpose()?
            .unwrap_or(1) as u32;
        let destination = a.get("LET").map(|v| Self::variable(v)).transpose()?;
        let dialog = Dialog {
            from_task: self.current_id.clone(),
            destination,
            yes_no,
            labels: Vec::new(),
            input: None,
        };
        ensure!(self.dialog.is_none(), "YST dialog already open");
        dialog.open(host, self.id, &caption, &message, &self.text.font, default)?;
        self.dialog = Some(dialog);
        Ok(())
    }

    /// 0.5xx DIALOG (`0x43cd50`): a message box of STR with OK /
    /// OKCANCEL / YESNO / YESNOCANCEL (LET = 1-based button from the left)
    /// or, with INPUT, the `IDD_YSI` input box (LET = 1, LETSTR = text).
    /// FILEOPEN returns at once; STR2–STR8, CHECKBOX, SLIDER, A*, E*,
    /// CHECK*, FILEEXT, FOLDER and NOWAIT are declared but never read.
    /// ICON only picks the message box icon.
    fn dialog_compiled(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        let flag = |k: &str| -> Result<bool> { a.get(k).map(|v| self.value(v).map(|v| v.int() != 0)).transpose().map(|v| v.unwrap_or(false)) };
        if a.contains_key("FILEOPEN") {
            return Ok(());
        }
        let text = |rt: &Self, k: &str| -> Result<String> { a.get(k).map(|v| rt.string_expr(v)).transpose().map(|v| v.unwrap_or_default()) };
        if flag("INPUT")? {
            let caption = text(self, "CAPTION")?;
            let prompt = text(self, "STR")?;
            let default = text(self, "DEFSTR")?;
            let limit = a.get("INPUTLIMIT").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0).clamp(0, 30_000) as u32;
            ensure!(self.dialog.is_none(), "YST dialog already open");
            let destination = a.get("LET").map(|v| Self::variable(v)).transpose()?;
            let letstr = a.get("LETSTR").cloned();
            Dialog::open_input(host, self.id, self.config.canvas, &caption, &prompt, &default, limit, &self.text.font)?;
            self.dialog = Some(Dialog { from_task: self.current_id.clone(), destination, yes_no: false, labels: Vec::new(), input: Some(letstr) });
            return Ok(());
        }
        // `$_CHR(13)` breaks lines in Win32 message boxes.
        let lines = vec![text(self, "STR")?.replace("\r\n", "\n").replace('\r', "\n")];
        let caption = a.get("CAPTION").map(|v| self.string_expr(v)).transpose()?.unwrap_or_default();
        let labels: Vec<&'static str> = if flag("YESNOCANCEL")? {
            vec!["はい", "いいえ", "キャンセル"]
        } else if flag("YESNO")? {
            vec!["はい", "いいえ"]
        } else if flag("OKCANCEL")? {
            vec!["OK", "キャンセル"]
        } else {
            vec!["OK"]
        };
        let default = a.get("DEFBUTTON").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(1).clamp(1, labels.len() as i64) as u32;
        let destination = a.get("LET").map(|v| Self::variable(v)).transpose()?;
        let dialog = Dialog { from_task: self.current_id.clone(), destination, yes_no: false, labels, input: None };
        ensure!(self.dialog.is_none(), "YST dialog already open");
        dialog.open(host, self.id, &caption, &lines.join("\n"), &self.text.font, default)?;
        self.dialog = Some(dialog);
        Ok(())
    }
    fn select_else(&self, at: usize) -> Result<usize> {
        let p = self.program.as_ref().unwrap();
        let mut test = p.branch_next[&at];
        loop {
            let Op::Native(name, cond) = &p.code[test].op else {
                bail!("YST invalid branch boundary");
            };
            if name == "IFEND" || cond.is_empty() || self.n(cond)? != 0. {
                return Ok(test + 1);
            }
            test = p.branch_next[&test];
        }
    }
    fn random_word(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut mixed = *state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d049bb133111eb);
        mixed ^ (mixed >> 31)
    }
    fn math(&mut self, host: &mut dyn HostServices, raw: &str, at: usize) -> Result<()> {
        const OPS: [&str; 19] = [
            "SIN", "ASIN", "SINH", "COS", "ACOS", "COSH", "TAN", "ATAN", "ATAN2", "TANH", "SQRT", "ABS", "EXP", "LOG", "LOG10",
            "POW", "RND", "FLOOR", "CEIL",
        ];
        let a = syn::args(raw)?;
        for key in ["HASH", "CALC"] {
            if a.get(key).is_some_and(|v| self.n(v).is_ok_and(|n| n != 0.)) {
                let out = a.get("LET").context("missing YST MATH destination")?.clone();
                let text = a.get("SETSTR").map(|v| self.string_expr(v)).transpose()?.unwrap_or_default();
                let value = if key == "HASH" {
                    // `0x41c068`: CRC-32 (reflected 0xEDB88320) of the bytes.
                    let mut crc = !0u32;
                    for b in syn::cp932(&text) {
                        crc ^= u32::from(b);
                        for _ in 0..8 {
                            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                        }
                    }
                    syn::Value::Int(i64::from(!crc))
                } else {
                    // CALC evaluates the string as an expression.
                    self.value(&text)?
                };
                return if self.id_layers() { self.store_number(&out, value) } else { self.write_value(&out, value.f64()) };
            }
        }
        let mut selected = OPS.into_iter().filter(|key| a.contains_key(*key) && a.get(*key).is_some_and(|v| self.n(v).is_ok_and(|n| n != 0.)));
        let op = selected.next().context("missing YST MATH operation")?;
        ensure!(selected.next().is_none(), "multiple YST MATH operations");
        let out = a.get("LET").context("missing YST MATH destination")?;
        let first = a.get("SET").context("missing YST MATH value")?;
        let second = a.get("SET2");
        let unary = |f: fn(f64) -> f64| -> Result<f64> { Ok(f(self.n(first)?)) };
        let value = match op {
            "SIN" => unary(f64::sin)?,
            "ASIN" => unary(f64::asin)?,
            "SINH" => unary(f64::sinh)?,
            "COS" => unary(f64::cos)?,
            "ACOS" => unary(f64::acos)?,
            "COSH" => unary(f64::cosh)?,
            "TAN" => unary(f64::tan)?,
            "ATAN" => unary(f64::atan)?,
            "TANH" => unary(f64::tanh)?,
            "SQRT" => unary(f64::sqrt)?,
            "ABS" => unary(f64::abs)?,
            "EXP" => unary(f64::exp)?,
            "LOG" => unary(f64::ln)?,
            "LOG10" => unary(f64::log10)?,
            "FLOOR" => unary(f64::floor)?,
            "CEIL" => unary(f64::ceil)?,
            "POW" => self.n(first)?.powf(self.n(second.context("missing YST POW exponent")?)?),
            "ATAN2" => self
                .n(first)?
                .atan2(self.n(second.context("missing YST ATAN2 denominator")?)?),
            "RND" => {
                let low = i64::from(self.integer(first, i32::MIN, i32::MAX)?);
                let high = i64::from(self.integer(
                    second.context("missing YST RND high bound")?,
                    i32::MIN,
                    i32::MAX,
                )?);
                ensure!(high >= low, "inverted YST random range");
                let Some(state) = self.random.as_mut() else {
                    self.seed =
                        Some(host.begin_session_seed(self.id, SessionSeedSource::Os { words: 2 })?);
                    self.current.pc = at;
                    return Ok(());
                };
                let span = (high - low + 1) as u64;
                let threshold = span.wrapping_neg() % span;
                let mut word = None;
                // Session-local game stream, not a Windows RNG equivalence claim.
                for _ in 0..16 {
                    let mixed = Self::random_word(state);
                    if mixed >= threshold {
                        word = Some(mixed);
                        break;
                    }
                }
                (low + (word.context("YST RNG sampling budget")? % span) as i64) as f64
            }
            _ => unreachable!(),
        };
        self.write_value(out, value)
    }

    fn execute(
        &mut self,
        host: &mut dyn HostServices,
        at: usize,
        global: bool,
        op: Op,
    ) -> Result<()> {
        match op {
            Op::Label => {}
            Op::Assign(s) => {
                if s.starts_with('$') {
                    self.assign_string(&s, false, false)?;
                } else {
                    self.assign(&s, None, false)?;
                }
            }
            Op::Text(s) if self.id_layers() => self.text_word(&s)?,
            Op::Text(s) => self.say(&s)?,
            Op::ErisReturn(label) => {
                ensure!(
                    !global && self.current_id.is_none() && self.tasks.is_empty(),
                    "unsupported ERIS return context"
                );
                self.embedded
                    .as_mut()
                    .context("ERIS.ON outside an ERIS handoff")?
                    .returned = Some(label);
                self.halt = true;
            }
            Op::SourceEnd => {
                ensure!(
                    self.monitor_window
                        && self.current_id.is_none()
                        && self.current.calls.is_empty()
                        && self.current.repeats.is_empty(),
                    "YST unterminated structured source"
                );
                self.halt = true;
            }

            Op::Native(name, raw) => {
                // 0.2xx scripts address layers, sounds and tasks by number:
                // NO/NO2/NO3 become the IDs "<n>" of the compiled modules.
                let raw = if self.id_layers()
                    && matches!(name.as_str(), "CG" | "CGEND" | "CGINFO" | "CGACT" | "SOUND" | "SOUNDINFO" | "SOUNDEND" | "TASK" | "TASKINFO" | "TASKEND" | "FILEACT" | "SAVE" | "LOAD")
                    && raw.contains("NO")
                {
                    number_ids(&raw)?
                } else {
                    raw
                };
                // Numbered sound, task and saved image IDs use an "ID.n" suffix.
                let raw = if self.id_layers()
                    && matches!(name.as_str(), "SOUND" | "SOUNDINFO" | "SOUNDEND" | "TASK" | "TASKINFO" | "TASKEND" | "SAVE" | "LOAD")
                    && raw.contains("IDNO")
                {
                    fold_idno(&raw)?
                } else {
                    raw
                };
                if global {
                    ensure!(
                        matches!(name.as_str(), "G_INT" | "G_FLT" | "G_STR"),
                        "unsupported YST global declaration {name}"
                    );
                }
                match name.as_str() {
                    "FLASH" | "FLASHINFO" | "FLASHEND" => self.flash_command(&name, &raw, host)?,
                    "CG" if self.id_layers() => self.cg_command(&raw, host)?,
                    "CGEND" if self.id_layers() => self.cg_end(&raw)?,
                    "CGINFO" if self.id_layers() => self.cg_info(&raw, host)?,
                    "CGACT" if self.id_layers() => self.cg_act(&raw, host)?,
                    "SAVE" if self.id_layers() => self.save_command(&raw, host)?,
                    "LOAD" if self.id_layers() => self.load_command(&raw, host)?,
                    "SAVEEND" if self.id_layers() => self.save_end(),
                    "FILEINFO" if self.id_layers() => self.file_info(&raw, host)?,
                    "FILEACT" if self.id_layers() => self.file_act(&raw, host)?,
                    "WINDOW" if self.id_layers() => self.window_command(&raw, host)?,
                    "WINDOWINFO" if self.id_layers() => self.window_info(&raw)?,
                    "WINDOWEND" if self.id_layers() => self.window_end(&raw)?,
                    "SYSTEM" if self.id_layers() => self.system_command(&raw)?,
                    "FONT" if self.id_layers() => self.font_command(&raw, host)?,
                    "FONTINFO" if self.id_layers() => self.font_info(&raw, host)?,
                    "TEXT" if self.id_layers() => self.text_command(&raw, host)?,
                    "RETURNCODE" if self.id_layers() => self.text_line_end(),
                    "TEXTINFO" if self.id_layers() => self.text_info(&raw)?,
                    "PRODUCT" if self.id_layers() => self.product(&raw, host)?,
                    "MATH3D" if self.id_layers() => self.math3d_command(&raw)?,
                    "MOVIE" if self.id_layers() => self.movie_command(&raw, host)?,
                    "MOVIEINFO" if self.id_layers() => self.movie_info(&raw, host)?,
                    "MOVIEEND" if self.id_layers() => self.movie_end(host)?,
                    "SOUND" if self.id_layers() => self.sound_command(&raw, host)?,
                    "SOUNDINFO" if self.id_layers() => self.sound_info(&raw, host)?,
                    "SOUNDEND" if self.id_layers() => self.sound_end(&raw, host)?,
                    "CG" => self.canvas_layer(&raw, host)?,
                    "CGACT" => self.canvas_edit(&raw, host, at)?,
                    "CGINFO" | "CGCOLOR" => {
                        ensure!(
                            self.current_id.is_none(),
                            "YST {name} in a background task is not supported"
                        );
                        self.canvas_info(syn::args(&raw)?, name == "CGCOLOR", host)?;
                    }
                    "CGEND" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["ID", "NO"])?;
                        let id = self.layer_id(&a, "NO", "ID")?;
                        self.layers.remove(&id);
                        self.dirty.insert(id);
                        self.dirty
                            .extend(self.layers.iter().filter_map(|(other, layer)| {
                                (layer.transition.rule == Some(id)).then_some(*other)
                            }));
                    }
                    "FILEINFO" | "SAVE" | "LOAD" => self.process_save(&name, &raw, host)?,
                    "TEXT" => self.text_mode(&raw)?,
                    "FONT" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["SIZE", "NAME", "COLOR"])?;
                        if a.contains_key("COLOR") {
                            let [_, r, g, b] = self.arg(&a, "COLOR", 0, 0xffffff)?.to_be_bytes();
                            self.text.color = [r, g, b, 255];
                        }
                        if a.contains_key("SIZE") {
                            self.text.size = self.arg(&a, "SIZE", 1, 128)?;
                        }
                        if let Some(name) = a.get("NAME") {
                            let name = syn::value(name);
                            ensure!(
                                !name.is_empty()
                                    && name.len() <= 128
                                    && !name.chars().any(char::is_control),
                                "YST font name"
                            );
                            // Original FONT NAME leaves the current face alone
                            // if that family is not installed.
                            if let Some(alias) = host.font_library(self.id)?.resolve_alias(name)? {
                                self.text.font = alias;
                            }
                        }
                    }
                    // ysv.ybn already declared a compiled project's globals.
                    "G_INT" | "G_FLT" | "G_STR"
                        if !global && self.program.as_ref().is_some_and(|p| p.compiled) => {}
                    "INT" | "G_INT" => self.assign(&raw, Some(false), global)?,
                    "FLT" | "G_FLT" => self.assign(&raw, Some(true), global)?,
                    "STR" | "G_STR" => self.assign_string(&raw, true, global)?,
                    "LET" => {
                        if raw.starts_with('$') {
                            self.assign_string(&raw, false, false)?;
                        } else {
                            self.assign(&raw, None, false)?;
                        }
                    }
                    "VARINFO" => self.var_info(&raw)?,
                    "VARACT" => self.var_act(&raw)?,
                    "TEXTINFO" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["CX", "CY", "LET"])?;
                        let axis = match (a.contains_key("CX"), a.contains_key("CY")) {
                            (true, false) => {
                                self.arg(&a, "CX", 1, 1)?;
                                0
                            }
                            (false, true) => {
                                self.arg(&a, "CY", 1, 1)?;
                                1
                            }
                            _ => bail!("unsupported YST TEXTINFO mode"),
                        };
                        // Compute the cursor only when the script asks for
                        // it. Use the same scoped face and advances as the
                        // shared simple text painter, before auto-return.
                        let page = &self.text.source_text;
                        let line = page.rsplit('\n').next().unwrap_or_default();
                        let metrics = host.text_measurement(self.id)?.measure_simple(
                            &self.text.font,
                            self.text.size as f32,
                            line,
                        )?;
                        let value = if axis == 0 {
                            metrics.advance
                        } else {
                            metrics.line_height
                                * page.bytes().filter(|c| *c == b'\n').count() as f32
                        };
                        self.write(
                            Self::variable(a.get("LET").context("missing YST TEXTINFO output")?)?,
                            f64::from(value.round()),
                            None,
                            false,
                        )?;
                    }
                    "TASK" if self.id_layers() => self.compiled_task(&raw)?,
                    "TASKINFO" if self.id_layers() => self.compiled_task_info(&raw)?,
                    "TASKEND" if self.id_layers() => self.compiled_task_end(&raw)?,
                    "TASK" => self.start_task(&raw)?,
                    "TASKINFO" => self.task_info(&raw)?,
                    "MENU" => self.menu(&raw)?,
                    "WINDOW" => {
                        let a = syn::args(&raw)?;
                        if self.monitor_window && a.contains_key("Z") {
                            only(&a, &["NO", "Z"])?;
                            self.arg(&a, "NO", 0, 0)?;
                            host.request_game_window_topmost(
                                self.id,
                                self.arg(&a, "Z", 0, 1)? == 1,
                            )?;
                            return Ok(());
                        }
                        if self.monitor_window && a.contains_key("CLOSEMODE") {
                            only(&a, &["NO", "CLOSEMODE"])?;
                            self.arg(&a, "NO", 0, 0)?;
                            self.arg(&a, "CLOSEMODE", 2, 2)?;
                            self.monitor_immediate_close = true;
                            // This standalone VM does not claim platform close
                            // requests: the existing native owner closes without
                            // creating a game-confirmation prompt.
                            return Ok(());
                        }
                        only(&a, &["NO", "MENUID"])?;
                        self.arg(&a, "NO", 0, 0)?;
                        ensure!(
                            syn::value(a.get("MENUID").context("missing YST MENUID")?) == ":/M0",
                            "unsupported YST menu bank"
                        );
                        self.menus
                            .show(host, self.id, self.config.canvas, &self.text.font)?;
                    }
                    "WINDOWINFO" => {
                        ensure!(
                            self.monitor_window,
                            "YST WINDOWINFO requires a native monitor profile"
                        );
                        let a = syn::args(&raw)?;
                        only(&a, &["NO", "SX", "SY", "LET"])?;
                        self.arg(&a, "NO", 0, 0)?;
                        let edge = match (a.contains_key("SX"), a.contains_key("SY")) {
                            (true, false) => {
                                self.arg(&a, "SX", 1, 1)?;
                                0
                            }
                            (false, true) => {
                                self.arg(&a, "SY", 1, 1)?;
                                1
                            }
                            _ => bail!("unsupported YST window geometry request"),
                        };
                        self.write(
                            Self::variable(a.get("LET").context("missing YST WINDOWINFO output")?)?,
                            f64::from(self.config.canvas[edge]),
                            None,
                            false,
                        )?;
                    }
                    "IF" => {
                        if self.n(&raw)? == 0. {
                            self.current.pc = self.select_else(at)?;
                        }
                    }
                    "ELSE" => self.current.pc = self.program.as_ref().unwrap().pairs[&at],
                    "IFEND" => ensure!(raw.is_empty(), "unexpected YST IFEND arguments"),
                    "IFCONTINUE" => {
                        ensure!(raw.is_empty(), "unsupported YST IFCONTINUE operands");
                        self.current.pc = self.program.as_ref().unwrap().if_continue[&at];
                    }
                    "GO" | "GOSUB" => {
                        let a = syn::args(&raw)?;
                        if name == "GO" {
                            only(&a, &["#"])?;
                        }
                        let target = self.label_target(a.get("#").context("missing YST label")?)?;
                        if std::env::var_os("CRYSIRROR_YURIS_TRACE_LABELS").is_some() {
                            eprintln!("yuris {name} {target} task {:?} t={}", self.current_id, self.now);
                        }
                        let pc = *self
                            .program
                            .as_ref()
                            .unwrap()
                            .labels
                            .get(&target)
                            .with_context(|| format!("unknown YST label {target}"))?;
                        if name == "GOSUB" {
                            ensure!(self.current.calls.len() < 32, "YST call nesting");
                            let params = Params::read(self, &a, 'P', &["#"])?;
                            self.current.calls.push(CallFrame { return_pc: self.current.pc, params });
                        } else {
                            while self.current.repeats.last().is_some_and(|r| {
                                r.call_depth == self.current.calls.len()
                                    && (pc < r.start || pc > r.end)
                            }) {
                                self.current.repeats.pop();
                            }
                        }
                        self.current.pc = pc;
                    }
                    "RETURN" => {
                        let a = syn::args(&raw)?;
                        let returned = Params::read(self, &a, 'R', &[])?;
                        if let Some(frame) = self.current.calls.pop() {
                            self.current.returned = returned;
                            self.current
                                .repeats
                                .retain(|r| r.call_depth <= self.current.calls.len());
                            self.current.pc = frame.return_pc;
                        } else if self.current_id.is_some() && a.is_empty() {
                            self.current.done = true;
                        } else {
                            bail!("YST RETURN outside GOSUB");
                        }
                    }
                    "LOOP" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["SET"])?;
                        let end = self.program.as_ref().unwrap().loop_end[&at];
                        let count = a
                            .get("SET")
                            .map(|n| self.integer(n, -1, 65_535))
                            .transpose()?
                            .filter(|n| *n >= 0)
                            .map(|n| n as u32);
                        if count == Some(0) {
                            self.current.pc = end + 1;
                        } else {
                            ensure!(self.current.repeats.len() < 16, "YST loop nesting");
                            self.current.repeats.push(Repeat {
                                start: at,
                                end,
                                call_depth: self.current.calls.len(),
                                counter: 1,
                                count,
                            });
                        }
                    }
                    "LOOPEND" => {
                        let r = self
                            .current
                            .repeats
                            .last_mut()
                            .context("YST LOOPEND outside active loop")?;
                        ensure!(r.end == at && raw.is_empty(), "invalid YST LOOPEND");
                        if r.count == Some(r.counter) {
                            self.current.repeats.pop();
                        } else {
                            r.counter = r
                                .counter
                                .checked_add(1)
                                .context("YST loop counter overflow")?;
                            self.current.pc = r.start + 1;
                        }
                    }
                    "LOOPCONTINUE" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["LV"])?;
                        let n = a
                            .get("LV")
                            .map(|n| self.integer(n, 1, 64))
                            .transpose()?
                            .unwrap_or(1) as usize;
                        ensure!(
                            self.current.repeats.len() >= n,
                            "YST LOOPCONTINUE outside active loop"
                        );
                        let keep = self.current.repeats.len() - n + 1;
                        ensure!(
                            self.current.repeats[keep - 1].call_depth == self.current.calls.len(),
                            "YST LOOPCONTINUE crosses a GOSUB boundary"
                        );
                        self.current.repeats.truncate(keep);
                        // The LOOPEND itself counts the iteration.
                        self.current.pc = self.current.repeats[keep - 1].end;
                    }
                    "IFBREAK" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["LV"])?;
                        let n = a
                            .get("LV")
                            .map(|n| self.integer(n, 1, 64))
                            .transpose()?
                            .unwrap_or(1) as usize;
                        let end = self.program.as_ref().unwrap().if_break.get(&at)
                            .and_then(|levels| levels.get(n - 1))
                            .copied()
                            .context("YST IFBREAK level outside enclosing IF blocks")?;
                        self.current.pc = end + 1;
                    }
                    // Compiled projects declare global, static and folder
                    // variables in ysv.ybn; the 0.495 engine runs these, and
                    // the debug/label/text-prefix stubs, as no-ops.
                    "S_INT" | "S_FLT" | "S_STR" | "F_INT" | "F_FLT" | "F_STR" | "G_INT2"
                    | "G_INT3" | "G_INT4" | "G_FLT2" | "G_FLT3" | "G_FLT4" | "G_STR2"
                    | "G_STR3" | "G_STR4" | "IFBLEND" | "DEBUGLIST" | "PREP" | "LABEL"
                    | "RETURNBREAK"
                        if self.program.as_ref().is_some_and(|p| p.compiled) => {}
                    "ERROR" => {
                        // Per-command error-report switches; reporting is
                        // CrySirror's, so only their names are validated.
                        let a = syn::args(&raw)?;
                        ensure!(
                            a.keys().all(|k| k.starts_with("COM_") || k == "MODE"),
                            "unsupported YST ERROR selector"
                        );
                    }
                    "LABELINFO" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["#", "EXIST", "LET"])?;
                        ensure!(a.get("EXIST").is_some_and(|v| v == "1"), "unsupported YST LABELINFO selector");
                        let label = self.label_target(a.get("#").context("missing YST LABELINFO label")?)?;
                        let exists = self.program.as_ref().unwrap().labels.contains_key(&label);
                        self.write_value(a.get("LET").context("missing YST LABELINFO LET")?, f64::from(u8::from(exists)))?;
                    }
                    "LOOPBREAK" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["LV"])?;
                        let n = a
                            .get("LV")
                            .map(|n| self.integer(n, 1, 16))
                            .transpose()?
                            .unwrap_or(1) as usize;
                        ensure!(
                            self.current.repeats.len() >= n,
                            "YST LOOPBREAK outside active loop"
                        );
                        let len = self.current.repeats.len() - n;
                        ensure!(
                            self.current.repeats[len].call_depth == self.current.calls.len(),
                            "YST LOOPBREAK crosses a GOSUB boundary"
                        );
                        self.current.pc = self.current.repeats[len].end + 1;
                        self.current.repeats.truncate(len);
                    }
                    "MATH" => self.math(host, &raw, at)?,
                    "WAIT" => {
                        let a = syn::args(&raw)?;
                        let timed = self.id_layers() && a.contains_key("TIME");
                        if timed {
                            // 0.5xx `WAIT[TIME=ms]`.
                            only(&a, &["TIME"])?;
                            let ms = self.value(a.get("TIME").unwrap())?.int().max(0) as u64;
                            if self.current_id.is_none() {
                                self.controls_next = true;
                            }
                            self.current.wait_us = Some(self.now.saturating_add(ms).saturating_mul(1000));
                        } else {
                            only(&a, &["FRAME"])?;
                        }
                        let n = if timed { 0 } else { self.arg(&a, "FRAME", 0, i32::MAX)? as u64 };
                        self.wait_frames(n);
                    }
                    "FPS" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["SET", "SKIP"])?;
                        self.fps = self.arg(&a, "SET", 1, 1000)? as u32;
                        self.current.wait_cursor_us = None;
                        if let Some(s) = a.get("SKIP") {
                            self.integer(s, 0, 1)?;
                        }
                    }
                    "MOUSE" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["MODE", "TIME", "X", "Y", "MOVE", "CLICK", "WHEEL", "CURSOR", "ID", "HX", "HY"])?;
                        let mut ui = Vec::new();
                        if a.contains_key("MODE") {
                            // 1 hides the cursor after keyboard input for TIME ms
                            // and shows it on mouse input; it starts visible.
                            let mode = self.arg(&a, "MODE", 0, 2)?;
                            ui.push(json!({"op":"set_cursor_visible", "visible": mode != 0}));
                        }
                        if let Some(t) = a.get("TIME") {
                            self.integer(t, 0, 3_600_000)?;
                        }
                        for key in ["MOVE", "CLICK", "WHEEL"] {
                            if a.contains_key(key) {
                                self.arg(&a, key, 0, 1)?;
                            }
                        }
                        if a.contains_key("X") || a.contains_key("Y") {
                            let x = a.get("X").map(|v| self.integer(v, -65_536, 65_536)).transpose()?.unwrap_or(self.pointer.point[0]);
                            let y = a.get("Y").map(|v| self.integer(v, -65_536, 65_536)).transpose()?.unwrap_or(self.pointer.point[1]);
                            ui.push(json!({"op":"warp_pointer","position":[x,y]}));
                        }
                        if a.contains_key("CURSOR") {
                            let shape = match self.arg(&a, "CURSOR", 0, 13)? {
                                1 => "text",
                                2 => "wait",
                                3 => "crosshair",
                                5 => "nwse_resize",
                                6 => "nesw_resize",
                                7 => "ew_resize",
                                8 => "ns_resize",
                                9 => "move",
                                10 => "not_allowed",
                                11 => "pointer",
                                12 => "progress",
                                13 => "help",
                                // 0 arrow; 4 (up arrow) has no platform-neutral shape.
                                _ => "default",
                            };
                            ui.push(json!({"op":"set_cursor","cursor":{"kind":"standard","shape":shape}}));
                        }
                        // 0.5xx custom cursor images (ID/HX/HY) keep the standard arrow.
                        if !ui.is_empty() {
                            host.submit_engine(self.id, 1, &serde_json::to_vec(&json!({"ui": ui}))?)?;
                        }
                    }
                    "INPUT" => {
                        let a = syn::args(&raw)?;
                        only(&a, &["PAD", "MOUSE", "KEY"])?;
                        self.input = 0;
                        self.mouse_enabled = self.arg(&a, "MOUSE", 0, 1)? != 0;
                        if self.mouse_enabled {
                            self.input |= buttons::MOUSE_LEFT;
                        }
                        self.keyboard_enabled = self.arg(&a, "KEY", 0, 1)? != 0;
                        if self.keyboard_enabled {
                            self.input |= buttons::ENTER | buttons::SPACE;
                        }
                        self.controller_enabled = self.arg(&a, "PAD", 0, 1)? != 0;
                    }
                    "DIALOG" => self.dialog(&raw, host)?,
                    "END" => {
                        ensure!(raw.is_empty(), "unexpected YST END arguments");
                        self.halt = true;
                    }
                    other if self.id_layers() && self.misc_command(other, &raw, host)? => {}
                    _ => bail!("unsupported standalone YST command {name}"),
                }
            }
        }
        Ok(())
    }
}

fn only(fields: &syn::Args, valid: &[&str]) -> Result<()> {
    if let Some(k) = fields.keys().find(|k| !valid.contains(&k.as_str())) {
        bail!("unsupported YST argument {k}");
    }
    Ok(())
}
const ADVANCE: u64 = buttons::MOUSE_LEFT | buttons::ENTER | buttons::SPACE;

fn error(e: anyhow::Error) -> Error {
    Error::Io(format!("{e:#}"))
}

impl syn::Scope for Runtime {
    fn number(&self, name: &str, index: &[i64]) -> Result<syn::Value> {
        self.number_var(name, index)
    }
    fn string(&self, name: &str, index: &[i64]) -> Result<Vec<u8>> {
        self.string_var(name, index)
    }
    /// A `&@X` / `&$X(i…)` handle: the engine's (variable slot << 32 |
    /// element) form, with slots allocated per referenced variable, so
    /// natives that take a handle address consecutive elements from it.
    fn reference(&self, sigil: char, name: &str, index: &[i64]) -> Result<i64> {
        let key = format!("{sigil}{name}");
        let dims = match sigil {
            '$' => self.string_array(name).map(|(_, d)| d.clone()),
            _ => self.numeric_array(name).map(|a| a.dims.clone()),
        };
        let flat = match dims {
            Some(dims) if !index.is_empty() => {
                let selector = index.iter().map(|i| usize::try_from(*i)).collect::<Result<Vec<_>, _>>()?;
                flat_index(&dims, &selector).with_context(|| format!("YU-RIS reference {sigil}{name}{index:?} out of bounds"))?
            }
            _ => 0,
        };
        let mut refs = self.references.borrow_mut();
        let at = match refs.iter().position(|r| *r == key) {
            Some(at) => at,
            None => {
                ensure!(refs.len() < 65_536, "YST reference budget");
                refs.push(key);
                refs.len() - 1
            }
        };
        Ok(((at as i64 + 1) << 32) | flat as i64)
    }
}

impl Runtime {
    /// The variable and element addressed by a reference handle.
    fn dereference(&self, handle: i64) -> Result<(char, String, usize)> {
        let refs = self.references.borrow();
        let key = usize::try_from(handle >> 32).ok().and_then(|i| i.checked_sub(1)).and_then(|i| refs.get(i)).with_context(|| format!("invalid YU-RIS reference handle {handle:#x}"))?;
        let mut chars = key.chars();
        let sigil = chars.next().unwrap();
        Ok((sigil, chars.as_str().to_owned(), (handle & 0xffff_ffff) as usize))
    }
}

impl VmAdapter for Runtime {
    fn engine_id(&self) -> &'static str {
        YST_ENGINE_ID
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn native_monitor_boot_requested(&self) -> bool {
        self.config.canvas == [0, 0] || self.monitor_window
    }
    fn preparation_pending(&self) -> bool {
        self.program.is_none()
    }
    fn step(
        &mut self,
        h: &mut dyn HostServices,
        i: InputFrame,
        b: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.program.is_none() {
            self.boot(h).map_err(error)?;
            return Ok(VmYield::BudgetExhausted);
        }
        if self.config.canvas == [0, 0] {
            self.config.canvas = h.request_monitor_sized_canvas(self.id)?;
            self.monitor_window = true;
            // Request commits at the runtime frame boundary, before any script
            // consumes logical geometry or renders the first frame.
            return Ok(VmYield::BudgetExhausted);
        }
        self.run(h, i, b).map_err(error)
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("standalone YST snapshot"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("standalone YST restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let visible = self.text.reveal.map_or(self.text.content.len(), |r| {
            glyph_prefix(&self.text.content, &mut (r.before + r.visible))
        });
        #[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
        let flash = self.flash.as_ref().map(|film| json!({"rect":film.rect,"current":film.player.position.frame,
            "total":film.player.total_frames(),"playing":film.player.position.playing,"published":film.shown}));
        #[cfg(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32"))]
        let flash = json!(null);
        serde_json::to_vec(&json!({"scope":"yst_loose","flash":flash,"path":self.current.last,"line":self.current.line,"dialogue":&self.text.content[..visible],"text_revealing":self.text.reveal.is_some(),"canvas":self.config.canvas,
            "native_monitor_window":self.monitor_window,"native_immediate_close":self.monitor_immediate_close,
            "pc":self.current.pc,"coverage_pending":self.coverage.pending(),"waiting_for_input":self.current.click,"halted":self.halt,"loops":self.current.repeats.len()})).unwrap_or_default()
    }
}

#[cfg(test)]
mod branch_tests {
    use super::*;

    #[test]
    fn local_clock_uses_authored_index_fields_not_deterministic_frame_time() {
        let sample = CivilTime::from_unix_ms(ClientId(1), 23_402_123, -8 * 3600).unwrap();
        assert_eq!(
            [
                sample.month,
                sample.day,
                sample.hour,
                sample.minute,
                sample.second
            ],
            [12, 31, 22, 30, 2]
        );
        for (index, expected) in [(1, 12), (2, 31), (4, 22), (5, 30), (6, 2)] {
            assert_eq!(Runtime::civil_field(sample, index).unwrap(), expected);
        }
        assert!(Runtime::civil_field(sample, 8).is_err());
    }

    #[test]
    fn resuming_a_parked_earlier_task_cannot_overtake_the_text_reader() {
        let mut rt = Runtime::new(ClientId(1), YstConfig {
            scripts: vec![], canvas: [800, 600], sound: false, compiled: Some("ysbin".into()),
        });
        rt.program = Some(Program { compiled: true, release: 220, ..Default::default() });
        rt.fps = 60;
        rt.now = 25_792;
        rt.current_id = Some(TaskId::Name("READER".into()));
        rt.current.priority = 50_000;
        let id = TaskId::Name("SPEAKER".into());
        rt.tasks.insert(id.clone(), Fiber {
            priority: 500_000, disabled: true, wait_us: Some(24_000_000), ..Default::default()
        });
        rt.compiled_task(r#"ID="speaker" E=1"#).unwrap();
        rt.wait_frames(1);
        let wake = rt.tasks[&id].wait_us.unwrap();
        assert_eq!(Some(wake), rt.current.wait_us);
        let due = wake - 500_000 / 60;
        assert!(25_808_000 < due && due <= 25_824_000);

        let task = rt.tasks.get_mut(&id).unwrap();
        task.disabled = true;
        task.wait_us = Some(28_000_000);
        rt.compiled_task(r#"ID="speaker" E=1"#).unwrap();
        assert_eq!(rt.tasks[&id].wait_us, Some(28_000_000));
        let task = rt.tasks.get_mut(&id).unwrap();
        task.disabled = true;
        task.priority = 1;
        task.wait_us = None;
        rt.compiled_task(r#"ID="speaker" E=1"#).unwrap();
        assert_eq!(rt.tasks[&id].wait_us, None);
    }

    #[test]
    fn task_root_parameters_are_distinct_from_nested_calls_in_238() {
        let mut rt = Runtime::new(ClientId(1), YstConfig {
            scripts: vec![], canvas: [800, 600], sound: false, compiled: Some("ysbin".into()),
        });
        rt.program = Some(Program { compiled: true, release: 238, ..Default::default() });
        assert_eq!(rt.number_var("_PINT", &[2]).unwrap().int(), 0);
        assert!(rt.string_var("_PSTR", &[1]).unwrap().is_empty());
        let mut frame = CallFrame::default();
        frame.params.ints[1] = 9;
        frame.params.strings[0] = "inner".into();
        rt.current.calls.push(frame);
        assert_eq!(rt.number_var("_PINT", &[2]).unwrap().int(), 9);
        assert_eq!(rt.string_var("_PSTR", &[1]).unwrap(), b"inner");
        rt.current.calls.pop();
        assert_eq!(rt.number_var("_PINT", &[2]).unwrap().int(), 0);
    }

    #[test]
    fn manual_line_lifetime_follows_compiler_generation() {
        for release in [220, 225, 238, 480, 555] {
            let mut rt = Runtime::new(ClientId(1), YstConfig {
                scripts: vec![], canvas: [800, 600], sound: false, compiled: Some("ysbin".into()),
            });
            rt.program = Some(Program { compiled: true, release, ..Default::default() });
            rt.text_output.auto = false;
            rt.text_word("前").unwrap();
            rt.text_line_end();
            assert_eq!(rt.text_output.text, "前");
            assert_eq!(rt.text_output.entries.len(), 2);
            rt.text_clear();
            rt.text_word("次").unwrap();
            assert_eq!(rt.text_output.text, "次", "release {release}");
            assert_eq!(rt.text_output.entries.len(), 1);
        }
    }

    #[test]
    fn native_transition_zero_precision_uses_a_fade_not_rule_coverage() {
        let mut t = LayerTransition {
            phase: 128,
            precision: 0,
            rule: Some(101),
        };
        assert_eq!(t.render_opacity(256), 127);
        assert_eq!(t.render_opacity(128), 63);
        t.precision = 16;
        assert_eq!(t.render_opacity(256), 255);
        assert_eq!(t.render_opacity(128), 127);
    }

    #[test]
    fn native_else_chain_selects_first_truth_and_does_not_enter_later_alternatives() {
        let mut p = Program::default();
        p.add(YST_SYSTEM_SOURCE, "#SYSTEM_START\nIF[0]\nA\nELSE[0]\nB\nELSE[1]\nC\nELSE[@NO_SUCH_VAR]\nD\nELSE[]\nE\nIFEND[]\nEND[]").unwrap();
        p.link("SYSTEM_START").unwrap();
        assert_eq!(p.pairs[&3], 12);
        assert_eq!(p.pairs[&5], 12);
        let mut rt = Runtime::new(
            ClientId(1),
            YstConfig {
                scripts: vec![],
                canvas: [640, 480],
                sound: true,
                compiled: None,
            },
        );
        rt.program = Some(p);
        assert_eq!(rt.select_else(1).unwrap(), 6);
    }

    #[test]
    fn native_else_chain_rejects_conditional_branch_after_unconditional_else() {
        let mut p = Program::default();
        p.add(
            YST_SYSTEM_SOURCE,
            "#SYSTEM_START\nIF[0]\nELSE[]\nELSE[1]\nIFEND[]",
        )
        .unwrap();
        assert!(p.link("SYSTEM_START").is_err());
    }
}

/// Rewrite `NO=e`, `NO2=e`, `NO3=e` to `ID=$(e)`, … when no ID is given.
fn number_ids(raw: &str) -> Result<String> {
    let mut a = syn::args(raw)?;
    let mut changed = false;
    // 0.2xx also numbers mask and texture layers (MNO, TNO).
    for (no, id, idno) in [("NO", "ID", "IDNO"), ("NO2", "ID2", "IDNO2"), ("NO3", "ID3", "IDNO3"), ("MNO", "MID", "MIDNO"), ("TNO", "TID", "TIDNO")] {
        let Some(v) = a.remove(no) else { continue };
        changed = true;
        if a.contains_key(id) {
            // With an ID, NO numbers it like the later IDNO ("ID.n").
            a.insert(idno.to_owned(), v);
        } else {
            a.insert(id.to_owned(), format!("$({v})"));
        }
    }
    if !changed {
        return Ok(raw.to_owned());
    }
    Ok(a.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "))
}

/// `ID=x IDNO=n` → `ID=x + "." + $(n)` for commands without IDNO support.
fn fold_idno(raw: &str) -> Result<String> {
    let mut a = syn::args(raw)?;
    let (Some(no), Some(id)) = (a.remove("IDNO"), a.get("ID").cloned()) else { return Ok(raw.to_owned()) };
    let id = id.trim();
    let id = if id.starts_with(['"', '\'', '`', '$', '(']) { id.to_owned() } else { format!("\"{id}\"") };
    a.insert("ID".into(), format!("{id} + \".\" + $({no})"));
    Ok(a.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "))
}
