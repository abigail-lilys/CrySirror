// SPDX-License-Identifier: MPL-2.0
//! Convert individual operands at fetch time. Never rewrite the code buffer
//! or translate a byte PC through the length of a converted string.
use super::*;
use crate::script::string;

fn narrow(data: &mut &[u8], utf8: bool) -> Result<String> {
    let n = data
        .iter()
        .position(|b| *b == 0)
        .context("missing LUCA string terminator")?;
    let (bytes, rest) = data.split_at(n);
    *data = &rest[1..];
    if utf8 {
        return Ok(std::str::from_utf8(bytes)?.to_owned());
    }
    Ok(encoding_rs::SHIFT_JIS
        .decode_without_bom_handling_and_without_replacement(bytes)
        .context("invalid LUCA Shift-JIS")?
        .into_owned())
}

fn wide(data: &mut &[u8]) -> Result<String> {
    let mut units = Vec::new();
    loop {
        let unit = word(data)?;
        if unit == 0 {
            return Ok(String::from_utf16(&units)?);
        }
        units.push(unit);
    }
}

pub(crate) fn put(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let n = i16::try_from(s.encode_utf16().count()).context("LUCA converted string too long")?;
    out.extend(n.to_le_bytes());
    if n != 0 {
        out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        out.extend([0, 0]);
    }
    Ok(())
}

impl Dialect {
    fn languages(&self) -> usize {
        match self.name {
            "planetariansg" => 5,
            "air" | "kanon" | "harmonia" | "lunaria" | "summerpocketsrb" | "loopers" => 3,
            "butterflyspoisonbc" | "lb_en" => 2,
            _ => 1,
        }
    }

    // The host offers ja, en, zh-CN. Missing columns use the original
    // Japanese. Consume every physical column, including FR and zh-TW.
    fn columns(&self, data: &mut &[u8], out: &mut Vec<u8>, select: bool) -> Result<()> {
        let mut text = Vec::new();
        match self.name {
            "lb_en" => {
                text.push(wide(data)?);
                text.push(wide(data)?);
            }
            "island" | "flowers_psv" | "flowers2_psv" | "flowers3_psv" | "flowers4_psv" => {
                text.push(narrow(data, false)?)
            }
            "cl" => bail!("unverified CL text layout"),
            "tawl" => {
                text.push(string(data)?);
                ensure!(word(data)? == 0, "unsupported TAWL text option");
                if select {
                    text.push(string(data)?);
                } else if !data.is_empty() {
                    ensure!(word(data)? == 0, "unsupported TAWL message option");
                    text.push(narrow(data, true)?);
                }
            }
            _ => {
                text.push(string(data)?);
                if select || !text[0].is_empty() || data.len() > 5 {
                    for _ in 1..self.languages() {
                        text.push(string(data)?);
                    }
                }
            }
        }
        for i in [0, 1, if self.languages() == 5 { 3 } else { 2 }] {
            put(out, text.get(i).unwrap_or(&text[0]))?;
        }
        Ok(())
    }

    fn finish(&self, data: &[u8]) -> Result<()> {
        ensure!(
            data.is_empty() || (self.header == Header::Words && data == [0]),
            "unexpected LUCA operand tail ({} bytes)",
            data.len()
        );
        Ok(())
    }

    fn dialogue(&self, native: u8, log: bool, mut data: &[u8], out: &mut Vec<u8>) -> Result<()> {
        if log {
            ensure!(self.header == Header::Flags, "unknown legacy LOG operands");
            out.push(*data.split_off_first().context("missing LUCA log mode")?);
        }
        let implicit = matches!(
            self.name,
            "flowers"
                | "flowers4_psv"
                | "island"
                | "flowers_psv"
                | "flowers2_psv"
                | "flowers3_psv"
                | "tawl"
        );
        if self.header == Header::Words {
            // Text and character indices are not voice archive offsets.
            word(&mut data)?;
            if self.mnemonic(native) != Some("TALK2") {
                word(&mut data)?;
            }
        }
        let voice = if implicit { 0 } else { word(&mut data)? };
        out.extend(voice.to_le_bytes());
        self.columns(&mut data, out, false)?;
        if implicit {
            self.finish(data)?;
            out.push(11);
            data = &[];
        } else {
            out.push(
                *data
                    .split_off_first()
                    .context("missing LUCA text control")?,
            );
        }
        if !log {
            match data {
                [] if self.name != "harmonia" => out.extend([0; 4]),
                [_, _, _, _] if !matches!(self.name, "sp" | "cartagrahd") => out.extend(data),
                _ => bail!("unsupported LUCA MESSAGE suffix"),
            }
        } else {
            self.finish(data)?;
        }
        Ok(())
    }

