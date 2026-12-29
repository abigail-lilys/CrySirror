//! Accounting and collection policy for the actual non-moving managed heap.
//!
//! Bytes are the logical owned payload measured by `budgets`, not CoreCLR
//! object sizes or the Rust allocator's retained capacity. Publication charges
//! are cumulative. The profiler exposes retained allocation charges, while
//! resource limits use a fresh census of the current live objects.
use super::*;
use std::time::Duration;

#[cfg(unity_clr_std_threads)]
type AllocationThread = std::thread::ThreadId;
#[cfg(not(unity_clr_std_threads))]
type AllocationThread = ();

fn allocation_thread() -> AllocationThread {
    #[cfg(unity_clr_std_threads)] { std::thread::current().id() }
    // This target has one execution context and cannot start managed threads.
    #[cfg(not(unity_clr_std_threads))] { () }
}

pub(crate) const LARGE_ALLOCATION_BYTES: u64 = 85_000;
pub(crate) const PRESSURE_COLLECTION_BYTES: u64 = 1 << 20;
/// Payload bytes allocated between automatic collections at most (young
/// generation size by payload).
pub(crate) const ALLOCATION_COLLECTION_BYTES: u64 = 64 << 20;
pub(crate) const MAX_NO_GC_BYTES: u64 = 64 << 20;
const RESERVATION_CHUNK_BYTES: usize = 64 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoGcFailure {
    Collection,
    Allocation,
}

#[derive(Clone, Debug)]
struct NoGcRegion {
    total: u64,
    large: Option<u64>,
    allocated_start: u64,
    large_start: u64,
    live_start: usize,
    failure: Option<NoGcFailure>,
    reservation: Vec<Vec<u8>>,
    reserved_bytes: usize,
}

#[derive(Debug, Default)]
pub(super) struct GcControl {
    allocated_bytes: u64,
    allocated_large_bytes: u64,
    allocated_by_thread: HashMap<AllocationThread, u64>,
    allocated_at_collection: u64,
    memory_pressure: u64,
    pressure_since_collection: u64,
    no_gc: Option<NoGcRegion>,
    pause: Duration,
}

/// Read-only facts about this managed heap's collection policy and accounting.
/// It deliberately does not report process RSS, allocator capacity or CoreCLR
/// segment/generation statistics that this collector does not implement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcControlStats {
    pub allocated_payload_bytes: u64,
    pub allocated_large_payload_bytes: u64,
    pub current_thread_allocated_payload_bytes: u64,
    pub external_memory_pressure_bytes: u64,
    pub no_gc_region_active: bool,
    pub no_gc_region_allocated_bytes: u64,
    /// Real, zero-initialized native headroom retained for the active region.
    /// This is not part of managed occupied-payload accounting.
    pub no_gc_reserved_bytes: usize,
    /// False on targets without an enabled monotonic-clock backend.
    pub collection_pause_available: bool,
    pub total_collection_pause: Duration,
}

impl Heap {
    /// Occupied and reserved managed bytes for frequent profiler queries.
    /// Counts the charge at object allocation, not the changing sizes of
    /// host-side field maps. For a fresh payload census use resource_usage.
    /// Both sweeps promote all survivors, so everything charged since the
    /// last sweep belongs to the nursery. Freed payloads are released but
    /// the slot vector and an active no-GC reservation remain allocated.
    pub fn managed_allocation_bytes(&self) -> (u64, u64) {
        let nursery = self.gc_control.allocated_bytes - self.gc_control.allocated_at_collection;
        let payload = self.generations.old_bytes + nursery;
        let slot = std::mem::size_of::<super::Slot>() as u64;
        // Slot ids retired at generation exhaustion cannot be reused.
        let occupied = self.slots.len() - self.free.len();
        let (headroom, overhead) = self.gc_control.no_gc.as_ref().map_or((0, 0), |r| {
            (r.reserved_bytes, r.reservation.capacity() * std::mem::size_of::<Vec<u8>>())
        });
        let core = payload + overhead as u64;
        (core + occupied as u64 * slot, core + self.slots.capacity() as u64 * slot + headroom as u64)
    }

    /// Enumerate the collector's available storage as (block bytes, count).
    /// The uninitialized tail is contiguous. Recycled handles can only be
    /// taken one at a time, even when their indices happen to be adjacent.
    /// Object payloads handed back to the system allocator are not free
    /// blocks owned by this heap.
    pub fn visit_free_blocks(&self, mut visit: impl FnMut(usize, usize)) {
        let slot = std::mem::size_of::<super::Slot>();
        let tail = self.slots.capacity() - self.slots.len();
        if tail != 0 { visit(slot * tail, 1); }
        if !self.free.is_empty() { visit(slot, self.free.len()); }
        if let Some(region) = &self.gc_control.no_gc {
            for block in &region.reservation {
                if !block.is_empty() { visit(block.len(), 1); }
            }
        }
    }

