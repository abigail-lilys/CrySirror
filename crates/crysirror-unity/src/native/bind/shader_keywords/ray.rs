// SPDX-License-Identifier: MPL-2.0
//! The declared space is immutable. Only the per-asset enabled set changes.
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::{
    bind::{compute::kernel::platform, props},
    classes::RAY_TRACING_SHADER,
};

const TY: &str = "UnityEngine.Rendering.RayTracingShader";

fn names<'a>(f: &'a Fields, key: &str) -> impl Iterator<Item = &'a str> {
    f.array(key)
        .unwrap_or_default()
        .iter()
        .filter_map(|v| match v {
            Field::String(n) if !n.is_empty() => Some(n.as_str()),
            _ => None,
        })
}

pub(super) fn declared(fields: &Fields) -> Vec<String> {
    let Some(f) = platform(fields) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for key in ["globalKeywords", "localKeywords", "dynamicKeywords"] {
        for name in names(f, key) {
            if !result.iter().any(|s| s == name) {
                result.push(name.to_owned());
            }
        }
    }
    result
}

fn owner(vm: &mut Runtime, v: &Value) -> R<i32> {
    let s = member(vm, v, "m_SpaceInfo")?;
    space_id(vm, &s)
}

pub(super) fn flag(e: &Engine, vm: &mut Runtime, v: &Value, key: &str) -> R<Option<bool>> {
    let v = deref(vm, v)?;
    let id = owner(vm, &v)?;
    if id == 0 || e.world()?.obj(id)?.class != RAY_TRACING_SHADER {
        return Ok(None);
    }
    let i = member(vm, &v, "m_Index")?.as_i32()? as usize;
    props::with_fields(e, id, |fields, _| {
        let all = declared(fields);
        Some(
            platform(fields)
                .is_some_and(|f| names(f, key).any(|s| all.get(i).is_some_and(|n| n == s))),
        )
    })
}

fn resolve(vm: &mut Runtime, id: i32, all: &[String], v: &Value, typed: bool) -> R<Option<String>> {
    if !typed {
        if v.is_null() {
            return Ok(None);
        }
        let n = text(vm, v)?;
        return Ok(all.contains(&n).then_some(n));
    }
    let v = deref(vm, v)?;
    if owner(vm, &v)? != id {
        return Ok(None);
    }
    let i = member(vm, &v, "m_Index")?.as_i32()? as usize;
    let Some(n) = all.get(i) else { return Ok(None) };
    let name = member(vm, &v, "m_Name")?;
    Ok((!name.is_null() && text(vm, &name)? == *n).then(|| n.clone()))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (typed, enable, disable, query, get, set) in [
        (
            false,
            "EnableKeyword",
            "DisableKeyword",
            "IsKeywordEnabled",
            "GetShaderKeywords",
            "SetShaderKeywords",
        ),
        (
            true,
            "EnableLocalKeyword",
            "DisableLocalKeyword",
            "IsLocalKeywordEnabled",
            "GetEnabledKeywords",
            "SetEnabledKeywords",
        ),
    ] {
        for (name, action) in [(enable, Some(true)), (disable, Some(false)), (query, None)] {
            on(vm, e, TY, &[name], 1, false, move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = resolve(vm, id, &space(e, id)?, &a[1], typed)?;
                if let Some(enable) = action {
                    if let Some(key) = key {
                        set_compute(e, id, key, enable)?;
                    }
                    Ok(None)
                } else {
                    let g = e.gfx()?;
                    Ok(boolean(key.is_some_and(|k| {
                        g.compute_keywords.get(&id).is_some_and(|v| v.contains(&k))
                    })))
                }
            });
        }
        on(vm, e, TY, &[get], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let enabled = e
                .gfx()?
                .compute_keywords
                .get(&id)
                .cloned()
                .unwrap_or_default();
            if typed {
                return locals(e, vm, id, Some(&enabled));
            }
            let mut names = space(e, id)?;
            names.retain(|s| enabled.contains(s));
            Ok(Some(crate::player_bindings::string_array(
                vm,
                names.into_iter(),
            )?))
        });
        on(vm, e, TY, &[set], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let all = space(e, id)?;
            let mut enabled = Vec::new();
            if !a[1].is_null() {
                for v in vm.array_values(&a[1])? {
                    if let Some(n) = resolve(vm, id, &all, &v, typed)?
                        && !enabled.contains(&n)
                    {
                        enabled.push(n);
                    }
                }
            }
            e.gfx()?.compute_keywords.insert(id, enabled);
            Ok(None)
        });
    }
    on(vm, e, TY, &["SetLocalKeyword"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(key) = resolve(vm, id, &space(e, id)?, &a[1], true)? {
            set_compute(e, id, key, bool_arg(&a[2])?)?;
        }
        Ok(None)
    });
}
