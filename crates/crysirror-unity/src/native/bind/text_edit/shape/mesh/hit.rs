// SPDX-License-Identifier: MPL-2.0
//! TextSelectionService resolves a point against advances, including space,
//! rather than the padded atlas quads. A tie stays on the preceding stop.
use super::*;
use glam::Vec2;

#[derive(Debug, PartialEq)]
pub(super) struct Stop {
    // Trailing spaces occupy selection ink even when caret hits are clamped.
    pub cluster: std::ops::Range<i32>,
    pub left: f32,
    pub right: f32,
    pub logical: i32,
    pub next: i32,
}

impl Generated {
    fn line_at(&self, idx: i32) -> Option<&Line> {
        let i = self
            .lines
            .partition_point(|l| l.start <= idx)
            .saturating_sub(1);
        self.lines.get(i)
    }
    pub(super) fn position(&self, idx: i32, rtl: bool) -> Vec2 {
        let Some(line) = self.line_at(idx) else {
            return Vec2::ZERO;
        };
        let at = idx.max(0);
        let x = match line
            .stops
            .iter()
            .find(|g| g.logical == at || (g.logical < at && at < g.next))
        {
            Some(g) => {
                if rtl {
                    g.right
                } else {
                    g.left
                }
            }
            None if rtl => line.origin,
            None => line.stops.last().map_or(line.origin, |g| g.right),
        };
        Vec2::new(x, line.baseline + line.height - line.ascent)
    }

    pub(super) fn hit(&self, point: Vec2, rtl: bool) -> i32 {
        let Some(line) = self
            .lines
            .iter()
            .find(|l| point.y <= l.baseline + l.height - l.ascent)
            .or_else(|| self.lines.last())
        else {
            return 0;
        };
        for g in &line.stops {
            if point.x <= (g.left + g.right) * 0.5 {
                return if rtl { g.next } else { g.logical };
            }
        }
        line.stops
            .last()
            .map_or(line.start, |g| if rtl { g.logical } else { g.next })
    }
}

impl Editor {
    pub(super) fn point_action(&mut self, method: &str, index: i32, shift: bool) -> Option<i32> {
        let before = self.endpoints();
        match method {
            "GetCursorLogicalIndexFromPosition_Injected" => Some(index),
            "SelectToPosition_Injected" => Some(self.drag_to(index)),
            "MoveCursorToPosition_Injected" => {
                if !shift {
                    self.cursor = index;
                }
                self.anchor = index;
                Some(self.changes(before))
            }
            "MoveAltCursorToPosition_Injected" => {
                self.alternate = Some(index);
                None
            }
            "IsOverSelection_Injected" => Some(i32::from(
                index > self.cursor.min(self.anchor) && index < self.cursor.max(self.anchor),
            )),
            _ => unreachable!(),
        }
    }
}

pub(super) fn install(vm: &mut Runtime, asm: usize, e: &Shared, state: &Arc<Mutex<Infos>>) {
    use TypeSig::{Bool, I, I4, R4, Void};
    const P: &str = "System.IntPtr";
    const V: &str = "UnityEngine.Vector2&";
    let s = state.clone();
    register(
        vm,
        asm,
        SELECT,
        "GetCharacterHeightFromIndex",
        &[I, I4],
        R4,
        move |_, a| {
            let infos = lock(&s, "TextCore")?;
            let d = &infos
                .entries
                .get(&a[0].as_native_int()?)
                .ok_or_else(|| host("expired TextGenerationInfo"))?
                .display;
            let idx = a[1].as_i32()?;
            let height = d
                .generated
                .as_ref()
                .and_then(|data| data.line_at(idx))
                .map_or(0., |l| l.height);
            Ok(Some(Value::F32(height)))
        },
    );
    for (name, args, ret) in [
        (
            "GetCursorPositionFromLogicalIndex_Injected",
            &[P, "System.Int32", V][..],
            Void,
        ),
        (
            "GetCursorPositionFromCursorIndex_Injected",
            &[P, V][..],
            Void,
        ),
        (
            "GetCursorLogicalIndexFromPosition_Injected",
            &[P, V][..],
            I4,
        ),
        (
            "MoveCursorToPosition_Injected",
            &[P, V, "System.Boolean"][..],
            I4,
        ),
        ("MoveAltCursorToPosition_Injected", &[P, V][..], Void),
        ("SelectToPosition_Injected", &[P, V][..], I4),
        ("IsOverSelection_Injected", &[P, V][..], Bool),
    ] {
        if signature_with_return(vm, asm, SELECT, name, args, &ret).is_none() {
            continue;
        }
        let s = state.clone();
        let e = e.clone();
        vm.bind(MethodKey::new(SELECT, name, args, true), move |vm, a| {
            let mut infos = lock(&s, "TextCore")?;
            let ed = infos
                .entries
                .get_mut(&a[0].as_native_int()?)
                .ok_or_else(|| host("expired TextGenerationInfo"))?;
            let d = &ed.display;
            let empty = Generated::default();
            let data = d.generated.as_ref().unwrap_or(&empty);
            if name.starts_with("GetCursorPositionFrom") {
                let idx = if a.len() == 3 {
                    a[1].as_i32()?
                } else {
                    ed.cursor
                };
                let point = data.position(idx.clamp(0, d.text.len() as i32), d.rtl);
                e.layouts.put_vec2(vm, a.last().unwrap(), point)?;
                return Ok(None);
            }
            let point = e.layouts.vec2(vm, &a[1])?;
            let index = data.hit(point, d.rtl);
            let shift = a.len() == 3 && a[2].as_i32()? != 0;
            Ok(ed.point_action(name, index, shift).map(Value::I32))
        });
    }
}
