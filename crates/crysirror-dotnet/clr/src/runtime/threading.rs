//! Real OS threads sharing a managed domain through exclusive ownership.
//!
//! The first threading profile serializes managed instructions. Parking moves
//! the complete domain out of a Runtime, publishes its local roots and lets a
//! different OS thread execute it. No borrowed heap pointer crosses a handoff.
use super::*;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
mod background_finalizer;
#[cfg(test)]
mod background_finalizer_tests;
mod host_exit;
#[cfg(test)]
mod host_exit_tests;
mod profile;
mod queue;
mod task_worker;
use std::thread::{self, ThreadId};
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

const THREAD_ID: u32 = 0xf930_0001;
const THREAD_DELEGATE: u32 = 0xf930_0002;
const THREAD_ARGUMENT: u32 = 0xf930_0003;
const THREAD_CONTEXT: u32 = 0xf930_0004;
const THREAD_CULTURE: u32 = 0xf930_0005;
const THREAD_UI_CULTURE: u32 = 0xf930_0006;

type PoolWork = Box<dyn FnOnce(&mut Runtime) -> Result<()> + Send>;
struct PoolJob {
    work: PoolWork,
    _roots: Vec<RootedObject>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThreadStatus {
    Unstarted,
    Running,
    Stopped,
}
struct ThreadInfo {
    object: ObjectRef,
    root: Option<RootedObject>,
    status: ThreadStatus,
    parameterized: bool,
    pool: bool,
    host: bool,
    background: bool,
    name: Option<Vec<u16>>,
    stack_size: Option<usize>,
    interrupt_pending: bool,
    wait_depth: usize,
}

#[derive(Default)]
pub(super) struct ThreadingState {
    threads: HashMap<u64, ThreadInfo>,
    pool_jobs: VecDeque<PoolJob>,
    pool_workers: usize,
    pool_idle: usize,
    pool_busy: usize,
    pool_limits: profile::PoolLimits,
    pool_completed: u64,
    host_failures: VecDeque<Error>,
}
impl ThreadingState {
    pub(super) fn prune(&mut self, heap: &Heap) {
        self.threads
            .retain(|_, info| info.root.is_some() || heap.is_live(info.object));
    }
}

struct GateState {
    available: Option<RuntimeDomain>,
    owner: Option<u64>,
    native_owner: Option<ThreadId>,
    ready: VecDeque<u64>,
    roots: HashMap<u64, Vec<Value>>,
    blocked: HashSet<u64>,
    next_id: u64,
    owners: usize,
    closing: bool,
    poison_reason: Option<String>,
    event_epoch: u64,
    host_ids: HashMap<ThreadId, u64>,
    host_lifetimes: HashMap<u64, Arc<AtomicBool>>,
    finalizer_signal: Option<std::sync::Weak<super::finalization::FinalizerSignal>>,
    active_native: HashSet<ThreadId>,
}

pub(super) struct DomainGate {
    state: Mutex<GateState>,
    changed: Arc<Condvar>,
    host_exits_pending: Arc<AtomicBool>,
}
impl DomainGate {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                available: None,
                owner: Some(1),
                native_owner: Some(thread::current().id()),
                ready: VecDeque::new(),
                roots: HashMap::default(),
                blocked: HashSet::default(),
                next_id: 2,
                owners: 1,
                closing: false,
                poison_reason: None,
                event_epoch: 0,
                host_ids: HashMap::from_iter([(thread::current().id(), 1)]),
                active_native: HashSet::default(),
                host_lifetimes: HashMap::default(),
                finalizer_signal: None,
            }),
            changed: Arc::new(Condvar::new()),
            host_exits_pending: Arc::new(AtomicBool::new(false)),
        }
    }
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
    fn wait<'a>(&self, state: MutexGuard<'a, GateState>) -> MutexGuard<'a, GateState> {
        self.changed
            .wait(state)
            .unwrap_or_else(|error| error.into_inner())
    }
    fn acquire<'a>(
        &self,
        mut state: MutexGuard<'a, GateState>,
        id: u64,
    ) -> (MutexGuard<'a, GateState>, RuntimeDomain) {
        if !state.ready.contains(&id) {
            state.ready.push_back(id);
        }
        loop {
            if state.available.is_some() && state.ready.front() == Some(&id) {
                state.ready.pop_front();
                let domain = state.available.take().expect("available managed domain");
                state.owner = Some(id);
                state.native_owner = Some(thread::current().id());
                state.roots.remove(&id);
                state.blocked.remove(&id);
                return (state, domain);
            }
            state = self.wait(state);
        }
    }
    fn allocate_id(&self) -> Result<u64> {
        let mut state = self.lock();
        let id = state.next_id;
        if id > i32::MAX as u64 {
            return Err(Error::ResourceLimit(
                "managed thread identity space exhausted".into(),
            ));
        }
        state.next_id += 1;
        Ok(id)
    }
    pub(super) fn add_parked_roots(&self, roots: &mut Vec<Value>) {
        for values in self.lock().roots.values() {
            roots.extend(values.iter().cloned());
        }
    }
}

