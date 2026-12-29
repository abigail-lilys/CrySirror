// SPDX-License-Identifier: MPL-2.0
//! One bounded compiler queue per CLR domain. Only immutable method bodies and
//! fingerprints cross the worker boundary. The interpreter never waits for it.
use super::{lower, store::Store, *};
use sha2::{Digest, Sha256};
use std::sync::{
    OnceLock,
    atomic::AtomicBool,
    mpsc::{SyncSender, TrySendError, sync_channel},
};

type Hash = [u8; 32];
const HOT: u64 = 64;
// Preserve hot-method capacity for lifted IL and late calls even when the
// eager DLL budget is exhausted. One compiler batch shares one RX mapping.
const HOT_LIMIT: usize = 128;
const EAGER_LIMIT: usize = 2048;
const SHAPES: usize = 512;
const SITES: usize = 32768;
const BATCH: usize = 32;
const CANDIDATES: usize = 8192;

#[derive(Debug)]
pub(in crate::runtime) struct Leaf {
    seen: AtomicU64,
    queued: AtomicBool,
    pub calls: AtomicU64,
    tx: SyncSender<Arc<Job>>,
    job: Arc<Job>,
}

#[derive(Debug)]
struct Job {
    origin: Hash,
    arity: usize,
    body: Arc<MethodBody>,
    typed: Option<typed::Method>,
    signature: Option<MethodSig>,
    result: OnceLock<Option<(store::Entry, bool, u16, usize)>>,
}

impl Leaf {
    // Reading readiness here must not heat a cold method twice. Only
    // interpreter entry counts towards the compilation threshold.
    pub fn ready_steps(&self) -> Option<u16> {
        self.job.result.get()?.as_ref().map(|r| r.2)
    }

    pub fn steps(&self) -> Option<u16> {
        if let Some(result) = self.job.result.get() {
            return result.as_ref().map(|r| r.2);
        }
        if self.queued.load(Ordering::Relaxed) {
            return None;
        }
        let n = self.seen.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(HOT)
            && !self.queued.swap(true, Ordering::Relaxed)
            && let Err(TrySendError::Full(_)) = self.tx.try_send(self.job.clone())
        {
            self.queued.store(false, Ordering::Relaxed);
        }
        None
    }

    pub fn run(&self, args: &[Value]) -> Option<(Value, usize, u16)> {
        if args.len() != self.job.arity {
            return None;
        }
        if let Some(method) = &self.job.typed {
            let a = method.words(args)?;
            let (code, _, _, pc) = self.job.result.get()?.as_ref()?;
            // SAFETY: Typed IR has the four-word input and i64 output ABI.
            // The authenticated entry owns a sealed, validated mapping.
            let f: unsafe extern "C" fn(i32, i32, i32, i32) -> u64 =
                unsafe { std::mem::transmute(code.as_ptr()) };
            let (v, cost) = method.decode(unsafe { f(a[0], a[1], a[2], a[3]) })?;
            self.calls.fetch_add(1, Ordering::Relaxed);
            return Some((v, *pc, cost));
        }
        let mut a = [0; 4];
        for (dst, arg) in a.iter_mut().zip(args) {
            let Value::I32(x) = arg else {
                return None;
            };
            *dst = *x;
        }
        let (v, pc) = self.run_words(a)?;
        Some((Value::I32(v), pc, self.ready_steps()?))
    }

    pub(super) fn run_words(&self, a: [i32; 4]) -> Option<(i32, usize)> {
        if self.job.typed.is_some() {
            return None;
        }
        let (code, _, _, last_pc) = self.job.result.get()?.as_ref()?;
        // SAFETY: Store accepts only authenticated host-compiled, reloc-free
        // integer leaves of this exact C ABI. The mapping lives through the call.
        let f: unsafe extern "C" fn(i32, i32, i32, i32) -> i32 =
            unsafe { std::mem::transmute(code.as_ptr()) };
        self.calls.fetch_add(1, Ordering::Relaxed);
        Some((unsafe { f(a[0], a[1], a[2], a[3]) }, *last_pc))
    }
}

