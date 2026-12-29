use super::*;

#[test]
fn protected_handle_field_requires_real_native_int_contract() {
    let mut vm = Runtime::new();
    let owner = vm.builtin_type(SAFE);
    let accepted = resolve_intrinsic_field(&mut vm, &owner, "handle", usize::MAX, &TypeSig::I, &[])
        .unwrap()
        .unwrap();
    assert_eq!(accepted.owner, owner);
    for signature in [
        TypeSig::I4,
        TypeSig::U,
        TypeSig::Object,
        TypeSig::ByRef(Box::new(TypeSig::I)),
    ] {
        assert!(matches!(
            resolve_intrinsic_field(&mut vm, &owner, "handle", usize::MAX, &signature, &[]),
            Err(Error::MissingField(_))
        ));
    }
    let impostor = TypeHandle::new(0, 0x0200_0001);
    assert!(
        resolve_intrinsic_field(&mut vm, &impostor, "handle", 0, &TypeSig::I, &[])
            .unwrap()
            .is_none()
    );
}

const FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/SafeHandleDev24Fixture.dll");
include!("../../../tests/fixtures/dev24_safe_handles_methods.rs");
const CASES: &str = "SafeHandleDev24Fixtures.Cases";

fn expected(method: &str) -> &'static str {
    DEV24_SAFE_HANDLES_CASES
        .iter()
        .find(|(assembly, name, _)| *assembly == "SafeHandleDev24Fixture.dll" && *name == method)
        .unwrap()
        .2
}

fn setup(stress: bool) -> (Runtime, usize, ObjectRef) {
    let mut vm = Runtime::with_config(RuntimeConfig {
        gc_stress: stress,
        max_steps: Some(8_000_000),
        ..RuntimeConfig::default()
    });
    let assembly = vm.load_assembly(FIXTURE).unwrap();
    let object = vm
        .invoke_static(assembly, CASES, "HostSafe", &[])
        .unwrap()
        .unwrap()
        .as_object()
        .unwrap();
    (vm, assembly, object)
}

#[test]
fn forged_safe_handle_signatures_leave_count_and_output_unchanged() {
    let (mut vm, _, object) = setup(false);
    let _object = vm.heap.root(object).unwrap();
    let output = vm
        .make_array(TypeHandle::builtin(2), vec![Value::I32(0)])
        .unwrap();
    let _output = vm.heap.root(output).unwrap();
    let method = ExternalMethod {
        owner: vm.builtin_type(SAFE),
        name: "DangerousAddRef".into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: vec![TypeSig::ByRef(Box::new(TypeSig::Bool))],
            return_type: TypeSig::Void,
        },
    };
    let arguments = [
        Value::Object(object),
        Value::ByRef(ManagedByRef::ArrayElement {
            array: output,
            index: 0,
        }),
    ];
    let mut bad = vec![];
    let mut e = method.clone();
    e.signature.explicit_this = true;
    bad.push(e);
    let mut e = method.clone();
    e.signature.has_this = false;
    bad.push(e);
    let mut e = method.clone();
    e.signature.generic_arity = 1;
    bad.push(e);
    let mut e = method.clone();
    e.method_args.push(TypeHandle::builtin(8));
    bad.push(e);
    let mut e = method.clone();
    e.signature.calling_convention = 5;
    bad.push(e);
    let mut e = method.clone();
    e.signature.sentinel = Some(0);
    bad.push(e);
    let mut e = method.clone();
    e.signature.return_type = TypeSig::Bool;
    bad.push(e);
    let mut e = method.clone();
    e.signature.params = vec![TypeSig::ByRef(Box::new(TypeSig::I4))];
    bad.push(e);
    let mut e = method.clone();
    e.owner.generic_args.push(TypeHandle::builtin(8));
    bad.push(e);
    for e in bad {
        assert!(matches!(
            vm.safe_handles_call(&e, &arguments),
            Some(Err(Trap::Error(Error::Unsupported(_))))
        ));
        assert_eq!(vm.safe_state(object, Family::Safe).unwrap(), REF_ONE);
        assert_eq!(
            vm.read_byref(match &arguments[1] {
                Value::ByRef(r) => r,
                _ => unreachable!(),
            })
            .unwrap(),
            Value::I32(0)
        );
    }
    vm.safe_handles_call(&method, &arguments).unwrap().unwrap();
    assert_eq!(vm.safe_state(object, Family::Safe).unwrap(), REF_ONE * 2);
    assert_eq!(
        vm.read_byref(match &arguments[1] {
            Value::ByRef(r) => r,
            _ => unreachable!(),
        })
        .unwrap(),
        Value::I32(1)
    );
}

