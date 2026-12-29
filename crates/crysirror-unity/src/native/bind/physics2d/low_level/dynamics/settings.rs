// SPDX-License-Identifier: MPL-2.0
//! Standalone low-level physics settings. Take a snapshot after the original
//! ScriptableObject constructor and deserialization callbacks have run.
//! LayerNames remains a managed object with its own ordinal and mask tables.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Settings {
    asset: i32,
    concurrent: i32,
    length_units: f32,
    layers: bool,
    rendering: i32,
    scene_load: i32,
    always_draw: bool,
    pub(super) disabled: bool,
    contact: i32,
    group: i32,
}

impl Default for Settings {
    fn default() -> Self {
        // PhysicsLowLevelSettings2D.Reset / PhysicsCoreSettings2D.Reset.
        // No asset is a valid player configuration.
        Self {
            asset: 0,
            concurrent: 2,
            length_units: 1.,
            layers: false,
            rendering: 0,
            scene_load: 0,
            always_draw: false,
            disabled: false,
            contact: 0,
            group: 0,
        }
    }
}

impl Settings {
    // PhysicsCore2D's length scale applies to the collision algorithms too.
    const SLOP_METERS: f32 = 0.005;
    pub(super) fn linear_slop(self) -> f32 {
        self.length_units * Self::SLOP_METERS
    }

    pub(super) fn aabb_margin(self) -> f32 {
        self.length_units * 0.05
    }

    // Global enums are zero-based. World overrides reserve zero for Global.
    pub(super) fn filters(self, mode: i32, group: i32) -> (i32, i32) {
        (
            if mode == 0 { self.contact + 1 } else { mode },
            if group == 0 { self.group + 1 } else { group },
        )
    }
}

pub(crate) fn linear_slop(e: &Engine) -> R<f32> {
    Ok(store(e)?.dynamics.settings.linear_slop())
}

pub(crate) fn restore(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if !e.since(6000, 3) {
        return Ok(());
    }
    let modern = e.since(6000, 5);
    let expected = if modern {
        "Unity.U2D.Physics.PhysicsCoreSettings2D"
    } else {
        "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelSettings2D"
    };
    let obj = {
        let scene = e.world()?;
        let obj = scene.obj(id)?;
        let actual = vm.type_name(&obj.ty)?;
        if actual != expected {
            return Err(host(format!(
                "physics project expects {expected}, got {actual}"
            )));
        }
        obj.wrapper.object()
    };
    let mut read = |key: &str| vm.get_field(obj, key);
    let settings = Settings {
        asset: id,
        concurrent: read("m_ConcurrentSimulations")?.as_i32()?,
        length_units: f32_arg(&read("m_LengthUnitsPerMeter")?)?,
        layers: bool_arg(&read(if modern {
            "m_UsePhysicsLayers"
        } else {
            "m_UseFullLayers"
        })?)?,
        rendering: if modern {
            read("m_RenderingMode")?.as_i32()?
        } else {
            i32::from(bool_arg(&read("m_DrawInBuild")?)?) * 2
        },
        scene_load: if e.since(6000, 7) {
            read("m_SceneLoadMode")?.as_i32()?
        } else {
            0
        },
        always_draw: modern && bool_arg(&read("m_AlwaysDrawWorlds")?)?,
        disabled: bool_arg(&read(if modern {
            "m_DisableSimulation"
        } else {
            "m_BypassLowLevel"
        })?)?,
        contact: if modern {
            read("m_ContactFilterMode")?.as_i32()?
        } else {
            0
        },
        group: if modern {
            read("m_ContactFilterGroupMode")?.as_i32()?
        } else {
            0
        },
    };
    if modern {
        e.world()?.transform_change_mode = read("m_TransformChangeMode")?.as_i32()?;
    }
    // The native manager copies the default structs at setup. Retain a
    // snapshot, so changing a returned definition never edits the project.
    let mut definitions = BTreeMap::new();
    for family in [
        "World",
        "Body",
        "Shape",
        "Chain",
        "DistanceJoint",
        "FixedJoint",
        "HingeJoint",
        "RelativeJoint",
        "SliderJoint",
        "WheelJoint",
    ] {
        let name = format!("Physics{family}Definition");
        definitions.insert(name.clone(), read(&format!("m_{name}"))?);
    }
    // Player initialization copies the same world row used by the
    // project-aware definition getter before creating the default handle
    // (Linux 6000.7, 0x14b6721..0x14b679b).
    let world = World::from_definition(e, vm, &definitions["PhysicsWorldDefinition"])?;
    let mut manager = store(e)?;
    manager.dynamics.worlds.insert(DEFAULT_WORLD, world);
    manager.dynamics.settings = settings;
    manager.dynamics.project_definitions = definitions;
    Ok(())
}

