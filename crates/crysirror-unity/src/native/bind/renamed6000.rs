// SPDX-License-Identifier: MPL-2.0
//! Calls which later Unity 6 releases declare under another name, or with
//! spans and caller-owned arrays, for an operation bound elsewhere.
use super::*;
use super::{entity_ids, generated_wrappers::shared, physics::member};
use crate::native::{host, math::{boolean, put}, text};
use crysirror_dotnet::clr::metadata::TypeSig;
use crysirror_dotnet::clr::value::ManagedByRef;

const INSTANCE: bool = false;
const STATIC: bool = true;
const GO: &str = "UnityEngine.GameObject";
const O: &str = "UnityEngine.Object";
const MIXER: &str = "UnityEngine.Audio.AudioMixer";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2023, 2) {
        return;
    }
    const SAME: &[(&str, &str, &str, usize, bool)] = &[
        (O, "SetName", "set_name", 1, INSTANCE),
        (O, "FindObjectFromInstanceIDThreadSafe", "FindObjectFromInstanceID", 1, STATIC),
        (GO, "GetComponentFastPath", "GetComponent", 1, INSTANCE),
        (GO, "TryGetComponentFastPath", "TryGetComponentInternal", 1, INSTANCE),
        (MIXER, "SetFloatInternal", "SetFloat", 2, INSTANCE),
        (MIXER, "ClearFloatInternal", "ClearFloat", 1, INSTANCE),
        (MIXER, "TransitionToSnapshotsInternal", "TransitionToSnapshots", 3, INSTANCE),
        ("UnityEngine.ParticleSystem", "EmitWithParams_Internal", "Emit_Injected", 2, INSTANCE),
        ("UnityEngine.Event", "SetTypeInternal", "set_type", 1, INSTANCE),
        ("UnityEngine.SceneManagement.Scene", "GetRootGameObjectsInternalList", "GetRootGameObjectsInternal", 2, STATIC),
    ];
    for &(owner, name, handler, arity, is_static) in SAME {
        if let Some(f) = shared(vm, e, owner, handler, arity, is_static) {
            on(vm, e, owner, &[name], arity, is_static, move |_, vm, a| f(vm, a));
        }
    }
    if !e.since(6000, 0) {
        return;
    }
    objects(vm, e);
    arrays(vm, e);
    font_faces(vm, e);
}

fn objects(vm: &mut Runtime, e: &Shared) {
    if let Some(get) = shared(vm, e, GO, "GetComponent", 1, INSTANCE) {
        on(vm, e, "UnityEngine.Component", &["GetComponentFastPath"], 1, INSTANCE, move |e, vm, a| {
            let owner = {
                let w = e.world()?;
                let id = w.id(&a[0])?;
                w.wrapper(w.owner(id)?)?
            };
            get(vm, &[owner, a[1].clone()])
        });
    }
    on(vm, e, O, &["AllocateEntityIds"], 1, STATIC, |e, vm, a| {
        let count = usize::try_from(a[0].as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("entity id count"))?;
        let ty = e.managed_type(vm, "UnityEngine.EntityId")?;
        let mut ids = Vec::with_capacity(count);
        for _ in 0..count {
            let id = e.world()?.allocate_id(false);
            ids.push(entity_ids::encode(vm, &ty, id)?);
        }
        Ok(Some(Value::Object(vm.new_array(ty, ids)?)))
    });
    on(vm, e, "UnityEngine.Random", &["get_onUnitCircle_Injected"], 1, STATIC, |e, vm, a| {
        let t = super::runtime::unit(&mut e.settings()?.random) * std::f32::consts::TAU;
        e.layouts.put_vec2(vm, &a[0], glam::Vec2::new(t.cos(), t.sin()))?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Shader", &["TryConvertPropertyIDToName"], 2, STATIC, |e, vm, a| {
        let id = a[0].as_i32()?;
        let name = e.gfx()?.property_name(id);
        // Unknown ids have no registered name to give back.
        let known = !name.is_empty() && e.gfx()?.property_id(&name) == id;
        let value = if known { e.string(vm, &name)?.unwrap_or(Value::Null) } else { Value::Null };
        put(vm, &a[1], value)?;
        Ok(boolean(known))
    });
    on(vm, e, "UnityEngine.Material", &["GetPropertyCount"], 0, INSTANCE, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let count = match material::material(e, vm, id)?.shader {
            Some(shader) => material::shader_info(e, shader)?.properties.len(),
            None => 0,
        };
        Ok(Some(Value::I32(count as i32)))
    });
    guids(vm, e);
}

