// SPDX-License-Identifier: MPL-2.0
//! QLIE legacy script decoding and optional fan translation conventions.
//! Adapted from CrySirror's program decoder and AAAA1111-Lab/CrySirror
//! dccad5c608b78e88d778def00a33784d029c015f and 3153da0670842d952e65886302016868b6b5ceda.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::ClientStorage,
};

const FILE: &str = "crysirror-qlie-translation.json";

/// Client-local translation options. Original game installations need no file.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    gbk_wrappers: bool,
    relaxed_ruby: bool,
}

impl Patch {
    /// Read on the asset worker. A present but malformed profile is an error.
    pub fn load(storage: &dyn ClientStorage) -> Result<Self> {
        let path = VfsPath::new(Mount::Asset, FILE)?;
        let reader = match storage.open_asset(&path) {
            Ok(reader) => reader,
            Err(Error::NotFound) => return Ok(Self::default()),
            Err(error) => return Err(error).context(FILE),
        };
        let bytes = crysirror_resource::read_all(reader.as_ref(), 4096).context(FILE)?;
        serde_json::from_slice(&bytes).context(FILE)
    }

    /// Resolve a tokenized `[rb,base,reading]` tag, including the tag name.
    pub fn ruby(self, args: &[String]) -> Result<Option<(&str, &str)>> {
        ensure!(self.relaxed_ruby || args.len() == 3, "QLIE ruby ABI");
        Ok(match args {
            [_, base, reading, ..] => Some((base, reading)),
            _ => None,
        })
    }

    /// Decode the 8-bit body after the reader has handled Unicode and NULs.
    pub fn decode_legacy(self, bytes: &[u8]) -> Result<String> {
        ensure!(bytes.len() <= 16 * 1024 * 1024, "QLIE text size limit");
        if let Some(mixed) = try_decode_mixed_sjis_gbk(bytes, self.gbk_wrappers) {
            return Ok(mixed);
        }
        let sjis =
            encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes);
        let gbk = encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes);
        match (sjis, gbk) {
            (Some(s), None) => Ok(s.into_owned()),
            (None, Some(g)) => Ok(g.into_owned()),
            (Some(s), Some(g)) => {
                if score_gbk_bytes(bytes) > score_sjis_bytes(bytes) {
                    Ok(g.into_owned())
                } else {
                    Ok(s.into_owned())
                }
            }
            (None, None) => {
                // Never replace undecodable bytes in executable script or resource names.
                anyhow::bail!("QLIE text source is neither UTF-16, UTF-8, CP932, nor GBK")
            }
        }
    }
}

fn has_binary_control_bytes(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c | 0x1a))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEncoding {
    Ascii,
    Sjis,
    Gbk,
    /// Line wrapped in untouched CP932 script markers (e.g. `【...】`, `％...％`)
    /// around a GBK payload so base CP932 parser scripts still match the markers.
    SjisDelimitedGbk,
}

fn classify_sjis_gbk_bytes(bytes: &[u8]) -> Option<(LineEncoding, std::borrow::Cow<'_, str>, i64)> {
    if bytes.is_ascii() {
        return std::str::from_utf8(bytes)
            .ok()
            .map(|s| (LineEncoding::Ascii, std::borrow::Cow::Borrowed(s), 0));
    }
    let sjis = encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes);
    let gbk = encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes);
    match (sjis, gbk) {
        (Some(s), None) => Some((LineEncoding::Sjis, s, i64::MAX)),
        (None, Some(g)) => Some((LineEncoding::Gbk, g, i64::MAX)),
        (Some(s), Some(g)) => {
            let delta = score_sjis_bytes(bytes).saturating_sub(score_gbk_bytes(bytes));
            if delta < 0 {
                Some((LineEncoding::Gbk, g, delta.saturating_neg()))
            } else {
                Some((LineEncoding::Sjis, s, delta))
            }
        }
        (None, None) => None,
    }
}

