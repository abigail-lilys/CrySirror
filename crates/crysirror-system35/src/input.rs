//! Keys, pointer and the waits built on them.

use crate::engine::{Engine, Quirk, R};
use crate::io::vk;

pub(crate) const UP: i32 = 1;
pub(crate) const DOWN: i32 = 2;
pub(crate) const LEFT: i32 = 4;
pub(crate) const RIGHT: i32 = 8;
pub(crate) const RETURN: i32 = 16;
pub(crate) const SPACE: i32 = 32;
pub(crate) const ESCAPE: i32 = 64;
pub(crate) const TAB: i32 = 128;

pub(crate) const CANCELABLE: u8 = 1;
pub(crate) const SKIPPABLE: u8 = 2;
pub(crate) const CTRL_CANCELABLE: u8 = 4;

pub(crate) const FOREVER: i32 = i32::MAX;

pub(crate) struct Input {
    /// Keys that end the "press any key" wait.
    accept: i32,
    /// Keys whose release that wait also waits for.
    release: i32,
    pub wait_flags: u8,
    pub repeats: i32,
    pub last_key: i32,
    pub cursor: i32,
    pub cursor_ms: i32,
    pub map_count: u32,
    pub warp: bool,
    pub cursors: std::collections::HashMap<i32, std::rc::Rc<crate::io::CursorImage>>,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            accept: -1,
            release: RETURN,
            wait_flags: CANCELABLE,
            repeats: 0,
            last_key: 0,
            cursor: 1,
            cursor_ms: 50,
            map_count: 0,
            warp: true,
            cursors: Default::default(),
        }
    }
}

impl Input {
    pub fn set_mode(&mut self, key: i32, mode: i32) {
        let bit = 1i32.checked_shl(key as u32).unwrap_or(0);
        if mode == 2 {
            self.accept |= bit;
        } else {
            self.accept ^= bit;
            if mode == 0 {
                self.release &= !bit;
            } else {
                self.release |= bit;
            }
        }
    }
}

impl Engine {
    fn look(&mut self) {
        let hit = std::mem::take(&mut self.io.borrow_mut().input_changed);
        self.pace.checked(self.sc.page, self.sc.index, hit);
        if self.quirk == Quirk::Rance4V2 {
            let io = self.io.borrow();
            let k = &io.keys.0;
            if k[vk::MOUSE_LEFT]
                || k[vk::MOUSE_RIGHT]
                || [
                    vk::UP,
                    vk::DOWN,
                    vk::LEFT,
                    vk::RIGHT,
                    vk::PAD_8,
                    vk::PAD_2,
                    vk::PAD_4,
                    vk::PAD_6,
                ]
                .iter()
                .any(|&i| k[i])
            {
                drop(io);
                self.pace.wanted = false;
            }
        }
    }
    pub(crate) fn clock_checked(&mut self) {
        self.pace.checked(self.sc.page, self.sc.index, false);
    }
    pub(crate) fn is_down(&self, code: usize) -> bool {
        self.io.borrow().keys.0.get(code).copied().unwrap_or(false)
    }
    pub(crate) fn keyboard(&mut self) -> i32 {
        self.look();
        let io = self.io.borrow();
        let k = |a: usize, b: usize, bit: i32| if io.keys.0[a] || io.keys.0[b] { bit } else { 0 };
        k(vk::UP, vk::PAD_8, UP)
            | k(vk::DOWN, vk::PAD_2, DOWN)
            | k(vk::LEFT, vk::PAD_4, LEFT)
            | k(vk::RIGHT, vk::PAD_6, RIGHT)
            | k(vk::RETURN, vk::RETURN, RETURN)
            | k(vk::SPACE, vk::SPACE, SPACE)
            | k(vk::ESCAPE, vk::ESCAPE, ESCAPE)
            | k(vk::TAB, vk::TAB, TAB)
    }
    pub(crate) fn mouse(&mut self) -> i32 {
        self.look();
        let io = self.io.borrow();
        i32::from(io.keys.0[vk::MOUSE_LEFT]) * RETURN
            | i32::from(io.keys.0[vk::MOUSE_RIGHT]) * SPACE
    }
    pub(crate) fn joystick(&mut self) -> i32 {
        self.look();
        self.io.borrow().joystick.into()
    }
    /// Every device at once, in the engine's own key bits.
    pub(crate) fn held_keys(&mut self) -> i32 {
        self.mouse() | self.keyboard() | self.joystick()
    }
    /// Pointer position on the view.
    pub(crate) fn pointer(&self) -> (i32, i32) {
        self.io.borrow().pointer
    }
    /// Pointer position on the surface.
    pub(crate) fn pointer_on_surface(&self) -> (i32, i32) {
        let (x, y) = self.pointer();
        (x + self.gfx.view.x, y + self.gfx.view.y)
    }

