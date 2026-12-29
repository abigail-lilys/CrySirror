//! Original TWideStrings versus TFastStringList text admission policy.
//!573638 admits named entries, omits // in either field and coalesces names;
//!the ordinary native list keeps every untrimmed line including blank lines.
use super::*;
pub(super) fn install_text(object: &mut Object, source: &str) -> Result<()> {
    ensure!(
        source.len() <= 16 * 1024 * 1024,
        "QLIE string container text budget"
    );
    let source = source.replace("\r\n", "\n").replace('\r', "\n");
    let lines = source.lines().collect::<Vec<_>>();
    ensure!(lines.len() <= 65536, "QLIE string container line budget");
    object.lines.clear();
    object.table.clear();
    if object.kind == "table" {
        for line in lines {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            if !name.is_empty() && !name.contains("//") && !value.contains("//") {
                set_name_value(object, name, value);
            }
        }
    } else {
        object.lines.extend(lines.into_iter().map(str::to_owned));
        reindex(object);
    }
    Ok(())
}
pub(super) fn text(object: &Object) -> String {
    let mut text = String::new();
    for line in &object.lines {
        text.push_str(line);
        text.push_str("\r\n");
    }
    text
}

/// Delphi `SysUtils.CompareText` order over UTF-16 code units (ASCII `a..=z`
/// folded to `A..=Z`).
fn compare_text_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    let fold = |u: u16| {
        if (b'a' as u16..=b'z' as u16).contains(&u) {
            u - 0x20
        } else {
            u
        }
    };
    a.encode_utf16().map(fold).cmp(b.encode_utf16().map(fold))
}

/// 1-to-1 Unicode simple uppercase fold matching Win32 `CharUpperBuffW`
/// (`rfIgnoreCase` in Delphi `StringReplace`).
fn fold_case_char(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(ch), None) => ch,
        _ => c,
    }
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    let needle_chars: Vec<char> = needle.chars().map(fold_case_char).collect();
    if needle_chars.is_empty() {
        return false;
    }
    let hay_chars: Vec<char> = haystack.chars().map(fold_case_char).collect();
    hay_chars
        .windows(needle_chars.len())
        .any(|window| window == needle_chars.as_slice())
}

fn replace_ignore_case(
    text: &str,
    needle: &str,
    replacement: &str,
    replace_all: bool,
    budget: usize,
) -> Result<String> {
    let needle_chars: Vec<char> = needle.chars().map(fold_case_char).collect();
    if needle_chars.is_empty() {
        return Ok(text.to_owned());
    }
    let hay: Vec<(usize, char)> = text
        .char_indices()
        .map(|(i, c)| (i, fold_case_char(c)))
        .collect();
    let n = needle_chars.len();
    if hay.len() < n {
        return Ok(text.to_owned());
    }
    let mut out: Option<String> = None;
    let mut last_byte = 0;
    let mut i = 0;
    while i + n <= hay.len() {
        if (0..n).all(|k| hay[i + k].1 == needle_chars[k]) {
            let start_byte = hay[i].0;
            let end_byte = if i + n < hay.len() {
                hay[i + n].0
            } else {
                text.len()
            };
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len()));
            buf.push_str(&text[last_byte..start_byte]);
            buf.push_str(replacement);
            ensure!(buf.len() <= budget, "QLIE table replacement output");
            last_byte = end_byte;
            if !replace_all {
                break;
            }
            i += n;
        } else {
            i += 1;
        }
    }
    let Some(mut buf) = out else {
        return Ok(text.to_owned());
    };
    buf.push_str(&text[last_byte..]);
    ensure!(buf.len() <= budget, "QLIE table replacement output");
    Ok(buf)
}

/// Native `TFastStringList.Sort` sorts `table` entries by name only (excluding
/// `=value`) via `CompareText`, so shorter prefix keys always precede longer
/// keys even when the continuation starts with a digit or symbol `< '='`.
pub(super) fn sort_lines(object: &mut Object) {
    let is_table = object.kind == "table";
    object.lines.sort_by(|a, b| {
        let ka = if is_table {
            a.split_once('=').map(|(k, _)| k).unwrap_or(a)
        } else {
            a.as_str()
        };
        let kb = if is_table {
            b.split_once('=').map(|(k, _)| k).unwrap_or(b)
        } else {
            b.as_str()
        };
        compare_text_utf16(ka, kb)
    });
}

/// Native `TFastStringList` `\brep`: iterates entries in reverse order and
/// replaces each non-empty key case-insensitively (`[rfIgnoreCase]` once when
/// the value contains the key, otherwise `[rfReplaceAll, rfIgnoreCase]`).
pub(super) fn batch_replace(object: &Object, initial: String) -> Result<String> {
    const BUDGET: usize = 1024 * 1024;
    ensure!(initial.len() <= BUDGET, "QLIE table replacement input");
    let mut text = initial;
    for line in object.lines.iter().rev() {
        if let Some((key, value)) = line.split_once('=') {
            if !key.is_empty() {
                let replace_all = !contains_ignore_case(value, key);
                text = replace_ignore_case(&text, key, value, replace_all, BUDGET)?;
            }
        }
    }
    Ok(text)
}
