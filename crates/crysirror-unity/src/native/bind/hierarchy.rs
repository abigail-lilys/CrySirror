// SPDX-License-Identifier: MPL-2.0
//! Unity.Hierarchy is a standalone native tree. It does not enumerate
//! Transform children or use UnityEngine.Object instance IDs.
//! Linux 6000.7: Create 0x1aa9550, Count 0x1aa6260, Exists 0x1aa65c0,
//! GetDepth 0x1a9ab60, insertion 0x1a9ac80, removal 0x1a9baa0.
use super::{Shared, binding_spans::Allocator, managed_utf16, props::mono6};
use crate::native::host;
use crate::native::{
    R,
    math::{deref, put},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const OWNER: &str = "Unity.Hierarchy.Hierarchy";
const NODE: &str = "Unity.Hierarchy.HierarchyNode";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Key {
    id: i32,
    generation: i32,
}

impl Key {
    const ROOT: Self = Self {
        id: 1,
        generation: 1,
    };
    fn bytes(self) -> [u8; 8] {
        let mut b = [0; 8];
        b[..4].copy_from_slice(&self.id.to_le_bytes());
        b[4..].copy_from_slice(&self.generation.to_le_bytes());
        b
    }
    fn read(vm: &mut Runtime, ty: &TypeHandle, arg: &Value) -> R<Self> {
        let bytes = match arg {
            Value::NativeInt(ptr) => vm.read_native(*ptr as usize, 8)?,
            _ => {
                let v = deref(vm, arg)?;
                vm.native_value_image(ty, &v)?
            }
        };
        let b: [u8; 8] = bytes.try_into().map_err(|_| host("HierarchyNode size"))?;
        Ok(Self {
            id: i32::from_le_bytes(b[..4].try_into().unwrap()),
            generation: i32::from_le_bytes(b[4..].try_into().unwrap()),
        })
    }
}

#[derive(Default)]
struct Node {
    kind: i32,
    name: String,
    // GetNameRaw borrows UTF-8 storage until this name changes or is removed.
    raw_name: Option<usize>,
    child_storage: Option<(i32, usize)>,
    child_capacity: usize,
    self_version: i32,
    parent: Key,
    children: Vec<Key>,
    sort_index: i32,
    children_dirty: bool,
    values: Vec<properties::Cell>,
}
struct Tree {
    handlers: Vec<handlers::Handler>,
    commands: commands::Queue,
    lists: HashMap<usize, commands::Queue>,
    pending: usize,
    owner: isize,
    version: i32,
    nodes: Vec<(i32, Option<Node>)>,
    free: Vec<usize>,
    properties: properties::Properties,
    retired: Vec<usize>,
}
impl Tree {
    fn new(owner: isize) -> Self {
        Self {
            owner,
            handlers: Vec::new(),
            commands: commands::Queue::new(),
            lists: HashMap::new(),
            pending: 0,
            version: 0,
            nodes: vec![(1, Some(Node::default()))],
            free: vec![],
            properties: Default::default(),
            retired: vec![],
        }
    }
    fn get(&self, key: Key) -> Option<&Node> {
        let (generation, node) = self.nodes.get((key.id as usize).checked_sub(1)?)?;
        if *generation != key.generation {
            return None;
        }
        node.as_ref()
    }
    fn require(&self, key: Key) -> R<&Node> {
        self.get(key)
            .ok_or_else(|| host(format!("invalid hierarchy node {key:?}")))
    }
    // Only used after checking the caller's generation, or for internal edges.
    fn edit(&mut self, key: Key) -> &mut Node {
        self.nodes[key.id as usize - 1]
            .1
            .as_mut()
            .expect("live hierarchy edge")
    }
    fn count(&self) -> usize {
        self.nodes.len() - self.free.len() - self.pending - 1
    }
    fn changed(&mut self) {
        self.version = self.version.wrapping_add(1);
    }
    fn reserve_key(&mut self) -> R<Key> {
        let i = if let Some(i) = self.free.pop() {
            let slot = &mut self.nodes[i];
            slot.0 = slot.0.wrapping_add(1);
            debug_assert!(slot.1.is_none());
            i
        } else {
            if self.nodes.len() >= i32::MAX as usize {
                return Err(host("hierarchy node ID limit"));
            }
            self.nodes.push((1, None));
            self.nodes.len() - 1
        };
        let key = Key {
            id: (i + 1) as i32,
            generation: self.nodes[i].0,
        };
        self.pending += 1;
        Ok(key)
    }
    fn insert(&mut self, key: Key, parent: Key) -> R<()> {
        if parent != Key::default() {
            self.require(parent)?;
        }
        let i = key.id as usize - 1;
        self.nodes[i].1 = Some(Node {
            self_version: self.version.wrapping_add(1),
            parent,
            ..Default::default()
        });
        self.pending -= 1;
        if parent != Key::default() {
            self.edit(parent).append_child(key);
            self.edit(parent).children_dirty = true;
        }
        self.changed();
        Ok(())
    }
    fn add(&mut self, parent: Key) -> R<Key> {
        self.require(parent)?;
        let key = self.reserve_key()?;
        self.insert(key, parent)?;
        Ok(key)
    }
    // Linux 6000.7: 0x1a9e060 writes +0x40 and marks the parent
    // (+0x44 bit 0). Child indices only change when sorting is requested.
    fn set_sort_index(&mut self, key: Key, index: i32) -> R<()> {
        let parent = self.require(key)?.parent;
        if key == Key::ROOT {
            return Err(host("cannot set hierarchy root sort index"));
        }
        self.edit(key).sort_index = index;
        if parent != Key::default() {
            self.edit(parent).children_dirty = true;
        }
        Ok(())
    }
    fn sort(&mut self, key: Key, recursive: bool) -> R<()> {
        let mut changed = false;
        let mut queue = vec![key];
        while let Some(parent) = queue.pop() {
            if self.require(parent)?.children_dirty {
                if !changed {
                    self.changed();
                    changed = true;
                }
                let mut children = std::mem::take(&mut self.edit(parent).children);
                // Signed comparison, including negative sort indices (1a9ebc2).
                children.sort_by_key(|&k| self.get(k).expect("live hierarchy child").sort_index);
                let p = self.edit(parent);
                p.children = children;
                p.children_dirty = false;
            }
            if recursive {
                queue.extend_from_slice(&self.require(parent)?.children);
            }
        }
        Ok(())
    }
    fn descendant_count(&self, key: Key) -> R<usize> {
        let mut pending = self.require(key)?.children.clone();
        let mut count = 0;
        while let Some(node) = pending.pop() {
            count += 1;
            pending.extend_from_slice(&self.require(node)?.children);
        }
        Ok(count)
    }
    // Linux player 6000.7 GetPath (0x1aa85a0) walks the current parents,
    // preserving empty components and excluding the root's name.
    fn path(&self, mut key: Key) -> R<String> {
        let mut names = Vec::new();
        while key != Key::ROOT && key != Key::default() {
            let node = self.require(key)?;
            names.push(node.name.as_str());
            key = node.parent;
        }
        names.reverse();
        Ok(format!("/{}", names.join("/")))
    }
    fn depth(&self, mut key: Key) -> R<i32> {
        let mut depth = -1;
        while key != Key::ROOT {
            key = self.require(key)?.parent;
            if key == Key::default() {
                return Ok(-1);
            }
            depth += 1;
        }
        Ok(depth)
    }
    fn place(&self, key: Key) -> R<Option<(Key, usize)>> {
        let parent = self.require(key)?.parent;
        if parent == Key::default() {
            return Ok(None);
        }
        Ok(self
            .require(parent)?
            .children
            .iter()
            .position(|&k| k == key)
            .map(|i| (parent, i)))
    }
    fn unlink(&mut self, key: Key) -> R<()> {
        if let Some((parent, index)) = self.place(key)? {
            self.edit(parent).children.remove(index);
        }
        self.edit(key).parent = Key::default();
        Ok(())
    }
    fn parent(&mut self, key: Key, parent: Key) -> R<()> {
        self.require(key)?;
        let mut p = parent;
        while p != Key::default() {
            if p == key {
                return Err(host("hierarchy cycle"));
            }
            p = self.require(p)?.parent;
        }
        if key == Key::ROOT {
            return Err(host("cannot reparent hierarchy root"));
        }
        if self.require(key)?.parent != parent {
            self.unlink(key)?;
            if parent != Key::default() {
                self.edit(parent).append_child(key);
                self.edit(parent).children_dirty = true;
            }
            self.edit(key).parent = parent;
            self.changed();
        }
        Ok(())
    }
    fn discard(&mut self, mut pending: Vec<Key>) {
        if pending.is_empty() {
            return;
        }
        while let Some(k) = pending.pop() {
            let i = k.id as usize - 1;
            if let Some(node) = self.nodes[i].1.take() {
                pending.extend(node.children);
                self.retired.extend(node.raw_name);
                self.retired
                    .extend(node.child_storage.map(|(_, addr)| addr));
                self.retired.extend(node.values.into_iter().map(|v| v.ptr));
                self.free.push(i);
            }
        }
        self.changed();
    }
    fn remove(&mut self, key: Key) -> R<bool> {
        if key == Key::ROOT || self.get(key).is_none() {
            return Ok(false);
        }
        self.unlink(key)?;
        self.discard(vec![key]);
        Ok(true)
    }
}

mod bulk;
mod children;
mod commands;
mod flattened;
mod handlers;
mod properties;
mod raw_names;
mod reparent;
mod types;
pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    allocator: Option<&Allocator>,
    arrays: Option<&super::mesh::ArrayCapsule>,
) {
    if !vm.assemblies().any(|(_, a)| {
        a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id)
    }) {
        return;
    }
    let Some(asm) = vm
        .assemblies()
        .find_map(|(i, a)| (a.name == "UnityEngine.HierarchyCoreModule").then_some(i))
    else {
        return;
    };
    let (Ok(ty), Ok(node)) = (vm.find_type(asm, OWNER), vm.find_type(asm, NODE)) else {
        return;
    };
    if vm.unmanaged_size(&node).ok() != Some(Some(8)) {
        return;
    }
    // Linux 2023.2.22f1 has a separate managed owner handshake instead
    // of the Unity 6 constructor with borrowed root and version pointers.
    let split_owner = e.unity_version == "2023.2.22f1"
        && vm.assembly(asm).is_ok_and(|m| {
            m.module_version_id
                == [
                    0x1d, 0xb4, 0x5a, 0x4b, 0x66, 0x5a, 0x45, 0x44, 0x87, 0x5e, 0xf7, 0x1a, 0xff,
                    0xd8, 0xa2, 0x8b,
                ]
        });
    let trees = Arc::new(Mutex::new(HashMap::<usize, Tree>::new()));
    use TypeSig::{Bool, ByRef, I, I4, ValueType, Void};
    types::install(vm, &node, &trees, split_owner, arrays);
    commands::install(vm, &node, &trees, arrays, split_owner);
    bulk::install(vm, &ty, &node, &trees, arrays);
    reparent::install(vm, &ty, &node, &trees);
    raw_names::install(vm, &ty, &node, &trees);
    flattened::install(vm, &ty, &node, &trees, split_owner);
    let control = children::flag_offset(vm, asm, split_owner);
    let n = ByRef(Box::new(ValueType(node.token)));
    if let Some(allocator) = allocator {
        properties::install(vm, &ty, &node, &trees, allocator);
        for name in ["SetName_Injected", "GetName_Injected", "GetPath_Injected"] {
            let Ok(method) = vm.find_method(asm, OWNER, name, 3) else {
                continue;
            };
            let Ok(def) = vm.assembly(asm).and_then(|a| a.method(method.token)) else {
                continue;
            };
            let Some(sig) = def.signature.params.get(2).cloned() else {
                continue;
            };
            // 2023.2 and 6000.0–6000.2 return a Boolean; newer
            // modules declare void. This ABI change is independent of ownership.
            let returns_success = name == "SetName_Injected" && def.signature.return_type == Bool;
            let ret = if returns_success { Bool } else { Void };
            if def.owner != ty.token
                || !mono6::matches_call(def, &[I, n.clone(), sig.clone()], &ret)
                || vm.has_any_binding(OWNER, name, 3, true)
            {
                continue;
            }
            let Some((_, span)) = managed_utf16::parameter(vm, asm, &sig) else {
                continue;
            };
            let trees = trees.clone();
            let node = node.clone();
            let alloc = allocator.clone();
            vm.bind(
                MethodKey::new(
                    OWNER,
                    name,
                    &[
                        "System.IntPtr",
                        "Unity.Hierarchy.HierarchyNode&",
                        "UnityEngine.Bindings.ManagedSpanWrapper&",
                    ],
                    true,
                ),
                move |vm, a| {
                    let id = a[0].as_native_int()? as usize;
                    let key = Key::read(vm, &node, &a[1])?;
                    let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
                    let tree = store
                        .get_mut(&id)
                        .ok_or_else(|| host("hierarchy disposed"))?;
                    if key == Key::default() || (key == Key::ROOT && name == "SetName_Injected") {
                        return Err(crysirror_dotnet::clr::Error::Managed {
                            type_name: "System.ArgumentException".into(),
                            message: "node".into(),
                            stack_trace: Vec::new(),
                        });
                    }
                    let current = tree.require(key)?;
                    match name {
                        "SetName_Injected" => {
                            let text = managed_utf16::read(vm, &a[2], &span, i32::MAX as usize)?;
                            let text = text.unwrap_or_default();
                            if current.name != text {
                                if let Some(addr) = tree.edit(key).raw_name.take() {
                                    vm.release_domain_storage(addr)?;
                                }
                                tree.edit(key).name = text;
                            }
                            if returns_success {
                                // 0x11a9f65 calls the setter even for an unchanged
                                // name. 0x11a9faa advances the 31-bit version.
                                tree.version = tree.version.wrapping_add(1) & i32::MAX;
                                vm.write_native(id + 8, &tree.version.to_le_bytes())?;
                                return Ok(Some(Value::I32(1)));
                            }
                        }
                        "GetName_Injected" => alloc.write_string(vm, &a[2], &current.name)?,
                        _ => alloc.write_string(vm, &a[2], &tree.path(key)?)?,
                    }
                    Ok(None)
                },
            );
        }
    }
    let p = ByRef(Box::new(I));
    for (name, params, result) in [
        ("Internal_Create", vec![], I),
        ("Internal_Destroy", vec![I], Void),
        (
            "Internal_BindScriptingObject_Injected",
            vec![I, TypeSig::Class(ty.token)],
            Void,
        ),
        ("get_Root_Injected", vec![I, n.clone()], Void),
        ("GetVersion_Injected", vec![I], I4),
        ("Create", vec![I, p.clone(), p.clone()], I),
        ("Destroy", vec![I], Void),
        ("get_Count_Injected", vec![I], I4),
        ("SetDirty_Injected", vec![I], Void),
        ("Exists_Injected", vec![I, n.clone()], Bool),
        ("SetSortIndex_Injected", vec![I, n.clone(), I4], Void),
        ("GetSortIndex_Injected", vec![I, n.clone()], I4),
        (
            "TryGetSortIndex_Injected",
            vec![I, n.clone(), ByRef(Box::new(I4))],
            Bool,
        ),
        (
            "DoesChildrenNeedsSorting_Injected",
            vec![I, n.clone()],
            Bool,
        ),
        ("SetChildrenNeedsSorting_Injected", vec![I, n.clone()], Void),
        ("SortChildren_Injected", vec![I, n.clone(), Bool], Void),
        ("SortChildren_Injected", vec![I, n.clone()], Void),
        ("SortChildrenRecursive_Injected", vec![I, n.clone()], Void),
        ("GetDepth_Injected", vec![I, n.clone()], I4),
        ("EnumerateChildrenPtr_Injected", vec![I, n.clone()], I),
        ("GetParent_Injected", vec![I, n.clone(), n.clone()], Void),
        ("GetChild_Injected", vec![I, n.clone(), I4, n.clone()], Void),
        (
            "GetNextSibling_Injected",
            vec![I, n.clone(), n.clone()],
            Void,
        ),
        ("GetChildIndex_Injected", vec![I, n.clone()], I4),
        ("GetChildrenCount_Injected", vec![I, n.clone()], I4),
        ("GetChildrenCountRecursive_Injected", vec![I, n.clone()], I4),
        ("Reserve_Injected", vec![I, I4], Void),
        ("ReserveChildren_Injected", vec![I, n.clone(), I4], Void),
        ("AddNode_Injected", vec![I, n.clone(), n.clone()], Void),
        ("SetParent_Injected", vec![I, n.clone(), n.clone()], Bool),
        (
            "SetNodeParentAt_Injected",
            vec![I, n.clone(), n.clone(), I4],
            Void,
        ),
        (
            "SetNodeParent_Injected",
            vec![I, n.clone(), n.clone()],
            Void,
        ),
        ("Detach_Injected", vec![I, n.clone()], Void),
        ("DetachChildren_Injected", vec![I, n.clone()], Void),
        ("Remove_Injected", vec![I, n.clone()], Bool),
        ("RemoveChildren_Injected", vec![I, n.clone()], Void),
        ("Clear_Injected", vec![I], Void),
    ] {
        if !split_owner
            && (name.starts_with("Internal_")
                || matches!(name, "get_Root_Injected" | "GetVersion_Injected"))
        {
            continue;
        }
        if name == "EnumerateChildrenPtr_Injected" && control.is_none() {
            continue;
        }
        if !vm
            .find_method(asm, OWNER, name, params.len())
            .and_then(|m| vm.assembly(asm)?.method(m.token))
            .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &params, &result))
            || vm.has_any_binding(OWNER, name, params.len(), true)
        {
            continue;
        }
        let keys = params
            .iter()
            .map(|v| match v {
                I => "System.IntPtr",
                I4 => "System.Int32",
                Bool => "System.Boolean",
                ByRef(t) if t.as_ref() == &I4 => "System.Int32&",
                TypeSig::Class(_) => OWNER,
                x if x == &p => "System.IntPtr&",
                _ => "Unity.Hierarchy.HierarchyNode&",
            })
            .collect::<Vec<_>>();
        let trees = trees.clone();
        let node = node.clone();
        vm.bind(MethodKey::new(OWNER, name, &keys, true), move |vm, a| {
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let id = if name == "Internal_Create" {
                0
            } else {
                a[0].as_native_int()? as usize
            };
            if matches!(name, "Create" | "Internal_Create") {
                // Root and version pointers are retained and dereferenced by
                // managed code. Keep their addresses stable across reallocations.
                let ptr = vm.allocate_domain_storage(24, 8)?;
                let init = (|| -> R<()> {
                    vm.write_native(ptr, &Key::ROOT.bytes())?;
                    vm.write_native(ptr + 8, &0i32.to_le_bytes())?;
                    if split_owner {
                        return Ok(());
                    }
                    put(vm, &a[1], Value::NativeInt(ptr as isize))?;
                    put(vm, &a[2], Value::NativeInt((ptr + 8) as isize))
                })();
                if let Err(err) = init {
                    vm.release_domain_storage(ptr)?;
                    return Err(err);
                }
                store.insert(ptr, Tree::new(id as isize));
                return Ok(Some(Value::NativeInt(ptr as isize)));
            }
            if matches!(name, "Destroy" | "Internal_Destroy") {
                if let Some(mut tree) = store.remove(&id) {
                    drop(store);
                    let mut failure = None;
                    for handler in tree.handlers.drain(..) {
                        if let Err(err) = handler.dispose(vm, asm) {
                            failure = Some(err);
                        }
                    }
                    tree.commands.release(vm)?;
                    tree.release_properties(vm)?;
                    vm.release_domain_storage(id)?;
                    if tree.owner != 0 {
                        vm.free_gc_handle(tree.owner)?;
                    }
                    if let Some(err) = failure {
                        return Err(err);
                    }
                }
                return Ok(None);
            }
            let tree = store
                .get_mut(&id)
                .ok_or_else(|| host("hierarchy disposed"))?;
            match name {
                // 0x11a4d10 retains an unpinned strong scripting handle.
                "Internal_BindScriptingObject_Injected" => {
                    let next = if a[1].is_null() {
                        0
                    } else {
                        vm.create_rooted_gc_handle(a[1].as_object()?)?
                    };
                    let old = std::mem::replace(&mut tree.owner, next);
                    if old != 0 {
                        vm.free_gc_handle(old)?;
                    }
                    return Ok(None);
                }
                "get_Root_Injected" => {
                    let root = vm.native_value_from_image(&node, &Key::ROOT.bytes())?;
                    put(vm, &a[1], root)?;
                    return Ok(None);
                }
                "GetVersion_Injected" => return Ok(Some(Value::I32(tree.version))),
                _ => {}
            }
            let version = tree.version;
            let key = if matches!(
                name,
                "get_Count_Injected" | "Clear_Injected" | "Reserve_Injected" | "SetDirty_Injected"
            ) {
                Key::ROOT
            } else {
                Key::read(vm, &node, &a[1])?
            };
            let mut out = None;
            let result = match name {
                "get_Count_Injected" => Some(Value::I32(tree.count() as i32)),
                // 6000.7 0x1aa925e invalidates iterators and flattened views
                // even when child membership and ordering have not changed.
                "SetDirty_Injected" => {
                    tree.commands.dirty = true;
                    tree.changed();
                    None
                }
                "Exists_Injected" => Some(Value::I32(i32::from(tree.get(key).is_some()))),
                "EnumerateChildrenPtr_Injected" => {
                    tree.require(key).map_err(|_| bulk::argument("node"))?;
                    Some(tree.edit(key).children_ptr(vm, version, control.unwrap())?)
                }
                "SetSortIndex_Injected" => {
                    tree.set_sort_index(key, a[2].as_i32()?)?;
                    None
                }
                "GetSortIndex_Injected" => Some(Value::I32(tree.require(key)?.sort_index)),
                "TryGetSortIndex_Injected" => {
                    let index = tree.get(key).map(|node| node.sort_index);
                    put(vm, &a[2], Value::I32(index.unwrap_or(0)))?;
                    Some(Value::I32(i32::from(index.is_some())))
                }
                "SetChildrenNeedsSorting_Injected" => {
                    tree.require(key)?;
                    tree.edit(key).children_dirty = true;
                    None
                }
                "DoesChildrenNeedsSorting_Injected" => {
                    Some(Value::I32(i32::from(tree.require(key)?.children_dirty)))
                }
                "SortChildren_Injected" | "SortChildrenRecursive_Injected" => {
                    let recursive = name == "SortChildrenRecursive_Injected"
                        || (a.len() == 3 && a[2].as_i32()? != 0);
                    tree.sort(key, recursive)?;
                    None
                }
                "GetDepth_Injected" => Some(Value::I32(tree.depth(key)?)),
                "GetChildrenCount_Injected" => {
                    Some(Value::I32(tree.require(key)?.children.len() as i32))
                }
                "GetChildrenCountRecursive_Injected" => {
                    Some(Value::I32(tree.descendant_count(key)? as i32))
                }
                "GetChildIndex_Injected" => {
                    Some(Value::I32(tree.place(key)?.map_or(-1, |(_, i)| i as i32)))
                }
                "Reserve_Injected" | "ReserveChildren_Injected" => {
                    let cap = usize::try_from(a.last().unwrap().as_i32()?)
                        .map_err(|_| host("negative hierarchy capacity"))?;
                    if name == "Reserve_Injected" {
                        tree.nodes
                            .try_reserve(cap.saturating_sub(tree.nodes.len()))
                            .map_err(|_| host("hierarchy capacity"))?;
                    } else {
                        tree.require(key)?;
                        tree.edit(key).reserve_children(vm, cap)?;
                    }
                    None
                }
                "GetParent_Injected" => {
                    out = Some(tree.require(key)?.parent);
                    None
                }
                "GetChild_Injected" => {
                    let idx = a[2].as_i32()? as usize;
                    out = Some(
                        *tree
                            .require(key)?
                            .children
                            .get(idx)
                            .ok_or_else(|| host("hierarchy child index out of range"))?,
                    );
                    None
                }
                "GetNextSibling_Injected" => {
                    out = Some(
                        tree.place(key)?
                            .and_then(|(p, i)| tree.get(p)?.children.get(i + 1).copied())
                            .unwrap_or_default(),
                    );
                    None
                }
                "AddNode_Injected" => {
                    out = Some(tree.add(key)?);
                    None
                }
                "SetNodeParentAt_Injected" => {
                    let parent = Key::read(vm, &node, &a[2])?;
                    tree.reparent_at(&[key], parent, a[3].as_i32()?, false)?;
                    None
                }
                "SetParent_Injected" | "SetNodeParent_Injected" => {
                    let parent = Key::read(vm, &node, &a[2])?;
                    if name == "SetParent_Injected" {
                        Some(Value::I32(i32::from(tree.parent(key, parent).is_ok())))
                    } else {
                        tree.parent(key, parent)?;
                        None
                    }
                }
                "Detach_Injected" => {
                    tree.parent(key, Key::default())?;
                    None
                }
                "DetachChildren_Injected" => {
                    tree.require(key)?;
                    let children = std::mem::take(&mut tree.edit(key).children);
                    if !children.is_empty() {
                        for c in children {
                            tree.edit(c).parent = Key::default()
                        }
                        tree.changed();
                    }
                    None
                }
                "Remove_Injected" => Some(Value::I32(i32::from(tree.remove(key)?))),
                "RemoveChildren_Injected" => {
                    tree.require(key)?;
                    let children = std::mem::take(&mut tree.edit(key).children);
                    tree.discard(children);
                    None
                }
                "Clear_Injected" => {
                    let mut live = Vec::new();
                    for (i, (generation, slot)) in tree.nodes.iter().enumerate().skip(1) {
                        if let Some(node) = slot
                            && (node.parent == Key::ROOT || node.parent == Key::default())
                        {
                            live.push(Key {
                                id: (i + 1) as i32,
                                generation: *generation,
                            })
                        }
                    }
                    tree.edit(Key::ROOT).children.clear();
                    tree.discard(live);
                    None
                }
                _ => unreachable!(),
            };
            for ptr in tree.retired.drain(..) {
                vm.release_domain_storage(ptr)?;
            }
            if version != tree.version {
                vm.write_native(id + 8, &tree.version.to_le_bytes())?;
            }
            if let Some(k) = out {
                let v = vm.native_value_from_image(&node, &k.bytes())?;
                put(vm, a.last().unwrap(), v)?;
            }
            Ok(result)
        })
    }
}