pub(super) fn project_definition(e: &Engine, use_settings: bool, name: &str) -> R<Option<Value>> {
    if !use_settings {
        return Ok(None);
    }
    Ok(store(e)?.dynamics.project_definitions.get(name).cloned())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    api.bind(
        vm,
        e,
        "PhysicsWorld_GetDefaultDefinition_Injected",
        2,
        move |e, vm, a| {
            let row = world_definition(api, e, vm, bool_arg(&a[0])?)?;
            put(vm, &a[1], row)?;
            Ok(None)
        },
    );
    for (name, read) in [
        (
            "PhysicsGlobal_GetBypassLowLevel",
            (|s: Settings| s.disabled) as fn(Settings) -> bool,
        ),
        ("PhysicsGlobal_GetUseFullLayers", |s| s.layers),
        ("PhysicsGlobal_GetDisableSimulation", |s| s.disabled),
        ("PhysicsGlobal_GetAlwaysDrawWorlds", |s| s.always_draw),
        ("PhysicsGlobal_GetUsePhysicsLayers", |s| s.layers),
        // 6000.7 Linux release 0x14a4bfe: only AnyPlayer. This is the
        // player build policy, independent of the host Cargo profile.
        ("PhysicsGlobal_IsRenderingAllowed", |s| s.rendering == 2),
    ] {
        api.bind(vm, e, name, 0, move |e, _, _| {
            Ok(boolean(read(store(e)?.dynamics.settings)))
        });
    }
    for (name, read) in [
        (
            "PhysicsGlobal_GetConcurrentSimulations",
            (|s: Settings| s.concurrent) as fn(Settings) -> i32,
        ),
        ("PhysicsGlobal_GetContactFilterMode", |s| s.contact),
        ("PhysicsGlobal_GetContactFilterGroupMode", |s| s.group),
        ("PhysicsGlobal_GetRenderingMode", |s| s.rendering),
        ("PhysicsGlobal_GetSceneLoadMode", |s| s.scene_load),
    ] {
        api.bind(vm, e, name, 0, move |e, _, _| {
            Ok(Some(Value::I32(read(store(e)?.dynamics.settings))))
        });
    }
    api.bind(
        vm,
        e,
        "PhysicsGlobal_GetLengthUnitsPerMeter",
        0,
        |e, _, _| Ok(Some(Value::F32(store(e)?.dynamics.settings.length_units))),
    );
    // Linux 6000.7 PhysicsWorld_Get* reads the same length scale as the
    // manager. Speculative contacts multiply the rounded linear slop by four.
    for (name, factor, multiple) in [
        ("PhysicsWorld_GetHugeWorldExtent", 100_000., 1.), // 0x1be620
        ("PhysicsWorld_GetLinearSlop", Settings::SLOP_METERS, 1.), // 0x1be7a4
        (
            "PhysicsWorld_GetSpeculativeContactDistance",
            Settings::SLOP_METERS,
            4.,
        ), // 0x1be320
        ("PhysicsWorld_GetAABBMargin", 0.05, 1.),          // 0x1be374
    ] {
        api.bind(vm, e, name, 0, move |e, _, _| {
            let units = store(e)?.dynamics.settings.length_units;
            Ok(Some(Value::F32((units * factor) * multiple)))
        });
    }
    api.bind(vm, e, "PhysicsGlobal_GetPhysicsLayers", 0, |e, vm, _| {
        let id = store(e)?.dynamics.settings.asset;
        let scene = e.world()?;
        let Ok(obj) = scene.obj(id) else {
            return Ok(Some(Value::Null));
        };
        Ok(Some(
            vm.get_field(obj.wrapper.object(), "m_PhysicsLayerNames")?,
        ))
    });
    api.bind(
        vm,
        e,
        "PhysicsGlobal_GetPhysicsCoreSettings_Injected",
        0,
        |e, vm, _| {
            let id = store(e)?.dynamics.settings.asset;
            let mut scene = e.world()?;
            let handle = if scene.obj(id).is_ok() {
                scene.marshal_handle(vm, id)?
            } else {
                0
            };
            Ok(Some(Value::NativeInt(handle)))
        },
    );
}
// Linux 6000.7 PhysicsWorld_GetDefaultDefinition (0x167feb0) calls
// 0x14a4450 for useSettings=false, even during the project's own Reset.
// Build by managed field, since both layout and enum storage changed.
pub(super) fn world_definition(api: Api, e: &Engine, vm: &mut Runtime, project: bool) -> R<Value> {
    if let Some(value) = project_definition(e, project, "PhysicsWorldDefinition")? {
        return Ok(value);
    }
    let units = store(e)?.dynamics.settings.length_units;
    let gravity = e.layouts.new_vec2(vm, Vec2::new(0., -9.81))?;
    let colors = draw_colors(api, e, vm)?;
    let mut fields = vec![
        ("m_Gravity", gravity),
        ("m_SimulationSubSteps", Value::I32(4)),
        ("m_SimulationWorkers", Value::I32(64)),
        ("m_TransformWriteMode", Value::I32(1)),
        ("m_SleepingAllowed", Value::I32(1)),
        ("m_ContinuousAllowed", Value::I32(1)),
        ("m_BounceThreshold", Value::F32(units)),
        ("m_ContactHitEventThreshold", Value::F32(units)),
        ("m_ContactFrequency", Value::F32(30.)),
        ("m_ContactDamping", Value::F32(10.)),
        ("m_ContactSpeed", Value::F32(3. * units)),
        (
            "m_ContactRecycleDistance",
            Value::F32(10. * (0.005 * units)),
        ),
        ("m_MaximumLinearSpeed", Value::F32(400. * units)),
        ("m_DrawOptions", Value::I32(4106)),
        ("m_DrawFillOptions", Value::I32(7)),
        ("m_DrawContactType", Value::I32(4)),
        ("m_DrawThickness", Value::F32(1.)),
        ("m_DrawFillAlpha", Value::F32(0.1)),
        ("m_DrawPointScale", Value::F32(0.5)),
        ("m_DrawNormalScale", Value::F32(0.01)),
        ("m_DrawColors", colors),
    ];
    if e.since(6000, 5) {
        let identity = e.layouts.new_mat4(vm, glam::Mat4::IDENTITY)?;
        let rotation = e.layouts.new_quat(vm, glam::Quat::IDENTITY)?;
        let mut plane = vec![
            ("m_ToCustom", identity.clone()),
            ("m_FromCustom", identity),
            ("m_CustomRotation", rotation),
        ];
        if !e.since(6000, 7) {
            plane.push(("m_Scale", Value::F32(1.)));
        }
        let custom = named(
            e,
            vm,
            &api.name("PhysicsWorld+TransformPlaneCustom"),
            &plane,
        )?;
        fields.push(("m_TransformPlaneCustom", custom));
        fields.push(("m_TransformTweenMode", Value::I32(1)));
        fields.push(("m_DrawForceScale", Value::F32(0.01)));
    } else {
        fields.push(("m_TransformTweening", Value::I32(1)));
        fields.push(("m_DrawImpulseScale", Value::F32(0.01)));
    }
    if e.since(6000, 7) {
        fields.push(("m_EventGroupingAllowed", Value::I32(1)));
        fields.push(("m_BounceIterations", Value::I32(2)));
    } else {
        fields.push(("m_AutoTriggerCallbacks", Value::I32(1)));
        fields.push(("m_AutoContactCallbacks", Value::I32(1)));
    }
    named(e, vm, &api.name("PhysicsWorldDefinition"), &fields)
}