    pub fn gc_control_stats(&self) -> GcControlStats {
        let region = self.gc_control.no_gc.as_ref();
        GcControlStats {
            allocated_payload_bytes: self.gc_control.allocated_bytes,
            allocated_large_payload_bytes: self.gc_control.allocated_large_bytes,
            current_thread_allocated_payload_bytes: self.gc_control.allocated_by_thread
                .get(&allocation_thread()).copied().unwrap_or(0),
            external_memory_pressure_bytes: self.gc_control.memory_pressure,
            no_gc_region_active: region.is_some_and(|r| r.failure.is_none()),
            no_gc_region_allocated_bytes: region.map(|r|
                self.gc_control.allocated_bytes.saturating_sub(r.allocated_start)).unwrap_or(0),
            no_gc_reserved_bytes: region.map(|r| r.reserved_bytes
                + r.reservation.capacity() * std::mem::size_of::<Vec<u8>>()).unwrap_or(0),
            collection_pause_available: cfg!(unity_clr_std_clocks),
            total_collection_pause: self.gc_control.pause,
        }
    }

    // Reserve counter storage and check arithmetic before any object/free-list
    // mutation. The commit below cannot fail after publication.
    pub(super) fn prepare_gc_allocation(&mut self, data: &ObjectData) -> Result<u64> {
        let bytes = u64::try_from(budgets::object_payload_bytes(data)?)
            .map_err(|_| Error::ResourceLimit("managed allocation charge overflow".into()))?;
        self.gc_control.allocated_bytes.checked_add(bytes)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or_else(|| Error::ResourceLimit("managed lifetime allocation counter exhausted".into()))?;
        let thread = allocation_thread();
        if !self.gc_control.allocated_by_thread.contains_key(&thread) {
            self.gc_control.allocated_by_thread.try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        }
        Ok(bytes)
    }

    pub(super) fn commit_gc_allocation(&mut self, bytes: u64) {
        self.gc_control.allocated_bytes += bytes;
        if bytes >= LARGE_ALLOCATION_BYTES {
            self.gc_control.allocated_large_bytes += bytes;
        }
        *self.gc_control.allocated_by_thread.entry(allocation_thread()).or_default() += bytes;
        self.check_no_gc_allocation();
    }

    fn check_no_gc_allocation(&mut self) {
        let Some(region) = &mut self.gc_control.no_gc else { return };
        if region.failure.is_some() { return; }
        let allocated = self.gc_control.allocated_bytes - region.allocated_start;
        let large = self.gc_control.allocated_large_bytes - region.large_start;
        let exceeded = allocated > region.total || region.large.is_some_and(|limit|
            large > limit || allocated - large > region.total - limit);
        if exceeded {
            region.failure = Some(NoGcFailure::Allocation);
            region.reservation = Vec::new(); region.reserved_bytes = 0;
        } else {
            let remaining = (region.total - allocated) as usize;
            while let Some(last) = region.reservation.last() {
                if region.reserved_bytes - last.len() < remaining { break; }
                region.reserved_bytes -= last.len();
                region.reservation.pop();
            }
        }
    }

    /// In-place low-level host writes are not allocation publications. They
    /// still cannot hide a live-payload increase from an active no-GC budget.
    /// This check runs before every automatic collection and on region exit.
    pub(crate) fn check_no_gc_region_growth(&mut self) -> Result<()> {
        let Some(region) = &self.gc_control.no_gc else { return Ok(()) };
        if region.failure.is_some() { return Ok(()); }
        let live_start = region.live_start;
        let total = region.total;
        let now = self.resource_usage()?.live_payload_bytes;
        if now.saturating_sub(live_start) as u64 > total {
            let region = self.gc_control.no_gc.as_mut().expect("active region");
            region.failure = Some(NoGcFailure::Allocation);
            region.reservation = Vec::new(); region.reserved_bytes = 0;
        }
        Ok(())
    }

    pub(crate) fn no_gc_region_active(&self) -> bool {
        self.gc_control.no_gc.as_ref().is_some_and(|r| r.failure.is_none())
    }

    pub(crate) fn abort_no_gc_region(&mut self) {
        self.gc_control.no_gc = None;
    }

    pub(crate) fn no_gc_reservation_charge(total: u64) -> Option<usize> {
        let total = usize::try_from(total).ok()?;
        total.checked_add(total.div_ceil(RESERVATION_CHUNK_BYTES)
            .checked_mul(std::mem::size_of::<Vec<u8>>())?)
    }

    pub(crate) fn no_gc_reservation_largest_block(total: u64) -> usize {
        (total as usize).min(RESERVATION_CHUNK_BYTES)
            .max((total as usize).div_ceil(RESERVATION_CHUNK_BYTES) * std::mem::size_of::<Vec<u8>>())
    }

