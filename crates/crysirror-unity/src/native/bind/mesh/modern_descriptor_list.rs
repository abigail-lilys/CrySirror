// SPDX-License-Identifier: MPL-2.0
//! Exact caller-owned vertex descriptor lists in modern Linux Mono.
//! Respect the original List wrapper and native-memory retirement paths.
use super::{
    CLASS_MESH, managed_buffer, modern_skin_list,
    modern_triangle_readback::{ArrayCapsule, edit_struct},
    modern_vertex_layout::reported,
};
use crate::native::{
    R, Shared,
    bind::{extras::get_field, managed_utf16::typed_referenced_value, props::mono6},
    host,
};
use crysirror_dotnet::clr::{
    Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey, value::ObjectData,
};

const MESH: &str = "UnityEngine.Mesh";
const DESC: &str = "UnityEngine.Rendering.VertexAttributeDescriptor";
const SLOT: &str = "GetVertexAttributesList_Injected";
const WRAPPER: &str = "UnityEngine.Bindings.BlittableListWrapper";
const RESIZE: &str = "ResetListSize";
const HELPERS: &str = "UnityEngine.NoAllocHelpers";
const ROW: usize = 16;

fn reset_size(
    vm: &mut Runtime,
    version: &str,
    asm: usize,
    descriptor: &TypeHandle,
    list: &TypeHandle,
) -> bool {
    let (t, hash) = match version {
        "2023.2.22f1" => (0x06001ff7, 0xfb4f63535f96239e),
        "6000.0.85f2" => (0x06002193, 0xdfb32a35805cc3d0),
        "6000.1.17f1" => (0x06002223, 0xb96c81d9d0c9454b),
        "6000.2.15f1" => (0x060022fe, 0xa1d3c1fdad85e187),
        "6000.3.30f1" => (0x0600246f, 0x74246e7fa0a19f21),
        "6000.4.12f1" => (0x06002739, 0x3a7078e7c05ef720),
        "6000.5.11f1" => (0x0600250b, 0xcc5d485d38e7b0e2),
        "6000.6.12f1" => (0x0600004a, 0x359d4477423bcdd3),
        "6000.7.0f1" => (0x06000062, 0x8c9677847b963f95),
        _ => return false,
    };
    let (Ok(module), Ok(owner)) = (vm.assembly(asm), vm.find_type(asm, HELPERS)) else {
        return false;
    };
    let Ok(method) = module.method(t).cloned() else {
        return false;
    };
    let Some(body) = &method.body else {
        return false;
    };
    let actual = body.code.iter().fold(0xcbf29ce484222325u64, |h, x| {
        (h ^ *x as u64).wrapping_mul(0x100000001b3)
    });
    let sig = &method.signature;
    if method.name != RESIZE
        || method.owner != owner.token
        || actual != hash
        || !matches!(sig.params.as_slice(), [_, TypeSig::I4])
        || sig.has_this
        || sig.explicit_this
        || sig.generic_arity != 1
        || sig.return_type != TypeSig::Void
        || sig.sentinel.is_some()
        || vm
            .signature_type(asm, &sig.params[0], &[], std::slice::from_ref(descriptor))
            .ok()
            .as_ref()
            != Some(list)
    {
        return false;
    }
    let Ok(label) = vm.type_name(list) else {
        return false;
    };
    let ty = list.clone();
    vm.bind(
        MethodKey::new(HELPERS, RESIZE, &[&label, "System.Int32"], true),
        move |vm, a| {
            let [output, Value::I32(count)] = a else {
                return Err(host("unexpected descriptor List resize"));
            };
            if vm.runtime_type(output)? != ty {
                return Err(host("expected original typed descriptor List"));
            }
            let output = output.as_object()?;
            let (which, _) = vm.list_backing(output)?;
            let ObjectData::Array { elements, .. } = vm.heap.get(which)? else {
                return Err(host("invalid descriptor List backing"));
            };
            let n = usize::try_from(*count)
                .ok()
                .filter(|&n| n <= elements.len() && n <= crate::MAX_OBJECTS)
                .ok_or_else(|| host("descriptor List resize exceeds existing capacity"))?;
            vm.list_resize(output, n)?;
            Ok(None)
        },
    );
    true
}

