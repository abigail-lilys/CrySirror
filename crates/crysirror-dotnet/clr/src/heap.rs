//! An exact, non-moving mark-and-sweep managed heap.
//!
//! Collection is explicit: the executor calls it at a safe point with all
//! live frame and static values. Allocating does not unexpectedly collect
//! temporary references. Cycles are reclaimed without reference counting.

use crate::platform::Counter64;
use crate::fast_hash::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

pub use crate::value::{DelegateTarget, ObjectData};
use crate::value::{ObjectRef, Value};
use crate::{Error, Result};

#[cfg(test)]
mod budget_tests;
mod budgets;
mod gc_control;
pub use gc_control::GcControlStats;
pub(crate) use gc_control::NoGcFailure;
pub(crate) use gc_control::MAX_NO_GC_BYTES;
#[cfg(test)]
mod handle_tests;
mod handles;
mod native_storage;
mod metadata_roots;
pub(crate) use metadata_roots::MetadataRoots;
mod weak;
pub(crate) use handles::GcHandleKind;
use handles::NativeHandle;
use native_storage::NativeStorage;
pub(crate) use native_storage::is_native_padding_field;
pub(crate) use native_storage::terminated_native_bytes;
pub(crate) use native_storage::{
    decode_native_value, encode_native_value, NativeObjectLayout, NativeScalar, NativeValueKind,
    NativeValueLayout,
};
#[cfg(test)]
mod weak_tests;
use weak::{EphemeronTable, ManagedWeakTarget};

static NEXT_HEAP_ID: Counter64 = Counter64::new(1);

/// Shared packed layouts of the builtin primitive element types.
fn scalar_layout(token: u32) -> Option<Arc<crate::value::PackedLayout>> {
    use crate::value::{PackedLayout, PackedScalar, TypeHandle};
    static LAYOUTS: std::sync::OnceLock<Vec<Option<Arc<PackedLayout>>>> = std::sync::OnceLock::new();
    LAYOUTS
        .get_or_init(|| {
            (0..32)
                .map(|t| PackedScalar::of_builtin(t).map(|s| Arc::new(PackedLayout::scalar(TypeHandle::builtin(t), s))))
                .collect()
        })
        .get(token as usize)
        .cloned()
        .flatten()
}

#[derive(Clone, Debug, Default)]
pub struct HeapConfig {
    /// An optional host-selected object limit. No policy limit is imposed by
    /// default; the handle representation can address up to 2^32 slots.
    pub max_objects: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeapStats {
    pub live_objects: usize,
    pub allocated_objects: u64,
    pub reclaimed_objects: u64,
    pub collections: u64,
    pub slots: usize,
    /// Independent root registrations, not the number of cloned handles.
    pub root_registrations: usize,
    pub rooted_objects: usize,
    pub pinned_objects: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcStats {
    pub before_objects: usize,
    pub live_objects: usize,
    pub reclaimed_objects: usize,
    pub rooted_objects: usize,
    pub pinned_objects: usize,
}

#[derive(Debug)]
struct Slot {
    generation: u32,
    // Slot-vector growth must not relocate an object's storage.
    data: Option<Box<ObjectData>>,
    /// Survived a collection (old generation).
    old: bool,
    /// Old object written since the last collection (in `remembered`).
    remembered: bool,
    /// Minor-collection mark; false outside a minor collection.
    marked: bool,
    /// Payload charge at allocation, for promotion and live-byte accounting.
    bytes: u64,
}

/// Generational state: objects allocated since the last collection, and old
/// objects written since then (every mutable access path records them).
#[derive(Debug, Default)]
struct Generations {
    young: Vec<u32>,
    remembered: Vec<u32>,
    /// Payload charge of the old generation: exact after a full collection,
    /// plus promotions since.
    old_bytes: u64,
    /// `old_bytes` and live objects after the last full collection.
    old_bytes_at_full: u64,
    live_at_full: usize,
    minor_collections: u64,
}

#[derive(Clone, Copy, Debug)]
struct RootEntry {
    object: ObjectRef,
    pinned: bool,
}

#[derive(Debug, Default)]
struct RootTable {
    next_id: u64,
    entries: HashMap<u64, RootEntry>,
}

#[derive(Debug)]
struct RootRegistration {
    id: u64,
    object: ObjectRef,
    table: Weak<Mutex<RootTable>>,
}

impl Drop for RootRegistration {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            // Root cleanup must also succeed during unwinding.
            let mut table = table.lock().unwrap_or_else(|error| error.into_inner());
            table.entries.remove(&self.id);
        }
    }
}

