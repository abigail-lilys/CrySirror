// SPDX-License-Identifier: MPL-2.0
//! Linux Mono VFX queries and per-camera shader context.
//! Exact player VFXModule identities. Keep release-only profiling
//! behavior confined to the paired binary inspected below.
use super::*;
use crate::native::bind::{
    extras::{get_field, put_fields},
    props::mono6,
};
use crysirror_dotnet::clr::TypeHandle;

const MAN: &str = "UnityEngine.VFX.VFXManager";
const FX: &str = "UnityEngine.VFX.VisualEffect";
const XR: &str = "UnityEngine.VFX.VFXCameraXRSettings";
const PROFILES: &[(&str, u128)] = &[
    ("2021.3.45f2", 0xe20abb2ba5ab4a4baa8c0f0d987a907a),
    ("2022.3.62f3", 0xc4c53dba6af224408484614aa7cad066),
    ("2023.2.22f1", 0xe0518f1fa350374da246695fe174725e),
    ("6000.0.85f2", 0xbb0fcaf0b9b0d24ebe110f82dd16b12d),
    ("6000.1.17f1", 0x838b9f8556c0db49bffad4a62b62d807),
    ("6000.2.15f1", 0x6cabd2c2b631a64c8d234e749ef06248),
    ("6000.3.30f1", 0x66d3b874ec11b64f96c49b0c220cf145),
    ("6000.4.12f1", 0x43bbfce110a705439d3cdc59ef798ae8),
    ("6000.5.11f1", 0xc417247c75bd4b4daebd9f26988ee167),
    ("6000.6.12f1", 0x5cf60c02f2fe02468b77d300857be531),
    ("6000.7.0f1", 0xc938eb3e15d5414995a6bb248d0906c1),
];

// 2023.2 0x143ffc9 increments on manager updates, not per camera.
// Request sets the current frame (143ef60), consumed through the
// following frame (143ef70). Enabling is independent of requesting.
#[derive(Default)]
pub(in crate::native::bind::vfx::spawner) struct RayState {
    enabled: bool,
    frame: u32,
    requested: Option<u32>,
}
impl RayState {
    pub(in crate::native::bind::vfx::spawner) fn tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self
            .requested
            .is_some_and(|n| self.frame.wrapping_sub(n) > 1)
        {
            self.requested = None;
        }
    }
}

fn receiver(
    e: &Engine,
    vm: &mut Runtime,
    owner: &TypeHandle,
    class: i32,
    value: &Value,
) -> R<Value> {
    if matches!(value, Value::NativeInt(_)) {
        return mono6::component_receiver(e, vm, owner, class, value);
    }
    let w = e.world()?;
    let id = w.id(value)?;
    let obj = w.obj(id)?;
    if obj.class != class || &obj.ty != owner {
        return Err(host("invalid VFX component receiver"));
    }
    Ok(value.clone())
}

// 2021.3 1466ef0, 2022.3 14c7d70/1494950, 2023.2 1451d20/141c870,
// 6000.7 190c280: first particle with the name ID. A manual AABB and
// padding are NOT the GPU readback. No match / no readback bit yields
// two Vector3f::zero corners. Automatic buffers require actual GPU data.
fn computed(e: &Engine, vm: &mut Runtime, receiver: &Value, key: i32, out: &Value) -> R<()> {
    let id = e.world()?.id(receiver)?;
    let asset = props::object_id(e, vm, id, "m_Asset")?;
    let name = e.gfx()?.registered_property_name(key).map(str::to_owned);
    if let Some(name) = name {
        let m = manager(e)?;
        let particle = m
            .instances
            .get(&id)
            .filter(|i| Some(i.asset) == asset)
            .and_then(|i| i.graph.as_ref())
            .and_then(|g| {
                g.particles
                    .iter()
                    .find(|p| p.name.as_deref() == Some(name.as_str()))
            });
        if particle.is_some_and(|p| p.readback) {
            return Err(host(
                "VFX automatic bounds require particle batch GPU readback",
            ));
        }
    }
    e.layouts.write(vm, "UnityEngine.Bounds", out, &[0.; 6])
}

