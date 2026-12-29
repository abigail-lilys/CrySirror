// SPDX-License-Identifier: MPL-2.0
//! Native side of a standalone Unity Mono player: the object registry,
//! serialized-object loading, the script lifecycle and the internal calls the
//! shipped UnityEngine assemblies make into the engine.
//!
//! Locks are never held while guest code runs: a binding collects the
//! callbacks it must deliver, releases the registry and then invokes them.
pub(crate) mod assets;
pub(crate) mod bind;
pub(crate) mod classes;
pub(crate) mod gfx;
pub(crate) mod lifecycle;
pub(crate) mod loader;
pub(crate) mod math;
pub(crate) mod render;
pub(crate) mod realtime_gi_2017;
pub(crate) mod serial;
pub(crate) mod session;
pub(crate) mod trees;
pub(crate) mod world;

use crysirror_dotnet::clr::{Error, MethodHandle, ObjectRef, Runtime, TypeHandle, Value};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};
use world::World;

pub(crate) type R<T> = Result<T, Error>;

/// mscorlib types executed from the player's IL to retain its BCL profile.
pub(crate) const CORLIB_IL_TYPES: &[&str] = &[
    "System.Collections.ObjectModel.ReadOnlyDictionary`2",
    "System.Collections.ObjectModel.KeyedCollection`2",
    "System.Buffer",
    "System.ThrowHelper",
    "System.ExceptionArgument",
    "System.ExceptionResource",
];

pub(crate) fn host(message: impl Into<String>) -> Error {
    Error::Host(message.into())
}
pub(crate) fn anyhow_err(e: anyhow::Error) -> Error {
    match e.downcast::<Error>() {
        Ok(e) => e,
        Err(e) => Error::Host(format!("{e:#}")),
    }
}

mod clock;

/// Frame timing published to `UnityEngine.Time`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Clock {
    pub frame: i32,
    pub rendered_frames: i32,
    pub smooth_delta: f32,
    pub smooth_weight: f32,
    pub reset_smoothing: bool,
    pub time: f64,
    pub delta: f32,
    pub unscaled_time: f64,
    pub unscaled_delta: f32,
    pub time_scale: f32,
    pub level_load_time: f64,
    pub fixed_delta: f32,
    pub realtime: f64,
    pub maximum_delta: f32,
    pub maximum_particle_delta: Option<f32>,
    pub capture_rate: i32,
    /// `Time.captureDeltaTime`; a fixed step that need not be 1/n seconds.
    pub capture_delta: f32,
    pub fixed_time: f64,
    pub fixed_unscaled_time: f64,
    pub in_fixed: bool,
    pub accumulator: f64,
}