fn draw_colors(api: Api, e: &Engine, vm: &mut Runtime) -> R<Value> {
    // 14 transform/body/shape slots, three joint slots added in .7,
    // seven contact/island slots, and 24 constraint graph slots.
    const RGB: [u32; 48] = [
        0x00ffff, 0x008000, 0x708090, 0x708090, 0x90ee90, 0x708090, 0x1e90ff, 0x00ff00, 0x40e0d0,
        0xadff2f, 0xff4500, 0xf5deb3, 0x808080, 0x696969, 0xd3d3d3, 0xffffff, 0xd3d3d3, 0xd3d3d3,
        0x008000, 0x0000ff, 0x696969, 0xff00ff, 0xffff00, 0x2f4f4f, 0xff0000, 0xffa500, 0xffff00,
        0x008000, 0x00ffff, 0x0000ff, 0xee82ee, 0xffc0cb, 0xd2691e, 0xdaa520, 0xff7f50, 0xbc8f8f,
        0x00ffff, 0xcd853f, 0x00ff00, 0xffd700, 0xdda0dd, 0xfffafa, 0x008080, 0xf0e68c, 0xfa8072,
        0xffdab9, 0xf0fff0, 0x000000,
    ];
    let ty = e.managed_type(vm, &api.name("PhysicsWorld+DrawColors"))?;
    let mut image = Vec::with_capacity(48 * 16);
    for (slot, rgb) in RGB.into_iter().enumerate() {
        if !e.since(6000, 7) && (14..17).contains(&slot) {
            continue;
        }
        let [_, r, g, b] = rgb.to_be_bytes();
        for value in [r, g, b, 255] {
            image.extend_from_slice(&(f32::from(value) / 255.).to_le_bytes());
        }
    }
    if vm.unmanaged_size(&ty)? != Some(image.len()) {
        return Err(host("unexpected PhysicsWorld.DrawColors layout"));
    }
    vm.native_value_from_image(&ty, &image)
}

