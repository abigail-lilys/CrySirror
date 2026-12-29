// SPDX-License-Identifier: MPL-2.0
//! Never 7 Windows append scenarios. SCRIP-400 is line-oriented Shift-JIS.
//! Resolve its labels, registers and resource names into the existing script
//! representation so waits, choices, saves and branching use the same VM.
use crate::resources::Files;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

pub(super) fn entries(files: &dyn Files) -> Result<Vec<String>> {
    let mut entries = vec![];
    for path in files.append_files() {
        if files.size(&path)?.unwrap_or(0) >= 9 && files.read(&path, 0, 9)? == b"SCRIP-400" {
            entries.push(path);
        }
    }
    entries.sort();
    Ok(entries)
}

#[derive(Default)]
struct Builder {
    code: Vec<u8>,
    blocks: Vec<usize>,
    labels: BTreeMap<String, u16>,
    targets: Vec<(usize, String)>,
    files: Vec<Vec<u8>>,
    talks: Vec<Vec<u8>>,
    text: Vec<u8>,
    registers: BTreeMap<String, u16>,
    values: BTreeMap<String, u16>,
}

fn immediate(n: u16) -> [u8; 4] {
    [0xa0 | (n >> 8) as u8, n as u8, 0, 0]
}
fn read(files: &dyn Files, name: &str) -> Result<String> {
    let len = files.size(name)?.context("missing append scenario")?;
    ensure!(len <= 4 * 1024 * 1024, "KID append scenario too large");
    let data = files.read(name, 0, len as usize)?;
    let (text, _, error) = encoding_rs::SHIFT_JIS.decode(&data);
    ensure!(!error, "invalid Shift-JIS in KID append scenario");
    Ok(text.into_owned())
}
fn bytes(text: &str) -> Result<Vec<u8>> {
    let (raw, _, error) = encoding_rs::SHIFT_JIS.encode(text);
    ensure!(!error && !raw.contains(&0), "invalid append text");
    Ok(raw.into_owned())
}
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|s| s.split("//").next().unwrap_or("").trim())
        .filter(|s| !s.is_empty())
}
fn value(s: &str, table: &BTreeMap<String, u16>, default: u16) -> Result<u16> {
    if s.is_empty() {
        return Ok(default);
    }
    // Misspelled symbols used in the bundled Windows append scenarios.
    let s = match s {
        "bg_" => return Ok(default),
        "bg_clrcle1" => "bg_circle1",
        "bg_clrcle2" => "bg_circle2",
        "eff_fog_off" => "eff_fog_c_off",
        _ => s,
    };
    let v = s
        .parse()
        .ok()
        .or_else(|| table.get(s).copied())
        .with_context(|| format!("KID append operand {s}"))?;
    ensure!(v < 4096, "append operand out of range");
    Ok(v)
}
impl Builder {
    fn register(&mut self, name: &str) -> Result<u16> {
        ensure!(self.registers.len() < 256, "too many append registers");
        let next = 1400 + self.registers.len() as u16;
        Ok(*self.registers.entry(name.into()).or_insert(next))
    }
    fn number(&mut self, n: u16) {
        self.code.extend(immediate(n));
    }
    fn var(&mut self, n: u16) {
        self.code.extend([0x28, 9]);
        self.code.extend(&immediate(n)[..3]);
    }
    fn file(&mut self, s: &str) -> Result<()> {
        ensure!(
            s.is_ascii() && !s.is_empty() && !s.contains(['/', '\\', '\0']),
            "invalid KID resource name"
        );
        self.code.extend([0; 4]);
        self.code
            .extend(u16::try_from(self.files.len())?.to_le_bytes());
        self.files.push([s.as_bytes(), &[0]].concat());
        Ok(())
    }
    fn target(&mut self, label: &str) {
        self.targets
            .push((self.code.len(), label.trim().trim_start_matches(':').into()));
        self.code.extend([0, 0]);
    }
    fn flush(&mut self) -> Result<()> {
        if !self.text.is_empty() {
            self.code.push(0xff);
            self.code
                .extend(u16::try_from(self.talks.len())?.to_le_bytes());
            self.text.push(0);
            self.talks.push(std::mem::take(&mut self.text));
        }
        Ok(())
    }
    fn dialogue(&mut self, mut line: &str) -> Result<()> {
        while let Some((plain, rest)) = line.split_once('\\') {
            self.text.extend(bytes(plain)?);
            let mut chars = rest.chars();
            let op = chars.next().context("truncated append escape")?;
            line = chars.as_str();
            match op {
                '　' => self.text.extend(bytes("　")?),
                'n' => self.text.push(1),
                'k' => self.text.push(2),
                'p' => self.text.extend([2, 3]),
                'w' | 'c' => {
                    let (args, tail) = line.split_once(';').context("missing append terminator")?;
                    line = tail;
                    if op == 'w' && !args.is_empty() {
                        self.text.push(4);
                        self.text.extend(immediate(value(args, &self.values, 0)?));
                    } else if op == 'c' {
                        let (a, b) = args.split_once(',').context("append colour pair")?;
                        self.text.push(5);
                        for arg in [a, b] {
                            self.text.extend(immediate(value(arg, &self.values, 0)?));
                        }
                    }
                }
                _ => bail!("KID append escape {op}"),
            }
        }
        self.text.extend(bytes(line)?);
        Ok(())
    }
    fn compile(mut self, source: &str, name: &str) -> Result<Vec<u8>> {
        self.blocks.push(0);
        let mut input = lines(source).skip_while(|s| !s.eq_ignore_ascii_case("reg"));
        ensure!(
            input.next().is_some() && input.next() == Some("{"),
            "KID append header"
        );
        ensure!(
            input.by_ref().any(|s| s == "}"),
            "unterminated append register block"
        );
        while let Some(raw) = input.next() {
            if !raw.starts_with(|c: char| c.is_ascii_alphabetic() || c == ':') {
                self.dialogue(raw)?;
                continue;
            }
            self.flush()?;
            let line = raw.to_ascii_lowercase();
            if let Some(key) = line.strip_prefix(':') {
                self.labels
                    .insert(key.trim().into(), u16::try_from(self.blocks.len())?);
                self.blocks.push(self.code.len());
                continue;
            }
            let (op, args) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
            let args = args.trim();
            // DispBG accepts an optional comma after the quoted filename.
            let normalized;
            let args = if op == "dispbg"
                && let Some(rest) = args.strip_prefix('"')
                && let Some((file, tail)) = rest.split_once('"')
            {
                normalized = format!(
                    "{file},{}",
                    tail.trim_start().strip_prefix(',').unwrap_or(tail)
                );
                normalized.as_str()
            } else {
                args
            };
            let parts: Vec<_> = args
                .split(',')
                .map(|a| a.trim().trim_matches('"'))
                .collect();
            let part = |i: usize| parts.get(i).copied().unwrap_or("");
            let num = |i, default| value(part(i), &self.values, default);
            match op {
                "end" => self.code.extend([0, 6]),
                "load" => {
                    let (folder, _) = name.rsplit_once('/').context("append folder")?;
                    let next = part(0);
                    ensure!(
                        next.ends_with(".snr")
                            && !next.contains(['/', '\\', '\0'])
                            && next.is_ascii(),
                        "invalid append target"
                    );
                    self.code.extend([0x10, 4]);
                    self.code.extend(format!("{folder}/{next}\0").bytes());
                }
                "goto" => {
                    self.code.extend([0, 7]);
                    self.target(args);
                }
                "if" => {
                    let (condition, label) = args.split_once(',').context("append branch")?;
                    let (test, code) = [("==", 12), (">", 17), ("<", 16)]
                        .into_iter()
                        .find(|(s, _)| condition.contains(s))
                        .context("append comparison")?;
                    let (key, rhs) = condition.split_once(test).unwrap();
                    let reg = self.register(key.trim())?;
                    self.code.extend([0, 10, 1]);
                    self.var(reg);
                    self.code.extend([code, 1]);
                    self.number(value(rhs.trim(), &self.values, 0)?);
                    self.target(label);
                }
                "select" => {
                    ensure!(input.next() == Some("{"), "append choice block");
                    for i in 0.. {
                        let item = input.next().context("unterminated append choice")?;
                        if item == "}" {
                            ensure!(i > 0, "empty append choice");
                            break;
                        }
                        self.text.extend([11, u8::try_from(i)?]);
                        self.text.extend(bytes(item.trim_matches('"'))?);
                    }
                    self.flush()?;
                    let reg = self.register(args)?;
                    self.code.extend([0x10, 3]);
                    self.number(reg);
                }
                "wait" => {
                    self.code.extend([0, 5]);
                    self.number(num(0, 0)?);
                }
                "playbgm" => {
                    self.code.extend([16, 6]);
                    self.number(num(0, 0)?);
                }
                "stopbgm" => self.code.extend([16, 7]),
                "playse" => {
                    self.code.extend([16, 8]);
                    self.code.extend(format!("SE{:03}\0", num(0, 0)?).bytes());
                    self.number(1);
                }
                "stopse" => self.code.extend([16, 9]),
                "timedisp" => {
                    for (i, at) in [252, 253].into_iter().enumerate() {
                        let v = value(part(i), &self.values, 0)?;
                        self.assign(at, v);
                    }
                }
                "calender" => {
                    self.code.extend([16, 27]);
                    let id = num(0, 0)?;
                    let page = match id {
                        0..=3 => (id + 1).to_string(),
                        4..=8 => {
                            format!("5{}", ["yu", "ha", "sa", "ku", "iz"][usize::from(id - 4)])
                        }
                        9 => "6".into(),
                        10 => "7".into(),
                        id => bail!("unknown KID calendar image {id}"),
                    };
                    self.file(&format!("bgcal{page}"))?;
                }
                "textmode" => {
                    self.code.extend([16, 26]);
                    self.number(num(0, 0)?);
                }
                "dispbg" | "clrbg" => {
                    let clear = op == "clrbg";
                    let transition = num(usize::from(!clear), 0)?;
                    let tail = num(3, 0)?;
                    if clear {
                        let color = num(2, 0)?;
                        self.code.extend([16, 15]);
                        self.number(color);
                    } else {
                        self.code.extend([16, 12]);
                        self.file(part(0))?;
                        self.number(tail);
                    }
                    self.number(transition);
                    self.number(value(part(if clear { 1 } else { 2 }), &self.values, 2)?);
                }
                "movebg" => {
                    let (a, b) = (num(0, 0)?, num(1, 0)?);
                    self.code.extend([16, 14]);
                    self.number(a);
                    self.number(b);
                }
                "dispcha" | "dispcha2" => {
                    let (look, pos) = (num(2, 0)?, num(3, 1)?);
                    if op == "dispcha" {
                        self.code.extend([16, 17]);
                        self.number(num(0, 0)?);
                        self.file(part(1))?;
                        self.number(pos);
                    } else {
                        self.code.extend([16, 20]);
                        self.file(part(0))?;
                        self.number(pos);
                        self.file(part(1))?;
                    }
                    self.number(look);
                }
                "clrcha" | "movecha" => {
                    let (slot, pos) = (num(0, 0)?, num(1, 0)?);
                    self.code.extend([16, if op == "clrcha" { 18 } else { 19 }]);
                    self.number(slot);
                    self.number(pos);
                }
                "clrcha2" => {
                    self.code.extend([16, 21]);
                    self.number(num(0, 0)?);
                }
                "effect" | "effectoff" => {
                    let (code, ids): (u8, &[u16]) = if op == "effect" {
                        (
                            1,
                            &[
                                4, 5, 6, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 24, 22, 23, 26,
                                27, 28, 29, 30, 32,
                            ],
                        )
                    } else {
                        (2, &[8, 11, 12, 0, 0, 4, 6, 7, 13])
                    };
                    let id = value(
                        args.split_whitespace().next().unwrap_or(""),
                        &self.values,
                        0,
                    )?;
                    self.code.extend([16, code]);
                    self.number(*ids.get(id as usize).context("append effect index")?);
                }
                _ if args.starts_with('=') => {
                    let reg = self.register(op)?;
                    self.assign(reg, value(args[1..].trim(), &self.values, 0)?);
                }
                _ => bail!("KID append command {op}"),
            }
        }
        self.flush()?;
        self.code.extend([0, 6]);
        for (at, key) in self.targets {
            let to = self
                .labels
                .get(&key)
                .with_context(|| format!("unknown append label {key}"))?;
            self.code[at..at + 2].copy_from_slice(&to.to_le_bytes());
        }
        let start = 12 + 4 * self.blocks.len();
        let talks = start + self.code.len();
        let files = talks + 4 * self.talks.len();
        let mut out = b"SC3\0".to_vec();
        for offset in [talks, files]
            .into_iter()
            .chain(self.blocks.into_iter().map(|n| n + start))
        {
            out.extend(u32::try_from(offset)?.to_le_bytes());
        }
        out.extend(self.code);
        let mut offset = files + 4 * self.files.len();
        for data in self.talks.iter().chain(&self.files) {
            out.extend(u32::try_from(offset)?.to_le_bytes());
            offset += data.len();
        }
        for data in self.talks.into_iter().chain(self.files) {
            out.extend(data);
        }
        Ok(out)
    }
    fn assign(&mut self, reg: u16, v: u16) {
        self.code.push(0xfe);
        self.var(reg);
        self.code.extend([0x14, 1]);
        self.number(v);
    }
}

