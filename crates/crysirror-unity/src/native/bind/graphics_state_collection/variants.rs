// SPDX-License-Identifier: MPL-2.0
//! The original wrappers marshal two native receivers, a PassIdentifier
//! by reference, and a LocalKeyword[] (not a single ShaderVariant).
use super::super::{
    physics::{member, named},
    props::mono6,
};
use super::*;
use crate::native::host;
use crysirror_dotnet::clr::{TypeHandle, value::ManagedByRef};

const PASS: &str = "UnityEngine.Rendering.PassIdentifier";
const LOCAL: &str = "UnityEngine.Rendering.LocalKeyword";
const SPACE: &str = "UnityEngine.Rendering.LocalKeywordSpace";

fn asset(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, class: i32, arg: &Value) -> R<i32> {
    let wrapper = mono6::asset_receiver(e, vm, ty, class, arg)?;
    e.world()?.id(&wrapper)
}

fn key(shader_id: i32, vm: &mut Runtime, pass: &Value, keywords: Vec<String>) -> R<VariantKey> {
    Ok(VariantKey {
        shader_id,
        pass_id: member(vm, pass, "m_PassIndex")?.as_i32()?,
        subshader_index: member(vm, pass, "m_SubShaderIndex")?.as_i32()?,
        pass_name: String::new(),
        keywords,
    })
}

fn shader_key(e: &Engine, vm: &mut Runtime, shader: &TypeHandle, args: &[Value]) -> R<VariantKey> {
    let id = asset(e, vm, shader, material::CLASS_SHADER, &args[0])?;
    let mut keywords = Vec::new();
    if !args[2].is_null() {
        let input = vm.array_values(&args[2])?;
        if !input.is_empty() {
            let info = material::shader_info(e, id)?;
            // Linux 6000.7 0x2d765d2: the low 16 bits index a bitset in
            // the receiving shader. Out-of-range entries leave the set unchanged.
            for kw in input {
                let index = member(vm, &kw, "m_Index")?.as_i32()? as u16 as usize;
                if let Some(name) = info.keywords.get(index) {
                    keywords.push(name.clone());
                }
            }
            keywords.sort_unstable();
            keywords.dedup();
        }
    }
    key(id, vm, &args[1], keywords)
}

