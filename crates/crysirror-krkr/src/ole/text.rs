// SPDX-License-Identifier: MPL-2.0
//! Scripting.FileSystemObject TextStream. All output is committed to the
//! client save overlay. The legacy ANSI code page follows the Japanese host.
use super::*;
const WRITE_LIMIT: usize = 4 << 20;

pub(crate) struct TextFile {
    path: String,
    text: String,
    pos: usize,
    line: usize,
    column: usize,
    after_cr: bool,
    writable: bool,
    unicode: bool,
    dirty: bool,
}
impl TextFile {
    fn advance(&mut self, end: usize) {
        for ch in self.text[self.pos..end].chars() {
            match ch {
                '\n' if self.after_cr => (),
                '\r' | '\n' => {
                    self.line += 1;
                    self.column = 1;
                }
                _ => self.column += ch.len_utf16(),
            }
            self.after_cr = ch == '\r';
        }
        self.pos = end;
    }
    fn read(&mut self, op: &str, a: &[V]) -> Result<V> {
        if self.writable {
            return Err(error("write-only TextStream"));
        }
        let rest = &self.text[self.pos..];
        let (take, consume) = match op {
            "ReadAll" => (rest.len(), rest.len()),
            "ReadLine" | "SkipLine" => {
                if rest.is_empty() {
                    return Err(error("end of TextStream"));
                }
                let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
                let suffix = &rest[end..];
                (
                    end,
                    end + if suffix.starts_with("\r\n") {
                        2
                    } else {
                        usize::from(!suffix.is_empty())
                    },
                )
            }
            _ => {
                let n = usize::try_from(arg(a, 0)?.to_integer()?)
                    .map_err(|_| error("negative character count"))?;
                let end = rest.char_indices().nth(n).map_or(rest.len(), |x| x.0);
                (end, end)
            }
        };
        let value = if op.starts_with("Skip") {
            V::Void
        } else {
            V::String(rest[..take].into())
        };
        self.advance(self.pos + consume);
        Ok(value)
    }
    fn write(&mut self, op: &str, a: &[V]) -> Result<V> {
        if !self.writable {
            return Err(error("read-only TextStream"));
        }
        let (text, lines) = match op {
            "Write" => (arg(a, 0)?.to_tjs_string()?, 0usize),
            "WriteLine" => (
                a.first()
                    .map(V::to_tjs_string)
                    .transpose()?
                    .unwrap_or_default(),
                1,
            ),
            _ => (
                String::new(),
                usize::try_from(arg(a, 0)?.to_integer()?)
                    .map_err(|_| error("invalid blank line count"))?,
            ),
        };
        if lines > WRITE_LIMIT / 2
            || self
                .text
                .len()
                .saturating_add(text.len())
                .saturating_add(lines * 2)
                > LIMIT
        {
            return Err(error("TextStream size limit"));
        }
        self.text.push_str(&text);
        for _ in 0..lines {
            self.text.push_str("\r\n");
        }
        self.advance(self.text.len());
        self.dirty = true;
        Ok(V::Void)
    }
    pub(crate) fn pending(&self) -> Result<Option<(&str, Vec<u8>)>> {
        if !self.dirty {
            return Ok(None);
        }
        let bytes = ado::encode(
            if self.unicode { "unicode" } else { "shift_jis" },
            &self.text,
            true,
        )?;
        if bytes.len() > WRITE_LIMIT {
            return Err(error("TextStream save limit"));
        }
        Ok(Some((&self.path, bytes)))
    }
}

fn close(rt: &mut Rt, h: H) -> Result<V> {
    let Some(file) = rt.host().ole_text.get(&h.0) else {
        return Ok(V::Void);
    };
    if let Some((path, bytes)) = file.pending()? {
        let path = path.to_owned();
        crate::binary_stream::commit(rt, &path, &bytes)?;
    }
    rt.host_mut().ole_text.remove(&h.0);
    Ok(V::Void)
}

