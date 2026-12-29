// SPDX-License-Identifier: MPL-2.0
//! `PRODUCT[COM=n]`: the commercial builds' numbered native helpers.
//! Behaviour follows the release program's dispatcher (see
//! `docs/yuris/product.md`); arguments are `PINT…` numbers, `PSTR…`
//! strings and `LET`. Reference arguments are `&@X` / `&$X(i)` handles
//! (`Runtime::reference`); out-of-range element writes are dropped, as in
//! the engine's element writers.
use super::{Runtime, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::HostServices,
};

/// `COM=1`: the build's product interface revision.
const PRODUCT_REVISION: i64 = 502;
/// Drop-file / package enumeration capacity (engine table of 0x2000).
const DROP_FILES: usize = 0x2000;
/// `COM=34` free space reported for the save volume. The host exposes no
/// volume query; scripts only compare it against a save-size threshold.
const FREE_BYTES: i64 = 1 << 40;

/// Lexer token classes written by `COM=22` (release program constants).
mod token {
    pub const END: i64 = 0;
    pub const INCREMENT: i64 = 0x0b;
    pub const ADD_ASSIGN: i64 = 0x0c;
    pub const OTHER: i64 = 0x10;
    pub const STRING: i64 = 0x1f;
    pub const WORD: i64 = 0x20;
    pub const BACKSLASH: i64 = 0x33;
    pub const OPEN: i64 = 0x34;
    pub const CLOSE: i64 = 0x35;
    pub const COMMA: i64 = 0x36;
    pub const AT: i64 = 0x37;
    pub const DOLLAR: i64 = 0x38;
    pub const HASH: i64 = 0x39;
}

/// One scenario-line token: class and source bytes.
#[derive(Debug, PartialEq)]
pub(super) struct Token {
    pub class: i64,
    pub text: Vec<u8>,
}

fn lead(b: u8) -> bool {
    (0x81..=0x9f).contains(&b) || (0xe0..=0xfc).contains(&b)
}
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'/' || lead(b)
}

/// The `COM=22` scenario-line lexer, ported state for state from the
/// release program. `comment` carries an open `/* … */` across lines.
/// Tokens that end at the line end without a delimiter are not emitted,
/// and a closing `*/` stores its text in the next slot without counting
/// it (`Ok((tokens, ghost))`), exactly as the engine does.
pub(super) fn lex(line: &[u8], comment: &mut bool) -> (Vec<Token>, Option<Vec<u8>>) {
    #[derive(PartialEq, Clone, Copy)]
    enum S {
        Start,
        Str,
        Space,
        Tab,
        Word,
        Comment,
    }
    let mut out = Vec::new();
    let mut ghost = None;
    let mut s = if *comment { S::Comment } else { S::Start };
    let (mut i, mut start) = (0usize, 0usize);
    let at = |i: usize| line.get(i).copied().unwrap_or(0);
    let step = |i: usize| if lead(at(i)) { 2 } else { 1 };
    let mut emit = |class, text: &[u8]| out.push(Token { class, text: text.to_vec() });
    while i < line.len() {
        let (c, next) = (at(i), at(i + 1));
        match s {
            S::Str => {
                if c == b'"' || c == b'\r' {
                    emit(token::STRING, &line[start..(i + 1).min(line.len())]);
                    i += step(i);
                    start = i;
                    s = S::Start;
                } else {
                    i += 1;
                }
                continue;
            }
            S::Space | S::Tab => {
                if c == if s == S::Space { b' ' } else { b'\t' } {
                    i += 1;
                    continue;
                }
                start = i;
                s = S::Start;
            }
            S::Word => {
                if word(c) {
                    i += step(i);
                    continue;
                }
                emit(token::WORD, &line[start..i]);
                start = i;
                s = S::Start;
            }
            S::Comment => {
                if c == b'*' && next == b'/' {
                    ghost = Some(line[start..(i + 2).min(line.len())].to_vec());
                    i += 2;
                    start = i;
                    s = S::Start;
                    *comment = false;
                } else if c == b'\r' {
                    emit(token::END, b"\r");
                    i += 1;
                } else {
                    i += 1;
                }
                continue;
            }
            S::Start => {}
        }
        // Start state.
        if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'.' {
            i += 1;
            s = S::Word;
            continue;
        }
        if lead(c) {
            i += 2;
            s = S::Word;
            continue;
        }
        let symbol = |c: u8| match c {
            b'\\' => Some(token::BACKSLASH),
            b'(' => Some(token::OPEN),
            b')' => Some(token::CLOSE),
            b',' => Some(token::COMMA),
            b'@' => Some(token::AT),
            b'$' => Some(token::DOLLAR),
            _ => None,
        };
        match c {
            b'"' => {
                i += 1;
                s = S::Str;
            }
            b' ' => {
                i += 1;
                s = S::Space;
            }
            b'\t' => {
                i += 1;
                s = S::Tab;
            }
            b'/' if next == b'/' => {
                emit(token::END, b"\r");
                return (out, ghost);
            }
            b'/' if next == b'*' => {
                i += 1;
                *comment = true;
                s = S::Comment;
            }
            _ if symbol(c).is_some() => {
                emit(symbol(c).unwrap(), &[c]);
                i += 1;
                start = i;
            }
            b'#' => {
                emit(token::HASH, b"#");
                i += if next == b'=' { 2 } else { 1 };
                start = i;
            }
            // The release program tests `+` as the first byte of all five
            // compound operators, so `-=`, `*=` and `/=` never match.
            b'+' if next == b'+' => {
                emit(token::INCREMENT, b"++");
                i += 2;
                start = i;
            }
            b'+' if next == b'=' => {
                emit(token::ADD_ASSIGN, b"+=");
                i += 2;
                start = i;
            }
            b';' => {
                i += 1;
                start = i;
            }
            _ => {
                emit(token::OTHER, &line[start..(i + 1).min(line.len())]);
                i += step(i);
                start = i;
            }
        }
    }
    (out, ghost)
}

