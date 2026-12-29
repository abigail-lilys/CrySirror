// SPDX-License-Identifier: MPL-2.0
//! Declarative profiles for the original ERIS 0.92 sample.
use crate::design::{Action, Button, ChoiceGeometry};
use crate::source::{blocks, command, integer_expr, line_code, normalize, num, relative, string};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

fn literal(value: &str) -> Result<String> {
    ensure!(
        value.starts_with('"') && value.ends_with('"'),
        "expected ERIS literal"
    );
    let value = string(value);
    relative(value)?;
    Ok(value.into())
}

#[derive(Default)]
struct Widget {
    images: Option<[String; 2]>,
    xy: Option<[i32; 2]>,
}

pub(crate) struct Title {
    pub buttons: Vec<Button>,
    pub starts: BTreeMap<i32, String>,
    pub bgm: Option<String>,
}

impl Title {
    pub(crate) fn parse(input: &str) -> Result<Self> {
        let source = blocks(input)?;
        let mut sections = ("".to_string(), false);
        let mut clear = None;
        let mut bindings = BTreeMap::new();
        let mut starts = BTreeMap::new();
        let mut buttons = vec![];
        let mut bgm = None;
        let mut widget = Widget::default();
        for line in source
            .lines()
            .map(line_code)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if line.starts_with('#') {
                sections = (normalize(line), true);
                continue;
            }
            if line.eq_ignore_ascii_case("RETURN[]") {
                ensure!(clear.is_none(), "unclosed legacy ERIS title condition");
                sections.1 = false;
            }
            if !sections.1 || matches!(line, "{" | "}") {
                continue;
            }
            match sections.0.as_str() {
                "ES.SCENETITLE.DEFINE" => {
                    if let Some((var, value)) = line.split_once('=')
                        && var.trim().starts_with("@es.CNUM.TITLE.")
                    {
                        let var = var.trim().to_ascii_uppercase();
                        ensure!(
                            bindings.insert(var, num(value.trim())?).is_none(),
                            "duplicate title binding"
                        );
                        continue;
                    }
                    match command(line)? {
                        ("TITLE.BGM", a) if a.len() == 1 => {
                            ensure!(bgm.replace(literal(a[0])?).is_none(), "duplicate title BGM");
                        }
                        ("TITLE.STARTLABEL", a) if a.len() == 2 => {
                            let id = num(a[0])?;
                            ensure!((1..=20).contains(&id), "legacy ERIS title start index");
                            ensure!(
                                starts.insert(id, normalize(string(a[1]))).is_none(),
                                "duplicate legacy title start"
                            );
                        }
                        _ => bail!("unsupported legacy ERIS title declaration {line}"),
                    }
                }
                "ES.SCENETITLE.BTNSET" => {
                    match line {
                        // Fresh ERIS profile: its initial global bank is zero.
                        "IF[@G.I(1234)==0]" => {
                            ensure!(
                                clear.replace(false).is_none(),
                                "nested legacy title condition"
                            );
                            continue;
                        }
                        "ELSE[]" => {
                            let old = clear.as_mut().context("stray legacy title ELSE")?;
                            *old = !*old;
                            continue;
                        }
                        "IFEND[]" => {
                            ensure!(clear.take().is_some(), "stray legacy title IFEND");
                            continue;
                        }
                        _ if clear == Some(true) => continue,
                        _ => {}
                    }
                    let (name, args) = command(line)?;
                    match (name, args.as_slice()) {
                        ("BTN.CG", [off]) => widget.images = Some([literal(off)?, literal(off)?]),
                        ("BTN.CG", [off, over]) => {
                            widget.images = Some([literal(off)?, literal(over)?])
                        }
                        ("BTN.XY", [x, y]) => {
                            widget.xy = Some([integer_expr(x)?, integer_expr(y)?])
                        }
                        ("BTN.KEY", [key]) => {
                            // In the supported route navigation is through the host,
                            // and Escape is explicitly connected to the existing exit.
                            ensure!(
                                matches!(string(key), "L" | "O" | "ESC"),
                                "legacy title hotkey"
                            );
                        }
                        ("BTNDEF", [value]) => {
                            let value = value.to_ascii_uppercase();
                            let action = if let Some(key) = value.strip_prefix("@ES.CNUM.TITLE.") {
                                ensure!(
                                    bindings.contains_key(&value),
                                    "missing legacy title binding {value}"
                                );
                                match key {
                                    "LOAD" => Action::Load,
                                    "EXIT" => Action::End,
                                    start if start.starts_with("START") => {
                                        let number = num(&start[5..])?;
                                        ensure!(
                                            starts.contains_key(&number),
                                            "missing legacy title destination"
                                        );
                                        Action::Start(number)
                                    }
                                    other => Action::Unsupported(other.into()),
                                }
                            } else {
                                ensure!(num(&value)? == 1, "unknown legacy title numeric action");
                                Action::Background
                            };
                            let [resource, over] = widget
                                .images
                                .take()
                                .context("missing legacy title images")?;
                            ensure!(buttons.len() < 24, "legacy title widget budget");
                            buttons.push(Button {
                                action,
                                resource,
                                over: Some(over),
                                xy: widget.xy.take().context("missing legacy title position")?,
                                z: 10 + buttons.len() as i32,
                            });
                        }
                        _ => bail!("unsupported legacy ERIS title widget {line}"),
                    }
                }
                _ => {}
            }
        }
        ensure!(
            !sections.1 && clear.is_none() && widget.images.is_none() && widget.xy.is_none(),
            "incomplete legacy ERIS title design"
        );
        ensure!(
            buttons.iter().any(|b| matches!(b.action, Action::Start(_))),
            "no legacy ERIS title start button"
        );
        Ok(Self {
            buttons,
            starts,
            bgm,
        })
    }
}

