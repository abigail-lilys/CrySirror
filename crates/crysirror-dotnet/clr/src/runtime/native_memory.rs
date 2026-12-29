//! Domain-owned native storage. Guest addresses are admitted against live
//! allocations or active GC pin mirrors before Rust constructs a byte slice.
//! The domain execution permit excludes simultaneous managed/native mutation.
use super::*;
use crate::heap::{decode_native_value, encode_native_value, NativeScalar};
use crate::resource_limits::{check_limit, checked_add};
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ptr::NonNull;

mod callbacks;
mod marshal;
mod references;
pub(super) use callbacks::NativeCallbackLease;
pub(crate) use references::NativePointerLease;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AllocationKind {
    Native,
    Aligned,
    HGlobal,
    CoTask,
    DomainStorage,
    Stack(u64),
    Mirror(u64),
}

/// A non-owning address in one live engine-owned native allocation. It neither
/// keeps the allocation alive nor permits a reused address to satisfy a read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeBufferBorrow {
    heap: u64,
    generation: u64,
    allocation: usize,
    offset: usize,
    length: usize,
}

impl NativeBufferBorrow {
    /// Borrowed bytes; a borrow is never empty.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.length
    }
}

struct Allocation {
    pointer: NonNull<u8>,
    generation: u64,
    layout: Layout,
    length: usize,
    kind: AllocationKind,
    // Optional per-page access for domain storage only. These are guest
    // permissions, never executable mappings of host memory.
    access: Option<Box<[u8]>>,
}

impl Allocation {
    fn layout(length: usize, alignment: usize, kind: AllocationKind) -> Result<Layout> {
        let layout = Layout::from_size_align(length.max(1), alignment)
            .map_err(|_| managed("System.OutOfMemoryException", "native allocation layout"))?;
        // Host-provided aligned guest storage charges the padded reservation,
        // even for a small payload requested at a large alignment.
        Ok(if kind == AllocationKind::DomainStorage { layout.pad_to_align() } else { layout })
    }

    fn new(length: usize, layout: Layout, kind: AllocationKind, generation: u64) -> Result<Self> {
        // Initialized bytes avoid exposing uninitialized Rust memory. The
        // Alloc/localloc contracts leave their initial contents unspecified.
        let pointer = NonNull::new(unsafe { alloc_zeroed(layout) })
            .ok_or_else(|| managed("System.OutOfMemoryException", "native allocation failed"))?;
        Ok(Self {
            pointer,
            generation,
            layout,
            length,
            kind,
            access: None,
        })
    }

    // Called after locate has checked the byte range.
    fn check_page_access(&self, start: usize, count: usize, write: bool) -> Result<()> {
        if let Some(access) = &self.access
            && count != 0
            && access[start / 4096..=(start + count - 1) / 4096].iter()
                .any(|flags| flags & if write { 2 } else { 1 } == 0)
        {
            return Err(managed("System.AccessViolationException", "guest page access denied"));
        }
        Ok(())
    }

    fn readable_end(&self, start: usize) -> usize {
        if let Some(access) = &self.access {
            for (index, flags) in access.iter().enumerate().skip(start / 4096) {
                if flags & 1 == 0 {
                    return (index * 4096).max(start);
                }
            }
        }
        self.length
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the initialized allocation is owned for this whole borrow.
        unsafe { std::slice::from_raw_parts(self.pointer.as_ptr(), self.length) }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the domain permit and mutable borrow exclude other accesses.
        unsafe { std::slice::from_raw_parts_mut(self.pointer.as_ptr(), self.length) }
    }

    fn offset(&self, address: usize, count: usize) -> Option<usize> {
        let offset = address.checked_sub(self.pointer.as_ptr() as usize)?;
        (offset.checked_add(count)? <= self.length).then_some(offset)
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: exactly the layout used for this uniquely owned allocation.
        unsafe { dealloc(self.pointer.as_ptr(), self.layout) };
    }
}
// SAFETY: ownership of initialized plain bytes follows the exclusive domain
// permit between threads. No public Rust reference survives a permit handoff.
unsafe impl Send for Allocation {}
unsafe impl Sync for Allocation {}