fn material_keys(
    e: &Engine,
    vm: &mut Runtime,
    mat: &TypeHandle,
    a: &[Value],
    all: bool,
) -> R<Vec<VariantKey>> {
    let id = asset(e, vm, mat, material::CLASS_MATERIAL, &a[1])?;
    let m = material::material(e, vm, id)?;
    let Some(shader_id) = m.shader else {
        return Ok(vec![]);
    };
    let info = material::shader_info(e, shader_id)?;
    let mut names = m.keywords.clone();
    // 6000.5+ adds a GlobalKeyword[] marshalled as a span of uint32.
    if a.len() == 4 {
        let span = &a[if all { 2 } else { 3 }];
        let n = member(vm, span, "length")?.as_i32()? as usize;
        if n > crate::MAX_OBJECTS {
            return Err(host("invalid global keyword count"));
        }
        if n > 0 {
            let p = member(vm, span, "begin")?.as_native_int()? as usize;
            let data = vm.read_native(p, n * 4)?;
            let gfx = e.gfx()?;
            for bytes in data.chunks_exact(4) {
                let i = u32::from_le_bytes(bytes.try_into().unwrap()) as usize;
                if let Some(name) = gfx.keyword_names.name(i) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names.retain(|s| info.keywords.contains(s));
    names.sort_unstable();
    names.dedup();
    if !all {
        return Ok(vec![key(shader_id, vm, &a[2], names)?]);
    }
    // 0x2d7688a: -1 enumerates all subshaders. The result is the OR
    // of individual insertions, not the number of passes.
    let sub = a.last().unwrap().as_i32()?;
    let mut keys = Vec::new();
    for (s, ss) in info.sub_shaders.iter().enumerate() {
        if sub != -1 && sub != s as i32 {
            continue;
        }
        for p in 0..ss.passes.len() {
            keys.push(VariantKey {
                shader_id,
                pass_id: p as i32,
                subshader_index: s as i32,
                pass_name: String::new(),
                keywords: names.clone(),
            });
        }
    }
    Ok(keys)
}

// Snapshot the descriptor arrays by value. A raw image of GraphicsState
// contains managed references and cannot serve as a persistent identity.
type Image = BTreeMap<String, Vec<u8>>;
fn encode(vm: &mut Runtime, ty: &TypeHandle, value: &Value) -> R<Option<Vec<u8>>> {
    let Value::Struct(state) = deref(vm, value)? else {
        return Err(host("expected GraphicsState"));
    };
    if &state.ty != ty {
        return Err(host("wrong GraphicsState type"));
    }
    let mut fields = Image::new();
    for (f, v) in &state.fields {
        let name = vm.assembly(f.assembly)?.field(f.token)?.name.clone();
        let field = vm.field_type(f)?;
        let bytes = if let Some(elem) = vm.array_element_type(&field) {
            let b = if v.is_null() {
                vec![]
            } else {
                vm.native_array_image(v, &elem)?.1.into_owned()
            };
            // 0x2556f4e / 0x2556f59 reject before creating a variant.
            if b.is_empty() && matches!(name.as_str(), "attachments" | "subPasses") {
                return Ok(None);
            }
            b
        } else {
            vm.native_value_image(&field, v)?
        };
        fields.insert(name, bytes);
    }
    Ok(Some(
        serde_json::to_vec(&fields).map_err(|_| host("graphics state encoding"))?,
    ))
}

fn decode(vm: &mut Runtime, ty: &TypeHandle, bytes: &[u8]) -> R<Value> {
    let mut fields: Image =
        serde_json::from_slice(bytes).map_err(|_| host("invalid graphics state"))?;
    let Value::Struct(mut s) = vm.default_value(ty)? else {
        return Err(host("expected GraphicsState"));
    };
    for (f, v) in &mut s.fields {
        let name = &vm.assembly(f.assembly)?.field(f.token)?.name;
        let bytes = fields
            .remove(name)
            .ok_or_else(|| host("missing graphics state field"))?;
        let field = vm.field_type(f)?;
        *v = if let Some(elem) = vm.array_element_type(&field) {
            let stride = vm
                .unmanaged_size(&elem)?
                .filter(|s| *s > 0)
                .ok_or_else(|| host("invalid descriptor layout"))?;
            Value::Object(vm.array_from_native_image(&elem, &[bytes.len() / stride], bytes)?)
        } else {
            vm.native_value_from_image(&field, &bytes)?
        };
    }
    if !fields.is_empty() {
        return Err(host("incompatible graphics state layout"));
    }
    Ok(Value::Struct(s))
}

fn variant(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, k: &VariantKey) -> R<Value> {
    let pass = named(
        e,
        vm,
        PASS,
        &[
            ("m_SubShaderIndex", Value::I32(k.subshader_index)),
            ("m_PassIndex", Value::I32(k.pass_id)),
        ],
    )?;
    let shader = e.world()?.wrapper(k.shader_id)?;
    let local = e.managed_type(vm, LOCAL)?;
    let mut keywords = Vec::new();
    if !k.keywords.is_empty() {
        let info = material::shader_info(e, k.shader_id)?;
        let space = named(
            e,
            vm,
            SPACE,
            &[("m_KeywordSpace", Value::NativeInt(k.shader_id as isize))],
        )?;
        for (i, n) in info
            .keywords
            .iter()
            .enumerate()
            .filter(|(_, n)| k.keywords.contains(n))
        {
            let name = Value::Object(vm.string(n)?);
            keywords.push(named(
                e,
                vm,
                LOCAL,
                &[
                    ("m_SpaceInfo", space.clone()),
                    ("m_Name", name),
                    ("m_Index", Value::I32(i as i32)),
                ],
            )?);
        }
    }
    let array = Value::Object(vm.new_array(local, keywords)?);
    let Value::Struct(mut v) = vm.default_value(ty)? else {
        return Err(host("expected ShaderVariant"));
    };
    for (f, dst) in &mut v.fields {
        *dst = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "passId" => pass.clone(),
            "shader" => shader.clone(),
            "keywords" => array.clone(),
            _ => return Err(host("unknown ShaderVariant field")),
        };
    }
    Ok(Value::Struct(v))
}

fn write(vm: &mut Runtime, output: &Value, values: Vec<Value>) -> R<Option<Value>> {
    let array = output.as_object()?;
    if vm.array_values(output)?.len() < values.len() {
        return Err(host("graphics state output array too short"));
    }
    for (index, value) in values.into_iter().enumerate() {
        vm.write_byref(&ManagedByRef::ArrayElement { array, index }, value)?;
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, owner: &str) -> bool {
    let Some(asm) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id))
            .then_some(i)
    }) else {
        return false;
    };
    let (Ok(gsc), Ok(shader), Ok(mat), Ok(state), Ok(var)) = (
        vm.find_type(asm, owner),
        vm.find_type(asm, "UnityEngine.Shader"),
        vm.find_type(asm, "UnityEngine.Material"),
        vm.find_type(asm, &format!("{owner}+GraphicsState")),
        vm.find_type(asm, &format!("{owner}+ShaderVariant")),
    ) else {
        return false;
    };
    for (name, arity) in [
        ("GetVariants_Injected", 2),
        ("Append_Injected", 2),
        ("AddVariant_Injected", 4),
        ("ContainsVariant_Injected", 4),
        ("RemoveVariant_Injected", 4),
        ("AddVariantByShader_Injected", 4),
        ("RemoveVariantByShader_Injected", 4),
        ("ContainsVariantByShader_Injected", 4),
        ("AddVariantByMaterial_Injected", 3),
        ("RemoveVariantByMaterial_Injected", 3),
        ("ContainsVariantByMaterial_Injected", 3),
        ("AddVariantByMaterial_Injected", 4),
        ("RemoveVariantByMaterial_Injected", 4),
        ("ContainsVariantByMaterial_Injected", 4),
        ("AddVariants_Injected", 3),
        ("AddVariantsByMaterial_Injected", 4),
        ("GetGraphicsStateCountForVariant_Injected", 4),
        ("GetGraphicsStatesForVariant_Injected", 5),
        ("RemoveGraphicsStatesForVariant_Injected", 4),
        ("AddGraphicsStateForVariant_Injected", 5),
        ("CopyGraphicsStatesForVariant_Injected", 7),
    ] {
        if vm.find_method(asm, owner, name, arity).is_err() {
            continue;
        }
        let (e, gsc, shader, mat, state, var) = (
            e.clone(),
            gsc.clone(),
            shader.clone(),
            mat.clone(),
            state.clone(),
            var.clone(),
        );
        vm.bind_named(owner, name, arity, true, move |vm, a| {
            let e = &*e;
            let id = asset(e, vm, &gsc, CLASS_GSC, &a[0])?;
            if name == "Append_Injected" {
                // Linux 6000.7 0x255a060: exclude null, self and sources
                // tracing draws (+0x1a9 bit 0). Successful merges, even
                // duplicates, mark the destination dirty at 0x255b5bd.
                if a[1].as_native_int()? == 0 || a[1] == a[0] {
                    return Ok(boolean(false));
                }
                let source = asset(e, vm, &gsc, CLASS_GSC, &a[1])?;
                let mut guard = store(e)?;
                let src = guard
                    .items
                    .get(&source)
                    .ok_or_else(|| host("unknown source collection"))?;
                if src.tracing {
                    return Ok(boolean(false));
                }
                let snapshot = src.variants.clone();
                let dst = guard.items.entry(id).or_default();
                for (key, states) in snapshot {
                    let list = dst.variants.entry(key).or_default();
                    for state in states {
                        if !list.contains(&state) {
                            list.push(state);
                        }
                    }
                }
                dst.warmed_up = false;
                return Ok(boolean(true));
            }
            if name == "GetVariants_Injected" {
                let keys: Vec<_> = store(e)?
                    .items
                    .get(&id)
                    .map(|col| col.variants.keys().cloned().collect())
                    .unwrap_or_default();
                let values = keys
                    .iter()
                    .map(|k| variant(e, vm, &var, k))
                    .collect::<R<Vec<_>>>()?;
                return write(vm, &a[1], values);
            }
            let all = name.starts_with("AddVariants");
            let keys = if all || name.contains("ByMaterial") {
                material_keys(e, vm, &mat, a, all)?
            } else {
                vec![shader_key(e, vm, &shader, &a[1..])?]
            };
            let mut changed = false;
            for key in keys {
                let mut guard = store(e)?;
                let col = guard.items.entry(id).or_default();
                let map = &mut col.variants;
                match name {
                    "GetGraphicsStateCountForVariant_Injected" => {
                        return Ok(Some(Value::I32(map.get(&key).map_or(0, Vec::len) as i32)));
                    }
                    "GetGraphicsStatesForVariant_Injected" => {
                        let snapshots = map.get(&key).cloned().unwrap_or_default();
                        drop(guard);
                        let values = snapshots
                            .iter()
                            .map(|b| decode(vm, &state, b))
                            .collect::<R<Vec<_>>>()?;
                        return write(vm, &a[4], values);
                    }
                    "AddGraphicsStateForVariant_Injected" => {
                        let Some(bytes) = encode(vm, &state, &a[4])? else {
                            return Ok(boolean(false));
                        };
                        let list = map.entry(key).or_default();
                        if !list.contains(&bytes) {
                            list.push(bytes);
                            changed = true;
                        }
                    }
                    "RemoveGraphicsStatesForVariant_Injected" => {
                        if let Some(list) = map.get_mut(&key) {
                            list.clear();
                            changed = true;
                        }
                    }
                    "CopyGraphicsStatesForVariant_Injected" => {
                        let dst = shader_key(e, vm, &shader, &a[4..])?;
                        // 0x2d787be rejects self-copy or missing source.
                        // 0x2d78929 creates dst and 0x2d78a0b copies to
                        // an empty destination even when src is empty.
                        if dst != key
                            && let Some(src) = map.get(&key).cloned()
                        {
                            let dest = map.entry(dst).or_default();
                            changed = dest.is_empty();
                            for blob in src {
                                if !dest.contains(&blob) {
                                    dest.push(blob);
                                    changed = true;
                                }
                            }
                        }
                    }
                    n if n.starts_with("ContainsVariant") => {
                        return Ok(boolean(map.contains_key(&key)));
                    }
                    n if n.starts_with("RemoveVariant") => changed = map.remove(&key).is_some(),
                    n if n.starts_with("AddVariant") => {
                        if let std::collections::btree_map::Entry::Vacant(v) = map.entry(key) {
                            v.insert(Vec::new());
                            changed = true;
                        }
                    }
                    _ => return Err(host("unknown graphics state operation")),
                }
                if changed {
                    col.warmed_up = false;
                }
            }
            Ok(boolean(changed))
        });
    }
    true
}

