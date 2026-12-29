// SPDX-License-Identifier: MPL-2.0
//! ParticleSystem.Trails is a snapshot of circular buffers. Copy the whole
//! storage, including unused slots. The indices and capacities are separate.
//! UnityPlayer Win64 2021.3.33f1 197201 gates reads on the module. 197890
//! writes regardless of enablement. Both use the copy routine at 1cb510.
mod bake;
pub(super) mod history;
use super::*;
use crate::native::{
    bind::{physics::member, props::mono6},
    math::deref,
};
pub(super) use bake::{bake, baked_mesh};
use crysirror_dotnet::clr::{Error, runtime::MethodKey};
pub(crate) use history::{History, advance};
use std::sync::Arc;

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Data {
    pub positions: Vec<[f32; 4]>,
    pub front: Vec<i32>,
    pub back: Vec<i32>,
    pub counts: Vec<i32>,
    pub offsets: Vec<f32>,
    pub capacity: i32,
    pub stride: i32,
}

pub(crate) fn save(e: &Engine, id: i32, data: Data) -> R<()> {
    let now = elapsed(e, id)?;
    e.particles()?
        .trails
        .insert(id, History::restored(data, now));
    Ok(())
}

pub(crate) fn snapshot(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Arc<Data>>> {
    let boolean = vm.builtin("System.Boolean");
    if !bool_arg(&get_value(
        e,
        vm,
        id,
        "TrailModule",
        "enabled",
        "",
        &boolean,
    )?)? {
        return Ok(None);
    }
    history::sample(e, vm, id)?;
    Ok(Some(
        e.particles()?
            .trails
            .get(&id)
            .map(|h| h.data.clone())
            .unwrap_or_default(),
    ))
}

fn transfer(e: &Engine, vm: &mut Runtime, id: i32, arg: &Value, write: bool) -> R<Option<Value>> {
    let mut value = deref(vm, arg)?;
    let ty = vm.runtime_type(&value)?;
    let modern = vm.instance_fields(&ty)?.iter().any(|f| {
        vm.assembly(f.assembly)
            .and_then(|a| a.field(f.token))
            .is_ok_and(|m| m.name == "textureOffsets")
    });
    let list = |name: &str| -> R<ObjectRef> {
        let obj = member(vm, &value, name)?;
        if obj.is_null() {
            return Err(Error::Managed {
                type_name: "System.NullReferenceException".into(),
                message: "ParticleSystem.TrailData has not been initialized".into(),
                stack_trace: Vec::new(),
            });
        }
        obj.as_object()
    };
    let positions = list("positions")?;
    let front = list("frontPositions")?;
    let back = list("backPositions")?;
    let counts = list("positionCounts")?;
    let offsets = if modern {
        Some(list("textureOffsets")?)
    } else {
        None
    };
    if write {
        let ints = |list| {
            vm.list_values(list)?
                .iter()
                .map(Value::as_i32)
                .collect::<R<Vec<_>>>()
        };
        let mut data = Data {
            front: ints(front)?,
            back: ints(back)?,
            counts: ints(counts)?,
            capacity: member(vm, &value, "maxTrailCount")?.as_i32()?,
            stride: member(vm, &value, "maxPositionsPerTrailCount")?.as_i32()?,
            ..Data::default()
        };
        if let Some(list) = offsets {
            data.offsets = vm
                .list_values(list)?
                .iter()
                .map(f32_arg)
                .collect::<R<_>>()?;
        }
        for point in vm.list_values(positions)? {
            data.positions.push(e.layouts.vec4(vm, &point)?.to_array());
        }
        save(e, id, data)?;
    } else if let Some(data) = snapshot(e, vm, id)? {
        let points = data
            .positions
            .iter()
            .map(|p| e.layouts.make(vm, "UnityEngine.Vector4", p))
            .collect::<R<_>>()?;
        vm.list_assign(positions, points)?;
        for (list, src) in [
            (front, &data.front),
            (back, &data.back),
            (counts, &data.counts),
        ] {
            vm.list_assign(list, src.iter().copied().map(Value::I32).collect())?;
        }
        if let Some(list) = offsets {
            vm.list_assign(list, data.offsets.iter().copied().map(Value::F32).collect())?;
        }
        let Value::Struct(ref mut s) = value else {
            return Err(host("expected particle Trails"));
        };
        set_struct_field(vm, s, &ty, "maxTrailCount", Value::I32(data.capacity))?;
        set_struct_field(
            vm,
            s,
            &ty,
            "maxPositionsPerTrailCount",
            Value::I32(data.stride),
        )?;
        put(vm, arg, value)?;
    }
    Ok(None)
}

const TRAILS: &str = "UnityEngine.ParticleSystem+Trails";
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(root) = e.managed_type(vm, PS) else {
        return;
    };
    for (method, write) in [
        ("GetTrailDataInternal", false),
        ("SetTrails", true),
        ("SetTrailsInternal", true),
    ] {
        let name = format!("{method}_Injected");
        let byref = format!("{TRAILS}&");
        if vm.find_method(root.assembly, PS, &name, 2).is_ok() {
            let e = e.clone();
            let owner = root.clone();
            vm.bind(
                MethodKey::new(PS, &name, &["System.IntPtr", &byref], true),
                move |vm, a| {
                    let obj = mono6::component_receiver(
                        &e,
                        vm,
                        &owner,
                        crate::particles::PARTICLE_SYSTEM,
                        &a[0],
                    )?;
                    let id = e.world()?.id(&obj)?;
                    transfer(&e, vm, id, &a[1], write)
                },
            );
        } else {
            let e = e.clone();
            let name = if write { name.as_str() } else { method };
            vm.bind(MethodKey::new(PS, name, &[&byref], false), move |vm, a| {
                let id = e.world()?.id(&a[0])?;
                transfer(&e, vm, id, &a[1], write)
            });
        }
    }
}