#[derive(Default)]
pub(super) struct NativeMemoryState {
    /// By base address, so an interior pointer finds its block directly.
    allocations: std::collections::BTreeMap<usize, Allocation>,
    live_bytes: usize,
    stack_bytes: usize,
    marshaling_bytes: usize,
    mirrors: Vec<references::ManagedMirror>,
    frame_pins: Vec<references::FramePin>,
    callback_regions: Vec<callbacks::Region>,
    next_callback_lease: u64,
    next_allocation_generation: u64,
}

impl NativeMemoryState {
    pub(super) fn validate_allocation_limit(&self, limit: Option<usize>) -> Result<()> {
        for allocation in self.allocations.values() {
            check_limit(
                "single native allocation bytes",
                limit,
                allocation.layout.size(),
            )?;
        }
        for region in &self.callback_regions {
            check_limit("single native callback pointee", limit, region.length)?;
        }
        Ok(())
    }

    pub(super) fn usage(&self) -> (usize, usize, usize) {
        (self.live_bytes, self.stack_bytes, self.allocations.len())
    }

    /// No pin, mirror or stack allocation exists, so no frame can own one.
    pub(super) fn frames_own_nothing(&self) -> bool {
        self.stack_bytes == 0 && self.frame_pins.is_empty() && self.mirrors.is_empty()
    }

    pub(super) fn release_frame(&mut self, frame: u64) {
        // Every live stack allocation occupies at least one byte.
        if self.stack_bytes == 0 {
            return;
        }
        let mut released = 0usize;
        let mut stack_released = 0usize;
        self.allocations.retain(|_, allocation| {
            if allocation.kind == AllocationKind::Stack(frame) {
                released += allocation.layout.size();
                if matches!(allocation.kind, AllocationKind::Stack(_)) {
                    stack_released += allocation.layout.size();
                }
                false
            } else {
                true
            }
        });
        self.live_bytes -= released;
        self.stack_bytes -= stack_released;
    }

    fn locate(&self, address: usize, count: usize) -> Option<(usize, usize)> {
        let (&base, allocation) = self.allocations.range(..=address).next_back()?;
        allocation.offset(address, count).map(|offset| (base, offset))
    }
}

