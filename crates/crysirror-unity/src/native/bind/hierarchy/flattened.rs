// SPDX-License-Identifier: MPL-2.0
//! Flattened view of the standalone hierarchy. The published vector stays
//! readable while a new one is built. Native 6000.7: 1a93400 walks one
//! child or finishes a parent, 1a93bc0 appends the preorder record, and
//! 1a938d5 publishes through the managed UpdateHierarchyFlattened callback.
use super::bulk::argument;
use super::*;
mod model;
const FLAT: &str = "Unity.Hierarchy.HierarchyFlattened";
const ROW: &str = "Unity.Hierarchy.HierarchyFlattenedNode";

#[derive(Clone, Copy)]
struct Row {
    kind: i32,
    node: Key,
    version: i32,
    parent: i32,
    next: usize,
    index: i32,
    count: usize,
    depth: i32,
}
#[derive(Default)]
struct Snapshot {
    rows: Vec<Row>,
    indices: HashMap<Key, usize>,
}
impl Snapshot {
    fn encode(&self, stride: usize) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(stride * self.rows.len());
        for (i, row) in self.rows.iter().enumerate() {
            bytes.extend(row.node.bytes());
            // 2023.2 omits the type. Unity 6 publishes the type captured
            // in this snapshot, including for typed command-list insertions.
            if stride != 24 {
                bytes.extend(row.kind.to_le_bytes());
            }
            if stride == 36 {
                bytes.extend(row.version.to_le_bytes());
            }
            bytes.extend((row.parent - i as i32).to_le_bytes());
            bytes.extend(((row.next - i) as i32).to_le_bytes());
            if stride == 36 {
                bytes.extend(row.index.to_le_bytes());
            }
            bytes.extend((row.count as i32).to_le_bytes());
            bytes.extend(row.depth.to_le_bytes());
        }
        bytes
    }
}
#[derive(Default)]
struct Work {
    version: i32,
    output: Snapshot,
    stack: Vec<(usize, usize)>,
}
impl Work {
    fn append(&mut self, tree: &Tree, node: Key, parent: i32) -> R<()> {
        let item = tree.require(node)?;
        let i = self.output.rows.len();
        let count = item.children.len();
        let index = if parent < 0 {
            -1
        } else {
            self.stack.last().unwrap().1 as i32 - 1
        };
        let depth = self.stack.len() as i32 - 1;
        self.output.indices.insert(node, i);
        self.output.rows.push(Row {
            kind: item.kind,
            node,
            version: item.self_version,
            parent,
            next: i + 1,
            index,
            count,
            depth,
        });
        if count > 0 {
            self.stack.push((i, 0));
        }
        Ok(())
    }
}

struct View {
    tree: usize,
    handle: isize,
    published: Arc<Snapshot>,
    version: Option<i32>,
    data: usize,
    work: Option<Work>,
}

impl View {
    fn step(&mut self, tree: &Tree) -> R<Option<Snapshot>> {
        // An intervening edit invalidates only the in-progress traversal.
        if self
            .work
            .as_ref()
            .is_some_and(|w| w.version != tree.version)
        {
            self.work = None;
        }
        if let Some(work) = &mut self.work {
            if let Some((i, cursor)) = work.stack.last_mut() {
                let i = *i;
                let row = work.output.rows[i];
                if *cursor == row.count {
                    work.output.rows[i].next = work.output.rows.len();
                    work.stack.pop();
                } else {
                    let child = tree.require(row.node)?.children[*cursor];
                    *cursor += 1;
                    work.append(tree, child, i as i32)?;
                }
                return Ok(None);
            }
            return Ok(self.work.take().map(|w| w.output));
        }
        let mut work = Work {
            version: tree.version,
            ..Default::default()
        };
        work.append(tree, Key::ROOT, -1)?;
        self.work = Some(work);
        Ok(None)
    }
}

