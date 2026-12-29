// SPDX-License-Identifier: MPL-2.0
//! Fold proven constant field initialization across already-linked calls.
//! Only the first, ordinary execution resolves metadata and initializes types.
//! No guest object, pointer, virtual target or mutable static enters a plan.
use super::*;
use crate::value::FieldMap;
use interpreter::fast::FastOp;

#[derive(Default)]
pub(super) struct Plan {
    stores: Vec<(FieldHandle, Value)>,
    template: Option<(FieldMap, FieldMap)>,
    steps: u64,
    quantum: u16,
    depth: usize,
    report: Option<(u32, std::sync::atomic::AtomicU64)>,
}

fn target<'a>(vm: &'a Runtime, method: &PreparedMethod, token: u32) -> Option<&'a PreparedMethod> {
    let SiteEntry::Method(CallTarget::Managed(h)) = vm.site_cache.get(&(method.serial, token))?
    else {
        return None;
    };
    let p = vm.prepared.get(h)?;
    (vm.method_init_satisfied(&p.owner)
        && p.body.exception_clauses.is_empty()
        && p.definition.impl_flags & 0x20 == 0
        && !p.definition.signature.explicit_this)
        .then_some(p)
}

fn field(vm: &Runtime, method: &PreparedMethod, token: u32) -> Option<FieldHandle> {
    let SiteEntry::Field(f) = vm.site_cache.get(&(method.serial, token))? else {
        return None;
    };
    let d = vm.assembly(f.assembly).ok()?.field(f.token).ok()?;
    (f.owner == method.owner && d.flags & 0x10 == 0).then(|| f.as_ref().clone())
}

// A value-type newobj may use a strictly verified scalar store sequence.
// Start with the exact closed CLR default, including fields not set by the
// constructor. No boxing, references or aliased locals can be retained.
fn construct(vm: &Runtime, ctor: &PreparedMethod, args: &[Value]) -> Option<(Value, u64)> {
    if ctor.definition.name != ".ctor"
        || !ctor.definition.signature.has_this
        || !ctor.definition.signature.return_type.is_void()
    {
        return None;
    }
    let Trivial::SetMany(stores, count) = ctor.trivial.as_ref()? else {
        return None;
    };
    let Value::Struct(default) = vm.default_values.get(&ctor.owner)? else {
        return None;
    };
    if default.fields.len() > 16
        || !default
            .fields
            .values()
            .all(|v| matches!(v, Value::I32(_) | Value::F32(_)))
    {
        return None;
    }
    let mut value = default.clone();
    for (src, tok) in stores {
        let f = field(vm, ctor, *tok)?;
        let v = match src {
            Source::Arg(n) => args.get(usize::from(*n).checked_sub(1)?)?,
            Source::Const(v) => v,
        };
        let slot = value.fields.get_mut(&f)?;
        if !matches!(
            (&*slot, v),
            (Value::I32(_), Value::I32(_)) | (Value::F32(_), Value::F32(_))
        ) {
            return None;
        }
        *slot = v.clone();
    }
    Some((Value::Struct(value), *count))
}

