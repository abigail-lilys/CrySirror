// SPDX-License-Identifier: MPL-2.0
//! ContentNamespace and ArchiveFileInterface. CoreModule 2022.3.62f3
//! methods 655..680 use normal strings/arrays. 2023.2.22f1 methods
//! 768..794 use managed UTF-16 spans and native-owned blittable arrays.
//! The verified 6000.x Linux builds retain that ABI for namespace/VFS;
//! 6000.5 adds archive options, and 6000.6 moves the span to ScriptingModule.
//! Keep the original managed validation, handle wrappers and marshallers.
use super::{Engine, R, Runtime, Shared, Value, boolean, host, lock, put, put_fields, text};
use crate::native::bind::{
    self, binding_spans::Allocator, extras::get_field, jobs, managed_utf16, mesh::ArrayCapsule,
    props::mono6, text::make_struct,
};
use crysirror_core::{path::VfsPath, service::AssetReader};
use crysirror_dotnet::clr::{Error, TypeHandle, metadata::TypeSig};
use std::{collections::BTreeMap, sync::Arc};

mod archive;
mod loading;
pub(in crate::native::bind) use loading::{integrate_content, retire_content_scene};
#[cfg(test)]
mod tests;

const NS: &str = "Unity.Content.ContentNamespace";
const ARCHIVE: &str = "Unity.IO.Archive.ArchiveFileInterface";
const HANDLE: &str = "Unity.IO.Archive.ArchiveHandle";
const INFO: &str = "Unity.IO.Archive.ArchiveFileInfo";
const VFS: &str = "Unity.IO.LowLevel.Unsafe.VirtualFileSystem";

#[derive(Default)]
pub(super) struct State {
    next: i64,
    loading: loading::Loading,
    namespaces: BTreeMap<i64, String>,
    archives: BTreeMap<i64, archive::Mount>,
}

impl State {
    fn allocate(&mut self) -> R<i64> {
        // ContentFile reserves 0 and 1 for None and GlobalTableDependency.
        self.next = self
            .next
            .max(1)
            .checked_add(1)
            .ok_or_else(|| host("content handle overflow"))?;
        Ok(self.next)
    }

    fn namespace(&self, id: i64) -> R<&str> {
        self.namespaces
            .get(&id)
            .map(String::as_str)
            .ok_or_else(|| invalid("Invalid content namespace"))
    }
}

fn invalid(message: &str) -> Error {
    Error::Managed {
        type_name: "System.InvalidOperationException".into(),
        message: message.into(),
        stack_trace: vec![],
    }
}

fn id(vm: &Runtime, handle: &Value) -> R<i64> {
    get_field(vm, handle, "Id")?.as_i64()
}

#[derive(Clone)]
struct Abi {
    module: usize,
    modern: Option<(TypeHandle, Allocator, ArrayCapsule)>,
}

impl Abi {
    fn input(&self, vm: &mut Runtime, v: &Value) -> R<String> {
        if let Some((span, ..)) = &self.modern {
            managed_utf16::read(vm, v, span, 32768)?.ok_or_else(|| invalid("Null content string"))
        } else {
            text(vm, v)
        }
    }

    fn string(&self, vm: &mut Runtime, args: &[Value], s: &str) -> R<Option<Value>> {
        if let Some((_, alloc, _)) = &self.modern {
            alloc.write_string(vm, &args[1], s)?;
            Ok(None)
        } else {
            Ok(Some(Value::Object(vm.string(s)?)))
        }
    }

    fn handles(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        args: &[Value],
        ty: &str,
        ids: Vec<i64>,
    ) -> R<Option<Value>> {
        if let Some((_, _, arrays)) = &self.modern {
            let words = ids
                .into_iter()
                .flat_map(|v| [v as i32, (v >> 32) as i32])
                .collect::<Vec<_>>();
            arrays.write_words(
                vm,
                args.last().ok_or_else(|| host("missing array output"))?,
                2,
                &words,
            )?;
            Ok(None)
        } else {
            let field = if ty == HANDLE { "Handle" } else { "Id" };
            let values = ids
                .into_iter()
                .map(|v| make_struct(e, vm, ty, &[(field, Value::I64(v))]))
                .collect::<R<Vec<_>>>()?;
            let ty = e.managed_type(vm, ty)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        }
    }

