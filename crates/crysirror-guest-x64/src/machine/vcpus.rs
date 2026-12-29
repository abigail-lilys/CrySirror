// SPDX-License-Identifier: MPL-2.0
//! Run independent Win64 threads concurrently without sharing Icicle's
//! non-thread-safe memory, TLB or JIT. A secondary executes a bounded
//! transaction. Validate *every* supplied page against the owner after it
//! runs, then commit in dispatch order. Failed speculation has no effects.
//! Only the owner runs imports and changes kernel/scheduler state.
use super::{Machine, Mapping, RW, Regs, Res, STUBS, STUBS_LEN, ValueSource, Vm, VmExit, perm};
use icicle_vm::cpu::{ExceptionCode, mem::Mmu};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

const RX: u8 = perm::READ | perm::EXEC | perm::INIT | perm::MAP;
const PAGE: usize = 4096;
const PROBE: u64 = 65536;
const SLICE: u64 = 1 << 20;
const MAX_PAGES: usize = 64;
type Bytes = Box<[u8; PAGE]>;

fn base(addr: u64) -> u64 {
    addr & !4095
}
fn stub(addr: u64) -> bool {
    (STUBS..STUBS + STUBS_LEN).contains(&addr)
}

struct Page {
    rights: u8,
    before: Bytes,
    after: Option<Bytes>,
}
fn page(mem: &Mmu, addr: u64) -> Option<(u8, &[u8; PAGE])> {
    let index = mem.get_physical_index(addr)?;
    if index.is_zero_page() {
        return None;
    }
    let p = mem.get_physical(index).data();
    let mask = p.perm[0] & !perm::IN_CODE_CACHE;
    if !matches!(mask, RW | RX)
        || !p.perm.iter().all(|v| v & !perm::IN_CODE_CACHE == mask)
        || (mask == RW && p.perm.iter().any(|v| v & perm::IN_CODE_CACHE != 0))
    {
        return None;
    }
    Some((mask, &p.data))
}
struct Job {
    id: usize,
    regs: Box<Regs>,
    pages: BTreeMap<u64, Page>,
}
struct ResultSet {
    job: Job,
    start: Instant,
    end: Instant,
    instructions: u64,
    fault: Option<u64>,
}
impl Job {
    fn snapshot(m: &Machine, id: usize) -> Option<Self> {
        let t = &m.threads[id];
        let cpu = &m.vm.cpu;
        let pc = t.regs.read_var::<u64>(cpu.arch.reg_pc);
        if stub(pc) {
            return None;
        }
        let mut pages = BTreeMap::new();
        let mut physical = Vec::new();
        let mut addresses = vec![pc, t.regs.read_var::<u64>(m.gpr[4])];
        addresses.extend(t.page_hints.iter().copied());
        // Seed likely pointer arguments. Never fault in arbitrary memory
        // just because a guest register happens to contain an address.
        for r in [1, 2, 8, 9] {
            addresses.push(t.regs.read_var::<u64>(m.gpr[r]));
        }
        for addr in addresses.into_iter().map(base) {
            if stub(addr) || pages.contains_key(&addr) {
                continue;
            }
            let Some((rights, data)) = page(&cpu.mem, addr) else {
                continue;
            };
            let index = cpu.mem.get_physical_index(addr)?;
            if physical.contains(&index) {
                return None;
            }
            physical.push(index);
            pages.insert(
                addr,
                Page {
                    rights,
                    before: Box::new(*data),
                    after: None,
                },
            );
        }
        if pages.get(&base(pc))?.rights != RX {
            return None;
        }
        let mut regs = Box::<Regs>::default();
        regs.restore_from(&t.regs, cpu.arch.sleigh.num_registers());
        Some(Self { id, regs, pages })
    }
    fn valid(&self, mem: &Mmu) -> bool {
        self.pages
            .iter()
            .all(|(&addr, p)| page(mem, addr) == Some((p.rights, &*p.before)))
    }
    fn install(self, m: &mut Machine) -> Res<()> {
        for (addr, p) in self.pages {
            if let Some(data) = p.after {
                m.write(addr, &data[..])?;
            }
        }
        m.threads[self.id]
            .regs
            .restore_from(&self.regs, m.vm.cpu.arch.sleigh.num_registers());
        Ok(())
    }
}

