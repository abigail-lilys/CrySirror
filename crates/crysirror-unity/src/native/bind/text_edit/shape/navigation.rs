// SPDX-License-Identifier: MPL-2.0
//! TextSelectionService uses indices in the last shaped UTF-16 snapshot.
//! Visual arrows reverse for RTL. Paragraph commands stay in logical order.
use super::*;

mod words;

#[derive(Debug)]
pub(super) struct Stops {
    paragraphs: Vec<i32>,
    graphemes: Vec<bool>,
    carets: Vec<i32>,
    words: std::sync::OnceLock<words::Words>,
}

impl Display {
    fn stops(&self) -> &Stops {
        self.navigation.get_or_init(|| {
            let mut paragraphs = vec![0];
            let mut i = 0;
            while i < self.text.len() {
                let ch = self.text[i];
                i += 1;
                if matches!(ch, 10..=13 | 0x85 | 0x2028 | 0x2029) {
                    if ch == 13 && self.text.get(i) == Some(&10) {
                        i += 1;
                    }
                    paragraphs.push(i as i32);
                }
            }
            // The two tests are distinct. GetValidPointIndex accepts a
            // Unicode break inside a ligature. Arrow motion also requires
            // a change in the logical-to-glyph table (1a2e2cc..1a2e2e4).
            let graphemes = self.breaks.as_ref().map_or_else(
                || crysirror_text::font_face::utf16_grapheme_boundaries(&self.text),
                |b| b.graphemes(&self.text),
            );
            let mut carets = vec![0];
            let len = self.text.len() as i32;
            for i in 1..len {
                if graphemes[i as usize] && self.glyph_index(i) != self.glyph_index(i - 1) {
                    carets.push(i);
                }
            }
            if len != 0 {
                carets.push(len);
            }
            Stops {
                paragraphs,
                graphemes,
                carets,
                words: std::sync::OnceLock::new(),
            }
        })
    }

    fn step(&self, pos: i32, right: bool) -> i32 {
        let c = &self.stops().carets;
        if right != self.rtl {
            c.get(c.partition_point(|&i| i <= pos))
                .copied()
                .unwrap_or(self.text.len() as i32)
        } else {
            c[c.partition_point(|&i| i < pos).saturating_sub(1)]
        }
    }

    fn valid(&self, pos: i32) -> i32 {
        let pos = pos.clamp(0, self.text.len() as i32);
        if self.stops().graphemes[pos as usize] {
            pos
        } else {
            self.step(pos, true)
        }
    }

    fn paragraph(&self, method: &str, mut cursor: i32, mut anchor: i32) -> (i32, i32) {
        let len = self.text.len() as i32;
        match method {
            "SelectCurrentParagraph" => {
                // 1a41c30 uses opposite endpoints for start and end.
                anchor = self.paragraph_start(anchor);
                let probe = cursor.saturating_sub(1).max(0);
                if probe < len {
                    cursor = self.paragraph_end(probe);
                }
            }
            "SelectToStartOfParagraph" => cursor = self.paragraph_start(cursor),
            "SelectToEndOfParagraph" => {
                if cursor < len {
                    let end = self.paragraph_end(cursor);
                    let units = &self.text[..end as usize];
                    let newline = if units.ends_with(&[13, 10]) {
                        2
                    } else if matches!(units.last(), Some(10..=13 | 0x85 | 0x2028 | 0x2029)) {
                        1
                    } else {
                        0
                    };
                    cursor = end - newline;
                }
            }
            "MoveParagraphBackward"
            | "MoveParagraphForward"
            | "SelectParagraphForward"
            | "SelectParagraphBackward"
            | "SelectToNextParagraph"
            | "SelectToPreviousParagraph" => {
                if matches!(
                    method,
                    "MoveParagraphForward" | "SelectParagraphForward" | "SelectToNextParagraph"
                ) {
                    if cursor < len {
                        cursor = self.paragraph_end(cursor);
                    }
                } else {
                    cursor = self.paragraph_start(cursor.saturating_sub(1));
                }
                if matches!(method, "MoveParagraphForward" | "MoveParagraphBackward") {
                    anchor = cursor;
                }
            }
            _ => unreachable!(),
        }
        (cursor, anchor)
    }

