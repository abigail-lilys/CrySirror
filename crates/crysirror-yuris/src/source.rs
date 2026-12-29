// SPDX-License-Identifier: MPL-2.0
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use std::collections::BTreeMap;

pub(crate) fn decode(bytes: &[u8]) -> Result<String> {
    ensure!(
        !bytes.contains(&0),
        "expected loose CP932 text, not a binary resource"
    );
    let (decoded, _, errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    ensure!(!errors, "invalid ERIS CP932 source");
    Ok(decoded.into_owned())
}

/// Plane-15 private-use base for bytes that are not CP932 characters.
const RAW: u32 = 0xF0000;

/// Lossless CP932 for runtime strings. The engine handles strings as bytes;
/// scripts build private codes such as `$_CHR(239) + $_CHR(240)` that no
/// code page assigns. Undecodable pairs become U+F0000 + (lead << 8 | trail)
/// and stray bytes U+F0000 + byte, so [`encode_text`] restores them.
pub(crate) fn decode_bytes(bytes: &[u8]) -> String {
    let (decoded, _, errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    if !errors {
        return decoded.into_owned();
    }
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let lead = matches!(b, 0x81..=0x9F | 0xE0..=0xFC);
        let n = if lead && i + 1 < bytes.len() { 2 } else { 1 };
        let (one, bad) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(&bytes[i..i + n]);
        if !bad {
            out.push_str(&one);
        } else {
            let code = if n == 2 { u32::from(b) << 8 | u32::from(bytes[i + 1]) } else { u32::from(b) };
            out.push(char::from_u32(RAW + code).unwrap_or('\u{FFFD}'));
        }
        i += n;
    }
    out
}

/// Inverse of [`decode_bytes`].
pub(crate) fn encode_text(text: &str) -> Vec<u8> {
    if !text.chars().any(|c| (RAW..=RAW + 0xFFFF).contains(&u32::from(c))) {
        return encoding_rs::SHIFT_JIS.encode(text).0.into_owned();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut run = String::new();
    for c in text.chars() {
        let v = u32::from(c);
        if (RAW..=RAW + 0xFFFF).contains(&v) {
            out.extend_from_slice(&encoding_rs::SHIFT_JIS.encode(&run).0);
            run.clear();
            let v = v - RAW;
            if v > 0xFF {
                out.push((v >> 8) as u8);
            }
            out.push(v as u8);
        } else {
            run.push(c);
        }
    }
    out.extend_from_slice(&encoding_rs::SHIFT_JIS.encode(&run).0);
    out
}

pub(crate) fn relative(path: &str) -> Result<()> {
    ensure!(
        VfsPath::new(Mount::Asset, path)?.relative() == path,
        "non-canonical ERIS resource path"
    );
    Ok(())
}

pub fn project_folder(bytes: &[u8]) -> Result<String> {
    let src = decode(bytes)?;
    let mut entries = src
        .lines()
        .map(line_code)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let line = entries.next().context("ERIS PROJECTFOLDER is missing")?;
    let raw = line
        .strip_prefix("PROJECTFOLDER[PROJECTFOLDER=\"")
        .and_then(|s| s.strip_suffix("\"]"))
        .context("unsupported ERIS project folder declaration")?;
    ensure!(entries.next().is_none(), "extra ERIS project declarations");
    let root = raw.strip_prefix("./").unwrap_or(raw);
    relative(root)?;
    Ok(root.into())
}

pub fn is_eris_bootstrap(bytes: &[u8]) -> Result<bool> {
    Ok(bootstrap_profile(bytes)?.is_some())
}

pub fn bootstrap_profile(bytes: &[u8]) -> Result<Option<crate::Profile>> {
    let src = decode(bytes)?;
    let lines = src
        .lines()
        .map(line_code)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if lines.len() != 2 || !lines[0].eq_ignore_ascii_case("#SYSTEM_START") {
        return Ok(None);
    }
    Ok(if lines[1].eq_ignore_ascii_case("GO[#=es.ERIS]") {
        Some(crate::Profile::Eris4)
    } else if lines[1].eq_ignore_ascii_case("GOSUB[#=es.ERISMAIN]") {
        Some(crate::Profile::Eris092)
    } else {
        None
    })
}

pub(crate) fn line_code(line: &str) -> &str {
    let mut quoted = false;
    let mut previous_slash = None;
    for (i, c) in line.char_indices() {
        if c == '"' {
            quoted = !quoted;
        }
        if !quoted && c == '/' {
            if let Some(at) = previous_slash {
                return &line[..at];
            }
            previous_slash = Some(i);
        } else {
            previous_slash = None;
        }
    }
    line
}

pub(crate) fn blocks(text: &str) -> Result<String> {
    let mut remaining = text;
    let mut out = String::with_capacity(text.len());
    while let Some(at) = remaining.find("/*") {
        out.push_str(&remaining[..at]);
        let body = &remaining[at + 2..];
        let end = body.find("*/").context("unterminated ERIS block comment")?;
        out.extend(body[..end].chars().filter(|c| *c == '\n'));
        remaining = &body[end + 2..];
    }
    out.push_str(remaining);
    Ok(out)
}

pub(crate) fn normalize(name: &str) -> String {
    name.trim()
        .trim_start_matches("#=")
        .trim_start_matches('#')
        .to_ascii_uppercase()
}
pub(crate) fn args(src: &str) -> Result<Vec<&str>> {
    let mut parts = vec![];
    let (mut start, mut depth, mut quote) = (0, 0u8, false);
    for (i, c) in src.char_indices() {
        match c {
            '"' => quote = !quote,
            '(' if !quote => {
                depth = depth.checked_add(1).context("ERIS expression nesting")?;
                ensure!(depth <= 8, "ERIS expression nesting");
            }
            ')' if !quote => {
                depth = depth
                    .checked_sub(1)
                    .context("unmatched ERIS expression closer")?;
            }
            ',' if !quote && depth == 0 => {
                parts.push(src[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        ensure!(parts.len() <= 64, "ERIS argument count");
    }
    ensure!(depth == 0 && !quote, "unterminated ERIS expression");
    if !src.is_empty() {
        parts.push(src[start..].trim());
    }
    Ok(parts)
}
pub(crate) fn string(x: &str) -> &str {
    x.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(x)
}

#[derive(Debug, Clone)]
pub(crate) struct Line {
    pub path: usize,
    pub number: usize,
    pub source: String,
}

pub(crate) struct Program {
    pub lines: Vec<Line>,
    pub labels: BTreeMap<String, usize>,
}
impl Program {
    pub fn parse(src: &[String]) -> Result<Self> {
        let mut p = Self {
            lines: Vec::new(),
            labels: BTreeMap::new(),
        };
        for (path, source) in src.iter().enumerate() {
            let body = blocks(source)?;
            for (ix, line) in body.lines().enumerate() {
                let line = line_code(line).trim();
                if line.is_empty() {
                    continue;
                }
                ensure!(
                    line.len() <= 8192 && p.lines.len() < 40_000,
                    "ERIS scenario budget"
                );
                if line.starts_with('#') {
                    let label = normalize(line);
                    ensure!(
                        !label.is_empty()
                            && label.len() <= 128
                            && !label.chars().any(char::is_whitespace),
                        "invalid ERIS scenario label"
                    );
                    ensure!(
                        p.labels.insert(label.clone(), p.lines.len()).is_none(),
                        "duplicate ERIS label {label}"
                    );
                } else {
                    p.lines.push(Line {
                        path,
                        number: ix + 1,
                        source: line.into(),
                    });
                }
            }
            // Script EOF is not a jump into the next lexically sorted file.
            p.lines.push(Line {
                path,
                number: body.lines().count() + 1,
                source: String::new(),
            });
        }
        p.target("SCENARIO_START")?;
        Ok(p)
    }
    pub fn target(&self, label: &str) -> Result<usize> {
        self.labels
            .get(&normalize(label))
            .copied()
            .with_context(|| format!("unknown ERIS target {label}"))
    }
}

pub(crate) fn command(src: &str) -> Result<(&str, Vec<&str>)> {
    let src = src.strip_prefix('\\').context("not an ERIS macro")?;
    if let Some((name, rest)) = src.split_once('(') {
        let inner = rest
            .strip_suffix(')')
            .context("unsupported ERIS inline/multiple macro form")?;
        Ok((name, args(inner)?))
    } else {
        Ok((src, vec![]))
    }
}

pub(crate) fn local(x: &str) -> Result<u16> {
    let l = x
        .strip_prefix("@L(")
        .and_then(|s| s.strip_suffix(')'))
        .context("expected ERIS local variable")?
        .parse()?;
    ensure!(l < 20_000, "ERIS local variable budget");
    Ok(l)
}
pub(crate) fn legacy_local(x: &str) -> Result<u16> {
    let index = x
        .strip_prefix("@L.I(")
        .and_then(|s| s.strip_suffix(')'))
        .context("expected ERIS local integer variable")?
        .parse()?;
    ensure!(index < 20_000, "ERIS local index");
    Ok(index)
}

pub(crate) fn legacy_global(x: &str) -> Result<u16> {
    let index = x
        .strip_prefix("@G.I(")
        .and_then(|s| s.strip_suffix(')'))
        .context("expected ERIS global integer variable")?
        .parse()?;
    ensure!(index < 20_000, "ERIS global index");
    Ok(index)
}
pub(crate) fn num(x: &str) -> Result<i32> {
    x.parse::<i32>()
        .with_context(|| format!("unsupported ERIS integer {x}"))
}
pub(crate) fn integer_expr(x: &str) -> Result<i32> {
    fn operand(input: &mut &str) -> Result<i32> {
        *input = input.trim_start();
        let sign = usize::from(input.starts_with(['+', '-']));
        let width = sign
            + input.as_bytes()[sign..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
        let value = num(&input[..width])?;
        *input = input[width..].trim_start();
        Ok(value)
    }
    fn term(input: &mut &str) -> Result<i32> {
        let mut value = operand(input)?;
        while let Some(rest) = input.strip_prefix('*') {
            *input = rest;
            value = value
                .checked_mul(operand(input)?)
                .context("ERIS integer overflow")?;
        }
        Ok(value)
    }
    let mut rest = x;
    let mut total = term(&mut rest)?;
    while !rest.is_empty() {
        let op = rest.as_bytes()[0];
        ensure!(
            matches!(op, b'+' | b'-'),
            "unsupported ERIS integer operator"
        );
        rest = &rest[1..];
        let next = term(&mut rest)?;
        total = if op == b'+' {
            total.checked_add(next)
        } else {
            total.checked_sub(next)
        }
        .context("ERIS integer overflow")?;
    }
    Ok(total)
}

pub(crate) fn fail(src: &str) -> Result<()> {
    bail!("unsupported loose-source ERIS operation {src}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_coordinates_preserve_sign_precedence_and_bounds() {
        assert_eq!(integer_expr("800-368").unwrap(), 432);
        assert_eq!(integer_expr("-1500 + 360").unwrap(), -1140);
        assert_eq!(integer_expr("1+2*-3-4").unwrap(), -9);
        assert_eq!(integer_expr("-2147483648").unwrap(), i32::MIN);
        for bad in [
            "",
            "1-",
            "2/1",
            "(2)",
            "2147483647+1",
            "1*-2147483649",
            "1-é",
        ] {
            assert!(integer_expr(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn project_config_ignores_commented_alternatives_but_disallows_escape() {
        let source=b"// PROJECTFOLDER[PROJECTFOLDER=\"./other\"]\r\nPROJECTFOLDER[PROJECTFOLDER=\"./data\"]\r\n";
        assert_eq!(project_folder(source).unwrap(), "data");
        assert!(project_folder(b"PROJECTFOLDER[PROJECTFOLDER=\"../outside\"]").is_err());
        assert!(project_folder(b"PROJECTFOLDER[PROJECTFOLDER=\"./data\"]\x00").is_err());
    }

    #[test]
    fn splits_nested_operands_and_string_commas() {
        assert_eq!(
            command(r#"\GO.IF(@L(4001)==2, "chapter,scene")"#).unwrap(),
            ("GO.IF", vec!["@L(4001)==2", r#""chapter,scene""#])
        );
        assert!(command(r#"\GO.IF(@L(4001)==2, "chapter,scene)"#).is_err());
    }

    #[test]
    fn program_rejects_duplicate_labels_and_does_not_cross_files() {
        let a = "#SCENARIO_START\nhello\n".into();
        let b = "#OTHER\nworld\n".into();
        let p = Program::parse(&[a, b]).unwrap();
        assert_eq!(p.target("other").unwrap(), 2);
        assert!(p.lines[1].source.is_empty());
        assert!(Program::parse(&["#SCENARIO_START\n#=SCENARIO_START".into()]).is_err());
    }

    #[test]
    fn literal_cp932_and_invalid_bytes_are_distinct() {
        let input = "\u{3042}\r\n";
        let (bytes, _, err) = encoding_rs::SHIFT_JIS.encode(input);
        assert!(!err);
        assert_eq!(decode(&bytes).unwrap(), input);
        assert!(decode(&[0x82]).is_err());
    }

    #[test]
    fn runtime_strings_keep_unassigned_cp932_bytes() {
        for bytes in [&[0xEF, 0xF0][..], &[0x82], &[b'a', 0xEF, 0xF0, 0x82, 0xA0, 0xFF], &[0x82, 0xA0]] {
            assert_eq!(encode_text(&decode_bytes(bytes)), bytes);
        }
        assert_eq!(decode_bytes(&[0x82, 0xA0]), "\u{3042}");
    }
}
