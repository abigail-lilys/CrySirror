// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Expat-shaped SAX events over a complete UTF-8 document, reusable without
//! a VM. Event granularity follows expat's: character data arrives as runs,
//! each line break (CR, LF or CRLF, normalised to "\n") and each character or
//! predefined entity reference as its own event; attribute values are
//! normalised (tab/CR/LF to space, references resolved); an empty element
//! reports start then end. Every event carries its original markup for an
//! expat default handler. Errors use expat's codes and strings, with the
//! events before the error kept, as `XML_Parse` delivers them.
//!
//! There is no DTD processing: an entity other than the five predefined
//! ones is `undefined entity`, as in expat without a DTD declaring it.
use quick_xml::{Reader, events::Event};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaxEvent {
    StartElement { name: String, attributes: Vec<(String, String)> },
    EndElement { name: String },
    CharacterData(String),
    ProcessingInstruction { target: String, data: String },
    Comment(String),
    StartCdata,
    EndCdata,
    /// Markup expat reports only to a default handler (XML/doctype
    /// declarations, whitespace outside the document element).
    Default,
}

/// One event with the original markup it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaxItem {
    pub event: SaxEvent,
    pub raw: String,
}

/// Expat `XML_Error` codes used here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaxError {
    Syntax = 2,
    NoElements = 3,
    InvalidToken = 4,
    UnclosedToken = 5,
    TagMismatch = 7,
    DuplicateAttribute = 8,
    JunkAfterDocElement = 9,
    UndefinedEntity = 11,
    MisplacedXmlPi = 17,
    UnclosedCdataSection = 20,
}

impl SaxError {
    /// `XML_ErrorString`.
    pub fn message(self) -> &'static str {
        match self {
            Self::Syntax => "syntax error",
            Self::NoElements => "no element found",
            Self::InvalidToken => "not well-formed (invalid token)",
            Self::UnclosedToken => "unclosed token",
            Self::TagMismatch => "mismatched tag",
            Self::DuplicateAttribute => "duplicate attribute",
            Self::JunkAfterDocElement => "junk after document element",
            Self::UndefinedEntity => "undefined entity",
            Self::MisplacedXmlPi => "XML or text declaration not at start of entity",
            Self::UnclosedCdataSection => "unclosed CDATA section",
        }
    }
}

/// Where the parse stopped, as expat's position queries report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaxPosition {
    pub byte_index: i64,
    /// 1-based.
    pub line: u64,
    /// 0-based, in bytes.
    pub column: u64,
}

#[derive(Clone, Debug)]
pub struct SaxResult {
    pub items: Vec<SaxItem>,
    pub error: Option<SaxError>,
    pub position: SaxPosition,
}