    fn paragraph_start(&self, pos: i32) -> i32 {
        let p = &self.stops().paragraphs;
        p[p.partition_point(|&start| start <= pos).saturating_sub(1)]
    }

    fn paragraph_end(&self, pos: i32) -> i32 {
        let p = &self.stops().paragraphs;
        p.get(p.partition_point(|&start| start <= pos))
            .copied()
            .unwrap_or(self.text.len() as i32)
    }
}

impl Editor {
    // 1a36620/1a36890: restore the IME caret first. Delete erases
    // after the insertion point, Backspace erases before it. The amount
    // comes from the last shaped run, not the current UTF-16 edit buffer.
    fn erase_adjacent(&mut self, back: bool) -> R<i32> {
        let before = self.endpoints();
        self.restore();
        if self.cursor != self.anchor {
            self.replace(None)?;
            return Ok(self.changes(before) | 8);
        }
        let n = self.text.len() as i32;
        let i = self.cursor.clamp(0, n);
        if (back && i == 0) || (!back && i == n) {
            return Ok(self.changes(before));
        }
        let reverse_at_edge = self.display.rtl && (i == 0 || i == n);
        let other = self.display.step(i, back == reverse_at_edge);
        let count = (i - other).abs();
        if count == 0 {
            return Ok(self.changes(before));
        }
        if back {
            if count > i {
                return Err(host("TextCore backspace exceeds preceding text"));
            }
            self.text.drain((i - count) as usize..i as usize);
            self.cursor = (self.cursor - count).max(0);
            self.anchor = (self.anchor - count).max(0);
            self.clear_position();
        } else {
            self.text.drain(i as usize..(i + count).min(n) as usize);
        }
        Ok(self.changes(before) | 8)
    }

    // Graphical commands use wrapped rows. Ordinary MoveLineStart/End
    // use paragraph boundaries even when the paragraph spans several rows.
    pub(super) fn graphical(&mut self, method: &str) -> i32 {
        let before = self.endpoints();
        let n = self.display.text.len() as i32;
        let a = self.cursor.clamp(0, n);
        let b = self.anchor.clamp(0, n);
        let start = method.ends_with("Start");
        let (pos, other) = if method.starts_with("Select") {
            (a, b)
        } else if start {
            (a.min(b), a.max(b))
        } else {
            (a.max(b), a.min(b))
        };
        self.cursor = if start {
            self.display.row_index("GetFirstCharacterIndexOnLine", pos)
        } else {
            let last = self.display.row_index("GetLastCharacterIndexOnLine", pos);
            match self.display.text.get(last as usize) {
                None => n,
                Some(10..=13 | 0x85 | 0x2028 | 0x2029) => last,
                Some(ch)
                    if last + 1 < n
                        && char::from_u32((*ch).into()).is_some_and(char::is_whitespace) =>
                {
                    last
                }
                _ => last + 1,
            }
        };
        if method.starts_with("Move") {
            self.anchor = self.cursor;
        } else {
            self.clear_position();
            self.anchor = other;
        }
        self.changes(before)
    }

    pub(super) fn drag_to(&mut self, index: i32) -> i32 {
        let before = self.endpoints();
        let len = self.display.text.len() as i32;
        self.cursor = self.cursor.clamp(0, len);
        self.anchor = self.anchor.clamp(0, len);
        let i = index.clamp(0, len);
        // The snap interval is captured at mouse-down. Crossing it changes
        // which endpoint is fixed. Paragraph mode moves the opposite edge.
        match self.drag {
            None => self.cursor = i,
            Some((lo, hi)) if self.snap == 0 => {
                if i <= lo {
                    self.anchor = self.cursor.max(self.anchor);
                    self.cursor = self.display.word_step(i, false);
                } else if i >= hi {
                    self.anchor = self.cursor.min(self.anchor);
                    self.cursor = self.display.word_step(i - 1, true);
                } else {
                    (self.cursor, self.anchor) = (lo.min(len), hi.min(len));
                }
            }
            Some((lo, hi)) => {
                if i < lo {
                    self.anchor = self.display.paragraph_start(i);
                } else if i >= hi {
                    self.cursor = self.display.paragraph("SelectToEndOfParagraph", i, 0).0;
                } else {
                    (self.cursor, self.anchor) = (hi.min(len), lo.min(len));
                }
            }
        }
        self.changes(before)
    }