/// A host root that remains registered until the last clone is dropped.
///
/// The registration stores identities only, never references into the heap.
/// It may safely outlive the heap; any later use of its identity in another
/// heap is rejected by the heap-id check.
#[derive(Clone, Debug)]
pub struct RootedObject {
    registration: Arc<RootRegistration>,
}

impl RootedObject {
    pub fn object(&self) -> ObjectRef {
        self.registration.object
    }
}

/// A rooted object that must not move if a relocating collector is added.
///
/// This collector does not move any object. The distinct registration records
/// the pinning contract rather than exposing an unstable native address.
#[derive(Clone, Debug)]
pub struct PinnedObject {
    registration: Arc<RootRegistration>,
}

impl PinnedObject {
    pub fn object(&self) -> ObjectRef {
        self.registration.object
    }
}

/// A weak identity. It does not keep its object alive or expose freed storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WeakObject {
    object: ObjectRef,
}

impl WeakObject {
    pub fn object(&self) -> ObjectRef {
        self.object
    }

    /// Root a live target, or return `None` if it was collected. A different
    /// heap is an error rather than an unrelated missing target.
    pub fn upgrade(&self, heap: &Heap) -> Result<Option<RootedObject>> {
        heap.check_heap(self.object)?;
        if heap.is_live(self.object) {
            heap.root(self.object).map(Some)
        } else {
            Ok(None)
        }
    }
}

#[derive(Debug)]
pub struct Heap {
    id: u64,
    config: HeapConfig,
    resource_limits: crate::resource_limits::HeapResourceLimits,
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Arc<Mutex<RootTable>>,
    live_objects: usize,
    allocated_objects: u64,
    reclaimed_objects: u64,
    collections: u64,
    gc_control: gc_control::GcControl,
    generations: Generations,
    /// Array element types by whether their values hold no references
    /// (supplied by the runtime, which knows type layouts); elements of a
    /// reference-free type are not traced.
    element_types: HashMap<crate::value::TypeHandle, bool>,
    /// Packed element layouts of reference-free value types (supplied by the
    /// runtime); primitive scalars are packed without registration.
    packed_layouts: HashMap<crate::value::TypeHandle, Arc<crate::value::PackedLayout>>,
    // These identities are NOT unconditional GC roots. The collector owns
    // their short/long-weak and conditional-edge phases explicitly.
    weak_targets: HashMap<ObjectRef, ManagedWeakTarget>,
    ephemerons: HashMap<ObjectRef, EphemeronTable>,
    gc_handles: HashMap<isize, NativeHandle>,
    native_pins: HashMap<ObjectRef, NativeStorage>,
}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

/// Free reclaimed object storage. Large graphs (arrays of boxed values)
/// take longer to free than to mark, so with native threads a worker frees
/// them after the collection returns; reclaimed storage is unreachable.
fn release(garbage: Vec<Box<ObjectData>>) {
    if garbage.is_empty() {
        return;
    }
    if crate::platform::supports_native_threads() {
        static RELEASER: std::sync::OnceLock<Option<std::sync::Mutex<std::sync::mpsc::Sender<Vec<Box<ObjectData>>>>>> = std::sync::OnceLock::new();
        let sender = RELEASER.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Vec<Box<ObjectData>>>();
            std::thread::Builder::new()
                .name("crysirror-clr-release".into())
                .spawn(move || {
                    while let Ok(batch) = rx.recv() {
                        drop(batch);
                    }
                })
                .ok()
                .map(|_| std::sync::Mutex::new(tx))
        });
        if let Some(sender) = sender {
            let sender = sender.lock().unwrap_or_else(|error| error.into_inner());
            if let Err(returned) = sender.send(garbage) {
                drop(returned.0);
            }
            return;
        }
    }
    drop(garbage);
}

impl Heap {
    pub fn new() -> Self {
        Self::with_config(HeapConfig::default())
    }