/// Untouched CP932 scenario formatters match full-width CP932 delimiters
/// (`【...】` = `0x81 0x79`..`0x81 0x7A`, `％...％` = `0x81 0x93`..`0x81 0x93`)
/// as raw bytes, so localized GBK scripts preserve those CP932 wrapper bytes
/// around GBK names/tags on the same line. Unwrap those matched pairs before
/// classifying the inner payload so neither the wrappers turn into GBK
/// mojibake (`亂`/`亃`, `亾`) nor the wrappers' CP932 score drags a short GBK
/// payload into CP932 mojibake.
fn classify_sjis_gbk_line(line: &[u8]) -> Option<(LineEncoding, std::borrow::Cow<'_, str>, i64)> {
    const CP932_DELIMITED_PAIRS: &[(&[u8], &[u8], &str, &str)] = &[
        (&[0x81, 0x79], &[0x81, 0x7a], "【", "】"),
        (&[0x81, 0x93], &[0x81, 0x93], "％", "％"),
    ];
    let lead_len = line
        .iter()
        .take_while(|&&b| matches!(b, b' ' | b'\t'))
        .count();
    let trail_start = line
        .iter()
        .rposition(|&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .map_or(lead_len, |idx| idx + 1);
    if trail_start > lead_len {
        let body = &line[lead_len..trail_start];
        for &(open_bytes, close_bytes, open_str, close_str) in CP932_DELIMITED_PAIRS {
            if body.len() > open_bytes.len() + close_bytes.len()
                && body.starts_with(open_bytes)
                && body.ends_with(close_bytes)
            {
                let inner = &body[open_bytes.len()..body.len() - close_bytes.len()];
                if let Some((enc, inner_text, margin)) = classify_sjis_gbk_bytes(inner) {
                    let lead = std::str::from_utf8(&line[..lead_len]).ok()?;
                    let trail = std::str::from_utf8(&line[trail_start..]).ok()?;
                    let mut out = String::with_capacity(
                        lead.len()
                            + open_str.len()
                            + inner_text.len()
                            + close_str.len()
                            + trail.len(),
                    );
                    out.push_str(lead);
                    out.push_str(open_str);
                    out.push_str(&inner_text);
                    out.push_str(close_str);
                    out.push_str(trail);
                    let (line_enc, line_margin) = match enc {
                        LineEncoding::Gbk => {
                            // A pair of half-width Japanese kana can look like a GBK
                            // ideograph. Require independent evidence for these lines.
                            let ambiguous = inner.iter().all(|b| (0xa1..=0xdf).contains(b));
                            (
                                LineEncoding::SjisDelimitedGbk,
                                if ambiguous { 0 } else { margin },
                            )
                        }
                        LineEncoding::Sjis | LineEncoding::Ascii => {
                            (LineEncoding::Sjis, margin.max(6))
                        }
                        LineEncoding::SjisDelimitedGbk => unreachable!(),
                    };
                    return Some((line_enc, std::borrow::Cow::Owned(out), line_margin));
                }
            }
        }
    }
    classify_sjis_gbk_bytes(line)
}

/// Localized 8-bit QLIE scripts frequently preserve original CP932 bytes on
/// directive/identifier lines while writing translated dialogue or captions in
/// GBK/GB18030 within the same file. Whole-file GB18030 decoding succeeds on
/// most CP932 pairs and turns internal identifiers into mojibake, breaking
/// cross-file lookups against untouched CP932 system scripts. Decode strictly
/// line-by-line (0x0A is never a CP932 or GB18030 trailing byte) only when
/// every line is valid without replacement and both encodings appear strongly.
fn try_decode_mixed_sjis_gbk(bytes: &[u8], wrappers: bool) -> Option<String> {
    const STRONG_MARGIN: i64 = 4;
    if has_binary_control_bytes(bytes) || !bytes.contains(&b'\n') {
        return None;
    }
    let mut has_strong_sjis = false;
    let mut has_strong_gbk = false;
    let mut decoded = String::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        let (enc, text, margin) = if wrappers {
            classify_sjis_gbk_line(line)?
        } else {
            classify_sjis_gbk_bytes(line)?
        };
        match enc {
            LineEncoding::SjisDelimitedGbk => {
                // Matched CP932 wrapper pair (`【】` / `％％`) scores +6 SJIS vs 0 GBK.
                has_strong_sjis = true;
                has_strong_gbk |= margin >= STRONG_MARGIN;
            }
            LineEncoding::Sjis if margin >= STRONG_MARGIN => has_strong_sjis = true,
            LineEncoding::Gbk if margin >= STRONG_MARGIN => has_strong_gbk = true,
            LineEncoding::Ascii | LineEncoding::Sjis | LineEncoding::Gbk => {}
        }
        decoded.push_str(&text);
    }
    (has_strong_sjis && has_strong_gbk).then_some(decoded)
}