pub(super) struct Tier {
    tx: SyncSender<Arc<Job>>,
    alive: Arc<AtomicBool>,
    modules: HashMap<usize, Hash>,
    eager: bool,
    compile_regions: bool,
    pub(super) regions: HashMap<(usize, u32), Arc<Regions>>,
    shapes: HashMap<Vec<u8>, Arc<Leaf>>,
    sites: usize,
    precompiled: HashMap<(usize, u32), Arc<Kernel>>,
    native: Option<Hash>,
    origins: HashMap<u32, Hash>,
    leaves: Vec<Arc<Kernel>>,
}

impl Tier {
    pub fn open(game_host: bool) -> Option<Self> {
        // Opt-in for every domain.
        let root = super::cache_root(Some(std::env::var_os("CRYSIRROR_CLR_LLVM_CACHE")?))?;
        let eager = game_host
            && std::env::var_os("CRYSIRROR_CLR_LLVM_EAGER").as_deref()
                != Some(std::ffi::OsStr::new("0"));
        let limit = HOT_LIMIT + if eager { EAGER_LIMIT + SHAPES } else { 0 };
        let (tx, rx) = sync_channel::<Arc<Job>>(limit);
        let alive = Arc::new(AtomicBool::new(true));
        let running = alive.clone();
        std::thread::Builder::new()
            .name("clr-llvm".into())
            .spawn(move || {
                let mut store = None;
                let mut available = limit;
                while let Ok(first) = rx.recv() {
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let mut plans = Vec::new();
                    let mut job = Some(first);
                    while let Some(next) = job {
                        if let Some(plan) = next
                            .typed
                            .as_ref()
                            .map(|t| t.plan.clone())
                            .or_else(|| lower::lower(next.arity, &next.body))
                        {
                            plans.push((next, plan));
                        } else {
                            let _ = next.result.set(None);
                        }
                        if plans.len() >= BATCH.min(available) {
                            break;
                        }
                        job = rx.try_recv().ok();
                    }
                    if plans.is_empty() {
                        continue;
                    }
                    if store.is_none() {
                        match Store::open(root.clone()) {
                            Ok(s) => store = Some(s),
                            Err(e) => {
                                eprintln!("CLR LLVM disabled: {e}");
                                break;
                            }
                        }
                    }
                    let requests: Vec<_> = plans
                        .iter()
                        .map(|(job, plan)| {
                            let hash = Sha256::new()
                                .chain_update(job.origin)
                                .chain_update([job.arity as u8])
                                .chain_update(&job.body.code)
                                .finalize()
                                .into();
                            (hash, plan.ir.as_str())
                        })
                        .collect();
                    if !running.load(Ordering::Acquire) {
                        break;
                    }
                    let results = store.as_ref().unwrap().build(&requests);
                    for ((job, plan), result) in plans.into_iter().zip(results) {
                        available -= usize::from(result.is_some());
                        let _ = job
                            .result
                            .set(result.map(|(map, hit)| (map, hit, plan.count, plan.last_pc)));
                    }
                    if available == 0 {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            tx,
            alive,
            modules: Default::default(),
            eager,
            compile_regions: std::env::var_os("CRYSIRROR_CLR_LLVM_REGIONS").as_deref()
                != Some(std::ffi::OsStr::new("0")),
            regions: Default::default(),
            shapes: Default::default(),
            sites: 0,
            precompiled: Default::default(),
            native: None,
            origins: Default::default(),
            leaves: Vec::new(),
        })
    }

    pub fn assembly(&mut self, id: usize, image: &[u8], module: &Assembly) {
        self.modules.insert(id, Sha256::digest(image).into());
        if !self.eager {
            return;
        }
        // Only inspect the admitted image. Do not resolve references, run
        // type initializers or retain the assembly on the compiler thread.
        let generic: HashSet<_> = module.generic_params.iter().map(|p| p.owner).collect();
        let mut eligible = 0;
        let mut queued = 0;
        for method in &module.methods {
            let Some(body) = &method.body else { continue };
            if method.flags & 0x10 == 0
                || generic.contains(&method.owner)
                || generic.contains(&method.token)
                || !(lower::candidate(&method.signature, body)
                    || typed::candidate(&method.signature, body))
            {
                continue;
            }
            let Ok(starts) = interpreter::validate_code(body) else {
                continue;
            };
            if self.precompiled.len() >= EAGER_LIMIT || self.leaves.len() >= CANDIDATES {
                continue;
            }
            let handle = MethodHandle::new(id, method.token);
            let Some(k) =
                self.prepare(&handle, &method.signature, &Arc::new(body.clone()), &starts)
            else {
                continue;
            };
            eligible += 1;
            if let Kernel::Llvm(leaf) = k.as_ref() {
                if self.tx.try_send(leaf.job.clone()).is_ok() {
                    leaf.queued.store(true, Ordering::Relaxed);
                    queued += 1;
                }
                self.precompiled.insert((id, method.token), k);
            }
        }
        let mut partial = 0;
        let initial = self.sites;
        for method in &module.methods {
            let Some(body) = &method.body else { continue };
            if !self.compile_regions || self.sites >= SITES {
                break;
            }
            if self.precompiled.contains_key(&(id, method.token)) {
                continue;
            }
            if let Some(regions) = regions::compile(body, SITES - self.sites, |code, arity| {
                self.shape(code, arity)
            }) {
                self.sites += regions.len();
                partial += 1;
                self.regions.insert((id, method.token), Arc::new(regions));
            }
        }
        if std::env::var_os("CRYSIRROR_CLR_LLVM_REPORT").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            eprintln!(
                "CLR LLVM module={:?} methods={} eligible={eligible} queued={queued} mixed_candidates={partial} sites={} no_native_candidate={}",
                module.name,
                module.methods.len(),
                self.sites - initial,
                module.methods.len() - queued - partial
            );
        }
    }

    pub(super) fn retire(&mut self, retired: &HashSet<usize>) {
        self.regions.retain(|(id, _), _| !retired.contains(id));
        self.sites = self.regions.values().map(|r| r.len()).sum();
        self.modules.retain(|id, _| !retired.contains(id));
    }

    fn shape(&mut self, code: &[u8], arity: usize) -> Option<Arc<Leaf>> {
        if let Some(found) = self.shapes.get(code) {
            return Some(found.clone());
        }
        if self.shapes.len() >= SHAPES {
            return None;
        }
        // Only normalized input positions and arithmetic opcodes go to the
        // compiler. Literal values, field references and IL offsets stay in
        // the admitted module's region map and never enter shared code.
        let body = MethodBody {
            max_stack: 4,
            init_locals: false,
            locals: vec![],
            code: code.to_vec(),
            exception_clauses: vec![],
        };
        let job = Arc::new(Job {
            origin: Sha256::digest(b"crysirror/cil/region/i32/v1").into(),
            body: Arc::new(body),
            typed: None,
            signature: None,
            arity,
            result: OnceLock::new(),
        });
        self.tx.try_send(job.clone()).ok()?;
        let leaf = Arc::new(Leaf {
            seen: AtomicU64::new(0),
            queued: AtomicBool::new(true),
            calls: AtomicU64::new(0),
            tx: self.tx.clone(),
            job,
        });
        self.shapes.insert(code.to_vec(), leaf.clone());
        Some(leaf)
    }

    pub fn native(&mut self, image: &[u8], metadata: &[u8]) {
        self.native = Some(
            Sha256::new()
                .chain_update(Sha256::digest(image))
                .chain_update(Sha256::digest(metadata))
                .finalize()
                .into(),
        );
    }

    pub fn origin(&mut self, handle: &MethodHandle, module: &str, token: u32, rva: u32) {
        if let Some(native) = self.native
            && handle.assembly == scalar_il::ASSEMBLY
        {
            self.origins.insert(
                handle.token,
                Sha256::new()
                    .chain_update(b"il2cpp")
                    .chain_update(native)
                    .chain_update(token.to_le_bytes())
                    .chain_update(rva.to_le_bytes())
                    .chain_update(module.as_bytes())
                    .finalize()
                    .into(),
            );
        }
    }

    pub fn prepare(
        &mut self,
        handle: &MethodHandle,
        sig: &MethodSig,
        body: &Arc<MethodBody>,
        boundaries: &HashSet<usize>,
    ) -> Option<Arc<Kernel>> {
        if !handle.type_args.is_empty() || !handle.method_args.is_empty() {
            return None;
        }
        if let Some(k) = self.precompiled.get(&(handle.assembly, handle.token)) {
            // The same MethodDef may be prepared again after a cache flush.
            // Use the admitted code only if the current body still matches.
            if let Kernel::Llvm(leaf) = k.as_ref()
                && leaf.job.signature.as_ref() == Some(sig)
                && body.exception_clauses.is_empty()
                && leaf.job.arity == sig.params.len()
                && leaf.job.body.code == body.code
                && leaf.job.body.init_locals == body.init_locals
                && leaf.job.body.locals == body.locals
                && leaf.job.body.max_stack == body.max_stack
            {
                return Some(k.clone());
            }
            return None;
        }
        if self.leaves.len() >= CANDIDATES {
            return None;
        }
        let typed = if lower::eligible(sig, body, boundaries) {
            None
        } else {
            Some(typed::compile(sig, body, boundaries)?)
        };
        let origin = if handle.assembly == scalar_il::ASSEMBLY {
            *self.origins.get(&handle.token)?
        } else {
            Sha256::new()
                .chain_update(b"cil")
                .chain_update(self.modules.get(&handle.assembly)?)
                .chain_update(handle.token.to_le_bytes())
                .finalize()
                .into()
        };
        let k = Arc::new(Kernel::Llvm(Leaf {
            seen: AtomicU64::new(0),
            queued: AtomicBool::new(false),
            calls: AtomicU64::new(0),
            tx: self.tx.clone(),
            job: Arc::new(Job {
                origin,
                body: body.clone(),
                typed,
                signature: Some(sig.clone()),
                arity: sig.params.len(),
                result: OnceLock::new(),
            }),
        }));
        self.leaves.push(k.clone());
        Some(k)
    }
}

impl Tier {
    pub fn stats(&self) -> (usize, usize, usize, u64, usize) {
        let (mut compiled, mut hits, mut bytes, mut calls, mut rejected) = (0, 0, 0, 0, 0);
        let mut pages = HashSet::default();
        for k in &self.leaves {
            if let Kernel::Llvm(l) = k.as_ref() {
                match l.job.result.get() {
                    Some(Some((map, hit, _, _))) => {
                        if *hit {
                            hits += 1;
                        } else {
                            compiled += 1;
                        }
                        if pages.insert(Arc::as_ptr(&map.page)) {
                            bytes += map.page.len();
                        }
                        calls += l.calls.load(Ordering::Relaxed);
                    }
                    Some(None) => rejected += 1,
                    None => {}
                }
            }
        }
        (compiled, hits, bytes, calls, rejected)
    }
}

impl Drop for Tier {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        if std::env::var_os("CRYSIRROR_CLR_LLVM_REPORT").as_deref()
            != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        // Leaf and region functions can share an executable page.
        let mut pages = HashSet::default();
        let mut rx_total = 0;
        for l in self
            .shapes
            .values()
            .map(Arc::as_ref)
            .chain(self.leaves.iter().filter_map(|k| match k.as_ref() {
                Kernel::Llvm(l) => Some(l),
                _ => None,
            }))
        {
            if let Some(Some((map, _, _, _))) = l.job.result.get()
                && pages.insert(Arc::as_ptr(&map.page))
            {
                rx_total += map.page.len();
            }
        }
        let mut installed = 0;
        let mut mixed = 0;
        for method in self.regions.values() {
            let n = method.installed();
            installed += n;
            mixed += usize::from(n > 0);
        }
        let region_calls: u64 = self
            .shapes
            .values()
            .map(|l| l.calls.load(Ordering::Relaxed))
            .sum();
        let ready = self
            .shapes
            .values()
            .filter(|l| l.ready_steps().is_some())
            .count();
        let hits = self
            .shapes
            .values()
            .filter(|l| matches!(l.job.result.get(), Some(Some((_, true, _, _)))))
            .count();
        eprintln!(
            "CLR LLVM regions: shapes={} ready={ready} hits={hits} mixed_methods={mixed} sites={installed} calls={region_calls} rx_total_bytes={rx_total}",
            self.shapes.len()
        );
        let (compiled, hits, bytes, calls, rejected) = self.stats();
        eprintln!(
            "CLR LLVM: compiled={compiled} hits={hits} rejected={rejected} rx_bytes={bytes} calls={calls}"
        );
    }
}