    pub(super) fn operands<'a>(
        &self,
        native: u8,
        op: u8,
        raw: &'a [u8],
        out: &'a mut Vec<u8>,
    ) -> Result<&'a [u8]> {
        out.clear();
        let mut data = raw;
        let tagged = matches!(self.name, "tawl" | "cartagrahd" | "butterflyspoisonbc");
        let legacy = self.header != Header::Flags && !tagged;
        match op {
            LB_EMPTY | LB_UNDO => self.finish(data)?,
            LB_EX => {
                // 0x5164A0 consumes a single optional word before falling through.
                if !data.is_empty() {
                    word(&mut data)?;
                }
                self.finish(data)?;
            }
            LB_NAME | LB_SAYA => {
                let slot = word(&mut data)?;
                ensure!(
                    slot < if op == LB_SAYA { 400 } else { 32768 },
                    "invalid LB_EN caption index {slot}"
                );
                out.extend(slot.to_le_bytes());
                put(out, &wide(&mut data)?)?;
                if op == LB_SAYA {
                    put(out, &wide(&mut data)?)?;
                }
                self.finish(data)?;
            }
            LB_MOVE2 => {
                ensure!(
                    matches!(data.len(), 0..=3 | 5 | 7 | 9),
                    "invalid LB_EN MOVE2"
                );
                out.extend(data);
                out.resize(5.max(data.len()), 0);
                while out.len() < 9 {
                    out.extend(i16::MIN.to_le_bytes());
                }
            }
            LB_FW => {
                ensure!(matches!(data.len(), 0 | 2..=4), "invalid LB_EN FW");
                out.extend(data);
                out.resize(4, 0);
            }
            0x2b if self.name == "lb_en" => {
                // Win32 LOG carries only the voice ID and two terminated strings.
                out.push(0);
                out.extend(word(&mut data)?.to_le_bytes());
                self.columns(&mut data, out, false)?;
                self.finish(data)?;
                out.push(0x10);
            }
            0x2d if self.name == "lb_en" => {
                let mode = if data.is_empty() { 0 } else { word(&mut data)? };
                self.finish(data)?;
                out.extend(mode.to_le_bytes());
            }
            0x77 if self.name == "lb_en" => {
                put(out, &narrow(&mut data, false)?)?;
                out.extend(data);
            }
            super::LB_PT | super::LB_PTFUNC | super::LB_GMFUNC | super::LB_LBFUNC => {
                // Win32 SCRIPT.PAK: PT has no selector. The other calls
                // begin with a literal word followed by narrow expressions.
                let count = if op == super::LB_PT {
                    3
                } else {
                    let selector = word(&mut data)?;
                    out.extend(selector.to_le_bytes());
                    match (op, selector) {
                        (super::LB_PTFUNC, 0) => 3,
                        (super::LB_GMFUNC, 100) => 2,
                        (super::LB_GMFUNC, 1..=4 | 8..=30) | (super::LB_LBFUNC, 0..=6) => 0,
                        _ => bail!("unsupported game function selector {selector}"),
                    }
                };
                for _ in 0..count {
                    let expression = narrow(&mut data, false)?;
                    ensure!(!expression.is_empty(), "empty game function expression");
                    put(out, &expression)?;
                }
                self.finish(data)?;
            }
            super::LB_QUAKE => {
                let &[group, slot, wave, lo, hi, a, b, axis, hold, tail] = data else {
                    bail!("invalid SG_QUAKE length")
                };
                let period = i16::from_le_bytes([lo, hi]);
                let amplitude = i16::from_le_bytes([a, b]);
                ensure!(
                    matches!((group, slot), (255, 0 | 9) | (0..=4, 0..=9))
                        && matches!(wave, 1 | 5)
                        && matches!(axis, 0 | 2)
                        && ((period >= 2 && (hold != 0 || tail != 0))
                            || (period, amplitude, hold, tail) == (0, 0, 0, 0)),
                    "unsupported SG_QUAKE parameters"
                );
                return Ok(data);
            }
            super::LB_ACCESSORY => {
                let dest = word(&mut data)?;
                let _selection = word(&mut data)?;
                let _read = word(&mut data)?;
                let mode = word(&mut data)?;
                ensure!(
                    dest > 0 && dest < 32768 && dest / 2000 != 12 && mode <= 1,
                    "invalid LB_EN accessory selection"
                );
                let text = narrow(&mut data, false)?;
                ensure!(
                    !text.is_empty() && data.is_empty(),
                    "invalid LB_EN accessory option"
                );
                out.extend(dest.to_le_bytes());
                out.extend(mode.to_le_bytes());
                put(out, &text)?;
            }
            super::LB_KOEP => {
                ensure!(matches!(data.len(), 6 | 8), "invalid KOEP operands");
                return Ok(data);
            }
            super::LB_BATTLE => {
                let selector = word(&mut data)?;
                out.extend(selector.to_le_bytes());
                match selector {
                    1..=6
                    | 10
                    | 500
                    | 100
                    | 110..=112
                    | 200..=203
                    | 210..=215
                    | 220..=223
                    | 230..=234
                    | 510
                    | 250..=253
                    | 260..=263
                    | 65535 => (),
                    240 | 241 => {
                        for _ in 0..2 {
                            out.extend(word(&mut data)?.to_le_bytes());
                        }
                    }
                    242..=245 => out.extend(word(&mut data)?.to_le_bytes()),
                    101..=103 => {
                        if selector == 101 {
                            out.extend(word(&mut data)?.to_le_bytes());
                        }
                        loop {
                            put(out, &wide(&mut data)?)?;
                            put(out, &wide(&mut data)?)?;
                            if data.is_empty() {
                                break;
                            }
                            let actor = narrow(&mut data, false)?;
                            if actor.is_empty() {
                                break;
                            }
                            put(out, &actor)?;
                        }
                    }
                    400 | 410 | 420 => {
                        let count = match selector {
                            400 => 4,
                            410 => 1,
                            _ => 2,
                        };
                        for _ in 0..count {
                            put(out, &narrow(&mut data, false)?)?;
                        }
                    }
                    113 | 114 | 300..=302 => {
                        put(out, &narrow(&mut data, false)?)?;
                        if selector == 300 {
                            put(out, &narrow(&mut data, false)?)?;
                        }
                    }
                    _ => bail!("unsupported BATTLE selector {selector}"),
                }
                ensure!(data.is_empty(), "unsupported BATTLE {selector} tail");
            }
            super::LB_BG | super::LB_RESTORE_BG if self.name == "lb_en" => self.finish(data)?,
            0x24 | 0x2b => self.dialogue(native, op == 0x2b, data, out)?,
            0x4a if self.name == "lb_en" && data.len() == 4 => {
                out.extend(data);
                out.extend([0, 0]);
            }
            // 0x48A270 case 34 supplies twenty ticks when omitted.
            0x29 if self.name == "lb_en" && data.is_empty() => out.extend(20u16.to_le_bytes()),
            0x28 => {
                let short = self.name == "flowers_psv";
                out.extend(
                    data.split_off(..if short { 6 } else { 8 })
                        .context("short LUCA SELECT")?,
                );
                if short {
                    out.extend([0, 0]);
                }
                self.columns(&mut data, out, true)?;
                if self.name == "lb_en" {
                    // Win32 0x5164A0. Two history options follow the
                    // bilingual list. Retain them for the choice owner.
                    let mut tail = data;
                    let kind = word(&mut tail)?;
                    let slots = word(&mut tail)?;
                    ensure!(
                        kind <= 1 && slots <= 10 && word(&mut tail)? == 0 && tail.is_empty(),
                        "invalid LB_EN SELECT options"
                    );
                    if kind != 0 || slots != 0 {
                        out.extend(data);
                    }
                } else if self.name == "sp" {
                    ensure!(data == [0; 6], "unsupported legacy SELECT flags");
                } else if self.header == Header::Words {
                    self.finish(data)?;
                } else {
                    out.extend(data);
                }
            }
            // The expression VM reads the original language. Validate
            // the filename and all translation lanes before assigning it.
            0x1d if matches!(
                self.name,
                "air" | "planetariansg" | "summerpocketsrb" | "lunaria"
            ) =>
            {
                if self.name == "air" {
                    word(&mut data)?;
                    narrow(&mut data, true)?;
                } else {
                    string(&mut data)?;
                }
                out.extend(word(&mut data)?.to_le_bytes());
                let jp = string(&mut data)?;
                if !jp.is_empty() || !data.is_empty() {
                    for _ in 1..self.languages() {
                        string(&mut data)?;
                    }
                }
                self.finish(data)?;
                put(out, &jp)?;
            }
            0x1d if legacy && !matches!(self.name, "sp" | "cl" | "flowers") => {
                out.extend(word(&mut data)?.to_le_bytes());
                let s = if self.name == "lb_en" {
                    wide(&mut data)?
                } else {
                    narrow(&mut data, false)?
                };
                put(out, &s)?;
                self.finish(data)?;
            }
            // A plain SP background has no transform when all three
            // option words are zero. Keep nonzero layouts unsupported.
            0x37 if self.name == "sp"
                && raw.len() == 10
                && raw[..2] == [0, 0]
                && raw[4..] == [0; 6] =>
            {
                return Ok(&raw[..4]);
            }
            // 0x48A270 cases 44 and 47 read signed word positions.
            // Standing characters use the middle of the stage baseline.
            0x37 if self.name == "lb_en"
                && raw.len() == 10
                && raw[0] == 1
                && raw[4..6] == [0, 0] =>
            {
                out.extend(&raw[..6]);
                lb_position(out, &raw[6..])?;
            }
            0x3a if self.name == "lb_en" && raw.len() == 9 && raw[0] == 1 && raw[2] == 0 => {
                out.extend(&raw[..2]);
                out.extend([0, 0]);
                out.extend(&raw[3..5]);
                lb_position(out, &raw[5..])?;
            }
            0x01 if self.name == "lb_en" => {
                let key = word(&mut data)?;
                out.extend(key.to_le_bytes());
                if (key as i16) < 0 {
                    put(out, &narrow(&mut data, false)?)?;
                }
                let value = if data.is_empty() { 0 } else { word(&mut data)? };
                out.extend(value.to_le_bytes());
                self.finish(data)?;
            }
            0x00 | 0x03..=0x0a if legacy => {
                let dest = word(&mut data)?;
                out.extend(dest.to_le_bytes());
                if (dest as i16) < 0 && !matches!(op, 5..=7) {
                    put(out, &narrow(&mut data, false)?)?;
                }
                put(out, &narrow(&mut data, false)?)?;
                if op == 10 {
                    put(out, &narrow(&mut data, false)?)?;
                }
                if self.header == Header::Words && data.len() % 2 == 1 {
                    ensure!(data.last() == Some(&0), "invalid LUCA expression pad");
                    data = &data[..data.len() - 1];
                }
                ensure!(
                    matches!(data.len(), 0 | 2),
                    "invalid LUCA expression offset"
                );
                out.extend(data);
            }
            0x10 if self.header == Header::Words || matches!(self.name, "cartagrahd" | "lb_en") => {
                if tagged {
                    word(&mut data)?;
                }
                put(out, &narrow(&mut data, tagged)?)?;
                let stride = if tagged { 6 } else { 4 };
                ensure!(data.len() >= stride, "missing LUCA ONGOTO target");
                let mut targets = data.chunks_exact(stride);
                for target in &mut targets {
                    if tagged {
                        ensure!(target[..2] == [0, 0], "unsupported ONGOTO target tag");
                    }
                    out.extend([0, 0]);
                    out.extend(&target[stride - 4..]);
                }
                self.finish(targets.remainder())?;
            }
            0x12 | 0x13 | 0x15 | 0x16 if legacy || tagged => {
                if op == 0x16 {
                    out.extend(word(&mut data)?.to_le_bytes());
                } else if tagged {
                    word(&mut data)?;
                }
                put(out, &narrow(&mut data, tagged)?)?;
                if op != 0x15 || data.len() >= 4 {
                    out.extend(data.split_off(..4).context("missing LUCA branch PC")?);
                }
                if op == 0x16 && self.name == "lb_en" {
                    // 0x515190 reads at most ten zero-terminated expressions.
                    for _ in 0..10 {
                        if data.is_empty() {
                            break;
                        }
                        put(out, &narrow(&mut data, false)?)?;
                    }
                }
                self.finish(data)?;
            }
            _ => return Ok(raw),
        }
        Ok(out)
    }
}

fn lb_position(out: &mut Vec<u8>, mut data: &[u8]) -> Result<()> {
    for base in [640., 720.] {
        let n = word(&mut data)? as i16;
        ensure!(n != i16::MIN, "unsupported LB_EN inherited position");
        out.extend((f32::from(n) - base).to_le_bytes());
    }
    Ok(())
}