impl Plan {
    pub(super) fn compile(vm: &Runtime, p: &PreparedMethod) -> Option<Self> {
        let sig = &p.definition.signature;
        if !sig.has_this
            || sig.explicit_this
            || !sig.params.is_empty()
            || !sig.return_type.is_void()
            || !p.body.exception_clauses.is_empty()
            || p.definition.impl_flags & 0x20 != 0
            || !(8..=256).contains(&p.body.code.len())
        {
            return None;
        }
        let mut plan = Plan::default();
        // A parameterless class constructor may delegate all work to a
        // direct instance method. Both calls must already have run and
        // resolved normally. Binding changes invalidate prepared methods.
        if let [0x02, 0x28, a, b, c, d, 0x02, 0x28, e, f, g, h, 0x2a] = p.body.code[..]
            && p.definition.name == ".ctor"
        {
            let base = u32::from_le_bytes([a, b, c, d]);
            let SiteEntry::Method(CallTarget::External(object_ctor)) =
                vm.site_cache.get(&(p.serial, base))?
            else {
                return None;
            };
            if object_ctor.owner != TypeHandle::builtin(28)
                || object_ctor.name != ".ctor"
                || !object_ctor.signature.has_this
                || object_ctor.signature.explicit_this
                || !object_ctor.signature.params.is_empty()
                || !object_ctor.signature.return_type.is_void()
                || !object_ctor.method_args.is_empty()
                || object_ctor.method_token.is_some()
                || vm.has_any_binding("System.Object", ".ctor", 0, false)
            {
                return None;
            }
            let inner = target(vm, p, u32::from_le_bytes([e, f, g, h]))?;
            let inner_sig = &inner.definition.signature;
            if p.body.max_stack == 0
                || inner.owner != p.owner
                || !inner_sig.has_this
                || !inner_sig.params.is_empty()
                || !inner_sig.return_type.is_void()
                || inner.trivial.is_some()
            {
                return None;
            }
            plan.fold(vm, inner, 1)?;
            plan.depth += 1;
            plan.steps += 5;
            plan.quantum += 5;
        } else {
            plan.fold(vm, p, 1)?;
        }
        if plan.stores.len() < 2 {
            return None;
        }
        // For a fresh receiver with this exact zero layout the final field
        // image is independent of identity. Never snapshot a live receiver.
        if let Some(zero) = vm.direct_zero_templates.get(&p.owner) {
            let mut result = zero.clone();
            let mut valid = true;
            for (f, v) in &plan.stores {
                let Some(slot) = result.get_mut(f) else {
                    valid = false;
                    break;
                };
                if !matches!(
                    (&*slot, v),
                    (Value::I32(_), Value::I32(_)) | (Value::F32(_), Value::F32(_))
                ) && !matches!((&*slot,v),(Value::Struct(a),Value::Struct(b)) if a.ty==b.ty)
                {
                    valid = false;
                    break;
                }
                *slot = v.clone();
            }
            if valid {
                result.freeze();
                plan.template = Some((zero.clone(), result));
            }
        }
        if std::env::var_os("CRYSIRROR_CLR_INIT_REPORT").is_some() {
            plan.report = Some((p.code.method.token, Default::default()));
            eprintln!(
                "CLR initializer {:?} {} stores={} steps={}",
                p.code.method,
                p.definition.name,
                plan.stores.len(),
                plan.steps
            );
        }
        Some(plan)
    }