pub(crate) struct Engine {
    pub world: Mutex<World>,
    pub files: Mutex<assets::Files>,
    pub layouts: math::Layouts,
    pub web: Mutex<bind::web::Requests>,
    pub vfx: Mutex<bind::vfx::spawner::Manager>,
    pub nav_settings: Mutex<bind::nav_settings::Settings>,
    pub captures: Mutex<bind::capture::Captures>,
    pub probes: Mutex<bind::probes::Probes>,
    pub culling: Mutex<bind::culling::Groups>,
    pub yoga: Mutex<bind::yoga::State>,
    pub(crate) late_settings: bind::late_misc::State,
    /// Zeroed native blocks behind the profiler marker handles.
    pub(crate) marker_blocks: Mutex<Vec<usize>>,
    pub font_engine: Mutex<bind::font_engine::FontEngineState>,
    pub text_faces: Mutex<bind::font_engine::asset::Faces>,
    pub services: Mutex<bind::runtime_services::Services>,
    pub device_settings: Mutex<bind::device_settings::DeviceSettings>,
    pub uir: Mutex<bind::uir::Uir>,
    /// Scripts whose `destroyCancellationToken` exists.
    pub cancellation: Mutex<std::collections::HashSet<i32>>,
    pub dsp: Mutex<bind::dsp::Dsp>,
    pub legacy_peer: Mutex<Option<bind::legacy_network::peer::State>>,
    pub devices: Mutex<bind::devices::Devices>,
    pub dynamics: Mutex<Option<bind::physics::body::Dynamics>>,
    pub physics_meshes: Mutex<bind::physics::MeshCache>,
    /// Receivers per broadcast message, keyed by `World::membership`.
    pub broadcast_cache: Mutex<HashMap<String, (u64, Vec<i32>)>>,
    pub loaded: Mutex<HashMap<assets::Source, i32>>,
    pub lifecycle: Mutex<lifecycle::Schedule>,
    pub clock: Mutex<Clock>,
    pub types: Mutex<HashMap<String, TypeHandle>>,
    pub messages: Mutex<crysirror_dotnet::clr::fast_hash::HashMap<(TypeHandle, String), Option<MethodHandle>>>,
    pub log: Mutex<Vec<String>>,
    pub natives: Mutex<(HashMap<isize, bind::values::NativeValue>, isize)>,
    pub screen: Mutex<[u32; 2]>,
    pub settings: Mutex<bind::runtime::Settings>,
    pub input: Mutex<bind::runtime::InputState>,
    /// Product name, company name, version and identifier.
    pub identity: crate::player_settings::ApplicationInfo,
    pub ops: Mutex<(HashMap<isize, bind::scenes::Operation>, isize)>,
    pub collection_memory: Mutex<bind::collections::Allocations>,
    pub transform_arrays: Mutex<bind::jobs::Arrays>,
    pub scene_requests: Mutex<VecDeque<bind::scenes::SceneRequest>>,
    pub bundles: Mutex<bind::assets::Bundles>,
    pub storage: Arc<dyn crysirror_core::service::ClientStorage>,
    /// Objects created during a restore or clone, rooted until the
    /// outermost operation finishes (guest constructors can collect).
    pub gfx: Mutex<gfx::Gfx>,
    pub msgpack: bind::msgpack::Cache,
    pub catalog: Arc<crate::player_paths::prefetch::Pipeline>,
    pub audio: Mutex<bind::audio::Audio>,
    pub video: Mutex<HashMap<i32, bind::video::Playback>>,
    pub bags: Mutex<bind::imgui::Bags>,
    pub gui: Mutex<bind::imgui::state::Gui>,
    pub fonts: Mutex<bind::text::Fonts>,
    pub player_loop: Mutex<bind::playerloop::Loop>,
    pub auto: Mutex<bind::auto::Statics>,
    pub wrappers: Mutex<bind::generated_wrappers::Plans>,
    pub compute_buffers: Mutex<std::collections::BTreeMap<isize, bind::compute::Buffer>>,
    pub readbacks: Mutex<bind::readback::Requests>,
    pub(crate) tasks: Mutex<bind::tasks::Tasks>,
    pub command_buffers: Mutex<bind::commandbuffer::Buffers>,
    pub animators: Mutex<bind::animation::Animators>,
    pub animated: Mutex<bind::animation::BoundRoots>,
    pub bound_properties: Mutex<bind::animation::BoundProperties>,
    /// Serialized paths and defaults of the bound properties by class.
    pub property_defaults: Mutex<std::collections::BTreeMap<&'static str, Vec<(&'static str, bind::props::P)>>>,
    pub particles: Mutex<bind::particles::Particles>,
    pub attachments: Mutex<bind::instrument::Attachments>,
    pub temp: Mutex<(usize, Vec<crysirror_dotnet::clr::heap::RootedObject>)>,
    pub tags: Vec<String>,
    pub layers: Vec<String>,
    /// Sorting layers in order: (name, unique id).
    pub sorting_layers: Vec<(String, u32)>,
    /// Rendering layer names by bit (Unity 6).
    pub rendering_layers: Vec<String>,
    /// Global settings registered per render pipeline type.
    pub pipeline_settings: Mutex<HashMap<String, i32>>,
    pub build_scenes: Vec<String>,
    pub data_dir: String,
    pub unity_version: String,
    pub build_target: Option<i32>,
    pub physics_2d: Mutex<Option<bind::physics2d::Sim>>,
    pub graphics_state_collections: Mutex<bind::graphics_state_collection::Collections>,
    pub mipmap_limit_groups: Mutex<std::collections::BTreeMap<String, (i32, i32)>>,
    pub audio_containers: Mutex<bind::audio::random_container::Containers>,
    pub low_level_physics2d: Mutex<bind::physics2d::low_level::Worlds>,
}