/// A shared embedding handle whose scoped execution guards permit background
/// managed threads to progress between host calls.
///
/// Values returned from `with_runtime` must be independently rooted before the
/// closure returns if they contain managed object identities. `RootedObject`
/// is suitable; an unrooted `ObjectRef` does not keep its target alive.
pub struct SharedRuntime {
    gate: Arc<DomainGate>,
}
impl Clone for SharedRuntime {
    fn clone(&self) -> Self {
        self.gate.lock().owners += 1;
        Self {
            gate: self.gate.clone(),
        }
    }
}
impl Drop for SharedRuntime {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        state.owners -= 1;
        if state.owners == 0 {
            state.closing = true;
            self.gate.close_finalizer(&state);
        }
        self.gate.changed.notify_all();
    }
}
impl SharedRuntime {
    /// Acquire a scoped execution context for the current host OS thread.
    /// Reentering the same domain through another guard on the same native
    /// thread is rejected; a Rust callback can reenter its existing Runtime.
    pub fn lock(&self) -> Result<Runtime> {
        self.lock_context(true, false)
    }
    // Teardown must be possible even when normal guest admission is closed or
    // an unrelated worker failure is waiting to be reported to the host.
    fn lock_context(&self, check_status: bool, allow_closed: bool) -> Result<Runtime> {
        let native = thread::current().id();
        let mut state = self.gate.lock();
        if state.closing && !allow_closed {
            return Err(Error::Host(
                state
                    .poison_reason
                    .clone()
                    .unwrap_or_else(|| "managed runtime has shut down".into()),
            ));
        }
        if state.native_owner == Some(native) || state.active_native.contains(&native) {
            return Err(Error::Host("reentrant acquisition of the same managed domain; use the callback's existing Runtime".into()));
        }
        let id = if let Some(id) = state.host_ids.get(&native).copied() {
            id
        } else {
            let id = state.next_id;
            if id > i32::MAX as u64 {
                return Err(Error::ResourceLimit(
                    "managed thread identity space exhausted".into(),
                ));
            }
            state.next_id += 1;
            state.host_ids.insert(native, id);
            id
        };
        self.gate.register_host_lifetime(&mut state, id)?;
        state.owners += 1; // The returned guard itself keeps the domain open.
        state.active_native.insert(native);
        let (state, domain) = self.gate.acquire(state, id);
        drop(state);
        let mut runtime =
            Runtime::from_thread_domain(self.gate.clone(), domain, id, true, false, false);
        runtime.retire_exited_host_threads()?;
        if check_status {
            runtime.thread_status_check()?;
        }
        Ok(runtime)
    }
    pub fn with_runtime<T>(&self, action: impl FnOnce(&mut Runtime) -> Result<T>) -> Result<T> {
        let mut runtime = self.lock()?;
        action(&mut runtime)
    }
    /// Release this host thread's persistent TLS, ambient context and mutex
    /// ownership. Guest OS threads and pool workers manage their own lifetimes.
    /// An unattached thread is a no-op. Cleanup remains available after domain
    /// closure and does not consume another worker's pending host error.
    pub fn detach_current_thread(&self) -> Result<()> {
        if !self
            .gate
            .lock()
            .host_ids
            .contains_key(&thread::current().id())
        {
            return Ok(());
        }
        let mut runtime = self.lock_context(false, true)?;
        let id = runtime.thread_id;
        runtime.retire_host_state(id);
        runtime.execution_context = Value::Null;
        runtime.synchronization_context = Value::Null;
        {
            let mut state = runtime.thread_gate.lock();
            state.host_ids.remove(&thread::current().id());
            state.host_lifetimes.remove(&id);
        }
        runtime.thread_gate.unregister_host_lifetime(id);
        runtime.thread_notify();
        Ok(())
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // The next owner may hold live field/array aliases created by a parked
        // context. Publish this owner's managed writes before handing the
        // domain back, even when it simply leaves a host lock scope.
        let handoff_error = if self.domain.is_some() && !std::thread::panicking() {
            self.sync_native_before_handoff().err()
        } else {
            None
        };
        let gate = self.thread_gate.clone();
        let mut state = gate.lock();
        if std::thread::panicking() {
            state.closing = true;
            state.poison_reason.get_or_insert_with(|| {
                "native host panicked while owning the managed domain; runtime is closed".into()
            });
        }
        if let Some(error) = handoff_error {
            // Drop cannot return a failed synchronization. Closing the domain
            // prevents another owner from silently importing stale bytes.
            state.closing = true;
            state.poison_reason.get_or_insert_with(|| {
                format!("native storage synchronization failed while returning the managed domain: {error}")
            });
        }
        state.active_native.remove(&thread::current().id());
        state.ready.retain(|id| *id != self.thread_id);
        state.roots.remove(&self.thread_id);
        state.blocked.remove(&self.thread_id);
        if let Some(mut domain) = self.domain.take() {
            if !self.thread_worker && state.host_ids.values().any(|id| *id == self.thread_id) {
                domain.host_contexts.insert(
                    self.thread_id,
                    (
                        self.execution_context.clone(),
                        self.synchronization_context.clone(),
                    ),
                );
            }
            debug_assert!(state.available.is_none());
            state.available = Some(domain);
            state.owner = None;
            state.native_owner = None;
        }
        if self.thread_owner {
            state.owners -= 1;
            if state.owners == 0 {
                state.closing = true;
            }
        }
        if state.closing {
            gate.close_finalizer(&state);
        }
        gate.changed.notify_all();
    }
}

