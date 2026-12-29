// SPDX-License-Identifier: MPL-2.0
//! Reference properties use the file owning each PPtr. Curves and gradients
//! have copy semantics even when two overrides came from the same object.
use super::*;
use crate::native::bind::{lines, particles};

const NAMED: &str = "m_NamedObject";
fn object(e: &Engine, vm: &mut Runtime, id: i32, key: i32, asset: bool) -> R<Option<(Value, i32)>> {
    let entry = if asset {
        let name = e.gfx()?.property_name(key);
        props::with_fields(e, id, |f, file| {
            Some((defaults(f.fields("m_Infos")?, &name, NAMED)?, file))
        })?
    } else {
        fetch(e, vm, id, key, NAMED)?
    };
    let Some((Field::PPtr(ptr), file)) = entry else {
        return Ok(None);
    };
    let v = props::resolve_pointer(e, vm, file, Some(ptr))?;
    if v.is_null() {
        return Ok(None);
    }
    let w = e.world()?;
    Ok(Some((v.clone(), w.obj(w.id(&v)?)?.class)))
}
pub(super) fn dimension(class: i32) -> Option<i32> {
    match class {
        28 | 84 | 86 | 152 | 158 | 171 => Some(2),
        117 => Some(3),
        89 => Some(4),
        187 => Some(5),
        188 => Some(6),
        _ => None,
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let fx = owner!(e, "VisualEffect");
    let asset_type = owner!(e, "VisualEffectAsset");
    metadata(vm, e);
    for (api, field, curve) in [
        ("AnimationCurve", "m_AnimationCurve", true),
        ("Gradient", "m_Gradient", false),
    ] {
        on(
            vm,
            e,
            fx,
            &[&format!("Has{api}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                Ok(boolean(fetch(e, vm, id, a[1].as_i32()?, field)?.is_some()))
            },
        );
        on(
            vm,
            e,
            fx,
            &[&format!("Set{api}")],
            2,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = a[1].as_i32()?;
                if fetch(e, vm, id, key, field)?.is_none() {
                    return Err(host(format!("missing VFX {api} {key}")));
                }
                let f = match e.native_get(values::ptr(vm, &a[2])?)? {
                    NativeValue::Curve(c) if curve => particles::curve_fields(&c),
                    NativeValue::Gradient(g) if !curve => lines::gradient_fields(&g),
                    _ => return Err(host(format!("invalid VFX {api} input"))),
                };
                override_field(e, id, key, field, Field::Struct(f))?;
                Ok(None)
            },
        );
        on(
            vm,
            e,
            fx,
            &[&format!("Internal_Get{api}")],
            2,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = a[1].as_i32()?;
                let Some((Field::Struct(f), _)) = fetch(e, vm, id, key, field)? else {
                    return Err(host(format!("missing VFX {api} {key}")));
                };
                let ptr = values::ptr(vm, &a[2])?;
                let v = match e.native_get(ptr)? {
                    NativeValue::Curve(_) if curve => {
                        NativeValue::Curve(values::curve_from_fields(&f))
                    }
                    NativeValue::Gradient(_) if !curve => {
                        NativeValue::Gradient(values::gradient_from_fields(&f))
                    }
                    _ => return Err(host(format!("invalid VFX {api} output"))),
                };
                e.native_set(ptr, v)?;
                Ok(None)
            },
        );
    }
    for (api, mesh) in [("Mesh", true), ("Texture", false)] {
        let matches = move |class| {
            if mesh {
                class == 43
            } else {
                dimension(class).is_some()
            }
        };
        on(
            vm,
            e,
            fx,
            &[&format!("Has{api}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = a[1].as_i32()?;
                let Some(asset) = props::object_id(e, vm, id, "m_Asset")? else {
                    return Ok(boolean(false));
                };
                Ok(boolean(
                    object(e, vm, asset, key, true)?.is_some_and(|(_, class)| matches(class)),
                ))
            },
        );
        on(
            vm,
            e,
            fx,
            &[&format!("Get{api}")],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let v = object(e, vm, id, a[1].as_i32()?, false)?
                    .filter(|(_, class)| matches(*class))
                    .map_or(Value::Null, |v| v.0);
                Ok(Some(v))
            },
        );
        on(
            vm,
            e,
            fx,
            &[&format!("Set{api}")],
            2,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = a[1].as_i32()?;
                let asset = props::object_id(e, vm, id, "m_Asset")?
                    .ok_or_else(|| host("VFX missing asset"))?;
                let Some((_, class)) =
                    object(e, vm, asset, key, true)?.filter(|(_, class)| matches(*class))
                else {
                    return Err(host(format!("no typed default VFX {api} {key}")));
                };
                let ptr = if a[2].is_null() {
                    crate::PPtr::default()
                } else {
                    let w = e.world()?;
                    let target = w.id(&a[2])?;
                    let ty = w.obj(target)?.class;
                    if !matches(ty) || dimension(class) != dimension(ty) {
                        return Err(host("VFX reference type mismatch"));
                    }
                    crate::PPtr {
                        file_id: props::INSTANCE_FILE,
                        path_id: i64::from(target),
                    }
                };
                override_field(e, id, key, NAMED, Field::PPtr(ptr))?;
                Ok(None)
            },
        );
    }
    for owner in [fx, asset_type] {
        on(
            vm,
            e,
            owner,
            &["GetTextureDimension"],
            1,
            false,
            move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let asset = if owner == fx {
                    props::object_id(e, vm, id, "m_Asset")?
                } else {
                    Some(id)
                };
                let dim = match asset {
                    Some(asset) => object(e, vm, asset, a[1].as_i32()?, true)?
                        .and_then(|(_, class)| dimension(class)),
                    None => None,
                };
                Ok(Some(Value::I32(dim.unwrap_or(-1))))
            },
        )
    }
}

