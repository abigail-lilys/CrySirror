// SPDX-License-Identifier: MPL-2.0
//! Follow and aim camera settings from `camera.bin`.
//!
//! - `*camera-follow-settings*` (`camera-follow-settings`): +0x18 the
//!   follow distance (4 m) and +0x20 the horizontal field of view (90°).
//! - `*camera-zoom-right-pistol-offsets*` and `-longgun-` (type
//!   `0xd0759c7b`): +0x00 the camera offset from the player's aim pivot as
//!   (side, forward, up) in the view frame (pistol −0.6, −1.2, 0.3: right
//!   of and behind the shoulder; long guns −0.8, −0.6, 0.25), +0x4c the
//!   horizontal field of view while aiming (85°).
//!
//! The field meanings are inferred from their values (the follow distance
//! matches the player's 4 m camera); the camera code reading them is not
//! decoded.
use crate::dc::{Dc, sid};
use anyhow::{Context, Result, ensure};
use glam::Vec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AimOffsets {
    /// (side, forward, up); +side is the player's left.
    pub offset: Vec3,
    pub fov_h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraSettings {
    /// camera.bin global 0xf0b7f216 +0xd4. PPU 0x3691bc copies this
    /// parameter into +308 (skip player framing); timed mode forces true.
    pub lock_rail_rotation: bool,
    /// Default spawner property block at global 0xf0b7f216, before instance overrides.
    pub semi_eye_offset: Vec3,
    pub semi_target_offset: Vec3,
    pub semi_fov: f32,
    pub distance: f32,
    pub fov_h: f32,
    pub pistol: AimOffsets,
    pub long_gun: AimOffsets,
    /// Native cover-controller tangent distances (0x33b970/0x33c0f8): standing, crouched.
    pub cover_side: [f32; 2],
}

impl Default for CameraSettings {
    /// The retail values, for a missing module.
    fn default() -> Self {
        Self { semi_eye_offset:Vec3::new(0.,1.,2.),semi_target_offset:Vec3::ZERO,semi_fov:75.,lock_rail_rotation:false,cover_side: [0.6, 0.8], distance: 4., fov_h: 90., pistol: AimOffsets { offset: Vec3::new(-0.6, -1.2, 0.3), fov_h: 85. }, long_gun: AimOffsets { offset: Vec3::new(-0.8, -0.6, 0.25), fov_h: 85. } }
    }
}

impl CameraSettings {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut dc = Dc::default();
        dc.load(sid("camera"), bytes)?;
        let m = dc.module(sid("camera")).context("camera module")?;
        let entry = |name: &str| m.entries.iter().find(|(n, _)| *n == sid(name)).map(|(_, v)| *v).with_context(|| format!("camera.bin {name}"));
        let f = |at: u32| dc.mem.f32(at);
        let follow = entry("*camera-follow-settings*")?;
        let aim = |name: &str| -> Result<AimOffsets> {
            let v = entry(name)?;
            Ok(AimOffsets { offset: Vec3::new(f(v)?, f(v + 4)?, f(v + 8)?), fov_h: f(v + 0x4c)? })
        };
        let cover_side = |key| -> Result<f32> {
            let entry=m.entries.iter().find(|(name,_)| *name==key).context("camera cover settings")?.1;
            ensure!(dc.mem.u32(entry-4)?==sid("camera-cover-settings"),"cover profile type");
            f(entry+4)
        };
        let rail_defaults=m.entries.iter().find(|(n,_)|*n==0xf0b7_f216).context("camera default settings")?.1;
        let xyz=|at| -> Result<Vec3> { Ok(Vec3::new(f(at)?,f(at+4)?,f(at+8)?)) };
        let s = Self { semi_eye_offset:xyz(rail_defaults)?,semi_target_offset:xyz(rail_defaults+16)?,semi_fov:f(rail_defaults+32)?,lock_rail_rotation:dc.mem.u32(rail_defaults+0xd4)?!=0,cover_side:[cover_side(0x7a4d_2002)?,cover_side(sid("*camera-low-cover-settings*"))?], distance: f(follow + 0x18)?, fov_h: f(follow + 0x20)?, pistol: aim("*camera-zoom-right-pistol-offsets*")?, long_gun: aim("*camera-zoom-right-longgun-offsets*")? };
        let fov_ok = |h: f32| (20. ..=150.).contains(&h);
        ensure!(s.distance > 0.5 && s.distance < 20. && fov_ok(s.fov_h) && fov_ok(s.pistol.fov_h) && fov_ok(s.long_gun.fov_h), "camera settings out of range: {s:?}");
        Ok(s)
    }
}

/// The vertical field of view (degrees) of a horizontal one at `aspect`
/// (width / height).
pub fn vertical_fov(horizontal: f32, aspect: f32) -> f32 {
    (2. * ((horizontal.to_radians() * 0.5).tan() / aspect).atan()).to_degrees()
}

/// The forced, single-player branch of CameraControlExplosionDeath (mode 14).
/// The native samples the rig once, unlike an orbit controller targeting the
/// current player position. Ordinary death and multi-player chase are separate
/// selection paths and do not use this override.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ForcedDeath {
    eye: Vec3,
    target: Vec3,
    locked: bool,
    transition: Option<crate::camera_rail::Transition>,
}