impl Runtime {
    pub(super) fn handle_string(&self, handle: i64, offset: usize) -> Result<Option<String>> {
        let (sigil, name, at) = self.dereference(handle)?;
        ensure!(sigil == '$', "PRODUCT string reference to {sigil}{name}");
        Ok(match self.string_array(&name) {
            Some((a, _)) => a.get(at + offset).cloned(),
            None if at + offset == 0 => Some(super::source::decode_bytes(&self.string_var(&name, &[])?)),
            None => None,
        })
    }
    fn handle_set_string(&mut self, handle: i64, offset: usize, value: String) -> Result<()> {
        let (sigil, name, at) = self.dereference(handle)?;
        ensure!(sigil == '$', "PRODUCT string reference to {sigil}{name}");
        match self.string_array_mut(&name) {
            Some((a, _)) if at + offset < a.len => a.set(at + offset, value),
            Some(_) => Ok(()),
            None if at + offset == 0 => self.store_string(&format!("${name}"), value, false, false),
            None => Ok(()),
        }
    }
    fn handle_number(&self, handle: i64) -> Result<i64> {
        let (sigil, name, at) = self.dereference(handle)?;
        ensure!(sigil == '@', "PRODUCT number reference to {sigil}{name}");
        Ok(match self.numeric_array(&name) {
            Some(a) => a.get(at).map_or(0, |v| v.int()),
            None => self.number_var(&name, &[])?.int(),
        })
    }
    fn handle_set_number(&mut self, handle: i64, offset: usize, value: i64) -> Result<()> {
        let (sigil, name, at) = self.dereference(handle)?;
        ensure!(sigil == '@', "PRODUCT number reference to {sigil}{name}");
        match self.numeric_array_mut(&name) {
            Some(a) if at + offset < a.len => a.set(at + offset, syn::Value::Int(value)),
            Some(_) => Ok(()),
            None if at + offset == 0 => self.store_number(&format!("@{name}"), syn::Value::Int(value)),
            None => Ok(()),
        }
    }