    fn navigate(&mut self, method: &str, pos: i32) -> i32 {
        let before = self.endpoints();
        let len = self.display.text.len() as i32;
        match method {
            "MoveGraphicalLineStart"
            | "MoveGraphicalLineEnd"
            | "SelectGraphicalLineStart"
            | "SelectGraphicalLineEnd"
            | "ExpandSelectGraphicalLineStart"
            | "ExpandSelectGraphicalLineEnd" => return self.graphical(method),
            "NextCodePointIndex" => return self.display.step(pos, true),
            "PreviousCodePointIndex" => return self.display.step(pos, false),
            "GetValidPointIndex" => return self.display.valid(pos),
            "GetEndOfPreviousWord" | "GetStartOfNextWord" => {
                return self.display.word_step(pos, method == "GetStartOfNextWord");
            }
            "MoveWordRight"
            | "MoveWordLeft"
            | "MoveToStartOfNextWord"
            | "MoveToEndOfPreviousWord"
            | "SelectWordRight"
            | "SelectWordLeft"
            | "SelectToStartOfNextWord"
            | "SelectToEndOfPreviousWord"
            | "SelectCurrentWord" => self.select_word(method),
            "MoveLeft" | "MoveRight" | "SelectLeft" | "SelectRight" => {
                let right = matches!(method, "MoveRight" | "SelectRight");
                self.cursor = self.cursor.clamp(0, len);
                self.anchor = self.anchor.clamp(0, len);
                if matches!(method, "SelectLeft" | "SelectRight") {
                    // 1a40e7a / 1a40f4a consume the whole-word selection
                    // flag on the first extension, preserving alternate x.
                    if std::mem::take(&mut self.word_selection)
                        && (if right {
                            self.cursor < self.anchor
                        } else {
                            self.cursor > self.anchor
                        })
                    {
                        std::mem::swap(&mut self.cursor, &mut self.anchor);
                    }
                    self.cursor = self.display.step(self.cursor, right);
                } else {
                    self.clear_position();
                    self.cursor = if self.cursor == self.anchor {
                        self.display.step(self.cursor, right)
                    } else if right {
                        self.cursor.max(self.anchor)
                    } else {
                        self.cursor.min(self.anchor)
                    };
                    self.anchor = self.cursor;
                }
            }
            // 1a42720 and 1a427f0 read paragraph offsets, not the
            // wrapped rows used by MoveGraphicalLineStart/End. Preserve
            // the horizontal goal and collapse either selection endpoint.
            "MoveLineStart" | "MoveLineEnd" => {
                self.cursor = if method == "MoveLineStart" {
                    self.display.paragraph_start(self.cursor)
                } else {
                    self.display
                        .paragraph("SelectToEndOfParagraph", self.cursor, self.anchor)
                        .0
                };
                self.anchor = self.cursor;
            }
            "SelectCurrentParagraph"
            | "SelectToStartOfParagraph"
            | "SelectToEndOfParagraph"
            | "MoveParagraphBackward"
            | "MoveParagraphForward"
            | "SelectParagraphForward"
            | "SelectParagraphBackward"
            | "SelectToNextParagraph"
            | "SelectToPreviousParagraph" => {
                if matches!(
                    method,
                    "SelectCurrentParagraph" | "SelectParagraphForward" | "SelectParagraphBackward"
                ) {
                    self.clear_position();
                }
                (self.cursor, self.anchor) =
                    self.display.paragraph(method, self.cursor, self.anchor);
            }
            _ => unreachable!(),
        }
        self.changes(before)
    }
}