pub(super) fn compile(files: &dyn Files, entries: &[String], name: &str) -> Result<Vec<u8>> {
    ensure!(
        files.append_files().iter().any(|n| n == name),
        "unlisted append scenario"
    );
    let folder = name.rsplit_once('/').context("append path")?.0;
    let first = if entries.iter().any(|e| e == name) {
        name
    } else {
        entries
            .iter()
            .find(|e| {
                e.rsplit_once('/')
                    .is_some_and(|(parent, _)| parent == folder)
            })
            .context("missing SCRIP-400 header")?
    };
    let header = read(files, first)?;
    let mut builder = Builder::default();
    for s in lines(&header)
        .skip_while(|s| *s != "{")
        .skip(1)
        .take_while(|s| *s != "}")
    {
        let key = s.to_ascii_lowercase();
        builder.register(&key)?;
    }
    for s in lines(&header).take_while(|s| !s.starts_with(':')) {
        if let Some((k, v)) = s.split_once('=')
            && let Ok(v) = v.trim().parse::<u16>()
        {
            builder
                .values
                .entry(k.trim().to_ascii_lowercase())
                .or_insert(v);
        }
    }
    let source = if first == name {
        header
    } else {
        read(files, name)?
    };
    builder
        .compile(&source, name)
        .with_context(|| format!("KID {name}"))
}