    /// `yscfg.dat` (32 little-endian u32 fields beside the program),
    /// preferring the copy written to the save namespace.
    fn product_config(&self, host: &mut dyn HostServices) -> Result<Vec<u8>> {
        let storage = host.storage(self.id)?;
        for mount in [Mount::Save, Mount::Asset] {
            if storage.metadata(mount, "yscfg.dat")?.is_some_and(|m| !m.is_directory) {
                let mut b = storage.read(&VfsPath::new(mount, "yscfg.dat")?)?;
                b.resize(128, 0);
                return Ok(b);
            }
        }
        bail!("PRODUCT needs yscfg.dat beside the program")
    }

    /// Mounted packages in mount order (base packages, then updates).
    fn product_packages(&self, host: &mut dyn HostServices) -> Result<Vec<String>> {
        let storage = host.storage(self.id)?;
        let mut out = Vec::new();
        for dir in ["", "pac"] {
            let Ok(names) = storage.list(Mount::Asset, dir) else { continue };
            for n in names {
                if n.to_ascii_lowercase().ends_with(".ypf") {
                    out.push(if dir.is_empty() { n } else { format!("{dir}/{n}") });
                }
            }
        }
        let update = |n: &str| {
            let n = n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase();
            n.strip_prefix("update").and_then(|r| r.strip_suffix(".ypf")).and_then(|d| d.parse::<u8>().ok())
        };
        out.sort_by_key(|n| (update(n), n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase()));
        Ok(out)
    }

