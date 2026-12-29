// SPDX-License-Identifier: MPL-2.0
//! Post effects of the Universal Render Pipeline. Its own volume manager
//! blends the volumes of each camera; this reads the blended stack while that
//! camera's commands are submitted. The formulas follow `PostProcessPass`.
use super::{Engine, Kind, Result, Runtime, Value, json, project_color};
use crysirror_dotnet::clr::{ObjectRef, Value as Managed};
use glam::Vec3;

const NS: &str = "UnityEngine.Rendering.Universal.";
const MANAGER: &str = "UnityEngine.Rendering.VolumeManager";

/// Environment entries and the user lookup table of one camera.
#[derive(Clone, Debug)]
pub(crate) struct Post {
    pub(crate) env: serde_json::Map<String, Value>,
    pub(super) lut: Option<(i32, f32)>,
}

fn enabled(e: &Engine, vm: &mut Runtime, camera: i32) -> Result<bool> {
    let data = {
        let w = e.world()?;
        let mut data = None;
        for &id in &w.go(w.owner(camera)?)?.components {
            let o = w.obj(id)?;
            if matches!(o.kind, Kind::Script(_)) && vm.type_name(&o.ty)? == "UnityEngine.Rendering.Universal.UniversalAdditionalCameraData" {
                data = Some(o.wrapper.object());
                break;
            }
        }
        data
    };
    let Some(data) = data else { return Ok(false) };
    Ok(vm.get_field(data, "m_RenderPostProcessing")?.as_i32()? != 0)
}

struct Component<'a> {
    e: &'a Engine,
    object: ObjectRef,
}
impl Component<'_> {
    fn value(&self, vm: &mut Runtime, name: &str) -> Result<Managed> {
        let p = vm.get_field(self.object, name)?;
        Ok(vm.get_field(p.as_object()?, "m_Value")?)
    }
    fn float(&self, vm: &mut Runtime, name: &str) -> Result<f32> {
        let v = self.value(vm, name)?.as_f32()?;
        Ok(if v.is_finite() { v } else { 0. })
    }
    fn int(&self, vm: &mut Runtime, name: &str) -> Result<i32> {
        Ok(self.value(vm, name)?.as_i32()?)
    }
    /// The linear value of a colour, which profiles keep gamma encoded.
    fn color(&self, vm: &mut Runtime, name: &str) -> Result<Vec3> {
        let v = self.value(vm, name)?;
        let [r, g, b, _] = self.e.layouts.color(vm, &v)?;
        Ok(Vec3::from_array([r, g, b].map(|x| project_color(x.max(0.), true).min(65504.))))
    }
}

/// The post effects of `camera`, or nothing when it renders without them.
pub(crate) fn capture(e: &Engine, vm: &mut Runtime, camera: i32) -> Result<Option<Post>> {
    let Some(ty) = e.managed_type_if_loaded(vm, MANAGER)? else { return Ok(None) };
    if !enabled(e, vm, camera)? {
        return Ok(None);
    }
    let Some(manager) = vm.invoke_static(ty.assembly, MANAGER, "get_instance", &[])?.filter(|m| !m.is_null()) else { return Ok(None) };
    let stack = vm.get_field(manager.as_object()?, "<stack>k__BackingField")?;
    if stack.is_null() {
        return Ok(None);
    }
    let components = vm.get_field(stack.as_object()?, "components")?;
    let mut post = Post { env: Default::default(), lut: None };
    for (_, value) in vm.dictionary_pairs(components.as_object()?)? {
        if value.is_null() {
            continue;
        }
        let ty = vm.runtime_type(&value)?;
        let name = vm.type_name(&ty)?;
        let Some(effect) = name.strip_prefix(NS) else { continue };
        let c = Component { e, object: value.as_object()? };
        read(&mut post, vm, effect, &c)?;
    }
    Ok(Some(post))
}

fn read(post: &mut Post, vm: &mut Runtime, effect: &str, c: &Component) -> Result<()> {
    let env = &mut post.env;
    match effect {
        "Bloom" => {
            let intensity = c.float(vm, "intensity")?;
            if intensity <= 0. {
                return Ok(());
            }
            let threshold = project_color(c.float(vm, "threshold")?.max(0.), true).min(65504.);
            let tint = c.color(vm, "tint")?;
            let luma = tint.dot(Vec3::new(0.2126729, 0.7151522, 0.0721750));
            let tint = if luma > 0. { tint / luma } else { Vec3::ONE };
            env.insert("glow".into(), json!({
                "gain":(tint * intensity).to_array().map(|x| x.clamp(0., 65504.)),
                "threshold":threshold, "knee":threshold * 0.5,
                "clamp":c.float(vm, "clamp")?.clamp(0., 65504.),
                "scatter":0.05 + 0.9 * c.float(vm, "scatter")?.clamp(0., 1.)
            }));
        }
        "Tonemapping" => {
            env.insert("tonemap".into(), json!(match c.int(vm, "mode")? {
                1 => "pbr_neutral",
                2 => "aces_fitted",
                _ => "none",
            }));
        }
        "ColorAdjustments" => {
            env.insert("exposure".into(), json!(c.float(vm, "postExposure")?.clamp(-20., 20.)));
            env.insert("grading".into(), json!({
                "contrast":(1. + c.float(vm, "contrast")? / 100.).clamp(0., 4.),
                "saturation":(1. + c.float(vm, "saturation")? / 100.).clamp(0., 4.),
                "color_filter":c.color(vm, "colorFilter")?.to_array().map(|x| x.min(16.))
            }));
        }
        "Vignette" => {
            let intensity = c.float(vm, "intensity")?.clamp(0., 1.);
            if intensity > 0. {
                let center = c.value(vm, "center")?;
                env.insert("vignette".into(), json!({
                    "center":c.e.layouts.vec2(vm, &center)?.to_array(), "color":c.color(vm, "color")?.to_array(),
                    "scale":intensity * 3., "exponent":1.,
                    "power":c.float(vm, "smoothness")?.clamp(0.01, 1.) * 5.,
                    "circular":c.int(vm, "rounded")? != 0
                }));
            }
        }
        // Mode 2 is the bokeh blur, whose circle reaches 14 pixels.
        "DepthOfField" if c.int(vm, "mode")? == 2 => {
            let length = c.float(vm, "focalLength")?.clamp(1., 300.);
            let metres = length / 1000.;
            let focus = c.float(vm, "focusDistance")?.max(metres + 1e-4);
            let aperture = length / c.float(vm, "aperture")?.clamp(1., 32.);
            env.insert("thin_lens".into(), json!([focus, 14. * aperture * metres / (focus - metres), 14.]));
        }
        "ColorLookup" => {
            let amount = c.float(vm, "contribution")?.clamp(0., 1.);
            let texture = c.value(vm, "texture")?;
            post.lut = c.e.world()?.try_id(&texture).filter(|_| amount > 0.).map(|id| (id, amount));
        }
        _ => {}
    }
    Ok(())
}
