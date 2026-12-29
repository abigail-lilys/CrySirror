// SPDX-License-Identifier: MPL-2.0
//! Block markup of the late RetouchPrintManager::printEx_jp (0xad260).
//!
//! The say body is split at the codepage's block brackets (CP932 《 and 》).
//! Text outside a bracket is a plain print block. Inside, the first ':'
//! separates a tag from its argument: `C`, `P`, `L`, `U`, `I`, `S`, `T`, `W`,
//! `E`, `V`, `CH`, `POS` and `MOV` are print controls; any other tag is a
//! ruby base whose argument is the annotation (block type 1).
//!
//! Only the forms in the shipped corpora are admitted: ruby, `S` (block 9,
//! face height; 0 restores the area height), `T` (block 11, the reveal
//! interval while one is active) and `E` (block 10, the glyph effect id in
//! print state +52 under flag 0x20000). Other controls fail visibly.
//! A horizontal tab reaches the glyph path, which finds no glyph for it and
//! skips it (0x234330 logs the miss); it is dropped here.
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mark {
    /// Body character index and face height in pixels (0: area height).
    Size { at: usize, px: i32 },
    /// Reveal interval; the CrySirror printer submits each page at once.
    Speed { at: usize, ms: i32 },
    /// Glyph effect id (0 clears it). Not reproduced.
    Effect { at: usize, id: i32 },
    /// Ruby over body characters start..end.
    Ruby { start: usize, end: usize, text: String },
}

fn number(arg: &str) -> Result<i32> {
    let arg = arg.trim_matches([' ', '\t']);
    arg.parse::<i32>().with_context(|| format!("invalid ExHibit printer markup number {arg:?}"))
}

/// Plain body text (markup removed) and the marks by character index.
pub(super) fn parse(raw: &str) -> Result<(String, Vec<Mark>)> {
    let mut body = String::new();
    let mut count = 0usize;
    let mut marks = Vec::new();
    let push = |body: &mut String, text: &str, count: &mut usize| -> Result<()> {
        for c in text.chars() {
            if c == '\t' {
                continue;
            }
            ensure!(!c.is_control() || c == '\n', "unsupported ExHibit opening printer control or empty body");
            ensure!(c != '》', "unbalanced ExHibit printer markup");
            body.push(c);
            *count += 1;
        }
        Ok(())
    };
    let mut rest = raw;
    while let Some(open) = rest.find('《') {
        push(&mut body, &rest[..open], &mut count)?;
        let inner = &rest[open + '《'.len_utf8()..];
        let close = inner.find('》').context("unterminated ExHibit printer markup")?;
        let block = &inner[..close];
        rest = &inner[close + '》'.len_utf8()..];
        let (tag, arg) = block.split_once(':').context("unsupported ExHibit printer markup without a tag")?;
        ensure!(!block.contains('《'), "nested ExHibit printer markup");
        match tag {
            "S" => marks.push(Mark::Size { at: count, px: number(arg)? }),
            "T" => marks.push(Mark::Speed { at: count, ms: number(arg)? }),
            "E" => marks.push(Mark::Effect { at: count, id: number(arg)? }),
            "C" | "P" | "L" | "U" | "I" | "W" | "V" | "CH" | "POS" | "MOV" => {
                bail!("unsupported ExHibit printer markup {tag}")
            }
            base => {
                ensure!(!base.is_empty() && !arg.is_empty(), "empty ExHibit ruby markup");
                let start = count;
                push(&mut body, base, &mut count)?;
                marks.push(Mark::Ruby { start, end: count, text: arg.to_owned() });
            }
        }
    }
    push(&mut body, rest, &mut count)?;
    for mark in &marks {
        if let Mark::Size { px, .. } = mark {
            ensure!((0..=256).contains(px), "invalid ExHibit printer face height {px}");
        }
    }
    Ok((body, marks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_size_speed_and_effect_marks_index_the_plain_body() -> Result<()> {
        let (body, marks) = parse("「えっ？《殺:や》らない《S:28》エ《S:0》\t")?;
        assert_eq!(body, "「えっ？殺らないエ");
        assert_eq!(marks, vec![
            Mark::Ruby { start: 4, end: 5, text: "や".into() },
            Mark::Size { at: 8, px: 28 },
            Mark::Size { at: 9, px: 0 },
        ]);
        let (body, marks) = parse("《T:30》あ\nい《E:2》う")?;
        assert_eq!(body, "あ\nいう");
        assert_eq!(marks, vec![Mark::Speed { at: 0, ms: 30 }, Mark::Effect { at: 3, id: 2 }]);
        assert!(parse("《C:1》x").is_err());
        assert!(parse("《abc》").is_err());
        assert!(parse("《a:b").is_err());
        assert!(parse("a\u{1}b").is_err());
        Ok(())
    }
}