    /// Entry names of one package in table order (cached).
    fn product_package_index(&mut self, host: &mut dyn HostServices, package: &str) -> Result<std::sync::Arc<Vec<String>>> {
        if let Some(index) = self.package_index.get(package) {
            return Ok(index.clone());
        }
        let storage = host.storage(self.id)?;
        let reader = storage.open_read(&VfsPath::new(Mount::Asset, package)?)?;
        let format = crysirror_formats_arc::legacy_archive("yuris/ypf").context("YU-RIS YPF format unavailable")?;
        let cx = crysirror_resource::DecodeContext::new(self.id);
        // Files named `.ypf` that are not packages (SPIN's op.ypf is a
        // video) are not mounted by the engine or the detector.
        let index = match format.open(reader, &cx) {
            Ok(archive) => archive.entries().iter().map(|e| e.path.replace('/', "\\")).collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        let index = std::sync::Arc::new(index);
        self.package_index.insert(package.to_owned(), index.clone());
        Ok(index)
    }

    pub(super) fn product(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let com = self.value(a.get("COM").context("PRODUCT needs COM")?)?.int();
        let num = |rt: &Self, key: &str| -> Result<i64> { a.get(key).map(|v| rt.value(v).map(|v| v.int())).transpose().map(|v| v.unwrap_or(0)) };
        let text = |rt: &Self, key: &str| -> Result<String> { a.get(key).map(|v| rt.string_expr(v)).transpose().map(|v| v.unwrap_or_default()) };
        let let_number = |rt: &mut Self, value: i64| -> Result<()> {
            match a.get("LET") {
                Some(out) => rt.store_number(out, syn::Value::Int(value)),
                None => Ok(()),
            }
        };
        match com {
            1 => let_number(self, PRODUCT_REVISION)?,
            // Early dispatch (0x42e698) uses 10 for the same completion-
            // gated reset as the scenario wake. Later COM numbers overlap.
            10 if self.release() == 220 => self.text_clear(),
            _ if self.release() == 220 => return self.product_220(com, &a, host),
            12 => {
                let (from, to) = (text(self, "PSTR")?.replace('\\', "/"), text(self, "PSTR2")?.replace('\\', "/"));
                let (from, to) = (super::saves::file_path(&from)?, super::saves::file_path(&to)?);
                ensure!(to.mount() == Mount::Save, "PRODUCT COM=12 copy outside the save namespace");
                let storage = host.storage(self.id)?;
                // The engine returns -1 on a missing source; nothing reads it.
                if let Ok(bytes) = storage.read(&from) {
                    storage.write_atomic(&to, &bytes)?;
                }
            }
            15 => {
                let path = super::saves::file_path(&text(self, "PSTR")?.replace('\\', "/"))?;
                ensure!(path.mount() == Mount::Save, "PRODUCT COM=15 write outside the save namespace");
                let mut bytes = syn::cp932(&text(self, "PSTR2")?);
                bytes.extend_from_slice(b"\r\n");
                host.storage(self.id)?.write_atomic(&path, &bytes)?;
            }
            21 => {
                // Directory listing (`*.*`, `.`/`..` skipped); PSTR2 filters
                // by extension, PINT admits folders (listed with a `/`).
                let dir = text(self, "PSTR")?.replace('\\', "/");
                let ext = text(self, "PSTR2")?.to_ascii_lowercase();
                let folders = num(self, "PINT")? != 0;
                let path = super::saves::file_path(dir.trim_end_matches('/'))?;
                let storage = host.storage(self.id)?;
                let mut files = Vec::new();
                for n in storage.list(path.mount(), path.relative()).unwrap_or_default() {
                    let full = if path.relative().is_empty() { n.clone() } else { format!("{}/{n}", path.relative()) };
                    let is_dir = storage.metadata(path.mount(), &full)?.is_some_and(|m| m.is_directory);
                    if is_dir {
                        if folders {
                            files.push(format!("{n}/"));
                        }
                    } else if ext.is_empty() || n.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
                        files.push(n);
                    }
                    if files.len() == DROP_FILES {
                        break;
                    }
                }
                self.drop_files = files;
            }
            22 => {
                let line = syn::cp932(&text(self, "PSTR")?);
                let (texts, classes, state) = (num(self, "PINT")?, num(self, "PINT2")?, num(self, "PINT3")?);
                let mut comment = self.handle_number(state)? != 0;
                let (tokens, ghost) = lex(&line, &mut comment);
                let count = tokens.len();
                for (i, t) in tokens.into_iter().enumerate() {
                    self.handle_set_number(classes, i, t.class)?;
                    self.handle_set_string(texts, i, super::source::decode_bytes(&t.text))?;
                }
                if let Some(g) = ghost {
                    self.handle_set_string(texts, count, super::source::decode_bytes(&g))?;
                }
                self.handle_set_number(state, 0, i64::from(comment))?;
                let_number(self, count as i64)?;
            }
            23 => {
                // Element lengths (CP932 bytes) until the first empty one,
                // which is also written; LET counts the non-empty ones.
                let (strings, lengths) = (num(self, "PINT")?, num(self, "PINT2")?);
                let mut n = 0usize;
                loop {
                    let len = self.handle_string(strings, n)?.map_or(0, |s| syn::cp932(&s).len());
                    self.handle_set_number(lengths, n, len as i64)?;
                    if len == 0 {
                        break;
                    }
                    n += 1;
                    ensure!(n < 1 << 26, "PRODUCT COM=23 bound");
                }
                let_number(self, n as i64)?;
            }
            24 => {
                // Package entries whose first nine bytes match PSTR (case
                // folded), deduplicated, in package and table order.
                let prefix = text(self, "PSTR")?.replace('/', "\\").to_ascii_lowercase();
                let prefix: String = prefix.chars().take(9).collect();
                let mut files: Vec<String> = Vec::new();
                'packages: for package in self.product_packages(host)? {
                    for name in self.product_package_index(host, &package)?.iter() {
                        let folded = name.to_ascii_lowercase();
                        if folded.starts_with(&prefix) && !files.iter().any(|f| f.eq_ignore_ascii_case(name)) {
                            files.push(name.clone());
                            if files.len() == DROP_FILES {
                                break 'packages;
                            }
                        }
                    }
                }
                self.drop_files = files;
            }
            27 | 28 => self.product_flags.no_frame_wait = com == 27,
            29 => {
                // Packed release: a package carries ysbin/yscfg.ybn.
                let packed = host.storage(self.id)?.serving_container(&VfsPath::new(Mount::Asset, "ysbin/yscfg.ybn")?).is_some();
                let_number(self, i64::from(packed))?;
            }
            34 => let_number(self, FREE_BYTES)?,
            // Debug log open / append (release scripts gate them on _DEBUGMODE).
            51 => {}
            52 => {
                if std::env::var_os("CRYSIRROR_YURIS_TRACE_FILES").is_some() {
                    eprintln!("YU-RIS debuglog: {}", text(self, "PSTR")?);
                }
            }
            56 => {
                let cfg = self.product_config(host)?;
                let mode = u32::from_le_bytes(cfg[92..96].try_into().unwrap());
                let_number(self, i64::from(mode.min(3)))?;
            }
            57 => {
                let mut cfg = self.product_config(host)?;
                let mode = num(self, "PINT")?.clamp(0, 3) as u32;
                cfg[92..96].copy_from_slice(&mode.to_le_bytes());
                host.storage(self.id)?.write_atomic(&VfsPath::new(Mount::Save, "yscfg.dat")?, &cfg)?;
            }
            // Skip mode: the engine stops drawing layer updates.
            80 | 81 => self.product_flags.suspend_redraw = com == 80,
            // Pause YU-RIS clocks while the window is inactive.
            20011 | 20012 => self.product_flags.pause_inactive = com == 20011,
            20013 => self.clocks.pause(self.now),
            20014 => self.clocks.resume(self.now),
            20021 => let_number(self, 0)?,
            21031 => {
                if let Some(out) = a.get("LET") {
                    self.store_string(out, String::new(), false, false)?;
                }
            }
            // Debug-output line (release builds show nothing).
            2 => {}
            // Current-directory changes have no effect inside the
            // capability sandbox; focus messages need the edit control.
            32 | 33 => {}
            // ShowWindow(SW_HIDE / SW_SHOW) of the main window.
            100 | 110 => {
                let ui = serde_json::json!({"ui":[{"op":"set_window_minimized","minimized":com == 100}]});
                host.submit_engine(self.id, 1, &serde_json::to_vec(&ui)?)?;
            }
            // ShellExecute of a browser: only HTTP(S) URLs are opened.
            120 => {
                let url = text(self, "PSTR")?;
                if url.starts_with("http://") || url.starts_with("https://") {
                    self.begin_desktop(host, crysirror_core::service::DesktopRequest::OpenUrl { url }, None, super::misc::DesktopResult::Ignore)?;
                }
            }
            // Folder picker (title PSTR2); LET receives the folder or "".
            21000 => {
                let out = a.get("LET").context("PRODUCT COM=21000 needs LET")?.clone();
                let title = text(self, "PSTR2")?;
                let request = crysirror_core::service::DesktopRequest::FileDialog {
                    kind: crysirror_core::service::DesktopDialogKind::Folder,
                    title,
                    initial: None,
                    initial_special: None,
                    default_name: String::new(),
                    filters: Vec::new(),
                };
                self.begin_desktop(host, request, Some(out), super::misc::DesktopResult::Folder)?;
            }
            // `0x4595d8`: the `IDD_YSC` comment box, its edit field
            // initialised with PSTR; OK copies the text (read back by
            // COM=10205) and LET receives the box result (1 = OK). The
            // shared input box offers OK only (no Cancel button).
            10201 => {
                anyhow::ensure!(self.dialog.is_none(), "YU-RIS dialog already open");
                let initial = text(self, "PSTR")?;
                let destination = a.get("LET").map(|v| Self::variable(v)).transpose()?;
                super::Dialog::open_input(host, self.id, self.config.canvas, "", "", &initial, 4095, &self.text.font)?;
                self.dialog = Some(super::Dialog {
                    from_task: self.current_id.clone(),
                    destination,
                    yes_no: false,
                    labels: Vec::new(),
                    input: Some(Some(COMMENT_TARGET.into())),
                });
            }
            10205 => {
                let out = a.get("LET").context("PRODUCT COM=10205 needs LET")?.clone();
                let comment = self.product_flags.comment.clone();
                self.store_string(&out, comment, false, false)?;
            }
            // `0x4595d8`: save-file dialogs for a BMP (25) or PNG (26)
            // file name, initialised with PSTR; LET receives the chosen
            // path. Here a cancelled dialog stores "".
            25 | 26 => {
                let out = a.get("LET").context("PRODUCT COM=25/26 needs LET")?.clone();
                let initial = text(self, "PSTR")?.replace('\\', "/");
                let default_name = initial.rsplit('/').next().unwrap_or("").to_owned();
                let (label, extension) = if com == 25 { ("BMP File(*.bmp)", "bmp") } else { ("PNG File(*.png)", "png") };
                let request = crysirror_core::service::DesktopRequest::FileDialog {
                    kind: crysirror_core::service::DesktopDialogKind::SaveFile,
                    title: String::new(),
                    initial: None,
                    initial_special: None,
                    default_name,
                    filters: vec![crysirror_core::service::DesktopDialogFilter { label: label.into(), extension: extension.into() }],
                };
                self.begin_desktop(host, request, Some(out), super::misc::DesktopResult::Folder)?;
            }
            // Retired helpers: the release program only shows a system-
            // modal message box (`MessageBoxA(0, "COM:n Deleted.", NULL,
            // MB_SYSTEMMODAL)`, default caption) and leaves LET untouched.
            10 | 30 | 31 => {
                anyhow::ensure!(self.dialog.is_none(), "YU-RIS dialog already open");
                let dialog = super::Dialog { from_task: self.current_id.clone(), destination: None, yes_no: false, labels: Vec::new(), input: None };
                dialog.open(host, self.id, "Error", &format!("COM:{com} Deleted."), &self.text.font, 1)?;
                self.dialog = Some(dialog);
            }
            // `IsUserAnAdmin` (1 on Windows 9x). Programs inside the
            // capability sandbox never hold administrator rights.
            38 => let_number(self, 0)?,
            // `0x45c33c`: a single-line EDIT child (14 px default font,
            // `EM_LIMITTEXT` 256) at PINT, PINT2 sized PINT3 × PINT4 with
            // the text PSTR; a new one replaces the previous handle.
            10102 => {
                let rect = [num(self, "PINT")?, num(self, "PINT2")?, num(self, "PINT3")?.max(1), num(self, "PINT4")?.max(1)];
                let ui = serde_json::json!({"ui":[{"op":"put","widget":{"id":EDIT_FIELD,"kind":"text_field","rect":rect,
                    "text":text(self, "PSTR")?,"max_length":EDIT_LIMIT,"font":self.text.font,"text_size":14}}]});
                host.submit_engine(self.id, 1, &serde_json::to_vec(&ui)?)?;
                self.product_flags.edit = true;
            }
            // WM_CLOSE of the edit control.
            10103 => {
                if std::mem::take(&mut self.product_flags.edit) {
                    host.submit_engine(self.id, 1, &serde_json::to_vec(&serde_json::json!({"ui":[{"op":"remove","id":EDIT_FIELD}]}))?)?;
                }
            }
            // SetWindowText(PSTR) / GetWindowText (260 bytes) into LET.
            10104 => {
                if self.product_flags.edit {
                    let ui = serde_json::json!({"ui":[{"op":"set_text","id":EDIT_FIELD,"text":text(self, "PSTR")?}]});
                    host.submit_engine(self.id, 1, &serde_json::to_vec(&ui)?)?;
                }
            }
            10105 => {
                let mut value = String::new();
                if self.product_flags.edit {
                    let field: serde_json::Value = serde_json::from_slice(&host.query_engine(self.id, crysirror_core::service::EngineQuery::UiWidget(EDIT_FIELD))?)?;
                    for ch in field["text"].as_str().unwrap_or("").chars() {
                        if syn::cp932(&format!("{value}{ch}")).len() > 260 {
                            break;
                        }
                        value.push(ch);
                    }
                }
                if let Some(out) = a.get("LET") {
                    self.store_string(out, value, false, false)?;
                }
            }
            // WM_SETFOCUS / WM_KILLFOCUS sent to the edit control.
            20005 | 20006 if self.product_flags.edit => {
                let op = if com == 20005 { "focus" } else { "blur" };
                host.submit_engine(self.id, 1, &serde_json::to_vec(&serde_json::json!({"ui":[{"op":op,"id":EDIT_FIELD}]}))?)?;
            }
            20005 | 20006 => {}
            // The release dispatcher ignores other numbers (SPIN-2 calls
            // COM=3): LET is left untouched.
            _ => {}
        }
        Ok(())
    }
}

