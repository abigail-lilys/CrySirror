// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.0–6000.7 `GraphicsStateCollection` (both
//! `UnityEngine.Experimental.Rendering.GraphicsStateCollection` and
//! `UnityEngine.Rendering.GraphicsStateCollection`).
//!
//! Tracks shader-variant keys and associated graphics-state blobs per asset on
//! the CPU, persists/loads JSON through the client storage capability, and
//! answers warmup/trace queries synchronously.
mod variants;
mod states;
use super::{material, on};
use crate::managed::Fields;
use crate::native::{
    Engine, R, Shared,
    math::{boolean, deref, put},
    text,
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{BTreeMap, HashMap};

/// Class ID of `GraphicsStateCollection` in Unity 6000.x.
const CLASS_GSC: i32 = 41386430;
const EXP_GSC: &str = "UnityEngine.Experimental.Rendering.GraphicsStateCollection";
const STD_GSC: &str = "UnityEngine.Rendering.GraphicsStateCollection";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
struct VariantKey {
    shader_id: i32,
    pass_id: i32,
    pass_name: String,
    subshader_index: i32,
    keywords: Vec<String>,
}

#[derive(Clone, Debug)]
struct Collection {
    version: i32,
    runtime_platform: i32,
    graphics_device_type: i32,
    quality_level_name: String,
    tracing: bool,
    warmed_up: bool,
    variants: BTreeMap<VariantKey, Vec<Vec<u8>>>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedCollection {
    version: i32,
    runtime_platform: i32,
    graphics_device_type: i32,
    quality_level_name: String,
    tracing: bool,
    warmed_up: bool,
    variants: Vec<(VariantKey, Vec<Vec<u8>>)>,
}

impl From<&Collection> for SavedCollection {
    fn from(c: &Collection) -> Self {
        Self {
            version: c.version,
            runtime_platform: c.runtime_platform,
            graphics_device_type: c.graphics_device_type,
            quality_level_name: c.quality_level_name.clone(),
            tracing: c.tracing,
            warmed_up: c.warmed_up,
            variants: c
                .variants
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        }
    }
}

impl From<SavedCollection> for Collection {
    fn from(s: SavedCollection) -> Self {
        Self {
            version: s.version,
            runtime_platform: s.runtime_platform,
            graphics_device_type: s.graphics_device_type,
            quality_level_name: s.quality_level_name,
            tracing: s.tracing,
            warmed_up: s.warmed_up,
            variants: s.variants.into_iter().collect(),
        }
    }
}

impl Default for Collection {
    fn default() -> Self {
        Self {
            version: 1,
            runtime_platform: 2, // WindowsPlayer
            graphics_device_type: 2, // Direct3D11
            quality_level_name: String::new(),
            tracing: false,
            warmed_up: false,
            variants: BTreeMap::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Collections {
    items: HashMap<i32, Collection>,
}

fn store(e: &Engine) -> R<std::sync::MutexGuard<'_, Collections>> {
    crate::native::lock(&e.graphics_state_collections, "graphics state collections")
}

fn read_variant_key(e: &Engine, vm: &mut Runtime, value: &Value) -> R<VariantKey> {
    let v = deref(vm, value)?;
    let shader = super::extras::get_field(vm, &v, "shader").unwrap_or(Value::Null);
    let shader_id = e.world()?.try_id(&shader).unwrap_or(0);
    let pass_id = super::extras::get_field(vm, &v, "passId")
        .and_then(|x| {
            if let Value::Struct(_) = x {
                super::extras::get_field(vm, &x, "m_Index").and_then(|i| i.as_i32())
            } else {
                x.as_i32()
            }
        })
        .unwrap_or(0);
    let pass_name = super::extras::get_field(vm, &v, "passName")
        .ok()
        .filter(|x| !x.is_null())
        .and_then(|x| text(vm, &x).ok())
        .unwrap_or_default();
    let subshader_index = super::extras::get_field(vm, &v, "subshaderIndex")
        .and_then(|x| x.as_i32())
        .unwrap_or(0);
    let mut keywords = Vec::new();
    if let Ok(kw_val) = super::extras::get_field(vm, &v, "keywords")
        && !kw_val.is_null()
        && let Ok(items) = super::renamed6000::elements(vm, &kw_val)
    {
        for item in items {
            if let Ok(name_val) = super::extras::get_field(vm, &item, "m_Name")
                && !name_val.is_null()
                && let Ok(s) = text(vm, &name_val)
            {
                keywords.push(s);
            } else if let Ok(s) = text(vm, &item) {
                keywords.push(s);
            }
        }
    }
    keywords.sort();
    Ok(VariantKey {
        shader_id,
        pass_id,
        pass_name,
        subshader_index,
        keywords,
    })
}

fn read_state_bytes(vm: &mut Runtime, value: &Value) -> R<Vec<u8>> {
    let v = deref(vm, value)?;
    match &v {
        Value::Struct(s) => {
            let ty = s.ty.clone();
            if let Ok(bytes) = vm.native_value_image(&ty, &v) {
                return Ok(bytes);
            }
            Ok(vec![0u8; 4])
        }
        Value::I32(n) => Ok(n.to_le_bytes().to_vec()),
        Value::I64(n) => Ok(n.to_le_bytes().to_vec()),
        _ => Ok(Vec::new()),
    }
}

fn completed_job_handle(e: &Engine, vm: &mut Runtime) -> R<Value> {
    if let Some(ty) = e.managed_type_if_loaded(vm, "Unity.Jobs.JobHandle")? {
        return vm.default_value(&ty);
    }
    Ok(Value::I64(0))
}

fn read_storage_path(e: &Engine, path: &str) -> Option<Vec<u8>> {
    let norm = path.replace('\\', "/");
    for mount in [
        crysirror_core::path::Mount::Save,
        crysirror_core::path::Mount::Cache,
        crysirror_core::path::Mount::Asset,
    ] {
        if let Ok(vfs) = crysirror_core::path::VfsPath::new(mount, &norm)
            && let Ok(bytes) = e.storage.read(&vfs)
        {
            return Some(bytes);
        }
    }
    None
}

fn write_storage_path(e: &Engine, path: &str, bytes: &[u8]) -> bool {
    let norm = path.replace('\\', "/");
    let Ok(vfs) = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Save, &norm) else {
        return false;
    };
    e.storage.write_atomic(&vfs, bytes).is_ok()
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(6000, 0) {
        return;
    }
    for owner in [EXP_GSC, STD_GSC] {
        install_for(vm, e, owner);
    }
}

fn install_for(vm: &mut Runtime, e: &Shared, owner: &str) {
    on(vm, e, owner, &["Internal_Create"], 1, true, |e, vm, a| {
        let id = material::new_asset(e, vm, a[0].as_object()?, CLASS_GSC, "", Fields::default())?;
        store(e)?.items.entry(id).or_default();
        Ok(None)
    });
    for (get, set, field) in [
        ("get_version", "set_version", 0u8),
        ("get_runtimePlatform", "set_runtimePlatform", 1),
        ("get_graphicsDeviceType", "set_graphicsDeviceType", 2),
    ] {
        on(vm, e, owner, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let guard = store(e)?;
            let col = guard.items.get(&id);
            let val = match (field, col) {
                (0, Some(c)) => c.version,
                (1, Some(c)) => c.runtime_platform,
                (2, Some(c)) => c.graphics_device_type,
                (0, None) => 1,
                _ => 2,
            };
            Ok(Some(Value::I32(val)))
        });
        on(vm, e, owner, &[set], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = a[1].as_i32()?;
            let mut guard = store(e)?;
            let col = guard.items.entry(id).or_default();
            match field {
                0 => col.version = v,
                1 => col.runtime_platform = v,
                _ => col.graphics_device_type = v,
            }
            Ok(None)
        });
    }
    on(vm, e, owner, &["get_qualityLevelName"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = store(e)?
            .items
            .get(&id)
            .map(|c| c.quality_level_name.clone())
            .unwrap_or_default();
        e.string(vm, &name)
    });
    on(vm, e, owner, &["set_qualityLevelName"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let name = if a[1].is_null() {
            String::new()
        } else {
            text(vm, &a[1])?
        };
        store(e)?.items.entry(id).or_default().quality_level_name = name;
        Ok(None)
    });
    on(vm, e, owner, &["get_isTracing"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(store(e)?.items.get(&id).is_some_and(|c| c.tracing)))
    });
    on(vm, e, owner, &["BeginTrace"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().tracing = true;
        Ok(None)
    });
    on(vm, e, owner, &["EndTrace"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().tracing = false;
        Ok(None)
    });
    on(vm, e, owner, &["SendToEditor"], 1, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(boolean(false))
    });
    on(vm, e, owner, &["LoadFromFile", "LoadFromFilePath"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].is_null() {
            return Ok(boolean(false));
        } else {
            text(vm, &a[1])?
        };
        let Some(bytes) = read_storage_path(e, &path) else {
            return Ok(boolean(false));
        };
        if let Ok(loaded) = serde_json::from_slice::<SavedCollection>(&bytes) {
            store(e)?.items.insert(id, loaded.into());
            return Ok(boolean(true));
        }
        Ok(boolean(false))
    });
    on(vm, e, owner, &["SaveToFile", "SaveToFilePath"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = if a[1].is_null() {
            return Ok(boolean(false));
        } else {
            text(vm, &a[1])?
        };
        let col = store(e)?.items.get(&id).cloned().unwrap_or_default();
        let saved = SavedCollection::from(&col);
        let Ok(bytes) = serde_json::to_vec(&saved) else {
            return Ok(boolean(false));
        };
        Ok(boolean(write_storage_path(e, &path, &bytes)))
    });
    on(vm, e, owner, &["WarmUp", "WarmUp_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().warmed_up = true;
        completed_job_handle(e, vm).map(Some)
    });
    on(vm, e, owner, &["WarmUp_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().warmed_up = true;
        let handle = completed_job_handle(e, vm)?;
        put(vm, &a[2], handle)?;
        Ok(None)
    });
    on(vm, e, owner, &["WarmUpProgressively", "WarmUpProgressively_Injected"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().warmed_up = true;
        completed_job_handle(e, vm).map(Some)
    });
    on(vm, e, owner, &["WarmUpProgressively_Injected"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        store(e)?.items.entry(id).or_default().warmed_up = true;
        let handle = completed_job_handle(e, vm)?;
        put(vm, &a[3], handle)?;
        Ok(None)
    });
    on(vm, e, owner, &["get_variantCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let n = store(e)?.items.get(&id).map_or(0, |c| c.variants.len());
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, owner, &["get_totalGraphicsStateCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let n: usize = store(e)?
            .items
            .get(&id)
            .map_or(0, |c| c.variants.values().map(Vec::len).sum());
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, owner, &["get_completedWarmupCount"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let guard = store(e)?;
        let n = guard.items.get(&id).map_or(0, |c| {
            if c.warmed_up {
                c.variants.values().map(Vec::len).sum()
            } else {
                0
            }
        });
        Ok(Some(Value::I32(n as i32)))
    });
    on(vm, e, owner, &["get_isWarmedUp"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let guard = store(e)?;
        let done = guard
            .items
            .get(&id)
            .is_none_or(|c| c.warmed_up || c.variants.is_empty());
        Ok(boolean(done))
    });
    on(vm, e, owner, &["ClearVariants"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(col) = store(e)?.items.get_mut(&id) {
            col.variants.clear();
        }
        Ok(None)
    });
    // Leave the real managed overloads intact on verified player modules.
    states::install(vm, e, owner);
    if variants::install(vm, e, owner) {
        return;
    }
    on(vm, e, owner, &["AddVariant", "AddVariant_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = read_variant_key(e, vm, &a[1])?;
        let mut guard = store(e)?;
        let col = guard.items.entry(id).or_default();
        let inserted = !col.variants.contains_key(&key);
        col.variants.entry(key).or_default();
        Ok(boolean(inserted))
    });
    on(vm, e, owner, &["RemoveVariant", "RemoveVariant_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = read_variant_key(e, vm, &a[1])?;
        let removed = store(e)?
            .items
            .get_mut(&id)
            .and_then(|c| c.variants.remove(&key))
            .is_some();
        Ok(boolean(removed))
    });
    on(vm, e, owner, &["ContainsVariant", "ContainsVariant_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = read_variant_key(e, vm, &a[1])?;
        let exists = store(e)?
            .items
            .get(&id)
            .is_some_and(|c| c.variants.contains_key(&key));
        Ok(boolean(exists))
    });
    on(
        vm,
        e,
        owner,
        &["AddGraphicsStateForVariant", "AddGraphicsStateForVariant_Injected"],
        2,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = read_variant_key(e, vm, &a[1])?;
            let state_bytes = read_state_bytes(vm, &a[2])?;
            let mut guard = store(e)?;
            let col = guard.items.entry(id).or_default();
            let list = col.variants.entry(key).or_default();
            let inserted = !list.contains(&state_bytes);
            if inserted {
                list.push(state_bytes);
            }
            Ok(boolean(inserted))
        },
    );
    on(
        vm,
        e,
        owner,
        &[
            "AddGraphicsStatesForVariant",
            "AddGraphicsStatesForVariant_Injected",
        ],
        2,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = read_variant_key(e, vm, &a[1])?;
            let states = if a[2].is_null() {
                Vec::new()
            } else {
                super::renamed6000::elements(vm, &a[2])?
            };
            let mut encoded = Vec::with_capacity(states.len());
            for item in &states {
                encoded.push(read_state_bytes(vm, item)?);
            }
            let mut guard = store(e)?;
            let col = guard.items.entry(id).or_default();
            let list = col.variants.entry(key).or_default();
            let mut added = false;
            for bytes in encoded {
                if !list.contains(&bytes) {
                    list.push(bytes);
                    added = true;
                }
            }
            Ok(boolean(added))
        },
    );
    on(
        vm,
        e,
        owner,
        &[
            "RemoveGraphicsStatesForVariant",
            "RemoveGraphicsStatesForVariant_Injected",
        ],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = read_variant_key(e, vm, &a[1])?;
            let cleared = store(e)?
                .items
                .get_mut(&id)
                .and_then(|c| c.variants.get_mut(&key))
                .map(|list| {
                    let had = !list.is_empty();
                    list.clear();
                    had
                })
                .unwrap_or(false);
            Ok(boolean(cleared))
        },
    );
    on(vm, e, owner, &["GetVariants"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let keys: Vec<VariantKey> = store(e)?
            .items
            .get(&id)
            .map(|c| c.variants.keys().cloned().collect())
            .unwrap_or_default();
        let list_obj = a[1].as_object()?;
        let elem_ty = vm
            .runtime_type(&Value::Object(list_obj))
            .ok()
            .and_then(|t| t.generic_args.into_iter().next());
        let mut out = Vec::with_capacity(keys.len());
        if let Some(ty) = elem_ty {
            for k in keys {
                let mut val = vm.default_value(&ty)?;
                if let Value::Struct(mut sv) = val {
                    for (fh, slot) in &mut sv.fields {
                        let fname = vm.assembly(fh.assembly)?.field(fh.token)?.name.clone();
                        match fname.as_str() {
                            "shader" => *slot = e.world()?.wrapper_opt((k.shader_id != 0).then_some(k.shader_id)),
                            "passName" => *slot = e.string(vm, &k.pass_name)?.unwrap_or(Value::Null),
                            "subshaderIndex" => *slot = Value::I32(k.subshader_index),
                            _ => {}
                        }
                    }
                    val = Value::Struct(sv);
                }
                out.push(val);
            }
        }
        vm.list_assign(list_obj, out)?;
        Ok(None)
    });
    on(
        vm,
        e,
        owner,
        &["GetGraphicsStatesForVariant", "GetGraphicsStatesForVariant_Injected"],
        2,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = read_variant_key(e, vm, &a[1])?;
            let blobs = store(e)?
                .items
                .get(&id)
                .and_then(|c| c.variants.get(&key))
                .cloned()
                .unwrap_or_default();
            let list_obj = a[2].as_object()?;
            let elem_ty = vm
                .runtime_type(&Value::Object(list_obj))
                .ok()
                .and_then(|t| t.generic_args.into_iter().next());
            let mut out = Vec::with_capacity(blobs.len());
            if let Some(ty) = elem_ty {
                let expected = vm.unmanaged_size(&ty)?.unwrap_or(0);
                for blob in blobs {
                    if expected > 0 && blob.len() == expected {
                        out.push(vm.native_value_from_image(&ty, &blob)?);
                    } else {
                        out.push(vm.default_value(&ty)?);
                    }
                }
            }
            vm.list_assign(list_obj, out)?;
            Ok(None)
        },
    );
    on(vm, e, owner, &["GetGraphicsStateCountForVariant", "GetGraphicsStateCountForVariant_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let key = read_variant_key(e, vm, &a[1])?;
        let n = store(e)?
            .items
            .get(&id)
            .and_then(|c| c.variants.get(&key))
            .map_or(0, Vec::len);
        Ok(Some(Value::I32(n as i32)))
    });
}
