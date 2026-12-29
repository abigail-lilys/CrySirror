// SPDX-License-Identifier: MPL-2.0
//! Modeless KiriKiri windows share the host's scene and input receipt.
//! Positions are client origins in canvas pixels. Modal coordinates have
//! already been converted by modal_window before delivery.
use crate::{
    host::{KrkrHost, WindowState},
    natives::Rt,
    plugin_ports::window_ex::dispatch_message,
};
use crysirror_core::service::{InputFrame, buttons};
use crysirror_tjs2::runtime::ObjectHandle as H;

// The native placement belongs to the window, independent of TJS visibility.
// Keep the normal bounds through maximize -> minimize -> restore.
#[derive(Clone, Debug, Default)]
pub(crate) struct Placement {
    pub mode: i64,
    pub icon: Option<String>,
    pub normal: Option<([i64; 2], [i64; 2])>,
    pub maximize_box: bool,
    pub minimize_box: bool,
    pub bar: [i64; 2],
}
impl WindowState {
    pub(crate) fn presented(&self) -> bool {
        self.visible && self.placement.mode != 1
    }
    pub(crate) fn title_bounds(&self) -> ([i64; 2], i64) {
        if self.placement.mode == 1 {
            (self.placement.bar, 160)
        } else {
            (self.origin, self.inner[0])
        }
    }

    pub(crate) fn hit_code(&self, x: i64, y: i64) -> i64 {
        if !self.visible {
            return 0;
        }
        let ([ox, oy], w) = self.title_bounds();
        let h = self.inner[1];
        let x = x.saturating_sub(ox);
        let y = y.saturating_sub(oy);
        if self.placement.mode == 1 {
            return if (-24..0).contains(&y) && (0..w).contains(&x) {
                if x >= w - 22 { 20 } else { 9 }
            } else {
                0
            };
        }
        if (0..w).contains(&x) && (0..h).contains(&y) {
            return 1;
        }
        if !self.decorated || self.output || !(-4..w + 4).contains(&x) || !(-28..h + 4).contains(&y)
        {
            return 0;
        }
        if (-24..0).contains(&y) && (0..w).contains(&x) {
            if x >= w - 22 {
                return 20;
            }
            let mut edge = w - 22;
            for (enabled, code) in [
                (self.placement.maximize_box, 9),
                (self.placement.minimize_box, 8),
            ] {
                if enabled && edge >= 22 {
                    edge -= 22;
                    if x >= edge {
                        return code;
                    }
                }
            }
            return 2;
        }
        if !self.resizable || self.placement.mode == 2 {
            return 18;
        }
        match (x < 0, x >= w, y < 0, y >= h) {
            (true, _, true, _) => 13,
            (_, true, true, _) => 14,
            (true, _, _, true) => 16,
            (_, true, _, true) => 17,
            (true, ..) => 10,
            (_, true, ..) => 11,
            (_, _, true, _) => 12,
            _ => 15,
        }
    }
}

#[derive(Default)]
pub(crate) struct Stack {
    pub application_icon: Option<String>,
    pub order: Vec<usize>,
    pub drag: Option<(usize, i64, [i64; 2], [i64; 2], [i64; 2])>,
    pub nc_hover: Option<usize>,
    pub pointer: [i64; 2],
}