impl Runtime {
    fn from_thread_domain(
        gate: Arc<DomainGate>,
        mut domain: RuntimeDomain,
        id: u64,
        owner: bool,
        worker: bool,
        pool: bool,
    ) -> Self {
        let (execution_context, synchronization_context) = domain
            .host_contexts
            .remove(&id)
            .unwrap_or((Value::Null, Value::Null));
        Self {
            thread_affinity: std::marker::PhantomData,
            domain: Some(domain),
            thread_gate: gate,
            thread_id: id,
            thread_owner: owner,
            thread_worker: worker,
            thread_pool_worker: pool,
            thread_quantum: 0,
            task_inline_depth: 0,
            execution_context,
            synchronization_context,
            frames: Vec::new(),
            steps: 0,
            retired_steps: 0,
            transient_roots: Vec::new(),
            pending_exception: None,
            filter_boundaries: Vec::new(),
            interpreted_handlers: Vec::new(),
        }
    }
    pub fn into_shared(mut self) -> SharedRuntime {
        assert!(
            self.frames.is_empty(),
            "cannot detach an executing managed context"
        );
        if let Err(error) = self.sync_native_before_handoff() {
            self.poison_domain(format!(
                "native storage synchronization failed while sharing the managed domain: {error}"
            ));
        }
        let gate = self.thread_gate.clone();
        // Transfer the existing external-owner registration to SharedRuntime.
        self.thread_owner = false;
        let id = self.thread_id;
        let execution = self.execution_context.clone();
        let synchronization = self.synchronization_context.clone();
        self.host_contexts.insert(id, (execution, synchronization));
        {
            let mut state = gate.lock();
            // Exporting the initial owned Runtime also creates a persistent
            // host attachment whose real native exit must retire its state.
            let _ = gate.register_host_lifetime(&mut state, id);
            state.available = self.domain.take();
            state.owner = None;
            state.native_owner = None;
            state.roots.remove(&self.thread_id);
            gate.changed.notify_all();
        }
        SharedRuntime { gate }
    }
    /// Number of logical processors available to this process.
    pub fn processor_count() -> Result<i32> {
        let n = std::thread::available_parallelism().map_err(|e| Error::Host(e.to_string()))?;
        i32::try_from(n.get())
            .map_err(|_| Error::ResourceLimit("processor count exceeds Int32".into()))
    }

    pub fn managed_thread_id(&self) -> u64 {
        self.thread_id
    }
    /// Whether a separately bridged AOT boot call is running with no CLR
    /// execution-flow or synchronization override. This does not install one.
    pub fn has_unset_ambient_contexts(&self) -> bool {
        matches!(self.execution_context, Value::Null)
            && matches!(self.synchronization_context, Value::Null)
    }

    pub(crate) fn is_thread_pool_thread(&self) -> bool {
        self.thread_pool_worker
    }
    pub(crate) fn thread_roots(&self) -> Vec<Value> {
        let mut roots = self.transient_roots.clone();
        roots.push(self.execution_context.clone());
        roots.push(self.synchronization_context.clone());
        for frame in &self.frames {
            // A frame with no managed arguments still owns executable metadata.
            // Parking publishes this token together with the ordinary roots.
            roots.push(Value::MethodPtr(((*frame.method).clone()).into()));
            roots.extend(frame.args.iter().cloned());
            roots.extend(frame.locals.iter().cloned());
            roots.extend(frame.stack.iter().cloned());
            if let Some(object) = frame.exception {
                roots.push(Value::Object(object));
            }
            if let Some(CallContinuation::ConstructReference(object)) = frame.continuation {
                roots.push(Value::Object(object));
            }
        }
        if let Some(plan) = &self.pending_exception {
            roots.push(Value::Object(plan.object));
        }
        self.interpreted_handler_roots(&mut roots);
        roots
    }
    /// Notify parked native bindings after changing a wait predicate while
    /// owning this domain. Other wake sources share the same event epoch.
    pub fn notify_domain_waiters(&self) {
        self.thread_notify();
    }

    /// Park a native binding while releasing the managed execution domain.
    /// The caller must drop all adapter locks first and recheck its predicate
    /// after every wake, including on timeout. A zero timeout yields once.
    pub fn park_domain_thread(&mut self, timeout: Option<Duration>) -> Result<()> {
        self.thread_park(timeout)
    }

