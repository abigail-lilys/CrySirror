// SPDX-License-Identifier: MPL-2.0
//! Post-processing stack v2. Read live profiles without invoking the original
//! rendering loop or replacing the scripts' ParameterOverride objects.
//! Unity.Postprocessing.Runtime, 2018.2: PostProcessManager.UpdateSettings,
//! PostProcessLayer.OverrideSettings and PostProcessVolume.get_profileRef.
pub(crate) mod universal;
use super::{Engine, Kind, Result, Runtime, Value, json, project_color};
use crate::native::bind::{extras::get_field, physics};
use crysirror_dotnet::clr::{ObjectRef, Value as Managed};
use glam::Vec3;
use std::collections::BTreeMap;

const NS: &str = "UnityEngine.Rendering.PostProcessing.";

#[derive(Default)]
pub(super) struct Registry {
    pub(super) lut: Option<(i32, f32)>,
    revision: Option<(u64, bool)>,
    volumes: Vec<i32>,
    hd_probe: super::programs::sky::ambient::CubeProbe,
    hd_probe_error: Option<i32>,
}

fn blend_weight(weight: f32, distance_sq: f32, radius: f32) -> f32 {
    let r2 = radius * radius;
    if !weight.is_finite() || !distance_sq.is_finite() || distance_sq > r2 {
        return 0.;
    }
    weight.clamp(0., 1.) * if r2 > 0. { 1. - distance_sq / r2 } else { 1. }
}

impl Registry {
    pub(super) fn apply(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        camera: i32,
        env: &mut Value,
    ) -> Result<()> {
        self.lut = None;
        let post = e.gfx()?.srp.submitted.post.get(&camera).cloned();
        if let Some(post) = post {
            for (key, value) in post.env {
                env[key] = value;
            }
            self.lut = post.lut;
            return Ok(());
        }
        let hd = e.gfx()?.srp.hd_material_view;
        let (layer_type, volume_type, mask_field, anchor_field) = if hd {
            ("UnityEngine.Rendering.HighDefinition.HDAdditionalCameraData",
             "UnityEngine.Rendering.Volume", "volumeLayerMask", "volumeAnchorOverride")
        } else {
            ("UnityEngine.Rendering.PostProcessing.PostProcessLayer",
             "UnityEngine.Rendering.PostProcessing.PostProcessVolume", "volumeLayer", "volumeTrigger")
        };
        let w = e.world()?;
        let mut layer = None;
        for &id in &w.go(w.owner(camera)?)?.components {
            let o = w.obj(id)?;
            if let Kind::Script(s) = &o.kind
                && s.enabled
                && !s.destroying
                && vm.type_name(&o.ty)? == layer_type
            {
                layer = Some(o.wrapper.object());
                break;
            }
        }
        let Some(layer) = layer else { return Ok(()) };
        if !hd {
            let mode = vm.get_field(layer, "antialiasingMode")?.as_i32()?;
            env["temporal_aa"] = json!(mode == 3);
            if mode == 2 {
                let smaa = vm.get_field(layer, "subpixelMorphologicalAntialiasing")?;
                if smaa != Managed::Null {
                    env["smaa"] = json!(vm.get_field(smaa.as_object()?, "quality")?.as_i32()?);
                }
            }
        }
        let layers = vm.get_field(layer, mask_field)?;
        let mask = get_field(vm, &layers, "m_Mask")?.as_i32()? as u32;
        if mask == 0 {
            return Ok(());
        }
        let default_anchor = if hd { Some(w.transform_of(w.owner(camera)?)?) } else { None };
        let trigger = w
            .try_id(&vm.get_field(layer, anchor_field)?)
            .or(default_anchor)
            .map(|tr| w.world_position(tr))
            .transpose()?;
        if self.revision != Some((w.membership, hd)) {
            self.volumes.clear();
            for &id in &w.order {
                if let Some(o) = w.objects.get(&id)
                    && matches!(o.kind, Kind::Script(_))
                    && vm.type_name(&o.ty)? == volume_type
                {
                    self.volumes.push(id);
                }
            }
            self.revision = Some((w.membership, hd));
        }
        let mut profiles = Vec::new();
        for &id in &self.volumes {
            let o = w.obj(id)?;
            let Kind::Script(s) = &o.kind else { continue };
            let Some(go) = s.go else { continue };
            let owner = w.go(go)?;
            if !s.enabled
                || s.destroying
                || owner.scene == super::ASSET_SCENE
                || !w.active_in_hierarchy(go)
                || (1u32.checked_shl(owner.layer as u32).unwrap_or(0) & mask) == 0
            {
                continue;
            }
            let v = o.wrapper.object();
            let weight = vm.get_field(v, "weight")?.as_f32()?;
            if weight <= 0. {
                continue;
            }
            let local = vm.get_field(v, "isGlobal")?.as_i32()? == 0;
            if local && trigger.is_none() {
                continue;
            }
            let mut profile = vm.get_field(v, "m_InternalProfile")?;
            if profile == Managed::Null {
                profile = vm.get_field(v, "sharedProfile")?;
            }
            if profile == Managed::Null {
                continue;
            }
            profiles.push((
                vm.get_field(v, "priority")?.as_f32()?,
                profile.as_object()?,
                weight,
                if local {
                    Some((go, vm.get_field(v, "blendDistance")?.as_f32()?))
                } else {
                    None
                },
            ));
        }
        drop(w);
        profiles.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut stack = Stack::default();
        let mut exposure = HdExposure::default();
        for (_, profile, weight, local) in profiles {
            let t = match (local, trigger) {
                (Some((go, radius)), Some(p)) => blend_weight(
                    weight,
                    physics::volume_distance_squared(e, vm, go, p)?,
                    radius,
                ),
                _ => blend_weight(weight, 0., 0.),
            };
            if t > 0. {
                if hd {
                    exposure.profile(e, vm, profile, t)?;
                } else {
                    stack.profile(e, vm, profile, t)?;
                }
            }
        }
        if hd {
            let perfect_lens = e.gfx()?.srp.hd_perfect_lens;
            exposure.publish(env, perfect_lens);
            if exposure.sky_type == 1 && let Some(id) = exposure.cube
                && let Some(gain) = exposure.sky_gain(perfect_lens)
            {
                match self.hd_probe.read(e, id, exposure.rotation) {
                    Ok(coeff) => {
                        self.hd_probe_error = None;
                        env["diffuse_sh"] = json!(diffuse_sh(coeff.map(|c| c * gain)));
                    }
                    Err(err) if self.hd_probe_error != Some(id) => {
                        e.warn(format!("HDRI cubemap {id} ambient probe: {err:#}"));
                        self.hd_probe_error = Some(id);
                    }
                    Err(_) => {}
                }
            }
            return Ok(());
        }
        let deferred = stack.switches.get("ssr") == Some(&1)
            && super::props::get_num(e, camera, "m_RenderingPath", 1.)? as i32 == 3;
        self.apply_stack(&stack, deferred, env);
        Ok(())
    }

