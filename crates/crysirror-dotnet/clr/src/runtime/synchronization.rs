//! Monitor and volatile operations for the owned-domain managed-thread profile.
//!
//! Monitor state is mutated only while this OS thread owns the managed domain.
//! Blocking releases that ownership through `thread_park`; a condition pulse is
//! attached to an existing waiter, never remembered for a future `Wait`.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{fence, Ordering};
use std::time::Duration;

#[derive(Default)]
pub(super) struct SynchronizationState {
    monitors: HashMap<ObjectRef, MonitorState>,
    next_waiter: u64,
}

#[derive(Default)]
struct MonitorState {
    owner: Option<u64>,
    recursion: u32,
    entrants: HashSet<u64>,
    waiters: VecDeque<Waiter>,
}

struct Waiter {
    token: u64,
    thread: u64,
    pulsed: bool,
}

impl MonitorState {
    fn unused(&self) -> bool {
        self.owner.is_none() && self.entrants.is_empty() && self.waiters.is_empty()
    }
}

impl SynchronizationState {
    pub(super) fn roots(&self, values: &mut Vec<Value>) {
        values.extend(self.monitors.keys().copied().map(Value::Object));
    }

    /// The embedding runtime reports worker failure separately. Removing its
    /// bookkeeping prevents a terminated worker from retaining the whole domain.
    /// This is host teardown, not an implementation of managed Thread.Abort.
    pub(super) fn thread_exited(&mut self, thread: u64) {
        self.monitors.retain(|_, monitor| {
            if monitor.owner == Some(thread) {
                monitor.owner = None;
                monitor.recursion = 0;
            }
            monitor.entrants.remove(&thread);
            monitor.waiters.retain(|waiter| waiter.thread != thread);
            !monitor.unused()
        });
    }

    fn remove_unused(&mut self, object: ObjectRef) {
        if self.monitors.get(&object).is_some_and(MonitorState::unused) {
            self.monitors.remove(&object);
        }
    }
}

fn not_owner() -> Error {
    managed(
        "System.Threading.SynchronizationLockException",
        "the current managed thread does not own this monitor",
    )
}

fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("synchronization overload {}", method.name)).into()
}

impl Runtime {
    fn monitor_object(&self, value: &Value) -> Result<ObjectRef> {
        if matches!(value, Value::Null) {
            return Err(managed("System.ArgumentNullException", "obj"));
        }
        let object = value.as_object()?;
        self.heap.get(object)?;
        Ok(object)
    }

    fn monitor_timeout(
        &mut self,
        method: &ExternalMethod,
        index: usize,
        value: &Value,
    ) -> VmResult<Option<Duration>> {
        let signature = method
            .signature
            .params
            .get(index)
            .ok_or_else(|| unsupported(method))?;
        let milliseconds = if *signature == TypeSig::I4 {
            i64::from(value.as_i32()?)
        } else {
            let ty = self.resolve_sig(
                method.assembly,
                signature,
                &method.owner.generic_args,
                &method.method_args,
            )?;
            if !ty.is_builtin() || self.base_type_name(&ty)? != "System.TimeSpan" {
                return Err(unsupported(method));
            }
            // Monitor converts the duration to a whole millisecond count before
            // validating it. Integer division deliberately truncates toward zero.
            self.timespan_ticks(value)? / 10_000
        };
        if !(-1..=i64::from(i32::MAX)).contains(&milliseconds) {
            return Err(managed(
                "System.ArgumentOutOfRangeException",
                "monitor timeout must be -1 or a nonnegative Int32 millisecond count",
            )
            .into());
        }
        Ok((milliseconds >= 0).then(|| Duration::from_millis(milliseconds as u64)))
    }

    pub(super) fn monitor_acquire(&mut self, object: ObjectRef, timeout: Option<Duration>) -> Result<bool> {
        self.monitor_acquire_mode(object, timeout, true)
    }