#[test]
#[ignore = "original Linux Mono Unity 6000.x CoreModule"]
fn original_graphics_state_variants() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::{MethodHandle, metadata::TypeSig};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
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
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let owner = if vm.find_type(asm, STD_GSC).is_ok() {
        STD_GSC
    } else {
        EXP_GSC
    };
    let ty = vm.find_type(asm, owner)?;
    let state = vm.find_type(asm, &format!("{owner}+GraphicsState"))?;
    let var = vm.find_type(asm, &format!("{owner}+ShaderVariant"))?;
    let shader_ty = vm.find_type(asm, "UnityEngine.Shader")?;
    let g = vm.new_object(&ty)?;
    let _g = vm.root(g)?;
    let send = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        let a = vm.assembly(asm)?;
        let t = *a
            .type_def(ty.token)?
            .methods
            .iter()
            .find(|t| {
                a.method(**t).is_ok_and(|m| {
                    let p = &m.signature.params;
                    if m.name != name || p.len() != args.len() {
                        return false;
                    }
                    match (name, p.len()) {
                        ("GetVariants", 1) | ("GetGraphicsStatesForVariant", 4) => {
                            matches!(p.last(), Some(TypeSig::SzArray(_)))
                        }
                        ("AddVariant" | "ContainsVariant" | "RemoveVariant", 3) => {
                            p[0] == TypeSig::Class(shader_ty.token)
                        }
                        _ => true,
                    }
                })
            })
            .ok_or_else(|| anyhow::anyhow!("missing {name}/{}", args.len()))?;
        let mut input = vec![Value::Object(g)];
        input.extend_from_slice(args);
        Ok(vm.invoke(MethodHandle::new(asm, t), &input)?)
    };
    send(&mut vm, ".ctor", &[])?;
    let shader = vm.new_object(&shader_ty)?;
    let id = material::new_asset(
        &e,
        &mut vm,
        shader,
        material::CLASS_SHADER,
        "Graphics state test",
        Fields::default(),
    )?;
    e.gfx()?.parsed_shaders.insert(
        id,
        crate::shader::ShaderInfo {
            name: "Graphics state test".into(),
            fallback: String::new(),
            sub_shaders: vec![
                crate::shader::SubShader::blank(2),
                crate::shader::SubShader::blank(1),
            ],
            keywords: vec!["ALPHA".into(), "BETA".into()],
            texture_defaults: Default::default(),
            properties: vec![],
            dependencies: vec![],
        }
        .into(),
    );
    let pass = |vm: &mut Runtime, s: i32, p: i32| {
        named(
            &e,
            vm,
            PASS,
            &[
                ("m_SubShaderIndex", Value::I32(s)),
                ("m_PassIndex", Value::I32(p)),
            ],
        )
    };
    let kw_ty = vm.find_type(asm, LOCAL)?;
    let keyword = |vm: &mut Runtime, i: i32| named(&e, vm, LOCAL, &[("m_Index", Value::I32(i))]);
    let alpha = keyword(&mut vm, 0)?;
    let beta = keyword(&mut vm, 1)?;
    let keys = vm.new_array(
        kw_ty.clone(),
        vec![beta.clone(), alpha.clone(), beta.clone()],
    )?;
    let _keys = vm.root(keys)?;
    let alt = vm.new_array(kw_ty, vec![alpha, beta])?;
    let _alt = vm.root(alt)?;
    let mut src = vec![
        Value::Object(shader),
        pass(&mut vm, 0, 0)?,
        Value::Object(keys),
    ];
    let dst = vec![
        Value::Object(shader),
        pass(&mut vm, 1, 0)?,
        Value::Object(alt),
    ];
    let yes = Some(Value::I32(1));
    let no = Some(Value::I32(0));
    assert_eq!(send(&mut vm, "AddVariant", &src)?, yes);
    src[2] = Value::Object(alt);
    assert_eq!(send(&mut vm, "AddVariant", &src)?, no);
    assert_eq!(send(&mut vm, "ContainsVariant", &dst)?, no);
    assert_eq!(send(&mut vm, "ContainsVariant", &src)?, yes);
    let blank = vm.default_value(&var)?;
    let variants = Value::Object(vm.new_array(var, vec![blank])?);
    send(&mut vm, "GetVariants", std::slice::from_ref(&variants))?;
    let first = vm.array_values(&variants)?.remove(0);
    assert_eq!(member(&vm, &first, "shader")?, Value::Object(shader));
    assert_eq!(member(&vm, &first, "passId")?, src[1]);
    let local = vm.array_values(&member(&vm, &first, "keywords")?)?;
    assert_eq!(local.len(), 2);
    let beta_name = member(&vm, &local[1], "m_Name")?;
    assert_eq!(text(&mut vm, &beta_name)?, "BETA");
    let blank = vm.default_value(&state)?;
    let mut add = src.clone();
    add.push(blank.clone());
    assert_eq!(send(&mut vm, "AddGraphicsStateForVariant", &add)?, no);
    let Value::Struct(mut setup) = blank.clone() else {
        unreachable!()
    };
    for (f, v) in &mut setup.fields {
        let field = vm.field_type(f)?;
        if let Some(elem) = vm.array_element_type(&field) {
            let item = vm.default_value(&elem)?;
            *v = Value::Object(vm.new_array(elem, vec![item])?);
        } else if vm.assembly(f.assembly)?.field(f.token)?.name == "sampleCount" {
            *v = Value::I32(4);
        }
    }
    add[3] = Value::Struct(setup);
    assert_eq!(send(&mut vm, "AddGraphicsStateForVariant", &add)?, yes);
    assert_eq!(send(&mut vm, "AddGraphicsStateForVariant", &add)?, no);
    assert_eq!(send(&mut vm, "GetGraphicsStateCountForVariant", &src)?, yes);
    let mut output = src.clone();
    output.push(Value::Object(vm.new_array(state, vec![blank])?));
    send(&mut vm, "GetGraphicsStatesForVariant", &output)?;
    let got = vm.array_values(&output[3])?.remove(0);
    assert_eq!(member(&vm, &got, "sampleCount")?, Value::I32(4));
    for name in ["vertexAttributes", "attachments", "subPasses"] {
        let from = member(&vm, &add[3], name)?;
        let to = member(&vm, &got, name)?;
        assert_ne!(from, to);
        assert_eq!(vm.array_values(&from)?, vm.array_values(&to)?);
    }
    if vm
        .find_method(asm, owner, "CopyGraphicsStatesForVariant", 6)
        .is_ok()
    {
        let same = [src.clone(), src.clone()].concat();
        assert_eq!(send(&mut vm, "CopyGraphicsStatesForVariant", &same)?, no);
        let both = [src.clone(), dst.clone()].concat();
        assert_eq!(send(&mut vm, "CopyGraphicsStatesForVariant", &both)?, yes);
        assert_eq!(send(&mut vm, "CopyGraphicsStatesForVariant", &both)?, no);
        assert_eq!(
            send(&mut vm, "get_totalGraphicsStateCount", &[])?,
            Some(Value::I32(2))
        );
    } else {
        assert_eq!(send(&mut vm, "AddVariant", &dst)?, yes);
    }
    if let Ok(append) = vm.find_method(asm, owner, "Append", 1) {
        let extra = vm.new_object(&ty)?;
        let _extra = vm.root(extra)?;
        vm.invoke(
            vm.find_method(asm, owner, ".ctor", 0)?,
            &[Value::Object(extra)],
        )?;
        let pair = [Value::Object(extra), Value::Object(g)];
        assert_eq!(send(&mut vm, "Append", &[Value::Object(g)])?, no);
        send(&mut vm, "BeginTrace", &[])?;
        assert_eq!(vm.invoke(append.clone(), &pair)?, no);
        send(&mut vm, "EndTrace", &[])?;
        assert_eq!(vm.invoke(append.clone(), &pair)?, yes);
        assert_eq!(vm.invoke(append, &pair)?, yes);
        let total = vm.find_method(asm, owner, "get_totalGraphicsStateCount", 0)?;
        assert_eq!(vm.invoke(total, &pair[..1])?, Some(Value::I32(2)));
    }
    assert_eq!(send(&mut vm, "RemoveGraphicsStatesForVariant", &src)?, yes);
    assert_eq!(send(&mut vm, "RemoveGraphicsStatesForVariant", &src)?, yes);
    assert_eq!(send(&mut vm, "GetGraphicsStateCountForVariant", &src)?, no);
    assert_eq!(send(&mut vm, "RemoveVariant", &src)?, yes);
    assert_eq!(send(&mut vm, "RemoveGraphicsStatesForVariant", &src)?, no);
    assert_eq!(send(&mut vm, "RemoveVariant", &dst)?, yes);
    assert_eq!(send(&mut vm, "get_totalGraphicsStateCount", &[])?, no);
    if vm.find_method(asm, owner, "AddVariants", 2).is_ok() {
        let mat_ty = vm.find_type(asm, "UnityEngine.Material")?;
        let mat = vm.new_object(&mat_ty)?;
        let mid = material::new_asset(
            &e,
            &mut vm,
            mat,
            material::CLASS_MATERIAL,
            "Graphics state material",
            Fields::default(),
        )?;
        material::update_material(&e, &mut vm, mid, |m| {
            m.shader = Some(id);
            m.keywords = vec!["BETA".into(), "ALPHA".into()];
        })?;
        let one = [Value::Object(mat), src[1].clone()];
        assert_eq!(send(&mut vm, "AddVariant", &one)?, yes);
        assert_eq!(send(&mut vm, "ContainsVariant", &src)?, yes);
        assert_eq!(send(&mut vm, "ContainsVariant", &one)?, yes);
        assert_eq!(send(&mut vm, "RemoveVariant", &one)?, yes);
        assert_eq!(
            send(&mut vm, "AddVariants", &[Value::Object(mat), Value::I32(0)])?,
            yes
        );
        assert_eq!(send(&mut vm, "get_variantCount", &[])?, Some(Value::I32(2)));
        assert_eq!(
            send(
                &mut vm,
                "AddVariants",
                &[Value::Object(mat), Value::I32(-1)]
            )?,
            yes
        );
        assert_eq!(send(&mut vm, "get_variantCount", &[])?, Some(Value::I32(3)));
    }
    send(&mut vm, "ClearVariants", &[])?;
    assert_eq!(send(&mut vm, "get_variantCount", &[])?, no);
    Ok(())
}