    pub(crate) fn thread_notify(&self) {
        let mut state = self.thread_gate.lock();
        state.event_epoch = state.event_epoch.wrapping_add(1);
        self.thread_gate.changed.notify_all();
    }
    pub(super) fn thread_status_check(&mut self) -> Result<()> {
        self.retire_exited_host_threads()?;
        let state = self.thread_gate.lock();
        if state.closing {
            return Err(Error::Host(
                state
                    .poison_reason
                    .clone()
                    .unwrap_or_else(|| "managed runtime is shutting down".into()),
            ));
        }
        drop(state);
        if !self.thread_worker {
            if let Some(error) = self.threading.host_failures.pop_front() {
                return Err(error);
            }
        }
        Ok(())
    }
    pub(super) fn poison_domain(&self, reason: String) {
        let mut state = self.thread_gate.lock();
        state.closing = true;
        state.poison_reason.get_or_insert(reason);
        state.event_epoch = state.event_epoch.wrapping_add(1);
        self.thread_gate.close_finalizer(&state);
        self.thread_gate.changed.notify_all();
    }
    #[inline(always)]
    pub(crate) fn thread_safepoint(&mut self) -> Result<()> {
        self.thread_quantum += 1;
        if self.thread_quantum < 128 {
            return Ok(());
        }
        self.thread_safepoint_handoff()
    }
    #[inline(never)]
    fn thread_safepoint_handoff(&mut self) -> Result<()> {
        self.thread_quantum = 0;
        self.thread_status_check()?;
        let gate = self.thread_gate.clone();
        let mut state = gate.lock();
        if state.ready.is_empty() {
            return Ok(());
        }
        self.sync_native_before_handoff()?;
        state.roots.insert(self.thread_id, self.thread_roots());
        state.available = self.domain.take();
        state.owner = None;
        state.native_owner = None;
        gate.changed.notify_all();
        let (state, domain) = gate.acquire(state, self.thread_id);
        self.domain = Some(domain);
        drop(state);
        self.sync_native_after_handoff()?;
        self.thread_status_check()
    }
    /// Suspend the current context after atomically publishing roots and
    /// releasing the domain. Every return path owns the domain again.
    pub(crate) fn thread_park(&mut self, timeout: Option<Duration>) -> Result<()> {
        self.thread_status_check()?;
        // A host-pumped target can yield without an OS wait. Reject actual
        // blocking before publishing roots or releasing domain ownership.
        if !crate::HostPlatform::current().blocking_wait_backend {
            if timeout.is_some_and(|duration| duration.is_zero()) {
                return Ok(());
            }
            crate::platform::require_blocking_waits()?;
        }
        let deadline = timeout.map(crate::platform::deadline_after).transpose()?;
        self.sync_native_before_handoff()?;
        let gate = self.thread_gate.clone();
        let mut state = gate.lock();
        let epoch = state.event_epoch;
        state.roots.insert(self.thread_id, self.thread_roots());
        state.blocked.insert(self.thread_id);
        state.available = self.domain.take();
        state.owner = None;
        state.native_owner = None;
        gate.changed.notify_all();
        while state.event_epoch == epoch
            && !state.closing
            && !gate.host_exits_pending.load(Ordering::Acquire)
        {
            if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(crate::platform::instant_now()?);
                if remaining.is_zero() {
                    break;
                }
                state = gate
                    .changed
                    .wait_timeout(state, remaining.min(Duration::from_millis(20)))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            } else {
                // TLS exit cannot lock the gate. Its atomic notification may
                // race the condvar's unlock-and-wait transition; a bounded wait
                // closes that lost-notification window without blocking a
                // native thread destructor or running IL from TLS teardown.
                state = gate
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            }
        }
        let (state, domain) = gate.acquire(state, self.thread_id);
        self.domain = Some(domain);
        drop(state);
        self.sync_native_after_handoff()?;
        self.thread_status_check()
    }
    pub(super) fn running_guest_threads(&self) -> usize {
        self.threading.threads.iter().filter(|(id, info)| {
            !info.host && !info.pool && info.status == ThreadStatus::Running
                && !self.is_background_finalizer_thread(**id)
        }).count()
    }

    pub(crate) fn has_thread_work(&self) -> bool {
        self.has_background_finalizer_work()
            || !self.threading.pool_jobs.is_empty()
            || self.threading.pool_busy != 0
            || self.threading.threads.iter().any(|(id, info)| {
                *id != self.thread_id
                    && !self.is_background_finalizer_thread(*id)
                    && !info.host
                    && !info.pool
                    && info.status == ThreadStatus::Running
            })
    }
    /// Allow foreground guest threads to finish while continuing to hand off
    /// execution. Background pool workers do not keep an embedding owner alive.
    pub fn wait_for_foreground_threads(&mut self) -> Result<()> {
        loop {
            self.thread_status_check()?;
            let pending = self.threading.threads.iter().any(|(id, info)| {
                *id != self.thread_id
                    && !self.is_background_finalizer_thread(*id)
                    && !info.host
                    && !info.background
                    && info.status == ThreadStatus::Running
            });
            if !pending {
                return Ok(());
            }
            self.thread_park(None)?;
        }
    }
    fn thread_object(&mut self, id: u64, pool: bool, host: bool) -> Result<ObjectRef> {
        if let Some(info) = self.threading.threads.get(&id) {
            return Ok(info.object);
        }
        let ty = self.builtin_type("System.Threading.Thread");
        let object = self.heap.allocate(ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(
                FieldHandle::new(usize::MAX, THREAD_ID, ty),
                Value::I64(id as i64),
            )]),
        })?;
        let root = self.heap.root(object)?;
        self.threading.threads.insert(
            id,
            ThreadInfo {
                object,
                root: Some(root),
                status: ThreadStatus::Running,
                parameterized: false,
                pool,
                host,
                background: pool,
                name: pool.then(|| ".NET TP Worker".encode_utf16().collect()),
                stack_size: None,
                interrupt_pending: false,
                wait_depth: 0,
            },
        );
        Ok(object)
    }
    fn thread_value_id(&self, value: &Value) -> Result<u64> {
        let ObjectData::Instance { ty, fields } = self.heap.get(value.as_object()?)? else {
            return Err(invalid("Thread storage is not an object"));
        };
        fields
            .get(&FieldHandle::new(usize::MAX, THREAD_ID, ty.clone()))
            .ok_or_else(|| invalid("Thread has not been initialized"))?
            .as_i64()
            .map(|id| id as u64)
    }
    fn thread_finish(&mut self, error: Option<Error>) {
        let id = self.thread_id;
        if let Some(info) = self.threading.threads.get_mut(&id) {
            info.status = ThreadStatus::Stopped;
            info.root = None;
            info.interrupt_pending = false;
            info.wait_depth = 0;
            let object = info.object;
            if let Ok(ObjectData::Instance { fields, .. }) = self.heap.get_mut(object) {
                fields.retain(|key, _| {
                    key.token != THREAD_DELEGATE
                        && key.token != THREAD_ARGUMENT
                        && key.token != THREAD_CONTEXT
                        && key.token != THREAD_CULTURE
                        && key.token != THREAD_UI_CULTURE
                });
            }
        }
        self.thread_statics.remove(&id);
        self.lifecycle_thread_exited(id);
        self.type_init_waits.remove(&id);
        self.host_contexts.remove(&id);
        self.synchronization.thread_exited(id);
        self.wait_handles.thread_exited(id);
        self.thread_local_thread_exited(id);
        if let Some(error) = error {
            if !self.thread_gate.lock().closing {
                self.threading.host_failures.push_back(error);
            }
        }
        self.thread_notify();
    }
    fn native_worker(
        gate: Arc<DomainGate>,
        id: u64,
        pool: bool,
        work: impl FnOnce(&mut Runtime) -> Result<()> + Send + 'static,
        name: Option<String>,
        stack: Option<usize>,
    ) -> Result<()> {
        crate::platform::require_native_threads()?;
        let mut builder = thread::Builder::new();
        if let Some(name) = name {
            builder = builder.name(name);
        }
        // The managed stack size is a hint. Rust callbacks and interpreter
        // frames still need a safe native minimum on this backend.
        if let Some(stack) = stack {
            builder = builder.stack_size(stack.max(2 * 1024 * 1024));
        }
        builder
            .spawn(move || {
                let state = gate.lock();
                let (mut state, domain) = gate.acquire(state, id);
                state.active_native.insert(thread::current().id());
                drop(state);
                let mut runtime = Runtime::from_thread_domain(gate, domain, id, false, true, pool);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    runtime.thread_status_check()?;
                    runtime.thread_object(id, pool, false)?;
                    work(&mut runtime)
                }));
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error),
                    Err(_) => {
                        let message = format!("managed worker {id} panicked; runtime is closed");
                        runtime.poison_domain(message.clone());
                        Some(Error::Host(message))
                    }
                };
                if pool {
                    runtime.threading.pool_workers -= 1;
                }
                runtime.thread_finish(error);
            })
            .map_err(|error| Error::Host(format!("could not start OS thread: {error}")))?;
        Ok(())
    }
    pub(super) fn queued_pool_resource_count(&self) -> usize {
        self.threading.pool_jobs.len()
    }
    #[cfg(test)]
    pub(super) fn pool_resource_worker_count(&self) -> usize {
        self.threading.pool_workers
    }
    pub(crate) fn queue_thread_pool<F>(&mut self, roots: &[Value], work: F) -> Result<()>
    where
        F: FnOnce(&mut Runtime) -> Result<()> + Send + 'static,
    {
        self.thread_status_check()?;
        self.check_pool_work_admission()?;
        self.threading
            .pool_jobs
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let mut objects = Vec::new();
        for value in roots {
            value.visit_object_refs(|object| objects.push(object));
        }
        objects.sort_by_key(|object| (object.heap_id, object.slot, object.generation));
        objects.dedup();
        let rooted = objects
            .into_iter()
            .map(|object| self.heap.root(object))
            .collect::<Result<Vec<_>>>()?;
        // Create capacity before publishing work, so spawn failure cannot leave
        // a Task permanently queued with no worker able to execute it.
        self.thread_pool_ensure_capacity(1)?;
        self.threading.pool_jobs.push_back(PoolJob {
            work: Box::new(work),
            _roots: rooted,
        });
        self.thread_notify();
        Ok(())
    }
    fn thread_pool_loop(&mut self) -> Result<()> {
        loop {
            if self.thread_gate.lock().closing {
                return Ok(());
            }
            // Lowering the maximum does not interrupt callbacks already in
            // flight. Excess workers retire only between jobs, and no callback
            // is admitted while the configured busy-worker cap is exhausted.
            if self.threading.pool_workers > self.threading.pool_limits.max_worker {
                return Ok(());
            }
            if self.threading.pool_busy >= self.threading.pool_limits.max_worker {
                self.threading.pool_idle += 1;
                let parked = self.thread_park(None);
                self.threading.pool_idle -= 1;
                parked?;
                continue;
            }
            let Some(job) = self.threading.pool_jobs.pop_front() else {
                self.threading.pool_idle += 1;
                let parked = self.thread_park(None);
                self.threading.pool_idle -= 1;
                if self.thread_gate.lock().closing {
                    return Ok(());
                }
                parked?;
                continue;
            };
            self.threading.pool_busy += 1;
            self.reset_step_budget();
            let result = catch_unwind(AssertUnwindSafe(|| {
                self.run_pool_execution_context(Value::Null, |runtime| (job.work)(runtime))
            }));
            self.threading.pool_busy -= 1;
            self.threading.pool_completed = self.threading.pool_completed.saturating_add(1);
            let id = self.thread_id;
            if let Some(info) = self.threading.threads.get_mut(&id) {
                info.background = true;
                info.name = Some(".NET TP Worker".encode_utf16().collect());
                // CoreCLR retains a pending Interrupt across callback reuse;
                // it is consumed by the next actual interruptible operation.
            }
            self.pending_exception = None;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => self.threading.host_failures.push_back(error),
                Err(_) => {
                    let message = "thread-pool work panicked; runtime is closed".to_string();
                    self.poison_domain(message.clone());
                    return Err(Error::Host(message));
                }
            }
            self.thread_notify();
        }
    }
    pub(super) fn thread_invoke_delegate(
        &mut self,
        callback: Value,
        parameter: Option<Value>,
    ) -> Result<()> {
        let owner = self.object_type_data(self.heap.get(callback.as_object()?)?);
        let signature = MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            return_type: TypeSig::Void,
            params: if parameter.is_some() {
                vec![TypeSig::Object]
            } else {
                vec![]
            },
            calling_convention: 0,
            sentinel: None,
        };
        let method = ExternalMethod {
            owner,
            name: "Invoke".into(),
            signature,
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        let mut args = vec![callback];
        if let Some(parameter) = parameter {
            args.push(parameter);
        }
        self.invoke_target(CallTarget::External(std::sync::Arc::new(method)), args)
            .map(|_| ())
            .map_err(|error| {
                let error = self.public_error(error);
                match error {
                    Error::Managed { .. } => Error::Host(format!(
                        "unhandled exception on managed thread {}: {error}",
                        self.thread_id
                    )),
                    other => other,
                }
            })
    }
    fn thread_timeout(&self, value: &Value, time_span: bool) -> Result<Option<Duration>> {
        let millis = if time_span {
            (self.timespan_ticks(value)? as f64 / 10000.0) as i64
        } else {
            i64::from(value.as_i32()?)
        };
        if !(-1..=i64::from(i32::MAX)).contains(&millis) {
            return Err(managed("System.ArgumentOutOfRangeException", "timeout"));
        }
        Ok((millis >= 0).then(|| Duration::from_millis(millis as u64)))
    }
    pub(crate) fn threading_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let owner = match self.base_type_name(&method.owner) {
            Ok(owner) => owner,
            Err(error) => return Some(Err(error.into())),
        };
        if owner == "System.Environment"
            && method.name == "get_ProcessorCount"
            && !method.signature.has_this
            && args.is_empty()
        {
            return Some(
                Self::processor_count()
                    .map(|n| Some(Value::I32(n)))
                    .map_err(Into::into),
            );
        }
        if owner == "System.Environment"
            && method.name == "get_CurrentManagedThreadId"
            && args.is_empty()
        {
            return Some(Ok(Some(Value::I32(self.thread_id as i32))));
        }
        if owner == "System.Threading.Thread" {
            return Some(self.thread_call(method, args));
        }
        if owner == "System.Threading.ThreadPool" {
            return Some(self.thread_pool_call(method, args));
        }
        None
    }
    fn thread_call(&mut self, method: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if let Some(result) = self.thread_profile_call(method, args) {
            return result;
        }
        self.thread_classic_signature(method, args)?;
        let parameters = self.external_key(method)?.parameter_types.clone();
        let unsupported =
            || Error::Unsupported(format!("Thread::{} {:?}", method.name, method.signature));
        match (method.name.as_str(), args.len()) {
            ("get_CurrentThread", 0) => {
                let object = self.thread_object(
                    self.thread_id,
                    self.thread_pool_worker,
                    !self.thread_worker,
                )?;
                Ok(Some(Value::Object(object)))
            }
            ("Sleep", 1) if parameters == ["System.Int32"] || parameters == ["System.TimeSpan"] => {
                let duration = self.thread_timeout(&args[0], parameters[0] == "System.TimeSpan")?;
                if !duration.is_some_and(|value| value.is_zero()) {
                    crate::platform::require_blocking_waits()?;
                }
                match duration {
                    Some(duration) if duration.is_zero() => {
                        self.thread_wait_park(Some(duration))?;
                        self.thread_check_interrupt()?;
                    }
                    Some(duration) => {
                        let end = crate::platform::instant_now()? + duration;
                        loop {
                            let left =
                                end.saturating_duration_since(crate::platform::instant_now()?);
                            if left.is_zero() {
                                break;
                            }
                            self.thread_wait_park(Some(left))?;
                            self.thread_check_interrupt()?;
                        }
                    }
                    None => loop {
                        self.thread_wait_park(None)?;
                    },
                }
                Ok(None)
            }
            ("Yield", 0) => {
                let had_waiters = !self.thread_gate.lock().ready.is_empty();
                self.thread_park(Some(Duration::ZERO))?;
                thread::yield_now();
                Ok(Some(Value::I32(i32::from(had_waiters))))
            }
            ("MemoryBarrier", 0) => {
                std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
                Ok(None)
            }
            ("SpinWait", 1) if parameters == ["System.Int32"] => {
                let iterations = args[0].as_i32()?.max(0) as u64;
                self.steps = self
                    .steps
                    .checked_add(iterations)
                    .ok_or_else(|| Error::ResourceLimit("spin work counter overflow".into()))?;
                if self
                    .config
                    .max_steps
                    .is_some_and(|limit| self.steps > limit)
                {
                    return Err(Error::ResourceLimit(
                        "SpinWait exhausted the execution budget".into(),
                    )
                    .into());
                }
                for _ in 0..iterations {
                    std::hint::spin_loop();
                    self.thread_safepoint()?;
                }
                Ok(None)
            }
            (".ctor", 2 | 3)
                if method.signature.has_this
                    && matches!(
                        parameters.first().map(String::as_str),
                        Some(
                            "System.Threading.ThreadStart"
                                | "System.Threading.ParameterizedThreadStart"
                        )
                    )
                    && (parameters.len() == 1
                        || parameters.get(1).map(String::as_str) == Some("System.Int32")) =>
            {
                if matches!(args[1], Value::Null) {
                    return Err(managed("System.ArgumentNullException", "start").into());
                }
                if !matches!(
                    self.heap.get(args[1].as_object()?)?,
                    ObjectData::Delegate { .. }
                ) {
                    return Err(invalid("Thread start is not a delegate").into());
                }
                let stack_size = if args.len() == 3 {
                    let n = args[2].as_i32()?;
                    if n < 0 {
                        return Err(
                            managed("System.ArgumentOutOfRangeException", "maxStackSize").into(),
                        );
                    }
                    (n != 0).then_some(n as usize)
                } else {
                    None
                };
                let id = self.thread_gate.allocate_id()?;
                let object = args[0].as_object()?;
                let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)? else {
                    return Err(invalid("Thread receiver is not an object").into());
                };
                fields.insert(
                    FieldHandle::new(usize::MAX, THREAD_ID, ty.clone()),
                    Value::I64(id as i64),
                );
                fields.insert(
                    FieldHandle::new(usize::MAX, THREAD_DELEGATE, ty.clone()),
                    args[1].clone(),
                );
                self.threading.threads.insert(
                    id,
                    ThreadInfo {
                        object,
                        root: None,
                        status: ThreadStatus::Unstarted,
                        parameterized: parameters[0] == "System.Threading.ParameterizedThreadStart",
                        pool: false,
                        host: false,
                        background: false,
                        name: None,
                        stack_size,
                        interrupt_pending: false,
                        wait_depth: 0,
                    },
                );
                Ok(None)
            }
            _ if method.signature.has_this && !args.is_empty() => {
                let id = self.thread_value_id(&args[0])?;
                let info = self
                    .threading
                    .threads
                    .get(&id)
                    .ok_or_else(|| invalid("Thread state no longer exists"))?;
                match (method.name.as_str(), args.len()) {
                    ("get_ManagedThreadId", 1) => Ok(Some(Value::I32(id as i32))),
                    ("get_IsThreadPoolThread", 1) => Ok(Some(Value::I32(i32::from(info.pool)))),
                    ("get_IsAlive", 1) => Ok(Some(Value::I32(i32::from(
                        info.status == ThreadStatus::Running,
                    )))),
                    ("get_ThreadState", 1) => {
                        let mut state = match info.status {
                            ThreadStatus::Unstarted => 8,
                            ThreadStatus::Running => 0,
                            ThreadStatus::Stopped => 16,
                        };
                        if info.background && info.status != ThreadStatus::Stopped {
                            state |= 4;
                        }
                        if info.wait_depth != 0 && info.status == ThreadStatus::Running {
                            state |= 32;
                        }
                        Ok(Some(Value::I32(state)))
                    }
                    ("get_IsBackground", 1) => {
                        if info.status == ThreadStatus::Stopped {
                            return Err(managed(
                                "System.Threading.ThreadStateException",
                                "thread has stopped",
                            )
                            .into());
                        }
                        Ok(Some(Value::I32(i32::from(info.background))))
                    }
                    ("set_IsBackground", 2) if parameters == ["System.Boolean"] => {
                        if info.status == ThreadStatus::Stopped {
                            return Err(managed(
                                "System.Threading.ThreadStateException",
                                "thread has stopped",
                            )
                            .into());
                        }
                        self.threading.threads.get_mut(&id).unwrap().background =
                            args[1].as_i32()? != 0;
                        self.thread_notify();
                        Ok(None)
                    }
                    ("get_Name", 1) => {
                        let name = info.name.clone();
                        Ok(Some(match name {
                            Some(name) => Value::Object(self.string_utf16(name)?),
                            None => Value::Null,
                        }))
                    }
                    ("set_Name", 2) if parameters == ["System.String"] => {
                        let name = if matches!(args[1], Value::Null) {
                            None
                        } else {
                            Some(self.string_value(&args[1])?)
                        };
                        self.threading.threads.get_mut(&id).unwrap().name = name;
                        Ok(None)
                    }
                    ("Start" | "UnsafeStart", 1 | 2)
                        if parameters.is_empty() || parameters == ["System.Object"] =>
                    {
                        if info.status != ThreadStatus::Unstarted {
                            return Err(managed(
                                "System.Threading.ThreadStateException",
                                "thread has already been started",
                            )
                            .into());
                        }
                        if args.len() == 2 && !info.parameterized {
                            return Err(managed(
                                "System.InvalidOperationException",
                                "thread does not accept a parameter",
                            )
                            .into());
                        }
                        // Check before rooting the delegate/context or publishing Running.
                        // The domain gate serializes this reservation with other starts.
                        if let Some(limit) = self.resource_limits().max_running_guest_threads {
                            crate::resource_limits::check_limit(
                                "running guest threads",
                                Some(limit),
                                self.running_guest_threads().saturating_add(1),
                            )?;
                        }
                        let (object, parameterized, name, stack) = (
                            info.object,
                            info.parameterized,
                            info.name.clone(),
                            info.stack_size,
                        );
                        let callback = match self.heap.get(object)? {
                            ObjectData::Instance { ty, fields } => fields
                                .get(&FieldHandle::new(usize::MAX, THREAD_DELEGATE, ty.clone()))
                                .cloned()
                                .ok_or_else(|| invalid("missing Thread delegate"))?,
                            _ => return Err(invalid("invalid Thread object").into()),
                        };
                        let parameter =
                            parameterized.then(|| args.get(1).cloned().unwrap_or(Value::Null));
                        let captured_context = if method.name == "UnsafeStart" {
                            Value::Null
                        } else {
                            self.capture_execution_context()?
                        };
                        if let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)? {
                            fields.insert(
                                FieldHandle::new(usize::MAX, THREAD_CONTEXT, ty.clone()),
                                captured_context.clone(),
                            );
                        }
                        let root = self.heap.root(object)?;
                        if let Some(parameter) = &parameter {
                            let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)?
                            else {
                                unreachable!()
                            };
                            fields.insert(
                                FieldHandle::new(usize::MAX, THREAD_ARGUMENT, ty.clone()),
                                parameter.clone(),
                            );
                        }
                        let info = self.threading.threads.get_mut(&id).unwrap();
                        info.root = Some(root);
                        info.status = ThreadStatus::Running;
                        // Managed Name retains all UTF-16 units. Native thread
                        // names cannot encode unpaired surrogates or NUL.
                        let native_name = name.map(|units| {
                            String::from_utf16_lossy(&units).replace('\0', "\u{fffd}")
                        });
                        let started = Self::native_worker(
                            self.thread_gate.clone(),
                            id,
                            false,
                            move |runtime| {
                                runtime.run_in_execution_context(captured_context, |runtime| {
                                    runtime.thread_apply_start_cultures(object)?;
                                    runtime.thread_invoke_delegate(callback, parameter)
                                })
                            },
                            native_name,
                            stack,
                        );
                        if let Err(error) = started {
                            let info = self.threading.threads.get_mut(&id).unwrap();
                            info.status = ThreadStatus::Unstarted;
                            info.root = None;
                            return Err(error.into());
                        }
                        Ok(None)
                    }
                    ("Join", 1 | 2)
                        if parameters.is_empty()
                            || parameters == ["System.Int32"]
                            || parameters == ["System.TimeSpan"] =>
                    {
                        let timeout = if args.len() == 2 {
                            self.thread_timeout(&args[1], parameters == ["System.TimeSpan"])?
                        } else {
                            None
                        };
                        if info.status == ThreadStatus::Unstarted {
                            return Err(managed(
                                "System.Threading.ThreadStateException",
                                "thread has not started",
                            )
                            .into());
                        }
                        let deadline = timeout.map(crate::platform::deadline_after).transpose()?;
                        loop {
                            if self
                                .threading
                                .threads
                                .get(&id)
                                .is_none_or(|info| info.status == ThreadStatus::Stopped)
                            {
                                return Ok((args.len() == 2).then_some(Value::I32(1)));
                            }
                            self.thread_check_interrupt()?;
                            let remaining = deadline.map(crate::platform::remaining).transpose()?;
                            if remaining.is_some_and(|value| value.is_zero()) {
                                return Ok(Some(Value::I32(0)));
                            }
                            self.thread_wait_park(remaining)?;
                        }
                    }
                    _ => Err(unsupported().into()),
                }
            }
            _ => Err(unsupported().into()),
        }
    }
    fn thread_pool_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if let Some(result) = self.thread_pool_modern_call(method, args) {
            return result;
        }
        if let Some(result) = self.thread_pool_profile_call(method, args) {
            return result;
        }
        self.thread_pool_classic_signature(method, args)?;
        let key = self.external_key(method)?;
        if matches!(
            method.name.as_str(),
            "QueueUserWorkItem" | "UnsafeQueueUserWorkItem"
        ) && !method.signature.has_this
            && method.signature.generic_arity == 0
            && (key.parameter_types == ["System.Threading.WaitCallback"]
                || key.parameter_types == ["System.Threading.WaitCallback", "System.Object"])
            && matches!(args.len(), 1 | 2)
        {
            if matches!(args[0], Value::Null) {
                return Err(managed("System.ArgumentNullException", "callBack").into());
            }
            let callback = args[0].clone();
            let state = args.get(1).cloned().unwrap_or(Value::Null);
            let context = if method.name == "QueueUserWorkItem" {
                self.capture_execution_context()?
            } else {
                Value::Null
            };
            self.queue_thread_pool(
                &[callback.clone(), state.clone(), context.clone()],
                move |runtime| {
                    runtime.run_in_execution_context(context, |runtime| {
                        runtime.thread_invoke_delegate(callback, Some(state))
                    })
                },
            )?;
            return Ok(Some(Value::I32(1)));
        }
        Err(Error::Unsupported(format!(
            "ThreadPool::{} {:?}",
            method.name, method.signature
        ))
        .into())
    }
}

#[cfg(test)]
mod detach_tests;
