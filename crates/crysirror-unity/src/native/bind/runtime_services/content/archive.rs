// SPDX-License-Identifier: MPL-2.0
//! Mounts are private to the engine session. Only Unity VFS paths can
//! address a node, never System.IO or a raw host path.
use super::*;
use crate::bundle::{Bundle, Node};

pub(super) struct Mount {
    pub(super) ns: i64,
    path: Option<String>,
    root: String,
    bundle: Option<Bundle>,
}

pub(super) fn lookup<'a>(
    state: &'a State,
    path: &str,
) -> Option<(&'a Mount, &'a Bundle, &'a Node)> {
    state.archives.values().find_map(|mount| {
        let name = path.strip_prefix(&mount.root)?;
        let bundle = mount.bundle.as_ref()?;
        Some((mount, bundle, bundle.node(name)?))
    })
}

fn physical(e: &Engine, path: &str) -> R<(VfsPath, Arc<dyn AssetReader>)> {
    let (mount, relative) = crate::player_paths::scope_read(&*e.storage, path)?;
    let path = VfsPath::new(mount, &relative).map_err(|err| host(err.to_string()))?;
    let reader = e
        .storage
        .open_read(&path)
        .map_err(|err| host(err.to_string()))?;
    Ok((path, reader))
}

pub(super) fn local(abi: &Abi, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let name = abi.input(vm, &a[0])?;
    let result = if name.starts_with("ns:/") {
        let guard = lock(e)?;
        lookup(&guard.content, &name).and_then(|(mount, bundle, node)| {
            let offset = bundle.stored_offset(node)?;
            Some((mount.path.clone()?, offset, node.size))
        })
    } else {
        physical(e, &name).ok().and_then(|(p, r)| {
            if e.storage.served_by_container(&p) {
                return None;
            }
            Some((name, 0, r.len().ok()?))
        })
    };
    let found = result.is_some();
    let (file, offset, len) = result.unwrap_or_default();
    if let Some((_, alloc, _)) = &abi.modern {
        alloc.write_optional_string(vm, &a[1], found.then_some(file.as_str()))?;
    } else {
        let value = if found {
            Value::Object(vm.string(&file)?)
        } else {
            Value::Null
        };
        put(vm, &a[1], value)?;
    }
    put(vm, &a[2], Value::I64(offset as i64))?;
    put(vm, &a[3], Value::I64(len as i64))?;
    Ok(boolean(found))
}

fn safe_name(name: &str) -> bool {
    !name.contains(['\0', '\\']) && name.split('/').all(|p| !matches!(p, "" | "." | ".."))
}

fn mount(abi: &Abi, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    // 6000.5–7: the public three-argument wrapper passes None (0) to
    // the ManagedArchiveOptions overload. Linux 6000.7 player 0x2c96839
    // saves options at +0x90; its mount job tests bit 0 at 0x28ec084 and
    // additionally registers with the cah:/ filesystem (0x2908e70).
    // Until that routing is available, reject MountCAH before publishing.
    let out = match a {
        [_, _, _, out] => out,
        [_, _, _, flags, out] if flags.as_i32()? == 0 => out,
        [_, _, _, _, _] => {
            return Err(Error::Managed {
                type_name: "System.NotSupportedException".into(),
                message: "Only ManagedArchiveOptions.None is supported for UnityFS archives".into(),
                stack_trace: vec![],
            });
        }
        _ => return Err(host("invalid MountAsync ABI")),
    };
    let ns = id(vm, &a[0])?;
    let name = lock(e)?.content.namespace(ns)?.to_owned();
    let path = abi.input(vm, &a[1])?;
    let prefix = abi.input(vm, &a[2])?;
    let mut root = format!("ns:/{name}/");
    if !prefix.is_empty() {
        if !safe_name(&prefix) {
            return Err(invalid("Invalid archive prefix"));
        }
        root.push_str(&prefix);
        root.push('/');
    }
    let mut backing = None;
    let parsed = physical(e, &path).and_then(|(p, reader)| {
        if !e.storage.served_by_container(&p) {
            backing = Some(path.clone());
        }
        Bundle::open(reader).map_err(crate::native::anyhow_err)
    });
    let mut bundle = match parsed {
        Ok(b) => Some(b),
        Err(err) => {
            e.warn(format!("Archive {path}: {err}"));
            None
        }
    };
    let mut guard = lock(e)?;
    let s = &mut guard.content;
    s.namespace(ns)?;
    if let Some(b) = &bundle {
        let mut names = std::collections::HashSet::new();
        if b.nodes.iter().any(|n| {
            !safe_name(&n.path)
                || !names.insert(&n.path)
                || lookup(s, &format!("{root}{}", n.path)).is_some()
        }) {
            e.warn(format!("Unsafe or duplicate mounted entry in {path}"));
            bundle = None;
        }
    }
    let key = s.allocate()?;
    put_fields(vm, out, &[("Handle", Value::I64(key))])?;
    s.archives.insert(
        key,
        Mount {
            ns,
            path: backing,
            root,
            bundle,
        },
    );
    Ok(None)
}

