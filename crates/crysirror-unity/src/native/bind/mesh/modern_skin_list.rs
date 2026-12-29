// SPDX-License-Identifier: MPL-2.0
//! The verified NoAllocHelpers CIL casts a List<T> to a private field
//! carrier. Keep the real domain List<T> and copy only its typed contract.
//! No changes to Unsafe.As, class identity, or unrelated element types.
use crate::native::{Shared, bind::props::mono6, host};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const OWNER: &str = "UnityEngine.NoAllocHelpers";
const ENSURE: &str = "EnsureListElemCount";
const EXTRACT: &str = "ExtractArrayFromList";
type Profile = (&'static str, [u8; 16], u32, u64, u32, u64);

fn original(version: &str) -> Option<Profile> {
    let x = match version {
        "2023.2.22f1" => (
            "UnityEngine.CoreModule",
            [
                0x2c, 0xd7, 0xcd, 0xbc, 0xd4, 0x5d, 0x55, 0x4c, 0x9f, 0xdf, 0x1b, 0x1d, 0x0e, 0x9f,
                0xc0, 0xc5,
            ],
            0x06001FF1,
            0x982e8ae4a8c2ee97,
            0x06001FF5,
            0x77890daa242cb22c,
        ),
        "6000.0.85f2" => (
            "UnityEngine.CoreModule",
            [
                0x49, 0xc4, 0xc2, 0xaf, 0x44, 0xae, 0x1b, 0x43, 0x8f, 0x61, 0x50, 0x88, 0x47, 0xc6,
                0xc5, 0x87,
            ],
            0x0600218D,
            0xa85283bea6a41b7e,
            0x06002191,
            0x504ad9dab46e8565,
        ),
        "6000.1.17f1" => (
            "UnityEngine.CoreModule",
            [
                0x18, 0x4d, 0xb7, 0xc3, 0x40, 0x1c, 0xdf, 0x43, 0x91, 0xbf, 0xb5, 0xb9, 0xe2, 0xf6,
                0x29, 0xb1,
            ],
            0x0600221D,
            0x1274d6d2659f82ff,
            0x06002221,
            0x9299ba95cd073c27,
        ),
        "6000.2.15f1" => (
            "UnityEngine.CoreModule",
            [
                0x7a, 0x02, 0xa1, 0x49, 0x07, 0x58, 0x31, 0x41, 0xb6, 0xb3, 0xab, 0x5a, 0x7f, 0xa4,
                0x79, 0x9b,
            ],
            0x060022F5,
            0x86e17422203d6fe1,
            0x060022F9,
            0x7ccb3018147c82ae,
        ),
        "6000.3.30f1" => (
            "UnityEngine.CoreModule",
            [
                0xb0, 0xa5, 0xea, 0xee, 0x46, 0xe1, 0x05, 0x47, 0xb4, 0xbb, 0x9c, 0x29, 0x32, 0xf8,
                0x7b, 0xb2,
            ],
            0x06002466,
            0x7613acda6552157a,
            0x0600246A,
            0x5b89bd304d838b54,
        ),
        "6000.4.12f1" => (
            "UnityEngine.CoreModule",
            [
                0xc2, 0x0a, 0x9d, 0xb7, 0x88, 0xe4, 0x7c, 0x4d, 0xbf, 0x03, 0xbb, 0xd7, 0x14, 0x44,
                0xaa, 0x06,
            ],
            0x0600272F,
            0x373451d697cca19c,
            0x06002733,
            0x9838440ffa72f2d4,
        ),
        "6000.5.11f1" => (
            "UnityEngine.CoreModule",
            [
                0xee, 0xb8, 0xcf, 0x15, 0xfa, 0xd4, 0xc6, 0x4c, 0xa1, 0x38, 0x8a, 0xe9, 0xd7, 0xb0,
                0xca, 0xd7,
            ],
            0x06002501,
            0x4407d69f09f702c5,
            0x06002505,
            0xcb73e133515a2ad2,
        ),
        "6000.6.12f1" => (
            "UnityEngine.ScriptingModule",
            [
                0xa5, 0x7f, 0xf3, 0x59, 0x42, 0xf4, 0x88, 0x47, 0x8a, 0x4b, 0xf7, 0xdb, 0x45, 0x50,
                0x3e, 0x58,
            ],
            0x06000043,
            0xabfdae51b1a78ff2,
            0x06000046,
            0x206f3c5c64737ae4,
        ),
        "6000.7.0f1" => (
            "UnityEngine.ScriptingModule",
            [
                0x95, 0xa2, 0x45, 0x90, 0xc7, 0x41, 0x5c, 0x4c, 0x8a, 0x5f, 0x42, 0x5e, 0xf4, 0x06,
                0xb0, 0x1b,
            ],
            0x0600005B,
            0xdba87cd724cfbbc4,
            0x0600005E,
            0x39bf5eb15f06aea2,
        ),
        _ => return None,
    };
    Some(x)
}

fn matches(
    vm: &mut Runtime,
    asm: usize,
    token: u32,
    body_hash: u64,
    resize: bool,
    elem: &TypeHandle,
    list: &TypeHandle,
) -> bool {
    let Ok(m) = vm
        .assembly(asm)
        .and_then(|module| module.method(token))
        .cloned()
    else {
        return false;
    };
    let Some(body) = &m.body else { return false };
    let signature = &m.signature;
    let hash = body.code.iter().fold(0xcbf29ce484222325u64, |h, c| {
        (h ^ u64::from(*c)).wrapping_mul(0x100000001b3)
    });
    let arity = if resize { 2 } else { 1 };
    let ret = if resize {
        TypeSig::Void
    } else {
        TypeSig::SzArray(Box::new(TypeSig::MVar(0)))
    };
    if hash != body_hash
        || vm
            .assembly(asm)
            .and_then(|module| module.type_name(m.owner))
            .ok()
            .as_deref()
            != Some(OWNER)
        || m.name != if resize { ENSURE } else { EXTRACT }
        || m.flags & (0x10 | 0x0400 | 0x2000) != 0x10
        || signature.has_this
        || signature.explicit_this
        || signature.generic_arity != 1
        || signature.sentinel.is_some()
        || signature.params.len() != arity
        || signature.return_type != ret
        || (resize && signature.params[1] != TypeSig::I4)
    {
        return false;
    }
    vm.signature_type(asm, &signature.params[0], &[], std::slice::from_ref(elem))
        .is_ok_and(|declared| &declared == list)
}

pub(in crate::native::bind) fn install(vm: &mut Runtime, e: &Shared, elements: &[&str]) {
    let Some((core, _)) = vm.assemblies().find(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) else {
        return;
    };
    let Some((module, id, ensure, a_hash, extract, b_hash)) = original(&e.unity_version) else {
        return;
    };
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == module && a.module_version_id == id)
    else {
        return;
    };
    for &name in elements {
        let ty = match name {
            "System.Int32" | "System.UInt16" => vm.builtin(name),
            "UnityEngine.Material"
            | "UnityEngine.Rendering.GlobalKeyword"
            | "UnityEngine.Matrix4x4"
            | "UnityEngine.MeshLodRange"
            | "UnityEngine.BoneWeight"
            | "UnityEngine.Vector2"
            | "UnityEngine.Vector3"
            | "UnityEngine.Vector4"
            | "UnityEngine.Color"
            | "UnityEngine.Color32"
            | "UnityEngine.Rendering.VertexAttributeDescriptor" => {
                let Ok(t) = vm.find_type(core, name) else {
                    continue;
                };
                t
            }
            _ => continue,
        };
        let mut list = vm.builtin("System.Collections.Generic.List`1");
        list.generic_args = vec![ty.clone()].into();
        if !matches(vm, asm, ensure, a_hash, true, &ty, &list)
            || !matches(vm, asm, extract, b_hash, false, &ty, &list)
        {
            continue;
        }
        let Ok(label) = vm.type_name(&list) else {
            continue;
        };
        let target = list.clone();
        vm.bind(
            MethodKey::new(OWNER, ENSURE, &[&label, "System.Int32"], true),
            move |vm, args| {
                let [list, Value::I32(count)] = args else {
                    return Err(host("unexpected mesh list length arguments"));
                };
                if vm.runtime_type(list)? != target {
                    return Err(host("wrong typed Mesh output list"));
                }
                let n = usize::try_from(*count)
                    .ok()
                    .filter(|&n| n <= crate::MAX_OBJECTS)
                    .ok_or_else(|| host("invalid typed Mesh output list length"))?;
                vm.list_prepare_for_output(list.as_object()?, n)?;
                Ok(None)
            },
        );
        vm.bind(
            MethodKey::new(OWNER, EXTRACT, &[&label], true),
            move |vm, args| {
                let [object] = args else {
                    return Err(host("unexpected mesh list backing arguments"));
                };
                if object.is_null() {
                    return Ok(Some(Value::Null));
                }
                if vm.runtime_type(object)? != list {
                    return Err(host("wrong typed Mesh output list backing"));
                }
                let (array, _) = vm.list_backing(object.as_object()?)?;
                Ok(Some(Value::Object(array)))
            },
        );
    }
}
