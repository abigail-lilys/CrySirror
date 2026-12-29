// SPDX-License-Identifier: MPL-2.0
//! Shader keyword handles. 2021.2 split them into `GlobalKeyword` and
//! `LocalKeyword`, the latter indexing the keyword space of one shader; older
//! releases have one `ShaderKeyword` with a signed index, -1 when unknown.
//! Indices are opaque to scripts. A keyword space handle is the instance id
//! of its Shader or ComputeShader.
use super::{material, on, physics::{member, named}, shader_variants::keywords2019};
use crate::native::{Engine, R, Shared, host, math::{bool_arg, boolean, deref, put}, text};
use crysirror_dotnet::clr::{Runtime, Value};

mod ray;

const GLOBAL: &str = "UnityEngine.Rendering.GlobalKeyword";
const LOCAL: &str = "UnityEngine.Rendering.LocalKeyword";
const SPACE: &str = "UnityEngine.Rendering.LocalKeywordSpace";
const EITHER: &str = "UnityEngine.Rendering.ShaderKeyword";
const SHADER: &str = "UnityEngine.Shader";
const COMPUTE: &str = "UnityEngine.ComputeShader";
const MATERIAL: &str = "UnityEngine.Material";
/// `ShaderKeywordType.UserDefined`.
const USER_DEFINED: i32 = 16;

/// Names of the created global keywords, in index order.
#[derive(Debug, Default)]
pub(crate) struct Globals(Vec<String>);

impl Globals {
    fn find(&self, name: &str) -> Option<usize> {
        let built_in = keywords2019::STARTUP;
        built_in.iter().position(|(n, _)| *n == name).or_else(|| Some(built_in.len() + self.0.iter().position(|n| n == name)?))
    }

    pub(crate) fn create(&mut self, name: &str) -> usize {
        self.find(name).unwrap_or_else(|| {
            self.0.push(name.to_owned());
            self.len() - 1
        })
    }

    fn len(&self) -> usize {
        keywords2019::STARTUP.len() + self.0.len()
    }

    pub(super) fn name(&self, index: usize) -> Option<&str> {
        let built_in = keywords2019::STARTUP;
        built_in.get(index).map(|(n, _)| *n).or_else(|| self.0.get(index.checked_sub(built_in.len())?).map(String::as_str))
    }
}

fn kind(name: &str) -> i32 {
    keywords2019::STARTUP.iter().find(|(n, _)| *n == name).map_or(USER_DEFINED, |(_, t)| *t)
}

/// Enabling a keyword by name also creates it.
fn global_index(e: &Engine, name: &str) -> R<Option<usize>> {
    let mut g = e.gfx()?;
    if g.global_keywords.iter().any(|k| k == name) {
        return Ok(Some(g.keyword_names.create(name)));
    }
    Ok(g.keyword_names.find(name))
}

/// Unsigned forms compare an unknown index with the count.
fn index_value(index: Option<usize>) -> Option<Value> {
    Some(Value::I32(index.map_or(-1, |i| i as i32)))
}

/// The keywords a Shader declares. Compute kernels are not executed, so a
/// ComputeShader has the keywords scripts enabled on it.
fn space(e: &Engine, id: i32) -> R<Vec<String>> {
    let class = e.world()?.obj(id)?.class;
    if class == crate::native::classes::RAY_TRACING_SHADER {
        return super::props::with_fields(e, id, |fields, _| ray::declared(fields));
    }
    if class == material::CLASS_SHADER {
        return Ok(material::shader_info(e, id)?.keywords.clone());
    }
    Ok(e.gfx()?.compute_keywords.get(&id).cloned().unwrap_or_default())
}

fn space_id(vm: &mut Runtime, v: &Value) -> R<i32> {
    let v = deref(vm, v)?;
    match member(vm, &v, "m_KeywordSpace")? {
        Value::NativeInt(id) => i32::try_from(id).map_err(|_| host("invalid shader keyword space")),
        _ => Err(host("invalid shader keyword space")),
    }
}

fn space_value(e: &Engine, vm: &mut Runtime, id: i32) -> R<Value> {
    named(e, vm, SPACE, &[("m_KeywordSpace", Value::NativeInt(id as isize))])
}