pub(crate) fn selection(input: &str) -> Result<ChoiceGeometry> {
    let text = blocks(input)?;
    let mut started = false;
    let mut arts = None;
    let (mut x_and_y, mut spacing, mut centered) = (None, None, None);
    let (mut text_y, mut text_size) = (None, None);
    for line in text
        .lines()
        .map(line_code)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if line.eq_ignore_ascii_case("#=es.SceneSelect.Define") {
            started = true;
        } else if started && line.eq_ignore_ascii_case("return[]") {
            break;
        } else if started {
            let (name, a) = command(line)?;
            match (name, a.as_slice()) {
                ("SEL.CG.DEF", [off, over]) => arts = Some([literal(off)?, literal(over)?]),
                ("SEL.XY.DEF", [x, y]) => x_and_y = Some([num(x)?, num(y)?]),
                ("SEL.LINESPACE", [n]) => spacing = Some(num(n)?),
                ("SEL.ALIGN.Y", [n]) => centered = Some(num(n)?),
                ("SEL.TX.Y", [n]) => text_y = Some(num(n)?),
                ("SEL.TX.SIZE", [n]) => text_size = Some(num(n)?),
                _ => {} // Other theme settings remain outside this verified path.
            }
        }
    }
    let [x, y] = x_and_y.context("missing legacy ERIS selection position")?;
    let step = spacing.context("missing legacy ERIS selection spacing")?;
    let centered = centered.context("missing legacy ERIS selection alignment")?;
    let text_y = text_y.context("missing legacy ERIS selection text offset")?;
    let text_size = text_size.context("missing legacy ERIS selection text size")?;
    ensure!(
        (0..800).contains(&x)
            && (0..600).contains(&y)
            && (24..=120).contains(&step)
            && matches!(centered, 0 | 1)
            && (0..64).contains(&text_y)
            && (6..=64).contains(&text_size),
        "legacy ERIS selection geometry bounds"
    );
    Ok(ChoiceGeometry {
        x,
        center_y: y,
        centered: centered == 1,
        step,
        text_y,
        text_size,
        arts: Some(arts.context("missing legacy ERIS selection skins")?),
    })
}

