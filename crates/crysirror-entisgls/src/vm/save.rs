// SPDX-License-Identifier: MPL-2.0
//! ECSFile's EMC context for the object interpreter. Writes use ccontext.
//! Never deserialize native pointers or pass unknown objects to a constructor.
mod read;
mod stack;
mod write;
use super::*;

const LIMIT: usize = 16 * 1024 * 1024;
fn word(b: &mut Vec<u8>, v: u32) {
    b.extend(v.to_le_bytes())
}
fn string(b: &mut Vec<u8>, s: &str) {
    word(b, s.encode_utf16().count() as u32);
    b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
}
fn header(name: &str) -> Vec<u8> {
    let mut b = b"Entis\x1a\0\0\xff\xff\xff\xff\0\0\0\0".to_vec();
    b.extend(name.as_bytes());
    b.resize(64, 0);
    b
}
fn record(b: &mut Vec<u8>, tag: &[u8; 8], body: &[u8]) -> Result<()> {
    ensure!(b.len() + 16 + body.len() <= LIMIT, "context size limit");
    b.extend(tag);
    b.extend((body.len() as u64).to_le_bytes());
    b.extend(body);
    Ok(())
}
fn records<'a>(b: &'a [u8], name: &str) -> Result<BTreeMap<[u8; 8], &'a [u8]>> {
    let mut r = Reader { data: b, at: 0 };
    if b.starts_with(b"BM") {
        r.at = 2;
        let n = r.word()? as usize;
        ensure!(n >= 14, "invalid thumbnail");
        r.at = n;
    }
    let h = r.take(64)?;
    ensure!(
        h.starts_with(b"Entis\x1a\0\0")
            && h[16..].split(|&v| v == 0).next() == Some(name.as_bytes()),
        "wrong EMC type"
    );
    let mut map = BTreeMap::new();
    while r.at < b.len() {
        let k = r.take(8)?.try_into()?;
        let n = u64::from_le_bytes(r.take(8)?.try_into()?);
        ensure!(
            map.len() < 64 && n <= LIMIT as u64 && map.insert(k, r.take(n as usize)?).is_none(),
            "invalid context record"
        );
    }
    Ok(map)
}
fn read_str(r: &mut Reader) -> Result<Text> {
    let n = r.word()?;
    r.string(n)
}
fn object(b: &mut Vec<u8>, v: &Value, file: usize) -> Result<()> {
    match v {
        Value::Null => b.push(255),
        Value::Int(n) | Value::Masked(n, _) => {
            b.push(4);
            b.extend(n.to_le_bytes());
            let mask = if let Value::Masked(_, m) = v { *m } else { -1 };
            b.extend(mask.to_le_bytes())
        }
        Value::Real(n) => {
            b.push(5);
            b.extend(n.to_le_bytes())
        }
        Value::Str(s) | Value::StringCursor(s, _) => {
            b.push(6);
            string(b, s);
            word(
                b,
                if let Value::StringCursor(_, i) = v {
                    s.get(..*i).context("string cursor")?.encode_utf16().count() as u32
                } else {
                    0
                },
            );
            word(b, u32::MAX);
        }
        // SaveContext detaches its own file name before serializing the stack.
        Value::Table(t) if *t == file => {
            b.push(0);
            string(b, "File");
            string(b, "");
            word(b, 0);
            word(b, u32::MAX);
            b.extend([0; 20]);
        }
        _ => bail!("unsupported native context object"),
    }
    ensure!(b.len() <= LIMIT, "context size limit");
    Ok(())
}
fn read_object(r: &mut Reader, file: usize) -> Result<Value> {
    Ok(match r.byte()? {
        255 => Value::Null,
        4 => {
            let v = i64::from_le_bytes(r.take(8)?.try_into()?);
            let m = i64::from_le_bytes(r.take(8)?.try_into()?);
            if m == -1 {
                Value::Int(v)
            } else {
                Value::Masked(v, m)
            }
        }
        5 => Value::Real(f64::from_le_bytes(r.take(8)?.try_into()?)),
        6 => {
            let text = read_str(r)?;
            let pos = r.word()? as usize;
            ensure!(r.word()? == u32::MAX, "locked context string");
            if pos == 0 {
                Value::Str(text)
            } else {
                let units = text.encode_utf16().collect::<Vec<_>>();
                let end =
                    String::from_utf16(units.get(..pos).context("cursor outside string")?)?.len();
                Value::StringCursor(text, end)
            }
        }
        0 => {
            ensure!(
                file != usize::MAX && read_str(r)?.as_ref() == "File" && read_str(r)?.is_empty(),
                "unsupported context class"
            );
            r.take(24)?;
            ensure!(r.word()? == 0, "embedded file unsupported");
            Value::Table(file)
        }
        ty => bail!("unsupported context type {ty}"),
    })
}
fn names(b: &mut Vec<u8>, list: &[Text]) {
    word(b, list.len() as u32);
    for s in list {
        string(b, s)
    }
}

