// SPDX-License-Identifier: MPL-2.0
//! Indexed reparenting. Linux 6000.7: 0x1a9cbc0 (single), 0x1aab8a0
//! (batch), 0x1aa08b0 (splice). The batch index is checked before unlink
//! and clamped to the remaining length on insertion.
use super::bulk::{argument, span};
use super::*;
use std::collections::HashSet;

impl Tree {
    pub(super) fn reparent_at(
        &mut self,
        keys: &[Key],
        parent: Key,
        index: i32,
        batch: bool,
    ) -> R<()> {
        let target = self.get(parent).ok_or_else(|| argument("parent"))?;
        let same = !batch && self.get(keys[0]).is_some_and(|n| n.parent == parent);
        let index = usize::try_from(index).map_err(|_| argument("index"))?;
        if index > target.children.len() || (same && index == target.children.len()) {
            return Err(argument("index"));
        }
        if same && target.children[index] == keys[0] {
            return Ok(());
        }
        // Validate before editing, including the ancestor chain. Never
        // create multiple edges to the same node for a repeated input.
        let mut moving = HashSet::new();
        let mut ordered = Vec::new();
        let mut sources = HashSet::new();
        for &k in keys {
            if k == Key::ROOT || k == parent || k == Key::default() {
                if batch {
                    continue;
                }
                return Err(argument("node"));
            }
            let n = self.get(k).ok_or_else(|| argument("node"))?;
            if moving.insert(k) {
                ordered.push(k);
                if n.parent != Key::default() {
                    sources.insert(n.parent);
                }
            }
        }
        if ordered.is_empty() {
            return Ok(());
        }
        let mut ancestor = parent;
        while ancestor != Key::default() {
            if moving.contains(&ancestor) {
                return Err(argument("hierarchy cycle"));
            }
            ancestor = self.require(ancestor)?.parent;
        }
        for source in sources {
            self.edit(source).children.retain(|k| !moving.contains(k));
        }
        for &key in &ordered {
            self.edit(key).parent = parent;
        }
        let target = self.edit(parent);
        let at = index.min(target.children.len());
        target.children.splice(at..at, ordered);
        target.note_growth();
        target.children_dirty = true;
        self.changed();
        Ok(())
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    owner: &TypeHandle,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
) {
    use TypeSig::{ByRef, I, I4, ValueType, Void};
    let asm = owner.assembly;
    let n = ByRef(Box::new(ValueType(node.token)));
    let name = "SetNodesParentAt_Injected";
    let Ok(method) = vm.find_method(asm, OWNER, name, 4) else {
        return;
    };
    let Ok(def) = vm.assembly(asm).and_then(|a| a.method(method.token)) else {
        return;
    };
    let Some(sig) = def.signature.params.get(1).cloned() else {
        return;
    };
    if def.owner != owner.token
        || !mono6::matches_call(def, &[I, sig.clone(), n, I4], &Void)
        || vm.has_any_binding(OWNER, name, 4, true)
    {
        return;
    }
    let Some((_, wrapper)) = managed_utf16::parameter(vm, asm, &sig) else {
        return;
    };
    let trees = trees.clone();
    let node = node.clone();
    let params = [
        "System.IntPtr",
        "UnityEngine.Bindings.ManagedSpanWrapper&",
        "Unity.Hierarchy.HierarchyNode&",
        "System.Int32",
    ];
    vm.bind(MethodKey::new(OWNER, name, &params, true), move |vm, a| {
        let id = a[0].as_native_int()? as usize;
        let (from, count) = span(vm, &a[1], &wrapper, 8)?;
        let parent = Key::read(vm, &node, &a[2])?;
        let mut keys = Vec::with_capacity(count);
        if count != 0 {
            for row in vm.read_native(from, count * 8)?.chunks_exact(8) {
                keys.push(Key {
                    id: i32::from_le_bytes(row[..4].try_into().unwrap()),
                    generation: i32::from_le_bytes(row[4..].try_into().unwrap()),
                });
            }
        }
        let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
        let tree = store
            .get_mut(&id)
            .ok_or_else(|| host("hierarchy disposed"))?;
        let version = tree.version;
        tree.reparent_at(&keys, parent, a[3].as_i32()?, true)?;
        if tree.version != version {
            vm.write_native(id + 8, &tree.version.to_le_bytes())?;
        }
        Ok(None)
    });
}