pub(super) fn install(vm: &mut Runtime, asm: usize, state: &Arc<Mutex<Infos>>, engine: &Shared) {
    use TypeSig::{ByRef, I, I4, Void};
    for method in [
        "Backspace",
        "Delete",
        "Cut",
        "DeleteWordBack",
        "DeleteWordForward",
        "DeleteLineBack",
    ] {
        let shared = state.clone();
        let engine = Arc::downgrade(engine);
        register(vm, asm, EDIT, method, &[I], I4, move |_, a| {
            let id = a[0].as_native_int()?;
            if id == 0 {
                return Ok(Some(Value::I32(0)));
            }
            let mut guard = lock(&shared, "TextCore")?;
            let editor = guard
                .entries
                .get_mut(&id)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?;
            let result = if method == "Cut" {
                // 1a37ad0 takes a copy of the displayed selection before
                // deleting the editable range through DeleteSelection.
                let selected = editor.display_selection();
                if selected.is_empty() {
                    0
                } else {
                    let text = String::from_utf16_lossy(selected);
                    let e = engine
                        .upgrade()
                        .ok_or_else(|| host("expired TextCore host"))?;
                    let mut gui = crate::native::bind::imgui::state::gui(&e)?;
                    gui.copy_buffer = text;
                    editor.replace(None)?
                }
            } else if method == "DeleteLineBack" {
                editor.erase_line_back()?
            } else if matches!(method, "DeleteWordBack" | "DeleteWordForward") {
                editor.erase_word(method == "DeleteWordBack")?
            } else {
                editor.erase_adjacent(method == "Backspace")?
            };
            Ok(Some(Value::I32(result)))
        });
    }
    // SelectCurrentWord was a pure bounds query before 6000.6.
    for method in ["ComputeWordBounds", "SelectCurrentWord"] {
        let shared = state.clone();
        register(
            vm,
            asm,
            SELECT,
            method,
            &[I, I4, ByRef(Box::new(I4)), ByRef(Box::new(I4))],
            Void,
            move |vm, a| {
                let id = a[0].as_native_int()?;
                let pos = a[1].as_i32()?;
                let (start, end) = if id == 0 {
                    (0, 0)
                } else {
                    let guard = lock(&shared, "TextCore")?;
                    guard
                        .entries
                        .get(&id)
                        .ok_or_else(|| host("invalid TextGenerationInfo"))?
                        .display
                        .word_bounds(pos)
                };
                crate::native::math::put(vm, &a[2], Value::I32(start))?;
                crate::native::math::put(vm, &a[3], Value::I32(end))?;
                Ok(None)
            },
        );
    }
    // Earlier releases pass the caller's endpoints by reference. Do not
    // leave those values in TextGenerationInfo after a one-shot query.
    for method in [
        "SelectToPreviousParagraph",
        "SelectToNextParagraph",
        "SelectToStartOfParagraph",
        "SelectToEndOfParagraph",
        "SelectCurrentParagraph",
    ] {
        let mut args = vec![I, ByRef(Box::new(I4))];
        if method == "SelectCurrentParagraph" {
            args.push(ByRef(Box::new(I4)));
        }
        let shared = state.clone();
        register(vm, asm, SELECT, method, &args, Void, move |vm, a| {
            let id = a[0].as_native_int()?;
            if id == 0 {
                return Ok(None);
            }
            let read = |vm: &mut Runtime, v: &Value| -> R<i32> {
                let Value::ByRef(r) = v else {
                    return Err(host("TextCore paragraph index requires a reference"));
                };
                vm.read_byref(r)?.as_i32()
            };
            let cursor = read(vm, &a[1])?;
            let anchor = if let Some(v) = a.get(2) {
                read(vm, v)?
            } else {
                cursor
            };
            let (cursor, anchor) = {
                let guard = lock(&shared, "TextCore")?;
                let editor = guard
                    .entries
                    .get(&id)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?;
                editor.display.paragraph(method, cursor, anchor)
            };
            crate::native::math::put(vm, &a[1], Value::I32(cursor))?;
            if let Some(out) = a.get(2) {
                crate::native::math::put(vm, out, Value::I32(anchor))?;
            }
            Ok(None)
        });
    }
    for method in [
        "GetStartOfNextWord",
        "GetEndOfPreviousWord",
        "MoveGraphicalLineStart",
        "MoveGraphicalLineEnd",
        "SelectGraphicalLineStart",
        "SelectGraphicalLineEnd",
        "ExpandSelectGraphicalLineStart",
        "ExpandSelectGraphicalLineEnd",
        "MoveLineStart",
        "MoveLineEnd",
        "MoveWordLeft",
        "MoveWordRight",
        "MoveToStartOfNextWord",
        "MoveToEndOfPreviousWord",
        "SelectToStartOfNextWord",
        "SelectToEndOfPreviousWord",
        "SelectWordLeft",
        "SelectWordRight",
        "SelectCurrentWord",
        "NextCodePointIndex",
        "PreviousCodePointIndex",
        "GetValidPointIndex",
        "MoveLeft",
        "MoveRight",
        "SelectLeft",
        "SelectRight",
        "SelectCurrentParagraph",
        "SelectToStartOfParagraph",
        "SelectToEndOfParagraph",
        "MoveParagraphForward",
        "MoveParagraphBackward",
        "SelectParagraphForward",
        "SelectParagraphBackward",
        "SelectToNextParagraph",
        "SelectToPreviousParagraph",
    ] {
        let index = matches!(
            method,
            "GetStartOfNextWord"
                | "GetEndOfPreviousWord"
                | "NextCodePointIndex"
                | "PreviousCodePointIndex"
                | "GetValidPointIndex"
        );
        let args: &[_] = if index { &[I, I4] } else { &[I] };
        let shared = state.clone();
        register(vm, asm, SELECT, method, args, I4, move |_, a| {
            let id = a[0].as_native_int()?;
            let raw = a.get(1).map(Value::as_i32).transpose()?.unwrap_or(0);
            if id == 0 {
                return Ok(Some(Value::I32(if method == "GetValidPointIndex" {
                    raw
                } else {
                    0
                })));
            }
            let mut guard = lock(&shared, "TextCore")?;
            let editor = guard
                .entries
                .get_mut(&id)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?;
            Ok(Some(Value::I32(editor.navigate(method, raw))))
        });
    }
}