fn position(input: &[u8], at: usize) -> SaxPosition {
    let at = at.min(input.len());
    let mut line = 1;
    let mut start = 0;
    let mut i = 0;
    while i < at {
        match input[i] {
            b'\n' => {
                line += 1;
                start = i + 1;
            }
            b'\r' => {
                line += 1;
                if input.get(i + 1) == Some(&b'\n') && i + 1 < at {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    SaxPosition { byte_index: at as i64, line, column: (at - start) as u64 }
}

fn predefined(name: &str) -> Option<char> {
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

fn char_ref(body: &str) -> Option<char> {
    let n = if let Some(hex) = body.strip_prefix("#x") {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        body.strip_prefix('#')?.parse().ok()?
    };
    char::from_u32(n).filter(|&c| matches!(c, '\t' | '\n' | '\r') || c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
}

/// Resolve a `&name;` reference body.
fn reference(body: &str) -> Result<char, SaxError> {
    if body.starts_with('#') {
        char_ref(body).ok_or(SaxError::InvalidToken)
    } else {
        predefined(body).ok_or(SaxError::UndefinedEntity)
    }
}

/// Split text into expat's character-data runs.
fn push_text(items: &mut Vec<SaxItem>, raw: &str, cdata: bool) -> Result<(), SaxError> {
    let mut run = String::new();
    let mut run_raw = String::new();
    let flush = |items: &mut Vec<SaxItem>, run: &mut String, run_raw: &mut String| {
        if !run.is_empty() {
            items.push(SaxItem { event: SaxEvent::CharacterData(std::mem::take(run)), raw: std::mem::take(run_raw) });
        }
    };
    let mut chars = raw.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\r' | '\n' => {
                flush(items, &mut run, &mut run_raw);
                let mut r = c.to_string();
                if c == '\r' && chars.peek().is_some_and(|&(_, n)| n == '\n') {
                    chars.next();
                    r.push('\n');
                }
                items.push(SaxItem { event: SaxEvent::CharacterData("\n".into()), raw: r });
            }
            '&' if !cdata => {
                flush(items, &mut run, &mut run_raw);
                let end = raw[i..].find(';').ok_or(SaxError::InvalidToken)?;
                let body = &raw[i + 1..i + end];
                let value = reference(body)?;
                for _ in 0..body.chars().count() + 1 {
                    chars.next();
                }
                items.push(SaxItem { event: SaxEvent::CharacterData(value.to_string()), raw: raw[i..=i + end].to_string() });
            }
            '<' if !cdata => return Err(SaxError::InvalidToken),
            _ => {
                run.push(c);
                run_raw.push(c);
            }
        }
    }
    flush(items, &mut run, &mut run_raw);
    Ok(())
}

/// Attribute-value normalisation (XML 1.0 3.3.3, CDATA type).
fn attribute_value(raw: &str) -> Result<String, SaxError> {
    let mut out = String::new();
    let mut chars = raw.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\r' => {
                if chars.peek().is_some_and(|&(_, n)| n == '\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\t' => out.push(' '),
            '<' => return Err(SaxError::InvalidToken),
            '&' => {
                let end = raw[i..].find(';').ok_or(SaxError::InvalidToken)?;
                let body = &raw[i + 1..i + end];
                out.push(reference(body)?);
                for _ in 0..body.chars().count() + 1 {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn is_whitespace(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
}

fn start(raw: &str, empty: bool) -> Result<(String, Vec<(String, String)>), SaxError> {
    let inner = raw.strip_prefix('<').ok_or(SaxError::Syntax)?;
    let inner = inner.strip_suffix(if empty { "/>" } else { ">" }).ok_or(SaxError::UnclosedToken)?;
    let name_end = inner.find(|c: char| c.is_ascii_whitespace()).unwrap_or(inner.len());
    let name = &inner[..name_end];
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '.')) {
        return Err(SaxError::InvalidToken);
    }
    let mut attributes: Vec<(String, String)> = Vec::new();
    let mut rest = &inner[name_end..];
    loop {
        let trimmed = rest.trim_start_matches(|c: char| c.is_ascii_whitespace());
        if trimmed.is_empty() {
            break;
        }
        if trimmed.len() == rest.len() {
            // Attributes must be separated by whitespace.
            return Err(SaxError::InvalidToken);
        }
        let eq = trimmed.find('=').ok_or(SaxError::InvalidToken)?;
        let key = trimmed[..eq].trim_end_matches(|c: char| c.is_ascii_whitespace());
        if key.is_empty() || key.contains(|c: char| c.is_ascii_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '&')) {
            return Err(SaxError::InvalidToken);
        }
        let value = trimmed[eq + 1..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        let quote = value.chars().next().filter(|&q| q == '"' || q == '\'').ok_or(SaxError::InvalidToken)?;
        let close = value[1..].find(quote).ok_or(SaxError::UnclosedToken)?;
        if attributes.iter().any(|(k, _)| k == key) {
            return Err(SaxError::DuplicateAttribute);
        }
        attributes.push((key.to_string(), attribute_value(&value[1..1 + close])?));
        rest = &value[close + 2..];
    }
    Ok((name.to_string(), attributes))
}

/// Parse a complete document as `XML_Parse(..., isFinal = true)` with the
/// encoding forced to UTF-8 (`XML_ParserReset(parser, "UTF-8")`).
pub fn parse(input: &[u8]) -> SaxResult {
    let bom = if input.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
    let text = match std::str::from_utf8(&input[bom..]) {
        Ok(text) => text,
        Err(e) => {
            // Parse the valid prefix for its events; the error is at the bad byte.
            let valid = e.valid_up_to();
            let prefix = std::str::from_utf8(&input[bom..bom + valid]).unwrap_or("");
            let mut r = parse_str(prefix, bom, input);
            if r.error.is_none() || r.error == Some(SaxError::NoElements) {
                r.error = Some(SaxError::InvalidToken);
                r.position = position(input, bom + valid);
            }
            return r;
        }
    };
    parse_str(text, bom, input)
}

fn parse_str(text: &str, offset: usize, original: &[u8]) -> SaxResult {
    let mut items = Vec::new();
    let mut reader = Reader::from_str(text);
    let config = reader.config_mut();
    config.check_end_names = true;
    config.check_comments = true;
    config.expand_empty_elements = false;
    config.trim_text(false);
    let mut stack: Vec<String> = Vec::new();
    let mut root_done = false;
    let mut root_seen = false;
    let fail = |items: Vec<SaxItem>, error: SaxError, at: usize| SaxResult {
        items,
        error: Some(error),
        position: position(original, offset + at),
    };
    loop {
        let begin = reader.buffer_position() as usize;
        let event = match reader.read_event() {
            Ok(event) => event,
            Err(e) => {
                use quick_xml::errors::{Error, IllFormedError, SyntaxError};
                let at = reader.error_position() as usize;
                let error = match e {
                    Error::Syntax(SyntaxError::UnclosedCData) => SaxError::UnclosedCdataSection,
                    Error::Syntax(_) => SaxError::UnclosedToken,
                    Error::IllFormed(IllFormedError::MismatchedEndTag { .. } | IllFormedError::UnmatchedEndTag(_)) => {
                        SaxError::TagMismatch
                    }
                    Error::IllFormed(IllFormedError::MissingEndTag(_)) => SaxError::NoElements,
                    _ => SaxError::InvalidToken,
                };
                return fail(items, error, at);
            }
        };
        let end = reader.buffer_position() as usize;
        let raw = &text[begin..end];
        let item = |event| SaxItem { event, raw: raw.to_string() };
        match event {
            Event::Eof => break,
            Event::Decl(_) => {
                if begin != 0 {
                    return fail(items, SaxError::MisplacedXmlPi, begin);
                }
                items.push(item(SaxEvent::Default));
            }
            Event::DocType(_) => {
                if root_seen {
                    return fail(items, SaxError::Syntax, begin);
                }
                items.push(item(SaxEvent::Default));
            }
            Event::PI(pi) => {
                let target = String::from_utf8_lossy(pi.target()).into_owned();
                if target.eq_ignore_ascii_case("xml") {
                    return fail(items, SaxError::MisplacedXmlPi, begin);
                }
                let content = String::from_utf8_lossy(&pi[..]).into_owned();
                let data = content[target.len().min(content.len())..]
                    .trim_start_matches(|c: char| c.is_ascii_whitespace())
                    .to_string();
                items.push(item(SaxEvent::ProcessingInstruction { target, data }));
            }
            Event::Comment(c) => {
                let body = String::from_utf8_lossy(&c[..]).replace("\r\n", "\n").replace('\r', "\n");
                items.push(item(SaxEvent::Comment(body)));
            }
            Event::Start(_) | Event::Empty(_) => {
                let empty = matches!(event, Event::Empty(_));
                if root_done {
                    return fail(items, SaxError::JunkAfterDocElement, begin);
                }
                let (name, attributes) = match start(raw, empty) {
                    Ok(v) => v,
                    Err(e) => return fail(items, e, begin),
                };
                root_seen = true;
                items.push(item(SaxEvent::StartElement { name: name.clone(), attributes }));
                if empty {
                    items.push(SaxItem { event: SaxEvent::EndElement { name }, raw: String::new() });
                    if stack.is_empty() {
                        root_done = true;
                    }
                } else {
                    stack.push(name);
                }
            }
            Event::End(e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if stack.pop().as_deref() != Some(name.as_str()) {
                    return fail(items, SaxError::TagMismatch, begin);
                }
                items.push(item(SaxEvent::EndElement { name }));
                if stack.is_empty() {
                    root_done = true;
                }
            }
            Event::CData(c) => {
                if stack.is_empty() {
                    return fail(items, SaxError::InvalidToken, begin);
                }
                items.push(SaxItem { event: SaxEvent::StartCdata, raw: "<![CDATA[".into() });
                let body = String::from_utf8_lossy(&c[..]).into_owned();
                if let Err(e) = push_text(&mut items, &body, true) {
                    return fail(items, e, begin);
                }
                items.push(SaxItem { event: SaxEvent::EndCdata, raw: "]]>".into() });
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                if stack.is_empty() {
                    if matches!(event, Event::Text(_)) && is_whitespace(raw) {
                        items.push(item(SaxEvent::Default));
                        continue;
                    }
                    let error = if root_done { SaxError::JunkAfterDocElement } else { SaxError::Syntax };
                    let at = begin + raw.len() - raw.trim_start_matches(|c: char| c.is_ascii_whitespace()).len();
                    return fail(items, error, at);
                }
                if raw.contains("]]>") {
                    return fail(items, SaxError::InvalidToken, begin + raw.find("]]>").unwrap());
                }
                if let Err(e) = push_text(&mut items, raw, false) {
                    return fail(items, e, begin);
                }
            }
        }
    }
    if !stack.is_empty() || !root_seen {
        return fail(items, SaxError::NoElements, text.len());
    }
    SaxResult { items, error: None, position: position(original, offset + text.len()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn events(xml: &str) -> Vec<SaxEvent> {
        let r = parse(xml.as_bytes());
        assert_eq!(r.error, None, "{xml}");
        r.items.into_iter().map(|i| i.event).collect()
    }
    fn chars(s: &str) -> SaxEvent {
        SaxEvent::CharacterData(s.into())
    }

    #[test]
    fn expat_granularity_and_normalisation() {
        use SaxEvent::*;
        let e = events("<?xml version=\"1.0\"?>\n<a x=\"1&amp;\n2\" y='&#65;'>t1\r\nt&lt;2<b/><!--c--><?p d e?><![CDATA[x\ny]]></a>\n");
        assert_eq!(e, vec![
            Default,
            Default,
            StartElement { name: "a".into(), attributes: vec![("x".into(), "1& 2".into()), ("y".into(), "A".into())] },
            chars("t1"), chars("\n"), chars("t"), chars("<"), chars("2"),
            StartElement { name: "b".into(), attributes: vec![] },
            EndElement { name: "b".into() },
            Comment("c".into()),
            ProcessingInstruction { target: "p".into(), data: "d e".into() },
            StartCdata, chars("x"), chars("\n"), chars("y"), EndCdata,
            EndElement { name: "a".into() },
            Default,
        ]);
    }

    #[test]
    fn errors_use_expat_codes_and_keep_prior_events() {
        let r = parse(b"<a>\n <b></c></a>");
        assert_eq!(r.error, Some(SaxError::TagMismatch));
        assert_eq!(r.position.line, 2);
        assert!(r.items.iter().any(|i| matches!(&i.event, SaxEvent::StartElement { name, .. } if name == "b")));
        assert_eq!(parse(b"<a>").error, Some(SaxError::NoElements));
        assert_eq!(parse(b"").error, Some(SaxError::NoElements));
        assert_eq!(parse(b"<a/><b/>").error, Some(SaxError::JunkAfterDocElement));
        assert_eq!(parse(b"<a x='1' x='2'/>").error, Some(SaxError::DuplicateAttribute));
        assert_eq!(parse(b"<a>&nbsp;</a>").error, Some(SaxError::UndefinedEntity));
        assert_eq!(parse(b" <?xml version='1.0'?><a/>").error, Some(SaxError::MisplacedXmlPi));
        assert_eq!(parse(b"<a>\xff</a>").error, Some(SaxError::InvalidToken));
        assert_eq!(SaxError::TagMismatch.message(), "mismatched tag");
    }
}
