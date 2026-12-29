//! Pre-decoded execution of the scalar CIL subset.
//!
//! Each validated body is decoded once into a table indexed by IL offset.
//! Locals, arguments, constants, stack shuffles, integer/floating arithmetic,
//! comparisons and branches run here against the top frame with the same
//! numeric helpers and bookkeeping as `step`. Every other instruction, and
//! any instruction after a prefix, is `Slow` and runs through `step`.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(crate) enum FastOp {
    Slow,
    Nop { next: u32 },
    LdArg { index: u16, next: u32 },
    StArg { index: u16, next: u32 },
    LdLoc { index: u16, next: u32 },
    StLoc { index: u16, next: u32 },
    LdNull { next: u32 },
    LdI4 { value: i32, next: u32 },
    LdI8 { value: i64, next: u32 },
    LdR4 { value: f32, next: u32 },
    LdR8 { value: f64, next: u32 },
    Dup { next: u32 },
    Pop { next: u32 },
    Br { to: u32 },
    BrTrue { to: u32, next: u32 },
    BrFalse { to: u32, next: u32 },
    /// `kind` uses the same numbering as `step` (3 = beq .. 12 = blt.un).
    BrCmp { kind: u8, to: u32, next: u32 },
    Binary { op: u16, next: u32 },
    Unary { op: u16, next: u32 },
    Conv { op: u16, next: u32 },
    Cmp { op: u16, next: u32 },
    /// `ldfld`/`stfld` through a field the slow path already resolved for
    /// this site; unresolved sites and unusual receivers run in `step`.
    LdFld { site: u32, next: u32 },
    StFld { site: u32, token: u32, next: u32 },
    LdSFld { site: u32, next: u32 },
    StSFld { site: u32, next: u32 },
    LdLen { next: u32 },
    LdElem { op: u16, next: u32 },
    StElem { op: u16, next: u32 },
    /// `ldelem T` of an array whose element type is exactly `T`.
    LdElemAny { site: u32, next: u32 },
    /// `castclass`, or `isinst` when `soft`.
    Cast { site: u32, soft: bool, next: u32 },
    /// `call`, or `callvirt` when `virt`, of a method that runs as IL.
    Call { site: u32, virt: bool, next: u32 },
    /// `newobj` of an ordinary reference type with an IL constructor.
    New { site: u32, next: u32 },
    LdArgA { index: u16, next: u32 },
    LdLocA { index: u16, next: u32 },
    LdFldA { site: u32, next: u32 },
    /// `ldelema`, alone or fused with a preceding `readonly.`.
    LdElemA { site: u32, steps: u8, next: u32 },
    LdInd { op: u16, next: u32 },
    StInd { op: u16, next: u32 },
    LdObj { site: u32, next: u32 },
    StObj { site: u32, next: u32 },
    InitObj { site: u32, next: u32 },
    Box { site: u32, next: u32 },
    /// `constrained.` before the `callvirt` at `next`.
    Constrained { site: u32, next: u32 },
    Ret,
}

/// Declared storage precision of a field a fast store may write.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Store {
    /// Not a declared R4/R8: a floating-point value takes the slow path.
    Plain,
    R4,
    R8,
}
impl Store {
    #[inline]
    fn accepts(self, v: &Value) -> bool {
        self != Self::Plain || !matches!(v, Value::F32(_) | Value::F64(_))
    }
    #[inline]
    fn commit(self, v: Value) -> Value {
        match (self, v) {
            (Self::R4, Value::F64(n)) => Value::F32(n as f32),
            (Self::R8, Value::F32(n)) => Value::F64(f64::from(n)),
            (_, v) => v,
        }
    }
}

/// What a linked call does once its receiver is accepted.
enum Action {
    Frame(Arc<PreparedMethod>),
    /// A bodyless method bound by the host.
    Host { callback: PreparedHost, method: MethodHandle, returns: bool },
    Nop,
    Const(Value),
    Get(FieldHandle, u32),
    Set(FieldHandle, u32, Store),
}
pub(crate) struct Callee {
    argc: usize,
    /// Value-type instance method: the receiver must already be a byref.
    byref_this: bool,
    /// `callvirt` of a non-virtual method: the receiver must be an object.
    object_this: bool,
    action: Action,
}

/// Inline cache of one instruction in one method instantiation. An entry is
/// linked only from what the slow path already resolved, validated and
/// initialized for the same site, so it never makes a decision of its own.
#[derive(Default)]
pub(crate) enum Site {
    #[default]
    Empty,
    /// The slow path always handles this site.
    Never,
    Field { field: Arc<FieldHandle>, index: u32, store: Store, in_place: bool },
    Static { field: Arc<FieldHandle>, store: Store },
    Element(TypeHandle),
    Cast { ty: TypeHandle, seen: Option<(TypeHandle, bool)> },
    Call(Arc<Callee>),
    /// Targets by receiver type; `None` goes through the slow path.
    Virtual { argc: usize, seen: Vec<(TypeHandle, Option<Arc<Callee>>)> },
    Builtin(Builtin),
    /// A scalar function evaluated by the ordinary Math implementation.
    Math { method: Arc<ExternalMethod>, key: Arc<MethodKey>, argc: usize },
    /// Type operand of `initobj`, or of a `box` that allocates.
    Type(TypeHandle),
    /// `box` of a reference type leaves its operand alone.
    Unboxed,
    /// A constraint to a reference type, and the depth of the receiver.
    Constrained { argc: usize },
    ListItem { list: TypeHandle, data: FieldHandle, count: FieldHandle },
    ListCount { list: TypeHandle, data: FieldHandle, count: FieldHandle },
    /// Invocation of a delegate with one closed or static IL target.
    Delegate { argc: usize, seen: Option<(MethodHandle, Arc<PreparedMethod>)> },
    New { owner: TypeHandle, method: Arc<PreparedMethod>, params: usize, empty: bool },
}
/// Intrinsic members evaluated in place on operands of their exact kinds.
#[derive(Clone, Copy)]
pub(crate) enum Builtin {
    /// The base constructor of every class, `Object::.ctor()`.
    ObjectInit,
    ObjectEquals,
    StringLength,
    StringChar,
    StringEmpty,
    StringEqual { negate: bool },
    PointerEqual { negate: bool },
}
/// Receiver types remembered per virtual call site.
const POLYMORPHIC: usize = 4;

fn read<const N: usize>(code: &[u8], at: usize) -> Option<[u8; N]> {
    code.get(at..at + N)?.try_into().ok()
}

