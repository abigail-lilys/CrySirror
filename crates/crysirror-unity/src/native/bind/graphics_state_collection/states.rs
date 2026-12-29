// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.3+ GraphicsState builders. Preserve unrelated fields: one
//! state is assembled by several calls in arbitrary order.
use super::*;
use crate::native::{
    bind::{
        self,
        extras::{get_field, put_fields},
        mesh,
        props::{self, mono6},
    },
    host,
};
use crysirror_dotnet::clr::{Error, TypeHandle};

const MESH: &str = "UnityEngine.Mesh";
const ATTR: &str = "UnityEngine.Rendering.VertexAttributeDescriptor";
const ATTACH: &str = "UnityEngine.Rendering.AttachmentDescriptor";
const PASS: &str = "UnityEngine.Rendering.SubPassDescriptor";

fn set_mesh(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
    // Linux 6000.7 0x2558f20: a null mesh or invalid submesh logs
    // and leaves the previous state unchanged.
    let bad =
        || e.warn("Calling GraphicsState.SetMeshData with invalid mesh or submesh parameters.");
    if a[1].as_native_int()? == 0 {
        bad();
        return Ok(());
    }
    let ty = e.managed_type(vm, MESH)?;
    let obj = mono6::asset_receiver(e, vm, &ty, mesh::CLASS_MESH, &a[1])?;
    let id = e.world()?.id(&obj)?;
    let data = mesh::mesh(e, id)?;
    let Some(sub) = data.submeshes.get(a[2].as_i32()? as usize) else {
        bad();
        return Ok(());
    };
    let mut fields = vec![("topology", Value::I32(sub.topology))];
    let raw = a[3].as_native_int()?;
    if raw != 0 {
        let renderer = i32::try_from(raw).map_err(|_| host("GraphicsState renderer"))?;
        let (class, owner) = {
            let w = e.world()?;
            let o = w.obj(renderer)?;
            (o.class, o.ty.clone())
        };
        let base = e.managed_type(vm, "UnityEngine.Renderer")?;
        if !crate::player_resources::derives(vm, &owner, &base)
            .map_err(crate::native::anyhow_err)?
        {
            return Err(host("GraphicsState expected Renderer"));
        }
        mono6::component_receiver(e, vm, &owner, class, &a[3])?;
        // 0x2559152 tests bits 6..7 of +0x120, also read by
        // Renderer.get_shadowCastingMode at 0x2cdfcce. TwoSided forces Off.
        let shadows = props::get_num(e, renderer, "m_CastShadows", 1.)? as i32;
        let w = e.world()?;
        let tr = w.transform_of(w.owner(renderer)?)?;
        let mirrored = w.world_matrix(tr)?.determinant() < 0.;
        fields.push((
            "forceCullMode",
            Value::I32(if shadows == 2 { 0 } else { -1 }),
        ));
        fields.push(("negativeScale", Value::I32(i32::from(mirrored))));
    }
    // Use the same decoder as Mesh.GetVertexAttributes, including layouts
    // imported from serialized meshes and explicit per-stream descriptors.
    let getter = vm.find_method(ty.assembly, MESH, "GetVertexAttributes", 0)?;
    let array = vm
        .invoke(getter, &[obj])?
        .ok_or_else(|| host("missing vertex descriptors"))?;
    let _root = vm.root(array.as_object()?)?;
    let mut attrs = vm
        .array_values(&array)?
        .into_iter()
        .map(|v| {
            Ok((
                get_field(vm, &v, "<attribute>k__BackingField")?.as_i32()?,
                v,
            ))
        })
        .collect::<R<Vec<_>>>()?;
    // 0x25590d6 traverses the 14 channels by attribute number, not stream.
    attrs.sort_by_key(|x| x.0);
    let elem = e.managed_type(vm, ATTR)?;
    let out = vm.new_array(elem, attrs.into_iter().map(|x| x.1).collect())?;
    fields.push(("vertexAttributes", Value::Object(out)));
    put_fields(vm, &a[0], &fields)
}

fn snapshot(vm: &mut Runtime, elem: &TypeHandle, span: &Value) -> R<Value> {
    let n = usize::try_from(get_field(vm, span, "length")?.as_i32()?)
        .ok()
        .filter(|&n| n <= crate::MAX_OBJECTS)
        .ok_or_else(|| host("bad render pass descriptor count"))?;
    let stride = vm
        .unmanaged_size(elem)?
        .filter(|&s| s > 0)
        .ok_or_else(|| host("invalid render pass descriptor layout"))?;
    let bytes = n
        .checked_mul(stride)
        .ok_or_else(|| host("render pass descriptor size overflow"))?;
    if bytes == 0 {
        return Ok(Value::Object(vm.new_array(elem.clone(), vec![])?));
    }
    let p = get_field(vm, span, "begin")?.as_native_int()? as usize;
    vm.check_owned_guest_range(p, bytes)?;
    let image = vm.read_native(p, bytes)?;
    Ok(Value::Object(vm.array_from_native_image(
        elem,
        &[n],
        image,
    )?))
}

