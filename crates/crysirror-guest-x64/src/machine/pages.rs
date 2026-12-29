// SPDX-License-Identifier: MPL-2.0
//! Icicle unmaps virtual ranges but keeps their physical slots. Batch
//! retired data pages so an alias scan is amortized across large releases.
//! No change to the dependency or to the JIT's executed-page ownership.
use super::{Machine, RW};
use icicle_vm::cpu::mem::{
    MemoryMapping, Mmu,
    physical::{Index, Page},
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Retired {
    pending: Vec<Index>,
    free: Vec<Index>,
    zero: Option<Page>,
    reclaimed: u64,
    reused: u64,
}

impl Retired {
    pub(super) fn unmap(&mut self, mem: &mut Mmu, addr: u64, len: u64) {
        let page_size = mem.page_size();
        let before = self.pending.len();
        for (start, n, mapping) in mem.get_mapping().overlapping_iter(addr..=addr + len - 1) {
            let Some(MemoryMapping::Physical(p)) = mapping else {
                continue;
            };
            if n == page_size && start == p.addr && !p.index.is_zero_page() {
                self.pending.push(p.index);
            }
        }
        if !mem.unmap_memory_len(addr, len) {
            self.pending.truncate(before);
            return;
        }
        if self.pending.len() >= 1024 {
            self.collect(mem);
        }
    }

    fn collect(&mut self, mem: &mut Mmu) {
        // Index is opaque. Page addresses are stable during this scan,
        // which never grows the physical table. Only compare identities.
        let mut unused = HashMap::with_capacity(self.pending.len());
        for i in self.pending.drain(..) {
            let page = mem.get_physical(i);
            if !page.executed && !page.copy_on_write {
                unused.insert(std::ptr::from_ref(page), i);
            }
        }
        if unused.is_empty() {
            return;
        }
        for (_, _, map) in mem.get_mapping().iter() {
            if let MemoryMapping::Physical(p) = map {
                unused.remove(&std::ptr::from_ref(mem.get_physical(p.index)));
            }
        }
        // Invalidate any cached access before releasing an Rc<PageData>.
        mem.clear_tlb();
        for index in unused.into_values() {
            let page = mem.get_physical_mut(index);
            if self.zero.is_none() {
                page.clear();
                let data = page.data_mut();
                data.data.fill(0);
                data.perm.fill(RW);
                self.zero = Some(page.clone());
            } else if let Some(zero) = &self.zero {
                *page = zero.clone();
            }
            self.free.push(index);
            self.reclaimed += 1;
        }
        if std::env::var_os("CRYSIRROR_GUEST_MEMORY_REPORT").is_some() {
            eprintln!(
                "guest memory: physical_slots={} recycled={} free={} reused={} page_bytes={page_size}",
                mem.total_pages(),
                self.reclaimed,
                self.free.len(),
                self.reused,
                page_size = mem.page_size()
            );
        }
    }
}

impl Machine {
    /// Reuse retired slots for fresh heap buffers only. VirtualAlloc and
    /// sparse file views must remain demand-paged. Heap regions have fresh
    /// virtual addresses, so dangling pointers still fault after release.
    pub(super) fn heap_region(&mut self, size: u64, requested: u64) -> super::Res<u64> {
        if self.retired.free.is_empty() {
            return self.region(size);
        }
        let end = self.region_end(size)?;
        let at = self.next_region;
        let mem = &mut self.vm.cpu.mem;
        let unit = mem.page_size();
        let count = (requested / unit).min(self.retired.free.len() as u64);
        if count == 0
            || mem
                .get_mapping()
                .overlapping_iter(at..=at + size - 1)
                .any(|(_, _, v)| v.is_some())
        {
            return self.region(size);
        }
        for k in 0..count {
            let index = self.retired.free.pop().unwrap();
            // Make backing storage unique *before* exposing a writable
            // guest TLB entry. No two mapped pages may share this buffer.
            let _ = mem.get_physical_mut(index).data_mut();
            if !mem.map_physical(at + k * unit, index) {
                self.retired.free.push(index);
                if k != 0 {
                    self.retired.unmap(mem, at, k * unit);
                }
                return super::bad(format!("cannot map heap page at {at:#x}"));
            }
            self.retired.reused += 1;
        }
        let used = count * unit;
        if used < size
            && let Err(err) = self.map(at + used, size - used)
        {
            self.retired.unmap(&mut self.vm.cpu.mem, at, used);
            return Err(err);
        }
        self.next_region = end;
        self.regions.insert(at, size);
        Ok(at)
    }
}