/// Stock legacy two-image standing portraits: body and expression are
/// declared by the user macro and composited in CrySirror-owned layers.
#[derive(Default)]
pub(crate) struct Portraits {
    actors: BTreeMap<String, u32>,
    folders: BTreeMap<u32, String>,
    positions: BTreeMap<u32, [i32; 2]>,
    face_offsets: BTreeMap<u32, [i32; 2]>,
    named_x: BTreeMap<String, i32>,
    root: String,
    split_folders: bool,
    pub(crate) fade: u64,
}

pub(crate) struct Portrait {
    pub(crate) actor: u32,
    pub(crate) body: String,
    pub(crate) face: String,
    pub(crate) at: [i32; 2],
    pub(crate) face_at: [i32; 2],
}

impl Portraits {
    pub(crate) fn parse(macros: Option<&str>, design: Option<&str>) -> Result<Self> {
        use crate::yst_syntax as ys;
        let mut out = Self::default();
        for line in blocks(macros.unwrap_or(""))?
            .lines()
            .map(line_code)
            .map(str::trim)
        {
            if !line.starts_with("macro[") {
                continue;
            }
            let Some((_, raw, "")) = ys::command(line)? else {
                continue;
            };
            let args = ys::args(raw)?;
            let Some(actor) = args.get("STR").and_then(|v| {
                ys::value(v)
                    .strip_prefix(r"\_ST(")?
                    .strip_suffix(", $_M,$_M2,$_M3,$_M4)")
            }) else {
                continue;
            };
            let name = ys::value(args.get("NAME").context("legacy portrait macro name")?);
            let actor = actor.trim().parse()?;
            ensure!(
                (1..=16).contains(&actor) && !name.is_empty(),
                "legacy portrait actor"
            );
            ensure!(
                out.actors.insert(name.into(), actor).is_none(),
                "duplicate portrait macro"
            );
        }
        let folder = |raw: &str| -> Result<String> {
            ensure!(
                raw.starts_with('"') && raw.ends_with('"'),
                "expected portrait folder literal"
            );
            let raw = string(raw).trim_end_matches('/');
            relative(raw)?;
            Ok(raw.to_owned())
        };
        for line in blocks(design.unwrap_or(""))?
            .lines()
            .map(line_code)
            .map(str::trim)
        {
            if !line.starts_with(r"\ST.") {
                continue;
            }
            if let Some((lhs, rhs)) = line.split_once(';') {
                let (op, args) = command(lhs.trim())?;
                if let ("ST.POS.X", [value]) = (op, args.as_slice()) {
                    let (name, args) = command(rhs.trim())?;
                    let ("ST.POSDEF", [label]) = (name, args.as_slice()) else {
                        bail!("expected legacy portrait position declaration");
                    };
                    let offset = integer_expr(value)?;
                    let label = string(label);
                    ensure!(
                        (-4096..=4096).contains(&offset) && (1..=64).contains(&label.len()),
                        "legacy portrait position bounds"
                    );
                    ensure!(
                        out.named_x.len() < 128
                            && out.named_x.insert(label.into(), offset).is_none(),
                        "duplicate or excessive legacy portrait position"
                    );
                    continue;
                }
            }
            let line = line.split(';').next().unwrap().trim();
            let (op, a) = command(line)?;
            match (op, a.as_slice()) {
                ("ST.PATH", [v]) => {
                    out.root = folder(v)?;
                    relative(&out.root)?;
                }
                ("ST.PATH.CHARAFLAG", ["0"]) => out.split_folders = false,
                ("ST.PATH.CHARAFLAG", ["1"]) => out.split_folders = true,
                ("ST.PATH.CHARA", [id, v]) => {
                    let path = folder(v)?;
                    relative(&path)?;
                    out.folders.insert(id.parse()?, path);
                }
                ("ST.CHARA.XY" | "ST.CHARA.XY2", [id, x, y]) => {
                    let coords = [num(x)?, num(y)?];
                    ensure!(
                        coords.iter().all(|v| (-4096..=4096).contains(v)),
                        "portrait bounds"
                    );
                    let map = if op.ends_with("XY2") {
                        &mut out.face_offsets
                    } else {
                        &mut out.positions
                    };
                    map.insert(id.parse()?, coords);
                }
                ("ST.FADE.DEF", [v]) => {
                    out.fade = v.parse()?;
                    ensure!(out.fade <= 10_000, "legacy portrait fade");
                }
                _ => {}
            }
        }
        Ok(out)
    }