/// Older stock list marshallers copy an owned ReadOnlySpan into a new
/// backing array. Avoid only their Unsafe.As<ListPrivateFieldAccess>
/// alias, not the original typed span conversion or native retirement.
fn reset_contents(
    vm: &mut Runtime,
    version: &str,
    asm: usize,
    element: &TypeHandle,
    list: &TypeHandle,
    max_count: usize,
) -> bool {
    const NAME: &str = "ResetListContents";
    let (t, hash) = match version {
        "2023.2.22f1" => (0x06001ff6, 0xf0c5c5f8f50a664a),
        "6000.0.85f2" => (0x06002192, 0x197ad1ad7c3be0d5),
        "6000.1.17f1" => (0x06002222, 0xdfabcb73ef7e27d2),
        "6000.2.15f1" => (0x060022fc, 0x96db01c505ffcf49),
        "6000.3.30f1" => (0x0600246d, 0x8fb61906681bd048),
        "6000.4.12f1" => (0x06002736, 0x92c0bc6a843a6929),
        // The nested MarshalledArray route calls CollectionChanged and
        // copies into the accessor's Span; it doesn't use this helper.
        "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1" => return true,
        _ => return false,
    };
    let (Ok(module), Ok(owner)) = (vm.assembly(asm), vm.find_type(asm, HELPERS)) else {
        return false;
    };
    let Ok(method) = module.method(t).cloned() else {
        return false;
    };
    let Some(body) = &method.body else {
        return false;
    };
    let actual = body.code.iter().fold(0xcbf29ce484222325u64, |h, x| {
        (h ^ *x as u64).wrapping_mul(0x100000001b3)
    });
    let sig = &method.signature;
    if method.name != NAME
        || method.owner != owner.token
        || actual != hash
        || sig.params.len() != 2
        || sig.has_this
        || sig.explicit_this
        || sig.generic_arity != 1
        || sig.return_type != TypeSig::Void
        || sig.sentinel.is_some()
        || method.flags & (0x10 | 0x0400 | 0x2000) != 0x10
    {
        return false;
    }
    let mut span = vm.builtin("System.ReadOnlySpan`1");
    span.generic_args = vec![element.clone()].into();
    if vm
        .signature_type(asm, &sig.params[0], &[], std::slice::from_ref(element))
        .ok()
        .as_ref()
        != Some(list)
        || vm
            .signature_type(asm, &sig.params[1], &[], std::slice::from_ref(element))
            .ok()
            .as_ref()
            != Some(&span)
    {
        return false;
    }
    let (Ok(list_name), Ok(span_name)) = (vm.type_name(list), vm.type_name(&span)) else {
        return false;
    };
    let list = list.clone();
    vm.bind(
        MethodKey::new(HELPERS, NAME, &[&list_name, &span_name], true),
        move |vm, args| {
            let [dst, source] = args else {
                return Err(host("invalid descriptor List contents arguments"));
            };
            if vm.runtime_type(dst)? != list || vm.runtime_type(source)? != span {
                return Err(host("expected canonical descriptor List and span"));
            }
            vm.list_grow_from_readonly_span(dst.as_object()?, source, max_count)?;
            Ok(None)
        },
    );
    true
}

fn update_wrapped(
    vm: &mut Runtime,
    value: &Value,
    list_wrapper: &TypeHandle,
    allocator: &ArrayCapsule,
    late: bool,
    stride: usize,
    words: &[i32],
) -> R<()> {
    let Value::ByRef(out) = value else {
        return Err(host("expected typed descriptor List wrapper"));
    };
    let outer = typed_referenced_value(vm, value, list_wrapper)?;
    let array = get_field(vm, &outer, "arrayWrapper")?;
    let address = usize::try_from(get_field(vm, &array, "data")?.as_native_int()?)
        .map_err(|_| host("negative vertex descriptor address"))?;
    if !matches!(stride, 1 | 4) || words.len() % stride != 0 || words.len() / stride > crate::MAX_OBJECTS {
        return Err(host("invalid blittable list size or stride"));
    }
    let wanted = words.len() / stride;
    let (size, capacity, owner) = if late {
        (
            get_field(vm, &array, "size")?.as_i32()?,
            get_field(vm, &array, "capacity")?.as_i32()?,
            get_field(vm, &array, "dataOwner")?.as_i32()?,
        )
    } else {
        (
            get_field(vm, &outer, "listSize")?.as_i32()?,
            get_field(vm, &array, "size")?.as_i32()?,
            get_field(vm, &array, "updateFlags")?.as_i32()?,
        )
    };
    if capacity < size || size < 0 || capacity as usize > crate::MAX_OBJECTS || owner != 0 {
        return Err(host("invalid caller-owned vertex descriptor list"));
    }
    let capacity = capacity as usize;
    let publish = |vm: &mut Runtime, address: usize, tag: i32| -> R<()> {
        let mut updated_outer = outer.clone();
        let mut updated_array = array.clone();
        let data = Value::NativeInt(address as isize);
        let n = Value::I32(wanted as i32);
        if late {
            edit_struct(
                vm,
                &mut updated_array,
                &[
                    ("data", data),
                    ("size", n),
                    ("capacity", Value::I32(capacity as i32)),
                    ("dataOwner", Value::I32(tag)),
                ],
            )?;
            edit_struct(vm, &mut updated_outer, &[("arrayWrapper", updated_array)])?;
        } else {
            edit_struct(
                vm,
                &mut updated_array,
                &[
                    ("data", data),
                    ("size", n.clone()),
                    ("updateFlags", Value::I32(tag)),
                ],
            )?;
            edit_struct(
                vm,
                &mut updated_outer,
                &[("arrayWrapper", updated_array), ("listSize", n)],
            )?;
        }
        vm.write_byref(out, updated_outer)
    };
    if wanted == 0 {
        return publish(vm, if late { 0 } else { address }, if late { 5 } else { 4 });
    }
    if wanted <= capacity {
        vm.check_owned_guest_range(address, capacity * stride * 4)?;
        let bytes = words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>();
        vm.write_native(address, &bytes)?;
        return publish(vm, address, if late { 0 } else { 1 });
    }
    allocator.with_owned_words(vm, words, stride, |vm, at| {
        publish(vm, at, if late { 4 } else { 3 })
    })
}

