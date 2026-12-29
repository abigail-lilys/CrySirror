//! Native FLAG records have a 260-byte page name, two tagged variable
//! banks and three counted integer banks. Host writes stay in WWPAGE slots.
use super::*;

const OLD: &[u8] = b"CSWW\x01";
const EXTRA: &[u8] = b"CSWW\x02";
fn key(slot: u32) -> String {
    format!("WWPAGE{slot:03}")
}
fn take<'a>(input: &mut &'a [u8], len: usize) -> R<&'a [u8]> {
    let (v, rest) = input
        .split_at_checked(len)
        .ok_or_else(|| fault("truncated FLAG"))?;
    *input = rest;
    Ok(v)
}
fn word(input: &mut &[u8]) -> R<u32> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into().unwrap()))
}
fn count(input: &mut &[u8], max: usize) -> R<usize> {
    let n = word(input)? as usize;
    if n > max {
        return Err(fault("invalid FLAG count"));
    }
    Ok(n)
}
fn bytes(input: &mut &[u8]) -> R<Vec<u8>> {
    let len = count(input, 65536)?;
    Ok(take(input, len)?.to_vec())
}
fn values(input: &mut &[u8], old: bool) -> R<Vec<Value>> {
    let n = count(input, 65536)?;
    (0..n)
        .map(|_| {
            let tag = if old {
                u32::from(take(input, 1)?[0])
            } else {
                word(input)?
            };
            match tag {
                0 => {
                    let n = word(input)?;
                    if !old && word(input)? != 0 {
                        return Err(fault("numeric FLAG length"));
                    }
                    Ok(N(n))
                }
                1 => {
                    if !old {
                        word(input)?;
                    }
                    Ok(T(bytes(input)?))
                }
                _ => Err(fault("invalid FLAG type")),
            }
        })
        .collect()
}
fn shorts(input: &mut &[u8]) -> R<Vec<u16>> {
    let n = count(input, 4096)?;
    Ok(take(input, 2 * n)?
        .chunks_exact(2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .collect())
}
fn write_values(out: &mut Vec<u8>, values: &[Value]) {
    out.extend((values.len() as u32).to_le_bytes());
    for v in values {
        let (kind, n, text) = match v {
            N(n) => (0u32, *n, &[][..]),
            T(s) => (1, 0, s.as_slice()),
        };
        out.extend(kind.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text);
    }
}
struct Save {
    name: Vec<u8>,
    banks: Banks,
    seed: Option<u32>,
}
impl Save {
    fn decode(mut input: &[u8]) -> R<Self> {
        let mut b = Banks::default();
        let name;
        let mut seed = None;
        if let Some(mut data) = input.strip_prefix(OLD) {
            name = bytes(&mut data)?;
            b.flags = (0..count(&mut data, 65536)?)
                .map(|_| word(&mut data).map(|v| v as u8))
                .collect::<R<_>>()?;
            b.params = (0..count(&mut data, 65536)?)
                .map(|_| word(&mut data).map(N))
                .collect::<R<_>>()?;
            b.vars = values(&mut data, true)?;
            if !data.is_empty() {
                return Err(fault("checkpoint trailing bytes"));
            }
        } else {
            let header = take(&mut input, 260)?;
            let len = header
                .iter()
                .position(|&x| x == 0)
                .ok_or_else(|| fault("FLAG page name"))?;
            name = header[..len].to_vec();
            b.vars = values(&mut input, false)?;
            b.flags = bytes(&mut input)?;
            b.words = shorts(&mut input)?;
            b.params = values(&mut input, false)?;
            b.bytes = bytes(&mut input)?;
            if let Some(mut data) = input.strip_prefix(EXTRA) {
                seed = Some(word(&mut data)?);
                b.global_words = shorts(&mut data)?;
                b.dwords = (0..count(&mut data, 4096)?)
                    .map(|_| word(&mut data))
                    .collect::<R<_>>()?;
                if !data.is_empty() {
                    return Err(fault("FLAG trailing bytes"));
                }
            } else if !input.is_empty() {
                return Err(fault("unknown FLAG extension"));
            }
        }
        if name.len() > 127 || name.contains(&0) {
            return Err(fault("invalid FLAG page name"));
        }
        Ok(Self {
            name,
            banks: b,
            seed,
        })
    }
    fn read(e: &Engine, slot: u32) -> R<Option<Self>> {
        if let Some(raw) = e.read_save(&key(slot)) {
            return Self::decode(&raw).map(Some);
        }
        let mut save = e
            .read_save(&format!("FLAG{slot:03}"))
            .map(|data| Self::decode(&data))
            .transpose()?;
        // Early CrySirror releases wrote a single range in each WWFLAGS file.
        if let Some(d) = e.read_save(&format!("WWFLAGS{slot:03}")) {
            let mut data = d.as_slice();
            let start = count(&mut data, 65536)?;
            let s = save.get_or_insert_with(|| Self {
                name: vec![],
                banks: Banks::default(),
                seed: None,
            });
            let end = start + data.len() / 4;
            if end > 65536 || data.len() % 4 != 0 {
                return Err(fault("invalid WWFLAGS range"));
            }
            if end > s.banks.flags.len() {
                s.banks.flags.resize(end, 0)
            }
            for v in &mut s.banks.flags[start..end] {
                *v = word(&mut data)? as u8;
            }
        }
        Ok(save)
    }
    fn encode(&self, seed: u32) -> R<Vec<u8>> {
        if self.name.len() > 127 {
            return Err(fault("FLAG page length"));
        }
        let mut out = vec![0; 260];
        out[..self.name.len()].copy_from_slice(&self.name);
        let b = &self.banks;
        write_values(&mut out, &b.vars);
        out.extend((b.flags.len() as u32).to_le_bytes());
        out.extend(&b.flags);
        out.extend((b.words.len() as u32).to_le_bytes());
        out.extend(b.words.iter().flat_map(|v| v.to_le_bytes()));
        write_values(&mut out, &b.params);
        out.extend((b.bytes.len() as u32).to_le_bytes());
        out.extend(&b.bytes);
        out.extend(EXTRA);
        out.extend(self.seed.unwrap_or(seed).to_le_bytes());
        out.extend((b.global_words.len() as u32).to_le_bytes());
        out.extend(b.global_words.iter().flat_map(|v| v.to_le_bytes()));
        out.extend((b.dwords.len() as u32).to_le_bytes());
        out.extend(b.dwords.iter().flat_map(|v| v.to_le_bytes()));
        Ok(out)
    }
    fn write(&self, e: &Engine, slot: u32) -> R {
        let out = self.encode(e.options.seed)?;
        if !e.store.save(&key(slot), &out) {
            return Err(fault("cannot write checkpoint"));
        }
        Ok(())
    }
    fn playable(&self) -> bool {
        !self.name.is_empty() && !self.name.eq_ignore_ascii_case(b"FLAGINI.MES")
    }
}
fn transfer<T: Clone + Default>(dest: &mut [T], src: &[T], start: usize, len: usize) -> R {
    let range = dest
        .get_mut(
            start
                ..start
                    .checked_add(len)
                    .ok_or_else(|| fault("FLAG range overflow"))?,
        )
        .ok_or_else(|| fault("FLAG range"))?;
    for (i, d) in range.iter_mut().enumerate() {
        *d = src.get(start + i).cloned().unwrap_or_default();
    }
    Ok(())
}
fn merge<T: Ord + Copy>(dest: &mut [T], src: &[T]) {
    for (a, &b) in dest.iter_mut().zip(src) {
        *a = (*a).max(b)
    }
}
impl Vm {
    pub(in super::super) fn occupied(e: &Engine, slot: u32) -> R<bool> {
        Ok(Save::read(e, slot)?.is_some_and(|s| s.playable()))
    }
    fn snapshot(&self) -> Save {
        let name = self
            .frames
            .first()
            .map_or(&self.code, |f| &f.code)
            .name
            .clone();
        Save {
            name,
            banks: self.banks.clone(),
            seed: Some(self.rng),
        }
    }
    fn restore(&mut self, e: &mut Engine, mut save: Save) -> R {
        if !save.playable() {
            return Err(fault("empty checkpoint"));
        }
        let page = Code::load(e, save.name)?;
        let b = &mut save.banks;
        b.vars.resize(self.banks.vars.len().max(b.vars.len()), N(0));
        b.params
            .resize(self.banks.params.len().max(b.params.len()), N(0));
        b.flags.resize(self.banks.flags.len().max(b.flags.len()), 0);
        b.words.resize(self.banks.words.len().max(b.words.len()), 0);
        b.bytes.resize(self.banks.bytes.len().max(b.bytes.len()), 0);
        // FLOOR pages test variable 17 before replacing saved coordinates.
        b.vars[17] = N(1);
        self.marker = match b.vars[48] {
            N(n) => n,
            _ => 0,
        };
        self.rng = save.seed.unwrap_or(self.rng);
        self.banks = save.banks;
        self.code = page;
        self.stack.clear();
        self.frames.clear();
        self.args.clear();
        self.base = 0;
        self.dungeon = Dungeon::default();
        self.text.clear();
        self.choices.clear();
        for (i, a) in self.actors.iter_mut().enumerate() {
            *a = None;
            e.halt_animation(i);
        }
        e.gfx.cover(None);
        Ok(())
    }
    pub(in super::super) fn flag_service(&mut self, e: &mut Engine, op: u32) -> R {
        if op == 0 {
            let [bytes, words, global, params] = self.args()?;
            if bytes > 65536 || words > 4096 || global > 65536 || params > 4096 {
                return Err(fault("variable count"));
            }
            let b = &mut self.banks;
            if bytes != 0 {
                b.flags.resize(bytes as usize, 0)
            }
            if words != 0 {
                b.words.resize(words as usize, 0)
            }
            if global != 0 {
                b.bytes.resize(global as usize, 0)
            }
            if params != 0 {
                b.params.resize(params as usize, N(0))
            }
            return Ok(());
        }
        if op == 13 {
            self.banks.flags.fill(0);
            self.banks.words.fill(0);
            self.banks.params.fill(N(0));
            return Ok(());
        }
        let slot = self.num()?;
        if slot > 300 {
            return Err(fault("invalid slot"));
        }
        if op == 2 {
            return self.snapshot().write(e, slot);
        }
        let loaded = Save::read(e, if op == 12 { 0 } else { slot })?;
        if op == 1 {
            return self.restore(e, loaded.ok_or_else(|| fault("empty checkpoint"))?);
        }
        if op == 11 {
            if let Some(saved) = loaded {
                let b = &mut self.banks;
                let s = saved.banks;
                let len = b.bytes.len();
                transfer(&mut b.bytes, &s.bytes, 0, len)?;
                b.global_words = s.global_words;
                b.dwords = s.dwords;
            }
            return Ok(());
        }
        if op == 12 {
            let mut save = loaded.unwrap_or_else(|| self.snapshot());
            let b = &mut save.banks;
            merge(&mut b.flags, &self.banks.flags);
            merge(&mut b.bytes, &self.banks.bytes);
            merge(&mut b.global_words, &self.banks.global_words);
            merge(&mut b.dwords, &self.banks.dwords);
            if let (Some(N(d)), Some(N(s))) = (b.params.get_mut(53), self.banks.params.get(53)) {
                *d = (*d).max(*s);
            }
            return save.write(e, 0);
        }
        let [i, n] = self.args()?;
        let (i, n) = (i as usize, n as usize);
        if op <= 6 && loaded.is_none() {
            return Ok(());
        }
        let mut save = loaded.unwrap_or_else(|| {
            let mut s = self.snapshot();
            s.name.clear();
            s.banks.vars.fill(N(0));
            s.banks.params.fill(N(0));
            s.banks.flags.fill(0);
            if slot == 0 {
                s.name = b"FLAGINI.MES".to_vec()
            } else {
                s.banks.words.fill(0);
                s.banks.bytes.fill(0);
                s.banks.global_words.fill(0);
                s.banks.dwords.fill(0);
            }
            s
        });
        let (dst, src) = if op <= 6 {
            (&mut self.banks, &save.banks)
        } else {
            (&mut save.banks, &self.banks)
        };
        match op {
            3 | 7 => transfer(&mut dst.flags, &src.flags, i, n)?,
            4 | 8 => transfer(&mut dst.words, &src.words, i, n)?,
            5 | 9 => transfer(&mut dst.bytes, &src.bytes, i, n)?,
            6 | 10 => {
                let dest = dst
                    .params
                    .get_mut(
                        i..i.checked_add(n)
                            .ok_or_else(|| fault("FLAG variable range overflow"))?,
                    )
                    .ok_or_else(|| fault("FLAG variable range"))?;
                for (off, d) in dest.iter_mut().enumerate() {
                    *d = src.params.get(i + off).cloned().unwrap_or(N(0));
                }
            }
            _ => return Err(fault("unknown FLAG operation")),
        }
        if op >= 7 {
            save.write(e, slot)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_flag_and_checkpoint_extension_have_independent_boundaries() {
        let mut s = Save {
            name: b"FLOOR.MES".to_vec(),
            banks: Banks::default(),
            seed: Some(0x12345678),
        };
        s.banks.vars[3] = T(b"page".to_vec());
        s.banks.words[2] = 0x1234;
        s.banks.params[6] = T(b"item".to_vec());
        s.banks.bytes[3] = 0xfa;
        s.banks.global_words[8] = 0xabcd;
        s.banks.dwords[55] = 0xfedcba98;
        let data = s.encode(0).unwrap();
        let end = data.windows(EXTRA.len()).position(|s| s == EXTRA).unwrap();
        let raw = Save::decode(&data[..end]).unwrap();
        assert!(raw.playable());
        assert!(raw.seed.is_none());
        assert!(raw.banks.vars[3] == s.banks.vars[3]);
        assert!(raw.banks.params[6] == s.banks.params[6]);
        assert_eq!(raw.banks.words[2], 0x1234);
        assert_eq!(raw.banks.bytes[3], 0xfa);
        let host = Save::decode(&data).unwrap();
        assert_eq!(host.seed, s.seed);
        assert_eq!(host.banks.global_words[8], 0xabcd);
        assert_eq!(host.banks.dwords[55], 0xfedcba98);
        for at in [0, 259, 264, end - 1, end + 1, data.len() - 1] {
            assert!(Save::decode(&data[..at]).is_err());
        }
    }
    #[test]
    fn legacy_large_parameter_bank_roundtrips() {
        let mut data = OLD.to_vec();
        data.extend(5u32.to_le_bytes());
        data.extend(b"A.MES");
        for n in [1u32, 63, 10000] {
            data.extend(n.to_le_bytes());
        }
        data.extend(vec![0; 40004]);
        let save = Save::decode(&data).unwrap();
        let upgraded = Save::decode(&save.encode(99).unwrap()).unwrap();
        assert_eq!(upgraded.banks.params.len(), 10000);
        assert_eq!(upgraded.banks.flags, [63]);
        assert_eq!(upgraded.seed, Some(99));
    }
    #[test]
    fn invalid_flag_range_does_not_mutate_destination() {
        let mut data = [1u16, 2];
        assert!(transfer(&mut data, &[0, 0], 1, usize::MAX).is_err());
        assert_eq!(data, [1, 2]);
    }
}
