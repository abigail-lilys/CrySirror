// SPDX-License-Identifier: MPL-2.0
//! `FONT[]`, `FONTINFO[]`, `TEXT[]`, `TEXTINFO[]` of compiled projects
//! (manual `font/*.html`, `text/*.html`; 0.5xx adds `FONT[BNO GRADATION]`
//! and `TEXT[FILE LET]`, which reads a text file into a string array —
//! the scenario loader of 0.5xx ERIS). The font state is what
//! `CGACT[TEXT]` draws with.
use super::{Runtime, ScriptString, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HostServices;

#[derive(Clone, Debug)]
pub(super) struct FontState {
    pub name: String,
    pub no: i64,
    pub color: i64,
    pub color2: i64,
    pub sx: i64,
    pub sy: i64,
    pub bold: bool,
    pub antialiasing: bool,
    pub drawmode: i64,
    /// 0.5xx: bitmap font bank and gradation direction.
    pub bno: i64,
    pub gradation: i64,
    pub rotation: i64,
}
impl Default for FontState {
    fn default() -> Self {
        Self {
            name: "ＭＳ ゴシック".into(),
            no: 0,
            color: 0xffffff,
            color2: 0xffffff,
            sx: 24,
            sy: 24,
            bold: false,
            antialiasing: true,
            drawmode: 0,
            bno: 0,
            gradation: 0,
            rotation: 0,
        }
    }
}

/// One entry of the engine text buffer (`0x458d44` WORD, `0x4567c0` `_`,
/// `0x453448` TEXT, `0x44c390` RETURNCODE in 0.495): a glyph (code `1`
/// single-byte, `2` double-byte) or a control code (`C` click, `R`/`r`
/// return, `P`/`p` page, `E` end of line).
#[derive(Clone, Debug)]
pub(super) struct TextEntry {
    pub code: u8,
    pub ch: Option<char>,
    /// Glyph wait (WAIT, halved for single-byte glyphs) in ms.
    pub wait_ms: i64,
    /// Glyph cell from the font at queue time (FONT SX/SY).
    pub cell: [i64; 2],
    pub color: i64,
}

/// The engine's own text output (`TEXT[]`, manual `text/text.html`):
/// the text buffer read as `$_TEXT`/`$_TEXT_FLAG`, and the automatic
/// output into the layer `TEXT[ID]` (output mode 1, the default; ERIS
/// switches to manual output, mode 0, and reads the buffer itself).
#[derive(Clone, Debug)]
pub(super) struct TextOutput {
    pub auto: bool,
    /// Button codes (`@_CODE_*`, Windows virtual keys); 1023 is unbound.
    pub click: [i64; 4],
    pub skip: [i64; 4],
    pub wait_ms: i64,
    pub auto_return: bool,
    pub auto_page: bool,
    pub auto_click: bool,
    /// Layer path of `TEXT[ID]`.
    pub layer: Option<String>,
    pub text: String,
    pub entries: Vec<TextEntry>,
    /// Output finished (`+54`); the next wake clears the buffer.
    pub done: bool,
    /// Automatic output progress: next entry, pen, click wait, skip to
    /// the next stop, and the time of the last glyph.
    pub shown: usize,
    pub pen: [i64; 2],
    pub waiting: bool,
    pub instant: bool,
    pub last_glyph_ms: u64,
    /// Glyphs dropped after the layer filled (`0x404c60`).
    pub overflow: bool,
}
impl Default for TextOutput {
    fn default() -> Self {
        // Start-up state of `0x45fcb4` and the binding table at 0x5b48ac.
        Self {
            auto: true,
            click: [1, 13, UNBOUND, UNBOUND],
            skip: [17, UNBOUND, UNBOUND, UNBOUND],
            wait_ms: 0,
            auto_return: true,
            auto_page: true,
            auto_click: true,
            layer: None,
            text: String::new(),
            entries: Vec::new(),
            done: true,
            shown: 0,
            pen: [0, 0],
            waiting: false,
            instant: false,
            last_glyph_ms: 0,
            overflow: false,
        }
    }
}
const UNBOUND: i64 = 1023;
/// Buffer capacity of the original (8 KiB, error 102000 past 8190 bytes).
const TEXT_BUFFER: usize = 8190;

impl Runtime {
    /// Run `f` with font buffer `bank` as the current font (`0x4039d0`
    /// selects it; FONT and CGACT TEXT reset the selection to 0 after).
    pub(super) fn with_font_bank<T>(&mut self, bank: i64, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if bank == 0 {
            return f(self);
        }
        let saved = std::mem::replace(&mut self.font, self.font_banks.remove(&bank).unwrap_or_default());
        let out = f(self);
        let edited = std::mem::replace(&mut self.font, saved);
        self.font_banks.insert(bank, edited);
        out
    }

    pub(super) fn font_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let bank = a.get("BNO").map(|v| self.value(v).map(|v| v.int())).transpose()?.unwrap_or(0);
        self.with_font_bank(bank, |rt| rt.font_settings(&a, host))
    }

    fn font_settings(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        for (k, v) in a {
            match k.as_str() {
                "NAME" => {
                    let name = self.cg_text(v)?;
                    ensure!(name.len() <= 256, "FONT NAME");
                    // An empty NAME (unset configuration) keeps the face.
                    if !name.is_empty() {
                        self.font.name = name;
                    }
                }
                "NO" => {
                    let no = self.value(v)?.int();
                    let catalog = host.font_library(self.id)?.aliases().unwrap_or_default();
                    if let Some(name) = usize::try_from(no).ok().and_then(|i| catalog.get(i)) {
                        self.font.name = name.clone();
                    }
                    self.font.no = no;
                }
                key => {
                    let n = self.value(v)?.int();
                    let f = &mut self.font;
                    match key {
                        "COLOR" => f.color = n & 0xff_ffff,
                        "COLOR2" => f.color2 = n & 0xff_ffff,
                        "SX" => f.sx = n,
                        "SY" => f.sy = n,
                        // 0.2xx–0.4xx: one SIZE (height and full width).
                        "SIZE" => {
                            f.sx = n;
                            f.sy = n;
                        }
                        "ROTATION" => f.rotation = n,
                        "BOLD" => f.bold = n != 0,
                        "ANTIALIASING" => f.antialiasing = n != 0,
                        "DRAWMODE" => f.drawmode = n,
                        "BNO" => {}
                        "GRADATION" => f.gradation = n,
                        other => bail!("unsupported FONT attribute {other}"),
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn font_info(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        if let Some(bank) = a.get("BNO").filter(|_| a.keys().any(|k| k != "BNO" && k != "LET")) {
            let bank = self.value(bank)?.int();
            let mut rest = a.clone();
            rest.remove("BNO");
            return self.with_font_bank(bank, |rt| rt.font_query(rest, host));
        }
        self.font_query(a, host)
    }

    fn font_query(&mut self, a: syn::Args, host: &mut dyn HostServices) -> Result<()> {
        let out = a.get("LET").context("FONTINFO needs LET")?.clone();
        // FONTINFO[SETSTR=… SX/SY/X/Y=1 (SET=n)]: extent of a string in the
        // current font (X/Y: pen position before character SET).
        if let Some(text) = a.get("SETSTR") {
            let text = self.string_expr(text)?;
            let library = host.font_library(self.id)?;
            let alias = match library.resolve_alias(&self.font.name)? {
                Some(a) => a,
                None => library.aliases()?.into_iter().next().unwrap_or_default(),
            };
            let size = self.font.sy.clamp(1, 512) as f32;
            let upto = a.get("SET").map(|v| self.value(v).map(|v| v.int().max(0) as usize)).transpose()?;
            let mut width = 0f32;
            for (i, ch) in text.chars().enumerate() {
                if upto.is_some_and(|n| i >= n) {
                    break;
                }
                width += if alias.is_empty() { size } else { library.metrics(&alias, size, ch)?.advance };
            }
            let flag = |k: &str| a.get(k).is_some();
            let value = if flag("SY") || flag("Y") { if flag("Y") { 0 } else { size as i64 } } else { width.round() as i64 };
            return self.store_number(&out, syn::Value::Int(value));
        }
        let mut query = None;
        for (k, v) in &a {
            if !matches!(k.as_str(), "LET" | "NO" | "SET") && self.value(v)?.int() != 0 {
                query = Some(k.clone());
            }
        }
        let query = query.context("FONTINFO without a query")?;
        let f = self.font.clone();
        let value = match query.as_str() {
            "NAME" => {
                let name = match a.get("NO") {
                    Some(no) => {
                        let i = self.value(no)?.int();
                        let catalog = host.font_library(self.id)?.aliases().unwrap_or_default();
                        usize::try_from(i).ok().and_then(|i| catalog.get(i).cloned()).unwrap_or_default()
                    }
                    None => f.name,
                };
                return self.store_string(&out, name, false, false);
            }
            "NUM" => host.font_library(self.id)?.aliases().unwrap_or_default().len() as i64,
            "COLOR" => f.color,
            "COLOR2" => f.color2,
            "SX" => f.sx,
            "SY" | "SIZE" => f.sy,
            "ROTATION" => f.rotation,
            // Variable-pitch faces (the shared library has no fixed-pitch flag).
            "PITCH" => 0,
            "BOLD" => i64::from(f.bold),
            "ANTIALIASING" => i64::from(f.antialiasing),
            "DRAWMODE" => f.drawmode,
            "BNO" => f.bno,
            "GRADATION" => f.gradation,
            // The engine reports CP932 for every face it lists.
            "LANG" => 128,
            other => bail!("unsupported FONTINFO query {other}"),
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    pub(super) fn text_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        if let Some(file) = a.get("FILE") {
            let file = self.cg_text(file)?;
            let target = a.get("LET").context("TEXT FILE needs LET")?.clone();
            let path = super::saves::file_path(&file)?;
            let bytes = match self.staged(&path) {
                Some(b) => b.to_vec(),
                None => {
                    let storage = host.storage(self.id)?;
                    let Some(meta) = storage.metadata(path.mount(), path.relative())? else {
                        bail!("TEXT FILE of a missing file {file}");
                    };
                    ensure!(meta.size.is_some_and(|n| n <= 64 << 20), "TEXT FILE size");
                    storage.read(&path)?
                }
            };
            let text = super::source::decode(&bytes).context("TEXT FILE text")?;
            // The engine appends CR LF, ends every line (CR LF, CR or LF) with
            // a CR, writes lines into the declared array without resizing it
            // (later elements keep their values; overflow is dropped), then
            // writes the unterminated tail and one empty element after it.
            let mut lines = Vec::new();
            let mut cur = String::new();
            let text = format!("{text}\r\n");
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                if c == '\r' || c == '\n' {
                    if c == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    cur.push('\r');
                    lines.push(std::mem::take(&mut cur));
                } else {
                    cur.push(c);
                }
            }
            let name = target.trim().strip_prefix('$').and_then(|t| t.strip_suffix("()")).context("TEXT FILE needs LET=$A()")?.to_ascii_uppercase();
            let in_current = matches!(self.current.strings.get(&name), Some(ScriptString::Array(..)));
            let slot = if in_current { self.current.strings.get_mut(&name) } else { self.shared_strings.get_mut(&name) };
            let Some(ScriptString::Array(array, _)) = slot else { bail!("TEXT FILE into an undeclared array ${name}") };
            let count = lines.len().min(array.len);
            lines.truncate(count);
            lines.push(cur);
            lines.push(String::new());
            let cap = array.len;
            for (i, l) in lines.into_iter().enumerate().take_while(|(i, _)| *i < cap) {
                array.set(i, l)?;
            }
            let len = count;
            self.text_file_lines = len as i64;
            return Ok(());
        }
        self.text_settings(&a, host)
    }

    /// `TEXT[]` without FILE (`0x453448` in 0.495, `0x43956c` in 0.292;
    /// the keys are absent from 0.5xx).
    fn text_settings(&mut self, a: &syn::Args, host: &mut dyn HostServices) -> Result<()> {
        let n = |rt: &Self, k: &str| -> Result<Option<i64>> { a.get(k).map(|v| rt.value(v).map(|v| v.int())).transpose() };
        for k in a.keys() {
            ensure!(
                matches!(k.as_str(), "ID" | "NO" | "OUTPUTMODE" | "WAIT" | "RETURN" | "PAGE" | "CLICKRETURN" | "CLICKPAGE" | "CLICK" | "CLEAR" | "AUTORETURN" | "AUTOPAGE" | "AUTOCLICK")
                    || k.starts_with("CLICKBUTTON")
                    || k.starts_with("SKIPBUTTON"),
                "unsupported TEXT attribute {k}"
            );
        }
        // ID (0.292: ID and NO joined like other layer IDs): the output
        // layer must exist (error 101250).
        let id = match (a.get("ID"), a.get("NO")) {
            (Some(id), no) => {
                let mut id = self.cg_text(id)?;
                if let Some(no) = no {
                    id = format!("{id}.{}", self.value(no)?.int());
                }
                Some(id)
            }
            (None, Some(no)) => Some(self.value(no)?.int().to_string()),
            (None, None) => None,
        };
        if let Some(id) = id {
            let path = self.cg.as_deref().map(|t| t.resolve(&id)).transpose()?.unwrap_or_else(|| format!("/W0/{}", id.to_ascii_uppercase()));
            ensure!(self.cg.as_deref().is_some_and(|t| t.nodes.contains_key(&path)), "TEXT ID names a missing layer {id}");
            self.text_output.layer = Some(path);
        }
        if let Some(mode) = n(self, "OUTPUTMODE")? {
            self.text_output.auto = mode != 0;
        }
        for (i, suffix) in ["", "2", "3", "4"].into_iter().enumerate() {
            if let Some(code) = n(self, &format!("CLICKBUTTON{suffix}"))? {
                self.text_output.click[i] = if code == 0 { UNBOUND } else { code };
            }
            if let Some(code) = n(self, &format!("SKIPBUTTON{suffix}"))? {
                self.text_output.skip[i] = if code == 0 { UNBOUND } else { code };
            }
        }
        if let Some(ms) = n(self, "WAIT")? {
            self.text_output.wait_ms = ms;
        }
        let one = |rt: &Self, k: &str| -> Result<bool> { Ok(n(rt, k)? == Some(1)) };
        if one(self, "CLICK")? {
            self.text_push(b'C', None);
            if self.text_output.auto {
                // The handler returns -1 after queueing a click in
                // automatic mode: the script yields for this frame.
                self.wait_frames(1);
            }
        }
        for (key, code) in [("RETURN", b'R'), ("PAGE", b'P'), ("CLICKRETURN", b'r'), ("CLICKPAGE", b'p')] {
            if one(self, key)? {
                self.text_push(code, None);
            }
        }
        if one(self, "CLEAR")? {
            // `+54 = 1; 0x4638e4`: empty the buffer and its attributes.
            self.text_output.done = true;
            self.text_clear();
        }
        if let Some(v) = n(self, "AUTORETURN")? {
            self.text_output.auto_return = v != 0;
        }
        if let Some(v) = n(self, "AUTOPAGE")? {
            self.text_output.auto_page = v != 0;
        }
        if let Some(v) = n(self, "AUTOCLICK")? {
            self.text_output.auto_click = v != 0;
        }
        let _ = host;
        Ok(())
    }

    /// `0x4638e4`: once output finished, reset the buffer.
    pub(super) fn text_clear(&mut self) {
        let t = &mut self.text_output;
        if t.done {
            t.done = false;
            t.text.clear();
            t.entries.clear();
            t.shown = 0;
            t.waiting = false;
            t.instant = false;
            t.overflow = false;
        }
    }

    fn text_push(&mut self, code: u8, ch: Option<char>) {
        let wait = match code {
            b'2' => self.text_output.wait_ms,
            b'1' => self.text_output.wait_ms / 2,
            _ => 0,
        };
        let entry = TextEntry { code, ch, wait_ms: wait, cell: [self.font.sx, self.font.sy], color: self.font.color };
        self.text_output.entries.push(entry);
    }

    /// Dialogue text of a compiled script (`WORD`, `_`): appended to the
    /// buffer, one entry per glyph (`0x458d44`, `0x4567c0`).
    pub(super) fn text_word(&mut self, line: &str) -> Result<()> {
        // A finished line is reset before new text (the engine clears it
        // when the script resumes after RETURNCODE).
        self.text_clear();
        let mut s = String::new();
        let mut tail = line;
        while let Some(i) = tail.find("_[") {
            s.push_str(&tail[..i]);
            let (expr, after) = tail[i + 2..].split_once(']').context("unclosed YU-RIS text value")?;
            let value = if expr.trim_start().starts_with('$') { self.string_expr(expr)? } else { syn::number_text(self.value(expr)?) };
            // `_` writes control bytes as spaces.
            s.extend(value.chars().map(|c| if c.is_control() { ' ' } else { c }));
            tail = after;
        }
        s.push_str(tail);
        ensure!(self.text_output.text.len() + s.len() < TEXT_BUFFER, "YU-RIS text buffer overflow (error 102000)");
        for ch in s.chars() {
            let wide = syn::cp932(&ch.to_string()).len() > 1;
            self.text_push(if wide { b'2' } else { b'1' }, Some(ch));
            self.text_output.text.push(ch);
        }
        Ok(())
    }

    /// `RETURNCODE` at the end of a text line: automatic output queues
    /// AUTOCLICK/AUTORETURN/AUTOPAGE codes; both modes queue `E` and the
    /// script waits until the output is finished.
    pub(super) fn text_line_end(&mut self) {
        if self.text_output.auto {
            if self.text_output.auto_click {
                self.text_push(b'C', None);
            }
            if self.text_output.auto_return {
                self.text_push(b'R', None);
            }
            if self.text_output.auto_page {
                self.text_push(b'P', None);
            }
        } else {
            // Manual output finishes at RETURNCODE and the next wake empties
            // the buffer: 0.220 sets +46 at 0x42917c and clears on wake
            // (0x404179 -> 0x4381f4); 0.555 does the same at 0x4046fc. ERIS
            // (0.285 to 0.495 and 0.480 titles) relies on it: its line-end
            // handler inserts `Z` after the engine's `E` and `es.TX.OUTPUT.Z`
            // resets every read position into $_TEXT/$_TEXT_FLAG to 1.
            self.text_output.done = true;
        }
        self.text_push(b'E', None);
        self.current.text_wait = true;
        self.wait_frames(1);
    }

    fn text_button(&self, codes: [i64; 4], pressed: bool) -> bool {
        codes.iter().any(|&c| {
            let value = if c == UNBOUND { None } else { self.controls.code(c) };
            value.is_some_and(|v| if pressed { v == 1 } else { v > 0 })
        })
    }

    /// One frame of the wait at RETURNCODE (`0x4046fc`, `0x404914`):
    /// manual output resumes at once; automatic output draws due glyphs,
    /// waits at click codes, and resumes after the last entry.
    pub(super) fn text_output_step(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        if !self.text_output.auto {
            self.text_clear();
            return Ok(true);
        }
        let skip = self.text_button(self.text_output.skip, false);
        if skip {
            if self.text_output.waiting {
                self.text_output.waiting = false;
                self.text_output.shown += 1;
            } else {
                self.text_output.instant = true;
            }
        }
        self.text_draw_due(host)?;
        let t = &self.text_output;
        let pending = t.shown < t.entries.len();
        if pending && !skip && self.text_button(self.text_output.click, true) {
            if self.text_output.waiting {
                self.text_output.waiting = false;
                self.text_output.shown += 1;
            } else {
                self.text_output.instant = true;
            }
        }
        if self.text_output.shown >= self.text_output.entries.len() {
            self.text_output.done = true;
            self.text_clear();
            return Ok(true);
        }
        Ok(false)
    }

    /// Process buffer entries that are due (`0x404914`).
    fn text_draw_due(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let Some(path) = self.text_output.layer.clone() else {
            bail!("automatic YU-RIS text output without a TEXT[ID] layer");
        };
        let extent = self.cg.as_deref().and_then(|t| t.nodes.get(&path)).map(|n| n.extent()).context("YU-RIS text layer vanished")?;
        let [lw, lh] = [extent[0].round() as i64, extent[1].round() as i64];
        let library = host.font_library(self.id)?;
        let alias = match library.resolve_alias(&self.font.name)? {
            Some(a) => a,
            None => library.aliases()?.into_iter().next().context("no font for YU-RIS text output")?,
        };
        let mut glyphs: Vec<crysirror_core::image_processing::BitmapGlyphRecord> = Vec::new();
        let mut size = 0u16;
        let mut clear = false;
        let rgb = |c: i64| -> [u8; 3] { let c = c as u32; [(c >> 16) as u8, (c >> 8) as u8, c as u8] };
        while !self.text_output.waiting && self.text_output.shown < self.text_output.entries.len() {
            let e = self.text_output.entries[self.text_output.shown].clone();
            match e.code {
                b'1' | b'2' => {
                    let t = &self.text_output;
                    if !t.instant && t.shown > 0 && e.wait_ms > 0 && self.now < t.last_glyph_ms.saturating_add(e.wait_ms as u64) {
                        break;
                    }
                    self.text_output.last_glyph_ms = if self.text_output.instant { self.now } else { self.text_output.last_glyph_ms.max(self.now.saturating_sub(e.wait_ms as u64)).saturating_add(e.wait_ms as u64).min(self.now) };
                    let [w, h] = e.cell;
                    let pen = &mut self.text_output.pen;
                    // `0x404c60`: wrap before the right edge; drop the
                    // rest of the text once a line would pass the bottom.
                    if pen[0] + w + 2 >= lw {
                        pen[0] = 0;
                        pen[1] += h;
                    }
                    if pen[1] + h + 2 >= lh {
                        self.text_output.overflow = true;
                    }
                    if !self.text_output.overflow
                        && let Some(ch) = e.ch
                    {
                        let cell = h.clamp(1, 512) as u16;
                        if size != 0 && size != cell {
                            self.cg_draw_glyphs(host, &path, alias.clone(), size, std::mem::take(&mut glyphs), std::mem::take(&mut clear))?;
                        }
                        size = cell;
                        let pen = self.text_output.pen;
                        glyphs.push(crysirror_core::image_processing::BitmapGlyphRecord { character: ch, position: [pen[0] as f32, pen[1] as f32], color: rgb(e.color) });
                        let advance = library.metrics(&alias, f32::from(cell), ch)?.advance.max(f32::from(cell) * 0.25);
                        self.text_output.pen[0] += advance.round() as i64;
                    }
                }
                b'C' => {
                    self.text_output.waiting = true;
                    self.text_output.instant = false;
                    break;
                }
                b'P' | b'p' => {
                    if !glyphs.is_empty() {
                        self.cg_draw_glyphs(host, &path, alias.clone(), size, std::mem::take(&mut glyphs), clear)?;
                    }
                    clear = true;
                    self.text_output.pen = [0, 0];
                    self.text_output.overflow = false;
                }
                // `0x404914` handles the click variants like R and P.
                b'R' | b'r' => {
                    self.text_output.pen[0] = 0;
                    self.text_output.pen[1] += e.cell[1];
                }
                b'E' => {}
                other => bail!("YU-RIS text buffer code {other:#04x} (error 900010)"),
            }
            self.text_output.shown += 1;
        }
        if !glyphs.is_empty() || clear {
            self.cg_draw_glyphs(host, &path, alias, size.max(1), glyphs, clear)?;
        }
        Ok(())
    }

    pub(super) fn text_info(&mut self, raw: &str) -> Result<()> {
        let a = syn::args(raw)?;
        let out = a.get("LET").context("TEXTINFO needs LET")?.clone();
        let mut query = None;
        for (k, v) in &a {
            if k != "LET" && self.value(v)?.int() != 0 {
                query = Some(k.clone());
            }
        }
        let query = query.context("TEXTINFO without a query")?;
        let value = match query.as_str() {
            // Pen of the automatic output (`0x4538cc`).
            "CX" => self.text_output.pen[0],
            "CY" => self.text_output.pen[1],
            "CLICK" => i64::from(self.text_output.waiting),
            "AUTORETURN" => i64::from(self.text_output.auto_return),
            "AUTOPAGE" => i64::from(self.text_output.auto_page),
            "AUTOCLICK" => i64::from(self.text_output.auto_click),
            "OUTPUTMODE" => i64::from(self.text_output.auto),
            other => bail!("unsupported TEXTINFO query {other}"),
        };
        self.store_number(&out, syn::Value::Int(value))
    }
}
