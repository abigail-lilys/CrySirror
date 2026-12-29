//! Cursors hold managed node identities and a shared traced traversal stack.
//! Struct copies share the stack lease, just like the CLR's secure pooled stack.
use super::*;
const STACK: u32 = 0xfa23_0120;
const REMAINING: u32 = 0xfa23_0121;
const LIMIT: u32 = 0xfa23_0122;
const REVERSE: u32 = 0xfa23_0123;
pub(super) const CHILD: u32 = 0xfa23_0124;
const BUCKET: u32 = 0xfa23_0125;
const BUCKET_MODE: u32 = 0xfa23_0126;
const INNER: u32 = 0xfa23_0127;
const REVERSE_VIEW: &str = "UnityClr.ImmutableSortedSetReverse`1";

pub(super) fn recognizes(name: &str) -> bool {
    name == REVERSE_VIEW
}
pub(super) fn parents(ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    vec![(
        "System.Collections.Generic.IEnumerable`1",
        (ty.generic_args.clone()).into(),
    )]
}
fn stack_new(vm: &mut Runtime, height: usize) -> VmResult<Value> {
    let ty = vm.builtin_type("UnityClr.ImmutableTraversalStack");
    let data = vm.make_array(TypeHandle::builtin(28), vec![Value::Null; height.max(1)])?;
    let fields = HashMap::from_iter([
        (field(&ty, DATA), Value::Object(data)),
        (field(&ty, POSITION), Value::I32(0)),
        (field(&ty, DISPOSED), Value::I32(0)),
    ]);
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn clear(vm: &mut Runtime, stack: &Value) -> Result<()> {
    let data = get(vm, stack, DATA)?.as_object()?;
    if let ObjectData::Array { elements, .. } = vm.heap.get_mut(data)? {
        elements.fill(0, elements.len(), &Value::Null)?;
    }
    put(vm, stack, POSITION, Value::I32(0))
}
fn push(vm: &mut Runtime, stack: &Value, value: Value) -> VmResult<()> {
    charge(vm, 1)?;
    let mut data = get(vm, stack, DATA)?.as_object()?;
    let count = number(vm, stack, POSITION, 0)? as usize;
    let capacity = match vm.heap.get(data)? {
        ObjectData::Array { elements, .. } => elements.len(),
        _ => return Err(invalid("AVL stack backing").into()),
    };
    if count == capacity {
        let mut items = array_values(vm, data)?;
        items.resize(capacity.saturating_mul(2).max(count + 1), Value::Null);
        data = vm.make_array(TypeHandle::builtin(28), items)?;
        put(vm, stack, DATA, Value::Object(data))?;
    }
    if let ObjectData::Array { elements, .. } = vm.heap.get_mut(data)? {
        elements.set(count, value)?;
    }
    put(vm, stack, POSITION, Value::I32(count as i32 + 1))?;
    Ok(())
}
fn pop(vm: &mut Runtime, stack: &Value) -> Result<Value> {
    let count = number(vm, stack, POSITION, 0)?;
    if count == 0 {
        return Ok(Value::Null);
    }
    let data = get(vm, stack, DATA)?.as_object()?;
    let value = match vm.heap.get_mut(data)? {
        ObjectData::Array { elements, .. } => {
            {
                let old = elements.at(count as usize - 1);
                elements.set(count as usize - 1, Value::Null)?;
                old
            }
        }
        _ => return Err(invalid("AVL stack backing")),
    };
    put(vm, stack, POSITION, Value::I32(count - 1))?;
    Ok(value)
}
fn push_branch(vm: &mut Runtime, stack: &Value, mut node: Value, reverse: bool) -> VmResult<()> {
    while !tree::is_empty(&node) {
        push(vm, stack, node.clone())?;
        node = tree::child(vm, &node, if reverse { tree::RIGHT } else { tree::LEFT })?;
    }
    Ok(())
}
pub(super) fn range_cursor(
    vm: &mut Runtime,
    root: Value,
    owner: Value,
    ty: &TypeHandle,
    start: i32,
    count: i32,
    reverse: bool,
) -> VmResult<Value> {
    let cursor = create(vm, root.clone(), owner, ty, Family::List, true, reverse, 0)?;
    vm.transient_roots.push(cursor.clone());
    put(vm, &cursor, REMAINING, Value::I32(count))?;
    put(vm, &cursor, LIMIT, Value::I32(count))?;
    let stack = get(vm, &cursor, STACK)?;
    if !matches!(stack, Value::Null) {
        clear(vm, &stack)?;
        let mut node = root.clone();
        let mut skip = if reverse {
            tree::size(vm, &root)? - start - 1
        } else {
            start
        };
        while !tree::is_empty(&node) {
            let before = tree::child(vm, &node, if reverse { tree::RIGHT } else { tree::LEFT })?;
            let count = tree::size(vm, &before)?;
            if skip <= count {
                push(vm, &stack, node.clone())?;
                if skip == count {
                    break;
                }
                node = before;
            } else {
                skip -= count + 1;
                node = tree::child(vm, &node, if reverse { tree::LEFT } else { tree::RIGHT })?;
            }
        }
    }
    Ok(cursor)
}
pub(super) fn create(
    vm: &mut Runtime,
    root: Value,
    owner: Value,
    ty: &TypeHandle,
    kind: Family,
    boxed: bool,
    reverse: bool,
    mode: i32,
) -> VmResult<Value> {
    let enumty = generic(
        vm,
        &(kind.name().to_owned() + "+Enumerator"),
        &ty.generic_args,
    );
    let count = tree::size(vm, &root)?;
    let stack = if count > 0 || kind == Family::SortedSet {
        stack_new(vm, 8)?
    } else {
        Value::Null
    };
    if !matches!(stack, Value::Null) {
        push_branch(vm, &stack, root.clone(), reverse)?;
    }
    let version = if matches!(owner, Value::Null) {
        -1
    } else {
        expected_version(vm, &owner)?
    };
    let fields = HashMap::from_iter([
        (field(&enumty, TREE_ROOT), root),
        (field(&enumty, TREE_STORAGE), Value::I32(1)),
        (field(&enumty, OWNER), owner),
        (field(&enumty, VERSION), Value::I32(version)),
        (field(&enumty, STACK), stack),
        (field(&enumty, CURRENT), Value::Null),
        (field(&enumty, REMAINING), Value::I32(count)),
        (field(&enumty, LIMIT), Value::I32(count)),
        (field(&enumty, REVERSE), Value::I32(i32::from(reverse))),
        (field(&enumty, MODE), Value::I32(mode)),
        (field(&enumty, DISPOSED), Value::I32(0)),
        (field(&enumty, BUCKET), Value::Null),
        (field(&enumty, BUCKET_MODE), Value::I32(0)),
        (field(&enumty, INNER), Value::Null),
    ]);
    let value = Value::Struct(Box::new(StructValue {
        ty: enumty.clone(),
        fields: fields.into(),
    }));
    if boxed {
        Ok(Value::Object(
            vm.heap.allocate(ObjectData::Boxed { ty: enumty, value })?,
        ))
    } else {
        Ok(value)
    }
}
pub(super) fn new(
    vm: &mut Runtime,
    e: &ExternalMethod,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
    returned: &TypeHandle,
) -> VmResult<Value> {
    let declared = vm.base_type_name(&e.owner)?;
    let generic = declared == "System.Collections.Generic.IEnumerable`1";
    let owner = if builder && !(kind == Family::SortedSet && generic) {
        vm.deref(receiver)?
    } else {
        Value::Null
    };
    let public = vm.base_type_name(returned)?.ends_with("+Enumerator");
    let root = tree::root(vm, receiver)?;
    create(
        vm,
        root,
        owner,
        ty,
        kind,
        !public,
        false,
        i32::from(declared == "System.Collections.IDictionary"),
    )
}
fn check(vm: &Runtime, this: &Value) -> VmResult<()> {
    let stack = get(vm, this, STACK)?;
    if number(vm, this, TREE_STORAGE, 0)? == 0
        || number(vm, this, DISPOSED, 0)? != 0
        || !matches!(stack, Value::Null) && number(vm, &stack, DISPOSED, 0)? != 0
    {
        return Err(managed("System.ObjectDisposedException", "enumerator").into());
    }
    Ok(())
}
pub(super) fn dispose(vm: &mut Runtime, this: &Value) -> VmResult<()> {
    if !matches!(get(vm, this, INNER)?, Value::Null) {
        let inner = inner_address(vm, this)?;
        dispose(vm, &inner)?;
    }
    let stack = get(vm, this, STACK)?;
    if !matches!(stack, Value::Null) && number(vm, &stack, DISPOSED, 0)? == 0 {
        clear(vm, &stack)?;
        put(vm, &stack, DISPOSED, Value::I32(1))?;
    }
    for slot in [STACK, TREE_ROOT, CURRENT] {
        put(vm, this, slot, Value::Null)?;
    }
    put(vm, this, DISPOSED, Value::I32(1))?;
    Ok(())
}
pub(super) fn advance(vm: &mut Runtime, this: &Value, kind: Family) -> VmResult<bool> {
    check(vm, this)?;
    let owner = get(vm, this, OWNER)?;
    if !matches!(owner, Value::Null) {
        check_version(vm, &owner, number(vm, this, VERSION, 0)?)?;
    }
    if hash_tree::hash_kind(kind) {
        return hash_advance(vm, this, kind);
    }
    advance_nodes(vm, this, kind)
}
fn advance_nodes(vm: &mut Runtime, this: &Value, kind: Family) -> VmResult<bool> {
    let stack = get(vm, this, STACK)?;
    if matches!(stack, Value::Null) || kind == Family::List && number(vm, this, REMAINING, 0)? == 0
    {
        put(vm, this, CURRENT, Value::Null)?;
        return Ok(false);
    }
    let node = pop(vm, &stack)?;
    put(vm, this, CURRENT, node.clone())?;
    if tree::is_empty(&node) {
        return Ok(false);
    }
    let reverse = number(vm, this, REVERSE, 0)? != 0;
    let next = tree::child(vm, &node, if reverse { tree::LEFT } else { tree::RIGHT })?;
    push_branch(vm, &stack, next, reverse)?;
    if kind == Family::List {
        let left = number(vm, this, REMAINING, 0)?;
        put(vm, this, REMAINING, Value::I32(left - 1))?;
    }
    Ok(true)
}
pub(super) fn current(vm: &Runtime, this: &Value) -> VmResult<Value> {
    check(vm, this)?;
    let bucket = get(vm, this, BUCKET)?;
    if !matches!(bucket, Value::Null) {
        return match number(vm, this, BUCKET_MODE, 0)? {
            1 => hash_tree::first(vm, &bucket).map_err(Into::into),
            2 => current(vm, &get(vm, this, INNER)?),
            _ => Err(managed(
                "System.InvalidOperationException",
                "enumerator has no current element",
            )
            .into()),
        };
    }
    let node = get(vm, this, CURRENT)?;
    if tree::is_empty(&node) {
        return Err(managed(
            "System.InvalidOperationException",
            "enumerator has no current element",
        )
        .into());
    }
    tree::item(vm, &node).map_err(Into::into)
}
fn reset(vm: &mut Runtime, this: &Value, kind: Family) -> VmResult<()> {
    check(vm, this)?;
    let owner = get(vm, this, OWNER)?;
    let version = if matches!(owner, Value::Null) {
        -1
    } else {
        expected_version(vm, &owner)?
    };
    put(vm, this, VERSION, Value::I32(version))?;
    let count = number(vm, this, LIMIT, 0)?;
    put(vm, this, REMAINING, Value::I32(count))?;
    if kind != Family::List {
        put(vm, this, CURRENT, Value::Null)?;
    }
    if hash_tree::hash_kind(kind) {
        if !matches!(get(vm, this, INNER)?, Value::Null) {
            let inner = inner_address(vm, this)?;
            dispose(vm, &inner)?;
        }
        put(vm, this, INNER, Value::Null)?;
        put(vm, this, BUCKET, Value::Null)?;
        put(vm, this, BUCKET_MODE, Value::I32(0))?;
    }
    let stack = get(vm, this, STACK)?;
    if !matches!(stack, Value::Null) {
        clear(vm, &stack)?;
        let root = tree::root(vm, this)?;
        let reverse = number(vm, this, REVERSE, 0)? != 0;
        push_branch(vm, &stack, root, reverse)?;
    }
    Ok(())
}
fn inner_address(vm: &mut Runtime, this: &Value) -> Result<Value> {
    let parent = match this {
        Value::ByRef(reference) => reference.clone(),
        Value::Object(object) => ManagedByRef::Boxed(*object),
        _ => return Err(invalid("hash cursor requires addressable storage")),
    };
    let actual = vm.deref(this)?;
    let ty = vm.value_type(&actual)?;
    Ok(Value::ByRef(ManagedByRef::StructField {
        parent: Box::new(parent),
        field: field(&ty, INNER).into(),
    }))
}
fn hash_advance(vm: &mut Runtime, this: &Value, kind: Family) -> VmResult<bool> {
    let mut mode = number(vm, this, BUCKET_MODE, 0)?;
    if mode == 1 {
        let bucket = get(vm, this, BUCKET)?;
        let rest = hash_tree::rest(vm, &bucket)?;
        if tree::is_empty(&rest) {
            mode = 3;
            put(vm, this, BUCKET_MODE, Value::I32(3))?;
        } else {
            let actual = vm.deref(this)?;
            let ty = vm.value_type(&actual)?;
            let element = element(vm, &ty, kind);
            let list = generic(vm, Family::List.name(), &[element]);
            let inner = create(vm, rest, Value::Null, &list, Family::List, false, false, 0)?;
            put(vm, this, INNER, inner)?;
            put(vm, this, BUCKET_MODE, Value::I32(2))?;
            mode = 2;
        }
    }
    if mode == 2 {
        let inner = inner_address(vm, this)?;
        if advance(vm, &inner, Family::List)? {
            return Ok(true);
        }
    }
    if advance_nodes(vm, this, Family::SortedDictionary)? {
        let node = get(vm, this, CURRENT)?;
        let bucket = tree::item(vm, &node)?;
        put(vm, this, BUCKET, bucket)?;
        put(vm, this, BUCKET_MODE, Value::I32(1))?;
        // Advancing to a new bucket copies a fresh bucket enumerator. The CLR
        // leaves a previous copied struct's stack lease valid until disposed.
        put(vm, this, INNER, Value::Null)?;
        return Ok(true);
    }
    Ok(false)
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Option<Value>> {
    require(p.is_empty() && e.method_args.is_empty(), e)?;
    let this = &args[0];
    let void = TypeHandle::builtin(1);
    let boolean_ty = TypeHandle::builtin(2);
    let object = TypeHandle::builtin(28);
    match e.name.as_str() {
        "Dispose" => {
            require(*r == void, e)?;
            dispose(vm, this)?;
            Ok(None)
        }
        "MoveNext" => {
            require(*r == boolean_ty, e)?;
            advance(vm, this, kind).map(boolean)
        }
        "Reset" => {
            require(*r == void, e)?;
            reset(vm, this, kind)?;
            Ok(None)
        }
        "get_Current" | "get_Entry" | "get_Key" | "get_Value" => {
            let declared = vm.base_type_name(&e.owner)?;
            let ng = declared == "System.Collections.IEnumerator"
                || declared == "System.Collections.IDictionaryEnumerator";
            let element = element(vm, ty, kind);
            let value = current(vm, this)?;
            if e.name == "get_Current" {
                require(*r == if ng { object.clone() } else { element.clone() }, e)?;
                if !ng {
                    return Ok(Some(value));
                }
                if !kind.dictionary() || number(vm, this, MODE, 0)? == 0 {
                    return vm
                        .box_for_type(value, &element)
                        .map(Some)
                        .map_err(Into::into);
                }
            }
            require(kind.dictionary(), e)?;
            let (key, value) = vm.ordered_pair_parts(&value, &element)?;
            if e.name == "get_Key" {
                require(*r == object, e)?;
                return vm
                    .box_for_type(key, &ty.generic_args[0])
                    .map(Some)
                    .map_err(Into::into);
            }
            if e.name == "get_Value" {
                require(*r == object, e)?;
                return vm
                    .box_for_type(value, &ty.generic_args[1])
                    .map(Some)
                    .map_err(Into::into);
            }
            let entry = vm.builtin_type("System.Collections.DictionaryEntry");
            let key = vm.box_for_type(key, &ty.generic_args[0])?;
            vm.transient_roots.push(key.clone());
            let value = vm.box_for_type(value, &ty.generic_args[1])?;
            let value = vm.ordered_pair(&entry, key, value);
            if e.name == "get_Current" {
                vm.box_for_type(value, &entry).map(Some).map_err(Into::into)
            } else {
                require(*r == entry, e)?;
                Ok(Some(value))
            }
        }
        _ => Err(unsupported(e)),
    }
}
pub(super) fn reverse_view(vm: &mut Runtime, root: Value, ty: &TypeHandle) -> VmResult<Value> {
    let ty = generic(vm, REVERSE_VIEW, &ty.generic_args);
    let fields = HashMap::from_iter([(field(&ty, TREE_ROOT), root)]);
    Ok(Value::Object(
        vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
    ))
}
pub(super) fn view_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let generic = generic(
        vm,
        "System.Collections.Generic.IEnumerator`1",
        &ty.generic_args,
    );
    let ng = vm.builtin_type("System.Collections.IEnumerator");
    require(
        e.name == "GetEnumerator" && p.is_empty() && (*r == generic || *r == ng),
        e,
    )?;
    let root = tree::root(vm, &args[0])?;
    create(vm, root, Value::Null, ty, Family::SortedSet, true, true, 0).map(Some)
}
