// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.6 moved link parsing out of managed TextSpan construction.
//! Keep the submitted string separate from parsed offsets, which are UTF-16.
use super::mesh::Link;
use super::*;
use crate::native::bind::text::make_struct;

const PARSER: &str = "UnityEngine.TextCore.NativeRichTextParser";
const INFO_TYPE: &str = "UnityEngine.TextCore.RichTextLinkInfo";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub hyper: bool,
    pub value: Vec<u16>,
    pub range: Option<std::ops::Range<usize>>,
}

#[derive(Default)]
pub(super) struct Parsed {
    pub text: Vec<u16>,
    pub links: Vec<Link>,
    pub records: Vec<Record>,
}

struct Open<'a> {
    offset: usize,
    value: &'a [u16],
    id: Option<usize>,
}

#[derive(Default)]
struct Parser<'a> {
    open: [Vec<Open<'a>>; 2],
    parsed: Parsed,
}

impl Parser<'_> {
    fn emit(&mut self, units: &[u16]) {
        if units.is_empty() {
            return;
        }
        let start = self.parsed.text.len();
        self.parsed.text.extend_from_slice(units);
        let end = self.parsed.text.len();
        let mut active = None;
        let mut tint = None;
        // The first nonempty segment allocates the id (1a0c030). The top
        // tag of each kind participates. Inner links take precedence.
        let mut order = [0, 1];
        if let (Some(a), Some(b)) = (self.open[0].last(), self.open[1].last())
            && a.offset > b.offset
        {
            order.swap(0, 1);
        }
        for k in order {
            let Some(tag) = self.open[k].last_mut() else {
                continue;
            };
            let id = *tag.id.get_or_insert_with(|| {
                let id = self.parsed.records.len();
                self.parsed.records.push(Record {
                    hyper: k == 1,
                    value: tag.value.to_vec(),
                    range: None,
                });
                id
            });
            if k == 1 {
                tint = Some([0x4c, 0x7e, 0xff, 0xff]);
            }
            active = Some(id);
        }
        let Some(id) = active else { return };
        // 1a2628f extends the first contiguous segment only, even if
        // the same tag becomes active again after a nested link.
        let first = self.parsed.records[id].range.get_or_insert(start..start);
        if first.end == start {
            first.end = end;
        }
        self.parsed.links.push(Link {
            range: start as i32..end as i32,
            id: id as i32,
            tint,
        });
    }
}

