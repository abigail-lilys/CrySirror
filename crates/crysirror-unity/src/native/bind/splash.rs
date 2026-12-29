// SPDX-License-Identifier: MPL-2.0
//! Standalone splash playback from serialized PlayerSettings (class 129).
use super::{auto, core::screen_size, material, on, props};
use crate::native::{Engine, R, Shared, host, math::boolean, render::DrawPart};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::projected_mesh::{Part, Vertex};
use glam::Vec2;
const TY: &str = "UnityEngine.Rendering.SplashScreen";
const FADE_SECONDS_2019: f64 = 0.5;
const STOCK_PREVIEW_SECONDS_2019: f64 = 2.;

#[derive(Clone, Copy)]
struct Fade2019 {
    start: f64,
    logo: Option<(i32, f32)>,
}
impl Fade2019 {
    fn active(self, now: f64) -> bool {
        now - self.start < FADE_SECONDS_2019
    }
    fn background_alpha(self, now: f64) -> f32 {
        // UnityPlayer 66352A..663591: an inverted smoothstep over 0.5 s.
        let t = ((now - self.start) / FADE_SECONDS_2019).clamp(0., 1.) as f32;
        1. - t * t * (3. - 2. * t)
    }
    fn logo_alpha(self, now: f64) -> f32 {
        // Normal centered logo path at 6638CB..663973 uses the lesser
        // of time since this phase started and time remaining, / 0.8 s.
        let elapsed = now - self.start;
        (elapsed.min(FADE_SECONDS_2019 - elapsed) / 0.8).clamp(0., 1.) as f32
    }
}
#[derive(Default)]
pub(crate) struct Splash {
    start: f64,
    color: [f32; 4],
    background: Option<i32>,
    logos: Vec<(i32, f64)>,
    zoom: f32,
    pending: bool,
    fade_2019: Option<Fade2019>,
    stock_preview_2019: bool,
}
impl Splash {
    fn unfinished(&self, now: f64) -> bool {
        self.fade_2019.map_or_else(
            || self.stock_preview_2019 || self.active(now).is_some(),
            |f| f.active(now),
        )
    }
    fn step_stock_preview(&mut self, now: f64) {
        // Like the original isFinished/Draw step, enter the final fade on
        // observation of the phase boundary, not at an invented past frame.
        if self.stock_preview_2019 && now - self.start >= STOCK_PREVIEW_SECONDS_2019 {
            self.stock_preview_2019 = false;
            self.fade_2019 = Some(Fade2019 { start: now, logo: None });
        }
    }
    fn active(&self, now: f64) -> Option<(i32, f32)> {
        let mut elapsed = (now - self.start).max(0.);
        for &(id, t) in &self.logos {
            if elapsed < t {
                return Some((id, (elapsed / t) as f32));
            }
            elapsed -= t;
        }
        None
    }
}
// The installed KKS player uses a disabled automatic splash, built-in
// logo and no serialized logo/background. Explicit managed Begin or preview
// still runs the source clock, independent of automatic launching.
fn stock_preview(f: &crate::managed::Fields) -> bool {
    f.bool("m_ShowUnitySplashScreen") == Some(false)
        && f.bool("m_ShowUnitySplashLogo") == Some(true)
        && f.array("m_SplashScreenLogos").is_some_and(|a| a.is_empty())
        && f.pptr("m_SplashScreenBackgroundLandscape").is_none_or(|p| p.path_id == 0)
        && f.pptr("m_SplashScreenBackgroundPortrait").is_none_or(|p| p.path_id == 0)
}