fn pointer(value: &Value) -> Result<usize> {
    value.as_native_int().map(|value| value as usize)
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "native memory overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}

pub(super) fn buffer(length: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn default_alignment() -> usize {
    std::mem::align_of::<u128>().max(std::mem::align_of::<usize>())
}

fn shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    params: &[&str],
    result: &str,
) -> bool {
    !e.signature.has_this
        && !e.signature.explicit_this
        && e.signature.calling_convention == 0
        && e.signature.generic_arity == 0
        && e.signature.sentinel.is_none()
        && e.owner.generic_args.is_empty()
        && e.method_args.is_empty()
        && args.len() == params.len()
        && e.signature.params.len() == params.len()
        && e.signature.params.iter().zip(params).all(|(sig, name)| {
            signature_type(vm, e.assembly, sig)
                .ok()
                .zip(expected_type(vm, name).ok())
                .is_some_and(|(actual, expected)| actual == expected)
        })
        && signature_type(vm, e.assembly, &e.signature.return_type)
            .ok()
            .zip(expected_type(vm, result).ok())
            .is_some_and(|(actual, expected)| actual == expected)
}

fn signature_type(vm: &mut Runtime, assembly: usize, sig: &TypeSig) -> Result<TypeHandle> {
    match sig {
        TypeSig::Modified { required: true, .. } | TypeSig::Pinned(_) => Err(invalid(
            "native intrinsic has an unsupported signature modifier",
        )),
        TypeSig::Modified {
            required: false,
            ty,
            ..
        } => signature_type(vm, assembly, ty),
        TypeSig::SzArray(element) => {
            let element = signature_type(vm, assembly, element)?;
            vm.compound_type(element, CompoundTypeKind::Vector)
        }
        TypeSig::Ptr(element) => {
            let element = signature_type(vm, assembly, element)?;
            vm.compound_type(element, CompoundTypeKind::Pointer)
        }
        _ => vm.resolve_sig(assembly, sig, &[], &[]),
    }
}

fn expected_type(vm: &mut Runtime, name: &str) -> Result<TypeHandle> {
    if let Some(element) = name.strip_suffix("[]") {
        let element = vm.builtin_type(element);
        vm.compound_type(element, CompoundTypeKind::Vector)
    } else if let Some(element) = name.strip_suffix('*') {
        let element = vm.builtin_type(element);
        vm.compound_type(element, CompoundTypeKind::Pointer)
    } else {
        Ok(vm.builtin_type(name))
    }
}

impl Runtime {
    /// Keep temporary ABI staging charged throughout native execution and any
    /// nested managed callback. Admission happens before native side effects.
    pub(crate) fn native_marshaling_reserve(&mut self, bytes: usize) -> Result<()> {
        let total = checked_add(self.native_memory.live_bytes, bytes, "native marshaling")?;
        let temporary = checked_add(
            self.native_memory.marshaling_bytes,
            bytes,
            "native marshaling",
        )?;
        check_limit(
            "owned native bytes",
            self.resource_limits().max_native_buffer_bytes,
            self.gc_native_usage_with_reserve(total)?,
        )?;
        self.native_memory.live_bytes = total;
        self.native_memory.marshaling_bytes = temporary;
        Ok(())
    }

    pub(crate) fn native_marshaling_release(&mut self, bytes: usize) {
        assert!(
            bytes <= self.native_memory.marshaling_bytes,
            "native marshaling reservation imbalance"
        );
        self.native_memory.marshaling_bytes -= bytes;
        self.native_memory.live_bytes -= bytes;
    }

    /// Allocate zero-initialized data owned until released by the adapter or domain teardown.
    /// Managed reads and writes use the usual domain range checks. This storage
    /// does not belong to any of the guest-facing free/reallocation families.
    pub fn allocate_domain_storage(&mut self, length: usize, alignment: usize) -> Result<usize> {
        if length == 0 || !alignment.is_power_of_two() {
            return Err(invalid("domain storage requires nonzero length and power-of-two alignment"));
        }
        self.allocate_native_memory(length, alignment, AllocationKind::DomainStorage)
    }

    /// The length of the live block which starts at `base`.
    pub fn domain_storage_length(&self, base: usize) -> Option<usize> {
        let allocation = self.native_memory.allocations.get(&base)?;
        (allocation.kind == AllocationKind::DomainStorage).then_some(allocation.length)
    }

    /// Change access to complete 4 KiB guest pages in one adapter-owned block.
    /// Discard zeros the range before publication. Neither the allocation nor
    /// its generation changes, so existing views see subsequent transitions.
    pub fn protect_domain_pages(
        &mut self, address: usize, length: usize, read: bool, write: bool, discard: bool,
    ) -> Result<()> {
        let (base, offset) = self.native_memory.locate(address, length)
            .ok_or_else(|| invalid("unknown domain page range"))?;
        let block = self.native_memory.allocations.get_mut(&base).unwrap();
        if block.kind != AllocationKind::DomainStorage || length == 0
            || (address | offset | length | block.length) & 4095 != 0
        {
            return Err(invalid("expected page-aligned domain storage"));
        }
        if block.access.is_none() {
            let mut flags = buffer(block.length / 4096)?;
            flags.fill(3);
            block.access = Some(flags.into_boxed_slice());
        }
        if discard {
            block.bytes_mut()[offset..offset + length].fill(0);
        }
        block.access.as_mut().unwrap()[offset / 4096..(offset + length) / 4096]
            .fill(u8::from(read) | (u8::from(write) << 1));
        Ok(())
    }

    /// Release adapter-owned storage at its allocation base. Guest-side
    /// Marshal and NativeMemory allocations have separate ownership.
    pub fn release_domain_storage(&mut self, base: usize) -> Result<()> {
        self.free_native_memory(base, AllocationKind::DomainStorage)
    }

    /// Write a byte pattern to a validated guest range, including pin mirrors.
    pub fn fill_guest_memory(&mut self, address: usize, value: u8, count: usize) -> Result<()> {
        self.native_memory_validate(address, count)?;
        if let Some((base, offset)) = self.native_memory.locate(address, count) {
            // Reject the entire fill before its first chunk changes a writable page.
            self.native_memory.allocations[&base].check_page_access(offset, count, true)?;
        }
        let block = [value; 4096];
        let mut offset = 0;
        while offset < count {
            let len = (count - offset).min(block.len());
            self.native_memory_write(address + offset, &block[..len])?;
            offset += len;
        }
        Ok(())
    }

    /// Track a bounded native allocation view for a deferred adapter read.
    /// Stack, pin mirrors and externally borrowed callback storage are excluded.
    pub fn borrow_native_buffer(&self, address: usize, length: usize) -> Result<NativeBufferBorrow> {
        if length == 0 {
            return Err(invalid("empty native buffer borrow"));
        }
        let (base, offset) = self.native_memory.locate(address, length)
            .ok_or_else(|| invalid("expected a live owned native buffer"))?;
        let allocation = &self.native_memory.allocations[&base];
        if matches!(allocation.kind, AllocationKind::Stack(_) | AllocationKind::Mirror(_)) {
            return Err(invalid("frame-scoped storage cannot be borrowed"));
        }
        Ok(NativeBufferBorrow {
            heap: self.heap.id(), generation: allocation.generation, allocation: base, offset, length,
        })
    }

    /// Read the same allocation generation without falling back to callback
    /// memory or length checks on a new allocation at the same address.
    pub fn read_native_buffer_borrow(&self, borrow: NativeBufferBorrow) -> Result<Vec<u8>> {
        if borrow.heap != self.heap.id() {
            return Err(invalid("native buffer borrow belongs to another domain"));
        }
        let allocation = self.native_memory.allocations.get(&borrow.allocation)
            .filter(|a| a.generation == borrow.generation)
            .ok_or_else(|| invalid("expired native buffer borrow"))?;
        let end = borrow.offset.checked_add(borrow.length)
            .ok_or_else(|| invalid("native buffer borrow range overflow"))?;
        allocation.check_page_access(borrow.offset, borrow.length, false)?;
        let bytes = allocation.bytes().get(borrow.offset..end)
            .ok_or_else(|| invalid("native buffer borrow range changed"))?;
        let mut out = buffer(borrow.length)?;
        out.copy_from_slice(bytes);
        Ok(out)
    }

    /// Decode a blittable value from an adapter-owned buffer, under the same
    /// range and layout checks as the CIL ldobj instruction.
    pub fn read_domain_storage_value(&mut self, address: usize, ty: &TypeHandle) -> Result<Value> {
        if !self.native_memory.allocations.get(&address)
            .is_some_and(|a| a.kind == AllocationKind::DomainStorage) {
            return Err(invalid("expected a live domain storage base"));
        }
        self.native_typed_read(address, ty)
    }

    pub(super) fn allocate_native_memory(
        &mut self,
        length: usize,
        alignment: usize,
        kind: AllocationKind,
    ) -> Result<usize> {
        self.allocate_native_memory_credit(length, alignment, kind, 0)
    }

    fn allocate_native_memory_credit(
        &mut self,
        length: usize,
        alignment: usize,
        kind: AllocationKind,
        credit: usize,
    ) -> Result<usize> {
        let layout = Allocation::layout(length, alignment, kind)?;
        let charged = layout.size();
        let limits = self.resource_limits();
        check_limit(
            "single native allocation bytes",
            limits.max_native_allocation_bytes,
            charged,
        )?;
        check_limit(
            "owned native bytes",
            limits.max_native_buffer_bytes,
            self.gc_native_usage_with_reserve(checked_add(
                self.native_memory.live_bytes - credit,
                charged,
                "native allocation",
            )?)?,
        )?;
        if matches!(kind, AllocationKind::Stack(_)) {
            check_limit(
                "stack allocation bytes",
                limits.max_stack_buffer_bytes,
                checked_add(self.native_memory.stack_bytes, charged, "stack allocation")?,
            )?;
        }
        let generation = self.native_memory.next_allocation_generation.checked_add(1)
            .ok_or_else(|| invalid("native allocation generation exhausted"))?;
        let allocation = Allocation::new(length, layout, kind, generation)?;
        self.native_memory.next_allocation_generation = generation;
        let address = allocation.pointer.as_ptr() as usize;
        self.native_memory.live_bytes += charged;
        if matches!(kind, AllocationKind::Stack(_)) {
            self.native_memory.stack_bytes += charged;
        }
        self.native_memory.allocations.insert(address, allocation);
        Ok(address)
    }

    pub(super) fn free_native_memory(
        &mut self,
        address: usize,
        kind: AllocationKind,
    ) -> Result<()> {
        if address == 0 {
            return Ok(());
        }
        let allocation = self
            .native_memory
            .allocations
            .get(&address)
            .ok_or_else(|| invalid("native free requires a live allocation base in this domain"))?;
        if allocation.kind != kind {
            return Err(invalid("native allocator/free family mismatch"));
        }
        let allocation = self.native_memory.allocations.remove(&address).unwrap();
        self.native_memory.live_bytes -= allocation.layout.size();
        if matches!(kind, AllocationKind::Stack(_)) {
            self.native_memory.stack_bytes -= allocation.layout.size();
        }
        Ok(())
    }

    fn reallocate_native_memory(
        &mut self,
        address: usize,
        length: usize,
        alignment: usize,
        kind: AllocationKind,
    ) -> Result<usize> {
        if address == 0 {
            return self.allocate_native_memory(length, alignment, kind);
        }
        let old = self
            .native_memory
            .allocations
            .get(&address)
            .ok_or_else(|| invalid("native realloc requires a live allocation base"))?;
        if old.kind != kind {
            return Err(invalid("native realloc allocator family mismatch"));
        }
        let credit = old.layout.size();
        let keep = old.length.min(length);
        let result = self.allocate_native_memory_credit(length, alignment, kind, credit)?;
        // Both live allocations are distinct, initialized, and owned. No
        // callback or safepoint can intervene between copying and retirement.
        unsafe {
            std::ptr::copy_nonoverlapping(address as *const u8, result as *mut u8, keep);
        }
        self.free_native_memory(address, kind)?;
        Ok(result)
    }

    /// CIL field address formation is limited to owned domain storage or
    /// a VM pin. A foreign callback's temporary native range does not
    /// grant permission to manufacture a field byref into host memory.
    pub(super) fn validate_guest_field_range(&self, address: usize, count: usize) -> Result<()> {
        if self.native_memory.locate(address, count).is_some() {
            return Ok(());
        }
        self.heap.validate_native_range(address, count)
    }

    /// Check VM allocations and pinned managed storage only. Do not grant
    /// access to memory temporarily exposed by a native interop callback.
    pub fn check_owned_guest_range(&self, address: usize, length: usize) -> Result<()> {
        if length == 0 || self.native_memory.locate(address, length).is_some() {
            return Ok(());
        }
        self.heap.validate_native_range(address, length)
    }

    pub(crate) fn native_memory_validate(&self, address: usize, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        if address == 0 {
            return Err(managed(
                "System.NullReferenceException",
                "null native address",
            ));
        }
        if self.native_memory.locate(address, count).is_some() {
            return Ok(());
        }
        if self.native_callback_region(address, count).is_some() {
            return Ok(());
        }
        self.heap.validate_native_range(address, count)
    }

    pub(crate) fn native_memory_read(&mut self, address: usize, count: usize) -> Result<Vec<u8>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if let Some((base, offset)) = self.native_memory.locate(address, count) {
            self.native_memory.allocations[&base].check_page_access(offset, count, false)?;
            if let Some(mirror) = self.native_mirror_snapshot(base)? {
                return Ok(mirror[offset..offset + count].to_vec());
            }
            let mut result = buffer(count)?;
            result.copy_from_slice(
                &self.native_memory.allocations[&base].bytes()[offset..offset + count],
            );
            return Ok(result);
        }
        self.native_memory_validate(address, count)?;
        if self.heap.validate_native_range(address, count).is_ok() {
            return self.heap.read_native_bytes(address, count);
        }
        self.native_callback_read(address, count)
    }

    pub(crate) fn native_memory_snapshot(&self, address: usize, count: usize) -> Result<Vec<u8>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if let Some((base, offset)) = self.native_memory.locate(address, count) {
            self.native_memory.allocations[&base].check_page_access(offset, count, false)?;
            if let Some(mirror) = self.native_mirror_snapshot(base)? {
                return Ok(mirror[offset..offset + count].to_vec());
            }
            let mut result = buffer(count)?;
            result.copy_from_slice(
                &self.native_memory.allocations[&base].bytes()[offset..offset + count],
            );
            return Ok(result);
        }
        self.native_memory_validate(address, count)?;
        if self.heap.validate_native_range(address, count).is_ok() {
            return self.heap.snapshot_native_bytes(address, count);
        }
        self.native_callback_read(address, count)
    }

    pub(super) fn native_terminated_memory(
        &mut self,
        address: usize,
        unit: usize,
        maximum: Option<usize>,
    ) -> Result<Vec<u8>> {
        self.native_memory_validate(address, unit)?;
        if let Some((base, offset)) = self.native_memory.locate(address, unit) {
            if let Some(raw) = self.native_mirror_snapshot(base)? {
                return crate::heap::terminated_native_bytes(&raw[offset..], unit, maximum);
            }
            let block = &self.native_memory.allocations[&base];
            block.check_page_access(offset, unit, false)?;
            return crate::heap::terminated_native_bytes(
                &block.bytes()[offset..block.readable_end(offset)],
                unit,
                maximum,
            );
        }
        if self.heap.validate_native_range(address, unit).is_ok() {
            return self
                .heap
                .read_terminated_native_bytes(address, unit, maximum);
        }
        let remaining = self
            .native_callback_region(address, unit)
            .ok_or_else(|| invalid("native callback region expired"))?;
        let raw = self.native_callback_read(address, remaining)?;
        crate::heap::terminated_native_bytes(&raw, unit, maximum)
    }

    pub(crate) fn native_memory_write(&mut self, address: usize, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some((base, offset)) = self.native_memory.locate(address, bytes.len()) {
            self.native_memory.allocations[&base].check_page_access(offset, bytes.len(), true)?;
            if self.native_mirror_write(base, offset, bytes)? {
                return Ok(());
            }
            self.native_memory
                .allocations
                .get_mut(&base)
                .unwrap()
                .bytes_mut()[offset..offset + bytes.len()]
                .copy_from_slice(bytes);
            return Ok(());
        }
        self.native_memory_validate(address, bytes.len())?;
        if self
            .heap
            .validate_native_range(address, bytes.len())
            .is_ok()
        {
            return self.heap.write_native_bytes(address, bytes);
        }
        self.native_callback_write(address, bytes)
    }

    pub(crate) fn native_scalar_read(
        &mut self,
        address: isize,
        scalar: NativeScalar,
    ) -> Result<Value> {
        let layout = scalar.layout();
        let bytes = self.native_memory_read(address as usize, layout.size)?;
        let mut result = Value::Null;
        decode_native_value(&layout, &bytes, &mut result)?;
        Ok(result)
    }

    pub(crate) fn native_scalar_write(
        &mut self,
        address: isize,
        scalar: NativeScalar,
        value: &Value,
    ) -> Result<()> {
        let layout = scalar.layout();
        let mut bytes = buffer(layout.size)?;
        encode_native_value(&layout, value, &mut bytes)?;
        self.native_memory_write(address as usize, &bytes)
    }

    /// Read a reference-free CIL value at a validated live domain address,
    /// including a pointer to a pinned managed local or an array element.
    pub fn native_typed_read(&mut self, address: usize, ty: &TypeHandle) -> Result<Value> {
        let layout = self.cil_layout(ty)?;
        let bytes = self.native_memory_read(address, layout.size)?;
        let mut value = self.default_value(ty)?;
        decode_native_value(&layout, &bytes, &mut value)?;
        Ok(value)
    }

    /// Write a reference-free CIL value at a validated live domain address.
    pub fn native_typed_write(
        &mut self,
        address: usize,
        ty: &TypeHandle,
        value: &Value,
    ) -> Result<()> {
        let layout = self.cil_layout(ty)?;
        let mut bytes = buffer(layout.size)?;
        encode_native_value(&layout, value, &mut bytes)?;
        self.native_memory_write(address, &bytes)
    }

    pub(crate) fn native_memory_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        if owner == "System.Runtime.InteropServices.Marshal" {
            return marshal::call(self, e, args);
        }
        if owner != "System.Runtime.InteropServices.NativeMemory" {
            return None;
        }
        Some((|| {
            let u = "System.UIntPtr";
            let p = "System.Void*";
            let v = "System.Void";
            match e.name.as_str() {
                "Alloc" | "AllocZeroed"
                    if shape(self, e, args, &[u], p) || shape(self, e, args, &[u, u], p) =>
                {
                    let mut size = pointer(&args[0])?;
                    if args.len() == 2 {
                        size = size.checked_mul(pointer(&args[1])?).ok_or_else(|| {
                            managed(
                                "System.OutOfMemoryException",
                                "native allocation multiplication overflow",
                            )
                        })?;
                    }
                    Ok(Some(Value::NativeInt(self.allocate_native_memory(
                        size,
                        default_alignment(),
                        AllocationKind::Native,
                    )? as isize)))
                }
                "AlignedAlloc" if shape(self, e, args, &[u, u], p) => {
                    let alignment = pointer(&args[1])?;
                    if !alignment.is_power_of_two() {
                        return Err(managed(
                            "System.ArgumentException",
                            "alignment must be a nonzero power of two",
                        )
                        .into());
                    }
                    Ok(Some(Value::NativeInt(self.allocate_native_memory(
                        pointer(&args[0])?,
                        alignment,
                        AllocationKind::Aligned,
                    )? as isize)))
                }
                "Free" | "AlignedFree" if shape(self, e, args, &[p], v) => {
                    let kind = if e.name == "Free" {
                        AllocationKind::Native
                    } else {
                        AllocationKind::Aligned
                    };
                    self.free_native_memory(pointer(&args[0])?, kind)?;
                    Ok(None)
                }
                "Realloc" | "AlignedRealloc"
                    if e.name == "Realloc" && shape(self, e, args, &[p, u], p)
                        || e.name == "AlignedRealloc" && shape(self, e, args, &[p, u, u], p) =>
                {
                    let (kind, alignment) = if e.name == "Realloc" {
                        (AllocationKind::Native, default_alignment())
                    } else {
                        let alignment = pointer(
                            args.get(2)
                                .ok_or_else(|| invalid("aligned realloc arity"))?,
                        )?;
                        if !alignment.is_power_of_two() {
                            return Err(managed(
                                "System.ArgumentException",
                                "alignment must be a nonzero power of two",
                            )
                            .into());
                        }
                        (AllocationKind::Aligned, alignment)
                    };
                    Ok(Some(Value::NativeInt(self.reallocate_native_memory(
                        pointer(&args[0])?,
                        pointer(&args[1])?,
                        alignment,
                        kind,
                    )? as isize)))
                }
                "Clear" | "Fill"
                    if e.name == "Clear" && shape(self, e, args, &[p, u], v)
                        || e.name == "Fill" && shape(self, e, args, &[p, u, "System.Byte"], v) =>
                {
                    let address = pointer(&args[0])?;
                    let count = pointer(&args[1])?;
                    let byte = if e.name == "Fill" { args[2].as_i32()? as u8 } else { 0 };
                    self.fill_guest_memory(address, byte, count)?;
                    Ok(None)
                }
                "Copy" if shape(self, e, args, &[p, p, u], v) => {
                    let count = pointer(&args[2])?;
                    let destination = pointer(&args[1])?;
                    self.native_memory_validate(destination, count)?;
                    let bytes = self.native_memory_read(pointer(&args[0])?, count)?;
                    self.native_memory_write(destination, &bytes)?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        })())
    }
}
