// SPDX-License-Identifier: MPL-2.0
//! `ShaderVariantCollection` (class 200) over its serialized `m_Shaders`
//! map: shader PPtr -> `variants` set of (`keywords`, `passType`). Keyword
//! lists compare as sets and are stored sorted and space-separated. Shaders
//! added from scripts are recorded by instance id. Whether the shader
//! actually has the variant is not checked.
use super::{material, on, props};
use crate::managed::{self, Fields};
use crate::native::math::boolean;
use crate::native::{Engine, R, Shared, loader, text};
use crate::PPtr;
use crysirror_dotnet::clr::{Runtime, Value};

pub(crate) mod keywords2019;

const SVC: &str = "UnityEngine.ShaderVariantCollection";
const CLASS: i32 = 200;

fn keywords(vm: &Runtime, v: &Value) -> R<String> {
    let mut list = Vec::new();
    if !v.is_null() {
        for k in vm.array_values(v)? {
            if !k.is_null() {
                list.extend(text(vm, &k)?.split_whitespace().map(str::to_owned));
            }
        }
    }
    list.sort();
    list.dedup();
    Ok(list.join(" "))
}

fn normalized(s: &str) -> String {
    let mut list: Vec<&str> = s.split_whitespace().collect();
    list.sort_unstable();
    list.dedup();
    list.join(" ")
}

fn shaders(f: &Fields) -> Vec<managed::Value> {
    match f.get("m_Shaders") {
        Some(managed::Value::Array(v)) => v.clone(),
        _ => Vec::new(),
    }
}

