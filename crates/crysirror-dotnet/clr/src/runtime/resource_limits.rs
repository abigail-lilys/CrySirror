use super::*;
use crate::resource_limits::{check_limit, checked_add, ResourceLimits, ResourceUsage};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct ResourceState {
    limits: ResourceLimits,
    image_bytes: Vec<usize>,
    metadata_bytes: usize,
    tasks: HashSet<ObjectRef>,
    guest_threads: HashSet<ObjectRef>,
}

impl Runtime {
    /// Return the explicit host policy. Heap policy is read from the heap so
    /// direct embedding changes to `Heap::set_resource_limits` remain visible.
    pub fn resource_limits(&self) -> ResourceLimits {
        let mut limits = self.resources.limits.clone();
        limits.heap = self.heap.resource_limits().clone();
        limits
    }

    /// Replace limits only after proving that all current admitted state fits.
    /// This operation does not execute guest code or collect the managed heap.
    pub fn set_resource_limits(&mut self, limits: ResourceLimits) -> Result<()> {
        let usage = self.resource_usage()?;
        self.heap.validate_resource_limits(&limits.heap)?;
        check_limit(
            "loaded metadata bytes",
            limits.max_metadata_bytes,
            usage.metadata_bytes,
        )?;
        check_limit(
            "loaded assemblies",
            limits.max_loaded_assemblies,
            usage.loaded_assemblies,
        )?;
        for &bytes in &self.resources.image_bytes {
            check_limit(
                "single metadata image bytes",
                limits.max_metadata_image_bytes,
                bytes,
            )?;
        }
        check_limit("scalar IL image", limits.max_metadata_image_bytes, self.scalar_il.bytes)?;
        check_limit("live Task objects", limits.max_live_tasks, usage.live_tasks)?;
        check_limit(
            "guest Thread objects",
            limits.max_guest_threads,
            usage.guest_threads,
        )?;
        check_limit(
            "running guest threads",
            limits.max_running_guest_threads,
            self.running_guest_threads(),
        )?;
        check_limit(
            "queued pool work",
            limits.max_queued_pool_work,
            usage.queued_pool_work,
        )?;
        check_limit("owned native bytes", limits.max_native_buffer_bytes, usage.native_buffer_bytes)?;
        check_limit("stack allocation bytes", limits.max_stack_buffer_bytes, usage.stack_buffer_bytes)?;
        self.native_memory.validate_allocation_limit(limits.max_native_allocation_bytes)?;
        check_limit("single GC headroom allocation", limits.max_native_allocation_bytes,
            self.heap.active_no_gc_largest_block())?;
        self.heap.set_resource_limits(limits.heap.clone())?;
        self.resources.limits = limits;
        Ok(())
    }

    /// Owned runtime bytes outside the managed heap for profiler queries.
    /// Domain allocations include stack buffers. The collector's no-GC
    /// reservation is already counted in managed reserved bytes.
    pub fn runtime_allocation_bytes(&self) -> u64 {
        self.resources.metadata_bytes as u64 + self.native_memory.usage().0 as u64
    }

    pub fn resource_usage(&self) -> Result<ResourceUsage> {
        Ok(ResourceUsage {
            heap: self.heap.resource_usage()?,
            metadata_bytes: self.resources.metadata_bytes,
            loaded_assemblies: self.assemblies.len() - self.managed_loading.retired.len(),
            live_tasks: self
                .resources
                .tasks
                .iter()
                .filter(|&&object| self.heap.is_live(object))
                .count(),
            guest_threads: self
                .resources
                .guest_threads
                .iter()
                .filter(|&&object| self.heap.is_live(object))
                .count(),
            queued_pool_work: self.queued_pool_resource_count(),
            native_buffer_bytes: self.gc_native_usage_with_reserve(self.native_memory.usage().0)?,
            stack_buffer_bytes: self.native_memory.usage().1,
            native_allocations: self.native_memory.usage().2,
        })
    }