fn set_pass(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<()> {
    // 0x25583b0 copies both inputs. sampleCount at +0xf8, then
    // subPassIndex/depthAttachmentIndex/shadingRateIndex at +ec/e8/f0.
    let attach = e.managed_type(vm, ATTACH)?;
    let passes = e.managed_type(vm, PASS)?;
    let attachments = snapshot(vm, &attach, &a[2])?;
    let _attachments = vm.root(attachments.as_object()?)?;
    let subpasses = snapshot(vm, &passes, &a[3])?;
    let _subpasses = vm.root(subpasses.as_object()?)?;
    let mut builtin = false;
    let mut backbuffer = false;
    // Jump table 0x3cb92c: BuiltinRenderTextureType.None (0)
    // clears multiview. CameraTarget (2) and Depth (3) also clear the
    // projection inversion flag. External surfaces need native XR data.
    for item in vm.array_values(&attachments)? {
        let target = get_field(vm, &item, "m_LoadStoreTarget")?;
        match get_field(vm, &target, "m_Type")?.as_i32()? {
            -3 | -2 => {
                return Err(Error::Unsupported(
                    "GraphicsState external attachment surface".into(),
                ));
            }
            0 => builtin = true,
            2 | 3 => {
                builtin = true;
                backbuffer = true;
            }
            _ => {}
        }
    }
    let mut fields = vec![
        ("attachments", attachments),
        ("subPasses", subpasses),
        ("sampleCount", a[1].clone()),
        ("subPassIndex", a[4].clone()),
        ("depthAttachmentIndex", a[5].clone()),
        ("shadingRateIndex", a[6].clone()),
    ];
    if builtin {
        fields.push(("multiviewCount", Value::I32(0)));
    }
    if backbuffer {
        fields.push(("invertProjection", Value::I32(0)));
    }
    put_fields(vm, &a[0], &fields)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared, owner: &str) {
    let Some(asm) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id))
            .then_some(i)
    }) else {
        return;
    };
    let owner = format!("{owner}+GraphicsState");
    for (name, n) in [
        ("SetMeshData_Injected", 4),
        ("SetRenderPassData_Internal_Injected", 7),
    ] {
        if !bind::native_entry(vm, asm, &owner, name, n).is_some_and(|s| !s.has_this) {
            continue;
        }
        let e = e.clone();
        vm.bind_named(&owner, name, n, true, move |vm, a| {
            if n == 4 {
                set_mesh(&e, vm, a)?
            } else {
                set_pass(&e, vm, a)?
            }
            Ok(None)
        });
    }
}
#[test]
#[ignore = "requires original Unity 6000.3–7 Linux CoreModule"]
fn original_graphics_state_builders() -> anyhow::Result<()> {
    use crate::native::{
        gfx::{MeshData, SubMesh},
        session,
    };
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let ver = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&ver, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let owner = if vm.find_type(asm, STD_GSC).is_ok() {
        STD_GSC
    } else {
        EXP_GSC
    };
    let owner = format!("{owner}+GraphicsState");
    let state = vm.find_type(asm, &owner)?;
    let blank = vm.default_value(&state)?;
    let carrier = vm.new_array(state, vec![blank])?;
    let _root = vm.root(carrier)?;
    let slot = Value::ByRef(ManagedByRef::ArrayElement {
        array: carrier,
        index: 0,
    });
    put_fields(
        &mut vm,
        &slot,
        &[
            ("sampleCount", Value::I32(7)),
            ("negativeScale", Value::I32(1)),
            ("multiviewCount", Value::I32(3)),
        ],
    )?;
    let value = |vm: &Runtime, key: &str| get_field(vm, &slot, key);
    let mesh = vm.find_type(asm, MESH)?;
    let obj = Value::Object(vm.new_object(&mesh)?);
    let _mesh = vm.root(obj.as_object()?)?;
    let ctor = vm.find_method(asm, MESH, ".ctor", 0)?;
    vm.invoke(ctor, std::slice::from_ref(&obj))?;
    let id = e.world()?.id(&obj)?;
    e.gfx()?.meshes.insert(
        id,
        std::sync::Arc::new(MeshData {
            positions: vec![glam::Vec3::X, glam::Vec3::Y],
            normals: vec![glam::Vec3::Z; 2],
            submeshes: vec![SubMesh {
                topology: 3,
                indices: vec![0, 1],
                base_vertex: 0,
            }],
            ..Default::default()
        }),
    );
    let set = vm.find_method(asm, &owner, "SetMeshData", 3)?;
    for sub in [0, -1, 5] {
        vm.invoke(
            set.clone(),
            &[slot.clone(), obj.clone(), Value::I32(sub), Value::Null],
        )?;
        assert_eq!(value(&vm, "topology")?, Value::I32(3));
        assert_eq!(value(&vm, "negativeScale")?, Value::I32(1));
        assert_eq!(value(&vm, "sampleCount")?, Value::I32(7));
        let attrs = vm.array_values(&value(&vm, "vertexAttributes")?)?;
        assert_eq!(attrs.len(), 2);
        for (i, v) in attrs.iter().enumerate() {
            assert_eq!(
                e.layouts.read(&mut vm, ATTR, v)?,
                vec![i as f32, 0., 3., 0.]
            );
        }
    }
    let scene = e.world()?.new_scene("Builders", "Builders.unity", 0);
    {
        let mut w = e.world()?;
        w.active_scene = scene;
        w.scene_mut(scene).unwrap().loaded = true;
    }
    let go = bind::core::create_game_object(&e, &mut vm, None, "Caster", false)?;
    let tr = e.world()?.transform_of(go)?;
    let renderer = vm.find_type(asm, "UnityEngine.MeshRenderer")?;
    let renderer = bind::core::add_component(&e, &mut vm, go, &renderer)?;
    let wrapper = e.world()?.wrapper(renderer)?;
    let cast = vm.find_method(asm, "UnityEngine.Renderer", "set_shadowCastingMode", 1)?;
    for (mode, x, cull, negative) in [(1, 1., -1, 0), (2, -1., 0, 1)] {
        vm.invoke(cast.clone(), &[wrapper.clone(), Value::I32(mode)])?;
        e.world()?.tr_mut(tr)?.scale.x = x;
        vm.invoke(
            set.clone(),
            &[slot.clone(), obj.clone(), Value::I32(0), wrapper.clone()],
        )?;
        assert_eq!(value(&vm, "forceCullMode")?, Value::I32(cull));
        assert_eq!(value(&vm, "negativeScale")?, Value::I32(negative));
    }
    let set = vm.find_method(asm, &owner, "SetRenderPassData", 6)?;
    let params = vm
        .assembly(asm)?
        .method(set.token)?
        .signature
        .params
        .clone();
    let mut arrays = Vec::new();
    let mut memory = Vec::new();
    for (param, element, n) in [(&params[1], ATTACH, 2usize), (&params[2], PASS, 1)] {
        let ty = vm.signature_type(asm, param, &[], &[])?;
        let element = vm.find_type(asm, element)?;
        let stride = vm.unmanaged_size(&element)?.unwrap();
        let ptr = vm.allocate_domain_storage(stride * n, 8)?;
        vm.write_native(ptr, &vec![0; stride * n])?;
        if n == 2 {
            vm.write_native(ptr + stride + 8, &8i32.to_le_bytes())?;
        }
        let Value::Struct(mut value) = vm.default_value(&ty)? else {
            unreachable!()
        };
        for (field, v) in &mut value.fields {
            match vm
                .assembly(field.assembly)?
                .field(field.token)?
                .name
                .as_str()
            {
                "m_Buffer" => *v = Value::NativeInt(ptr as isize),
                "m_Length" => *v = Value::I32(n as i32),
                _ => {}
            }
        }
        arrays.push(Value::Struct(value));
        memory.push(ptr);
    }
    vm.invoke(
        set,
        &[
            slot.clone(),
            Value::I32(4),
            arrays[0].clone(),
            arrays[1].clone(),
            Value::I32(0),
            Value::I32(1),
            Value::I32(-1),
        ],
    )?;
    for ptr in memory {
        vm.release_domain_storage(ptr)?;
    }
    assert_eq!(value(&vm, "sampleCount")?, Value::I32(4));
    assert_eq!(value(&vm, "depthAttachmentIndex")?, Value::I32(1));
    assert_eq!(value(&vm, "shadingRateIndex")?, Value::I32(-1));
    assert_eq!(value(&vm, "multiviewCount")?, Value::I32(0));
    assert_eq!(value(&vm, "topology")?, Value::I32(3));
    let attach = vm.array_values(&value(&vm, "attachments")?)?;
    assert_eq!(attach.len(), 2);
    assert_eq!(get_field(&vm, &attach[1], "m_Format")?, Value::I32(8));
    assert_eq!(vm.array_values(&value(&vm, "subPasses")?)?.len(), 1);
    Ok(())
}
