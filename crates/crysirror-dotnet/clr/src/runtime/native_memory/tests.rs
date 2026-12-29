use super::*;

#[test]
fn allocation_admission_reallocation_and_frame_retirement_are_atomic() {
    let mut vm = Runtime::new();
    let mut limits = vm.resource_limits();
    limits.max_native_buffer_bytes = Some(64);
    limits.max_native_allocation_bytes = Some(64);
    limits.max_stack_buffer_bytes = Some(16);
    vm.set_resource_limits(limits).unwrap();
    let a = vm
        .allocate_native_memory(32, 16, AllocationKind::Native)
        .unwrap();
    vm.native_memory_write(a + 3, &[9, 8, 7]).unwrap();
    assert!(vm.native_memory_write(a + 31, &[1, 2]).is_err());
    assert_eq!(vm.native_memory_read(a + 3, 3).unwrap(), [9, 8, 7]);
    assert!(vm
        .reallocate_native_memory(a, 65, 16, AllocationKind::Native)
        .is_err());
    assert_eq!(vm.native_memory_read(a + 3, 3).unwrap(), [9, 8, 7]);
    let b = vm
        .reallocate_native_memory(a, 48, 32, AllocationKind::Native)
        .unwrap();
    assert_eq!(b % 32, 0);
    assert_eq!(vm.native_memory_read(b + 3, 3).unwrap(), [9, 8, 7]);
    assert!(vm.native_memory_read(a, 1).is_err());
    assert!(vm.free_native_memory(b, AllocationKind::HGlobal).is_err());
    let stack = vm
        .allocate_native_memory(16, 8, AllocationKind::Stack(123))
        .unwrap();
    assert!(vm
        .allocate_native_memory(1, 8, AllocationKind::Stack(123))
        .is_err());
    vm.native_memory.release_frame(123);
    assert!(vm.native_memory_read(stack, 1).is_err());
    vm.free_native_memory(b, AllocationKind::Native).unwrap();
    assert!(vm.free_native_memory(b, AllocationKind::Native).is_err());
    assert_eq!(vm.native_memory.usage(), (0, 0, 0));
}

#[test]
fn native_regions_are_domain_scoped_and_zero_length_has_no_dereference() {
    let mut a = Runtime::new();
    let mut b = Runtime::new();
    let pointer = a
        .allocate_native_memory(8, 8, AllocationKind::Native)
        .unwrap();
    assert!(b.native_memory_read(pointer, 1).is_err());
    assert_eq!(b.native_memory_read(0, 0).unwrap(), Vec::<u8>::new());
    b.native_memory_write(usize::MAX, &[]).unwrap();
    assert!(a.native_memory_read(pointer + 8, 1).is_err());
    assert!(a.native_memory_read(usize::MAX, 2).is_err());
    a.free_native_memory(pointer, AllocationKind::Native)
        .unwrap();
}

#[test]
fn marshaling_reservations_share_the_native_budget_through_nested_callbacks() {
    let mut vm = Runtime::new();
    let mut limits = vm.resource_limits();
    limits.max_native_buffer_bytes = Some(64);
    vm.set_resource_limits(limits.clone()).unwrap();
    vm.native_marshaling_reserve(40).unwrap();
    vm.native_marshaling_reserve(16).unwrap();
    assert_eq!(vm.resource_usage().unwrap().native_buffer_bytes, 56);
    assert!(vm
        .allocate_native_memory(9, 8, AllocationKind::Native)
        .is_err());
    assert!(vm.native_marshaling_reserve(9).is_err());
    limits.max_native_buffer_bytes = Some(55);
    assert!(vm.set_resource_limits(limits).is_err());
    assert_eq!(vm.resource_usage().unwrap().native_buffer_bytes, 56);
    vm.native_marshaling_release(16);
    vm.native_marshaling_release(40);
    assert_eq!(vm.resource_usage().unwrap().native_buffer_bytes, 0);
}

fn padded_array(vm: &mut Runtime) -> (ObjectRef, TypeHandle) {
    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/MemoryExecutionDev25Fixture.dll"
        ))
        .unwrap();
    let ty = vm
        .find_type(module, "MemoryExecutionDev25Fixtures.Padded")
        .unwrap();
    let value = vm.default_value(&ty).unwrap();
    let array = vm.make_array(ty.clone(), vec![value]).unwrap();
    vm.memory_view_layout(&ty).unwrap();
    (array, ty)
}

