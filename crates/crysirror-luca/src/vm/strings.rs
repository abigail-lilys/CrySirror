// SPDX-License-Identifier: MPL-2.0
//! Harmonia 0x19AA50, 0x19AE10 and 0x19B010. Expressions read the
//! first language. The two other fixed references survive native saves.
use super::*;
use crate::profile::{LB_NAME, LB_SAYA};

#[derive(Default, Clone)]
pub(super) struct Strings {
    lb_en: bool,
    talk_names: BTreeMap<u16, String>,
    saya: BTreeMap<u16, [String; 2]>,
    pub refs: BTreeMap<u16, [u16; 3]>,
    pub(super) table: BTreeMap<u16, String>,
    dynamic: BTreeMap<u16, ([u16; 3], String)>,
    modified: bool,
}

pub(super) fn terminated(data: &mut &[u8]) -> Result<String> {
    let mut units = Vec::new();
    loop {
        let unit = word(data)?;
        if unit == 0 {
            return Ok(String::from_utf16(&units)?);
        }
        units.push(unit);
    }
}

impl Strings {
    pub fn load(game: &Harmonia, cx: &DecodeContext) -> Result<Self> {
        let mut bank = Self {
            lb_en: game.lb_en(),
            ..Self::default()
        };
        if let Some(id) = game.scripts.resolve("_varstr") {
            let table = crysirror_resource::read_all(&*game.scripts.open(id, cx)?, 64 << 10)?;
            let mut pc = 0;
            while pc < table.len() {
                let mut scratch = Vec::new();
                let r = game.decode(&table, pc, &mut scratch)?;
                ensure!(
                    r.opcode == 0x1d && (game.dialect.is_some() || r.flags == 1),
                    "invalid LUCA string table"
                );
                bank.set(r.operands)?;
                pc = r.next;
            }
        }
        // 0x4B9D00 and 0x5E4CD0 load separate resources, outside SEEN.
        if bank.lb_en {
            for (name, op) in [("_TALKNAME", LB_NAME), ("_SAYAVOICE", LB_SAYA)] {
                let Some(id) = game.scripts.resolve(name) else {
                    continue;
                };
                let table = crysirror_resource::read_all(&*game.scripts.open(id, cx)?, 1 << 20)?;
                let mut pc = 0;
                let mut scratch = Vec::new();
                while pc < table.len() {
                    cx.check_cancelled()?;
                    let r = game.decode(&table, pc, &mut scratch)?;
                    ensure!(r.opcode == op, "unexpected LB_EN {name} record at {pc}");
                    bank.caption_row(op, r.operands)?;
                    pc = r.next;
                }
            }
        }
        Ok(bank)
    }
    fn caption_row(&mut self, op: u8, mut data: &[u8]) -> Result<()> {
        let id = word(&mut data)?;
        let text = string(&mut data)?;
        if op == LB_SAYA {
            let en = string(&mut data)?;
            ensure!(id < 400 && data.is_empty(), "invalid SAYAVOICETEXT");
            self.saya.insert(id, [text, en]);
        } else {
            ensure!(
                op == LB_NAME && id <= i16::MAX as u16 && data.is_empty(),
                "invalid TALKNAME_SET"
            );
            self.talk_names.insert(id, text);
        }
        Ok(())
    }

    // 0x5E4FF0 accepts direct caption slots and two disjoint voice ranges.
    pub(super) fn saya_voice(&self, voice: u16) -> Option<&[String; 2]> {
        let slot = match voice {
            38670..=38680 => voice - 38670,
            40898..=41247 => voice - 40887,
            0..=399 => voice,
            _ => return None,
        };
        self.saya.get(&slot)
    }

