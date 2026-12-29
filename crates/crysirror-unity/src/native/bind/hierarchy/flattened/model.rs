// SPDX-License-Identifier: MPL-2.0
//! A view model projects the last published flattened hierarchy. The
//! structural queries still address collapsed nodes. Only the visible
//! index and enumeration skip their descendants (6000.7 Linux 1ab3d10,
//! 1ab4770 and 1aa4595). Node types follow published rows. Search uses name filters.
use super::*;
use crysirror_dotnet::clr::MethodHandle;
use std::time::Instant;

mod flags;
mod query;
const MODEL: &str = "Unity.Hierarchy.HierarchyViewModel";
const EXPANDED: i32 = 1;
const HIDDEN: i32 = 8;

struct Projection {
    source: Arc<Snapshot>,
    cursor: usize,
    end: usize,
    visible: Vec<usize>,
    positions: HashMap<Key, i32>,
    matches: Option<std::collections::HashSet<Key>>,
}

#[derive(Default)]
struct Model {
    split_owner: bool,
    handle: isize,
    flat: usize,
    root: Key,
    defaults: i32,
    flags: HashMap<Key, i32>,
    revision: i32,
    work: Option<Projection>,
    output: Option<Projection>,
    buffer: usize,
    dirty: bool,
    changes: Option<i32>,
    query: query::Query,
    match_count: i32,
    applying_defaults: bool,
}

impl Model {
    fn flags(&self, k: Key) -> i32 {
        if k == Key::ROOT {
            EXPANDED | HIDDEN
        } else {
            self.flags.get(&k).copied().unwrap_or(self.defaults)
        }
    }
    fn invalidate(&mut self) {
        self.dirty = true;
        self.work = None;
    }
    fn needs(&self, snapshot: &Arc<Snapshot>) -> bool {
        self.dirty
            || self.work.is_some()
            || self
                .output
                .as_ref()
                .is_none_or(|p| !Arc::ptr_eq(snapshot, &p.source))
    }
    // Native 1aa3090: begin a projection, process one candidate per
    // incremental step, then publish both vectors together.
    fn advance(
        &mut self,
        snapshot: &Arc<Snapshot>,
        tree: Option<&Tree>,
        modern: bool,
    ) -> Option<Projection> {
        if self
            .work
            .as_ref()
            .is_none_or(|p| !Arc::ptr_eq(snapshot, &p.source))
        {
            let (cursor, end) = match snapshot.indices.get(&self.root).copied() {
                Some(i) => (i + 1, snapshot.rows[i].next),
                None => {
                    self.root = Key::ROOT;
                    (1, snapshot.rows.len())
                }
            };
            self.match_count = 0;
            self.work = Some(Projection {
                matches: tree.map(|t| {
                    snapshot
                        .rows
                        .get(cursor..end)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|r| {
                            let name = &t.get(r.node)?.name;
                            self.query.matches(name).then_some(r.node)
                        })
                        .collect()
                }),
                source: snapshot.clone(),
                cursor,
                end,
                visible: vec![],
                positions: HashMap::new(),
            });
            return None;
        }
        let p = self.work.as_mut().unwrap();
        if p.cursor >= p.end {
            return self.work.take();
        }
        let i = p.cursor;
        let row = snapshot.rows[i];
        let f = self.flags.get(&row.node).copied().unwrap_or(self.defaults);
        if let Some(matches) = &p.matches {
            // 2023.2 11b017d..11b0263 scans every candidate. 6000.7
            // 1aa44d5 skips hidden subtrees; a collapsed parent alone
            // does not exclude a search match.
            if modern && f & HIDDEN != 0 {
                p.cursor = row.next;
            } else {
                if matches.contains(&row.node) {
                    p.positions.insert(row.node, p.visible.len() as i32);
                    p.visible.push(i);
                    self.match_count += 1;
                }
                p.cursor += 1;
            }
            return None;
        }
        if f & HIDDEN == 0 {
            p.positions.insert(row.node, p.visible.len() as i32);
            p.visible.push(i);
        }
        p.cursor = if f & (HIDDEN | EXPANDED) == EXPANDED {
            i + 1
        } else {
            row.next
        };
        None
    }
    fn publish(
        &mut self,
        vm: &mut Runtime,
        callback: Option<&MethodHandle>,
        p: Projection,
        stride: usize,
        modern: bool,
    ) -> R<()> {
        // Through 6000.2 get_Item loads int32 indices into HierarchyFlattened.
        // Later versions hold their own flattened rows and visible node IDs.
        let mut bytes = if modern {
            p.source.encode(stride)
        } else {
            Vec::new()
        };
        let offset = bytes.len();
        for &i in &p.visible {
            if modern {
                bytes.extend(p.source.rows[i].node.bytes());
            } else {
                bytes.extend((i as i32).to_le_bytes());
            }
        }
        let ptr = if bytes.is_empty() {
            0
        } else {
            vm.allocate_domain_storage(bytes.len(), 8)?
        };
        let version = self.revision.wrapping_add(1);
        let mut args = vec![Value::NativeInt(self.handle)];
        if modern {
            args.extend([
                Value::NativeInt(ptr as isize),
                Value::I32(p.source.rows.len() as i32),
            ]);
        }
        args.extend([
            Value::NativeInt((ptr + offset) as isize),
            Value::I32(p.visible.len() as i32),
            Value::I32(version),
        ]);
        let result = (|| {
            if ptr != 0 {
                vm.write_native(ptr, &bytes)?;
            }
            if let Some(callback) = callback {
                return vm.invoke(callback.clone(), &args);
            }
            // Linux 2023.2.22f1, 0x11b0506..0x11b0537. The owner
            // references indices into the last published flattened vector.
            let obj = vm
                .resolve_gc_handle(&args[0])?
                .ok_or_else(|| host("unbound view model"))?;
            vm.set_field(obj, "m_NodesCount", args[2].clone())?;
            vm.set_field(obj, "m_Version", args[3].clone())?;
            vm.set_field(obj, "m_NodesPtr", args[1].clone())?;
            Ok(None)
        })();
        if let Err(err) = result {
            if ptr != 0 {
                vm.release_domain_storage(ptr)?;
            }
            return Err(err);
        }
        if self.buffer != 0 {
            vm.release_domain_storage(self.buffer)?;
        }
        self.buffer = ptr;
        self.revision = version;
        self.dirty = false;
        self.flags.retain(|k, _| p.source.indices.contains_key(k));
        self.output = Some(p);
        Ok(())
    }
}