impl Vm {
    fn saveable(&self) -> Result<()> {
        ensure!(
            self.task.owner.is_none()
                && self.task.callback.is_none()
                && self.callbacks.is_empty()
                && self.queue.iter().all(|w| w.owner.is_some()
                    && w.callback.is_none()
                    && w.input_wait.is_none()
                    && w.command_wait.is_none()
                    && w.startup.is_empty()),
            "context inside host callback or pending host wait"
        );
        ensure!(self.variables.segments.globals.is_empty(), "Sakura2 heap");
        Ok(())
    }
    pub(super) fn encode_save(
        &self,
        id: usize,
        title: &Value,
        pc: usize,
        now: u64,
    ) -> Result<Vec<u8>> {
        self.saveable()?;
        let mut out = header("cotomi context file");
        let mut b = vec![];
        write::Encoder::new(self, usize::MAX, now).title(&mut b, title)?;
        record(&mut out, b"title   ", &b)?;
        let ctx = write::Encoder::new(self, id, now).context(pc)?;
        record(&mut out, b"ccontext", &ctx)?;
        Ok(out)
    }

    pub(super) fn restore_save(&mut self, id: usize, data: &[u8], now: u64) -> Result<usize> {
        self.saveable()?;
        read::restore(self, id, data, now)
    }
    pub(super) fn load_save(
        &mut self,
        id: usize,
        pc: &mut usize,
        output: Option<Value>,
        title: bool,
        now: u64,
    ) -> Result<()> {
        let file = self.open_files.get(&id).context("closed context")?;
        let b = file
            .get_ref()
            .get(usize::try_from(file.position())?..)
            .context("past EOF")?;
        let records = records(b, "cotomi context file")?;
        if title {
            let bytes = records.get(b"title   ").context("missing title")?.to_vec();
            read::title(self, &bytes, output)?;
        } else {
            let data = if let Some(raw) = records.get(b"ccontext") {
                raw.to_vec()
            } else {
                let payload = records.get(b"context ").context("missing context")?;
                crysirror_formats_arc::decode_cotopha_context(payload)?
            };
            *pc = self.restore_save(id, &data, now)?;
        }
        Ok(())
    }
}

