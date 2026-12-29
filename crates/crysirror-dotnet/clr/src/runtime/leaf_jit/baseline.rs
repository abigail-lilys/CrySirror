// SPDX-License-Identifier: MPL-2.0
//! ARM64 and x86-64 baseline compiler. A module has one immutable executable mapping.
//! Each CIL operation becomes a direct selection of a typed CLR helper, and
//! ordinary branches stay in generated code. Calls and EH return to the managed
//! frame scheduler. No managed pointer or process address enters a cache file.
use super::*;
use crate::runtime::interpreter::Step;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use sha2::{Digest, Sha256};
use std::panic::{AssertUnwindSafe, catch_unwind};

const LIMIT: usize = 256 << 20;
// Reserve a bounded part of the existing budget for large installations
// and methods published after module registration.
const DEMAND_LIMIT: usize = 16 << 20;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const ABI: &[u8] = b"CrySirror/arm64-apple-darwin/baseline/v3";
type Handler = extern "C" fn(&mut Context<'_>, u32) -> u32;
macro_rules! families {
    ($($id:literal => $ops:pat),* $(,)?) => {
        const HELPERS: &[Handler] = &[$(operation::<$id>),*];
        fn slot(op:u16) -> Option<u32> {
            // Use a dense, compile-time bounded table, never a guest address.
            const IDS: &[u16] = &[$($id),*];
            let id = match op { $($ops => $id,)* _ => return None };
            Some(IDS.iter().position(|&i| i==id)? as u32)
        }
    }
}
families! {
    0x00 => 0x00 | 0x01,
    0x02 => 0x02..=0x05,
    0x06 => 0x06..=0x09,
    0x0a => 0x0a..=0x0d,
    0x0e => 0x0e..=0x13 | 0xfe09..=0xfe0e,
    0x14 => 0x14,
    0x15 => 0x15..=0x1e,
    0x1f => 0x1f,
    0x20 => 0x20,
    0x21 => 0x21,
    0x22 => 0x22,
    0x23 => 0x23,
    0x25 => 0x25,
    0x26 => 0x26,
    0x28 => 0x28 | 0x6f,
    0x29 => 0x29,
    0x2a => 0x2a,
    0x2b => 0x2b..=0x44,
    0x45 => 0x45,
    0x46 => 0x46..=0x50,
    0x51 => 0x51..=0x57 | 0xdf,
    0x58 => 0x58..=0x64 | 0xd6..=0xdb,
    0x65 => 0x65 | 0x66,
    0x67 => 0x67..=0x6e | 0x76 | 0x82..=0x8b | 0xb3..=0xba | 0xd1..=0xd5 | 0xe0,
    0x70 => 0x70,
    0x71 => 0x71,
    0x72 => 0x72,
    0x73 => 0x73,
    0x74 => 0x74 | 0x75,
    0x79 => 0x79 | 0xa5,
    0x7a => 0x7a,
    0x7b => 0x7b..=0x80,
    0x81 => 0x81,
    0x8c => 0x8c,
    0x8d => 0x8d,
    0x8e => 0x8e,
    0x8f => 0x8f,
    0x90 => 0x90..=0x9a | 0xa3,
    0x9b => 0x9b..=0xa2 | 0xa4,
    0xc2 => 0xc2,
    0xc6 => 0xc6,
    0xc3 => 0xc3,
    0xd0 => 0xd0,
    0xdc => 0xdc,
    0xdd => 0xdd | 0xde,
    0xfe00 => 0xfe00,
    0xfe01 => 0xfe01..=0xfe05,
    0xfe06 => 0xfe06 | 0xfe07,
    0xfe0f => 0xfe0f,
    0xfe11 => 0xfe11,
    0xfe12 => 0xfe12,
    0xfe13 => 0xfe13,
    0xfe14 => 0xfe14,
    0xfe15 => 0xfe15,
    0xfe16 => 0xfe16,
    0xfe17 => 0xfe17 | 0xfe18,
    0xfe1a => 0xfe1a,
    0xfe1c => 0xfe1c,
    0xfe1e => 0xfe1e,
    0xfe1d => 0xfe1d,
}

#[derive(Clone, Copy)]
struct Cell {
    bits: u64,
    pc: u32,
    op: u16,
    slot: u16,
}
struct Method {
    cells: std::ops::Range<usize>,
    end: u32,
    seen: std::sync::atomic::AtomicBool,
}
#[derive(Default)]
struct Plan {
    methods: Vec<Method>,
    cells: Vec<Cell>,
    words: Vec<u32>,
    cases: Vec<i32>,
}
struct Module {
    code: Mmap,
    plan: Plan,
    report: bool,
    entries: AtomicU64,
}
pub(in crate::runtime) struct Entry(Arc<Module>, usize);
struct Context<'a> {
    vm: &'a mut Runtime,
    id: u64,
    cells: &'a [Cell],
    cases: &'a [i32],
    end: u32,
    result: Option<VmResult<Step>>,
    panic: Option<Box<dyn std::any::Any + Send>>,
}