    pub(crate) fn resolve(
        &self,
        name: &str,
        args: &[&str],
        retained: &BTreeMap<u32, i32>,
    ) -> Result<Option<(Portrait, i32)>> {
        let Some(&actor) = self.actors.get(name) else {
            return Ok(None);
        };
        let (raw, offset_x) = match args {
            [raw] => (raw, retained.get(&actor).copied().unwrap_or(0)),
            [raw, pos] => (
                raw,
                *self
                    .named_x
                    .get(string(pos))
                    .context("unknown legacy portrait position")?,
            ),
            _ => bail!("unsupported legacy portrait operands"),
        };
        let (body, face) = string(raw)
            .split_once('>')
            .context("legacy body and expression")?;
        relative(body)?;
        relative(face)?;
        ensure!(!self.root.is_empty(), "legacy portrait path not declared");
        let dir = if self.split_folders {
            format!(
                "{}/{}",
                self.root,
                self.folders.get(&actor).context("legacy portrait folder")?
            )
        } else {
            self.root.clone()
        };
        let mut at = self.positions.get(&actor).copied().unwrap_or([0, 0]);
        at[0] += offset_x;
        ensure!(
            at.iter().all(|v| (-8192..=8192).contains(v)),
            "legacy portrait resolved bounds"
        );
        let offset = self.face_offsets.get(&actor).copied().unwrap_or([0, 0]);
        Ok(Some((
            Portrait {
                actor,
                body: format!("{dir}/{body}"),
                face: format!("{dir}/{face}"),
                at,
                face_at: [at[0] + offset[0], at[1] + offset[1]],
            },
            offset_x,
        )))
    }
}

/// Original main-window date artwork. The authored coordinates are absolute;
/// ERIS subtracts the back plate's position when merging each child.
pub(crate) struct DateDesign {
    pub(crate) art: [(String, [i32; 2]); 4],
}

impl DateDesign {
    pub(crate) fn parse(text: &str) -> Result<Option<Self>> {
        let mut enabled = false;
        let mut files: [Option<String>; 4] = Default::default();
        let mut points = [None; 4];
        for raw in blocks(text)?.lines().map(line_code).map(str::trim) {
            let Some(op) = raw.strip_prefix(r"\DATE.") else {
                continue;
            };
            let (name, a) = command(raw)?;
            if name == "DATE.FLAG" {
                enabled = match a.as_slice() {
                    ["1"] => true,
                    ["0"] => false,
                    _ => bail!("invalid legacy ERIS DATE.FLAG"),
                };
                continue;
            }
            let Some((part, field)) = op.split('(').next().and_then(|p| p.split_once('.')) else {
                continue;
            };
            let Some(index) = ["BACK", "MONTH", "DAY", "WEEK"]
                .iter()
                .position(|p| *p == part)
            else {
                continue;
            };
            match (field, a.as_slice()) {
                ("FILE", [path]) => files[index] = Some(literal(path)?),
                ("XY", [x, y]) => points[index] = Some([integer_expr(x)?, integer_expr(y)?]),
                _ => bail!("unsupported legacy ERIS date artwork field {field}"),
            }
        }
        if !enabled {
            return Ok(None);
        }
        let mut art = Vec::with_capacity(4);
        for (file, xy) in files.into_iter().zip(points) {
            art.push((
                file.context("missing ERIS date artwork")?,
                xy.context("missing ERIS date coordinates")?,
            ));
        }
        Ok(Some(Self {
            art: art.try_into().expect("four date parts"),
        }))
    }
}