const BUILTIN_TAGS: [(u32, &str); 7] = [
    (0, "Untagged"), (1, "Respawn"), (2, "Finish"), (3, "EditorOnly"), (5, "MainCamera"), (6, "Player"), (7, "GameController"),
];

impl Engine {
    pub fn world(&self) -> R<MutexGuard<'_, World>> {
        lock(&self.world, "world")
    }
    /// The registry locked once, with the instance id of a wrapper argument.
    pub fn at(&self, v: &Value) -> R<At<'_>> {
        let w = self.world()?;
        let i = w.id(v)?;
        Ok(At { w, i })
    }
    pub fn keep(&self, vm: &Runtime, v: &Value) -> R<()> {
        if let Value::Object(o) = v {
            let r = vm.root(*o)?;
            self.temp.lock().map_err(|_| host("temp roots"))?.1.push(r);
        }
        Ok(())
    }
    pub fn scope(&self) -> TempScope<'_> {
        if let Ok(mut t) = self.temp.lock() {
            t.0 += 1;
        }
        TempScope(self)
    }
    /// The number the tag manager gives a tag: fixed ones, then the
    /// project's own from 20000.
    pub(crate) fn tag_index(&self, name: &str) -> Option<u32> {
        BUILTIN_TAGS.iter().find(|t| t.1 == name).map(|t| t.0)
            .or_else(|| self.tags.iter().position(|t| t == name).map(|i| 20000 + i as u32))
    }
    pub(crate) fn tag_by_index(&self, index: u32) -> Option<String> {
        BUILTIN_TAGS.iter().find(|t| t.0 == index).map(|t| t.1.to_owned())
            .or_else(|| self.tags.get(index.checked_sub(20000)? as usize).cloned())
    }
    pub fn files(&self) -> R<MutexGuard<'_, assets::Files>> {
        lock(&self.files, "files")
    }
    pub fn schedule(&self) -> R<MutexGuard<'_, lifecycle::Schedule>> {
        lock(&self.lifecycle, "schedule")
    }
    pub fn clock(&self) -> R<Clock> {
        Ok(*self.clock.lock().map_err(|_| host("Unity clock lock poisoned"))?)
    }
    pub fn warn(&self, message: impl Into<String>) {
        if let Ok(mut log) = self.log.lock() {
            let m = message.into();
            if log.len() < 10_000 && !log.contains(&m) {
                log.push(m);
            }
        }
    }

    /// A managed type by full name across the loaded assemblies, preferring
    /// UnityEngine modules.
    pub fn managed_type(&self, vm: &Runtime, name: &str) -> R<TypeHandle> {
        self.managed_type_if_loaded(vm, name)?
            .ok_or_else(|| host(format!("type {name} is not loaded")))
    }

    pub(crate) fn managed_type_if_loaded(&self, vm: &Runtime, name: &str) -> R<Option<TypeHandle>> {
        // Metadata names nested types with a plus sign.
        let plus = name.contains('/').then(|| name.replace('/', "+"));
        let name = plus.as_deref().unwrap_or(name);
        if let Some(t) = self.types.lock().map_err(|_| host("type lock"))?.get(name) {
            return Ok(Some(t.clone()));
        }
        let Some(ty) = crate::player_resources::managed_type(vm, name, None)
            .ok()
            .or_else(|| vm.assemblies().find_map(|(id, _)| vm.find_type(id, name).ok()))
            .or_else(|| {
                let old = bind::native_forms::historical_type(name)?;
                crate::player_resources::managed_type(vm, &old, None).ok()
            })
        else {
            return Ok(None);
        };
        self.types
            .lock()
            .map_err(|_| host("type lock"))?
            .insert(name.to_owned(), ty.clone());
        Ok(Some(ty))
    }

    /// A parameterless instance message (Awake, Start, …) on the most
    /// derived declaring type.
    /// Whether this player's release is `major.minor` or later.
    pub(crate) fn since(&self, major: u32, minor: u32) -> bool {
        let mut parts = self.unity_version.split('.').map_while(|p| p.parse::<u32>().ok());
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= (major, minor)
    }

    pub fn message(&self, vm: &mut Runtime, ty: &TypeHandle, name: &str) -> R<Option<MethodHandle>> {
        let key = (ty.clone(), name.to_owned());
        if let Some(m) = self.messages.lock().map_err(|_| host("message lock"))?.get(&key) {
            return Ok(m.clone());
        }
        let m = crate::player_scene::message(vm, ty, name).map_err(anyhow_err)?;
        self.messages
            .lock()
            .map_err(|_| host("message lock"))?
            .insert(key, m.clone());
        Ok(m)
    }

    pub fn derives(&self, vm: &mut Runtime, ty: &TypeHandle, base: &str) -> R<bool> {
        let base = self.managed_type(vm, base)?;
        crate::player_resources::derives(vm, ty, &base).map_err(anyhow_err)
    }

    /// A new managed wrapper for a native class (no constructor runs).
    pub fn new_wrapper(&self, vm: &mut Runtime, ty: &TypeHandle) -> R<ObjectRef> {
        vm.new_object(ty)
    }

    pub fn string(&self, vm: &mut Runtime, s: &str) -> R<Option<Value>> {
        Ok(Some(Value::Object(vm.string(s)?)))
    }
}