/// `GUID` is 32 hexadecimal digits, the low digit of each word first.
fn guids(vm: &mut Runtime, e: &Shared) {
    const GUID: &str = "UnityEngine.GUID";
    fn value(e: &Engine, vm: &mut Runtime, words: [u32; 4]) -> R<Value> {
        let ty = e.managed_type(vm, GUID)?;
        let image: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        vm.native_value_from_image(&ty, &image)
    }
    on(vm, e, GUID, &["GUIDToHexInternal"], 1, STATIC, |e, vm, a| {
        let v = crate::native::math::deref(vm, &a[0])?;
        let ty = e.managed_type(vm, GUID)?;
        let image = vm.native_value_image(&ty, &v)?;
        let hex: String = image.iter().flat_map(|b| [b & 15, b >> 4]).map(|d| char::from_digit(u32::from(d), 16).unwrap_or('0')).collect();
        e.string(vm, &hex)
    });
    on(vm, e, GUID, &["HexToGUIDInternal"], 1, STATIC, |e, vm, a| {
        let hex = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let digits: Option<Vec<u32>> = hex.chars().map(|c| c.to_digit(16)).collect();
        let mut words = [0; 4];
        if let Some(digits) = digits.filter(|d| d.len() == 32) {
            for (i, d) in digits.into_iter().enumerate() {
                words[i / 8] |= d << (4 * (i % 8));
            }
        }
        value(e, vm, words).map(Some)
    });
    on(vm, e, GUID, &["GenerateGUIDInternal"], 0, STATIC, |e, vm, _| {
        // A player only needs it unique, not reproducible or secret.
        use std::hash::{BuildHasher, Hasher};
        let mut words = [0; 4];
        for pair in words.chunks_exact_mut(2) {
            let bits = std::collections::hash_map::RandomState::new().build_hasher().finish();
            pair.copy_from_slice(&[bits as u32, (bits >> 32) as u32]);
        }
        value(e, vm, words).map(Some)
    });
}

/// The elements of a span, or of an array or `List<T>` as earlier
/// releases pass.
pub(super) fn elements(vm: &mut Runtime, v: &Value) -> R<Vec<Value>> {
    match v {
        Value::Object(o) => match vm.heap.get(*o)? {
            crysirror_dotnet::clr::heap::ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => vm.list_values(*o),
        },
        Value::Struct(span) => {
            if let Some((layout, bytes)) = vm.packed_items(v)? {
                return Ok(bytes.chunks_exact(layout.size.max(1)).map(|b| layout.read(b)).collect());
            }
            let ty = span.ty.generic_args.first().cloned().ok_or_else(|| host("span element type"))?;
            let size = vm.unmanaged_size(&ty)?.filter(|n| *n > 0).ok_or_else(|| host("span element layout"))?;
            let image = vm.span_image(v)?;
            image.chunks_exact(size).map(|b| vm.native_value_from_image(&ty, b)).collect()
        }
        _ => Ok(Vec::new()),
    }
}

/// Copy a result array over a caller's array of the same total length.
fn overwrite(vm: &mut Runtime, target: &Value, values: Vec<Value>) -> R<()> {
    let array = target.as_object()?;
    if vm.array_values(target)?.len() != values.len() {
        return Err(host("the result does not fit the supplied array"));
    }
    for (index, value) in values.into_iter().enumerate() {
        vm.write_byref(&ManagedByRef::ArrayElement { array, index }, value)?;
    }
    Ok(())
}

fn arrays(vm: &mut Runtime, e: &Shared) {
    const SCENE: &str = "UnityEngine.SceneManagement.Scene";
    on(vm, e, SCENE, &["GetRootGameObjectsInternalArray"], 2, STATIC, |e, vm, a| {
        let values = {
            let w = e.world()?;
            w.roots(a[0].as_i32()?).into_iter().filter_map(|g| w.wrapper(g).ok()).collect()
        };
        overwrite(vm, &a[1], values)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.Resources", &["InstanceIDToObjectArray"], 3, STATIC, |e, vm, a| {
        let count = usize::try_from(a[1].as_i32()?).ok().filter(|n| *n <= crate::MAX_OBJECTS).ok_or_else(|| host("entity id count"))?;
        let stride = entity_ids::stride(e, vm)?;
        let bytes = if count == 0 { Vec::new() } else { vm.read_native(a[0].as_native_int()? as usize, count * stride)? };
        let array = a[2].as_object()?;
        for (index, b) in bytes.chunks_exact(stride).enumerate() {
            let object = {
                let w = e.world()?;
                w.wrapper_opt(w.generation_from_instance_id(i32::from_le_bytes([b[0], b[1], b[2], b[3]])))
            };
            vm.write_byref(&ManagedByRef::ArrayElement { array, index }, object)?;
        }
        Ok(None)
    });
    for name in ["Internal_GetHeights", "Internal_GetHoles"] {
        let Some(get) = shared(vm, e, "UnityEngine.TerrainData", name, 4, INSTANCE) else { continue };
        on(vm, e, "UnityEngine.TerrainData", &[name], 5, INSTANCE, move |_, vm, a| {
            let array = get(vm, &a[..5])?.ok_or_else(|| host("terrain array"))?;
            let values = vm.array_values(&array)?;
            overwrite(vm, &a[5], values)?;
            Ok(None)
        });
    }
    const IC: &str = "UnityEngine.ImageConversion";
    for (kind, arity) in [("PNG", 5), ("TGA", 5), ("JPG", 6), ("EXR", 6)] {
        let Some(encode) = shared(vm, e, IC, &format!("EncodeArrayTo{kind}"), arity, STATIC) else { continue };
        on(vm, e, IC, &[&format!("EncodeArrayTo{kind}_Internal")], arity, STATIC, move |_, vm, a| {
            let bytes = vm.span_image(&a[0])?;
            let bytes = vm.new_byte_array(bytes)?;
            let _root = vm.root(bytes)?;
            let mut args = a.to_vec();
            args[0] = Value::Object(bytes);
            encode(vm, &args)
        });
    }
}

