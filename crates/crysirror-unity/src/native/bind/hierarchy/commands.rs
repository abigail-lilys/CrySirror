// SPDX-License-Identifier: MPL-2.0
//! 6000.7 Linux, 1aae5f0: the wrappers point at a single command stream
//! at hierarchy+0x88. Read/write/previous positions are byte offsets into
//! 16-byte records. Node IDs are allocated on enqueue (1aae7f1), while
//! existence, edges and property values change on execution (1a8da30).
use super::bulk::argument;
use super::*;
use std::{collections::VecDeque, time::Instant};

const LIST: &str = "Unity.Hierarchy.HierarchyCommandList";
enum Op {
    Reserve(usize),
    Add(Key, Key, i32),
    Batch(Vec<Key>, Key, i32),
    Property(Key, i32, Option<Vec<u8>>, bool),
    Children(Key, bool),
    Remove(Key),
    Parent(Key, Key, Option<i32>),
    SortIndex(Key, i32),
    Sort(Key, bool),
    NeedsSort(Key),
    Name(Key, String),
}
struct Entry {
    size: usize,
    op: Op,
}
pub(super) struct Queue {
    pub(super) handles: HashMap<usize, isize>,
    kinds: HashMap<usize, i32>,
    entries: VecDeque<Entry>,
    // Scans use byte offsets, including the most recently executed stream.
    added: Vec<(usize, Key)>,
    capacity: usize,
    read: usize,
    write: usize,
    last: usize,
    packed: bool,
    pub(super) dirty: bool,
    executing: bool,
    stage: i32,
}
impl Queue {
    pub(super) fn new() -> Self {
        Self {
            handles: HashMap::new(),
            kinds: HashMap::new(),
            entries: VecDeque::new(),
            added: Vec::new(),
            capacity: 65536,
            read: 0,
            write: 0,
            last: 0,
            packed: false,
            dirty: false,
            executing: false,
            stage: 0,
        }
    }
    pub(super) fn release(&mut self, vm: &mut Runtime) -> R<()> {
        for (ptr, handle) in self.handles.drain() {
            if handle != 0 {
                vm.free_gc_handle(handle)?;
            }
            vm.release_domain_storage(ptr)?;
        }
        Ok(())
    }
    fn reserve(&mut self, bytes: usize) -> R<()> {
        if bytes > self.capacity {
            self.capacity = bytes
                .checked_next_power_of_two()
                .filter(|n| *n <= i32::MAX as usize)
                .ok_or_else(|| argument("capacity"))?;
        }
        Ok(())
    }
    fn push(&mut self, size: usize, op: Op) -> R<()> {
        // 2023.2 0x11aae90..0x11ab79a: 1-byte opcode followed by packed
        // operands. 0x11a3710 prefixes strings with an i32 byte count
        // including the terminator. Property strings already carry the NUL.
        let size = if self.packed {
            match &op {
                Op::Reserve(_) => 5,
                Op::Add(..) | Op::Parent(_, _, None) => 17,
                Op::Batch(keys, ..) => 13 + keys.len() * 8,
                Op::Remove(_) | Op::Children(..) => 9,
                Op::SortIndex(..) | Op::Property(_, _, None, _) => 13,
                Op::Sort(..) => 10,
                Op::Property(_, _, Some(bytes), _) => 17 + bytes.len(),
                Op::Name(_, text) => 14 + text.len(),
                Op::Parent(_, _, Some(_)) | Op::NeedsSort(_) => {
                    return Err(argument("unsupported packed operation"));
                }
            }
        } else {
            size
        };
        let end = self
            .write
            .checked_add(size)
            .ok_or_else(|| argument("capacity"))?;
        self.reserve(end)?;
        self.entries
            .try_reserve(1)
            .map_err(|_| host("Hierarchy command allocation"))?;
        if self.write == 0 {
            self.added.clear();
        }
        match &op {
            Op::Add(k, ..) => self.added.push((self.write, *k)),
            Op::Batch(keys, ..) => self.added.extend(keys.iter().map(|k| (self.write, *k))),
            _ => {}
        }
        self.entries.push_back(Entry { size, op });
        self.write = end;
        Ok(())
    }
    fn reset(&mut self) {
        self.last = self.write;
        self.read = 0;
        self.write = 0;
    }
}

