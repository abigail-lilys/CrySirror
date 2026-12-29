use super::*;

#[test]
fn malformed_encoding_members_preserve_state_and_output() {
    let mut vm = Runtime::new();
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/EncodingCompletionFixture.dll"
        ))
        .unwrap();
    let tokens: Vec<_> = vm
        .assembly(assembly)
        .unwrap()
        .member_refs
        .iter()
        .filter(|r| r.name == "GetBytes")
        .map(|r| r.token)
        .collect();
    let method = tokens
        .into_iter()
        .find_map(
            |t| match vm.resolve_method(assembly, t, &[], &[]).unwrap() {
                CallTarget::External(e)
                    if vm.base_type_name(&e.owner).unwrap() == ENCODER
                        && e.signature.params.len() == 6 =>
                {
                    Some(e)
                }
                _ => None,
            },
        )
        .unwrap();
    let encoding = vm.enc_new(0, false).unwrap();
    let state = vm.enc_state(encoding, true).unwrap();
    vm.enc_set(state, HIGH, Value::I32(0xd83d)).unwrap();
    let input = vm.enc_array(3, &[0xde00]).unwrap();
    let output = vm.enc_array(5, &[9; 8]).unwrap();
    let args = [
        Value::Object(state),
        Value::Object(input),
        Value::I32(0),
        Value::I32(1),
        Value::Object(output),
        Value::I32(0),
        Value::I32(1),
    ];
    let mut variants = Vec::new();
    let mut e = method.clone();
    e.signature.return_type = TypeSig::Bool;
    variants.push(e);
    let mut e = method.clone();
    e.signature.params[0] = TypeSig::SzArray(Box::new(TypeSig::U1));
    variants.push(e);
    let mut e = method.clone();
    e.signature.params[5] = TypeSig::I4;
    variants.push(e);
    let mut e = method.clone();
    e.signature.has_this = false;
    variants.push(e);
    let mut e = method.clone();
    e.signature.explicit_this = true;
    variants.push(e);
    let mut e = method.clone();
    e.signature.calling_convention = 5;
    variants.push(e);
    let mut e = method.clone();
    e.signature.sentinel = Some(1);
    variants.push(e);
    let mut e = method.clone();
    e.signature.generic_arity = 1;
    variants.push(e);
    let mut e = method.clone();
    e.method_args.push(TypeHandle::builtin(8));
    variants.push(e);
    let mut e = method.clone();
    e.owner.generic_args.push(TypeHandle::builtin(8));
    variants.push(e);
    let before = vm.heap.stats();
    for bad in variants {
        let result = vm.encoding_runtime_call(&bad, &args).unwrap();
        assert!(
            matches!(result, Err(Trap::Error(Error::Unsupported(_)))),
            "{result:?}"
        );
        assert_eq!(vm.enc_int(state, HIGH).unwrap(), 0xd83d);
        assert_eq!(vm.enc_units(&Value::Object(output), 5).unwrap(), vec![9; 8]);
        assert_eq!(vm.heap.stats(), before);
        assert!(vm.transient_roots.is_empty());
    }
    let result = vm.encoding_runtime_call(&method, &args).unwrap().unwrap();
    assert_eq!(result, Some(Value::I32(4)));
    assert_eq!(
        &vm.enc_units(&Value::Object(output), 5).unwrap()[..4],
        &[240, 159, 152, 128]
    );
}

#[test]
fn encoding_budget_failure_releases_state_roots_and_allows_collection() {
    let mut vm = Runtime::with_config(RuntimeConfig {
        max_steps: Some(2),
        ..RuntimeConfig::default()
    });
    let encoding = vm.enc_new(0, false).unwrap();
    let state = vm.enc_state(encoding, true).unwrap();
    let roots = vm.heap.stats().root_registrations;
    assert!(matches!(
        vm.enc_encode(state, &[65; 8], 64, true, false, false, None, 0, None),
        Err(Trap::Error(Error::ResourceLimit(_)))
    ));
    assert_eq!(vm.heap.stats().root_registrations, roots);
    assert!(vm.transient_roots.is_empty());
    vm.collect_garbage().unwrap();
    assert!(!vm.heap.is_live(state));
    assert!(!vm.heap.is_live(encoding));
}