impl Model {
    fn current(&self) -> R<&Projection> {
        self.output
            .as_ref()
            .ok_or_else(|| argument("view model has not been updated"))
    }
    fn valid(&self, k: Key) -> R<()> {
        if k != Key::ROOT && !self.current()?.source.indices.contains_key(&k) {
            return Err(argument("node"));
        }
        Ok(())
    }
    fn edit(&mut self, name: &str, k: Key, mask: i32) -> bool {
        if k == Key::ROOT {
            return false;
        }
        let current = self.flags(k);
        let next = if name.starts_with("Set") {
            current | mask
        } else if name.starts_with("Toggle") {
            current ^ mask
        } else {
            current & !mask
        };
        if next == current {
            return false;
        }
        if next == self.defaults {
            self.flags.remove(&k);
        } else {
            self.flags.insert(k, next);
        }
        true
    }
    fn notify(&mut self, mask: i32) -> i32 {
        if let Some(pending) = &mut self.changes {
            *pending |= mask;
            return 0;
        }
        self.invalidate();
        mask
    }
    fn matches(&self, name: &str, k: Key, mask: i32) -> bool {
        let bits = self.flags(k) & mask;
        // 1aa1e9c and 1ab4a49 test (~flags & mask)==0. Earlier
        // versions expose separate AnyFlags and AllFlags predicates.
        // In 2023.2 HasFlagsNode tests ANY common bit (0x11aeaee)
        // and DoesNotHaveFlagsNode tests zero overlap (0x11aed5e).
        let matched = if !self.split_owner && !name.contains("AnyFlags") {
            bits == mask
        } else {
            bits != 0
        };
        matched ^ (name.starts_with("DoesNot") || name.contains("Without"))
    }
    fn positions(&self, name: &str, k: Key) -> R<i32> {
        if k == Key::default() {
            return Err(argument("node"));
        }
        let index = self
            .output
            .as_ref()
            .and_then(|p| p.positions.get(&k).copied())
            .unwrap_or(-1);
        Ok(if name == "Contains_Injected" {
            (index >= 0) as i32
        } else {
            index
        })
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    node: &TypeHandle,
    flats: &Arc<Mutex<HashMap<usize, View>>>,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    stride: usize,
    split_owner: bool,
) {
    let asm = node.assembly;
    let modern = vm.find_method(asm, MODEL, "Create_Injected", 8).is_ok();
    let publish = vm
        .find_method(
            asm,
            MODEL,
            "UpdateHierarchyViewModel",
            if modern { 6 } else { 4 },
        )
        .ok();
    if publish.is_none() && !split_owner {
        return;
    };
    let post_update = vm
        .find_method(asm, types::BASE, "InvokeViewModelPostUpdate", 2)
        .ok();
    let notify = vm.find_method(asm, MODEL, "InvokeFlagsChanged", 2).ok();
    let models = Arc::new(Mutex::new(HashMap::<usize, Model>::new()));
    {
        let store = models.clone();
        vm.bind_named(
            handlers::HELPER,
            "GetHierarchyViewModelScriptingObject_Injected",
            1,
            true,
            move |vm, a| {
                let id = a[0].as_native_int()? as usize;
                let handle = store
                    .lock()
                    .map_err(|_| host("hierarchy lock"))?
                    .get(&id)
                    .ok_or_else(|| argument("view"))?
                    .handle;
                Ok(Some(handlers::object(vm, handle)?))
            },
        );
    }
    let handlers = [
        ("Internal_Create_Injected", 2),
        ("Internal_BindScriptingObject_Injected", 2),
        ("Internal_Destroy", 1),
        ("Create_Injected", if modern { 8 } else { 6 }),
        ("Destroy", 1),
        ("Update_Injected", 1),
        ("UpdateIncremental_Injected", 1),
        ("UpdateIncrementalTimed_Injected", 2),
        ("get_UpdateNeeded_Injected", 1),
        ("get_Updating_Injected", 1),
        ("get_Query_Injected", 1),
        ("set_Query_Injected", 2),
        ("get_Filtering_Injected", 1),
        ("get_SearchMatchCount_Injected", 1),
        ("get_UpdateProgress_Injected", 1),
        ("GetRoot_Injected", 2),
        ("GetNodeType_Injected", 3),
        ("GetNodeTypeHandlerFromNode_Injected", 2),
        ("SetRoot_Injected", 2),
        ("SelectionSetParent_Injected", 2),
        ("SelectionSetParentAt_Injected", 3),
        ("IndexOf_Injected", 2),
        ("Contains_Injected", 2),
        ("GetDepth_Injected", 2),
        ("GetParent_Injected", 3),
        ("GetChild_Injected", 4),
        ("GetNextSibling_Injected", 3),
        ("GetChildIndex_Injected", 2),
        ("GetChildrenCount_Injected", 2),
        ("GetChildrenCountRecursive_Injected", 2),
        ("HasVisibleChildren_Injected", 2),
        ("GetFlags_Injected", 2),
        ("BeginFlagsChange_Injected", 1),
        ("EndFlagsChange_Injected", 2),
        ("SetFlagsNode_Injected", if modern { 3 } else { 4 }),
        ("ClearFlagsNode_Injected", if modern { 3 } else { 4 }),
        ("ToggleFlagsNode_Injected", if modern { 3 } else { 4 }),
        ("SetFlagsAll_Injected", 2),
        ("ClearFlagsAll_Injected", 2),
        ("ToggleFlagsAll_Injected", 2),
        ("HasFlagsNode_Injected", 3),
        ("HasAllFlagsNode_Injected", 3),
        ("HasAnyFlagsNode_Injected", 3),
        ("DoesNotHaveFlagsNode_Injected", 3),
        ("DoesNotHaveAllFlagsNode_Injected", 3),
        ("DoesNotHaveAnyFlagsNode_Injected", 3),
    ];
    let mut handlers: Vec<_> = handlers
        .into_iter()
        .map(|(s, n)| (s.to_owned(), n))
        .collect();
    for op in ["Has", "DoesNotHave"] {
        for flags in ["Flags", "AllFlags", "AnyFlags"] {
            for suffix in ["Any", "Count"] {
                handlers.push((format!("{op}{flags}{suffix}_Injected"), 2));
            }
        }
    }
    for op in [
        "GetFirstIndexWithFlags_Injected",
        "GetLastIndexWithFlags_Injected",
    ] {
        handlers.push((op.to_owned(), 2));
    }
    let span = vm
        .find_method(asm, MODEL, "SetFlagsNodes_Injected", 3)
        .ok()
        .and_then(|m| {
            let sig = vm
                .assembly(asm)
                .ok()?
                .method(m.token)
                .ok()?
                .signature
                .params
                .get(1)?
                .clone();
            managed_utf16::parameter(vm, asm, &sig).map(|(_, t)| t)
        });
    for op in ["Set", "Clear", "Toggle"] {
        handlers.push((format!("{op}FlagsRecursiveNode_Injected"), 4));
        if span.is_some() {
            for (suffix, n) in [("Nodes", 3), ("Indices", 3), ("RecursiveNodes", 4)] {
                handlers.push((format!("{op}Flags{suffix}_Injected"), n));
            }
        }
    }
    if span.is_some() {
        for kind in ["Indices", "Nodes"] {
            for op in ["With", "Without"] {
                for flags in ["Flags", "AnyFlags", "AllFlags"] {
                    handlers.push((format!("Get{kind}{op}{flags}Span_Injected"), 3));
                }
            }
        }
    }
    for (key, arity) in handlers {
        if key.starts_with("Internal_") && !split_owner {
            continue;
        }
        if vm.find_method(asm, MODEL, &key, arity).is_err() {
            continue;
        }
        let (models, flats, publish, node, notify) = (
            models.clone(),
            flats.clone(),
            publish.clone(),
            node.clone(),
            notify.clone(),
        );
        let span = span.clone();
        let trees = trees.clone();
        let binding = key.clone();
        let post_update = post_update.clone();
        vm.bind_named(MODEL, &binding, arity, true, move |vm, a| {
            let name = key.as_str();
            let ptr = a[0].as_native_int()? as usize;
            let mut store = models.lock().map_err(|_| host("hierarchy model lock"))?;
            if matches!(name, "Destroy" | "Internal_Destroy") {
                if let Some(m) = store.remove(&ptr) {
                    if m.buffer != 0 {
                        vm.release_domain_storage(m.buffer)?;
                    }
                    if m.handle != 0 {
                        vm.free_gc_handle(m.handle)?;
                    }
                    vm.release_domain_storage(ptr)?;
                }
                return Ok(None);
            }
            if matches!(name, "Create_Injected" | "Internal_Create_Injected") {
                let flat = if split_owner {
                    ptr
                } else {
                    a[1].as_native_int()? as usize
                };
                if !flats
                    .lock()
                    .map_err(|_| host("flattened hierarchy lock"))?
                    .contains_key(&flat)
                {
                    return Err(argument("hierarchyFlattened"));
                }
                let defaults = a[if split_owner { 1 } else { 2 }].as_i32()?;
                if !split_owner {
                    for pair in a[3..arity - 1].chunks_exact(2) {
                        put(vm, &pair[0], Value::NativeInt(0))?;
                        put(vm, &pair[1], Value::I32(0))?;
                    }
                    put(vm, &a[arity - 1], Value::I32(0))?;
                }
                let id = vm.allocate_domain_storage(8, 8)?;
                store.insert(
                    id,
                    Model {
                        split_owner,
                        handle: if split_owner { 0 } else { ptr as isize },
                        flat,
                        root: Key::ROOT,
                        defaults,
                        ..Default::default()
                    },
                );
                return Ok(Some(Value::NativeInt(id as isize)));
            }
            // 1aa3710..1aa377d uses generation-aware membership. Only
            // previously unseen rows receive the handler's default flags.
            // User code can query this same model without taking its lock twice.
            if post_update.is_some()
                && matches!(
                    name,
                    "Update_Injected"
                        | "UpdateIncremental_Injected"
                        | "UpdateIncrementalTimed_Injected"
                )
            {
                let m = store.get_mut(&ptr).ok_or_else(|| argument("view"))?;
                if m.applying_defaults {
                    return Err(argument("recursive view update"));
                }
                let (source, tree_id) = {
                    let all = flats.lock().map_err(|_| host("hierarchy flat lock"))?;
                    let f = all.get(&m.flat).ok_or_else(|| argument("flat"))?;
                    (f.published.clone(), f.tree)
                };
                if m.changes.is_none()
                    && m.needs(&source)
                    && m.work
                        .as_ref()
                        .is_none_or(|p| !Arc::ptr_eq(&p.source, &source))
                {
                    let handles = trees
                        .lock()
                        .map_err(|_| host("hierarchy lock"))?
                        .get(&tree_id)
                        .ok_or_else(|| argument("tree"))?
                        .handlers
                        .clone();
                    if !handles.is_empty() {
                        let defaults = m.defaults;
                        let prev = m.output.as_ref().map(|p| p.source.clone());
                        m.applying_defaults = true;
                        drop(store);
                        let initialized = (|| -> R<Vec<(Key, i32)>> {
                            let mut flags = Vec::new();
                            for row in &source.rows {
                                if row.kind == 0
                                    || prev
                                        .as_ref()
                                        .is_some_and(|s| s.indices.contains_key(&row.node))
                                {
                                    continue;
                                }
                                let Some(h) = handles.iter().find(|h| h.kind == row.kind) else {
                                    continue;
                                };
                                let value = vm.native_value_from_image(&node, &row.node.bytes())?;
                                let arg = Value::ByRef(
                                    crysirror_dotnet::clr::value::ManagedByRef::Boxed(
                                        vm.box_value(value, &node)?.as_object()?,
                                    ),
                                );
                                let v = handlers::callback(
                                    vm,
                                    asm,
                                    "InvokeGetDefaultNodeFlags",
                                    &[Value::NativeInt(h.handle), arg, Value::I32(defaults)],
                                )?
                                .ok_or_else(|| argument("default flags"))?
                                .as_i32()?;
                                if v != defaults {
                                    flags.push((row.node, v));
                                }
                            }
                            Ok(flags)
                        })();
                        store = models.lock().map_err(|_| host("hierarchy model lock"))?;
                        let m = store.get_mut(&ptr).ok_or_else(|| argument("view"))?;
                        m.applying_defaults = false;
                        m.flags.extend(initialized?);
                    }
                }
            }
            let m = store
                .get_mut(&ptr)
                .ok_or_else(|| host("disposed hierarchy view model"))?;
            if name == "Internal_BindScriptingObject_Injected" {
                let next = if a[1].is_null() {
                    0
                } else {
                    vm.create_rooted_gc_handle(a[1].as_object()?)?
                };
                let old = std::mem::replace(&mut m.handle, next);
                if old != 0 {
                    vm.free_gc_handle(old)?;
                }
                return Ok(None);
            }
            let mut event = 0;
            let mut post_tree = None;
            let int = |v| Some(Value::I32(v));
            let boolean = |v: bool| int(v as i32);
            let result = match name {
                "get_Updating_Injected" => boolean(m.work.is_some()),
                "get_Query_Injected" => Some(m.query.export(vm, asm)?),
                "set_Query_Injected" => {
                    let q = query::Query::capture(vm, &a[1])?;
                    if !modern || m.query != q {
                        m.query = q;
                        m.invalidate();
                    }
                    None
                }
                "get_Filtering_Injected" => boolean(m.query.filtering()),
                "get_SearchMatchCount_Injected" => int(m.match_count),
                "get_UpdateProgress_Injected" => {
                    // 2023.2 UpdateProgress (0x11afe2e) uses integer
                    // division before conversion, returning 100 when idle.
                    if split_owner {
                        let progress = m
                            .work
                            .as_ref()
                            .filter(|p| !p.source.rows.is_empty())
                            .map_or(100., |p| (p.cursor / p.source.rows.len()) as f32);
                        return Ok(Some(Value::F32(progress)));
                    }
                    let percent = m
                        .work
                        .as_ref()
                        .filter(|p| p.cursor < p.end)
                        .map_or(100., |p| {
                            100. * (p.cursor as f32 / (p.end - p.cursor) as f32)
                        });
                    Some(Value::F32(percent))
                }
                "get_UpdateNeeded_Injected"
                | "Update_Injected"
                | "UpdateIncremental_Injected"
                | "UpdateIncrementalTimed_Injected" => {
                    let (source, tree_id) = {
                        let all = flats.lock().map_err(|_| host("flattened hierarchy lock"))?;
                        let f = all
                            .get(&m.flat)
                            .ok_or_else(|| host("disposed source view"))?;
                        (f.published.clone(), f.tree)
                    };
                    if name == "get_UpdateNeeded_Injected" {
                        return Ok(boolean(m.needs(&source)));
                    }
                    if m.changes.is_some() {
                        return Err(argument("flags change in progress"));
                    }
                    let full = name == "Update_Injected";
                    if m.needs(&source) {
                        let start = Instant::now();
                        let mut steps = 0;
                        loop {
                            let completed = if m.query.active()
                                && m.work
                                    .as_ref()
                                    .is_none_or(|p| !Arc::ptr_eq(&p.source, &source))
                            {
                                let all = trees.lock().map_err(|_| host("hierarchy lock"))?;
                                let tree = all
                                    .get(&tree_id)
                                    .ok_or_else(|| host("disposed hierarchy"))?;
                                m.advance(&source, Some(tree), modern)
                            } else {
                                m.advance(&source, None, modern)
                            };
                            if let Some(p) = completed {
                                m.publish(vm, publish.as_ref(), p, stride, modern)?;
                                if !m.query.active() {
                                    post_tree = Some(tree_id);
                                }
                                break;
                            }
                            steps += 1;
                            if !full
                                && (arity == 1
                                    || (split_owner || steps % 64 == 0)
                                        && start.elapsed().as_secs_f64() * 1000.
                                            >= a[1].as_f64()?)
                            {
                                return Ok(boolean(true));
                            }
                        }
                    }
                    if full { None } else { boolean(false) }
                }
                "SelectionSetParent_Injected" | "SelectionSetParentAt_Injected" => {
                    // 1ab8f40 / 1ab912a pass a Selected predicate to 1aa5ae0.
                    // Selection is collected in flat order, not click order.
                    let parent = Key::read(vm, &node, &a[1])?;
                    let tree_id = flats
                        .lock()
                        .map_err(|_| host("flattened hierarchy lock"))?
                        .get(&m.flat)
                        .ok_or_else(|| host("disposed source view"))?
                        .tree;
                    let mut trees = trees.lock().map_err(|_| host("hierarchy lock"))?;
                    let t = trees
                        .get_mut(&tree_id)
                        .ok_or_else(|| host("disposed hierarchy"))?;
                    let end = t.require(parent)?.children.len() as i32;
                    let at = if arity == 3 { a[2].as_i32()? } else { end };
                    let keys = m
                        .matching("HasFlagsNode_Injected", 2)
                        .filter(|&k| k != parent && t.get(k).is_some())
                        .collect::<Vec<_>>();
                    let prev = t.version;
                    t.reparent_at(&keys, parent, at, true)?;
                    if t.version != prev {
                        vm.write_native(tree_id + 8, &t.version.to_le_bytes())?;
                    }
                    None
                }
                "GetNodeTypeHandlerFromNode_Injected" => {
                    // 1ab7480 -> 1aa17a0 resolves the published row,
                    // not the currently mutating hierarchy.
                    let k = Key::read(vm, &node, &a[1])?;
                    if k == Key::ROOT {
                        return Ok(Some(Value::NativeInt(0)));
                    }
                    let source = &m.current()?.source;
                    let idx = *source.indices.get(&k).ok_or_else(|| argument("node"))?;
                    let kind = source.rows[idx].kind;
                    let tree_id = flats
                        .lock()
                        .map_err(|_| host("hierarchy flat lock"))?
                        .get(&m.flat)
                        .ok_or_else(|| argument("flat"))?
                        .tree;
                    let trees = trees.lock().map_err(|_| host("hierarchy lock"))?;
                    let tree = trees.get(&tree_id).ok_or_else(|| argument("tree"))?;
                    Some(Value::NativeInt(
                        tree.handlers
                            .iter()
                            .find(|h| h.kind == kind)
                            .map_or(0, |h| h.handle),
                    ))
                }
                "GetNodeType_Injected" => {
                    // 6000.7 0x1ab48b5 uses the model's published
                    // id/generation index, including collapsed children.
                    let k = Key::read(vm, &node, &a[1])?;
                    let kind = if k == Key::ROOT {
                        0
                    } else {
                        let snapshot = &m.output.as_ref().ok_or_else(|| argument("node"))?.source;
                        let index = *snapshot.indices.get(&k).ok_or_else(|| argument("node"))?;
                        snapshot.rows[index].kind
                    };
                    types::write(vm, asm, &a[2], kind)?;
                    None
                }
                "GetRoot_Injected" => {
                    let v = vm.native_value_from_image(&node, &m.root.bytes())?;
                    put(vm, &a[1], v)?;
                    None
                }
                "SetRoot_Injected" => {
                    let k = Key::read(vm, &node, &a[1])?;
                    m.valid(k)?;
                    if m.root != k {
                        m.root = k;
                        m.invalidate();
                    }
                    None
                }
                "IndexOf_Injected" | "Contains_Injected" => {
                    int(m.positions(name, Key::read(vm, &node, &a[1])?)?)
                }
                "BeginFlagsChange_Injected" => {
                    if m.changes.is_some() {
                        return Err(argument("nested flags change"));
                    }
                    m.changes = Some(0);
                    None
                }
                "EndFlagsChange_Injected" => {
                    let flags = m
                        .changes
                        .take()
                        .ok_or_else(|| argument("missing BeginFlagsChange"))?;
                    if flags != 0 {
                        m.invalidate();
                        if a[1].as_i32()? != 0 {
                            event = flags;
                        }
                    }
                    int(flags)
                }
                "HasVisibleChildren_Injected" => {
                    let k = Key::read(vm, &node, &a[1])?;
                    let s = &m.current()?.source;
                    let i = *s.indices.get(&k).ok_or_else(|| argument("node"))?;
                    let mut j = i + 1;
                    while j < s.rows[i].next && m.flags(s.rows[j].node) & HIDDEN != 0 {
                        j = s.rows[j].next
                    }
                    boolean(j < s.rows[i].next)
                }
                "GetFlags_Injected" => {
                    let k = Key::read(vm, &node, &a[1])?;
                    m.valid(k)?;
                    int(m.flags(k))
                }
                n if n.starts_with("Has") || n.starts_with("DoesNotHave") => {
                    if arity == 3 {
                        let k = Key::read(vm, &node, &a[1])?;
                        m.valid(k)?;
                        boolean(m.matches(n, k, a[2].as_i32()?))
                    } else {
                        let mask = a[1].as_i32()?;
                        let mut matches = m.matching(n, mask);
                        if n.ends_with("Any_Injected") {
                            boolean(matches.next().is_some())
                        } else {
                            int(matches.count() as i32)
                        }
                    }
                }
                n if n.starts_with("Get") && n.contains("Flags") => {
                    int(m.fetch(vm, n, a, span.as_ref())?)
                }
                n if n.contains("Flags") => {
                    let (result, mask) = m.modify(vm, n, a, &node, span.as_ref())?;
                    event = mask;
                    result
                }
                _ => return m.current()?.source.query(vm, a, name, &node),
            };
            let handle = m.handle;
            drop(store);
            // 1aa4a08..1aa4a49: post-update callbacks run after the
            // non-search projection is complete, never on idle polls.
            if let (Some(id), Some(method)) = (post_tree, &post_update) {
                let hs = trees
                    .lock()
                    .map_err(|_| host("hierarchy lock"))?
                    .get(&id)
                    .ok_or_else(|| argument("tree"))?
                    .handlers
                    .clone();
                for h in hs {
                    vm.invoke(
                        method.clone(),
                        &[Value::NativeInt(h.handle), Value::NativeInt(handle)],
                    )?;
                }
            }
            if event != 0
                && let Some(callback) = &notify
            {
                vm.invoke(
                    callback.clone(),
                    &[Value::NativeInt(handle), Value::I32(event)],
                )?;
            }
            Ok(result)
        });
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    ty: &TypeHandle,
    tree: crysirror_dotnet::clr::ObjectRef,
    source: crysirror_dotnet::clr::ObjectRef,
    child: &Value,
    grand: &Value,
    other: &Value,
) -> anyhow::Result<()> {
    let asm = ty.assembly;
    let ty = vm.find_type(asm, MODEL)?;
    let model = vm.new_object(&ty)?;
    let _held = vm.root(model)?;
    let call = |vm: &mut Runtime, n: &str, a: &[Value]| {
        let method = vm.find_method(asm, MODEL, n, a.len())?;
        let args = std::iter::once(Value::Object(model))
            .chain(a.iter().cloned())
            .collect::<Vec<_>>();
        vm.invoke(method, &args)
    };
    let num =
        |vm: &mut Runtime, n: &str, a: &[Value]| -> R<i32> { call(vm, n, a)?.unwrap().as_i32() };
    let node = vm.find_type(asm, NODE)?;
    let at = |vm: &mut Runtime, i: i32| {
        let v = call(vm, "get_Item", &[Value::I32(i)])?.unwrap();
        let k = Key::read(vm, &node, &v)?;
        vm.native_value_from_image(&node, &k.bytes())
    };
    let flags = |vm: &mut Runtime, k: &Value, mask: i32| {
        let mut args = vec![k.clone(), Value::I32(mask)];
        if vm.find_method(asm, MODEL, "SetFlagsNode", 3).is_ok() {
            args.push(Value::I32(0));
        }
        call(vm, "SetFlagsNode", &args)
    };
    call(vm, ".ctor", &[Value::Object(source), Value::I32(0)])?;
    assert_eq!(num(vm, "get_Count", &[])?, 0);
    assert_eq!(num(vm, "get_UpdateNeeded", &[])?, 1);
    call(vm, "Update", &[])?;
    assert_eq!(num(vm, "get_Count", &[])?, 2);
    assert_eq!(at(vm, 0)?, deref(vm, child)?);
    assert_eq!(at(vm, 1)?, deref(vm, other)?);
    assert_eq!(num(vm, "IndexOf", std::slice::from_ref(grand))?, -1);
    assert_eq!(num(vm, "GetDepth", std::slice::from_ref(grand))?, 1);
    flags(vm, child, EXPANDED)?;
    let split = vm
        .find_method(asm, MODEL, "Internal_Create_Injected", 2)
        .is_ok();
    if split {
        let query = [child.clone(), Value::I32(EXPANDED | 2)];
        assert_eq!(num(vm, "HasFlagsNode", &query)?, 1);
        assert_eq!(num(vm, "DoesNotHaveFlagsNode", &query)?, 0);
        assert_eq!(call(vm, "get_UpdateProgress", &[])?, Some(Value::F32(100.)));
    } else {
        assert_eq!(num(vm, "GetFlags", std::slice::from_ref(child))?, EXPANDED);
    }
    assert_eq!(num(vm, "UpdateIncremental", &[])?, 1);
    assert_eq!(num(vm, "get_Updating", &[])?, 1);
    if split {
        assert_eq!(call(vm, "get_UpdateProgress", &[])?, Some(Value::F32(0.)));
    }
    assert_eq!(at(vm, 1)?, deref(vm, other)?);
    call(vm, "Update", &[])?;
    assert_eq!(num(vm, "get_Count", &[])?, 3);
    assert_eq!(at(vm, 1)?, deref(vm, grand)?);
    assert_eq!(num(vm, "IndexOf", std::slice::from_ref(grand))?, 1);
    flags::exercise(vm, &ty, model, child, grand)?;
    if vm.find_method(asm, MODEL, "BeginFlagsChange", 0).is_ok() {
        call(vm, "BeginFlagsChange", &[])?;
        flags(vm, grand, 2)?;
        flags(vm, other, 4)?;
        assert_eq!(num(vm, "EndFlagsChange", &[Value::I32(0)])?, 6);
    }
    if vm.find_method(asm, MODEL, "SelectionSetParent", 1).is_ok() {
        let parent = vm.find_method(asm, OWNER, "GetParent", 1)?;
        let get =
            |vm: &mut Runtime| vm.invoke(parent.clone(), &[Value::Object(tree), grand.clone()]);
        let refresh = |vm: &mut Runtime| {
            let update = vm.find_method(asm, FLAT, "Update", 0)?;
            vm.invoke(update, &[Value::Object(source)])?;
            call(vm, "Update", &[])
        };
        assert_eq!(get(vm)?, Some(deref(vm, child)?));
        call(vm, "SelectionSetParent", std::slice::from_ref(other))?;
        assert_eq!(get(vm)?, Some(deref(vm, other)?));
        assert_eq!(
            call(vm, "GetParent", std::slice::from_ref(grand))?,
            Some(deref(vm, child)?)
        );
        refresh(vm)?;
        assert_eq!(
            call(vm, "GetParent", std::slice::from_ref(grand))?,
            Some(deref(vm, other)?)
        );
        call(vm, "SelectionSetParentAt", &[child.clone(), Value::I32(0)])?;
        assert_eq!(get(vm)?, Some(deref(vm, child)?));
        refresh(vm)?;
    }
    if vm.find_method(asm, MODEL, "GetRoot", 0).is_ok() {
        flags(vm, child, HIDDEN)?;
        call(vm, "Update", &[])?;
        assert_eq!(num(vm, "get_Count", &[])?, 1);
        assert_eq!(at(vm, 0)?, deref(vm, other)?);
        call(vm, "SetRoot", std::slice::from_ref(child))?;
        call(vm, "Update", &[])?;
        assert_eq!(num(vm, "get_Count", &[])?, 1);
        assert_eq!(at(vm, 0)?, deref(vm, grand)?);
    }
    call(vm, "Dispose", &[])?;
    Ok(())
}
