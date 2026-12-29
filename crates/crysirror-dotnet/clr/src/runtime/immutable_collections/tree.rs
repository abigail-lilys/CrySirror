//! Managed AVL storage. A frozen node is immutable, including every descendant.
//! Builders may mutate only unfrozen nodes; publication freezes the new spine.
//! Field byrefs retain their actual node owner, including its traced children.
use super::*;

pub(super) const ITEM: u32 = 0xfa23_0100;
pub(super) const VALUE: u32 = 0xfa23_0101;
pub(super) const LEFT: u32 = 0xfa23_0102;
pub(super) const RIGHT: u32 = 0xfa23_0103;
const HEIGHT: u32 = 0xfa23_0104;
const SIZE: u32 = 0xfa23_0105;
const FROZEN: u32 = 0xfa23_0106;

pub(super) fn is_empty(root: &Value) -> bool {
    matches!(root, Value::Null)
}
pub(super) fn size(vm: &Runtime, root: &Value) -> Result<i32> {
    if is_empty(root) {
        Ok(0)
    } else {
        number(vm, root, SIZE, 0)
    }
}
fn height(vm: &Runtime, root: &Value) -> Result<i32> {
    if is_empty(root) {
        Ok(0)
    } else {
        number(vm, root, HEIGHT, 0)
    }
}
pub(super) fn root(vm: &Runtime, this: &Value) -> Result<Value> {
    get(vm, this, TREE_ROOT)
}
pub(super) fn count(vm: &Runtime, this: &Value) -> Result<i32> {
    if number(vm, this, TREE_STORAGE, 0)? >= 3 {
        number(vm, this, TREE_COUNT, 0)
    } else {
        size(vm, &root(vm, this)?)
    }
}
pub(super) fn child(vm: &Runtime, node: &Value, which: u32) -> Result<Value> {
    get(vm, node, which)
}
pub(super) fn item(vm: &Runtime, node: &Value) -> Result<Value> {
    get(vm, node, ITEM)
}
pub(super) fn key(vm: &Runtime, node: &Value, kind: Family) -> Result<Value> {
    let item = item(vm, node)?;
    if kind.dictionary() {
        let Value::Struct(pair) = &item else {
            return Err(invalid("AVL dictionary entry"));
        };
        vm.ordered_pair_parts(&item, &pair.ty).map(|p| p.0)
    } else {
        Ok(item)
    }
}
fn allocate(
    vm: &mut Runtime,
    ty: TypeHandle,
    item: Value,
    value: Value,
    left: Value,
    right: Value,
    frozen: bool,
) -> VmResult<Value> {
    charge(vm, 1)?;
    let count = size(vm, &left)?
        .checked_add(size(vm, &right)?)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| Error::ResourceLimit("immutable AVL exceeds Int32 count".into()))?;
    let h = 1 + height(vm, &left)?.max(height(vm, &right)?);
    let fields = HashMap::from_iter([
        (field(&ty, ITEM), item),
        (field(&ty, VALUE), value),
        (field(&ty, LEFT), left),
        (field(&ty, RIGHT), right),
        (field(&ty, HEIGHT), Value::I32(h)),
        (field(&ty, SIZE), Value::I32(count)),
        (field(&ty, FROZEN), Value::I32(i32::from(frozen))),
    ]);
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?);
    // Recursive updates can call user comparers after creating an unattached
    // branch. Keep new nodes alive until the enclosing intrinsic completes.
    vm.transient_roots.push(value.clone());
    Ok(value)
}
pub(super) fn node(
    vm: &mut Runtime,
    ty: &TypeHandle,
    kind: Family,
    item: Value,
    left: Value,
    right: Value,
    frozen: bool,
) -> VmResult<Value> {
    let element = element(vm, ty, kind);
    let node_ty = generic(vm, "UnityClr.ImmutableAvlNode`1", &[element.clone()]);
    let value = if kind.dictionary() {
        let (key, value) = vm.ordered_pair_parts(&item, &element)?;
        if kind == Family::SortedDictionary {
            // Node's constructor validates even a null key smuggled through
            // an IDictionary's temporary SortedDictionary constructor.
            null_item(vm, &key, "key")?;
        }
        value
    } else {
        Value::Null
    };
    allocate(vm, node_ty, item, value, left, right, frozen)
}
pub(super) fn mutate(
    vm: &mut Runtime,
    node: &Value,
    left: Option<Value>,
    right: Option<Value>,
    item: Option<Value>,
) -> VmResult<Value> {
    let left = left.unwrap_or(child(vm, node, LEFT)?);
    let right = right.unwrap_or(child(vm, node, RIGHT)?);
    let item = item.unwrap_or(self::item(vm, node)?);
    if number(vm, node, FROZEN, 0)? != 0 {
        let ty = vm.value_type(node)?;
        let value = get(vm, node, VALUE)?;
        return allocate(vm, ty, item, value, left, right, false);
    }
    charge(vm, 1)?;
    let count = size(vm, &left)?
        .checked_add(size(vm, &right)?)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(|| Error::ResourceLimit("immutable AVL exceeds Int32 count".into()))?;
    let h = 1 + height(vm, &left)?.max(height(vm, &right)?);
    put(vm, node, LEFT, left)?;
    put(vm, node, RIGHT, right)?;
    put(vm, node, ITEM, item)?;
    put(vm, node, SIZE, Value::I32(count))?;
    put(vm, node, HEIGHT, Value::I32(h))?;
    // A rotation can detach an existing unfrozen node from the receiver's old
    // root before a later callback. The operation still owns that node.
    vm.transient_roots.push(node.clone());
    Ok(node.clone())
}
fn factor(vm: &Runtime, node: &Value) -> Result<i32> {
    Ok(height(vm, &child(vm, node, RIGHT)?)? - height(vm, &child(vm, node, LEFT)?)?)
}
fn rotate_left(vm: &mut Runtime, node: &Value) -> VmResult<Value> {
    let right = child(vm, node, RIGHT)?;
    let middle = child(vm, &right, LEFT)?;
    let left = mutate(vm, node, None, Some(middle), None)?;
    mutate(vm, &right, Some(left), None, None)
}
fn rotate_right(vm: &mut Runtime, node: &Value) -> VmResult<Value> {
    let left = child(vm, node, LEFT)?;
    let middle = child(vm, &left, RIGHT)?;
    let right = mutate(vm, node, Some(middle), None, None)?;
    mutate(vm, &left, None, Some(right), None)
}
pub(super) fn balance(vm: &mut Runtime, node: Value, many: bool) -> VmResult<Value> {
    if is_empty(&node) {
        return Ok(node);
    }
    let f = factor(vm, &node)?;
    let mut result = if f >= 2 {
        let right = child(vm, &node, RIGHT)?;
        if factor(vm, &right)? < 0 {
            let next = rotate_right(vm, &right)?;
            let next = mutate(vm, &node, None, Some(next), None)?;
            rotate_left(vm, &next)?
        } else {
            rotate_left(vm, &node)?
        }
    } else if f <= -2 {
        let left = child(vm, &node, LEFT)?;
        if factor(vm, &left)? > 0 {
            let next = rotate_left(vm, &left)?;
            let next = mutate(vm, &node, Some(next), None, None)?;
            rotate_right(vm, &next)?
        } else {
            rotate_right(vm, &node)?
        }
    } else {
        return Ok(node);
    };
    if many {
        let which = if f > 0 { LEFT } else { RIGHT };
        let next = child(vm, &result, which)?;
        let next = balance(vm, next, true)?;
        result = if which == LEFT {
            mutate(vm, &result, Some(next), None, None)?
        } else {
            mutate(vm, &result, None, Some(next), None)?
        };
        result = balance(vm, result, true)?;
    }
    Ok(result)
}
pub(super) fn freeze(vm: &mut Runtime, root: &Value) -> VmResult<()> {
    if is_empty(root) || number(vm, root, FROZEN, 0)? != 0 {
        return Ok(());
    }
    charge(vm, 1)?;
    freeze(vm, &child(vm, root, LEFT)?)?;
    freeze(vm, &child(vm, root, RIGHT)?)?;
    if let Value::Struct(record) = item(vm, root)? {
        if let Some(rest) = record.fields.get(&field(&record.ty, hash_tree::REST)) {
            freeze(vm, rest)?;
        }
    }
    put(vm, root, FROZEN, Value::I32(1))?;
    Ok(())
}
pub(super) fn from_ordered(
    vm: &mut Runtime,
    ty: &TypeHandle,
    kind: Family,
    items: &[Value],
) -> VmResult<Value> {
    if items.is_empty() {
        return Ok(Value::Null);
    }
    if items.len() > i32::MAX as usize {
        return Err(Error::ResourceLimit("AVL count".into()).into());
    }
    let middle = items.len() / 2;
    let left = from_ordered(vm, ty, kind, &items[..middle])?;
    let right = from_ordered(vm, ty, kind, &items[middle + 1..])?;
    node(vm, ty, kind, items[middle].clone(), left, right, true)
}
pub(super) fn from_items(
    vm: &mut Runtime,
    ty: TypeHandle,
    kind: Family,
    items: Vec<Value>,
    cmp: Value,
    vcmp: Value,
) -> VmResult<Value> {
    vm.transient_roots.extend_from_slice(&items);
    let root = if hash_tree::hash_kind(kind) {
        let root = hash_tree::build(vm, &ty, kind, &items, &cmp, &vcmp, false)?;
        freeze(vm, &root)?;
        root
    } else {
        from_ordered(vm, &ty, kind, &items)?
    };
    wrap(vm, ty, kind, root, items.len() as i32, cmp, vcmp)
}
pub(super) fn wrap(
    vm: &mut Runtime,
    ty: TypeHandle,
    kind: Family,
    root: Value,
    count: i32,
    cmp: Value,
    vcmp: Value,
) -> VmResult<Value> {
    let mode = match kind {
        Family::List => 1,
        Family::SortedSet => 2,
        Family::Dictionary => 4,
        Family::HashSet => 5,
        _ => 3,
    };
    let fields = HashMap::from_iter([
        (field(&ty, TREE_ROOT), root),
        (field(&ty, TREE_COUNT), Value::I32(count)),
        (field(&ty, TREE_STORAGE), Value::I32(mode)),
        (field(&ty, KEY_COMPARER), cmp),
        (field(&ty, VALUE_COMPARER), vcmp),
        (field(&ty, VERSION), Value::I32(0)),
        (field(&ty, CACHED), Value::Null),
    ]);
    let result = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?);
    vm.transient_roots.push(result.clone());
    Ok(result)
}
pub(super) fn commit(vm: &mut Runtime, receiver: &Value, root: Value, count: i32) -> VmResult<()> {
    let version = expected_version(vm, receiver)?.wrapping_add(1);
    put(vm, receiver, VERSION, Value::I32(version))?;
    if self::root(vm, receiver)? != root {
        put(vm, receiver, CACHED, Value::Null)?;
        put(vm, receiver, TREE_ROOT, root)?;
    }
    put(vm, receiver, TREE_COUNT, Value::I32(count))?;
    // No obsolete flattened backing is allowed to keep removed objects alive.
    for token in [DATA, HASHES, VALUES, KEYS] {
        put(vm, receiver, token, Value::Null)?;
    }
    Ok(())
}
pub(super) fn publish(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
    root: Value,
    count: i32,
) -> VmResult<Option<Value>> {
    if builder {
        commit(vm, receiver, root, count)?;
        return Ok(None);
    }
    if root == self::root(vm, receiver)? {
        return Ok(Some(vm.deref(receiver)?));
    }
    freeze(vm, &root)?;
    let own = own_type(vm, ty, kind);
    let cmp = get(vm, receiver, KEY_COMPARER)?;
    let vcmp = get(vm, receiver, VALUE_COMPARER)?;
    if is_empty(&root) && matches!(cmp, Value::Null) && matches!(vcmp, Value::Null) {
        return empty(vm, &own, kind).map(Some);
    }
    wrap(vm, own, kind, root, count, cmp, vcmp).map(Some)
}
pub(super) fn to_builder(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Value> {
    let ty = generic(vm, &(kind.name().to_owned() + "+Builder"), &ty.generic_args);
    let result = wrap(
        vm,
        ty,
        kind,
        root(vm, receiver)?,
        count(vm, receiver)?,
        get(vm, receiver, KEY_COMPARER)?,
        get(vm, receiver, VALUE_COMPARER)?,
    )?;
    put(vm, &result, CACHED, vm.deref(receiver)?)?;
    Ok(result)
}
pub(super) fn to_immutable(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Value> {
    let cache = get(vm, receiver, CACHED)?;
    if !matches!(cache, Value::Null) {
        return Ok(cache);
    }
    let count = count(vm, receiver)?;
    let hash = hash_tree::hash_kind(kind);
    // A failed bulk update can mutate an unfrozen hash tree without publishing
    // its count. Subsequent removals may therefore make Count negative. The
    // hash builders' static Wrap validates it before freezing any node.
    if hash && count < 0 {
        return Err(parameter(vm, "System.ArgumentOutOfRangeException", "count"));
    }
    let root = root(vm, receiver)?;
    freeze(vm, &root)?;
    let own = own_type(vm, ty, kind);
    let cmp = get(vm, receiver, KEY_COMPARER)?;
    let vcmp = get(vm, receiver, VALUE_COMPARER)?;
    let result =
        if !hash && is_empty(&root) && matches!(cmp, Value::Null) && matches!(vcmp, Value::Null) {
            empty(vm, &own, kind)?
        } else {
            // Hash builders publish a new wrapper even for an empty root. Their
            // initial ToBuilder cache, when present, was returned above.
            wrap(vm, own, kind, root, count, cmp, vcmp)?
        };
    put(vm, receiver, CACHED, result.clone())?;
    Ok(result)
}
pub(super) fn snapshot(vm: &Runtime, receiver: &Value) -> Result<Snapshot> {
    let data = vm.deref(receiver)?.as_object()?;
    let root = root(vm, receiver)?;
    let mut roots = vec![vm.heap.root(data)?];
    let mut stack = Vec::new();
    let mut current = root;
    let mut values = Vec::new();
    let hash = number(vm, receiver, TREE_STORAGE, 0)? >= 4;
    while !is_empty(&current) || !stack.is_empty() {
        while !is_empty(&current) {
            stack.push(current.clone());
            current = child(vm, &current, LEFT)?;
        }
        let node = stack.pop().ok_or_else(|| invalid("AVL traversal stack"))?;
        let entry = item(vm, &node)?;
        if hash {
            hash_tree::append_values(vm, &entry, &mut values)?;
        } else {
            values.push(entry);
        }
        current = child(vm, &node, RIGHT)?;
    }
    let mut objects = HashSet::default();
    for value in &values {
        value.visit_object_refs(|o| {
            objects.insert(o);
        });
    }
    for object in objects {
        roots.push(vm.heap.root(object)?);
    }
    Ok(Snapshot {
        data,
        _roots: roots,
        values,
    })
}
pub(super) fn at(vm: &mut Runtime, mut root: Value, mut index: i32) -> VmResult<Value> {
    while !is_empty(&root) {
        charge(vm, 1)?;
        let left = child(vm, &root, LEFT)?;
        let n = size(vm, &left)?;
        if index == n {
            return Ok(root);
        }
        if index < n {
            root = left;
        } else {
            index -= n + 1;
            root = child(vm, &root, RIGHT)?;
        }
    }
    Err(invalid("AVL index escaped validated range").into())
}
pub(super) fn address(vm: &mut Runtime, node: &Value, value: bool) -> Result<Value> {
    Ok(Value::ByRef(ManagedByRef::Field {
        object: node.as_object()?,
        field: (field(&vm.value_type(node)?, if value { VALUE } else { ITEM })).into(),
    }))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
) -> Option<VmResult<Option<Value>>> {
    if !kind.tree() {
        return None;
    }
    if e.name == "Clear" {
        return Some((|| {
            require(p.is_empty(), e)?;
            if builder {
                require(*r == TypeHandle::builtin(1), e)?;
            } else if *r == TypeHandle::builtin(1) {
                return Err(readonly());
            } else {
                let declared = vm.base_type_name(&e.owner)?;
                let own = own_type(vm, ty, kind);
                require(
                    *r == if declared.starts_with("System.Collections.Immutable.IImmutable") {
                        e.owner.clone()
                    } else {
                        own
                    },
                    e,
                )?;
            }
            publish(vm, &args[0], ty, kind, builder, Value::Null, 0)
        })());
    }
    if kind == Family::List {
        tree_list::call(vm, e, args, p, r, ty, builder)
    } else {
        tree_keyed::call(vm, e, args, p, r, ty, kind, builder)
    }
}