// The optimizer may replace a scalar expression, including inside a generic
// method. End this native run at its continuation rather than executing it twice.
pub(in crate::runtime) const fn scalar_start(family: u16) -> bool {
    matches!(
        family,
        0x02 | 0x06 | 0x0e | 0x15 | 0x1f | 0x20 | 0x58 | 0x65
    )
}

// Common non-allocating operations need no full Step value, handles or
// frame lookup. A failed guard always leaves the stack and counters intact.
#[inline(always)]
fn direct<const FAMILY: u16>(cx: &mut Context<'_>, c: Cell, next: usize) -> Option<()> {
    if !matches!(
        FAMILY,
        0x00 | 0x02
            | 0x06
            | 0x0a
            | 0x0e
            | 0x14
            | 0x15
            | 0x1f
            | 0x20
            | 0x21
            | 0x22
            | 0x23
            | 0x25
            | 0x26
            | 0x7b
    ) {
        return None;
    }
    use interpreter::fast::copy;
    let vm = &mut *cx.vm;
    if vm.thread_quantum >= 127
        || vm.steps >= vm.config.max_steps.unwrap_or(u64::MAX)
        || vm.gc_due()
    {
        return None;
    }
    let frame = vm.frames.last_mut()?;
    let p = &frame.prefixes;
    if frame.id != cx.id
        || frame.pc != c.pc as usize
        || p.constrained.is_some()
        || p.volatile
        || p.readonly
        || p.tail
    {
        return None;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if scalar_start(FAMILY)
        && frame
            .regions
            .as_deref()
            .is_some_and(|r| r.may_start(frame.pc))
    {
        return None;
    }
    let s = &mut frame.stack;
    let op = c.op;
    let max = usize::from(frame.code.body.max_stack);
    match FAMILY {
        0x00 => {}
        0x0a => {
            let slot = frame.locals.get_mut((op - 10) as usize)?;
            *slot = s.pop()?;
        }
        0x26 => {
            s.pop()?;
        }
        0x7b => {
            let domain = vm.domain.as_mut()?;
            let SiteEntry::Field(f) = domain.site_cache.get(&(frame.code.serial, c.bits as u32))? else {
                return None;
            };
            if f.owner.is_builtin() {
                return None;
            }
            if op == 0x7b {
                let top = s.last_mut()?;
                let value = match &*top {
                    Value::Object(o) => match domain.heap.get(*o).ok()? {
                        ObjectData::Instance { fields, .. } => copy(fields.get(f)?),
                        _ => return None,
                    },
                    Value::Struct(v) => copy(v.fields.get(f)?),
                    _ => return None,
                };
                *top = value;
            } else if op == 0x7d && !domain.heap.payload_limited() {
                let [.., Value::Object(o), v] = s.as_slice() else {
                    return None;
                };
                // Floating-point stores need the declared storage precision.
                if !matches!(
                    v,
                    Value::I32(_) | Value::I64(_) | Value::NativeInt(_) | Value::Null
                ) {
                    return None;
                }
                let ObjectData::Instance { fields, .. } = domain.heap.get_mut(*o).ok()? else {
                    return None;
                };
                let dst = fields.get_mut(f)?;
                *dst = s.pop()?;
                s.pop();
            } else {
                return None;
            }
        }
        _ => {
            if s.len() >= max {
                return None;
            }
            let value = match FAMILY {
                0x02 => copy(frame.args.get((op - 2) as usize)?),
                0x06 => copy(frame.locals.get((op - 6) as usize)?),
                0x0e => match op {
                    0x0e | 0xfe09 => copy(frame.args.get(c.bits as usize)?),
                    0x11 | 0xfe0c => copy(frame.locals.get(c.bits as usize)?),
                    _ => return None,
                },
                0x14 => Value::Null,
                0x15 => Value::I32(i32::from(op) - 0x16),
                0x1f => Value::I32(c.bits as i8 as i32),
                0x20 => Value::I32(c.bits as i32),
                0x21 => Value::I64(c.bits as i64),
                0x22 => Value::F32(f32::from_bits(c.bits as u32)),
                0x23 => Value::F64(f64::from_bits(c.bits)),
                0x25 => copy(s.last()?),
                _ => return None,
            };
            s.push(value);
        }
    }
    frame.last_pc = frame.pc;
    frame.pc = next;
    vm.steps += 1;
    vm.thread_quantum += 1;
    Some(())
}

// Helper result: 0 falls through, 1 goes to the encoded branch destination,
// 2 leaves the native frame. Never unwind across a generated frame.
extern "C" fn operation<const FAMILY: u16>(cx: &mut Context<'_>, index: u32) -> u32 {
    // Keep the common path entirely inside the unwind boundary. A direct
    // operation has already advanced pc to next, so no second frame lookup
    // or large Step/Trap return across the boundary is necessary.
    let run = catch_unwind(AssertUnwindSafe(|| {
        let i = index as usize;
        let c = cx.cells[i];
        let next = cx.cells.get(i + 1).map_or(cx.end, |n| n.pc) as usize;
        if direct::<FAMILY>(cx, c, next).is_some() {
            return 0;
        }
        let cases = if FAMILY == 0x45 {
            &cx.cases[c.bits as u32 as usize..(c.bits >> 32) as usize]
        } else {
            &[]
        };
        let step = cx
            .vm
            .instruction::<FAMILY>(cx.id, c.op, next, c.bits, cases);
        if matches!(step, Ok(Step::Continue)) {
            if !(FAMILY == 0x2b || FAMILY == 0x45 || scalar_start(FAMILY))
                || cx
                    .vm
                    .frames
                    .last()
                    .is_some_and(|f| f.id == cx.id && f.pc == next)
            {
                return 0;
            }
            if FAMILY == 0x2b {
                return 1;
            }
        }
        cx.result = Some(step);
        2
    }));
    run.unwrap_or_else(|p| {
        cx.panic = Some(p);
        2
    })
}

#[cfg(target_arch = "x86_64")]
#[path = "x64.rs"]
mod x64;
#[cfg(target_arch = "x86_64")]
use x64::{EXIT, HEADER, size};

// stp fp,lr,[sp,#-32]!; stp x19,x20,[sp,#16]; mov fp,sp;
// mov x19,x0 (context); mov x20,x1 (helpers); br x2 (validated entry).
#[cfg(target_arch = "aarch64")]
const HEADER: [u32; 6] = [
    0xa9be7bfd, 0xa90153f3, 0x910003fd, 0xaa0003f3, 0xaa0103f4, 0xd61f0040,
];
#[cfg(target_arch = "aarch64")]
const EXIT: [u32; 3] = [0xa94153f3, 0xa8c27bfd, 0xd65f03c0];
#[cfg(target_arch = "aarch64")]
fn branch(from: usize, to: usize) -> u32 {
    // Per-method length bounded below to the signed imm26 range.
    0x14000000 | ((to as u32).wrapping_sub(from as u32) & 0x03ffffff)
}
#[cfg(target_arch = "aarch64")]
fn size(i: usize, op: u16) -> usize {
    6 + usize::from(i > 65535) + 3 * usize::from(matches!(op, 0x2b..=0x44))
}
impl Plan {
    fn decode(&mut self, body: &MethodBody, remaining: usize) -> Option<usize> {
        let start = self.cells.len();
        let mut length = 0usize;
        let mut bad = false;
        interpreter::scan_code(body, |pc, op, bytes| {
            if bad {
                return;
            }
            let Some(slot) = slot(op) else {
                bad = true;
                return;
            };
            let i = self.cells.len() - start;
            length += size(i, op);
            if length >= 1 << 25 || length * 4 + (i + 1) * 20 > remaining {
                bad = true;
                return;
            }
            let mut data = [0u8; 8];
            if op == 0x45 {
                data[..4].copy_from_slice(&(self.cases.len() as u32).to_le_bytes());
                for part in bytes[4..].chunks_exact(4) {
                    self.cases
                        .push(i32::from_le_bytes(part.try_into().unwrap()));
                }
                data[4..].copy_from_slice(&(self.cases.len() as u32).to_le_bytes());
            } else {
                data[..bytes.len()].copy_from_slice(bytes);
            }
            self.cells.push(Cell {
                pc: pc as u32,
                op,
                slot: slot as u16,
                bits: u64::from_le_bytes(data),
            });
        })
        .ok()?;
        (!bad && length > 0).then_some(length + EXIT.len())
    }

    fn build<'a>(
        bodies: impl ExactSizeIterator<Item = Option<&'a MethodBody>>,
        limit: usize,
    ) -> Option<(Self, usize)> {
        let mut p = Plan::default();
        let mut used = bodies.len() * std::mem::size_of::<Method>() + HEADER.len() * 4;
        if used > limit {
            return None;
        }
        let mut cursor = HEADER.len();
        for body in bodies {
            let start = p.cells.len();
            let cases = p.cases.len();
            let mut end = 0;
            if let Some(body) = body {
                if body.code.len() <= limit - used
                    && let Some(n) = p.decode(body, limit - used)
                    && used + n * 4 + (p.cells.len() - start) * 20 + (p.cases.len() - cases) * 4
                        <= limit
                {
                    used += n * 4 + (p.cells.len() - start) * 20 + (p.cases.len() - cases) * 4;
                    end = body.code.len() as u32;
                    for (i, c) in p.cells[start..].iter().enumerate() {
                        p.words.push(cursor as u32);
                        cursor += size(i, c.op);
                    }
                    cursor += EXIT.len();
                } else {
                    p.cells.truncate(start);
                    p.cases.truncate(cases);
                }
            }
            p.methods.push(Method {
                cells: start..p.cells.len(),
                end,
                seen: Default::default(),
            });
        }
        p.cells.shrink_to_fit();
        p.words.shrink_to_fit();
        p.methods.shrink_to_fit();
        p.cases.shrink_to_fit();
        Some((p, cursor * 4))
    }

    // Persist the operands and resume map with the code. Never serialize
    // process addresses, class instances, or resolved method/field handles.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn encode(&self, code: &[u8]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(
            8 + self.methods.len() * 4 + self.cells.len() * 14 + self.cases.len() * 4 + code.len(),
        );
        buf.extend((self.cells.len() as u32).to_le_bytes());
        buf.extend((self.cases.len() as u32).to_le_bytes());
        for m in &self.methods {
            buf.extend((m.cells.len() as u32).to_le_bytes());
        }
        for c in &self.cells {
            buf.extend(c.pc.to_le_bytes());
            buf.extend(c.op.to_le_bytes());
            buf.extend(c.bits.to_le_bytes());
        }
        for c in &self.cases {
            buf.extend(c.to_le_bytes());
        }
        buf.extend(code);
        buf
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn restore(module: &Assembly, mut input: &[u8], limit: usize) -> Option<(Self, MmapMut)> {
        fn read<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
            let (a, b) = input.split_at_checked(N)?;
            *input = b;
            a.try_into().ok()
        }
        let n = u32::from_le_bytes(read(&mut input)?) as usize;
        let switches = u32::from_le_bytes(read(&mut input)?) as usize;
        let (counts, mut data) = input.split_at_checked(module.methods.len() * 4)?;
        let bytes = data.len().checked_sub(n * 14 + switches * 4)?;
        if bytes < HEADER.len() * 4
            || bytes % 4 != 0
            || bytes + module.methods.len() * std::mem::size_of::<Method>() + n * 20 + switches * 4
                > limit
        {
            return None;
        }
        let mut p = Self {
            methods: Vec::with_capacity(module.methods.len()),
            cells: Vec::with_capacity(n),
            words: Vec::with_capacity(n),
            cases: Vec::with_capacity(switches),
        };
        let mut cursor = HEADER.len();
        for (m, count) in module.methods.iter().zip(counts.chunks_exact(4)) {
            let len = u32::from_le_bytes(count.try_into().ok()?) as usize;
            let start = p.cells.len();
            if start + len > n {
                return None;
            }
            let mut end = 0;
            if len > 0 {
                let body = m.body.as_ref()?;
                end = u32::try_from(body.code.len()).ok()?;
                let base = cursor;
                let mut last = 0;
                for i in 0..len {
                    let pc = u32::from_le_bytes(read(&mut data)?);
                    let op = u16::from_le_bytes(read(&mut data)?);
                    let bits = u64::from_le_bytes(read(&mut data)?);
                    if pc >= end || (i == 0 && pc != 0) || (i != 0 && pc <= last) {
                        return None;
                    }
                    if op == 0x45
                        && (bits as u32 > (bits >> 32) as u32 || (bits >> 32) as usize > switches)
                    {
                        return None;
                    }
                    p.cells.push(Cell {
                        pc,
                        op,
                        bits,
                        slot: slot(op)? as u16,
                    });
                    p.words.push(cursor as u32);
                    cursor += size(i, op);
                    last = pc;
                }
                if cursor - base >= 1 << 25 {
                    return None;
                }
                cursor += EXIT.len();
            } else if m.body.is_some() {
                // Never let an earlier low-budget run suppress a new compilation.
                return None;
            }
            p.methods.push(Method {
                cells: start..p.cells.len(),
                end,
                seen: Default::default(),
            });
        }
        if p.cells.len() != n || cursor * 4 != bytes {
            return None;
        }
        for _ in 0..switches {
            p.cases.push(i32::from_le_bytes(read(&mut data)?));
        }
        let mut words = data.chunks_exact(4);
        if !p.templates(|w| words.next() == Some(w.to_le_bytes().as_slice()))
            || words.next().is_some()
        {
            return None;
        }
        let mut mem = MmapMut::map_anon(bytes).ok()?;
        mem.copy_from_slice(data);
        Some((p, mem))
    }

    // Stream fixed templates to a cold mapping or verify a cache hit in place.
    // Every bit is checked, even after authentication. Only instruction indices,
    // table indices and intra-method branch displacements vary.
    #[cfg(target_arch = "aarch64")]
    fn templates(&self, mut put: impl FnMut(u32) -> bool) -> bool {
        if !HEADER.into_iter().all(&mut put) {
            return false;
        }
        for m in &self.methods {
            if m.cells.is_empty() {
                continue;
            }
            let cells = &self.cells[m.cells.clone()];
            let offsets = &self.words[m.cells.clone()];
            let last = cells.len() - 1;
            let end = offsets[last] as usize + size(last, cells[last].op);
            for (i, c) in cells.iter().enumerate() {
                let after = offsets[i] as usize + size(i, c.op);
                if !put(0xaa1303e0)
                    || !put(0x52800001 | ((i as u32 & 65535) << 5))
                    || (i > 65535 && !put(0x72a00001 | ((i as u32 >> 16) << 5)))
                    || !put(0xf9400290 | (u32::from(c.slot) << 10))
                    || !put(0xd63f0200)
                {
                    return false;
                }
                if matches!(c.op, 0x2b..=0x44) {
                    let disp = if c.op <= 0x37 {
                        c.bits as i8 as i32
                    } else {
                        c.bits as i32
                    };
                    let pc = cells
                        .get(i + 1)
                        .map_or(m.end, |c| c.pc)
                        .wrapping_add_signed(disp);
                    let Ok(dest) = cells.binary_search_by_key(&pc, |c| c.pc) else {
                        return false;
                    };
                    // cmp w0,#1; b.ne +8; b target
                    if !put(0x7100041f)
                        || !put(0x54000041)
                        || !put(branch(after - 3, offsets[dest] as usize))
                    {
                        return false;
                    }
                }
                // cbz w0,+8; b epilogue
                if !put(0x34000040) || !put(branch(after - 1, end)) {
                    return false;
                }
            }
            if !EXIT.into_iter().all(&mut put) {
                return false;
            }
        }
        true
    }
}

