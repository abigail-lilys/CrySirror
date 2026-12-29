//! A field in which the player writes a name. The host owns the input method;
//! the script shows the text.

use crate::engine::{Engine, Params};

#[derive(Default)]
pub(crate) struct Ime {
    open: bool,
    /// The text, as the scripts keep it.
    text: Vec<u8>,
    done: bool,
}

/// Longest text, in bytes.
const MOST: usize = 1022;

/// A letter in full width.
fn full(c: char) -> char {
    const HALF: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";
    match c {
        ' ' => '\u{3000}',
        '!'..='~' => char::from_u32(c as u32 + 0xfee0).unwrap_or(c),
        '\u{ff61}'..='\u{ff9f}' => HALF.chars().nth(c as usize - 0xff61).unwrap_or(c),
        c => c,
    }
}

impl Engine {
    /// The first part of a text that has whole letters only.
    pub(crate) fn cut_text<'a>(&self, text: &'a [u8], most: usize) -> &'a [u8] {
        let mut end = 0;
        while end < text.len() {
            let next = end + self.char_size(text[end]);
            if next > most.min(text.len()) {
                break;
            }
            end = next;
        }
        &text[..end]
    }
}

fn open(e: &mut Engine, on: bool) {
    let (w, h) = e.gfx.view;
    e.own.ime = Ime {
        open: on,
        text: if on {
            Vec::new()
        } else {
            std::mem::take(&mut e.own.ime.text)
        },
        done: false,
    };
    let mut io = e.io.borrow_mut();
    io.typed.clear();
    io.text_field = on.then_some([0, h - 40, w, 32]);
}
pub(super) fn update(e: &mut Engine) {
    if !e.own.ime.open {
        return;
    }
    let typed = std::mem::take(&mut e.io.borrow_mut().typed);
    let typed: String = typed
        .chars()
        .filter(|c| !c.is_control())
        .map(full)
        .collect();
    if typed.is_empty() {
        return;
    }
    let text = e.codecs.encode_text(e.options.encoding, &typed);
    (e.own.ime.text, e.own.ime.done) = (e.cut_text(&text, MOST).to_vec(), true);
}

/// What the scripts ask. False when a number has no question.
pub(super) fn call(e: &mut Engine, p: &Params) -> bool {
    match p.n(0) {
        0 => open(e, true),
        1 => open(e, false),
        2 => {
            let on = e.own.ime.open && e.io.borrow().composing;
            e.answer_word(on.into());
        }
        3 => {
            let at = p.u(1);
            let text = e.cut_text(&e.own.ime.text, p.u(2)).to_vec();
            let order = e.m.text(at).cmp(&e.own.ime.text) as i32;
            e.m.put(at, &[&text[..], &[0, 0]].concat());
            e.answer_word(text.len() as u32);
            e.answer(order as u32);
            e.own.ime.text = text;
        }
        // The host draws the text that is being composed, so the mark in it
        // stays at the start.
        4 | 5 => e.answer_word(0),
        6 => {
            let differs = e.m.text(p.u(1)) != e.own.ime.text;
            e.answer_word(differs.into());
        }
        7 => e.answer_word(if e.own.ime.done { 2 } else { 0 }),
        _ => return false,
    }
    true
}
