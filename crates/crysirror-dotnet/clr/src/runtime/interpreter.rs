use super::*;
use crate::heap::NativeScalar;
pub(crate) mod managed_size;
pub(crate) mod fast;
use std::sync::atomic::{fence, Ordering};
#[derive(Debug)]
pub(super) enum Step {
    Continue,
    Return(Option<Value>),
    Leave(usize),
    EndFinally,
    EndFilter(bool),
    Invoke {
        target: CallTarget,
        optional_types: Box<[TypeHandle]>,
        args: Vec<Value>,
        continuation: CallContinuation,
    },
}

fn pointer_local(body: &MethodBody, index: usize) -> bool {
    let Some(mut ty) = body.locals.get(index) else { return false };
    while let TypeSig::Pinned(inner) | TypeSig::Modified { ty: inner, .. } = ty {
        ty = inner;
    }
    matches!(ty, TypeSig::Ptr(_))
}

/// Decode instruction boundaries before execution, including branch operands.
/// A decoded instruction may still be unsupported; execution reports it explicitly.
pub(super) fn validate_code(body: &MethodBody) -> Result<HashSet<usize>> {
    scan_code(body, |_, _, _| {})
}

pub(super) fn scan_code(body: &MethodBody, mut emit: impl FnMut(usize, u16, &[u8])) -> Result<HashSet<usize>> {
    let code = &body.code;
    let mut pc = 0usize;
    let mut starts = HashSet::default();
    let mut targets = Vec::new();
    while pc < code.len() {
        let start = pc;
        starts.insert(pc);
        let first = code[pc];
        pc += 1;
        let op = if first == 0xfe {
            let b = *code
                .get(pc)
                .ok_or_else(|| invalid("truncated extended opcode"))?;
            pc += 1;
            0xfe00 | u16::from(b)
        } else {
            u16::from(first)
        };
        let len = match op {
            0x0e..=0x13 | 0x1f | 0xfe12 => 1,
            0xfe09..=0xfe0e => 2,
            0x20
            | 0x22
            | 0x27..=0x29
            | 0x6f..=0x75
            | 0x79
            | 0x7b..=0x81
            | 0x8c
            | 0x8d
            | 0x8f
            | 0xa3..=0xa5
            | 0xc2
            | 0xc6
            | 0xd0
            | 0xfe06
            | 0xfe07
            | 0xfe15
            | 0xfe16
            | 0xfe1c => 4,
            0x21 | 0x23 => 8,
            0x2b..=0x37 | 0xde => {
                let n = *code
                    .get(pc)
                    .ok_or_else(|| invalid("truncated short branch"))?
                    as i8;
                targets.push((pc as i64 + 1 + i64::from(n), start));
                1
            }
            0x38..=0x44 | 0xdd => {
                let bytes: [u8; 4] = code
                    .get(pc..pc + 4)
                    .ok_or_else(|| invalid("truncated branch"))?
                    .try_into()
                    .map_err(|_| invalid("branch"))?;
                targets.push((pc as i64 + 4 + i64::from(i32::from_le_bytes(bytes)), start));
                4
            }
            0x45 => {
                let n = u32::from_le_bytes(
                    code.get(pc..pc + 4)
                        .ok_or_else(|| invalid("truncated switch"))?
                        .try_into()
                        .map_err(|_| invalid("switch"))?,
                ) as usize;
                let len = n
                    .checked_mul(4)
                    .and_then(|n| n.checked_add(4))
                    .ok_or_else(|| invalid("switch overflow"))?;
                let end = pc
                    .checked_add(len)
                    .ok_or_else(|| invalid("switch overflow"))?;
                let data = code
                    .get(pc + 4..end)
                    .ok_or_else(|| invalid("truncated switch table"))?;
                for b in data.chunks_exact(4) {
                    targets.push((
                        end as i64
                            + i64::from(i32::from_le_bytes(
                                b.try_into().map_err(|_| invalid("switch"))?,
                            )),
                        start,
                    ));
                }
                len
            }
            0x00..=0x0d
            | 0x14..=0x1e
            | 0x25
            | 0x26
            | 0x2a
            | 0x46..=0x6e
            | 0x76
            | 0x7a
            | 0x82..=0x8b
            | 0x8e
            | 0x90..=0xa2
            | 0xb3..=0xba
            | 0xc3
            | 0xd1..=0xdc
            | 0xdf
            | 0xe0
            | 0xfe00..=0xfe05
            | 0xfe0f
            | 0xfe11
            | 0xfe13
            | 0xfe14
            | 0xfe17
            | 0xfe18
            | 0xfe1a
            | 0xfe1d
            | 0xfe1e => 0,
            _ => {
                return Err(invalid(format!(
                    "unknown opcode {op:04x} at IL_{start:04x}"
                )))
            }
        };
        pc = pc
            .checked_add(len)
            .filter(|x| *x <= code.len())
            .ok_or_else(|| invalid("truncated instruction operand"))?;
        emit(start, op, &code[pc - len..pc]);
    }
    for (target, from) in targets {
        if target < 0 || !starts.contains(&(target as usize)) {
            return Err(invalid(format!(
                "branch at IL_{from:04x} targets a non-instruction boundary {target}"
            )));
        }
    }
    for eh in &body.exception_clauses {
        for (start, len) in [
            (eh.try_offset, eh.try_length),
            (eh.handler_offset, eh.handler_length),
        ] {
            let end = (start as usize)
                .checked_add(len as usize)
                .ok_or_else(|| invalid("EH range overflow"))?;
            if len == 0
                || !starts.contains(&(start as usize))
                || (end != code.len() && !starts.contains(&end))
            {
                return Err(invalid("EH range is not aligned to instructions"));
            }
        }
        if let ExceptionKind::Filter(f) = eh.kind {
            if !starts.contains(&(f as usize)) {
                return Err(invalid("filter is not aligned to instruction"));
            }
        }
    }
    Ok(starts)
}
impl Runtime {
    fn read<const N: usize>(&mut self, id: u64) -> Result<[u8; N]> {
        let f = self.frame_mut(id)?;
        let end =
            f.pc.checked_add(N)
                .ok_or_else(|| invalid("instruction pointer overflow"))?;
        let data = f
            .body
            .code
            .get(f.pc..end)
            .ok_or_else(|| invalid("instruction extends past method body"))?;
        let mut result = [0; N];
        result.copy_from_slice(data);
        f.pc = end;
        Ok(result)
    }
    fn u8(&mut self, id: u64) -> Result<u8> {
        Ok(self.read::<1>(id)?[0])
    }
    fn u16(&mut self, id: u64) -> Result<u16> {
        Ok(u16::from_le_bytes(self.read(id)?))
    }
    fn u32(&mut self, id: u64) -> Result<u32> {
        Ok(u32::from_le_bytes(self.read(id)?))
    }
    // Old mcs emits stloc T* straight from a pinned byte&. Roslyn emits
    // conv.u first. In either case ldobj/stobj must address the whole T
    // through the frame-owned pin, not the first byte of the fixed buffer.
    fn store_local(&mut self, id: u64, index: usize) -> Result<()> {
        let mut value = self.pop(id)?;
        if let Value::ByRef(address) = &value
            && pointer_local(&self.frame(id)?.body, index)
        {
            value = Value::NativeInt(self.byref_to_native(address)? as isize);
        }
        *self.frame_mut(id)?.locals.get_mut(index)
            .ok_or_else(|| invalid("invalid local store"))? = value;
        Ok(())
    }
    // A managed address can cross a void* parameter without conv.u. In
    // that case the operand of ldobj/stobj determines the access width,
    // including when the pointer starts at a field of a larger record.
    // Retain the enclosing allocation and its bounds in the byte view.
    fn object_address(&mut self, address: ManagedByRef, ty: &TypeHandle) -> Result<ManagedByRef> {
        let source = self.address_element_type(&address)?;
        if source == *ty || !self.is_value_type(ty)? || !self.is_value_type(&source)? {
            return Ok(address);
        }
        self.address_view(address, &source, ty, 0, false)
    }