fn unwrap_quotes(value: &[u16]) -> &[u16] {
    if value.len() >= 2 && matches!(value[0], 34 | 39) && value.last() == value.first() {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

pub(super) fn parse(input: &[u16]) -> R<Parsed> {
    let mut p = Parser::default();
    let mut literal = false;
    let (mut pos, mut at) = (0, 0);
    while let Some(open) = input[at..].iter().position(|&x| x == 60) {
        let start = at + open;
        let Some(len) = input[start + 1..].iter().position(|&x| x == 62 || x == 60) else {
            break;
        };
        let end = start + 1 + len;
        if input[end] == 60 {
            at = end;
            continue;
        }
        at = end + 1;
        let body = &input[start + 1..end];
        let closing = body.first() == Some(&47);
        let name = &body[usize::from(closing)..];
        let n = name
            .iter()
            .position(|&x| x == 61 || x == 32)
            .unwrap_or(name.len());
        if n > 24 {
            continue;
        }
        let label = String::from_utf16_lossy(&name[..n]);
        if literal && !(closing && label == "noparse") {
            continue;
        }
        let kind = match label.as_str() {
            "link" => Some(0),
            "a" => Some(1),
            "noparse" | "br" => None,
            "b" | "i" | "u" | "s" | "size" | "font" | "font-weight" | "color" | "alpha"
            | "align" | "gradient" | "mark" | "sprite" | "style" | "space" | "mspace"
            | "cspace" | "sub" | "sup" | "voffset" | "width" | "lowercase" | "uppercase"
            | "allcaps" | "smallcaps" | "line-height" | "line-indent" | "indent" | "margin"
            | "margin-left" | "margin-right" | "rotate" | "pos" | "page" | "material" | "nobr"
            | "action" | "shy" | "zwsp" | "zwj" | "nbsp" | "cr" => {
                return Err(host(format!("unsupported TextCore rich tag {label}")));
            }
            _ if label.starts_with('#') => return Err(host("unsupported TextCore colour tag")),
            _ => continue,
        };
        p.emit(&input[pos..start]);
        pos = at;
        match kind {
            Some(k) if closing => {
                p.open[k].pop();
            }
            Some(k) => {
                let mut raw = &name[n..];
                if k == 1 {
                    while raw.first() == Some(&32) {
                        raw = &raw[1..];
                    }
                    if let Some(href) = raw.strip_prefix(&[104, 114, 101, 102, 61])
                        && (!matches!(href.first(), Some(34 | 39))
                            || unwrap_quotes(href).len() < href.len())
                    {
                        raw = unwrap_quotes(href);
                    }
                } else if let Some(value) = raw.strip_prefix(&[61]) {
                    raw = unwrap_quotes(value);
                }
                p.open[k].push(Open {
                    offset: start,
                    value: raw,
                    id: None,
                });
            }
            None if label == "noparse" => literal = !closing,
            None if !closing => p.emit(&[10]),
            None => {}
        }
    }
    p.emit(&input[pos..]);
    Ok(p.parsed)
}

pub(super) fn install(vm: &mut Runtime, asm: usize, e: &Shared, state: &Arc<Mutex<Infos>>) {
    let Ok(ty) = e.managed_type(vm, INFO_TYPE) else {
        return;
    };
    let s = state.clone();
    register(
        vm,
        asm,
        PARSER,
        "GetLinkCount",
        &[TypeSig::I],
        TypeSig::I4,
        move |_, a| {
            let id = a[0].as_native_int()?;
            let infos = lock(&s, "TextCore")?;
            let len = if id == 0 {
                0
            } else {
                infos
                    .entries
                    .get(&id)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?
                    .display
                    .records
                    .len()
            };
            Ok(Some(Value::I32(len as i32)))
        },
    );
    let s = state.clone();
    let e = e.clone();
    register(
        vm,
        asm,
        PARSER,
        "GetAllLinks",
        &[TypeSig::I],
        TypeSig::SzArray(Box::new(TypeSig::ValueType(ty.token))),
        move |vm, a| {
            let id = a[0].as_native_int()?;
            let infos = lock(&s, "TextCore")?;
            let records: &[Record] = if id == 0 {
                &[]
            } else {
                &infos
                    .entries
                    .get(&id)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?
                    .display
                    .records
            };
            let mut roots = Vec::with_capacity(records.len());
            let mut out = Vec::with_capacity(records.len());
            for (id, rec) in records.iter().enumerate() {
                let string = vm.string_utf16(rec.value.clone())?;
                roots.push(vm.root(string)?);
                out.push(make_struct(
                    &e,
                    vm,
                    INFO_TYPE,
                    &[
                        ("id", Value::I32(id as i32)),
                        ("isHyperlink", Value::I32(i32::from(rec.hyper))),
                        ("value", Value::Object(string)),
                    ],
                )?);
            }
            Ok(Some(Value::Object(vm.new_array(ty.clone(), out)?)))
        },
    );
}

#[cfg(all(test, feature = "il2cpp-guest"))]
mod native;

#[test]
fn nested_and_literal_ranges_are_utf16() {
    let parse_str = |s: &str| parse(&s.encode_utf16().collect::<Vec<_>>());
    let parsed = parse_str("<link=v>🚲<link=w>x</link>z</link><noparse><a></noparse>").unwrap();
    assert_eq!(String::from_utf16(&parsed.text).unwrap(), "🚲xz<a>");
    assert_eq!(parsed.records[0].range, Some(0..2));
    assert_eq!(parsed.records[1].range, Some(2..3));
    assert_eq!(parsed.links[2].id, 0);
    assert!(parse_str("<link=a><font=x>xyz</font></link>").is_err());
    assert!(
        parse_str("<link=no-text></link>")
            .unwrap()
            .records
            .is_empty()
    );
}