/// `MATH3D[INT=@I() FLT=@F()]` (0.5xx sprite projection): reads the
/// parameter arrays and writes FLT[31..34] (projected x, y and the two
/// scale factors). Ported from the release program's projection routine;
/// missing elements read as 0 and short output arrays drop elements.
pub(super) fn math3d(i: &[i64], f: &[f64]) -> [f64; 4] {
    let n = |k: usize| i.get(k).copied().unwrap_or(0);
    let x = |k: usize| f.get(k).copied().unwrap_or(0.);
    if n(7) != 0 {
        return [x(13) - x(18) * x(16) / 100., x(14) - x(19) * x(17) / 100., x(16), x(17)];
    }
    let (sx, sy) = (x(20) / 100., x(21) / 100.);
    let depth = x(30) + x(5);
    let near = 2f64.powf((depth + x(27) - x(8)) / 100.);
    let mut far = 2f64.powf((x(27) - x(15) + depth) / 100.);
    let mut px = n(5) as f64 * 0.5 + x(11) * sx + (x(6) - x(9) - sx * (x(3) + x(28))) * near;
    let mut py = near * (x(7) - x(10) - sy * (x(4) + x(29))) + n(6) as f64 * 0.5 + x(12) * sy;
    if n(1) != n(2) {
        let (bx, by) = (px + x(9) * near, near * x(10) + py);
        if n(4) != 0 {
            far = 2f64.powf((x(27) - x(24) + depth) / 100.);
            px = ((x(13) + x(22)) * sx - x(18) - x(25)) * far + bx;
            py = ((x(14) + x(23)) * sy - x(19) - x(26)) * far + by;
        } else {
            px = (x(13) * sx - x(18)) * far + bx;
            py = (x(14) * sy - x(19)) * far + by;
        }
    }
    [px + (100. - x(16)) * x(18) * far / 100., py + (100. - x(17)) * x(19) * far / 100., x(16) * far, x(17) * far]
}

