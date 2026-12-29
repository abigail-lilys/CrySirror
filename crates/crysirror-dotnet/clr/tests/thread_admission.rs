// SPDX-License-Identifier: MPL-2.0
#![cfg(not(feature = "single-threaded"))]

use unity_clr::{Error, Runtime, RuntimeConfig, Value};

#[test]
#[ignore = "compile harness/ThreadAdmission.cs with mcs -target:library and set THREAD_ADMISSION_DLL"]
fn retained_workers_and_child_start_have_independent_quotas() -> unity_clr::Result<()> {
    let mut vm = Runtime::with_game_config(RuntimeConfig {
        max_steps: Some(1_000_000),
        ..Default::default()
    });
    let mut policy = vm.resource_limits();
    policy.max_guest_threads = Some(128);
    policy.max_running_guest_threads = Some(1);
    vm.set_resource_limits(policy.clone())?;
    let asm = vm.load_file(std::path::PathBuf::from(
        std::env::var_os("THREAD_ADMISSION_DLL").expect("thread harness"),
    ))?;
    let run = |vm: &mut Runtime, method, args: &[Value]| {
        vm.invoke_static(asm, "ThreadAdmission", method, args)
    };
    assert_eq!(
        run(&mut vm, "Retain", &[Value::I32(80)])?,
        Some(Value::I32(80))
    );
    policy.max_running_guest_threads = Some(0);
    vm.set_resource_limits(policy.clone())?;
    run(&mut vm, "Prepare", &[])?;
    assert!(matches!(
        run(&mut vm, "Start", &[]),
        Err(Error::ResourceLimit(_))
    ));
    // Denial must not publish a started thread or consume the delegate.
    policy.max_running_guest_threads = Some(1);
    vm.set_resource_limits(policy)?;
    assert_eq!(run(&mut vm, "Start", &[])?, Some(Value::I32(81)));
    Ok(())
}