impl Plan {
    fn emit(&self, n: usize) -> Option<MmapMut> {
        let mut mem = MmapMut::map_anon(n).ok()?;
        let mut words = mem.chunks_exact_mut(4);
        if !self.templates(|w| {
            words.next().is_some_and(|b| {
                b.copy_from_slice(&w.to_le_bytes());
                true
            })
        }) || words.next().is_some()
        {
            return None;
        }
        Some(mem)
    }
}

fn executable(mem: MmapMut) -> Option<Mmap> {
    #[cfg(not(all(target_arch = "x86_64", not(target_os = "windows"))))]
    let n = mem.len();
    let code = mem.make_exec().ok()?;
    // Publish the mapping only after instruction-cache synchronisation.
    // SAFETY: the entire RX range belongs to this live anonymous mapping.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    unsafe {
        sys_icache_invalidate(code.as_ptr().cast(), n);
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        target_arch = "aarch64"
    ))]
    unsafe {
        unsafe extern "C" {
            fn __clear_cache(begin: *const u8, end: *const u8);
        }
        __clear_cache(code.as_ptr(), code.as_ptr().add(n));
    }
    #[cfg(target_os = "windows")]
    unsafe {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn FlushInstructionCache(
                process: *mut std::ffi::c_void,
                base: *const u8,
                size: usize,
            ) -> i32;
        }
        if FlushInstructionCache(GetCurrentProcess(), code.as_ptr(), n) == 0 {
            return None;
        }
    }
    Some(code)
}

