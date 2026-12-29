// SPDX-License-Identifier: MPL-2.0
use unity_clr::{Runtime, RuntimeConfig, Value};

fn run(method: &'static str) -> unity_clr::Result<()> {
    for game in [false, true] {
        for gc_stress in [false, true] {
            let config = RuntimeConfig {
                gc_stress,
                ..Default::default()
            };
            let mut vm = if game {
                Runtime::with_game_config(config)
            } else {
                Runtime::with_config(config)
            };
            let asm = vm.load_file(std::path::PathBuf::from(
                std::env::var_os("CATALOG_ALLOCATIONS_DLL")
                    .expect("compile harness/CatalogAllocations.cs"),
            ))?;
            let result = vm.invoke_static(asm, "CatalogAllocations", method, &[])?;
            assert_eq!(
                result,
                Some(Value::I32(0)),
                "{method} game={game} stress={gc_stress}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn fresh_defaults_ctor_exceptions_and_finalizers() -> unity_clr::Result<()> {
    run("Fields")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn constructor_argument_order_type_initializers_and_struct_setter() -> unity_clr::Result<()> {
    run("ConstructorCalls")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn packed_binary_reader_short_reads_and_chunk_boundary() -> unity_clr::Result<()> {
    run("Bytes")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn cached_allocation_still_honors_current_heap_limits() -> unity_clr::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_file(std::path::PathBuf::from(
        std::env::var_os("CATALOG_ALLOCATIONS_DLL").expect("compile harness/CatalogAllocations.cs"),
    ))?;
    let ty = vm.find_type(asm, "AdmissionRecord")?;
    let first = vm.new_object(&ty)?;
    let hold = vm.root(first)?;
    let live = vm.heap.live_object_count();
    let old = vm.resource_limits();
    let mut capped = old.clone();
    capped.heap.max_live_objects = Some(live);
    vm.set_resource_limits(capped)?;
    assert!(matches!(
        vm.new_object(&ty),
        Err(unity_clr::Error::ResourceLimit(_))
    ));
    assert_eq!(vm.heap.live_object_count(), live);
    vm.set_resource_limits(old)?;
    let second = vm.new_object(&ty)?;
    assert_ne!(hold.object(), second);
    Ok(())
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn nested_constructor_values_are_independent_after_stores_and_collection() -> unity_clr::Result<()>
{
    run("Snapshots")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn rebinding_object_ctor_invalidates_delegated_constructor_plans() -> unity_clr::Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_file(std::path::PathBuf::from(
        std::env::var_os("CATALOG_ALLOCATIONS_DLL").expect("compile harness/CatalogAllocations.cs"),
    ))?;
    let calls = Arc::new(AtomicUsize::new(0));
    let capture = calls.clone();
    let run = |vm: &mut Runtime| vm.invoke_static(asm, "CatalogAllocations", "Snapshots", &[]);
    assert_eq!(run(&mut vm)?, Some(Value::I32(0)));
    vm.bind(
        unity_clr::runtime::MethodKey::new("System.Object", ".ctor", &[], false),
        move |_, _| {
            capture.fetch_add(1, Ordering::Relaxed);
            Ok(None)
        },
    );
    assert_eq!(run(&mut vm)?, Some(Value::I32(0)));
    assert_eq!(calls.load(Ordering::Relaxed), 10);
    Ok(())
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn empty_dictionary_views_growth_and_reuse_after_full_collections() -> unity_clr::Result<()> {
    run("EmptyTables")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn covariant_list_linq_and_direct_enumeration_keep_identity_and_version() -> unity_clr::Result<()> {
    run("VariantIteration")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn explicit_color_and_channels_alias_in_nested_array_elements() -> unity_clr::Result<()> {
    run("Overlay")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn single_entries_keep_signed_zero_nan_and_ordered_values_across_reuse() -> unity_clr::Result<()> {
    run("FloatPairs")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn integer_entries_grow_reuse_and_clear_without_losing_pair_identity() -> unity_clr::Result<()> {
    run("IntegerPairs")?;
    let mut sizes = vec![];
    for mut vm in [Runtime::new(), Runtime::with_game_config(Default::default())] {
        let asm = vm.load_file(std::env::var("CATALOG_ALLOCATIONS_DLL").unwrap())?;
        let table = vm.invoke_static(asm, "CatalogAllocations", "IntegerTable", &[])?.unwrap();
        let _root = vm.heap.root(table.as_object()?)?;
        vm.collect_garbage()?;
        assert_eq!(
            vm.dictionary_pairs(table.as_object()?)?,
            vec![(Value::I32(i32::MIN), Value::I32(i32::MAX)), (Value::I32(0), Value::I32(-1))]
        );
        let (_, _, _, bytes) = vm.heap.census().into_iter().find(|(kind, ty, _, _)| {
            *kind == "array" && vm.type_name(ty).unwrap().starts_with("System.Collections.Generic.KeyValuePair")
        }).expect("entry storage");
        sizes.push(bytes);
    }
    eprintln!("Integer entry payload for capacity 1024, standalone and game: {sizes:?}");
    assert!(sizes[1] * 4 < sizes[0]);
    Ok(())
}

#[test]
fn integer_wire_table_matches_general_insertion_order_budget_and_replacements() -> unity_clr::Result<()> {
    fn table(game: bool, steps: Option<u64>) -> unity_clr::Result<(Vec<(Value, Value)>, u64)> {
        let mut vm = if game {
            Runtime::with_game_config(RuntimeConfig { max_steps: steps, ..Default::default() })
        } else {
            Runtime::with_config(RuntimeConfig { max_steps: steps, ..Default::default() })
        };
        let mut ty = vm.builtin("System.Collections.Generic.Dictionary`2");
        ty.generic_args = vec![vm.builtin("System.Int32"); 2].into();
        // prime(10) = 11. Exercise chains, non-head replacement and sign bits.
        let entries = [11, 0, 22, -1, 11, i32::MIN, 0, 33, 44, i32::MAX]
            .into_iter().enumerate()
            .map(|(i, k)| (Value::I32(k), Value::I32(i as i32)))
            .collect();
        let object = vm.new_dictionary(&ty, entries)?;
        Ok((vm.dictionary_pairs(object)?, vm.total_steps()))
    }
    let control = table(false, None)?;
    assert_eq!(control.0.len(), 8);
    assert_eq!(control.0[0], (Value::I32(11), Value::I32(4)));
    assert_eq!(control.0[1], (Value::I32(0), Value::I32(6)));
    assert_eq!(table(true, None)?, control);
    assert!(control.1 > 10);
    assert_eq!(table(true, Some(control.1))?, control);
    for game in [false, true] {
        assert!(table(game, Some(control.1 - 1)).unwrap_err().to_string().contains("budget"));
    }
    Ok(())
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn rectangular_indices_byref_bounds_clone_and_overlap() -> unity_clr::Result<()> {
    run("RectangularAccess")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn boolean_text_statics_keep_distinct_identity_across_collection() -> unity_clr::Result<()> {
    run("BooleanStrings")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn linked_accessors_keep_struct_copy_and_reference_semantics() -> unity_clr::Result<()> {
    run("Accessors")
}

#[test]
#[ignore = "compile harness/CatalogAllocations.cs with mcs and set CATALOG_ALLOCATIONS_DLL"]
fn capacity_errors_resize_and_shallow_copy() -> unity_clr::Result<()> {
    run("CapacityAndCopy")
}

#[test]
fn domain_keeps_builtin_token_holes_and_rejects_out_of_range_tokens() {
    use unity_clr::value::TypeHandle;
    let vm = Runtime::with_game_config(Default::default());
    assert_eq!(vm.type_name(&TypeHandle::builtin(8)).unwrap(), "System.Int32");
    for token in [15, u32::MAX] {
        assert!(vm.type_name(&TypeHandle::builtin(token)).is_err());
    }
}