    fn monitor_acquire_mode(
        &mut self,
        object: ObjectRef,
        timeout: Option<Duration>,
        interruptible: bool,
    ) -> Result<bool> {
        let thread = self.thread_id;
        let mut deadline = None;
        let outcome = (|| loop {
            let monitor = self.synchronization.monitors.entry(object).or_default();
            if monitor.owner.is_none() || monitor.owner == Some(thread) {
                monitor.recursion = monitor.recursion.checked_add(1).ok_or_else(|| {
                    managed("System.OverflowException", "monitor recursion overflow")
                })?;
                monitor.owner = Some(thread);
                return Ok(true);
            }
            if timeout == Some(Duration::ZERO) {
                return Ok(false);
            }
            // Uncontended/reentrant entry does not need a clock or an OS wait.
            // Check the required backend before publishing an entrant.
            crate::platform::require_blocking_waits()?;
            if deadline.is_none() {
                deadline = timeout.map(crate::platform::deadline_after).transpose()?;
            }
            let remaining = deadline.map(crate::platform::remaining).transpose()?;
            if remaining == Some(Duration::ZERO) {
                return Ok(false);
            }
            monitor.entrants.insert(thread);
            if interruptible {
                self.thread_wait_park(remaining)?;
            } else {
                self.thread_wait_park_uninterruptible(remaining)?;
            }
        })();
        if let Some(monitor) = self.synchronization.monitors.get_mut(&object) {
            monitor.entrants.remove(&thread);
        }
        self.synchronization.remove_unused(object);
        outcome
    }

    pub(super) fn monitor_exit(&mut self, object: ObjectRef) -> Result<()> {
        let thread = self.thread_id;
        let monitor = self
            .synchronization
            .monitors
            .get_mut(&object)
            .filter(|monitor| monitor.owner == Some(thread))
            .ok_or_else(not_owner)?;
        monitor.recursion -= 1;
        let released = monitor.recursion == 0;
        if released {
            monitor.owner = None;
        }
        self.synchronization.remove_unused(object);
        if released {
            self.thread_notify();
        }
        Ok(())
    }

    fn monitor_wait(&mut self, object: ObjectRef, timeout: Option<Duration>) -> Result<bool> {
        let thread = self.thread_id;
        let token = self
            .synchronization
            .next_waiter
            .checked_add(1)
            .ok_or_else(|| {
                Error::ResourceLimit("monitor waiter identity space exhausted".into())
            })?;
        let monitor = self
            .synchronization
            .monitors
            .get_mut(&object)
            .filter(|monitor| monitor.owner == Some(thread))
            .ok_or_else(not_owner)?;
        if timeout == Some(Duration::ZERO) {
            // No permit transfer occurs for a zero wait. Keep the recursion
            // count intact and retain the existing interrupt observation point.
            self.thread_check_interrupt()?;
            return Ok(false);
        }
        crate::platform::require_blocking_waits()?;
        let deadline = timeout.map(crate::platform::deadline_after).transpose()?;
        monitor
            .waiters
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let recursion = monitor.recursion;
        monitor.waiters.push_back(Waiter {
            token,
            thread,
            pulsed: false,
        });
        monitor.owner = None;
        monitor.recursion = 0;
        self.synchronization.next_waiter = token;
        self.thread_notify();

        let outcome = (|| loop {
            let waiter = self
                .synchronization
                .monitors
                .get(&object)
                .and_then(|monitor| monitor.waiters.iter().find(|waiter| waiter.token == token))
                .ok_or_else(|| invalid("lost monitor condition waiter"))?;
            if waiter.pulsed {
                return Ok(true);
            }
            let remaining = deadline.map(crate::platform::remaining).transpose()?;
            if remaining == Some(Duration::ZERO) {
                return Ok(false);
            }
            self.thread_wait_park(remaining)?;
        })();
        // Keep a root/entrant registration while changing from the condition
        // queue to the acquisition queue, including the timeout path.
        if let Some(monitor) = self.synchronization.monitors.get_mut(&object) {
            monitor.waiters.retain(|waiter| waiter.token != token);
            monitor.entrants.insert(thread);
        }
        // Host shutdown/failure is not a managed interrupt. Reacquiring a lock
        // from a failed domain could wait forever, so abort this guest operation.
        if matches!(&outcome, Err(Error::Host(_))) {
            if let Some(monitor) = self.synchronization.monitors.get_mut(&object) {
                monitor.entrants.remove(&thread);
            }
            self.synchronization.remove_unused(object);
            return outcome;
        }
        self.monitor_acquire_mode(object, None, false)?;
        let monitor = self
            .synchronization
            .monitors
            .get_mut(&object)
            .ok_or_else(|| invalid("lost reacquired monitor"))?;
        monitor.recursion = recursion;
        if outcome.is_ok() {
            self.thread_check_interrupt()?;
        }
        outcome
    }

