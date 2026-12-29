//! Frame-scoped address conversion. Native pointers never expose Rust Value
//! storage. Heap values use the existing stable pin mirror; locals and static
//! fields use an owned, synchronized byte mirror of their declared value.
use super::*;
use crate::heap::{
    GcHandleKind, NativeObjectLayout, NativeValueKind, NativeValueLayout, RootedObject,
};

pub(super) struct ManagedMirror {
    pub address: usize,
    frames: HashSet<u64>,
    lease_users: usize,
    pub source: ManagedByRef,
    pub element: TypeHandle,
    pub size: usize,
    pub layout: NativeValueLayout,
    _roots: Vec<RootedObject>,
}

pub(super) struct FramePin {
    pub frame: u64,
    pub object: ObjectRef,
    pub handle: isize,
    // Only the allocating core-library frame can initialize the contents
    // of a FastAllocateString result through wstrcpy.
    initializing_string: bool,
    base: usize,
    frame_owned: bool,
    lease_users: usize,
}

#[derive(Clone, Copy)]
enum LeaseResource {
    Mirror(usize),
    Pin(isize),
}
type PointerResult = (usize, Option<LeaseResource>);

fn add_pointer_offset((address, resource): PointerResult, delta: usize) -> Result<PointerResult> {
    Ok((
        address
            .checked_add(delta)
            .ok_or_else(|| invalid("native address offset overflow"))?,
        resource,
    ))
}

/// Each native call retains every reused mirror/pin explicitly. Leases may
/// finish out of order after a managed callback parks and resumes its thread.
pub(crate) struct NativePointerLease {
    heap_id: u64,
    mirrors: Vec<usize>,
    pins: Vec<isize>,
}

impl Runtime {
    pub(crate) fn begin_native_pointer_lease(&self) -> NativePointerLease {
        NativePointerLease {
            heap_id: self.heap.id(),
            mirrors: Vec::new(),
            pins: Vec::new(),
        }
    }

    pub(crate) fn lease_native_pointer(
        &mut self,
        address: &ManagedByRef,
        lease: &mut NativePointerLease,
    ) -> Result<usize> {
        if lease.heap_id != self.heap.id() {
            return Err(invalid("native pointer lease belongs to another domain"));
        }
        // A recursive location has one base resource. Reserve ownership
        // bookkeeping before creating it; no guest call/park occurs here.
        lease
            .mirrors
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        lease
            .pins
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        // Zero is an internal owner tag for a host call with no managed frame;
        // it is never installed in the interpreter's frame stack.
        let frame = self.frames.last().map_or(0, |frame| frame.id);
        let (pointer, resource) = self.byref_to_native_in_frame(address, frame, false)?;
        match resource {
            Some(LeaseResource::Mirror(base)) if !lease.mirrors.contains(&base) => {
                let mirror = self
                    .native_memory
                    .mirrors
                    .iter_mut()
                    .find(|mirror| mirror.address == base)
                    .ok_or_else(|| invalid("native lease mirror missing"))?;
                mirror.lease_users = mirror
                    .lease_users
                    .checked_add(1)
                    .ok_or_else(|| invalid("native mirror lease count overflow"))?;
                lease.mirrors.push(base);
            }
            Some(LeaseResource::Pin(handle)) if !lease.pins.contains(&handle) => {
                let pin = self
                    .native_memory
                    .frame_pins
                    .iter_mut()
                    .find(|pin| pin.handle == handle)
                    .ok_or_else(|| invalid("native lease pin missing"))?;
                pin.lease_users = pin
                    .lease_users
                    .checked_add(1)
                    .ok_or_else(|| invalid("native pin lease count overflow"))?;
                lease.pins.push(handle);
            }
            _ => {}
        }
        Ok(pointer)
    }