fn project_slot(modern: bool) -> (i32, &'static str) {
    if modern {
        (176606843, "m_PhysicsCoreSettings")
    } else {
        (19, "m_PhysicsLowLevelSettings")
    }
}

/// Only the asset referenced by the player manager supplies global settings.
/// Loading another ScriptableObject of the same class must not replace it.
pub(crate) fn load_project(e: &Engine, vm: &mut Runtime, file: usize) -> R<()> {
    use crate::native::{anyhow_err, assets::Source, loader};
    if !e.since(6000, 3) || store(e)?.dynamics.api.is_none() {
        return Ok(());
    }
    let (class, field) = project_slot(e.since(6000, 5));
    let ptr = {
        let files = e.files()?;
        let manager = &files.files[file].file;
        let Some(info) = manager.objects.iter().find(|obj| obj.class_id == class) else {
            return Ok(());
        };
        let src = Source {
            file,
            path_id: info.path_id,
        };
        let data = if files.tree(src).is_some() {
            files.decode(src).map_err(anyhow_err)?
        } else {
            let Some((_, tree)) = crate::layouts::for_classes(&e.unity_version, |id| id == class)
                .into_iter()
                .next()
            else {
                return Err(host("missing Physics2D project settings layout"));
            };
            tree.decode(&manager.bytes(info).map_err(anyhow_err)?)
                .map_err(anyhow_err)?
        };
        let Some(ptr) = data.pptr(field).filter(|p| !p.is_null()) else {
            return Ok(());
        };
        ptr
    };
    let asset = loader::load_pptr(e, vm, file, ptr)?;
    if asset.is_null() {
        return Err(host(format!("unresolved {field} reference {ptr:?}")));
    }
    let id = e.world()?.id(&asset)?;
    restore(e, vm, id)
}

#[cfg(test)]
#[test]
fn project_pointer_uses_the_versioned_manager_layout() -> anyhow::Result<()> {
    for (version, modern) in [
        ("6000.3.30f1", false),
        ("6000.4.12f1", false),
        ("6000.5.11f1", true),
        ("6000.6.12f1", true),
        ("6000.7.0f1", true),
    ] {
        let (class, field) = project_slot(modern);
        let (_, tree) = crate::layouts::for_classes(version, |id| id == class)
            .pop()
            .unwrap();
        // Old Physics2DSettings ends with a variable-size collision matrix.
        let mut data = Vec::new();
        if !modern {
            data.resize(164, 0);
            data.extend_from_slice(&2i32.to_le_bytes());
            data.extend_from_slice(&[0xff; 8]);
        }
        data.extend_from_slice(&3i32.to_le_bytes());
        data.extend_from_slice(&0x123456789i64.to_le_bytes());
        assert_eq!(
            tree.decode(&data)?.pptr(field),
            Some(crate::PPtr {
                file_id: 3,
                path_id: 0x123456789
            }),
            "{version}"
        );
        assert!(tree.decode(&data[..data.len() - 1]).is_err());
    }
    Ok(())
}
