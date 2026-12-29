//! Host-only output addresses exercise rejection before another output is
//! published. Ordinary C# cannot pass a readonly or differently typed out ref.
use super::*;

const CONSUMERS: &[u8] = include_bytes!("../../../tests/fixtures/SpanConsumersDev24Fixture.dll");

fn span_type(vm: &mut Runtime, element: TypeHandle, readonly: bool) -> TypeHandle {
    let mut ty = vm.builtin_type(if readonly {
        "System.ReadOnlySpan`1"
    } else {
        "System.Span`1"
    });
    ty.generic_args = vec![element];
    ty
}

fn alias(vm: &mut Runtime, element: TypeHandle, readonly: bool, fill: i32) -> (ObjectRef, Value) {
    let owner = vm
        .make_array(TypeHandle::builtin(5), vec![Value::I32(fill); 32])
        .unwrap();
    let input_type = span_type(vm, TypeHandle::builtin(5), readonly);
    let output_type = span_type(vm, element.clone(), readonly);
    let input = vm
        .span_from_array(&input_type, Value::Object(owner), 0, None)
        .unwrap();
    let result = vm
        .memory_view_cast(&input, &TypeHandle::builtin(5), &element, &output_type)
        .unwrap();
    (owner, result)
}

fn address(vm: &mut Runtime, element: u32, readonly: bool) -> (ObjectRef, ManagedByRef) {
    let (owner, span) = alias(vm, TypeHandle::builtin(element), readonly, 0);
    (owner, vm.span_element_address(&span, 0).unwrap())
}

fn bad_outputs(vm: &mut Runtime, element: u32) -> Vec<(ObjectRef, ManagedByRef)> {
    let mut values = vec![
        address(vm, element, true),
        address(vm, 3, false),
        address(vm, element + 1, false),
    ];
    let (owner, mut bad) = address(vm, element, false);
    let ManagedByRef::MemoryView(view) = &mut bad else {
        panic!("expected byte alias")
    };
        let MemoryView { byte_offset, .. } = &mut **view;
    *byte_offset = usize::MAX;
    values.push((owner, bad));
    values
}

fn method(
    vm: &mut Runtime,
    module: usize,
    owner: &str,
    name: &str,
    parameters: &[&str],
) -> ExternalMethod {
    let tokens = vm
        .assembly(module)
        .unwrap()
        .member_refs
        .iter()
        .filter(|row| row.name == name)
        .map(|row| row.token)
        .collect::<Vec<_>>();
    for token in tokens {
        let Ok(CallTarget::External(method)) = vm.resolve_method(module, token, &[], &[]) else {
            continue;
        };
        if vm.base_type_name(&method.owner).unwrap() == owner
            && vm
                .external_key(&method)
                .is_ok_and(|key| key.parameter_types == parameters)
        {
            return method;
        }
    }
    panic!("independent fixture lacks {owner}::{name}({parameters:?})")
}

fn invoke(vm: &mut Runtime, method: &ExternalMethod, args: Vec<Value>) -> VmResult<Option<Value>> {
    vm.invoke_target(CallTarget::External(method.clone()), args)
}

fn rejected_without_publication(
    vm: &mut Runtime,
    method: &ExternalMethod,
    args: Vec<Value>,
    owners: &[ObjectRef],
) {
    let original = owners
        .iter()
        .map(|owner| vm.array_elements(&Value::Object(*owner)).unwrap())
        .collect::<Vec<_>>();
    let before = vm.heap.stats();
    let roots = vm.transient_roots.len();
    let result = invoke(vm, method, args);
    assert!(
        matches!(result, Err(Trap::Error(Error::InvalidProgram(_)))),
        "{result:?}"
    );
    for (owner, previous) in owners.iter().zip(original) {
        assert_eq!(vm.array_elements(&Value::Object(*owner)).unwrap(), previous);
    }
    assert_eq!(vm.heap.stats(), before);
    assert_eq!(vm.transient_roots.len(), roots);
}

fn empty_format(vm: &mut Runtime) -> Value {
    let ty = span_type(vm, TypeHandle::builtin(3), true);
    vm.span_from_array(&ty, Value::Null, 0, None).unwrap()
}