impl Tree {
    fn cancel_key(&mut self, key: Key) {
        self.free.push(key.id as usize - 1);
        self.pending -= 1;
    }
    fn clear_commands(&mut self) {
        while let Some(entry) = self.commands.entries.pop_front() {
            match entry.op {
                Op::Add(k, ..) => self.cancel_key(k),
                Op::Batch(keys, ..) => {
                    for k in keys {
                        self.cancel_key(k);
                    }
                }
                _ => {}
            }
        }
        self.commands.reset();
    }
    fn queue_add(&mut self, parent: Key, kind: i32) -> R<Key> {
        let key = self.reserve_key()?;
        let size = if parent == Key::default() { 48 } else { 64 };
        if let Err(err) = self.commands.push(size, Op::Add(key, parent, kind)) {
            self.cancel_key(key);
            return Err(err);
        }
        Ok(key)
    }
    fn queue_batch(
        &mut self,
        vm: &mut Runtime,
        parent: Key,
        dst: usize,
        count: usize,
        kind: i32,
    ) -> R<()> {
        if count == 0 {
            return Ok(());
        }
        if parent == Key::default() {
            return Err(argument("parent"));
        }
        let mut keys = Vec::new();
        keys.try_reserve(count)
            .map_err(|_| host("hierarchy batch"))?;
        let result = (|| -> R<()> {
            for _ in 0..count {
                keys.push(self.reserve_key()?);
            }
            let bytes: Vec<u8> = keys.iter().flat_map(|k| k.bytes()).collect();
            vm.write_native(dst, &bytes)?;
            self.commands.push(
                64 + bytes.len().next_multiple_of(16),
                Op::Batch(keys.clone(), parent, kind),
            )
        })();
        if result.is_err() {
            for k in keys {
                self.cancel_key(k);
            }
        }
        result
    }
    fn apply_command(&mut self, vm: &mut Runtime, op: Op) -> R<()> {
        match op {
            Op::Property(k, id, bytes, string) => {
                self.deferred_property(vm, k, id, bytes, string)?
            }
            Op::Batch(keys, parent, kind) => {
                if let Err(err) = self.require(parent) {
                    for k in keys {
                        self.cancel_key(k);
                    }
                    return Err(err);
                }
                for k in keys {
                    self.insert(k, parent)?;
                    self.edit(k).kind = kind;
                }
            }
            Op::Add(key, parent, kind) => {
                if let Err(err) = self.insert(key, parent) {
                    self.cancel_key(key);
                    return Err(err);
                }
                self.edit(key).kind = kind;
            }
            Op::Reserve(count) => {
                self.nodes
                    .try_reserve(count.saturating_sub(self.nodes.len()))
                    .map_err(|_| host("Hierarchy reserve"))?;
            }
            Op::Parent(k, p, Some(index)) => self.reparent_at(&[k], p, index, false)?,
            Op::Parent(k, p, None) => self.parent(k, p)?,
            Op::Remove(k) => {
                self.remove(k)?;
            }
            Op::Children(k, remove) => {
                self.require(k)?;
                let children = std::mem::take(&mut self.edit(k).children);
                if remove {
                    self.discard(children);
                } else if !children.is_empty() {
                    for c in children {
                        self.edit(c).parent = Key::default();
                    }
                    self.changed();
                }
            }
            Op::Name(k, text) => {
                if self.require(k)?.name != text {
                    let node = self.edit(k);
                    node.name = text;
                    if let Some(ptr) = node.raw_name.take() {
                        self.retired.push(ptr);
                    }
                }
            }
            Op::SortIndex(k, i) => self.set_sort_index(k, i)?,
            Op::Sort(k, recursive) => self.sort(k, recursive)?,
            Op::NeedsSort(k) => {
                self.require(k)?;
                self.edit(k).children_dirty = true;
            }
        }
        Ok(())
    }
    // Without custom handlers, begin/end stages are traversed in the same
    // call. Stage 2 survives only when more commands remain (1aa04a0).
    fn execute_commands(&mut self, vm: &mut Runtime, update: bool, ms: Option<f64>) -> R<bool> {
        if update {
            self.commands.dirty = false;
        }
        let start = Instant::now();
        while let Some(entry) = self.commands.entries.pop_front() {
            self.commands.read += entry.size;
            let result = self.apply_command(vm, entry.op);
            let more = !self.commands.entries.is_empty();
            if !more {
                self.commands.reset();
            }
            if update {
                self.commands.executing = more;
            }
            result?;
            if more && ms.is_some_and(|limit| !(start.elapsed().as_secs_f64() * 1000. < limit)) {
                return Ok(true);
            }
        }
        if update {
            self.commands.executing = false;
        }
        Ok(false)
    }
}

fn budget(n: &str, a: &[Value]) -> R<Option<f64>> {
    if n.contains("Timed") {
        Ok(Some(a[1].as_f64()?))
    } else if n.contains("Incremental") {
        Ok(Some(0.))
    } else {
        Ok(None)
    }
}

fn publish(vm: &mut Runtime, id: usize, t: &mut Tree, version: i32) -> R<()> {
    for ptr in t.retired.drain(..) {
        vm.release_domain_storage(ptr)?;
    }
    if t.version != version {
        vm.write_native(id + 8, &t.version.to_le_bytes())?;
    }
    Ok(())
}

