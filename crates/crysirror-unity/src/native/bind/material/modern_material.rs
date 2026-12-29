// SPDX-License-Identifier: MPL-2.0
//! Typed Material constructors and scalar/RGBA properties carried by recent
//! Mono CoreModule. Reuse the existing authoring/renderer MaterialData rather
//! than maintain a parallel managed property table.
use super::{
    CLASS_MATERIAL, CLASS_SHADER, Fields, MaterialData, declared_property, material, new_asset,
    update_material,
};
use crate::native::{
    Engine, R, Shared,
    bind::{managed_utf16, props::mono6},
    host, world,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};
use glam::Vec4;

mod extract;
mod queue;
mod surfaces;
mod texture_uv;
pub(crate) mod tracking;

const CORE: &str = "UnityEngine.CoreModule";
const MATERIAL: &str = "UnityEngine.Material";
const SHADER: &str = "UnityEngine.Shader";
const COLOR: &str = "UnityEngine.Color";

fn register(
    vm: &mut Runtime,
    engine: &Shared,
    asm: usize,
    owner: &str,
    method: &str,
    keys: &[&str],
    params: &[TypeSig],
    result: &TypeSig,
    run: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let Ok(handle) = vm.find_method(asm, owner, method, params.len()) else {
        return;
    };
    let Ok(decl) = vm.assembly(asm).and_then(|a| a.method(handle.token)) else {
        return;
    };
    if !crate::native::bind::matches_static_icall(decl, params, result) {
        return;
    }
    let engine = engine.clone();
    vm.bind(MethodKey::new(owner, method, keys, true), move |vm, a| {
        run(&engine, vm, a)
    });
}