    fn apply_stack(&mut self, stack: &Stack, deferred: bool, env: &mut Value) {
        stack.publish(env);
        if stack.switches.get("grade") == Some(&1) && stack.switches.get("space") == Some(&0) {
            let amount = stack
                .scalars
                .get("lut_mix")
                .copied()
                .unwrap_or(1.)
                .clamp(0., 1.);
            self.lut = stack.lut.filter(|_| amount > 0.).map(|id| (id, amount));
        }
        if deferred && stack.switches.get("ssr") == Some(&1) {
            // ScreenSpaceReflectionsRenderer::.ctor and Render IL_0018..008b.
            // Presets override serialized iteration count and thickness. Only
            // Custom (7) consumes the corresponding individual parameters.
            let (steps, thickness) = match stack.switches.get("preset").copied().unwrap_or(2) {
                0 => (10, 32.),
                1 | 4 => (16, 32.),
                2 => (32, 16.),
                3 => (48, 8.),
                5 => (48, 16.),
                6 => (128, 12.),
                7 => (
                    stack
                        .switches
                        .get("iterations")
                        .copied()
                        .unwrap_or(16)
                        .clamp(4, 256),
                    stack
                        .scalars
                        .get("thickness")
                        .copied()
                        .unwrap_or(8.)
                        .clamp(0.001, 100.),
                ),
                _ => return,
            };
            env["reflections"] = json!({
                "max_distance":stack.scalars.get("march").copied().unwrap_or(100.).clamp(0.01,10000.),
                "thickness":thickness, "steps":steps
            });
        }
    }
}

// Each field interpolates independently. A disabled effect still contributes
// overrides, since a later volume may switch the accumulated effect back on.
#[derive(Default)]
struct Stack {
    switches: BTreeMap<&'static str, i32>,
    scalars: BTreeMap<&'static str, f32>,
    colors: BTreeMap<&'static str, Vec3>,
    center: Option<[f32; 2]>,
    lut: Option<i32>,
}

// HDRP 10.x uses VolumeParameter, not the older ParameterOverride layout.
// Blend only explicitly overridden values, in ascending volume priority.
#[derive(Default)]
struct HdExposure {
    mode: i32,
    fixed: f32,
    compensation: f32,
    post: f32,
    tone: i32,
    enabled: bool,
    sky_type: i32,
    cube: Option<i32>,
    rotation: f32,
    sky_mode: i32,
    sky_ev: f32,
    multiplier: Option<f32>,
    desired_lux: Option<f32>,
    upper_lux: Option<f32>,
}

impl HdExposure {
    fn sky_gain(&self, perfect_lens: bool) -> Option<f32> {
        // SkySettings.GetIntensityFromSettings uses EV100 with inverted sign.
        let gain = match self.sky_mode {
            0 => self.sky_ev.exp2() / if perfect_lens { 1. } else { 1.2 },
            1 => self.multiplier.unwrap_or(1.),
            2 => self.desired_lux.unwrap_or(20000.) / self.upper_lux.unwrap_or(1.).max(1e-5),
            _ => return None,
        };
        gain.is_finite().then_some(gain.max(0.))
    }

