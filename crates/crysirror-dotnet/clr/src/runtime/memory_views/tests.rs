use super::*;
use crate::heap::{GcHandleKind, NativeScalar};

fn span_type(vm: &mut Runtime, element: TypeHandle, readonly: bool) -> TypeHandle {
    let mut ty = vm.builtin_type(if readonly {
        "System.ReadOnlySpan`1"
    } else {
        "System.Span`1"
    });
    ty.generic_args = vec![element];
    ty
}

fn int_bytes(vm: &mut Runtime, values: &[i32]) -> (ObjectRef, Value) {
    let owner = vm
        .make_array(
            TypeHandle::builtin(8),
            values.iter().copied().map(Value::I32).collect(),
        )
        .unwrap();
    let source_type = span_type(vm, TypeHandle::builtin(8), false);
    let target_type = span_type(vm, TypeHandle::builtin(5), false);
    let source = vm
        .span_from_array(&source_type, Value::Object(owner), 0, None)
        .unwrap();
    let alias = vm
        .memory_view_cast(
            &source,
            &TypeHandle::builtin(8),
            &TypeHandle::builtin(5),
            &target_type,
        )
        .unwrap();
    (owner, alias)
}

#[test]
fn aliases_work_without_any_additional_managed_object_or_payload_budget() {
    let mut vm = Runtime::new();
    let owner = vm
        .make_array(
            TypeHandle::builtin(8),
            vec![Value::I32(0x12345678), Value::I32(-1)],
        )
        .unwrap();
    let source_type = span_type(&mut vm, TypeHandle::builtin(8), false);
    let byte_type = span_type(&mut vm, TypeHandle::builtin(5), false);
    let source = vm
        .span_from_array(&source_type, Value::Object(owner), 0, None)
        .unwrap();
    let usage = vm.heap.resource_usage().unwrap();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_live_objects = Some(usage.live_objects);
    limits.max_live_payload_bytes = Some(usage.live_payload_bytes);
    vm.heap.set_resource_limits(limits).unwrap();
    let alias = vm
        .memory_view_cast(
            &source,
            &TypeHandle::builtin(8),
            &TypeHandle::builtin(5),
            &byte_type,
        )
        .unwrap();
    let expected: Vec<_> = [0x12345678i32, -1]
        .into_iter()
        .flat_map(i32::to_ne_bytes)
        .map(|b| Value::I32(b as i32))
        .collect();
    assert_eq!(vm.span_elements(&alias).unwrap().1, expected);
    let changed: Vec<_> = [17i32, -72]
        .into_iter()
        .flat_map(i32::to_ne_bytes)
        .map(|b| Value::I32(b as i32))
        .collect();
    vm.span_write_values(&alias, 0, &changed).unwrap();
    assert_eq!(
        vm.array_elements(&Value::Object(owner)).unwrap(),
        [Value::I32(17), Value::I32(-72)]
    );
    let restored = vm
        .memory_view_cast(
            &alias,
            &TypeHandle::builtin(5),
            &TypeHandle::builtin(8),
            &source_type,
        )
        .unwrap();
    assert!(vm.span_storage_equal(&source, &restored).unwrap());
    assert_eq!(vm.heap.resource_usage().unwrap(), usage);
}

#[test]
fn interior_alias_is_a_gc_root_and_expired_descriptors_are_rejected() {
    let mut vm = Runtime::new();
    let (owner, alias) = int_bytes(&mut vm, &[0x12345678]);
    let address = vm.span_element_address(&alias, 2).unwrap();
    vm.transient_roots.push(Value::ByRef(address.clone()));
    vm.collect_garbage().unwrap();
    assert!(vm.heap.is_live(owner));
    assert_eq!(
        vm.read_byref(&address).unwrap(),
        Value::I32(0x12345678i32.to_ne_bytes()[2] as i32)
    );
    vm.transient_roots.clear();
    vm.collect_garbage().unwrap();
    assert!(!vm.heap.is_live(owner));
    assert!(vm.read_byref(&address).is_err());
    assert!(vm.write_byref(&address, Value::I32(7)).is_err());
    assert!(vm.span_elements(&alias).is_err());
}