    /// Wait up to `ms`, or until an allowed key. Gives the keys held at the end.
    pub(crate) async fn key_wait(&mut self, ms: i32, flags: u8) -> R<i32> {
        if flags & SKIPPABLE != 0 && self.is_skipping() {
            if self.misc.skip.stop_on_click {
                let key = self.held_keys();
                if key != 0 {
                    self.misc.skip.active = false;
                }
                return Ok(key);
            }
            return Ok(0);
        }
        let end = (ms != FOREVER).then(|| self.now() as i64 + i64::from(ms));
        let mut key = 0;
        while end.is_none_or(|e| e > self.now() as i64) {
            if flags & SKIPPABLE != 0 && self.is_skipping() {
                break;
            }
            self.frame().await?;
            self.background();
            key = self.held_keys();
            self.pace.wanted = false;
            if flags & CANCELABLE != 0 && key != 0 {
                break;
            }
            if flags & CTRL_CANCELABLE != 0 && self.is_down(vk::CTRL) {
                break;
            }
        }
        Ok(key)
    }

    /// The A command.
    pub(crate) async fn any_key(&mut self) -> R {
        if self.is_skipping() {
            if self.misc.skip.stop_on_click && self.held_keys() != 0 {
                self.misc.skip.active = false;
            }
            return self.sleep(30).await;
        }
        self.key_prompt().await?;
        let mut key = 0;
        if std::mem::take(&mut self.msg.wait_cancelled) {
            // Use up the key that hurried the text.
            while key & self.input.accept == 0 {
                key = self.key_wait(FOREVER, CANCELABLE).await?;
            }
            while key & self.input.release != 0 {
                key = self.key_wait(100, CANCELABLE).await?;
            }
        }
        while !self.is_skipping() && key & self.input.accept == 0 {
            key = self.key_wait(100, CANCELABLE | SKIPPABLE).await?;
        }
        while !self.is_skipping() && key & self.input.release != 0 {
            key = self.key_wait(100, CANCELABLE | SKIPPABLE).await?;
        }
        Ok(())
    }

    pub(crate) async fn release_wait(&mut self, mut key: i32, masked: bool) -> R {
        let mask = if masked { self.input.release } else { -1 };
        while key & mask != 0 {
            key = self.key_wait(50, 0).await?;
        }
        Ok(())
    }

    /// Move the pointer the way the original does, slowing towards the end.
    pub(crate) async fn move_pointer(
        &mut self,
        x: i32,
        y: i32,
        on_surface: bool,
        for_choice: bool,
    ) -> R {
        let Some((mut x, mut y)) = self.gfx.clip_point(x, y) else {
            return Ok(());
        };
        if on_surface {
            x -= self.gfx.view.x;
            y -= self.gfx.view.y;
        }
        if !self.input.warp {
            if !self.sc.is_s380 && !for_choice {
                self.io.borrow_mut().pointer = (x, y);
                self.sleep(self.input.cursor_ms.into()).await?;
            }
            return Ok(());
        }
        let (px, py) = self.pointer();
        let (dx, dy) = (x - px, y - py);
        for i in 1..8 {
            let at = |d: i32, p: i32| {
                ((d * i * i * i) >> 9) - ((3 * d * i * i) >> 6) + ((3 * d * i) >> 3) + p
            };
            self.warp_to(at(dx, px), at(dy, py));
            self.sleep((self.input.cursor_ms / 7).into()).await?;
        }
        self.warp_to(x, y);
        Ok(())
    }
    fn warp_to(&mut self, x: i32, y: i32) {
        let mut io = self.io.borrow_mut();
        io.pointer = (x, y);
        io.warp = Some((x, y));
    }