fn panel(
    texture: Option<i32>,
    center: Vec2,
    size: Vec2,
    uv: [f32; 4],
    color: [f32; 4],
) -> DrawPart {
    let vertices = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
        .map(|[s, t]| {
            let p = center + size * (Vec2::new(s, t) - Vec2::splat(0.5));
            Vertex {
                position: [p.x, p.y, 0., 1.],
                color,
                uv: [uv[0] + (uv[2] - uv[0]) * s, uv[1] + (uv[3] - uv[1]) * t],
                varyings: vec![],
            }
        })
        .to_vec();
    DrawPart {
        texture,
        label: Some("SplashScreen".into()),
        part: Part {
            vertices,
            indices: vec![0, 1, 2, 0, 2, 3],
            texture: None,
            program: None,
            depth_test: false,
            depth_write: false,
            blend: None,
            add: [0.; 3],
            linear: true,
        },
    }
}
pub(crate) fn draw(e: &Engine, vm: &mut Runtime, size: Vec2) -> R<Vec<DrawPart>> {
    let now = e.clock()?.realtime;
    let (bg, mut color, logo, zoom, fade) = {
        let mut gfx = e.gfx()?;
        let s = &mut gfx.splash;
        s.step_stock_preview(now);
        if !std::mem::take(&mut s.pending) {
            return Ok(vec![]);
        }
        if !s.unfinished(now) {
            return Ok(vec![]);
        }
        let logo = s.fade_2019.map_or_else(|| s.active(now), |f| f.logo);
        (s.background, s.color, logo, s.zoom, s.fade_2019)
    };
    if bg.is_some() {
        color = [1.; 4];
    }
    if let Some(fade) = fade {
        color[3] *= fade.background_alpha(now);
    }
    let mut out = vec![panel(bg, size * 0.5, size, [0., 0., 1., 1.], color)];
    let Some((logo, t)) = logo else {
        return Ok(out);
    };
    let sprite = material::sprite(e, vm, logo)?;
    let uv = material::sprite_uv(e, &sprite, false)?;
    let dims = Vec2::new(sprite.rect[2], sprite.rect[3]).max(Vec2::ONE);
    let scale = (size / dims).min_element() * 0.5 * (1. + zoom * t);
    let alpha = fade.map_or_else(|| (t.min(1. - t) * 8.).clamp(0., 1.), |f| f.logo_alpha(now));
    out.push(panel(
        sprite.texture,
        size * 0.5,
        dims * scale,
        [uv.x, 1. - uv.w, uv.z, 1. - uv.y],
        [1., 1., 1., alpha],
    ));
    Ok(out)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2019, 1) {
        // The installed public Stop method sends every value other than
        // FadeOut to the cancel icall (UnityPlayer 970210 -> 65fe30).
        // Ending playback also invalidates a draw queued earlier this frame.
        on(vm, e, TY, &["CancelSplashScreen"], 0, true, |e, _, _| {
            e.gfx()?.splash = Splash::default();
            Ok(None)
        });
        on(vm, e, TY, &["BeginSplashScreenFade"], 0, true, |e, _, _| {
            let now = e.clock()?.realtime;
            let mut gfx = e.gfx()?;
            let s = &mut gfx.splash;
            let logo = match s.fade_2019 {
                Some(f) if f.active(now) => f.logo,
                Some(_) => None,
                None => s.active(now),
            };
            // Retail 65f9c0 resets the fade epoch even on a second request,
            // including after the splash has already finished.
            s.stock_preview_2019 = false;
            s.fade_2019 = Some(Fade2019 { start: now, logo });
            Ok(None)
        });
        on(vm, e, TY, &["SetTime"], 1, true, |e, _, a| {
            let requested = crate::native::math::f32_arg(&a[0])?;
            if !requested.is_finite() {
                return Err(host("non-finite splash preview time"));
            }
            let (f, _) = auto::static_fields(e, TY)?;
            if !stock_preview(&f) {
                return Err(host("manual splash seek: unverified 2019 logo playlist"));
            }
            let now = e.clock()?.realtime;
            // The stock single-slot preview completes at 2s when seeking
            // directly, but a running preview takes a separate 0.5s fade.
            let offset = f64::from(requested.max(0.));
            e.gfx()?.splash = Splash {
                start: now - offset,
                stock_preview_2019: offset < STOCK_PREVIEW_SECONDS_2019,
                ..Default::default()
            };
            Ok(None)
        });
    }
    on(vm, e, TY, &["Begin"], 0, true, |e, vm, _| {
        let (f, file) = auto::static_fields(e, TY)?;
        let mut s = Splash {
            start: e.clock()?.realtime,
            ..Default::default()
        };
        if e.since(2019, 1) && stock_preview(&f) {
            s.stock_preview_2019 = true;
        }
        if f.bool("m_ShowUnitySplashScreen").unwrap_or(false) {
            let resolve = |vm: &mut Runtime, p| -> R<Option<i32>> {
                let obj = props::resolve_pointer(e, vm, file, p)?;
                Ok(e.world()?.try_id(&obj))
            };
            let size = screen_size(e);
            let key = if size.x >= size.y {
                "m_SplashScreenBackgroundLandscape"
            } else {
                "m_SplashScreenBackgroundPortrait"
            };
            s.background = resolve(vm, f.pptr(key))?;
            s.color = f
                .components("m_SplashScreenBackgroundColor")
                .and_then(|v| v.try_into().ok())
                .unwrap_or([0., 0., 0., 1.]);
            s.zoom = f.float("m_SplashScreenLogoAnimationZoom").unwrap_or(0.) as f32;
            for item in f.array("m_SplashScreenLogos").unwrap_or_default() {
                let crate::managed::Value::Struct(entry) = item else {
                    return Err(host("invalid splash logo record"));
                };
                if let Some(id) = resolve(vm, entry.pptr("logo"))? {
                    s.logos
                        .push((id, entry.float("duration").unwrap_or(2.).max(0.)))
                }
            }
            if f.bool("m_ShowUnitySplashLogo").unwrap_or(false) {
                e.warn("Built-in Unity splash logo unavailable without a serialized logo sprite");
            }
        }
        e.gfx()?.splash = s;
        Ok(None)
    });
    on(vm, e, TY, &["get_isFinished"], 0, true, |e, _, _| {
        let now = e.clock()?.realtime;
        let mut g = e.gfx()?;
        g.splash.step_stock_preview(now);
        Ok(boolean(!g.splash.unfinished(now)))
    });
    on(vm, e, TY, &["Draw"], 0, true, |e, _, _| {
        let now = e.clock()?.realtime;
        let mut g = e.gfx()?;
        g.splash.step_stock_preview(now);
        g.splash.pending = g.splash.unfinished(now);
        Ok(None)
    });
}
#[test]
fn logo_boundaries() {
    let s = Splash {
        start: 1.,
        logos: vec![(23, 2.), (42, 4.)],
        ..Default::default()
    };
    assert_eq!(s.active(2.), Some((23, 0.5)));
    assert_eq!(s.active(3.), Some((42, 0.)));
    assert_eq!(s.active(7.), None);
}