// One local JIT per lane. Translated code is reusable only while all
// executable inputs are present and byte-identical.
#[derive(Default)]
struct Core {
    vm: Option<Vm>,
    code: BTreeMap<u64, Bytes>,
}
impl Core {
    fn execute(&mut self, mut job: Job) -> Option<ResultSet> {
        if !self.code.iter().all(|(addr, bytes)| {
            job.pages
                .get(addr)
                .is_some_and(|p| p.rights == RX && &p.before == bytes)
        }) {
            self.vm = None;
            self.code.clear();
        }
        if self.vm.is_none() {
            let mut vm = Machine::build_cpu(true).ok()?;
            vm.enable_recompilation = false;
            self.vm = Some(vm);
        }
        let vm = self.vm.as_mut()?;
        vm.cpu.reset();
        vm.cpu.pending_exception = None;
        vm.cpu.mem.clear();
        vm.cpu.mem.clear_page_modification_log();
        for (&addr, p) in &job.pages {
            let mem = &mut vm.cpu.mem;
            if !mem.map_memory_len(addr, PAGE as u64, Mapping { perm: RW, value: 0 }) {
                return None;
            }
            mem.write_bytes_large(addr, &p.before[..], perm::WRITE)
                .ok()?;
            if p.rights == RX {
                mem.update_perm(addr, PAGE as u64, RX).ok()?;
                self.code.entry(addr).or_insert_with(|| p.before.clone());
            }
        }
        vm.cpu
            .regs
            .restore_from(&job.regs, vm.cpu.arch.sleigh.num_registers());
        let pc = vm.cpu.read_pc();
        vm.cpu.write_pc(pc);
        let start = Instant::now();
        let exit = vm.step(SLICE);
        let end = Instant::now();
        let instructions = vm.cpu.icount();
        let fault = match exit {
            VmExit::InstructionLimit => None,
            VmExit::UnhandledException((ExceptionCode::ExecViolation, _))
                if stub(vm.cpu.read_pc()) =>
            {
                None
            }
            VmExit::UnhandledException((
                ExceptionCode::ReadUnmapped
                | ExceptionCode::WriteUnmapped
                | ExceptionCode::ExecViolation,
                addr,
            )) => Some(base(addr)),
            _ => return None,
        };
        if fault.is_none() {
            job.regs
                .restore_from(&vm.cpu.regs, vm.cpu.arch.sleigh.num_registers());
            for (&addr, p) in &mut job.pages {
                if p.rights == RW {
                    let (_, data) = page(&vm.cpu.mem, addr)?;
                    if data != &*p.before {
                        p.after = Some(Box::new(*data));
                    }
                }
            }
        }
        Some(ResultSet {
            job,
            start,
            end,
            instructions,
            fault,
        })
    }
}

