// SPDX-License-Identifier: MPL-2.0
//! Verified Linux Mono Material texture tiling/offset ABIs.
use super::super::{CLASS_MATERIAL, material};
use super::{CORE, MATERIAL, register};
use crate::native::{
    Shared,
    bind::{managed_utf16::typed_referenced_value, props::mono6},
    gfx::TexEnv,
    host,
};
use crysirror_dotnet::clr::{Runtime, metadata::TypeSig};
use glam::{Vec2, Vec4};

const VEC2: &str = "UnityEngine.Vector2";
const VEC4: &str = "UnityEngine.Vector4";

fn default_slot() -> TexEnv {
    TexEnv {
        texture: None,
        scale: Vec2::ONE,
        offset: Vec2::ZERO,
    }
}

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(engine, a.module_version_id))
    else {
        return;
    };
    let (Ok(mat), Ok(vec2), Ok(vec4)) = (
        vm.find_type(asm, MATERIAL),
        vm.find_type(asm, VEC2),
        vm.find_type(asm, VEC4),
    ) else {
        return;
    };

    for (method, set_scale) in [
        ("SetTextureScaleImpl_Injected", true),
        ("SetTextureOffsetImpl_Injected", false),
    ] {
        let owner = mat.clone();
        let ty = vec2.clone();
        register(
            vm,
            engine,
            asm,
            MATERIAL,
            method,
            &["System.IntPtr", "System.Int32", "UnityEngine.Vector2&"],
            &[
                TypeSig::I,
                TypeSig::I4,
                TypeSig::ByRef(Box::new(TypeSig::ValueType(vec2.token))),
            ],
            &TypeSig::Void,
            move |e, vm, args| {
                let [receiver, property, value] = args else {
                    return Err(host("unexpected Material texture scale/offset setter ABI"));
                };
                let object = mono6::asset_receiver(e, vm, &owner, CLASS_MATERIAL, receiver)?;
                let id = e.world()?.id(&object)?;
                let property_id = property.as_i32()?;
                let property = e.gfx()?.property_name(property_id);
                let value = typed_referenced_value(vm, value, &ty)?;
                let value = e.layouts.vec2(vm, &value)?;
                super::tracking::write(e, vm, id, property_id, |data| {
                    let slot = data.textures.entry(property).or_insert_with(default_slot);
                    if set_scale {
                        slot.scale = value;
                    } else {
                        slot.offset = value;
                    }
                })?;
                Ok(None)
            },
        );
    }

    register(
        vm,
        engine,
        asm,
        MATERIAL,
        "GetTextureScaleAndOffsetImpl_Injected",
        &["System.IntPtr", "System.Int32", "UnityEngine.Vector4&"],
        &[
            TypeSig::I,
            TypeSig::I4,
            TypeSig::ByRef(Box::new(TypeSig::ValueType(vec4.token))),
        ],
        &TypeSig::Void,
        move |e, vm, args| {
            let [receiver, property, output] = args else {
                return Err(host("unexpected Material texture scale/offset getter ABI"));
            };
            let object = mono6::asset_receiver(e, vm, &mat, CLASS_MATERIAL, receiver)?;
            let id = e.world()?.id(&object)?;
            let property = e.gfx()?.property_name(property.as_i32()?);
            typed_referenced_value(vm, output, &vec4)?;
            let slots = material(e, vm, id)?;
            let (scale, offset) = slots
                .textures
                .get(&property)
                .map_or((Vec2::ONE, Vec2::ZERO), |slot| (slot.scale, slot.offset));
            e.layouts
                .put_vec4(vm, output, Vec4::new(scale.x, scale.y, offset.x, offset.y))?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{
        bind,
        bind::material::{CLASS_SHADER, CLASS_TEXTURE_2D, Fields, new_asset},
        gfx::Pixels,
        render::static_world::programs::test_vec4_material_property,
        session,
    };
    use anyhow::Context;
    use crysirror_dotnet::clr::{MethodHandle, Value};
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "requires exact original 2023 / Unity 6 Linux Mono CoreModule"]
    fn original_material_texture_uv_reaches_renderer_uniforms() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let sc = dir.join("UnityEngine.ScriptingModule.dll");
        if sc.is_file() {
            vm.load_assembly(&fs::read(sc)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let sc = PathBuf::from(support).join("Unity.Scripting.dll");
            if sc.is_file() {
                vm.load_assembly(&fs::read(sc)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);

        let mat_ty = vm.find_type(asm, MATERIAL)?;
        let shader_ty = vm.find_type(asm, "UnityEngine.Shader")?;
        let texture = vm.find_type(asm, "UnityEngine.Texture")?;
        let texture2d = vm.find_type(asm, "UnityEngine.Texture2D")?;
        let vec2 = vm.find_type(asm, VEC2)?;
        let method =
            |vm: &Runtime, name: &str, params: &[TypeSig]| -> anyhow::Result<MethodHandle> {
                let m = vm
                    .assembly(asm)?
                    .methods
                    .iter()
                    .find(|m| {
                        m.owner == mat_ty.token
                            && m.name == name
                            && m.signature.params == params
                            && m.body.is_some()
                    })
                    .with_context(|| format!("actual Material.{name} overload"))?;
                Ok(MethodHandle::new(asm, m.token))
            };
        let mat = Value::Object(vm.new_object(&mat_ty)?);
        let _mat = vm.root(mat.as_object()?)?;
        let copy = Value::Object(vm.new_object(&mat_ty)?);
        let _copy = vm.root(copy.as_object()?)?;
        let shader = Value::Object(vm.new_object(&shader_ty)?);
        let _shader = vm.root(shader.as_object()?)?;
        new_asset(
            &e,
            &mut vm,
            shader.as_object()?,
            CLASS_SHADER,
            "UV Binding Fixture",
            Fields::default(),
        )?;
        let make = method(&vm, ".ctor", &[TypeSig::Class(shader_ty.token)])?;
        vm.invoke(make, &[mat.clone(), shader])?;
        let mat_id = e.world()?.id(&mat)?;
        let name = Value::Object(vm.string("_SurfaceTex")?);
        let _name = vm.root(name.as_object()?)?;
        let alt = Value::Object(vm.string("_OtherSlot")?);
        let _alt = vm.root(alt.as_object()?)?;

        let set_scale = method(
            &vm,
            "SetTextureScale",
            &[TypeSig::String, TypeSig::ValueType(vec2.token)],
        )?;
        let set_offset = method(
            &vm,
            "SetTextureOffset",
            &[TypeSig::String, TypeSig::ValueType(vec2.token)],
        )?;
        let get_scale = method(&vm, "GetTextureScale", &[TypeSig::String])?;
        let get_offset = method(&vm, "GetTextureOffset", &[TypeSig::String])?;
        let read = |vm: &mut Runtime,
                    method: &MethodHandle,
                    owner: &Value,
                    name: &Value|
         -> anyhow::Result<Vec2> {
            let result = vm
                .invoke(method.clone(), &[owner.clone(), name.clone()])?
                .context("Vector2 result from original CIL")?;
            Ok(e.layouts.vec2(vm, &result)?)
        };
        let st = |vm: &mut Runtime, id| -> anyhow::Result<Option<Vec4>> {
            let data = material(&e, vm, id)?;
            Ok(test_vec4_material_property(&e, &data, "_SurfaceTex_ST")?)
        };
        assert_eq!(read(&mut vm, &get_scale, &mat, &name)?, Vec2::ONE);
        assert_eq!(read(&mut vm, &get_offset, &mat, &name)?, Vec2::ZERO);

        let negative = Vec2::new(2.5, -0.5);
        let shift = Vec2::new(-0.125, 0.75);
        let v = e.layouts.new_vec2(&mut vm, shift)?;
        vm.invoke(set_offset, &[mat.clone(), name.clone(), v])?;
        assert_eq!(read(&mut vm, &get_scale, &mat, &name)?, Vec2::ONE);
        assert_eq!(
            st(&mut vm, mat_id)?,
            Some(Vec4::new(1.0, 1.0, shift.x, shift.y))
        );
        let v = e.layouts.new_vec2(&mut vm, negative)?;
        vm.invoke(set_scale.clone(), &[mat.clone(), name.clone(), v])?;
        assert_eq!(read(&mut vm, &get_scale, &mat, &name)?, negative);
        assert_eq!(read(&mut vm, &get_offset, &mat, &name)?, shift);
        assert_eq!(read(&mut vm, &get_scale, &mat, &alt)?, Vec2::ONE);

        let tex = Value::Object(vm.new_object(&texture2d)?);
        let _tex = vm.root(tex.as_object()?)?;
        let id = new_asset(
            &e,
            &mut vm,
            tex.as_object()?,
            CLASS_TEXTURE_2D,
            "Authored UV Probe",
            Fields::default(),
        )?;
        e.gfx()?.textures.insert(
            id,
            Pixels {
                width: 2,
                height: 4,
                rgba: [31; 32].into(),
                revision: 1,
            },
        );
        let put = method(
            &vm,
            "SetTexture",
            &[TypeSig::String, TypeSig::Class(texture.token)],
        )?;
        let read_texture = method(&vm, "GetTexture", &[TypeSig::String])?;
        vm.invoke(put.clone(), &[mat.clone(), name.clone(), tex.clone()])?;
        assert_eq!(
            vm.invoke(read_texture.clone(), &[mat.clone(), name.clone()])?,
            Some(tex)
        );
        let before = Vec4::new(negative.x, negative.y, shift.x, shift.y);
        assert_eq!(st(&mut vm, mat_id)?, Some(before));
        let data = material(&e, &mut vm, mat_id)?;
        assert_eq!(
            test_vec4_material_property(&e, &data, "_SurfaceTex_TexelSize")?,
            Some(Vec4::new(0.5, 0.25, 2.0, 4.0))
        );
        let ctor = method(&vm, ".ctor", &[TypeSig::Class(mat_ty.token)])?;
        vm.invoke(ctor, &[copy.clone(), mat.clone()])?;
        let copy_id = e.world()?.id(&copy)?;
        let v = e.layouts.new_vec2(&mut vm, Vec2::ZERO)?;
        vm.invoke(set_scale, &[mat.clone(), name.clone(), v])?;
        assert_eq!(
            st(&mut vm, mat_id)?,
            Some(Vec4::new(0.0, 0.0, shift.x, shift.y))
        );
        assert_eq!(st(&mut vm, copy_id)?, Some(before));
        vm.invoke(put, &[copy.clone(), name.clone(), Value::Null])?;
        assert_eq!(
            vm.invoke(read_texture, &[copy.clone(), name.clone()])?,
            Some(Value::Null)
        );
        assert_eq!(st(&mut vm, copy_id)?, Some(before));
        assert_eq!(read(&mut vm, &get_offset, &copy, &name)?, shift);
        eprintln!(
            "{version}: original UV setters/getters, owned texture and copy/clear drove actual renderer _ST and _TexelSize constant lookups"
        );
        Ok(())
    }
}
