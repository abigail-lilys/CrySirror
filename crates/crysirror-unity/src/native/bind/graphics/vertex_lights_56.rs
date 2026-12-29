// SPDX-License-Identifier: MPL-2.0
//! Legacy Unity 5.6 Win64 Graphics.SetupVertexLights, separate from the
//! automatic ForwardBase packed point-light selection.
use crate::native::{
    Engine, R, Shared,
    bind::{auto, on, props},
    host,
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec3, Vec4};

const LIGHTS: usize = 8;
const POSITION: &str = "unity_LightPosition";
const COLOR: &str = "unity_LightColor";
const ATTEN: &str = "unity_LightAtten";
const SPOT: &str = "unity_SpotDirection";
const AMBIENT: &str = "glstate_lightmodel_ambient";
const SETTINGS: &str = "UnityEngine.Rendering.GraphicsSettings";

fn exact(e: &Engine) -> bool {
    e.build_target == Some(19) && matches!(e.unity_version.as_str(), "5.6.2f1" | "5.6.7f1")
}

pub(in crate::native::bind) fn default_vector(e: &Engine, property: &str) -> Vec4 {
    if exact(e)
        && property
            .strip_prefix(POSITION)
            .is_some_and(|i| i.len() == 1 && i.as_bytes()[0].wrapping_sub(b'0') < LIGHTS as u8)
    {
        Vec4::X
    } else {
        Vec4::ZERO
    }
}

fn color(value: Option<&crate::managed::Value>, fallback: Vec4) -> Vec4 {
    let Some(c) = props::floats(value, 3).filter(|x| x.len() >= 3) else {
        return fallback;
    };
    Vec4::new(c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.))
}

fn gamma_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else if c < 1. {
        ((c + 0.055) / 1.055).powf(2.4)
    } else {
        c.powf(2.2)
    }
}

fn convert(color: Vec4, intensity: f32, linear: bool, linear_intensity: bool) -> Vec4 {
    if !linear {
        return color * intensity;
    }
    let gamma = |x: Vec3| Vec3::from_array(x.to_array().map(gamma_to_linear));
    let c = if linear_intensity {
        gamma(color.truncate()) * intensity
    } else {
        gamma(color.truncate() * intensity)
    };
    c.extend(color.w * intensity)
}

struct Light {
    position: Vec4,
    color: Vec4,
    atten: Vec4,
    spot: Vec4,
}

fn rows(
    e: &Engine,
    vm: &Runtime,
    array: &Value,
    view: Mat4,
    linear: bool,
    linear_intensity: bool,
    use_temperature: bool,
) -> R<Vec<Light>> {
    if array.is_null() {
        return Ok(Vec::new());
    }
    let values = vm.array_values(array)?;
    let world = e.world()?;
    let mut out = Vec::with_capacity(LIGHTS);
    for v in values {
        if v.is_null() {
            continue;
        }
        let Some(id) = world.try_id(&v) else { continue };
        let obj = world.obj(id)?;
        let Kind::Component(c) = &obj.kind else {
            return Err(host("vertex light is not a component"));
        };
        if obj.class != 108 {
            return Err(host("vertex light is not a Light"));
        }
        let f = &c.fields;
        if use_temperature && f.bool("m_UseColorTemperature").unwrap_or(false) {
            return Err(host(
                "legacy vertex light color temperature is not supported",
            ));
        }
        let t = world.transform_of(c.go)?;
        let kind = f.int("m_Type").unwrap_or(2);
        let forward = world.world_rotation(t)? * Vec3::Z;
        let position = if kind == 1 {
            view * (-forward).extend(0.)
        } else {
            view * world.world_position(t)?.extend(1.)
        }
        .truncate()
        .extend(if kind == 1 { 0. } else { 1. });
        let intensity = f.float("m_Intensity").unwrap_or(1.) as f32;
        let color = convert(
            color(f.get("m_Color"), Vec4::ONE),
            intensity,
            linear,
            linear_intensity,
        );
        let radius = f.float("m_Range").unwrap_or(10.) as f32;
        let r2 = radius * radius;
        let (outer, inv_transition) = if kind == 0 {
            let half = (f.float("m_SpotAngle").unwrap_or(30.) as f32).to_radians() * 0.5;
            let outer = half.cos();
            let width = (half * 0.5).cos() - outer;
            (outer, if width > 0. { 1. / width } else { 1. })
        } else {
            (-1., 1.)
        };
        let atten = Vec4::new(
            outer,
            inv_transition,
            if kind == 1 || r2 == 0. { 0. } else { 25. / r2 },
            r2,
        );
        let spot = if kind == 0 {
            view.transform_vector3(-forward).extend(0.)
        } else {
            Vec4::Z
        };
        out.push(Light {
            position,
            color,
            atten,
            spot,
        });
        if out.len() == LIGHTS {
            break;
        }
    }
    Ok(out)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let standalone = (2..=5).contains(&super::super::generated_wrappers::release(&e.unity_version));
    if !standalone && (!exact(e) || !crate::player_objects::original_windows_mono56(vm, &e.unity_version)) {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Graphics",
        &["SetupVertexLights"],
        1,
        true,
        |e, vm, a| {
            let linear = e.settings()?.quality.color_space == 1;
            let view = e.gfx()?.gl.model_view;
            let (gfx_setting, _) = auto::static_fields(e, SETTINGS)?;
            let use_temperature = gfx_setting
                .bool("m_LightsUseColorTemperature")
                .unwrap_or(false);
            let linear_intensity = gfx_setting
                .bool("m_LightsUseLinearIntensity")
                .unwrap_or(false);
            let lights = rows(
                e,
                vm,
                &a[0],
                view,
                linear,
                linear_intensity,
                use_temperature,
            )?;
            let (rs, _) = auto::static_fields(e, "UnityEngine.RenderSettings")?;
            let ambient = convert(
                color(
                    rs.get("m_AmbientSkyColor").or_else(|| rs.get("m_AmbientLight")),
                    Vec4::new(0.212, 0.227, 0.259, 1.),
                ),
                1.,
                linear,
                false,
            ) * 0.5;
            let mut g = e.gfx()?;
            g.global_vectors.insert(AMBIENT.to_owned(), ambient);
            for i in 0..LIGHTS {
                if let Some(l) = lights.get(i) {
                    g.global_vectors
                        .insert(format!("{POSITION}{i}"), l.position);
                    g.global_vectors.insert(format!("{COLOR}{i}"), l.color);
                    g.global_vectors.insert(format!("{ATTEN}{i}"), l.atten);
                    g.global_vectors.insert(format!("{SPOT}{i}"), l.spot);
                } else {
                    // Native clears only position/color for unused entries.
                    g.global_vectors.insert(format!("{POSITION}{i}"), Vec4::Z);
                    g.global_vectors.insert(format!("{COLOR}{i}"), Vec4::ZERO);
                }
            }
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests;