#[test]
fn padding_payload_admission_precedes_array_and_pinned_native_writes() {
    let mut vm = Runtime::new();
    let (array, ty) = padded_array(&mut vm);
    let initial = vm.array_elements(&Value::Object(array)).unwrap();
    let usage = vm.heap.resource_usage().unwrap();
    let mut limits = vm.heap.resource_limits().clone();
    limits.max_live_payload_bytes = Some(usage.live_payload_bytes);
    vm.heap.set_resource_limits(limits).unwrap();
    let address = ManagedByRef::from(MemoryView {
        owner: array,
        source_element: ty,
        target_element: TypeHandle::builtin(5),
        byte_offset: 0,
        read_only: false,
    });
    assert!(matches!(
        vm.address_write_bytes(&address, &[0x77; 12]),
        Err(Error::ResourceLimit(_))
    ));
    assert_eq!(vm.array_elements(&Value::Object(array)).unwrap(), initial);
    let layout = vm.gc_object_layout(array).unwrap();
    let pin = vm
        .heap
        .allocate_gc_handle(crate::heap::GcHandleKind::Pinned, Some(array), Some(layout))
        .unwrap();
    let address = vm.heap.gc_handle_address(pin).unwrap() as usize;
    assert!(matches!(
        vm.native_memory_write(address, &[0x77; 12]),
        Err(Error::ResourceLimit(_))
    ));
    assert_eq!(vm.native_memory_read(address, 12).unwrap(), [0; 12]);
    assert_eq!(vm.array_elements(&Value::Object(array)).unwrap(), initial);
    vm.heap
        .set_resource_limits(crate::resource_limits::HeapResourceLimits::default())
        .unwrap();
    vm.native_memory_write(address, &[0x77; 12]).unwrap();
    assert!(vm.heap.resource_usage().unwrap().live_payload_bytes > usage.live_payload_bytes);
    vm.native_memory_write(address, &[0; 12]).unwrap();
    assert_eq!(
        vm.heap.resource_usage().unwrap().live_payload_bytes,
        usage.live_payload_bytes
    );
    vm.heap.free_gc_handle(pin).unwrap();
}

#[test]
fn normal_and_exceptional_frames_release_native_allocations_and_pin_registrations() {
    let mut vm = Runtime::with_config(RuntimeConfig {
        gc_stress: true,
        ..RuntimeConfig::default()
    });
    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/UnsafeReferencesDev25Fixture.dll"
        ))
        .unwrap();
    for method in [
        "FixedArray",
        "PointerLocalChanges",
        "PointerCallerLocal",
        "PointerArrayField",
        "PointerField",
        "PointerStatic",
        "PointerLocalNative",
        "TypedGc",
    ] {
        vm.invoke_static(module, "UnsafeReferencesDev25Fixtures.Cases", method, &[])
            .unwrap();
        assert_eq!(vm.native_memory.usage(), (0, 0, 0), "{method}");
        assert!(vm.native_memory.mirrors.is_empty(), "{method}");
        assert!(vm.native_memory.frame_pins.is_empty(), "{method}");
        assert_eq!(vm.heap.stats().pinned_objects, 0, "{method}");
    }
    let error = vm
        .invoke_static(
            module,
            "UnsafeReferencesDev25Fixtures.Cases",
            "ThrowWithNativeStorage",
            &[],
        )
        .unwrap_err();
    assert!(
        matches!(error,Error::Managed {ref type_name,ref message,..} if type_name=="System.InvalidOperationException" && message=="18")
    );
    assert_eq!(vm.native_memory.usage(), (0, 0, 0));
    assert!(vm.native_memory.mirrors.is_empty());
    assert!(vm.native_memory.frame_pins.is_empty());
    assert_eq!(vm.heap.stats().pinned_objects, 0);
}