// Linux 6000.7 Update / UpdateIncremental 1aa9290 / 1aa04a0.
// Stage 1 can enqueue into this very stream, and stage 3 observes the
// finished tree. A suspended stage 2 resumes without a second begin.
fn update_handlers(
    vm: &mut Runtime,
    asm: usize,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    id: usize,
    ms: Option<f64>,
) -> R<bool> {
    let lock = || trees.lock().map_err(|_| host("hierarchy lock"));
    let begin = {
        let mut store = lock()?;
        let t = store.get_mut(&id).ok_or_else(|| argument("hierarchy"))?;
        let q = &mut t.commands;
        match q.stage {
            0 if q.write == q.read && !q.dirty => return Ok(false),
            0 => {
                q.dirty = false;
                q.stage = 1;
                Some(t.handlers.clone())
            }
            2 => None,
            _ => return Err(argument("recursive hierarchy update")),
        }
    };
    if let Some(list) = begin {
        if let Err(err) = handlers::callbacks::stage(vm, asm, &list, true) {
            if let Some(t) = lock()?.get_mut(&id) {
                t.commands.stage = 0;
                t.commands.dirty = true;
            }
            return Err(err);
        }
    }
    let end = {
        let mut store = lock()?;
        let t = store.get_mut(&id).ok_or_else(|| argument("hierarchy"))?;
        t.commands.stage = 2;
        let prev = t.version;
        let more = t.execute_commands(vm, false, ms);
        publish(vm, id, t, prev)?;
        if more? {
            return Ok(true);
        }
        t.commands.stage = 3;
        t.handlers.clone()
    };
    let result = handlers::callbacks::stage(vm, asm, &end, false);
    if let Some(t) = lock()?.get_mut(&id) {
        t.commands.stage = 0;
    }
    result?;
    Ok(false)
}