    // Register the underlying InternalCall only. Generated wrappers here
    // handle non-blittable ArchiveFileInfo[] even on the newer runtime.
    fn bind(
        &self,
        vm: &mut Runtime,
        e: &Shared,
        ty: &str,
        name: &str,
        n: usize,
        f: impl Fn(&Self, &Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
    ) {
        if !bind::native_entry(vm, self.module, ty, name, n).is_some_and(|s| !s.has_this) {
            return;
        }
        let abi = self.clone();
        bind::register(
            vm,
            e,
            ty,
            name,
            n,
            true,
            Arc::new(move |e, vm, a| f(&abi, e, vm, a)),
        );
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    alloc: Option<&Allocator>,
    arrays: Option<&ArrayCapsule>,
) {
    let Some((module, mvid)) = vm
        .assemblies()
        .find(|(_, m)| m.name == "UnityEngine.CoreModule")
        .map(|(i, m)| (i, m.module_version_id))
    else {
        return;
    };
    let mut abi = Abi {
        module,
        modern: None,
    };
    let verified = mono6::verified_linux_core(e, mvid);
    match e.unity_version.as_str() {
        version if verified && (version == "2023.2.22f1" || version.starts_with("6000.")) => {
            let (Some(alloc), Some(arrays), Ok(span)) =
                (alloc, arrays, e.managed_type(vm, managed_utf16::SPAN))
            else {
                return;
            };
            abi.modern = Some((span, alloc.clone(), arrays.clone()));
            abi.bind(
                vm,
                e,
                VFS,
                "GetLocalFileSystemName_Injected",
                4,
                archive::local,
            );
        }
        "2020.3.49f1" | "2021.3.45f2" | "2022.3.62f3" | "2023.1.22f1" => {
            use TypeSig::{Bool, ByRef, String, U8};
            let Some(sig) = bind::native_entry(vm, module, VFS, "GetLocalFileSystemName", 4) else {
                return;
            };
            if sig.params
                != [
                    String,
                    ByRef(Box::new(String)),
                    ByRef(Box::new(U8)),
                    ByRef(Box::new(U8)),
                ]
                || sig.return_type != Bool
            {
                return;
            }
            abi.bind(vm, e, VFS, "GetLocalFileSystemName", 4, archive::local);
            if !(verified
                || (e.unity_version == "2022.3.62f3"
                    && mvid
                        == [
                            0x22, 0x28, 0xa8, 0xc3, 0xa5, 0x90, 0x81, 0x4e, 0x98, 0xee, 0xe7, 0x53,
                            0x62, 0x86, 0x28, 0x10,
                        ]))
            {
                return;
            }
        }
        _ => return,
    }
    let extra = usize::from(abi.modern.is_some());
    abi.bind(vm, e, NS, "GetOrCreate_Injected", 2, |abi, e, vm, a| {
        let name = abi.input(vm, &a[0])?;
        if !(1..=16).contains(&name.len()) || !name.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Error::Managed {
                type_name: "System.ArgumentException".into(),
                message: "Invalid content namespace name".into(),
                stack_trace: vec![],
            });
        }
        let mut guard = lock(e)?;
        let s = &mut guard.content;
        let old = s
            .namespaces
            .iter()
            .find_map(|(&id, n)| (*n == name).then_some(id));
        let id = match old {
            Some(id) => id,
            None => s.allocate()?,
        };
        put_fields(vm, &a[1], &[("Id", Value::I64(id))])?;
        if old.is_none() {
            s.namespaces.insert(id, name);
        }
        Ok(None)
    });
    abi.bind(
        vm,
        e,
        NS,
        "IsNamespaceHandleValid_Injected",
        1,
        |_, e, vm, a| {
            let id = id(vm, &a[0])?;
            Ok(boolean(lock(e)?.content.namespaces.contains_key(&id)))
        },
    );
    abi.bind(
        vm,
        e,
        NS,
        "GetNamespaceName_Injected",
        1 + extra,
        |abi, e, vm, a| {
            let name = lock(e)?.content.namespace(id(vm, &a[0])?)?.to_owned();
            abi.string(vm, a, &name)
        },
    );
    abi.bind(
        vm,
        e,
        NS,
        if extra == 1 {
            "GetAll_Injected"
        } else {
            "GetAll"
        },
        extra,
        |abi, e, vm, a| {
            let ids = lock(e)?.content.namespaces.keys().copied().collect();
            abi.handles(e, vm, a, NS, ids)
        },
    );
    abi.bind(vm, e, NS, "RemoveNamespace_Injected", 1, |_, e, vm, a| {
        let id = id(vm, &a[0])?;
        let mut guard = lock(e)?;
        let s = &mut guard.content;
        if s.namespace(id)? == "default" {
            return Err(invalid("Cannot delete the default namespace."));
        }
        if s.archives.values().any(|m| m.ns == id) {
            return Err(invalid("Unmount namespace archives before deletion"));
        }
        if s.loading.in_use(id) {
            return Err(invalid("Unload content before deleting its namespace"));
        }
        s.namespaces.remove(&id);
        Ok(None)
    });
    archive::install(vm, e, &abi);
    loading::install(vm, e, abi);
}

pub(super) fn mounted(e: &Engine, path: &str) -> R<Arc<dyn AssetReader>> {
    let guard = lock(e)?;
    let (_, bundle, node) =
        archive::lookup(&guard.content, path).ok_or_else(|| host("Unknown mounted file"))?;
    Ok(bundle.reader(node))
}
