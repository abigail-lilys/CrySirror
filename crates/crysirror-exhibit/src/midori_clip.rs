// SPDX-License-Identifier: MPL-2.0
//! 2011 and late enterClip/leaveClip on the retained CG surface.
//!
//! cmdClip (2011 0xcc2a0, late 0x161e70) and cmdEnterClip (0xb5dd0,
//! 0x16e450) pass x, y, w, h, time, blur, interpolation and flags to
//! UxAdvSystem::enterClip (0x66480, late 0xc62e0); cmdClip then waits in
//! leaveClip(0, 0, null). enterClip first stops a running magnification
//! where it is, maps the rectangle onto the (filtered) CG surface and runs
//! TmAsyncMagnify from the current rectangle (this[649..652]) to it. Flag
//! bit 0 only asks for the HQ resample of the settled frame; a positive
//! blur blends each animated frame with the previous output. The host has
//! no frame feedback, so neither changes the sampled rectangles.
//! cmdLeaveClip (0xcc310, late 0x181b10) keeps the v1
//! leaveClip forms.
use crate::{Vm, VmYield, clip};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HostServices;

/// enterClip flags handled here: HQ (1), quarter turns (0x10, 0x20),
/// mirrors (0x400 vertical, 0x800 horizontal) and the relative origin
/// (0x100000).
const FLAGS: u32 = 1 | 0x30 | 0xc00 | 0x10_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Enter {
    pub rect: [i32; 4],
    pub ms: u32,
    pub blur: i32,
    pub mode: i32,
    pub flags: u32,
    /// cmdClip: wait for the magnification in leaveClip(0, 0, null).
    pub leave: bool,
}

impl Enter {
    pub fn parse(op: u16, args: &[i32], late: bool) -> Result<Self> {
        let [x, y, w, h, ms, blur, mode, flags] = args else {
            bail!("unsupported ExHibit 2011 clip layout");
        };
        let flags = *flags as u32;
        // Sentinels -12345 and empty extents read the view; no record uses them.
        ensure!(
            *w > 0 && *h > 0 && *x != -12345 && *y != -12345,
            "unsupported ExHibit 2011 clip rectangle"
        );
        // calcInt: 2011 modes 0..=3 (others linear); late sub_1022DC80 0..=5.
        ensure!(
            *ms >= 0 && (0..=16).contains(blur) && (0..=if late { 5 } else { 3 }).contains(mode),
            "unsupported ExHibit 2011 clip time, blur or interpolation"
        );
        ensure!(flags & !FLAGS == 0 && flags & 0x30 != 0x30, "unsupported ExHibit 2011 clip flags {flags:#x}");
        Ok(Self { rect: [*x, *y, *w, *h], ms: *ms as u32, blur: *blur, mode: *mode, flags, leave: op == 0x50 })
    }

    /// enterClip's rectangle on a `surface` of the given size (after any
    /// surface quarter turn), from the current rectangle.
    pub fn resolve(&self, current: [i32; 4], [sw, sh]: [u32; 2]) -> [i32; 4] {
        let [mut x, mut y, mut w, mut h] = self.rect;
        let (sw, sh) = (sw as i32, sh as i32);
        if self.flags & 0x10 != 0 {
            (x, y) = (y, sh - w - x);
            (w, h) = (h, w);
        } else if self.flags & 0x20 != 0 {
            (x, y) = (sw - h - y, x);
            (w, h) = (h, w);
        }
        if self.flags & 0x10_0000 != 0 {
            x += current[0];
            y += current[1];
        }
        if self.flags & 0x400 != 0 {
            y = sh - h - y;
        }
        if self.flags & 0x800 != 0 {
            x = sw - w - x;
        }
        [x, y, w, h]
    }
}

pub(super) fn current(
    abi: u32,
    clip: Option<&clip::Clip>,
    background: &crate::midori_background::Background,
    draw_scene: &[i32; 19],
) -> Option<[i32; 4]> {
    let running = clip.map(|c| c.crop());
    if abi == 3 {
        return running.or_else(|| background.clip_rect());
    }
    running.or_else(|| (draw_scene[4] > 0).then(|| draw_scene[2..6].try_into().expect("crop")))
}