    pub fn can_save(&self) -> bool {
        self.dynamic.is_empty() && !self.modified
    }
    fn set(&mut self, mut data: &[u8]) -> Result<()> {
        let id = word(&mut data)?;
        let text = string(&mut data)?;
        ensure!(
            (if self.lb_en {
                id < 582
            } else {
                (201..=10200).contains(&id)
            }) && data.is_empty(),
            "invalid LUCA VARSTR_SET"
        );
        self.table.insert(id, text);
        Ok(())
    }
    pub fn get(&self, id: u16) -> Result<&str> {
        if let Some((_, text)) = self.dynamic.get(&id) {
            return Ok(text);
        }
        ensure!(
            self.lb_en || !matches!(id, 2 | 3),
            "LUCA system string {id} is unavailable"
        );
        let reference = self.refs.get(&id).context("unbound LUCA string")?[0];
        if reference == 0 && !self.lb_en {
            return Ok("");
        }
        Ok(self
            .table
            .get(&reference)
            .context("missing LUCA string reference")?)
    }

    pub fn execute(&mut self, op: u8, mut data: &[u8]) -> Result<()> {
        if self.lb_en && matches!(op, LB_NAME | LB_SAYA) {
            self.caption_row(op, data)?;
            self.modified = true;
            return Ok(());
        }
        if op == 0x1d {
            self.set(data)?;
            self.modified = true;
            return Ok(());
        }
        let id = word(&mut data)?;
        if op == 0x1e {
            ensure!((101..201).contains(&id), "invalid LUCA VARSTR_ALLOC index");
            let mut limits = [0; 3];
            for n in &mut limits {
                if !data.is_empty() {
                    *n = word(&mut data)?;
                    ensure!(*n <= 32767, "negative LUCA string capacity");
                }
            }
            ensure!(data.is_empty(), "trailing LUCA VARSTR_ALLOC operands");
            let (sizes, _) = self.dynamic.entry(id).or_default();
            for (size, limit) in sizes.iter_mut().zip(limits) {
                if *size == 0 {
                    *size = limit;
                }
            }
            return Ok(());
        }
        // LITBUS_WIN32 0x4894A0 case 0B and 0x490C70. Eight
        // bilingual pointer pairs. Index zero is a real table entry.
        if self.lb_en && op == 0x0b {
            ensure!(id < 8, "invalid LB_EN VARSTR slot");
            let mut refs = [0u16; 3];
            for i in 0..2 {
                let n = if data.is_empty() {
                    u16::MAX
                } else {
                    word(&mut data)?
                };
                refs[i] = if n == u16::MAX { refs[0] } else { n };
                ensure!(refs[i] < 582, "invalid LB_EN string index");
            }
            ensure!(data.is_empty(), "trailing LB_EN VARSTR data");
            refs[2] = refs[0];
            self.refs.insert(id, refs);
            return Ok(());
        }
        let mode = word(&mut data)?;
        if op == 0x0b && (1..=100).contains(&id) {
            ensure!(mode == 0, "unsupported LUCA VARSTR mode");
            let mut refs = [0; 3];
            for i in 0..3 {
                let n = if data.is_empty() {
                    u16::MAX
                } else {
                    word(&mut data)?
                };
                refs[i] = if n == u16::MAX { refs[0] } else { n };
            }
            ensure!(data.is_empty(), "trailing LUCA VARSTR operands");
            self.refs.insert(id, refs);
            return Ok(());
        }
        let (limits, old) = self.dynamic.get(&id).context("unallocated LUCA string")?;
        let mut result = if op == 0x0c {
            old.clone()
        } else {
            String::new()
        };
        // This executable dispatches each language operand to lane zero.
        for _ in 0..3 {
            let text = match mode {
                1 => terminated(&mut data)?,
                2 => self.get(word(&mut data)?)?.to_owned(),
                _ => bail!("unsupported LUCA dynamic string mode {mode}"),
            };
            if op == 0x0b {
                result.clear();
            }
            result.push_str(&text);
        }
        ensure!(data.is_empty(), "trailing LUCA string operands");
        let units = result
            .encode_utf16()
            .take(limits[0] as usize)
            .collect::<Vec<_>>();
        self.dynamic.get_mut(&id).unwrap().1 = String::from_utf16(&units)?;
        Ok(())
    }
}

