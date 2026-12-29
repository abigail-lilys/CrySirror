// SPDX-License-Identifier: MPL-2.0
//! Exact recent Mono material matrices and Texture2D slots.
use super::super::{CLASS_MATERIAL, CLASS_TEXTURE_2D, material};
use super::{CORE, MATERIAL, register};
use crate::native::{
    Shared,
    bind::{managed_utf16::typed_referenced_value, props::mono6},
    gfx::TexEnv,
    host,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig};
use glam::{Mat4, Vec2};

const MATRIX: &str = "UnityEngine.Matrix4x4";
const TEXTURE: &str = "UnityEngine.Texture";
const TEXTURE_2D: &str = "UnityEngine.Texture2D";

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(engine, a.module_version_id))
    else {
        return;
    };
    let (Ok(mat), Ok(matrix), Ok(texture), Ok(two_d)) = (
        vm.find_type(asm, MATERIAL),
        vm.find_type(asm, MATRIX),
        vm.find_type(asm, TEXTURE),
        vm.find_type(asm, TEXTURE_2D),
    ) else {
        return;
    };
    let matrix_params = [
        TypeSig::I,
        TypeSig::I4,
        TypeSig::ByRef(Box::new(TypeSig::ValueType(matrix.token))),
    ];
    for (name, getter) in [
        ("GetMatrixImpl_Injected", true),
        ("SetMatrixImpl_Injected", false),
    ] {
        let owner = mat.clone();
        let typed = matrix.clone();
        register(
            vm,
            engine,
            asm,
            MATERIAL,
            name,
            &["System.IntPtr", "System.Int32", "UnityEngine.Matrix4x4&"],
            &matrix_params,
            &TypeSig::Void,
            move |e, vm, args| {
                let [raw, property, reference] = args else {
                    return Err(host("unexpected Material matrix ABI"));
                };
                let object = mono6::asset_receiver(e, vm, &owner, CLASS_MATERIAL, raw)?;
                let id = e.world()?.id(&object)?;
                let key = e.gfx()?.property_name(property.as_i32()?);
                let v = typed_referenced_value(vm, reference, &typed)?;
                if getter {
                    let m = material(e, vm, id)?
                        .matrices
                        .get(&key)
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    e.layouts.put_mat4(vm, reference, m)?;
                } else {
                    let m = e.layouts.mat4(vm, &v)?;
                    super::tracking::write(e, vm, id, property.as_i32()?, |data| {
                        data.matrices.insert(key, m);
                    })?;
                }
                Ok(None)
            },
        );
    }

    let owner = mat.clone();
    let input = two_d.clone();
    register(
        vm,
        engine,
        asm,
        MATERIAL,
        "SetTextureImpl_Injected",
        &["System.IntPtr", "System.Int32", "System.IntPtr"],
        &[TypeSig::I, TypeSig::I4, TypeSig::I],
        &TypeSig::Void,
        move |e, vm, args| {
            let [raw, property, reference] = args else {
                return Err(host("unexpected Material texture slot ABI"));
            };
            let object = mono6::asset_receiver(e, vm, &owner, CLASS_MATERIAL, raw)?;
            let id = e.world()?.id(&object)?;
            let key = e.gfx()?.property_name(property.as_i32()?);
            let source = if matches!(reference, Value::NativeInt(0)) {
                None
            } else {
                let typed = mono6::asset_receiver(e, vm, &input, CLASS_TEXTURE_2D, reference)?;
                Some(e.world()?.id(&typed)?)
            };
            super::tracking::write(e, vm, id, property.as_i32()?, |data| {
                data.textures
                    .entry(key)
                    .or_insert(TexEnv {
                        texture: None,
                        scale: Vec2::ONE,
                        offset: Vec2::ZERO,
                    })
                    .texture = source;
            })?;
            Ok(None)
        },
    );
    let managed = engine.unity_version == "2023.1.22f1";
    let ret = if managed {
        TypeSig::Class(texture.token)
    } else {
        if !mono6::install_owned_handle_marshaller(vm, engine) {
            return;
        }
        TypeSig::I
    };
    register(
        vm,
        engine,
        asm,
        MATERIAL,
        "GetTextureImpl_Injected",
        &["System.IntPtr", "System.Int32"],
        &[TypeSig::I, TypeSig::I4],
        &ret,
        move |e, vm, args| {
            let [raw, property] = args else {
                return Err(host("unexpected Material texture slot getter ABI"));
            };
            let object = mono6::asset_receiver(e, vm, &mat, CLASS_MATERIAL, raw)?;
            let id = e.world()?.id(&object)?;
            let key = e.gfx()?.property_name(property.as_i32()?);
            let source = material(e, vm, id)?
                .textures
                .get(&key)
                .and_then(|s| s.texture);
            let mut w = e.world()?;
            if let Some(id) = source
                && let Some(o) = w.objects.get(&id)
            {
                if o.class != CLASS_TEXTURE_2D || o.ty != two_d {
                    return Err(host("unverified Material texture slot type"));
                }
                return Ok(Some(if managed {
                    w.wrapper(id)?
                } else {
                    Value::NativeInt(w.marshal_handle(vm, id)?)
                }));
            }
            Ok(Some(if managed {
                Value::Null
            } else {
                Value::NativeInt(0)
            }))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::bind::material::{CLASS_SHADER, Fields, new_asset};
    use crate::native::{bind, gfx::Pixels, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::MethodHandle;
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "requires the ten exact original Linux Mono Material/Texture CoreModules"]
    fn original_material_matrix_and_texture_accessors_share_renderer_state() -> anyhow::Result<()> {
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
        let matrix_ty = vm.find_type(asm, MATRIX)?;
        let shader_ty = vm.find_type(asm, "UnityEngine.Shader")?;
        let texture_ty = vm.find_type(asm, TEXTURE)?;
        let two_d = vm.find_type(asm, TEXTURE_2D)?;
        let overload = |vm: &Runtime, name: &str, ps: &[TypeSig]| -> anyhow::Result<MethodHandle> {
            let d = vm
                .assembly(asm)?
                .methods
                .iter()
                .find(|m| {
                    m.owner == mat_ty.token
                        && m.name == name
                        && m.signature.params == ps
                        && m.body.is_some()
                })
                .with_context(|| format!("original public Material.{name}({ps:?})"))?;
            Ok(MethodHandle::new(asm, d.token))
        };
        let mat = Value::Object(vm.new_object(&mat_ty)?);
        let duplicate = Value::Object(vm.new_object(&mat_ty)?);
        let _mat_root = vm.root(mat.as_object()?)?;
        let _duplicate_root = vm.root(duplicate.as_object()?)?;
        let shader = Value::Object(vm.new_object(&shader_ty)?);
        let _shader_root = vm.root(shader.as_object()?)?;
        new_asset(
            &e,
            &mut vm,
            shader.as_object()?,
            CLASS_SHADER,
            "Matrix and Texture Probe",
            Fields::default(),
        )?;
        vm.invoke(
            overload(&vm, ".ctor", &[TypeSig::Class(shader_ty.token)])?,
            &[mat.clone(), shader.clone()],
        )?;
        let mat_id = e.world()?.id(&mat)?;

        let tex = Value::Object(vm.new_object(&two_d)?);
        let _tex_root = vm.root(tex.as_object()?)?;
        let tex_id = new_asset(
            &e,
            &mut vm,
            tex.as_object()?,
            CLASS_TEXTURE_2D,
            "Authored 2x1 Texels",
            Fields::default(),
        )?;
        let rgba: [u8; 8] = [213, 71, 34, 255, 73, 99, 28, 161];
        e.gfx()?.textures.insert(
            tex_id,
            Pixels {
                width: 2,
                height: 1,
                rgba: rgba.into(),
                revision: 1,
            },
        );

        let matrix_name = Value::Object(vm.string("_ProbeMatrix")?);
        let tex_name = Value::Object(vm.string("_ProbeTexture")?);
        let _matrix_name = vm.root(matrix_name.as_object()?)?;
        let _tex_name = vm.root(tex_name.as_object()?)?;
        let get_matrix = overload(&vm, "GetMatrix", &[TypeSig::String])?;
        let set_matrix = overload(
            &vm,
            "SetMatrix",
            &[TypeSig::String, TypeSig::ValueType(matrix_ty.token)],
        )?;
        let get_tex = overload(&vm, "GetTexture", &[TypeSig::String])?;
        let set_tex = overload(
            &vm,
            "SetTexture",
            &[TypeSig::String, TypeSig::Class(texture_ty.token)],
        )?;

        assert_eq!(
            vm.invoke(get_tex.clone(), &[mat.clone(), tex_name.clone()])?,
            Some(Value::Null)
        );
        // Deliberately nonsymmetric so that a transposed or scalar-only copy fails.
        let expected = [
            0.75, 0.5, 0.3, 0.125, -1.0, 1.5, -2.5, 4.0, -0.25, 2.75, -0.75, 0.25, 3.0, -4.0, 5.0,
            1.0,
        ];
        let matrix = e.layouts.make(&mut vm, MATRIX, &expected)?;
        vm.invoke(
            set_matrix.clone(),
            &[mat.clone(), matrix_name.clone(), matrix],
        )?;
        vm.invoke(
            set_tex.clone(),
            &[mat.clone(), tex_name.clone(), tex.clone()],
        )?;
        let read = |vm: &mut Runtime, owner: &Value| -> anyhow::Result<Mat4> {
            let result = vm
                .invoke(get_matrix.clone(), &[owner.clone(), matrix_name.clone()])?
                .context("original public Matrix4x4 result")?;
            Ok(e.layouts.mat4(vm, &result)?)
        };
        assert_eq!(read(&mut vm, &mat)?.to_cols_array(), expected);
        assert_eq!(
            material(&e, &mut vm, mat_id)?.matrices["_ProbeMatrix"].to_cols_array(),
            expected
        );
        assert_eq!(
            material(&e, &mut vm, mat_id)?.textures["_ProbeTexture"].texture,
            Some(tex_id)
        );
        assert_eq!(&*e.gfx()?.textures[&tex_id].rgba, &rgba);

        let copy = overload(&vm, ".ctor", &[TypeSig::Class(mat_ty.token)])?;
        vm.invoke(copy, &[duplicate.clone(), mat.clone()])?;
        let mut cached = None;
        for i in 0..8 {
            let target = if i % 2 == 0 { &mat } else { &duplicate };
            assert_eq!(
                vm.invoke(get_tex.clone(), &[target.clone(), tex_name.clone()])?,
                Some(tex.clone())
            );
            if version != "2023.1.22f1" {
                let handle = e.world()?.marshal_handle(&mut vm, tex_id)?;
                assert!(vm.gc_handle_targets(handle, tex.as_object()?));
                assert_eq!(*cached.get_or_insert(handle), handle);
                vm.collect_garbage()?;
            }
        }
        let identity = e
            .layouts
            .make(&mut vm, MATRIX, &Mat4::IDENTITY.to_cols_array())?;
        vm.invoke(set_matrix, &[mat.clone(), matrix_name.clone(), identity])?;
        assert_eq!(read(&mut vm, &mat)?, Mat4::IDENTITY);
        assert_eq!(read(&mut vm, &duplicate)?.to_cols_array(), expected);
        vm.invoke(set_tex, &[mat.clone(), tex_name.clone(), Value::Null])?;
        assert_eq!(
            vm.invoke(get_tex.clone(), &[mat, tex_name.clone()])?,
            Some(Value::Null)
        );
        assert_eq!(
            vm.invoke(get_tex.clone(), &[duplicate.clone(), tex_name.clone()])?,
            Some(tex)
        );
        e.world()?.forget(&mut vm, tex_id)?;
        assert_eq!(
            vm.invoke(get_tex, &[duplicate, tex_name])?,
            Some(Value::Null)
        );
        if let Some(handle) = cached {
            assert!(vm.materialize_gc_handle(handle).is_err());
        }
        eprintln!(
            "{version}: actual public Material CIL preserved columns, authored Texture2D pixels and wrapper identity across copies/GC, verified null and retirement"
        );
        Ok(())
    }
}
