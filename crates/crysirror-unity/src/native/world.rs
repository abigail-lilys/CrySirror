// SPDX-License-Identifier: MPL-2.0
//! Native object registry of a standalone player: every `UnityEngine.Object`
//! with its managed wrapper, the GameObject/Transform hierarchy, components,
//! scripts, assets and loaded scenes. Instance ids are the registry keys;
//! the wrapper cache holds the id while the native object is alive.
use crate::managed::Fields;
use crysirror_dotnet::clr::{Error, ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use crysirror_dotnet::clr::fast_hash::HashMap;

/// Transform rotations are unit quaternions. Normalizing the default
/// all-zero managed Quaternion directly would poison the whole subtree.
pub(crate) fn unit_rotation(q: Quat) -> Quat {
    glam::Vec4::from_array(q.to_array()).try_normalize().map_or(Quat::IDENTITY, Quat::from_vec4)
}

#[cfg(test)]
#[test]
fn transform_rotation_zero_and_scaled_inputs() {
    assert_eq!(unit_rotation(Quat::from_array([0.; 4])), Quat::IDENTITY);
    let r = Quat::from_rotation_y(1.2);
    let q = unit_rotation(r * 0.5);
    assert!(q.abs_diff_eq(r, 1e-6));
    assert!(Mat4::from_quat(q).is_finite());
}

/// Display label for a shared World entity. Unity permits anonymous objects and
/// arbitrarily long names; script-visible names stay on the Unity object.
pub(crate) fn entity_label(name: &str, id: i32) -> String {
    if name.is_empty() {
        return format!("Unity object {id}");
    }
    name[..name.floor_char_boundary(256.min(name.len()))].to_owned()
}

#[cfg(test)]
#[test]
fn world_labels_preserve_unity_names_within_the_service_limit() {
    assert_eq!(entity_label("", 12), "Unity object 12");
    assert_eq!(entity_label("主相机", 5), "主相机");
    assert_eq!(entity_label(&"树".repeat(90), 41), "树".repeat(85));
}

pub(crate) mod legacy_views;
pub(crate) mod reference;

pub(crate) const CLASS_GAME_OBJECT: i32 = 1;
pub(crate) const CLASS_TRANSFORM: i32 = 4;
pub(crate) const CLASS_MONO_BEHAVIOUR: i32 = 114;
pub(crate) const CLASS_RECT_TRANSFORM: i32 = 224;

/// Scene handle of objects moved by `DontDestroyOnLoad`.
pub(crate) const PERSISTENT_SCENE: i32 = -1;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RectData {
    pub anchor_min: Vec2,
    pub anchor_max: Vec2,
    pub anchored_position: Vec2,
    pub size_delta: Vec2,
    pub pivot: Vec2,
}

impl Default for RectData {
    fn default() -> Self {
        Self {
            anchor_min: Vec2::splat(0.5),
            anchor_max: Vec2::splat(0.5),
            anchored_position: Vec2::ZERO,
            size_delta: Vec2::splat(100.0),
            pivot: Vec2::splat(0.5),
        }
    }
}

#[derive(Debug)]
pub(crate) struct GameObject {
    pub components: Vec<i32>,
    pub layer: i32,
    pub tag: String,
    pub active_self: bool,
    pub scene: i32,
}

#[derive(Debug)]
pub(crate) struct Transform {
    pub go: i32,
    pub parent: Option<i32>,
    pub children: Vec<i32>,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub rect: Option<RectData>,
    pub has_changed: bool,
}

/// A built-in component. Its serialized fields are retained for the
/// subsystems (rendering, audio, UI) that interpret them.
#[derive(Debug)]
pub(crate) struct Component {
    pub go: i32,
    pub enabled: bool,
    pub fields: Fields,
    /// Serialized file the component came from (resolves its PPtrs).
    pub file: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct Script {
    pub go: Option<i32>,
    pub enabled: bool,
    pub awoken: bool,
    pub enable_called: bool,
    pub started: bool,
    pub destroying: bool,
}

#[derive(Debug)]
pub(crate) struct Asset {
    /// Serialized source and decoded fields (lazily decoded payloads such as
    /// pixels are owned by the subsystem caches keyed by instance id).
    pub source: Option<crate::native::assets::Source>,
    pub fields: Option<Fields>,
}

#[derive(Debug)]
pub(crate) enum Kind {
    GameObject(GameObject),
    Transform(Transform),
    Component(Component),
    Script(Script),
    Asset(Asset),
}

pub(crate) struct Obj {
    pub wrapper: RootedObject,
    instance_id: i32,
    marshal_handle: Option<isize>,
    pub class: i32,
    pub ty: TypeHandle,
    pub name: String,
    pub hide_flags: i32,
    pub kind: Kind,
    /// Original class 198 module storage, shared until a component property write.
    pub particle_source: Option<std::sync::Arc<super::assets::ParticleSource>>,
    /// World revision of this object's last mutable access.
    pub rev: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct SceneInfo {
    pub handle: i32,
    pub name: String,
    pub path: String,
    pub build_index: i32,
    pub loaded: bool,
    pub source_file: Option<usize>,
    pub realtime_gi_2017: Option<Box<super::realtime_gi_2017::SceneGi>>,
    pub roots: Vec<i32>,
}

/// Last capsule movement for a live CharacterController.
#[derive(Clone, Copy, Default)]
pub(crate) struct CharacterMotion {
    pub flags: i32,
    pub velocity: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destruction607 {
    Mark,
    Unverified,
}

/// Persistent class id of ArticulationBody.
pub(crate) const ARTICULATION: i32 = 171741748;

pub(crate) struct World {
    reference: std::sync::OnceLock<reference::Layout>,
    pub objects: HashMap<i32, Obj>,
    /// Only enabled by an IL2CPP bridge. Invalidate the native object header
    /// before managed code resumes, independently of CLR garbage collection.
    #[cfg(feature = "il2cpp-guest")]
    pub retired_guest_objects: Option<Vec<i32>>,
    pub by_wrapper: HashMap<ObjectRef, i32>,
    resource_instance_ids: HashMap<super::assets::Source, i32>,
    republished_resources: HashMap<i32, i32>,
    marshal_owners: HashMap<isize, i32>,
    /// Rigidbody and ArticulationBody components.
    pub rigidbodies: BTreeSet<i32>,
    /// 3D joints and articulation links.
    pub joints: BTreeSet<i32>,
    pub physics_colliders: BTreeSet<i32>,
    pub(crate) character_motion: HashMap<i32, CharacterMotion>,
    pub(crate) managed_references: HashMap<i32, std::collections::BTreeMap<i64, ObjectRef>>,
    pub(crate) dispatch: super::bind::object_dispatcher::Dispatchers,
    // PhysicsCore2D tracks independent dirty channels, not Transform.hasChanged.
    pub(crate) transform_watchers: BTreeMap<i32, u8>,
    pub(crate) transform_change_mode: i32,
    pub(crate) destruction607: HashMap<i32, Destruction607>,
    // Physics queries preserve registration order, including ties between
    // overlapping hits. The set above is ordered by instance id instead.
    query_colliders: std::cell::OnceCell<Vec<i32>>,
    /// Animator-owned bones remain available to skinning but leave the public hierarchy.
    pub hidden_bones: std::collections::HashMap<i32,i32>,
    /// Rigidbody2D and Collider2D components.
    pub physics_2d: BTreeSet<i32>,
    pub script_execution_order: HashMap<TypeHandle, i32>,
    next_id: i32,
    pub scenes: Vec<SceneInfo>,
    pub active_scene: i32,
    historical_tags: Option<ActiveTagOrder>,
    pub persistent_roots: Vec<i32>,
    next_scene: i32,
    /// Objects in creation order (component callbacks follow it).
    pub order: Vec<i32>,
    shaders: std::cell::OnceCell<Vec<i32>>,
    /// Native components in registration order. Stores only IDs, one per live
    /// component; enabled state and hierarchy are read at the point of use.
    component_classes: std::cell::OnceCell<HashMap<i32, Vec<i32>>>,
    pub(crate) legacy_views: Option<legacy_views::LegacyViews>,
    pub pending_starts: BTreeSet<i32>,
    /// Screen size in pixels (root canvases are driven from it).
    pub screen: Vec2,
    /// Bumped by every mutable object access; invalidates `derived`.
    revision: u64,
    derived: std::cell::RefCell<Derived>,
    /// Bumped when objects are added/removed or a script changes owner;
    /// invalidates general object membership queries.
    pub membership: u64,
    reparented: u64,
    /// Script-only generation. A new texture or mesh cannot affect callback order.
    pub script_generation: u64,
    pub(super) callback_order: std::cell::RefCell<(u64, Vec<i32>)>,
}

/// Hierarchy results memoized between mutations of the registry.
#[derive(Default)]
struct Derived {
    revision: u64,
    world: HashMap<i32, Mat4>,
    inverse: HashMap<i32, Mat4>,
    rect_size: HashMap<i32, Vec2>,
}

fn host(m: impl Into<String>) -> Error {
    Error::Host(m.into())
}

pub(crate) type R<T> = Result<T, Error>;

/// Historical tagged-active objects are visited in native registration order.
#[derive(Default)]
struct ActiveTagOrder {
    local_activation: bool,
    by_id: HashMap<i32, u64>,
    by_rank: BTreeMap<u64, i32>,
    next: u64,
}

impl ActiveTagOrder {
    fn unlink(&mut self, id: i32) {
        if let Some(rank) = self.by_id.remove(&id) {
            self.by_rank.remove(&rank);
        }
    }

    fn append(&mut self, id: i32, reorder: bool) -> R<()> {
        if !reorder && self.by_id.contains_key(&id) {
            return Ok(());
        }
        let rank = self.next;
        self.next = rank.checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("Unity tag ordering".into()))?;
        self.unlink(id);
        self.by_id.insert(id, rank);
        self.by_rank.insert(rank, id);
        Ok(())
    }
}

impl World {
    pub fn new() -> Self {
        Self {
            reference: Default::default(),
            objects: HashMap::default(),
            #[cfg(feature = "il2cpp-guest")]
            retired_guest_objects: None,
            by_wrapper: HashMap::default(),
            resource_instance_ids: HashMap::default(),
            republished_resources: HashMap::default(),
            marshal_owners: HashMap::default(),
            rigidbodies: Default::default(),
            joints: Default::default(),
            physics_colliders: Default::default(),
            character_motion: Default::default(),
            managed_references: Default::default(),
            dispatch: Default::default(),
            transform_watchers: Default::default(),
            // PhysicsCoreSettings2D..ctor and the no-manager path in 6000.7.
            transform_change_mode: 2,
            destruction607: Default::default(),
            query_colliders: Default::default(),
            hidden_bones: Default::default(),
            physics_2d: Default::default(),
            script_execution_order: HashMap::default(),
            next_id: -2,
            scenes: Vec::new(),
            active_scene: 0,
            historical_tags: None,
            persistent_roots: Vec::new(),
            next_scene: 1,
            order: Vec::new(),
            component_classes: Default::default(),
            shaders: Default::default(),
            legacy_views: None,
            pending_starts: Default::default(),
            screen: Vec2::new(1280.0, 720.0),
            revision: 1,
            membership: 1,
            reparented: 0,
            script_generation: 1,
            callback_order: Default::default(),
            derived: Default::default(),
        }
    }

    /// Instance ids: assets loaded from files use positive ids, runtime
    /// objects negative even ids, as in the native player.
    pub fn allocate_id(&mut self, asset: bool) -> i32 {
        if asset {
            let id = -self.next_id + 1;
            self.next_id -= 2;
            id
        } else {
            let id = self.next_id;
            self.next_id -= 2;
            id
        }
    }

    pub fn insert(
        &mut self,
        vm: &mut Runtime,
        id: i32,
        wrapper: ObjectRef,
        class: i32,
        ty: TypeHandle,
        name: String,
        kind: Kind,
    ) -> R<i32> {
        if self.objects.len() >= crate::MAX_OBJECTS {
            return Err(Error::ResourceLimit("Unity object limit".into()));
        }
        self.set_wrapper(vm, wrapper, id)?;
        let rooted = vm.root(wrapper)?;
        self.by_wrapper.insert(wrapper, id);
        self.revision += 1;
        self.membership += 1;
        if matches!(&kind, Kind::Script(_)) {
            self.script_generation += 1;
        }
        if matches!(&kind, Kind::Component(_)) {
            self.component_classes.take();
        }
        let previous = self.objects.insert(
            id,
            Obj {
                wrapper: rooted,
                instance_id: id,
                marshal_handle: None,
                class,
                ty,
                name,
                hide_flags: 0,
                kind,
                particle_source: None,
                rev: self.revision,
            },
        );
        if previous.is_some() {
            self.shaders.take();
        } else if class == super::bind::material::CLASS_SHADER {
            if let Some(ids) = self.shaders.get_mut() { ids.push(id); }
        }
        if let Some(previous) = previous {
            self.release_marshal_handle(vm, previous.wrapper.object(), previous.marshal_handle)?;
        }
        if class == legacy_views::CLASS
            && let Some(views) = &mut self.legacy_views
        {
            views.count += 1;
        }
        if class == 54 || class == ARTICULATION { self.rigidbodies.insert(id); }
        if crate::native::bind::is_joint(class) { self.joints.insert(id); }
        if matches!(class,64|65|135|136|143|146|154) {
            self.physics_colliders.insert(id);
            if let Some(ids) = self.query_colliders.get_mut() { ids.push(id); }
        }
        if crate::native::bind::physics2d::tracked_class(class) { self.physics_2d.insert(id); }
        self.order.push(id);
        if class == CLASS_GAME_OBJECT {
            self.sync_historical_tag(id, false)?;
        }
        Ok(id)
    }

    /// Only cache membership. Object.name may change without re-registration.
    pub fn named_shader(&self, name: &str) -> Option<i32> {
        let shaders = self.shaders.get_or_init(|| self.order.iter().copied()
            .filter(|id| self.objects.get(id).is_some_and(|o| o.class == super::bind::material::CLASS_SHADER))
            .collect());
        shaders.iter().copied().find(|id| self.objects.get(id).is_some_and(|o| o.name == name))
    }

    pub fn ordered_colliders(&self) -> &[i32] {
        self.query_colliders.get_or_init(|| self.order.iter().copied()
            .filter(|id| self.physics_colliders.contains(id)).collect())
    }

    pub fn component_ids(&self, class: i32) -> &[i32] {
        let classes = self.component_classes.get_or_init(|| {
            let mut by_class = HashMap::<i32, Vec<i32>>::default();
            for &id in &self.order {
                if let Some(obj) = self.objects.get(&id)
                    && matches!(obj.kind, Kind::Component(_))
                {
                    by_class.entry(obj.class).or_default().push(id);
                }
            }
            by_class
        });
        classes.get(&class).map_or(&[], Vec::as_slice)
    }

    pub fn id(&self, value: &Value) -> R<i32> {
        match value {
            Value::Object(o) => self
                .by_wrapper
                .get(o)
                .copied()
                .ok_or_else(|| destroyed()),
            Value::Null => Err(null_reference()),
            other => Err(host(format!("expected a Unity object, got {}", other.kind()))),
        }
    }
    pub fn try_id(&self, value: &Value) -> Option<i32> {
        match value {
            Value::Object(o) => self.by_wrapper.get(o).copied(),
            _ => None,
        }
    }
    pub fn obj(&self, id: i32) -> R<&Obj> {
        self.objects.get(&id).ok_or_else(destroyed)
    }
    pub fn obj_mut(&mut self, id: i32) -> R<&mut Obj> {
        self.revision += 1;
        let revision = self.revision;
        let o = self.objects.get_mut(&id).ok_or_else(destroyed)?;
        o.rev = revision;
        Ok(o)
    }
    pub(crate) fn instance_id(&self, generation: i32) -> R<i32> {
        Ok(self.obj(generation)?.instance_id)
    }

    pub(crate) fn generation_from_instance_id(&self, instance: i32) -> Option<i32> {
        self.republished_resources.get(&instance).copied().or_else(|| {
            self.objects.get(&instance).filter(|o| o.instance_id == instance).map(|_| instance)
        })
    }

    pub(crate) fn retain_resource_instance_id(&mut self, source: super::assets::Source, instance: i32) {
        self.resource_instance_ids.entry(source).or_insert(instance);
    }

    pub(crate) fn publish_resource_instance_id(&mut self, source: super::assets::Source, generation: i32) {
        if let Some(&instance) = self.resource_instance_ids.get(&source)
            && let Some(obj) = self.objects.get_mut(&generation)
        {
            obj.instance_id = instance;
            self.republished_resources.insert(instance, generation);
        }
    }

    pub fn wrapper(&self, id: i32) -> R<Value> {
        Ok(Value::Object(self.obj(id)?.wrapper.object()))
    }
    pub fn wrapper_opt(&self, id: Option<i32>) -> Value {
        id.and_then(|id| self.objects.get(&id))
            .map_or(Value::Null, |o| Value::Object(o.wrapper.object()))
    }

    pub(crate) fn replace_wrapper(&mut self, vm: &mut Runtime, id: i32, wrapper: ObjectRef) -> R<()> {
        let previous = self.obj(id)?.wrapper.object();
        let rooted = vm.root(wrapper)?;
        self.set_wrapper(vm, wrapper, id)?;
        let obj = self.obj_mut(id)?;
        let handle = obj.marshal_handle.take();
        let _previous_root = std::mem::replace(&mut obj.wrapper, rooted);
        self.by_wrapper.remove(&previous);
        self.by_wrapper.insert(wrapper, id);
        let _ = self.set_wrapper(vm, previous, 0);
        self.release_marshal_handle(vm, previous, handle)
    }

    /// Cache the borrowed CLR handle read by the original managed wrappers.
    pub(crate) fn marshal_handle(&mut self, vm: &mut Runtime, id: i32) -> R<isize> {
        let obj = self.objects.get_mut(&id).ok_or_else(destroyed)?;
        let wrapper = obj.wrapper.object();
        if let Some(handle) = obj.marshal_handle
            && vm.gc_handle_targets(handle, wrapper)
        {
            return Ok(handle);
        }
        self.marshal_owners.try_reserve(1)
            .map_err(|_| Error::ResourceLimit("Unity managed return handles".into()))?;
        let handle = vm.create_rooted_gc_handle(wrapper)?;
        if let Some(old) = obj.marshal_handle.replace(handle) {
            self.marshal_owners.remove(&old);
        }
        self.marshal_owners.insert(handle, id);
        Ok(handle)
    }

    pub(crate) fn resolve_marshal_handle(&self, vm: &mut Runtime, handle: isize) -> R<Value> {
        let id = self.marshal_owners.get(&handle).copied().ok_or_else(destroyed)?;
        let obj = self.obj(id)?;
        if !vm.gc_handle_targets(handle, obj.wrapper.object()) {
            return Err(destroyed());
        }
        vm.materialize_gc_handle(handle)
    }

    fn release_marshal_handle(&mut self, vm: &mut Runtime, wrapper: ObjectRef, handle: Option<isize>) -> R<()> {
        if let Some(handle) = handle {
            self.marshal_owners.remove(&handle);
            if vm.gc_handle_targets(handle, wrapper) {
                vm.free_gc_handle(handle)?;
            }
        }
        Ok(())
    }

    pub fn go(&self, id: i32) -> R<&GameObject> {
        match &self.obj(id)?.kind {
            Kind::GameObject(g) => Ok(g),
            _ => Err(host("object is not a GameObject")),
        }
    }
    pub fn go_mut(&mut self, id: i32) -> R<&mut GameObject> {
        match &mut self.obj_mut(id)?.kind {
            Kind::GameObject(g) => Ok(g),
            _ => Err(host("object is not a GameObject")),
        }
    }
    pub fn tr(&self, id: i32) -> R<&Transform> {
        match &self.obj(id)?.kind {
            Kind::Transform(t) => Ok(t),
            _ => Err(host("object is not a Transform")),
        }
    }
    pub fn tr_mut(&mut self, id: i32) -> R<&mut Transform> {
        match &mut self.obj_mut(id)?.kind {
            Kind::Transform(t) => Ok(t),
            _ => Err(host("object is not a Transform")),
        }
    }

    /// The GameObject owning a component (or the GameObject itself).
    pub fn owner(&self, id: i32) -> R<i32> {
        match &self.obj(id)?.kind {
            Kind::GameObject(_) => Ok(id),
            Kind::Transform(t) => Ok(t.go),
            Kind::Component(c) => Ok(c.go),
            Kind::Script(s) => s.go.ok_or_else(|| host("ScriptableObject has no GameObject")),
            Kind::Asset(_) => Err(host("asset has no GameObject")),
        }
    }
    pub fn transform_of(&self, go: i32) -> R<i32> {
        self.go(go)?
            .components
            .first()
            .copied()
            .ok_or_else(|| host("GameObject without Transform"))
    }

    pub fn active_in_hierarchy(&self, go: i32) -> bool {
        if self.uses_local_activation() {
            return self.go(go).is_ok_and(|object| object.active_self);
        }
        let mut current = Some(go);
        while let Some(g) = current {
            let Ok(data) = self.go(g) else { return false };
            if !data.active_self {
                return false;
            }
            current = self
                .transform_of(g)
                .ok()
                .and_then(|t| self.tr(t).ok())
                .and_then(|t| t.parent)
                .and_then(|p| self.tr(p).ok())
                .map(|p| p.go);
        }
        true
    }

    pub fn new_scene(&mut self, name: &str, path: &str, build_index: i32) -> i32 {
        let handle = self.next_scene;
        self.next_scene += 1;
        self.scenes.push(SceneInfo {
            handle,
            name: name.into(),
            path: path.into(),
            build_index,
            source_file: None,
            realtime_gi_2017: None,
            loaded: false,
            roots: Vec::new(),
        });
        handle
    }
    pub fn scene(&self, handle: i32) -> Option<&SceneInfo> {
        self.scenes.iter().find(|s| s.handle == handle)
    }
    pub fn scene_mut(&mut self, handle: i32) -> Option<&mut SceneInfo> {
        self.scenes.iter_mut().find(|s| s.handle == handle)
    }
    pub fn roots_mut(&mut self, scene: i32) -> Option<&mut Vec<i32>> {
        if scene == PERSISTENT_SCENE {
            return Some(&mut self.persistent_roots);
        }
        self.scene_mut(scene).map(|s| &mut s.roots)
    }
    pub fn roots(&self, scene: i32) -> Vec<i32> {
        if scene == PERSISTENT_SCENE {
            return self.persistent_roots.clone();
        }
        self.scene(scene).map(|s| s.roots.clone()).unwrap_or_default()
    }

    /// Size of a RectTransform's rect (parents first; a root rect uses its sizeDelta).
    /// The memo table, emptied when the registry changed since its last use.
    fn derived(&self) -> std::cell::RefMut<'_, Derived> {
        let mut d = self.derived.borrow_mut();
        if d.revision != self.revision {
            d.world.clear();
            d.inverse.clear();
            d.rect_size.clear();
            d.revision = self.revision;
        }
        d
    }
    pub fn rect_size(&self, tr: i32) -> Vec2 {
        if let Some(&size) = self.derived().rect_size.get(&tr) {
            return size;
        }
        let size = self.rect_size_uncached(tr);
        self.derived().rect_size.insert(tr, size);
        size
    }
    fn rect_size_uncached(&self, tr: i32) -> Vec2 {
        let Ok(t) = self.tr(tr) else { return Vec2::ZERO };
        let Some(r) = &t.rect else { return Vec2::ZERO };
        match t.parent {
            Some(p) if self.tr(p).is_ok_and(|p| p.rect.is_some()) => {
                self.rect_size(p) * (r.anchor_max - r.anchor_min) + r.size_delta
            }
            _ => r.size_delta,
        }
    }

    /// `RectTransform.rect`: x, y (min corner relative to the pivot), width, height.
    pub fn rect(&self, tr: i32) -> [f32; 4] {
        let size = self.rect_size(tr);
        let pivot = self.tr(tr).ok().and_then(|t| t.rect.as_ref().map(|r| r.pivot)).unwrap_or(Vec2::splat(0.5));
        [-pivot.x * size.x, -pivot.y * size.y, size.x, size.y]
    }

    /// The parent-space point the anchors and pivot of a child rect refer to.
    fn anchor_reference(&self, tr: i32) -> Option<Vec2> {
        let t = self.tr(tr).ok()?;
        let r = t.rect.as_ref()?;
        let p = t.parent?;
        self.tr(p).ok()?.rect.as_ref()?;
        let pr = self.rect(p);
        let anchor = r.anchor_min + (r.anchor_max - r.anchor_min) * r.pivot;
        Some(Vec2::new(pr[0] + pr[2] * anchor.x, pr[1] + pr[3] * anchor.y))
    }

    /// Local position; a child RectTransform's x/y follow its anchors.
    pub fn local_position(&self, tr: i32) -> R<Vec3> {
        let t = self.tr(tr)?;
        if let (Some(r), Some(reference)) = (&t.rect, self.anchor_reference(tr)) {
            let xy = reference + r.anchored_position;
            return Ok(Vec3::new(xy.x, xy.y, t.position.z));
        }
        Ok(t.position)
    }

    pub fn set_local_position(&mut self, tr: i32, p: Vec3) -> R<()> {
        if !p.is_finite() {
            log::warn!("Unity Transform {tr}: rejected non-finite local position {p:?}");
            return Ok(());
        }
        let reference = self.anchor_reference(tr);
        let t = self.tr_mut(tr)?;
        match (&mut t.rect, reference) {
            (Some(r), Some(reference)) => {
                r.anchored_position = Vec2::new(p.x, p.y) - reference;
                t.position.z = p.z;
            }
            _ => t.position = p,
        }
        self.mark_position_changed(tr);
        Ok(())
    }

    /// Local matrix of a transform (TRS).
    pub fn local_matrix(&self, tr: i32) -> R<Mat4> {
        let t = self.tr(tr)?;
        Ok(Mat4::from_scale_rotation_translation(t.scale, t.rotation, self.local_position(tr)?))
    }
    pub fn world_matrix(&self, tr: i32) -> R<Mat4> {
        self.hierarchy_matrix::<false>(tr)
    }

    pub fn world_to_local(&self, tr: i32) -> R<Mat4> {
        self.hierarchy_matrix::<true>(tr)
    }

    fn hierarchy_matrix<const INVERSE: bool>(&self, tr: i32) -> R<Mat4> {
        fn cache<const INVERSE: bool>(d: &mut Derived) -> &mut HashMap<i32, Mat4> {
            if INVERSE { &mut d.inverse } else { &mut d.world }
        }
        // Walk up to the nearest memoized ancestor, then compose downwards.
        if let Some(&m) = cache::<INVERSE>(&mut self.derived()).get(&tr) {
            return Ok(m);
        }
        let mut chain = vec![tr];
        let mut base = Mat4::IDENTITY;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            if chain.len() > 4096 {
                return Err(host("cyclic transform hierarchy"));
            }
            if let Some(&m) = cache::<INVERSE>(&mut self.derived()).get(&p) {
                base = m;
                break;
            }
            chain.push(p);
            parent = self.tr(p)?.parent;
        }
        for &t in chain.iter().rev() {
            if INVERSE {
                // Unity 6000.7 Linux x64, worldToLocalMatrix (0x28cb590) and
                // InverseTransformPoint (0xe05dfe): mask tiny scale axes
                // independently at each level. Inverting the combined matrix
                // poisons every axis when a UI parent collapses to zero.
                let node = self.tr(t)?;
                let inv = Vec3::from_array(node.scale.to_array().map(|v| {
                    if v.abs() < 1e-9 { 0. } else { v.recip() }
                }));
                base = Mat4::from_scale(inv) * Mat4::from_quat(node.rotation.inverse())
                    * Mat4::from_translation(-self.local_position(t)?) * base;
            } else {
                base *= self.local_matrix(t)?;
            }
            cache::<INVERSE>(&mut self.derived()).insert(t, base);
        }
        Ok(base)
    }
    pub fn world_rotation(&self, tr: i32) -> R<Quat> {
        let mut q = self.tr(tr)?.rotation;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            q = self.tr(p)?.rotation * q;
            parent = self.tr(p)?.parent;
        }
        Ok(q)
    }
    pub fn world_position(&self, tr: i32) -> R<Vec3> {
        Ok(self.world_matrix(tr)?.w_axis.truncate())
    }
    pub fn parent_matrix(&self, tr: i32) -> R<Mat4> {
        match self.tr(tr)?.parent {
            Some(p) => self.world_matrix(p),
            None => Ok(Mat4::IDENTITY),
        }
    }
    pub fn lossy_scale(&self, tr: i32) -> R<Vec3> {
        let mut s = self.tr(tr)?.scale;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            s *= self.tr(p)?.scale;
            parent = self.tr(p)?.parent;
        }
        Ok(s)
    }
    pub fn mark_changed(&mut self, tr: i32) {
        self.mark_channels(tr, 7, false, false);
    }
    pub(crate) fn mark_position_changed(&mut self, tr: i32) {
        self.mark_channels(tr, 1, false, false);
    }
    pub(crate) fn mark_rotation_changed(&mut self, tr: i32) {
        self.mark_channels(tr, 2, false, false);
    }
    pub(crate) fn mark_scale_changed(&mut self, tr: i32) {
        self.mark_channels(tr, 4, false, false);
    }
    pub(crate) fn mark_animated(&mut self, tr: i32, channels: u8) {
        self.mark_channels(tr, channels & 7, true, false);
    }
    // Channels: position, rotation, scale. A parent's rotation or scale
    // invalidates descendant positions, but never their local TRS.
    fn mark_channels(&mut self, tr: i32, local: u8, animation: bool, reparent: bool) {
        let world = if reparent { 7 } else { local };
        let mut pending = vec![tr];
        while let Some(t) = pending.pop() {
            self.dispatch.transform(t, world != 0, t == tr && local != 0, t == tr && reparent);
            if let Some(bits) = self.transform_watchers.get_mut(&t) {
                *bits |= if t == tr {
                    world | (local << 3) | ((animation as u8) << 6)
                } else {
                    world | u8::from(world != 0)
                };
            }
            if let Ok(data) = self.tr_mut(t) {
                data.has_changed = true;
                pending.extend(data.children.iter().copied());
            }
        }
    }

    pub fn set_world_position(&mut self, tr: i32, p: Vec3) -> R<()> {
        let local = match self.tr(tr)?.parent {
            Some(parent) => self.world_to_local(parent)?.transform_point3(p),
            None => p,
        };
        self.set_local_position(tr, local)
    }
    pub fn set_world_rotation(&mut self, tr: i32, q: Quat) -> R<()> {
        let parent = match self.tr(tr)?.parent {
            Some(p) => self.world_rotation(p)?,
            None => Quat::IDENTITY,
        };
        self.set_local_rotation(tr, parent.inverse() * q)
    }

    pub fn set_local_rotation(&mut self, tr: i32, q: Quat) -> R<()> {
        if !q.is_finite() {
            log::warn!("Unity Transform {tr}: rejected non-finite rotation {q:?}");
            return Ok(());
        }
        self.tr_mut(tr)?.rotation = unit_rotation(q);
        self.mark_rotation_changed(tr);
        Ok(())
    }

    /// Reparent, keeping world placement when requested.
    /// Changes when objects are created, destroyed or moved to a parent.
    pub fn hierarchy_revision(&self) -> (u64, u64) {
        (self.membership, self.reparented)
    }

    pub fn set_parent(&mut self, tr: i32, parent: Option<i32>, world_stays: bool) -> R<()> {
        if parent == self.tr(tr)?.parent {
            return Ok(());
        }
        if let Some(p) = parent {
            let mut cursor = Some(p);
            while let Some(c) = cursor {
                if c == tr {
                    return Err(host("cannot parent a transform to its descendant"));
                }
                cursor = self.tr(c)?.parent;
            }
        }
        let (world, rotation, lossy) = if world_stays {
            (
                Some(self.world_position(tr)?),
                Some(self.world_rotation(tr)?),
                Some(self.lossy_scale(tr)?),
            )
        } else {
            (None, None, None)
        };
        self.reparented += 1;
        let go = self.tr(tr)?.go;
        match self.tr(tr)?.parent {
            Some(old) => self.tr_mut(old)?.children.retain(|&c| c != tr),
            None => {
                let scene = self.go(go)?.scene;
                if let Some(roots) = self.roots_mut(scene) {
                    roots.retain(|&r| r != go);
                }
            }
        }
        self.tr_mut(tr)?.parent = parent;
        match parent {
            Some(p) => {
                self.tr_mut(p)?.children.push(tr);
                let scene = self.go(self.tr(p)?.go)?.scene;
                self.set_scene_recursive(go, scene)?;
            }
            None => {
                let scene = self.go(go)?.scene;
                if let Some(roots) = self.roots_mut(scene) {
                    roots.push(go);
                }
            }
        }
        if let (Some(w), Some(r), Some(s)) = (world, rotation, lossy) {
            self.set_world_position(tr, w)?;
            self.set_world_rotation(tr, r)?;
            let parent_scale = match parent {
                Some(p) => self.lossy_scale(p)?,
                None => Vec3::ONE,
            };
            let safe = |v: f32| if v.abs() < 1e-12 { 1.0 } else { v };
            self.tr_mut(tr)?.scale = Vec3::new(
                s.x / safe(parent_scale.x),
                s.y / safe(parent_scale.y),
                s.z / safe(parent_scale.z),
            );
        }
        self.mark_channels(tr, if world_stays { 7 } else { 0 }, false, true);
        self.refresh_legacy_view_hierarchy(go)?;
        self.sync_historical_tag_subtree(go)?;
        Ok(())
    }

    pub(crate) fn enable_historical_tag_search(&mut self, local_activation: bool) {
        self.historical_tags.get_or_insert_with(|| ActiveTagOrder {
            local_activation,
            ..ActiveTagOrder::default()
        });
    }

    pub(crate) fn uses_local_activation(&self) -> bool {
        self.historical_tags.as_ref().is_some_and(|tags| tags.local_activation)
    }

    pub(crate) fn sync_historical_tag(&mut self, id: i32, reorder: bool) -> R<()> {
        if self.historical_tags.is_none() {
            return Ok(());
        }
        let tagged = self.go(id).is_ok_and(|go| {
            go.scene != super::loader::ASSET_SCENE && !go.tag.is_empty() && go.tag != "Untagged"
        }) && self.active_in_hierarchy(id);
        if let Some(tags) = &mut self.historical_tags {
            if tagged {
                tags.append(id, reorder)?;
            } else {
                tags.unlink(id);
            }
        }
        Ok(())
    }

    pub(crate) fn sync_historical_tag_subtree(&mut self, root: i32) -> R<()> {
        if !self.historical_tags.as_ref().is_some_and(|tags| !tags.local_activation) {
            return Ok(());
        }
        // The 4.7 activation traversal updates child registration before
        // the parent. Preserve sibling order within each subtree.
        let mut pending = vec![(root, false)];
        let mut visited = BTreeSet::new();
        while let Some((go, complete)) = pending.pop() {
            if complete {
                self.sync_historical_tag(go, false)?;
                continue;
            }
            if !visited.insert(go) {
                return Err(host("invalid historical tag hierarchy"));
            }
            pending.push((go, true));
            if let Ok(transform) = self.transform_of(go).and_then(|id| self.tr(id)) {
                for &child in transform.children.iter().rev() {
                    pending.push((self.tr(child)?.go, false));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn search_historical_tags<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = i32> + 'a {
        self.historical_tags.iter().flat_map(|tags| tags.by_rank.values().copied())
            .filter(move |&id| self.go(id).is_ok_and(|go| go.tag == tag))
    }

    pub(crate) fn place_game_object(&mut self, go: i32, scene: i32) -> R<()> {
        let previous = std::mem::replace(&mut self.go_mut(go)?.scene, scene);
        if (previous == super::loader::ASSET_SCENE) != (scene == super::loader::ASSET_SCENE) {
            self.sync_historical_tag(go, false)?;
        }
        Ok(())
    }

    pub fn set_scene_recursive(&mut self, go: i32, scene: i32) -> R<()> {
        let mut pending = vec![go];
        while let Some(g) = pending.pop() {
            self.place_game_object(g, scene)?;
            let tr = self.transform_of(g)?;
            for &c in &self.tr(tr)?.children.clone() {
                pending.push(self.tr(c)?.go);
            }
        }
        Ok(())
    }

    /// GameObject and its descendants, depth first, parents first.
    pub fn hierarchy(&self, go: i32) -> Vec<i32> {
        self.search_hierarchy(go, true)
    }

    /// Component searches visit the requested object unconditionally.
    /// An inactive template can still resolve its locally enabled children
    /// before activation. Only a disabled descendant prunes its subtree.
    pub(super) fn search_hierarchy(&self, go: i32, include_inactive: bool) -> Vec<i32> {
        let mut out = Vec::new();
        let mut pending = vec![go];
        while let Some(g) = pending.pop() {
            out.push(g);
            if let Ok(tr) = self.transform_of(g)
                && let Ok(t) = self.tr(tr)
            {
                for &c in t.children.iter().rev() {
                    if let Ok(child) = self.tr(c)
                        && (include_inactive || self.go(child.go).is_ok_and(|g| g.active_self))
                    {
                        pending.push(child.go);
                    }
                }
            }
        }
        out
    }

    pub fn path(&self, go: i32) -> String {
        let mut parts = Vec::new();
        let mut current = Some(go);
        while let Some(g) = current {
            parts.push(self.objects.get(&g).map(|o| o.name.clone()).unwrap_or_default());
            current = self
                .transform_of(g)
                .ok()
                .and_then(|t| self.tr(t).ok()?.parent)
                .and_then(|p| self.tr(p).ok().map(|p| p.go));
        }
        parts.reverse();
        parts.join("/")
    }

    /// `Transform.Find`: a relative path of child names.
    pub fn find_child(&self, tr: i32, path: &str) -> Option<i32> {
        let mut current = tr;
        for part in path.split('/') {
            if part.is_empty() {
                continue;
            }
            if part == ".." {
                current = self.tr(current).ok()?.parent?;
                continue;
            }
            current = *self.tr(current).ok()?.children.iter().find(|&&c| {
                self.tr(c)
                    .ok()
                    .and_then(|t| self.objects.get(&t.go))
                    .is_some_and(|o| o.name == part)
            })?;
        }
        Some(current)
    }

    /// Remove an object from the registry. The wrapper reads as destroyed.
    pub fn forget(&mut self, vm: &mut Runtime, id: i32) -> R<Option<Obj>> {
        self.revision += 1;
        self.membership += 1;
        super::bind::object_dispatcher::retire(self, id)?;
        self.managed_references.remove(&id);
        let Some(obj) = self.objects.remove(&id) else { return Ok(None) };
        if obj.class == super::bind::material::CLASS_SHADER { self.shaders.take(); }
        #[cfg(feature = "il2cpp-guest")]
        if let Some(retired) = &mut self.retired_guest_objects {
            retired.push(id);
        }
        if obj.instance_id != id {
            self.republished_resources.remove(&obj.instance_id);
        }
        if obj.class == CLASS_GAME_OBJECT && let Some(tags) = &mut self.historical_tags {
            tags.unlink(id);
        }
        if matches!(&obj.kind, Kind::Script(_)) {
            self.script_generation += 1;
        }
        if matches!(&obj.kind, Kind::Component(_)) {
            self.component_classes.take();
        }
        if matches!(obj.class, 23 | 137) {
            for gi in self.scenes.iter_mut().filter_map(|s| s.realtime_gi_2017.as_mut()) {
                gi.receivers.remove(&id);
            }
        }
        if obj.class == legacy_views::CLASS
            && let Some(views) = &mut self.legacy_views
        {
            views.forget(id);
        }
        self.pending_starts.remove(&id);
        self.rigidbodies.remove(&id);
        self.joints.remove(&id);
        self.character_motion.remove(&id);
        self.transform_watchers.remove(&id);
        self.destruction607.remove(&id);
        if self.physics_colliders.remove(&id) { self.query_colliders.take(); }
        self.hidden_bones.remove(&id);
        if !self.hidden_bones.is_empty() { self.hidden_bones.retain(|_,root| *root != id); }
        self.physics_2d.remove(&id);
        self.by_wrapper.remove(&obj.wrapper.object());
        let _ = self.set_wrapper(vm, obj.wrapper.object(), 0);
        self.release_marshal_handle(vm, obj.wrapper.object(), obj.marshal_handle)?;
        Ok(Some(obj))
    }
}

pub(crate) fn destroyed() -> Error {
    Error::Managed {
        type_name: "UnityEngine.MissingReferenceException".into(),
        message: "The object of type has been destroyed but you are still trying to access it.".into(),
        stack_trace: Vec::new(),
    }
}

pub(crate) fn null_reference() -> Error {
    Error::Managed {
        type_name: "System.NullReferenceException".into(),
        message: "Object reference not set to an instance of an object".into(),
        stack_trace: Vec::new(),
    }
}