    pub fn with_config(config: HeapConfig) -> Self {
        // Never wrap: reuse could make a handle from a destroyed runtime valid
        // in a different runtime. Handles store 32 bits, so exhaustion requires
        // creating 2^32 heaps in one process.
        let id = NEXT_HEAP_ID
            .next()
            .filter(|id| u32::try_from(*id).is_ok())
            .expect("managed heap identity space exhausted");
        Self {
            id,
            config,
            resource_limits: crate::resource_limits::HeapResourceLimits::default(),
            slots: Vec::new(),
            free: Vec::new(),
            roots: Arc::new(Mutex::new(RootTable::default())),
            live_objects: 0,
            allocated_objects: 0,
            reclaimed_objects: 0,
            collections: 0,
            gc_control: gc_control::GcControl::default(),
            generations: Generations::default(),
            element_types: HashMap::default(),
            packed_layouts: HashMap::default(),
            weak_targets: HashMap::default(),
            ephemerons: HashMap::default(),
            gc_handles: HashMap::default(),
            native_pins: HashMap::default(),
        }
    }

    /// `id` as stored in object handles; construction checked that it fits.
    fn object_id(&self) -> u32 {
        self.id as u32
    }
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn allocate(&mut self, data: ObjectData) -> Result<ObjectRef> {
        if self
            .config
            .max_objects
            .is_some_and(|limit| self.live_objects >= limit)
        {
            return Err(Error::ResourceLimit(
                "host-selected managed object limit reached".into(),
            ));
        }
        let data = self.pack_elements(data);
        self.validate_shape(&data)?;
        // Reject stale/foreign children before publishing this object. Writes
        // through get_mut are checked again when traced during collection.
        let mut invalid = None;
        self.visit_children(&data, |object| {
            if invalid.is_none() {
                invalid = self.get(object).err();
            }
        });
        if let Some(error) = invalid {
            return Err(error);
        }
        self.check_allocation_budget(&data)?;
        let allocation_charge = self.prepare_gc_allocation(&data)?;
        self.generations
            .young
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let bytes = allocation_charge;

        let heap_id = self.object_id();
        let object = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            debug_assert!(slot.data.is_none());
            slot.data = Some(Box::new(data));
            slot.old = false;
            slot.remembered = false;
            slot.marked = false;
            slot.bytes = bytes;
            ObjectRef {
                heap_id,
                slot: index,
                generation: slot.generation,
            }
        } else {
            let index = u32::try_from(self.slots.len()).map_err(|_| {
                Error::ResourceLimit("managed object handle index space exhausted".into())
            })?;
            self.slots
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            self.slots.push(Slot {
                generation: 1,
                data: Some(Box::new(data)),
                old: false,
                remembered: false,
                marked: false,
                bytes,
            });
            ObjectRef {
                heap_id: self.object_id(),
                slot: index,
                generation: 1,
            }
        };
        self.generations.young.push(object.slot);
        self.live_objects += 1;
        self.allocated_objects = self.allocated_objects.saturating_add(1);
        self.commit_gc_allocation(allocation_charge);
        Ok(object)
    }

    pub fn get(&self, object: ObjectRef) -> Result<&ObjectData> {
        let index = self.index(object)?;
        // index() verifies both generation and occupancy.
        Ok(self.slots[index]
            .data
            .as_deref()
            .expect("validated occupied slot"))
    }

    /// Mutate an object without relocating it. Callers must preserve array
    /// shape and store only live references belonging to this heap. Collection
    /// validates references before changing liveness, and fails atomically if
    /// a malformed edge is found.
    ///
    /// This low-level embedding escape hatch does not enforce resource limits
    /// on mutations. [`Self::resource_usage`] measures its resulting owned
    /// storage, but cannot retroactively reject an unchecked write. Use
    /// [`Self::replace_data`] or [`Self::mutate_data`] when a mutation must be
    /// admitted transactionally under the configured heap policy.
    pub fn get_mut(&mut self, object: ObjectRef) -> Result<&mut ObjectData> {
        let index = self.index(object)?;
        Ok(self.data_mut(index))
    }

    /// Mutable storage of an occupied slot through the write barrier: an old
    /// object joins the remembered set, so a minor collection scans it for
    /// references to young objects.
    pub(super) fn data_mut(&mut self, index: usize) -> &mut ObjectData {
        self.remember(index);
        self.slots[index]
            .data
            .as_deref_mut()
            .expect("validated occupied slot")
    }

    /// The write barrier alone, for paths that borrow the slot separately.
    pub(super) fn remember(&mut self, index: usize) {
        let slot = &mut self.slots[index];
        if slot.old && !slot.remembered {
            slot.remembered = true;
            self.generations.remembered.push(index as u32);
        }
    }

    /// Whether array elements of `ty` are known to hold no references.
    pub fn element_type_known(&self, ty: &crate::value::TypeHandle) -> bool {
        ty.is_primitive_scalar() || self.element_types.contains_key(ty)
    }

    /// The packed layout of an array element type, if its arrays are packed.
    pub fn packed_layout(&self, ty: &crate::value::TypeHandle) -> Option<Arc<crate::value::PackedLayout>> {
        if ty.is_primitive_scalar() {
            return scalar_layout(ty.token);
        }
        self.packed_layouts.get(ty).cloned()
    }

    /// Pack the arrays of a reference-free value type from now on. The
    /// caller guarantees the layout matches the type's instance fields.
    pub fn note_packed_layout(&mut self, layout: Arc<crate::value::PackedLayout>) {
        self.packed_layouts.insert(layout.ty.clone(), layout);
    }

    /// Store an unpacked array of a packed element type packed. An element
    /// that does not encode (a host bug) leaves the array unpacked.
    fn pack_elements(&self, mut data: ObjectData) -> ObjectData {
        if let ObjectData::Array { element_type, elements: elements @ crate::value::Elements::Values(_), .. } = &mut data
            && let Some(layout) = self.packed_layout(element_type)
            && let Ok(packed) = crate::value::Elements::pack(layout, elements.values().expect("unpacked"))
        {
            *elements = packed;
        }
        data
    }

    /// Record whether values of an array element type hold no references.
    /// The caller guarantees the layout fact; tracing relies on it.
    pub fn note_element_type(&mut self, ty: crate::value::TypeHandle, reference_free: bool) {
        self.element_types.insert(ty, reference_free);
    }

    /// The references an object holds, skipping arrays of reference-free
    /// element types.
    #[inline]
    pub(super) fn visit_children(&self, data: &ObjectData, visitor: impl FnMut(ObjectRef)) {
        if let ObjectData::Array { element_type, .. } = data
            && self.element_types.get(element_type) == Some(&true)
        {
            return;
        }
        data.visit_object_refs(visitor);
    }

    /// Objects allocated since the last collection.
    pub fn young_object_count(&self) -> usize {
        self.generations.young.len()
    }

    /// Whether the old generation grew enough since the last full collection
    /// (twice the live objects, at least `threshold`; or twice the payload,
    /// at least `min_bytes`) that a full collection is due.
    pub fn full_collection_due(&self, threshold: usize, min_bytes: u64) -> bool {
        let g = &self.generations;
        self.live_objects - g.young.len() >= threshold.max(g.live_at_full.saturating_mul(2))
            || g.old_bytes >= min_bytes.max(g.old_bytes_at_full.saturating_mul(2))
    }

    /// A minor collection with only `vm_roots` (see [`Self::collect_minor`]).
    pub fn collect_young(&mut self, vm_roots: &[Value]) -> Result<GcStats> {
        self.collect_minor(vm_roots, &[], &MetadataRoots::default())
    }

    /// Minor collections since the heap was created.
    pub fn minor_collections(&self) -> u64 {
        self.generations.minor_collections
    }

    /// Collect the young generation: objects allocated since the last
    /// collection that are unreachable from `vm_roots`, registered roots and
    /// old objects written since then. Survivors are promoted. Weak targets,
    /// ephemeron entries, GC handles, native pins, `retained` objects
    /// (finalization candidates) and metadata-owned values are kept alive;
    /// only a full collection clears or finalizes them. Invalid reachable
    /// references abort before any object is reclaimed.
    pub(crate) fn collect_minor(&mut self, vm_roots: &[Value], retained: &[ObjectRef], metadata: &MetadataRoots) -> Result<GcStats> {
        let gc_started = crate::platform::instant_now().ok();
        let mut pending: Vec<ObjectRef> = {
            let roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
            roots.entries.values().map(|entry| entry.object).collect()
        };
        for value in vm_roots {
            value.visit_object_refs(|object| pending.push(object));
            metadata.value_roots(value, &mut pending);
        }
        pending.extend_from_slice(retained);
        for values in metadata.objects.values() {
            for value in values {
                value.visit_object_refs(|object| pending.push(object));
            }
        }
        for (&owner, entry) in &self.weak_targets {
            pending.push(owner);
            pending.extend(entry.target);
        }
        for (&owner, table) in &self.ephemerons {
            pending.push(owner);
            for (&key, entry) in &table.entries {
                pending.push(key);
                pending.extend(entry.value);
            }
        }
        pending.extend(self.gc_handles.values().filter_map(|handle| handle.target));
        pending.extend(self.native_pins.keys().copied());
        for &index in &self.generations.remembered {
            let slot = &self.slots[index as usize];
            if let Some(data) = slot.data.as_deref() {
                self.visit_children(data, |child| pending.push(child));
                let object = ObjectRef { heap_id: self.object_id(), slot: index, generation: slot.generation };
                metadata.object_roots(object, data, &mut pending);
            }
        }
        // Mark young objects; old objects are live and not traversed.
        let mut marked = Vec::new();
        let result = (|| -> Result<()> {
            while let Some(object) = pending.pop() {
                let index = self.index(object)?;
                let slot = &mut self.slots[index];
                if slot.old || slot.marked {
                    continue;
                }
                slot.marked = true;
                marked.push(index);
                let data = self.slots[index].data.as_deref().expect("validated occupied slot");
                self.visit_children(data, |child| pending.push(child));
                metadata.object_roots(object, data, &mut pending);
            }
            Ok(())
        })();
        if let Err(error) = result {
            for index in marked {
                self.slots[index].marked = false;
            }
            return Err(error);
        }
        let before_objects = self.live_objects;
        let young = std::mem::take(&mut self.generations.young);
        let reclaimable = young.len() - marked.len();
        self.free
            .try_reserve(reclaimable)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let mut promoted = 0u64;
        let mut garbage = Vec::with_capacity(reclaimable);
        for index in young {
            let slot = &mut self.slots[index as usize];
            if slot.marked {
                slot.marked = false;
                slot.old = true;
                promoted += slot.bytes;
            } else if slot.data.is_some() && !slot.old {
                garbage.extend(slot.data.take());
                if let Some(next) = slot.generation.checked_add(1) {
                    slot.generation = next;
                    self.free.push(index);
                }
            }
        }
        release(garbage);
        for index in std::mem::take(&mut self.generations.remembered) {
            self.slots[index as usize].remembered = false;
        }
        self.generations.old_bytes = self.generations.old_bytes.saturating_add(promoted);
        self.generations.minor_collections += 1;
        self.live_objects -= reclaimable;
        self.reclaimed_objects = self.reclaimed_objects.saturating_add(reclaimable as u64);
        self.collections = self.collections.saturating_add(1);
        let elapsed = gc_started.and_then(|start| crate::platform::instant_now().ok().map(|end| end.saturating_duration_since(start)));
        self.record_gc_collection(elapsed);
        Ok(GcStats { before_objects, live_objects: self.live_objects, reclaimed_objects: reclaimable, rooted_objects: 0, pinned_objects: 0 })
    }

    pub fn is_live(&self, object: ObjectRef) -> bool {
        self.index(object).is_ok()
    }

    pub fn root(&self, object: ObjectRef) -> Result<RootedObject> {
        Ok(RootedObject {
            registration: self.register_root(object, false)?,
        })
    }

    pub fn pin(&self, object: ObjectRef) -> Result<PinnedObject> {
        Ok(PinnedObject {
            registration: self.register_root(object, true)?,
        })
    }

    pub fn downgrade(&self, object: ObjectRef) -> Result<WeakObject> {
        self.index(object)?;
        Ok(WeakObject { object })
    }

    fn register_root(&self, object: ObjectRef, pinned: bool) -> Result<Arc<RootRegistration>> {
        self.index(object)?;
        let mut roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
        let id = roots.next_id;
        let next_id = id.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("managed root registration identity space exhausted".into())
        })?;
        roots
            .entries
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let registration = Arc::new(RootRegistration {
            id,
            object,
            table: Arc::downgrade(&self.roots),
        });
        roots.entries.insert(id, RootEntry { object, pinned });
        roots.next_id = next_id;
        Ok(registration)
    }

    /// Trace explicit VM roots and RAII host roots, then reclaim unreachable
    /// objects. Invalid/stale/foreign reachable references abort the collection
    /// before any object is reclaimed. Root removal during collection can only
    /// retain an object for one extra cycle.
    pub fn collect(&mut self, vm_roots: &[Value]) -> Result<GcStats> {
        self.collect_with_finalizers(vm_roots, &[])
            .map(|(stats, _)| stats)
    }

    /// Runtime finalization adds a second reachability pass. Select all
    /// unreachable candidates before marking any of them: a finalizable
    /// object's references must not hide another candidate in the same cycle.
    pub(crate) fn collect_with_finalizers(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
    ) -> Result<(GcStats, Vec<ObjectRef>)> {
        let (stats, ready, _) =
            self.collect_with_finalizer_policy(vm_roots, candidates, &HashMap::default())?;
        Ok((stats, ready))
    }

    /// Suppression is consumed only for candidates unreachable from ordinary
    /// roots, before finalizer promotion. A true policy value suppresses the
    /// candidate entirely; false leaves additional registrations to execute.
    pub(crate) fn collect_with_finalizer_policy(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
        suppressed: &HashMap<ObjectRef, bool>,
    ) -> Result<(GcStats, Vec<ObjectRef>, Vec<ObjectRef>)> {
        self.collect_with_metadata_policy(vm_roots, candidates, suppressed, &MetadataRoots::default())
    }

    pub(crate) fn collect_with_metadata_policy(
        &mut self,
        vm_roots: &[Value],
        candidates: &[ObjectRef],
        suppressed: &HashMap<ObjectRef, bool>,
        metadata: &MetadataRoots,
    ) -> Result<(GcStats, Vec<ObjectRef>, Vec<ObjectRef>)> {
        // Collection remains available on targets without a host clock.
        let gc_started = crate::platform::instant_now().ok();
        let root_entries: Vec<_> = {
            let roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
            roots.entries.values().copied().collect()
        };
        let rooted_objects = root_entries
            .iter()
            .map(|entry| entry.object)
            .collect::<HashSet<_>>()
            .len();
        let pinned_objects = root_entries
            .iter()
            .filter(|entry| entry.pinned)
            .map(|entry| entry.object)
            .collect::<HashSet<_>>()
            .len();

        let mut marked = Vec::new();
        marked
            .try_reserve_exact(self.slots.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        marked.resize(self.slots.len(), false);
        let mut pending: Vec<ObjectRef> = root_entries.iter().map(|entry| entry.object).collect();
        for value in vm_roots {
            value.visit_object_refs(|object| pending.push(object));
            metadata.value_roots(value, &mut pending);
        }

        // An ephemeron needs BOTH its table owner and its primary key. Index
        // by both prerequisites so a newly marked owner/key activates its
        // dependents, including chains that cross several tables.
        let mut dependencies: HashMap<_, Vec<_>> = HashMap::default();
        let count = self.ephemerons.values().try_fold(0usize, |count, table| {
            count
                .checked_add(table.entries.len())
                .ok_or_else(|| Error::ResourceLimit("ephemeron edge count overflow".into()))
        })?;
        dependencies
            .try_reserve(count.saturating_mul(2))
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&owner, table) in &self.ephemerons {
            for (&key, entry) in &table.entries {
                let edge = (owner, key, entry.value);
                let list = dependencies.entry(owner).or_default();
                list.try_reserve(1)
                    .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                list.push(edge);
                if key != owner {
                    let list = dependencies.entry(key).or_default();
                    list.try_reserve(1)
                        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                    list.push(edge);
                }
            }
        }
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;

        // Short weak references are severed BEFORE finalizable objects and
        // their graphs are promoted. Keep the decision separate from mutation:
        // a bad edge in the finalization pass must leave handles unchanged.
        let mut short_dead = Vec::new();
        short_dead
            .try_reserve(self.weak_targets.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&owner, entry) in &self.weak_targets {
            if !entry.track_resurrection {
                if let Some(target) = entry.target {
                    if !marked[self.index(target)?] {
                        short_dead.push(owner);
                    }
                }
            }
        }

        let mut short_handles = Vec::new();
        short_handles
            .try_reserve(self.gc_handles.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for (&id, handle) in &self.gc_handles {
            if handle.kind == GcHandleKind::Weak {
                if let Some(target) = handle.target {
                    if !marked[self.index(target)?] {
                        short_handles.push(id);
                    }
                }
            }
        }

        let mut ready = Vec::new();
        ready
            .try_reserve(candidates.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let mut consumed_suppression = Vec::new();
        consumed_suppression
            .try_reserve(suppressed.len())
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        for &object in candidates {
            if metadata.late_finalizers.contains(&object) { continue; }
            if !marked[self.index(object)?] {
                if let Some(skip_entirely) = suppressed.get(&object) {
                    consumed_suppression.push(object);
                    if *skip_entirely {
                        continue;
                    }
                }
                ready.push(object);
            }
        }
        pending.extend(ready.iter().copied());
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;
        // Loader scouts are candidates only after ordinary finalizer graphs
        // have been promoted: a pending private destructor still owns its
        // executable image and its context, even with no ordinary roots.
        for &object in candidates {
            if !metadata.late_finalizers.contains(&object) || marked[self.index(object)?] { continue; }
            if let Some(skip_entirely) = suppressed.get(&object) {
                consumed_suppression.push(object);
                if *skip_entirely { continue; }
            }
            ready.push(object);
            pending.push(object);
        }
        self.mark_with_ephemerons(&mut marked, &mut pending, &dependencies, metadata)?;

        let before_objects = self.live_objects;
        let reclaimable = self
            .slots
            .iter()
            .zip(&marked)
            .filter(|(slot, marked)| slot.data.is_some() && !**marked)
            .count();
        self.free
            .try_reserve(reclaimable)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        // All validation and fallible allocation is complete. Publish weak
        // clearing, conditional-edge pruning and object reclamation together.
        for owner in short_dead {
            self.weak_targets
                .get_mut(&owner)
                .expect("stable weak owner")
                .target = None;
        }
        for id in short_handles {
            self.gc_handles
                .get_mut(&id)
                .expect("stable explicit handle")
                .target = None;
        }
        for handle in self.gc_handles.values_mut() {
            if handle
                .target
                .is_some_and(|target| !marked[target.slot as usize])
            {
                handle.target = None;
            }
        }
        self.weak_targets.retain(|owner, entry| {
            if !marked[owner.slot as usize] {
                return false;
            }
            if entry
                .target
                .is_some_and(|target| !marked[target.slot as usize])
            {
                entry.target = None;
            }
            true
        });
        self.ephemerons.retain(|owner, table| {
            if !marked[owner.slot as usize] {
                return false;
            }
            table.entries.retain(|key, _| marked[key.slot as usize]);
            table.order.retain(|(ordinal, key)| {
                table
                    .entries
                    .get(key)
                    .is_some_and(|entry| entry.ordinal == *ordinal)
            });
            true
        });
        // Every survivor of a full collection is old; the young list and the
        // remembered set start empty.
        let mut old_bytes = 0u64;
        let mut garbage = Vec::with_capacity(reclaimable);
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.data.is_some() && !marked[index] {
                garbage.extend(slot.data.take());
                // Retire a slot on generation exhaustion. Wrapping would make
                // an ancient stale handle alias a newly allocated object.
                if let Some(next) = slot.generation.checked_add(1) {
                    slot.generation = next;
                    self.free.push(index as u32);
                }
            } else if slot.data.is_some() {
                slot.old = true;
                old_bytes += slot.bytes;
            }
            slot.remembered = false;
            slot.marked = false;
        }
        self.generations.young.clear();
        self.generations.remembered.clear();
        release(garbage);
        self.generations.old_bytes = old_bytes;
        self.generations.old_bytes_at_full = old_bytes;
        self.generations.live_at_full = self.live_objects - reclaimable;
        self.live_objects -= reclaimable;
        self.reclaimed_objects = self.reclaimed_objects.saturating_add(reclaimable as u64);
        self.collections = self.collections.saturating_add(1);
        let elapsed = gc_started.and_then(|start| crate::platform::instant_now().ok()
            .map(|end| end.saturating_duration_since(start)));
        self.record_gc_collection(elapsed);
        Ok((
            GcStats {
                before_objects,
                live_objects: self.live_objects,
                reclaimed_objects: reclaimable,
                rooted_objects,
                pinned_objects,
            },
            ready,
            consumed_suppression,
        ))
    }

    pub fn live_object_count(&self) -> usize {
        self.live_objects
    }
    /// Live objects grouped by representation and type: (kind, type,
    /// objects, logical payload bytes), largest first. Diagnostic only.
    pub fn census(&self) -> Vec<(&'static str, crate::value::TypeHandle, usize, usize)> {
        let mut rows: HashMap<(&'static str, crate::value::TypeHandle), (usize, usize)> = HashMap::default();
        for data in self.slots.iter().filter_map(|s| s.data.as_deref()) {
            let (kind, ty) = match data {
                ObjectData::Instance { ty, .. } => ("instance", ty.clone()),
                ObjectData::String(_) => ("string", crate::value::TypeHandle::builtin(14)),
                ObjectData::Array { element_type, .. } => ("array", element_type.clone()),
                ObjectData::Boxed { ty, .. } => ("boxed", ty.clone()),
                ObjectData::Delegate { ty, .. } => ("delegate", ty.clone()),
                ObjectData::Exception { ty, .. } => ("exception", ty.clone()),
                ObjectData::Reflection { ty, .. } => ("reflection", ty.clone()),
            };
            let row = rows.entry((kind, ty)).or_default();
            row.0 += 1;
            row.1 += budgets::object_payload_bytes(data).unwrap_or(0);
        }
        let mut rows: Vec<_> = rows.into_iter().map(|((k, t), (n, b))| (k, t, n, b)).collect();
        rows.sort_by(|a, b| b.3.cmp(&a.3));
        rows
    }

    pub fn stats(&self) -> HeapStats {
        let roots = self.roots.lock().unwrap_or_else(|error| error.into_inner());
        HeapStats {
            live_objects: self.live_objects,
            allocated_objects: self.allocated_objects,
            reclaimed_objects: self.reclaimed_objects,
            collections: self.collections,
            slots: self.slots.len(),
            root_registrations: roots.entries.len(),
            rooted_objects: roots
                .entries
                .values()
                .map(|entry| entry.object)
                .collect::<HashSet<_>>()
                .len(),
            pinned_objects: roots
                .entries
                .values()
                .filter(|entry| entry.pinned)
                .map(|entry| entry.object)
                .collect::<HashSet<_>>()
                .len(),
        }
    }

    fn check_heap(&self, object: ObjectRef) -> Result<()> {
        if u64::from(object.heap_id) != self.id {
            return Err(Error::InvalidHandle(format!(
                "object belongs to heap {}, expected {}",
                object.heap_id, self.id
            )));
        }
        Ok(())
    }

    fn index(&self, object: ObjectRef) -> Result<usize> {
        self.check_heap(object)?;
        let index = object.slot as usize;
        let valid = self
            .slots
            .get(index)
            .is_some_and(|slot| slot.generation == object.generation && slot.data.is_some());
        if !valid {
            return Err(Error::InvalidHandle(format!(
                "stale or unknown object slot {} generation {}",
                object.slot, object.generation
            )));
        }
        Ok(index)
    }

    fn validate_shape(&self, data: &ObjectData) -> Result<()> {
        if let ObjectData::Array {
            lengths,
            lower_bounds,
            elements,
            ..
        } = data
        {
            if lengths.is_empty() || lower_bounds.len() != lengths.len() {
                return Err(Error::InvalidProgram(
                    "array rank and bounds disagree".into(),
                ));
            }
            let count = lengths
                .iter()
                .try_fold(1usize, |count, length| count.checked_mul(*length))
                .ok_or_else(|| {
                    Error::ResourceLimit("array dimensions overflow address space".into())
                })?;
            if count != elements.len() {
                return Err(Error::InvalidProgram(
                    "array dimensions and storage length disagree".into(),
                ));
            }
            for (&length, &lower) in lengths.iter().zip(lower_bounds) {
                if length > 0 {
                    let span = isize::try_from(length - 1).map_err(|_| {
                        Error::ResourceLimit("array bound exceeds native integer range".into())
                    })?;
                    if lower.checked_add(span).is_none() {
                        return Err(Error::ResourceLimit(
                            "array upper bound overflows native integer".into(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_generation_retires_slot_instead_of_wrapping() {
        let mut heap = Heap::new();
        let object = heap.allocate(ObjectData::String(Vec::new())).unwrap();
        heap.slots[object.slot as usize].generation = u32::MAX;
        heap.collect(&[]).unwrap();
        let replacement = heap.allocate(ObjectData::String(Vec::new())).unwrap();
        assert_ne!(replacement.slot, object.slot);
        assert!(heap
            .get(ObjectRef {
                generation: u32::MAX,
                ..object
            })
            .is_err());
    }
}