#[test]
fn dev24_consumer_outputs_version_rejects_before_prefix_publication() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let api = method(
        &mut vm,
        module,
        VERSION,
        "TryFormat",
        &[CHAR_SPAN, "System.Int32&"],
    );
    let value = make(&mut vm, [12, 34, -1, -1]).unwrap();
    let (destination_owner, destination) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    let (ty, owner, start, _) = vm.span_parts(&destination).unwrap();
    let short = vm.span_view(&ty, owner, start, 3);
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        for span in [&destination, &short] {
            rejected_without_publication(
                &mut vm,
                &api,
                vec![value.clone(), span.clone(), Value::ByRef(output.clone())],
                &[destination_owner, output_owner],
            );
        }
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &api,
            vec![value, destination, Value::ByRef(output.clone())]
        )
        .unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(5));
}

#[test]
fn dev24_consumer_outputs_decimal_rejects_before_bits_or_text_publication() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let bits = method(
        &mut vm,
        module,
        "System.Decimal",
        "TryGetBits",
        &[
            "System.Decimal",
            "System.Span`1[System.Int32]",
            "System.Int32&",
        ],
    );
    let format = method(
        &mut vm,
        module,
        "System.Decimal",
        "TryFormat",
        &[
            CHAR_SPAN,
            "System.Int32&",
            READ_SPAN,
            "System.IFormatProvider",
        ],
    );
    let value = vm.default_value(&bits.owner).unwrap();
    let (bits_owner, destination_bits) = alias(&mut vm, TypeHandle::builtin(8), false, 35);
    let (chars_owner, destination_chars) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    let spec = empty_format(&mut vm);
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        rejected_without_publication(
            &mut vm,
            &bits,
            vec![
                value.clone(),
                destination_bits.clone(),
                Value::ByRef(output.clone()),
            ],
            &[bits_owner, output_owner],
        );
        rejected_without_publication(
            &mut vm,
            &format,
            vec![
                value.clone(),
                destination_chars.clone(),
                Value::ByRef(output),
                spec.clone(),
                Value::Null,
            ],
            &[chars_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &bits,
            vec![value, destination_bits, Value::ByRef(output.clone())]
        )
        .unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(4));
}

#[test]
fn dev24_consumer_outputs_big_integer_rejects_before_byte_or_text_publication() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let bytes = method(
        &mut vm,
        module,
        "System.Numerics.BigInteger",
        "TryWriteBytes",
        &[
            BYTE_SPAN,
            "System.Int32&",
            "System.Boolean",
            "System.Boolean",
        ],
    );
    let format = method(
        &mut vm,
        module,
        "System.Numerics.BigInteger",
        "TryFormat",
        &[
            CHAR_SPAN,
            "System.Int32&",
            READ_SPAN,
            "System.IFormatProvider",
        ],
    );
    let value = vm.default_value(&bytes.owner).unwrap();
    let (bytes_owner, destination_bytes) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    let target_type = span_type(&mut vm, TypeHandle::builtin(5), false);
    let destination_bytes = vm
        .memory_view_cast(
            &destination_bytes,
            &TypeHandle::builtin(3),
            &TypeHandle::builtin(5),
            &target_type,
        )
        .unwrap();
    let (chars_owner, destination_chars) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    let spec = empty_format(&mut vm);
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        rejected_without_publication(
            &mut vm,
            &bytes,
            vec![
                value.clone(),
                destination_bytes.clone(),
                Value::ByRef(output.clone()),
                Value::I32(0),
                Value::I32(0),
            ],
            &[bytes_owner, output_owner],
        );
        rejected_without_publication(
            &mut vm,
            &format,
            vec![
                value.clone(),
                destination_chars.clone(),
                Value::ByRef(output),
                spec.clone(),
                Value::Null,
            ],
            &[chars_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &bytes,
            vec![
                value,
                destination_bytes,
                Value::ByRef(output.clone()),
                Value::I32(0),
                Value::I32(0)
            ]
        )
        .unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(1));
}