#[cfg(test)]
fn shaped(text: &str, positions: &[u32], rtl: bool) -> Display {
    Display {
        text: text.encode_utf16().collect(),
        glyphs: positions
            .iter()
            .map(|&logical| Utf16Glyph {
                id: 1,
                logical,
                advance: [1., 0.],
                offset: [0.; 2],
            })
            .collect(),
        rtl,
        ..Display::default()
    }
}

#[test]
fn textcore_word_motion_and_erase() {
    let d = shaped("x.y 3.5", &[0, 1, 2, 3, 4, 5, 6], false);
    assert_eq!(d.word_step(0, true), 1);
    assert_eq!(d.word_step(1, true), 2);
    assert_eq!(d.word_step(2, true), 4);
    assert_eq!(d.word_step(4, true), 7);
    assert_eq!(d.word_bounds(5), (4, 7));
    assert_eq!(d.word_bounds(3), (-1, 4));
    let mut ed = Editor {
        display: shaped("ab  cd! e", &[0, 1, 2, 3, 4, 5, 6, 7, 8], false),
        text: "ab  cd! e".encode_utf16().collect(),
        cursor: 3,
        anchor: 3,
        ..Editor::default()
    };
    assert_eq!(ed.navigate("SelectCurrentWord", 0), 3);
    assert_eq!(ed.endpoints(), (4, 2));
    assert_eq!(ed.navigate("SelectLeft", 0), 3);
    assert_eq!(ed.endpoints(), (1, 4));
    assert_eq!(ed.erase_word(true).unwrap(), 10);
    assert_eq!(ed.endpoints(), (1, 1));
    assert_eq!(String::from_utf16(&ed.text).unwrap(), "acd! e");
    assert_eq!(Display::default().word_bounds(-1), (0, 0));
}

#[test]
fn textcore_edit_caret_clusters() {
    let d = shaped("日🚲A\u{301}ffi本", &[0, 1, 3, 5, 8], false);
    assert_eq!(d.stops().carets, [0, 1, 3, 5, 8, 9]);
    assert_eq!(d.valid(2), 3);
    assert_eq!(d.valid(4), 5);
    assert_eq!(d.valid(6), 6);
    let mut ed = Editor {
        display: d,
        text: vec![0; 3],
        cursor: 5,
        anchor: 5,
        alternate: Some(1),
        horizontal: true,
        ..Editor::default()
    };
    assert_eq!(ed.navigate("SelectRight", 0), 1);
    assert_eq!(ed.endpoints(), (8, 5));
    assert_eq!(ed.alternate, Some(1));
    assert_eq!(ed.navigate("MoveRight", 0), 2);
    assert_eq!(ed.endpoints(), (8, 8));
    assert!(!ed.horizontal && ed.alternate.is_none());
    ed.display = shaped("אבג", &[2, 1, 0], true);
    assert_eq!(ed.navigate("MoveRight", 0), 3);
    assert_eq!(ed.endpoints(), (2, 2));
    ed.display = shaped("", &[], false);
    assert_eq!(ed.navigate("SelectLeft", 0), 3);
    assert_eq!(ed.endpoints(), (0, 0));
}