fn query(e: &Engine, vm: &mut Runtime, a: &[Value], abi: &Abi, method: &str) -> R<Option<Value>> {
    let id = get_field(vm, &a[0], "Handle")?.as_i64()?;
    let mut guard = lock(e)?;
    let map = &mut guard.content.archives;
    if method == "Archive_IsValid_Injected" {
        return Ok(boolean(map.contains_key(&id)));
    }
    let m = map
        .get(&id)
        .ok_or_else(|| invalid("The archive has already been unmounted."))?;
    match method {
        "Archive_GetJobHandle_Injected" | "Archive_UnmountAsync_Injected" => {
            let job = jobs::handle(e, vm, 0)?;
            put(vm, &a[1], job)?;
            if method == "Archive_UnmountAsync_Injected" {
                map.remove(&id);
            }
            return Ok(None);
        }
        "Archive_GetStatus_Injected" => {
            return Ok(Some(Value::I32(if m.bundle.is_some() { 1 } else { 2 })));
        }
        _ => {}
    }
    let bundle = m
        .bundle
        .as_ref()
        .ok_or_else(|| invalid("The archive failed to load."))?;
    match method {
        "Archive_GetMountPath_Injected" => abi.string(vm, a, &m.root),
        "Archive_GetCompression_Injected" => Ok(Some(Value::I32(
            bundle
                .archive_compression()
                .map_err(crate::native::anyhow_err)?,
        ))),
        "Archive_IsStreamed_Injected" => Ok(boolean(bundle.is_streamed())),
        "Archive_GetFileInfo_Injected" => {
            let mut values = Vec::with_capacity(bundle.nodes.len());
            let mut roots = Vec::with_capacity(bundle.nodes.len());
            for node in &bundle.nodes {
                let name = vm.string(&node.path)?;
                roots.push(vm.root(name)?);
                values.push(make_struct(
                    e,
                    vm,
                    INFO,
                    &[
                        ("Filename", Value::Object(name)),
                        ("FileSize", Value::I64(node.size as i64)),
                    ],
                )?);
            }
            let ty = e.managed_type(vm, INFO)?;
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        }
        _ => Err(host("unsupported archive query")),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, abi: &Abi) {
    let extra = usize::from(abi.modern.is_some());
    let mount_args = if e.since(6000, 5) { 5 } else { 4 };
    abi.bind(vm, e, ARCHIVE, "MountAsync_Injected", mount_args, mount);
    abi.bind(
        vm,
        e,
        ARCHIVE,
        "GetMountedArchives_Injected",
        1 + extra,
        |abi, e, vm, a| {
            let ns = id(vm, &a[0])?;
            let ids = {
                let guard = lock(e)?;
                guard.content.namespace(ns)?;
                guard
                    .content
                    .archives
                    .iter()
                    .filter_map(|(&k, m)| (m.ns == ns && m.bundle.is_some()).then_some(k))
                    .collect()
            };
            abi.handles(e, vm, a, HANDLE, ids)
        },
    );
    for (method, n) in [
        ("Archive_GetJobHandle_Injected", 2),
        ("Archive_UnmountAsync_Injected", 2),
        ("Archive_GetStatus_Injected", 1),
        ("Archive_GetCompression_Injected", 1),
        ("Archive_IsValid_Injected", 1),
        ("Archive_IsStreamed_Injected", 1),
        ("Archive_GetFileInfo_Injected", 1),
        ("Archive_GetMountPath_Injected", 1 + extra),
    ] {
        abi.bind(vm, e, ARCHIVE, method, n, move |abi, e, vm, a| {
            query(e, vm, a, abi, method)
        });
    }
}
