// SPDX-License-Identifier: MPL-2.0
//! SpriteRendererDataAccessExtensions uses a static bridge, unlike the
//! instance methods on MeshRenderer. Both feed the same per-draw uint.
use super::RENDER_2019;
use crate::managed::Value as Field;
use crate::native::{
    Shared,
    bind::props::{self, mono6},
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const FIELD: &str = "m_ShaderUserValue";
const RENDERER: &str = "UnityEngine.SpriteRenderer";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let (Ok(owner), Ok(ty)) = (vm.find_type(asm, RENDER_2019), vm.find_type(asm, RENDERER)) else {
        return;
    };
    use TypeSig::{I, U4, Void};
    for (name, params, ret) in [
        ("SetShaderUserValue_Injected", vec![I, U4], Void),
        ("GetShaderUserValue_Injected", vec![I], U4),
    ] {
        if !vm
            .find_method(asm, RENDER_2019, name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| d.owner == owner.token && mono6::matches_call(d, &params, &ret))
        {
            continue;
        }
        let (e, ty) = (e.clone(), ty.clone());
        let keys = ["System.IntPtr", "System.UInt32"];
        vm.bind(
            MethodKey::new(RENDER_2019, name, &keys[..params.len()], true),
            move |vm, a| {
                let obj = mono6::component_receiver(&e, vm, &ty, 212, &a[0])?;
                let id = e.world()?.id(&obj)?;
                if let Some(value) = a.get(1) {
                    let bits = value.as_i32()? as u32;
                    props::update_fields(&e, id, |f| {
                        props::set_field(f, FIELD, Field::Int(i64::from(bits)))
                    })?;
                    Ok(None)
                } else {
                    Ok(Some(Value::I32(props::with_fields(&e, id, |f, _| {
                        f.int(FIELD).unwrap_or(0) as i32
                    })?)))
                }
            },
        );
    }
}

#[test]
#[ignore = "requires original Linux Mono 6000.3-6000.7 modules"]
fn original_sprite_user_value_uniform() -> anyhow::Result<()> {
    use crate::native::{bind, render::static_world::programs::renderer_layer_uniform, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for module in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
    ] {
        let path = dir.join(module);
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e =
        session::empty_engine_for_target(&env::var("UNITY_FRAMEWORK_VERSION")?, [32, 32], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Test", "Test.unity", 0);
    e.world()?.active_scene = scene;
    let mat_ty = vm.find_type(asm, "UnityEngine.Material")?;
    let mat = vm.new_object(&mat_ty)?;
    let id =
        bind::material::new_asset(&e, &mut vm, mat, 21, "Sprites-Default", Default::default())?;
    e.gfx()?.materials.insert(id, Default::default());
    let ty = vm.find_type(asm, RENDERER)?;
    let mut make = || -> anyhow::Result<_> {
        let go = bind::core::create_game_object(&e, &mut vm, None, "Renderer", false)?;
        let rid = bind::core::add_component(&e, &mut vm, go, &ty)?;
        let obj = e.world()?.wrapper(rid)?;
        Ok((rid, obj))
    };
    let (id, a) = make()?;
    let (other, b) = make()?;
    let set = vm.find_method(asm, RENDER_2019, "SetShaderUserValue", 2)?;
    let get = vm.find_method(asm, RENDER_2019, "GetShaderUserValue", 1)?;
    for m in [&set, &get] {
        assert!(vm.assembly(asm)?.method(m.token)?.body.is_some());
    }
    props::update_fields(&e, id, |f| {
        props::set_field(f, "m_RenderingLayerMask", Field::Int(0x80000005))
    })?;
    vm.invoke(set.clone(), &[b.clone(), Value::I32(71)])?;
    for bits in [0x80000001u32, 0x7fc0abcd, 0xffffffff, 0] {
        vm.invoke(set.clone(), &[a.clone(), Value::I32(bits as i32)])?;
        assert_eq!(
            vm.invoke(get.clone(), std::slice::from_ref(&a))?,
            Some(Value::I32(bits as i32))
        );
        assert_eq!(renderer_layer_uniform(&e, id), [0x80000005, bits, 0, 0]);
        assert_eq!(renderer_layer_uniform(&e, other)[1], 71);
    }
    assert!(vm.invoke(get, &[Value::Null]).is_err());
    Ok(())
}