fn local(e: &Engine, vm: &mut Runtime, id: i32, name: &str, index: Option<usize>) -> R<Value> {
    let space = space_value(e, vm, id)?;
    let text = Value::Object(vm.string(name)?);
    let index = index_value(index).unwrap_or(Value::Null);
    named(e, vm, LOCAL, &[("m_SpaceInfo", space), ("m_Name", text), ("m_Index", index)])
}

fn locals(e: &Engine, vm: &mut Runtime, id: i32, enabled: Option<&[String]>) -> R<Option<Value>> {
    let mut out = Vec::new();
    for (i, name) in space(e, id)?.iter().enumerate() {
        if enabled.is_none_or(|on| on.contains(name)) {
            out.push(local(e, vm, id, name, Some(i))?);
        }
    }
    let ty = e.managed_type(vm, LOCAL)?;
    Ok(Some(Value::Object(vm.new_array(ty, out)?)))
}

fn globals(e: &Engine, vm: &mut Runtime, enabled: bool) -> R<Option<Value>> {
    let names: Vec<(usize, String)> = {
        let mut g = e.gfx()?;
        for name in g.global_keywords.clone() {
            g.keyword_names.create(&name);
        }
        (0..g.keyword_names.len())
            .filter_map(|i| Some((i, g.keyword_names.name(i)?.to_owned())))
            .filter(|(_, n)| !enabled || g.global_keywords.contains(n))
            .collect()
    };
    let mut out = Vec::with_capacity(names.len());
    for (i, name) in names {
        // 6000.2 and later identify a global keyword by index alone.
        let keyword = if e.since(6000, 2) {
            named(e, vm, GLOBAL, &[("m_Index", Value::I32(i as i32))])?
        } else {
            let text = Value::Object(vm.string(&name)?);
            named(e, vm, GLOBAL, &[("m_Name", text), ("m_Index", Value::I32(i as i32))])?
        };
        out.push(keyword);
    }
    let ty = e.managed_type(vm, GLOBAL)?;
    Ok(Some(Value::Object(vm.new_array(ty, out)?)))
}

pub(super) fn set_compute(e: &Engine, id: i32, name: String, enable: bool) -> R<()> {
    let mut g = e.gfx()?;
    let all = g.compute_keywords.entry(id).or_default();
    all.retain(|n| *n != name);
    if enable {
        all.push(name);
    }
    Ok(())
}

fn has_local_keywords(vm: &Runtime, e: &Engine) -> bool {
    e.managed_type_if_loaded(vm, LOCAL).is_ok_and(|t| t.is_some())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // Linux 2021.3.45f2 (835360) and 2022.3.62f3 (7bbcc0) also
    // diagnose attempts to use the editor-only keyword set at runtime.
    if e.since(2023, 1) || (e.build_target == Some(24) && e.since(2021, 2)) {
        player_keyword_set(vm, e);
    }
    split(vm, e);
    compute(vm, e);
    if !keywords2019::active(e) {
        signed(vm, e);
    }
}

// The player has no editor preprocessing scope. Linux 6000.7.0f1
// 0x2d9fe40..0x2da0270 reports the same error for all eight operations.
// GetEnabledKeywords still allocates a typed empty array. The handles
// belong to the build pipeline and must never change runtime keywords.
fn player_keyword_set(vm: &mut Runtime, e: &Shared) {
    const SET: &str = "UnityEngine.Rendering.ShaderKeywordSet";
    const MESSAGE: &str = "ShaderKeywordSet cannot be used outside of IPreprocessShaders or IPreprocessComputeShaders.";
    for (name, arity) in [
        ("IsGlobalKeywordEnabled_Injected", 2),
        ("IsKeywordEnabled_Injected", 3),
        ("IsKeywordNameEnabled_Injected", 2),
        ("EnableGlobalKeyword_Injected", 2),
        ("EnableKeywordName_Injected", 2),
        ("DisableGlobalKeyword_Injected", 2),
        ("DisableKeywordName_Injected", 2),
        ("GetEnabledKeywords_Injected", 1),
    ] {
        // Bind the native entry itself. The player rejects the operation
        // before dereferencing either the handle or the marshalled name.
        // Keep Unity's own wrapper and its argument conversions intact.
        super::register(vm, e, SET, name, arity, true, std::sync::Arc::new(move |e, vm, _| {
            e.warn(format!("Debug.Error: {MESSAGE}"));
            super::runtime::log_callbacks::notify(e, vm, MESSAGE, "", 0)?;
            if name == "GetEnabledKeywords_Injected" {
                let keyword = e.managed_type(vm, EITHER)?;
                Ok(Some(Value::Object(vm.new_array(keyword, vec![])?)))
            } else if name.starts_with("Is") {
                Ok(boolean(false))
            } else {
                Ok(None)
            }
        }));
    }
}