#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires Linux x64 UnityPlayer.so 6000.7.0f1"]
fn original_textcore_caret_motion() -> Result<(), Box<dyn std::error::Error>> {
    use crysirror_guest_x64::{Files, Machine, Stat};
    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }
    // Call the player's own selection functions against authored paragraph
    // records. Seed the cached per-paragraph glyph map to avoid requiring
    // a player allocator, font files or a Unity process.
    let player = std::fs::read(std::env::var("UNITY_TEXT_LINUX")?)?;
    assert!(player.starts_with(b"\x7fELF") && player.len() >= 0x1a43000);
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x100000000;
    m.map(base + 0x1a14000, 0x30000)?;
    m.write(base + 0x1a14000, &player[0x1a13000..0x1a43000])?;
    m.executable(base + 0x1a14000, 0x30000)?;
    m.map(0, 4096)?;
    m.map(base + 0x1fad000, 0x2000)?;
    m.write(base + 0x1fad000, &player[0x1fac000..0x1fae000])?;
    m.executable(base + 0x1fad000, 0x2000)?;
    // The only overlapping copies in these short-string erasures
    // move bytes to the left. Guest SysV memcpy and forward memmove.
    m.map(base + 0x3064000, 4096)?;
    for off in [0x30641d0, 0x3064850] {
        m.write(
            base + off,
            &[0x48, 0x89, 0xf8, 0x48, 0x89, 0xd1, 0xf3, 0xa4, 0xc3],
        )?;
    }
    m.executable(base + 0x3064000, 4096)?;
    m.map(base + 0x3c5000, 4096)?;
    m.write(base + 0x3c5000, &player[0x3c5000..0x3c6000])?;
    // ICU general categories used by the whitespace and dot tests.
    m.map(base + 0x41b000, 0x20000)?;
    m.write(base + 0x41b000, &player[0x41b000..0x43b000])?;
    m.start()?;
    let p = m.alloc(0x4000)?;
    let methods = [
        ("MoveLineStart", 0x1a42720),
        ("MoveLineEnd", 0x1a427f0),
        ("MoveWordLeft", 0x1a42f10),
        ("MoveWordRight", 0x1a42e40),
        ("SelectWordLeft", 0x1a414f0),
        ("SelectWordRight", 0x1a413d0),
        ("MoveToStartOfNextWord", 0x1a42fd0),
        ("MoveToEndOfPreviousWord", 0x1a43110),
        ("SelectToStartOfNextWord", 0x1a412d0),
        ("SelectToEndOfPreviousWord", 0x1a41350),
        ("SelectCurrentWord", 0x1a41a10),
        ("MoveLeft", 0x1a42210),
        ("MoveRight", 0x1a422f0),
        ("SelectLeft", 0x1a40e10),
        ("SelectRight", 0x1a40ee0),
        ("SelectCurrentParagraph", 0x1a41c30),
        ("SelectToNextParagraph", 0x1a41dc0),
        ("SelectToPreviousParagraph", 0x1a42030),
        ("SelectToStartOfParagraph", 0x1a42160),
        ("SelectToEndOfParagraph", 0x1a41f30),
        ("MoveParagraphForward", 0x1a42b60),
        ("MoveParagraphBackward", 0x1a42cf0),
        ("SelectParagraphForward", 0x1a41750),
        ("SelectParagraphBackward", 0x1a418d0),
    ];
    let mut count = 0;
    let mut word_count = 0;
    let mut line_count = 0;
    for (text, clusters, map, flags, ranges, word_starts) in [
        (
            "日🚲A\u{301}ffi本",
            &[0, 1, 3, 5, 8][..],
            &[0, 1, 1, 2, 2, 3, 3, 3, 4, 5][..],
            &[1, 1, 0, 1, 0, 1, 1, 1, 1, 1][..],
            &[(0, 9, 0)][..],
            &[0, 1, 3, 8, 9][..],
        ),
        (
            "אבג",
            &[2, 1, 0],
            &[2, 1, 0, 1],
            &[1, 1, 1, 1],
            &[(0, 3, 0)],
            &[0, 3],
        ),
        (
            "a\r\nb\nc",
            &[0, 1, 3, 4, 5],
            &[0, 1, 1, 2, 3, 4, 5],
            &[1, 1, 0, 1, 1, 1, 1],
            &[(0, 3, 2), (3, 5, 1), (5, 6, 0)],
            &[0, 1, 3, 4, 5, 6],
        ),
        (
            "ab  cd! e",
            &[0, 1, 2, 3, 4, 5, 6, 7, 8],
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            &[1; 10],
            &[(0, 9, 0)],
            &[0, 2, 4, 6, 7, 8, 9],
        ),
        (
            "x.y 3.5",
            &[0, 1, 2, 3, 4, 5, 6],
            &[0, 1, 2, 3, 4, 5, 6, 7],
            &[1; 8],
            &[(0, 7, 0)],
            &[0, 3, 4, 7],
        ),
        (
            "月。a\t\u{3000}水",
            &[0, 1, 2, 3, 4, 5],
            &[0, 1, 2, 3, 4, 5, 6],
            &[1; 7],
            &[(0, 6, 0)],
            &[0, 1, 2, 3, 4, 5, 6],
        ),
    ] {
        let n = text.encode_utf16().count();
        m.write(p, &[0; 0x4000])?;
        m.w32(p + 0x72, 1)?;
        m.w64(p + 0x78, p + 0x500)?;
        m.w64(p + 0x88, ranges.len() as u64)?;
        m.w32(p + 0xa0, (n as u32) << 5)?;
        m.w64(p + 0xb0, p + 0x3000)?;
        m.write(
            p + 0x3000,
            &text
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        for (j, &(start, end, newline)) in ranges.iter().enumerate() {
            let line = p + 0x500 + j as u64 * 0x130;
            let table = p + 0x1000 + j as u64 * 0x500;
            let len = (end - start) as u64;
            m.w32(line + 8, (len as u32) << 5)?;
            m.w64(line + 0x18, p + 0x3000 + start as u64 * 2)?;
            m.w32(line + 0xe4, start as u32)?;
            m.w32(line + 0xec, len as u32)?;
            m.w64(line + 0x60, table + 0x200)?;
            m.w64(line + 0x70, 1)?;
            m.w32(table + 0x235, newline)?;
            m.w64(line + 0xc0, table + 0x300)?;
            m.w64(line + 0xd0, len + 1)?;
            m.w64(line + 0x108, table + 0x400)?;
            m.w64(line + 0x118, len + 1)?;
            for k in start..=end {
                m.w32(
                    table + 0x300 + (k - start) as u64 * 4,
                    flags[k] | (u32::from(word_starts.contains(&k)) << 1),
                )?;
                m.w32(table + 0x400 + (k - start) as u64 * 4, map[k])?;
            }
        }
        for rtl in [false, true] {
            m.w32(p + 0x234, u32::from(rtl))?;
            let mut ed = Editor {
                display: shaped(text, clusters, rtl),
                ..Editor::default()
            };
            for i in 0..=n as i32 {
                for (method, addr) in [
                    ("GetStartOfNextWord", 0x1a40240),
                    ("GetEndOfPreviousWord", 0x1a40270),
                    ("NextCodePointIndex", 0x1a3fec0),
                    ("PreviousCodePointIndex", 0x1a3fe90),
                    ("GetValidPointIndex", 0x1a40390),
                ] {
                    m.set(7, p);
                    m.set(6, i as u64);
                    let expected = m.call(base + addr, &[])? as i32;
                    assert_eq!(
                        ed.navigate(method, i),
                        expected,
                        "{method} i={i} {text:?} rtl={rtl}"
                    );
                    count += 1;
                }
                m.set(7, p);
                m.set(6, i as u64);
                m.set(2, p + 0x3500);
                m.set(1, p + 0x3504);
                m.call(base + 0x1a402a0, &[])?;
                let expected = (m.r32(p + 0x3500)? as i32, m.r32(p + 0x3504)? as i32);
                assert_eq!(
                    ed.display.word_bounds(i),
                    expected,
                    "ComputeWordBounds i={i} {text:?} rtl={rtl}"
                );
                count += 1;
                word_count += 3;
                if i == 1 {
                    for (method, entry) in [
                        ("DeleteWordBack", 0x1a36b70),
                        ("DeleteWordForward", 0x1a36dc0),
                        ("Backspace", 0x1a36890),
                        ("Delete", 0x1a36620),
                    ] {
                        if !method.contains("Word") && (rtl || !text.starts_with('日')) {
                            continue;
                        }
                        let end = n as i32;
                        for (cursor, anchor) in (0..=end).map(|j| (j, j)).chain([
                            (0, end),
                            (end, 0),
                            (1, end - 1),
                            (end - 1, 1),
                        ]) {
                            ed.text = text.encode_utf16().collect();
                            ed.cursor = cursor;
                            ed.anchor = anchor;
                            ed.alternate = Some(3);
                            ed.horizontal = true;
                            m.w32(p + 0x110, cursor as u32)?;
                            m.w32(p + 0x114, anchor as u32)?;
                            m.w32(p + 0x118, 3)?;
                            m.w32(p + 0x11c, 256)?;
                            m.w32(p + 0x12c, u32::MAX)?;
                            m.w32(p + 0x140, (n as u32) << 5 | 2)?;
                            m.write(
                                p + 0x142,
                                &text
                                    .encode_utf16()
                                    .flat_map(u16::to_le_bytes)
                                    .collect::<Vec<_>>(),
                            )?;
                            m.set(7, p);
                            let ret = m.call(base + entry, &[])? as i32;
                            let mask = if method.contains("Word") {
                                word_count += 1;
                                ed.erase_word(method == "DeleteWordBack")?
                            } else {
                                ed.erase_adjacent(method == "Backspace")?
                            };
                            let len = (m.r32(p + 0x140)? & 0x7fff) >> 5;
                            let units = (0..len)
                                .map(|j| m.r32(p + 0x142 + 2 * j as u64).map(|x| x as u16))
                                .collect::<Result<Vec<u16>, _>>()?;
                            assert_eq!(
                                (
                                    mask,
                                    ed.cursor,
                                    ed.anchor,
                                    ed.alternate.unwrap_or(-1),
                                    ed.horizontal,
                                    &ed.text
                                ),
                                (
                                    ret,
                                    m.r32(p + 0x110)? as i32,
                                    m.r32(p + 0x114)? as i32,
                                    m.r32(p + 0x118)? as i32,
                                    m.r32(p + 0x11c)? & 256 != 0,
                                    &units
                                ),
                                "{method} i={cursor} anchor={anchor} {text:?} rtl={rtl}"
                            );
                            count += 1;
                        }
                    }
                }
                for a in [0, i, n as i32] {
                    for (method, addr) in methods {
                        if method.starts_with("MoveLine") {
                            line_count += 2;
                        }
                        if method.contains("Word") {
                            word_count += 2;
                        }
                        for word in [false, true] {
                            ed.cursor = i;
                            ed.anchor = a;
                            ed.alternate = Some(3);
                            ed.horizontal = true;
                            ed.word_selection = word;
                            m.w32(p + 0x110, i as u32)?;
                            m.w32(p + 0x114, a as u32)?;
                            m.w32(p + 0x118, 3)?;
                            m.w32(p + 0x11c, 256 | ((word as u32) << 16))?;
                            m.set(7, p);
                            let expected = m.call(base + addr, &[])? as i32;
                            let mask = ed.navigate(method, 0);
                            assert_eq!(
                                (
                                    mask,
                                    ed.cursor,
                                    ed.anchor,
                                    ed.alternate.unwrap_or(-1),
                                    ed.horizontal,
                                    ed.word_selection
                                ),
                                (
                                    expected,
                                    m.r32(p + 0x110)? as i32,
                                    m.r32(p + 0x114)? as i32,
                                    m.r32(p + 0x118)? as i32,
                                    m.r32(p + 0x11c)? & 256 != 0,
                                    m.r32(p + 0x11c)? & 65536 != 0
                                ),
                                "{method} i={i} anchor={a} {text:?} rtl={rtl} word={word}"
                            );
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{count} native caret comparisons including {word_count} word comparisons and {line_count} logical line comparisons"
    );
    Ok(())
}