pub(super) fn install(
    vm: &mut Runtime,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    arrays: Option<&super::super::mesh::ArrayCapsule>,
    split_owner: bool,
) {
    // These handlers consume the actual injected ABI. Leave the managed
    // wrappers in place to marshal Hierarchy, strings, and node spans.
    let asm = node.assembly;
    if vm.find_type(asm, LIST).is_err() {
        return;
    }
    let staged = vm
        .find_method(asm, types::BASE, "InvokeUpdateBegin", 1)
        .is_ok();
    for (name, arity) in [
        ("GetCommandList_Injected", 1),
        ("get_Updating_Injected", 1),
        ("get_UpdateNeeded_Injected", 1),
        ("get_UpdateStage_Injected", 1),
        ("Update_Injected", 1),
        ("UpdateIncremental_Injected", 1),
        ("UpdateIncrementalTimed_Injected", 2),
    ] {
        if vm.find_method(asm, OWNER, name, arity).is_err() {
            continue;
        }
        let trees = trees.clone();
        vm.bind_named(OWNER, name, arity, true, move |vm, a| {
            let id = a[0].as_native_int()? as usize;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            let t = store
                .get_mut(&id)
                .ok_or_else(|| host("disposed hierarchy"))?;
            let q = &t.commands;
            let v = match name {
                "GetCommandList_Injected" => Value::NativeInt((id + 16) as isize),
                "get_Updating_Injected" => {
                    Value::I32((q.stage != 0 || q.executing || q.read > 0) as i32)
                }
                "get_UpdateNeeded_Injected" => {
                    Value::I32((q.stage != 0 || q.executing || q.dirty || q.write != 0) as i32)
                }
                "get_UpdateStage_Injected" => Value::I32(if q.executing { 2 } else { q.stage }),
                _ if staged && !t.handlers.is_empty() => {
                    drop(store);
                    let more = update_handlers(vm, asm, &trees, id, budget(name, a)?)?;
                    return Ok((name != "Update_Injected").then_some(Value::I32(more as i32)));
                }
                _ => {
                    let version = t.version;
                    let more = t.execute_commands(vm, true, budget(name, a)?);
                    publish(vm, id, t, version)?;
                    let more = more?;
                    if name == "Update_Injected" {
                        return Ok(None);
                    }
                    Value::I32(more as i32)
                }
            };
            Ok(Some(v))
        });
    }
    let prop = vm
        .find_type(asm, "Unity.Hierarchy.HierarchyPropertyId")
        .ok();
    let span = vm
        .find_method(asm, LIST, "SetName_Injected", 3)
        .ok()
        .and_then(|m| {
            vm.assembly(asm)
                .ok()?
                .method(m.token)
                .ok()?
                .signature
                .params
                .get(2)
                .cloned()
        })
        .and_then(|sig| managed_utf16::parameter(vm, asm, &sig).map(|(_, ty)| ty));
    for (name, arity) in [
        ("Internal_Create_Injected", 2),
        ("Internal_BindScriptingObject_Injected", 2),
        ("Internal_Destroy", 1),
        ("Create_Injected", 4),
        ("Destroy", 1),
        ("get_Capacity_Injected", 1),
        ("get_Size_Injected", 1),
        ("get_IsEmpty_Injected", 1),
        ("get_IsExecuting_Injected", 1),
        ("get_ReadPosition_Injected", 1),
        ("get_LastWritePosition_Injected", 1),
        ("Clear_Injected", 1),
        ("Reserve_Injected", 2),
        ("AddNode_Injected", 3),
        ("AddNodeSpan_Injected", 3),
        ("ScanAddedNodes_Injected", 4),
        ("SetNodePropertyString_Injected", 4),
        ("SetNodePropertyRaw_Injected", 5),
        ("ClearNodeProperty_Injected", 3),
        ("AddDetached_Injected", 2),
        ("Remove_Injected", 2),
        ("RemoveChildren_Injected", 2),
        ("Detach_Injected", 2),
        ("DetachChildren_Injected", 2),
        ("SetParent_Injected", 3),
        ("SetNodeParent_Injected", 3),
        ("SetNodeParentAt_Injected", 4),
        ("SetSortIndex_Injected", 3),
        ("SortChildren_Injected", 2),
        ("SortChildren_Injected", 3),
        ("SortChildrenRecursive_Injected", 2),
        ("SetChildrenNeedsSorting_Injected", 2),
        ("SetName_Injected", 3),
        ("SetDirty_Injected", 1),
        ("Execute_Injected", 1),
        ("ExecuteIncremental_Injected", 1),
        ("ExecuteIncrementalTimed_Injected", 2),
    ] {
        if (!split_owner && name.starts_with("Internal_"))
            || vm.find_method(asm, LIST, name, arity).is_err()
            || (matches!(
                name,
                "SetName_Injected" | "AddNodeSpan_Injected" | "SetNodePropertyString_Injected"
            ) && span.is_none())
            || (name.contains("Property") && prop.is_none())
            || (name == "ScanAddedNodes_Injected" && arrays.is_none())
        {
            continue;
        }
        let trees = trees.clone();
        let node = node.clone();
        let span = span.clone();
        let arrays = arrays.cloned();
        let prop = prop.clone();
        vm.bind_named(LIST, name, arity, true, move |vm, a| {
            let ptr = a[0].as_native_int()? as usize;
            let mut store = trees.lock().map_err(|_| host("hierarchy lock"))?;
            // 2023.2 0x119efb0 constructs a separate 0xa8-byte command
            // stream per wrapper. Only the node allocator belongs to the tree.
            if name == "Internal_Create_Injected" {
                let tree = store.get_mut(&ptr).ok_or_else(|| argument("hierarchy"))?;
                let capacity =
                    usize::try_from(a[1].as_i32()?).map_err(|_| argument("initialCapacity"))?;
                let mut list = Queue::new();
                list.capacity = 0;
                list.packed = true;
                list.reserve(capacity)?;
                let id = vm.allocate_domain_storage(0xa8, 8)?;
                tree.commands.handles.insert(id, 0);
                tree.lists.insert(id, list);
                return Ok(Some(Value::NativeInt(id as isize)));
            }
            if name == "Create_Injected" {
                let tree = store
                    .get_mut(&(a[1].as_native_int()? as usize))
                    .ok_or_else(|| argument("hierarchy"))?;
                // Linux 6000.7 0x1aae653 stores the type at wrapper+16.
                // 0x1aae8c2 copies it into the record when enqueued.
                let kind = types::read(vm, node.assembly, &a[2])?;
                let capacity = usize::try_from(a[3].as_i32()?).map_err(|_| argument("capacity"))?;
                tree.commands.reserve(capacity)?;
                let id = vm.allocate_domain_storage(24, 8)?;
                tree.commands.handles.insert(id, ptr as isize);
                tree.commands.kinds.insert(id, kind);
                return Ok(Some(Value::NativeInt(id as isize)));
            }
            let Some((&id, t)) = store
                .iter_mut()
                .find(|(id, t)| **id + 16 == ptr || t.commands.handles.contains_key(&ptr))
            else {
                if matches!(name, "Destroy" | "Internal_Destroy") {
                    return Ok(None);
                }
                return Err(host("disposed hierarchy command list"));
            };
            if name == "Internal_BindScriptingObject_Injected" {
                let handle = t
                    .commands
                    .handles
                    .get_mut(&ptr)
                    .ok_or_else(|| argument("command list"))?;
                let next = if a[1].is_null() {
                    0
                } else {
                    vm.create_rooted_gc_handle(a[1].as_object()?)?
                };
                let old = std::mem::replace(handle, next);
                if old != 0 {
                    vm.free_gc_handle(old)?;
                }
                return Ok(None);
            }
            // Activate the selected stream for the whole operation, restoring
            // the tree stream even if validation or execution returns an error.
            let kind = t.commands.kinds.get(&ptr).copied().unwrap_or_default();
            let mut saved = t.lists.remove(&ptr);
            if let Some(q) = saved.as_mut() {
                std::mem::swap(&mut t.commands, q);
            }
            let result = (|| -> R<Option<Value>> {
                if name == "Internal_Destroy" {
                    t.clear_commands();
                    return Ok(None);
                }
                let q = &mut t.commands;
                let n = match name {
                    "Destroy" => {
                        q.kinds.remove(&ptr);
                        if let Some(handle) = q.handles.remove(&ptr) {
                            if handle != 0 {
                                vm.free_gc_handle(handle)?;
                            }
                            vm.release_domain_storage(ptr)?;
                        }
                        return Ok(None);
                    }
                    "get_Capacity_Injected" => q.capacity,
                    "get_Size_Injected" => q.write - q.read,
                    "get_ReadPosition_Injected" => q.read,
                    "get_LastWritePosition_Injected" => q.last,
                    "get_IsEmpty_Injected" => (q.read == q.write) as usize,
                    "get_IsExecuting_Injected" => (q.read != 0 && q.read != q.write) as usize,
                    "Clear_Injected" => {
                        t.clear_commands();
                        return Ok(None);
                    }
                    "Execute_Injected"
                    | "ExecuteIncremental_Injected"
                    | "ExecuteIncrementalTimed_Injected" => {
                        let version = t.version;
                        let more = t.execute_commands(vm, false, budget(name, a)?);
                        publish(vm, id, t, version)?;
                        let more = more?;
                        if name == "Execute_Injected" {
                            return Ok(None);
                        }
                        more as usize
                    }
                    "SetDirty_Injected" => {
                        q.dirty = true;
                        t.changed();
                        vm.write_native(id + 8, &t.version.to_le_bytes())?;
                        1
                    }
                    "Reserve_Injected" => {
                        let count =
                            usize::try_from(a[1].as_i32()?).map_err(|_| argument("count"))?;
                        if count > crate::MAX_OBJECTS {
                            return Err(argument("count"));
                        }
                        q.push(32, Op::Reserve(count))?;
                        1
                    }
                    "AddNodeSpan_Injected" => {
                        let parent = Key::read(vm, &node, &a[1])?;
                        let (dst, count) = bulk::span(vm, &a[2], span.as_ref().unwrap(), 8)?;
                        t.queue_batch(vm, parent, dst, count, kind)?;
                        1
                    }
                    "ScanAddedNodes_Injected" => {
                        let start =
                            usize::try_from(a[1].as_i32()?).map_err(|_| argument("start"))?;
                        let end = usize::try_from(a[2].as_i32()?).map_err(|_| argument("end"))?;
                        if end > q.write.max(q.last) {
                            return Err(argument("end"));
                        }
                        let words: Vec<_> = q
                            .added
                            .iter()
                            .filter(|(at, _)| *at >= start && *at < end)
                            .flat_map(|(_, k)| [k.id, k.generation])
                            .collect();
                        arrays.as_ref().unwrap().write_words(vm, &a[3], 2, &words)?;
                        return Ok(None);
                    }
                    "SetNodePropertyRaw_Injected"
                    | "SetNodePropertyString_Injected"
                    | "ClearNodeProperty_Injected" => {
                        let property = i32::from_le_bytes(
                            properties::image(vm, prop.as_ref().unwrap(), &a[1], 4)?
                                .try_into()
                                .unwrap(),
                        );
                        let key = Key::read(vm, &node, &a[2])?;
                        if key == Key::default() || key == Key::ROOT {
                            return Err(argument("node"));
                        }
                        let string = arity == 4;
                        let (size, bytes) = if string {
                            let mut b = managed_utf16::read(
                                vm,
                                &a[3],
                                span.as_ref().unwrap(),
                                i32::MAX as usize,
                            )?
                            .unwrap_or_default()
                            .into_bytes();
                            let size = 64 + b.len().next_multiple_of(16);
                            b.push(0);
                            (size, Some(b))
                        } else if arity == 5 {
                            let ptr = a[3].as_native_int()? as usize;
                            let len = a[4].as_i32()?;
                            if ptr == 0 || len <= 0 {
                                return Err(argument("value or size"));
                            }
                            let b = vm.read_native(ptr, len as usize)?;
                            (64 + b.len().next_multiple_of(16), Some(b))
                        } else {
                            (48, None)
                        };
                        q.push(size, Op::Property(key, property, bytes, string))?;
                        1
                    }
                    "AddNode_Injected" | "AddDetached_Injected" => {
                        let parent = if arity == 2 {
                            Key::default()
                        } else {
                            let k = Key::read(vm, &node, &a[1])?;
                            if k == Key::default() {
                                return Err(argument("parent"));
                            }
                            k
                        };
                        let k = t.queue_add(parent, kind)?;
                        let v = vm.native_value_from_image(&node, &k.bytes())?;
                        put(vm, &a[arity - 1], v)?;
                        1
                    }
                    _ => {
                        let k = Key::read(vm, &node, &a[1])?;
                        if k == Key::default() {
                            return Err(argument("node"));
                        }
                        let (size, op) = match name {
                            "RemoveChildren_Injected" | "DetachChildren_Injected" => {
                                (32, Op::Children(k, name == "RemoveChildren_Injected"))
                            }
                            "SortChildren_Injected" | "SortChildrenRecursive_Injected" => {
                                let recursive = arity == 3 && a[2].as_i32()? != 0
                                    || name == "SortChildrenRecursive_Injected";
                                (32, Op::Sort(k, recursive))
                            }
                            "SetChildrenNeedsSorting_Injected" => (32, Op::NeedsSort(k)),
                            _ if k == Key::ROOT => return Err(argument("node")),
                            "Remove_Injected" => (32, Op::Remove(k)),
                            "Detach_Injected" => (32, Op::Parent(k, Key::default(), None)),
                            "SetParent_Injected"
                            | "SetNodeParent_Injected"
                            | "SetNodeParentAt_Injected" => {
                                let p = Key::read(vm, &node, &a[2])?;
                                let index = a.get(3).map(Value::as_i32).transpose()?;
                                (
                                    if index.is_some() { 64 } else { 48 },
                                    Op::Parent(k, p, index),
                                )
                            }
                            "SetSortIndex_Injected" => (48, Op::SortIndex(k, a[2].as_i32()?)),
                            "SetName_Injected" => {
                                let text = managed_utf16::read(
                                    vm,
                                    &a[2],
                                    span.as_ref().unwrap(),
                                    i32::MAX as usize,
                                )?
                                .unwrap_or_default();
                                (48 + text.len().next_multiple_of(16), Op::Name(k, text))
                            }
                            _ => unreachable!(),
                        };
                        q.push(size, op)?;
                        1
                    }
                };
                Ok(Some(Value::I32(n as i32)))
            })();
            if let Some(mut q) = saved {
                std::mem::swap(&mut t.commands, &mut q);
                if name == "Internal_Destroy" {
                    if let Some(handle) = t.commands.handles.remove(&ptr) {
                        if handle != 0 {
                            vm.free_gc_handle(handle)?;
                        }
                        vm.release_domain_storage(ptr)?;
                    }
                } else {
                    t.lists.insert(ptr, q);
                }
            }
            result
        });
    }
}