impl Runtime {
    pub(super) fn math3d_command(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let array = |key: &str| -> Result<String> {
            let v = a.get(key).with_context(|| format!("MATH3D needs {key}"))?.trim();
            Ok(v.strip_prefix('@').and_then(|v| v.strip_suffix("()")).with_context(|| format!("MATH3D {key} needs @A()"))?.to_ascii_uppercase())
        };
        let (ints, flts) = (array("INT")?, array("FLT")?);
        let read = |rt: &Self, name: &str| -> Result<Vec<syn::Value>> {
            let arr = rt.numeric_array(name).with_context(|| format!("unbound MATH3D array @{name}"))?;
            Ok((0..arr.len.min(64)).map(|k| arr.get(k).unwrap()).collect())
        };
        let i: Vec<i64> = read(self, &ints)?.iter().map(|v| v.int()).collect();
        let f: Vec<f64> = read(self, &flts)?.iter().map(|v| v.f64()).collect();
        let out = math3d(&i, &f);
        let arr = self.numeric_array_mut(&flts).unwrap();
        for (k, v) in out.into_iter().enumerate() {
            if 31 + k < arr.len {
                arr.set(31 + k, syn::Value::Flt(v))?;
            }
        }
        Ok(())
    }
}

/// `@_OS_TIME(1..4)`: four engine clocks that exclude stopped and paused
/// time (`SYSTEM[TIMECOUNT…]`, `PRODUCT[COM=20013/20014]`).
#[derive(Clone, Debug, Default)]
pub(super) struct Clocks {
    /// Per clock: stopped since (ms), and excluded milliseconds.
    stopped: [Option<u64>; 4],
    excluded: [u64; 4],
    paused: Option<u64>,
}

