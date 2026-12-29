// SPDX-License-Identifier: MPL-2.0
//! krkr2-k2 7149e207 PlayerCore, PlayerLayerQuery and PlayerDrawDispatch.
use super::*;
use crysirror_puppet_eluna::motion::{MotionChannel, motion_affine};

#[derive(Clone)]
pub(super) struct View {
    // X, Y, uniform scale, rotation in radians
    pub(super) channels: [MotionChannel; 4],
    pub(super) camera: [f32; 2],
    zoom: f32,
    slant: f32,
    flip: bool,
    pub(super) canvas: Option<ObjectHandle>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            channels: [
                MotionChannel::default(),
                MotionChannel::default(),
                MotionChannel::constant(1.),
                MotionChannel::default(),
            ],
            camera: [0.; 2],
            zoom: 1.,
            slant: 0.,
            flip: false,
            canvas: None,
        }
    }
}
impl View {
    pub(super) fn progress(&mut self, ticks: f32) {
        for c in &mut self.channels {
            c.progress(ticks)
        }
    }
    pub(super) fn active(&self) -> bool {
        self.channels.iter().any(MotionChannel::active)
    }
    pub(super) fn affine(&self, canvas: [f32; 6]) -> [f32; 6] {
        let [x, y, s, r] = self.channels.map(|c| c.value());
        let scale = s * self.zoom;
        motion_affine(
            canvas,
            [x, y],
            [if self.flip { -scale } else { scale }, scale],
            r,
            self.slant,
            self.camera,
        )
    }
    fn read(&self, key: &str) -> f32 {
        match key {
            "x" => self.channels[0].value(),
            "y" => self.channels[1].value(),
            "angleRad" => self.channels[3].value(),
            "angleDeg" => self.channels[3].value().to_degrees(),
            "zoomX" | "zoomY" => self.zoom,
            "slantX" | "slantY" => self.slant,
            _ => u8::from(self.flip) as f32,
        }
    }
    fn write(&mut self, key: &str, n: f32) {
        match key {
            "x" => self.channels[0] = MotionChannel::constant(n),
            "y" => self.channels[1] = MotionChannel::constant(n),
            "angleRad" => self.channels[3] = MotionChannel::constant(n),
            "angleDeg" => self.channels[3] = MotionChannel::constant(n.to_radians()),
            "zoomX" | "zoomY" => self.zoom = n,
            "slantX" | "slantY" => self.slant = n,
            _ => self.flip = n != 0.,
        }
    }
}
fn fields<const N: usize>(
    rt: &Rt,
    v: &Variant,
    keys: [&str; N],
    mut out: [f32; N],
) -> Result<[f32; N]> {
    let h = object_arg(v).ok_or_else(|| err("Motion requires a coordinate object"))?;
    let h = rt.bound_this(h).unwrap_or(h);
    for (i, key) in keys.iter().enumerate() {
        let v = rt.object_member(h, *key);
        if !matches!(v, Variant::Void) {
            out[i] = need_real(&[v], 0, key)?;
        }
    }
    Ok(out)
}
pub(super) fn matrix(rt: &Rt, a: &[Variant]) -> Result<[f32; 6]> {
    let mut m = [1., 0., 0., 1., 0., 0.];
    if a.len() == 1 {
        return fields(rt, &a[0], ["m11", "m21", "m12", "m22", "m14", "m24"], m);
    }
    for (i, n) in m.iter_mut().enumerate() {
        *n = need_real(a, i, "draw affine")?;
    }
    Ok(m)
}
pub(super) fn install(rt: &mut Rt, c: ObjectHandle) {
    for key in [
        "x", "y", "angleRad", "angleDeg", "zoomX", "zoomY", "slantX", "slantY", "flipX", "flipY",
    ] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let n = player(rt, this_of(rt, t, key)?)?.view.read(key);
                Ok(if key.starts_with("flip") {
                    Variant::Integer(n as i64)
                } else {
                    Variant::Real(n.into())
                })
            },
            move |rt: &mut Rt, t, v| {
                let h = this_of(rt, t, key)?;
                player_mut(rt, h)?.view.write(key, need_real(&[v], 0, key)?);
                Ok(())
            },
        );
    }
    for key in [
        "setCoord",
        "setScale",
        "setRotate",
        "setZoom",
        "setSlant",
        "setFlip",
        "setCameraOffset",
    ] {
        rt.register_object_native(c, key, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, key)?;
            if key == "setCameraOffset" && a.len() == 1 {
                let xy = fields(rt, &a[0], ["x", "y"], player(rt, h)?.view.camera)?;
                player_mut(rt, h)?.view.camera = xy;
                return Ok(Variant::Void);
            }
            let view = &mut player_mut(rt, h)?.view;
            let n = need_real(&a, 0, key)?;
            match key {
                "setZoom" => view.zoom = n,
                "setSlant" => view.slant = n,
                "setFlip" => view.flip = n != 0.,
                "setCameraOffset" => view.camera = [n, need_real(&a, 1, key)?],
                "setCoord" => {
                    let y = need_real(&a, 1, key)?;
                    let ticks = finite(&a, 2, 0., key)?;
                    let ease = finite(&a, 3, 0., key)?;
                    view.channels[0].set(n, ticks, ease);
                    view.channels[1].set(y, ticks, ease);
                }
                _ => view.channels[if key == "setScale" { 2 } else { 3 }].set(
                    n,
                    finite(&a, 1, 0., key)?,
                    finite(&a, 2, 0., key)?,
                ),
            }
            Ok(Variant::Void)
        });
    }
    rt.register_object_native(c, "captureCanvas", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "captureCanvas")?;
        if let Some(target) = a.first().filter(|v| v.object_handle().is_some()) {
            capture(rt, h, &a)?;
            return Ok(target.clone());
        }
        Ok(player(rt, h)?
            .view
            .canvas
            .filter(|h| rt.object_valid(*h))
            .map_or(Variant::Void, Variant::Object))
    });
    rt.register_object_native(c, "drawAffine", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "drawAffine")?;
        let affine = matrix(rt, a.get(1..).ok_or_else(TjsError::bad_param_count)?)?;
        draw_sample(rt, h, &a, Some(affine))
    });
}

// The pinned player stores a string without defining a colour grammar.
// Keep unknown script tokens intact. Recognize edge, a pixel width or #RRGGBB.
pub(super) fn outline(text: &str) -> Option<(f32, [u8; 3])> {
    let s = text.trim();
    if s.eq_ignore_ascii_case("edge") || s.eq_ignore_ascii_case("true") {
        return Some((1., [0; 3]));
    }
    if let Some(hex) = s.strip_prefix('#').filter(|s| s.len() == 6) {
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        return Some((1., [r, g, b]));
    }
    let width = s.parse::<f32>().ok()?;
    (width.is_finite() && width > 0.).then_some((width.min(16.), [0; 3]))
}