    fn monitor_pulse(&mut self, object: ObjectRef, all: bool) -> Result<()> {
        let thread = self.thread_id;
        let monitor = self
            .synchronization
            .monitors
            .get_mut(&object)
            .filter(|monitor| monitor.owner == Some(thread))
            .ok_or_else(not_owner)?;
        for waiter in &mut monitor.waiters {
            if !waiter.pulsed {
                waiter.pulsed = true;
                if !all {
                    break;
                }
            }
        }
        self.thread_notify();
        Ok(())
    }

    pub(super) fn monitor_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let parameters = &method.signature.params;
        if method.signature.has_this
            || parameters.len() != args.len()
            || parameters.first() != Some(&TypeSig::Object)
        {
            return Err(unsupported(method));
        }
        let byref_bool = TypeSig::ByRef(Box::new(TypeSig::Bool));
        match method.name.as_str() {
            "Enter" | "TryEnter" => {
                let enter = method.name == "Enter";
                let taken = parameters.last() == Some(&byref_bool);
                let timeout_argument = if taken { args.len() - 1 } else { args.len() };
                if !(timeout_argument == 1 || (!enter && timeout_argument == 2))
                    || method.signature.return_type
                        != if enter || taken {
                            TypeSig::Void
                        } else {
                            TypeSig::Bool
                        }
                {
                    return Err(unsupported(method));
                }
                // The TimeSpan overload converts/validates its timeout before
                // forwarding to the lockTaken/int overload. CoreCLR and Mono
                // differ on this precedence; the fixture preserves both results.
                let span_timeout = if timeout_argument == 2 && parameters[1] != TypeSig::I4 {
                    Some(self.monitor_timeout(method, 1, &args[1])?)
                } else {
                    None
                };
                let taken_ref = if taken {
                    let Value::ByRef(reference) = &args[args.len() - 1] else {
                        return Err(invalid("lockTaken requires a managed byref").into());
                    };
                    if self.read_byref(reference)?.as_i32()? != 0 {
                        return Err(managed(
                            "System.ArgumentException",
                            "lockTaken must initially be false",
                        )
                        .into());
                    }
                    Some(reference)
                } else {
                    None
                };
                // The Int32 overload validates obj before millisecondsTimeout.
                let object = self.monitor_object(&args[0])?;
                let timeout = if timeout_argument == 2 {
                    match span_timeout {
                        Some(timeout) => timeout,
                        None => self.monitor_timeout(method, 1, &args[1])?,
                    }
                } else if enter {
                    None
                } else {
                    Some(Duration::ZERO)
                };
                let acquired = self.monitor_acquire(object, timeout)?;
                if let Some(reference) = taken_ref {
                    self.write_byref(reference, Value::I32(i32::from(acquired)))?;
                }
                Ok((!enter && !taken).then(|| Value::I32(i32::from(acquired))))
            }
            "Exit" | "IsEntered" | "Pulse" | "PulseAll" if args.len() == 1 => {
                let returns_bool = method.name == "IsEntered";
                if method.signature.return_type
                    != if returns_bool {
                        TypeSig::Bool
                    } else {
                        TypeSig::Void
                    }
                {
                    return Err(unsupported(method));
                }
                let object = self.monitor_object(&args[0])?;
                match method.name.as_str() {
                    "Exit" => self.monitor_exit(object)?,
                    "Pulse" => self.monitor_pulse(object, false)?,
                    "PulseAll" => self.monitor_pulse(object, true)?,
                    _ => {
                        return Ok(Some(Value::I32(i32::from(
                            self.synchronization
                                .monitors
                                .get(&object)
                                .is_some_and(|monitor| monitor.owner == Some(self.thread_id)),
                        ))));
                    }
                }
                Ok(None)
            }
            "Wait" if (1..=3).contains(&args.len()) => {
                if method.signature.return_type != TypeSig::Bool
                    || (args.len() == 3 && parameters[2] != TypeSig::Bool)
                {
                    return Err(unsupported(method));
                }
                if args.len() == 3 {
                    args[2].as_i32()?;
                }
                let span_timeout = if args.len() >= 2 && parameters[1] != TypeSig::I4 {
                    Some(self.monitor_timeout(method, 1, &args[1])?)
                } else {
                    None
                };
                let object = self.monitor_object(&args[0])?;
                let timeout = if args.len() >= 2 {
                    match span_timeout {
                        Some(timeout) => timeout,
                        None => self.monitor_timeout(method, 1, &args[1])?,
                    }
                } else {
                    None
                };
                Ok(Some(Value::I32(i32::from(
                    self.monitor_wait(object, timeout)?,
                ))))
            }
            _ => Err(unsupported(method)),
        }
    }

    pub(super) fn volatile_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let writing = method.name == "Write";
        if method.signature.has_this
            || !matches!(method.name.as_str(), "Read" | "Write")
            || args.len() != if writing { 2 } else { 1 }
            || method.signature.params.len() != args.len()
        {
            return Err(unsupported(method));
        }
        let Some(TypeSig::ByRef(element)) = method.signature.params.first() else {
            return Err(unsupported(method));
        };
        let Value::ByRef(reference) = &args[0] else {
            return Err(invalid("Volatile location must be a managed byref").into());
        };
        if (writing
            && (method.signature.params[1] != **element
                || method.signature.return_type != TypeSig::Void))
            || (!writing && method.signature.return_type != **element)
        {
            return Err(unsupported(method));
        }
        let value = if writing {
            args[1].clone()
        } else {
            self.read_byref(reference)?
        };
        let value = match element.as_ref() {
            TypeSig::Bool => Value::I32(i32::from(value.as_i32()? != 0)),
            TypeSig::I1 => Value::I32(value.as_i32()? as i8 as i32),
            TypeSig::U1 => Value::I32(value.as_i32()? as u8 as i32),
            TypeSig::I2 => Value::I32(value.as_i32()? as i16 as i32),
            TypeSig::U2 => Value::I32(value.as_i32()? as u16 as i32),
            TypeSig::I4 | TypeSig::U4 => Value::I32(value.as_i32()?),
            TypeSig::I8 | TypeSig::U8 => Value::I64(value.as_i64()?),
            TypeSig::R4 => Value::F32(value.as_f32()?),
            TypeSig::R8 => Value::F64(value.as_f64()?),
            TypeSig::I | TypeSig::U => {
                let Value::NativeInt(value) = value else {
                    return Err(unsupported(method));
                };
                Value::NativeInt(value)
            }
            TypeSig::MVar(_) => {
                let ty = self.resolve_sig(method.assembly, element, &[], &method.method_args)?;
                if self.is_value_type(&ty)? || !self.assignable(&value, &ty)? {
                    return Err(unsupported(method));
                }
                value
            }
            _ => return Err(unsupported(method)),
        };
        // Ownership transfer already orders all managed storage; the fence also
        // states the barrier contract for native calls around the same operation.
        fence(Ordering::SeqCst);
        if writing {
            self.write_byref(reference, value)?;
            Ok(None)
        } else {
            Ok(Some(value))
        }
    }
}