    pub(crate) fn release_native_pointer_lease(&mut self, lease: NativePointerLease) -> Result<()> {
        if lease.heap_id != self.heap.id() {
            return Err(invalid("native pointer lease belongs to another domain"));
        }
        for handle in lease.pins {
            let pin = self
                .native_memory
                .frame_pins
                .iter_mut()
                .find(|pin| pin.handle == handle)
                .ok_or_else(|| invalid("native lease pin expired"))?;
            pin.lease_users = pin
                .lease_users
                .checked_sub(1)
                .ok_or_else(|| invalid("native pin lease count underflow"))?;
        }
        for address in lease.mirrors {
            let mirror = self
                .native_memory
                .mirrors
                .iter_mut()
                .find(|mirror| mirror.address == address)
                .ok_or_else(|| invalid("native lease mirror expired"))?;
            mirror.lease_users = mirror
                .lease_users
                .checked_sub(1)
                .ok_or_else(|| invalid("native mirror lease count underflow"))?;
        }
        self.retire_native_pointer_resources()
    }

    fn retire_native_pointer_resources(&mut self) -> Result<()> {
        let mut failure = None;
        for index in (0..self.native_memory.frame_pins.len()).rev() {
            let pin = &self.native_memory.frame_pins[index];
            if !pin.frame_owned && pin.lease_users == 0 {
                let pin = self.native_memory.frame_pins.remove(index);
                if let Err(error) = self.heap.free_gc_handle(pin.handle) {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
            }
        }
        for index in (0..self.native_memory.mirrors.len()).rev() {
            let mirror = &self.native_memory.mirrors[index];
            if mirror.frames.is_empty() && mirror.lease_users == 0 {
                let address = self.native_memory.mirrors.remove(index).address;
                if let Some(kind) = self
                    .native_memory
                    .allocations
                    .get(&address)
                    .map(|allocation| allocation.kind)
                {
                    if let Err(error) = self.free_native_memory(address, kind) {
                        if failure.is_none() {
                            failure = Some(error);
                        }
                    }
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn pin_address_owner(
        &mut self,
        object: ObjectRef,
        frame: u64,
        explicit: bool,
    ) -> Result<PointerResult> {
        if let Some(pin) = self
            .native_memory
            .frame_pins
            .iter_mut()
            .find(|pin| pin.frame == frame && pin.object == object)
        {
            pin.frame_owned |= explicit;
            let handle = pin.handle;
            return Ok((
                self.heap.gc_handle_address(handle)? as usize,
                Some(LeaseResource::Pin(handle)),
            ));
        }
        let layout=match self.heap.get(object)?.clone() {
            ObjectData::Array {element_type,elements,..}=>NativeObjectLayout::Array {element:self.reference_free_value_layout(&element_type)?,length:elements.len()},
            ObjectData::Boxed {ty,..}=>NativeObjectLayout::Boxed(self.reference_free_value_layout(&ty)?),
            ObjectData::String(value)=>NativeObjectLayout::String {length:value.len()},
            _=>return Err(Error::Unsupported("native address conversion requires reference-free array, box, string or field storage".into())),
        };
        self.native_memory
            .frame_pins
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let handle =
            self.heap
                .allocate_gc_handle(GcHandleKind::Pinned, Some(object), Some(layout))?;
        let address = match self.heap.gc_handle_address(handle) {
            Ok(address) => address as usize,
            Err(error) => {
                self.heap.free_gc_handle(handle)?;
                return Err(error);
            }
        };
        self.native_memory.frame_pins.push(FramePin {
            frame,
            object,
            handle,
            initializing_string: false,
            base: address,
            frame_owned: explicit,
            lease_users: 0,
        });
        Ok((address, Some(LeaseResource::Pin(handle))))
    }

    pub(in crate::runtime) fn pin_new_corlib_string(&mut self, object: ObjectRef) -> Result<()> {
        let frame = self.frames.last().ok_or_else(|| invalid("missing string allocation frame"))?.id;
        self.pin_address_owner(object, frame, true)?;
        let pin = self.native_memory.frame_pins.iter_mut()
            .find(|pin| pin.frame == frame && pin.object == object)
            .ok_or_else(|| invalid("missing allocated string pin"))?;
        pin.initializing_string = true;
        Ok(())
    }

    fn checked_utf16_pin(&self, address: usize, count: usize, write: bool) -> Result<()> {
        let frame = self.frames.last().ok_or_else(|| invalid("missing UTF-16 copy frame"))?.id;
        for pin in &self.native_memory.frame_pins {
            if pin.frame != frame || !pin.frame_owned {
                continue;
            }
            let Some(offset) = address.checked_sub(pin.base) else { continue };
            if offset % 2 != 0 { continue; }
            let length = match self.heap.get(pin.object)? {
                ObjectData::String(units) if !write || pin.initializing_string => units.len(),
                ObjectData::Array {element_type, elements, ..}
                    if *element_type == TypeHandle::builtin(3) => elements.len(),
                _ => continue,
            };
            if (offset / 2).checked_add(count).is_some_and(|end| end <= length) {
                return Ok(());
            }
        }
        Err(invalid("UTF-16 copy requires an in-frame char[] or string pin of sufficient length"))
    }

    pub(in crate::runtime) fn copy_corlib_chars(&mut self, dst: usize, src: usize, count: usize) -> Result<()> {
        if count == 0 { return Ok(()); }
        let bytes = count.checked_mul(2).ok_or_else(|| invalid("UTF-16 copy length overflow"))?;
        self.checked_utf16_pin(src, count, false)?;
        self.checked_utf16_pin(dst, count, true)?;
        let data = self.heap.read_native_bytes(src, bytes)?;
        self.heap.write_native_bytes(dst, &data)
    }

    pub(crate) fn byref_to_native(&mut self, address: &ManagedByRef) -> Result<usize> {
        let frame =
            self.frames.last().map(|frame| frame.id).ok_or_else(|| {
                invalid("native byref conversion requires an active managed frame")
            })?;
        self.byref_to_native_in_frame(address, frame, true)
            .map(|(pointer, _)| pointer)
    }

    fn byref_to_native_in_frame(
        &mut self,
        address: &ManagedByRef,
        frame: u64,
        explicit: bool,
    ) -> Result<PointerResult> {
        Ok(match address {
            ManagedByRef::Native { address, .. } => (*address, None),
            ManagedByRef::ArrayElement { array, index } => {
                let element = self.address_element_type(address)?;
                let width = self.memory_view_size(&element)?;
                let offset = index
                    .checked_mul(width)
                    .ok_or_else(|| invalid("native array offset overflow"))?;
                add_pointer_offset(self.pin_address_owner(*array, frame, explicit)?, offset)?
            }
            ManagedByRef::StringElement { string, index } => add_pointer_offset(
                self.pin_address_owner(*string, frame, explicit)?,
                index
                    .checked_mul(2)
                    .ok_or_else(|| invalid("string offset overflow"))?,
            )?,
            ManagedByRef::MemoryView(view) => { let MemoryView { owner, byte_offset, .. } = &**view; add_pointer_offset(
                self.pin_address_owner(*owner, frame, explicit)?,
                *byte_offset,
            )? },
            ManagedByRef::Boxed(object) => self.pin_address_owner(*object, frame, explicit)?,
            ManagedByRef::Reinterpreted(view) => { let Reinterpreted { base, byte_offset, .. } = &**view;
                let (pointer, resource) = self.byref_to_native_in_frame(base, frame, explicit)?;
                (pointer.wrapping_add_signed(*byte_offset), resource)
            }
            ManagedByRef::StructField { parent, field }
                if let element = self.address_element_type(parent)?
                    && self.has_byte_layout(&element)? =>
            {
                let layout = self.reference_free_value_layout(&element)?;
                let NativeValueKind::Fields(fields) = &layout.kind else {
                    return Err(invalid("native struct field parent"));
                };
                let offset = fields
                    .iter()
                    .find(|(candidate, ..)| *candidate == **field)
                    .map(|(_, offset, _)| *offset)
                    .ok_or_else(|| invalid("native struct field offset"))?;
                add_pointer_offset(
                    self.byref_to_native_in_frame(parent, frame, explicit)?,
                    offset,
                )?
            }
            source => {
                if matches!(source,ManagedByRef::Static(field) if field.owner.is_builtin()) {
                    return Err(invalid(
                        "readonly intrinsic static has no writable native address",
                    ));
                }
                let frame = match source {
                    ManagedByRef::Local { frame, .. } | ManagedByRef::Argument { frame, .. } => {
                        *frame
                    }
                    _ => frame,
                };
                if frame != 0 {
                    self.frame(frame)?;
                }
                if let Some(existing) = self
                    .native_memory
                    .mirrors
                    .iter_mut()
                    .find(|mirror| &mirror.source == source)
                {
                    if explicit {
                        existing
                            .frames
                            .try_reserve(1)
                            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                        existing.frames.insert(frame);
                    }
                    return Ok((
                        existing.address,
                        Some(LeaseResource::Mirror(existing.address)),
                    ));
                }
                let mut frames = HashSet::default();
                if explicit {
                    frames
                        .try_reserve(1)
                        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                    frames.insert(frame);
                }
                let element = self.address_element_type(source)?;
                let layout = self.reference_free_value_layout(&element)?;
                let value = self.read_byref(source)?;
                let mut raw = buffer(layout.size)?;
                encode_native_value(&layout, &value, &mut raw)?;
                let mut owners = Vec::new();
                Value::ByRef(source.clone()).visit_object_refs(|object| owners.push(object));
                let roots = owners
                    .into_iter()
                    .map(|object| self.heap.root(object))
                    .collect::<Result<Vec<_>>>()?;
                self.native_memory
                    .mirrors
                    .try_reserve(1)
                    .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                let address = self.allocate_native_memory(
                    layout.size,
                    layout.align,
                    AllocationKind::Mirror(frame),
                )?;
                self.native_memory
                    .allocations
                    .get_mut(&address)
                    .unwrap()
                    .bytes_mut()
                    .copy_from_slice(&raw);
                self.native_memory.mirrors.push(ManagedMirror {
                    address,
                    frames,
                    lease_users: 0,
                    source: source.clone(),
                    element,
                    size: layout.size,
                    layout,
                    _roots: roots,
                });
                (address, Some(LeaseResource::Mirror(address)))
            }
        })
    }

    pub(super) fn native_mirror_snapshot(&self, base: usize) -> Result<Option<Vec<u8>>> {
        let Some(mirror) = self
            .native_memory
            .mirrors
            .iter()
            .find(|mirror| mirror.address == base)
        else {
            return Ok(None);
        };
        let mut raw = buffer(mirror.size)?;
        if !self.native_mirror_current_context(&mirror.source) {
            raw.copy_from_slice(
                self.native_memory
                    .allocations
                    .get(&base)
                    .ok_or_else(|| invalid("expired native mirror"))?
                    .bytes(),
            );
            return Ok(Some(raw));
        }
        encode_native_value(&mirror.layout, &self.read_byref(&mirror.source)?, &mut raw)?;
        Ok(Some(raw))
    }

    pub(super) fn native_mirror_write(
        &mut self,
        base: usize,
        offset: usize,
        input: &[u8],
    ) -> Result<bool> {
        let Some((source, element, size)) = self
            .native_memory
            .mirrors
            .iter()
            .find(|mirror| mirror.address == base)
            .map(|mirror| (mirror.source.clone(), mirror.element.clone(), mirror.size))
        else {
            return Ok(false);
        };
        if !self.native_mirror_current_context(&source) {
            // The owning context published these bytes before parking. Its
            // stack remains private; it imports changes after reacquiring the
            // domain. No pointer to that other Runtime's Rust frame is used.
            self.native_memory
                .allocations
                .get_mut(&base)
                .ok_or_else(|| invalid("expired native mirror"))?
                .bytes_mut()[offset..offset + input.len()]
                .copy_from_slice(input);
            return Ok(true);
        }
        let layout = self.reference_free_value_layout(&element)?;
        let mut value = self.read_byref(&source)?;
        let mut raw = buffer(size)?;
        encode_native_value(&layout, &value, &mut raw)?;
        raw[offset..offset + input.len()].copy_from_slice(input);
        decode_native_value(&layout, &raw, &mut value)?;
        self.write_byref(&source, value)?;
        self.native_memory
            .allocations
            .get_mut(&base)
            .unwrap()
            .bytes_mut()
            .copy_from_slice(&raw);
        Ok(true)
    }

    pub(crate) fn sync_native_mirrors_to_native(&mut self) -> Result<()> {
        let mirrors = self
            .native_memory
            .mirrors
            .iter()
            .filter(|mirror| self.native_mirror_current_context(&mirror.source))
            .map(|mirror| {
                (
                    mirror.address,
                    mirror.source.clone(),
                    mirror.element.clone(),
                    mirror.size,
                )
            })
            .collect::<Vec<_>>();
        for (address, source, element, size) in mirrors {
            let layout = self.reference_free_value_layout(&element)?;
            let mut raw = buffer(size)?;
            encode_native_value(&layout, &self.read_byref(&source)?, &mut raw)?;
            self.native_memory
                .allocations
                .get_mut(&address)
                .ok_or_else(|| invalid("expired native mirror"))?
                .bytes_mut()
                .copy_from_slice(&raw);
        }
        Ok(())
    }

    pub(crate) fn sync_native_mirrors_from_native(&mut self) -> Result<()> {
        let mirrors = self
            .native_memory
            .mirrors
            .iter()
            .filter(|mirror| self.native_mirror_current_context(&mirror.source))
            .map(|mirror| {
                (
                    mirror.address,
                    mirror.source.clone(),
                    mirror.element.clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut pending = Vec::new();
        let mut heap_updates = HashMap::default();
        for (address, source, element) in mirrors {
            let layout = self.reference_free_value_layout(&element)?;
            let mut value = self.read_byref(&source)?;
            decode_native_value(
                &layout,
                self.native_memory
                    .allocations
                    .get(&address)
                    .ok_or_else(|| invalid("expired native mirror"))?
                    .bytes(),
                &mut value,
            )?;
            if let ManagedByRef::Field { object, field } = &source {
                let data = heap_updates
                    .entry(*object)
                    .or_insert(self.heap.get(*object)?.clone());
                let ObjectData::Instance { fields, .. } = data else {
                    return Err(invalid("native mirror field owner"));
                };
                *fields
                    .get_mut(field)
                    .ok_or_else(|| invalid("native mirror field"))? = value.clone();
            }
            pending.push((source, value));
        }
        let heap_updates = heap_updates.into_iter().collect::<Vec<_>>();
        self.heap.commit_native_updates(heap_updates)?;
        for (source, value) in pending {
            if !matches!(source, ManagedByRef::Field { .. }) {
                self.write_byref(&source, value)?;
            }
        }
        Ok(())
    }

    fn native_mirror_current_context(&self, source: &ManagedByRef) -> bool {
        match source {
            ManagedByRef::Local { frame, .. } | ManagedByRef::Argument { frame, .. } => {
                self.frames.iter().any(|candidate| candidate.id == *frame)
            }
            ManagedByRef::StructField { parent, .. } => self.native_mirror_current_context(parent),
            ManagedByRef::Reinterpreted(view) => { let Reinterpreted { base, .. } = &**view; self.native_mirror_current_context(base) },
            _ => true,
        }
    }

    pub(crate) fn sync_native_before_handoff(&mut self) -> Result<()> {
        if self.heap.has_native_pins() {
            self.heap.sync_pins_to_native()?;
        }
        if !self.native_memory.mirrors.is_empty() {
            self.sync_native_mirrors_to_native()?;
        }
        Ok(())
    }

    pub(crate) fn sync_native_after_handoff(&mut self) -> Result<()> {
        if self.heap.has_native_pins() {
            self.heap.sync_pins_from_native()?;
        }
        if !self.native_memory.mirrors.is_empty() {
            self.sync_native_mirrors_from_native()?;
        }
        Ok(())
    }

    pub(crate) fn release_native_frame(&mut self, frame: u64) -> Result<()> {
        if self.native_memory.frames_own_nothing() {
            return Ok(());
        }
        for pin in &mut self.native_memory.frame_pins {
            if pin.frame == frame {
                pin.frame_owned = false;
            }
        }
        for mirror in &mut self.native_memory.mirrors {
            mirror.frames.remove(&frame);
        }
        let result = self.retire_native_pointer_resources();
        self.native_memory.release_frame(frame);
        result
    }
}