/// 6000.7 uses nested MarshalledArray for one-word list elements.
pub(in crate::native::bind) fn word_output(
    vm: &mut Runtime, e: &Shared, core: usize, allocator: &ArrayCapsule, element: &str,
) -> Option<(TypeHandle, impl Fn(&mut Runtime, &Value, &[i32]) -> R<()> + Send + Sync + use<>)> {
    if e.unity_version != "6000.7.0f1" { return None; }
    let wrapper = e.managed_type(vm, WRAPPER).ok()?;
    if !managed_buffer::declared_vertex_span_module(vm, e, core, &wrapper) {
        return None;
    }
    let int = match element {
        "System.Int32" => vm.builtin(element),
        "UnityEngine.Rendering.GlobalKeyword" => vm.find_type(core, element).ok()?,
        _ => return None,
    };
    if vm.unmanaged_size(&int).ok()?? != 4 { return None; }
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![int.clone()].into();
    if !reset_size(vm, &e.unity_version, wrapper.assembly, &int, &list) {
        return None;
    }
    modern_skin_list::install(vm, e, &[element]);
    let allocator = allocator.clone();
    Some((wrapper.clone(), move |vm: &mut Runtime, arg: &Value, ids: &[i32]| {
        update_wrapped(vm, arg, &wrapper, &allocator, true, 1, ids)
    }))
}

/// A Vector4 list has the same 16-byte row and wrapper ABI as the
/// descriptor list. Share the resize, ownership and retirement protocol.
#[derive(Clone)]
pub(in crate::native::bind) struct VectorList {
    wrapper: TypeHandle,
    allocator: ArrayCapsule,
    late: bool,
}
impl VectorList {
    pub(in crate::native::bind) fn publish(
        &self,
        vm: &mut Runtime,
        arg: &Value,
        values: &[[f32; 4]],
    ) -> R<()> {
        let words = values
            .iter()
            .flatten()
            .map(|f| f.to_bits() as i32)
            .collect::<Vec<_>>();
        update_wrapped(vm, arg, &self.wrapper, &self.allocator, self.late, 4, &words)
    }
    pub(in crate::native::bind) fn read(&self, vm: &mut Runtime, arg: &Value) -> R<Vec<[f32; 4]>> {
        let outer = typed_referenced_value(vm, arg, &self.wrapper)?;
        let array = get_field(vm, &outer, "arrayWrapper")?;
        let size = if self.late {
            get_field(vm, &array, "size")?
        } else {
            get_field(vm, &outer, "listSize")?
        }
        .as_i32()?;
        let capacity =
            get_field(vm, &array, if self.late { "capacity" } else { "size" })?.as_i32()?;
        let owner = get_field(
            vm,
            &array,
            if self.late {
                "dataOwner"
            } else {
                "updateFlags"
            },
        )?
        .as_i32()?;
        if owner != 0 || size < 0 || capacity < size || capacity as usize > crate::MAX_OBJECTS {
            return Err(host("invalid input Vector4 list"));
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        let address = get_field(vm, &array, "data")?.as_native_int()? as usize;
        let bytes = vm.read_native(address, size as usize * ROW)?;
        Ok(bytes
            .chunks_exact(ROW)
            .map(|row| {
                std::array::from_fn(|i| {
                    f32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap())
                })
            })
            .collect())
    }
}