    // Commands.

    pub(crate) async fn cmd_ik(&mut self) -> R {
        match self.byte()? {
            n @ (0 | 1) => {
                self.set_rnd(0);
                let key = self.held_keys();
                if self.input.last_key != key {
                    self.input.repeats = 0;
                }
                let key = self.key_wait(FOREVER, CANCELABLE | SKIPPABLE).await?;
                if self.is_skipping() {
                    return Ok(());
                }
                if self.input.repeats == 1 {
                    self.key_wait(if n == 0 { 600 } else { 60 }, 0).await?;
                }
                self.input.repeats += 1;
                self.release_wait(key, true).await?;
                self.set_rnd(key);
                self.input.last_key = key;
            }
            n => {
                let key = match n {
                    2 => self.mouse(),
                    3 => self.keyboard(),
                    4 => self.joystick(),
                    5 => 0,
                    6 => self.held_keys(),
                    _ => {
                        self.missing(&format!("IK{n}"));
                        return Ok(());
                    }
                };
                self.set_rnd(key);
            }
        }
        Ok(())
    }
    pub(crate) fn cmd_im(&mut self) -> R {
        let [x, y] = self.vars()?;
        let buttons = self.mouse();
        self.set_rnd(buttons);
        let (px, py) = self.pointer();
        self.put(x, px.max(0));
        self.put(y, py.max(0));
        Ok(())
    }

    /// `Y 3, 1:` followed by `IM`: Rance 4 counts held buttons in this loop.
    async fn map_poll(&mut self) -> R {
        let held = self.held_keys() != 0;
        if !held {
            self.frame().await?;
            self.input.map_count = 0;
        }
        self.cmd_im()?;
        if held {
            self.input.map_count = self.input.map_count.wrapping_add(1);
            if self.input.map_count & 15 != 0 {
                self.pace.wanted = false;
            }
        }
        Ok(())
    }

    pub(crate) async fn cmd_y(&mut self) -> R {
        let [what, n] = self.values()?;
        match what {
            1 => {
                if n < 2 {
                    self.next_page(n == 0).await?;
                }
            }
            2 => {
                for i in 1..=20 {
                    self.v.set(crate::vars::Slot::system(i), 0);
                }
            }
            3 | 1003 => {
                if n == 1 && self.sc.code.get(self.sc.index..self.sc.index + 2) == Some(b"IM") {
                    self.sc.index += 2;
                    return self.map_poll().await;
                }
                match n {
                    10000 => self.input.wait_flags = 0,
                    10001 => self.input.wait_flags = CANCELABLE,
                    0 => {
                        let key = self.held_keys();
                        self.set_rnd(key);
                    }
                    _ => {
                        if what == 1003 {
                            self.release_wait(RETURN, false).await?;
                        } else if self.quirk == Quirk::Rance4V2 && n == 1 {
                            let key = self.held_keys();
                            self.set_rnd(key);
                            if key != 0 {
                                return Ok(());
                            }
                        }
                        let key = self
                            .key_wait(16 * n, self.input.wait_flags | SKIPPABLE)
                            .await?;
                        self.set_rnd(key);
                    }
                }
            }
            4 => {
                let v = self.random_up_to(n);
                self.set_rnd(v);
            }
            1900 => {
                self.misc.patch_ec = n == 1;
                self.music_from_waves();
            }
            _ => self.warn(format!("Y {what} is unknown")),
        }
        Ok(())
    }
}
