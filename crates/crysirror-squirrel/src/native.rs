// SPDX-License-Identifier: MPL-2.0
//! Squirrel source VM without file, OS or device access. Every invocation has
//! an instruction allowance and a 32 MiB native arena. Host values are bounded
//! logical JSON values; retained closures are opaque per-session indices.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::NonNull,
    rc::Rc,
};
unsafe extern "C" {
    fn csq_new(
        cb: extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int,
        ctx: *mut c_void,
        expose_host: c_int,
    ) -> *mut c_void;
    fn csq_binding(p: *mut c_void, host: c_int, id: c_int) -> c_int;
    fn csq_write(
        p: *mut c_void,
        writer: extern "C" fn(*mut c_void, *const u8, usize) -> c_int,
        ctx: *mut c_void,
    ) -> c_int;
    fn csq_fork(p: *mut c_void, argc: c_int) -> c_int;
    fn csq_step(p: *mut c_void, slot: c_int, budget: u64) -> c_int;
    fn csq_end(p: *mut c_void, slot: c_int) -> c_int;
    fn csq_free(p: *mut c_void);
    fn csq_eval(p: *mut c_void, text: *const c_char, size: usize, budget: u64) -> c_int;
    fn csq_call(p: *mut c_void, name: *const c_char, reference: c_int, budget: u64) -> c_int;
    fn csq_error(p: *mut c_void) -> *const c_char;
    fn csq_fail(p: *mut c_void, text: *const c_char);
    fn csq_prepare(
        p: *mut c_void,
        text: *const c_char,
        size: usize,
        mode: c_int,
        reference: c_int,
        budget: u64,
    ) -> c_int;
    fn csq_apply(p: *mut c_void, argc: c_int) -> c_int;
    fn csq_restore(p: *mut c_void, top: c_int) -> c_int;
    fn csq_top(p: *mut c_void) -> c_int;
    fn csq_kind(p: *mut c_void, index: c_int) -> c_int;
    fn csq_integer(p: *mut c_void, index: c_int) -> i64;
    fn csq_push_integer(p: *mut c_void, n: i64) -> c_int;
    fn csq_number(p: *mut c_void, index: c_int) -> f64;
    fn csq_bool(p: *mut c_void, index: c_int) -> c_int;
    fn csq_string(p: *mut c_void, index: c_int, size: *mut usize) -> *const c_char;
    fn csq_next(p: *mut c_void, index: c_int) -> c_int;
    fn csq_pop(p: *mut c_void, count: c_int);
    fn csq_ref(p: *mut c_void, index: c_int) -> c_int;
    fn csq_push(p: *mut c_void, kind: c_int, n: f64, text: *const c_char, size: usize) -> c_int;
    fn csq_slot(p: *mut c_void, array: c_int) -> c_int;
}
type Host = Box<dyn FnMut(c_int, Vec<Value>) -> Result<crate::Argument<'static>>>;
struct ContextState {
    host: Host,
}
pub struct Interpreter {
    raw: NonNull<c_void>,
    context: Box<ContextState>,
    owner: PhantomData<Rc<()>>,
}
impl Interpreter {
    pub fn new(mut host: impl FnMut(Vec<Value>) -> Result<Value> + 'static) -> Result<Self> {
        Self::open(
            true,
            Box::new(move |ticket, args| {
                ensure!(ticket == -1, "unexpected host binding");
                host(args).map(crate::Argument::Owned)
            }),
        )
    }
    /// Open without a global host syscall. A callback is reachable only by
    /// passing an explicit Host argument to a guest closure.
    pub fn with_bindings(
        mut host: impl FnMut(u32, Vec<Value>) -> Result<crate::Argument<'static>> + 'static,
    ) -> Result<Self> {
        Self::open(
            false,
            Box::new(move |ticket, args| host(ticket.try_into()?, args)),
        )
    }
    fn open(expose: bool, host: Host) -> Result<Self> {
        let mut context = Box::new(ContextState { host });
        // Box keeps callback context stable. No callback can outlive the VM.
        let raw = NonNull::new(unsafe {
            csq_new(
                callback,
                (&mut *context as *mut ContextState).cast(),
                expose as c_int,
            )
        })
        .context("Squirrel VM allocation")?;
        Ok(Self {
            raw,
            context,
            owner: PhantomData,
        })
    }
    fn check(&self, status: i32) -> Result<()> {
        if status < 0 {
            let message = unsafe { CStr::from_ptr(csq_error(self.raw.as_ptr())) }.to_string_lossy();
            bail!("{message}");
        }
        Ok(())
    }
    fn validate_source(text: &str) -> Result<()> {
        ensure!(text.len() <= 256 * 1024, "Squirrel source budget");
        // Bound recursive compiler nesting, excluding quoted strings/comments.
        let (mut depth, mut quote, mut escape, mut block, mut line) =
            (0u32, 0u8, false, false, false);
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            let next = bytes.get(i + 1).copied().unwrap_or(0);
            if line {
                if c == b'\n' {
                    line = false;
                }
            } else if block {
                if c == b'*' && next == b'/' {
                    block = false;
                    i += 1;
                }
            } else if quote != 0 {
                if escape {
                    escape = false;
                } else if c == b'\\' {
                    escape = true;
                } else if c == quote {
                    quote = 0;
                }
            } else if c == b'/' && next == b'/' {
                line = true;
                i += 1;
            } else if c == b'/' && next == b'*' {
                block = true;
                i += 1;
            } else if c == b'"' || c == b'\'' {
                quote = c;
            } else if b"({[".contains(&c) {
                depth += 1;
                ensure!(depth <= 128, "Squirrel compiler nesting budget");
            } else if b")}]".contains(&c) {
                depth = depth.saturating_sub(1);
            }
            i += 1;
        }
        Ok(())
    }
    fn prepared<T>(
        &mut self,
        target: crate::Callable<'_>,
        budget: u64,
        action: impl FnOnce(*mut c_void) -> Result<T>,
    ) -> Result<T> {
        use crate::Callable::*;
        let (text, mode, reference) = match target {
            Bytecode(_) => bail!("native reference does not load external bytecode"),
            Source(text) => {
                Self::validate_source(text)?;
                (text, 0, -1)
            }
            Global(name) => {
                ensure!(
                    !name.is_empty() && name.len() <= 4096,
                    "Squirrel function name"
                );
                (name, 1, -1)
            }
            Closure(id) => ("", 2, id.try_into()?),
        };
        let raw = self.raw.as_ptr();
        // The VM is held exclusively. The stack and all references belong to
        // this session. No input slices or result pointers outlive the call.
        let top = unsafe { csq_top(raw) };
        let result = self
            .check(unsafe {
                csq_prepare(
                    raw,
                    text.as_ptr().cast(),
                    text.len(),
                    mode,
                    reference,
                    budget,
                )
            })
            .and_then(|_| action(raw));
        let restore = unsafe { csq_restore(raw, top) };
        let result = result?;
        self.check(restore)?;
        Ok(result)
    }
    /// Serialize with the linked VM's ABI. No guest bytecode loader is installed.
    pub fn bytecode(&mut self, text: &str, big_endian: bool) -> Result<Vec<u8>> {
        extern "C" fn append(ctx: *mut c_void, p: *const u8, n: usize) -> c_int {
            // SAFETY: sq_writeclosure invokes the writer synchronously and
            // supplies a readable nonempty slice for each write.
            let out = unsafe { &mut *ctx.cast::<Vec<u8>>() };
            if n > 8 * 1024 * 1024 - out.len() || out.try_reserve(n).is_err() {
                return 0;
            }
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(p, n) });
            1
        }
        self.prepared(crate::Callable::Source(text), 0, |raw| {
            let mut out = Vec::<u8>::new();
            ensure!(
                unsafe { csq_write(raw, append, (&mut out as *mut Vec<u8>).cast()) } >= 0,
                "Squirrel bytecode export failed or over budget"
            );
            if big_endian != cfg!(target_endian = "big") {
                crate::bytecode::swap(&mut out)?;
            }
            Ok(out)
        })
    }
    pub fn resolve(&mut self, name: &str) -> Result<u32> {
        self.prepared(crate::Callable::Global(name), 100_000, |raw| {
            ensure!(
                unsafe { csq_kind(raw, -2) } == 7,
                "Squirrel global is not callable"
            );
            let id = unsafe { csq_ref(raw, -2) };
            ensure!(id >= 0, "Squirrel closure budget");
            Ok(id as u32)
        })
    }
    /// Compile without running, retaining the closure for this session.
    pub fn compile(&mut self, text: &str) -> Result<u32> {
        self.prepared(crate::Callable::Source(text), 0, |raw| {
            let id = unsafe { csq_ref(raw, -2) };
            ensure!(id >= 0, "Squirrel closure budget");
            Ok(id as u32)
        })
    }
    /// Invoke with logical arguments and copy the result out before unwinding.
    pub fn invoke(
        &mut self,
        target: crate::Callable<'_>,
        args: &[Value],
        budget: u64,
    ) -> Result<Value> {
        ensure!(args.len() <= 64, "Squirrel argument count");
        let args = args.iter().map(crate::Argument::Data).collect::<Vec<_>>();
        self.invoke_bound(target, &args, budget)
    }
    pub fn invoke_bound(
        &mut self,
        target: crate::Callable<'_>,
        args: &[crate::Argument<'_>],
        budget: u64,
    ) -> Result<Value> {
        ensure!(args.len() <= 64, "Squirrel argument count");
        self.prepared(target, budget, |raw| {
            push_args(raw, args)?;
            if unsafe { csq_apply(raw, args.len() as i32) } < 0 {
                let message = unsafe { CStr::from_ptr(csq_error(raw)) }.to_string_lossy();
                bail!("{message}");
            }
            read(raw, -1, 0, &mut 0)
        })
    }
    /// Retain a compiled child on the same owner. No code runs before step.
    pub fn fork(&mut self, text: &str, args: &[Value]) -> Result<u32> {
        ensure!(args.len() <= 64, "Squirrel argument count");
        let args = args.iter().map(crate::Argument::Data).collect::<Vec<_>>();
        self.fork_bound(text, &args)
    }
    pub fn fork_bound(&mut self, text: &str, args: &[crate::Argument<'_>]) -> Result<u32> {
        ensure!(args.len() <= 64, "Squirrel argument count");
        self.prepared(crate::Callable::Source(text), 0, |raw| {
            push_args(raw, args)?;
            // SAFETY: prepared owns closure, receiver and all declared arguments.
            let id = unsafe { csq_fork(raw, args.len() as i32) };
            if id < 0 {
                bail!(
                    "{}",
                    unsafe { CStr::from_ptr(csq_error(raw)) }.to_string_lossy()
                )
            }
            Ok(id as u32)
        })
    }
    /// Advance to suspension (true) or completion (false). Terminal and
    /// failed children release their arena reference before returning.
    pub fn step(&mut self, id: u32, wake: &Value, budget: u64) -> Result<(bool, Value)> {
        let raw = self.raw.as_ptr();
        let slot = i32::try_from(id)?;
        // SAFETY: the exclusive owner restores the stack on every result.
        let top = unsafe { csq_top(raw) };
        let result = (|| -> Result<_> {
            push(raw, wake, 0)?;
            let status = unsafe { csq_step(raw, slot, budget) };
            self.check(status)?;
            Ok((status == 1, read(raw, -1, 0, &mut 0)?))
        })();
        let restore = unsafe { csq_restore(raw, top) };
        if !matches!(&result, Ok((true, _))) || restore < 0 {
            self.cancel(id)?;
        }
        self.check(restore)?;
        result
    }
    pub fn cancel(&mut self, id: u32) -> Result<()> {
        // SAFETY: csq_end validates the slot and releases it at most once.
        self.check(unsafe { csq_end(self.raw.as_ptr(), id.try_into()?) })
    }
    pub fn eval(&mut self, text: &str, budget: u64) -> Result<()> {
        Self::validate_source(text)?;
        self.check(unsafe { csq_eval(self.raw.as_ptr(), text.as_ptr().cast(), text.len(), budget) })
    }
    pub fn call(&mut self, name: &str, budget: u64) -> Result<()> {
        let name = CString::new(name)?;
        self.check(unsafe { csq_call(self.raw.as_ptr(), name.as_ptr(), -1, budget) })
    }
    pub fn callback(&mut self, reference: u32, budget: u64) -> Result<()> {
        ensure!(reference < 4096, "Squirrel closure reference");
        self.check(unsafe {
            csq_call(
                self.raw.as_ptr(),
                std::ptr::null(),
                reference as i32,
                budget,
            )
        })
    }
}
impl Drop for Interpreter {
    fn drop(&mut self) {
        unsafe { csq_free(self.raw.as_ptr()) };
        let _ = &self.context;
    }
}
extern "C" fn callback(context: *mut c_void, raw: *mut c_void, ticket: c_int) -> c_int {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
        let top = unsafe { csq_top(raw) };
        ensure!(top <= 64, "Squirrel host arity budget");
        let mut bytes = 0;
        let mut args = Vec::new();
        for index in 2..=top {
            args.push(read(raw, index, 0, &mut bytes)?);
        }
        let context = unsafe { &mut *context.cast::<ContextState>() };
        let value = (context.host)(ticket, args)?;
        push_argument(raw, &value, 0)
    }));
    match result {
        Ok(Ok(())) => 1,
        other => {
            let message = match other {
                Ok(Err(e)) => format!("{e:#}"),
                _ => "Squirrel host callback panicked".into(),
            };
            let message = message.replace('\0', " ");
            if let Ok(c) = CString::new(message) {
                unsafe { csq_fail(raw, c.as_ptr()) };
            }
            -1
        }
    }
}
fn read(raw: *mut c_void, index: i32, depth: u32, bytes: &mut usize) -> Result<Value> {
    ensure!(
        depth < 16 && *bytes < 1024 * 1024,
        "Squirrel host value budget"
    );
    *bytes += 8;
    // All indices refer to the active callback stack. Values are copied before
    // returning to the VM; no guest pointer escapes this module.
    unsafe {
        Ok(match csq_kind(raw, index) {
            0 => Value::Null,
            1 => Value::Bool(csq_bool(raw, index) != 0),
            2 => json!(csq_integer(raw, index)),
            3 => json!(csq_number(raw, index)),
            4 => {
                let mut n = 0;
                let ptr = csq_string(raw, index, &mut n);
                ensure!(
                    !ptr.is_null() && n <= 256 * 1024 && *bytes + n <= 1024 * 1024,
                    "Squirrel string budget"
                );
                *bytes += n;
                Value::String(
                    std::str::from_utf8(std::slice::from_raw_parts(ptr.cast(), n))?.into(),
                )
            }
            5 | 6 => {
                let array = csq_kind(raw, index) == 6;
                let absolute = if index < 0 {
                    csq_top(raw) + index + 1
                } else {
                    index
                };
                ensure!(
                    csq_push(raw, 0, 0., std::ptr::null(), 0) >= 0,
                    "Squirrel iteration allocation"
                );
                let mut out = serde_json::Map::new();
                let mut list = Vec::new();
                let mut count = 0;
                loop {
                    let result = csq_next(raw, absolute);
                    ensure!(result >= 0, "Squirrel table iteration");
                    if result == 0 {
                        break;
                    }
                    count += 1;
                    ensure!(count <= 4096, "Squirrel host table budget");
                    let key = read(raw, -2, depth + 1, bytes)?;
                    let value = read(raw, -1, depth + 1, bytes)?;
                    csq_pop(raw, 2);
                    if array {
                        list.push(value);
                    } else {
                        out.insert(
                            key.as_str()
                                .context("Squirrel host table key must be a string")?
                                .into(),
                            value,
                        );
                    }
                }
                csq_pop(raw, 1);
                if array {
                    Value::Array(list)
                } else {
                    Value::Object(out)
                }
            }
            7 => {
                let reference = csq_ref(raw, index);
                ensure!(reference >= 0, "Squirrel callback reference budget");
                json!({"$function":reference})
            }
            kind => bail!("Squirrel value kind {kind} cannot cross host boundary"),
        })
    }
}
fn push(raw: *mut c_void, value: &Value, depth: u32) -> Result<()> {
    ensure!(depth < 16, "Squirrel host return nesting");
    if let Value::Number(n) = value {
        if let Some(n) = n.as_i64() {
            ensure!(
                unsafe { csq_push_integer(raw, n) } >= 0,
                "Squirrel integer return allocation"
            );
            return Ok(());
        }
    }
    let (kind, n, text) = match value {
        Value::Null => (0, 0., ""),
        Value::Bool(v) => (1, f64::from(*v), ""),
        Value::Number(v) => (3, v.as_f64().context("Squirrel number")?, ""),
        Value::String(v) => (4, 0., v.as_str()),
        Value::Object(_) => (5, 0., ""),
        Value::Array(_) => (6, 0., ""),
    };
    ensure!(text.len() <= 256 * 1024, "Squirrel return string budget");
    ensure!(
        unsafe { csq_push(raw, kind, n, text.as_ptr().cast(), text.len()) } >= 0,
        "Squirrel return allocation"
    );
    match value {
        Value::Object(map) => {
            ensure!(map.len() <= 4096, "Squirrel return table budget");
            for (key, value) in map {
                push(raw, &Value::String(key.clone()), depth + 1)?;
                push(raw, value, depth + 1)?;
                ensure!(unsafe { csq_slot(raw, 0) } >= 0, "Squirrel return slot");
            }
        }
        Value::Array(list) => {
            ensure!(list.len() <= 4096, "Squirrel return array budget");
            for value in list {
                push(raw, value, depth + 1)?;
                ensure!(unsafe { csq_slot(raw, 1) } >= 0, "Squirrel return item");
            }
        }
        _ => {}
    }
    Ok(())
}

