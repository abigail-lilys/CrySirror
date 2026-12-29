// SPDX-License-Identifier: MPL-2.0
//! Desktop Object headers observed in the standalone Mono assemblies.
//! Through 4.7 the ID and cached native handle live inside ReferenceData;
//! 5.0–5.3 split the fields, and 5.4+ only exposes the cached pointer.
//! A retired wrapper loses its cache, not its managed instance ID.
use super::{ObjectRef, Runtime, Value, World, host};
use crate::native::{R, Shared, bind::on, math::boolean};
use crysirror_dotnet::clr::{metadata::TypeSig, value::FieldHandle};

const OBJECT: &str = "UnityEngine.Object";
const HEADER: &str = "UnityEngine.Object::m_UnityRuntimeReferenceData";

pub(super) enum Layout {
    Pointer,
    Split,
    Nested {
        field: &'static str,
        id: FieldHandle,
        cache: FieldHandle,
        narrow: bool,
    },
}

impl Layout {
    // Require both the real getter's CIL and the precise declared fields.
    fn legacy(vm: &Runtime) -> Option<Self> {
        let (module, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
        let object = vm.find_type(module, OBJECT).ok()?;
        let h = vm.find_method(module, OBJECT, "GetInstanceID", 0).ok()?;
        let m = asm.method(h.token).ok()?;
        if !m.signature.has_this
            || m.signature.return_type != TypeSig::I4
            || m.signature.generic_arity != 0
            || m.flags & 0x0410 != 0
        {
            return None;
        }
        let field = |bytes: &[u8]| asm.field(u32::from_le_bytes(bytes.try_into().ok()?)).ok();
        let intptr = |ty: &TypeSig| {
            *ty == TypeSig::I
                || matches!(ty, TypeSig::ValueType(t) if asm.type_name(*t).is_ok_and(|n|n == "System.IntPtr"))
        };
        let code = &m.body.as_ref()?.code[..];
        match code {
            [0x02, 0x7b, _, _, _, 4, 0x2a] => {
                let id = field(&code[2..6])?;
                let cache = asm
                    .type_def(object.token)
                    .ok()?
                    .fields
                    .iter()
                    .filter_map(|&t| asm.field(t).ok())
                    .find(|f| f.name == "m_CachedPtr" && f.flags & 0x10 == 0)?;
                if id.owner != object.token
                    || id.flags & 0x10 != 0
                    || id.name != "m_InstanceID"
                    || id.ty != TypeSig::I4
                    || !intptr(&cache.ty)
                {
                    return None;
                }
                Some(Self::Split)
            }
            [0x02, 0x7c, _, _, _, 4, 0x7b, _, _, _, 4, 0x2a] => {
                let header = field(&code[2..6])?;
                let id = field(&code[7..11])?;
                let reference = vm.find_type(module, "UnityEngine.ReferenceData").ok()?;
                if header.owner != object.token
                    || (header.flags | id.flags) & 0x10 != 0
                    || !matches!(
                        header.name.as_str(),
                        "m_UnityRuntimeReferenceData" | "reference"
                    )
                    || header.ty != TypeSig::ValueType(reference.token)
                    || id.owner != reference.token
                    || id.name != "instanceID"
                    || id.ty != TypeSig::I4
                {
                    return None;
                }
                let cache = asm
                    .type_def(reference.token)
                    .ok()?
                    .fields
                    .iter()
                    .filter_map(|&token| asm.field(token).ok())
                    .find(|f| f.name == "cachedPtr" && f.flags & 0x10 == 0)?;
                let narrow = match &cache.ty {
                    TypeSig::I4 => true,
                    ty if intptr(ty) => false,
                    _ => return None,
                };
                Some(Self::Nested {
                    field: if header.name == "reference" {
                        "UnityEngine.Object::reference"
                    } else {
                        HEADER
                    },
                    id: FieldHandle::new(module, id.token, reference.clone()),
                    cache: FieldHandle::new(module, cache.token, reference),
                    narrow,
                })
            }
            _ => None,
        }
    }

    fn write(&self, vm: &mut Runtime, obj: ObjectRef, live_id: i32) -> R<()> {
        match self {
            Self::Nested {
                field,
                id,
                cache,
                narrow,
            } => {
                let Value::Struct(mut header) = vm.get_field(obj, field)? else {
                    return Err(host("expected UnityEngine.ReferenceData"));
                };
                if live_id != 0 {
                    header.fields.insert(id.clone(), Value::I32(live_id));
                }
                let pointer = if *narrow {
                    Value::I32(live_id)
                } else {
                    Value::NativeInt(live_id as isize)
                };
                header.fields.insert(cache.clone(), pointer);
                vm.set_field(obj, field, Value::Struct(header))
            }
            Self::Split | Self::Pointer => {
                if matches!(self, Self::Split) && live_id != 0 {
                    vm.set_field(obj, "UnityEngine.Object::m_InstanceID", Value::I32(live_id))?;
                }
                let field = if matches!(self, Self::Split) {
                    "UnityEngine.Object::m_CachedPtr"
                } else {
                    "m_CachedPtr"
                };
                vm.set_field(obj, field, Value::NativeInt(live_id as isize))
            }
        }
    }
}

impl World {
    pub(crate) fn set_wrapper(&self, vm: &mut Runtime, obj: ObjectRef, live_id: i32) -> R<()> {
        self.reference
            .get_or_init(|| Layout::legacy(vm).unwrap_or(Layout::Pointer))
            .write(vm, obj, live_id)
    }
}

const FIRST_BUNDLE_ID: i32 = 1_000_000;

#[cfg(feature = "il2cpp-guest")]
pub(crate) fn bundle_index(id: i32) -> Option<usize> {
    usize::try_from(id.checked_sub(FIRST_BUNDLE_ID)?).ok()
}

/// Bundles keep their own registry, separate from the scene world.
pub(crate) fn store_bundle(vm: &mut Runtime, obj: ObjectRef, index: Option<usize>) -> R<()> {
    let live_id = match index {
        Some(index) => i32::try_from(index)
            .ok()
            .and_then(|i| i.checked_add(FIRST_BUNDLE_ID))
            .ok_or_else(|| host("bundle instance ID overflow"))?,
        None => 0,
    };
    Layout::legacy(vm)
        .unwrap_or(Layout::Pointer)
        .write(vm, obj, live_id)
}

fn compare_name(vm: &Runtime) -> Option<&'static str> {
    let (id, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let object = TypeSig::Class(vm.find_type(id, OBJECT).ok()?.token);
    [
        "Internal_CompareBaseObjects",
        "CompareBaseObjects",
        "CompareBaseObjectsInternal",
    ]
    .into_iter()
    .find(|&name| {
        let Ok(handle) = vm.find_method(id, OBJECT, name, 2) else {
            return false;
        };
        let Ok(m) = asm.method(handle.token) else {
            return false;
        };
        m.body.is_none()
            && m.flags & 0x0410 == 0x10
            && m.impl_flags & 0x1000 != 0
            && m.impl_flags & 3 != 3
            && !m.signature.has_this
            && m.signature.generic_arity == 0
            && m.signature.return_type == TypeSig::Bool
            && m.signature.params.iter().all(|p| *p == object)
    })
}

/// A true result means GetInstanceID must execute its original managed IL.
pub(crate) fn install(vm: &mut Runtime, e: &Shared) -> bool {
    let Some(layout) = Layout::legacy(vm) else {
        return false;
    };
    if let Layout::Nested { id, cache, .. } = layout
        && let Some(name) = compare_name(vm)
    {
        on(vm, e, OBJECT, &[name], 2, true, move |_, vm, a| {
            // Compare two non-null wrappers by stable ID. Only comparisons
            // against null test whether the underlying object is still alive.
            let read = |vm: &mut Runtime, v: &Value| -> R<Option<(i32, bool)>> {
                if v.is_null() {
                    return Ok(None);
                }
                let Value::Struct(header) = vm.get_field(v.as_object()?, HEADER)? else {
                    return Err(host("expected UnityEngine.ReferenceData"));
                };
                let instance = match header.fields.get(&id) {
                    None => 0,
                    Some(value) => value.as_i32()?,
                };
                let alive = match header.fields.get(&cache) {
                    None => false,
                    Some(Value::NativeInt(p)) => *p != 0,
                    Some(Value::I32(p)) => *p != 0,
                    _ => return Err(host("unexpected cachedPtr type")),
                };
                Ok(Some((instance, alive)))
            };
            Ok(boolean(match (read(vm, &a[0])?, read(vm, &a[1])?) {
                (None, None) => true,
                (Some((_, live)), None) | (None, Some((_, live))) => !live,
                (Some((a, _)), Some((b, _))) => a == b,
            }))
        });
    }
    true
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to original 1.6–5.5 Mono profile"]
fn original_object_lifetime() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf};
    let mut vm = Runtime::with_game_config(Default::default());
    let path = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?).join("UnityEngine.dll");
    let id = vm.load_assembly(&fs::read(path)?)?;
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let e = crate::native::session::empty_engine(&version, [800, 450]);
    crate::native::bind::install(&mut vm, &e);
    let modern = version.starts_with("5.4.") || version.starts_with("5.5.");
    assert_eq!(Layout::legacy(&vm).is_none(), modern);
    let go = crate::native::bind::core::create_game_object(&e, &mut vm, None, "one", false)?;
    let other = crate::native::bind::core::create_game_object(&e, &mut vm, None, "two", false)?;
    let a = e.world()?.wrapper(go)?;
    let b = e.world()?.wrapper(other)?;
    let _keep = vm.root(a.as_object()?)?;
    let instance = |vm: &mut Runtime, name: &str, v: &Value| -> anyhow::Result<i32> {
        let f = vm.find_method(id, OBJECT, name, 0)?;
        Ok(vm.invoke(f, std::slice::from_ref(v))?.unwrap().as_i32()?)
    };
    assert_eq!(instance(&mut vm, "GetInstanceID", &a)?, go);
    assert_eq!(instance(&mut vm, "GetInstanceID", &b)?, other);
    assert_ne!(go, other);
    let bundle_type = vm.find_type(id, OBJECT)?;
    let bundle = vm.new_object(&bundle_type)?;
    let _bundle_root = vm.root(bundle)?;
    assert!(store_bundle(&mut vm, bundle, Some(usize::MAX)).is_err());
    store_bundle(&mut vm, bundle, Some(37))?;
    let wrapped = Value::Object(bundle);
    assert_eq!(instance(&mut vm, "GetInstanceID", &wrapped)?, 1_000_037);
    store_bundle(&mut vm, bundle, None)?;
    if modern {
        return Ok(());
    }
    assert_eq!(instance(&mut vm, "GetInstanceID", &wrapped)?, 1_000_037);
    assert!(!vm.has_any_binding(OBJECT, "GetInstanceID", 0, false));
    let eq = |vm: &mut Runtime, a: &Value, b: &Value| -> anyhow::Result<bool> {
        let result = vm
            .invoke_static(id, OBJECT, "op_Equality", &[a.clone(), b.clone()])?
            .unwrap();
        Ok(result.as_i32()? != 0)
    };
    assert_eq!(instance(&mut vm, "GetHashCode", &a)?, go);
    assert!(eq(&mut vm, &wrapped, &Value::Null)?);
    assert!(eq(&mut vm, &a, &a)?);
    assert!(!eq(&mut vm, &a, &b)?);
    assert!(!eq(&mut vm, &a, &Value::Null)?);
    assert!(eq(&mut vm, &Value::Null, &Value::Null)?);
    e.world()?.forget(&mut vm, go)?;
    assert!(eq(&mut vm, &a, &Value::Null)?);
    assert!(eq(&mut vm, &Value::Null, &a)?);
    assert!(!eq(&mut vm, &b, &Value::Null)?);
    assert!(!eq(&mut vm, &a, &b)?);
    assert_eq!(instance(&mut vm, "GetHashCode", &a)?, go);
    assert_eq!(instance(&mut vm, "GetInstanceID", &a)?, go);
    Ok(())
}