pub(super) fn install(vm: &mut Runtime, engine: &Shared) {
    queue::install(vm, engine);
    surfaces::install(vm, engine);
    texture_uv::install(vm, engine);
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(engine, a.module_version_id))
    else {
        return;
    };
    let (Ok(material_ty), Ok(shader_ty), Ok(color_ty)) = (
        vm.find_type(asm, MATERIAL),
        vm.find_type(asm, SHADER),
        vm.find_type(asm, COLOR),
    ) else {
        return;
    };

    // SetInteger/GetInteger carry signed integer words, unlike the old
    // SetInt/GetInt C# helpers which call SetFloat/GetFloat.
    let dest = material_ty.clone();
    register(vm, engine, asm, MATERIAL, "SetIntImpl_Injected",
        &["System.IntPtr", "System.Int32", "System.Int32"],
        &[TypeSig::I, TypeSig::I4, TypeSig::I4], &TypeSig::Void,
        move |e, vm, args| {
            let obj = mono6::asset_receiver(e, vm, &dest, CLASS_MATERIAL, &args[0])?;
            let id = e.world()?.id(&obj)?;
            let prop = args[1].as_i32()?;
            let value = args[2].as_i32()?;
            let key = e.gfx()?.property_name(prop);
            tracking::write(e, vm, id, prop, |m| { m.integers.insert(key, value); })?;
            Ok(None)
        });
    let src = material_ty.clone();
    register(vm, engine, asm, MATERIAL, "GetIntImpl_Injected",
        &["System.IntPtr", "System.Int32"], &[TypeSig::I, TypeSig::I4], &TypeSig::I4,
        move |e, vm, args| {
            let obj = mono6::asset_receiver(e, vm, &src, CLASS_MATERIAL, &args[0])?;
            let id = e.world()?.id(&obj)?;
            let key = e.gfx()?.property_name(args[1].as_i32()?);
            let m = material(e, vm, id)?;
            let value = match m.integers.get(&key) {
                Some(v) => *v,
                None => declared_property(e, &m, &key)?.filter(|(ty, _)| *ty == 5)
                    .map_or(0, |(_, default)| default[0] as i32),
            };
            Ok(Some(Value::I32(value)))
        });

    for (method, copy) in [
        ("CreateWithShader_Injected", false),
        ("CreateWithMaterial_Injected", true),
    ] {
        let dest = material_ty.clone();
        let src = if copy {
            material_ty.clone()
        } else {
            shader_ty.clone()
        };
        register(
            vm,
            engine,
            asm,
            MATERIAL,
            method,
            &[MATERIAL, "System.IntPtr"],
            &[TypeSig::Class(material_ty.token), TypeSig::I],
            &TypeSig::Void,
            move |engine, vm, a| {
                let [this, raw] = a else {
                    return Err(host("unexpected original Material construction ABI"));
                };
                let object = this.as_object()?;
                if vm.runtime_type(this)? != dest || engine.world()?.try_id(this).is_some() {
                    return Err(host(
                        "Material constructor requires an unused exact managed receiver",
                    ));
                }
                let source = mono6::asset_receiver(
                    engine,
                    vm,
                    &src,
                    if copy { CLASS_MATERIAL } else { CLASS_SHADER },
                    raw,
                )?;
                let original = engine.world()?.id(&source)?;
                let (name, data) = if copy {
                    let name = engine.world()?.obj(original)?.name.clone();
                    (name, (*material(engine, vm, original)?).clone())
                } else {
                    (
                        "Material".to_owned(),
                        MaterialData {
                            shader: Some(original),
                            render_queue: -1,
                            ..MaterialData::default()
                        },
                    )
                };
                let id = new_asset(engine, vm, object, CLASS_MATERIAL, &name, Fields::default())?;
                engine.gfx()?.materials.insert(id, data.into());
                Ok(None)
            },
        );
    }

    for (method, read, color, has) in [
        ("GetFloatImpl_Injected", true, false, false),
        ("SetFloatImpl_Injected", false, false, false),
        ("GetColorImpl_Injected", true, true, false),
        ("SetColorImpl_Injected", false, true, false),
        ("HasProperty_Injected", true, false, true),
    ] {
        let mut params = vec![TypeSig::I, TypeSig::I4];
        let mut keys = vec!["System.IntPtr", "System.Int32"];
        let ret = if has {
            TypeSig::Bool
        } else if read && !color {
            TypeSig::R4
        } else {
            TypeSig::Void
        };
        if color {
            params.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(color_ty.token))));
            keys.push("UnityEngine.Color&");
        } else if !read {
            params.push(TypeSig::R4);
            keys.push("System.Single");
        }
        let owner = material_ty.clone();
        let color_ty = color_ty.clone();
        register(
            vm,
            engine,
            asm,
            MATERIAL,
            method,
            &keys,
            &params,
            &ret,
            move |engine, vm, a| {
                let [raw, property, args @ ..] = a else {
                    return Err(host("unexpected Material property ABI"));
                };
                let target = mono6::asset_receiver(engine, vm, &owner, CLASS_MATERIAL, raw)?;
                let id = engine.world()?.id(&target)?;
                let name = engine.gfx()?.property_name(property.as_i32()?);
                if has {
                    let values = material(engine, vm, id)?;
                    return Ok(Some(Value::I32(i32::from(
                        declared_property(engine, &values, &name)?.is_some(),
                    ))));
                }
                match (read, color, args) {
                    (true, false, []) => {
                        let values = material(engine, vm, id)?;
                        let v = match values.floats.get(&name) {
                            Some(v) => *v,
                            None => declared_property(engine, &values, &name)?
                                .filter(|(ty, _)| matches!(ty, 2 | 3))
                                .map_or(0.0, |(_, default)| default[0]),
                        };
                        Ok(Some(Value::F32(v)))
                    }
                    (false, false, [Value::F32(v)]) => {
                        tracking::write(engine, vm, id, property.as_i32()?, |m| {
                            m.floats.insert(name, *v);
                        })?;
                        Ok(None)
                    }
                    (true, true, [out]) => {
                        managed_utf16::typed_referenced_value(vm, out, &color_ty)?;
                        let values = material(engine, vm, id)?;
                        let v = match values.colors.get(&name) {
                            Some(v) => v.to_array(),
                            None => declared_property(engine, &values, &name)?
                                .filter(|(ty, _)| matches!(ty, 0 | 1))
                                .map_or([0.0; 4], |(_, default)| default),
                        };
                        engine.layouts.put_color(vm, out, v)?;
                        Ok(None)
                    }
                    (false, true, [value]) => {
                        let value = managed_utf16::typed_referenced_value(vm, value, &color_ty)?;
                        let v = Vec4::from(engine.layouts.color(vm, &value)?);
                        tracking::write(engine, vm, id, property.as_i32()?, |m| {
                            m.colors.insert(name, v);
                        })?;
                        Ok(None)
                    }
                    _ => Err(host("unexpected Material property arguments")),
                }
            },
        );
    }

    // In 2023.1 this is still an ordinary managed string bound by the older
    // route. Only the verified modern declaration accepts this UTF-16 span.
    let Ok(id) = vm.find_method(asm, SHADER, "PropertyToID_Injected", 1) else {
        return;
    };
    let Ok(module) = vm.assembly(asm) else { return };
    let Ok(def) = module.method(id.token) else {
        return;
    };
    let Some(argument) = def.signature.params.first().cloned() else {
        return;
    };
    let Some((sig, string_ty)) = managed_utf16::parameter(vm, asm, &argument) else {
        return;
    };
    register(
        vm,
        engine,
        asm,
        SHADER,
        "PropertyToID_Injected",
        &["UnityEngine.Bindings.ManagedSpanWrapper&"],
        &[sig],
        &TypeSig::I4,
        move |e, vm, a| {
            let [name] = a else {
                return Err(host("unexpected Shader property name ABI"));
            };
            let name = managed_utf16::read(vm, name, &string_ty, 65_536)?
                .ok_or_else(|| world::null_reference())?;
            Ok(Some(Value::I32(e.gfx()?.property_id(&name))))
        },
    );
}