impl Clocks {
    pub fn read(&self, clock: usize, elapsed: u64) -> u64 {
        let base = self.stopped[clock].unwrap_or(elapsed);
        base.saturating_sub(self.excluded[clock])
    }
    pub fn set_running(&mut self, clock: usize, running: bool, elapsed: u64) {
        match (self.stopped[clock], running) {
            (None, false) => self.stopped[clock] = Some(elapsed),
            (Some(at), true) => {
                self.excluded[clock] += elapsed.saturating_sub(at);
                self.stopped[clock] = None;
            }
            _ => {}
        }
    }
    pub fn pause(&mut self, now: u64) {
        self.paused.get_or_insert(now);
    }
    pub fn resume(&mut self, now: u64) {
        if let Some(at) = self.paused.take() {
            for c in 0..4 {
                if self.stopped[c].is_none() {
                    self.excluded[c] += now.saturating_sub(at);
                }
            }
        }
    }
}

/// Engine flags set by `PRODUCT` with no other script-visible state.
#[derive(Clone, Debug, Default)]
pub(super) struct ProductFlags {
    pub no_frame_wait: bool,
    pub suspend_redraw: bool,
    pub pause_inactive: bool,
    /// Text entered in the last `COM=10201` comment box (`COM=10205`).
    pub comment: String,
    /// The `COM=10102` edit control exists.
    pub edit: bool,
}
/// Widget id of the `COM=10102` edit control and its character limit.
const EDIT_FIELD: u32 = 0x5953_4500;
const EDIT_LIMIT: u32 = 256;
/// Dialog target that stores the entered text as the product comment.
pub(super) const COMMENT_TARGET: &str = "\0PRODUCT-COMMENT";

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(line: &[u8]) -> Vec<(i64, String)> {
        let mut c = false;
        lex(line, &mut c).0.into_iter().map(|t| (t.class, String::from_utf8_lossy(&t.text).into_owned())).collect()
    }

    #[test]
    fn lexer_matches_release_classes() {
        assert_eq!(classes(b"\\CSEL\r"), vec![(0x33, "\\".into()), (0x20, "CSEL".into()), (0x10, "\r".into())]);
        assert_eq!(
            classes(b"\\DrawBG(logo_a,1)\r"),
            vec![(0x33, "\\".into()), (0x20, "DrawBG".into()), (0x34, "(".into()), (0x20, "logo_a".into()), (0x36, ",".into()), (0x20, "1".into()), (0x35, ")".into()), (0x10, "\r".into())]
        );
        assert_eq!(classes(b"#=abc_rp0\r"), vec![(0x39, "#".into()), (0x20, "abc_rp0".into()), (0x10, "\r".into())]);
        assert_eq!(classes(b"// note\r"), vec![(0, "\r".into())]);
        assert_eq!(classes(b""), vec![]);
        assert_eq!(classes(b"\"a b\" x\r"), vec![(0x1f, "\"a b\"".into()), (0x20, "x".into()), (0x10, "\r".into())]);
        // `-=` is a word start followed by an unclassified `=`.
        assert_eq!(classes(b"a-=1\r"), vec![(0x20, "a".into()), (0x20, "-".into()), (0x10, "=".into()), (0x20, "1".into()), (0x10, "\r".into())]);
    }

    #[test]
    fn block_comments_span_lines() {
        let mut c = false;
        let (t, g) = lex(b"a /* x\r", &mut c);
        assert!(c && g.is_none());
        assert_eq!(t.iter().map(|t| t.class).collect::<Vec<_>>(), vec![0x20, 0]);
        let (t, g) = lex(b"y */b\r", &mut c);
        assert!(!c);
        assert_eq!(g.as_deref(), Some(&b"y */"[..]));
        assert_eq!(t.iter().map(|t| t.class).collect::<Vec<_>>(), vec![0x20, 0x10]);
    }

    #[test]
    fn clocks_exclude_stops_and_pauses() {
        let mut c = Clocks::default();
        c.set_running(0, false, 100);
        assert_eq!(c.read(0, 150), 100);
        c.set_running(0, true, 200);
        assert_eq!(c.read(0, 250), 150);
        c.pause(300);
        c.resume(400);
        assert_eq!(c.read(0, 500), 300);
        assert_eq!(c.read(1, 500), 400);
    }
}