    pub(crate) fn active_no_gc_largest_block(&self) -> usize {
        self.gc_control.no_gc.as_ref().map(|r|
            r.reservation.iter().map(Vec::capacity).max().unwrap_or(0)
                .max(r.reservation.capacity() * std::mem::size_of::<Vec<u8>>()))
            .unwrap_or(0)
    }

    pub(crate) fn no_gc_region_fits(&self, total: u64) -> Result<bool> {
        if total > MAX_NO_GC_BYTES || total > isize::MAX as u64 { return Ok(false); }
        let live = self.resource_usage()?.live_payload_bytes;
        let total = usize::try_from(total).map_err(|_| Error::ResourceLimit("no-GC budget exceeds address space".into()))?;
        let Some(required) = live.checked_add(total) else { return Ok(false) };
        Ok(self.resource_limits.max_live_payload_bytes.is_none_or(|limit| required <= limit))
    }

    pub(crate) fn start_no_gc_region(&mut self, total: u64, large: Option<u64>) -> Result<bool> {
        if total == 0 || total > MAX_NO_GC_BYTES || !self.no_gc_region_fits(total)? { return Ok(false); }
        let live_start = self.resource_usage()?.live_payload_bytes;
        let mut reservation = Vec::new();
        let count = (total as usize).div_ceil(RESERVATION_CHUNK_BYTES);
        if reservation.try_reserve_exact(count).is_err() { return Ok(false); }
        // Vec permits an allocator to return excess capacity even for an
        // exact request. Admission was checked against the requested backing
        // layout: decline an enlarged allocation before publishing state.
        if reservation.capacity() != count { return Ok(false); }
        let mut remaining = total as usize;
        while remaining > 0 {
            let size = remaining.min(RESERVATION_CHUNK_BYTES);
            let mut chunk = Vec::new();
            if chunk.try_reserve_exact(size).is_err() { return Ok(false); }
            if chunk.capacity() != size { return Ok(false); }
            chunk.resize(size, 0u8);
            reservation.push(chunk);
            remaining -= size;
        }
        self.gc_control.no_gc = Some(NoGcRegion {
            total, large,
            allocated_start: self.gc_control.allocated_bytes,
            large_start: self.gc_control.allocated_large_bytes,
            live_start, failure: None, reservation, reserved_bytes: total as usize,
        });
        Ok(true)
    }

    pub(crate) fn end_no_gc_region(&mut self) -> Result<Option<Option<NoGcFailure>>> {
        self.check_no_gc_region_growth()?;
        Ok(self.gc_control.no_gc.take().map(|r| r.failure))
    }

    pub(crate) fn add_memory_pressure(&mut self, bytes: u64) -> Result<()> {
        let total = self.gc_control.memory_pressure.checked_add(bytes)
            .ok_or_else(|| Error::ResourceLimit("external memory pressure counter overflow".into()))?;
        let pending = self.gc_control.pressure_since_collection.checked_add(bytes)
            .ok_or_else(|| Error::ResourceLimit("pending memory pressure counter overflow".into()))?;
        self.gc_control.memory_pressure = total;
        self.gc_control.pressure_since_collection = pending;
        Ok(())
    }

    pub(crate) fn remove_memory_pressure(&mut self, bytes: u64) {
        // The API requires callers to balance additions/removals. Match the
        // native runtime's non-underflowing bookkeeping for unbalanced calls.
        self.gc_control.memory_pressure = self.gc_control.memory_pressure.saturating_sub(bytes);
        self.gc_control.pressure_since_collection = self.gc_control.pressure_since_collection.saturating_sub(bytes);
    }

    /// Enough payload was allocated since the last collection that an
    /// automatic collection is due even when few objects were allocated
    /// (large arrays and strings).
    pub(crate) fn allocation_collection_due(&self) -> bool {
        self.gc_control.allocated_bytes - self.gc_control.allocated_at_collection >= ALLOCATION_COLLECTION_BYTES
    }

    pub(crate) fn memory_pressure_collection_due(&self) -> bool {
        self.gc_control.pressure_since_collection >= PRESSURE_COLLECTION_BYTES
    }

    pub(crate) fn optimized_collection_due(&self) -> bool {
        self.gc_control.allocated_bytes != self.gc_control.allocated_at_collection
            || self.memory_pressure_collection_due()
    }

    pub(super) fn record_gc_collection(&mut self, elapsed: Option<Duration>) {
        if let Some(region) = &mut self.gc_control.no_gc {
            if region.failure.is_none() { region.failure = Some(NoGcFailure::Collection); }
            region.reservation = Vec::new(); region.reserved_bytes = 0;
        }
        self.gc_control.pressure_since_collection = 0;
        self.gc_control.allocated_at_collection = self.gc_control.allocated_bytes;
        if let Some(elapsed) = elapsed {
            self.gc_control.pause = self.gc_control.pause.saturating_add(elapsed);
        }
    }
}
