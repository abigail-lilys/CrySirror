// SPDX-License-Identifier: MPL-2.0
//! Linux player Baselib TLS, semaphore and private futex semantics. Each
//! installed domain has its own keys and queues. Threads hand off the CLR
//! domain while waiting; never pass guest addresses to a host syscall.
use super::{Runtime, Shared, on};
use crate::native::{
    Engine, R, host,
    math::{boolean, deref, put},
};
use crysirror_dotnet::clr::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const B: &str = "Unity.Baselib.LowLevel.Binding";
const HANDLE: &str = "Unity.Baselib.LowLevel.Binding+Baselib_SystemSemaphore_Handle";
const SEM_SIZE: usize = 32; // 6000.7 Linux x86-64 0x2c8f8a0: sem_init, pshared=0, count=0

#[derive(Default)]
struct State {
    next: isize,
    tls: HashMap<isize, HashMap<u64, isize>>,
    sems: HashMap<usize, Semaphore>,
    futex: HashMap<usize, VecDeque<u64>>,
}
struct Semaphore {
    owned: bool,
    permits: u32,
}
#[derive(Clone, Default)]
struct Domain(Arc<Mutex<State>>);
impl Domain {
    fn lock(&self) -> R<MutexGuard<'_, State>> {
        self.0
            .lock()
            .map_err(|_| host("Baselib synchronization state"))
    }
    fn tls(&self, vm: &Runtime, n: &str, a: &[Value]) -> R<Option<Value>> {
        let mut state = self.lock()?;
        if n == "Baselib_TLS_Alloc" {
            state.next = state
                .next
                .checked_add(1)
                .ok_or_else(|| host("TLS key space exhausted"))?;
            let key = state.next;
            state.tls.insert(key, HashMap::new());
            return Ok(Some(Value::NativeInt(key)));
        }
        let key = a[0].as_native_int()?;
        if n == "Baselib_TLS_Free" {
            state
                .tls
                .remove(&key)
                .ok_or_else(|| host("invalid TLS key"))?;
            return Ok(None);
        }
        let slot = state
            .tls
            .get_mut(&key)
            .ok_or_else(|| host("invalid TLS key"))?;
        let thread = vm.managed_thread_id();
        if n == "Baselib_TLS_Get" {
            return Ok(Some(Value::NativeInt(
                slot.get(&thread).copied().unwrap_or(0),
            )));
        }
        let data = a[1].as_native_int()?;
        if data == 0 {
            slot.remove(&thread);
        } else {
            slot.insert(thread, data);
        }
        Ok(None)
    }

    fn create(&self, e: &Engine, vm: &mut Runtime, a: &[Value], owned: bool) -> R<Option<Value>> {
        let ty = e.managed_type(vm, HANDLE)?;
        let key = if owned {
            vm.allocate_domain_storage(SEM_SIZE, 8)?
        } else {
            let ptr = a[0].as_native_int()? as usize;
            vm.check_owned_guest_range(ptr, SEM_SIZE)?;
            ptr
        };
        let mut state = self.lock()?;
        if state.sems.contains_key(&key) {
            return Err(host("semaphore already initialized"));
        }
        let result = vm
            .native_value_from_image(&ty, &key.to_le_bytes())
            .and_then(|value| put(vm, &a[usize::from(!owned)], value));
        if let Err(err) = result {
            if owned {
                vm.release_domain_storage(key)?;
            }
            return Err(err);
        }
        state.sems.insert(key, Semaphore { owned, permits: 0 });
        Ok(None)
    }

    fn semaphore(&self, e: &Engine, vm: &mut Runtime, n: &str, a: &[Value]) -> R<Option<Value>> {
        let v = deref(vm, &a[0])?;
        let ty = e.managed_type(vm, HANDLE)?;
        let key = usize::from_le_bytes(
            vm.native_value_image(&ty, &v)?
                .try_into()
                .map_err(|_| host("semaphore ABI"))?,
        );
        let start = Instant::now();
        let timeout = match n {
            "TryAcquire" => Some(Duration::ZERO),
            "TryTimedAcquire" => Some(millis(&a[1])?),
            _ => None,
        };
        loop {
            let mut state = self.lock()?;
            let sem = state
                .sems
                .get_mut(&key)
                .ok_or_else(|| host("invalid semaphore"))?;
            match n {
                "Free" | "FreeInplace" => {
                    if sem.owned != (n == "Free") {
                        return Err(host("semaphore ownership mismatch"));
                    }
                    if sem.owned {
                        vm.release_domain_storage(key)?;
                    }
                    state.sems.remove(&key);
                    drop(state);
                    vm.notify_domain_waiters();
                    return Ok(None);
                }
                "Release" => {
                    let count = a[1].as_i32()? as u32;
                    sem.permits = sem.permits.saturating_add(count).min(i32::MAX as u32);
                    drop(state);
                    if count > 0 {
                        vm.notify_domain_waiters();
                    }
                    return Ok(None);
                }
                _ if sem.permits > 0 => {
                    sem.permits -= 1;
                    return Ok(if timeout.is_some() {
                        boolean(true)
                    } else {
                        None
                    });
                }
                _ => {}
            }
            drop(state);
            let left = timeout.map(|t| t.saturating_sub(start.elapsed()));
            if left == Some(Duration::ZERO) {
                return Ok(boolean(false));
            }
            vm.park_domain_thread(left)?;
        }
    }

    fn futex(&self, vm: &mut Runtime, wait: bool, a: &[Value]) -> R<Option<Value>> {
        let ptr = a[0].as_native_int()? as usize;
        if ptr % 4 != 0 {
            return Err(host("unaligned futex"));
        }
        vm.check_owned_guest_range(ptr, 4)?;
        if !wait {
            let count = (a[1].as_i32()? as u32).min(i32::MAX as u32) as usize;
            let mut state = self.lock()?;
            if let Some(q) = state.futex.get_mut(&ptr) {
                q.drain(..count.min(q.len()));
                if q.is_empty() {
                    state.futex.remove(&ptr);
                }
                drop(state);
                if count > 0 {
                    vm.notify_domain_waiters();
                }
            }
            return Ok(None);
        }
        let start = Instant::now();
        let limit = millis(&a[2])?;
        if vm.read_native(ptr, 4)? != a[1].as_i32()?.to_le_bytes() || limit.is_zero() {
            return Ok(None);
        }
        // No other guest runs between the compare, enqueue and park.
        let thread = vm.managed_thread_id();
        self.lock()?.futex.entry(ptr).or_default().push_back(thread);
        loop {
            let remaining = limit.saturating_sub(start.elapsed());
            let result = vm.park_domain_thread(Some(remaining));
            let mut state = self.lock()?;
            let Some(q) = state.futex.get_mut(&ptr) else {
                return result.map(|_| None);
            };
            if !q.contains(&thread) {
                return result.map(|_| None);
            }
            if result.is_err() || start.elapsed() >= limit {
                q.retain(|t| *t != thread);
                if q.is_empty() {
                    state.futex.remove(&ptr);
                }
                return result.map(|_| None);
            }
        }
    }
}