impl KrkrHost {
    pub(crate) fn arrange(&mut self, id: usize, front: bool) {
        if !self.windows.contains_key(&id) {
            return;
        }
        self.stack.order.retain(|&v| v != id);
        if front {
            self.stack.order.push(id)
        } else {
            self.stack.order.insert(0, id)
        }
        self.menus_revision += 1;
    }
    pub(crate) fn place(&mut self, id: usize, origin: [i64; 2], size: [i64; 2]) {
        let Some(w) = self.windows.get_mut(&id) else {
            return;
        };
        if !w.output {
            w.origin = origin.map(|v| v.clamp(-65535, 65535));
        }
        w.inner = size;
        for root in w
            .primary
            .into_iter()
            .chain(w.views.iter().map(|v| v.layer))
            .chain(w.overlay.map(|o| o.0))
        {
            if let Some(layer) = self.layers.get_mut(&root) {
                layer.dirty = true;
            }
        }
        self.menus_revision += 1;
    }
    pub(crate) fn begin_drag(&mut self, id: usize, hit: i64) {
        if let Some(w) = self.windows.get(&id) {
            self.stack.drag = Some((id, hit, self.stack.pointer, w.origin, w.inner));
        }
    }
    fn drag_to(&mut self, x: i64, y: i64) {
        let Some((id, hit, [x0, y0], mut pos, mut size)) = self.stack.drag else {
            return;
        };
        for (axis, delta) in [x - x0, y - y0].into_iter().enumerate() {
            let first = if axis == 0 {
                matches!(hit, 10 | 13 | 16)
            } else {
                matches!(hit, 12..=14)
            };
            let last = if axis == 0 {
                matches!(hit, 11 | 14 | 17)
            } else {
                matches!(hit, 15..=17)
            };
            if hit == 2 {
                pos[axis] += delta;
            } else if first {
                let n = (size[axis] - delta).clamp(1, 16384);
                pos[axis] += size[axis] - n;
                size[axis] = n;
            } else if last {
                size[axis] = (size[axis] + delta).clamp(1, 16384);
            }
        }
        self.place(id, pos, size);
    }
}
/// Send the same WM_SYSCOMMAND / WM_SIZE sequence to hooks and
/// extended events, without transferring ownership of the host OS window.
pub(crate) fn system_command(rt: &mut Rt, h: H, command: i64, key: i64) -> anyhow::Result<()> {
    if dispatch_message(rt, h, 0x112, command, key)? {
        return Ok(());
    }
    let mode = match command {
        0xf020 => 1,
        0xf030 => 2,
        0xf120 => 0,
        _ => return Ok(()),
    };
    let Some(w) = rt.host().windows.get(&h.0) else {
        return Ok(());
    };
    if mode == w.placement.mode {
        return Ok(());
    }
    if w.placement.mode == 1 && dispatch_message(rt, h, 0x13, 0, 0)? {
        return Ok(());
    }
    let host = rt.host_mut();
    let [width, height] = host.canvas.map(i64::from);
    let mut slot = 0i64;
    while host
        .windows
        .values()
        .any(|w| w.placement.mode == 1 && w.placement.bar == bar(slot, width, height))
    {
        slot += 1
    }
    let Some(w) = host.windows.get_mut(&h.0) else {
        return Ok(());
    };
    let (origin, size) = *w.placement.normal.get_or_insert((w.origin, w.inner));
    w.placement.mode = mode;
    let (origin, size) = match mode {
        1 => {
            w.placement.bar = bar(slot, width, height);
            (origin, size)
        }
        2 => {
            let title = if w.decorated && !w.output { 24 } else { 0 };
            ([0, title], [width, (height - title).max(1)])
        }
        _ => {
            w.placement.normal = None;
            (origin, size)
        }
    };
    host.place(h.0, origin, size);
    host.arrange(h.0, true);
    let param = if mode == 1 {
        0
    } else {
        size[0] | (size[1] << 16)
    };
    dispatch_message(rt, h, 5, mode, param)?;
    Ok(())
}
fn bar(slot: i64, width: i64, height: i64) -> [i64; 2] {
    let columns = (width / 160).max(1);
    [160 * (slot % columns), height - 24 * (slot / columns)]
}

