// SPDX-License-Identifier: MPL-2.0
//! Object state for the plain-text subset of ECSMessageSprite.
use crate::value::Value;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

#[derive(Default)]
pub(crate) struct Messages {
    items: BTreeMap<u32, (Weak<u32>, Sprite)>,
}

#[derive(Default)]
struct Sprite {
    rect: [i32; 4],
    visible: bool,
    text: String,
    cursor: [i32; 2],
    bounds: Option<[i32; 4]>,
    // Explicit MoveCursorPos boundaries in UTF-8 byte offsets.
    runs: Vec<(usize, [i32; 2])>,
    interval: u64,
    defaults: [u64; 2],
    face: Option<Arc<str>>,
    color: Option<[u8; 4]>,
    size: Option<u16>,
    line_height: Option<i32>,
    fade: u64,
    start: u64,
    // UTF-8 byte boundaries for the glyphs in the current OutputMessage.
    ends: Vec<usize>,
    count: usize,
    dirty: bool,
    published: usize,
}

pub(crate) enum Change<'a> {
    Remove(u32),
    Show(u32, [i32; 4], &'a str),
}

impl Messages {
    pub fn style(&self, id: u32, style: &mut crate::form::TextStyle, font: &mut Arc<str>) {
        if let Some((_, s)) = self.items.get(&id) {
            if let Some(color) = s.color {
                style.color = color;
            }
            if let Some(size) = s.size {
                style.size = size;
            }
            if let Some(face) = &s.face {
                *font = face.clone();
            }
        }
    }
    pub fn create(&mut self) -> Result<Value> {
        let id = (0..128)
            .find(|i| !self.items.contains_key(i))
            .context("message sprite limit")?;
        let handle = Arc::new(id);
        self.items
            .insert(id, (Arc::downgrade(&handle), Sprite::default()));
        Ok(Value::Message(handle))
    }
    pub fn runs(&self, id: u32) -> &[(usize, [i32; 2])] {
        let runs = &self.items[&id].1.runs;
        if runs.is_empty() {
            &[(0, [0, 0])]
        } else {
            runs
        }
    }
    pub fn fade_ratio(&self, id: u32, now: u64) -> f32 {
        let Some((_, s)) = self.items.get(&id) else {
            return 0.;
        };
        if s.ends.is_empty() || s.fade == 0 {
            return 0.;
        }
        1. - (now.saturating_sub(s.start) as f32 / s.fade as f32).min(1.)
    }
    pub fn call(&mut self, id: u32, name: &str, args: &[Value], now: u64) -> Result<Value> {
        let sprite = &mut self.items.get_mut(&id).context("expired message sprite")?.1;
        sprite.call(name, args, now)
    }
    /// Collect changes once per owner tick. The VM owns each sprite through
    /// its stack and globals. The last reference releases the retained layer.
    pub fn update(&mut self, now: u64, mut emit: impl FnMut(Change<'_>)) -> bool {
        let mut pending = false;
        self.items.retain(|&id, (life, s)| {
            if life.strong_count() == 0 {
                if s.published > 0 {
                    emit(Change::Remove(id))
                }
                return false;
            }
            pending |= s.pending(now);
            let end = if !s.visible { 0 } else { s.end(now) };
            if s.dirty || s.published != end {
                if end > 0 {
                    emit(Change::Show(id, s.rect, &s.text[..end]))
                } else if s.published > 0 {
                    emit(Change::Remove(id))
                }
                s.published = end;
                s.dirty = false;
            }
            true
        });
        pending
    }
}

impl Sprite {
    fn clear(&mut self) {
        self.text.clear();
        self.ends.clear();
        self.count = 0;
        self.cursor = [0, 0];
        self.bounds = None;
        self.runs.clear();
    }
    fn append(&mut self, plain: &str) {
        // Logical cell metrics; the host chooses the final fallback font.
        let em = i32::from(self.size.unwrap_or(24));
        for ch in plain.chars() {
            self.text.push(ch);
            if ch == '\n' {
                self.cursor[0] = self.runs.last().map_or(0, |(_, xy)| xy[0]);
                self.cursor[1] = self.cursor[1].saturating_add(self.line_height.unwrap_or(em));
            } else if ch != '\r' {
                let [x, y] = self.cursor;
                let advance = if ch.is_ascii() { (em + 1) / 2 } else { em };
                let b = self.bounds.get_or_insert([x, y, x, y]);
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x.saturating_add(advance - 1));
                b[3] = b[3].max(y.saturating_add(em - 1));
                self.cursor[0] = x.saturating_add(advance);
                self.count += 1;
                self.ends.push(self.text.len());
            }
        }
    }
    fn pending(&self, now: u64) -> bool {
        !self.ends.is_empty()
            && now.saturating_sub(self.start)
                < self
                    .interval
                    .saturating_mul(self.ends.len().saturating_sub(1) as u64)
                    .saturating_add(self.fade)
    }
    fn end(&self, now: u64) -> usize {
        if self.interval == 0 {
            return self.text.len();
        }
        let index = now.saturating_sub(self.start) / self.interval;
        usize::try_from(index)
            .ok()
            .and_then(|i| self.ends.get(i).copied())
            .unwrap_or(self.text.len())
    }
    fn call(&mut self, name: &str, args: &[Value], now: u64) -> Result<Value> {
        match (name, args) {
            ("CreateMessage", [width, height]) => {
                let w = i32::try_from(width.integer()?)?;
                let h = i32::try_from(height.integer()?)?;
                ensure!(
                    (1..=8192).contains(&w) && (1..=8192).contains(&h),
                    "invalid message size"
                );
                self.rect[2] = w;
                self.rect[3] = h;
                self.visible = true;
                self.clear();
            }
            ("MovePosition", [x, y]) => {
                self.rect[0] = i32::try_from(x.integer()?)?;
                self.rect[1] = i32::try_from(y.integer()?)?;
            }
            ("SetVisible", [v]) => self.visible = v.truth()?,
            ("IsVisible", []) => return Ok(Value::boolean(self.visible)),
            ("SetDefaultMsgSpeed", [speed, fade, ..]) if args.len() <= 3 => {
                let ratio = args.get(2).map(Value::integer).transpose()?.unwrap_or(256);
                self.interval =
                    u64::try_from(speed.integer()?)?.saturating_mul(ratio.try_into()?) / 256;
                self.fade = fade.integer()?.try_into()?;
                self.defaults = [self.interval, self.fade];
            }
            ("OutputMessage", [Value::Str(text)]) => {
                ensure!(self.rect[2] > 0, "OutputMessage before CreateMessage");
                ensure!(self.text.len() + text.len() <= 65536, "message size limit");
                // Native OutputMessage flushes the previous run first.
                self.start = now;
                self.ends.clear();
                let mut rest = text.as_ref();
                while let Some((plain, after)) = rest.split_once('\\') {
                    self.append(plain);
                    let op = after.chars().next().context("truncated message escape")?;
                    rest = &after[op.len_utf8()..];
                    if op == '\\' {
                        self.append("\\\\");
                        continue;
                    }
                    let (args, next) = rest.split_once(':').context("missing message delimiter")?;
                    rest = next;
                    let params = args.strip_prefix(';').unwrap_or(args);
                    let mut parts = params.split(';');
                    let value = parts.next().unwrap_or("");
                    match op {
                        'n' if args.is_empty() => self.append("\n"),
                        'f' => self.face = (!value.is_empty()).then(|| value.into()),
                        's' => {
                            self.size = if value.is_empty() {
                                None
                            } else {
                                let v = value.parse::<i32>()?;
                                let size = if value.starts_with(['+', '-']) {
                                    i32::from(self.size.unwrap_or(24)).saturating_add(v)
                                } else {
                                    v
                                };
                                Some(size.clamp(1, 512) as u16)
                            }
                        }
                        'h' => {
                            self.line_height = if value.is_empty() {
                                None
                            } else {
                                Some(value.parse()?)
                            }
                        }
                        'v' => {
                            self.interval = if value.is_empty() {
                                self.defaults[0]
                            } else {
                                value.parse()?
                            };
                            self.fade = parts
                                .next()
                                .map(str::parse)
                                .transpose()?
                                .unwrap_or(self.defaults[1]);
                        }
                        'c' => {
                            self.color = if value.is_empty() {
                                None
                            } else {
                                let rgb = u32::from_str_radix(value, 16)?;
                                Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255])
                            }
                        }
                        'r' if args.starts_with(';') => self.append(value),
                        _ => bail!("unsupported MessageSprite formatting escape {op}"),
                    }
                }
                self.append(rest);
                self.dirty = true;
                return Ok(Value::Int(text.encode_utf16().count() as i64));
            }
            ("IsMessagePending", []) => return Ok(Value::boolean(self.pending(now))),
            ("GetCharacterCount", []) => return Ok(Value::Int(self.count as i64)),
            ("ClearMessage", []) => self.clear(),
            ("MoveCursorPos", [x, y]) => {
                let point = [i32::try_from(x.integer()?)?, i32::try_from(y.integer()?)?];
                let offset = self.text.len();
                if self.runs.last().is_some_and(|r| r.0 == offset) {
                    self.runs.pop();
                }
                if offset > 0 && self.runs.is_empty() {
                    self.runs.push((0, [0, 0]));
                }
                ensure!(self.runs.len() < 128, "message cursor run limit");
                self.runs.push((offset, point));
                self.cursor = point;
            }
            ("GetCursorPos", []) => {
                let [x, y] = self.cursor;
                return Ok(Value::Fields("Point", vec![("x", x), ("y", y)].into()));
            }
            ("GetMessageRect", []) => {
                let [l, t, r, b] = self.bounds.unwrap_or([0, 0, -1, -1]);
                return Ok(Value::Fields(
                    "Rect",
                    vec![("left", l), ("top", t), ("right", r), ("bottom", b)].into(),
                ));
            }
            ("FlushMessage", []) => self.ends.clear(),
            _ => bail!("unsupported MessageSprite.{name}/{}", args.len()),
        }
        self.dirty = true;
        Ok(Value::Int(0))
    }
}