#[test]
#[ignore = "requires installed KKS 2019 CoreModule"]
fn installed_kks_2019_splash_immediate_stop_cancels_queued_draw() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::Value;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let finished = |vm: &mut Runtime| -> anyhow::Result<bool> {
        let value = vm.invoke_static(core, TY, "get_isFinished", &[])?.unwrap();
        Ok(crate::native::math::bool_arg(&value)?)
    };
    assert!(finished(&mut vm)?);
    // Installed Stop branches to immediate versus fade based on the enum.
    // Oracle: both the public immediate value and unknown enums cancel.
    for behavior in [0, 45, 0] {
        let now = e.clock()?.realtime;
        e.gfx()?.splash = Splash {
            start: now,
            logos: vec![(17, 2.)],
            ..Splash::default()
        };
        assert!(!finished(&mut vm)?);
        vm.invoke_static(core, TY, "Draw", &[])?;
        assert!(e.gfx()?.splash.pending);
        vm.invoke_static(core, TY, "Stop", &[Value::I32(behavior)])?;
        assert!(finished(&mut vm)?);
        assert!(!e.gfx()?.splash.pending);
        assert!(draw(&e, &mut vm, Vec2::new(640., 480.))?.is_empty());
        vm.invoke_static(core, TY, "Draw", &[])?;
        assert!(!e.gfx()?.splash.pending);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed KKS 2019 CoreModule"]
fn installed_kks_2019_splash_fade_matches_public_stop_clock_and_cpu_alpha() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::Value;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let clock = |now| -> anyhow::Result<()> {
        e.clock.lock().map_err(|_| anyhow::anyhow!("clock"))?.realtime = now;
        Ok(())
    };
    let stopped = |vm: &mut Runtime| -> anyhow::Result<bool> {
        let value = vm.invoke_static(core, TY, "get_isFinished", &[])?.unwrap();
        Ok(crate::native::math::bool_arg(&value)?)
    };
    let fade = |vm: &mut Runtime| -> anyhow::Result<()> {
        vm.invoke_static(core, TY, "Stop", &[Value::I32(1)])?;
        Ok(())
    };
    let paint = |vm: &mut Runtime| -> anyhow::Result<Vec<DrawPart>> {
        vm.invoke_static(core, TY, "Draw", &[])?;
        Ok(draw(&e, vm, Vec2::new(640., 480.))?)
    };
    assert!(stopped(&mut vm)?);
    // Original KKS managed trace: FadeOut starts its own clock even with no
    // active splash. Inspect actual generated panel alpha for a background.
    e.gfx()?.splash.color = [0.1, 0.2, 0.3, 0.8];
    clock(1.)?;
    fade(&mut vm)?;
    for (now, expected) in [(1., 0.8), (1.125, 0.675), (1.25, 0.4), (1.375, 0.125)] {
        clock(now)?;
        assert!(!stopped(&mut vm)?);
        let panels = paint(&mut vm)?;
        assert_eq!(panels.len(), 1);
        for v in &panels[0].part.vertices {
            assert!((v.color[3] - expected).abs() < 1e-6, "t={now} expected {expected}, got {}", v.color[3]);
        }
    }
    clock(1.5)?;
    assert!(stopped(&mut vm)?);
    assert!(paint(&mut vm)?.is_empty());
    clock(2.)?;
    fade(&mut vm)?;
    clock(2.35)?;
    fade(&mut vm)?;
    clock(2.625)?;
    assert!(!stopped(&mut vm)?);
    clock(2.925)?;
    assert!(stopped(&mut vm)?);
    fade(&mut vm)?;
    vm.invoke_static(core, TY, "Stop", &[Value::I32(0)])?;
    assert!(stopped(&mut vm)?);
    assert!(paint(&mut vm)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires installed KKS 2019 CoreModule and PlayerSettings"]
fn installed_kks_2019_splash_seek_matches_stock_preview_timeline() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::Value;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::session::mount_test_assets(&e, &dir, "kks-splash-time")?;
    e.files()?.player_file("globalgamemanagers")?;
    assert!(stock_preview(&auto::static_fields(&e, TY)?.0));
    crate::native::bind::install(&mut vm, &e);
    let at = |now| -> anyhow::Result<()> {
        e.clock.lock().map_err(|_| anyhow::anyhow!("clock"))?.realtime = now;
        Ok(())
    };
    let finished = |vm: &mut Runtime| -> anyhow::Result<bool> {
        let result = vm.invoke_static(core, TY, "get_isFinished", &[])?.unwrap();
        Ok(crate::native::math::bool_arg(&result)?)
    };
    at(0.)?;
    assert!(finished(&mut vm)?);
    vm.invoke_static(core, TY, "Begin", &[])?;
    for tick in 1..=12 {
        at(tick as f64 * 0.25)?;
        assert_eq!(finished(&mut vm)?, tick >= 10);
    }
    let probes = [-1., -0.125, 0., 0.5, 1., 1.5, 1.66, 1.8, 1.9, 1.99, 2., 2.125];
    for (i, &seek) in probes.iter().enumerate() {
        let now = 10. + i as f64 * 10.;
        at(now)?;
        vm.invoke_static(core, TY, "SetTime", &[Value::F32(seek)])?;
        assert_eq!(finished(&mut vm)?, seek >= 2.);
        vm.invoke_static(core, TY, "Draw", &[])?;
        assert_eq!(finished(&mut vm)?, seek >= 2.);
        if seek >= 2. {
            continue;
        }
        let until = (2. - f64::from(seek.max(0.))) * 4.;
        let fade_tick = until.ceil() as usize;
        for tick in 1..=11 {
            at(now + tick as f64 * 0.25)?;
            assert_eq!(
                finished(&mut vm)?,
                tick >= fade_tick + 2,
                "seek={seek} after {} ms",
                tick * 250
            );
        }
    }
    Ok(())
}