    // The receiver is a marker, never a Value that can escape into the plan.
    // Static producers may return constants, but may not mutate the receiver.
    fn fold(&mut self, vm: &Runtime, p: &PreparedMethod, depth: usize) -> Option<Option<Value>> {
        if depth > 4 || p.locals.len() > 4 || p.body.max_stack > 16 {
            return None;
        }
        self.depth = self.depth.max(depth);
        let mut stack: Vec<Option<Value>> = Vec::new();
        let mut locals: [Option<Value>; 4] = Default::default();
        let mut pc = 0usize;
        while self.steps < 128 {
            self.steps += 1;
            self.quantum += 1;
            let op = *p.body.code.get(pc)?;
            let token = || {
                Some(u32::from_le_bytes(
                    p.body.code.get(pc + 1..pc + 5)?.try_into().ok()?,
                ))
            };
            match *p.fast.get(pc)? {
                FastOp::Nop { next } => pc = next as usize,
                FastOp::LdArg { index: 0, next } if depth == 1 => {
                    stack.push(None);
                    pc = next as usize;
                }
                FastOp::LdI4 { value, next } => {
                    stack.push(Some(Value::I32(value)));
                    pc = next as usize;
                }
                FastOp::LdR4 { value, next } => {
                    stack.push(Some(Value::F32(value)));
                    pc = next as usize;
                }
                FastOp::StLoc { index, next } => {
                    let value = stack.pop()??;
                    let i = usize::from(index);
                    if !matches!(
                        (p.locals.get(i)?, &value),
                        (Value::I32(_), Value::I32(_)) | (Value::F32(_), Value::F32(_))
                    ) && !matches!((p.locals.get(i)?,&value),(Value::Struct(a),Value::Struct(b)) if a.ty==b.ty)
                    {
                        return None;
                    }
                    locals[i] = Some(value);
                    pc = next as usize;
                }
                FastOp::LdLoc { index, next } => {
                    stack.push(Some(locals.get(usize::from(index))?.clone()?));
                    pc = next as usize;
                }
                FastOp::Br { to } if to as usize > pc => pc = to as usize,
                FastOp::StFld { token, next, .. } if depth == 1 => {
                    let v = stack.pop()??;
                    if stack.pop()?.is_some() {
                        return None;
                    }
                    self.stores.push((field(vm, p, token)?, v));
                    pc = next as usize;
                }
                FastOp::New { .. } if op == 0x73 => {
                    let ctor = target(vm, p, token()?)?;
                    let start = stack
                        .len()
                        .checked_sub(ctor.definition.signature.params.len())?;
                    let args = stack.drain(start..).collect::<Option<Vec<_>>>()?;
                    let (v, n) = construct(vm, ctor, &args)?;
                    self.depth = self.depth.max(depth + 1);
                    self.steps += n;
                    stack.push(Some(v));
                    pc += 5;
                }
                FastOp::Call { .. } if op == 0x28 => {
                    let callee = target(vm, p, token()?)?;
                    let sig = &callee.definition.signature;
                    if depth == 1 && sig.has_this && callee.owner == p.owner {
                        let Trivial::Set(tok) = callee.trivial.as_ref()? else {
                            return None;
                        };
                        let v = stack.pop()??;
                        if stack.pop()?.is_some() {
                            return None;
                        }
                        self.stores.push((field(vm, callee, *tok)?, v));
                        self.steps += 4;
                        self.depth = self.depth.max(depth + 1);
                    } else if !sig.has_this
                        && sig.params.is_empty()
                        && !sig.return_type.is_void()
                        && callee.trivial.is_none()
                    {
                        stack.push(Some(self.fold(vm, callee, depth + 1)??));
                    } else {
                        return None;
                    }
                    pc += 5;
                }
                FastOp::Ret => {
                    if depth == 1 && stack.is_empty() {
                        return Some(None);
                    }
                    if depth > 1 && stack.len() == 1 {
                        return Some(Some(stack.pop()??));
                    }
                    return None;
                }
                _ => return None,
            }
            if stack.len() > usize::from(p.body.max_stack) || self.stores.len() > 16 {
                return None;
            }
        }
        None
    }

    pub(super) fn apply(
        &self,
        vm: &mut Runtime,
        this: &Value,
        owner: &TypeHandle,
    ) -> VmResult<bool> {
        if vm.thread_quantum + self.quantum >= 128
            || vm.frames.len() + self.depth > vm.config.max_frames
            || vm
                .config
                .max_steps
                .is_some_and(|m| m.saturating_sub(vm.steps) < self.steps)
        {
            return Ok(false);
        }
        let Value::Object(o) = this else {
            return Ok(false);
        };
        let ObjectData::Instance { ty, fields } = vm.heap.get(*o)? else {
            return Ok(false);
        };
        let replacement = self
            .template
            .as_ref()
            .filter(|(zero, _)| !vm.heap.payload_limited() && fields.shares_template(zero));
        if ty != owner
            || (replacement.is_none() && !self.stores.iter().all(|(f, _)| fields.contains_key(f)))
        {
            return Ok(false);
        }
        vm.transient_roots.push(this.clone());
        let check = vm.gc_safepoint();
        vm.transient_roots.pop();
        check?;
        vm.thread_quantum += self.quantum;
        vm.steps = vm.steps.saturating_add(self.steps);
        if let Some((_, image)) = replacement {
            let ObjectData::Instance { fields, .. } = vm.heap.get_mut(*o)? else {
                unreachable!()
            };
            *fields = image.clone();
        } else {
            for (f, v) in &self.stores {
                let addr = vm.field_address_value(this, f.clone())?;
                vm.write_byref(&addr, v.clone())?;
            }
        }
        if let Some((token, hits)) = &self.report {
            let n = hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            if n.is_power_of_two() {
                eprintln!("CLR initializer token={token:#x} hits={n}");
            }
        }
        Ok(true)
    }
}