struct Fragment {
    module: Arc<Module>,
    bytes: usize,
    used: u64,
}

pub(super) struct Tier {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    store: Option<store::Store>,
    modules: HashMap<usize, (Arc<Module>, usize)>,
    used: usize,
    report: bool,
    deferred: HashMap<(usize, u32), Fragment>,
    demand_bytes: usize,
    demand_count: u64,
    demand_calls: u64,
    failures: u64,
    interpreter_entries: u64,
    eager: bool,
}
impl Tier {
    pub(super) fn open(enabled: bool) -> Option<Self> {
        // Opt-in: its per-instruction helpers do not use the interpreter's
        // inline caches, so it is slower on object code.
        if !enabled || std::env::var_os("CRYSIRROR_CLR_BASELINE").is_none_or(|v| v != "1") {
            return None;
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let root = super::cache_root(std::env::var_os("CRYSIRROR_CLR_LLVM_CACHE"));
        Some(Self {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            store: root
                .and_then(|p| store::Store::private_cache(p).ok()),
            modules: Default::default(),
            used: 0,
            report: std::env::var_os("CRYSIRROR_CLR_LLVM_REPORT").is_some_and(|v| v == "1"),
            deferred: Default::default(),
            demand_bytes: 0,
            demand_count: 0,
            demand_calls: 0,
            failures: 0,
            interpreter_entries: 0,
            eager: !std::env::var_os("CRYSIRROR_CLR_LLVM_EAGER").is_some_and(|v| v == "0"),
        })
    }
    pub(super) fn retire(&mut self, retired: &HashSet<usize>) {
        self.deferred.retain(|(id, _), f| {
            if retired.contains(id) {
                self.demand_bytes -= f.bytes;
                return false;
            }
            true
        });
        for id in retired {
            if let Some((_, n)) = self.modules.remove(id) {
                self.used -= n;
            }
        }
    }

    fn install(
        &mut self,
        id: usize,
        image: &[u8],
        module: &Assembly,
    ) -> Option<(usize, usize, bool)> {
        if !self.eager {
            return None;
        }
        let limit = LIMIT - DEMAND_LIMIT - self.used;
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let key = Sha256::new()
            .chain_update(ABI)
            .chain_update(image)
            .finalize()
            .into();
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let cached = self
            .store
            .as_ref()
            .and_then(|s| s.module(&key, limit))
            .and_then(|buf| Plan::restore(module, &buf, limit));
        #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
        let cached: Option<(Plan, MmapMut)> = {
            let _ = image;
            None
        };
        let hit = cached.is_some();
        let (plan, mem) = if let Some(ready) = cached {
            ready
        } else {
            let (plan, n) = Plan::build(module.methods.iter().map(|m| m.body.as_ref()), limit)?;
            if plan.cells.is_empty() {
                return None;
            }
            let mem = plan.emit(n)?;
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if let Some(store) = &mut self.store
                && plan
                    .methods
                    .iter()
                    .zip(&module.methods)
                    .all(|(p, m)| !p.cells.is_empty() || m.body.is_none())
            {
                let _ = store.save_module(&key, &plan.encode(&mem));
            }
            (plan, mem)
        };
        let n = mem.len();
        let count = plan.methods.iter().filter(|m| !m.cells.is_empty()).count();
        let bytes = n
            + plan.methods.capacity() * std::mem::size_of::<Method>()
            + plan.cells.capacity() * std::mem::size_of::<Cell>()
            + plan.words.capacity() * 4
            + plan.cases.capacity() * 4;
        if bytes > limit {
            return None;
        }
        let code = executable(mem)?;
        self.modules.insert(
            id,
            (
                Arc::new(Module {
                    code,
                    plan,
                    report: self.report,
                    entries: AtomicU64::new(0),
                }),
                bytes,
            ),
        );
        self.used += bytes;
        Some((count, n, hit))
    }
    /// Compile the exact validated body on demand. Eviction can only
    /// remove idle mappings. Live generated frames pin their module.
    fn demand(&mut self, key: (usize, u32), body: &MethodBody) -> Option<Entry> {
        self.demand_calls += 1;
        if let Some(f) = self.deferred.get_mut(&key) {
            f.used = self.demand_calls;
            return Some(Entry(f.module.clone(), 0));
        }
        let (plan, n) = Plan::build(std::iter::once(Some(body)), DEMAND_LIMIT)?;
        if plan.cells.is_empty() {
            return None;
        }
        // Include page rounding and per-entry bookkeeping for small functions.
        let bytes = n.next_multiple_of(16384)
            + plan.cells.capacity() * 20
            + plan.cases.capacity() * 4
            + 512;
        while self.demand_bytes + bytes > DEMAND_LIMIT {
            let oldest = *self
                .deferred
                .iter()
                .filter(|(_, f)| Arc::strong_count(&f.module) == 1)
                .min_by_key(|(_, f)| f.used)?
                .0;
            self.demand_bytes -= self.deferred.remove(&oldest)?.bytes;
        }
        let module = Arc::new(Module {
            code: executable(plan.emit(n)?)?,
            plan,
            report: false,
            entries: AtomicU64::new(0),
        });
        self.demand_bytes += bytes;
        self.demand_count += 1;
        self.deferred.insert(
            key,
            Fragment {
                module: module.clone(),
                bytes,
                used: self.demand_calls,
            },
        );
        Some(Entry(module, 0))
    }

    pub(super) fn assembly(&mut self, id: usize, image: &[u8], module: &Assembly) {
        let (compiled, n, hit) = self.install(id, image, module).unwrap_or_default();
        if self.report {
            let bodies = module.methods.iter().filter(|m| m.body.is_some()).count();
            eprintln!(
                "CLR baseline module={:?} methods={} bodies={bodies} compiled={compiled} missing={} code={n} cache_hit={hit} resident_budget_used={}",
                module.name,
                module.methods.len(),
                bodies - compiled,
                self.used
            );
        }
    }
}
impl Drop for Tier {
    fn drop(&mut self) {
        if !self.report {
            return;
        }
        let mut distinct = 0;
        let mut entries = 0;
        for (module, _) in self.modules.values() {
            entries += module.entries.load(Ordering::Relaxed);
            distinct += module
                .plan
                .methods
                .iter()
                .filter(|m| m.seen.load(Ordering::Relaxed))
                .count();
        }
        eprintln!(
            "CLR baseline executed_methods={distinct} entries={entries} demand_compiles={} demand_entries={} demand_bytes={} failed_compilations={} fallback_entries={}",
            self.demand_count, self.demand_calls, self.demand_bytes, self.failures, self.interpreter_entries
        );
    }
}
impl Runtime {
    pub(in crate::runtime) fn note_interpreter_entry(&mut self) {
        if let Some(tier) = self.leaf_jit.as_mut().and_then(|c| c.native_tier()) {
            tier.interpreter_entries += 1;
        }
    }

