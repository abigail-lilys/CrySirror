// SPDX-License-Identifier: MPL-2.0
//! Collapse hot, directly connected loops at a VM exit. Guest x64 runs in
//! one ISA mode. No guest calls are replaced and no instructions skipped.
use icicle_vm::cpu::{
    BlockKey,
    lifter::{BlockExit, Target},
};
use icicle_vm::{Vm, VmExit};
use std::collections::{BTreeMap, BTreeSet};

const MAX_ENTRIES: usize = 384;
type Edges = BTreeMap<u64, Vec<u64>>;

#[derive(Default)]
pub(super) struct HotLoops {
    joined: BTreeSet<u64>,
    workers: usize,
}

fn reachable(edges: &Edges, start: u64) -> BTreeSet<u64> {
    let mut found = BTreeSet::new();
    let mut todo = vec![start];
    while let Some(addr) = todo.pop() {
        if found.insert(addr)
            && let Some(next) = edges.get(&addr)
        {
            todo.extend(next);
        }
    }
    found
}

impl HotLoops {
    pub(super) fn new(enabled: bool) -> Self {
        let workers = if enabled && cfg!(any(target_os = "macos", target_os = "linux")) {
            // The foreground CPU already occupies one logical processor.
            let available = std::thread::available_parallelism().map_or(1, usize::from);
            std::env::var("CRYSIRROR_GUEST_JIT_WORKERS")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(available - 1)
                .min(available)
        } else {
            0
        };
        Self {
            workers,
            ..Self::default()
        }
    }

    // Poll at a multiple of Icicle's own interrupt interval. A long-running
    // guest loop need not make an OS call to benefit from tier two. Respect
    // any tighter limit set by the caller. This is not a guest thread yield.
    pub(super) fn run(&mut self, vm: &mut Vm) -> VmExit {
        const QUANTUM: u64 = 4 << 20;
        loop {
            let split =
                self.workers != 0 && vm.icount_limit.saturating_sub(vm.cpu.icount()) > QUANTUM;
            let exit = if split { vm.step(QUANTUM) } else { vm.run() };
            if vm.jit.join_stats().1 != 0 {
                if let Err(error) = vm.jit.publish_joins() {
                    eprintln!("guest JIT background join failed: {error}");
                    vm.jit.sample_dispatches(false);
                }
            }
            if vm.jit.dispatch_samples().len() >= 512 {
                self.update(vm);
            }
            if !split || !matches!(exit, VmExit::InstructionLimit) {
                return exit;
            }
        }
    }

    pub(super) fn entries(&self) -> usize {
        self.joined.len()
    }

    pub(super) fn update(&mut self, vm: &mut Vm) {
        let mut counts = BTreeMap::<_, usize>::new();
        for addr in vm.jit.dispatch_samples().drain(..) {
            *counts.entry(addr).or_default() += 1;
        }
        let isa_mode = vm.cpu.isa_mode() as u64;
        let mut groups = BTreeMap::new();
        for (addr, n) in counts {
            if n < 4 || self.joined.contains(&addr) || !vm.jit.entry_points.contains_key(&addr) {
                continue;
            }
            let Some(group) = vm.code.map.get(&BlockKey {
                vaddr: addr,
                isa_mode,
            }) else {
                continue;
            };
            let blocks = &vm.code.blocks[group.range()];
            if blocks[0].entry == Some(addr)
                && blocks[1..].iter().all(|b| b.entry.is_none())
                && blocks.iter().all(|b| !b.has_breakpoint())
            {
                groups.insert(addr, group);
            }
        }
        let (mut forward, mut reverse) = (Edges::new(), Edges::new());
        for (&addr, group) in &groups {
            let mut visit = |target| {
                if let Target::External(pcode::Value::Const(next, _)) = target
                    && next != addr
                    && groups.contains_key(&next)
                {
                    forward.entry(addr).or_default().push(next);
                    reverse.entry(next).or_default().push(addr);
                }
            };
            for block in &vm.code.blocks[group.range()] {
                match block.exit {
                    BlockExit::Jump { target } => visit(target),
                    BlockExit::Branch {
                        target,
                        fallthrough,
                        ..
                    } => {
                        visit(target);
                        visit(fallthrough);
                    }
                    BlockExit::Call { .. } | BlockExit::Return { .. } => {}
                }
            }
        }
        let mut seen = BTreeSet::new();
        for &addr in forward.keys() {
            if seen.contains(&addr) || !reverse.contains_key(&addr) {
                continue;
            }
            // Only join complete strongly connected components, never a
            // one-way path. This also keeps independent loops disjoint.
            let cycle: Vec<_> = reachable(&forward, addr)
                .intersection(&reachable(&reverse, addr))
                .copied()
                .collect();
            seen.extend(cycle.iter().copied());
            if !(2..=32).contains(&cycle.len()) || self.entries() + cycle.len() > MAX_ENTRIES {
                continue;
            }
            let ids: Vec<_> = cycle.iter().flat_map(|a| groups[a].range()).collect();
            if ids.len() > 64
                || ids
                    .iter()
                    .map(|&id| vm.code.blocks[id].pcode.instructions.len())
                    .sum::<usize>()
                    > 2048
            {
                continue;
            }
            // The original entries remain installed until finalization succeeds.
            let submission = if self.workers != 0 {
                vm.jit.queue_join(&vm.code.blocks, &ids, self.workers)
            } else {
                vm.jit.join_entries(&vm.code.blocks, &ids).map(|_| true)
            };
            match submission {
                Ok(true) => self.joined.extend(cycle),
                Ok(false) => break,
                Err(error) => {
                    eprintln!("guest JIT loop join failed: {error}");
                    vm.jit.sample_dispatches(false);
                    return;
                }
            }
        }
        if self.entries() >= MAX_ENTRIES {
            vm.jit.sample_dispatches(false);
        }
    }
}