#[test]
fn scoped_native_leases_release_only_their_own_roots_and_mirrors() {
    use crate::heap::GcHandleKind;
    let mut vm = Runtime::new();
    let array = vm
        .make_array(TypeHandle::builtin(8), vec![Value::I32(3), Value::I32(7)])
        .unwrap();
    let layout = vm.gc_object_layout(array).unwrap();
    let explicit = vm
        .heap
        .allocate_gc_handle(GcHandleKind::Pinned, Some(array), Some(layout))
        .unwrap();
    let explicit_address = vm.heap.gc_handle_address(explicit).unwrap() as usize;
    let address = ManagedByRef::ArrayElement { array, index: 1 };
    let mut outer = vm.begin_native_pointer_lease();
    let pointer = vm.lease_native_pointer(&address, &mut outer).unwrap();
    assert_eq!(pointer, explicit_address + 4);
    let mut nested = vm.begin_native_pointer_lease();
    assert_eq!(
        vm.lease_native_pointer(&address, &mut nested).unwrap(),
        pointer
    );
    // Non-LIFO retirement models callbacks which park and resume across
    // different managed threads. A reuser retains its own lease reference.
    vm.release_native_pointer_lease(outer).unwrap();
    vm.native_memory_write(pointer, &17i32.to_ne_bytes())
        .unwrap();
    vm.release_native_pointer_lease(nested).unwrap();
    assert_eq!(
        vm.heap.gc_handle_address(explicit).unwrap() as usize,
        explicit_address
    );
    assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(17));
    assert!(vm.native_memory.frame_pins.is_empty());
    vm.heap.free_gc_handle(explicit).unwrap();
    vm.collect_garbage().unwrap();
    assert!(!vm.heap.is_live(array));

    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/UnsafeReferencesDev25Fixture.dll"
        ))
        .unwrap();
    let ty = vm
        .find_type(module, "UnsafeReferencesDev25Fixtures.Holder")
        .unwrap();
    let object = vm.new_object(&ty).unwrap();
    let field = vm.instance_field_handle(object, "N").unwrap();
    let address = ManagedByRef::Field { object, field };
    let mut lease = vm.begin_native_pointer_lease();
    let pointer = vm.lease_native_pointer(&address, &mut lease).unwrap();
    let mut reuser = vm.begin_native_pointer_lease();
    assert_eq!(
        vm.lease_native_pointer(&address, &mut reuser).unwrap(),
        pointer
    );
    assert_eq!(vm.resource_usage().unwrap().stack_buffer_bytes, 0);
    vm.collect_garbage().unwrap();
    assert!(vm.heap.is_live(object));
    vm.native_memory_write(pointer, &19i32.to_ne_bytes())
        .unwrap();
    assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(19));
    vm.release_native_pointer_lease(lease).unwrap();
    vm.collect_garbage().unwrap();
    assert!(vm.heap.is_live(object));
    assert_eq!(
        vm.native_memory_read(pointer, 4).unwrap(),
        19i32.to_ne_bytes()
    );
    vm.release_native_pointer_lease(reuser).unwrap();
    assert!(vm.native_memory_read(pointer, 1).is_err());
    assert_eq!(vm.native_memory.usage(), (0, 0, 0));
    vm.collect_garbage().unwrap();
    assert!(!vm.heap.is_live(object));
}