// Only the immediate, non-SRP-result command path. In particular never
// dereference a CullingResults or RenderingCommandBuffer pointer here.
fn process_camera(
    e: &Engine,
    vm: &mut Runtime,
    args: &[Value],
    camera: &TypeHandle,
    xr: &TypeHandle,
) -> R<()> {
    let _camera = receiver(e, vm, camera, 20, &args[0])?;
    if args[3..].iter().any(|v| !matches!(v, Value::NativeInt(0))) {
        return Err(host("VFX camera needs SRP cull result integration"));
    }
    let settings = crate::native::math::deref(vm, &args[2])?;
    if !matches!(&settings,Value::Struct(s) if &s.ty==xr) {
        return Err(host("invalid VFXCameraXRSettings"));
    }
    let work = {
        let m = manager(e)?;
        m.instances
            .iter()
            .filter_map(|(&id, i)| {
                i.graph
                    .as_ref()?
                    .particles
                    .iter()
                    .any(|p| p.per_camera)
                    .then_some((id, i.asset))
            })
            .collect::<Vec<_>>()
    };
    // 14419d0: no per-camera command sublist, no shader-state update.
    let mut active = false;
    for (id, asset) in work {
        let enabled = {
            let w = e.world()?;
            w.obj(id)
                .is_ok_and(|o| matches!(&o.kind,Kind::Component(c) if c.enabled))
                && w.active_in_hierarchy(w.owner(id)?)
        };
        if enabled && props::object_id(e, vm, id, "m_Asset")? == Some(asset) {
            active = true;
            break;
        }
    }
    if !active {
        return Ok(());
    }
    if !matches!(args[1], Value::NativeInt(0) | Value::Null) {
        return Err(host(
            "deferred VFX camera commands require a render command stream",
        ));
    }
    // 143d0eb interns cameraXRSettings. 14419f8 copies the three raw
    // uint lanes and a zero W to g_SharedPassContext, with no conversion.
    let bits = |key| -> R<f32> {
        Ok(f32::from_bits(
            get_field(vm, &settings, key)?.as_i32()? as u32
        ))
    };
    let value = glam::Vec4::new(
        bits("viewTotal")?,
        bits("viewCount")?,
        bits("viewOffset")?,
        0.,
    );
    {
        let mut g = e.gfx()?;
        let key = g.property_id("cameraXRSettings");
        g.shader_changes.property(key);
        g.global_vectors.insert("cameraXRSettings".into(), value);
    }
    e.warn("VFX camera shader context updated; GPU particle sort/update dispatch unavailable");
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.build_target != Some(24) {
        return;
    }
    let Some((asm, _)) = vm.assemblies().find(|(_, m)| {
        m.name == "UnityEngine.VFXModule"
            && PROFILES.contains(&(
                e.unity_version.as_str(),
                u128::from_be_bytes(m.module_version_id),
            ))
    }) else {
        return;
    };
    let modern = e.since(2023, 2);
    if modern
        && !vm.assemblies().any(|(_, m)| {
            m.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, m.module_version_id)
        })
    {
        return;
    }
    let Ok(fx) = vm.find_type(asm, FX) else {
        return;
    };
    let engine = e.clone();
    let owner = fx.clone();
    vm.bind_named(
        FX,
        "GetComputedBounds_Injected",
        if modern { 3 } else { 2 },
        modern,
        move |vm, a| {
            let object = receiver(&engine, vm, &owner, CLASS, &a[0])?;
            computed(&engine, vm, &object, a[1].as_i32()?, &a[2])?;
            Ok(None)
        },
    );
    if e.since(2022, 3) {
        let (Ok(camera), Ok(xr)) = (
            e.managed_type(vm, "UnityEngine.Camera"),
            vm.find_type(asm, XR),
        ) else {
            return;
        };
        let engine = e.clone();
        vm.bind_named(
            MAN,
            "Internal_ProcessCameraCommand_Injected",
            if e.since(6000, 0) { 5 } else { 4 },
            true,
            move |vm, args| {
                process_camera(&engine, vm, args, &camera, &xr)?;
                Ok(None)
            },
        );
    }
    if modern {
        on(vm, e, MAN, &["SetRayTracingEnabled"], 1, true, |e, _, a| {
            manager(e)?.ray.enabled = bool_arg(&a[0])?;
            Ok(None)
        });
        on(
            vm,
            e,
            MAN,
            &["RequestRtasAabbConstruction"],
            0,
            true,
            |e, _, _| {
                let mut m = manager(e)?;
                m.ray.requested = Some(m.ray.frame);
                Ok(None)
            },
        );
    }
    if e.unity_version == "6000.7.0f1" {
        release_profile(vm, e, fx);
    }
}

// 6000.7.0f1 Linux release ELF 5de4bbd743172b2e230c7842c6f206ce15327182,
// paired VFXModule 3EEB38C9-D515-4941-95A6-BB248D0906C1. The release
// icalls at 1906130/6160/6190 do not register a profiler. The three
// marker bodies 1906070/60b0/60f0 return a non-null empty span.
fn release_profile(vm: &mut Runtime, e: &Shared, fx: TypeHandle) {
    for (name, arity) in [
        ("RegisterForProfiling_Injected", 1),
        ("UnregisterForProfiling_Injected", 1),
        ("IsRegisteredForProfiling_Injected", 1),
        ("GetGPUTaskMarkerName_Injected", 4),
        ("GetCPUEffectMarkerName_Injected", 3),
        ("GetCPUSystemMarkerName_Injected", 3),
    ] {
        let engine = e.clone();
        let owner = fx.clone();
        vm.bind_named(FX, name, arity, true, move |vm, a| {
            receiver(&engine, vm, &owner, CLASS, &a[0])?;
            if arity > 1 {
                put_fields(
                    vm,
                    &a[arity - 1],
                    &[("begin", Value::NativeInt(1)), ("length", Value::I32(0))],
                )?;
            } else if name == "IsRegisteredForProfiling_Injected" {
                return Ok(boolean(false));
            }
            Ok(None)
        });
    }
}