/// Guest code runs on one thread; a busy registry lock is re-entry.
fn lock<'a, T>(m: &'a Mutex<T>, what: &str) -> R<MutexGuard<'a, T>> {
    m.try_lock().map_err(|e| match e {
        std::sync::TryLockError::WouldBlock => host(format!("reentrant Unity {what} lock")),
        std::sync::TryLockError::Poisoned(_) => host(format!("Unity {what} lock poisoned")),
    })
}

pub(crate) fn text(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() {
        return Err(Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "Value cannot be null.".into(),
            stack_trace: Vec::new(),
        });
    }
    Ok(String::from_utf16_lossy(&vm.string_value(v)?))
}

pub(crate) type Shared = Arc<Engine>;

pub(crate) struct At<'a> {
    pub w: MutexGuard<'a, World>,
    pub i: i32,
}

impl At<'_> {
    pub fn obj(&self) -> R<&world::Obj> {
        self.w.obj(self.i)
    }
    pub fn obj_mut(&mut self) -> R<&mut world::Obj> {
        self.w.obj_mut(self.i)
    }
    pub fn go(&self) -> R<&world::GameObject> {
        self.w.go(self.i)
    }
    pub fn go_mut(&mut self) -> R<&mut world::GameObject> {
        self.w.go_mut(self.i)
    }
}

pub(crate) struct TempScope<'a>(&'a Engine);

impl Drop for TempScope<'_> {
    fn drop(&mut self) {
        if let Ok(mut t) = self.0.temp.lock() {
            t.0 = t.0.saturating_sub(1);
            if t.0 == 0 {
                t.1.clear();
            }
        }
    }
}

mod shader_program;
#[cfg(test)]
mod shader_corpus_tests;