#[test]
#[ignore = "requires original UnityEngine ParticleSystemModule and CoreModule"]
fn original_trail_roundtrip() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.ParticleSystemModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.exists() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, PS)?;
    let scene = e.world()?.new_scene("Trail", "Trail.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "ps", false)?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let owner = e.world()?.wrapper(id)?;
    let get = vm.find_method(ty.assembly, PS, "GetTrails", 0)?;
    let fill = vm.find_method(ty.assembly, PS, "GetTrails", 1)?;
    let set = vm.find_method(ty.assembly, PS, "SetTrails", 1)?;
    let trail = vm
        .invoke(get.clone(), std::slice::from_ref(&owner))?
        .unwrap();
    let row = vm.runtime_type(&trail)?;
    let Value::Struct(mut state) = trail else {
        panic!("Trails")
    };
    set_struct_field(&mut vm, &mut state, &row, "maxTrailCount", Value::I32(1))?;
    set_struct_field(
        &mut vm,
        &mut state,
        &row,
        "maxPositionsPerTrailCount",
        Value::I32(3),
    )?;
    let value = Value::Struct(state);
    let vecs = member(&vm, &value, "positions")?.as_object()?;
    let data = [[1., 2., 3., 0.25], [-2., 0., 11., 0.75], [5., -1., 7., 1.]];
    let points = data
        .iter()
        .map(|p| e.layouts.make(&mut vm, "UnityEngine.Vector4", p))
        .collect::<R<_>>()?;
    vm.list_assign(vecs, points)?;
    for (name, n) in [
        ("frontPositions", 2),
        ("backPositions", 0),
        ("positionCounts", 3),
    ] {
        let obj = member(&vm, &value, name)?.as_object()?;
        vm.list_assign(obj, vec![Value::I32(n)])?;
    }
    if let Ok(list) = member(&vm, &value, "textureOffsets") {
        vm.list_assign(list.as_object()?, vec![Value::F32(0.125)])?;
    }
    vm.invoke(set.clone(), &[owner.clone(), value.clone()])?;
    vm.list_assign(vecs, vec![])?;
    let boxed = vm.box_value(value, &row)?.as_object()?;
    let _root = vm.root(boxed)?;
    let arg = Value::ByRef(ManagedByRef::Boxed(boxed));
    let read = |vm: &mut Runtime| -> R<i32> {
        vm.invoke(fill.clone(), &[owner.clone(), arg.clone()])?
            .unwrap()
            .as_i32()
    };
    assert_eq!(read(&mut vm)?, 0);
    let module = vm.find_method(ty.assembly, PS, "get_trails", 0)?;
    let control = vm.invoke(module, std::slice::from_ref(&owner))?.unwrap();
    let control_ty = vm.runtime_type(&control)?;
    let setter = vm.find_method(
        ty.assembly,
        "UnityEngine.ParticleSystem+TrailModule",
        "set_enabled",
        1,
    )?;
    let handle = vm.box_value(control, &control_ty)?.as_object()?;
    vm.invoke(
        setter,
        &[Value::ByRef(ManagedByRef::Boxed(handle)), Value::I32(1)],
    )?;
    assert_eq!(read(&mut vm)?, 3);
    let result = deref(&vm, &arg)?;
    assert_eq!(member(&vm, &result, "positions")?.as_object()?, vecs);
    assert_eq!(member(&vm, &result, "maxTrailCount")?.as_i32()?, 1);
    assert_eq!(
        member(&vm, &result, "maxPositionsPerTrailCount")?.as_i32()?,
        3
    );
    for (name, n) in [
        ("frontPositions", 2),
        ("backPositions", 0),
        ("positionCounts", 3),
    ] {
        assert_eq!(
            vm.list_values(member(&vm, &result, name)?.as_object()?)?,
            vec![Value::I32(n)]
        );
    }
    for (p, expected) in vm.list_values(vecs)?.iter().zip(data) {
        assert_eq!(e.layouts.vec4(&mut vm, p)?.to_array(), expected);
    }
    if let Ok(list) = member(&vm, &result, "textureOffsets") {
        assert_eq!(vm.list_values(list.as_object()?)?, vec![Value::F32(0.125)]);
    }
    let renderer = e.managed_type(&vm, "UnityEngine.ParticleSystemRenderer")?;
    let rid = bind::core::add_component(&e, &mut vm, go, &renderer)?;
    let cty = e.managed_type(&vm, "UnityEngine.Camera")?;
    let cid = bind::core::add_component(&e, &mut vm, go, &cty)?;
    let mty = e.managed_type(&vm, "UnityEngine.Mesh")?;
    let mesh = vm.new_object(&mty)?;
    let mid = bind::material::new_asset(&e, &mut vm, mesh, 43, "baked", Fields::default())?;
    let options = e.managed_type(&vm, "UnityEngine.ParticleSystemBakeMeshOptions")?;
    let bake = vm.find_method_by_signature(
        &renderer,
        "BakeTrailsMesh",
        &[mty.clone(), cty.clone(), options],
    )?;
    let boolean = vm.builtin("System.Boolean");
    let old_bake =
        vm.find_method_by_signature(&renderer, "BakeTrailsMesh", &[mty, cty, boolean])?;
    let args = {
        let w = e.world()?;
        [
            w.wrapper(rid)?,
            Value::Object(mesh),
            w.wrapper(cid)?,
            Value::I32(0),
        ]
    };
    vm.invoke(bake.clone(), &args)?;
    let output = bind::mesh::mesh(&e, mid)?;
    assert_eq!(output.positions.len(), 6);
    assert_eq!(output.submeshes[0].indices.len(), 12);
    let clear = vm.find_method(ty.assembly, PS, "Clear", 1)?;
    vm.invoke(clear, &[owner.clone(), Value::I32(0)])?;
    assert_eq!(read(&mut vm)?, 0);
    vm.invoke(old_bake, &args)?;
    assert!(bind::mesh::mesh(&e, mid)?.positions.is_empty());
    publish(
        &e,
        id,
        &Default::default(),
        glam::Mat4::IDENTITY,
        glam::Mat4::IDENTITY,
        true,
    )?;
    let epoch = playback(&e, id)?.restarts;
    let simulate = vm.find_method(ty.assembly, PS, "Simulate", 4)?;
    for i in 0..3 {
        let p = crysirror_vfx::Particle {
            id: 17,
            position: [-(i as f32), 0., 0.],
            previous_position: [0.; 3],
            velocity: [0.; 3],
            age: 0.,
            lifetime: 5.,
            size: [2.; 2],
            color: [1.; 4],
            rotation: 0.,
            ribbon_id: 0,
        };
        e.particles()?.explicit.insert(id, (epoch, i, vec![p]));
        vm.invoke(
            simulate.clone(),
            &[
                owner.clone(),
                Value::F32(0.25),
                Value::I32(0),
                Value::I32(0),
                Value::I32(0),
            ],
        )?;
    }
    assert_eq!(read(&mut vm)?, 4);
    let result = deref(&vm, &arg)?;
    assert_eq!(
        vm.list_values(member(&vm, &result, "positionCounts")?.as_object()?)?,
        vec![Value::I32(3)]
    );
    let newest = vm.list_values(vecs)?[2].clone();
    assert_eq!(
        e.layouts.vec4(&mut vm, &newest)?.to_array(),
        [2., 0., 0., 0.75]
    );
    vm.invoke(bake, &args)?;
    assert_eq!(bind::mesh::mesh(&e, mid)?.positions.len(), 6);
    texture_bake::test_original(&e, &mut vm, &renderer, rid, &args[0], &args[2], mid)?;
    let invalid = vm.default_value(&row)?;
    assert!(vm.invoke(set, &[owner, invalid]).is_err());
    Ok(())
}