fn millis(value: &Value) -> R<Duration> {
    Ok(Duration::from_millis(u64::from(value.as_i32()? as u32)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.managed_type_if_loaded(vm, B).ok().flatten().is_none() {
        return;
    }
    let state = Domain::default();
    for (name, count) in [
        ("Baselib_TLS_Alloc", 0),
        ("Baselib_TLS_Set", 2),
        ("Baselib_TLS_Get", 1),
        ("Baselib_TLS_Free", 1),
    ] {
        let d = state.clone();
        on(vm, e, B, &[name], count, true, move |_, vm, a| {
            d.tls(vm, name, a)
        });
    }
    for (name, n, arity) in [
        ("Baselib_SystemSemaphore_Create_Injected", "Create", 1),
        (
            "Baselib_SystemSemaphore_CreateInplace_Injected",
            "CreateInplace",
            2,
        ),
        ("Baselib_SystemSemaphore_Free_Injected", "Free", 1),
        (
            "Baselib_SystemSemaphore_FreeInplace_Injected",
            "FreeInplace",
            1,
        ),
        ("Baselib_SystemSemaphore_Acquire_Injected", "Acquire", 1),
        (
            "Baselib_SystemSemaphore_TryAcquire_Injected",
            "TryAcquire",
            1,
        ),
        (
            "Baselib_SystemSemaphore_TryTimedAcquire_Injected",
            "TryTimedAcquire",
            2,
        ),
        ("Baselib_SystemSemaphore_Release_Injected", "Release", 2),
    ] {
        let d = state.clone();
        on(vm, e, B, &[name], arity, true, move |e, vm, a| match n {
            "Create" | "CreateInplace" => d.create(e, vm, a, n == "Create"),
            _ => d.semaphore(e, vm, n, a),
        });
    }
    on(
        vm,
        e,
        B,
        &["Baselib_SystemFutex_NativeSupport"],
        0,
        true,
        |_, _, _| {
            Ok(boolean(
                crysirror_dotnet::clr::HostPlatform::current().blocking_wait_backend,
            ))
        },
    );
    for (name, wait) in [
        ("Baselib_SystemFutex_Wait", true),
        ("Baselib_SystemFutex_Notify", false),
    ] {
        let d = state.clone();
        on(vm, e, B, &[name], 3, true, move |_, vm, a| {
            d.futex(vm, wait, a)
        });
    }
}

#[test]
#[ignore = "requires original UnityEngine.CoreModule.dll"]
fn original_baselib_synchronization() -> anyhow::Result<()> {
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
    let call = move |vm: &mut Runtime, name: &str, a: &[Value]| -> R<Value> {
        let m = vm.find_method(asm, B, &format!("Baselib_{name}"), a.len())?;
        Ok(vm.invoke(m, a)?.unwrap_or(Value::Null))
    };
    let rt = vm.into_shared();
    let mut vm = rt.lock()?;
    let key = call(&mut vm, "TLS_Alloc", &[])?;
    call(&mut vm, "TLS_Set", &[key.clone(), Value::NativeInt(123)])?;
    let sem = call(&mut vm, "SystemSemaphore_Create", &[])?;
    let args = std::slice::from_ref(&sem);
    assert_eq!(
        call(&mut vm, "SystemSemaphore_TryAcquire", args)?,
        Value::I32(0)
    );
    let start = Instant::now();
    assert_eq!(
        call(
            &mut vm,
            "SystemSemaphore_TryTimedAcquire",
            &[sem.clone(), Value::I32(2)]
        )?,
        Value::I32(0)
    );
    assert!(start.elapsed() >= Duration::from_millis(2));
    let addr = vm.allocate_domain_storage(SEM_SIZE, 8)?;
    let ptr = Value::NativeInt(addr as isize);
    let inplace = call(
        &mut vm,
        "SystemSemaphore_CreateInplace",
        std::slice::from_ref(&ptr),
    )?;
    call(
        &mut vm,
        "SystemSemaphore_Release",
        &[inplace.clone(), Value::I32(1)],
    )?;
    call(
        &mut vm,
        "SystemSemaphore_Acquire",
        std::slice::from_ref(&inplace),
    )?;
    call(&mut vm, "SystemSemaphore_FreeInplace", &[inplace])?;
    assert_eq!(vm.domain_storage_length(addr), Some(SEM_SIZE));
    vm.write_native(addr, &42i32.to_le_bytes())?;
    assert_eq!(
        call(&mut vm, "SystemFutex_NativeSupport", &[])?,
        Value::I32(1)
    );
    call(
        &mut vm,
        "SystemFutex_Wait",
        &[ptr.clone(), Value::I32(41), Value::I32(0)],
    )?;
    let worker = rt.clone();
    let k = key.clone();
    let s = sem.clone();
    let p = ptr.clone();
    let join = std::thread::spawn(move || -> R<()> {
        let mut thread = worker.lock()?;
        assert_eq!(
            call(&mut thread, "TLS_Get", std::slice::from_ref(&k))?,
            Value::NativeInt(0)
        );
        call(&mut thread, "TLS_Set", &[k, Value::NativeInt(999)])?;
        call(&mut thread, "SystemSemaphore_Release", &[s, Value::I32(2)])?;
        thread.write_native(addr, &77i32.to_le_bytes())?;
        call(
            &mut thread,
            "SystemFutex_Notify",
            &[p, Value::I32(1), Value::I32(0)],
        )?;
        Ok(())
    });
    let t = Instant::now();
    call(
        &mut vm,
        "SystemFutex_Wait",
        &[ptr, Value::I32(42), Value::I32(3000)],
    )?;
    assert!(t.elapsed() < Duration::from_secs(3));
    assert_eq!(vm.read_native(addr, 4)?, 77i32.to_le_bytes());
    assert_eq!(
        call(&mut vm, "TLS_Get", std::slice::from_ref(&key))?,
        Value::NativeInt(123)
    );
    for result in [1, 1, 0] {
        assert_eq!(
            call(&mut vm, "SystemSemaphore_TryAcquire", args)?,
            Value::I32(result)
        );
    }
    call(&mut vm, "SystemSemaphore_Free", args)?;
    call(&mut vm, "TLS_Free", &[key])?;
    vm.release_domain_storage(addr)?;
    drop(vm);
    join.join().unwrap()?;
    Ok(())
}
