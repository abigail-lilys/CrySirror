// SPDX-License-Identifier: MPL-2.0
//! Microsoft ADO Stream ReadText, SkipLine, CopyTo and LineSeparator.
//! Position counts bytes even when the method accepts a character count.
use super::*;

pub(super) fn encode(charset: &str, text: &str, bom: bool) -> Result<Vec<u8>> {
    let enc = encoding(charset)?;
    let mut data = Vec::new();
    if enc == encoding_rs::UTF_16LE || enc == encoding_rs::UTF_16BE {
        let le = enc == encoding_rs::UTF_16LE;
        if bom {
            data.extend(if le { [255, 254] } else { [254, 255] });
        }
        data.extend(
            text.encode_utf16()
                .flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() }),
        );
    } else {
        if bom && enc == encoding_rs::UTF_8 {
            data.extend([239, 187, 191]);
        }
        let (bytes, _, bad) = enc.encode(text);
        if bad {
            return Err(error("text not representable in stream charset"));
        }
        data.extend_from_slice(&bytes);
    }
    Ok(data)
}

impl Stream {
    pub(super) fn newline(&self) -> &'static str {
        match self.separator {
            10 => "\n",
            13 => "\r",
            _ => "\r\n",
        }
    }

    // Decode only the requested prefix. Re-encoding decoded text to compute
    // the position would change offsets for duplicate codepage mappings.
    pub(super) fn text(&self, count: i64) -> Result<(Option<String>, usize)> {
        if count < -2 {
            return Err(error("invalid text count"));
        }
        if count == 0 {
            return Ok((Some(String::new()), self.pos));
        }
        let enc = encoding(&self.charset)?;
        let mut start = self.pos;
        if start == 0
            && let Some((mark, n)) = encoding_rs::Encoding::for_bom(&self.data)
            && mark == enc
        {
            start = n;
        }
        let bytes = &self.data[start..];
        if bytes.is_empty() {
            return Ok((None, start));
        }
        let (end, next) = match count {
            -1 => (bytes.len(), bytes.len()),
            -2 => {
                let sep = encode(&self.charset, self.newline(), false)?;
                let step = if enc == encoding_rs::UTF_16LE || enc == encoding_rs::UTF_16BE {
                    2
                } else {
                    1
                };
                match bytes
                    .windows(sep.len())
                    .step_by(step)
                    .position(|v| v == sep.as_slice())
                {
                    Some(index) => (index * step, index * step + sep.len()),
                    None => (bytes.len(), bytes.len()),
                }
            }
            _ => {
                let mut decoder = enc.new_decoder_without_bom_handling();
                let mut remaining = count;
                let mut end = 0;
                let mut out = [0; 32];
                for b in bytes {
                    let (_, read, written, bad) = decoder.decode_to_utf8(
                        std::slice::from_ref(b),
                        &mut out,
                        end + 1 == bytes.len(),
                    );
                    if bad || read != 1 {
                        return Err(error("invalid stream encoding"));
                    }
                    end += 1;
                    if written > 0 {
                        let chars = std::str::from_utf8(&out[..written])
                            .map_err(|_| error("invalid decoded text"))?
                            .chars()
                            .count() as i64;
                        remaining -= chars;
                        if remaining <= 0 {
                            break;
                        }
                    }
                }
                (end, end)
            }
        };
        let (text, bad) = enc.decode_without_bom_handling(&bytes[..end]);
        if bad {
            return Err(error("invalid stream encoding"));
        }
        Ok((Some(text.into_owned()), start + next))
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let end = self.pos.saturating_add(bytes.len());
        if end > LIMIT {
            return Err(error("stream limit"));
        }
        if end > self.data.len() {
            self.data.resize(end, 0);
        }
        self.data[self.pos..end].copy_from_slice(bytes);
        self.pos = end;
        Ok(())
    }
}

pub(super) fn copy(rt: &mut Rt, h: H, a: &[V]) -> Result<V> {
    let dest = arg(a, 0)?
        .object_handle()
        .ok_or_else(|| error("expected destination stream"))?;
    let count = a.get(1).map(V::to_integer).transpose()?.unwrap_or(-1);
    if count < -1 || dest == h {
        return Err(error("invalid CopyTo arguments"));
    }
    let streams = &mut rt.host_mut().ole_streams;
    let src = streams
        .get(&h.0)
        .filter(|s| s.open)
        .ok_or_else(|| error("source stream not open"))?;
    let dst = streams
        .get(&dest.0)
        .filter(|s| s.open)
        .ok_or_else(|| error("destination stream not open"))?;
    let (data, next) = if src.ty == 1 {
        if dst.ty != 1 {
            return Err(error("cannot copy binary data to text stream"));
        }
        let next = if count < 0 {
            src.data.len()
        } else {
            src.pos
                .saturating_add(usize::try_from(count).unwrap_or(usize::MAX))
                .min(src.data.len())
        };
        (src.data[src.pos..next].to_vec(), next)
    } else {
        let (text, next) = src.text(count)?;
        let bytes = if count == 0 || text.is_none() {
            Vec::new()
        } else if dst.ty == 1 {
            src.data[src.pos..next].to_vec()
        } else {
            encode(
                &dst.charset,
                text.as_deref().unwrap_or_default(),
                dst.pos == 0,
            )?
        };
        (bytes, next)
    };
    // Publish the source cursor only after the destination accepted the copy.
    streams.get_mut(&dest.0).unwrap().write(&data)?;
    streams.get_mut(&h.0).unwrap().pos = next;
    Ok(V::Void)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_reads_consume_original_byte_spans() -> Result<()> {
        for (charset, pos) in [("unicode", 4), ("utf-8", 6), ("shift_jis", 2)] {
            let mut s = Stream {
                data: encode(charset, "字a\r\n\r\n末", true)?,
                pos: 0,
                open: true,
                ty: 2,
                charset: charset.into(),
                separator: -1,
            };
            for (count, expected) in [(1, "字"), (-2, "a"), (-2, ""), (8, "末")] {
                let (text, next) = s.text(count)?;
                assert_eq!(text.as_deref(), Some(expected));
                if count == 1 {
                    assert_eq!(next, pos);
                }
                s.pos = next;
            }
            assert_eq!(s.text(-1)?, (None, s.data.len()));
        }
        Ok(())
    }
}