#[test]
fn a_later_invalid_source_value_cannot_partially_publish_a_batch_write() {
    let mut vm = Runtime::new();
    let (owner, alias) = int_bytes(&mut vm, &[0x11223344, 0x55667788]);
    let ObjectData::Array { elements, .. } = vm.heap.get_mut(owner).unwrap() else {
        unreachable!()
    };
    elements.set(1, Value::Null)?;
    let original = vm.array_elements(&Value::Object(owner)).unwrap();
    assert!(vm
        .span_write_values(&alias, 0, &vec![Value::I32(0); 8])
        .is_err());
    assert_eq!(vm.array_elements(&Value::Object(owner)).unwrap(), original);
    assert!(vm
        .span_write_values(&alias, 0, &[Value::I32(0), Value::Null])
        .is_err());
    assert_eq!(vm.array_elements(&Value::Object(owner)).unwrap(), original);
}

#[test]
fn forged_span_shapes_and_readonly_storage_reject_without_mutation() {
    let mut vm = Runtime::new();
    let (owner, alias) = int_bytes(&mut vm, &[0x12345678]);
    let (byte_type, descriptor, _, _) = vm.span_parts(&alias).unwrap();
    let original = vm.array_elements(&Value::Object(owner)).unwrap();
    let mut wrong_arity = byte_type.clone();
    wrong_arity.generic_args.push(TypeHandle::builtin(8));
    let mut candidates = vec![
        vm.span_view(&wrong_arity, descriptor.clone(), 0, 4),
        vm.span_view(&byte_type, Value::Object(owner), 0, 1),
        vm.span_view(&byte_type, descriptor.clone(), i32::MAX, 1),
    ];
    for variation in 0..4 {
        let Value::ByRef(mut address) = descriptor.clone() else {
            unreachable!()
        };
        let ManagedByRef::MemoryView(view) = &mut address
        else {
            unreachable!()
        };
        let MemoryView { source_element, target_element, byte_offset, read_only, .. } = &mut **view;
        match variation {
            0 => *source_element = TypeHandle::builtin(5),
            1 => *target_element = TypeHandle::builtin(8),
            2 => *byte_offset = usize::MAX,
            _ => *read_only = true,
        }
        candidates.push(vm.span_view(&byte_type, Value::ByRef(address), 0, 1));
    }
    for span in candidates {
        assert!(vm.span_validate(&span).is_err());
        assert!(vm.span_write_values(&span, 0, &[]).is_err());
        assert!(vm.span_write_values(&span, 0, &[Value::I32(0)]).is_err());
        assert_eq!(vm.array_elements(&Value::Object(owner)).unwrap(), original);
    }
    let text = vm.string("A\u{1f600}").unwrap();
    let chars = span_type(&mut vm, TypeHandle::builtin(3), true);
    let readonly_bytes = span_type(&mut vm, TypeHandle::builtin(5), true);
    let readonly_ints = span_type(&mut vm, TypeHandle::builtin(8), true);
    let readonly_alias = vm
        .memory_view_cast(
            &alias,
            &TypeHandle::builtin(5),
            &TypeHandle::builtin(5),
            &readonly_bytes,
        )
        .unwrap();
    let roundtrip = vm
        .memory_view_cast(
            &readonly_alias,
            &TypeHandle::builtin(5),
            &TypeHandle::builtin(8),
            &readonly_ints,
        )
        .unwrap();
    let address = vm.span_element_address(&roundtrip, 0).unwrap();
    assert!(matches!(
        address,
        ManagedByRef::MemoryView(view) if view.read_only
    ));
    assert!(vm.write_byref(&address, Value::I32(99)).is_err());
    assert_eq!(vm.array_elements(&Value::Object(owner)).unwrap(), original);
    let source = vm
        .span_from_array(&chars, Value::Object(text), 0, None)
        .unwrap();
    let view = vm
        .memory_view_cast(
            &source,
            &TypeHandle::builtin(3),
            &TypeHandle::builtin(5),
            &readonly_bytes,
        )
        .unwrap();
    let address = vm.span_element_address(&view, 0).unwrap();
    assert!(vm.write_byref(&address, Value::I32(0)).is_err());
    assert!(vm
        .memory_view_cast(
            &view,
            &TypeHandle::builtin(5),
            &TypeHandle::builtin(5),
            &byte_type
        )
        .is_err());
    assert_eq!(vm.get_string(text).unwrap(), "A\u{1f600}");
    // Existing MemoryMarshal.AsMemory(stringMemory).Span read access must not
    // be lost when tightening the new alias descriptor validation.
    let mutable_chars = span_type(&mut vm, TypeHandle::builtin(3), false);
    let string_memory_span = vm.span_view(&mutable_chars, Value::Object(text), 0, 3);
    assert_eq!(vm.span_elements(&string_memory_span).unwrap().1.len(), 3);
    let address = vm.span_element_address(&string_memory_span, 0).unwrap();
    assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(65));
    assert!(vm.write_byref(&address, Value::I32(0)).is_err());
    assert!(vm
        .span_write_values(&string_memory_span, 0, &[Value::I32(0)])
        .is_err());
    assert!(vm
        .memory_view_cast(
            &string_memory_span,
            &TypeHandle::builtin(3),
            &TypeHandle::builtin(5),
            &byte_type
        )
        .is_err());
    assert_eq!(vm.get_string(text).unwrap(), "A\u{1f600}");
}