#[test]
#[ignore = "original Linux Mono Unity 2023.2 or Unity 6 core and hierarchy modules"]
fn original_hierarchy_command_stream() -> anyhow::Result<()> {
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

    let list = vm.find_type(asm, LIST)?;
    let first = vm.new_object(&list)?;
    let second = vm.new_object(&list)?;
    let _a = vm.root(first)?;
    let _b = vm.root(second)?;
    let send = |vm: &mut Runtime, receiver, method: &str, args: &[Value]| {
        let m = if method == "Add" {
            let a = vm.assembly(asm)?;
            let token = *a
                .type_def(list.token)?
                .methods
                .iter()
                .find(|t| {
                    a.method(**t).is_ok_and(|m| {
                        m.name == "Add"
                            && matches!(
                                m.signature.params.as_slice(),
                                [TypeSig::ByRef(_), TypeSig::ByRef(_)]
                            )
                    })
                })
                .expect("Add(in HierarchyNode, out HierarchyNode)");
            crysirror_dotnet::clr::MethodHandle::new(asm, token)
        } else {
            vm.find_method(asm, LIST, method, args.len())?
        };
        let a = std::iter::once(Value::Object(receiver))
            .chain(args.iter().cloned())
            .collect::<Vec<_>>();
        vm.invoke(m, &a)
    };
    for handle in [first, second] {
        send(
            &mut vm,
            handle,
            ".ctor",
            &[Value::Object(obj), Value::I32(64)],
        )?;
    }
    let boolean = |b: bool| Some(Value::I32(b as i32));
    let slot = vm.default_value(&node)?;
    let boxed = vm.box_value(slot, &node)?.as_object()?;
    let _k = vm.root(boxed)?;
    let out = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(boxed));
    let args = std::slice::from_ref(&out);
    let add = [root.clone(), out.clone()];
    assert_eq!(send(&mut vm, first, "Add", &add)?, boolean(true));
    let old = Key::read(&mut vm, &node, &out)?;
    assert_ne!(old, Key::default());
    if version == "2023.2.22f1" {
        assert_eq!(send(&mut vm, first, "get_Size", &[])?, Some(Value::I32(17)));
        assert_eq!(send(&mut vm, second, "get_IsEmpty", &[])?, boolean(true));
        assert_eq!(send(&mut vm, second, "Add", &add)?, boolean(true));
        let newer = Key::read(&mut vm, &node, &out)?;
        assert_ne!(old, newer);
        let label = Value::Object(vm.string("枝")?);
        assert_eq!(
            send(&mut vm, second, "SetName", &[out.clone(), label])?,
            boolean(true)
        );
        assert_eq!(
            send(&mut vm, second, "get_Size", &[])?,
            Some(Value::I32(34))
        );
        assert_eq!(
            send(&mut vm, second, "get_Capacity", &[])?,
            Some(Value::I32(64))
        );
        assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
        send(&mut vm, first, "Execute", &[])?;
        send(&mut vm, first, "Dispose", &[])?;
        assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(1)));
        assert_eq!(send(&mut vm, second, "get_IsEmpty", &[])?, boolean(false));
        send(&mut vm, second, "Execute", &[])?;
        assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(2)));
        let actual = invoke(&mut vm, "GetName", args)?.unwrap();
        assert_eq!(String::from_utf16(&vm.string_value(&actual)?)?, "枝");
        for (i, k) in [old, newer].into_iter().enumerate() {
            let value =
                invoke(&mut vm, "GetChild", &[root.clone(), Value::I32(i as i32)])?.unwrap();
            assert_eq!(Key::read(&mut vm, &node, &value)?, k);
        }
        send(&mut vm, second, "Dispose", &[])?;
        invoke(&mut vm, "Dispose", &[])?;
        return Ok(());
    }
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
    assert_eq!(
        send(&mut vm, second, "get_Size", &[])?,
        Some(Value::I32(64))
    );
    assert_eq!(invoke(&mut vm, "get_UpdateNeeded", &[])?, boolean(true));
    send(&mut vm, second, "Clear", &[])?;
    assert_eq!(send(&mut vm, first, "get_IsEmpty", &[])?, boolean(true));
    assert_eq!(send(&mut vm, first, "Add", &add)?, boolean(true));
    assert_ne!(old, Key::read(&mut vm, &node, &out)?);
    let name = Value::Object(vm.string("枝")?);
    assert_eq!(
        send(&mut vm, second, "SetName", &[out.clone(), name])?,
        boolean(true)
    );
    assert_eq!(
        send(&mut vm, first, "get_Size", &[])?,
        Some(Value::I32(128))
    );
    assert_eq!(
        invoke(&mut vm, "UpdateIncrementalTimed", &[Value::F64(0.)])?,
        boolean(true)
    );
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(1)));
    assert_eq!(invoke(&mut vm, "get_Updating", &[])?, boolean(true));
    assert_eq!(
        send(&mut vm, second, "get_IsExecuting", &[])?,
        boolean(true)
    );
    if vm.find_method(asm, LIST, "get_ReadPosition", 0).is_ok() {
        assert_eq!(
            send(&mut vm, second, "get_ReadPosition", &[])?,
            Some(Value::I32(64))
        );
        assert_eq!(
            invoke(&mut vm, "get_UpdateStage", &[])?,
            Some(Value::I32(2))
        );
    }
    let read = |vm: &mut Runtime| -> anyhow::Result<String> {
        let name = invoke(vm, "GetName", args)?.unwrap();
        Ok(String::from_utf16(&vm.string_value(&name)?)?)
    };
    assert_eq!(read(&mut vm)?, "");
    assert_eq!(invoke(&mut vm, "UpdateIncremental", &[])?, boolean(false));
    assert_eq!(read(&mut vm)?, "枝");
    assert_eq!(invoke(&mut vm, "get_Updating", &[])?, boolean(false));
    if vm
        .find_method(asm, LIST, "get_LastWritePosition", 0)
        .is_ok()
    {
        assert_eq!(
            send(&mut vm, first, "get_LastWritePosition", &[])?,
            Some(Value::I32(128))
        );
    }
    assert_eq!(
        send(
            &mut vm,
            first,
            "SetSortIndex",
            &[out.clone(), Value::I32(7)]
        )?,
        boolean(true)
    );
    assert_eq!(
        send(&mut vm, second, "ExecuteIncremental", &[])?,
        boolean(false)
    );
    assert_eq!(invoke(&mut vm, "GetSortIndex", args)?, Some(Value::I32(7)));
    check_deferred_values(&mut vm, &ty, obj, first, &out)?;
    check_batch(&mut vm, &ty, obj, first, &out)?;
    let mut sort = root_args.to_vec();
    if vm.find_method(asm, LIST, "SortChildren", 1).is_err() {
        sort.push(Value::I32(1));
    }
    send(&mut vm, first, "SortChildren", &sort)?;
    send(&mut vm, second, "Remove", args)?;
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(1)));
    send(&mut vm, first, "Execute", &[])?;
    assert_eq!(invoke(&mut vm, "get_Count", &[])?, Some(Value::I32(0)));
    invoke(&mut vm, "Update", &[])?;
    assert_eq!(invoke(&mut vm, "get_UpdateNeeded", &[])?, boolean(false));
    if vm.find_method(asm, LIST, "SetDirty", 0).is_ok() {
        send(&mut vm, first, "SetDirty", &[])?;
        assert_eq!(invoke(&mut vm, "get_UpdateNeeded", &[])?, boolean(true));
        invoke(&mut vm, "Update", &[])?;
        assert_eq!(invoke(&mut vm, "get_UpdateNeeded", &[])?, boolean(false));
    }
    for h in [second, first] {
        send(&mut vm, h, "Dispose", &[])?;
    }
    invoke(&mut vm, "Dispose", &[])?;
    Ok(())
}