    pub(super) fn check_metadata_admission(&self, bytes: usize) -> Result<()> {
        let limits = &self.resources.limits;
        check_limit(
            "single metadata image bytes",
            limits.max_metadata_image_bytes,
            bytes,
        )?;
        check_limit(
            "loaded metadata bytes",
            limits.max_metadata_bytes,
            checked_add(self.resources.metadata_bytes, bytes, "metadata")?,
        )?;
        check_limit(
            "loaded assemblies",
            limits.max_loaded_assemblies,
            checked_add(self.assemblies.len() - self.managed_loading.retired.len(), 1, "assemblies")?,
        )
    }

    pub(super) fn reserve_metadata_admission(&mut self) -> Result<()> {
        self.resources
            .image_bytes
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))
    }

    pub(super) fn commit_metadata_admission(&mut self, bytes: usize) {
        // The sum and capacity were checked before the assembly was published.
        self.resources.metadata_bytes += bytes;
        self.resources.image_bytes.push(bytes);
    }

    pub(super) fn check_scalar_metadata(&self, bytes: usize, image_bytes: usize) -> Result<()> {
        let total = checked_add(self.resources.metadata_bytes, bytes, "metadata")?;
        check_limit("scalar IL image", self.resources.limits.max_metadata_image_bytes, image_bytes)?;
        check_limit("loaded metadata bytes", self.resources.limits.max_metadata_bytes, total)
    }
    pub(super) fn commit_scalar_metadata(&mut self, bytes: usize) {
        self.resources.metadata_bytes += bytes;
    }

    pub(super) fn release_metadata_admission(&mut self, retired: &HashSet<usize>) {
        for &assembly in retired {
            let bytes = std::mem::take(&mut self.resources.image_bytes[assembly]);
            self.resources.metadata_bytes -= bytes;
        }
    }

    pub(super) fn metadata_read_limit(&self) -> Option<usize> {
        let limits = &self.resources.limits;
        let total = limits
            .max_metadata_bytes
            .map(|limit| limit.saturating_sub(self.resources.metadata_bytes));
        match (limits.max_metadata_image_bytes, total) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        }
    }

    pub(super) fn reserve_object_admission(
        &mut self,
        is_task: bool,
        is_guest_thread: bool,
    ) -> Result<()> {
        if is_task {
            let count = self
                .resources
                .tasks
                .iter()
                .filter(|&&object| self.heap.is_live(object))
                .count();
            check_limit(
                "live Task objects",
                self.resources.limits.max_live_tasks,
                checked_add(count, 1, "tasks")?,
            )?;
            self.resources
                .tasks
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        }
        if is_guest_thread {
            let count = self
                .resources
                .guest_threads
                .iter()
                .filter(|&&object| self.heap.is_live(object))
                .count();
            check_limit(
                "guest Thread objects",
                self.resources.limits.max_guest_threads,
                checked_add(count, 1, "threads")?,
            )?;
            self.resources
                .guest_threads
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        }
        Ok(())
    }

    pub(super) fn commit_object_admission(
        &mut self,
        object: ObjectRef,
        is_task: bool,
        is_guest_thread: bool,
    ) {
        if is_task {
            self.resources.tasks.insert(object);
        }
        if is_guest_thread {
            self.resources.guest_threads.insert(object);
        }
    }

    pub(super) fn check_pool_work_admission(&self) -> Result<()> {
        check_limit(
            "queued pool work",
            self.resources.limits.max_queued_pool_work,
            checked_add(self.queued_pool_resource_count(), 1, "queued pool work")?,
        )
    }

    pub(super) fn prune_resource_admission(&mut self) {
        let domain = self.domain.as_mut().expect("active managed domain");
        domain
            .resources
            .tasks
            .retain(|object| domain.heap.is_live(*object));
        domain
            .resources
            .guest_threads
            .retain(|object| domain.heap.is_live(*object));
    }
}
