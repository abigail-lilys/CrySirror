// SPDX-License-Identifier: MPL-2.0
//! WIN32Dialog's template accepts a class name, not an implementation of a
//! window procedure. Preserve the portable button/owner-draw message contract.
use super::*;
use crysirror_scene::ui::WidgetInteraction;

#[derive(Default)]
pub(super) struct Custom {
    pub class: String,
    pub focused: bool,
    pub pressed: bool,
    pub hot: bool,
    pub pushed: bool,
    pub toggle: bool,
    pub clicks: u16,
    pub radio: bool,
    pub three_state: bool,
}
impl Custom {
    pub fn new(class: &str, style: i64) -> Result<Self> {
        if class.trim().is_empty() || class.chars().all(|c| c.is_ascii_digit()) {
            return Err(TjsError::runtime(format!(
                "unsupported dialog ordinal {class}"
            )));
        }
        Ok(Self {
            class: class.into(),
            toggle: matches!(style & 15, 2..=6 | 9),
            radio: matches!(style & 15, 4 | 9),
            three_state: matches!(style & 15, 5 | 6),
            ..Default::default()
        })
    }
    pub fn enqueue(&mut self) -> Result<()> {
        self.clicks = self
            .clicks
            .checked_add(1)
            .ok_or_else(|| TjsError::runtime("too many pending control commands"))?;
        Ok(())
    }
    pub fn next_check(&self, current: i64) -> i64 {
        if self.radio {
            1
        } else if self.three_state {
            (current + 1) % 3
        } else {
            i64::from(current == 0)
        }
    }
    pub fn draw_state(&self) -> i64 {
        i64::from(self.pressed || self.pushed)
            | (i64::from(self.focused) << 4)
            | (i64::from(self.hot) << 6)
    }
    pub fn observe(&mut self, s: WidgetInteraction) -> bool {
        let old = self.draw_state();
        self.pressed = s.pressed;
        self.focused = s.focused;
        self.hot = s.hovered;
        old != self.draw_state()
    }
}

// BM_CLICK is delivered on the same owner queue as a pointer activation.
// Running a script callback inline here would re-enter a suspended open().
pub(super) fn message(rt: &mut Rt, h: ObjectHandle, id: i64, msg: i64, w: i64) -> Result<Variant> {
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let custom = c.custom.as_mut().ok_or_else(TjsError::invalid_param)?;
    let widget = c.widget;
    let result = 0;
    let op = match msg {
        7 if c.enabled => Some(json!({"op":"focus","id":widget})),
        7 => None,
        10 => {
            c.enabled = w != 0;
            if !c.enabled {
                custom.clicks = 0;
                custom.pushed = false;
            }
            Some(json!({"op":"set_enabled","id":widget,"enabled":c.enabled}))
        }
        15 => None,
        0x87 => {
            return Ok(Variant::Integer(
                if c.longs.get(&-16).copied().unwrap_or_default() & 15 == 1 {
                    0x2010
                } else {
                    0x2020
                },
            ));
        }
        0xf2 => {
            return Ok(Variant::Integer(
                c.checked
                    | (i64::from(custom.pressed || custom.pushed) << 2)
                    | (i64::from(custom.focused) << 3),
            ));
        }
        0xf3 => {
            custom.pushed = w != 0;
            None
        }
        0xf5 => {
            if c.enabled {
                custom.enqueue()?;
            }
            None
        }
        0x100 if w == 32 || w == 13 => {
            custom.pushed = c.enabled;
            None
        }
        0x101 if w == 32 || w == 13 => {
            if custom.pushed && c.enabled {
                custom.enqueue()?;
            }
            custom.pushed = false;
            None
        }
        _ => {
            return Err(TjsError::runtime(format!(
                "{} has no portable handler for message {msg:#x}",
                custom.class
            )));
        }
    };
    c.dirty = true;
    if let Some(op) = op {
        controls::publish(rt, h, op);
    }
    Ok(Variant::Integer(result))
}