#[cfg(test)]
fn check_deferred_values(
    vm: &mut Runtime,
    tree: &TypeHandle,
    obj: crysirror_dotnet::clr::ObjectRef,
    cmd: crysirror_dotnet::clr::ObjectRef,
    k: &Value,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let asm = tree.assembly;
    let call = |vm: &mut Runtime, owner, name, args: &[Value]| {
        let m = vm.find_method(asm, owner, name, args.len())?;
        let this = if owner == LIST { cmd } else { obj };
        let values = std::iter::once(Value::Object(this))
            .chain(args.iter().cloned())
            .collect::<Vec<_>>();
        vm.invoke(m, &values)
    };
    let boxed = |vm: &mut Runtime, ty: &TypeHandle, v| -> R<Value> {
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(v, ty)?.as_object()?,
        )))
    };
    let id = vm.find_type(asm, "Unity.Hierarchy.HierarchyPropertyId")?;
    let desc = vm.find_type(asm, "Unity.Hierarchy.HierarchyPropertyDescriptor")?;
    let d = vm.native_value_from_image(&desc, &[4, 0, 0, 0, 0, 0, 0, 0])?;
    let input = boxed(vm, &desc, d)?;
    let label = Value::Object(vm.string("queue/raw")?);
    let v = call(vm, OWNER, "GetOrCreateProperty", &[label, input])?.unwrap();
    let raw = boxed(vm, &id, v)?;
    let buffer = vm.allocate_domain_storage(16, 8)?;
    vm.write_native(buffer, &(-31i32).to_ne_bytes())?;
    call(
        vm,
        LIST,
        "SetNodePropertyRaw",
        &[
            raw.clone(),
            k.clone(),
            Value::NativeInt(buffer as isize),
            Value::I32(4),
        ],
    )?;
    vm.fill_guest_memory(buffer, 0, 16)?;
    let label = Value::Object(vm.string("queue/text")?);
    let string = call(vm, OWNER, "GetOrCreatePropertyString", &[label])?.unwrap();
    let v = crate::native::bind::extras::get_field(vm, &string, "m_Property")?;
    let text = boxed(vm, &id, v)?;
    let msg = Value::Object(vm.string("要素")?);
    call(
        vm,
        LIST,
        "SetNodePropertyString",
        &[text.clone(), k.clone(), msg],
    )?;
    let read = |vm: &mut Runtime| -> anyhow::Result<String> {
        let v = call(vm, OWNER, "GetPropertyString", &[text.clone(), k.clone()])?.unwrap();
        Ok(String::from_utf16(&vm.string_value(&v)?)?)
    };
    assert_eq!(read(vm)?, "");
    call(vm, LIST, "Execute", &[])?;
    assert_eq!(read(vm)?, "要素");
    let int = vm.builtin("System.Int32");
    let size = boxed(vm, &int, Value::I32(0))?;
    let ptr = call(vm, OWNER, "GetPropertyRaw", &[raw, k.clone(), size])?
        .unwrap()
        .as_native_int()?;
    assert_eq!(vm.read_native(ptr as usize, 4)?, (-31i32).to_ne_bytes());
    call(vm, LIST, "ClearNodeProperty", &[text.clone(), k.clone()])?;
    assert_eq!(read(vm)?, "要素");
    call(vm, OWNER, "Update", &[])?;
    assert_eq!(read(vm)?, "");
    vm.release_domain_storage(buffer)?;
    Ok(())
}