pub(super) fn vector_list(
    vm: &mut Runtime,
    e: &Shared,
    allocator: Option<&ArrayCapsule>,
) -> Option<VectorList> {
    let allocator = allocator?.clone();
    let core = vm
        .assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
        })?
        .0;
    let wrapper = e.managed_type(vm, WRAPPER).ok()?;
    if !managed_buffer::declared_vertex_span_module(vm, e, core, &wrapper) {
        return None;
    }
    let vector = vm.find_type(core, "UnityEngine.Vector4").ok()?;
    if vm.unmanaged_size(&vector).ok()?? != ROW {
        return None;
    }
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![vector.clone()].into();
    if !reset_size(vm, &e.unity_version, wrapper.assembly, &vector, &list)
        || !reset_contents(
            vm,
            &e.unity_version,
            wrapper.assembly,
            &vector,
            &list,
            crate::MAX_OBJECTS,
        )
    {
        return None;
    }
    modern_skin_list::install(vm, e, &["UnityEngine.Vector4"]);
    let late = matches!(
        e.unity_version.as_str(),
        "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1"
    );
    Some(VectorList {
        wrapper,
        allocator,
        late,
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, allocator: Option<&ArrayCapsule>) {
    let Some((asm, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let (Ok(owner), Ok(descriptor), Ok(m)) = (
        vm.find_type(asm, MESH),
        vm.find_type(asm, DESC),
        vm.find_method(asm, MESH, SLOT, 2),
    ) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(m.token)).cloned() else {
        return;
    };
    let [TypeSig::I, out] = def.signature.params.as_slice() else {
        return;
    };
    if !mono6::matches_call(&def, &[TypeSig::I, out.clone()], &TypeSig::I4)
        || vm.has_any_binding(MESH, SLOT, 2, true)
    {
        return;
    }
    let mut list = vm.builtin("System.Collections.Generic.List`1");
    list.generic_args = vec![descriptor.clone()].into();
    let early = e.unity_version == "2023.1.22f1";
    let late = matches!(
        e.unity_version.as_str(),
        "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1"
    );
    let (key, wrapped) = if early {
        if vm.signature_type(asm, out, &[], &[]).ok().as_ref() != Some(&list) {
            return;
        }
        let Ok(name) = vm.type_name(&list) else {
            return;
        };
        (name, None)
    } else {
        let (TypeSig::ByRef(inner), Some(allocator)) = (out, allocator) else {
            return;
        };
        let Ok(wrapper) = vm.signature_type(asm, inner, &[], &[]) else {
            return;
        };
        if vm.type_name(&wrapper).ok().as_deref() != Some(WRAPPER)
            || !managed_buffer::declared_vertex_span_module(vm, e, asm, &wrapper)
            || !reset_size(vm, &e.unity_version, wrapper.assembly, &descriptor, &list)
            || !reset_contents(
                vm,
                &e.unity_version,
                wrapper.assembly,
                &descriptor,
                &list,
                14,
            )
        {
            return;
        }
        modern_skin_list::install(vm, e, &[DESC]);
        (format!("{WRAPPER}&"), Some((wrapper, allocator.clone())))
    };
    let e = e.clone();
    vm.bind(
        MethodKey::new(MESH, SLOT, &["System.IntPtr", &key], true),
        move |vm, args| {
            let [raw, out] = args else {
                return Err(host("invalid descriptor List arguments"));
            };
            let obj = mono6::asset_receiver(&e, vm, &owner, CLASS_MESH, raw)?;
            let id = e.world()?.id(&obj)?;
            let layout = reported(&e, id)?;
            if layout.channels.len() > 14 {
                return Err(host("too many vertex descriptors"));
            }
            let words = layout
                .channels
                .iter()
                .flat_map(|d| [d.attribute, d.format, d.dimension, d.stream])
                .collect::<Vec<_>>();
            if let Some((wrapper, allocator)) = &wrapped {
                update_wrapped(vm, out, wrapper, allocator, late, 4, &words)?;
            } else {
                if vm.runtime_type(out)? != list {
                    return Err(host("invalid typed vertex descriptor List"));
                }
                let values = words
                    .chunks_exact(4)
                    .map(|r| {
                        let raw = r.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>();
                        Ok(vm.native_value_from_image(&descriptor, &raw)?)
                    })
                    .collect::<R<Vec<_>>>()?;
                let list = out.as_object()?;
                vm.list_prepare_for_output(list, values.len())?;
                let (array, _) = vm.list_backing(list)?;
                let ObjectData::Array { elements, .. } = vm.heap.get_mut(array)? else {
                    return Err(host("invalid descriptor Array backing"));
                };
                elements.write_range(0, &values)?;
            }
            Ok(Some(Value::I32(layout.channels.len() as i32)))
        },
    );
}

#[cfg(test)]
#[path = "modern_descriptor_list_tests.rs"]
mod tests;