pub(crate) fn route(
    rt: &mut Rt,
    frame: &mut InputFrame,
    previous: u64,
    moved: bool,
) -> anyhow::Result<Option<H>> {
    if let Some(m) = rt.host().modal_windows.last() {
        return Ok(Some(H(m.window)));
    }
    let (x, y) = (i64::from(frame.pointer_x), i64::from(frame.pointer_y));
    let screen = (x & 65535) | ((y & 65535) << 16);
    let left = buttons::MOUSE_LEFT;
    let mask = left | buttons::MOUSE_RIGHT;
    let pressed = (frame.buttons_pressed | frame.buttons_down & !previous) & mask;
    let released = (previous | frame.buttons_pressed) & !frame.buttons_down & mask;
    let host = rt.host_mut();
    host.stack.pointer = [x, y];
    let old = host
        .stack
        .order
        .iter()
        .rev()
        .copied()
        .find(|id| host.windows.get(id).is_some_and(|w| w.presented()));
    let target = host
        .mouse
        .capture
        .and_then(|id| host.layers.get(&id))
        .map(|l| l.window);
    if host.stack.drag.is_some()
        && (frame.buttons_down | previous | frame.buttons_pressed) & left == 0
    {
        host.stack.drag = None;
    }
    let drag = host.stack.drag;
    let target = drag
        .map(|d| d.0)
        .or(target)
        .or_else(|| {
            (moved || pressed | released != 0)
                .then(|| {
                    host.stack
                        .order
                        .iter()
                        .rev()
                        .copied()
                        .find(|id| host.windows.get(id).is_some_and(|w| w.hit_code(x, y) != 0))
                })
                .flatten()
        })
        .or(old);
    let Some(id) = target else {
        return Ok(None);
    };
    if !host.windows.contains_key(&id) {
        return Ok(None);
    };

    if pressed != 0 && old != Some(id) {
        host.arrange(id, true);
        if let Some(prev) = old {
            dispatch_message(rt, H(prev), 0x86, 0, 0)?;
            dispatch_message(rt, H(prev), 6, 0, 0)?;
        }
        dispatch_message(rt, H(id), 0x86, 1, 0)?;
        dispatch_message(rt, H(id), 6, 2, 0)?;
    }
    if !rt.object_valid(H(id)) {
        return Ok(None);
    }
    let code = crate::plugin_ports::window_ex::hit_code(rt, H(id), x, y);
    let mut hit = drag.map_or(code, |d| d.1);
    if (moved || pressed | released != 0) && drag.is_none() {
        let hook = crate::plugin_ports::window_ex::message_result(rt, H(id), 0x84, 0, screen)?;
        if hook != 0 {
            hit = hook;
        }
    }
    if moved {
        dispatch_message(
            rt,
            H(id),
            0x20,
            0,
            (hit & 65535) | ((if hit == 1 { 0x200 } else { 0xa0 }) << 16),
        )?;
    }
    let nc = hit != 1 && hit != 0 && rt.host().mouse.capture.is_none();
    if let Some(last) = rt.host().stack.nc_hover
        && (!nc || id != last)
    {
        rt.host_mut().stack.nc_hover = None;
        dispatch_message(rt, H(last), 0x2a2, 0, 0)?;
    }
    if nc {
        rt.host_mut().stack.nc_hover = Some(id);
        if moved
            && !dispatch_message(rt, H(id), 0xa0, hit, screen)?
            && drag.is_some()
            && matches!(hit, 2 | 10..=17)
        {
            rt.host_mut().drag_to(x, y);
            crate::plugin_ports::window_ex::adjust_rect(rt, H(id), hit)?;
            if let Some(w) = rt.host().windows.get(&id) {
                let [a, b] = if hit == 2 { w.origin } else { w.inner };
                dispatch_message(
                    rt,
                    H(id),
                    if hit == 2 { 3 } else { 5 },
                    0,
                    (a & 65535) | ((b & 65535) << 16),
                )?;
            }
        }
        for (bit, msg) in [(left, 0xa1), (buttons::MOUSE_RIGHT, 0xa4)] {
            if pressed & bit != 0
                && !dispatch_message(rt, H(id), msg, hit, screen)?
                && bit == left
                && matches!(hit, 2 | 8 | 9 | 10..=17 | 20)
                && (hit != 2
                    || !crate::plugin_ports::window_ex::state_flag(rt, Some(H(id)), "disableMove"))
            {
                if matches!(hit, 2 | 10..=17) {
                    dispatch_message(rt, H(id), 0x231, 0, 0)?;
                }
                rt.host_mut().begin_drag(id, hit);
            }
            if released & bit != 0 {
                let handled = dispatch_message(rt, H(id), msg + 1, hit, screen)?;
                if !handled && bit == buttons::MOUSE_RIGHT && hit == 2 {
                    crate::plugin_ports::window_ex::caption_menu(rt, H(id), x, y)?;
                }
                if bit == left {
                    let ended = rt.host_mut().stack.drag.take();
                    if ended.is_some_and(|d| matches!(d.1, 2 | 10..=17)) {
                        dispatch_message(rt, H(id), 0x232, 0, 0)?;
                    }
                    if !handled
                        && matches!(code, 8 | 9)
                        && ended.is_some_and(|d| d.1 == code)
                        && let Some(w) = rt.host().windows.get(&id)
                    {
                        let command = if code == 8 {
                            0xf020
                        } else if w.placement.mode == 0 {
                            0xf030
                        } else {
                            0xf120
                        };
                        system_command(rt, H(id), command, 0)?;
                    }
                    let clicked = ended.is_some_and(|d| d.1 == 20);
                    if clicked
                        && code == 20
                        && !handled
                        && !dispatch_message(rt, H(id), 0x10, 0, 0)?
                        && rt.object_valid(H(id))
                    {
                        rt.call_object_method_during_suspend(H(id), "close", vec![])?;
                    }
                }
            }
        }
        return Ok(None);
    }
    let Some(w) = rt.host().windows.get(&id) else {
        return Ok(None);
    };
    frame.pointer_x = frame.pointer_x.saturating_sub(w.origin[0] as i32);
    frame.pointer_y = frame.pointer_y.saturating_sub(w.origin[1] as i32);
    Ok(Some(H(id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modeless_hit_drag_and_resize_use_client_coordinates() {
        let mut host = KrkrHost::new([640, 480], "ui".into());
        host.windows.insert(
            5,
            WindowState {
                origin: [30, 40],
                inner: [100, 80],
                visible: true,
                decorated: true,
                resizable: true,
                ..Default::default()
            },
        );
        host.arrange(5, true);
        let w = &host.windows[&5];
        assert_eq!(w.hit_code(31, 41), 1);
        assert_eq!(w.hit_code(50, 32), 2);
        assert_eq!(w.hit_code(123, 32), 20);
        assert_eq!(w.hit_code(130, 120), 17);
        assert_eq!(w.hit_code(180, 150), 0);
        host.stack.pointer = [50, 32];
        host.begin_drag(5, 2);
        host.drag_to(68, 45);
        assert_eq!(host.windows[&5].origin, [48, 53]);
        host.stack.pointer = [148, 133];
        host.begin_drag(5, 17);
        host.drag_to(170, 150);
        assert_eq!(host.windows[&5].inner, [122, 97]);
    }
}