    fn pop(&mut self, id: u64) -> Result<Value> {
        self.frame_mut(id)?
            .stack
            .pop()
            .ok_or_else(|| invalid("evaluation stack underflow"))
    }
    fn push(&mut self, id: u64, v: Value) -> Result<()> {
        let f = self.frame_mut(id)?;
        if f.stack.len() >= usize::from(f.body.max_stack) {
            return Err(invalid("method exceeds declared maxstack"));
        }
        f.stack.push(v);
        Ok(())
    }
    fn jump(&mut self, id: u64, to: usize) -> Result<()> {
        let f = self.frame_mut(id)?;
        if !f.boundaries.contains(&to) {
            return Err(invalid("branch target is not an instruction"));
        }
        f.pc = to;
        Ok(())
    }
    fn branch_target(&self, id: u64, relative: i32) -> Result<usize> {
        let target = self.frame(id)?.pc as i64 + i64::from(relative);
        usize::try_from(target).map_err(|_| invalid("negative branch target"))
    }
    pub(crate) fn execute_frame(&mut self, root: u64) -> VmResult<Option<Value>> {
        loop {
            let id = self
                .frames
                .last()
                .ok_or_else(|| invalid("empty interpreter call stack"))?
                .id;
            let outcome: VmResult<()> = match self.next_step(id, Some(root)) {
                Ok(Step::Continue) => continue,
                Ok(Step::Return(value)) => {
                    let result = self.finish_frame(id, Ok(value));
                    if id == root {
                        return result;
                    }
                    let caller = self
                        .frames
                        .last()
                        .ok_or_else(|| invalid("missing managed caller"))?
                        .id;
                    self.complete_invocation(caller, result)
                }
                Ok(Step::Invoke {
                    target,
                    optional_types,
                    args,
                    continuation,
                }) => {
                    self.frame_mut(id)?.continuation = Some(continuation);
                    match self.begin_call_site(target, args, optional_types) {
                        Ok(ManagedStart::Frame(_)) => continue,
                        Ok(ManagedStart::Immediate(value)) => {
                            self.complete_invocation(id, Ok(value))
                        }
                        Err(error) => self.complete_invocation(id, Err(error)),
                    }
                }
                Ok(Step::Leave(to)) => match self.run_finalizers(id, Some(to), false) {
                    Ok(()) => self.jump(id, to).map_err(Trap::from),
                    Err(e) => Err(e),
                },
                Ok(Step::EndFinally) | Ok(Step::EndFilter(_)) => {
                    Err(invalid("handler terminator outside handler execution").into())
                }
                Err(Trap::Error(Error::InvalidProgram(m))) if !m.contains("\n  at ") => {
                    Err(Trap::Error(Error::InvalidProgram(format!("{m}{}", self.frame_summary(12)))))
                }
                Err(Trap::Error(Error::MissingField(m))) if !m.contains("\n  at ") => {
                    Err(Trap::Error(Error::MissingField(format!("{m}{}", self.frame_summary(12)))))
                }
                Err(Trap::Error(Error::MissingMethod(m))) if !m.contains("\n  at ") => {
                    Err(Trap::Error(Error::MissingMethod(format!("{m}{}", self.frame_summary(12)))))
                }
                Err(Trap::Error(Error::TypeLoad(m))) if !m.contains("\n  at ") => {
                    Err(Trap::Error(Error::TypeLoad(format!("{m}{}", self.frame_summary(12)))))
                }
                Err(Trap::Error(Error::Unsupported(m))) if !m.contains("\n  at ") => {
                    Err(Trap::Error(Error::Unsupported(format!("{m}{}", self.frame_summary(12)))))
                }
                Err(error) => Err(error),
            };
            if let Err(mut error) = outcome {
                // Handler search is two-pass, but unwinding managed frames is
                // iterative. A deep throw cannot recursively consume native stack.
                loop {
                    let id = self
                        .frames
                        .last()
                        .ok_or_else(|| invalid("empty unwind stack"))?
                        .id;
                    match self.handle_trap(id, error) {
                        Ok(_) => break,
                        Err(error_out) => {
                            let result = self.finish_frame(id, Err(error_out));
                            if id == root {
                                return result;
                            }
                            let caller = self
                                .frames
                                .last()
                                .ok_or_else(|| invalid("missing unwind caller"))?
                                .id;
                            match self.complete_invocation(caller, result) {
                                Ok(()) => break,
                                Err(next) => error = next,
                            }
                        }
                    }
                }
            }
        }
    }
    fn complete_invocation(&mut self, id: u64, outcome: VmResult<Option<Value>>) -> VmResult<()> {
        let continuation = self
            .frame_mut(id)?
            .continuation
            .take()
            .ok_or_else(|| invalid("missing call continuation"))?;
        self.apply_continuation(id, continuation, outcome)
    }
    /// First-pass handler/filter search spans all active frames. Finalizers run
    /// only after the search, preserving CLI Filter -> Finally -> Catch ordering.
    fn search_handler(&mut self, object: ObjectRef) -> VmResult<Option<(u64, usize)>> {
        let frames = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .map(|(depth, f)| {
                (
                    depth,
                    f.id,
                    f.last_pc,
                    f.method.clone(),
                    f.body.exception_clauses.clone(),
                )
            })
            .collect::<Vec<_>>();
        let boundary = self.filter_boundaries.last().copied().unwrap_or((0, 0));
        let scopes = self
            .interpreted_handlers
            .iter()
            .enumerate()
            .filter(|(index, scope)| *index >= boundary.1 && scope.active)
            .rev()
            .map(|(_, scope)| (scope.frame_depth, scope.id))
            .collect::<Vec<_>>();
        // A scope entered while N CIL frames are live lies immediately above
        // frame N - 1 and below any subsequently invoked CIL frame. Equal-depth
        // evaluator scopes retain their actual nesting order.
        let mut scope_at = 0;
        for (depth, id, pc, method, clauses) in frames {
            while scope_at < scopes.len() && scopes[scope_at].0 > depth {
                let (_, scope) = scopes[scope_at];
                scope_at += 1;
                if let Some(handler) = self.search_interpreted_handler(scope, object)? {
                    return Ok(Some((scope, handler)));
                }
            }
            if depth < boundary.0 {
                break;
            }
            let mut candidates = clauses
                .iter()
                .enumerate()
                .filter(|(_, c)| inside(pc, c.try_offset, c.try_length))
                .collect::<Vec<_>>();
            candidates.sort_by_key(|(_, c)| c.try_length);
            for (index, c) in candidates {
                match c.kind {
                    ExceptionKind::Catch(token) => {
                        let ty = self.resolve_type(
                            method.assembly,
                            token,
                            &method.type_args,
                            &method.method_args,
                        )?;
                        if self.assignable(&Value::Object(object), &ty)? {
                            return Ok(Some((id, index)));
                        }
                    }
                    ExceptionKind::Filter(offset) => {
                        if self.run_filter(id, offset as usize, object)? {
                            return Ok(Some((id, index)));
                        }
                    }
                    _ => {}
                }
            }
        }
        while scope_at < scopes.len() {
            let (_, scope) = scopes[scope_at];
            scope_at += 1;
            if let Some(handler) = self.search_interpreted_handler(scope, object)? {
                return Ok(Some((scope, handler)));
            }
        }
        Ok(None)
    }
    fn run_filter(&mut self, id: u64, start: usize, object: ObjectRef) -> VmResult<bool> {
        let saved = self.frame(id)?.clone();
        let saved_plan = self.pending_exception.take();
        let root = self.heap.root(object)?;
        let roots = self.transient_roots.len();
        self.transient_roots.extend(saved.stack.iter().cloned());
        self.transient_roots.extend(saved.exception.map(Value::Object));
        self.filter_boundaries
            .push((self.frames.len(), self.interpreted_handlers.len()));
        {
            let f = self.frame_mut(id)?;
            f.pc = start;
            f.stack = vec![Value::Object(object)];
            f.exception = Some(object);
            f.prefixes = Prefixes::default();
        }
        let result = loop {
            let step = match self.next_step(id, None) {
                Ok(Step::Invoke {
                    target,
                    optional_types,
                    args,
                    continuation,
                }) => self
                    .run_invocation(id, target, optional_types, args, continuation)
                    .map(|()| Step::Continue),
                other => other,
            };
            match step {
                Ok(Step::Continue) => {}
                Ok(Step::EndFilter(b)) => break Ok(b),
                Err(e) => {
                    let e = self.normalize_trap(e);
                    match e {
                        Trap::Exception(_) => break Ok(false),
                        other => break Err(other),
                    }
                }
                _ => break Err(invalid("invalid control flow in exception filter").into()),
            }
        };
        {
            let f = self.frame_mut(id)?;
            f.pc = saved.pc;
            f.last_pc = saved.last_pc;
            f.stack = saved.stack;
            f.exception = saved.exception;
            f.prefixes = saved.prefixes;
        }
        self.filter_boundaries.pop();
        self.pending_exception = saved_plan;
        self.transient_roots.truncate(roots);
        drop(root);
        result
    }
    /// Complete first-pass search before a Rust intrinsic runs managed cleanup.
    /// This preserves the CLI ordering Filter -> Finally even when the original
    /// exception is raised by a native library implementation rather than IL.
    pub(crate) fn prepare_unwind(&mut self, error: Trap) -> Trap {
        let error = self.normalize_trap(error);
        let Trap::Exception(object) = error else {
            return error;
        };
        if self
            .pending_exception
            .as_ref()
            .is_some_and(|p| p.object == object)
        {
            return Trap::Exception(object);
        }
        let result = (|| -> VmResult<()> {
            let root = self.heap.root(object)?;
            self.record_exception_trace(object, false)?;
            let target = self.search_handler(object)?;
            self.pending_exception = Some(ExceptionPlan { object, target });
            drop(root);
            Ok(())
        })();
        match result {
            Ok(()) => Trap::Exception(object),
            Err(error) => error,
        }
    }