pub(super) fn encode(
    v: &Value,
    text: bool,
    count: i64,
    encoding: &'static encoding_rs::Encoding,
) -> Result<Vec<u8>> {
    let mut bytes = match v {
        Value::Int(i) if !text => {
            i.to_le_bytes()[..if count <= 0 { 4 } else { count.min(8) as usize }].to_vec()
        }
        Value::Real(f) if !text => match count {
            1..=3 => vec![],
            4..=7 => (*f as f32).to_le_bytes().to_vec(),
            _ => f.to_le_bytes().to_vec(),
        },
        _ => {
            let mut s = match v {
                Value::Str(s) => s.to_string(),
                Value::Int(i) => i.to_string(),
                Value::Real(f) => f.to_string(),
                _ => bail!("unsupported file write value"),
            };
            if text {
                s.push_str("\r\n");
            }
            let (b, _, errors) = encoding.encode(&s);
            ensure!(!errors, "text outside file encoding");
            b.into_owned()
        }
    };
    if count > 0 {
        bytes.truncate(usize::try_from(count)?);
    }
    Ok(bytes)
}
impl Vm {
    pub fn committed(&mut self, id: usize, bytes: Vec<u8>, pos: u64) -> Result<()> {
        // A standalone preview is committed by Close, after releasing the file.
        let Some(f) = self.open_files.get_mut(&id) else {
            return Ok(());
        };
        self.previews.remove(&id);
        *f = std::io::Cursor::new(bytes);
        f.set_position(pos);
        Ok(())
    }
    // The BMP and the following EMC records must replace the old slot
    // together. Standalone BMP files are flushed by an explicit Close.
    pub(crate) fn stage_preview(&mut self, id: usize, data: &[u8]) -> Result<()> {
        if let Effect::Commit(_, _, bytes, pos, _, _) = self.write_bytes(id, data, 0, 1)? {
            self.committed(id, bytes, pos)?;
            self.previews.insert(id);
            self.push(Value::Int(0))?;
        }
        Ok(())
    }
    pub(super) fn write_bytes(
        &mut self,
        id: usize,
        bytes: &[u8],
        success: i64,
        failure: i64,
    ) -> Result<Effect> {
        use std::io::Write;
        if let Some(file) = self.open_files.get(&id)
            && (self.memory_files.contains(&id) || self.writable.contains_key(&id))
        {
            let end = file
                .position()
                .checked_add(bytes.len() as u64)
                .context("file position overflow")?;
            let growth = end.saturating_sub(file.get_ref().len() as u64);
            if end <= LIMIT as u64
                && self
                    .open_files
                    .values()
                    .map(|f| f.get_ref().len())
                    .sum::<usize>()
                    + growth as usize
                    <= 4 * LIMIT
            {
                if let Some(path) = self.writable.get(&id) {
                    let mut next = file.clone();
                    next.write_all(bytes)?;
                    return Ok(Effect::Commit(
                        id,
                        path.clone(),
                        next.into_inner(),
                        end,
                        success,
                        failure,
                    ));
                }
                self.open_files.get_mut(&id).unwrap().write_all(bytes)?;
                self.push(Value::Int(success))?;
                return Ok(Effect::Next);
            }
        }
        self.push(Value::Int(failure))?;
        Ok(Effect::Next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::vm;
    #[test]
    fn context_restores_scalars_and_validates_before_replacing_the_frame() -> Result<()> {
        let mut v = vm(&[9, 1, 9, 1])?;
        let values = vec![
            Value::Masked(7, 255),
            Value::Real(2.5),
            Value::StringCursor("𝄞note".into(), 4),
            Value::Null,
        ];
        v.task.stack = values.clone();
        let encoded = v.encode_save(1, &Value::Str("entry".into()), 2, 42)?;
        let context = records(&encoded, "cotomi context file")?[b"ccontext"];
        v.task.stack = vec![Value::Int(83)];
        for end in [0, 12, 64, context.len() - 1] {
            assert!(v.restore_save(1, &context[..end], 42).is_err());
            assert_eq!(v.task.stack, [Value::Int(83)]);
        }
        assert_eq!(v.restore_save(1, context, 42)?, 2);
        assert_eq!(v.task.stack, values);
        v.task.callers.push(Frame::default());
        assert!(v.encode_save(1, &Value::Null, 2, 42).is_err());
        Ok(())
    }

    #[test]
    fn preview_and_context_commit_together_and_reject_oversize_records() -> Result<()> {
        let mut v = vm(&[9, 1])?;
        v.writable.insert(2, "slot.dat".into());
        v.open_files.insert(2, std::io::Cursor::new(Vec::new()));
        v.stage_preview(2, b"BM")?;
        assert!(v.previews.contains(&2));
        let Effect::Commit(id, path, bytes, pos, _, _) = v.write_bytes(2, b"Entis", 0, 1)? else {
            anyhow::bail!("missing atomic write")
        };
        assert_eq!(
            (id, path.as_ref(), bytes.as_slice(), pos),
            (2, "slot.dat", &b"BMEntis"[..], 7)
        );
        assert!(crysirror_formats_arc::decode_cotopha_context(&u32::MAX.to_le_bytes()).is_err());
        assert!(crysirror_formats_arc::decode_cotopha_context(&[0; 3]).is_err());
        Ok(())
    }
}

#[cfg(test)]
#[path = "save/tests.rs"]
mod graph_tests;