    pub(in crate::runtime) fn baseline_entry(&mut self, id: u64) -> VmResult<Option<Entry>> {
        let f = self.frame(id)?;
        let (assembly, token) = (f.method.assembly, f.method.token);
        let Some(tier) = self.leaf_jit.as_mut().and_then(|c| c.native_tier()) else {
            return Ok(None);
        };
        if let Some((module, _)) = tier.modules.get(&assembly)
            && let Some(index) = token.checked_sub(0x06000001).map(|t| t as usize)
            && module
                .plan
                .methods
                .get(index)
                .is_some_and(|m| !m.cells.is_empty())
        {
            return Ok(Some(Entry(module.clone(), index)));
        }
        let body = self.frame(id)?.body.clone();
        let tier = self
            .leaf_jit
            .as_mut()
            .and_then(|c| c.native_tier())
            .ok_or_else(|| invalid("lost native tier"))?;
        if let Some(entry) = tier.demand((assembly, token), &body) {
            return Ok(Some(entry));
        }
        tier.failures += 1;
        Err(crate::Error::Unsupported(format!(
            "native CLR entry unavailable for assembly {assembly}, token {token:#010x} ({} of {LIMIT} bytes used)",
            tier.used
        )).into())
    }
}
impl Entry {
    pub(in crate::runtime) fn run(self, vm: &mut Runtime, id: u64) -> VmResult<Step> {
        let module = &self.0;
        let plan = &module.plan;
        let method = &plan.methods[self.1];
        let cells = &plan.cells[method.cells.clone()];
        let pc = vm.frame(id)?.pc;
        let i = if pc == 0 {
            0
        } else {
            cells
                .binary_search_by_key(&pc, |c| c.pc as usize)
                .map_err(|_| invalid("native continuation outside method"))?
        };
        let word = plan.words[method.cells.start + i] as usize;
        let mut cx = Context {
            vm,
            id,
            cells,
            cases: &plan.cases,
            end: method.end,
            result: None,
            panic: None,
        };
        if module.report {
            method.seen.store(true, Ordering::Relaxed);
            module.entries.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: entry and all edges were derived from validated IL boundaries.
        // The shared header preserves callee-saved registers and 16-byte stack
        // alignment. Helpers are selected only from HELPERS. This Arc pins both
        // code and operands during GC, managed reentry and assembly retirement.
        unsafe {
            let enter: unsafe extern "C" fn(*mut Context<'_>, *const Handler, *const u8) =
                std::mem::transmute(module.code.as_ptr());
            enter(
                &mut cx,
                HELPERS.as_ptr(),
                module.code.as_ptr().add(word * 4),
            );
        }
        if let Some(panic) = cx.panic {
            std::panic::resume_unwind(panic);
        }
        cx.result
            .unwrap_or_else(|| Err(invalid("native method fell through without ret").into()))
    }
}