/// The index of `shader`'s entry, resolving serialized PPtrs.
fn entry(e: &Engine, vm: &mut Runtime, rows: &[managed::Value], file: Option<usize>, shader: i32) -> R<Option<usize>> {
    for (i, row) in rows.iter().enumerate() {
        let managed::Value::Struct(row) = row else { continue };
        let Some(p) = row.pptr("first") else { continue };
        let id = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else if let (Some(f), false) = (file, p.path_id == 0) {
            let v = loader::load_pptr(e, vm, f, p)?;
            e.world()?.try_id(&v)
        } else {
            None
        };
        if id == Some(shader) {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

fn variants(row: &managed::Value) -> Vec<managed::Value> {
    match row {
        managed::Value::Struct(r) => match props::field(r, "second.variants") {
            Some(managed::Value::Array(v)) => v.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn matches(v: &managed::Value, keys: &str, pass: i64) -> bool {
    let managed::Value::Struct(v) = v else { return false };
    v.int("passType") == Some(pass) && v.string("keywords").is_some_and(|k| normalized(k) == keys)
}

/// 0 = contains, 1 = add, 2 = remove.
fn variant_op(e: &Engine, vm: &mut Runtime, a: &[Value], op: u8) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    let Some(shader) = e.world()?.try_id(&a[1]) else { return Ok(boolean(false)) };
    let pass = i64::from(a[2].as_i32()?);
    let keys = keywords(vm, &a[3])?;
    let (f, file) = props::component_fields(e, id)?;
    let mut rows = shaders(&f);
    let index = entry(e, vm, &rows, file, shader)?;
    let mut list = index.map(|i| variants(&rows[i])).unwrap_or_default();
    let found = list.iter().position(|v| matches(v, &keys, pass));
    let changed = match (op, found) {
        (0, _) => return Ok(boolean(found.is_some())),
        (1, None) => {
            list.push(managed::Value::Struct(Fields(vec![
                ("keywords".to_owned(), managed::Value::String(keys)),
                ("passType".to_owned(), managed::Value::Int(pass)),
            ])));
            true
        }
        (2, Some(i)) => {
            list.remove(i);
            true
        }
        _ => false,
    };
    if changed {
        let second = managed::Value::Struct(Fields(vec![("variants".to_owned(), managed::Value::Array(list))]));
        match index {
            Some(i) => {
                if let managed::Value::Struct(r) = &mut rows[i] {
                    props::set_field(r, "second", second);
                }
            }
            None => rows.push(managed::Value::Struct(Fields(vec![
                ("first".to_owned(), managed::Value::PPtr(PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(shader) })),
                ("second".to_owned(), second),
            ]))),
        }
        props::update_fields(e, id, |f| props::set_field(f, "m_Shaders", managed::Value::Array(rows)))?;
    }
    Ok(boolean(changed))
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    keywords2019::install(vm, e);
    if e.unity_version == "2017.4.24f1" {
        // The retail player's registration at RVA 0x659fa0 maps this name
        // to RVA 0x8b98a0: ret. Its original managed ctor still stores the
        // shader, pass type and keywords before invoking this player hook.
        on(vm, e, "UnityEngine.ShaderVariantCollection+ShaderVariant", &["Internal_CheckVariant"], 3, true, |_, _, _| Ok(None));
    }
    if e.since(2019, 1) && !e.since(2021, 2) {
        // KKS retail RVA 0x96afc0 loads the first int32 from the value
        // reference and jumps to 0x673780: unsigned (index - 256) <= 63.
        on(vm, e, "UnityEngine.Rendering.ShaderKeyword", &["IsKeywordLocal_Injected"], 1, true, |_, vm, a| {
            let Value::Struct(keyword) = crate::native::math::deref(vm, &a[0])? else {
                return Err(crate::native::host("expected ShaderKeyword value"));
            };
            for (field, value) in &keyword.fields {
                if vm.assembly(field.assembly)?.field(field.token)?.name == "m_KeywordIndex" {
                    return Ok(boolean((256..320).contains(&value.as_i32()?)));
                }
            }
            Err(crate::native::host("ShaderKeyword index field missing"))
        });
    }
    on(vm,e,"UnityEngine.ShaderVariantCollection+ShaderVariant",&["CheckShaderVariant"],3,true,|e,vm,a|{
        let Some(id)=e.world()?.try_id(&a[0]) else{return e.string(vm,"Shader cannot be null")};
        let keys=keywords(vm,&a[2])?;
        let tag=match a[1].as_i32()? {
            0=>"Always",1=>"Vertex",2=>"VertexLM",3=>"VertexLMRGBM",4=>"ForwardBase",
            5=>"ForwardAdd",6=>"PrePassBase",7=>"PrePassFinal",8=>"ShadowCaster",
            10=>"Deferred",11=>"Meta",12=>"MotionVectors",13=>"ScriptableRenderPipeline",
            14=>"SRPDefaultUnlit",_=>return e.string(vm,"Unknown shader pass type")
        };
        let shader=material::shader_info(e,id)?;
        let wanted=keys.split_whitespace().map(str::to_owned).collect::<std::collections::BTreeSet<_>>();
        for pass in shader.sub_shaders.iter().flat_map(|s|&s.passes){
            let mode=pass.tags.iter().find(|(k,_)|k.eq_ignore_ascii_case("LightMode")).map_or("Always",|(_,v)|v.as_str());
            if !mode.eq_ignore_ascii_case(tag){continue}
            let stages=[&pass.vertex,&pass.fragment];
            let mut union=std::collections::BTreeSet::new();
            for stage in stages{for v in stage {union.extend(v.keywords.iter().cloned());}}
            if wanted.is_subset(&union)&&stages.into_iter().all(|stage|{
                let active=stage.iter().flat_map(|v|v.keywords.iter().cloned()).collect();
                let subset=wanted.intersection(&active).cloned().collect::<std::collections::BTreeSet<_>>();
                stage.is_empty()||stage.iter().any(|v|v.keywords==subset)
            }){return Ok(Some(Value::Null))}
        }
        e.string(vm,&format!("No {tag} shader variant for keywords {keys}"))
    });
    on(vm, e, SVC, &["Internal_Create"], 1, true, |e, vm, a| {
        let fields = Fields(vec![("m_Shaders".to_owned(), managed::Value::Array(Vec::new()))]);
        material::new_asset(e, vm, a[0].as_object()?, CLASS, "", fields)?;
        Ok(None)
    });
    on(vm, e, SVC, &["get_shaderCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| shaders(f).len() as i32)?)))
    });
    on(vm, e, SVC, &["get_variantCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(props::with_fields(e, id, |f, _| shaders(f).iter().map(|r| variants(r).len() as i32).sum())?)))
    });
    on(vm, e, SVC, &["ContainsVariant", "ContainsInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 0));
    on(vm, e, SVC, &["AddVariant", "AddInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 1));
    on(vm, e, SVC, &["RemoveVariant", "RemoveInternal"], 3, false, |e, vm, a| variant_op(e, vm, a, 2));
    on(vm, e, SVC, &["Clear"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_Shaders", managed::Value::Array(Vec::new())))?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn keyword_lists_compare_as_sets() {
        assert_eq!(super::normalized("B  A A"), "A B");
    }
}

#[test]
#[ignore = "installed Emotion Creators 2017.4.24f1 original CoreModule"]
fn ec2017_shader_variant_preserves_retail_ctor_without_editor_check() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    crate::native::bind::install(&mut vm, &crate::native::session::empty_engine("2017.4.24f1", [640, 480]));
    let name = "UnityEngine.ShaderVariantCollection+ShaderVariant";
    let ty = vm.find_type(core, name)?;
    let before = vm.default_value(&ty)?;
    let object = vm.box_value(before, &ty)?.as_object()?;
    let _root = vm.root(object)?;
    let reference = ManagedByRef::Boxed(object);
    let ctor = vm.find_method(core, name, ".ctor", 3)?;
    let item = vm.string("RETAIL_VARIANT_CHECK_PROBE")?;
    let string_ty = vm.builtin("System.String");
    let keywords = Value::Object(vm.new_array(string_ty, vec![Value::Object(item)])?);
    // Invalid editor-side variant is still stored by the original retail
    // ctor: the real player check returns directly without inspecting it.
    vm.invoke(ctor, &[Value::ByRef(reference.clone()), Value::Null, Value::I32(123), keywords.clone()])?;
    let Value::Struct(after) = vm.read_byref(&reference)? else { anyhow::bail!("variant struct") };
    for (f, v) in after.fields {
        match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "shader" => assert!(v.is_null()),
            "passType" => assert_eq!(v.as_i32()?, 123),
            "keywords" => assert_eq!(v, keywords),
            key => anyhow::bail!("unexpected variant property {key}"),
        }
    }
    Ok(())
}

#[test]
#[ignore = "installed Koikatsu Sunshine 2019.4.9f1 original CoreModule"]
fn installed_kks_2019_keyword_local_range_matches_original() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    crate::native::bind::install(&mut vm, &crate::native::session::empty_engine("2019.4.9f1", [640, 480]));
    let name = "UnityEngine.Rendering.ShaderKeyword";
    let ty = vm.find_type(core, name)?;
    let method = vm.find_method(core, name, "IsKeywordLocal", 1)?;
    for (index, expected) in [
        (i32::MIN, 0), (-1, 0), (0, 0), (255, 0), (256, 1),
        (257, 1), (319, 1), (320, 0), (i32::MAX, 0),
    ] {
        let Value::Struct(mut data) = vm.default_value(&ty)? else { anyhow::bail!("keyword layout") };
        let field = vm.instance_fields(&ty)?.into_iter().find(|f| {
            vm.assembly(f.assembly).and_then(|a| a.field(f.token)).is_ok_and(|f| f.name == "m_KeywordIndex")
        }).expect("2019 original keyword index");
        data.fields.insert(field, Value::I32(index));
        let result = vm.invoke(method.clone(), &[Value::Struct(data)])?.unwrap();
        assert_eq!(result.as_i32()?, expected, "keyword {index}");
    }
    Ok(())
}