#[test]
fn marshal_copy_rejects_same_display_name_with_different_type_identity() {
    let mut image =
        include_bytes!("../../../tests/fixtures/UnsafeReferencesDev25Fixture.dll").to_vec();
    for (old, new) in [
        (
            b"UnsafeReferencesDev25Fixtures\0".as_slice(),
            b"System\0".as_slice(),
        ),
        (b"Holder\0".as_slice(), b"Int32\0".as_slice()),
    ] {
        let at = image
            .windows(old.len())
            .position(|bytes| bytes == old)
            .expect("fixture metadata string");
        image[at..at + new.len()].copy_from_slice(new);
    }
    let mut vm = Runtime::new();
    let module = vm.load_assembly(&image).unwrap();
    let impostor = vm.find_type(module, "System.Int32").unwrap();
    assert_ne!(impostor, TypeHandle::builtin(8));
    let array = vm.make_array(impostor.clone(), vec![Value::Null]).unwrap();
    let native = vm
        .allocate_native_memory(4, 8, AllocationKind::HGlobal)
        .unwrap();
    vm.native_memory_write(native, &123i32.to_ne_bytes())
        .unwrap();
    let owner = vm.builtin_type("System.Runtime.InteropServices.Marshal");
    let method = ExternalMethod {
        owner,
        name: "Copy".into(),
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![
                TypeSig::I,
                TypeSig::SzArray(Box::new(TypeSig::Class(impostor.token))),
                TypeSig::I4,
                TypeSig::I4,
            ],
            return_type: TypeSig::Void,
        },
        assembly: module,
        method_args: Vec::new(),
        method_token: None,
    };
    let args = [
        Value::NativeInt(native as isize),
        Value::Object(array),
        Value::I32(0),
        Value::I32(1),
    ];
    assert!(matches!(
        vm.native_memory_call(&method, &args),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
    assert_eq!(
        vm.array_elements(&Value::Object(array)).unwrap(),
        [Value::Null]
    );
    assert_eq!(
        vm.native_memory_read(native, 4).unwrap(),
        123i32.to_ne_bytes()
    );
    vm.free_native_memory(native, AllocationKind::HGlobal)
        .unwrap();
}

#[test]
fn terminated_strings_scan_one_bounded_owner_and_obey_length_limits() {
    let mut vm = Runtime::new();
    let mut values = vec![Value::I32(120); 65_536];
    values.push(Value::I32(0));
    let array = vm.make_array(TypeHandle::builtin(3), values).unwrap();
    let mut lease = vm.begin_native_pointer_lease();
    let pointer = vm
        .lease_native_pointer(&ManagedByRef::ArrayElement { array, index: 0 }, &mut lease)
        .unwrap();
    let bytes = vm.native_terminated_memory(pointer, 2, None).unwrap();
    assert_eq!(bytes.len(), 131_072);
    assert!(bytes.chunks_exact(2).all(|raw| raw == 120u16.to_ne_bytes()));
    assert!(matches!(
        vm.native_terminated_memory(pointer, 2, Some(16)),
        Err(Error::ResourceLimit(_))
    ));
    vm.release_native_pointer_lease(lease).unwrap();
    assert!(vm.native_memory_validate(pointer, 1).is_err());
    let native = vm
        .allocate_native_memory(16, 8, AllocationKind::HGlobal)
        .unwrap();
    vm.native_memory_write(native, &[1; 16]).unwrap();
    assert!(matches!(
        vm.native_terminated_memory(native, 1, None),
        Err(Error::Unsupported(_))
    ));
    vm.native_memory_write(native + 5, &[0]).unwrap();
    assert_eq!(
        vm.native_terminated_memory(native, 1, Some(5)).unwrap(),
        [1; 5]
    );
    assert!(matches!(
        vm.native_terminated_memory(native, 1, Some(4)),
        Err(Error::ResourceLimit(_))
    ));
    vm.free_native_memory(native, AllocationKind::HGlobal)
        .unwrap();
}

#[cfg(not(feature = "single-threaded"))]
fn handoff_locations(vm: &mut Runtime) -> [ManagedByRef; 3] {
    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/UnsafeReferencesDev25Fixture.dll"
        ))
        .unwrap();
    let holder = vm
        .find_type(module, "UnsafeReferencesDev25Fixtures.Holder")
        .unwrap();
    let object = vm.new_object(&holder).unwrap();
    let field = vm.instance_field_handle(object, "N").unwrap();
    let cases = vm
        .find_type(module, "UnsafeReferencesDev25Fixtures.Cases")
        .unwrap();
    let assembly = vm.assembly(module).unwrap();
    let token = *assembly
        .type_def(cases.token)
        .unwrap()
        .fields
        .iter()
        .find(|token| assembly.field(**token).unwrap().name == "number")
        .unwrap();
    let static_field = FieldHandle::new(module, token, cases);
    let static_address = vm.static_field_address(&static_field).unwrap();
    let array = vm
        .make_array(TypeHandle::builtin(8), vec![Value::I32(0)])
        .unwrap();
    [
        ManagedByRef::Field { object, field },
        static_address,
        ManagedByRef::ArrayElement { array, index: 0 },
    ]
}

#[cfg(not(feature = "single-threaded"))]
fn handoff_raw_i32(vm: &Runtime, pointer: usize) -> Result<i32> {
    vm.native_memory_validate(pointer, std::mem::size_of::<i32>())?;
    // SAFETY: this host context owns the domain permit, and the active lease
    // keeps the checked native mirror allocated. Reading the actual bytes is
    // essential: native_memory_read would synchronize and hide a missing
    // domain-handoff export.
    Ok(unsafe { std::ptr::read_unaligned(pointer as *const i32) })
}