/// 6000.7 keeps any number of faces open and names one by `FontFaceHandle`
/// where the earlier calls use the single current face.
fn font_faces(vm: &mut Runtime, e: &Shared) {
    const OWNER: &str = "UnityEngine.TextCore.LowLevel.FontEngine";
    const HANDLE: &str = "UnityEngine.TextCore.LowLevel.FontFaceHandle";
    const MARK: &str = "_FontFaceHandle";
    let mut calls = Vec::new();
    {
        let Ok(Some(ty)) = e.managed_type_if_loaded(vm, OWNER) else { return };
        let Ok(asm) = vm.assembly(ty.assembly) else { return };
        let Ok(def) = asm.type_def(ty.token) else { return };
        for m in def.methods.iter().filter_map(|t| asm.method(*t).ok()) {
            if m.name.contains(MARK) && !m.name.ends_with("_Injected") {
                calls.push((m.name.clone(), m.signature.params.len(), matches!(m.signature.return_type, TypeSig::ValueType(_))));
            }
        }
    }
    fn id_of(vm: &mut Runtime, handle: &Value) -> R<i64> {
        let v = crate::native::math::deref(vm, handle)?;
        Ok(member(vm, &v, "fontInstanceID")?.as_i64()?)
    }
    for (name, arity, value_result) in calls {
        if matches!(name.as_str(), "IsColorFontFace_FontFaceHandle_Internal" | "IsVariableFontFace_FontFaceHandle_Internal") {
            // These queries also accept a missing or closed handle.
            continue;
        }
        let base = name.replace(MARK, "");
        if name.starts_with("UnloadFontFace") {
            on(vm, e, OWNER, &[&name], arity, STATIC, |e, vm, a| {
                let id = id_of(vm, &a[0])?;
                Ok(Some(Value::I32(super::font_engine::close_face(e, id)?)))
            });
            continue;
        }
        if name.starts_with("LoadFontFace") {
            // (source, size, index[, owner], out handle)
            let owned = base.contains("_OwnerId");
            let target = base.replace("_FaceIndex_OwnerId_FromFont", "_and_FaceIndex_FromFont");
            let operands = arity - 1 - usize::from(owned);
            let Some(load) = shared(vm, e, OWNER, &target, operands, STATIC) else { continue };
            on(vm, e, OWNER, &[&name], arity, STATIC, move |e, vm, a| {
                let result = super::font_engine::with_face(e, None, || load(vm, &a[..operands]))?;
                let Some(opened) = result.1 else { return Ok(result.0) };
                let value = super::physics::named(e, vm, HANDLE, &[
                    ("fontInstanceID", Value::I64(opened.id)),
                    ("faceIndex", Value::I32(opened.index)),
                    ("pointSize", Value::I32(opened.size)),
                ])?;
                put(vm, &a[arity - 1], value)?;
                Ok(result.0)
            });
            continue;
        }
        let supplied = arity - 1 + usize::from(value_result);
        let short = base.trim_end_matches("_Internal").to_owned();
        let affix = if value_result { "_Injected" } else { "" };
        let found = [base.replace("_MultiThread", "_Internal_MultiThread"), base.clone(), short]
            .into_iter()
            .find_map(|target| shared(vm, e, OWNER, &format!("{target}{affix}"), supplied, STATIC));
        let Some(f) = found else { continue };
        let resizes = name.starts_with("SetFaceSize");
        on(vm, e, OWNER, &[&format!("{name}{affix}")], supplied + 1, STATIC, move |e, vm, a| {
            let id = id_of(vm, &a[0])?;
            let result = super::font_engine::with_face(e, Some(id), || f(vm, &a[1..]))?.0;
            if resizes && result == Some(Value::I32(0)) {
                super::extras::put_fields(vm, &a[0], &[("pointSize", a[1].clone())])?;
            }
            Ok(result)
        });
    }
}