struct Lane {
    tx: Option<SyncSender<Job>>,
    rx: Receiver<Option<ResultSet>>,
    handle: Option<JoinHandle<()>>,
}
impl Drop for Lane {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.handle.take() {
            let _ = worker.join();
        }
    }
}
impl Lane {
    fn new(i: usize) -> Option<Self> {
        let (tx, jobs) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new()
            .name(format!("win64-cpu-{}", i + 1))
            .stack_size(8 << 20)
            .spawn(move || {
                let mut core = Core::default();
                while let Ok(job) = jobs.recv() {
                    if results.send(core.execute(job)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            tx: Some(tx),
            rx,
            handle: Some(handle),
        })
    }
}

#[derive(Default, Debug)]
pub(crate) struct Stats {
    pub(crate) polls: u64,
    pub(crate) woken: u64,
    pub(crate) issued: u64,
    pub(crate) committed: u64,
    pub(crate) instructions: u64,
    pub(crate) overlaps: u64,
    pub(crate) peak_concurrent: usize,
    pub(crate) aborted: u64,
    pub(crate) conflicts: u64,
}
pub(super) struct Team {
    pub(super) cpus: usize,
    next_poll: u64,
    lanes: Vec<Lane>,
    pub(super) stats: Stats,
}

impl Team {
    pub(super) fn new(jit: bool) -> Self {
        let available = thread::available_parallelism().map_or(1, usize::from);
        let cpus = if jit
            && cfg!(any(
                target_os = "macos",
                target_os = "linux",
                target_os = "windows"
            )) {
            std::env::var("CRYSIRROR_GUEST_CPUS")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(available)
                .clamp(1, available)
        } else {
            1
        };
        Self {
            cpus,
            lanes: vec![],
            next_poll: PROBE,
            stats: Stats::default(),
        }
    }
    fn submit(&mut self, i: usize, job: Job) -> bool {
        if i == self.lanes.len() {
            let Some(lane) = Lane::new(i) else {
                return false;
            };
            self.lanes.push(lane);
        }
        self.lanes[i]
            .tx
            .as_ref()
            .is_some_and(|tx| tx.send(job).is_ok())
    }
}

impl Machine {
    /// Number of schedulable Win64 processors, across all processor groups.
    pub fn cpu_count(&self) -> u32 {
        self.team.cpus as u32
    }
    // Windows x64 represents a group by one pointer-sized mask.
    pub(crate) fn primary_group_mask(&self) -> u64 {
        u64::MAX >> (64 - self.cpu_count().min(64))
    }
    #[cfg(test)]
    pub(crate) fn test_cpus(&mut self, cpus: usize) {
        self.team.cpus = cpus;
    }
    #[cfg(test)]
    pub(crate) fn cpu_stats(&self) -> &Stats {
        &self.team.stats
    }

    fn slice(&mut self, n: u64) -> VmExit {
        self.vm.icount_limit = self.vm.cpu.icount().saturating_add(n);
        let exit = self.hot_loops.run(&mut self.vm);
        self.vm.icount_limit = u64::MAX;
        exit
    }

    fn runnable(&self, id: usize) -> bool {
        let t = &self.threads[id];
        id != self.current && !t.suspended && t.done.is_none() && t.waiting.is_none()
    }

    // A released semaphore or event can make a parked CPU runnable even
    // if the signalling thread never calls Wait or SwitchToThread. Acquire
    // exactly once, on the owner, and persist the return value on rollback.
    fn poll_waiters(&mut self) -> Res<()> {
        self.team.stats.polls += 1;
        for k in 1..self.threads.len() {
            let id = (self.current + k) % self.threads.len();
            let t = &self.threads[id];
            if t.suspended || t.done.is_some() {
                continue;
            }
            let Some((wait, deadline)) = t.waiting.clone() else {
                continue;
            };
            let Some(value) = self.wait_result(id, wait, deadline)? else {
                continue;
            };
            self.threads[id].waiting = None;
            self.threads[id].regs.write_var(self.gpr[0], value);
            self.team.stats.woken += 1;
        }
        Ok(())
    }

    /// Returns (exit, scheduler yield, nanoseconds spent waiting for peers).
    /// A nested callback owns an active guest stack. Keep it on the owner
    /// until the pending import has completed. Explicit debugger limits win.
    pub(super) fn run_cpus(&mut self) -> Res<(VmExit, bool, u128)> {
        if self.team.cpus == 1
            || self.threads.len() < 2
            || self.vm.icount_limit != u64::MAX
            || std::rc::Rc::strong_count(&self.frames) != 2
            || stub(self.vm.cpu.read_pc())
        {
            return Ok((self.hot_loops.run(&mut self.vm), false, 0));
        }
        // Accumulate instructions across imports. Starting a fresh budget
        // on every short API call would starve compute threads indefinitely.
        loop {
            let until = self.team.next_poll.saturating_sub(self.vm.cpu.icount());
            if until != 0 {
                let probe = self.slice(until);
                if !matches!(probe, VmExit::InstructionLimit) {
                    return Ok((probe, false, 0));
                }
            }
            self.poll_waiters()?;
            self.team.next_poll = self.vm.cpu.icount().saturating_add(SLICE);
            if (0..self.threads.len()).any(|id| self.runnable(id)) {
                break;
            }
        }
        let mut launched = 0;
        for k in 1..self.threads.len() {
            let id = (self.current + k) % self.threads.len();
            if self.runnable(id)
                && let Some(job) = Job::snapshot(self, id)
                && self.team.submit(launched, job)
            {
                launched += 1;
                self.team.stats.issued += 1;
                if launched + 1 == self.team.cpus {
                    break;
                }
            }
        }
        let start = Instant::now();
        let exit = self.slice(SLICE);
        let end = Instant::now();
        let mut waited = 0;
        // Only count intervals of successfully committed execution. A CPU
        // count or a spawned OS thread alone does not prove concurrent work.
        let mut edges = vec![(start, 1isize), (end, -1isize)];
        for lane in 0..launched {
            let wait = Instant::now();
            let result = self.team.lanes[lane].rx.recv();
            waited += wait.elapsed().as_nanos();
            let Ok(Some(result)) = result else {
                self.team.stats.aborted += 1;
                continue;
            };
            let id = result.job.id;
            if let Some(addr) = result.fault {
                let hints = &mut self.threads[id].page_hints;
                hints.retain(|v| *v != addr);
                if hints.len() == MAX_PAGES {
                    hints.remove(0);
                }
                hints.push(addr);
                self.team.stats.aborted += 1;
                continue;
            }
            if !result.job.valid(&self.vm.cpu.mem) {
                self.team.stats.conflicts += 1;
                continue;
            }
            result.job.install(self)?;
            let ns = (result.end - result.start).as_nanos();
            self.threads[id].cpu_time.user += ns;
            self.cpu_time.user += ns;
            self.team.stats.committed += 1;
            self.team.stats.instructions += result.instructions;
            edges.extend([(result.start, 1), (result.end, -1)]);
            if result.start < end && result.end > start {
                self.team.stats.overlaps += 1;
            }
        }
        edges.sort_unstable();
        let mut concurrent = 0;
        for (_, change) in edges {
            concurrent += change;
            self.team.stats.peak_concurrent = self
                .team
                .stats
                .peak_concurrent
                .max(concurrent.max(0) as usize);
        }
        let rotate = matches!(exit, VmExit::InstructionLimit);
        Ok((exit, rotate, waited))
    }
}
