//! Opt-in Darwin arm64 experiment for CIL comparison-and-select leaves.
//! Every native tier needs its own environment variable; without one, all
//! methods run in the interpreter.
pub(super) mod baseline;
mod llvm;
mod lower;
mod regions;
mod typed;
pub(super) use regions::Regions;
mod store;
use super::*;
use crate::metadata::TypeSig;
use memmap2::{Mmap, MmapMut};
use std::sync::atomic::{AtomicU64, Ordering};

unsafe extern "C" {
    fn getpagesize() -> std::ffi::c_int;
    fn sys_icache_invalidate(start: *const std::ffi::c_void, len: usize);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Select {
    float: bool,
    condition: u32,
    taken_is_left: bool,
}

impl Select {
    fn detect(sig: &MethodSig, body: &MethodBody) -> Option<Self> {
        let ty = &sig.return_type;
        if sig.has_this
            || sig.explicit_this
            || sig.generic_arity != 0
            || sig.calling_convention != 0
            || sig.sentinel.is_some()
            || sig.params.len() != 2
            || &sig.params[0] != ty
            || &sig.params[1] != ty
            || body.locals.as_slice() != std::slice::from_ref(ty)
            || !body.exception_clauses.is_empty()
            || body.max_stack < 2
        {
            return None;
        }
        let float = match ty {
            TypeSig::R4 => true,
            TypeSig::I4 => false,
            _ => return None,
        };
        // nop; ldarg.0; ldarg.1; conditional branch; load one argument
        // on either edge; stloc.0; branch to ldloc.0; ret.
        // Match all offsets, including the unconditional branches.
        let (condition, taken_is_left) = match body.code.as_slice() {
            [0, 2, 3, op, 3, 3, 0x2b, 1, 2, 0x0a, 0x2b, 0, 6, 0x2a] => (
                match op {
                    0x30 => 12, // bgt.s: GT
                    0x32 => {
                        if float {
                            4
                        } else {
                            11
                        }
                    } // blt.s: MI for ordered floats, LT for signed integers
                    _ => return None,
                },
                true,
            ),
            [
                0,
                2,
                3,
                op,
                6,
                0,
                0,
                0,
                2,
                0x38,
                1,
                0,
                0,
                0,
                3,
                0x0a,
                0x38,
                0,
                0,
                0,
                0,
                6,
                0x2a,
            ] => (
                match op {
                    0x41 => {
                        if float {
                            5
                        } else {
                            2
                        }
                    } // bge.un: PL includes unordered; HS for integers
                    0x43 => {
                        if float {
                            13
                        } else {
                            9
                        }
                    } // ble.un: LE includes unordered; LS for integers
                    _ => return None,
                },
                false,
            ),
            _ => return None,
        };
        Some(Self {
            float,
            condition,
            taken_is_left,
        })
    }
}

#[derive(Debug)]
pub(super) enum Kernel {
    Select(SelectKernel),
    Llvm(llvm::Leaf),
}
#[derive(Debug)]
pub(super) struct SelectKernel {
    shape: Select,
    code: Mmap,
    calls: AtomicU64,
}

impl SelectKernel {
    fn compile(shape: Select) -> std::io::Result<Self> {
        // Eight possible closed shapes per domain, each owns one W^X page.
        let page = unsafe { getpagesize() } as usize;
        let mut writable = MmapMut::map_anon(page)?;
        let mut words = Vec::with_capacity(9);
        if shape.float {
            words.extend([0x1e270000, 0x1e270021, 0x1e212000]); // fmov s0,w0; fmov s1,w1; fcmp s0,s1
        } else {
            words.push(0x6b01001f); // cmp w0,w1
        }
        let cond = shape.condition << 12;
        // Executed CIL instructions before ret: 8 on the taken edge, 9 otherwise.
        words.extend([0x52800102, 0x52800123, 0x1a830042 | cond]);
        // Select integer bits, preserving signed zero and the original NaN payload.
        let args = if shape.taken_is_left {
            0x1a810000
        } else {
            0x1a800020
        };
        words.extend([args | cond, 0xaa028000, 0xd65f03c0]); // csel; orr x0,x0,x2,lsl #32; ret
        for (dst, word) in writable.chunks_exact_mut(4).zip(&words) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        let code = writable.make_exec()?;
        // SAFETY: the mapping is live, page aligned and now immutable/executable.
        unsafe { sys_icache_invalidate(code.as_ptr().cast(), words.len() * 4) };
        Ok(Self {
            shape,
            code,
            calls: AtomicU64::new(0),
        })
    }

    fn run(&self, args: &[Value]) -> Option<(Value, u16)> {
        let (a, b) = match (self.shape.float, args) {
            (true, [Value::F32(a), Value::F32(b)]) => (a.to_bits(), b.to_bits()),
            (false, [Value::I32(a), Value::I32(b)]) => (*a as u32, *b as u32),
            _ => return None,
        };
        // SAFETY: compile emits only a leaf under the Darwin C ABI, two 32-bit
        // inputs, one 64-bit output, caller-saved registers, no memory operands.
        let f: unsafe extern "C" fn(u32, u32) -> u64 =
            unsafe { std::mem::transmute(self.code.as_ptr()) };
        let result = unsafe { f(a, b) };
        self.calls.fetch_add(1, Ordering::Relaxed);
        let value = if self.shape.float {
            Value::F32(f32::from_bits(result as u32))
        } else {
            Value::I32(result as i32)
        };
        Some((value, (result >> 32) as u16))
    }
}

/// The private compiler cache selected by `CRYSIRROR_CLR_LLVM_CACHE`: `0`
/// keeps no cache, `1` or no value selects the per-user location, and an
/// absolute path relocates it. Never fall back to the current directory,
/// which may be a guest installation.
fn cache_root(value: Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    match value {
        Some(value) if value == "0" => None,
        Some(value) if value != "1" => Some(std::path::PathBuf::from(value)),
        _ => Some(std::env::home_dir()?.join("Library/Caches/CrySirror/llvm-v1")),
    }
    .filter(|root| root.is_absolute())
}

pub(super) struct Cache {
    baseline: Option<baseline::Tier>,
    select: bool,
    llvm: Option<llvm::Tier>,
    kernels: Vec<Arc<Kernel>>,
    unavailable: bool,
}

impl Cache {
    pub(super) fn from_env(game_host: bool) -> Option<Self> {
        let select = std::env::var_os("CRYSIRROR_CLR_LEAF_JIT").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        let llvm = llvm::Tier::open(game_host);
        // The baseline compiler does not need clang, its worker, or disk.
        let baseline = baseline::Tier::open(game_host);
        (select || llvm.is_some() || baseline.is_some()).then_some(Self {
            baseline,
            select,
            llvm,
            kernels: Vec::new(),
            unavailable: false,
        })
    }
    pub(super) fn native_tier(&mut self) -> Option<&mut baseline::Tier> {
        self.baseline.as_mut()
    }

    pub(super) fn assembly(&mut self, id: usize, image: &[u8], module: &Assembly) {
        if let Some(tier) = &mut self.llvm {
            tier.assembly(id, image, module);
        }
        if let Some(tier) = &mut self.baseline {
            tier.assembly(id, image, module);
        }
    }
    pub(super) fn regions(&self, method: &MethodHandle) -> Option<Arc<Regions>> {
        self.llvm
            .as_ref()?
            .regions
            .get(&(method.assembly, method.token))
            .cloned()
    }

    pub(super) fn retire(&mut self, retired: &HashSet<usize>) {
        if let Some(tier) = self.llvm.as_mut() {
            tier.retire(retired);
        }
        if let Some(tier) = &mut self.baseline {
            tier.retire(retired);
        }
    }

    pub(super) fn prepare(
        &mut self,
        handle: &MethodHandle,
        sig: &MethodSig,
        body: &Arc<MethodBody>,
        boundaries: &HashSet<usize>,
    ) -> Option<Arc<Kernel>> {
        let Some(shape) = self.select.then(|| Select::detect(sig, body)).flatten() else {
            return self.llvm.as_mut()?.prepare(handle, sig, body, boundaries);
        };
        if let Some(k) = self
            .kernels
            .iter()
            .find(|k| matches!(k.as_ref(),Kernel::Select(s) if s.shape==shape))
        {
            return Some(k.clone());
        }
        if self.unavailable {
            return None;
        }
        match SelectKernel::compile(shape) {
            Ok(k) => {
                let k = Arc::new(Kernel::Select(k));
                self.kernels.push(k.clone());
                Some(k)
            }
            Err(e) => {
                self.unavailable = true;
                eprintln!("CLR leaf JIT unavailable: {e}");
                None
            }
        }
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        if self.select {
            let (mut bytes, mut calls) = (0, 0);
            for k in &self.kernels {
                if let Kernel::Select(s) = k.as_ref() {
                    bytes += s.code.len();
                    calls += s.calls.load(Ordering::Relaxed);
                }
            }
            eprintln!(
                "CLR leaf JIT: {} kernels, {bytes} executable bytes, {calls} calls",
                self.kernels.len()
            );
        }
    }
}

impl Runtime {
    /// Per-domain LLVM counters: fresh installs, disk hits, executable bytes,
    /// native invocations, and rejected compilations. None when disabled.
    pub fn llvm_stats(&self) -> Option<(usize, usize, usize, u64, usize)> {
        Some(self.leaf_jit.as_ref()?.llvm.as_ref()?.stats())
    }

    /// Scope lifted scalar methods to a particular native image and metadata pair.
    pub fn llvm_image(&mut self, native: &[u8], metadata: &[u8]) {
        if let Some(tier) = self.leaf_jit.as_mut().and_then(|c| c.llvm.as_mut()) {
            tier.native(native, metadata);
        }
    }
    /// Bind the original image-local identity before this handle's first call.
    pub fn llvm_origin(&mut self, handle: &MethodHandle, module: &str, token: u32, rva: u32) {
        if let Some(tier) = self.leaf_jit.as_mut().and_then(|c| c.llvm.as_mut()) {
            tier.origin(handle, module, token, rva);
        }
    }

    /// A verified scalar leaf needs no interpreter stack.
    /// Arity, initialization and call depth have already been checked.
    /// Keep the ordinary frame path for scheduling, profiling and traps.
    #[inline]
    pub(super) fn invoke_ready_leaf(
        &mut self,
        leaf: &llvm::Leaf,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let Some(steps) = leaf.ready_steps() else {
            return Ok(None);
        };
        let count = steps + 1; // include ret
        if self.thread_quantum + count >= 128
            || self.config.gc_stress
            || self.method_profile.is_some()
            || self
                .config
                .max_steps
                .is_some_and(|max| max.saturating_sub(self.steps) < u64::from(count))
        {
            return Ok(None);
        }
        let Some((n, _, actual)) = leaf.run(args) else {
            return Ok(None);
        };
        // Neither arguments nor the result contain GC references. There
        // are no allocations, branches, exceptions or calls in this tier.
        self.gc_safepoint()?;
        let count = actual + 1;
        self.thread_quantum += count;
        self.steps += u64::from(count);
        Ok(Some(n))
    }

    pub(super) fn try_leaf_jit(&mut self, id: u64) -> VmResult<()> {
        let remaining = self
            .config
            .max_steps
            .unwrap_or(u64::MAX)
            .saturating_sub(self.steps);
        let f = self.frame(id)?;
        let Some(k) = f.leaf.as_deref() else {
            return Ok(());
        };
        let bound = match k {
            Kernel::Select(_) => 9,
            Kernel::Llvm(l) => {
                let Some(steps) = l.steps() else {
                    return Ok(());
                };
                steps
            }
        };
        if self.thread_quantum + bound >= 127
            || remaining <= u64::from(bound)
            || !f.stack.is_empty()
        {
            return Ok(());
        }
        let (value, count, last_pc, local) = match k {
            Kernel::Select(s) => {
                let Some((value, count)) = s.run(&f.args) else {
                    return Ok(());
                };
                (value, count, f.body.code.len() - 2, true)
            }
            Kernel::Llvm(l) => {
                let Some(value) = l.run(&f.args) else {
                    return Ok(());
                };
                (value.0, value.2, value.1, false)
            }
        };
        // Both kernels are pure. Commit only after the normal GC safepoint,
        // and leave ret (including its budget charge) to the interpreter.
        self.gc_safepoint()?;
        let f = self.frame_mut(id)?;
        if local {
            f.locals[0] = value.clone();
        }
        f.stack.push(value);
        f.pc = f.body.code.len() - 1;
        f.last_pc = last_pc;
        self.thread_quantum += count;
        self.steps += u64::from(count);
        Ok(())
    }
}