fn push_args(raw: *mut c_void, args: &[crate::Argument<'_>]) -> Result<()> {
    for a in args {
        push_argument(raw, a, 0)?;
    }
    Ok(())
}
fn push_argument(raw: *mut c_void, a: &crate::Argument<'_>, depth: u32) -> Result<()> {
    use crate::Argument::*;
    ensure!(depth < 16, "Squirrel argument nesting");
    match a {
        Class { .. } | Instance { .. } | Receiver(_) => {
            anyhow::bail!("host objects are available only in the Rust interpreter")
        }
        Data(v) => push(raw, v, depth)?,
        Owned(v) => push(raw, v, depth)?,
        List(items) => {
            ensure!(items.len() <= 4096, "Squirrel argument array budget");
            push(raw, &Value::Array(Vec::new()), depth)?;
            for item in items {
                push_argument(raw, item, depth + 1)?;
                ensure!(unsafe { csq_slot(raw, 1) } >= 0, "Squirrel argument item");
            }
        }
        Table(items) => {
            ensure!(items.len() <= 4096, "Squirrel argument table budget");
            push(raw, &Value::Object(Default::default()), depth)?;
            for (k, item) in items {
                push(raw, &Value::String(k.clone()), depth + 1)?;
                push_argument(raw, item, depth + 1)?;
                ensure!(unsafe { csq_slot(raw, 0) } >= 0, "Squirrel argument slot");
            }
        }
        Host(id) | Closure(id) => {
            let host = matches!(a, Host(_)) as c_int;
            ensure!(
                unsafe { csq_binding(raw, host, (*id).try_into()?) } >= 0,
                "invalid Squirrel binding"
            );
        }
    }
    Ok(())
}