fn score_sjis_bytes(bytes: &[u8]) -> i64 {
    let mut score = 0i64;
    let mut i = 0;
    while i < bytes.len() {
        let b1 = bytes[i];
        if b1 < 0x80 {
            i += 1;
        } else if (0xa1..=0xdf).contains(&b1) {
            score -= 2;
            i += 1;
        } else if (matches!(b1, 0x81..=0x9f | 0xe0..=0xfc)) && i + 1 < bytes.len() {
            let b2 = bytes[i + 1];
            score += if b1 == 0x82 && (0x9f..=0xf1).contains(&b2) {
                4
            } else if b1 == 0x83 && (0x40..=0x96).contains(&b2) {
                4
            } else if b1 == 0x81 && (0x40..=0xac).contains(&b2) {
                3
            } else if b1 == 0x82 && (0x4f..=0x9a).contains(&b2) {
                2
            } else if (0x88..=0x97).contains(&b1) || (b1 == 0x98 && b2 <= 0x72) {
                2
            } else if (0x98..=0x9f).contains(&b1) || (0xe0..=0xea).contains(&b1) {
                1
            } else if b1 >= 0xed {
                -1
            } else {
                1
            };
            i += 2;
        } else {
            score -= 4;
            i += 1;
        }
    }
    score
}