impl ForcedDeath {
    /// 3411C4 sweeps from targeting slot zero (targPelvis) to the old eye.
    /// A hit locks the dolly and 340220 picks the first completely clear
    /// spoke, not the fraction of whichever ray went the furthest.
    pub(crate) fn start(
        from: crate::camera_rail::Lens,
        pelvis: Vec3,
        spine: Vec3,
        now: f64,
        mut blocked: impl FnMut(Vec3, Vec3, f32) -> Result<bool>,
    ) -> Result<Self> {
        let mut eye = from.pos;
        let locked = blocked(pelvis, eye - pelvis, 0.35)?;
        let mut cut = false;
        if locked {
            for i in 0..12 {
                let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_6).sin_cos();
                let offset = Vec3::new(5. * cos, 3., 5. * sin);
                if !blocked(pelvis, offset, 0.35)? {
                    eye = pelvis + offset;
                    cut = true;
                    break;
                }
            }
        }
        // 3544B0 / 3555F8: no replacement eye → 300 tick transition.
        let transition = if cut {
            None
        } else {
            crate::camera_rail::Transition::new(from, None, now, 1.)
        };
        Ok(Self { eye, target: spine, locked, transition })
    }

    pub(crate) fn sample(
        &mut self,
        now: f64,
        seconds: f32,
        mut blocked: impl FnMut(Vec3, Vec3, f32) -> Result<bool>,
    ) -> Result<Option<crate::camera_rail::Lens>> {
        // +305 is !F5052F at construction (3408E8): 341ACC detaches the
        // target without refreshing it. 34193C uses horizontal length to
        // scale the unnormalised XZ delta. 341AC4 latches +304 on contact.
        if !self.locked {
            let mut delta = self.target - self.eye;
            delta.y = 0.;
            let rate = ((delta.length() - 2.) * 0.2).clamp(0., 1.) * 3.;
            let travel = delta * (rate * seconds);
            if travel != Vec3::ZERO && blocked(self.eye, travel, 0.35)? {
                self.locked = true;
            } else {
                self.eye += travel;
            }
        }
        let Some(forward) = (self.target - self.eye).try_normalize() else {
            return Ok(None);
        };
        let Some(right) = Vec3::Y.cross(forward).try_normalize() else {
            return Ok(None);
        };
        let axes = glam::Mat3::from_cols(right, forward.cross(right), forward);
        let to = crate::camera_rail::Lens {
            pos: self.eye,
            rot: glam::Quat::from_mat3(&axes).normalize(),
            hfov: 75., // 357400
        };
        Ok(Some(match self.transition {
            Some(t) => t.from.between(to, t.weight(now)),
            None => to,
        }))
    }
}

#[cfg(test)]
mod death_tests {
    use super::*;
    use crate::camera_rail::Lens;

    fn lens(pos: Vec3) -> Lens {
        Lens { pos, rot: glam::Quat::IDENTITY, hfov: 90. }
    }

    #[test]
    fn forced_dolly_follows_the_ppu_delta_then_latches_on_hit() -> Result<()> {
        let eye = Vec3::new(4., 3., 6.);
        let spine = Vec3::new(1., 1., 2.);
        let mut camera = ForcedDeath::start(lens(eye), Vec3::ZERO, spine, 0., |_, _, _| Ok(false))?;
        let outgoing = camera.sample(0., 0., |_, _, _| unreachable!())?.unwrap();
        assert_eq!((outgoing.pos, outgoing.hfov), (eye, 90.));
        let result = camera.sample(1., 0.016, |start, delta, radius| {
            assert_eq!((start, radius), (eye, 0.35));
            assert!(delta.distance(Vec3::new(-0.0864, 0., -0.1152)) < 1e-5);
            Ok(false)
        })?.unwrap();
        assert!(result.pos.distance(Vec3::new(3.9136, 3., 5.8848)) < 1e-5);
        let measured = glam::Quat::from_xyzw(-0.06138137, 0.9306401, -0.1841441, -0.3102134);
        assert!(result.rot.dot(measured).abs() > 0.999999);
        assert_eq!(result.hfov, 75.);
        assert_eq!(camera.sample(1.016, 0.016, |_, _, _| Ok(true))?.unwrap().pos, result.pos);
        assert_eq!(camera.sample(1.032, 0.016, |_, _, _| unreachable!())?.unwrap().pos, result.pos);
        Ok(())
    }

    #[test]
    fn obstructed_death_uses_first_clear_spoke_or_retains_the_old_eye() -> Result<()> {
        let eye = Vec3::new(5., 3., 2.);
        let pelvis = Vec3::new(1., 1., 2.);
        let spine = Vec3::new(1., 1.5, 2.);
        for (index, expected) in [(2, Vec3::new(3.5, 4., 6.330127)), (12, eye)] {
            let mut casts = 0;
            let mut camera = ForcedDeath::start(lens(eye), pelvis, spine, 0., |start, _, radius| {
                assert_eq!((start, radius), (pelvis, 0.35));
                casts += 1;
                Ok(casts <= index + 1)
            })?;
            assert_eq!(casts, (index + 2).min(13));
            let result = camera.sample(0., 0.016, |_, _, _| unreachable!())?.unwrap();
            assert!(result.pos.distance(expected) < 1e-5);
            assert_eq!(result.hfov, if index == 2 { 75. } else { 90. });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fov_conversion() {
        assert!((vertical_fov(90., 16. / 9.) - 58.715).abs() < 0.01);
    }
}
