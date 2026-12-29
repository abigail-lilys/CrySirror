// SPDX-License-Identifier: MPL-2.0
//! Baselib uses elapsed real time, even when the player clock is paused.
//! The Linux 6000.7 Player returns raw monotonic nanoseconds (0x2c8fdc0),
//! a pair of u64s (0x2c8fd80) and waits in milliseconds (0x2c8fe10).
use super::{Runtime, Shared, on};
use crate::native::math::put;
use crysirror_dotnet::clr::Value;
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

const BINDING: &str = "Unity.Baselib.LowLevel.Binding";
const RATIO: &str = "Unity.Baselib.LowLevel.Binding+Baselib_Timer_TickToNanosecondConversionRatio";
static EPOCH: OnceLock<Instant> = OnceLock::new();

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.managed_type_if_loaded(vm, BINDING)
        .ok()
        .flatten()
        .is_none()
    {
        return;
    }
    let start = Instant::now();
    let epoch = *EPOCH.get_or_init(|| start);
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Timer_GetHighPrecisionTimerTicks"],
        0,
        true,
        move |_, _, _| Ok(Some(Value::I64(epoch.elapsed().as_nanos() as i64))),
    );
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Timer_GetTimeSinceStartupInSeconds"],
        0,
        true,
        move |_, _, _| Ok(Some(Value::F64(start.elapsed().as_secs_f64()))),
    );
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Timer_GetTicksToNanosecondsConversionRatio_Injected"],
        1,
        true,
        |e, vm, a| {
            let ty = e.managed_type(vm, RATIO)?;
            let mut bytes = [0; 16];
            bytes[0] = 1;
            bytes[8] = 1;
            let v = vm.native_value_from_image(&ty, &bytes)?;
            put(vm, &a[0], v)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Timer_WaitForAtLeast"],
        1,
        true,
        |_, vm, a| {
            let delay = Duration::from_millis(u64::from(a[0].as_i32()? as u32));
            let t = Instant::now();
            while let Some(left) = delay.checked_sub(t.elapsed()).filter(|d| !d.is_zero()) {
                vm.park_domain_thread(Some(left))?;
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Thread_YieldExecution"],
        0,
        true,
        |_, vm, _| {
            vm.park_domain_thread(Some(Duration::ZERO))?;
            std::thread::yield_now();
            Ok(None)
        },
    );
    // A stable opaque guest thread identity. Never export a host pthread pointer.
    on(
        vm,
        e,
        BINDING,
        &["Baselib_Thread_GetCurrentThreadId"],
        0,
        true,
        |_, vm, _| Ok(Some(Value::NativeInt(vm.managed_thread_id() as isize))),
    );
}

#[test]
#[ignore = "requires original UnityEngine.CoreModule.dll"]
fn original_baselib_clock_and_rational_time() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    for m in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        if dir.join(m).exists() {
            vm.load_assembly(&fs::read(dir.join(m))?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let call = |vm: &mut Runtime, ty: &str, name: &str, a: &[Value]| -> anyhow::Result<Value> {
        let m = vm.find_method(asm, ty, name, a.len())?;
        Ok(vm.invoke(m, a)?.unwrap_or(Value::Null))
    };
    let base = |vm: &mut Runtime, name: &str| call(vm, BINDING, name, &[]);
    let thread = base(&mut vm, "Baselib_Thread_GetCurrentThreadId")?;
    assert!(matches!(thread,Value::NativeInt(n) if n!=0));
    base(&mut vm, "Baselib_Thread_YieldExecution")?;
    assert_eq!(thread, base(&mut vm, "Baselib_Thread_GetCurrentThreadId")?);
    let ratio = base(
        &mut vm,
        "Baselib_Timer_GetTicksToNanosecondsConversionRatio",
    )?;
    let rt = e.managed_type(&vm, RATIO)?;
    assert_eq!(
        vm.native_value_image(&rt, &ratio)?,
        [1u64.to_le_bytes(); 2].concat()
    );
    let ticks = |vm: &mut Runtime| -> anyhow::Result<i64> {
        let Value::I64(n) = base(vm, "Baselib_Timer_GetHighPrecisionTimerTicks")? else {
            anyhow::bail!("timer result")
        };
        Ok(n)
    };
    let secs = |vm: &mut Runtime| -> anyhow::Result<f64> {
        Ok(base(vm, "Baselib_Timer_GetTimeSinceStartupInSeconds")?.as_f64()?)
    };
    let t0 = ticks(&mut vm)?;
    let s0 = secs(&mut vm)?;
    call(
        &mut vm,
        BINDING,
        "Baselib_Timer_WaitForAtLeast",
        &[Value::I32(3)],
    )?;
    let s1 = secs(&mut vm)?;
    let t1 = ticks(&mut vm)?;
    assert!(t1 - t0 >= 3_000_000);
    assert!(s1 - s0 >= 0.003 && s1 - s0 <= (t1 - t0) as f64 * 1e-9 + 1e-9);

    let rate = "Unity.IntegerTime.RationalTime+TicksPerSecond";
    let time = "Unity.IntegerTime.RationalTime";
    let ext = "Unity.IntegerTime.RationalTimeExtensions";
    let rate_ty = e.managed_type(&vm, rate)?;
    let make = |vm: &mut Runtime, n: u32, d: u32| {
        vm.native_value_from_image(&rate_ty, &[n.to_le_bytes(), d.to_le_bytes()].concat())
    };
    for (n, d, valid) in [(0, 0, 0), (24, 0, 0), (0, 1, 1), (24000, 1001, 1)] {
        let r = make(&mut vm, n, d)?;
        assert_eq!(call(&mut vm, rate, "IsValid", &[r])?, Value::I32(valid));
    }
    let tt = e.managed_type(&vm, time)?;
    for (seconds, expected) in [
        (1.49, 35i64),
        (-1.49, -35),
        (1e30, i64::MAX),
        (-1e30, i64::MIN),
    ] {
        let r = make(&mut vm, 24, 1)?;
        let t = call(&mut vm, time, "FromDouble", &[Value::F64(seconds), r])?;
        let bytes = vm.native_value_image(&tt, &t)?;
        assert_eq!(bytes[..8], expected.to_le_bytes());
        assert_eq!(call(&mut vm, ext, "IsValid", &[t])?, Value::I32(1));
    }
    let mut value = |count: i64, n: u32| {
        let mut bytes = count.to_le_bytes().to_vec();
        bytes.extend(n.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        vm.native_value_from_image(&tt, &bytes)
    };
    let a = value(11, 24)?;
    let b = value(4, 24)?;
    let c = value(11, 30)?;
    let z = value(0, 24)?;
    for (name, expected) in [
        ("Add", 15i64),
        ("Subtract", 7),
        ("Divide", 2),
        ("Multiply", 44),
    ] {
        let result = call(&mut vm, ext, name, &[a.clone(), b.clone()])?;
        let bytes = vm.native_value_image(&tt, &result)?;
        assert_eq!(bytes[..8], expected.to_le_bytes());
        assert_eq!(bytes[8..12], 24u32.to_le_bytes());
    }
    for (name, other, msg) in [
        ("Add", c, "Mixed rate operations are not supported"),
        ("Divide", z, "Division by Zero"),
    ] {
        let err = call(&mut vm, ext, name, &[a.clone(), other]).unwrap_err();
        assert!(
            matches!(err.downcast_ref::<crysirror_dotnet::clr::Error>(),Some(crysirror_dotnet::clr::Error::Managed{type_name,message,..}) if type_name=="System.ArgumentException" && message==msg),
            "{err:?}"
        );
    }
    let zero = make(&mut vm, 0, 1)?;
    let t = call(&mut vm, time, "FromDouble", &[Value::F64(5.), zero])?;
    assert_eq!(call(&mut vm, ext, "ToDouble", &[t])?, Value::F64(0.));
    Ok(())
}