pub(in crate::native::bind) fn install_stack_query(
    vm: &mut Runtime,
    engine: &Shared,
    allocator: crate::native::bind::binding_spans::Allocator,
) {
    extract::install(vm, engine, allocator.clone());
    const NAME: &str = "FindTextureStackImpl_Injected";
    let Some((asm, _)) = vm.assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(engine, a.module_version_id))
    else { return };
    let (Ok(shader), Ok(id)) = (vm.find_type(asm, SHADER), vm.find_method(asm, SHADER, NAME, 4))
    else { return };
    let Some((sig, span)) = vm.assembly(asm).ok()
        .and_then(|a| a.method(id.token).ok())
        .and_then(|m| m.signature.params.get(2).cloned())
        .and_then(|arg| managed_utf16::parameter(vm, asm, &arg))
    else { return };
    register(
        vm, engine, asm, SHADER, NAME,
        &["System.IntPtr", "System.Int32", "UnityEngine.Bindings.ManagedSpanWrapper&", "System.Int32&"],
        &[TypeSig::I, TypeSig::I4, sig, TypeSig::ByRef(Box::new(TypeSig::I4))],
        &TypeSig::Bool,
        move |e, vm, a| {
            let [raw, index, name_out, layer_out] = a else {
                return Err(host("unexpected Shader.FindTextureStack ABI"));
            };
            managed_utf16::typed_referenced_value(vm, name_out, &span)?;
            let source = mono6::asset_receiver(e, vm, &shader, CLASS_SHADER, raw)?;
            let id = e.world()?.id(&source)?;
            let info = super::shader_info(e, id)?;
            let stack = info.texture_stack(index.as_i32()?);
            let (name, layer) = stack.unwrap_or(("", 0));
            crate::native::math::put(vm, layer_out, Value::I32(layer))?;
            allocator.write_string(vm, name_out, name)?;
            Ok(crate::native::math::boolean(stack.is_some()))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crate::shader::{Property, ShaderInfo};
    use anyhow::Context;
    use crysirror_dotnet::clr::MethodHandle;
    use std::{env, fs, path::PathBuf};

    fn exercise_texture_stack(
        vm: &mut Runtime, engine: &Engine, asm: usize, shader_ty: &crysirror_dotnet::clr::TypeHandle,
    ) -> anyhow::Result<()> {
        use crysirror_dotnet::clr::value::ManagedByRef;
        let method = vm.find_method(asm, SHADER, "FindTextureStack", 3)?;
        let object = vm.new_object(shader_ty)?;
        let _root = vm.root(object)?;
        new_asset(engine, vm, object, CLASS_SHADER, "Stack probe", crate::shader::texture_stacks::stack_fields())?;
        let text = vm.builtin("System.String");
        let number = vm.builtin("System.Int32");
        let out = vm.new_array(text, vec![Value::Null])?;
        let _out = vm.root(out)?;
        let layer = vm.new_array(number, vec![Value::I32(-2)])?;
        let _layer = vm.root(layer)?;
        let name_ref = ManagedByRef::ArrayElement { array: out, index: 0 };
        let layer_ref = ManagedByRef::ArrayElement { array: layer, index: 0 };
        for (index, ok, name, n) in [(3, 1, "海", 2), (2, 0, "", 0), (4, 1, "海", 3), (5, 0, "", 0)] {
            let result = vm.invoke(method.clone(), &[
                Value::Object(object), Value::I32(index), Value::ByRef(name_ref.clone()), Value::ByRef(layer_ref.clone()),
            ])?;
            assert_eq!(result, Some(Value::I32(ok)));
            let text = vm.read_byref(&name_ref)?;
            assert_eq!(String::from_utf16(&vm.string_value(&text)?)?, name);
            assert_eq!(vm.read_byref(&layer_ref)?, Value::I32(n));
        }
        assert!(vm.invoke(method, &[Value::Object(object), Value::I32(8), Value::ByRef(name_ref), Value::ByRef(layer_ref)]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the exact original 2023 or 6.x Linux Mono player assemblies"]
    fn original_material_public_properties_share_live_renderer_values() -> anyhow::Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let scripting_module = dir.join("UnityEngine.ScriptingModule.dll");
        if scripting_module.is_file() {
            vm.load_assembly(&fs::read(scripting_module)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
            if scripting.is_file() {
                vm.load_assembly(&fs::read(scripting)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);

        let shader_ty = vm.find_type(asm, SHADER)?;
        let mat_ty = vm.find_type(asm, MATERIAL)?;
        let color_ty = vm.find_type(asm, COLOR)?;
        exercise_texture_stack(&mut vm, &e, asm, &shader_ty)?;

        // Authored shader metadata makes property defaults and ownership observable.
        // Compilation and GPU execution of a shader are separate from this probe.
        let shader = Value::Object(vm.new_object(&shader_ty)?);
        let _shader = vm.root(shader.as_object()?)?;
        let shader_id = new_asset(
            &e,
            &mut vm,
            shader.as_object()?,
            CLASS_SHADER,
            "Local Material Probe",
            Fields::default(),
        )?;
        let property = |name: &str, ty, default| Property {
            name: name.into(),
            description: name.into(),
            attributes: Vec::new(),
            ty,
            flags: 0,
            default,
            texture_default: String::new(),
            texture_dim: 0,
        };
        e.gfx()?.parsed_shaders.insert(
            shader_id,
            ShaderInfo {
                name: "Local Material Probe".into(),
                properties: vec![
                    property("_Intensity", 2, [0.375, 0.0, 0.0, 0.0]),
                    property("_Tint", 0, [0.25, 0.5, 0.75, 0.625]),
                    Property {
                        description: "水面 🫧".into(),
                        flags: 128,
                        texture_dim: 3,
                        ..property("_ProbeTex", 4, [0.25, 0.5, 0.75, 1.0])
                    },
                ],
                fallback: String::new(),
                sub_shaders: Vec::new(),
                texture_defaults: Default::default(),
                dependencies: Vec::new(),
                keywords: vec!["_EMISSION".into()],
            }
            .into(),
        );

        let mat = Value::Object(vm.new_object(&mat_ty)?);
        let _mat = vm.root(mat.as_object()?)?;
        let overload =
            |vm: &Runtime, ty, name, params: &[TypeSig]| -> anyhow::Result<MethodHandle> {
                let m = vm
                    .assembly(asm)?
                    .methods
                    .iter()
                    .find(|m| {
                        m.name == name
                            && m.owner == ty
                            && m.body.is_some()
                            && m.signature.params == params
                    })
                    .with_context(|| {
                        format!("original public Material operation {name} {params:?}")
                    })?;
                Ok(MethodHandle::new(asm, m.token))
            };
        let ctor = overload(
            &vm,
            mat_ty.token,
            ".ctor",
            &[TypeSig::Class(shader_ty.token)],
        )?;
        vm.invoke(ctor, &[mat.clone(), shader.clone()])?;
        let material_id = e.world()?.id(&mat)?;
        assert_eq!(material(&e, &mut vm, material_id)?.shader, Some(shader_id));
        let str_val = |vm: &mut Runtime, s| -> R<Value> { Ok(Value::Object(vm.string(s)?)) };
        let name = str_val(&mut vm, "_Intensity")?;
        let tint_name = str_val(&mut vm, "_Tint")?;
        let unknown = str_val(&mut vm, "_NotDeclared")?;
        let _names = [
            vm.root(name.as_object()?)?,
            vm.root(tint_name.as_object()?)?,
            vm.root(unknown.as_object()?)?,
        ];
        let has = overload(&vm, mat_ty.token, "HasProperty", &[TypeSig::String])?;
        assert_eq!(
            vm.invoke(has.clone(), &[mat.clone(), name.clone()])?,
            Some(Value::I32(1))
        );
        assert_eq!(
            vm.invoke(has, &[mat.clone(), unknown])?,
            Some(Value::I32(0))
        );
        let getf = overload(&vm, mat_ty.token, "GetFloat", &[TypeSig::String])?;
        let setf = overload(
            &vm,
            mat_ty.token,
            "SetFloat",
            &[TypeSig::String, TypeSig::R4],
        )?;
        let get_col = overload(&vm, mat_ty.token, "GetColor", &[TypeSig::String])?;
        let set_col = overload(
            &vm,
            mat_ty.token,
            "SetColor",
            &[TypeSig::String, TypeSig::ValueType(color_ty.token)],
        )?;
        assert_eq!(
            vm.invoke(getf.clone(), &[mat.clone(), name.clone()])?,
            Some(Value::F32(0.375))
        );
        let default = vm
            .invoke(get_col.clone(), &[mat.clone(), tint_name.clone()])?
            .context("original Color")?;
        assert_eq!(
            e.layouts.color(&mut vm, &default)?,
            [0.25, 0.5, 0.75, 0.625]
        );

        vm.invoke(setf.clone(), &[mat.clone(), name.clone(), Value::F32(1.75)])?;
        let tint = [0.75, 0.25, 0.125, 1.0];
        let color = e.layouts.make(&mut vm, COLOR, &tint)?;
        vm.invoke(set_col, &[mat.clone(), tint_name.clone(), color])?;
        let read = vm
            .invoke(get_col, &[mat.clone(), tint_name])?
            .context("original Color return")?;
        assert_eq!(e.layouts.color(&mut vm, &read)?, tint);
        assert_eq!(
            material(&e, &mut vm, material_id)?.floats["_Intensity"],
            1.75
        );
        assert_eq!(
            material(&e, &mut vm, material_id)?.colors["_Tint"].to_array(),
            tint
        );

        let duplicate = Value::Object(vm.new_object(&mat_ty)?);
        let _duplicate = vm.root(duplicate.as_object()?)?;
        let copy = overload(&vm, mat_ty.token, ".ctor", &[TypeSig::Class(mat_ty.token)])?;
        vm.invoke(copy, &[duplicate.clone(), mat.clone()])?;
        let copied = e.world()?.id(&duplicate)?;
        vm.invoke(setf, &[mat.clone(), name.clone(), Value::F32(2.25)])?;
        assert_eq!(vm.invoke(getf, &[duplicate.clone(), name])?, Some(Value::F32(1.75)));
        assert_eq!(material(&e, &mut vm, copied)?.shader, Some(shader_id));
        assert_eq!(
            material(&e, &mut vm, material_id)?.floats["_Intensity"],
            2.25
        );
        if version.starts_with("6000.") {
            let mask = e.gfx()?.property_id("_Mask");
            let global = e.gfx()?.property_id("_GlobalMask");
            let set = overload(&vm, mat_ty.token, "SetInteger", &[TypeSig::I4, TypeSig::I4])?;
            let get = overload(&vm, mat_ty.token, "GetInteger", &[TypeSig::I4])?;
            let gs = overload(&vm, shader_ty.token, "SetGlobalInteger", &[TypeSig::I4, TypeSig::I4])?;
            let gg = overload(&vm, shader_ty.token, "GetGlobalInteger", &[TypeSig::I4])?;
            for value in [0x01000001, i32::MIN + 3, i32::MAX] {
                vm.invoke(set.clone(), &[mat.clone(), Value::I32(mask), Value::I32(value)])?;
                vm.invoke(gs.clone(), &[Value::I32(global), Value::I32(!value)])?;
                assert_eq!(vm.invoke(get.clone(), &[mat.clone(), Value::I32(mask)])?, Some(Value::I32(value)));
                assert_eq!(vm.invoke(gg.clone(), &[Value::I32(global)])?, Some(Value::I32(!value)));
            }
        }
        if matches!(version.as_str(), "6000.6.12f1" | "6000.7.0f1") {
            extract::exercise(&mut vm, &e, asm, &shader)?;
        }
        if version == "6000.7.0f1" {
            tracking::exercise(&mut vm, &e, asm, &mat, &duplicate)?;
            tracking::exercise_global(&mut vm, &e, asm)?;
        }
        eprintln!(
            "{version}: original public Material constructor, copy, property IDs, default and edited Float/RGBA share host renderer state"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires the 10 exact original Linux Mono Material/Shader CoreModules"]
    fn original_material_queue_tracks_shader_and_raw_override() -> anyhow::Result<()> {
        use crate::shader::SubShader;
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let scripting = dir.join("UnityEngine.ScriptingModule.dll");
        if scripting.is_file() {
            vm.load_assembly(&fs::read(scripting)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
            if scripting.is_file() {
                vm.load_assembly(&fs::read(scripting)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let material_ty = vm.find_type(asm, MATERIAL)?;
        let shader_ty = vm.find_type(asm, SHADER)?;
        let make_shader = |vm: &mut Runtime, name: &str, queue: &str| -> R<Value> {
            let v = Value::Object(vm.new_object(&shader_ty)?);
            let id = new_asset(
                &e,
                vm,
                v.as_object()?,
                CLASS_SHADER,
                name,
                Fields::default(),
            )?;
            let info = ShaderInfo {
                name: name.into(),
                fallback: String::new(),
                texture_defaults: Default::default(),
                sub_shaders: vec![SubShader {
                    passes: Vec::new(),
                    tags: [("QUEUE".into(), queue.into())].into_iter().collect(),
                    lod: 0,
                }],
                properties: Vec::new(),
                dependencies: Vec::new(),
                keywords: Vec::new(),
            };
            e.gfx()?.parsed_shaders.insert(id, info.into());
            Ok(v)
        };
        let from = make_shader(&mut vm, "Original Fixture Transparent", "Transparent")?;
        let to = make_shader(&mut vm, "Original Fixture Overlay", "Overlay")?;
        let _shaders = [vm.root(from.as_object()?)?, vm.root(to.as_object()?)?];
        let mat = Value::Object(vm.new_object(&material_ty)?);
        let _root = vm.root(mat.as_object()?)?;
        let ctor = vm
            .assembly(asm)?
            .methods
            .iter()
            .find(|m| {
                m.owner == material_ty.token
                    && m.name == ".ctor"
                    && m.body.is_some()
                    && m.signature.params == [TypeSig::Class(shader_ty.token)]
            })
            .context("original shader material constructor")?;
        let ctor = MethodHandle::new(asm, ctor.token);
        vm.invoke(ctor, &[mat.clone(), from.clone()])?;
        let shader_queue = vm.find_method(asm, SHADER, "get_renderQueue", 0)?;
        let material_queue = vm.find_method(asm, MATERIAL, "get_renderQueue", 0)?;
        let raw_queue = vm.find_method(asm, MATERIAL, "get_rawRenderQueue", 0)?;
        let set_queue = vm.find_method(asm, MATERIAL, "set_renderQueue", 1)?;
        let set_shader = vm.find_method(asm, MATERIAL, "set_shader", 1)?;
        let as_int = |vm: &mut Runtime, h: &MethodHandle, this: &Value| -> anyhow::Result<i32> {
            Ok(vm
                .invoke(h.clone(), &[this.clone()])?
                .context("original queue getter returned no value")?
                .as_i32()?)
        };
        assert_eq!(as_int(&mut vm, &shader_queue, &from)?, 3000);
        assert_eq!(as_int(&mut vm, &shader_queue, &to)?, 4000);
        assert_eq!(as_int(&mut vm, &raw_queue, &mat)?, -1);
        assert_eq!(as_int(&mut vm, &material_queue, &mat)?, 3000);
        vm.invoke(set_queue.clone(), &[mat.clone(), Value::I32(3017)])?;
        assert_eq!(as_int(&mut vm, &raw_queue, &mat)?, 3017);
        assert_eq!(as_int(&mut vm, &material_queue, &mat)?, 3017);
        vm.invoke(set_shader.clone(), &[mat.clone(), from.clone()])?;
        assert_eq!(as_int(&mut vm, &raw_queue, &mat)?, 3017);
        vm.invoke(set_shader, &[mat.clone(), to.clone()])?;
        assert_eq!(as_int(&mut vm, &raw_queue, &mat)?, -1);
        assert_eq!(as_int(&mut vm, &material_queue, &mat)?, 4000);
        let asset = e.world()?.id(&mat)?;
        assert_eq!(
            material(&e, &mut vm, asset)?.shader,
            Some(e.world()?.id(&to)?)
        );
        if version == "2023.1.22f1" {
            let shader = vm.find_method(asm, MATERIAL, "get_shader", 0)?;
            assert_eq!(vm.invoke(shader, &[mat.clone()])?, Some(to));
        }
        vm.invoke(set_queue.clone(), &[mat.clone(), Value::I32(2111)])?;
        assert!(
            vm.invoke(set_queue.clone(), &[mat.clone(), Value::I32(5001)])
                .is_err()
        );
        assert_eq!(as_int(&mut vm, &material_queue, &mat)?, 2111);
        vm.invoke(set_queue, &[mat.clone(), Value::I32(-1)])?;
        assert_eq!(as_int(&mut vm, &material_queue, &mat)?, 4000);
        eprintln!(
            "{version}: original Material raw/effective queues followed overrides and exact selected Shader ownership"
        );
        Ok(())
    }
}