#[cfg(test)]
pub(super) fn check(
    e: &Shared,
    vm: &mut Runtime,
    ty: &TypeHandle,
    obj: Value,
    cam: Value,
    handle: crysirror_dotnet::clr::ObjectRef,
) -> anyhow::Result<()> {
    use crate::native::text;
    use Value::I32 as I;
    let int = vm.builtin("System.Int32");
    let get = vm.find_method_by_signature(ty, "GetComputedBounds", &[int.clone()])?;
    let rain = e.gfx()?.property_id("Rain");
    let bounds = |vm: &mut Runtime, key| vm.invoke(get.clone(), &[obj.clone(), I(key)]);
    for key in [rain, -1] {
        let value = bounds(vm, key)?.unwrap();
        assert_eq!(e.layouts.read(vm, "UnityEngine.Bounds", &value)?, [0.; 6]);
    }
    if !e.since(2022, 3) {
        return Ok(());
    }
    let asset = e.world()?.id(&Value::Object(handle))?;
    let xr = vm.find_type(ty.assembly, XR)?;
    let make = |vm: &mut Runtime| -> R<Value> {
        let mut result = vm.default_value(&xr)?;
        let Value::Struct(s) = &mut result else {
            panic!()
        };
        for (key, v) in &mut s.fields {
            let name = &vm.assembly(key.assembly)?.field(key.token)?.name;
            *v = I(match name.as_str() {
                "viewTotal" => 7,
                "viewCount" => 3,
                "viewOffset" => 2,
                _ => panic!(),
            });
        }
        Ok(result)
    };
    let settings = make(vm)?;
    let call = |vm: &mut Runtime, camera: Value| {
        vm.invoke_static(
            ty.assembly,
            MAN,
            "ProcessCameraCommand",
            &[camera, Value::Null, settings.clone()],
        )
    };
    assert!(call(vm, Value::Null).is_err());
    call(vm, cam.clone())?;
    assert!(!e.gfx()?.global_vectors.contains_key("cameraXRSettings"));
    props::update_fields(e, asset, |fields| {
        let Field::Array(s) = get_mut(fields, "m_Systems").unwrap() else {
            panic!()
        };
        let Field::Struct(p) = &mut s[1] else {
            panic!()
        };
        props::set_field(p, "flags", Field::Int(0x10));
        props::set_field(
            p,
            "tasks",
            Field::Array(vec![Field::Struct(Fields(vec![(
                "type".into(),
                Field::Int(0x30000002),
            )]))]),
        );
    })?;
    let recreate = vm.find_method(ty.assembly, FX, "RecreateData", 0)?;
    vm.invoke(recreate, std::slice::from_ref(&obj))?;
    assert!(
        bounds(vm, rain)
            .unwrap_err()
            .to_string()
            .contains("GPU readback")
    );
    assert!(bounds(vm, -1)?.is_some());
    call(vm, cam)?;
    assert_eq!(
        e.gfx()?.global_vectors["cameraXRSettings"]
            .to_array()
            .map(f32::to_bits),
        [7, 3, 2, 0]
    );
    if e.since(2023, 2) {
        vm.invoke_static(ty.assembly, MAN, "SetRayTracingEnabled", &[I(1)])?;
        vm.invoke_static(ty.assembly, MAN, "RequestRtasAabbConstruction", &[])?;
        {
            let mut m = manager(e)?;
            assert!(m.ray.enabled);
            assert_eq!(m.ray.requested, Some(m.ray.frame));
            m.ray.tick();
            assert!(m.ray.requested.is_some());
            m.ray.tick();
            assert_eq!(m.ray.requested, None);
        }
        vm.invoke_static(ty.assembly, MAN, "SetRayTracingEnabled", &[I(0)])?;
        assert!(!manager(e)?.ray.enabled);
    }
    if e.unity_version == "6000.7.0f1" {
        let profile = |vm: &mut Runtime, name: &str| -> R<Option<Value>> {
            let m = vm.find_method(ty.assembly, FX, name, 0)?;
            vm.invoke(m, std::slice::from_ref(&obj))
        };
        for action in ["RegisterForProfiling", "UnregisterForProfiling"] {
            profile(vm, action)?;
            assert_eq!(profile(vm, "IsRegisteredForProfiling")?, Some(I(0)));
        }
        for name in [
            "GetCPUEffectMarkerName",
            "GetCPUSystemMarkerName",
            "GetGPUTaskMarkerName",
        ] {
            let n = if name == "GetGPUTaskMarkerName" { 2 } else { 1 };
            let method = vm.find_method_by_signature(ty, name, &vec![int.clone(); n])?;
            let mut args = vec![obj.clone(), I(rain)];
            if n == 2 {
                args.push(I(-1));
            }
            let result = vm.invoke(method, &args)?.unwrap();
            assert!(!result.is_null());
            assert_eq!(text(vm, &result)?, "");
        }
    }
    Ok(())
}