impl Snapshot {
    fn query(
        &self,
        vm: &mut Runtime,
        a: &[Value],
        method: &str,
        node: &TypeHandle,
    ) -> R<Option<Value>> {
        let k = Key::read(vm, node, &a[1])?;
        if k == Key::default() {
            return Err(argument("node"));
        }
        let idx = self.indices.get(&k).copied();
        match method {
            "Contains_Injected" => return Ok(Some(Value::I32(i32::from(idx.is_some())))),
            "IndexOf_Injected" => return Ok(Some(Value::I32(idx.map_or(-1, |i| i as i32)))),
            _ => {}
        }
        let i = idx.ok_or_else(|| argument("node is not in flattened hierarchy"))?;
        let rows = &self.rows;
        let row = rows[i];
        let key = match method {
            "GetParent_Injected" => rows.get(row.parent as usize),
            "GetNextSibling_Injected" => rows.get(row.next).filter(|r| r.depth == row.depth),
            "GetChild_Injected" => {
                let child = a[2].as_i32()? as usize;
                if child >= row.count {
                    return Err(argument("child index"));
                }
                let mut j = i + 1;
                for _ in 0..child {
                    j = rows[j].next;
                }
                rows.get(j)
            }
            _ => {
                let value = match method {
                    "GetChildIndex_Injected" => row.index,
                    "GetDepth_Injected" => row.depth,
                    "GetChildrenCount_Injected" => row.count as i32,
                    "GetChildrenCountRecursive_Injected" => (row.next - i - 1) as i32,
                    _ => unreachable!(),
                };
                return Ok(Some(Value::I32(value)));
            }
        }
        .map(|r| r.node)
        .unwrap_or_default();
        let val = vm.native_value_from_image(node, &key.bytes())?;
        put(vm, a.last().unwrap(), val)?;
        Ok(None)
    }
}

