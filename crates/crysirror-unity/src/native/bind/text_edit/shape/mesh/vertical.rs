// SPDX-License-Identifier: MPL-2.0
//! Selection over generated lines. The cursor is a UTF-16 offset, not a glyph
//! index. Use the alignment and justification from the actual mesh.
use super::*;
use crate::native::bind::mesh::ArrayCapsule;

impl Generated {
    pub(super) fn highlights(&self, a: i32, b: i32) -> Vec<i32> {
        let (lo, hi) = (a.min(b), a.max(b));
        let mut words = Vec::new();
        if lo == hi {
            return words;
        }
        for line in &self.lines {
            let mut span: Option<(f32, f32)> = None;
            for stop in &line.stops {
                if stop.cluster.start < hi && stop.cluster.end > lo {
                    let pair = span.get_or_insert((stop.left, stop.right));
                    pair.1 = stop.right;
                }
            }
            if let Some((left, right)) = span {
                words.extend(
                    [left, line.baseline - line.ascent, right - left, line.height]
                        .map(|f| f.to_bits() as i32),
                );
            }
        }
        words
    }
    fn vertical_position(&self, pos: i32, down: bool, page: f32, rtl: bool, n: i32) -> i32 {
        let from = self
            .lines
            .partition_point(|l| l.start <= pos)
            .saturating_sub(1);
        let delta = if down { 1 } else { -1 };
        let Some(mut row) = from
            .checked_add_signed(delta)
            .filter(|&i| i < self.lines.len())
        else {
            return if down { n } else { 0 };
        };
        while let Some(next) = row
            .checked_add_signed(delta)
            .filter(|&i| i < self.lines.len())
        {
            if (self.lines[next].baseline - self.lines[from].baseline).abs() > page {
                break;
            }
            row = next;
        }
        let l = &self.lines[row];
        let x = self.position(pos, rtl).x;
        let mut best = l.start;
        let mut distance = f32::INFINITY;
        for g in &l.stops {
            let d = (x - if rtl { g.right } else { g.left }).abs();
            if d < distance {
                best = g.logical;
                distance = d;
            }
        }
        if row + 1 == self.lines.len() && (x - self.position(n, rtl).x).abs() < distance {
            n
        } else {
            best
        }
    }
}

impl Editor {
    pub(super) fn vertical(&mut self, method: &str, idx: i32, page: f32) -> i32 {
        let before = self.endpoints();
        let n = self.display.text.len() as i32;
        let down = method.contains("Down");
        let query = method.starts_with("Line");
        let extend = method.starts_with("Select");
        let paging = method.contains("Page");
        let c = self.cursor.clamp(0, n);
        let a = self.anchor.clamp(0, n);
        // 6000.7 Linux 1a423d0 / 1a425a0: page motion starts from the
        // leading edge in the direction of motion, line motion the other.
        let pos = if query {
            idx.clamp(0, n)
        } else if extend {
            c
        } else if down == paging {
            a.max(c)
        } else {
            a.min(c)
        };
        let dest = self.display.generated.as_ref().map_or(0, |g| {
            g.vertical_position(pos, down, page, self.display.rtl, n)
        });
        if query {
            return dest;
        }
        self.cursor = dest;
        if extend {
            self.anchor = a;
            return i32::from(before.0 != dest);
        }
        self.anchor = dest;
        if !paging && dest == if down { n } else { 0 } {
            self.clear_position();
        }
        self.changes(before)
    }
    pub(super) fn begin_drag(&mut self, on: bool) {
        let n = self.display.text.len() as i32;
        self.cursor = self.cursor.clamp(0, n);
        self.anchor = self.anchor.clamp(0, n);
        self.drag = on.then_some((self.cursor.min(self.anchor), self.cursor.max(self.anchor)));
    }
}

pub(in super::super) fn install_selection(
    vm: &mut Runtime,
    asm: usize,
    state: &Arc<Mutex<Infos>>,
    arrays: Option<&ArrayCapsule>,
) {
    use TypeSig::{Bool, I, I4, R4, Void};
    for name in [
        "LineUpCharacterPosition",
        "LineDownCharacterPosition",
        "MoveUp",
        "MoveDown",
        "SelectUp",
        "SelectDown",
        "MovePageUp",
        "MovePageDown",
        "SelectPageUp",
        "SelectPageDown",
        "MouseDragSelectsWholeWords",
    ] {
        let s = state.clone();
        let drag = name == "MouseDragSelectsWholeWords";
        let args = if drag {
            &[I, Bool][..]
        } else if name.starts_with("Line") {
            &[I, I4][..]
        } else if name.contains("Page") {
            &[I, R4][..]
        } else {
            &[I][..]
        };
        register(
            vm,
            asm,
            SELECT,
            name,
            args,
            if drag { Void } else { I4 },
            move |_, a| {
                let mut infos = lock(&s, "TextCore")?;
                let ed = infos
                    .entries
                    .get_mut(&a[0].as_native_int()?)
                    .ok_or_else(|| host("invalid TextGenerationInfo"))?;
                if drag {
                    ed.begin_drag(a[1].as_i32()? != 0);
                    return Ok(None);
                }
                let idx = if name.starts_with("Line") {
                    a[1].as_i32()?
                } else {
                    0
                };
                let page = if name.contains("Page") {
                    a[1].as_f32()?
                } else {
                    0.
                };
                Ok(Some(Value::I32(ed.vertical(name, idx, page))))
            },
        );
    }
    let Some(arrays) = arrays.cloned() else {
        return;
    };
    let args = [
        "System.IntPtr",
        "System.Int32",
        "System.Int32",
        "UnityEngine.Bindings.BlittableArrayWrapper&",
    ];
    let name = "GetHighlightRectangles_Injected";
    if signature(vm, asm, SELECT, name, &args).is_none() {
        return;
    }
    let s = state.clone();
    vm.bind(MethodKey::new(SELECT, name, &args, true), move |vm, a| {
        let words = {
            let infos = lock(&s, "TextCore")?;
            let ed = infos
                .entries
                .get(&a[0].as_native_int()?)
                .ok_or_else(|| host("invalid TextGenerationInfo"))?;
            let (l, r) = (a[1].as_i32()?, a[2].as_i32()?);
            ed.display
                .generated
                .as_ref()
                .map_or_else(Vec::new, |g| g.highlights(l, r))
        };
        arrays.write_words(vm, &a[3], 4, &words)?;
        Ok(None)
    });
}