#[cfg(test)]
fn check_batch(
    vm: &mut Runtime,
    tree: &TypeHandle,
    obj: crysirror_dotnet::clr::ObjectRef,
    cmd: crysirror_dotnet::clr::ObjectRef,
    parent: &Value,
) -> anyhow::Result<()> {
    let asm = tree.assembly;
    let m = vm.find_method(asm, LIST, "AddNodeSpan_Injected", 3)?;
    let sig = vm.assembly(asm)?.method(m.token)?.signature.params[2].clone();
    let (_, ty) = managed_utf16::parameter(vm, asm, &sig).unwrap();
    let dst = vm.allocate_domain_storage(24, 8)?;
    let val = vm.default_value(&ty)?;
    let wrapper = vm.box_value(val, &ty)?.as_object()?;
    let _held = vm.root(wrapper)?;
    let span = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::Boxed(wrapper));
    crate::native::bind::extras::put_fields(
        vm,
        &span,
        &[
            ("begin", Value::NativeInt(dst as isize)),
            ("length", Value::I32(3)),
        ],
    )?;
    let ptr = vm.get_field(cmd, "m_Ptr")?;
    assert_eq!(
        vm.invoke(m, &[ptr, parent.clone(), span])?,
        Some(Value::I32(1))
    );
    let expected = vm.read_native(dst, 24)?;
    let size = vm.find_method(asm, LIST, "get_Size", 0)?;
    assert_eq!(
        vm.invoke(size, &[Value::Object(cmd)])?,
        Some(Value::I32(96))
    );
    let execute = vm.find_method(asm, LIST, "ExecuteIncremental", 0)?;
    assert_eq!(
        vm.invoke(execute, &[Value::Object(cmd)])?,
        Some(Value::I32(0))
    );
    if let Ok(scan) = vm.find_method(asm, LIST, "ScanAddedNodes", 2) {
        let list = vm
            .invoke(scan, &[Value::Object(cmd), Value::I32(0), Value::I32(96)])?
            .unwrap();
        let ty = vm.find_type(asm, NODE)?;
        let nodes = vm.array_values(&list)?;
        assert_eq!(nodes.len(), 3);
        for (item, bytes) in nodes.iter().zip(expected.chunks_exact(8)) {
            assert_eq!(vm.native_value_image(&ty, item)?, bytes);
        }
    }
    let count = vm.find_method(asm, OWNER, "get_Count", 0)?;
    assert_eq!(
        vm.invoke(count.clone(), &[Value::Object(obj)])?,
        Some(Value::I32(4))
    );
    let remove = vm.find_method(asm, LIST, "RemoveChildren", 1)?;
    vm.invoke(remove, &[Value::Object(cmd), parent.clone()])?;
    let execute = vm.find_method(asm, LIST, "Execute", 0)?;
    vm.invoke(execute, &[Value::Object(cmd)])?;
    assert_eq!(
        vm.invoke(count, &[Value::Object(obj)])?,
        Some(Value::I32(1))
    );
    vm.release_domain_storage(dst)?;
    Ok(())
}
