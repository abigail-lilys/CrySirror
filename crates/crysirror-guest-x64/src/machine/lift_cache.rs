// SPDX-License-Identifier: MPL-2.0
//! Memoize the instruction-local optimizer, after x64 PC rewriting and
//! before building control flow. Each VM owns its table on its execution
//! thread. Decoding, execute permissions and block validation stay in Icicle.
use icicle_vm::{Vm, cpu::lifter::Optimizer};
use pcode::{Block, Instruction, Op};
use std::hash::{BuildHasher, RandomState};

const SLOTS: usize = 2048;
const MAX_OPS: usize = 32;

#[derive(Default)]
struct Entry {
    input: Vec<Instruction>,
    output: Vec<Instruction>,
}

struct Cache {
    optimizer: Optimizer,
    slots: Vec<Entry>,
    hash: RandomState,
    verify: bool,
    report: bool,
    hits: u64,
    misses: u64,
    bypassed: u64,
}

pub(super) fn install(vm: &mut Vm) {
    if !vm.lifter.settings.optimize || vm.lifter.settings.optimize_block {
        return;
    }
    let mode = std::env::var_os("CRYSIRROR_GUEST_LIFT_CACHE");
    if mode.as_deref() == Some("0".as_ref()) {
        return;
    }
    // Mirror icicle-vm 638508b build_vm and patch_instruction_pointer_access.
    // The builder installs the PC patcher before this final patcher.
    let Some(tmp_pc) = vm.cpu.arch.sleigh.get_varnode("tmp_pc") else {
        return;
    };
    let mut optimizer = Optimizer::new();
    for id in &vm.cpu.arch.temporaries {
        optimizer.mark_as_temporary(*id);
    }
    optimizer.mark_as_temporary(tmp_pc.id);
    let mut cache = Cache::new(optimizer, mode.as_deref() == Some("verify".as_ref()));
    vm.lifter
        .patchers
        .push(Box::new(move |block| cache.optimize(block)));
    // The patcher performs both original passes on every miss. Icicle still
    // recomputes the next temporary after the patcher returns.
    vm.lifter.settings.optimize = false;
}

fn passes(opt: &mut Optimizer, block: &mut Block) {
    opt.const_prop(block);
    opt.dead_store_elimination(block);
}

impl Cache {
    fn new(optimizer: Optimizer, verify: bool) -> Self {
        Self {
            optimizer,
            slots: (0..SLOTS).map(|_| Entry::default()).collect(),
            hash: RandomState::new(),
            verify,
            report: std::env::var_os("CRYSIRROR_GUEST_CACHE_REPORT").is_some(),
            hits: 0,
            misses: 0,
            bypassed: 0,
        }
    }

    fn optimize(&mut self, block: &mut Block) {
        // InstructionMarker is metadata. The optimizer treats it as a
        // temporary barrier, never as an operand. Retain this call's marker.
        // PC reads, RIP-relative targets and return addresses in the body
        // are ordinary operands and must match exactly, including widths.
        let [marker, body @ ..] = block.instructions.as_slice() else {
            return passes(&mut self.optimizer, block);
        };
        if marker.op != Op::InstructionMarker
            || !(1..=MAX_OPS).contains(&body.len())
            || body.iter().any(|i| i.op == Op::InstructionMarker)
        {
            self.bypassed += 1;
            return passes(&mut self.optimizer, block);
        }
        let marker = *marker;
        let slot = &mut self.slots[self.hash.hash_one(body) as usize % SLOTS];
        if slot.input == body {
            self.hits += 1;
            if self.verify {
                passes(&mut self.optimizer, block);
                assert_eq!(block.instructions.first(), Some(&marker));
                assert_eq!(block.instructions[1..], slot.output);
            } else {
                block.instructions.truncate(1);
                block.instructions.extend_from_slice(&slot.output);
            }
            return;
        }
        self.misses += 1;
        slot.input.clear();
        slot.input.extend_from_slice(body);
        passes(&mut self.optimizer, block);
        slot.output.clear();
        if block.instructions.first() == Some(&marker) && block.instructions.len() <= MAX_OPS + 1 {
            slot.output.extend_from_slice(&block.instructions[1..]);
        } else {
            slot.input.clear();
        }
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        if self.report {
            let ops: usize = self
                .slots
                .iter()
                .map(|s| s.input.capacity() + s.output.capacity())
                .sum();
            let bytes = self.slots.capacity() * size_of::<Entry>() + ops * size_of::<Instruction>();
            eprintln!(
                "guest instruction optimizer: hits={} misses={} bypassed={} verified={} table_bytes={bytes}",
                self.hits, self.misses, self.bypassed, self.verify
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcode::VarNode;

    fn add(pc: u64, value: u64) -> Block {
        let mut block = Block::new();
        block.push((Op::InstructionMarker, (pc, 4u64)));
        let dst = VarNode::new(3, 8);
        block.push((dst, Op::IntAdd, dst, value));
        block
    }

    #[test]
    fn reuses_only_the_body_and_retains_the_current_pc() {
        let mut cache = Cache::new(Optimizer::new(), false);
        for (pc, value) in [(100, 4), (104, 4), (108, 8)] {
            let mut reference = add(pc, value);
            let mut actual = add(pc, value);
            passes(&mut Optimizer::new(), &mut reference);
            cache.optimize(&mut actual);
            assert_eq!(actual.instructions, reference.instructions);
            assert_eq!(actual.instructions[0].inputs.first().as_u64(), pc);
        }
        assert_eq!((cache.hits, cache.misses), (1, 2));
    }

    #[test]
    fn collision_cannot_substitute_another_immediate() {
        let mut cache = Cache::new(Optimizer::new(), false);
        let mut a = add(100, 123);
        let mut b = add(104, 124);
        let slot = cache.hash.hash_one(&b.instructions[1..]) as usize % SLOTS;
        cache.slots[slot]
            .input
            .extend_from_slice(&a.instructions[1..]);
        cache.optimize(&mut b);
        assert_eq!(cache.hits, 0);
        passes(&mut Optimizer::new(), &mut a);
        assert_ne!(a.instructions, b.instructions);
        let mut reference = add(104, 124);
        passes(&mut Optimizer::new(), &mut reference);
        assert_eq!(reference.instructions, b.instructions);
    }
}