#[test]
fn dev24_consumer_outputs_complex_rejects_before_text_publication() {
    let mut vm = Runtime::new();
    let module = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/ComplexDev20Fixture.dll"
        ))
        .unwrap();
    let api = method(
        &mut vm,
        module,
        "System.Numerics.Complex",
        "TryFormat",
        &[
            CHAR_SPAN,
            "System.Int32&",
            READ_SPAN,
            "System.IFormatProvider",
        ],
    );
    let value = vm.default_value(&api.owner).unwrap();
    let (destination_owner, destination) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    let spec = empty_format(&mut vm);
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        rejected_without_publication(
            &mut vm,
            &api,
            vec![
                value.clone(),
                destination.clone(),
                Value::ByRef(output),
                spec.clone(),
                Value::Null,
            ],
            &[destination_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &api,
            vec![
                value,
                destination,
                Value::ByRef(output.clone()),
                spec,
                Value::Null
            ]
        )
        .unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(6));
}

#[test]
fn dev24_consumer_outputs_rune_encoding_rejects_before_destination_publication() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let api = method(
        &mut vm,
        module,
        "System.Text.Rune",
        "TryEncodeToUtf16",
        &[CHAR_SPAN, "System.Int32&"],
    );
    let value = vm.default_value(&api.owner).unwrap();
    let (destination_owner, destination) = alias(&mut vm, TypeHandle::builtin(3), false, 35);
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        rejected_without_publication(
            &mut vm,
            &api,
            vec![value.clone(), destination.clone(), Value::ByRef(output)],
            &[destination_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &api,
            vec![value, destination, Value::ByRef(output.clone())]
        )
        .unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(1));
}

#[test]
fn dev24_consumer_outputs_rune_decoding_validates_both_outputs_before_publication() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let api = method(
        &mut vm,
        module,
        "System.Text.Rune",
        "DecodeFromUtf8",
        &[
            "System.ReadOnlySpan`1[System.Byte]",
            "System.Text.Rune&",
            "System.Int32&",
        ],
    );
    let (input_owner, input) = alias(&mut vm, TypeHandle::builtin(5), true, 65);
    let rune = vm.builtin_type("System.Text.Rune");
    let initial = vm.default_value(&rune).unwrap();
    let rune_owner = vm.make_array(rune, vec![initial.clone()]).unwrap();
    let rune_output = Value::ByRef(ManagedByRef::ArrayElement {
        array: rune_owner,
        index: 0,
    });
    for (output_owner, output) in bad_outputs(&mut vm, 8) {
        rejected_without_publication(
            &mut vm,
            &api,
            vec![input.clone(), rune_output.clone(), Value::ByRef(output)],
            &[input_owner, rune_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 8, false);
    assert_eq!(
        invoke(
            &mut vm,
            &api,
            vec![input, rune_output, Value::ByRef(output.clone())]
        )
        .unwrap(),
        Some(Value::I32(0))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I32(1));
    assert_ne!(
        vm.array_elements(&Value::Object(rune_owner)).unwrap()[0],
        initial
    );
}

#[test]
fn dev24_consumer_outputs_binary_read_preserves_exact_integer_identity() {
    let mut vm = Runtime::new();
    let module = vm.load_assembly(CONSUMERS).unwrap();
    let api = method(
        &mut vm,
        module,
        "System.Buffers.Binary.BinaryPrimitives",
        "TryReadInt64BigEndian",
        &["System.ReadOnlySpan`1[System.Byte]", "System.Int64&"],
    );
    let (input_owner, input) = alias(&mut vm, TypeHandle::builtin(5), true, 0);
    for (output_owner, output) in bad_outputs(&mut vm, 10) {
        rejected_without_publication(
            &mut vm,
            &api,
            vec![input.clone(), Value::ByRef(output)],
            &[input_owner, output_owner],
        );
    }
    let (_, output) = address(&mut vm, 10, false);
    vm.write_byref(&output, Value::I64(77)).unwrap();
    assert_eq!(
        invoke(&mut vm, &api, vec![input, Value::ByRef(output.clone())]).unwrap(),
        Some(Value::I32(1))
    );
    assert_eq!(vm.read_byref(&output).unwrap(), Value::I64(0));
}