pub(super) enum Step {
    /// Continue with this wait in milliseconds.
    Next(u64),
    /// Re-run the record after yielding.
    Again(VmYield),
}

impl Vm {
    /// The current CG rectangle a magnification starts from.
    pub(super) fn clip_current(&self) -> Option<[i32; 4]> {
        current(self.abi, self.clip.as_ref(), &self.midori_background, &self.draw_scene)
    }

    /// Record a settled magnification rectangle.
    pub(super) fn clip_settled(&mut self, rect: [i32; 4]) {
        if self.abi == 3 {
            self.midori_background.set_clip_rect(rect);
        } else {
            self.draw_scene[2..6].copy_from_slice(&rect);
        }
    }

    pub(super) fn midori_clip(&mut self, h: &mut dyn HostServices, enter: Enter, pc: usize, now: u64) -> Result<Step> {
        if enter.leave && self.clip_leave == Some(pc) {
            if self.clip.is_some() {
                return Ok(Step::Again(VmYield::WaitUntil(now.saturating_add(1))));
            }
            self.clip_leave = None;
            return Ok(Step::Next(u64::from(self.magnify_target.take().is_some())));
        }
        let late = self.script.as_ref().and_then(|s| s.resident).is_some_and(|r| r.late());
        // cmdClip passes no time while skipping (vfunc 60, this[3003]/[3168]).
        let ms = if enter.leave && self.controls.skipping() { 0 } else { enter.ms };
        let Some((asset, source)) = self.midori_background.clip_source(h, self.client)? else {
            // A clip over a colour background leaves the picture unchanged.
            return Ok(Step::Next(if enter.leave { self.controls.delay(u64::from(ms)) } else { 0 }));
        };
        let from = self.clip_current().context("missing ExHibit 2011 clip rectangle")?;
        let target = enter.resolve(from, source);
        ensure!(self.movie.is_none(), "unsupported ExHibit 2011 clip over a movie");
        self.magnify_target = (ms != 0).then_some(target);
        let mut clip = clip::Clip::new(asset, source, from, target, ms, enter.mode)?;
        if late {
            clip = clip.late();
        }
        if clip.present(h, self.client, self.canvas)? {
            self.clip_settled(clip.crop());
            self.clip = None;
        } else {
            self.clip = Some(clip);
        }
        if enter.leave {
            self.clip_leave = Some(pc);
            return Ok(Step::Again(VmYield::WaitUntil(now.saturating_add(1))));
        }
        Ok(Step::Next(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_and_mirrored_rectangles_follow_enter_clip() -> Result<()> {
        let e = Enter::parse(0x51, &[1270, 90, 576, 1024, 300, 0, 0, 17], false)?;
        assert!(!e.leave && e.flags == 0x11);
        // 0x10: (y, H - w - x) with the extent swapped, H the turned height.
        assert_eq!(e.resolve([0, 0, 1024, 576], [1152, 2048]), [90, 2048 - 576 - 1270, 1024, 576]);
        let e = Enter::parse(0x50, &[10, 20, 100, 50, 0, 0, 0, 0x20], false)?;
        assert!(e.leave);
        assert_eq!(e.resolve([0; 4], [800, 600]), [800 - 50 - 20, 10, 50, 100]);
        let e = Enter::parse(0x51, &[10, 20, 100, 50, 0, 0, 0, 0x10_0c00], false)?;
        assert_eq!(e.resolve([5, 5, 0, 0], [800, 600]), [800 - 100 - 15, 600 - 50 - 25, 100, 50]);
        assert!(Enter::parse(0x51, &[0, 0, 1280, 720, 500, 0, 4, 1], false).is_err());
        assert_eq!(Enter::parse(0x51, &[0, 0, 1280, 720, 500, 0, 4, 1], true)?.mode, 4);
        assert!(Enter::parse(0x51, &[0, 0, 1280, 720, 500, 0, 0, 0x20_0000], true).is_err());
        Ok(())
    }
}