fn score_gbk_bytes(bytes: &[u8]) -> i64 {
    let mut score = 0i64;
    let mut i = 0;
    while i < bytes.len() {
        let b1 = bytes[i];
        if b1 < 0x80 {
            i += 1;
        } else if (0x81..=0xfe).contains(&b1) && i + 1 < bytes.len() {
            let b2 = bytes[i + 1];
            if b2 < 0x40 || b2 == 0x7f || b2 == 0xff {
                score -= 4;
            } else if (0xb0..=0xd7).contains(&b1) && (0xa1..=0xfe).contains(&b2) {
                score += 3;
            } else if (0xa1..=0xa3).contains(&b1) && (0xa1..=0xfe).contains(&b2) {
                score += 3;
            } else if (0xa4..=0xa5).contains(&b1) && (0xa1..=0xf6).contains(&b2) {
                score += 2;
            } else if (0xd8..=0xf7).contains(&b1) && (0xa1..=0xfe).contains(&b2) {
                score += 2;
            } else if (0xa6..=0xaf).contains(&b1) && (0xa1..=0xfe).contains(&b2) {
                score += 1;
            }
            i += 2;
        } else {
            score -= 4;
            i += 1;
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_text_handles_mixed_cp932_and_gbk_lines() {
        let sjis = |s: &str| {
            let (raw, _, err) = encoding_rs::SHIFT_JIS.encode(s);
            assert!(!err, "CP932 fixture failed for {s}");
            raw.into_owned()
        };
        let gbk = |s: &str| {
            let (raw, _, err) = encoding_rs::GB18030.encode(s);
            assert!(!err, "GB18030 fixture failed for {s}");
            raw.into_owned()
        };

        let mut raw = Vec::new();
        raw.extend_from_slice(&sjis("@@@システム\\header.s\r\n"));
        raw.extend_from_slice(&sjis("^bg0,背景画像,cut,,,\"Filter0=モノクロ\"\r\n"));
        raw.extend_from_slice(&gbk("測試角色，「這是一段繁體與簡體混合的測試對話。」\r\n"));
        raw.extend_from_slice(&sjis("^ispeed,\"背景1\",0\r\n"));
        raw.extend_from_slice(&gbk("^select1,選擇第一個項目。,選擇第二個項目。\n"));
        raw.extend_from_slice(&sjis("\\ans,\"大\""));

        let expected = concat!(
            "@@@システム\\header.s\r\n",
            "^bg0,背景画像,cut,,,\"Filter0=モノクロ\"\r\n",
            "測試角色，「這是一段繁體與簡體混合的測試對話。」\r\n",
            "^ispeed,\"背景1\",0\r\n",
            "^select1,選擇第一個項目。,選擇第二個項目。\n",
            "\\ans,\"大\"",
        );
        assert_eq!(Patch::default().decode_legacy(&raw).unwrap(), expected);

        // A file containing binary control bytes never enters mixed-line mode.
        let mut with_ctrl = raw.clone();
        with_ctrl.push(0x01);
        assert!(try_decode_mixed_sjis_gbk(&with_ctrl, false).is_none());

        // Single-encoding multi-line files stay on the uniform decoder path.
        let pure_jp = sjis("@@@システム\\header.s\r\n^ispeed,\"背景1\",0\r\nテスト。\r\n");
        assert!(try_decode_mixed_sjis_gbk(&pure_jp, false).is_none());
        assert_eq!(
            Patch::default().decode_legacy(&pure_jp).unwrap(),
            "@@@システム\\header.s\r\n^ispeed,\"背景1\",0\r\nテスト。\r\n"
        );
        let pure_zh = gbk("第一行中文内容。\r\n第二行测试对话。\r\n");
        assert!(try_decode_mixed_sjis_gbk(&pure_zh, false).is_none());
        assert_eq!(
            Patch::default().decode_legacy(&pure_zh).unwrap(),
            "第一行中文内容。\r\n第二行测试对话。\r\n"
        );
    }

    #[test]
    fn decode_text_handles_cp932_delimited_gbk_lines() {
        let patch = Patch {
            gbk_wrappers: true,
            ..Default::default()
        };
        let sjis = |s: &str| {
            let (raw, _, err) = encoding_rs::SHIFT_JIS.encode(s);
            assert!(!err, "CP932 fixture failed for {s}");
            raw.into_owned()
        };
        let gbk = |s: &str| {
            let (raw, _, err) = encoding_rs::GB18030.encode(s);
            assert!(!err, "GB18030 fixture failed for {s}");
            raw.into_owned()
        };
        let wrap_brackets = |inner: &[u8], lead: &[u8], trail: &[u8]| {
            let mut out = Vec::new();
            out.extend_from_slice(lead);
            out.extend_from_slice(&[0x81, 0x79]); // CP932 【
            out.extend_from_slice(inner);
            out.extend_from_slice(&[0x81, 0x7a]); // CP932 】
            out.extend_from_slice(trail);
            out
        };

        // Mixed CP932 + GBK script with CP932 `【...】` / `％...％` wrapping GBK names.
        let mut raw = Vec::new();
        raw.extend_from_slice(&sjis("^bg01,file:bg/背景1\r\n"));
        raw.extend_from_slice(&wrap_brackets(&gbk("测试角色"), b"", b"\r\n"));
        // Single GBK/3 char invalid in CP932 (0xEF 0x72 -> 飏).
        raw.extend_from_slice(&wrap_brackets(&[0xef, 0x72], b"", b"\r\n"));
        // Short GBK word containing a GBK/3 byte pair where CP932 brackets' +6
        // score would otherwise pull the whole line into CP932 mojibake.
        raw.extend_from_slice(&wrap_brackets(&gbk("教師"), b"\t", b"\r\n"));
        raw.extend_from_slice(&[0x81, 0x93]);
        raw.extend_from_slice(b"voice01");
        raw.extend_from_slice(&[0x81, 0x93]);
        raw.extend_from_slice(b"\r\n");
        raw.extend_from_slice(&gbk("「这是一段简体中文测试对话。」\r\n"));

        let expected = concat!(
            "^bg01,file:bg/背景1\r\n",
            "【测试角色】\r\n",
            "【飏】\r\n",
            "\t【教師】\r\n",
            "％voice01％\r\n",
            "「这是一段简体中文测试对话。」\r\n",
        );
        assert_eq!(patch.decode_legacy(&raw).unwrap(), expected);

        // Even a GBK-only dialogue script without Japanese directive lines still
        // decodes CP932-bracketed GBK speaker lines cleanly.
        let mut gbk_only_with_markers = Vec::new();
        gbk_only_with_markers.extend_from_slice(&wrap_brackets(&gbk("主角"), b"", b"\r\n"));
        gbk_only_with_markers.extend_from_slice(&gbk("「没有日文资源行的纯中文脚本。」\r\n"));
        assert_eq!(
            patch.decode_legacy(&gbk_only_with_markers).unwrap(),
            "【主角】\r\n「没有日文资源行的纯中文脚本。」\r\n"
        );

        // Pure CP932 Japanese scripts with `【...】` speaker lines stay uniform CP932.
        for name in ["ｱｲ", "ﾏﾏ", "ﾘﾝ", "ｶﾅ", "ﾕｷ"] {
            let jp = format!("【{name}】\r\nこんにちは。\r\n");
            assert_eq!(patch.decode_legacy(&sjis(&jp)).unwrap(), jp);
        }
        let pure_jp = sjis("【テスト】\r\n％voice01％\r\n「日本語のセリフ。」\r\n");
        assert!(try_decode_mixed_sjis_gbk(&pure_jp, true).is_none());
        assert_eq!(
            patch.decode_legacy(&pure_jp).unwrap(),
            "【テスト】\r\n％voice01％\r\n「日本語のセリフ。」\r\n"
        );
    }
}
