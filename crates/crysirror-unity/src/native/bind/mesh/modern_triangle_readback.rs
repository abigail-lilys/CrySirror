// SPDX-License-Identifier: MPL-2.0
//! Whole-mesh triangle readback on the original recent Linux Mono routes.
//! Array outputs retain their actual managed marshaller and owner lifetime.
use super::{CLASS_MESH, mesh};
use crate::native::{
    R, Shared,
    bind::{extras::get_field, managed_utf16::typed_referenced_value, props::mono6},
    host, lock,
    math::bool_arg,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

const CORE: &str = "UnityEngine.CoreModule";
const MESH: &str = "UnityEngine.Mesh";
const GET: &str = "GetTrianglesImpl_Injected";
const WRAPPER: &str = "UnityEngine.Bindings.BlittableArrayWrapper";
const ALLOC: &str = "UnityEngine.Bindings.BindingsAllocator";
const FREE: &str = "FreeNativeOwnedMemory";

#[derive(Clone, Default)]
pub(super) struct NativeArrayOwners(Arc<Mutex<HashSet<usize>>>);

impl NativeArrayOwners {
    /// NativeOwnedMemory has one leading field, the payload pointer. The
    /// original managed GetNativeOwnedDataPointer reads it, not native code.
    fn create(&self, vm: &mut Runtime, words: &[i32], stride: usize) -> R<usize> {
        if words.is_empty()
            || stride == 0
            || stride > 16
            || words.len() % stride != 0
            || words.len() / stride > crate::MAX_OBJECTS
        {
            return Err(host("invalid returned mesh array length or stride"));
        }
        let bytes = words
            .len()
            .checked_mul(4)
            .and_then(|n| n.checked_add(8))
            .ok_or_else(|| host("returned mesh array byte budget"))?;
        let mut live = lock(&self.0, "native-owned Mesh arrays")?;
        live.try_reserve(1)
            .map_err(|_| host("Mesh output ownership table exhausted"))?;
        let base = vm.allocate_domain_storage(bytes, 8)?;
        let write = (|| {
            let payload = base
                .checked_add(8)
                .ok_or_else(|| host("Mesh array address overflow"))?;
            vm.write_native(base, &(payload as u64).to_le_bytes())?;
            let mut bytes = [0u8; 4096];
            for (block, chunk) in words.chunks(1024).enumerate() {
                for (value, dest) in chunk.iter().zip(bytes.chunks_exact_mut(4)) {
                    dest.copy_from_slice(&value.to_le_bytes());
                }
                let at = payload
                    .checked_add(block * 4096)
                    .ok_or_else(|| host("mesh output offset overflow"))?;
                vm.write_native(at, &bytes[..chunk.len() * 4])?;
            }
            Ok(())
        })();
        if let Err(e) = write {
            vm.release_domain_storage(base)?;
            return Err(e);
        }
        live.insert(base);
        Ok(base)
    }

    fn release(&self, vm: &mut Runtime, base: usize) -> R<()> {
        let mut live = lock(&self.0, "native-owned Mesh arrays")?;
        if !live.contains(&base) {
            return Err(host("not a live Unity native-owned array output"));
        }
        vm.release_domain_storage(base)?;
        live.remove(&base);
        Ok(())
    }
}

#[derive(Clone)]
enum Return {
    Direct,
    Wrapper(TypeHandle, bool),
}

pub(super) fn edit_struct(vm: &Runtime, record: &mut Value, fields: &[(&str, Value)]) -> R<()> {
    let Value::Struct(structure) = record else {
        return Err(host("native-owned Array output is not a struct"));
    };
    if structure.fields.len() != fields.len() {
        return Err(host("unexpected native-owned Array output layout"));
    }
    for (f, v) in &mut structure.fields {
        let name = &vm.assembly(f.assembly)?.field(f.token)?.name;
        let (_, new) = fields
            .iter()
            .find(|(expected, _)| expected == name)
            .ok_or_else(|| host("unknown native-owned Array output field"))?;
        *v = new.clone();
    }
    Ok(())
}

fn write_out(
    vm: &mut Runtime,
    owners: &NativeArrayOwners,
    out: &Value,
    wrapper_ty: &TypeHandle,
    nested: bool,
    stride: usize,
    items: &[i32],
) -> R<()> {
    let Value::ByRef(dest) = out else {
        return Err(host("expected typed mesh array output reference"));
    };
    let mut outer = typed_referenced_value(vm, out, wrapper_ty)?;
    let mut inner = if nested {
        get_field(vm, &outer, "arrayWrapper")?
    } else {
        outer.clone()
    };
    if get_field(vm, &inner, "data")?.as_native_int()? != 0
        || get_field(vm, &inner, "size")?.as_i32()? != 0
    {
        return Err(host("Mesh array output must be a fresh marshalling slot"));
    }
    if stride == 0 || stride > 16 || items.len() % stride != 0 {
        return Err(host("invalid Mesh output record width"));
    }
    let units =
        i32::try_from(items.len() / stride).map_err(|_| host("Mesh output count overflow"))?;
    let address = if items.is_empty() {
        0
    } else {
        owners.create(vm, items, stride)?
    };
    let result = (|| -> R<()> {
        let a = Value::NativeInt(address as isize);
        let n = Value::I32(units);
        if nested {
            // MarshalledArray.DataOwner: NativeOwnedMemory = 4, Empty = 5.
            edit_struct(
                vm,
                &mut inner,
                &[
                    ("data", a),
                    ("size", n.clone()),
                    ("capacity", n),
                    ("dataOwner", Value::I32(if address == 0 { 5 } else { 4 })),
                ],
            )?;
            edit_struct(vm, &mut outer, &[("arrayWrapper", inner)])?;
        } else {
            // BlittableArrayWrapper.UpdateFlags = DataIsNativeOwnedMemory/Empty.
            edit_struct(
                vm,
                &mut outer,
                &[
                    ("data", a),
                    ("size", n),
                    ("updateFlags", Value::I32(if address == 0 { 4 } else { 3 })),
                ],
            )?;
        }
        vm.write_byref(dest, outer)
    })();
    if result.is_err() && address != 0 {
        owners.release(vm, address)?;
    }
    result
}

#[derive(Clone)]
pub(in crate::native::bind) struct ArrayCapsule {
    owners: NativeArrayOwners,
    pub(in crate::native::bind) ty: TypeHandle,
    nested: bool,
}

impl ArrayCapsule {
    /// Publish an owned contiguous payload under an original typed wrapper.
    /// Roll back the domain allocation if its checked write-back fails.
    pub(super) fn with_owned_words(
        &self,
        vm: &mut Runtime,
        words: &[i32],
        stride: usize,
        publish: impl FnOnce(&mut Runtime, usize) -> R<()>,
    ) -> R<()> {
        let address = self.owners.create(vm, words, stride)?;
        let result = publish(vm, address);
        if result.is_err() {
            self.owners.release(vm, address)?;
        }
        result
    }

    pub(in crate::native::bind) fn write_words(
        &self,
        vm: &mut Runtime,
        out: &Value,
        stride: usize,
        items: &[i32],
    ) -> R<()> {
        write_out(vm, &self.owners, out, &self.ty, self.nested, stride, items)
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> Option<ArrayCapsule> {
    install_with_owners(vm, e, NativeArrayOwners::default())
}

fn install_with_owners(
    vm: &mut Runtime,
    e: &Shared,
    owners: NativeArrayOwners,
) -> Option<ArrayCapsule> {
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == CORE && mono6::verified_linux_core(e, a.module_version_id))
    else {
        return None;
    };
    let (has_lod, shape) = match e.unity_version.as_str() {
        "2023.1.22f1" => (false, None),
        "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1" => (false, Some(false)),
        "6000.2.15f1" | "6000.3.30f1" | "6000.4.12f1" => (true, Some(false)),
        "6000.5.11f1" | "6000.6.12f1" | "6000.7.0f1" => (true, Some(true)),
        _ => return None,
    };
    let Ok(owner) = vm.find_type(asm, MESH) else {
        return None;
    };
    let mut params = vec![TypeSig::I, TypeSig::I4, TypeSig::Bool];
    let mut names = vec!["System.IntPtr", "System.Int32", "System.Boolean"];
    if has_lod {
        params.push(TypeSig::I4);
        names.push("System.Int32");
    }
    let arity = params.len() + usize::from(shape.is_some());
    let Ok(method) = vm.find_method(asm, MESH, GET, arity) else {
        return None;
    };
    let Ok(def) = vm
        .assembly(asm)
        .and_then(|m| m.method(method.token))
        .cloned()
    else {
        return None;
    };
    let (route, ret, allocator) = if let Some(nested) = shape {
        let Some(out @ TypeSig::ByRef(inner)) = def.signature.params.last() else {
            return None;
        };
        let Ok(ty) = vm.signature_type(asm, inner, &[], &[]) else {
            return None;
        };
        if vm.type_name(&ty).ok().as_deref() != Some(WRAPPER) {
            return None;
        }
        let Ok(free) = vm.find_method(ty.assembly, ALLOC, FREE, 1) else {
            return None;
        };
        let Ok(free_def) = vm.assembly(ty.assembly).and_then(|a| a.method(free.token)) else {
            return None;
        };
        if !mono6::matches_call(
            free_def,
            &[TypeSig::Ptr(Box::new(TypeSig::Void))],
            &TypeSig::Void,
        ) {
            return None;
        }
        params.push(out.clone());
        names.push("UnityEngine.Bindings.BlittableArrayWrapper&");
        (Return::Wrapper(ty, nested), TypeSig::Void, Some(free))
    } else {
        (
            Return::Direct,
            TypeSig::SzArray(Box::new(TypeSig::I4)),
            None,
        )
    };
    if !mono6::matches_call(&def, &params, &ret) {
        return None;
    }

    if allocator.is_some() {
        let owners = owners.clone();
        vm.bind(
            MethodKey::new(ALLOC, FREE, &["System.Void*"], true),
            move |vm, args| {
                let [Value::NativeInt(base)] = args else {
                    return Err(host("unexpected native array owner pointer"));
                };
                if *base != 0 {
                    owners.release(vm, *base as usize)?;
                }
                Ok(None)
            },
        );
    }
    let capsule = if let Return::Wrapper(ty, nested) = &route {
        Some(ArrayCapsule {
            owners: owners.clone(),
            ty: ty.clone(),
            nested: *nested,
        })
    } else {
        None
    };
    let engine = e.clone();
    vm.bind(MethodKey::new(MESH, GET, &names, true), move |vm, args| {
        let [raw, Value::I32(submesh), apply, rest @ ..] = args else {
            return Err(host("unexpected Mesh triangle array arguments"));
        };
        let apply = bool_arg(apply)?;
        let (out, level) = match (has_lod, &route, rest) {
            (false, Return::Direct, []) => (None, 0),
            (false, Return::Wrapper(_, _), [out]) => (Some(out), 0),
            (true, Return::Wrapper(_, _), [Value::I32(level), out]) => (Some(out), *level),
            _ => return Err(host("unsupported Mesh triangle output or LOD")),
        };
        let object = mono6::asset_receiver(&engine, vm, &owner, CLASS_MESH, raw)?;
        let id = engine.world()?.id(&object)?;
        let data = mesh(&engine, id)?;
        let words = super::modern_index_queries::rows(&data, *submesh, apply, true, level)?;
        if let (Some(out), Return::Wrapper(ty, nested)) = (out, &route) {
            write_out(vm, &owners, out, ty, *nested, 1, &words)?;
            return Ok(None);
        }
        let int = vm.builtin("System.Int32");
        Ok(Some(Value::Object(vm.new_array(
            int,
            words.into_iter().map(Value::I32).collect(),
        )?)))
    });
    capsule
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::MethodHandle;
    use glam::Vec3;
    use std::{env, fs, path::PathBuf};

    #[test]
    fn native_owned_mesh_array_releases_only_its_own_live_allocation() -> anyhow::Result<()> {
        let mut vm = Runtime::with_game_config(Default::default());
        let owners = NativeArrayOwners::default();
        let other = NativeArrayOwners::default();
        let mut sample = vec![0; 1030];
        sample[1023] = 1_000_003;
        sample[1024] = 1_000_019;
        let data = owners.create(&mut vm, &sample, 1)?;
        assert_eq!(vm.read_native(data, 8)?, ((data + 8) as u64).to_le_bytes());
        assert_eq!(
            vm.read_native(data + 8 + 4 * 1023, 8)?,
            [1_000_003i32.to_le_bytes(), 1_000_019i32.to_le_bytes()].concat()
        );
        assert!(other.release(&mut vm, data).is_err());
        assert!(owners.release(&mut vm, data + 8).is_err());
        owners.release(&mut vm, data)?;
        assert!(owners.release(&mut vm, data).is_err());
        assert!(vm.check_owned_guest_range(data, 8).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the exact original 2023.1/2 or Unity 6.0–6.7 Linux Mono framework"]
    fn original_mesh_triangles_readback_retires_owned_output() -> anyhow::Result<()> {
        let path = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        let asm = vm.load_assembly(&fs::read(path.join("UnityEngine.CoreModule.dll"))?)?;
        let script_module = path.join("UnityEngine.ScriptingModule.dll");
        if script_module.is_file() {
            vm.load_assembly(&fs::read(script_module)?)?;
        }
        if let Some(support) = env::var_os("UNITY_SUPPORT_DIR") {
            let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
            if scripting.is_file() {
                vm.load_assembly(&fs::read(scripting)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let owners = NativeArrayOwners::default();
        let _capsule = install_with_owners(&mut vm, &e, owners.clone());
        let mesh_class = vm.find_type(asm, MESH)?;
        let vec = vm.find_type(asm, "UnityEngine.Vector3")?;
        let object = Value::Object(vm.new_object(&mesh_class)?);
        let _object = vm.root(object.as_object()?)?;
        vm.invoke(vm.find_method(asm, MESH, ".ctor", 0)?, &[object.clone()])?;
        let id = e.world()?.id(&object)?;
        let set_verts = vm
            .assembly(asm)?
            .methods
            .iter()
            .find(|m| {
                m.owner == mesh_class.token
                    && m.name == "SetVertices"
                    && m.body.is_some()
                    && m.signature.params.as_slice()
                        == [TypeSig::SzArray(Box::new(TypeSig::ValueType(vec.token)))]
            })
            .context("original SetVertices(Vector3[])")?;
        let set_verts = MethodHandle::new(asm, set_verts.token);
        let elements = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z]
            .iter()
            .map(|p| e.layouts.new_vec3(&mut vm, *p))
            .collect::<R<Vec<_>>>()?;
        let vertices = Value::Object(vm.new_array(vec, elements)?);
        let _vertices = vm.root(vertices.as_object()?)?;
        vm.invoke(set_verts, &[object.clone(), vertices])?;
        let set = vm.find_method(asm, MESH, "set_triangles", 1)?;
        let get = vm.find_method(asm, MESH, "get_triangles", 0)?;
        let int = vm.builtin("System.Int32");
        let read = |vm: &mut Runtime| -> anyhow::Result<Value> {
            let array = vm
                .invoke(get.clone(), &[object.clone()])?
                .context("original triangles")?;
            assert!(
                owners.0.lock().unwrap().is_empty(),
                "marshal leaked native-owned output"
            );
            Ok(array)
        };
        let empty = read(&mut vm)?;
        assert!(vm.array_values(&empty)?.is_empty());

        let state_a = [0, 2, 1, 1, 2, 3];
        let state_b = [3, 1, 2];
        let array = |vm: &mut Runtime, src: &[i32]| -> R<Value> {
            Ok(Value::Object(vm.new_array(
                int.clone(),
                src.iter().copied().map(Value::I32).collect(),
            )?))
        };
        let first = array(&mut vm, &state_a)?;
        let _first = vm.root(first.as_object()?)?;
        vm.invoke(set.clone(), &[object.clone(), first])?;
        let one = read(&mut vm)?;
        let _one = vm.root(one.as_object()?)?;
        let second = array(&mut vm, &state_b)?;
        let _second = vm.root(second.as_object()?)?;
        vm.invoke(set, &[object.clone(), second])?;
        let two = read(&mut vm)?;
        let _two = vm.root(two.as_object()?)?;
        assert_ne!(one, two);
        let values = |vm: &Runtime, array: &Value| -> anyhow::Result<Vec<i32>> {
            Ok(vm
                .array_values(array)?
                .iter()
                .map(Value::as_i32)
                .collect::<R<Vec<_>>>()?)
        };
        assert_eq!(values(&vm, &one)?, state_a);
        assert_eq!(values(&vm, &two)?, state_b);
        for _ in 0..12 {
            let snapshot = read(&mut vm)?;
            assert_eq!(values(&vm, &snapshot)?, state_b);
        }
        let upload = vm.find_method(asm, MESH, "UploadMeshData", 1)?;
        vm.invoke(upload, &[object.clone(), Value::I32(1)])?;
        let after = read(&mut vm)?;
        assert!(values(&vm, &after)?.is_empty());
        assert_eq!(mesh(&e, id)?.submeshes[0].indices, [3, 1, 2]);
        eprintln!(
            "{version}: original Mesh.triangles round-tripped independent arrays and retired all allocated outputs; uploaded mesh retained triangles without CPU access"
        );
        Ok(())
    }
}