    fn handle_trap(&mut self, id: u64, error: Trap) -> VmResult<bool> {
        let error = self.normalize_trap(error);
        let object = match error {
            Trap::Exception(o) => o,
            other => return Err(other),
        };
        self.record_exception_trace(object, false)?;
        if !self
            .pending_exception
            .as_ref()
            .is_some_and(|p| p.object == object)
        {
            let root = self.heap.root(object)?;
            let target = self.search_handler(object)?;
            self.pending_exception = Some(ExceptionPlan { object, target });
            drop(root);
        }
        let target = self.pending_exception.as_ref().and_then(|p| p.target);
        let destination = if let Some((frame, index)) = target {
            if frame == id {
                Some(self.frame(id)?.body.exception_clauses[index].handler_offset as usize)
            } else {
                None
            }
        } else {
            None
        };
        if let Err(new_error) = self.run_finalizers(id, destination, true) {
            return self.handle_trap(id, new_error);
        }
        if let Some(offset) = destination {
            let f = self.frame_mut(id)?;
            f.stack.clear();
            f.stack.push(Value::Object(object));
            f.exception = Some(object);
            f.pc = offset;
            f.prefixes = Prefixes::default();
            self.pending_exception = None;
            Ok(true)
        } else {
            Err(Trap::Exception(object))
        }
    }
    fn run_finalizers(&mut self, id: u64, to: Option<usize>, exceptional: bool) -> VmResult<()> {
        let f = self.frame(id)?;
        let from = f.last_pc;
        let mut clauses = f
            .body
            .exception_clauses
            .iter()
            .filter(|c| {
                matches!(c.kind, ExceptionKind::Finally)
                    || (exceptional && matches!(c.kind, ExceptionKind::Fault))
            })
            .filter(|c| {
                inside(from, c.try_offset, c.try_length)
                    && !to.is_some_and(|t| inside(t, c.try_offset, c.try_length))
            })
            .cloned()
            .collect::<Vec<_>>();
        clauses.sort_by_key(|c| c.try_length);
        for clause in clauses {
            self.run_finally(
                id,
                clause.handler_offset as usize,
                clause.handler_length as usize,
            )?;
        }
        Ok(())
    }
    fn run_finally(&mut self, id: u64, start: usize, len: usize) -> VmResult<()> {
        let saved = self.frame(id)?.clone();
        let original_plan = self.pending_exception.take();
        let original_root = original_plan
            .as_ref()
            .map(|p| self.heap.root(p.object))
            .transpose()?;
        let roots = self.transient_roots.len();
        self.transient_roots.extend(saved.stack.iter().cloned());
        self.transient_roots.extend(saved.exception.map(Value::Object));
        {
            let f = self.frame_mut(id)?;
            f.pc = start;
            f.stack.clear();
            f.prefixes = Prefixes::default();
        }
        let result = loop {
            let step = match self.next_step(id, None) {
                Ok(Step::Invoke {
                    target,
                    optional_types,
                    args,
                    continuation,
                }) => self
                    .run_invocation(id, target, optional_types, args, continuation)
                    .map(|()| Step::Continue),
                other => other,
            };
            let error = match step {
                Ok(Step::Continue) => continue,
                Ok(Step::EndFinally) => break Ok(()),
                Ok(Step::Leave(to)) => {
                    if to < start || to >= start + len {
                        break Err(invalid("leave exits a finally/fault handler").into());
                    }
                    match self.run_finalizers(id, Some(to), false) {
                        Ok(()) => {
                            self.jump(id, to)?;
                            continue;
                        }
                        Err(e) => e,
                    }
                }
                Err(e) => e,
                _ => break Err(invalid("invalid control flow in finally/fault").into()),
            };
            let error = self.normalize_trap(error);
            let object = match error {
                Trap::Exception(o) => o,
                other => break Err(other),
            };
            if !self
                .pending_exception
                .as_ref()
                .is_some_and(|p| p.object == object)
            {
                let root = self.heap.root(object)?;
                let target = self.search_handler(object)?;
                self.pending_exception = Some(ExceptionPlan { object, target });
                drop(root);
            }
            let local = self
                .pending_exception
                .as_ref()
                .and_then(|p| p.target)
                .is_some_and(|(frame, index)| {
                    frame == id
                        && self.frame(id).is_ok_and(|f| {
                            let offset = f.body.exception_clauses[index].handler_offset as usize;
                            offset >= start && offset < start + len
                        })
                });
            if !local {
                break Err(Trap::Exception(object));
            }
            if let Err(e) = self.handle_trap(id, Trap::Exception(object)) {
                break Err(e);
            }
        };
        {
            let f = self.frame_mut(id)?;
            f.pc = saved.pc;
            f.stack = saved.stack;
            f.prefixes = saved.prefixes;
            f.exception = saved.exception;
            if result.is_ok() {
                f.last_pc = saved.last_pc;
            }
        }
        if result.is_ok() {
            self.pending_exception = original_plan;
        }
        self.transient_roots.truncate(roots);
        drop(original_root);
        result
    }
    /// Invoke after the large instruction-decoding stack frame has returned.
    /// Managed-to-managed dispatch is kept separate from instruction execution.
    fn run_invocation(
        &mut self,
        id: u64,
        target: CallTarget,
        optional_types: Box<[TypeHandle]>,
        args: Vec<Value>,
        continuation: CallContinuation,
    ) -> VmResult<()> {
        let outcome = match self.begin_call_site(target, args, optional_types) {
            Ok(ManagedStart::Immediate(value)) => Ok(value),
            Ok(ManagedStart::Frame(child)) => self.execute_frame(child),
            Err(err) => Err(err),
        };
        self.apply_continuation(id, continuation, outcome)
    }
    fn apply_continuation(
        &mut self,
        id: u64,
        continuation: CallContinuation,
        outcome: VmResult<Option<Value>>,
    ) -> VmResult<()> {
        match continuation {
            CallContinuation::ReturnValue(wanted) => {
                let value = outcome?;
                if wanted {
                    self.push(
                        id,
                        value.ok_or_else(|| invalid("nonvoid method returned no value"))?,
                    )?;
                }
            }
            CallContinuation::ConstructReference(object) => {
                outcome?;
                self.push(id, Value::Object(object))?;
            }
            CallContinuation::ConstructValue(index) => {
                let frame = self.frame_mut(id)?;
                if frame.locals.len() != index + 1 {
                    return Err(invalid("lost value constructor temporary").into());
                }
                let value = frame
                    .locals
                    .pop()
                    .ok_or_else(|| invalid("lost value constructor temporary"))?;
                outcome?;
                self.push(id, value)?;
            }
        }
        Ok(())
    }
    /// `root` permits fast execution, which may enter and leave managed
    /// frames above it.
    fn next_step(&mut self, id: u64, root: Option<u64>) -> VmResult<Step> {
        #[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "android")))]
        if let Some(entry) = self.baseline_entry(id)? {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if root.is_some() && self.frame(id)?.pc == 0 && self.frame(id)?.leaf.is_some() {
                self.try_leaf_jit(id)?;
            }
            return entry.run(self, id);
        } else {
            self.note_interpreter_entry();
        }
        if let Some(root) = root {
            self.run_fast(root)?;
            if self.frames.last().is_none_or(|f| f.id != id) {
                return Ok(Step::Continue);
            }
        }
        self.instruction::<0xffff>(id, 0, 0, 0, &[])
    }

    // A direct MethodDef call to an already-linked auto-property has the
    // same stack effect as ldfld/stfld. Keep the receiver on the evaluation
    // stack instead of returning through the call scheduler with an argument
    // vector. Never speculate on virtual targets, a pending type initializer,
    // a value-type receiver or a user-provided method binding.
    fn try_direct_accessor(&mut self, id: u64, serial: u64, token: u32) -> VmResult<bool> {
        let Some(SiteEntry::Method(CallTarget::Managed(handle))) =
            self.site_cache.get(&(serial, token)) else { return Ok(false) };
        let Some(p) = self.prepared.get(handle) else { return Ok(false) };
        let (field_token, argc, cost) = match p.trivial {
            Some(Trivial::Get(t)) => (t, 1, 3),
            Some(Trivial::Set(t)) => (t, 2, 4),
            _ => return Ok(false),
        };
        if self.frames.len() >= self.config.max_frames || !self.method_init_satisfied(&p.owner)
            || self.config.max_steps.is_some_and(|limit| limit.saturating_sub(self.steps) < cost)
        {
            return Ok(false);
        }
        let Some(SiteEntry::Field(field)) = self.site_cache.get(&(p.serial, field_token))
            else { return Ok(false) };
        if field.owner.is_builtin() || field.owner != p.owner { return Ok(false); }
        let stack = &self.frame(id)?.stack;
        let Some(at) = stack.len().checked_sub(argc) else { return Ok(false) };
        let Value::Object(object) = stack[at] else { return Ok(false) };
        let ObjectData::Instance { ty, fields } = self.heap.get(object)? else { return Ok(false) };
        if ty != &p.owner { return Ok(false); }
        let Some(value) = fields.get(field) else { return Ok(false) };
        if argc == 1 {
            let result = value.clone();
            self.frame_mut(id)?.stack[at] = result;
        } else {
            let addr = ManagedByRef::Field { object, field: field.clone() };
            let arg = self.pop(id)?;
            self.pop(id)?;
            self.steps = self.steps.saturating_add(cost);
            self.write_byref(&addr, arg)?;
            return Ok(true);
        }
        self.steps = self.steps.saturating_add(cost);
        Ok(true)
    }

