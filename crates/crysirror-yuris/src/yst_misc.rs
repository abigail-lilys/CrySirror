// SPDX-License-Identifier: MPL-2.0
//! Remaining compiled-program commands: menu layers (MENUINFO, MENUACT,
//! MENUEND), TRAY, the clipboard (CLIPACT, CLIPINFO), ERRORINFO, SAVEINFO,
//! SYSTEMINFO, REGINFO, SERIAL, CDDA and the compile-time directives that
//! the compiler leaves in some scripts. Host interactions go through the
//! desktop service; results that the engine returned synchronously are
//! delivered before the issuing task continues.
use super::{Runtime, ScriptString, TaskId, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{DesktopRequest, DesktopRequestJob, DesktopRequestState, DesktopResponse, HostServices};

/// A desktop request whose answer a script variable waits for.
pub(super) struct PendingDesktop {
    job: Box<dyn DesktopRequestJob>,
    task: Option<TaskId>,
    out: Option<String>,
    kind: DesktopResult,
}
#[derive(Clone, Copy)]
pub(super) enum DesktopResult {
    /// Text into a string variable (clipboard).
    Text,
    /// Selected folder as a script path (`save\…`), "" when cancelled.
    Folder,
    /// Fire and forget (clipboard write, URL).
    Ignore,
}

/// Tray icon state; the host presents no tray, so it is kept for queries.
#[derive(Clone, Debug, Default)]
pub(super) struct Tray {
    pub e: bool,
    pub name: String,
    pub id: String,
    pub menu: String,
}

impl Runtime {
    pub(super) fn begin_desktop(&mut self, host: &mut dyn HostServices, request: DesktopRequest, out: Option<String>, kind: DesktopResult) -> Result<()> {
        if let Some(p) = &self.desktop
            && !matches!(p.kind, DesktopResult::Ignore)
        {
            bail!("YU-RIS desktop request while another is pending");
        }
        let dialog = matches!(request, DesktopRequest::FileDialog { .. });
        let job = match host.begin_desktop_request(self.id, request) {
            Ok(job) => job,
            // A platform without file/folder pickers answers like a
            // cancelled dialog (LET = ""), which every caller handles;
            // nothing is reported as chosen.
            Err(crysirror_core::Error::Unsupported(what)) if dialog => {
                eprintln!("YU-RIS file dialog unavailable ({what}); treated as cancelled");
                if let Some(out) = out {
                    self.store_string(&out, String::new(), false, false)?;
                }
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        self.desktop = Some(PendingDesktop { job, task: self.current_id.clone(), out, kind });
        Ok(())
    }

    /// Poll the pending request; `true` while a script still waits for it.
    pub(super) fn desktop_pump(&mut self) -> Result<bool> {
        let Some(p) = &mut self.desktop else { return Ok(false) };
        let state = p.job.poll()?;
        let DesktopRequestState::Ready(response) = state else {
            return Ok(!matches!(p.kind, DesktopResult::Ignore));
        };
        let p = self.desktop.take().unwrap();
        let value = match (p.kind, response) {
            (DesktopResult::Ignore, _) => return Ok(false),
            (DesktopResult::Text, DesktopResponse::Text(t)) => t,
            (DesktopResult::Folder, DesktopResponse::Selection(path)) => path
                .map(|d| match d.mount {
                    crysirror_core::path::Mount::Save => format!("save\\{}", d.relative.replace('/', "\\")),
                    _ => d.relative.replace('/', "\\"),
                })
                .unwrap_or_default(),
            (_, other) => bail!("unexpected YU-RIS desktop response {other:?}"),
        };
        if let Some(out) = p.out {
            match p.task {
                Some(id) if self.tasks.contains_key(&id) => {
                    let task = self.tasks.get_mut(&id).unwrap();
                    std::mem::swap(&mut self.current, task);
                    let res = self.store_string(&out, value, false, false);
                    let task = self.tasks.get_mut(&id).unwrap();
                    std::mem::swap(&mut self.current, task);
                    res?;
                }
                Some(_) => {}
                None => self.store_string(&out, value, false, false)?,
            }
        }
        Ok(false)
    }

    pub(super) fn misc_command(&mut self, name: &str, raw: &str, host: &mut dyn HostServices) -> Result<bool> {
        let a = syn::args(raw)?;
        let flag = |rt: &Self, k: &str| -> Result<bool> { a.get(k).map(|v| rt.value(v).map(|v| v.int() != 0)).transpose().map(|v| v.unwrap_or(false)) };
        let text = |rt: &Self, k: &str| -> Result<String> { a.get(k).map(|v| rt.cg_text(v)).transpose().map(|v| v.unwrap_or_default()) };
        match name {
            // Compile-time directives: no run-time effect.
            "COMPILEMODE" | "RELEASEMODE" | "SYSTEMMODE" | "PROJECTFOLDER" | "DIRECTXMODE" | "_" | "_IFDEF" | "_IFNDEF" | "_IFEND" | "MACRO" | "SAVEINFO" => {}
            "MENUINFO" => {
                let out = a.get("LET").context("MENUINFO needs LET")?.clone();
                let id = text(self, "ID")?;
                let query = ["EXIST", "NAME", "E", "A", "Z", "CHECK", "CODE"].into_iter().find(|k| flag(self, k).unwrap_or(false)).context("MENUINFO without a query")?;
                match self.menus.info(&id, query).context("MENUINFO query")? {
                    Ok(n) => self.store_number(&out, syn::Value::Int(n))?,
                    Err(s) => self.store_string(&out, s, false, false)?,
                }
            }
            "MENUEND" => {
                let id = text(self, "ID")?;
                self.menus.remove(&id);
                if self.menus.is_shown() {
                    let font = self.text.font.clone();
                    self.menus.show(host, self.id, self.config.canvas, &font)?;
                }
            }
            "MENUACT" => {
                let font = self.text.font.clone();
                if flag(self, "CONTEXT")? {
                    let at = [self.number_var("_MOUSE_X", &[])?.f64() as f32, self.number_var("_MOUSE_Y", &[])?.f64() as f32];
                    self.menus.open_context(host, self.id, self.config.canvas, &font, at)?;
                } else {
                    self.menus.show(host, self.id, self.config.canvas, &font)?;
                }
            }
            "TRAY" => {
                if let Some(v) = a.get("E") {
                    self.tray.e = self.value(v)?.int() != 0;
                }
                for (k, slot) in [("NAME", 0), ("ID", 1), ("MENUID", 2)] {
                    if a.contains_key(k) {
                        let v = text(self, k)?;
                        match slot {
                            0 => self.tray.name = v,
                            1 => self.tray.id = v,
                            _ => self.tray.menu = v,
                        }
                    }
                }
            }
            "CLIPACT" => {
                if flag(self, "TEXT")? {
                    let s = a.get("SET").map(|v| self.string_expr(v)).transpose()?.unwrap_or_default();
                    self.begin_desktop(host, DesktopRequest::ClipboardWrite { text: s.replace('\r', "\r\n") }, None, DesktopResult::Ignore)?;
                }
            }
            "CLIPINFO" => {
                let out = a.get("LET").context("CLIPINFO needs LET")?.clone();
                self.begin_desktop(host, DesktopRequest::ClipboardRead, Some(out), DesktopResult::Text)?;
            }
            // Release builds report no pending script error.
            "ERRORINFO" => {
                let out = a.get("LET").context("ERRORINFO needs LET")?.clone();
                self.store_number(&out, syn::Value::Int(0))?;
            }
            "SYSTEMINFO" => {
                let out = a.get("LET").context("SYSTEMINFO needs LET")?.clone();
                let program = self.program.as_ref().context("no program")?;
                if flag(self, "SCRIPTFILE")? {
                    let no = a.get("NO").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0);
                    let file = usize::try_from(no).ok().and_then(|i| program.files.get(i)).cloned().unwrap_or_default();
                    self.store_string(&out, file, false, false)?;
                } else if flag(self, "SCRIPTNUM")? {
                    let n = program.files.len() as i64;
                    self.store_number(&out, syn::Value::Int(n))?;
                } else if flag(self, "TEXTNUM")? {
                    let n = self.text_file_lines;
                    self.store_number(&out, syn::Value::Int(n))?;
                } else if flag(self, "EMOTE")? {
                    // E-mote runtime presence (0.495 `byte_801750`, set when
                    // the driver loads): the shared E-mote player is present.
                    self.store_number(&out, syn::Value::Int(1))?;
                } else {
                    bail!("SYSTEMINFO without a query: {raw}");
                }
            }
            // The Windows registry is not available to games; reads are empty.
            "REGINFO" => {
                let out = a.get("LET").context("REGINFO needs LET")?.clone();
                if out.trim_start().starts_with('$') {
                    self.store_string(&out, String::new(), false, false)?;
                } else {
                    self.store_number(&out, syn::Value::Int(0))?;
                }
            }
            "EMOTE" => self.emote_command(raw)?,
            "EMOTEINFO" => self.emote_info(raw)?,
            // Developer serial and CD audio directives: no run-time effect.
            "SERIAL" | "CDDA" => {}
            // MIDI playback was removed from the engine: the handlers only
            // evaluate their arguments (0.292 `0x4354c8`; 0.495 `0x44aa40`,
            // `0x44aa60`, `0x44aa80`; 0.555 `0x44994c`, `0x44996c`,
            // `0x44998c`).
            "MIDI" | "MIDIEND" | "MIDIINFO" => {}
            // 0.495 (`0x44bd10`) and 0.555 (`0x44b474`) only evaluate the
            // arguments. 0.292 (`0x433540`) loads NAME as a Windows DLL and
            // calls FUNC, which is native code CrySirror does not run.
            "PLUG" if self.release() >= 495 => {}
            "PLUG" => bail!("PLUG calls a native DLL function ({raw}); YU-RIS {} plug-ins are not supported", self.release()),
            "CSV" => self.csv_command(&a, host)?,
            "YMV" | "YMVINFO" | "YMVEND" => self.ymv_command(name, raw, host)?,
            "MOVIE2" | "MOVIE2INFO" | "MOVIE2END" if self.release() > 495 => self.movie2_command(name, raw, host)?,
            "CSVINFO" => self.csv_info(&a, host)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn csv_bytes(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<Vec<u8>> {
        let file = a.get("FILE").map(|v| self.cg_text(v)).transpose()?.context("CSV needs FILE")?;
        let path = super::saves::file_path(&file)?;
        if let Some(b) = self.staged(&path) {
            return Ok(b.to_vec());
        }
        let storage = host.storage(self.id)?;
        let meta = storage.metadata(path.mount(), path.relative())?.with_context(|| format!("CSV file {file} is missing (error 104060)"))?;
        ensure!(meta.size.is_some_and(|n| n <= 64 << 20), "CSV file size");
        Ok(storage.read(&path)?)
    }

    /// 0.5xx `CSV[FILE LET]` (`0x43c66c`) and 0.495 `CSVINFO[DATA=1]`
    /// (`0x43e660`): fields into the LET string array. 0.495 `CSV` only
    /// evaluates its arguments (`0x43e640`).
    fn csv_command(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        ensure!(a.keys().all(|k| matches!(k.as_str(), "FILE" | "LET")), "unsupported CSV attributes {:?}", a.keys().collect::<Vec<_>>());
        if self.release() <= 495 {
            return Ok(());
        }
        let bytes = self.csv_bytes(a, host)?;
        self.csv_store(a, &bytes)
    }

    fn csv_store(&mut self, a: &syn::Args, bytes: &[u8]) -> Result<()> {
        let target = a.get("LET").context("CSV needs LET")?;
        let name = target.trim().strip_prefix('$').and_then(|t| t.strip_suffix("()")).context("CSV needs LET=$A()")?.to_ascii_uppercase();
        let fields = csv_fields(bytes);
        let in_current = matches!(self.current.strings.get(&name), Some(ScriptString::Array(..)));
        let slot = if in_current { self.current.strings.get_mut(&name) } else { self.shared_strings.get_mut(&name) };
        let Some(ScriptString::Array(array, _)) = slot else { bail!("CSV into an undeclared array ${name}") };
        // Elements past the array are dropped (`0x45bab8` bounds check).
        for (i, f) in fields.into_iter().enumerate().take(array.len) {
            array.set(i, super::source::decode_bytes(&f))?;
        }
        Ok(())
    }

    /// `CSVINFO[FILE SIZE=1 LET]`: the field count (`0x43cae8`; 0.495
    /// `0x43e660`, which also takes `DATA=1` to load the fields).
    fn csv_info(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        ensure!(a.keys().all(|k| matches!(k.as_str(), "FILE" | "SIZE" | "DATA" | "LET")), "unsupported CSVINFO attributes {:?}", a.keys().collect::<Vec<_>>());
        let on = |rt: &Self, k: &str| -> Result<bool> { Ok(a.get(k).map(|v| rt.value(v).map(|v| v.int())).transpose()?.unwrap_or(0) != 0) };
        let (data, size) = (on(self, "DATA")?, on(self, "SIZE")?);
        if !data && !size {
            return Ok(());
        }
        let bytes = self.csv_bytes(a, host)?;
        if data {
            self.csv_store(a, &bytes)?;
        }
        if size {
            let out = a.get("LET").context("CSVINFO needs LET")?.clone();
            self.store_number(&out, syn::Value::Int(csv_count(&bytes)))?;
        }
        Ok(())
    }
}

fn cp932_len(b: u8) -> usize {
    if matches!(b, 0x81..=0x9f | 0xe0..=0xfc) { 2 } else { 1 }
}

/// Field split of the 0.555 CSV loader (`0x43c66c`), byte for byte: CR LF
/// is appended; leading blanks of a field are skipped; `"` and `'` toggle
/// quoting (kept in the field) so commas inside do not split; at a line
/// end the last field is stored only if the line had a comma, and an
/// empty line stores one empty field. Line ends are not quoted.
pub(super) fn csv_fields(src: &[u8]) -> Vec<Vec<u8>> {
    let mut b = src.to_vec();
    b.extend_from_slice(b"\r\n");
    let mut out = Vec::new();
    let (mut pos, mut start) = (0usize, 0usize);
    let (mut dq, mut sq, mut content, mut comma, mut empty) = (false, false, false, false, true);
    while pos < b.len() {
        let c = b[pos];
        if c == b',' && !dq && !sq {
            out.push(b[start..pos].to_vec());
            pos += 1;
            start = pos;
            comma = true;
            content = false;
            empty = false;
            continue;
        }
        let crlf = c == b'\r' && b.get(pos + 1) == Some(&b'\n');
        if crlf || c == b'\r' || c == b'\n' {
            if comma {
                out.push(b[start..pos].to_vec());
            }
            if empty {
                out.push(Vec::new());
            }
            pos += if crlf { 2 } else { 1 };
            start = pos;
            dq = false;
            content = false;
            comma = false;
            empty = true;
            continue;
        }
        match c {
            b'"' => {
                dq = !dq;
                pos += 1;
            }
            b'\'' => {
                sq = !sq;
                pos += 1;
            }
            b' ' | b'\t' if !content => {
                pos += 1;
                start = pos;
            }
            _ => {
                pos += cp932_len(c);
                content = true;
                empty = false;
            }
        }
    }
    out
}

/// Field count of `CSVINFO[SIZE]` (`0x43cae8`): commas outside quotes, plus
/// one per line end after any content (no CR LF is appended).
pub(super) fn csv_count(b: &[u8]) -> i64 {
    let (mut pos, mut n) = (0usize, 0i64);
    let (mut dq, mut sq, mut blank) = (false, false, true);
    while pos < b.len() {
        let c = b[pos];
        if c == b',' && !dq && !sq {
            n += 1;
            pos += 1;
            blank = false;
            continue;
        }
        let crlf = c == b'\r' && b.get(pos + 1) == Some(&b'\n');
        if crlf || c == b'\r' || c == b'\n' {
            if !blank {
                n += 1;
            }
            pos += if crlf { 2 } else { 1 };
            dq = false;
            blank = true;
            continue;
        }
        match c {
            b'"' => {
                dq = !dq;
                pos += 1;
            }
            b'\'' => {
                sq = !sq;
                pos += 1;
            }
            b' ' | b'\t' if blank => pos += 1,
            _ => {
                pos += cp932_len(c);
                blank = false;
            }
        }
    }
    n
}

#[cfg(test)]
mod csv_tests {
    use super::*;

    #[test]
    fn csv_follows_the_release_loader() {
        let f = |s: &str| csv_fields(s.as_bytes()).into_iter().map(|v| String::from_utf8(v).unwrap()).collect::<Vec<_>>();
        assert_eq!(f("a, b,\"c,d\"\r\n"), ["a", "b", "\"c,d\"", ""]);
        // A line without a comma stores nothing; an empty line stores "".
        assert_eq!(f("abc\r\n\r\nx,y"), ["", "x", "y"]);
        assert_eq!(f(",z"), ["", "z"]);
        assert_eq!(csv_count(b"a,b\r\nc\r\n\r\n"), 3);
    }
}