fn dev35_method(vm: &mut Runtime, owner: &str, name: &str, arity: usize) -> ExternalMethod {
    let module = vm.load_assembly(include_bytes!("../../../tests/fixtures/Dev35EncodingSpansFixture.dll")).unwrap();
    let tokens = vm.assembly(module).unwrap().member_refs.iter()
        .filter(|r| r.name == name).map(|r| r.token).collect::<Vec<_>>();
    tokens.into_iter().find_map(|token| {
        match vm.resolve_method(module, token, &[], &[]).unwrap() {
            CallTarget::External(e) if vm.base_type_name(&e.owner).unwrap() == owner
                && e.signature.params.len() == arity
                && matches!(e.signature.params.first(), Some(TypeSig::GenericInst { .. })) => Some(e),
            _ => None,
        }
    }).unwrap()
}

fn dev35_span(vm: &mut Runtime, object: ObjectRef, element: u32, writable: bool) -> Value {
    let mut ty = vm.builtin_type(if writable { "System.Span`1" } else { "System.ReadOnlySpan`1" });
    ty.generic_args.push(TypeHandle::builtin(element));
    vm.span_from_array(&ty, Value::Object(object), 0, None).unwrap()
}

#[test]
fn dev35_malformed_encoding_span_signatures_do_not_mutate_state_or_output() {
    let mut vm = Runtime::new();
    let method = dev35_method(&mut vm, ENCODER, "GetBytes", 3);
    let encoding = vm.enc_new(0, false).unwrap();
    let state = vm.enc_state(encoding, true).unwrap();
    vm.enc_set(state, HIGH, Value::I32(0xd83d)).unwrap();
    let input = vm.enc_array(3, &[0xde00]).unwrap();
    let output = vm.enc_array(5, &[9; 8]).unwrap();
    let args = [Value::Object(state), dev35_span(&mut vm, input, 3, false),
        dev35_span(&mut vm, output, 5, true), Value::I32(1)];
    let mut variants = Vec::new();
    let mut bad = method.clone(); bad.signature.return_type = TypeSig::Bool; variants.push(bad);
    let mut bad = method.clone(); bad.signature.params[0] = TypeSig::SzArray(Box::new(TypeSig::Char)); variants.push(bad);
    let mut bad = method.clone();
    if let TypeSig::GenericInst { is_value_type, .. } = &mut bad.signature.params[0] { *is_value_type = false; }
    variants.push(bad);
    let mut bad = method.clone();
    if let TypeSig::GenericInst { args, .. } = &mut bad.signature.params[0] { args[0] = TypeSig::U1; }
    variants.push(bad);
    let mut bad = method.clone(); bad.signature.params[1] = method.signature.params[0].clone(); variants.push(bad);
    let mut bad = method.clone(); bad.signature.params[2] = TypeSig::I4; variants.push(bad);
    let mut bad = method.clone(); bad.signature.has_this = false; variants.push(bad);
    let mut bad = method.clone(); bad.signature.explicit_this = true; variants.push(bad);
    let mut bad = method.clone(); bad.signature.calling_convention = 5; variants.push(bad);
    let mut bad = method.clone(); bad.signature.generic_arity = 1; variants.push(bad);
    let mut bad = method.clone(); bad.method_args.push(TypeHandle::builtin(8)); variants.push(bad);
    let before = vm.heap.stats();
    for bad in variants {
        let result = vm.encoding_runtime_call(&bad, &args).unwrap();
        assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))), "{result:?}");
        assert_eq!(vm.enc_int(state, HIGH).unwrap(), 0xd83d);
        assert_eq!(vm.enc_units(&Value::Object(output), 5).unwrap(), vec![9; 8]);
        assert_eq!(vm.heap.stats(), before);
        assert!(vm.transient_roots.is_empty());
    }
    assert_eq!(vm.encoding_runtime_call(&method, &args).unwrap().unwrap(), Some(Value::I32(4)));
    assert_eq!(&vm.enc_units(&Value::Object(output), 5).unwrap()[..4], &[240, 159, 152, 128]);
}