#[cfg(all(unity_clr_std_threads, not(feature = "single-threaded")))]
#[test]
fn native_handoffs_keep_outstanding_references_until_the_last_release() {
    use std::sync::mpsc;
    use std::time::Duration;
    for stress in [false, true] {
        let (vm, assembly, object) = setup(stress);
        let _root = vm.heap.root(object).unwrap();
        let shared = vm.into_shared();
        let (added, ready) = mpsc::channel();
        let mut release = vec![];
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let shared = shared.clone();
                let added = added.clone();
                let (signal, proceed) = mpsc::channel();
                release.push(signal);
                std::thread::spawn(move || {
                    {
                        let mut vm = shared.lock().unwrap();
                        vm.invoke_static(assembly, CASES, "HostAdd", &[Value::Object(object)])
                            .unwrap();
                    }
                    added.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(10)).unwrap();
                    let mut vm = shared.lock().unwrap();
                    vm.invoke_static(assembly, CASES, "HostRelease", &[Value::Object(object)])
                        .unwrap();
                })
            })
            .collect();
        for _ in 0..4 {
            ready.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        let reference: Vec<_> = expected("SafeCloseWithOutstandingRef").split('|').collect();
        {
            let mut vm = shared.lock().unwrap();
            vm.invoke_static(assembly, CASES, "HostClose", &[Value::Object(object)])
                .unwrap();
            vm.invoke_static(assembly, CASES, "HostClose", &[Value::Object(object)])
                .unwrap();
            vm.collect_garbage().unwrap();
            let actual = vm
                .invoke_static(assembly, CASES, "HostState", &[Value::Object(object)])
                .unwrap()
                .unwrap()
                .as_object()
                .unwrap();
            assert_eq!(
                vm.get_string(actual).unwrap().split('|').next().unwrap(),
                reference[1]
            );
        }
        for signal in release {
            signal.send(()).unwrap();
        }
        for worker in workers {
            worker.join().unwrap();
        }
        let mut vm = shared.lock().unwrap();
        let actual = vm
            .invoke_static(assembly, CASES, "HostState", &[Value::Object(object)])
            .unwrap()
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(
            vm.get_string(actual).unwrap(),
            format!("{}|{}", reference[2], reference[3])
        );
    }
}

#[test]
fn addref_validates_byte_view_outputs_before_acquiring_a_reference() {
    for stress in [false, true] {
        let (mut vm, _, object) = setup(stress);
        let _object = vm.heap.root(object).unwrap();
        let byte = TypeHandle::builtin(5);
        let boolean = TypeHandle::builtin(2);
        let array = vm.make_array(byte.clone(), vec![Value::I32(0)]).unwrap();
        let _array = vm.heap.root(array).unwrap();
        let mut source_type = vm.builtin_type("System.Span`1");
        source_type.generic_args = vec![byte.clone()];
        let mut target_type = source_type.clone();
        target_type.generic_args = vec![boolean.clone()];
        let source = vm
            .span_from_array(&source_type, Value::Object(array), 0, None)
            .unwrap();
        let alias = vm
            .memory_view_cast(&source, &byte, &boolean, &target_type)
            .unwrap();
        let address = vm.span_element_address(&alias, 0).unwrap();
        let method = ExternalMethod {
            owner: vm.builtin_type(SAFE),
            name: "DangerousAddRef".into(),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: vec![TypeSig::ByRef(Box::new(TypeSig::Bool))],
                return_type: TypeSig::Void,
            },
        };
        let mut readonly = address.clone();
        let ManagedByRef::MemoryView(view) = &mut readonly else {
            panic!("expected a Boolean byte alias");
        };
        let MemoryView { read_only, .. } = &mut **view;
        *read_only = true;
        let mut wrong_type = address.clone();
        let ManagedByRef::MemoryView(view) = &mut wrong_type else {
            unreachable!();
        };
        let MemoryView { target_element, .. } = &mut **view;
        *target_element = byte.clone();
        let mut outside_owner = address.clone();
        let ManagedByRef::MemoryView(view) = &mut outside_owner else {
            unreachable!();
        };
        let MemoryView { byte_offset, .. } = &mut **view;
        *byte_offset = usize::MAX;
        let nested_readonly = ManagedByRef::StructField {
            parent: Box::new(readonly.clone()),
            field: FieldHandle::new(usize::MAX, 1, boolean.clone()),
        };
        for output in [readonly.clone(), wrong_type, outside_owner, nested_readonly] {
            let arguments = [Value::Object(object), Value::ByRef(output)];
            assert!(matches!(
                vm.safe_handles_call(&method, &arguments),
                Some(Err(Trap::Error(Error::InvalidProgram(_))))
            ));
            assert_eq!(vm.safe_state(object, Family::Safe).unwrap(), REF_ONE);
            assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(0));
        }
        vm.safe_handles_call(
            &method,
            &[Value::Object(object), Value::ByRef(address.clone())],
        )
        .unwrap()
        .unwrap();
        assert_eq!(vm.safe_state(object, Family::Safe).unwrap(), REF_ONE * 2);
        assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(1));
        vm.safe_internal_release(object, true).unwrap();
        vm.safe_internal_release(object, false).unwrap();
        let result = vm
            .safe_handles_call(&method, &[Value::Object(object), Value::ByRef(readonly)])
            .unwrap();
        let Err(Trap::Exception(exception)) = result else {
            panic!("closed handles must retain ObjectDisposedException precedence");
        };
        let actual = vm.object_type_data(vm.heap.get(exception).unwrap());
        assert_eq!(vm.base_type_name(&actual).unwrap(), DISPOSED);
    }
}

#[cfg(all(unity_clr_std_threads, not(feature = "single-threaded")))]
#[test]
fn background_handle_finalizers_match_independent_managed_observations() {
    for stress in [false, true] {
        for method in [
            "SafeFinalizer",
            "SafeReRegisterFromRelease",
            "SafeNonOwningFinalizer",
            "CriticalMultipleFinalizerRegistrations",
            "OrdinaryBeforeCritical",
            "OrdinaryGraphBeforeCritical",
            "DerivedDestructorCallsBaseFinalizer",
            "ConstructorNotInitialized",
        ] {
            let mut vm = Runtime::with_config(RuntimeConfig {
                gc_stress: stress,
                max_steps: Some(8_000_000),
                finalizer_mode: FinalizerMode::Background,
                ..RuntimeConfig::default()
            });
            let assembly = vm.load_assembly(FIXTURE).unwrap();
            let actual = vm
                .invoke_static(assembly, CASES, method, &[])
                .unwrap()
                .unwrap()
                .as_object()
                .unwrap();
            assert_eq!(
                vm.get_string(actual).unwrap(),
                expected(method),
                "{method}, GC={stress}"
            );
        }
    }
}
