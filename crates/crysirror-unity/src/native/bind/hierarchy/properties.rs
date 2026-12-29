// SPDX-License-Identifier: MPL-2.0
//! Linux 6000.7: 0x1aac227 allocates IDs starting at one. 0x1aac550
//! checks both descriptor words on a name hit. Properties belong to the
//! hierarchy, cells belong to a particular live generation of a node.
use super::bulk::argument;
use super::*;
const ID: &str = "Unity.Hierarchy.HierarchyPropertyId";
const DESC: &str = "Unity.Hierarchy.HierarchyPropertyDescriptor";
const SPAN: &str = "UnityEngine.Bindings.ManagedSpanWrapper&";

#[derive(Default)]
pub(super) struct Properties {
    names: HashMap<String, i32>,
    descriptors: Vec<(i32, i32)>,
}

pub(super) struct Cell {
    id: i32,
    pub(super) ptr: usize,
    size: usize,
}

impl Properties {
    fn register(&mut self, name: String, size: i32, kind: i32) -> R<i32> {
        if name.is_empty() || !(0..=2).contains(&kind) || size < 0 || (size == 0 && kind != 2) {
            return Err(argument("invalid hierarchy property descriptor or name"));
        }
        if let Some(&id) = self.names.get(&name) {
            if self.descriptors[id as usize - 1] != (size, kind) {
                return Err(argument("hierarchy property descriptor mismatch"));
            }
            return Ok(id);
        }
        let id =
            i32::try_from(self.descriptors.len() + 1).map_err(|_| host("property ID limit"))?;
        self.descriptors.push((size, kind));
        self.names.insert(name, id);
        Ok(id)
    }
}

impl Tree {
    pub(super) fn release_properties(&mut self, vm: &mut Runtime) -> R<()> {
        for (_, node) in &mut self.nodes {
            if let Some(n) = node {
                self.retired.extend(n.raw_name.take());
                self.retired
                    .extend(n.child_storage.take().map(|(_, addr)| addr));
                self.retired.extend(n.values.drain(..).map(|cell| cell.ptr));
            }
        }
        for addr in self.retired.drain(..) {
            vm.release_domain_storage(addr)?;
        }
        Ok(())
    }

    pub(super) fn deferred_property(
        &mut self,
        vm: &mut Runtime,
        k: Key,
        id: i32,
        bytes: Option<Vec<u8>>,
        string: bool,
    ) -> R<()> {
        let &(width, storage) = self
            .properties
            .descriptors
            .get((id as usize).wrapping_sub(1))
            .ok_or_else(|| argument("property"))?;
        self.require(k)?;
        if let Some(data) = bytes {
            if string && storage != 2 {
                return Err(argument("string property storage"));
            }
            if storage == 2 || data.len() == width as usize {
                self.set_value(vm, k, id, &data)?;
            }
        } else if let Some(i) = self.edit(k).values.iter().position(|v| v.id == id) {
            vm.release_domain_storage(self.edit(k).values.swap_remove(i).ptr)?;
            self.changed();
            self.edit(k).self_version = self.version;
        }
        Ok(())
    }

    fn set_value(&mut self, vm: &mut Runtime, key: Key, id: i32, data: &[u8]) -> R<()> {
        let size = data.len();
        let values = &mut self.edit(key).values;
        let at = values.iter().position(|v| v.id == id);
        if let Some(i) = at
            && values[i].size == size
        {
            vm.write_native(values[i].ptr, data)?;
        } else {
            let ptr = vm.allocate_domain_storage(size, 16)?;
            if let Err(err) = vm.write_native(ptr, data) {
                vm.release_domain_storage(ptr)?;
                return Err(err);
            }
            let cell = Cell { id, ptr, size };
            if let Some(i) = at {
                let old = std::mem::replace(&mut values[i], cell);
                vm.release_domain_storage(old.ptr)?;
            } else {
                values.push(cell);
            }
        }
        self.changed();
        self.edit(key).self_version = self.version;
        Ok(())
    }
}