#[test]
fn dev35_convert_validates_all_output_references_before_consuming_input() {
    let mut vm = Runtime::new();
    let method = dev35_method(&mut vm, ENCODER, "Convert", 6);
    let encoding = vm.enc_new(0, false).unwrap();
    let state = vm.enc_state(encoding, true).unwrap();
    vm.enc_set(state, HIGH, Value::I32(0xd83d)).unwrap();
    let input = vm.enc_array(3, &[0xde00]).unwrap();
    let output = vm.enc_array(5, &[9; 8]).unwrap();
    let ints = vm.enc_array(8, &[77; 2]).unwrap();
    let flags = vm.enc_array(2, &[0]).unwrap();
    vm.memory_view_layout(&TypeHandle::builtin(8)).unwrap();
    let readonly = Value::ByRef(ManagedByRef::from(MemoryView { owner: ints,
        source_element: TypeHandle::builtin(8), target_element: TypeHandle::builtin(8),
        byte_offset: 4, read_only: true }));
    let args = [Value::Object(state), dev35_span(&mut vm, input, 3, false),
        dev35_span(&mut vm, output, 5, true), Value::I32(1),
        Value::ByRef(ManagedByRef::ArrayElement { array: ints, index: 0 }), readonly,
        Value::ByRef(ManagedByRef::ArrayElement { array: flags, index: 0 })];
    let before = vm.heap.stats();
    assert!(matches!(vm.encoding_runtime_call(&method, &args).unwrap(), Err(Trap::Error(Error::InvalidProgram(_)))));
    let mut wrong_type = args.clone();
    wrong_type[5] = Value::ByRef(ManagedByRef::ArrayElement { array: output, index: 0 });
    assert!(matches!(vm.encoding_runtime_call(&method, &wrong_type).unwrap(), Err(Trap::Error(Error::InvalidProgram(_)))));
    assert_eq!(vm.enc_int(state, HIGH).unwrap(), 0xd83d);
    assert_eq!(vm.enc_units(&Value::Object(output), 5).unwrap(), vec![9; 8]);
    assert_eq!(vm.enc_units(&Value::Object(ints), 8).unwrap(), vec![77; 2]);
    assert_eq!(vm.heap.stats(), before);
    assert!(vm.transient_roots.is_empty());
}

#[test]
fn dev35_span_budget_failure_leaves_destination_untouched_and_releases_roots() {
    let mut vm = Runtime::with_config(RuntimeConfig { max_steps: Some(0), ..RuntimeConfig::default() });
    let method = dev35_method(&mut vm, ENCODER, "GetBytes", 3);
    let encoding = vm.enc_new(0, false).unwrap();
    let state = vm.enc_state(encoding, true).unwrap();
    let input = vm.enc_array(3, &[65; 4]).unwrap();
    let output = vm.enc_array(5, &[9; 8]).unwrap();
    let args = [Value::Object(state), dev35_span(&mut vm, input, 3, false),
        dev35_span(&mut vm, output, 5, true), Value::I32(1)];
    let registrations = vm.heap.stats().root_registrations;
    assert!(matches!(vm.encoding_runtime_call(&method, &args).unwrap(), Err(Trap::Error(Error::ResourceLimit(_)))));
    assert_eq!(vm.enc_units(&Value::Object(output), 5).unwrap(), vec![9; 8]);
    assert_eq!(vm.heap.stats().root_registrations, registrations);
    assert!(vm.transient_roots.is_empty());
    vm.collect_garbage().unwrap();
    assert!(!vm.heap.is_live(state));
    assert!(!vm.heap.is_live(input));
    assert!(!vm.heap.is_live(output));
}