#[test]
fn hierarchy_edges_and_handles() {
    let mut t = Tree::new(0);
    let a = t.add(Key::ROOT).unwrap();
    let b = t.add(Key::ROOT).unwrap();
    let c = t.add(b).unwrap();
    assert_eq!(t.depth(Key::ROOT).unwrap(), -1);
    assert_eq!(t.depth(c).unwrap(), 1);
    assert_eq!(t.count(), 3);
    assert!(t.parent(b, c).is_err());
    assert_eq!(t.place(b).unwrap(), Some((Key::ROOT, 1)));
    t.parent(b, a).unwrap();
    assert_eq!(t.depth(c).unwrap(), 2);
    assert_eq!(t.descendant_count(a).unwrap(), 2);
    assert!(t.remove(b).unwrap());
    assert!(t.get(c).is_none());
    let d = t.add(a).unwrap();
    assert!(t.get(b).is_none() && t.get(c).is_none());
    assert!(d.generation > 1);
    assert_eq!(t.count(), 2);
}

#[test]
#[ignore = "original Linux Mono Unity 6 core and hierarchy modules"]
fn original_hierarchy_tree() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.HierarchyModule",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.HierarchyCoreModule.dll"))?)?;
    let engine = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &engine);
    let ty = vm.find_type(asm, OWNER)?;
    let obj = vm.new_object(&ty)?;
    let _owner = vm.root(obj)?;
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, OWNER, name, args.len())?;
        let mut a = vec![Value::Object(obj)];
        a.extend_from_slice(args);
        vm.invoke(m, &a)
    };
    invoke(&mut vm, ".ctor", &[])?;
    let root = invoke(&mut vm, "get_Root", &[])?.unwrap();
    let node = vm.find_type(asm, NODE)?;
    assert_eq!(Key::read(&mut vm, &node, &root)?, Key::ROOT);
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
    let root_args = std::slice::from_ref(&root);
    let child = invoke(&mut vm, "Add", root_args)?.unwrap();
    let first = vm.box_value(child.clone(), &node)?.as_object()?;
    let _held = vm.root(first)?;
    let arg = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(first));
    let args = std::slice::from_ref(&arg);
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(1)));
    assert_eq!(invoke(&mut vm, "GetDepth", args)?, Some(Value::I32(0)));
    assert_eq!(
        invoke(&mut vm, "GetChild", &[root.clone(), Value::I32(0)])?,
        Some(child)
    );
    let grandchild = invoke(&mut vm, "Add", args)?.unwrap();
    let next = vm.box_value(grandchild, &node)?.as_object()?;
    let _held_next = vm.root(next)?;
    let next = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(next));
    let read = |vm: &mut Runtime, method: &str, input: &Value| -> anyhow::Result<String> {
        let value = invoke(vm, method, std::slice::from_ref(input))?.unwrap();
        Ok(String::from_utf16(&vm.string_value(&value)?)?)
    };
    if version == "2023.2.22f1" {
        children::exercise(&mut vm, &ty, obj, &next)?;
        flattened::exercise(&mut vm, &ty, obj, &root, &arg, &next)?;
        let before = invoke(&mut vm, "get_Version", &[])?.unwrap().as_i32()?;
        let text = Value::Object(vm.string("子")?);
        for step in 1..=2 {
            assert_eq!(
                invoke(&mut vm, "SetName", &[arg.clone(), text.clone()])?,
                Some(Value::I32(1))
            );
            assert_eq!(read(&mut vm, "GetName", &arg)?, "子");
            assert_eq!(
                invoke(&mut vm, "get_Version", &[])?,
                Some(Value::I32(before + step))
            );
        }
        assert_eq!(invoke(&mut vm, "Remove", args)?, Some(Value::I32(1)));
        assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
        invoke(&mut vm, "Dispose", &[])?;
        assert_eq!(invoke(&mut vm, "get_IsCreated", &[])?, Some(Value::I32(0)));
        return Ok(());
    }
    children::exercise(&mut vm, &ty, obj, &next)?;
    flattened::exercise(&mut vm, &ty, obj, &root, &arg, &next)?;
    properties::exercise(&mut vm, &ty, obj, &arg, &next)?;
    assert_eq!(read(&mut vm, "GetPath", &root)?, "/");
    assert_eq!(read(&mut vm, "GetName", &arg)?, "");
    raw_names::exercise(&mut vm, &ty, obj, &arg, &root, "")?;
    assert_eq!(read(&mut vm, "GetPath", &next)?, "//");
    let setter = vm.find_method(asm, OWNER, "SetName", 2)?;
    if vm
        .assembly(asm)?
        .method(setter.token)?
        .signature
        .return_type
        == TypeSig::Void
    {
        for (key, label) in [(&arg, "親"), (&next, "子🌙"), (&arg, "変更")] {
            let text = Value::Object(vm.string(label)?);
            invoke(&mut vm, "SetName", &[key.clone(), text])?;
            assert_eq!(read(&mut vm, "GetName", key)?, label);
            raw_names::exercise(&mut vm, &ty, obj, key, &root, label)?;
        }
        assert_eq!(read(&mut vm, "GetPath", &next)?, "/変更/子🌙");
    }
    assert_eq!(
        invoke(&mut vm, "GetChildrenCountRecursive", root_args)?,
        Some(Value::I32(2))
    );
    assert_eq!(invoke(&mut vm, "Remove", args)?, Some(Value::I32(1)));
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
    assert_eq!(invoke(&mut vm, "Exists", args)?, Some(Value::I32(0)));
    invoke(&mut vm, "Reserve", &[Value::I32(32)])?;
    invoke(&mut vm, "ReserveChildren", &[root.clone(), Value::I32(8)])?;
    let left = invoke(&mut vm, "Add", root_args)?.unwrap();
    let right = invoke(&mut vm, "Add", root_args)?.unwrap();
    assert_eq!(invoke(&mut vm, "Exists", args)?, Some(Value::I32(0)));
    let l = vm.box_value(left.clone(), &node)?.as_object()?;
    let _held_l = vm.root(l)?;
    let r = vm.box_value(right.clone(), &node)?.as_object()?;
    let _held_r = vm.root(r)?;
    let l = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(l));
    let r = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(r));
    let largs = std::slice::from_ref(&l);
    let rargs = std::slice::from_ref(&r);
    assert_eq!(invoke(&mut vm, "GetNextSibling", largs)?, Some(right));
    assert_eq!(
        invoke(&mut vm, "GetChildIndex", rargs)?,
        Some(Value::I32(1))
    );
    invoke(&mut vm, "SetSortIndex", &[r.clone(), Value::I32(-10)])?;
    assert_eq!(
        invoke(&mut vm, "GetSortIndex", rargs)?,
        Some(Value::I32(-10))
    );
    assert_eq!(
        invoke(&mut vm, "GetChildIndex", rargs)?,
        Some(Value::I32(1))
    );
    assert_eq!(
        invoke(&mut vm, "DoesChildrenNeedsSorting", root_args)?,
        Some(Value::I32(1))
    );
    if vm.find_method(asm, OWNER, "TryGetSortIndex", 2).is_ok() {
        let int = vm.builtin("System.Int32");
        let slot = vm.box_value(Value::I32(37), &int)?.as_object()?;
        let _held = vm.root(slot)?;
        let addr = crysirror_dotnet::clr::value::ManagedByRef::Boxed(slot);
        for (k, ok, index) in [(&r, 1, -10), (&arg, 0, 0)] {
            assert_eq!(
                invoke(
                    &mut vm,
                    "TryGetSortIndex",
                    &[k.clone(), Value::ByRef(addr.clone())]
                )?,
                Some(Value::I32(ok))
            );
            assert_eq!(vm.read_byref(&addr)?, Value::I32(index));
        }
    }
    // 6000.6 retains an obsolete two-argument public overload whose
    // entire IL body is ldnull; throw. Check the actual native ABI.
    if vm
        .find_method(asm, OWNER, "SortChildren_Injected", 3)
        .is_ok()
    {
        invoke(&mut vm, "SortChildren", &[root.clone(), Value::I32(0)])?;
    } else {
        invoke(&mut vm, "SortChildren", root_args)?;
        invoke(&mut vm, "SetChildrenNeedsSorting", root_args)?;
        assert_eq!(
            invoke(&mut vm, "DoesChildrenNeedsSorting", root_args)?,
            Some(Value::I32(1))
        );
        invoke(&mut vm, "SortChildrenRecursive", root_args)?;
    }
    assert_eq!(
        invoke(&mut vm, "DoesChildrenNeedsSorting", root_args)?,
        Some(Value::I32(0))
    );
    assert_eq!(
        invoke(&mut vm, "GetChildIndex", rargs)?,
        Some(Value::I32(0))
    );
    assert_eq!(
        invoke(&mut vm, "GetNextSibling", rargs)?,
        Some(left.clone())
    );
    invoke(&mut vm, "SetParent", &[r.clone(), l.clone()])?;
    assert_eq!(
        invoke(&mut vm, "GetChildrenCount", largs)?,
        Some(Value::I32(1))
    );
    assert_eq!(invoke(&mut vm, "GetParent", rargs)?, Some(left));
    if vm.find_method(asm, OWNER, "Detach", 1).is_ok() {
        invoke(&mut vm, "Detach", rargs)?;
        assert_eq!(
            invoke(&mut vm, "GetChildrenCount", largs)?,
            Some(Value::I32(0))
        );
        invoke(&mut vm, "SetParent", &[r.clone(), l.clone()])?;
        invoke(&mut vm, "DetachChildren", largs)?;
        assert_eq!(
            invoke(&mut vm, "GetChildrenCount", largs)?,
            Some(Value::I32(0))
        );
        invoke(&mut vm, "SetParent", &[r.clone(), l.clone()])?;
    }
    invoke(&mut vm, "RemoveChildren", largs)?;
    assert_eq!(invoke(&mut vm, "Exists", rargs)?, Some(Value::I32(0)));
    invoke(&mut vm, "Clear", &[])?;
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
    bulk::exercise(&mut vm, &ty, obj, &root, &node)?;
    invoke(&mut vm, "Dispose", &[])?;
    Ok(())
}