/// 2021.2 and later.
fn split(vm: &mut Runtime, e: &Shared) {
    if !has_local_keywords(vm, e) {
        return;
    }
    if e.since(6000, 3) {
        ray::install(vm, e);
    }
    for ty in [GLOBAL, EITHER] {
        on(vm, e, ty, &["GetGlobalKeywordCount"], 0, true, |e, _, _| Ok(Some(Value::I32(e.gfx()?.keyword_names.len() as i32))));
        on(vm, e, ty, &["GetGlobalKeywordIndex"], 1, true, |e, vm, a| {
            let name = text(vm, &a[0])?;
            Ok(index_value(global_index(e, &name)?))
        });
        on(vm, e, ty, &["CreateGlobalKeyword"], 1, true, |e, vm, a| {
            let name = text(vm, &a[0])?;
            e.gfx()?.keyword_names.create(&name);
            Ok(None)
        });
    }
    on(vm, e, EITHER, &["GetGlobalShaderKeywordType"], 1, true, |e, _, a| {
        let g = e.gfx()?;
        Ok(Some(Value::I32(usize::try_from(a[0].as_i32()?).ok().and_then(|i| g.keyword_names.name(i)).map_or(0, kind))))
    });
    on(vm, e, SHADER, &["GetAllGlobalKeywords"], 0, true, |e, vm, _| globals(e, vm, false));
    on(vm, e, SHADER, &["GetEnabledGlobalKeywords"], 0, true, |e, vm, _| globals(e, vm, true));
    for ty in [SHADER, COMPUTE, "UnityEngine.Rendering.RayTracingShader"] {
        on(vm, e, ty, &["get_keywordSpace_Injected"], 1, false, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = space_value(e, vm, id)?;
            put(vm, &a[1], v)?;
            Ok(None)
        });
    }
    for (ty, count, index) in [
        (LOCAL, "GetShaderKeywordCount", "GetShaderKeywordIndex"),
        (LOCAL, "GetComputeShaderKeywordCount", "GetComputeShaderKeywordIndex"),
        (LOCAL, "GetRayTracingShaderKeywordCount", "GetRayTracingShaderKeywordIndex"),
        (EITHER, "GetKeywordCount", "GetKeywordIndex"),
        (EITHER, "GetComputeShaderKeywordCount", "GetComputeShaderKeywordIndex"),
    ] {
        on(vm, e, ty, &[count], 1, true, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(space(e, id)?.len() as i32)))
        });
        on(vm, e, ty, &[index], 2, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let name = text(vm, &a[1])?;
            Ok(index_value(space(e, id)?.iter().position(|n| *n == name)))
        });
    }
    fn entry(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<String>> {
        let id = space_id(vm, &a[0])?;
        let index = a[1].as_i32()?;
        Ok(if id == 0 { None } else { usize::try_from(index).ok().and_then(|i| space(e, id).map(|s| s.get(i).cloned()).transpose()).transpose()? })
    }
    // From 6000.2 `GlobalKeyword.name` asks with the bare index.
    on(vm, e, GLOBAL, &["GetGlobalKeywordName"], 1, true, |e, vm, a| {
        let index = usize::try_from(a[0].as_i32()?).ok();
        let name = index.and_then(|i| e.gfx().ok()?.keyword_names.name(i).map(str::to_owned));
        match name {
            Some(name) => e.string(vm, &name),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, LOCAL, &["IsValid_Injected"], 2, true, |e, vm, a| Ok(boolean(entry(e, vm, a)?.is_some())));
    on(vm, e, LOCAL, &["GetKeywordType_Injected"], 2, true, |e, vm, a| Ok(Some(Value::I32(entry(e, vm, a)?.map_or(0, |n| kind(&n))))));
    // `m_KeywordFlags` is not part of the decoded shader form; a player
    // build keeps multi_compile and shader_feature variants alike.
    on(vm, e, LOCAL, &["IsDynamic_Injected"], 1, true, |e, vm, a| {
        Ok(boolean(ray::flag(e, vm, &a[0], "dynamicKeywords")?.unwrap_or(false)))
    });
    on(vm, e, LOCAL, &["IsOverridable_Injected"], 1, true, |e, vm, a| {
        if let Some(flag) = ray::flag(e, vm, &a[0], "globalKeywords")? {
            return Ok(boolean(flag));
        }
        let v = deref(vm, &a[0])?;
        let name = member(vm, &v, "m_Name")?;
        let name = text(vm, &name)?;
        Ok(boolean(global_index(e, &name)?.is_some()))
    });
    on(vm, e, SPACE, &["GetKeywordCount_Injected"], 1, true, |e, vm, a| {
        let id = space_id(vm, &a[0])?;
        Ok(Some(Value::I32(space(e, id)?.len() as i32)))
    });
    on(vm, e, SPACE, &["GetKeywordNames_Injected"], 1, true, |e, vm, a| {
        let id = space_id(vm, &a[0])?;
        Ok(Some(crate::player_bindings::string_array(vm, space(e, id)?.into_iter())?))
    });
    on(vm, e, SPACE, &["GetKeywords_Injected"], 1, true, |e, vm, a| {
        let id = space_id(vm, &a[0])?;
        locals(e, vm, id, None)
    });
    on(vm, e, SPACE, &["GetKeyword_Injected"], 3, true, |e, vm, a| {
        let id = space_id(vm, &a[0])?;
        let name = text(vm, &a[1])?;
        let index = space(e, id)?.iter().position(|n| *n == name);
        let v = local(e, vm, id, &name, index)?;
        put(vm, &a[2], v)?;
        Ok(None)
    });
    on(vm, e, MATERIAL, &["GetEnabledKeywords"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let m = material::material(e, vm, id)?;
        match m.shader {
            Some(shader) => locals(e, vm, shader, Some(&m.keywords)),
            None => {
                let ty = e.managed_type(vm, LOCAL)?;
                Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
            }
        }
    });
    on(vm, e, COMPUTE, &["GetEnabledKeywords"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        locals(e, vm, id, None)
    });
    for (name, enable) in [("EnableLocalKeyword_Injected", true), ("DisableLocalKeyword_Injected", false)] {
        on(vm, e, COMPUTE, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let v = deref(vm, &a[1])?;
            let name = member(vm, &v, "m_Name")?;
            set_compute(e, id, text(vm, &name)?, enable)?;
            Ok(None)
        });
    }
    on(vm, e, COMPUTE, &["SetLocalKeyword_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = deref(vm, &a[1])?;
        let name = member(vm, &v, "m_Name")?;
        set_compute(e, id, text(vm, &name)?, bool_arg(&a[2])?)?;
        Ok(None)
    });
    on(vm, e, COMPUTE, &["IsLocalKeywordEnabled_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = deref(vm, &a[1])?;
        let name = member(vm, &v, "m_Name")?;
        let name = text(vm, &name)?;
        Ok(boolean(space(e, id)?.contains(&name)))
    });
    on(vm, e, COMPUTE, &["SetEnabledKeywords"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut names = Vec::new();
        for v in vm.array_values(&a[1])? {
            let name = member(vm, &v, "m_Name")?;
            names.push(text(vm, &name)?);
        }
        e.gfx()?.compute_keywords.insert(id, names);
        Ok(None)
    });
}

fn compute(vm: &mut Runtime, e: &Shared) {
    on(vm, e, COMPUTE, &["GetShaderKeywords"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let names = e.gfx()?.compute_keywords.get(&id).cloned().unwrap_or_default();
        Ok(Some(crate::player_bindings::string_array(vm, names.into_iter())?))
    });
    on(vm, e, COMPUTE, &["SetShaderKeywords"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let mut names = Vec::new();
        if !a[1].is_null() {
            for v in vm.array_values(&a[1])? {
                names.push(text(vm, &v)?);
            }
        }
        e.gfx()?.compute_keywords.insert(id, names);
        Ok(None)
    });
}

/// 2018.3 to 2021.1. Local indices follow the 256 or 384 global ones; this
/// registry has no fixed limit, so locals start at a separate base.
fn signed(vm: &mut Runtime, e: &Shared) {
    const LOCAL_BASE: usize = 1 << 16;
    if has_local_keywords(vm, e) {
        return;
    }
    fn index_of(vm: &mut Runtime, v: &Value) -> R<i32> {
        let v = deref(vm, v)?;
        if let Value::I32(i) = v {
            return Ok(i);
        }
        member(vm, &v, "m_KeywordIndex")?.as_i32()
    }
    fn name_of(e: &Engine, shader: Option<i32>, index: i32) -> R<Option<String>> {
        let Ok(index) = usize::try_from(index) else { return Ok(None) };
        if let Some(i) = index.checked_sub(LOCAL_BASE) {
            return shader.map_or(Ok(None), |id| Ok(space(e, id)?.get(i).cloned()));
        }
        Ok(e.gfx()?.keyword_names.name(index).map(str::to_owned))
    }
    on(vm, e, EITHER, &["GetGlobalKeywordIndex", "GetShaderKeywordIndex"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        Ok(index_value(global_index(e, &name)?))
    });
    on(vm, e, EITHER, &["GetGlobalKeywordName_Injected", "GetShaderKeywordName"], 1, true, |e, vm, a| {
        let index = index_of(vm, &a[0])?;
        match name_of(e, None, index)? {
            Some(name) => e.string(vm, &name),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, EITHER, &["GetGlobalKeywordType_Injected", "GetShaderKeywordType"], 1, true, |e, vm, a| {
        let index = index_of(vm, &a[0])?;
        Ok(Some(Value::I32(name_of(e, None, index)?.map_or(0, |n| kind(&n)))))
    });
    on(vm, e, EITHER, &["IsKeywordLocal_Injected"], 1, true, |_, vm, a| Ok(boolean(index_of(vm, &a[0])? >= LOCAL_BASE as i32)));
    for (index, name, ty) in [
        ("GetKeywordIndex", "GetKeywordName_Injected", "GetKeywordType_Injected"),
        ("GetComputeShaderKeywordIndex", "GetComputeShaderKeywordName_Injected", "GetComputeShaderKeywordType_Injected"),
    ] {
        on(vm, e, EITHER, &[index], 2, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let name = text(vm, &a[1])?;
            Ok(index_value(match global_index(e, &name)? {
                Some(i) => Some(i),
                None => space(e, id)?.iter().position(|n| *n == name).map(|i| LOCAL_BASE + i),
            }))
        });
        on(vm, e, EITHER, &[name], 2, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = index_of(vm, &a[1])?;
            match name_of(e, Some(id), index)? {
                Some(name) => e.string(vm, &name),
                None => Ok(Some(Value::Null)),
            }
        });
        on(vm, e, EITHER, &[ty], 2, true, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let index = index_of(vm, &a[1])?;
            Ok(Some(Value::I32(name_of(e, Some(id), index)?.map_or(0, |n| kind(&n)))))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_keywords_keep_their_index() {
        let mut g = Globals::default();
        let first = g.create("_A");
        assert_eq!(first, keywords2019::STARTUP.len());
        assert_eq!(g.create("_B"), first + 1);
        assert_eq!(g.create("_A"), first);
        assert_eq!(g.name(first + 1), Some("_B"));
        assert_eq!((g.find("_C"), g.name(g.len())), (None, None));
        assert_eq!(g.find("SPOT"), Some(0));
    }
}