/// Named message font sizes are authored in Main Design, not fixed by TS.
pub(crate) fn message_sizes(text: &str) -> Result<BTreeMap<String, u16>> {
    let mut sizes = BTreeMap::new();
    for raw in blocks(text)?.lines().map(line_code).map(str::trim) {
        if !raw.starts_with(r"\TX.SIZE.") {
            continue;
        }
        let (name, a) = command(raw)?;
        let name = &name["TX.SIZE.".len()..];
        if !matches!(name, "SS" | "S" | "M" | "L" | "LL") {
            continue;
        }
        let [size] = a.as_slice() else {
            bail!("invalid ERIS message size preset");
        };
        let size: u16 = size.parse()?;
        ensure!((6..=96).contains(&size), "ERIS message size bounds");
        sizes.insert(name.into(), size);
    }
    Ok(sizes)
}

pub(crate) const MESSAGE_COLOR: [u8; 4] = [239, 246, 255, 255];
pub(crate) const MESSAGE_SIZE: u16 = 23;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MessageRun {
    pub(crate) text: String,
    pub(crate) size: u16,
    pub(crate) color: [u8; 4],
}

pub(crate) fn message_runs(
    mut src: &str,
    presets: &BTreeMap<String, u16>,
    initial_size: u16,
) -> Result<Vec<MessageRun>> {
    let mut style = MessageRun {
        text: String::new(),
        size: initial_size,
        color: MESSAGE_COLOR,
    };
    let mut runs = vec![];
    while !src.is_empty() {
        if let Some(tail) = src.strip_prefix('\\') {
            if let Some(tail) = tail.strip_prefix('r') {
                let mut newline = style.clone();
                newline.text.push('\n');
                runs.push(newline);
                src = tail;
                continue;
            }
            let (op, tail) = if let Some(tail) = tail.strip_prefix("TC") {
                ("TC", tail)
            } else if let Some(tail) = tail.strip_prefix("TS") {
                ("TS", tail)
            } else {
                bail!("unsupported legacy ERIS inline text control");
            };
            let (arg, tail) = if let Some(tail) = tail.strip_prefix('(') {
                tail.split_once(')')
                    .context("unterminated legacy ERIS text control")?
            } else {
                ("", tail)
            };
            match (op, arg.trim()) {
                ("TC", "") => style.color = MESSAGE_COLOR,
                ("TS", "") => style.size = MESSAGE_SIZE,
                ("TC", arg) => {
                    let digits = arg
                        .strip_prefix("0x")
                        .or_else(|| arg.strip_prefix("0X"))
                        .context("ERIS TC expects RGB hexadecimal")?;
                    ensure!(digits.len() == 6, "ERIS color bounds");
                    let rgb = u32::from_str_radix(digits, 16)?;
                    style.color = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255];
                }
                (_, arg) => {
                    let size = if let Some(size) = presets.get(arg) {
                        *size
                    } else {
                        arg.parse::<u16>()?
                    };
                    ensure!((6..=96).contains(&size), "ERIS inline size bounds");
                    style.size = size;
                }
            }
            src = tail;
        } else {
            let end = src.find('\\').unwrap_or(src.len());
            let mut run = style.clone();
            run.text = src[..end].into();
            runs.push(run);
            src = &src[end..];
        }
    }
    ensure!(runs.len() <= 24, "ERIS inline message run budget");
    Ok(runs)
}