    fn profile(&mut self, e: &Engine, vm: &mut Runtime, profile: ObjectRef, t: f32) -> Result<()> {
        let list = vm.get_field(profile, "components")?;
        if list.is_null() {
            return Ok(());
        }
        for entry in vm.list_values(list.as_object()?)? {
            if entry.is_null() {
                continue;
            }
            let ty = vm.runtime_type(&entry)?;
            let name = vm.type_name(&ty)?;
            let Some(effect) = name.strip_prefix("UnityEngine.Rendering.HighDefinition.") else {
                continue;
            };
            let obj = entry.as_object()?;
            if vm.get_field(obj, "active")?.as_i32()? == 0 {
                continue;
            }
            let mut value = |key: &str| -> Result<Option<Managed>> {
                let p = vm.get_field(obj, key)?;
                if p.is_null() || vm.get_field(p.as_object()?, "m_OverrideState")?.as_i32()? == 0 {
                    return Ok(None);
                }
                Ok(Some(vm.get_field(p.as_object()?, "m_Value")?))
            };
            let blend = |dest: &mut f32, v: Option<Managed>| -> Result<()> {
                if let Some(v) = v {
                    let x = v.as_f32()?;
                    if x.is_finite() {
                        *dest += (x - *dest) * t;
                    }
                }
                Ok(())
            };
            match effect {
                "VisualEnvironment" => {
                    if let Some(v) = value("skyType")? {
                        self.sky_type = v.as_i32()?;
                    }
                }
                "HDRISky" => {
                    if let Some(v) = value("hdriSky")? {
                        self.cube = e.world()?.try_id(&v);
                    }
                    if let Some(v) = value("skyIntensityMode")? {
                        self.sky_mode = v.as_i32()?;
                    }
                    blend(&mut self.rotation, value("rotation")?)?;
                    blend(&mut self.sky_ev, value("exposure")?)?;
                    blend(self.multiplier.get_or_insert(1.), value("multiplier")?)?;
                    blend(self.desired_lux.get_or_insert(20000.), value("desiredLuxValue")?)?;
                    blend(self.upper_lux.get_or_insert(1.), value("upperHemisphereLuxValue")?)?;
                }
                "Exposure" => {
                    self.enabled = true;
                    if let Some(v) = value("mode")? {
                        self.mode = v.as_i32()?;
                    }
                    blend(&mut self.fixed, value("fixedExposure")?)?;
                    blend(&mut self.compensation, value("compensation")?)?;
                }
                "ColorAdjustments" => blend(&mut self.post, value("postExposure")?)?,
                "Tonemapping" => {
                    if let Some(v) = value("mode")? {
                        self.tone = v.as_i32()?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn publish(&self, env: &mut Value, perfect_lens: bool) {
        // Fixed exposure kernel: 1 / ((0.78/q) * 2^(EV100 - compensation)).
        // The renderer expects a multiplier expressed in stops.
        let mut stops = self.post;
        if self.enabled && self.mode == 0 {
            let scale = if perfect_lens { 1.0f32 } else { 1.2 };
            stops += self.compensation - self.fixed - scale.log2();
        }
        if stops.is_finite() && stops != 0. {
            env["exposure"] = json!(stops.clamp(-20., 20.));
        }
        if self.tone == 2 {
            env["tonemap"] = json!("aces_fitted");
        }
    }
}

#[test]
fn hd_sky_intensity_tracks_ev_multiplier_and_lux() {
    let mut hd = HdExposure { sky_ev: 6., ..Default::default() };
    assert_eq!(hd.sky_gain(true), Some(64.));
    assert_eq!(hd.sky_gain(false), Some(64. / 1.2));
    hd.sky_mode = 1;
    hd.multiplier = Some(0.5);
    assert_eq!(hd.sky_gain(true), Some(0.5));
    hd.sky_mode = 2;
    hd.desired_lux = Some(600.);
    hd.upper_lux = Some(20.);
    assert_eq!(hd.sky_gain(true), Some(30.));
}

#[test]
fn hd_fixed_exposure_respects_compensation_and_lens() {
    let mut hd = HdExposure { enabled: true, fixed: 7., compensation: 1., post: -0.5, tone: 2, ..Default::default() };
    let mut env = json!({});
    hd.publish(&mut env, false);
    let scale = (env["exposure"].as_f64().unwrap() + 6.5).exp2();
    assert!((scale - 1. / 1.2).abs() < 1e-6);
    assert_eq!(env["tonemap"], "aces_fitted");
    hd.publish(&mut env, true);
    assert_eq!(env["exposure"], -6.5);
    hd.mode = 1;
    hd.publish(&mut env, false);
    assert_eq!(env["exposure"], -0.5);
}

fn parameter(vm: &mut Runtime, settings: ObjectRef, name: &str) -> Result<Option<Managed>> {
    let p = vm.get_field(settings, name)?;
    if p == Managed::Null || vm.get_field(p.as_object()?, "overrideState")?.as_i32()? == 0 {
        return Ok(None);
    }
    Ok(Some(vm.get_field(p.as_object()?, "value")?))
}
impl Stack {
    fn profile(&mut self, e: &Engine, vm: &mut Runtime, profile: ObjectRef, t: f32) -> Result<()> {
        let list = vm.get_field(profile, "settings")?;
        if list == Managed::Null {
            return Ok(());
        }
        for entry in vm.list_values(list.as_object()?)? {
            if entry == Managed::Null {
                continue;
            }
            let ty = vm.runtime_type(&entry)?;
            let name = vm.type_name(&ty)?;
            let Some(effect) = name.strip_prefix(NS) else {
                continue;
            };
            let obj = entry.as_object()?;
            if vm.get_field(obj, "active")?.as_i32()? == 0 {
                continue;
            }
            macro_rules! switch {
                ($key:literal, $field:literal) => {
                    if let Some(v) = parameter(vm, obj, $field)? {
                        self.switches.insert($key, v.as_i32()?);
                    }
                };
            }
            macro_rules! scalar {
                ($key:literal, $field:literal, $d:expr) => {
                    if let Some(v) = parameter(vm, obj, $field)? {
                        let prev = self.scalars.entry($key).or_insert($d);
                        *prev += (v.as_f32()? - *prev) * t;
                    }
                };
            }
            macro_rules! color {
                ($key:literal, $field:literal, $d:expr) => {
                    if let Some(v) = parameter(vm, obj, $field)? {
                        let [r, g, b, _] = e.layouts.color(vm, &v)?;
                        let prev = self.colors.entry($key).or_insert($d);
                        *prev = prev.lerp(Vec3::new(r, g, b), t);
                    }
                };
            }
            match effect {
                "Bloom" => {
                    switch!("bloom", "enabled");
                    scalar!("gain", "intensity", 0.);
                    scalar!("threshold", "threshold", 1.);
                    scalar!("knee", "softKnee", 0.5);
                    scalar!("clamp", "clamp", 65472.);
                    color!("bloom", "color", Vec3::ONE);
                }
                "Vignette" => {
                    switch!("vignette", "enabled");
                    switch!("mode", "mode");
                    switch!("circle", "rounded");
                    color!("edge", "color", Vec3::ZERO);
                    scalar!("v", "intensity", 0.);
                    scalar!("smooth", "smoothness", 0.2);
                    scalar!("round", "roundness", 1.);
                    if let Some(v) = parameter(vm, obj, "center")? {
                        let prev = self.center.get_or_insert([0.5, 0.5]);
                        for (x, y) in prev.iter_mut().zip(e.layouts.vec2(vm, &v)?.to_array()) {
                            *x += (y - *x) * t;
                        }
                    }
                }
                "AmbientOcclusion" => {
                    switch!("ao", "enabled");
                    scalar!("ao", "intensity", 0.);
                }
                "DepthOfField" => {
                    switch!("dof", "enabled");
                    switch!("kernel", "kernelSize");
                    scalar!("focus", "focusDistance", 10.);
                    scalar!("aperture", "aperture", 5.6);
                    scalar!("focal", "focalLength", 50.);
                }
                "ScreenSpaceReflections" => {
                    switch!("ssr", "enabled");
                    switch!("preset", "preset");
                    switch!("iterations", "maximumIterationCount");
                    scalar!("march", "maximumMarchDistance", 100.);
                    scalar!("thickness", "thickness", 8.);
                }
                "ColorGrading" => {
                    if let Some(lut) = parameter(vm, obj, "ldrLut")? {
                        self.lut = e.world()?.try_id(&lut);
                    }
                    scalar!("lut_mix", "ldrLutContribution", 1.);
                    switch!("grade", "enabled");
                    switch!("space", "gradingMode");
                    switch!("tone", "tonemapper");
                    scalar!("ev", "postExposure", 0.);
                    scalar!("contrast", "contrast", 0.);
                    scalar!("saturation", "saturation", 0.);
                    scalar!("brightness", "brightness", 0.);
                    color!("filter", "colorFilter", Vec3::ONE);
                }
                "AutoExposure" => {
                    switch!("eye", "enabled");
                    scalar!("min", "minLuminance", 0.);
                    scalar!("max", "maxLuminance", 0.);
                    scalar!("key", "keyValue", 1.);
                    scalar!("up", "speedUp", 2.);
                    scalar!("down", "speedDown", 1.);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn publish(&self, env: &mut Value) {
        let on = |k: &str| self.switches.get(k).copied().unwrap_or(0) != 0;
        let val = |k: &str, d: f32| {
            self.scalars
                .get(k)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(d)
        };
        let rgb = |k: &str, default: Vec3| {
            self.colors
                .get(k)
                .copied()
                .unwrap_or(default)
                .to_array()
                .map(|x| project_color(x.max(0.), true).min(16.))
        };
        if on("bloom") && val("gain", 0.) > 0. {
            // BloomRenderer.Render IL_0357: intensity is logarithmic in tenths of a stop.
            let gain = (val("gain", 0.) / 10.).min(16.).exp2() - 1.;
            let threshold = project_color(val("threshold", 1.).max(0.), true).min(65504.);
            let knee = threshold * val("knee", 0.5).clamp(0., 1.);
            env["glow"] = json!({
                "gain":rgb("bloom",Vec3::ONE).map(|x|(x*gain).min(65504.)),
                "threshold":threshold, "knee":knee,
                "clamp":project_color(val("clamp",65472.).max(0.),true).min(65504.)
            });
        }
        if on("vignette") && !on("mode") && val("v", 0.) > 0. {
            // VignetteRenderer.Render IL_0081..0110, classic mode.
            env["vignette"] = json!({
                "center":self.center.unwrap_or([0.5;2]), "color":rgb("edge",Vec3::ZERO),
                "scale":val("v",0.).clamp(0.,1.)*3.,
                "exponent":6.-5.*val("round",1.).clamp(0.,1.),
                "power":val("smooth",0.2).clamp(0.01,1.)*5., "circular":on("circle")
            });
        }
        if on("ao") {
            env["ambient_occlusion"] = json!(val("ao", 0.).clamp(0., 4.));
        }
        if on("grade") {
            let mode = self.switches.get("space").copied().unwrap_or(1);
            if mode == 1 {
                env["exposure"] = json!(val("ev", 0.).clamp(-20., 20.));
                env["tonemap"] = json!(match self.switches.get("tone") {
                    Some(1) => "pbr_neutral",
                    Some(2) => "aces_fitted",
                    _ => "none",
                });
            }
            if mode == 0 || mode == 1 {
                let brightness = if mode == 0 {
                    1. + val("brightness", 0.) / 100.
                } else {
                    1.
                };
                env["grading"] = json!({
                    "contrast":(1.+val("contrast",0.)/100.).clamp(0.,4.),
                    "saturation":(1.+val("saturation",0.)/100.).clamp(0.,4.),
                    "color_filter":rgb("filter", Vec3::ONE).map(|x| (x*brightness).clamp(0.,16.))
                });
            }
        }
        if on("dof") {
            // Render IL_000e..008c. Film height is 24 mm scaled by height /
            // 1080, so converting the normalized lens coefficient to pixels
            // cancels height. The separate 5% cap uses actual target height.
            let f = val("focal", 50.).clamp(1., 300.) * 0.001;
            let focus = val("focus", 10.).max(f + 1e-4);
            let aperture = val("aperture", 5.6).clamp(0.05, 32.);
            let radius = (6 + 4 * self
                .switches
                .get("kernel")
                .copied()
                .unwrap_or(1)
                .clamp(0, 3)) as f32;
            let k = f * f * 1080. / (2. * 0.024 * aperture * (focus - f));
            env["thin_lens"] = json!([focus, k, radius]);
        }
        if on("eye") {
            let high = val("max", 0.).clamp(-24., 24.);
            env["auto_exposure"] = json!({
                "min_log2":val("min",0.).clamp(-24.,high), "max_log2":high,
                "speed_up":val("up",2.).clamp(0.,100.), "speed_down":val("down",1.).clamp(0.,100.),
                "compensation":val("key",1.).max(1e-6).log2().clamp(-20.,20.)
            });
        }
    }
}

pub(super) fn fog(fields: &crate::managed::Fields, linear: bool, env: &mut Value) {
    if !fields.bool("m_Fog").unwrap_or(false) {
        return;
    }
    let model = match fields.int("m_FogMode").unwrap_or(3) {
        1 => "linear_view_depth",
        2 => "exponential_view_depth",
        3 => "gaussian_view_depth",
        _ => return,
    };
    let start = fields
        .float("m_LinearFogStart")
        .unwrap_or(0.)
        .clamp(0., 1e6);
    let end = fields
        .float("m_LinearFogEnd")
        .unwrap_or(300.)
        .clamp(0., 1e6);
    if model == "linear_view_depth" && end <= start {
        return;
    }
    let color = fields
        .components("m_FogColor")
        .filter(|v| v.len() >= 3)
        .unwrap_or_else(|| vec![0.5; 3]);
    env["fog"] = json!({
        "model":model, "color":([color[0],color[1],color[2]].map(|x| project_color(x.max(0.),linear).min(1000.))),
        "start_distance":if model == "linear_view_depth" {start} else {0.},
        "end_distance":end, "height_falloff":0., "density":fields.float("m_FogDensity").unwrap_or(0.01).clamp(0.,100.)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session, world::Script};

    #[test]
    fn local_falloff_is_squared_and_clamped() {
        assert_eq!(blend_weight(0.8, 1., 2.), 0.6);
        assert_eq!(blend_weight(2., 0., 0.), 1.);
        assert_eq!(blend_weight(1., 4., 2.), 0.);
        assert_eq!(blend_weight(1., f32::INFINITY, 2.), 0.);
    }

    #[test]
    fn render_settings_fog_is_opt_in_and_respects_project_space() -> Result<()> {
        use crate::managed::{Fields, Value as F};
        for (m, expected) in [
            (1, "linear_view_depth"),
            (2, "exponential_view_depth"),
            (3, "gaussian_view_depth"),
        ] {
            let mut f = Fields(vec![
                ("m_FogMode".into(), F::Int(m)),
                ("m_FogColor".into(), F::Floats(vec![0.5, 0., 1., 1.])),
                ("m_LinearFogStart".into(), F::Float(12.)),
                ("m_LinearFogEnd".into(), F::Float(30.)),
            ]);
            let mut env = json!({});
            fog(&f, true, &mut env);
            assert!(env.get("fog").is_none());
            f.0.push(("m_Fog".into(), F::Bool(true)));
            fog(&f, true, &mut env);
            assert_eq!(env["fog"]["model"], expected);
            assert_eq!(env["fog"]["start_distance"], if m == 1 { 12. } else { 0. });
            let scene: crysirror_scene::view::Environment = serde_json::from_value(env)?;
            scene.validate()?;
            assert!((scene.fog.unwrap().color[0] - 0.21404).abs() < 1e-4);
        }
        Ok(())
    }

    #[test]
    fn stack_maps_hdr_curves_and_preserves_unconfigured_defaults() -> Result<()> {
        let mut s = Stack::default();
        let mut env = json!({"bloom":0.,"tonemap":"none","ambient_occlusion":0.});
        s.publish(&mut env);
        assert!(env.get("glow").is_none());
        s.switches.extend([
            ("bloom", 1),
            ("vignette", 1),
            ("eye", 1),
            ("grade", 1),
            ("tone", 2),
            ("ao", 1),
            ("dof", 1),
        ]);
        s.scalars.extend([
            ("gain", 10.),
            ("ev", 1.5),
            ("threshold", 0.5),
            ("ao", 0.8),
            ("v", 0.25),
            ("key", 0.5),
            ("contrast", 30.),
            ("focus", 7.),
            ("focal", 129.),
            ("aperture", 19.),
        ]);
        s.publish(&mut env);
        let scene: crysirror_scene::view::Environment = serde_json::from_value(env)?;
        scene.validate()?;
        assert_eq!(scene.glow.unwrap().gain, [1.; 3]);
        assert!((scene.glow.unwrap().threshold - 0.21404).abs() < 1e-4);
        assert_eq!(scene.vignette.unwrap().scale, 0.75);
        let [focus, k, cap] = scene.thin_lens.unwrap();
        assert_eq!((focus, cap), (7., 10.));
        assert!((k - 2.86806).abs() < 1e-4);
        assert!(scene.depth_of_field.is_none());
        assert_eq!(scene.exposure, 1.5);
        assert_eq!(scene.ambient_occlusion, 0.8);
        assert_eq!(scene.auto_exposure.unwrap().compensation, -1.);
        assert_eq!(scene.grading.unwrap().contrast, 1.3);
        assert_eq!(scene.tonemap, crysirror_scene::view::Tonemap::AcesFitted);
        Ok(())
    }

    #[test]
    fn reflections_respect_camera_path_and_preset_overrides() {
        let mut stack = Stack::default();
        stack
            .switches
            .extend([("ssr", 1), ("preset", 5), ("iterations", 21)]);
        stack.scalars.insert("thickness", 2.5);
        let mut env = json!({});
        let mut registry = Registry::default();
        registry.apply_stack(&stack, false, &mut env);
        assert!(env.get("reflections").is_none());
        registry.apply_stack(&stack, true, &mut env);
        assert_eq!(env["reflections"]["steps"], 48);
        assert_eq!(env["reflections"]["thickness"], 16.);
        stack.switches.insert("preset", 7);
        registry.apply_stack(&stack, true, &mut env);
        assert_eq!(env["reflections"]["steps"], 21);
        assert_eq!(env["reflections"]["thickness"], 2.5);
    }

    // Decode only the serialized profile. No scene, Assembly-CSharp or player loop.
    #[test]
    #[ignore = "requires original AI-Syoujyo 2018.2.21f1 data"]
    fn serialized_title_profile_restores_camera_parameters() -> Result<()> {
        use crate::native::{assets::Source, loader};
        use anyhow::Context;
        let modules = std::path::PathBuf::from(
            std::env::var_os("UNITY_MODULES_2018").context("UNITY_MODULES_2018")?,
        );
        let e = session::empty_engine("2018.2.21f1", [640, 480]);
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "UnityEngine.CoreModule.dll",
            "UnityEngine.PhysicsModule.dll",
            "Unity.Postprocessing.Runtime.dll",
        ] {
            vm.load_assembly(&std::fs::read(modules.join(name))?)?;
        }
        bind::install(&mut vm, &e);
        session::mount_test_assets(&e, &modules, "serialized-profile")?;
        let file = e.files()?.player_file("level3")?;
        let data = e.files()?.decode(Source { file, path_id: 292 })?;
        assert_eq!(data.bool("isGlobal"), Some(true));
        assert_eq!(data.float("weight"), Some(1.));
        let p = loader::load_pptr(
            &e,
            &mut vm,
            file,
            data.pptr("sharedProfile").context("volume profile")?,
        )?;
        let mut stack = Stack::default();
        stack.profile(&e, &mut vm, p.as_object()?, 1.)?;
        let mut env = json!({});
        let camera = e.files()?.decode(Source { file, path_id: 91 })?;
        assert_eq!(camera.int("m_RenderingPath"), Some(3));
        let mut reg = Registry::default();
        reg.apply_stack(&stack, camera.int("m_RenderingPath") == Some(3), &mut env);
        eprintln!("serialized profile: {env}");
        let scene: crysirror_scene::view::Environment = serde_json::from_value(env.clone())?;
        scene.validate()?;
        let ssr = scene.reflections.unwrap();
        assert_eq!(
            (ssr.steps, ssr.thickness, ssr.max_distance),
            (48, 16., 590.)
        );
        assert_eq!(scene.grading.unwrap().contrast, 1.4);
        assert_eq!(stack.scalars["gain"], 0.3);
        assert_eq!(stack.scalars["threshold"], 0.66);
        assert_eq!(stack.scalars["ao"], 0.2);
        assert_eq!(stack.scalars["focus"], 7.);
        assert_eq!(stack.scalars["focal"], 129.);
        assert_eq!(stack.scalars["v"], 0.35);
        assert_eq!(stack.switches["space"], 0);
        assert!(env.get("auto_exposure").is_none());
        let lut =
            bind::material::pixels(&e, reg.lut.context("LDR lookup")?.0)?.context("LUT pixels")?;
        assert_eq!((lut.width, lut.height), (1024, 32));
        assert_eq!(&lut.rgba[..4], &[0, 250, 0, 255]);
        let mid = 4 * (15 * 1024 + 16 * 32 + 16);
        assert_eq!(&lut.rgba[mid..mid + 4], &[116, 115, 119, 255]);
        Ok(())
    }

    // Construct the real package's classes, without launching a project or
    // initializing Unity's own command-buffer renderer.
    #[test]
    #[ignore = "requires 2018.2 CoreModule and Unity.Postprocessing.Runtime"]
    fn managed_camera_volumes_follow_live_overrides() -> Result<()> {
        let dir = std::path::PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "UnityEngine.CoreModule.dll",
            "UnityEngine.PhysicsModule.dll",
            "Unity.Postprocessing.Runtime.dll",
        ] {
            vm.load_assembly(&std::fs::read(dir.join(name))?)?;
        }
        let e = session::empty_engine("2018.2.21f1", [640, 480]);
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Camera", "Camera.unity", 0);
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "View", false)?;
        let cam = e.managed_type(&vm, "UnityEngine.Camera")?;
        let camera = bind::core::add_component(&e, &mut vm, go, &cam)?;
        let mut registry = Registry::default();
        let attach = |vm: &mut Runtime, name: &str| -> Result<ObjectRef> {
            let ty = e.managed_type(vm, &format!("{NS}{name}"))?;
            let obj = vm.new_object(&ty)?;
            let mut w = e.world()?;
            let id = w.allocate_id(false);
            w.insert(
                vm,
                id,
                obj,
                114,
                ty,
                name.into(),
                Kind::Script(Script {
                    go: Some(go),
                    enabled: true,
                    ..Default::default()
                }),
            )?;
            w.go_mut(go)?.components.push(id);
            Ok(obj)
        };
        let layer = attach(&mut vm, "PostProcessLayer")?;
        let mask = |vm: &mut Runtime, n: i32| -> Result<()> {
            let mut value = vm.get_field(layer, "volumeLayer")?;
            let Managed::Struct(s) = &mut value else {
                anyhow::bail!("LayerMask is not a struct")
            };
            for (_, v) in s.fields.iter_mut() {
                *v = Managed::I32(n);
            }
            vm.set_field(layer, "volumeLayer", value)?;
            Ok(())
        };
        mask(&mut vm, 1)?;
        vm.set_field(layer, "antialiasingMode", Managed::I32(3))?;
        let profile = |vm: &mut Runtime, gain: f32| -> Result<(ObjectRef, ObjectRef)> {
            let create = |vm: &mut Runtime, name: &str| -> Result<ObjectRef> {
                let ty = e.managed_type(vm, &format!("{NS}{name}"))?;
                Ok(vm.new_object(&ty)?)
            };
            let p = create(vm, "PostProcessProfile")?;
            let b = create(vm, "Bloom")?;
            vm.set_field(b, "active", Managed::I32(1))?;
            let enabled = create(vm, "BoolParameter")?;
            let intensity = create(vm, "FloatParameter")?;
            for param in [enabled, intensity] {
                vm.set_field(param, "overrideState", Managed::I32(1))?;
            }
            vm.set_field(enabled, "value", Managed::I32(1))?;
            vm.set_field(intensity, "value", Managed::F32(gain))?;
            vm.set_field(b, "enabled", Managed::Object(enabled))?;
            vm.set_field(b, "intensity", Managed::Object(intensity))?;
            let mut ty = vm.builtin("System.Collections.Generic.List`1");
            ty.generic_args =
                vec![e.managed_type(vm, &format!("{NS}PostProcessEffectSettings"))?].into();
            let settings = vm.new_list(&ty, vec![Managed::Object(b)])?;
            vm.set_field(p, "settings", Managed::Object(settings))?;
            Ok((p, intensity))
        };
        let volume =
            |vm: &mut Runtime, priority: f32, gain: f32, weight: f32| -> Result<ObjectRef> {
                let v = attach(vm, "PostProcessVolume")?;
                let (p, _) = profile(vm, gain)?;
                vm.set_field(v, "weight", Managed::F32(weight))?;
                vm.set_field(v, "priority", Managed::F32(priority))?;
                vm.set_field(v, "sharedProfile", Managed::Object(p))?;
                vm.set_field(v, "isGlobal", Managed::I32(1))?;
                Ok(v)
            };
        let high = volume(&mut vm, 2., 16., 0.5)?;
        let shot = |reg: &mut Registry, vm: &mut Runtime| -> Result<Value> {
            let mut v = json!({});
            reg.apply(&e, vm, camera, &mut v)?;
            Ok(v)
        };
        let a = shot(&mut registry, &mut vm)?;
        assert_eq!(a["temporal_aa"], true);
        assert!(a.get("smaa").is_none());
        let aa = vm.new_object(&e.managed_type(&vm, &format!("{NS}SubpixelMorphologicalAntialiasing"))?)?;
        vm.set_field(layer, "subpixelMorphologicalAntialiasing", Managed::Object(aa))?;
        vm.set_field(layer, "antialiasingMode", Managed::I32(2))?;
        for quality in 0..=2 {
            vm.set_field(aa, "quality", Managed::I32(quality))?;
            let sampled = shot(&mut registry, &mut vm)?;
            assert_eq!(sampled["temporal_aa"], false);
            assert_eq!(sampled["smaa"], quality);
        }
        vm.set_field(layer, "antialiasingMode", Managed::I32(0))?;
        assert!(shot(&mut registry, &mut vm)?.get("smaa").is_none());
        assert!((a["glow"]["gain"][0].as_f64().unwrap() - (0.8f64.exp2() - 1.)).abs() < 1e-5);
        volume(&mut vm, -1., 4., 1.)?;
        assert_eq!(shot(&mut registry, &mut vm)?["glow"]["gain"][0], 1.);
        let (p, i) = profile(&mut vm, 36.)?;
        vm.set_field(high, "m_InternalProfile", Managed::Object(p))?;
        assert_eq!(shot(&mut registry, &mut vm)?["glow"]["gain"][0], 3.);
        vm.set_field(i, "overrideState", Managed::I32(0))?;
        let expected = 0.4f64.exp2() - 1.;
        assert!(
            (shot(&mut registry, &mut vm)?["glow"]["gain"][0]
                .as_f64()
                .unwrap()
                - expected)
                .abs()
                < 1e-5
        );
        mask(&mut vm, 2)?;
        assert!(shot(&mut registry, &mut vm)?.get("glow").is_none());
        Ok(())
    }
}

/// Unity SH stores premultiplied diffuse radiance in channel-major order.
/// The shared renderer evaluates irradiance, mirrors Z and divides by pi.
pub(super) fn irradiance(fields: &crate::managed::Fields, linear: bool) -> Option<[[f32; 3]; 9]> {
    ambient_coefficients(fields,linear).map(diffuse_sh)
}

pub(super) fn diffuse_sh(coeff:[f32;27])->[[f32;3];9] {
    std::array::from_fn(|i| {
        let sign = if matches!(i, 2 | 5 | 7) { -1. } else { 1. };
        std::array::from_fn(|c| coeff[c * 9 + i] * sign * std::f32::consts::PI)
    })
}

pub(crate) fn ambient_coefficients(
    fields: &crate::managed::Fields,
    linear: bool,
) -> Option<[f32; 27]> {
    let mut coeff = [0.; 27];
    match fields.int("m_AmbientMode").unwrap_or(0) {
        1 => {
            let intensity = fields.float("m_AmbientIntensity").unwrap_or(1.) as f32;
            let c = |key: &str| {
                let values = fields.components(key)?;
                let rgb: [f32; 3] = values.get(..3)?.try_into().ok()?;
                Some(rgb.map(|x| project_color(x, linear) * intensity))
            };
            let sky = c("m_AmbientSkyColor")?;
            let equator = c("m_AmbientEquatorColor")?;
            let ground = c("m_AmbientGroundColor")?;
            // Fit all three authored colours, using y² = 1/3 - (3z²-1)/6 - (x²-y²)/2.
            for ch in 0..3 {
                let curvature = (sky[ch] + ground[ch]) * 0.5 - equator[ch];
                let s = &mut coeff[ch * 9..];
                s[0] = equator[ch] + curvature / 3.;
                s[1] = (sky[ch] - ground[ch]) * 0.5;
                s[6] = -curvature / 6.;
                s[8] = -curvature * 0.5;
            }
        }
        0 | 4 => {
            let probe = fields.fields("m_AmbientProbe")?;
            for (i, x) in coeff.iter_mut().enumerate() {
                *x = probe
                    .float(&format!("sh[{i:2}]"))
                    .or_else(|| probe.float(&format!("sh[{i}]")))? as f32;
            }
        }
        _ => return None,
    }
    coeff
        .iter()
        .all(|v| v.is_finite() && v.abs() < 20000.)
        .then_some(coeff)
}