#[cfg(not(feature = "single-threaded"))]
#[test]
fn native_handoff_sharing_and_host_drop_preserve_field_static_and_array_leases() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let mut vm = Runtime::new();
    let addresses = handoff_locations(&mut vm);
    let mut lease = vm.begin_native_pointer_lease();
    let mut pointers = Vec::new();
    for (index, address) in addresses.iter().enumerate() {
        vm.write_byref(address, Value::I32(11 + index as i32))
            .unwrap();
        pointers.push(vm.lease_native_pointer(address, &mut lease).unwrap());
        // The first sharing operation must publish this later managed write.
        vm.write_byref(address, Value::I32(101 + index as i32))
            .unwrap();
    }
    let shared = vm.into_shared();
    let mut owner = shared.lock().unwrap();
    let initially_exported = pointers
        .iter()
        .map(|pointer| handoff_raw_i32(&owner, *pointer).unwrap())
        .collect::<Vec<_>>();
    let finished = Arc::new(AtomicBool::new(false));
    let other_shared = shared.clone();
    let other_addresses = addresses.clone();
    let other_finished = finished.clone();
    let writer = std::thread::spawn(move || {
        let observed = other_shared
            .with_runtime(|other| {
                for (index, address) in other_addresses.iter().enumerate() {
                    // Ordinary managed stores, with no native call or park
                    // between the final write and this Runtime's Drop.
                    other.write_byref(address, Value::I32(201 + index as i32))?;
                }
                other_addresses
                    .iter()
                    .map(|address| other.read_byref(address)?.as_i32())
                    .collect::<Result<Vec<_>>>()
            })
            .unwrap();
        other_finished.store(true, Ordering::SeqCst);
        observed
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !finished.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "writer context did not finish");
        owner
            .thread_park(Some(Duration::from_millis(1)))
            .unwrap();
    }
    let resumed = addresses
        .iter()
        .map(|address| owner.read_byref(address).unwrap().as_i32().unwrap())
        .collect::<Vec<_>>();
    owner.release_native_pointer_lease(lease).unwrap();
    assert!(owner.native_memory.mirrors.is_empty());
    assert!(owner.native_memory.frame_pins.is_empty());
    drop(owner);
    let written = writer.join().unwrap();
    assert_eq!(
        (initially_exported, written, resumed),
        (vec![101, 102, 103], vec![201, 202, 203], vec![201, 202, 203]),
        "first sharing export / writer stores / resumed field, static and array"
    );
}

#[cfg(not(feature = "single-threaded"))]
#[test]
fn native_handoff_host_io_exports_and_imports_an_active_managed_local() {
    use std::sync::{mpsc, Mutex};
    use std::time::Duration;

    let mut vm = Runtime::new();
    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/UnsafeReferencesDev25Fixture.dll"
        ))
        .unwrap();
    let observations = Arc::new(Mutex::new(Vec::new()));
    let captured = observations.clone();
    vm.bind(
        MethodKey::new(
            "UnsafeReferencesDev25Fixtures.Cases",
            "Fill",
            &["System.Void*", "System.Int32", "System.UIntPtr"],
            true,
        ),
        move |owner, args| {
            let pointer = match args.first() {
                Some(Value::NativeInt(pointer)) => *pointer as usize,
                _ => return Err(invalid("handoff host binding pointer argument")),
            };
            let address = owner
                .native_memory
                .mirrors
                .iter()
                .find(|mirror| mirror.address == pointer)
                .map(|mirror| mirror.source.clone())
                .ok_or_else(|| invalid("missing live managed local mirror"))?;
            if !matches!(address, ManagedByRef::Local { .. }) {
                return Err(invalid("handoff fixture did not supply a managed local"));
            }
            let mut lease = owner.begin_native_pointer_lease();
            assert_eq!(owner.lease_native_pointer(&address, &mut lease)?, pointer);
            owner.write_byref(&address, Value::I32(0x1122_3344))?;
            let (send, receive) = mpsc::channel();
            owner.spawn_background_runtime_worker("native handoff observer", &[], move |other| {
                let exported = handoff_raw_i32(other, pointer)?;
                // The source Local belongs to the parked caller. A native
                // write in this context changes its live bytes; only the
                // caller's reacquisition may import them into its frame.
                other.native_memory_write(pointer, &0x5566_7788i32.to_ne_bytes())?;
                send.send(exported)
                    .map_err(|error| Error::Host(error.to_string()))?;
                Ok(())
            })?;
            let exported = owner
                .run_host_io_unlocked(|| receive.recv_timeout(Duration::from_secs(10)))?
                .map_err(|error| Error::Host(error.to_string()))?;
            let imported = owner.read_byref(&address)?.as_i32()?;
            owner.release_native_pointer_lease(lease)?;
            captured.lock().unwrap().push((exported, imported));
            Ok(Some(Value::NativeInt(pointer as isize)))
        },
    );
    let returned = vm
        .invoke_static(
            module,
            "UnsafeReferencesDev25Fixtures.Cases",
            "PointerLocalNative",
            &[],
        )
        .unwrap()
        .unwrap();
    let text = String::from_utf16(&vm.string_value(&returned).unwrap()).unwrap();
    let actual = observations.lock().unwrap().clone();
    assert!(vm.native_memory.mirrors.is_empty());
    assert_eq!(
        (actual, text),
        (vec![(0x1122_3344, 0x5566_7788)], "55667788:55667788".to_string()),
        "raw export / caller-frame import / subsequent managed and pointer reads"
    );
}