/// Decode `code`; an instruction whose operands or branch targets cannot be
/// confirmed against the validated boundaries stays `Slow`.
pub(crate) fn decode(code: &[u8], boundaries: &HashSet<usize>) -> (Arc<[FastOp]>, Arc<[u32]>) {
    let mut tokens = Vec::<u32>::new();
    let mut out = vec![FastOp::Slow; code.len()];
    let fits = |v: usize| u32::try_from(v).ok();
    let mut pc = 0usize;
    while pc < code.len() {
        let start = pc;
        let first = code[pc];
        let (op, mut at) = if first == 0xfe {
            match code.get(pc + 1) {
                Some(&b) => (0xfe00 | u16::from(b), pc + 2),
                None => break,
            }
        } else {
            (u16::from(first), pc + 1)
        };
        let mut length = None::<usize>;
        let decoded = (|| -> Option<FastOp> {
            let at0 = at;
            let next = |len: usize| fits(at0 + len);
            let target = |base: usize, rel: i64| -> Option<u32> {
                let t = usize::try_from(base as i64 + rel).ok()?;
                boundaries.contains(&t).then_some(t as u32)
            };
            Some(match op {
                0x00 => FastOp::Nop { next: next(0)? },
                0x02..=0x05 => FastOp::LdArg { index: op - 0x02, next: next(0)? },
                0x06..=0x09 => FastOp::LdLoc { index: op - 0x06, next: next(0)? },
                0x0a..=0x0d => FastOp::StLoc { index: op - 0x0a, next: next(0)? },
                0x0e => FastOp::LdArg { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x10 => FastOp::StArg { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x11 => FastOp::LdLoc { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x13 => FastOp::StLoc { index: u16::from(*code.get(at0)?), next: next(1)? },
                0xfe09 => FastOp::LdArg { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0b => FastOp::StArg { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0c => FastOp::LdLoc { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0e => FastOp::StLoc { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0x14 => FastOp::LdNull { next: next(0)? },
                0x15..=0x1e => FastOp::LdI4 { value: op as i32 - 0x16, next: next(0)? },
                0x1f => FastOp::LdI4 { value: i32::from(*code.get(at0)? as i8), next: next(1)? },
                0x20 => FastOp::LdI4 { value: i32::from_le_bytes(read(code, at0)?), next: next(4)? },
                0x21 => FastOp::LdI8 { value: i64::from_le_bytes(read(code, at0)?), next: next(8)? },
                0x22 => FastOp::LdR4 { value: f32::from_le_bytes(read(code, at0)?), next: next(4)? },
                0x23 => FastOp::LdR8 { value: f64::from_le_bytes(read(code, at0)?), next: next(8)? },
                0x25 => FastOp::Dup { next: next(0)? },
                0x26 => FastOp::Pop { next: next(0)? },
                0x2b..=0x44 => {
                    let short = op <= 0x37;
                    let (rel, len) = if short {
                        (i64::from(*code.get(at0)? as i8), 1)
                    } else {
                        (i64::from(i32::from_le_bytes(read(code, at0)?)), 4)
                    };
                    let after = at0 + len;
                    let to = target(after, rel)?;
                    let next = fits(after)?;
                    match if short { op - 0x2b } else { op - 0x38 } {
                        0 => FastOp::Br { to },
                        1 => FastOp::BrFalse { to, next },
                        2 => FastOp::BrTrue { to, next },
                        kind => FastOp::BrCmp { kind: kind as u8, to, next },
                    }
                }
                0x58..=0x64 | 0xd6..=0xdb => FastOp::Binary { op, next: next(0)? },
                0x65 | 0x66 => FastOp::Unary { op, next: next(0)? },
                0x67..=0x6e | 0x76 | 0x82..=0x8b | 0xb3..=0xba | 0xd1..=0xd5 | 0xe0 => {
                    FastOp::Conv { op, next: next(0)? }
                }
                0xfe01..=0xfe05 => FastOp::Cmp { op, next: next(0)? },
                0x28 | 0x6f | 0x71 | 0x81 | 0x73 | 0x74 | 0x75 | 0x7b | 0x7c | 0x7d | 0x7e | 0x80 | 0x8c | 0x8f | 0xa3 | 0xfe15 | 0xfe16 => {
                    let token = u32::from_le_bytes(read(code, at0)?);
                    let next = next(4)?;
                    let site = u32::try_from(tokens.len()).ok()?;
                    tokens.push(token);
                    match op {
                        0x28 | 0x6f => FastOp::Call { site, virt: op == 0x6f, next },
                        0x71 => FastOp::LdObj { site, next },
                        0x81 => FastOp::StObj { site, next },
                        0x73 => FastOp::New { site, next },
                        0x74 | 0x75 => FastOp::Cast { site, soft: op == 0x75, next },
                        0x7b => FastOp::LdFld { site, next },
                        0x7d => FastOp::StFld { site, token, next },
                        0x7c => FastOp::LdFldA { site, next },
                        0x8c => FastOp::Box { site, next },
                        0x8f => FastOp::LdElemA { site, steps: 1, next },
                        0xfe15 => FastOp::InitObj { site, next },
                        0xfe16 if code.get(next as usize) == Some(&0x6f) => FastOp::Constrained { site, next },
                        0xfe16 => FastOp::Slow,
                        0x7e => FastOp::LdSFld { site, next },
                        0x80 => FastOp::StSFld { site, next },
                        _ => FastOp::LdElemAny { site, next },
                    }
                }
                0x2a => FastOp::Ret,
                0xfe1e if code.get(at0) == Some(&0x8f) => {
                    let token = u32::from_le_bytes(read(code, at0 + 1)?);
                    let site = u32::try_from(tokens.len()).ok()?;
                    tokens.push(token);
                    FastOp::LdElemA { site, steps: 2, next: next(5)? }
                }
                0x0f => FastOp::LdArgA { index: u16::from(*code.get(at0)?), next: next(1)? },
                0x12 => FastOp::LdLocA { index: u16::from(*code.get(at0)?), next: next(1)? },
                0xfe0a => FastOp::LdArgA { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0xfe0d => FastOp::LdLocA { index: u16::from_le_bytes(read(code, at0)?), next: next(2)? },
                0x46..=0x50 => FastOp::LdInd { op, next: next(0)? },
                0x51..=0x57 | 0xdf => FastOp::StInd { op, next: next(0)? },
                0x8e => FastOp::LdLen { next: next(0)? },
                0x90..=0x9a => FastOp::LdElem { op, next: next(0)? },
                0x9c..=0xa2 => FastOp::StElem { op, next: next(0)? },
                _ => return None,
            })
        })();
        if let Some(op) = decoded {
            let next = match op {
                FastOp::Br { .. } | FastOp::Ret => None,
                FastOp::Nop { next }
                | FastOp::LdArg { next, .. }
                | FastOp::StArg { next, .. }
                | FastOp::LdLoc { next, .. }
                | FastOp::StLoc { next, .. }
                | FastOp::LdNull { next }
                | FastOp::LdI4 { next, .. }
                | FastOp::LdI8 { next, .. }
                | FastOp::LdR4 { next, .. }
                | FastOp::LdR8 { next, .. }
                | FastOp::Dup { next }
                | FastOp::Pop { next }
                | FastOp::BrTrue { next, .. }
                | FastOp::BrFalse { next, .. }
                | FastOp::BrCmp { next, .. }
                | FastOp::Binary { next, .. }
                | FastOp::Unary { next, .. }
                | FastOp::Conv { next, .. }
                | FastOp::Cmp { next, .. }
                | FastOp::LdFld { next, .. }
                | FastOp::StFld { next, .. }
                | FastOp::LdSFld { next, .. }
                | FastOp::StSFld { next, .. }
                | FastOp::LdLen { next }
                | FastOp::LdElem { next, .. }
                | FastOp::StElem { next, .. }
                | FastOp::LdElemAny { next, .. }
                | FastOp::Cast { next, .. }
                | FastOp::Call { next, .. }
                | FastOp::New { next, .. }
                | FastOp::LdArgA { next, .. }
                | FastOp::LdLocA { next, .. }
                | FastOp::LdFldA { next, .. }
                | FastOp::LdElemA { next, .. }
                | FastOp::LdInd { next, .. }
                | FastOp::StInd { next, .. }
                | FastOp::LdObj { next, .. }
                | FastOp::StObj { next, .. }
                | FastOp::InitObj { next, .. }
                | FastOp::Box { next, .. }
                | FastOp::Constrained { next, .. } => Some(next as usize),
                FastOp::Slow => None,
            };
            // The fall-through offset must itself be an instruction (or the
            // end of the body, which `step` reports when reached).
            if next.is_none_or(|n| n == code.len() || boundaries.contains(&n)) {
                out[start] = op;
            }
            if let Some(n) = next {
                length = Some(n - start);
            }
        }
        // Advance to the following validated boundary.
        at = start + length.unwrap_or(1);
        while at < code.len() && !boundaries.contains(&at) {
            at += 1;
        }
        pc = at;
    }
    (out.into(), tokens.into())
}

/// Scalars copy without the out-of-line derived `Clone`.
#[inline(always)]
pub(in crate::runtime) fn copy(v: &Value) -> Value {
    match v {
        Value::I32(x) => Value::I32(*x),
        Value::I64(x) => Value::I64(*x),
        Value::F32(x) => Value::F32(*x),
        Value::F64(x) => Value::F64(*x),
        Value::NativeInt(x) => Value::NativeInt(*x),
        Value::Null => Value::Null,
        Value::Object(o) => Value::Object(*o),
        other => other.clone(),
    }
}

fn compare_kind(kind: u8, x: &Value, b: &Value) -> Result<bool> {
    Ok(match kind {
        3 => numeric::compare(0xfe01, x, b)?,
        4 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe02, x, b)?,
        5 => numeric::compare(0xfe02, x, b)?,
        6 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe04, x, b)?,
        7 => numeric::compare(0xfe04, x, b)?,
        8 => !numeric::compare(0xfe01, x, b)?,
        9 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe03, x, b)?,
        10 => numeric::compare(0xfe03, x, b)?,
        11 => numeric::compare(0xfe01, x, b)? || numeric::compare(0xfe05, x, b)?,
        12 => numeric::compare(0xfe05, x, b)?,
        _ => return Err(invalid("invalid fast branch kind")),
    })
}

#[inline]
fn has_byref_operand(stack: &[Value]) -> bool {
    matches!(stack, [.., Value::ByRef(_), _] | [.., _, Value::ByRef(_)])
}

/// Int32 and floating-point arithmetic without the by-value helper call.
/// `None` leaves every other operand combination to `numeric::binary`.
#[inline(always)]
fn arithmetic(op: u16, x: &Value, b: &Value) -> Option<Value> {
    Some(match (x, b) {
        (Value::I32(x), Value::I32(b)) => Value::I32(match op {
            0x58 => x.wrapping_add(*b),
            0x59 => x.wrapping_sub(*b),
            0x5a => x.wrapping_mul(*b),
            0x5f => x & b,
            0x60 => x | b,
            0x61 => x ^ b,
            _ => return None,
        }),
        (Value::F32(_) | Value::F64(_), Value::F32(_) | Value::F64(_)) => {
            let wide = |v: &Value| match v {
                Value::F32(n) => f64::from(*n),
                Value::F64(n) => *n,
                _ => unreachable!(),
            };
            let (x, b) = (wide(x), wide(b));
            Value::F64(match op {
                0x58 => x + b,
                0x59 => x - b,
                0x5a => x * b,
                0x5b => x / b,
                _ => return None,
            })
        }
        _ => return None,
    })
}

#[inline(always)]
fn branch_taken(kind: u8, x: &Value, b: &Value) -> Result<bool> {
    if let (Value::I32(x), Value::I32(b)) = (x, b) {
        let (ux, ub) = (*x as u32, *b as u32);
        return Ok(match kind {
            3 => x == b,
            4 => x >= b,
            5 => x > b,
            6 => x <= b,
            7 => x < b,
            8 => x != b,
            9 => ux >= ub,
            10 => ux > ub,
            11 => ux <= ub,
            12 => ux < ub,
            _ => return Err(invalid("invalid fast branch kind")),
        });
    }
    compare_kind(kind, x, b)
}

/// The struct a plain managed address names, if it is stored in place.
fn struct_at<'a>(frames: &'a [Frame], heap: &'a crate::heap::Heap, r: &ManagedByRef) -> Option<&'a StructValue> {
    let slot = match r {
        ManagedByRef::Local { frame, index } => frames.iter().rev().find(|f| f.id == *frame)?.locals.get(*index)?,
        ManagedByRef::Argument { frame, index } => frames.iter().rev().find(|f| f.id == *frame)?.args.get(*index)?,
        ManagedByRef::Field { object, field } => match heap.get(*object).ok()? {
            ObjectData::Instance { fields, .. } => fields.get(field)?,
            _ => return None,
        },
        ManagedByRef::StructField { parent, field } => struct_at(frames, heap, parent)?.fields.get(field)?,
        _ => return None,
    };
    match slot {
        Value::Struct(s) => Some(s),
        _ => None,
    }
}

/// `value` may be stored without the checks of `write_byref`: it names no
/// reference, or one live object.
#[inline]
fn storable(heap: &crate::heap::Heap, value: &Value) -> bool {
    match value {
        Value::I32(_) | Value::I64(_) | Value::F32(_) | Value::F64(_) | Value::NativeInt(_) | Value::Null => true,
        Value::Object(o) => heap.get(*o).is_ok(),
        _ => false,
    }
}

impl RuntimeDomain {
    /// `ldfld` of the receiver on top of `frames`' last stack.
    fn load_field(&mut self, frames: &mut [Frame], site: u32) -> bool {
        let Some(slot) = frames.last().map(|f| f.code.site_base + site as usize) else { return false };
        let Some(Site::Field { field, index, .. }) = self.sites.get(slot) else {
            return self.link_field(frames, site) && self.load_field(frames, site);
        };
        let Some(receiver) = frames.last().and_then(|f| f.stack.last()) else { return false };
        let fields = match receiver {
            Value::Object(o) => match self.heap.get(*o) {
                Ok(ObjectData::Instance { fields, .. }) => fields,
                _ => return false,
            },
            Value::Struct(s) => &s.fields,
            Value::ByRef(r) => match struct_at(frames, &self.heap, r) {
                Some(s) => &s.fields,
                None => return false,
            },
            _ => return false,
        };
        let Some((at, value)) = fields.get_hinted(*index as usize, field) else { return false };
        let value = copy(value);
        let moved = at != *index as usize;
        if moved && let Some(Site::Field { index, .. }) = self.sites.get_mut(slot) {
            *index = at as u32;
        }
        let top = frames.last_mut().and_then(|f| f.stack.last_mut()).expect("checked receiver");
        *top = value;
        true
    }

    /// `stfld` of the value and receiver on top of `frames`' last stack.
    fn store_field(&mut self, frames: &mut [Frame], site: u32) -> bool {
        let Some(slot) = frames.last().map(|f| f.code.site_base + site as usize) else { return false };
        let Some(Site::Field { field, index, store, in_place }) = self.sites.get(slot) else {
            return self.link_field(frames, site) && self.store_field(frames, site);
        };
        let (n, f) = match frames.last() {
            Some(f) if f.stack.len() >= 2 => (f.stack.len(), f),
            _ => return false,
        };
        if !store.accepts(&f.stack[n - 1]) || !storable(&self.heap, &f.stack[n - 1]) || self.heap.payload_limited() {
            return false;
        }
        let (index, store) = (*index as usize, *store);
        match &f.stack[n - 2] {
            Value::Object(o) => {
                let o = *o;
                if !matches!(self.heap.get(o), Ok(ObjectData::Instance { fields, .. }) if fields.get_hinted(index, field).is_some()) {
                    return false;
                }
                let f = frames.last_mut().expect("checked frame");
                let value = store.commit(f.stack.pop().expect("checked value"));
                f.stack.pop();
                if let Ok(ObjectData::Instance { fields, .. }) = self.heap.get_mut(o)
                    && let Some(to) = fields.get_hinted_mut(index, field)
                {
                    *to = value;
                }
                true
            }
            // A struct held by a live local or argument, such as `this` of
            // a value-type method.
            Value::ByRef(ManagedByRef::Local { frame, index: local }) if *in_place => {
                let (id, local) = (*frame, *local);
                let Some(at) = frames.iter().rposition(|f| f.id == id) else { return false };
                if !matches!(frames[at].locals.get(local), Some(Value::Struct(s)) if s.fields.get_hinted(index, field).is_some()) {
                    return false;
                }
                let f = frames.last_mut().expect("checked frame");
                let value = store.commit(f.stack.pop().expect("checked value"));
                f.stack.pop();
                if let Some(Value::Struct(s)) = frames[at].locals.get_mut(local)
                    && let Some(to) = s.fields.get_hinted_mut(index, field)
                {
                    *to = value;
                }
                true
            }
            _ => false,
        }
    }

    fn declared_store(&self, field: &FieldHandle) -> Option<Store> {
        Some(match self.assemblies.get(field.assembly)?.field(field.token).ok()?.ty {
            TypeSig::R4 => Store::R4,
            TypeSig::R8 => Store::R8,
            _ => Store::Plain,
        })
    }

    fn cached_field(&self, frames: &[Frame], site: u32) -> Option<(usize, Arc<FieldHandle>)> {
        let code = &frames.last()?.code;
        match self.site_cache.get(&(code.serial, *code.site_tokens.get(site as usize)?))? {
            SiteEntry::Field(field) if !field.owner.is_builtin() && field.assembly != scalar_il::ASSEMBLY => {
                Some((code.site_base + site as usize, field.clone()))
            }
            _ => None,
        }
    }

    #[cold]
    fn link_field(&mut self, frames: &[Frame], site: u32) -> bool {
        let Some((slot, field)) = self.cached_field(frames, site) else { return false };
        let Some(store) = self.declared_store(&field) else { return false };
        // Fields of an explicit layout can overlap; their stores go through
        // the byte representation.
        let in_place = self
            .assemblies
            .get(field.owner.assembly)
            .and_then(|a| a.type_def(field.owner.token).ok())
            .is_some_and(|def| def.flags & 0x18 != 0x10);
        self.sites[slot] = Site::Field { field, index: 0, store, in_place };
        true
    }

    fn load_element(&self, f: &mut Frame, op: u16, exact: Option<&TypeHandle>) -> Result<bool> {
        let n = f.stack.len();
        let (Some(Value::Object(array)), Some(Value::I32(index))) =
            (n.checked_sub(2).and_then(|i| f.stack.get(i)), f.stack.last())
        else {
            return Ok(false);
        };
        let Ok(ObjectData::Array { elements, element_type, lengths, lower_bounds }) = self.heap.get(*array) else {
            return Ok(false);
        };
        if let Some(ty) = exact
            && (element_type != ty || lengths.len() != 1 || lower_bounds[..] != [0])
        {
            return Ok(false);
        }
        let Some(value) = usize::try_from(*index).ok().and_then(|i| elements.get(i)) else { return Ok(false) };
        let value = match (op, value) {
            (0x94 | 0x95, Value::I32(v)) => Value::I32(v),
            (0x98, Value::F32(v)) => Value::F32(v),
            (0x9a | 0xa3, v) => v,
            (op, v) => numeric::convert(
                match op {
                    0x90 => 0x67,
                    0x91 => 0xd2,
                    0x92 => 0x68,
                    0x93 => 0xd1,
                    0x94 | 0x95 => 0x69,
                    0x96 => 0x6a,
                    0x97 => 0xd3,
                    0x98 => 0x6b,
                    0x99 => 0x6c,
                    _ => return Ok(false),
                },
                v,
            )?,
        };
        f.stack.pop();
        f.stack[n - 2] = value;
        Ok(true)
    }

    fn store_element(&mut self, f: &mut Frame, op: u16) -> Result<bool> {
        let n = f.stack.len();
        if n < 3 || self.heap.payload_limited() {
            return Ok(false);
        }
        let (Value::Object(array), Value::I32(index)) = (&f.stack[n - 3], &f.stack[n - 2]) else { return Ok(false) };
        let (array, value) = (*array, &f.stack[n - 1]);
        let Ok(index) = usize::try_from(*index) else { return Ok(false) };
        let Ok(ObjectData::Array { elements, element_type, .. }) = self.heap.get(array) else { return Ok(false) };
        if index >= elements.len() {
            return Ok(false);
        }
        let narrowed = match (op, value) {
            (0x9e, Value::I32(v)) if elements.is_packed() => Value::I32(*v),
            (0x9c | 0x9d, v @ Value::I32(_)) if elements.is_packed() => {
                numeric::convert(if op == 0x9c { 0x67 } else { 0x68 }, copy(v))?
            }
            (0xa0, v @ (Value::F32(_) | Value::F64(_))) if *element_type == TypeHandle::builtin(12) => {
                numeric::convert(0x6b, copy(v))?
            }
            (0xa1, v @ (Value::F32(_) | Value::F64(_))) if *element_type == TypeHandle::builtin(13) => {
                numeric::convert(0x6c, copy(v))?
            }
            (0xa2, Value::Null) if !elements.is_packed() => Value::Null,
            (0xa2, Value::Object(o)) if !elements.is_packed() => match self.heap.get(*o) {
                Ok(ObjectData::Instance { ty, .. }) if ty == element_type => Value::Object(*o),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        };
        if let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? {
            elements.set(index, narrowed)?;
        }
        f.stack.truncate(n - 3);
        Ok(true)
    }
}

impl Runtime {
    /// Execute fast instructions from the top frame on, entering and leaving
    /// linked managed calls above `root`. Returns when the instruction at the
    /// top frame needs `step` (including after any prefix); that frame need
    /// not be the one execution started in.
    pub(super) fn run_fast(&mut self, root: u64) -> VmResult<()> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if let Some(id) = self.frames.last().filter(|f| f.pc == 0 && f.leaf.is_some()).map(|f| f.id) {
            self.try_leaf_jit(id)?;
        }
        loop {
            // Run a batch of instructions with the bookkeeping of `step`
            // applied once: the batch ends before the instruction whose
            // thread safepoint would hand off, and within the step budget,
            // so both trigger on the same instruction as singly.
            let mut batch = 127u64.saturating_sub(u64::from(self.thread_quantum));
            if let Some(limit) = self.config.max_steps {
                batch = batch.min(limit.saturating_sub(self.steps));
            }
            self.gc_safepoint()?;
            let (done, result) = self.fast_batch(batch);
            self.steps += done;
            self.thread_quantum += done as u16;
            result?;
            let Some(f) = self.frames.last() else { return Ok(()) };
            let p = &f.prefixes;
            if p.constrained.is_some() || p.volatile || p.readonly || p.tail {
                return Ok(());
            }
            let Some(&op) = f.code.fast.get(f.pc) else { return Ok(()) };
            let handled = match op {
                FastOp::Call { .. } | FastOp::New { .. } | FastOp::Ret | FastOp::Cast { .. } => {
                    self.fast_account()?;
                    match op {
                        FastOp::Call { site, virt, next } => self.fast_call(site, virt, next)?,
                        FastOp::New { site, next } => self.fast_new(site, next)?,
                        FastOp::Cast { site, soft, next } => self.fast_cast(site, soft, next)?,
                        _ => self.fast_ret(root)?,
                    }
                }
                _ => {
                    // The quantum or the step budget ended the batch.
                    if done == 0 {
                        return Ok(());
                    }
                    continue;
                }
            };
            if !handled {
                // `step` counts the instruction when it executes it.
                self.steps -= 1;
                return Ok(());
            }
        }
    }

    /// Per-instruction bookkeeping of `step`.
    #[inline]
    fn fast_account(&mut self) -> VmResult<()> {
        self.thread_safepoint()?;
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("instruction counter overflow".into()))?;
        if self.config.max_steps.is_some_and(|limit| self.steps > limit) {
            return Err(Error::ResourceLimit("instruction budget exhausted".into()).into());
        }
        self.gc_safepoint()?;
        // Exceptions raised from here on belong to this instruction.
        let f = self.frames.last_mut().ok_or_else(|| invalid("empty interpreter call stack"))?;
        f.last_pc = f.pc;
        Ok(())
    }

    /// Return from a frame that a managed caller in this run entered.
    fn fast_ret(&mut self, root: u64) -> VmResult<bool> {
        let Some(f) = self.frames.last_mut() else { return Ok(false) };
        let returns = f.code.returns;
        if f.id == root || f.stack.len() != usize::from(returns) {
            return Ok(false);
        }
        let value = f.stack.pop();
        let frame = self.frames.pop().expect("top frame");
        self.release_native_frame(frame.id)?;
        if let Some(mark) = frame.profile {
            self.profile_finish(&frame.code.method, mark);
        }
        let Frame { args, locals, stack, .. } = frame;
        for v in [args, locals, stack] {
            self.recycle_values(v);
        }
        let caller = self.frames.last_mut().ok_or_else(|| invalid("missing managed caller"))?;
        match caller.continuation.take() {
            Some(CallContinuation::ReturnValue(wanted)) => {
                if wanted {
                    let value = value.ok_or_else(|| invalid("nonvoid method returned no value"))?;
                    if caller.stack.len() >= usize::from(caller.code.body.max_stack) {
                        return Err(invalid("method exceeds declared maxstack").into());
                    }
                    caller.stack.push(value);
                }
            }
            Some(other) => {
                let id = caller.id;
                self.apply_continuation(id, other, Ok(value))?;
            }
            None => return Err(invalid("missing call continuation").into()),
        }
        Ok(true)
    }

    /// The concrete type of an ordinary object `depth` values below the top.
    #[inline]
    fn stacked_instance_type(&self, depth: usize) -> Option<&TypeHandle> {
        let stack = &self.frames.last()?.stack;
        match stack.get(stack.len().checked_sub(depth)?)? {
            Value::Object(o) => match self.heap.get(*o).ok()? {
                ObjectData::Instance { ty, .. } => Some(ty),
                _ => None,
            },
            _ => None,
        }
    }

    fn fast_call(&mut self, site: u32, virt: bool, next: u32) -> VmResult<bool> {
        let Some(slot) = self.frames.last().map(|f| f.code.site_base + site as usize) else { return Ok(false) };
        let linked = match self.sites.get(slot) {
            Some(Site::Call(callee)) => Some(callee.clone()),
            Some(Site::Virtual { argc, seen }) => {
                let Some(ty) = self.stacked_instance_type(*argc) else { return Ok(false) };
                match seen.iter().find(|(known, _)| known == ty) {
                    Some((_, Some(callee))) => Some(callee.clone()),
                    Some((_, None)) => return Ok(false),
                    None => None,
                }
            }
            Some(Site::Math { .. }) => return self.fast_math(slot, next),
            Some(Site::Builtin(_) | Site::ListItem { .. } | Site::ListCount { .. }) => {
                return Ok(self.fast_builtin(slot, next));
            }
            Some(Site::Delegate { .. }) => return self.fast_delegate(slot, next),
            Some(Site::Never) | None => return Ok(false),
            Some(_) => None,
        };
        let callee = match linked {
            Some(callee) => callee,
            None => match self.link_call(slot, site, virt) {
                Some(callee) => callee,
                None => return Ok(false),
            },
        };
        let f = self.frames.last().expect("calling frame");
        let Some(first) = f.stack.len().checked_sub(callee.argc) else { return Ok(false) };
        if callee.object_this && !matches!(f.stack.get(first), Some(Value::Object(_)))
            || callee.byref_this && !matches!(f.stack.get(first), Some(Value::ByRef(_)))
            || self.frames.len() >= self.config.max_frames
        {
            return Ok(false);
        }
        let cost = match &callee.action {
            Action::Frame(method) => {
                let returns = method.code.returns;
                self.enter(method, first, None, CallContinuation::ReturnValue(returns), next)?;
                return Ok(true);
            }
            Action::Host { callback, method, returns } => {
                self.host_call(callback, method, *returns, first, next)?;
                return Ok(true);
            }
            Action::Nop => {
                self.frames.last_mut().expect("calling frame").stack.truncate(first);
                1
            }
            Action::Const(v) => {
                let f = self.frames.last_mut().expect("calling frame");
                if first >= usize::from(f.code.body.max_stack) {
                    return Ok(false);
                }
                f.stack.truncate(first);
                f.stack.push(v.clone());
                2
            }
            Action::Get(field, index) => {
                let Runtime { frames, domain, .. } = &mut *self;
                let Some(domain) = domain.as_ref() else { return Ok(false) };
                let fields = match &frames.last().expect("calling frame").stack[first] {
                    Value::Object(o) => match domain.heap.get(*o)? {
                        ObjectData::Instance { fields, .. } => fields,
                        _ => return Ok(false),
                    },
                    Value::ByRef(r) => match struct_at(frames, &domain.heap, r) {
                        Some(s) => &s.fields,
                        None => return Ok(false),
                    },
                    _ => return Ok(false),
                };
                let Some((_, value)) = fields.get_hinted(*index as usize, field) else { return Ok(false) };
                let value = copy(value);
                frames.last_mut().expect("calling frame").stack[first] = value;
                3
            }
            Action::Set(field, index, store) => {
                let Runtime { frames, domain, .. } = &mut *self;
                let Some(domain) = domain.as_mut() else { return Ok(false) };
                let f = frames.last_mut().expect("calling frame");
                let (Value::Object(o), value) = (&f.stack[first], &f.stack[first + 1]) else { return Ok(false) };
                let o = *o;
                if domain.heap.payload_limited() || !store.accepts(value) || !storable(&domain.heap, value)
                    || !matches!(domain.heap.get(o)?, ObjectData::Instance { fields, .. } if fields.get_hinted(*index as usize, field).is_some())
                {
                    return Ok(false);
                }
                let value = store.commit(f.stack.pop().expect("checked value"));
                f.stack.pop();
                if let ObjectData::Instance { fields, .. } = domain.heap.get_mut(o)?
                    && let Some(to) = fields.get_hinted_mut(*index as usize, field)
                {
                    *to = value;
                }
                4
            }
        };
        self.steps = self.steps.saturating_add(cost);
        let f = self.frames.last_mut().expect("calling frame");
        f.last_pc = f.pc;
        f.pc = next as usize;
        Ok(true)
    }

    /// Call a host binding with the caller's stack from `first` on.
    fn host_call(
        &mut self, callback: &PreparedHost, method: &MethodHandle, returns: bool, first: usize, next: u32,
    ) -> VmResult<()> {
        let mut args = self.pooled_values();
        let caller = self.frames.last_mut().expect("calling frame");
        args.extend(caller.stack.drain(first..));
        caller.pc = next as usize;
        caller.continuation = Some(CallContinuation::ReturnValue(returns));
        // Host code may re-enter managed execution and collect; the popped
        // arguments stay rooted for the whole call.
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::MethodPtr(method.clone().into()));
        self.transient_roots.extend(args.iter().cloned());
        let result = callback.invoke(self, &mut args);
        self.transient_roots.truncate(mark);
        self.recycle_values(args);
        let caller = self.frames.last_mut().ok_or_else(|| invalid("missing managed caller"))?;
        caller.continuation = None;
        let value = result?;
        if returns {
            let value = value.ok_or_else(|| invalid("nonvoid method returned no value"))?;
            if caller.stack.len() >= usize::from(caller.code.body.max_stack) {
                return Err(invalid("method exceeds declared maxstack").into());
            }
            caller.stack.push(value);
        }
        Ok(())
    }

    fn fast_math(&mut self, slot: usize, next: u32) -> VmResult<bool> {
        let Some(Site::Math { method, key, argc }) = self.sites.get(slot) else { return Ok(false) };
        let (method, key, argc) = (method.clone(), key.clone(), *argc);
        let f = self.frames.last().expect("calling frame");
        let Some(first) = f.stack.len().checked_sub(argc) else { return Ok(false) };
        let mut args = [const { Value::Null }; 2];
        for (to, from) in args.iter_mut().zip(&f.stack[first..]) {
            *to = copy(from);
        }
        let value = self.math_call(&method, &args[..argc], &key)?
            .ok_or_else(|| invalid("nonvoid method returned no value"))?;
        let f = self.frames.last_mut().expect("calling frame");
        f.stack.truncate(first);
        f.stack.push(value);
        f.pc = next as usize;
        Ok(true)
    }

    /// Push a frame of `method` whose arguments are `receiver` and the
    /// caller's stack from `first` on.
    fn enter(
        &mut self,
        method: &PreparedMethod,
        first: usize,
        receiver: Option<Value>,
        continuation: CallContinuation,
        next: u32,
    ) -> VmResult<()> {
        let id = self.next_frame;
        self.next_frame = id
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("frame id exhausted".into()))?;
        let mut args = self.pooled_values();
        let mut locals = if method.locals.is_empty() { Vec::new() } else { self.pooled_values() };
        locals.extend(method.locals.iter().map(copy));
        let mut stack = self.pooled_values();
        stack.reserve(usize::from(method.body.max_stack));
        let profile = self.profile_mark();
        let caller = self.frames.last_mut().expect("calling frame");
        args.extend(receiver);
        args.extend(caller.stack.drain(first..));
        caller.last_pc = caller.pc;
        caller.pc = next as usize;
        caller.continuation = Some(continuation);
        self.frames.push(Frame {
            id,
            code: method.code.clone(),
            pc: 0,
            last_pc: 0,
            args,
            optional_types: Box::default(),
            locals,
            stack,
            exception: None,
            prefixes: Prefixes::default(),
            continuation: None,
            profile,
        });
        Ok(())
    }

    /// Can `method` be entered by `enter`, now and at every later call?
    /// `None` when that is not known yet.
    fn enterable(&self, method: &PreparedMethod, argc: usize) -> Option<bool> {
        if !self.method_init_satisfied(&method.owner) {
            return None;
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if matches!(method.leaf.as_deref(), Some(leaf_jit::Kernel::Llvm(_))) {
            return Some(false);
        }
        // A folded constructor plan takes precedence over running the body.
        if self.game_host && argc == 1 && method.trivial.is_none()
            && !self.config.gc_stress && self.method_profile.is_none()
        {
            match method.initializer.get() {
                None => return None,
                Some(Some(_)) => return Some(false),
                Some(None) => {}
            }
        }
        Some(method.definition.signature.calling_convention != 5)
    }

    /// Members of the intrinsic core library recognized by `builtin_site`.
    fn fast_builtin(&mut self, slot: usize, next: u32) -> bool {
        let Runtime { frames, domain, .. } = &mut *self;
        let Some(domain) = domain.as_ref() else { return false };
        let f = frames.last_mut().expect("calling frame");
        let n = f.stack.len();
        let receiver = |depth: usize| match n.checked_sub(depth).map(|i| &f.stack[i]) {
            Some(Value::Object(o)) => domain.heap.get(*o).ok(),
            _ => None,
        };
        // The backing array and logical size of an exact List<T>.
        let list = |depth: usize, list: &TypeHandle, data: &FieldHandle, count: &FieldHandle| {
            let ObjectData::Instance { ty, fields } = receiver(depth)? else { return None };
            if ty != list {
                return None;
            }
            let (Some(Value::Object(data)), Some(Value::I32(size))) = (fields.get(data), fields.get(count)) else {
                return None;
            };
            let ObjectData::Array { elements, .. } = domain.heap.get(*data).ok()? else { return None };
            let size = usize::try_from(*size).ok().filter(|size| *size <= elements.len())?;
            Some((elements, size))
        };
        match &domain.sites[slot] {
            Site::Builtin(Builtin::ObjectInit) => {
                if !matches!(receiver(1), Some(ObjectData::Instance { .. })) {
                    return false;
                }
                f.stack.pop();
            }
            Site::Builtin(Builtin::StringLength) => {
                let Some(ObjectData::String(text)) = receiver(1) else { return false };
                let Ok(length) = i32::try_from(text.len()) else { return false };
                f.stack[n - 1] = Value::I32(length);
            }
            Site::Builtin(Builtin::StringChar) => {
                let (Some(ObjectData::String(text)), Some(Value::I32(index))) = (receiver(2), f.stack.last()) else {
                    return false;
                };
                let Some(unit) = usize::try_from(*index).ok().and_then(|i| text.get(i)) else { return false };
                let unit = Value::I32(i32::from(*unit));
                f.stack.pop();
                f.stack[n - 2] = unit;
            }
            Site::Builtin(Builtin::StringEmpty) => {
                let empty = match (f.stack.last(), receiver(1)) {
                    (Some(Value::Null), _) => true,
                    (_, Some(ObjectData::String(text))) => text.is_empty(),
                    _ => return false,
                };
                f.stack[n - 1] = Value::I32(i32::from(empty));
            }
            Site::Builtin(op @ (Builtin::StringEqual { .. } | Builtin::ObjectEquals)) => {
                if n < 2 {
                    return false;
                }
                let instance = matches!(op, Builtin::ObjectEquals);
                let equal = match (&f.stack[n - 2], &f.stack[n - 1], receiver(2), receiver(1)) {
                    (Value::Null, _, ..) if instance => return false,
                    (Value::Null, Value::Null, ..) => true,
                    (Value::Null, _, _, Some(ObjectData::String(_))) => false,
                    (_, Value::Null, Some(ObjectData::String(_)), _) => false,
                    (_, _, Some(ObjectData::String(a)), Some(ObjectData::String(b))) => a == b,
                    // Boxed integers and enums of one type.
                    (_, _, Some(ObjectData::Boxed { ty: a, value: x }), Some(ObjectData::Boxed { ty: b, value: y }))
                        if instance && a == b => match (x, y) {
                            (Value::I32(x), Value::I32(y)) => x == y,
                            _ => return false,
                        },
                    _ => return false,
                };
                let negate = matches!(op, Builtin::StringEqual { negate: true });
                f.stack.pop();
                f.stack[n - 2] = Value::I32(i32::from(equal != negate));
            }
            Site::Builtin(Builtin::PointerEqual { negate }) => {
                let [.., Value::NativeInt(a), Value::NativeInt(b)] = f.stack.as_slice() else { return false };
                let equal = (a == b) != *negate;
                f.stack.pop();
                f.stack[n - 2] = Value::I32(i32::from(equal));
            }
            Site::ListCount { list: ty, data, count } => {
                let Some((_, size)) = list(1, ty, data, count) else { return false };
                f.stack[n - 1] = Value::I32(size as i32);
            }
            Site::ListItem { list: ty, data, count } => {
                let Some((elements, size)) = list(2, ty, data, count) else { return false };
                let Value::I32(index) = &f.stack[n - 1] else { return false };
                let Some(value) = usize::try_from(*index).ok().filter(|i| *i < size).and_then(|i| elements.get(i)) else {
                    return false;
                };
                f.stack.pop();
                f.stack[n - 2] = value;
            }
            _ => return false,
        }
        f.last_pc = f.pc;
        f.pc = next as usize;
        true
    }

    fn fast_delegate(&mut self, slot: usize, next: u32) -> VmResult<bool> {
        if self.frames.len() >= self.config.max_frames {
            return Ok(false);
        }
        let Some(Site::Delegate { argc, seen }) = self.sites.get(slot) else { return Ok(false) };
        let f = self.frames.last().expect("calling frame");
        let Some(first) = f.stack.len().checked_sub(*argc) else { return Ok(false) };
        let Value::Object(object) = &f.stack[first] else { return Ok(false) };
        let ObjectData::Delegate { invocations, .. } = self.heap.get(*object)? else { return Ok(false) };
        let [invocation] = invocations.as_slice() else { return Ok(false) };
        let argc = *argc;
        let method = match seen {
            Some((known, method)) if *known == invocation.method => method.clone(),
            _ => {
                let handle = invocation.method.clone();
                if handle.assembly == usize::MAX || handle.assembly == scalar_il::ASSEMBLY || handle.token >> 24 != 6 {
                    return Ok(false);
                }
                let Some(method) = self.prepared.get(&handle).cloned() else { return Ok(false) };
                if self.enterable(&method, usize::from(method.definition.signature.has_this) + method.definition.signature.params.len()) != Some(true)
                    || method.definition.signature.has_this && self.is_value_type(&method.owner)?
                {
                    return Ok(false);
                }
                if let Some(Site::Delegate { seen, .. }) = self.sites.get_mut(slot) {
                    *seen = Some((handle, method.clone()));
                }
                method
            }
        };
        let Some(ObjectData::Delegate { invocations, .. }) = self.heap.get(match &self.frames.last().expect("calling frame").stack[first] {
            Value::Object(o) => *o,
            _ => return Ok(false),
        }).ok() else { return Ok(false) };
        let sig = &method.definition.signature;
        let target = &invocations[0].target;
        // Closed over an object, or a static method over exactly the
        // arguments. Open instance and closed-over-null forms are resolved
        // by the slow path.
        let receiver = match (target, sig.has_this) {
            (Value::Object(o), _) if sig.params.len() + usize::from(sig.has_this) == argc => {
                self.heap.get(*o)?;
                Some(Value::Object(*o))
            }
            (Value::Null, false) if sig.params.len() + 1 == argc => None,
            _ => return Ok(false),
        };
        // A trivial body keeps its own step accounting.
        if method.trivial.is_some() {
            return Ok(false);
        }
        let returns = method.code.returns;
        // The delegate itself is not an argument.
        self.frames.last_mut().expect("calling frame").stack.remove(first);
        self.enter(&method, first, receiver, CallContinuation::ReturnValue(returns), next)?;
        Ok(true)
    }

    fn fast_new(&mut self, site: u32, next: u32) -> VmResult<bool> {
        let Some(slot) = self.frames.last().map(|f| f.code.site_base + site as usize) else { return Ok(false) };
        let linked = match self.sites.get(slot) {
            Some(Site::New { .. }) => true,
            Some(Site::Never) | None => false,
            Some(_) => self.link_new(slot, site),
        };
        let Some(Site::New { owner, method, params, empty }) = self.sites.get(slot).filter(|_| linked) else {
            return Ok(false);
        };
        let (owner, method, params, empty) = (owner.clone(), method.clone(), *params, *empty);
        let f = self.frames.last().expect("calling frame");
        let Some(first) = f.stack.len().checked_sub(params) else { return Ok(false) };
        if self.frames.len() >= self.config.max_frames || empty && first >= usize::from(f.code.body.max_stack) {
            return Ok(false);
        }
        // Arguments stay on the caller's stack, which roots them.
        let object = self.new_object(&owner)?;
        if empty {
            self.steps = self.steps.saturating_add(1);
            let f = self.frames.last_mut().expect("calling frame");
            f.stack.push(Value::Object(object));
            f.last_pc = f.pc;
            f.pc = next as usize;
        } else {
            self.enter(&method, first, Some(Value::Object(object)), CallContinuation::ConstructReference(object), next)?;
        }
        Ok(true)
    }

    /// Link a constructor the slow path has already run at this site.
    #[cold]
    fn link_new(&mut self, slot: usize, site: u32) -> bool {
        let mut link = || -> Option<Site> {
            let code = &self.frames.last()?.code;
            let token = *code.site_tokens.get(site as usize)?;
            let SiteEntry::Method(target) = self.site_cache.get(&(code.serial, token))? else { return None };
            let CallTarget::Managed(handle) = target else { return Some(Site::Never) };
            let method = self.prepared.get(handle)?.clone();
            let sig = &method.definition.signature;
            let params = sig.params.len();
            if !self.enterable(&method, params + 1)? || !sig.has_this || method.owner.is_builtin()
                || method.code.method.assembly == scalar_il::ASSEMBLY || self.is_value_type(&method.owner).ok()?
            {
                return Some(Site::Never);
            }
            let empty = match &method.trivial {
                None => false,
                Some(Trivial::Nop) if params == 0 => true,
                Some(_) => return Some(Site::Never),
            };
            Some(Site::New { owner: method.owner.clone(), method: method.clone(), params, empty })
        };
        let Some(linked) = link() else { return false };
        let ready = matches!(linked, Site::New { .. });
        self.sites[slot] = linked;
        ready
    }

    /// Recognize a member of the intrinsic core library by its full identity.
    fn builtin_site(&mut self, e: &ExternalMethod) -> Option<Site> {
        let sig = &e.signature;
        if !e.owner.is_builtin() && !self.delegate_type(&e.owner).ok()?
            || e.assembly == usize::MAX || sig.explicit_this
            || sig.calling_convention != 0 || sig.sentinel.is_some() || sig.generic_arity != 0
            || !e.method_args.is_empty()
        {
            return None;
        }
        let key = self.external_key(e).ok()?;
        if self.host_binding(&key).is_some() {
            return None;
        }
        let list = |vm: &Self| {
            let mut list = TypeHandle::builtin(*vm.builtins.get("System.Collections.Generic.List`1")?);
            list.generic_args = e.owner.generic_args.clone();
            let (data, count) = Self::list_fields(&list);
            Some((list, data, count))
        };
        let string = |ty: &TypeSig| *ty == TypeSig::String;
        // Interface calls qualify when their receiver is that exact list.
        Some(match (key.type_name.as_str(), e.name.as_str(), sig.has_this, sig.params.as_slice(), &sig.return_type) {
            ("System.Object", ".ctor", true, [], TypeSig::Void) => Site::Builtin(Builtin::ObjectInit),
            ("System.Object", "Equals", true, [TypeSig::Object], TypeSig::Bool) => Site::Builtin(Builtin::ObjectEquals),
            ("System.String", "get_Length", true, [], TypeSig::I4) => Site::Builtin(Builtin::StringLength),
            ("System.String", "get_Chars", true, [TypeSig::I4], TypeSig::Char) => Site::Builtin(Builtin::StringChar),
            ("System.String", "IsNullOrEmpty", false, [a], TypeSig::Bool) if string(a) => Site::Builtin(Builtin::StringEmpty),
            ("System.String", name @ ("op_Equality" | "op_Inequality"), false, [a, b], TypeSig::Bool) if string(a) && string(b) => {
                Site::Builtin(Builtin::StringEqual { negate: name == "op_Inequality" })
            }
            (owner @ ("System.IntPtr" | "System.UIntPtr"), name @ ("op_Equality" | "op_Inequality"), false, [_, _], TypeSig::Bool)
                if key.parameter_types == [owner, owner] =>
            {
                Site::Builtin(Builtin::PointerEqual { negate: name == "op_Inequality" })
            }
            ("System.Math", "Abs" | "Sqrt" | "Sin" | "Cos" | "Floor" | "Ceiling", false, [a @ (TypeSig::R4 | TypeSig::R8)], b)
            | ("System.Math", "Min" | "Max", false, [a @ (TypeSig::R4 | TypeSig::R8 | TypeSig::I4), _], b)
                if a == b && sig.params.iter().all(|p| p == a) =>
            {
                Site::Math { method: Arc::new(e.clone()), key: key.clone(), argc: sig.params.len() }
            }
            (
                "System.Collections.Generic.List`1" | "System.Collections.Generic.ICollection`1"
                | "System.Collections.Generic.IReadOnlyCollection`1",
                "get_Count", true, [], TypeSig::I4,
            ) => {
                let (list, data, count) = list(self)?;
                Site::ListCount { list, data, count }
            }
            (
                "System.Collections.Generic.List`1" | "System.Collections.Generic.IList`1"
                | "System.Collections.Generic.IReadOnlyList`1",
                "get_Item", true, [TypeSig::I4], TypeSig::Var(0),
            ) => {
                let (list, data, count) = list(self)?;
                Site::ListItem { list, data, count }
            }
            (name, "Invoke", true, params, _) if name != "UnityClr.GameCallback" && self.delegate_type(&e.owner).ok()? => {
                Site::Delegate { argc: params.len() + 1, seen: None }
            }
            _ => return None,
        })
    }

    /// Link a call the slow path has already executed at this site.
    #[cold]
    fn link_call(&mut self, slot: usize, site: u32, virt: bool) -> Option<Arc<Callee>> {
        let code = self.frames.last()?.code.clone();
        let token = *code.site_tokens.get(site as usize)?;
        let SiteEntry::Method(target) = self.site_cache.get(&(code.serial, token))? else { return None };
        let target = target.clone();
        let (argc, dispatched) = match &target {
            CallTarget::Managed(declared) => {
                let definition = self.assembly(declared.assembly).ok()?.method(declared.token).ok()?;
                let sig = &definition.signature;
                (sig.params.len() + usize::from(sig.has_this), virt && definition.flags & 0x40 != 0)
            }
            CallTarget::External(e) => (e.signature.params.len() + usize::from(e.signature.has_this), virt),
        };
        let receiver = if virt { self.stacked_instance_type(argc).cloned() } else { None };
        let guest = receiver.filter(|ty| !ty.is_builtin());
        let resolved = match &target {
            // A guest implementation of an interface or virtual method of the
            // core library is an ordinary dispatched call.
            CallTarget::External(e) if guest.is_none() => {
                if !matches!(self.sites[slot], Site::Virtual { .. }) {
                    // The binding of a frozen reference does not change. The
                    // next execution uses the entry.
                    match self.builtin_site(e) {
                        Some(linked) => self.sites[slot] = linked,
                        None if !virt => self.sites[slot] = Site::Never,
                        None => {}
                    }
                }
                return None;
            }
            _ if dispatched => {
                let ty = guest.clone()?;
                let seen = match self.virtual_sites.get(&(code.serial, token)) {
                    Some((known, resolved)) if *known == ty => Some(resolved),
                    _ => self.virtual_targets.get(&(target.clone(), ty.clone())),
                };
                match seen? {
                    CallTarget::Managed(m) => m.clone(),
                    CallTarget::External(_) => {
                        // `Invoke`, inherited `Object` members and the like.
                        if let CallTarget::External(e) = &target
                            && let Some(linked @ Site::Delegate { .. }) = self.builtin_site(e)
                        {
                            self.sites[slot] = linked;
                        } else {
                            self.remember_virtual(slot, argc, ty, None);
                        }
                        return None;
                    }
                }
            }
            CallTarget::Managed(declared) => {
                if virt && guest.is_none() {
                    return None;
                }
                declared.clone()
            }
            CallTarget::External(_) => return None,
        };
        let settle = |vm: &mut Self, callee: Option<Arc<Callee>>| {
            if let Some(ty) = guest.clone().filter(|_| dispatched) {
                vm.remember_virtual(slot, argc, ty, callee);
            } else {
                vm.sites[slot] = callee.map_or(Site::Never, Site::Call);
            }
        };
        let (action, owner, has_this) = if let Some(method) = self.prepared.get(&resolved).cloned() {
            let sig = &method.definition.signature;
            if sig.params.len() + usize::from(sig.has_this) != argc {
                return None;
            }
            if !self.enterable(&method, argc)? || matches!(method.trivial, Some(Trivial::SetMany(..))) {
                settle(self, None);
                return None;
            }
            let linked_field = |token: u32| match self.site_cache.get(&(method.serial, token)) {
                Some(SiteEntry::Field(f)) if !f.owner.is_builtin() && f.assembly != scalar_il::ASSEMBLY => {
                    // Predict the position from the receiver at hand.
                    Some((f.clone(), self.stacked_field_position(argc, f), self.domain.as_ref()?.declared_store(f)?))
                }
                _ => None,
            };
            let action = match &method.trivial {
                Some(Trivial::Nop) => Action::Nop,
                Some(Trivial::Const(v)) => Action::Const(v.clone()),
                Some(Trivial::Get(token)) => {
                    let (field, at, _) = linked_field(*token)?;
                    Action::Get(std::sync::Arc::unwrap_or_clone(field), at)
                }
                Some(Trivial::Set(token)) => {
                    let (field, at, store) = linked_field(*token)?;
                    Action::Set(std::sync::Arc::unwrap_or_clone(field), at, store)
                }
                _ => Action::Frame(method.clone()),
            };
            (action, method.owner.clone(), sig.has_this)
        } else {
            let call = self.prepared_calls.get(&resolved)?.clone();
            let sig = &call.definition.signature;
            if sig.params.len() + usize::from(sig.has_this) != argc || !self.method_init_satisfied(&call.owner) {
                return None;
            }
            let PreparedAction::Host(callback) = &call.action else {
                settle(self, None);
                return None;
            };
            let returns = !sig.return_type.is_void();
            (Action::Host { callback: callback.clone(), method: resolved, returns }, call.owner.clone(), sig.has_this)
        };
        let byref_this = has_this && self.is_value_type(&owner).ok()?;
        if virt && byref_this {
            return None;
        }
        let callee = Arc::new(Callee { argc, byref_this, object_this: virt, action });
        settle(self, Some(callee.clone()));
        Some(callee)
    }

    fn remember_virtual(&mut self, slot: usize, argc: usize, ty: TypeHandle, callee: Option<Arc<Callee>>) {
        if let Site::Virtual { seen, .. } = &mut self.sites[slot] {
            if seen.len() >= POLYMORPHIC {
                seen.rotate_right(1);
                seen[0] = (ty, callee);
            } else {
                seen.push((ty, callee));
            }
        } else {
            self.sites[slot] = Site::Virtual { argc, seen: vec![(ty, callee)] };
        }
    }

    fn stacked_field_position(&self, depth: usize, field: &FieldHandle) -> u32 {
        let find = || {
            let stack = &self.frames.last()?.stack;
            match stack.get(stack.len().checked_sub(depth)?)? {
                Value::Object(o) => match self.heap.get(*o).ok()? {
                    ObjectData::Instance { fields, .. } => fields.get_hinted(0, field).map(|(i, _)| i as u32),
                    _ => None,
                },
                _ => None,
            }
        };
        find().unwrap_or(0)
    }

    fn fast_cast(&mut self, site: u32, soft: bool, next: u32) -> VmResult<bool> {
        let Some(f) = self.frames.last() else { return Ok(false) };
        let slot = f.code.site_base + site as usize;
        if !matches!(self.sites.get(slot), Some(Site::Cast { .. })) {
            let Some(&token) = f.code.site_tokens.get(site as usize) else { return Ok(false) };
            let Some(SiteEntry::Type(ty)) = self.site_cache.get(&(f.code.serial, token)) else { return Ok(false) };
            let ty = ty.clone();
            self.sites[slot] = Site::Cast { ty, seen: None };
        }
        let known = match self.frames.last().and_then(|f| f.stack.last()) {
            Some(Value::Null) => Some(true),
            Some(Value::Object(_)) => {
                let Some(actual) = self.stacked_instance_type(1) else { return Ok(false) };
                let Some(Site::Cast { ty, seen }) = self.sites.get(slot) else { return Ok(false) };
                if actual == ty {
                    Some(true)
                } else {
                    seen.as_ref().filter(|(known, _)| known == actual).map(|(_, fits)| *fits)
                }
            }
            _ => return Ok(false),
        };
        let fits = match known {
            Some(fits) => fits,
            None => {
                let actual = self.stacked_instance_type(1).cloned().expect("checked instance");
                let Some(Site::Cast { ty, .. }) = self.sites.get(slot) else { return Ok(false) };
                let ty = ty.clone();
                if self.nullable_inner(&ty)?.is_some() {
                    return Ok(false);
                }
                let fits = self.type_assignable(&actual, &ty)?;
                if let Some(Site::Cast { seen, .. }) = self.sites.get_mut(slot) {
                    *seen = Some((actual, fits));
                }
                fits
            }
        };
        if !fits && !soft {
            return Ok(false);
        }
        let f = self.frames.last_mut().expect("top frame");
        if !fits {
            *f.stack.last_mut().expect("checked value") = Value::Null;
        }
        f.last_pc = f.pc;
        f.pc = next as usize;
        Ok(true)
    }

    /// Link a static field of an initialized type.
    #[cold]
    fn link_static(&mut self, site: u32) -> bool {
        let Some((slot, field)) = self.domain.as_ref().and_then(|d| d.cached_field(&self.frames, site)) else {
            return false;
        };
        if !self.type_initialized(&field.owner) {
            return false;
        }
        self.sites[slot] = match (self.field_is_thread_static(&field), self.declared_store(&field)) {
            (Ok(false), Some(store)) if self.statics.contains_key(&field) => Site::Static { field, store },
            _ => Site::Never,
        };
        matches!(self.sites[slot], Site::Static { .. })
    }

    /// The type operand of `site`, once the slow path resolved it.
    fn linked_type(&self, site: u32) -> Option<(usize, TypeHandle)> {
        let code = &self.frames.last()?.code;
        match self.site_cache.get(&(code.serial, *code.site_tokens.get(site as usize)?))? {
            SiteEntry::Type(ty) => Some((code.site_base + site as usize, ty.clone())),
            _ => None,
        }
    }

    fn typed_object_site(&mut self, site: u32, address: ManagedByRef) -> Result<ManagedByRef> {
        let frame = self.frames.last().expect("running frame");
        let slot = frame.code.site_base + site as usize;
        let ty = if let Site::Type(ty) = &self.sites[slot] {
            ty.clone()
        } else {
            let token = frame.code.site_tokens[site as usize];
            let method = frame.method.clone();
            let ty = self.site_type(frame.code.serial, &method, token)?;
            self.sites[slot] = Site::Type(ty.clone());
            ty
        };
        self.object_address(address, &ty)
    }

    /// Instructions that form, read or write managed addresses, and boxing.
    /// `false` leaves the operands for the slow path.
    fn address_op(&mut self, op: FastOp) -> VmResult<bool> {
        let f = self.frames.last_mut().expect("running frame");
        f.last_pc = f.pc;
        let base = f.code.site_base;
        let n = f.stack.len();
        match op {
            FastOp::LdFldA { site, .. } => {
                let Runtime { frames, domain, .. } = &mut *self;
                let Some(domain) = domain.as_mut() else { return Ok(false) };
                let slot = base + site as usize;
                if !matches!(domain.sites.get(slot), Some(Site::Field { .. })) && !domain.link_field(frames, site) {
                    return Ok(false);
                }
                let Some(Site::Field { field, .. }) = domain.sites.get(slot) else { return Ok(false) };
                let address = match frames.last().and_then(|f| f.stack.last()) {
                    Some(Value::Object(object)) if matches!(domain.heap.get(*object), Ok(ObjectData::Instance { .. })) => {
                        ManagedByRef::Field { object: *object, field: field.clone() }
                    }
                    Some(Value::ByRef(parent)) if struct_at(frames, &domain.heap, parent).is_some() => {
                        ManagedByRef::StructField { parent: Box::new(parent.clone()), field: field.clone() }
                    }
                    _ => return Ok(false),
                };
                frames.last_mut().expect("running frame").stack[n - 1] = Value::ByRef(address);
            }
            FastOp::LdElemA { site, .. } => {
                let slot = base + site as usize;
                if !matches!(self.sites.get(slot), Some(Site::Type(_))) {
                    let Some((_, ty)) = self.linked_type(site) else { return Ok(false) };
                    self.sites[slot] = Site::Type(ty);
                }
                let [.., Value::Object(array), Value::I32(index)] = self.frames.last().expect("running frame").stack.as_slice() else {
                    return Ok(false);
                };
                let (array, Ok(index)) = (*array, usize::try_from(*index)) else { return Ok(false) };
                let Some(Site::Type(ty)) = self.sites.get(slot) else { return Ok(false) };
                if !matches!(self.heap.get(array), Ok(ObjectData::Array { elements, element_type, lengths, lower_bounds })
                    if element_type == ty && index < elements.len() && lengths.len() == 1 && lower_bounds[..] == [0])
                {
                    return Ok(false);
                }
                let f = self.frames.last_mut().expect("running frame");
                f.stack.pop();
                f.stack[n - 2] = Value::ByRef(ManagedByRef::ArrayElement { array, index });
            }
            FastOp::LdInd { .. } | FastOp::LdObj { .. } => {
                let Some(Value::ByRef(address)) = f.stack.last() else { return Ok(false) };
                let address = address.clone();
                let address = match op {
                    FastOp::LdObj { site, .. } => self.typed_object_site(site, address)?,
                    _ => address,
                };
                let value = self.read_byref(&address)?;
                let value = match op {
                    FastOp::LdInd { op: 0x46, .. } => narrow(value, 0x67)?,
                    FastOp::LdInd { op: 0x47, .. } => narrow(value, 0xd2)?,
                    FastOp::LdInd { op: 0x48, .. } => narrow(value, 0x68)?,
                    FastOp::LdInd { op: 0x49, .. } => narrow(value, 0xd1)?,
                    FastOp::LdInd { op: 0x4a | 0x4b, .. } => narrow(value, 0x69)?,
                    FastOp::LdInd { op: 0x4c, .. } => narrow(value, 0x6a)?,
                    FastOp::LdInd { op: 0x4d, .. } => narrow(value, 0xd3)?,
                    FastOp::LdInd { op: 0x4e, .. } => narrow(value, 0x6b)?,
                    FastOp::LdInd { op: 0x4f, .. } => narrow(value, 0x6c)?,
                    _ => value,
                };
                self.frames.last_mut().expect("running frame").stack[n - 1] = value;
            }
            FastOp::StInd { .. } | FastOp::StObj { .. } => {
                if n < 2 || !matches!(f.stack[n - 2], Value::ByRef(_)) {
                    return Ok(false);
                }
                let value = f.stack.pop().expect("checked value");
                let Some(Value::ByRef(address)) = f.stack.pop() else { unreachable!("checked address") };
                match op {
                    FastOp::StInd { op, .. } => self.store_indirect(&address, store_operand(op, value)?)?,
                    FastOp::StObj { site, .. } => {
                        let address = self.typed_object_site(site, address)?;
                        self.write_byref(&address, value)?;
                    }
                    _ => unreachable!(),
                }
            }
            FastOp::InitObj { site, .. } => {
                if !matches!(f.stack.last(), Some(Value::ByRef(_))) {
                    return Ok(false);
                }
                let slot = base + site as usize;
                if !matches!(self.sites.get(slot), Some(Site::Type(_))) {
                    let Some((_, ty)) = self.linked_type(site) else { return Ok(false) };
                    self.sites[slot] = Site::Type(ty);
                }
                let Some(Site::Type(ty)) = self.sites.get(slot) else { return Ok(false) };
                // The shared template of a default the slow path produced.
                let Some(value) = self.default_values.get(ty).cloned() else { return Ok(false) };
                let Some(Value::ByRef(address)) = self.frames.last_mut().expect("running frame").stack.pop() else {
                    unreachable!("checked address")
                };
                self.write_byref(&address, value)?;
            }
            FastOp::Box { site, .. } => {
                let slot = base + site as usize;
                if n == 0 {
                    return Ok(false);
                }
                if !matches!(self.sites.get(slot), Some(Site::Type(_) | Site::Unboxed | Site::Never)) {
                    let Some((_, ty)) = self.linked_type(site) else { return Ok(false) };
                    self.sites[slot] = if self.nullable_inner(&ty)?.is_some() {
                        Site::Never
                    } else if self.is_value_type(&ty)? {
                        Site::Type(ty)
                    } else {
                        Site::Unboxed
                    };
                }
                let ty = match self.sites.get(slot) {
                    Some(Site::Unboxed) => return Ok(true),
                    Some(Site::Type(ty)) => ty.clone(),
                    _ => return Ok(false),
                };
                let value = self.frames.last_mut().expect("running frame").stack.pop().expect("checked value");
                let object = self.heap.allocate(ObjectData::Boxed { ty, value })?;
                self.frames.last_mut().expect("running frame").stack.push(Value::Object(object));
            }
            // A receiver constrained to a reference type is that reference;
            // the call that follows is then an ordinary `callvirt`.
            FastOp::Constrained { site, next } => {
                let slot = base + site as usize;
                if !matches!(self.sites.get(slot), Some(Site::Constrained { .. } | Site::Never)) {
                    let Some((_, ty)) = self.linked_type(site) else { return Ok(false) };
                    let code = self.frames.last().expect("running frame").code.clone();
                    let Some(Ok(token)) = code.body.code.get(next as usize + 1..next as usize + 5).map(<[u8; 4]>::try_from) else {
                        return Ok(false);
                    };
                    let Some(SiteEntry::Method(target)) = self.site_cache.get(&(code.serial, u32::from_le_bytes(token))) else {
                        return Ok(false);
                    };
                    let (params, has_this, _) = self.target_shape(target)?;
                    self.sites[slot] = if has_this && !self.is_value_type(&ty)? {
                        Site::Constrained { argc: params + 1 }
                    } else {
                        Site::Never
                    };
                }
                let Some(Site::Constrained { argc }) = self.sites.get(slot) else { return Ok(false) };
                let f = self.frames.last().expect("running frame");
                let Some(at) = n.checked_sub(*argc) else { return Ok(false) };
                let Value::ByRef(address) = &f.stack[at] else { return Ok(false) };
                let address = address.clone();
                let value = self.read_byref(&address)?;
                self.frames.last_mut().expect("running frame").stack[at] = value;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Execute up to `limit` consecutive instructions of the top frame that
    /// neither call nor return, returning how many ran (an instruction that
    /// fails counts, as in `step`).
    fn fast_batch(&mut self, limit: u64) -> (u64, VmResult<()>) {
        let mut done = 0u64;
        let result = self.fast_batch_inner(limit, &mut done);
        (done, result)
    }

    fn fast_batch_inner(&mut self, limit: u64, done: &mut u64) -> VmResult<()> {
        while *done < limit {
            let Some(op) = self.scalar_run(limit, done)? else { return Ok(()) };
            if let Some((steps, next)) = match op {
                FastOp::LdElemA { steps, next, .. } => Some((u64::from(steps), next)),
                FastOp::LdFldA { next, .. }
                | FastOp::LdInd { next, .. }
                | FastOp::StInd { next, .. }
                | FastOp::LdObj { next, .. }
                | FastOp::StObj { next, .. }
                | FastOp::InitObj { next, .. }
                | FastOp::Box { next, .. }
                | FastOp::Constrained { next, .. } => Some((1, next)),
                _ => None,
            } {
                if steps > limit - *done || !self.address_op(op)? {
                    return Ok(());
                }
                *done += steps;
                self.frames.last_mut().expect("running frame").pc = next as usize;
                continue;
            }
            // An instruction of the object model; the frame borrow ended.
            let Runtime { frames, domain, .. } = &mut *self;
            let Some(domain) = domain.as_mut() else { return Ok(()) };
            let (ok, next) = match op {
                FastOp::LdFld { site, next } => (domain.load_field(frames, site), next),
                FastOp::StFld { site, next, .. } => (domain.store_field(frames, site), next),
                FastOp::LdLen { next } => {
                    let f = frames.last_mut().expect("running frame");
                    let length = match f.stack.last() {
                        Some(Value::Object(o)) => match domain.heap.get(*o) {
                            Ok(ObjectData::Array { elements, .. }) => Some(elements.len()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(n) = length {
                        *f.stack.last_mut().expect("checked array") = Value::NativeInt(n as isize);
                    }
                    (length.is_some(), next)
                }
                FastOp::LdElem { op, next } => (domain.load_element(frames.last_mut().expect("running frame"), op, None)?, next),
                FastOp::StElem { op, next } => (domain.store_element(frames.last_mut().expect("running frame"), op)?, next),
                FastOp::LdElemAny { site, next } => {
                    let f = frames.last_mut().expect("running frame");
                    let slot = f.code.site_base + site as usize;
                    if !matches!(domain.sites.get(slot), Some(Site::Element(_))) {
                        let token = f.code.site_tokens[site as usize];
                        let Some(SiteEntry::Type(ty)) = domain.site_cache.get(&(f.code.serial, token)) else { return Ok(()) };
                        // Small integers and enums reinterpret their storage.
                        if ty.is_builtin() && matches!(ty.token, 2..=7) {
                            domain.sites[slot] = Site::Never;
                            return Ok(());
                        }
                        domain.sites[slot] = Site::Element(ty.clone());
                    }
                    let Some(Site::Element(ty)) = domain.sites.get(slot) else { return Ok(()) };
                    let loaded = domain.load_element(f, 0xa3, Some(ty))?;
                    // An enum element is an integer that may need narrowing.
                    (loaded, next)
                }
                FastOp::LdSFld { site, next } => {
                    let slot = frames.last().map_or(0, |f| f.code.site_base + site as usize);
                    let value = match domain.sites.get(slot) {
                        Some(Site::Static { field, .. }) => domain.statics.get(field).map(copy),
                        Some(Site::Never) => None,
                        _ => {
                            if !self.link_static(site) {
                                return Ok(());
                            }
                            continue;
                        }
                    };
                    let f = frames.last_mut().expect("running frame");
                    let room = f.stack.len() < usize::from(f.code.body.max_stack);
                    match value {
                        Some(v) if room => {
                            f.stack.push(v);
                            (true, next)
                        }
                        _ => (false, next),
                    }
                }
                FastOp::StSFld { site, next } => {
                    let slot = frames.last().map_or(0, |f| f.code.site_base + site as usize);
                    let f = frames.last_mut().expect("running frame");
                    match domain.sites.get(slot) {
                        Some(Site::Static { field, store }) => {
                            let ok = f.stack.last().is_some_and(|v| store.accepts(v));
                            match domain.statics.get_mut(field) {
                                Some(to) if ok => {
                                    *to = store.commit(f.stack.pop().expect("checked value"));
                                    (true, next)
                                }
                                _ => (false, next),
                            }
                        }
                        Some(Site::Never) => (false, next),
                        _ => {
                            if !self.link_static(site) {
                                return Ok(());
                            }
                            continue;
                        }
                    }
                }
                _ => return Ok(()),
            };
            if !ok {
                return Ok(());
            }
            *done += 1;
            let f = self.frames.last_mut().expect("running frame");
            f.last_pc = f.pc;
            f.pc = next as usize;
        }
        Ok(())
    }

    /// Scalar instructions of the top frame. Returns the instruction that
    /// ended the run, unexecuted, or `None` at the limit or a slow one.
    fn scalar_run(&mut self, limit: u64, done: &mut u64) -> VmResult<Option<FastOp>> {
        let Some(f) = self.frames.last_mut() else { return Ok(None) };
        {
            let p = &f.prefixes;
            if p.constrained.is_some() || p.volatile || p.readonly || p.tail {
                return Ok(None);
            }
        }
        let max = usize::from(f.code.body.max_stack);
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let regions = f.code.regions.is_some();
        while *done < limit {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if regions && let Some(steps) = crate::runtime::leaf_jit::Regions::execute(f, limit - *done) {
                *done += steps;
                continue;
            }
            let pc = f.pc;
            let Some(&op) = f.code.fast.get(pc) else { return Ok(None) };
            macro_rules! pop {
                () => {
                    f.stack.pop().ok_or_else(|| invalid("evaluation stack underflow"))?
                };
            }
            macro_rules! push {
                ($v:expr) => {{
                    let v = $v;
                    if f.stack.len() >= max {
                        return Err(invalid("method exceeds declared maxstack").into());
                    }
                    f.stack.push(v);
                }};
            }
            match op {
                FastOp::Slow => return Ok(None),
                FastOp::Binary { op: 0x58 | 0x59, .. } if has_byref_operand(&f.stack) => return Ok(None),
                FastOp::StLoc { index, .. }
                    if matches!(f.stack.last(), Some(Value::ByRef(_)))
                        && pointer_local(&f.body, usize::from(index)) => return Ok(None),
                // Byref-to-native conversion needs the full address model.
                FastOp::Conv { op: 0xd3 | 0xe0, .. }
                    if matches!(f.stack.last(), Some(Value::ByRef(_) | Value::Object(_) | Value::Null)) =>
                {
                    return Ok(None);
                }
                FastOp::LdFld { .. }
                | FastOp::StFld { .. }
                | FastOp::LdSFld { .. }
                | FastOp::StSFld { .. }
                | FastOp::LdLen { .. }
                | FastOp::LdElem { .. }
                | FastOp::StElem { .. }
                | FastOp::LdElemAny { .. }
                | FastOp::Cast { .. }
                | FastOp::Call { .. }
                | FastOp::New { .. }
                | FastOp::LdFldA { .. }
                | FastOp::LdElemA { .. }
                | FastOp::LdInd { .. }
                | FastOp::StInd { .. }
                | FastOp::LdObj { .. }
                | FastOp::StObj { .. }
                | FastOp::InitObj { .. }
                | FastOp::Box { .. }
                | FastOp::Constrained { .. }
                | FastOp::Ret => return Ok(Some(op)),
                _ => {}
            }
            *done += 1;
            f.last_pc = pc;
            let next = match op {
                FastOp::Nop { next } => next,
                FastOp::LdArg { index, next } => {
                    let v = f.args.get(usize::from(index)).map(copy).ok_or_else(|| invalid("invalid argument index"))?;
                    push!(v);
                    next
                }
                FastOp::StArg { index, next } => {
                    let v = pop!();
                    *f.args.get_mut(usize::from(index)).ok_or_else(|| invalid("invalid argument store"))? = v;
                    next
                }
                FastOp::LdLoc { index, next } => {
                    let v = f.locals.get(usize::from(index)).map(copy).ok_or_else(|| invalid("invalid local index"))?;
                    push!(v);
                    next
                }
                FastOp::StLoc { index, next } => {
                    let v = pop!();
                    *f.locals.get_mut(usize::from(index)).ok_or_else(|| invalid("invalid local index"))? = v;
                    next
                }
                FastOp::LdArgA { index, next } => {
                    let index = usize::from(index);
                    if index >= f.args.len() {
                        return Err(invalid("invalid argument address").into());
                    }
                    push!(Value::ByRef(ManagedByRef::Argument { frame: f.id, index }));
                    next
                }
                FastOp::LdLocA { index, next } => {
                    let index = usize::from(index);
                    if index >= f.locals.len() {
                        return Err(invalid("invalid local address").into());
                    }
                    push!(Value::ByRef(ManagedByRef::Local { frame: f.id, index }));
                    next
                }
                FastOp::LdNull { next } => {
                    push!(Value::Null);
                    next
                }
                FastOp::LdI4 { value, next } => {
                    push!(Value::I32(value));
                    next
                }
                FastOp::LdI8 { value, next } => {
                    push!(Value::I64(value));
                    next
                }
                FastOp::LdR4 { value, next } => {
                    push!(Value::F32(value));
                    next
                }
                FastOp::LdR8 { value, next } => {
                    push!(Value::F64(value));
                    next
                }
                FastOp::Dup { next } => {
                    let v = f.stack.last().map(copy).ok_or_else(|| invalid("dup on empty stack"))?;
                    push!(v);
                    next
                }
                FastOp::Pop { next } => {
                    pop!();
                    next
                }
                FastOp::Br { to } => to,
                FastOp::BrTrue { to, next } => if truthy(&pop!())? { to } else { next },
                FastOp::BrFalse { to, next } => if truthy(&pop!())? { next } else { to },
                FastOp::BrCmp { kind, to, next } => {
                    let [.., x, b] = &f.stack[..] else { return Err(invalid("evaluation stack underflow").into()) };
                    let taken = match branch_taken(kind, x, b) {
                        Ok(taken) => taken,
                        // Pointer comparisons need the full address model.
                        Err(_) if has_byref_operand(&f.stack) => return Ok(None),
                        Err(e) => return Err(e.into()),
                    };
                    f.stack.truncate(f.stack.len() - 2);
                    if taken { to } else { next }
                }
                FastOp::Binary { op, next } => {
                    let b = pop!();
                    let x = f.stack.last_mut().ok_or_else(|| invalid("evaluation stack underflow"))?;
                    *x = match arithmetic(op, x, &b) {
                        Some(v) => v,
                        None => numeric::binary(op, std::mem::replace(x, Value::Null), b)?,
                    };
                    next
                }
                FastOp::Unary { op, next } => {
                    let v = pop!();
                    push!(numeric::unary(op, v)?);
                    next
                }
                FastOp::Conv { op, next } => {
                    let v = pop!();
                    push!(numeric::convert(op, v)?);
                    next
                }
                FastOp::Cmp { op, next } => {
                    let [.., x, b] = &f.stack[..] else { return Err(invalid("evaluation stack underflow").into()) };
                    let result = match numeric::compare(op, x, b) {
                        Ok(result) => result,
                        Err(_) if has_byref_operand(&f.stack) => return Ok(None),
                        Err(e) => return Err(e.into()),
                    };
                    f.stack.truncate(f.stack.len() - 2);
                    push!(Value::I32(i32::from(result)));
                    next
                }
                _ => unreachable!("object-model instruction"),
            };
            f.pc = next as usize;
        }
        Ok(None)
    }
}