fn metadata(vm: &mut Runtime, e: &Shared) {
    let asset_type = owner!(e, "VisualEffectAsset");
    on(vm, e, asset_type, &["GetEvents"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let names = props::with_fields(e, id, |f, _| {
            let info = f
                .fields("m_Infos")
                .ok_or_else(|| host("VFX event metadata"))?;
            records(info, "m_Events")
                .map(|v| {
                    v.string("name")
                        .map(str::to_owned)
                        .ok_or_else(|| host("unnamed VFX event"))
                })
                .collect::<R<Vec<_>>>()
        })??;
        let list = names
            .iter()
            .map(|name| vm.string(name).map(Value::Object))
            .collect::<R<Vec<_>>>()?;
        vm.list_assign(a[1].as_object()?, list)?;
        Ok(None)
    });
    on(
        vm,
        e,
        asset_type,
        &["GetExposedProperties"],
        1,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let properties = props::with_fields(e, id, |f, _| {
                let info = f
                    .fields("m_Infos")
                    .ok_or_else(|| host("VFX expression metadata"))?;
                let sheet = info
                    .fields("m_PropertySheet")
                    .ok_or_else(|| host("VFX missing property sheet"))?;
                let mut types = HashMap::new();
                for (k, v) in &sheet.0 {
                    let Field::Struct(group) = v else { continue };
                    for row in records(group, "m_Array") {
                        if let Some(index) = row.int("m_ExpressionIndex") {
                            types.insert(index, k.as_str());
                        }
                    }
                }
                records(info, "m_ExposedExpressions")
                    .map(super::mapping)
                    .map(|row| {
                        let name = row
                            .string("nameId")
                            .ok_or_else(|| host("unnamed VFX property"))?;
                        let index = row
                            .int("index")
                            .ok_or_else(|| host("VFX exposed expression index"))?;
                        let field = types
                            .get(&index)
                            .ok_or_else(|| host(format!("unresolved VFX expression {index}")))?;
                        Ok((name.to_owned(), field.to_string()))
                    })
                    .collect::<R<Vec<_>>>()
            })??;
            let mut list = vec![];
            for (name, field) in properties {
                let ty = match field.as_str() {
                    "m_Float" => vm.builtin("System.Single"),
                    "m_Int" => vm.builtin("System.Int32"),
                    "m_Uint" => vm.builtin("System.UInt32"),
                    "m_Bool" => vm.builtin("System.Boolean"),
                    NAMED => {
                        let key = e.gfx()?.property_id(&name);
                        let Some((_, class)) = object(e, vm, id, key, true)? else {
                            return Err(host(format!(
                                "unresolved type of null VFX property {name}"
                            )));
                        };
                        let ty = crate::native::classes::managed(class)
                            .ok_or_else(|| host(format!("unknown VFX resource class {class}")))?;
                        e.managed_type(vm, &ty)?
                    }
                    kind => {
                        let ty = match kind {
                            "m_AnimationCurve" => "AnimationCurve",
                            "m_Gradient" => "Gradient",
                            _ => TYPES
                                .into_iter()
                                .find(|t| t.field() == kind)
                                .ok_or_else(|| host(format!("unknown VFX property {kind}")))?
                                .api(),
                        };
                        e.managed_type(vm, &format!("UnityEngine.{ty}"))?
                    }
                };
                let n = Value::Object(vm.string(&name)?);
                let t = Value::Object(vm.type_object(&ty)?);
                list.push(crate::native::bind::text::make_struct(
                    e,
                    vm,
                    "UnityEngine.VFX.VFXExposedProperty",
                    &[("name", n), ("type", t)],
                )?);
            }
            vm.list_assign(a[1].as_object()?, list)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        owner!(e, "VFXManager"),
        &["GetComponents"],
        0,
        true,
        |e, vm, _| {
            let ty = e.managed_type(vm, owner!(e, "VisualEffect"))?;
            let mut values = vec![];
            {
                let w = e.world()?;
                for &id in w.component_ids(2083052967) {
                    let go = w.owner(id)?;
                    if w.active_in_hierarchy(go)
                        && w.go(go)?.scene != crate::native::loader::ASSET_SCENE
                        && crate::native::bind::ui::component(&w, go, 2083052967) == Some(id)
                    {
                        values.push(w.wrapper(id)?);
                    }
                }
            }
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        },
    );
}
