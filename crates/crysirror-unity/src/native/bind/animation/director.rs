// SPDX-License-Identifier: MPL-2.0
//! A PlayableDirector's serialized asset and per-instance track bindings.
//! A binding with a null target is distinct from a removed binding.
mod graph;
pub(super) mod play;
use super::{on, props, resolve};
use crate::native::{Engine, R, Shared, host, loader};
use crate::{
    PPtr,
    managed::{Fields, Value as Field},
};
use crysirror_dotnet::clr::{Runtime, Value};

const DIRECTOR: &str = "UnityEngine.Playables.PlayableDirector";

fn runtime_ptr(e: &Engine, value: &Value) -> R<PPtr> {
    if value.is_null() {
        return Ok(PPtr::default());
    }
    Ok(PPtr {
        file_id: props::INSTANCE_FILE,
        path_id: i64::from(e.world()?.id(value)?),
    })
}

fn binding_index(e: &Engine, file: Option<usize>, rows: &[Field], key: i32) -> R<Option<usize>> {
    for (index, row) in rows.iter().enumerate() {
        let Field::Struct(row) = row else { continue };
        let Some(ptr) = row.pptr("key") else { continue };
        let found = if ptr.file_id == props::INSTANCE_FILE {
            ptr.path_id == i64::from(key)
        } else if let Some(file) = file {
            let src = resolve(&mut *e.files()?, file, ptr)?;
            let loaded = e
                .loaded
                .lock()
                .map_err(|_| host("Unity loaded object lock"))?;
            src.and_then(|s| loaded.get(&s).copied()) == Some(key)
        } else {
            false
        };
        if found {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn bound_value(e: &Engine, vm: &mut Runtime, file: Option<usize>, row: &Field) -> R<Value> {
    let Field::Struct(row) = row else {
        return Err(host("invalid PlayableDirector scene binding"));
    };
    let ptr = row.pptr("value").unwrap_or_default();
    if ptr.file_id == props::INSTANCE_FILE {
        return Ok(e.world()?.wrapper_opt(Some(ptr.path_id as i32)));
    }
    match file {
        Some(f) => loader::load_pptr(e, vm, f, ptr),
        None => Ok(Value::Null),
    }
}

fn change(e: &Engine, director: i32, key: &Value, target: Option<&Value>) -> R<()> {
    let key = runtime_ptr(e, key)?;
    if key.is_null() {
        return Ok(());
    }
    let (fields, file) = props::component_fields(e, director)?;
    let mut rows = fields.array("m_SceneBindings").unwrap_or(&[]).to_vec();
    let index = binding_index(e, file, &rows, key.path_id as i32)?;
    match target {
        Some(value) => {
            let row = Field::Struct(Fields(vec![
                ("key".to_owned(), Field::PPtr(key)),
                ("value".to_owned(), Field::PPtr(runtime_ptr(e, value)?)),
            ]));
            if let Some(i) = index {
                rows[i] = row
            } else {
                rows.push(row)
            }
        }
        None => {
            if let Some(i) = index {
                rows.remove(i);
            } else {
                return Ok(());
            }
        }
    }
    props::update_fields(e, director, |f| {
        props::set_field(f, "m_SceneBindings", Field::Array(rows))
    })
}

/// The `m_ExposedReferences` row for a PropertyName, matched by its string.
fn reference_index(rows: &[Field], name: &str) -> Option<usize> {
    rows.iter().position(|row| matches!(row, Field::Struct(r) if r.string("first") == Some(name)))
}

fn references(e: &Engine, director: i32) -> R<(Vec<Field>, Option<usize>)> {
    let (fields, file) = props::component_fields(e, director)?;
    let rows = match props::field(&fields, "m_ExposedReferences") {
        Some(Field::Struct(r)) => r.array("m_References").unwrap_or(&[]).to_vec(),
        _ => Vec::new(),
    };
    Ok((rows, file))
}

fn store_references(e: &Engine, director: i32, rows: Vec<Field>) -> R<()> {
    let value = Field::Struct(Fields(vec![("m_References".to_owned(), Field::Array(rows))]));
    props::update_fields(e, director, |f| props::set_field(f, "m_ExposedReferences", value))
}

fn property_name(vm: &Runtime, id: &Value) -> R<Option<String>> {
    let id = crate::native::bind::extras::get_field(vm, id, "id")?.as_i32()?;
    crate::native::bind::extras::property_name_text(id)
}

fn set_reference(e: &Engine, vm: &Runtime, director: &Value, id: &Value, value: Option<&Value>) -> R<()> {
    let director = e.world()?.id(director)?;
    let Some(name) = property_name(vm, id)? else { return Ok(()) };
    let (mut rows, _) = references(e, director)?;
    let index = reference_index(&rows, &name);
    match value {
        Some(v) => {
            let row = Field::Struct(Fields(vec![
                ("first".to_owned(), Field::String(name)),
                ("second".to_owned(), Field::PPtr(runtime_ptr(e, v)?)),
            ]));
            match index {
                Some(i) => rows[i] = row,
                None => rows.push(row),
            }
        }
        None => match index {
            Some(i) => {
                rows.remove(i);
            }
            None => return Ok(()),
        },
    }
    store_references(e, director, rows)
}

fn get_reference(e: &Engine, vm: &mut Runtime, director: &Value, id: &Value, valid: &Value) -> R<Option<Value>> {
    let director = e.world()?.id(director)?;
    let found = match property_name(vm, id)? {
        Some(name) => {
            let (rows, file) = references(e, director)?;
            match reference_index(&rows, &name) {
                Some(i) => {
                    let Field::Struct(row) = &rows[i] else { return Err(host("invalid exposed reference")) };
                    let ptr = row.pptr("second").unwrap_or_default();
                    Some(if ptr.file_id == props::INSTANCE_FILE {
                        e.world()?.wrapper_opt(Some(ptr.path_id as i32))
                    } else if let Some(f) = file {
                        loader::load_pptr(e, vm, f, ptr)?
                    } else {
                        Value::Null
                    })
                }
                None => None,
            }
        }
        None => None,
    };
    crate::native::math::put(vm, valid, Value::I32(i32::from(found.is_some())))?;
    Ok(Some(found.unwrap_or(Value::Null)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    play::install(vm, e);
    // 2019.4 9343E0: a native exposed-property table resolves a name. The
    // tables here are PlayableDirectors, named by their instance id.
    if e.unity_version.starts_with("5.6.") {
        // Win64 7e61f0 -> ExposedReferenceTable::GetReferenceValue
        // (2569b0). A matching entry sets valid even for a null target.
        on(vm,e,"UnityEngine.ExposedPropertyResolver",&["INTERNAL_CALL_ResolveReferenceInternal"],3,true,|e,vm,a|{
            let raw=a[0].as_native_int()?;
            if raw==0 {
                return Err(crysirror_dotnet::clr::Error::Managed{
                    type_name:"System.ArgumentNullException".into(),
                    message:"table".into(),stack_trace:vec![]
                });
            }
            let id=i32::try_from(raw).map_err(|_|host("unknown exposed property table"))?;
            let owner=e.world()?.wrapper(id)?;
            let (fields,_)=props::component_fields(e,id)?;
            if !matches!(props::field(&fields,"m_ExposedReferences"),Some(Field::Struct(_))) {
                return Err(host("object does not own an exposed reference table"))
            }
            get_reference(e,vm,&owner,&a[1],&a[2])
        });
    }
    if e.since(2018, 1) {
        on(vm, e, "UnityEngine.ExposedPropertyResolver", &["ResolveReferenceBindingsInternal_Injected"], 3, true, |e, vm, a| {
            let id = i32::try_from(a[0].as_native_int()?).map_err(|_| host("unknown exposed property table"))?;
            let director = {
                let w = e.world()?;
                if w.objects.get(&id).is_none_or(|o| o.class != 320) {
                    return Err(host("unknown exposed property table"));
                }
                w.wrapper(id)?
            };
            get_reference(e, vm, &director, &a[1], &a[2])
        });
    }
    // ---- Exposed references (IExposedPropertyTable) ----
    on(vm, e, DIRECTOR, &["SetReferenceValue_Injected"], 2, false, |e, vm, a| {
        set_reference(e, vm, &a[0], &a[1], Some(&a[2]))?;
        Ok(None)
    });
    on(vm, e, DIRECTOR, &["INTERNAL_CALL_SetReferenceValue"], 3, true, |e, vm, a| {
        set_reference(e, vm, &a[0], &a[1], Some(&a[2]))?;
        Ok(None)
    });
    on(vm, e, DIRECTOR, &["ClearReferenceValue_Injected"], 1, false, |e, vm, a| {
        set_reference(e, vm, &a[0], &a[1], None)?;
        Ok(None)
    });
    on(vm, e, DIRECTOR, &["GetReferenceValue_Injected"], 2, false, |e, vm, a| get_reference(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, DIRECTOR, &["INTERNAL_CALL_GetReferenceValue"], 3, true, |e, vm, a| get_reference(e, vm, &a[0], &a[1], &a[2]));
    on(
        vm,
        e,
        DIRECTOR,
        &["SetPlayableAsset", "SetPlayableAssetInternal"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            if props::get_object(e, vm, id, "m_PlayableAsset")?.object_ref() != a[1].object_ref() {
                play::stop(e, vm, id)?;
            }
            props::set_object(e, id, "m_PlayableAsset", &a[1])?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["Internal_GetPlayableAsset", "GetPlayableAssetInternal"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            props::get_object(e, vm, id, "m_PlayableAsset").map(Some)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["Internal_SetGenericBinding", "SetGenericBinding"],
        2,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            change(e, id, &a[1], Some(&a[2]))?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        DIRECTOR,
        &["ClearGenericBinding"],
        1,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            change(e, id, &a[1], None)?;
            Ok(None)
        },
    );
    for (name, has_only) in [("GetGenericBinding", false), ("HasGenericBinding", true)] {
        on(vm, e, DIRECTOR, &[name], 1, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let key = e.world()?.try_id(&a[1]);
            let (fields, file) = props::component_fields(e, id)?;
            let rows = fields.array("m_SceneBindings").unwrap_or(&[]);
            let index = match key {
                Some(k) => binding_index(e, file, rows, k)?,
                None => None,
            };
            Ok(Some(if has_only {
                Value::I32(i32::from(index.is_some()))
            } else if let Some(i) = index {
                bound_value(e, vm, file, &rows[i])?
            } else {
                Value::Null
            }))
        });
    }
}