pub(super) fn open(rt: &mut Rt, path: String, create: bool, a: &[V]) -> Result<V> {
    if rt.host().ole_text.len() >= 128 || path.contains(['*', '?', '\0']) || path.is_empty() {
        return Err(error("invalid TextStream path or handle limit"));
    }
    let storage = rt.host().storage()?;
    let exists = storage.save_exists(&path) || storage.exists_exact(&path);
    let (mode, unicode) = if create {
        if exists && a.get(1).is_some_and(|v| !v.is_truthy()) {
            return Err(error("TextStream file exists"));
        }
        (2, a.get(2).is_some_and(V::is_truthy))
    } else {
        let mode = a.get(1).map(V::to_integer).transpose()?.unwrap_or(1);
        if !matches!(mode, 1 | 2 | 8) {
            return Err(error("invalid TextStream mode"));
        }
        if !exists && !a.get(2).is_some_and(V::is_truthy) {
            return Err(error("TextStream file missing"));
        }
        let format = a.get(3).map(V::to_integer).transpose()?.unwrap_or(0);
        if !matches!(format, -2..=0) {
            return Err(error("invalid TextStream format"));
        }
        (mode, format == -1)
    };
    if (mode != 1 || !exists)
        && (storage.asset_collision(&path)
            || crate::storage::overlay_path(&path)
                .map_err(|e| error(&e.to_string()))?
                .is_none())
    {
        return Err(error("invalid TextStream destination"));
    }
    let text = if exists && mode != 2 {
        let bytes = rt.read_storage_binary(&path, "")?;
        if bytes.len() > LIMIT {
            return Err(error("TextStream size limit"));
        }
        let enc = if unicode {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::SHIFT_JIS
        };
        let (decoded, bad) = enc.decode_with_bom_removal(&bytes);
        if bad || decoded.len() > LIMIT {
            return Err(error("invalid TextStream data"));
        }
        decoded.into_owned()
    } else {
        String::new()
    };
    let mut file = TextFile {
        path,
        text,
        pos: 0,
        line: 1,
        column: 1,
        after_cr: false,
        writable: mode != 1,
        unicode,
        dirty: false,
    };
    if mode == 8 {
        file.advance(file.text.len());
    }
    if mode == 2 || !exists {
        let initial = if unicode { &[255u8, 254][..] } else { &[][..] };
        crate::binary_stream::commit(rt, &file.path, initial)?;
    }
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "TextStream");
    rt.host_mut().ole_text.insert(h.0, file);
    for op in [
        "Read",
        "ReadAll",
        "ReadLine",
        "Skip",
        "SkipLine",
        "Write",
        "WriteLine",
        "WriteBlankLines",
        "Close",
        "finalize",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            if matches!(op, "Close" | "finalize") {
                return close(rt, h);
            }
            let file = rt
                .host_mut()
                .ole_text
                .get_mut(&h.0)
                .ok_or_else(|| error("closed TextStream"))?;
            if op.starts_with("Write") {
                file.write(op, &a)
            } else {
                file.read(op, &a)
            }
        });
    }
    for name in ["Line", "Column", "AtEndOfLine", "AtEndOfStream"] {
        instance_property(
            rt,
            h,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                let f = rt
                    .host()
                    .ole_text
                    .get(&h.0)
                    .ok_or_else(|| error("closed TextStream"))?;
                let rest = &f.text[f.pos..];
                Ok(V::Integer(match name {
                    "Line" => f.line as i64,
                    "Column" => f.column as i64,
                    _ if f.writable => return Err(error("write-only TextStream")),
                    "AtEndOfLine" => (rest.is_empty() || rest.starts_with(['\r', '\n'])).into(),
                    _ => rest.is_empty().into(),
                }))
            },
            crate::natives::read_only,
        );
    }
    Ok(V::Object(h))
}