#[test]
fn managed_byte_aliases_and_active_native_pin_mirrors_publish_both_ways() {
    let mut vm = Runtime::new();
    let (owner, alias) = int_bytes(&mut vm, &[0x12345678]);
    let layout = vm.gc_object_layout(owner).unwrap();
    let handle = vm
        .heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(owner), Some(layout))
        .unwrap();
    let pointer = vm.heap.gc_handle_address(handle).unwrap();
    let desired: Vec<_> = (-72i32)
        .to_ne_bytes()
        .into_iter()
        .map(|b| Value::I32(b as i32))
        .collect();
    vm.span_write_values(&alias, 0, &desired).unwrap();
    assert_eq!(
        vm.heap
            .read_native_scalar(pointer, NativeScalar::I32)
            .unwrap(),
        Value::I32(-72)
    );
    vm.heap
        .write_native_scalar(pointer, NativeScalar::I32, &Value::I32(0x76543210))
        .unwrap();
    let expected: Vec<_> = 0x76543210i32
        .to_ne_bytes()
        .into_iter()
        .map(|b| Value::I32(b as i32))
        .collect();
    assert_eq!(vm.span_elements(&alias).unwrap().1, expected);
    vm.collect_garbage().unwrap();
    assert_eq!(vm.heap.gc_handle_address(handle).unwrap(), pointer);
    vm.heap.free_gc_handle(handle).unwrap();
    assert!(vm
        .heap
        .read_native_scalar(pointer, NativeScalar::I32)
        .is_err());
}

#[cfg(all(unity_clr_std_threads, not(feature = "single-threaded")))]
#[test]
fn alias_codec_and_owner_survive_native_runtime_context_handoffs() {
    let mut vm = Runtime::new();
    let (owner, alias) = int_bytes(&mut vm, &[0; 4]);
    let _owner = vm.heap.root(owner).unwrap();
    let shared = vm.into_shared();
    let workers: Vec<_> = (0..4)
        .map(|index| {
            let shared = shared.clone();
            let alias = alias.clone();
            std::thread::spawn(move || {
                let values: Vec<_> = (index as i32 + 1)
                    .to_ne_bytes()
                    .into_iter()
                    .map(|b| Value::I32(b as i32))
                    .collect();
                let mut vm = shared.lock().unwrap();
                vm.span_write_values(&alias, index * 4, &values).unwrap();
                vm.collect_garbage().unwrap();
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let vm = shared.lock().unwrap();
    assert_eq!(
        vm.array_elements(&Value::Object(owner)).unwrap(),
        [Value::I32(1), Value::I32(2), Value::I32(3), Value::I32(4)]
    );
    assert_eq!(vm.span_elements(&alias).unwrap().1.len(), 16);
}