    // The interpreter decodes a dynamic opcode. Each native helper is specialized
    // to ONE operation family and takes predecoded operands, including switches.
    #[inline(never)]
    pub(super) fn instruction<const FAMILY: u16>(
        &mut self, id: u64, actual: u16, next: usize, bits: u64, cases: &[i32],
    ) -> VmResult<Step> {
        // Only hand off before decoding/popping an instruction's operands.
        // This also covers reentrant filter/finally execution through step().
        self.thread_safepoint()?;
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("instruction counter overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("instruction budget exhausted".into()).into());
        }
        self.gc_safepoint()?;
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if leaf_jit::baseline::scalar_start(FAMILY)
            && self.frame(id)?.regions.is_some()
        {
            let remaining = self.config.max_steps.unwrap_or(u64::MAX)
                .saturating_sub(self.steps).min(127u64.saturating_sub(u64::from(self.thread_quantum)));
            let f = self.frame_mut(id)?;
            let p = &f.prefixes;
            if p.constrained.is_none() && !p.volatile && !p.readonly && !p.tail
                && let Some(count) = leaf_jit::Regions::execute(f, remaining + 1)
            {
                self.steps += count - 1;
                self.thread_quantum += (count - 1) as u16;
                return Ok(Step::Continue);
            }
        }
        let pc = self.frame(id)?.pc;
        self.frame_mut(id)?.last_pc = pc;
        let op = if FAMILY == 0xffff {
            let first = self.u8(id)?;
            if first == 0xfe { 0xfe00 | u16::from(self.u8(id)?) } else { u16::from(first) }
        } else {
            self.frame_mut(id)?.pc = next;
            actual
        };
        macro_rules! operand {
            ($reader:ident, $ty:ty) => {
                if FAMILY == 0xffff { self.$reader(id)? } else { bits as $ty }
            };
        }
        let (method, serial) = {
            let f = self.frame(id)?;
            (f.method.clone(), f.serial)
        };
        let a = method.assembly;
        let prefix_op = matches!(op, 0xfe12..=0xfe16 | 0xfe1e);
        let prefix = if prefix_op {
            Prefixes::default()
        } else {
            std::mem::take(&mut self.frame_mut(id)?.prefixes)
        };
        if prefix.constrained.is_some() && !matches!(op, 0x28 | 0x6f | 0xfe06) {
            return Err(invalid("constrained prefix must precede call, callvirt or ldftn").into());
        }
        if prefix.volatile {
            fence(Ordering::SeqCst);
        }
        match if FAMILY == 0xffff { op } else { FAMILY } {
            0x00 | 0x01 => {}
            0x02..=0x05 => {
                let v = self
                    .frame(id)?
                    .args
                    .get((op - 2) as usize)
                    .cloned()
                    .ok_or_else(|| invalid("invalid argument index"))?;
                self.push(id, v)?;
            }
            0x06..=0x09 => {
                let v = self
                    .frame(id)?
                    .locals
                    .get((op - 6) as usize)
                    .cloned()
                    .ok_or_else(|| invalid("invalid local index"))?;
                self.push(id, v)?;
            }
            0x0a..=0x0d => self.store_local(id, (op - 0x0a) as usize)?,
            0x0e..=0x13 | 0xfe09..=0xfe0e => {
                let index = if op >= 0xfe00 {
                    usize::from(operand!(u16, u16))
                } else {
                    usize::from(operand!(u8, u8))
                };
                let mode = if op >= 0xfe00 { op - 0xfe09 } else { op - 0x0e };
                match mode {
                    0 => {
                        let v = self
                            .frame(id)?
                            .args
                            .get(index)
                            .cloned()
                            .ok_or_else(|| invalid("invalid argument"))?;
                        self.push(id, v)?;
                    }
                    1 => {
                        if index >= self.frame(id)?.args.len() {
                            return Err(invalid("invalid argument address").into());
                        }
                        self.push(
                            id,
                            Value::ByRef(ManagedByRef::Argument { frame: id, index }),
                        )?;
                    }
                    2 => {
                        let v = self.pop(id)?;
                        *self
                            .frame_mut(id)?
                            .args
                            .get_mut(index)
                            .ok_or_else(|| invalid("invalid argument store"))? = v;
                    }
                    3 => {
                        let v = self
                            .frame(id)?
                            .locals
                            .get(index)
                            .cloned()
                            .ok_or_else(|| invalid("invalid local"))?;
                        self.push(id, v)?;
                    }
                    4 => {
                        if index >= self.frame(id)?.locals.len() {
                            return Err(invalid("invalid local address").into());
                        }
                        self.push(id, Value::ByRef(ManagedByRef::Local { frame: id, index }))?;
                    }
                    5 => self.store_local(id, index)?,
                    _ => unreachable!(),
                }
            }
            0x14 => self.push(id, Value::Null)?,
            0x15..=0x1e => self.push(id, Value::I32(op as i32 - 0x16))?,
            0x1f => {
                let v = operand!(u8, u8) as i8;
                self.push(id, Value::I32(v as i32))?;
            }
            0x20 => {
                let v = operand!(u32, u32) as i32;
                self.push(id, Value::I32(v))?;
            }
            0x21 => {
                let v = if FAMILY == 0xffff { i64::from_le_bytes(self.read(id)?) } else { bits as i64 };
                self.push(id, Value::I64(v))?;
            }
            0x22 => {
                let v = if FAMILY == 0xffff { f32::from_le_bytes(self.read(id)?) } else { f32::from_bits(bits as u32) };
                self.push(id, Value::F32(v))?;
            }
            0x23 => {
                let v = if FAMILY == 0xffff { f64::from_le_bytes(self.read(id)?) } else { f64::from_bits(bits) };
                self.push(id, Value::F64(v))?;
            }
            0x25 => {
                let v = self
                    .frame(id)?
                    .stack
                    .last()
                    .cloned()
                    .ok_or_else(|| invalid("dup on empty stack"))?;
                self.push(id, v)?;
            }
            0x26 => {
                self.pop(id)?;
            }
            0x28 | 0x6f => {
                let token = operand!(u32, u32);
                if op == 0x28 && prefix.constrained.is_none() && !prefix.tail
                    && !prefix.volatile && !prefix.readonly && token >> 24 == 6
                    && self.try_direct_accessor(id, serial, token)?
                {
                    return Ok(Step::Continue);
                }
                let mut target =
                    self.site_method(serial, &method, token)?;
                let (param_count, has_this, returns) = self.target_shape(&target)?;
                let optional_types = self.optional_argument_types(&method, token, &target)?;
                let n = param_count + usize::from(has_this) + optional_types.len();
                let mut args = if n == 0 {
                    Vec::new()
                } else {
                    let mut args = self.pooled_values();
                    let stack = &mut self.frame_mut(id)?.stack;
                    let first = stack.len().checked_sub(n)
                        .ok_or_else(|| invalid("evaluation stack underflow"))?;
                    args.extend(stack.drain(first..));
                    args
                };
                let constraint = prefix
                    .constrained
                    .map(|token| {
                        self.site_type(serial, &method, token)
                    })
                    .transpose()?;
                if op == 0x6f {
                    let receiver = args
                        .first()
                        .ok_or_else(|| invalid("callvirt missing receiver"))?;
                    // Primitive stack values share their evaluation-stack kind.
                    // The constrained type, not that reduced kind, owns its
                    // virtual scalar slot (for example Char versus Int32).
                    let scalar = if let Some(constraint) = &constraint {
                        self.scalar_virtual_target(&target, constraint)?
                    } else {
                        None
                    };
                    target = if let Some(scalar) = scalar {
                        scalar
                    } else if constraint.is_none() {
                        self.virtual_target_at(serial, token, target, receiver)?
                    } else {
                        self.virtual_target(target, receiver)?
                    };
                }
                if let Some(constraint) = constraint {
                    if op == 0x28 && !has_this {
                        target = self.constrained_static_target(target, &constraint)?;
                    } else if op != 0x6f || !has_this {
                        return Err(
                            invalid("constrained prefix requires an instance callvirt or static interface call").into()
                        );
                    } else if !matches!(args[0], Value::ByRef(_)) {
                        return Err(invalid("constrained receiver must be a managed byref").into());
                    } else if self.is_value_type(&constraint)? {
                        // A value-type implementation receives the original interior
                        // reference. An inherited Object/ValueType method receives a box.
                        if self.target_owner(&target)? != constraint {
                            let value = self.deref(&args[0])?;
                            args[0] = self.box_for_type(value, &constraint)?;
                        }
                    } else {
                        args[0] = self.deref(&args[0])?;
                    }
                }
                if has_this {
                    let owner = self.target_owner(&target)?;
                    if self.is_value_type(&owner)? {
                        if let Value::NativeInt(pointer) = args[0] {
                            // A value-type instance call may consume an
                            // unmanaged pointer to its receiver (for example
                            // p[0].ToString()). It is not the receiver value.
                            self.memory_view_layout(&owner)?;
                            args[0] = Value::ByRef(ManagedByRef::Native {
                                address:pointer as usize,element:owner.clone().into(),read_only:false,
                            });
                        }
                        if let Value::Object(o) = args[0] {
                            if matches!(self.heap.get(o)?,ObjectData::Boxed{ty,..}if ty==&owner) {
                                args[0] = Value::ByRef(ManagedByRef::Boxed(o));
                            }
                        }
                    }
                }
                return Ok(Step::Invoke {
                    optional_types,
                    target,
                    args,
                    continuation: CallContinuation::ReturnValue(returns),
                });
            }
            0x29 => {
                let token = operand!(u32, u32);
                let sig = match self
                    .assembly(a)?
                    .standalone_signatures
                    .get((token & 0xffffff).wrapping_sub(1) as usize)
                {
                    Some(StandaloneSig::Method(s)) => s.clone(),
                    _ => return Err(invalid("invalid calli signature").into()),
                };
                let ptr = self.pop(id)?;
                let mut args = Vec::new();
                for _ in 0..sig.params.len() + usize::from(sig.has_this) {
                    args.push(self.pop(id)?);
                }
                args.reverse();
                let target = match ptr {
                    Value::MethodPtr(m) => {
                        self.resolve_method(m.assembly, m.token, &m.type_args, &m.method_args)?
                    }
                    _ => {
                        return Err(Error::Unsupported(
                            "native calli requires a registered native bridge".into(),
                        )
                        .into())
                    }
                };
                return Ok(Step::Invoke {
                    optional_types: Box::default(),
                    target,
                    args,
                    continuation: CallContinuation::ReturnValue(!sig.return_type.is_void()),
                });
            }
            0x2a => {
                let void = self.assembly(a)?.method(method.token)?.signature.return_type.is_void();
                let v = if void {
                    None
                } else {
                    Some(self.pop(id)?)
                };
                if !self.frame(id)?.stack.is_empty() {
                    return Err(invalid("nonempty evaluation stack at ret").into());
                }
                return Ok(Step::Return(v));
            }
            0x2b..=0x44 => {
                let short = op <= 0x37;
                let relative = if short {
                    operand!(u8, u8) as i8 as i32
                } else {
                    operand!(u32, u32) as i32
                };
                let kind = if short { op - 0x2b } else { op - 0x38 };
                let take = match kind {
                    0 => true,
                    1 => !truthy(&self.pop(id)?)?,
                    2 => truthy(&self.pop(id)?)?,
                    _ => {
                        let b = self.pop(id)?;
                        let x = self.pop(id)?;
                        let (x, b) = self.comparable(x, b, kind == 3 || kind == 8)?;
                        match kind {
                            3 => numeric::compare(0xfe01, &x, &b)?,
                            4 => {
                                numeric::compare(0xfe01, &x, &b)?
                                    || numeric::compare(0xfe02, &x, &b)?
                            }
                            5 => numeric::compare(0xfe02, &x, &b)?,
                            6 => {
                                numeric::compare(0xfe01, &x, &b)?
                                    || numeric::compare(0xfe04, &x, &b)?
                            }
                            7 => numeric::compare(0xfe04, &x, &b)?,
                            8 => !numeric::compare(0xfe01, &x, &b)?,
                            9 => {
                                numeric::compare(0xfe01, &x, &b)?
                                    || numeric::compare(0xfe03, &x, &b)?
                            }
                            10 => numeric::compare(0xfe03, &x, &b)?,
                            11 => {
                                numeric::compare(0xfe01, &x, &b)?
                                    || numeric::compare(0xfe05, &x, &b)?
                            }
                            12 => numeric::compare(0xfe05, &x, &b)?,
                            _ => unreachable!(),
                        }
                    }
                };
                if take {
                    let target = self.branch_target(id, relative)?;
                    self.jump(id, target)?;
                }
            }
            0x45 => {
                let selected = if FAMILY == 0xffff {
                    let count = operand!(u32, u32) as usize;
                    let index = self.pop(id)?.as_i32()? as u32 as usize;
                    let mut selected = None;
                    for i in 0..count {
                        let off = operand!(u32, u32) as i32;
                        if i == index { selected = Some(off); }
                    }
                    selected
                } else {
                    cases.get(self.pop(id)?.as_i32()? as u32 as usize).copied()
                };
                if let Some(off) = selected {
                    let to = self.branch_target(id, off)?;
                    self.jump(id, to)?;
                }
            }
            0x46..=0x50 => {
                let address = self.pop(id)?;
                let value = if let Value::NativeInt(address) = address {
                    let scalar = match op {
                        0x46 => NativeScalar::I8,
                        0x47 => NativeScalar::U8,
                        0x48 => NativeScalar::I16,
                        0x49 => NativeScalar::U16,
                        0x4a => NativeScalar::I32,
                        0x4b => NativeScalar::U32,
                        0x4c => NativeScalar::I64,
                        0x4d => NativeScalar::NativeInt,
                        0x4e => NativeScalar::F32,
                        0x4f => NativeScalar::F64,
                        _ => {
                            return Err(Error::Unsupported(
                                "native reference loads require a managed byref".into(),
                            )
                            .into())
                        }
                    };
                    self.native_scalar_read(address, scalar)?
                } else {
                    self.read_byref(&as_byref(address)?)?
                };
                let value = match op {
                    0x46 => narrow(value, 0x67)?,
                    0x47 => narrow(value, 0xd2)?,
                    0x48 => narrow(value, 0x68)?,
                    0x49 => narrow(value, 0xd1)?,
                    0x4a | 0x4b => narrow(value, 0x69)?,
                    0x4c => narrow(value, 0x6a)?,
                    0x4d => narrow(value, 0xd3)?,
                    0x4e => narrow(value, 0x6b)?,
                    0x4f => narrow(value, 0x6c)?,
                    _ => value,
                };
                self.push(id, value)?;
            }
            0x51..=0x57 | 0xdf => {
                let value = store_operand(op, self.pop(id)?)?;
                let address = self.pop(id)?;
                if let Value::NativeInt(address) = address {
                    let scalar = match op {
                        0x52 => NativeScalar::I8,
                        0x53 => NativeScalar::I16,
                        0x54 => NativeScalar::I32,
                        0x55 => NativeScalar::I64,
                        0x56 => NativeScalar::F32,
                        0x57 => NativeScalar::F64,
                        0xdf => NativeScalar::NativeInt,
                        _ => {
                            return Err(Error::Unsupported(
                                "native reference stores require a managed byref".into(),
                            )
                            .into())
                        }
                    };
                    self.native_scalar_write(address, scalar, &value)?;
                } else {
                    self.store_indirect(&as_byref(address)?, value)?;
                }
            }
            0x58..=0x64 | 0xd6..=0xdb => {
                let b = self.pop(id)?;
                let x = self.pop(id)?;
                let result = match (op, x, b) {
                    (0x58 | 0x59, Value::ByRef(address), Value::I32(n))
                    | (0x58, Value::I32(n), Value::ByRef(address)) => {
                        self.offset_managed_pointer(address, n as isize, op == 0x59)?
                    }
                    // The right operand is a pointer when it lies in (or just
                    // past) guest memory; offsets never reach that range.
                    (0x59, Value::ByRef(address), Value::NativeInt(n))
                        if self.native_memory_validate(n as usize, 1).is_ok()
                            || self.native_memory_validate((n as usize).wrapping_sub(1), 1).is_ok() =>
                    {
                        Value::NativeInt((self.byref_to_native(&address)? as isize).wrapping_sub(n))
                    }
                    (0x58 | 0x59, Value::ByRef(address), Value::NativeInt(n))
                    | (0x58, Value::NativeInt(n), Value::ByRef(address)) => {
                        self.offset_managed_pointer(address, n, op == 0x59)?
                    }
                    (0x59, Value::ByRef(a), Value::ByRef(b)) => {
                        let (a_base, a_offset) = self.address_identity(&a)?;
                        let (b_base, b_offset) = self.address_identity(&b)?;
                        if a_base != b_base { return Err(invalid("managed pointer subtraction across owners").into()); }
                        Value::NativeInt(a_offset.wrapping_sub(b_offset))
                    }
                    (0x59, Value::NativeInt(a), Value::ByRef(b)) => {
                        Value::NativeInt(a.wrapping_sub(self.byref_to_native(&b)? as isize))
                    }
                    (op, a, b) => numeric::binary(op, a, b)?,
                };
                self.push(id, result)?;
            }
            0x65 | 0x66 => {
                let v = self.pop(id)?;
                self.push(id, numeric::unary(op, v)?)?;
            }
            0x67..=0x6e | 0x76 | 0x82..=0x8b | 0xb3..=0xba | 0xd1..=0xd5 | 0xe0 => {
                let v = self.pop(id)?;
                let value = if matches!(op,0xd3|0xe0) {
                    match &v {
                        Value::ByRef(address) => Value::NativeInt(self.byref_to_native(address)? as isize),
                        // `fixed (char* p = s)`: a pinned string reference converts
                        // to the address OffsetToStringData bytes before its chars.
                        Value::Null => Value::NativeInt(0),
                        Value::Object(o) if matches!(self.heap.get(*o)?, ObjectData::String(_)) => {
                            let chars = self.byref_to_native(&ManagedByRef::StringElement { string: *o, index: 0 })?;
                            Value::NativeInt(chars.wrapping_sub(STRING_DATA_OFFSET as usize) as isize)
                        }
                        _ => numeric::convert(op,v)?,
                    }
                } else {numeric::convert(op,v)?};
                self.push(id,value)?;
            }
            0x70 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let src = self.pop(id)?;
                let dst = self.pop(id)?;
                let value = match src {
                    Value::NativeInt(address) => self.native_typed_read(address as usize, &ty)?,
                    _ => self.read_byref(&as_byref(src)?)?,
                };
                match dst {
                    Value::NativeInt(address) => self.native_typed_write(address as usize, &ty, &value)?,
                    _ => self.write_byref(&as_byref(dst)?, value)?,
                }
            }
            0x71 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let address = self.pop(id)?;
                let v = match address {
                    Value::NativeInt(address) => self.native_typed_read(address as usize, &ty)?,
                    _ => {
                        let address = self.object_address(as_byref(address)?, &ty)?;
                        self.read_byref(&address)?
                    }
                };
                self.push(id, v)?;
            }
            0x72 => {
                let token = operand!(u32, u32);
                let text = self.assembly(a)?.user_string(token)?;
                let object = if let Some(o) = self.interned.get(&text) {
                    *o
                } else {
                    let o = self.string_utf16(text.clone())?;
                    self.interned.insert(text, o);
                    o
                };
                self.push(id, Value::Object(object))?;
            }
            0x73 => {
                let token = operand!(u32, u32);
                let target =
                    self.site_method(serial, &method, token)?;
                let (param_count, _, _) = self.target_shape(&target)?;
                let owner = self.target_owner(&target)?;
                // Reserve this up front. The driver returns the argument
                // buffer to its bounded pool on both frame and immediate calls.
                let mut args = self.pooled_values();
                args.reserve(param_count + 1);
                args.push(Value::Null);
                if param_count != 0 {
                    let stack = &mut self.frame_mut(id)?.stack;
                    let first = stack.len().checked_sub(param_count)
                        .ok_or_else(|| invalid("evaluation stack underflow"))?;
                    args.extend(stack.drain(first..));
                }
                if let CallTarget::Managed(constructor) = &target
                    && !self.method_init_satisfied(&owner)
                {
                    let definition = self.assembly(constructor.assembly)?.method(constructor.token)?.clone();
                    let mark = self.transient_roots.len();
                    self.transient_roots.extend(args.iter().cloned());
                    self.transient_roots.push(Value::MethodPtr(constructor.clone().into()));
                    let initialized = self.ensure_method_initialized(&owner, &definition);
                    self.transient_roots.truncate(mark);
                    initialized?;
                }
                if self.is_value_type(&owner)? {
                    let value = self.default_value(&owner)?;
                    let index = self.frame(id)?.locals.len();
                    self.frame_mut(id)?.locals.push(value);
                    args[0] = Value::ByRef(ManagedByRef::Local { frame: id, index });
                    return Ok(Step::Invoke {
                        optional_types: Box::default(),
                        target,
                        args,
                        continuation: CallContinuation::ConstructValue(index),
                    });
                } else {
                    let object = self.new_object(&owner)?;
                    args[0] = Value::Object(object);
                    return Ok(Step::Invoke {
                        optional_types: Box::default(),
                        target,
                        args,
                        continuation: CallContinuation::ConstructReference(object),
                    });
                }
            }
            0x74 | 0x75 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let value = self.pop(id)?;
                if matches!(value, Value::Null) || self.assignable(&value, &ty)? {
                    self.push(id, value)?;
                } else if op == 0x75 {
                    self.push(id, Value::Null)?;
                } else {
                    return Err(managed(
                        "System.InvalidCastException",
                        &format!("cannot cast to {}", self.type_name(&ty)?),
                    )
                    .into());
                }
            }
            0x79 | 0xa5 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let v = self.pop(id)?;
                if self.nullable_inner(&ty)?.is_some() {
                    if op == 0x79 {
                        return Err(Error::Unsupported(
                            "unbox byref to Nullable<T>; unbox.any is supported".into(),
                        )
                        .into());
                    }
                    let value = self.unbox_for_type(v, &ty)?;
                    self.push(id, value)?;
                } else if op == 0xa5 && !self.is_value_type(&ty)? {
                    if self.assignable(&v, &ty)? {
                        self.push(id, v)?;
                    } else {
                        return Err(managed(
                            "System.InvalidCastException",
                            "unbox.any reference mismatch",
                        )
                        .into());
                    }
                } else {
                    let o = v.as_object()?;
                    let boxed = match self.heap.get(o)? {
                        ObjectData::Boxed { ty: actual, value } => {
                            Some((actual.clone(), value.clone()))
                        }
                        _ => None,
                    };
                    let value = match boxed {
                        Some((actual, value)) if self.boxed_types_compatible(&actual, &ty)? => {
                            value
                        }
                        _ => {
                            return Err(managed(
                                "System.InvalidCastException",
                                "boxed type mismatch",
                            )
                            .into())
                        }
                    };
                    self.push(
                        id,
                        if op == 0x79 {
                            Value::ByRef(ManagedByRef::Boxed(o))
                        } else {
                            value
                        },
                    )?;
                }
            }
            0x7a => {
                let value = self.pop(id)?;
                if matches!(value, Value::Null) {
                    return Err(managed("System.NullReferenceException", "throw null").into());
                }
                let object = value.as_object()?;
                self.record_exception_trace(object, true)?;
                return Err(Trap::Exception(object));
            }
            0x7b..=0x80 => {
                let token = operand!(u32, u32);
                let field = self.site_field(serial, &method, token)?;
                if field.owner.is_builtin() {
                    let is_static = self.statics.contains_key(&field);
                    if is_static != (op >= 0x7e) || is_static && op == 0x80 {
                        return Err(invalid(
                            "builtin field access kind mismatch or readonly static write",
                        )
                        .into());
                    }
                }
                if op >= 0x7e {
                    self.ensure_initialized(&field.owner)?;
                }
                match op {
                    0x7b => {
                        let receiver = self.pop(id)?;
                        let v = self.read_instance_field_value(&receiver, &field)?;
                        self.push(id, v)?;
                    }
                    0x7c => {
                        let receiver = self.pop(id)?;
                        let address = self.field_address_value(&receiver, field)?;
                        self.push(id, Value::ByRef(address))?;
                    }
                    0x7d => {
                        let value = self.pop(id)?;
                        let receiver = self.pop(id)?;
                        let address = self.field_address_value(&receiver, field)?;
                        self.write_byref(&address, value)?;
                    }
                    0x7e => {
                        let v = self.read_static_field(&field)?;
                        self.push(id, v)?;
                    }
                    0x7f => {
                        let address = self.static_field_address(&field)?;
                        self.push(id, Value::ByRef(address))?;
                    }
                    0x80 => {
                        let value = self.pop(id)?;
                        self.write_static_field(&field, value)?;
                    }
                    _ => unreachable!(),
                }
            }
            0x81 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let value = self.pop(id)?;
                let address = self.pop(id)?;
                match address {
                    Value::NativeInt(address) => self.native_typed_write(address as usize, &ty, &value)?,
                    _ => {
                        let address = self.object_address(as_byref(address)?, &ty)?;
                        self.write_byref(&address, value)?;
                    }
                }
            }
            0x8c => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let value = self.pop(id)?;
                let value = self.box_for_type(value, &ty)?;
                self.push(id, value)?;
            }
            0x8d => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let len = as_length(self.pop(id)?)?;
                self.note_array_elements(&ty)?;
                let value = self.default_value(&ty)?;
                self.heap
                    .check_array_allocation_for_type(&ty, len, 1, &value)?;
                let elements = match self.heap.packed_layout(&ty) {
                    Some(layout) => Elements::zeroed(layout, len).map_err(|_| {
                        managed("System.OutOfMemoryException", "array allocation failed")
                    })?,
                    None => {
                        let mut elements = Vec::new();
                        elements.try_reserve_exact(len).map_err(|_| {
                            managed("System.OutOfMemoryException", "array allocation failed")
                        })?;
                        elements.resize(len, value);
                        elements.into()
                    }
                };
                let object = self.heap.allocate(ObjectData::Array {

                    element_type: ty,
                    lengths: vec![len],
                    lower_bounds: vec![0],
                    elements: elements.into(),
                })?;
                self.push(id, Value::Object(object))?;
            }
            0x8e => {
                let object = self.pop(id)?.as_object()?;
                let n = match self.heap.get(object)? {
                    ObjectData::Array { elements, .. } => elements.len(),
                    _ => return Err(invalid("ldlen on non-array").into()),
                };
                self.push(id, Value::NativeInt(n as isize))?;
            }
            0x8f => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let index = as_index(self.pop(id)?)?;
                let array = self.pop(id)?.as_object()?;
                self.array_check(array, index)?;
                self.array_typed_element_check(array, &ty, true, prefix.readonly)?;
                self.push(
                    id,
                    Value::ByRef(ManagedByRef::ArrayElement { array, index }),
                )?;
            }
            0x90..=0x9a | 0xa3 => {
                let requested = if op == 0xa3 {
                    let token = operand!(u32, u32);
                    Some(self.site_type(serial, &method, token)?)
                } else {
                    None
                };
                let index = as_index(self.pop(id)?)?;
                let array = self.pop(id)?.as_object()?;
                self.array_check(array, index)?;
                if let Some(ty) = &requested {
                    self.array_typed_element_check(array, ty, false, false)?;
                }
                let v = self.read_byref(&ManagedByRef::ArrayElement { array, index })?;
                let v = if let Some(ty) = &requested {
                    self.array_reinterpret_value(v, ty)?
                } else {
                    v
                };
                let v = match op {
                    0x90 => narrow(v, 0x67)?,
                    0x91 => narrow(v, 0xd2)?,
                    0x92 => narrow(v, 0x68)?,
                    0x93 => narrow(v, 0xd1)?,
                    0x94 | 0x95 => narrow(v, 0x69)?,
                    0x96 => narrow(v, 0x6a)?,
                    0x97 => narrow(v, 0xd3)?,
                    0x98 => narrow(v, 0x6b)?,
                    0x99 => narrow(v, 0x6c)?,
                    _ => v,
                };
                self.push(id, v)?;
            }
            0x9b..=0xa2 | 0xa4 => {
                let requested = if op == 0xa4 {
                    let token = operand!(u32, u32);
                    Some(self.site_type(serial, &method, token)?)
                } else {
                    None
                };
                let v = self.pop(id)?;
                let index = as_index(self.pop(id)?)?;
                let array = self.pop(id)?.as_object()?;
                self.array_check(array, index)?;
                let v = if let Some(ty) = &requested {
                    self.array_typed_store_value(array, ty, v)?
                } else {
                    v
                };
                let v = match op {
                    0x9b => narrow(v, 0xd3)?,
                    0x9c => narrow(v, 0x67)?,
                    0x9d => narrow(v, 0x68)?,
                    0x9e => narrow(v, 0x69)?,
                    0x9f => narrow(v, 0x6a)?,
                    0xa0 => narrow(v, 0x6b)?,
                    0xa1 => narrow(v, 0x6c)?,
                    _ => v,
                };
                if op == 0xa2 {
                    let ty = match self.heap.get(array)? {
                        ObjectData::Array { element_type, .. } => element_type.clone(),
                        _ => unreachable!(),
                    };
                    if !self.assignable(&v, &ty)? {
                        return Err(managed(
                            "System.ArrayTypeMismatchException",
                            "incompatible array store",
                        )
                        .into());
                    }
                }
                self.write_byref(&ManagedByRef::ArrayElement { array, index }, v)?;
            }
            0xc2 => {
                let token=operand!(u32, u32);
                let expected=self.site_type(serial, &method, token)?;
                let value=self.pop(id)?;
                let (address,actual)=self.typed_reference_parts(&value)?;
                if actual!=expected {return Err(managed("System.InvalidCastException","typed reference target type mismatch").into());}
                self.push(id,Value::ByRef(address))?;
            }
            0xc6 => {
                let token=operand!(u32, u32);
                let element=self.site_type(serial, &method, token)?;
                let address=as_byref(self.pop(id)?)?;
                let value=self.make_typed_reference(address,element)?;
                self.push(id,value)?;
            }
            0xc3 => {
                let v = self.pop(id)?;
                if matches!(&v,Value::F32(n)if !n.is_finite())
                    || matches!(&v,Value::F64(n)if !n.is_finite())
                {
                    return Err(managed(
                        "System.ArithmeticException",
                        "non-finite floating point value",
                    )
                    .into());
                }
                self.push(id, v)?;
            }
            0xd0 => {
                let token = operand!(u32, u32);
                let value = match token >> 24 {
                    1 | 2 | 27 => RuntimeToken::Type(self.resolve_type(
                        a,
                        token,
                        &method.type_args,
                        &method.method_args,
                    )?.into()),
                    4 => RuntimeToken::Field(self.resolve_field(
                        a,
                        token,
                        &method.type_args,
                        &method.method_args,
                    )?.into()),
                    6 | 43 => match self.resolve_method(
                        a,
                        token,
                        &method.type_args,
                        &method.method_args,
                    )? {
                        CallTarget::Managed(m) => RuntimeToken::Method(m.into()),
                        _ => return Err(Error::Unsupported("external method token".into()).into()),
                    },
                    10 => match self.assembly(a)?.member_ref(token)?.signature {
                        MemberRefSig::Field(_) => RuntimeToken::Field(self.resolve_field(
                            a,
                            token,
                            &method.type_args,
                            &method.method_args,
                        )?.into()),
                        _ => match self.resolve_method(
                            a,
                            token,
                            &method.type_args,
                            &method.method_args,
                        )? {
                            CallTarget::Managed(m) => RuntimeToken::Method(m.into()),
                            _ => {
                                return Err(
                                    Error::Unsupported("external method handle".into()).into()
                                )
                            }
                        },
                    },
                    _ => return Err(invalid("invalid ldtoken operand").into()),
                };
                self.push(id, Value::Token(value))?;
            }
            0xdc => return Ok(Step::EndFinally),
            0xdd | 0xde => {
                let off = if op == 0xde {
                    operand!(u8, u8) as i8 as i32
                } else {
                    operand!(u32, u32) as i32
                };
                let to = self.branch_target(id, off)?;
                self.frame_mut(id)?.stack.clear();
                return Ok(Step::Leave(to));
            }
            0xfe00 => {
                let handle = self.argument_handle(id)?;
                self.push(id, handle)?;
            }
            0xfe01..=0xfe05 => {
                let b = self.pop(id)?;
                let x = self.pop(id)?;
                let (x, b) = self.comparable(x, b, op == 0xfe01)?;
                self.push(id, Value::I32(i32::from(numeric::compare(op, &x, &b)?)))?;
            }
            0xfe06 | 0xfe07 => {
                let token = operand!(u32, u32);
                let mut target =
                    self.site_method(serial, &method, token)?;
                if op == 0xfe07 {
                    let r = self.pop(id)?;
                    target = self.virtual_target(target, &r)?;
                }
                if let Some(constraint) = prefix.constrained {
                    let constraint =
                        self.site_type(serial, &method, constraint)?;
                    target = self.constrained_static_target(target, &constraint)?;
                }
                let m = match target {
                    CallTarget::Managed(m) => m,
                    CallTarget::External(_) => MethodHandle {
                        assembly: a,
                        token,
                        type_args: method.type_args.clone(),
                        method_args: method.method_args.clone(),
                    },
                };
                self.push(id, Value::MethodPtr(m.into()))?;
            }
            0xfe0f => {
                let length = match self.pop(id)? {
                    Value::NativeInt(value) => value as usize,
                    Value::I32(value) => value as u32 as usize,
                    _ => return Err(invalid("localloc requires native unsigned size").into()),
                };
                if !self.frame(id)?.stack.is_empty() {
                    return Err(invalid("localloc requires an otherwise empty evaluation stack").into());
                }
                let address = if length == 0 {0} else {
                    self.allocate_native_memory(length, std::mem::align_of::<u128>().max(std::mem::align_of::<usize>()), native_memory::AllocationKind::Stack(id))?
                };
                self.push(id, Value::NativeInt(address as isize))?;
            }
            0xfe11 => return Ok(Step::EndFilter(self.pop(id)?.as_i32()? != 0)),
            0xfe12 => {
                let n = operand!(u8, u8);
                if ![1, 2, 4].contains(&n) {
                    return Err(invalid("invalid unaligned prefix").into());
                }
            }
            0xfe13 => self.frame_mut(id)?.prefixes.volatile = true,
            0xfe14 => self.frame_mut(id)?.prefixes.tail = true,
            0xfe15 => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let address = self.pop(id)?;
                let v = self.default_value(&ty)?;
                match address {
                    Value::NativeInt(address) => self.native_typed_write(address as usize, &ty, &v)?,
                    _ => self.write_byref(&as_byref(address)?, v)?,
                }
            }
            0xfe16 => {
                let t = operand!(u32, u32);
                self.frame_mut(id)?.prefixes.constrained = Some(t);
            }
            0xfe17 | 0xfe18 => {
                let count = self.pop(id)?.as_i32()? as u32 as usize;
                let source = self.pop(id)?;
                let destination = self.pop(id)?;
                let destination = self.cil_byte_address(&destination)?;
                self.validate_address_bytes(&destination,count)?;
                if Self::address_is_readonly(&destination) {
                    return Err(invalid("block write uses readonly reference").into());
                }
                let data = if op == 0xfe17 {
                    let source = self.cil_byte_address(&source)?;
                    self.address_read_bytes(&source,count)?
                } else {
                    let mut bytes = native_memory::buffer(count)?;
                    bytes.fill(source.as_i32()? as u8);
                    bytes
                };
                self.address_write_bytes(&destination,&data)?;
            }
            0xfe1a => {
                let o = self
                    .frame(id)?
                    .exception
                    .ok_or_else(|| invalid("rethrow outside catch"))?;
                return Err(Trap::Exception(o));
            }
            0xfe1c => {
                let token = operand!(u32, u32);
                let ty = self.site_type(serial, &method, token)?;
                let size = managed_size::of(self, &ty)?;
                self.push(id, Value::I32(size))?;
            }
            0xfe1e => self.frame_mut(id)?.prefixes.readonly = true,
            0xfe1d => {
                let value=self.pop(id)?;
                let (_,ty)=self.typed_reference_parts(&value)?;
                self.push(id,Value::Token(RuntimeToken::Type(ty.into())))?;
            }
            _ => {
                return Err(Error::Unsupported(format!("IL opcode {op:04x} at IL_{pc:04x}")).into())
            }
        }
        if prefix.volatile {
            fence(Ordering::SeqCst);
        }
        Ok(Step::Continue)
    }
    fn array_check(&self, array: ObjectRef, index: usize) -> Result<()> {
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } if index < elements.len() => Ok(()),
            ObjectData::Array { .. } => Err(managed(
                "System.IndexOutOfRangeException",
                "array index outside bounds",
            )),
            _ => Err(invalid("array instruction on non-array")),
        }
    }
    /// Store an operand of `stind`. The instruction names only a width: a
    /// location declared `byte`, `char`, `ushort` or an enum over them holds
    /// the unsigned value of those bits.
    fn store_indirect(&mut self, address: &ManagedByRef, value: Value) -> Result<()> {
        let value = if matches!(value, Value::I32(i32::MIN..=-1))
            && !matches!(
                address,
                ManagedByRef::Native { .. } | ManagedByRef::MemoryView { .. } | ManagedByRef::Reinterpreted { .. }
            )
        {
            let declared = self.address_element_type(address)?;
            self.array_reinterpret_value(value, &declared)?
        } else {
            value
        };
        self.write_byref(address, value)
    }
    fn mono_string_field(&self, receiver: &Value, field: &FieldHandle) -> Result<Option<(ObjectRef, bool)>> {
        if field.owner != TypeHandle::builtin(14) || self.corlib_il != Some(field.assembly) {
            return Ok(None);
        }
        let def = self.assembly(field.assembly)?.field(field.token)?;
        let first = match (def.name.as_str(), &def.ty) {
            ("m_firstChar", TypeSig::Char) => true,
            ("m_stringLength", TypeSig::I4) => false,
            _ => return Ok(None),
        };
        let string = self.deref(receiver)?.as_object()?;
        self.text_units(string)?;
        Ok(Some((string, first)))
    }
    pub(crate) fn read_instance_field_value(&mut self, receiver: &Value, field: &FieldHandle) -> Result<Value> {
        if let Some((string, first)) = self.mono_string_field(receiver, field)? {
            let units = self.text_units(string)?;
            return Ok(Value::I32(if first {
                i32::from(units.first().copied().unwrap_or(0))
            } else {
                units.len() as i32
            }));
        }
        if let Value::ByRef(address) = receiver
            && let Some(Value::Struct(s)) = self.byref_slot(address)?
            && let Some(value) = s.fields.get(field)
        {
            return Ok(value.clone());
        }
        if let Value::NativeInt(address) = receiver {
            if *address == 0 {
                return Err(managed("System.NullReferenceException", "null native field receiver"));
            }
            if !self.is_value_type(&field.owner)? {
                return Err(invalid("native field receiver requires a reference-free value type"));
            }
            // Unmanaged value-type field loads use the same validated
            // VM-owned storage and reference-free layout as ldobj. Never
            // treat a guest integer as an unchecked host pointer.
            let value = self.native_typed_read(*address as usize, &field.owner)?;
            return self.read_instance_field(&value, field);
        }
        if let Some(slot) = self.overlaid_list_field(receiver, field)? {
            return self.read_instance_field(receiver, &slot);
        }
        if let Some(view) = self.retyped_receiver(receiver, field)? {
            return self.read_instance_field(&view, field);
        }
        self.read_instance_field(receiver, field)
    }
    /// A pointer cast to another reference-free struct type, seen when the
    /// accessed field does not belong to the struct stored at the address.
    /// `Command*` views of a record that starts with a `Command` are typical.
    fn retyped_receiver(&mut self, receiver: &Value, field: &FieldHandle) -> Result<Option<Value>> {
        let Value::ByRef(address) = receiver else { return Ok(None) };
        let differs = match address.view_element() {
            Some(element) => *element != field.owner,
            None => match self.byref_slot(address)? {
                Some(Value::Struct(s)) => !s.fields.contains_key(field),
                Some(Value::I32(_) | Value::I64(_) | Value::F32(_) | Value::F64(_) | Value::NativeInt(_)) => true,
                Some(_) => false,
                None => matches!(address, ManagedByRef::ArrayElement { .. } | ManagedByRef::StructField { .. }),
            },
        };
        if !differs || !self.is_value_type(&field.owner)? {
            return Ok(None);
        }
        let element = self.address_element_type(address)?;
        if element == field.owner {
            return Ok(None);
        }
        let view = self.address_view(address.clone(), &element, &field.owner, 0, false)?;
        Ok(Some(Value::ByRef(view)))
    }
    /// Byte offset, owner size and type of a field in native storage.
    fn native_field_slot(&mut self, field: &FieldHandle) -> Result<(usize, usize, TypeHandle)> {
        // The same validated CLI value layout governs native ldfld.
        // In particular, packed/explicit layouts may be unaligned, but
        // no reference field or unmanaged host address may escape here.
        let layout = self.reference_free_value_layout(&field.owner)?;
        let crate::heap::NativeValueKind::Fields(fields) = layout.kind else {
            return Err(invalid("native field receiver must have value-type fields"));
        };
        let (_, offset, shape) = fields.iter().find(|(candidate, ..)| candidate == field)
            .ok_or_else(|| invalid("field does not belong to the native value layout"))?;
        if offset.checked_add(shape.size).is_none_or(|end| end > layout.size) {
            return Err(invalid("native field outside owning value"));
        }
        let element = self.field_type(field)?;
        // An ldflda result may be read before any write prepares its
        // typed view, so cache the same validated layout at creation.
        if self.memory_view_size(&element)? != shape.size {
            return Err(invalid("native field type does not match its declared storage"));
        }
        Ok((*offset, layout.size, element))
    }
    pub(crate) fn field_address_value(&mut self, receiver: &Value, field: FieldHandle) -> Result<ManagedByRef> {
        if let Some((string, first)) = self.mono_string_field(receiver, &field)? {
            if !first {
                return Err(invalid("string length has no writable address"));
            }
            return Ok(ManagedByRef::StringElement { string, index: 0 });
        }
        if let Value::NativeInt(base) = *receiver {
            if base == 0 {
                return Err(managed("System.NullReferenceException", "null native field receiver"));
            }
            let (offset, size, element) = match self.native_fields.get(&field) {
                Some(found) => found.clone(),
                None => {
                    let found = self.native_field_slot(&field)?;
                    self.native_fields.insert(field, found.clone());
                    found
                }
            };
            let base = base as usize;
            self.validate_guest_field_range(base, size)?;
            let address = base.checked_add(offset)
                .ok_or_else(|| invalid("native field address overflow"))?;
            return Ok(ManagedByRef::Native { address, element: element.into(), read_only: false });
        }
        if let Some(slot) = self.overlaid_list_field(receiver, &field)? {
            return self.field_address(receiver, slot);
        }
        if let Value::ByRef(address) = receiver
            && matches!(self.byref_slot(address)?, Some(Value::Struct(s)) if s.fields.contains_key(&field))
        {
            return Ok(ManagedByRef::StructField { parent: Box::new(address.clone()), field: field.into() });
        }
        if let Some(view) = self.retyped_receiver(receiver, &field)? {
            return self.field_address(&view, field);
        }
        self.field_address(receiver, field)
    }
    fn read_instance_field(&self, receiver: &Value, field: &FieldHandle) -> Result<Value> {
        // A struct reached through plain storage is read in place.
        if let Value::ByRef(r) = receiver
            && let Some(Value::Struct(s)) = self.byref_slot(r)?
        {
            return s
                .fields
                .get(field)
                .cloned()
                .ok_or_else(|| Error::MissingField(format!("{:08x}", field.token)));
        }
        let receiver = self.deref(receiver)?;
        match receiver {
            Value::Object(o) => match self.heap.get(o)? {
                ObjectData::Instance { fields, .. } => fields
                    .get(field)
                    .cloned()
                    .ok_or_else(|| Error::MissingField(format!("{:08x}", field.token))),
                _ => Err(invalid("field load from non-instance")),
            },
            Value::Struct(s) => s
                .fields
                .get(field)
                .cloned()
                .ok_or_else(|| Error::MissingField(format!("{:08x}", field.token))),
            Value::Null => Err(managed(
                "System.NullReferenceException",
                "null field receiver",
            )),
            _ => Err(invalid("invalid field receiver")),
        }
    }
    fn field_address(&self, receiver: &Value, field: FieldHandle) -> Result<ManagedByRef> {
        match receiver {
            Value::Object(o) => {
                self.heap.get(*o)?;
                Ok(ManagedByRef::Field { object: *o, field: field.into() })
            }
            Value::ByRef(r) if matches!(self.byref_slot(r)?, Some(Value::Struct(_))) => {
                Ok(ManagedByRef::StructField { parent: Box::new(r.clone()), field: field.into() })
            }
            Value::ByRef(r) => match self.read_byref(r)? {
                Value::Object(o) => Ok(ManagedByRef::Field { object: o, field: field.into() }),
                Value::Struct(_) => Ok(ManagedByRef::StructField {
                    parent: Box::new(r.clone()),
                    field: field.into(),
                }),
                Value::Null => Err(managed(
                    "System.NullReferenceException",
                    "null field receiver",
                )),
                _ => Err(invalid("field address on invalid byref")),
            },
            Value::Null => Err(managed(
                "System.NullReferenceException",
                "null field receiver",
            )),
            _ => Err(invalid("field address needs object or struct byref")),
        }
    }
}
/// `RuntimeHelpers.OffsetToStringData`: Mono's 64-bit MonoString places the
/// characters after the object header (16 bytes) and the length (4 bytes).
pub(crate) const STRING_DATA_OFFSET: i32 = 20;
fn inside(pc: usize, start: u32, len: u32) -> bool {
    pc >= start as usize && (pc - start as usize) < len as usize
}
fn as_byref(v: Value) -> Result<ManagedByRef> {
    match v {
        Value::ByRef(r) => Ok(r),
        _ => Err(invalid("indirect access requires managed byref")),
    }
}
fn as_index(v: Value) -> Result<usize> {
    match v {
        Value::I32(n) => usize::try_from(n)
            .map_err(|_| managed("System.IndexOutOfRangeException", "negative array index")),
        Value::NativeInt(n) => usize::try_from(n)
            .map_err(|_| managed("System.IndexOutOfRangeException", "negative array index")),
        _ => Err(invalid("invalid array index type")),
    }
}
fn as_length(v: Value) -> Result<usize> {
    as_index(v).map_err(|e| match e {
        Error::Managed { .. } => managed("System.OverflowException", "negative array length"),
        other => other,
    })
}
fn truthy(v: &Value) -> Result<bool> {
    match v {
        Value::I32(v) => Ok(*v != 0),
        Value::I64(v) => Ok(*v != 0),
        Value::NativeInt(v) => Ok(*v != 0),
        Value::Null => Ok(false),
        Value::Object(_) | Value::ByRef(_) | Value::MethodPtr(_) => Ok(true),
        _ => Err(invalid("invalid branch condition type")),
    }
}
/// The operand of `stind` or `stind.ref`, converted to the stored width.
fn store_operand(op: u16, value: Value) -> Result<Value> {
    match op {
        0x52 => narrow(value, 0x67),
        0x53 => narrow(value, 0x68),
        0x54 => narrow(value, 0x69),
        0x55 => narrow(value, 0x6a),
        0x56 => narrow(value, 0x6b),
        0x57 => narrow(value, 0x6c),
        0xdf => narrow(value, 0xd3),
        _ => Ok(value),
    }
}
fn narrow(v: Value, op: u16) -> Result<Value> {
    numeric::convert(op, v)
}