pub(super) fn install(
    vm: &mut Runtime,
    owner: &TypeHandle,
    node: &TypeHandle,
    trees: &Arc<Mutex<HashMap<usize, Tree>>>,
    split_owner: bool,
) {
    use TypeSig::{Bool, ByRef, I, I4, R8, U4, ValueType, Void};
    let asm = owner.assembly;
    let (Ok(ty), Ok(row)) = (vm.find_type(asm, FLAT), vm.find_type(asm, ROW)) else {
        return;
    };
    let Ok(Some(stride)) = vm.unmanaged_size(&row) else {
        return;
    };
    let (publish, version) = if split_owner {
        if stride != 24 {
            return;
        }
        (None, I4)
    } else {
        if !matches!(stride, 28 | 36) {
            return;
        }
        let Ok(publish) = vm.find_method(asm, FLAT, "UpdateHierarchyFlattened", 4) else {
            return;
        };
        let Ok(def) = vm.assembly(asm).and_then(|a| a.method(publish.token)) else {
            return;
        };
        let Some(version @ (U4 | I4)) = def.signature.params.get(3).cloned() else {
            return;
        };
        (Some(publish), version)
    };
    let views = Arc::new(Mutex::new(HashMap::<usize, View>::new()));
    {
        let store = views.clone();
        vm.bind_named(
            handlers::HELPER,
            "GetHierarchyFlattenedScriptingObject_Injected",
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
    model::install(vm, node, &views, trees, stride, split_owner);
    let n = ByRef(Box::new(ValueType(node.token)));
    let ptr = ByRef(Box::new(I));
    let int = ByRef(Box::new(I4));
    for (name, sig, ret) in [
        (
            "Create_Injected",
            vec![I, I, ptr.clone(), int.clone(), ByRef(Box::new(version))],
            I,
        ),
        ("Internal_Create_Injected", vec![I], I),
        (
            "Internal_BindScriptingObject_Injected",
            vec![I, TypeSig::Class(ty.token)],
            Void,
        ),
        ("Internal_Destroy", vec![I], Void),
        ("Destroy", vec![I], Void),
        ("get_Updating_Injected", vec![I], Bool),
        ("get_UpdateNeeded_Injected", vec![I], Bool),
        ("IndexOf_Injected", vec![I, n.clone()], I4),
        ("Contains_Injected", vec![I, n.clone()], Bool),
        ("GetParent_Injected", vec![I, n.clone(), n.clone()], Void),
        (
            "GetNextSibling_Injected",
            vec![I, n.clone(), n.clone()],
            Void,
        ),
        ("GetChildrenCount_Injected", vec![I, n.clone()], I4),
        ("GetChildrenCountRecursive_Injected", vec![I, n.clone()], I4),
        ("GetChild_Injected", vec![I, n.clone(), I4, n.clone()], Void),
        ("GetChildIndex_Injected", vec![I, n.clone()], I4),
        ("GetDepth_Injected", vec![I, n.clone()], I4),
        ("Update_Injected", vec![I], Void),
        ("UpdateIncremental_Injected", vec![I], Bool),
        ("UpdateIncrementalTimed_Injected", vec![I, R8], Bool),
    ] {
        if name.starts_with("Internal_") != split_owner
            && (name.starts_with("Internal_") || matches!(name, "Create_Injected" | "Destroy"))
        {
            continue;
        }
        let Ok(m) = vm.find_method(asm, FLAT, name, sig.len()) else {
            continue;
        };
        if !vm
            .assembly(asm)
            .and_then(|a| a.method(m.token))
            .is_ok_and(|d| d.owner == ty.token && mono6::matches_call(d, &sig, &ret))
            || vm.has_any_binding(FLAT, name, sig.len(), true)
        {
            continue;
        }
        let params = sig
            .iter()
            .map(|s| match s {
                I => "System.IntPtr",
                TypeSig::Class(_) => FLAT,
                I4 => "System.Int32",
                R8 => "System.Double",
                s if s == &ptr => "System.IntPtr&",
                s if s == &int => "System.Int32&",
                s if s == &n => "Unity.Hierarchy.HierarchyNode&",
                _ => "System.UInt32&",
            })
            .collect::<Vec<_>>();
        let (views, trees, node, publish) =
            (views.clone(), trees.clone(), node.clone(), publish.clone());
        vm.bind(MethodKey::new(FLAT, name, &params, true), move |vm, a| {
            let mut store = views.lock().map_err(|_| host("flattened hierarchy lock"))?;
            let id = a[0].as_native_int()? as usize;
            if matches!(name, "Destroy" | "Internal_Destroy") {
                if let Some(v) = store.remove(&id) {
                    if v.data != 0 {
                        vm.release_domain_storage(v.data)?;
                    }
                    vm.release_domain_storage(id)?;
                    if v.handle != 0 {
                        vm.free_gc_handle(v.handle)?;
                    }
                }
                return Ok(None);
            }
            let trees = trees.lock().map_err(|_| host("hierarchy lock"))?;
            if matches!(name, "Create_Injected" | "Internal_Create_Injected") {
                let tree = if split_owner {
                    id
                } else {
                    a[1].as_native_int()? as usize
                };
                if !trees.contains_key(&tree) {
                    return Err(argument("hierarchy"));
                }
                if !split_owner {
                    put(vm, &a[2], Value::NativeInt(0))?;
                    put(vm, &a[3], Value::I32(0))?;
                    put(vm, &a[4], Value::I32(0))?;
                }
                let p = vm.allocate_domain_storage(8, 8)?;
                store.insert(
                    p,
                    View {
                        tree,
                        handle: if split_owner { 0 } else { id as isize },
                        published: Arc::default(),
                        version: None,
                        data: 0,
                        work: None,
                    },
                );
                return Ok(Some(Value::NativeInt(p as isize)));
            }
            let v = store
                .get_mut(&id)
                .ok_or_else(|| host("flattened hierarchy disposed"))?;
            if name == "Internal_BindScriptingObject_Injected" {
                let next = if a[1].is_null() {
                    0
                } else {
                    vm.create_rooted_gc_handle(a[1].as_object()?)?
                };
                let old = std::mem::replace(&mut v.handle, next);
                if old != 0 {
                    vm.free_gc_handle(old)?;
                }
                return Ok(None);
            }
            let tree = trees
                .get(&v.tree)
                .ok_or_else(|| host("source hierarchy disposed"))?;
            let needed = v.version != Some(tree.version) || v.work.is_some();
            match name {
                "get_Updating_Injected" => {
                    return Ok(Some(Value::I32(i32::from(v.work.is_some()))));
                }
                "get_UpdateNeeded_Injected" => return Ok(Some(Value::I32(i32::from(needed)))),
                "Update_Injected"
                | "UpdateIncremental_Injected"
                | "UpdateIncrementalTimed_Injected" => {}
                _ => return v.published.query(vm, a, name, &node),
            }
            let full = name == "Update_Injected";
            let done = if full { None } else { Some(Value::I32(0)) };
            if !needed {
                return Ok(done);
            }
            let timed = name == "UpdateIncrementalTimed_Injected";
            let ms = if timed { a[1].as_f64()? } else { 0.0 };
            let start = std::time::Instant::now();
            let mut steps = 0;
            let snapshot = loop {
                if let Some(snapshot) = v.step(tree)? {
                    break snapshot;
                }
                steps += 1;
                // 2023.2 checks every step (0x11ad90c), 6000.7 every 64 (0x1ab01c7).
                if !full
                    && (!timed
                        || ((split_owner || steps % 64 == 0)
                            && start.elapsed().as_secs_f64() * 1000.0 >= ms))
                {
                    return Ok(Some(Value::I32(1)));
                }
            };
            let bytes = snapshot.encode(stride);
            let next = vm.allocate_domain_storage(bytes.len(), 8)?;
            let result = vm.write_native(next, &bytes).and_then(|_| {
                let Some(publish) = &publish else {
                    // 2023.2.22f1 Linux, DoUpdateIncremental 0x11ad72a:
                    // publish the completed vector directly to its managed owner.
                    let obj = vm
                        .resolve_gc_handle(&Value::NativeInt(v.handle))?
                        .ok_or_else(|| host("unbound flattened hierarchy"))?;
                    vm.set_field(obj, "m_NodesCount", Value::I32(snapshot.rows.len() as i32))?;
                    vm.set_field(obj, "m_Version", Value::I32(tree.version))?;
                    vm.set_field(obj, "m_NodesPtr", Value::NativeInt(next as isize))?;
                    return Ok(None);
                };
                vm.invoke(
                    publish.clone(),
                    &[
                        Value::NativeInt(v.handle),
                        Value::NativeInt(next as isize),
                        Value::I32(snapshot.rows.len() as i32),
                        Value::I32(tree.version),
                    ],
                )
            });
            if let Err(err) = result {
                vm.release_domain_storage(next)?;
                return Err(err);
            }
            if v.data != 0 {
                vm.release_domain_storage(v.data)?;
            }
            v.data = next;
            v.published = Arc::new(snapshot);
            v.version = Some(tree.version);
            Ok(done)
        });
    }
}

#[cfg(test)]
pub(super) fn exercise(
    vm: &mut Runtime,
    owner: &TypeHandle,
    tree: crysirror_dotnet::clr::ObjectRef,
    root: &Value,
    child: &Value,
    grand: &Value,
) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    let asm = owner.assembly;
    let ty = vm.find_type(asm, FLAT)?;
    let obj = vm.new_object(&ty)?;
    let _hold = vm.root(obj)?;
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
        let m = vm.find_method(asm, FLAT, name, args.len())?;
        let mut a = vec![Value::Object(obj)];
        a.extend_from_slice(args);
        vm.invoke(m, &a)
    };
    let number = |vm: &mut Runtime, name: &str, args: &[Value]| -> R<i32> {
        invoke(vm, name, args)?.unwrap().as_i32()
    };
    invoke(vm, ".ctor", &[Value::Object(tree)])?;
    assert_eq!(number(vm, "get_Count", &[])?, 0);
    assert_eq!(number(vm, "get_UpdateNeeded", &[])?, 1);
    assert_eq!(number(vm, "UpdateIncremental", &[])?, 1);
    assert_eq!(number(vm, "get_Updating", &[])?, 1);
    assert_eq!(number(vm, "get_Count", &[])?, 0);
    let add = vm.find_method(asm, OWNER, "Add", 1)?;
    let other = vm
        .invoke(add, &[Value::Object(tree), root.clone()])?
        .unwrap();
    let node = vm.find_type(asm, NODE)?;
    let flattened = obj;
    let obj = vm.box_value(other.clone(), &node)?.as_object()?;
    let _next = vm.root(obj)?;
    let next = Value::ByRef(ManagedByRef::Boxed(obj));
    invoke(vm, "Update", &[])?;
    assert_eq!(number(vm, "get_Count", &[])?, 4);
    assert_eq!(number(vm, "get_Updating", &[])?, 0);
    assert_eq!(number(vm, "get_UpdateNeeded", &[])?, 0);
    if let Ok(dirty) = vm.find_method(asm, OWNER, "SetDirty", 0) {
        vm.invoke(dirty, &[Value::Object(tree)])?;
        assert_eq!(number(vm, "get_UpdateNeeded", &[])?, 1);
        invoke(vm, "Update", &[])?;
        assert_eq!(number(vm, "get_UpdateNeeded", &[])?, 0);
    }
    let direct = vm
        .find_method(asm, FLAT, "Internal_Create_Injected", 1)
        .is_ok();
    model::exercise(vm, &ty, tree, flattened, child, grand, &next)?;
    // Read the published memory through the original ReadOnlyNativeVector
    // indexer. Querying our own node lookup table cannot verify its layout.
    for (index, key, depth, parent, sibling, children) in [
        (1, child, 0, -1, 2, 1),
        (2, grand, 1, -1, 1, 0),
        (3, &next, 0, -3, 1, 0),
    ] {
        let row = invoke(vm, "get_Item", &[Value::I32(index)])?.unwrap();
        let get = |vm: &mut Runtime, field: &str| {
            let m = vm.find_method(asm, ROW, field, 0)?;
            vm.invoke(m, std::slice::from_ref(&row))
        };
        assert_eq!(get(vm, "get_Node")?, Some(deref(vm, key)?));
        assert_eq!(get(vm, "get_Depth")?, Some(Value::I32(depth)));
        assert_eq!(get(vm, "get_ParentOffset")?, Some(Value::I32(parent)));
        assert_eq!(get(vm, "get_NextSiblingOffset")?, Some(Value::I32(sibling)));
        assert_eq!(get(vm, "get_ChildrenCount")?, Some(Value::I32(children)));
    }
    assert_eq!(number(vm, "IndexOf", &[grand.clone()])?, 2);
    assert_eq!(number(vm, "GetDepth", &[grand.clone()])?, 1);
    assert_eq!(number(vm, "GetChildrenCountRecursive", &[root.clone()])?, 3);
    assert_eq!(number(vm, "GetChildrenCount", &[root.clone()])?, 2);
    assert_eq!(
        invoke(vm, "GetNextSibling", &[child.clone()])?,
        Some(other.clone())
    );
    assert_eq!(
        invoke(vm, "GetParent", &[grand.clone()])?,
        Some(deref(vm, child)?)
    );
    if vm.find_method(asm, FLAT, "GetChild", 2).is_ok() {
        assert_eq!(
            invoke(vm, "GetChild", &[root.clone(), Value::I32(1)])?,
            Some(other)
        );
        assert_eq!(number(vm, "GetChildIndex", &[next.clone()])?, 1);
    }
    let remove = vm.find_method(asm, OWNER, "Remove", 1)?;
    vm.invoke(remove, &[Value::Object(tree), next.clone()])?;
    assert_eq!(number(vm, "UpdateIncremental", &[])?, 1);
    assert_eq!(number(vm, "Contains", &[next.clone()])?, 1);
    assert_eq!(number(vm, "get_Count", &[])?, 4);
    if direct {
        assert_eq!(number(vm, "UpdateIncrementalTimed", &[Value::F64(0.0)])?, 1);
        assert_eq!(number(vm, "get_Count", &[])?, 4);
        invoke(vm, "Update", &[])?;
    } else {
        assert_eq!(number(vm, "UpdateIncrementalTimed", &[Value::F64(0.0)])?, 0);
    }
    assert_eq!(number(vm, "get_Count", &[])?, 3);
    assert_eq!(number(vm, "Contains", &[next.clone()])?, 0);
    assert_eq!(number(vm, "IndexOf", &[next])?, -1);
    invoke(vm, "Dispose", &[])?;
    assert_eq!(number(vm, "get_IsCreated", &[])?, 0);
    Ok(())
}
