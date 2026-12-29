// SPDX-License-Identifier: MPL-2.0
//! Environment and blended forward probe inputs for forward programs.
use super::*;
use crate::native::{bind::auto, world::Kind};
use crysirror_dotnet::clr::Runtime;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sample {
    pub texture: Option<i32>,
    pub probe: Option<i32>,
    intensity: f32,
    projection: Option<(Vec3, Vec3, Vec3)>,
}
impl Default for Sample {
    fn default() -> Self {
        Self {
            texture: None,
            probe: None,
            intensity: 1.,
            projection: None,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Blend {
    pub first: Sample,
    pub second: Sample,
    pub weight: f32,
}
impl Default for Blend {
    fn default() -> Self {
        Self::single(Sample::default())
    }
}
impl Blend {
    fn single(first: Sample) -> Self {
        Self {
            first,
            second: first,
            weight: 1.,
        }
    }

    pub(super) fn uniform(self, name: &str) -> Option<Value> {
        let (sample, suffix) = if let Some(s) = name.strip_prefix("unity_SpecCube0") {
            (self.first, s)
        } else {
            (self.second, name.strip_prefix("unity_SpecCube1")?)
        };
        let (pos, min, max) = sample.projection.unwrap_or_default();
        Some(Value::V(match suffix {
            "_HDR" => Vec4::new(sample.intensity, 1., 0., 0.),
            "_ProbePosition" => pos.extend(if sample.projection.is_some() { 1. } else { 0. }),
            "_BoxMin" => min.extend(self.weight),
            "_BoxMax" => max.extend(0.),
            _ => return None,
        }))
    }
    pub(super) fn binding(self, name: &str) -> Option<i32> {
        match name {
            "unity_SpecCube0" | "_GlossyEnvironmentCubeMap" => self.first.texture,
            "unity_SpecCube1" => self.second.texture,
            _ => None,
        }
    }
}
struct Local {
    center: Vec3,
    extent: Vec3,
    importance: i64,
    sample: Sample,
}
#[derive(Default)]
pub(crate) struct Reflections {
    pub environment: Sample,
    local: Vec<Local>,
}

fn settings_cube(fields: &crate::managed::Fields) -> Option<crate::PPtr> {
    let key = if fields.int("m_DefaultReflectionMode") == Some(1) {
        "m_CustomReflection"
    } else {
        "m_GeneratedSkyboxReflection"
    };
    fields.pptr(key).filter(|p| !p.is_null())
}

impl Reflections {
    pub(crate) fn read(e: &Engine, vm: &mut Runtime) -> Result<Self> {
        let (settings, file) = auto::static_fields(e, "UnityEngine.RenderSettings")?;
        let value = props::resolve_pointer(e, vm, file, settings_cube(&settings))?;
        let mut texture = e.world()?.try_id(&value);
        // When no generated reflection was serialized, a cubemap sky can
        // supply its source mip chain. It hasn't been convolved by Unity.
        if texture.is_none() && settings.int("m_DefaultReflectionMode") != Some(1) {
            let value = props::resolve_pointer(e, vm, file, settings.pptr("m_SkyboxMaterial"))?;
            let mat = e.world()?.try_id(&value);
            if let Some(id) = mat {
                let sky = material::material(e, vm, id)?;
                let w = e.world()?;
                texture = sky
                    .textures
                    .get("_Tex")
                    .and_then(|t| t.texture)
                    .filter(|id| w.obj(*id).is_ok_and(|o| o.class == 89));
            }
        }
        let environment = Sample {
            texture,
            probe: None,
            intensity: settings
                .float("m_ReflectionIntensity")
                .unwrap_or(1.)
                .max(0.) as f32,
            projection: None,
        };
        let ids = e.world()?.component_ids(215).to_vec();
        let mut local = Vec::new();
        for id in ids {
            let transform = {
                let w = e.world()?;
                let Kind::Component(c) = &w.obj(id)?.kind else {
                    continue;
                };
                if !c.enabled || !w.active_in_hierarchy(c.go) {
                    continue;
                }
                w.world_matrix(w.transform_of(c.go)?)?
            };
            let (f, file) = props::component_fields(e, id)?;
            let key = match f.int("m_Mode").unwrap_or(0) {
                0 => "m_BakedTexture",
                2 => "m_CustomBakedTexture",
                _ => continue,
            };
            let Some(ptr) = f.pptr(key).filter(|p| !p.is_null()) else {
                continue;
            };
            let value = match props::resolve_pointer(e, vm, file, Some(ptr)) {
                Ok(value) => value,
                Err(err) => {
                    e.warn(format!("reflection probe {id}: {err}"));
                    continue;
                }
            };
            let Some(tex) = e.world()?.try_id(&value) else {
                continue;
            };
            let vec = |key: &str, default: Vec3| {
                f.components(key)
                    .filter(|v| v.len() >= 3)
                    .map_or(default, |v| Vec3::from_slice(&v))
            };
            let center = transform.transform_point3(vec("m_BoxOffset", Vec3::ZERO));
            let extent = vec("m_BoxSize", Vec3::splat(10.)).abs() * 0.5;
            if !center.is_finite() || !extent.is_finite() || extent.min_element() <= 0. {
                continue;
            }
            let projection = f.bool("m_BoxProjection").unwrap_or(false).then_some((
                transform.w_axis.truncate(),
                center - extent,
                center + extent,
            ));
            let intensity = f
                .float("m_IntensityMultiplier")
                .or_else(|| f.float("m_Intensity"))
                .unwrap_or(1.)
                .max(0.) as f32;
            local.push(Local {
                center,
                extent,
                importance: f.int("m_Importance").unwrap_or(1),
                sample: Sample {
                    texture: Some(tex),
                    probe: Some(id),
                    intensity,
                    projection,
                },
            });
        }
        Ok(Self { environment, local })
    }

    // Built-in forward rendering has two slots. Rank by importance and
    // intersection, treating flat meshes as area and points as containment.
    pub(crate) fn select(&self, usage: i64, center: Vec3, extent: Vec3) -> Blend {
        let sky = Blend::single(self.environment);
        if usage == 0 || !center.is_finite() || !extent.is_finite() {
            return sky;
        }
        let extent = extent.abs();
        let mut best: [Option<(&Local, f32)>; 2] = [None, None];
        for p in &self.local {
            let hi = (center + extent).min(p.center + p.extent);
            let lo = (center - extent).max(p.center - p.extent);
            let d = hi - lo;
            if d.min_element() < 0. {
                continue;
            }
            let mut covered = 1.;
            for i in 0..3 {
                if extent[i] > 0. {
                    covered *= (d[i] / (2. * extent[i])).clamp(0., 1.);
                }
            }
            if covered <= 0. {
                continue;
            }
            let mut candidate = (p, covered);
            for slot in &mut best {
                let Some(other) = slot else {
                    *slot = Some(candidate);
                    break;
                };
                let size = |p: &Local| p.extent.x * p.extent.y * p.extent.z;
                if candidate
                    .0
                    .importance
                    .cmp(&other.0.importance)
                    .then_with(|| candidate.1.total_cmp(&other.1))
                    .then_with(|| size(other.0).total_cmp(&size(candidate.0)))
                    .is_gt()
                {
                    std::mem::swap(other, &mut candidate);
                }
            }
        }
        let Some((a, x)) = best[0] else { return sky };
        let single = || {
            if usage == 2 && x < 1. && self.environment.texture.is_some() {
                Blend {
                    first: a.sample,
                    second: self.environment,
                    weight: x,
                }
            } else {
                Blend::single(a.sample)
            }
        };
        let Some((b, y)) = best[1] else {
            return single();
        };
        if usage == 3 || a.importance != b.importance {
            return single();
        }
        let inside = |a: &Local, b: &Local| {
            ((a.center - b.center).abs() + a.extent)
                .cmple(b.extent)
                .all()
        };
        let weight = match (inside(a, b), inside(b, a)) {
            (true, false) => x,
            (false, true) => 1. - y,
            _ => x / (x + y),
        };
        if weight <= 0. {
            return Blend::single(b.sample);
        }
        if weight >= 1. {
            return Blend::single(a.sample);
        }
        // Put the larger contribution first for variants with only one sampler.
        if weight < 0.5 {
            Blend {
                first: b.sample,
                second: a.sample,
                weight: 1. - weight,
            }
        } else {
            Blend {
                first: a.sample,
                second: b.sample,
                weight,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_switch_custom_and_generated_cubes() {
        use crate::managed::{Fields, Value};
        let cube = |path_id| {
            Value::PPtr(crate::PPtr {
                file_id: 0,
                path_id,
            })
        };
        let mut f = Fields(vec![
            ("m_CustomReflection".into(), cube(41)),
            ("m_GeneratedSkyboxReflection".into(), cube(42)),
        ]);
        assert_eq!(settings_cube(&f).unwrap().path_id, 42);
        f.0.push(("m_DefaultReflectionMode".into(), Value::Int(1)));
        assert_eq!(settings_cube(&f).unwrap().path_id, 41);
        f.0[0].1 = cube(0);
        assert!(settings_cube(&f).is_none());
    }
    #[test]
    fn reflection_selection_obeys_bounds_importance_and_usage() {
        let probe = |id, importance, size| Local {
            center: Vec3::ZERO,
            extent: Vec3::splat(size),
            importance,
            sample: Sample {
                texture: Some(id),
                ..Default::default()
            },
        };
        let s = Reflections {
            environment: Sample {
                texture: Some(10),
                ..Default::default()
            },
            local: vec![probe(20, 1, 5.), probe(30, 2, 2.), probe(40, 2, 1.)],
        };
        assert_eq!(s.select(1, Vec3::ZERO, Vec3::ONE).first.texture, Some(40));
        assert_eq!(s.select(0, Vec3::ZERO, Vec3::ONE).first.texture, Some(10));
        assert_eq!(s.select(1, Vec3::X * 4., Vec3::ONE).first.texture, Some(20));
        assert_eq!(s.select(1, Vec3::X * 7., Vec3::ONE).first.texture, Some(10));
    }
    #[test]
    fn reflection_uniforms_carry_box_and_hdr_gain() {
        let s = Sample {
            texture: Some(2),
            probe: None,
            intensity: 0.375,
            projection: Some((Vec3::Y, -Vec3::ONE, Vec3::ONE)),
        };
        let s = Blend::single(s);
        let v = |key| match s.uniform(key).unwrap() {
            Value::V(v) => v,
            _ => panic!(),
        };
        assert_eq!(v("unity_SpecCube0_ProbePosition"), Vec3::Y.extend(1.));
        assert_eq!(v("unity_SpecCube0_BoxMin"), (-Vec3::ONE).extend(1.));
        assert_eq!(v("unity_SpecCube0_HDR").x, 0.375);
        assert_eq!(s.binding("unity_SpecCube0"), Some(2));
        assert_eq!(s.binding("_ReflectionTex"), None);
    }

    #[test]
    fn blending_moves_across_volumes_and_into_sky() {
        let sample = |id| Sample {
            texture: Some(id),
            intensity: id as f32,
            ..Default::default()
        };
        let local = |x, id| Local {
            center: Vec3::X * x,
            extent: Vec3::ONE,
            importance: 1,
            sample: sample(id),
        };
        let mut set = Reflections {
            environment: sample(9),
            local: vec![local(-1., 1), local(1., 2)],
        };
        let flat = Vec3::new(1., 0., 1.);
        let b = set.select(1, Vec3::X * 0.5, flat);
        assert_eq!(
            (b.binding("unity_SpecCube0"), b.binding("unity_SpecCube1")),
            (Some(2), Some(1))
        );
        assert!(matches!(b.uniform("unity_SpecCube0_BoxMin"),Some(Value::V(v)) if v.w==0.75));
        assert!(matches!(b.uniform("unity_SpecCube1_HDR"),Some(Value::V(v)) if v.x==1.));
        assert_eq!(set.select(3, Vec3::X * 0.5, flat).weight, 1.);
        assert_eq!(set.select(1, -Vec3::X * 0.5, flat).first.texture, Some(1));
        set.local.remove(0);
        let b = set.select(2, Vec3::ZERO, flat);
        assert_eq!((b.weight, b.second.texture), (0.5, Some(9)));
        set.local.push(Local {
            extent: Vec3::splat(4.),
            ..local(0., 3)
        });
        let b = set.select(1, Vec3::X * 0.5, flat);
        assert_eq!((b.first.texture, b.weight), (Some(2), 0.75));
    }
}

#[test]
#[ignore = "requires exact official Unity 6 x64 Linux Mono framework modules"]
fn unity6_reflection_probe_properties_feed_selection() -> anyhow::Result<()> {
    use crate::{
        managed::Value as FieldValue,
        native::{bind, session, world},
    };
    use crysirror_dotnet::clr::Value as ManagedValue;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let a = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine(&version, [1280, 720]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Probe", "Probe.unity", 0);
    e.world()?.active_scene = scene;
    let owner1 = bind::core::create_game_object(&e, &mut vm, None, "Local reflection", false)?;
    let owner2 = bind::core::create_game_object(&e, &mut vm, None, "Fallback reflection", false)?;
    let name = "UnityEngine.ReflectionProbe";
    let probe_ty = vm.find_type(a, name)?;
    let first = bind::core::add_component(&e, &mut vm, owner1, &probe_ty)?;
    let second = bind::core::add_component(&e, &mut vm, owner2, &probe_ty)?;
    let first_obj = e.world()?.wrapper(first)?;
    let second_obj = e.world()?.wrapper(second)?;
    let transform = e.world()?.transform_of(owner1)?;
    let origin = Vec3::new(3., 2., -1.);
    e.world()?.set_world_position(transform, origin)?;
    let cube_ty = vm.find_type(a, "UnityEngine.Cubemap")?;
    let make_asset = |vm: &mut Runtime, n: &str| -> anyhow::Result<i32> {
        let obj = vm.new_object(&cube_ty)?;
        let root = vm.root(obj)?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(
            vm,
            id,
            obj,
            89,
            cube_ty.clone(),
            n.to_owned(),
            world::Kind::Asset(world::Asset {
                source: None,
                fields: None,
            }),
        )?;
        drop(root);
        Ok(id)
    };
    let cube1 = make_asset(&mut vm, "Fixture pointer 1")?;
    let cube2 = make_asset(&mut vm, "Fixture pointer 2")?;
    for (id, cube, dim, importance) in [(first, cube1, 4., 1), (second, cube2, 40., 2)] {
        props::update_fields(&e, id, |f| {
            props::set_field(f, "m_Mode", FieldValue::Int(2));
            props::set_field(
                f,
                "m_CustomBakedTexture",
                FieldValue::PPtr(crate::PPtr {
                    file_id: props::INSTANCE_FILE,
                    path_id: i64::from(cube),
                }),
            );
            props::set_field(f, "m_BoxSize", FieldValue::Floats(vec![dim; 3]));
            props::set_field(f, "m_BoxOffset", FieldValue::Floats(vec![0.; 3]));
            props::set_field(f, "m_IntensityMultiplier", FieldValue::Float(1.));
            props::set_field(f, "m_BoxProjection", FieldValue::Bool(false));
            props::set_field(f, "m_Importance", FieldValue::Int(importance));
        })?;
    }
    let pair =
        |vm: &mut Runtime, key: &str, new: ManagedValue, old: ManagedValue| -> anyhow::Result<()> {
            let get = vm.find_method(a, name, &format!("get_{key}"), 0)?;
            let set = vm.find_method(a, name, &format!("set_{key}"), 1)?;
            for method in [&get, &set] {
                assert!(vm.assembly(a)?.method(method.token)?.body.is_some());
            }
            assert_eq!(
                vm.invoke(get.clone(), std::slice::from_ref(&first_obj))?,
                Some(old)
            );
            assert_eq!(vm.invoke(set, &[first_obj.clone(), new.clone()])?, None);
            assert_eq!(vm.invoke(get, std::slice::from_ref(&first_obj))?, Some(new));
            Ok(())
        };

    let before = Reflections::read(&e, &mut vm)?;
    assert_eq!(before.local.len(), 2);
    assert_eq!(
        before.select(1, origin, Vec3::ZERO).first.probe,
        Some(second)
    );
    let new_size = e
        .layouts
        .make(&mut vm, "UnityEngine.Vector3", &[8., 6., 4.])?;
    let old_size = e
        .layouts
        .make(&mut vm, "UnityEngine.Vector3", &[4., 4., 4.])?;
    let new_center = e
        .layouts
        .make(&mut vm, "UnityEngine.Vector3", &[2., -1., 0.5])?;
    let old_center = e.layouts.make(&mut vm, "UnityEngine.Vector3", &[0.; 3])?;
    pair(&mut vm, "size", new_size, old_size)?;
    pair(&mut vm, "center", new_center, old_center)?;
    pair(
        &mut vm,
        "intensity",
        ManagedValue::F32(1.75),
        ManagedValue::F32(1.),
    )?;
    pair(
        &mut vm,
        "importance",
        ManagedValue::I32(8),
        ManagedValue::I32(1),
    )?;
    pair(
        &mut vm,
        "boxProjection",
        ManagedValue::I32(1),
        ManagedValue::I32(0),
    )?;

    let world_center = origin + Vec3::new(2., -1., 0.5);
    let reflections = Reflections::read(&e, &mut vm)?;
    let selected = reflections.select(1, world_center, Vec3::ZERO);
    assert_eq!(
        (selected.first.probe, selected.first.texture),
        (Some(first), Some(cube1))
    );
    assert_eq!(selected.first.intensity, 1.75);
    assert_eq!(
        selected.first.projection,
        Some((
            origin,
            world_center - Vec3::new(4., 3., 2.),
            world_center + Vec3::new(4., 3., 2.)
        ))
    );
    assert_eq!(
        reflections
            .select(1, world_center + Vec3::X * 5., Vec3::ZERO)
            .first
            .probe,
        Some(second)
    );
    let get = vm.find_method(a, name, "get_intensity_Injected", 1)?;
    let set = vm.find_method(a, name, "set_intensity_Injected", 2)?;
    let reject = |vm: &mut Runtime, arg: ManagedValue| {
        assert!(vm.invoke(get.clone(), std::slice::from_ref(&arg)).is_err());
        assert!(
            vm.invoke(set.clone(), &[arg, ManagedValue::F32(8.)])
                .is_err()
        );
    };
    for id in [0, owner1 as isize, cube1 as isize, isize::MAX] {
        reject(&mut vm, ManagedValue::NativeInt(id));
    }
    let wrapped = first_obj.as_object()?;
    let handle = ManagedValue::NativeInt(first as isize);
    vm.set_field(
        wrapped,
        "m_CachedPtr",
        ManagedValue::NativeInt(second as isize),
    )?;
    reject(&mut vm, handle.clone());
    vm.set_field(wrapped, "m_CachedPtr", handle.clone())?;
    assert_eq!(vm.invoke(get, &[handle])?, Some(ManagedValue::F32(1.75)));
    let public = vm.find_method(a, name, "get_intensity", 0)?;
    assert_eq!(
        vm.invoke(public, &[second_obj])?,
        Some(ManagedValue::F32(1.))
    );
    println!(
        "probe\t{version}\t5 pairs; box projection, center/extent, ranking and sampled intensity; no GPU"
    );
    Ok(())
}