pub(super) fn image(vm: &mut Runtime, ty: &TypeHandle, arg: &Value, n: usize) -> R<Vec<u8>> {
    if let Value::NativeInt(p) = arg {
        return vm.read_native(*p as usize, n);
    }
    let v = deref(vm, arg)?;
    let b = vm.native_value_image(ty, &v)?;
    if b.len() != n {
        return Err(host("hierarchy property layout"));
    }
    Ok(b)
}

pub(super) fn install(
    vm: &mut Runtime,
    owner: &TypeHandle,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    allocator: &Allocator,
) {
    use TypeSig::{ByRef, I, I4, Ptr, ValueType, Void};
    let asm = owner.assembly;
    let (Ok(id_ty), Ok(desc_ty)) = (vm.find_type(asm, ID), vm.find_type(asm, DESC)) else {
        return;
    };
    if vm.unmanaged_size(&id_ty).ok() != Some(Some(4))
        || vm.unmanaged_size(&desc_ty).ok() != Some(Some(8))
    {
        return;
    }
    let by = |ty: &TypeHandle| ByRef(Box::new(ValueType(ty.token)));
    let id = by(&id_ty);
    let n = by(node);
    let raw = Ptr(Box::new(Void));
    let Ok(create) = vm.find_method(asm, OWNER, "GetOrCreateProperty_Injected", 4) else {
        return;
    };
    let Some(w) = vm
        .assembly(asm)
        .ok()
        .and_then(|a| a.method(create.token).ok())
        .and_then(|d| d.signature.params.get(1))
        .cloned()
    else {
        return;
    };
    let Some((_, wrapper)) = managed_utf16::parameter(vm, asm, &w) else {
        return;
    };
    for (name, sig, ret) in [
        (
            "GetOrCreateProperty_Injected",
            vec![I, w.clone(), by(&desc_ty), id.clone()],
            Void,
        ),
        (
            "SetPropertyRaw_Injected",
            vec![I, id.clone(), n.clone(), raw.clone(), I4],
            Void,
        ),
        (
            "GetPropertyRaw_Injected",
            vec![I, id.clone(), n.clone(), ByRef(Box::new(I4))],
            raw,
        ),
        (
            "SetPropertyString_Injected",
            vec![I, id.clone(), n.clone(), w.clone()],
            Void,
        ),
        (
            "GetPropertyString_Injected",
            vec![I, id.clone(), n.clone(), w.clone()],
            Void,
        ),
        (
            "ClearProperty_Injected",
            vec![I, id.clone(), n.clone()],
            Void,
        ),
    ] {
        let Ok(method) = vm.find_method(asm, OWNER, name, sig.len()) else {
            continue;
        };
        if !vm
            .assembly(asm)
            .and_then(|a| a.method(method.token))
            .is_ok_and(|d| d.owner == owner.token && mono6::matches_call(d, &sig, &ret))
            || vm.has_any_binding(OWNER, name, sig.len(), true)
        {
            continue;
        }
        let params = sig
            .iter()
            .map(|s| match s {
                I => "System.IntPtr",
                I4 => "System.Int32",
                Ptr(_) => "System.Void*",
                ByRef(t) if **t == I4 => "System.Int32&",
                s if s == &id => "Unity.Hierarchy.HierarchyPropertyId&",
                s if s == &n => "Unity.Hierarchy.HierarchyNode&",
                s if s == &w => SPAN,
                _ => "Unity.Hierarchy.HierarchyPropertyDescriptor&",
            })
            .collect::<Vec<_>>();
        let (node, prop, desc, wrapper, alloc, trees) = (
            node.clone(),
            id_ty.clone(),
            desc_ty.clone(),
            wrapper.clone(),
            allocator.clone(),
            trees.clone(),
        );
        vm.bind(MethodKey::new(OWNER, name, &params, true), move |vm, a| {
            let ptr = a[0].as_native_int()? as usize;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let tree = store
                .get_mut(&ptr)
                .ok_or_else(|| host("hierarchy disposed"))?;
            if name == "GetOrCreateProperty_Injected" {
                let label = managed_utf16::read(vm, &a[1], &wrapper, i32::MAX as usize)?
                    .unwrap_or_default();
                let b = image(vm, &desc, &a[2], 8)?;
                let id = tree.properties.register(
                    label,
                    i32::from_le_bytes(b[..4].try_into().unwrap()),
                    i32::from_le_bytes(b[4..].try_into().unwrap()),
                )?;
                let value = vm.native_value_from_image(&prop, &id.to_le_bytes())?;
                put(vm, &a[3], value)?;
                return Ok(None);
            }
            let id = i32::from_le_bytes(image(vm, &prop, &a[1], 4)?.try_into().unwrap());
            let &(width, storage) = tree
                .properties
                .descriptors
                .get((id as usize).wrapping_sub(1))
                .ok_or_else(|| argument("property"))?;
            let key = Key::read(vm, &node, &a[2])?;
            let values = &tree.require(key)?.values;
            let cell = values.iter().find(|v| v.id == id);
            let version = tree.version;
            match name {
                "SetPropertyRaw_Injected" => {
                    let data = a[3].as_native_int()? as usize;
                    let len = a[4].as_i32()?;
                    if data == 0 || len <= 0 {
                        return Err(argument("value or size"));
                    }
                    // Fixed-width implementations reject an incorrect size
                    // without changing either the cell or the tree version.
                    if storage != 2 && width != len {
                        return Ok(None);
                    }
                    let bytes = vm.read_native(data, len as usize)?;
                    tree.set_value(vm, key, id, &bytes)?;
                }
                "GetPropertyRaw_Injected" => {
                    let Some(cell) = cell else {
                        return Ok(Some(Value::NativeInt(0)));
                    };
                    put(vm, &a[3], Value::I32(cell.size as i32))?;
                    return Ok(Some(Value::NativeInt(cell.ptr as isize)));
                }
                "SetPropertyString_Injected" => {
                    if storage != 2 {
                        return Err(argument("string property storage"));
                    }
                    let mut bytes = managed_utf16::read(vm, &a[3], &wrapper, i32::MAX as usize)?
                        .unwrap_or_default()
                        .into_bytes();
                    bytes.push(0);
                    tree.set_value(vm, key, id, &bytes)?;
                }
                "GetPropertyString_Injected" => {
                    if storage != 2 {
                        return Err(argument("string property storage"));
                    }
                    let bytes = if let Some(c) = cell {
                        vm.read_native(c.ptr, c.size)?
                    } else {
                        vec![]
                    };
                    let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
                    alloc.write_string(vm, &a[3], &String::from_utf8_lossy(text))?;
                }
                "ClearProperty_Injected" => {
                    if let Some(i) = values.iter().position(|c| c.id == id) {
                        vm.release_domain_storage(tree.edit(key).values.swap_remove(i).ptr)?;
                        tree.changed();
                        tree.edit(key).self_version = tree.version;
                    }
                }
                _ => unreachable!(),
            }
            if version != tree.version {
                vm.write_native(ptr + 8, &tree.version.to_le_bytes())?;
            }
            Ok(None)
        });
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    ty: &TypeHandle,
    obj: crysirror_dotnet::clr::ObjectRef,
    first: &Value,
    second: &Value,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    const STRING: &str = "Unity.Hierarchy.HierarchyPropertyString";
    let asm = ty.assembly;
    let create = vm.find_method(asm, OWNER, "GetOrCreatePropertyString", 1)?;
    let label = Value::Object(vm.string("説明")?);
    let a = vm
        .invoke(create.clone(), &[Value::Object(obj), label.clone()])?
        .unwrap();
    let b = vm.invoke(create, &[Value::Object(obj), label])?.unwrap();
    assert_eq!(a, b);
    let text = vm.find_type(asm, STRING)?;
    let boxed = vm.box_value(a, &text)?.as_object()?;
    let _held = vm.root(boxed)?;
    let property = Value::ByRef(ManagedByRef::Boxed(boxed));
    let read = |vm: &mut Runtime, node: &Value| -> anyhow::Result<String> {
        let get = vm.find_method(asm, STRING, "GetValue", 1)?;
        let value = vm.invoke(get, &[property.clone(), node.clone()])?.unwrap();
        Ok(String::from_utf16(&vm.string_value(&value)?)?)
    };
    let set = vm.find_method(asm, STRING, "SetValue", 2)?;
    for (node, v) in [(first, "初期値"), (second, "別"), (first, "長い文字列 🎼")] {
        let input = Value::Object(vm.string(v)?);
        vm.invoke(set.clone(), &[property.clone(), node.clone(), input])?;
        assert_eq!(read(vm, node)?, v);
    }
    let clear = vm.find_method(asm, STRING, "ClearValue", 1)?;
    vm.invoke(clear, &[property.clone(), first.clone()])?;
    assert_eq!(read(vm, first)?, "");
    assert_eq!(read(vm, second)?, "別");

    let create = vm.find_method(asm, OWNER, "GetOrCreateProperty", 2)?;
    let d = vm.find_type(asm, DESC)?;
    for mode in [0i32, 1] {
        let mut bytes = 4i32.to_le_bytes().to_vec();
        bytes.extend(mode.to_le_bytes());
        let desc = vm.native_value_from_image(&d, &bytes)?;
        let desc = Value::ByRef(ManagedByRef::Boxed(vm.box_value(desc, &d)?.as_object()?));
        let name = Value::Object(vm.string(&format!("number{mode}"))?);
        let id = vm
            .invoke(create.clone(), &[Value::Object(obj), name, desc.clone()])?
            .unwrap();
        let prop = vm.find_type(asm, ID)?;
        let h = vm.box_value(id, &prop)?.as_object()?;
        let _held = vm.root(h)?;
        let key = Value::ByRef(ManagedByRef::Boxed(h));
        let addr = vm.allocate_domain_storage(8, 8)?;
        let expected = (-732i32).to_le_bytes();
        vm.write_native(addr, &expected)?;
        let set = vm.find_method(asm, OWNER, "SetPropertyRaw", 4)?;
        vm.invoke(
            set,
            &[
                Value::Object(obj),
                key.clone(),
                first.clone(),
                Value::NativeInt(addr as isize),
                Value::I32(4),
            ],
        )?;
        vm.write_native(addr, &[0; 4])?;
        let get = vm.find_method(asm, OWNER, "GetPropertyRaw", 3)?;
        let int = vm.builtin("System.Int32");
        let out = vm.box_value(Value::I32(0), &int)?.as_object()?;
        let r = ManagedByRef::Boxed(out);
        let input = [
            Value::Object(obj),
            key.clone(),
            first.clone(),
            Value::ByRef(r.clone()),
        ];
        let ptr = vm.invoke(get.clone(), &input)?.unwrap().as_native_int()? as usize;
        assert_eq!(vm.read_byref(&r)?, Value::I32(4));
        assert_eq!(vm.read_native(ptr, 4)?, expected);
        let clear = vm.find_method(asm, OWNER, "ClearProperty", 2)?;
        vm.invoke(clear, &input[..3])?;
        let p = vm.invoke(get, &input)?.unwrap().as_native_int()? as usize;
        if p != 0 {
            assert_eq!(vm.read_native(p, 4)?, [0; 4]);
        }
        vm.release_domain_storage(addr)?;
        let conflict = Value::Object(vm.string("説明")?);
        assert!(
            vm.invoke(create.clone(), &[Value::Object(obj), conflict, desc])
                .is_err()
        );
    }
    Ok(())
}