// LB_EN uses the same eight bilingual VARSTR slots in commentary and
// story dialogue. Expand before rendering so backlog entries keep the
// text shown at this PC, even when the next batter changes the slots.
impl Strings {
    pub(super) fn caption(
        &self,
        text: &mut String,
        lookup: &mut dyn FnMut(u16) -> Result<i32>,
    ) -> Result<()> {
        // The leading grave accent and @ delimit the speaker. Keep the
        // name in the flat dialogue and history, without the script tags.
        if let Some((speaker, body)) = text.strip_prefix('`').and_then(|s| s.split_once('@')) {
            *text = if speaker.is_empty() {
                body.to_owned()
            } else {
                format!("{speaker}  {body}")
            };
        }
        // The English scripts use ornamental quotation marks absent from
        // the default player font. Preserve their opening/closing direction.
        if text.contains(['❝', '❞']) {
            *text = text.replace('❝', "“").replace('❞', "”");
        }
        if !text.contains('$') {
            return Ok(());
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some((plain, tail)) = rest.split_once('$') {
            out.push_str(plain);
            rest = tail;
            if let Some(after) = tail.strip_prefix('d') {
                out.push('\n');
                rest = after;
            } else if let Some(body) = tail.strip_prefix('(') {
                let (key, after) = body.split_once(')').context("unterminated LB name")?;
                let (slot, lane) = key.split_once(',').context("invalid LB name")?;
                let slot = slot.parse::<u16>()?;
                let lane = lane.parse::<usize>()?;
                ensure!(slot < 8 && lane < 2, "invalid LB name index");
                let id = self
                    .refs
                    .get(&slot)
                    .with_context(|| format!("missing LB name slot {slot}"))?[lane];
                out.push_str(self.table.get(&id).context("missing LB name reference")?);
                rest = after;
            } else if tail.starts_with("v(") || tail.starts_with("V(") {
                let (expr, after) = tail[2..]
                    .split_once(')')
                    .context("unterminated LB counter")?;
                let value = expression::evaluate(expr, self, lookup)?;
                for ch in value.to_string().chars() {
                    out.push(if tail.starts_with('V') && ch.is_ascii_digit() {
                        char::from_u32(ch as u32 + 0xfee0).unwrap_or(ch)
                    } else {
                        ch
                    });
                }
                rest = after;
            } else {
                out.push('$');
            }
            ensure!(out.len() <= 65536, "LB caption expansion limit");
        }
        out.push_str(rest);
        *text = out;
        Ok(())
    }
}

#[cfg(test)]
mod lb_tests {
    use super::*;

    #[test]
    fn independent_caption_slots_and_voice_aliases() -> Result<()> {
        let mut strings = Strings {
            lb_en: true,
            ..Default::default()
        };
        for (i, voice) in [
            (0, 38670),
            (10, 38680),
            (11, 40898),
            (360, 41247),
            (399, 399),
        ] {
            let mut data = (i as u16).to_le_bytes().to_vec();
            crate::profile::put_string(&mut data, "ja")?;
            strings.execute(LB_NAME, &data)?;
            crate::profile::put_string(&mut data, "en")?;
            strings.execute(LB_SAYA, &data)?;
            assert_eq!(strings.talk_names[&i], "ja");
            assert_eq!(strings.saya_voice(voice).unwrap(), &["ja", "en"]);
        }
        assert!(strings.table.is_empty());
        for id in [400, 38669, 38681, 40897, 41248] {
            assert!(strings.saya_voice(id).is_none());
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires CRYSIRROR_TEST_LB_EN"]
    fn lb_en_installation_saya_table() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
        let cx = DecodeContext::new(crysirror_core::state::ClientId(1));
        let cfg =
            serde_json::from_value(serde_json::json!({"dialect":"lb_en","entry":"SEEN8590"}))?;
        let pak = Arc::new(crysirror_core::service::MemoryAssetReader(
            std::fs::read(root.join("files/SCRIPT.PAK"))?.into(),
        ));
        let game = Harmonia::direct(pak, &cfg, &cx)?;
        let bank = Strings::load(&game, &cx)?;
        assert_eq!(bank.saya.len(), 361);
        for (slot, id) in (38670..=38680).chain(40898..=41247).enumerate() {
            assert_eq!(bank.saya_voice(id), Some(&bank.saya[&(slot as u16)]));
        }
        Ok(())
    }
}
