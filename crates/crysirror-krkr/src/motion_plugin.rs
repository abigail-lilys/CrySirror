// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! `motionplayer.dll` / `motionplayer_nod3d.dll` `Motion` namespace:
//! resource, clock and worker-handle mapping onto the engine-owned motion
//! sampler and dynamic puppet mesh publication. Timelines, variable
//! transitions and physics are the shared E-mote control runtime
//! ([`MotionControl`]); its evaluated variables drive each sample. Unsupported
//! native features fail visibly; no private rasterizer or composed screen is
//! used.
//!
//! Member names and constant values are those the reference DLL registers.
mod state;
mod view;
mod query;
mod bindings;
mod geometry;
use crate::natives::{int, object_arg, read_only};
use crate::natives::{methods, string, this_of, Rt};
use crysirror_core::{service::HostServices, state::ClientId};
use crysirror_puppet::PuppetFrame;
use crysirror_puppet_eluna::motion::{
    MotionClock, MotionColor, MotionControl, MotionEvent, MotionHistory, MotionJob, MotionModel,
    MotionSample, MotionStep, MotionTiming, MotionWorkers,
};
use eluna::{EmotePlayerControl, EmoteStaticScene, TimelinePlayMode};
use eluna::psb::PsbValue;
use crysirror_tjs2::{
    runtime::{Closure, ObjectHandle, Variant},
    Result, TjsError,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const CONSTANTS: &[(&str, i64)] = &[
    ("PlayFlagForce", 1),
    ("PlayFlagJoin", 8),
    ("PlayFlagChain", 2),
    ("PlayFlagAsCan", 4),
    ("PlayFlagStealth", 16),
    ("MaskModeAlpha", 1),
    ("MaskModeStencil", 0),
    // The nod3d profile: the game rewrites this from its own useD3D probe.
    ("enableD3D", 0),
    ("LayerTypeObj", 0),
    ("LayerTypeShape", 1),
    ("LayerTypeLayout", 2),
    ("LayerTypeMotion", 3),
    ("LayerTypeParticle", 4),
    ("LayerTypeCamera", 5),
    ("ShapeTypePoint", 0),
    ("ShapeTypeCircle", 1),
    ("ShapeTypeRect", 2),
    ("ShapeTypeQuad", 3),
    ("TransformOrderFlip", 0),
    ("TransformOrderAngle", 1),
    ("TransformOrderZoom", 2),
    ("TransformOrderSlant", 3),
    ("CoordinateRecutangularXY", 0),
    ("CoordinateRecutangularXZ", 1),
];

const PLAY_FORCE: i64 = 1;
const PLAY_JOIN: i64 = 8;
const PLAY_CHAIN: i64 = 2;
const PLAY_AS_CAN: i64 = 4;
const PLAY_STEALTH: i64 = 16;
const MASK_ALPHA: i64 = 1;
const MASK_STENCIL: i64 = 0;

/// Model and texture leases owned by a motion resource.
struct Resource {
    model: Arc<MotionModel>,
    /// This model's share of the client texture budget, returned when the
    /// last manager entry, player or draw job drops it.
    textures: std::sync::Mutex<TextureLease>,
}
/// Live motion texture bytes/count of one client.
#[derive(Default)]
struct TextureLedger {
    bytes: std::sync::atomic::AtomicU64,
    count: std::sync::atomic::AtomicU64,
    retired: std::sync::Mutex<Vec<String>>,
}
struct TextureLease {
    ledger: Arc<TextureLedger>,
    bytes: u64,
    count: u64,
    paths: Vec<String>,
}
impl Drop for TextureLease {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::AcqRel;
        self.ledger.retired.lock().unwrap_or_else(|e| e.into_inner()).append(&mut self.paths);
        self.ledger.bytes.fetch_sub(self.bytes, AcqRel);
        self.ledger.count.fetch_sub(self.count, AcqRel);
    }
}

#[cfg(test)]
mod texture_lease_tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn texture_publications_retire_only_after_the_last_model_owner() {
        let motion = State::default();
        motion.textures.count.store(1, Ordering::Relaxed);
        motion.textures.bytes.store(4, Ordering::Relaxed);
        let manager = Arc::new(TextureLease {
            ledger: motion.textures.clone(), bytes: 4, count: 1,
            paths: vec!["__image_resource/1-2".into()],
        });
        let draw_job = manager.clone();
        drop(manager);
        assert!(motion.take_retired_textures().is_empty());
        drop(draw_job);
        assert_eq!(motion.take_retired_textures(), ["__image_resource/1-2"]);
        assert!(motion.take_retired_textures().is_empty());
        assert_eq!(motion.textures.bytes.load(Ordering::Relaxed), 0);
    }
}
struct Loaded {
    result: ObjectHandle,
    refs: usize,
    resource: Arc<Resource>,
}
#[derive(Clone)]
struct Player {
    manager: usize,
    object: String,
    animation: String,
    clip_label: String,
    color: MotionColor,
    view: view::View,
    sync_active: bool,
    sync_waiting: bool,
    sequence: Arc<()>,
    edits: BTreeMap<String, eluna::emote::EmoteLayerEdit>,
    // Parameter id -> (script key, native write mode). The binding mode is
    // metadata in PlayerVariable.cpp, never a duration.
    bindings: BTreeMap<String, (String, i32)>,
    event_variables: BTreeMap<String, f32>,
    resource: Option<Arc<Resource>>,
    clock: MotionClock,
    /// Timelines, variables (and their transitions) and physics: the shared
    /// E-mote control runtime of the active model.
    control: MotionControl,
    /// Variables the script wrote; they survive a change of model.
    written: BTreeSet<String>,
    /// `PlayFlagStealth` request recorded without loading.
    stealth_motion: String,
    outline: String,
    physics_rules: Option<PsbValue>,
    speed_ratio: Option<f64>,
    mask_mode: i64,
    affine: [f32; 6],
    opacity: f32,
    visible: bool,
    completion: i64,
    /// The last native step of this player and what it stepped (model,
    /// object, animation); the next sample continues from it.
    step: Option<(StepKey, Arc<EmoteStaticScene>)>,
}
impl Player {
    fn sample_variables(&self) -> BTreeMap<String, f32> {
        self.bound_variables(&self.control)
    }

    fn bound_variables(&self, control: &MotionControl) -> BTreeMap<String, f32> {
        let mut variables = control.variables();
        for (id, (key, _mode)) in &self.bindings {
            if let Some(value) = variables.get(key).copied() {
                variables.insert(id.clone(), value);
            }
        }
        variables
    }
}
type StepKey = (usize, String, String);
fn step_key(model: &Arc<MotionModel>, object: &str, animation: &str) -> StepKey {
    (Arc::as_ptr(model) as usize, object.to_owned(), animation.to_owned())
}
struct PendingLoad {
    manager: usize,
    name: String,
    result: ObjectHandle,
    job: MotionJob<Arc<MotionModel>>,
}
struct Capture {
    sequence: std::sync::Weak<()>,
    key: StepKey,
    history: MotionHistory,
    lease: TextureLease,
}
struct DrawJob {
    sequence: Arc<()>,
    target: ObjectHandle,
    player: usize,
    key: StepKey,
    resource: Arc<Resource>,
    job: MotionJob<MotionStep>,
}
#[derive(Default)]
pub struct State {
    managers: BTreeMap<usize, BTreeMap<String, Loaded>>,
    players: BTreeMap<usize, Player>,
    adaptors: BTreeMap<usize, usize>,
    workers: Option<MotionWorkers>,
    loading: Option<PendingLoad>,
    unpublished: Vec<std::sync::Weak<Resource>>,
    /// Target layer → (target, player, resource, sample, playback identity).
    requested: BTreeMap<usize, (ObjectHandle, usize, Arc<Resource>, MotionSample, Arc<()>)>,
    drawing: BTreeMap<usize, DrawJob>,
    captures: BTreeMap<usize, Capture>,
    // Keep the sampled texture alive while the published frame uses it.
    echoes: BTreeMap<usize, TextureLease>,
    published: std::collections::BTreeSet<usize>,
    clears: BTreeMap<usize, [f32; 2]>,
    next_texture: u32,
    /// Textures of models still referenced (budget is for live models; a
    /// load/unload cycle, e.g. while skipping, returns its share).
    textures: Arc<TextureLedger>,
    cancelled_load: bool,
}
impl State {
    pub(crate) fn take_retired_textures(&self) -> Vec<String> {
        std::mem::take(&mut *self.textures.retired.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub(crate) fn has_frame(&self, layer: usize) -> bool {
        self.pending_frame(layer) || self.published.contains(&layer)
    }
    pub(crate) fn pending_frame(&self, layer: usize) -> bool {
        self.requested.contains_key(&layer) || self.drawing.contains_key(&layer)
    }

    pub(crate) fn invalidate(&mut self, id: usize) {
        for p in self.players.values_mut(){
            if p.view.canvas==Some(ObjectHandle(id)){p.view.canvas=None;}
        }
        self.managers.remove(&id);
        self.players.remove(&id);
        self.adaptors.remove(&id);
        self.drawing.remove(&id);
        self.published.remove(&id);
        self.captures.remove(&id);
        self.echoes.remove(&id);
        self.requested.remove(&id);
        self.clears.remove(&id);
        if self
            .loading
            .as_ref()
            .is_some_and(|p| p.manager == id || p.result.0 == id)
        {
            self.loading.take();
            self.cancelled_load = true;
        }
    }

    fn workers(&mut self) -> Result<&MotionWorkers> {
        if self.workers.is_none() {
            self.workers = Some(MotionWorkers::new().map_err(err)?);
        }
        Ok(self.workers.as_ref().unwrap())
    }
}

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("Motion: {e:#}"))
}

pub(crate) fn value(rt: &mut Rt, v: &PsbValue) -> Variant {
    match v {
        PsbValue::Null => Variant::Void,
        PsbValue::Bool(b) => Variant::Integer(*b as i64),
        PsbValue::Int(i) => Variant::Integer(*i),
        PsbValue::Float(f) => Variant::Real(f64::from(*f)),
        PsbValue::Double(d) => Variant::Real(*d),
        PsbValue::String(s) => Variant::String(s.clone()),
        PsbValue::List(items) => {
            let items = items.iter().map(|v| value(rt, v)).collect();
            Variant::Object(rt.alloc_array_object(items))
        }
        PsbValue::Object(fields) => {
            let h = rt.alloc_dictionary_object();
            for (k, v) in fields {
                let v = value(rt, v);
                rt.set_object_member(h, k.clone(), v);
            }
            Variant::Object(h)
        }
        // Resources/compiler tags are not plain metadata values.
        _ => Variant::Void,
    }
}

fn class(
    rt: &mut Rt,
    motion: ObjectHandle,
    name: &'static str,
    init: impl Fn(&mut Rt, Option<ObjectHandle>, Vec<Variant>) -> Result<Variant>
    + Send
    + Sync
    + 'static,
) -> ObjectHandle {
    let c = rt.alloc_native_constructor(move |rt: &mut Rt, this: Option<ObjectHandle>, a| {
        let existing = this
            .map(|h| rt.bound_this(h).unwrap_or(h))
            .filter(|h| *h != rt.global_handle());
        let h = existing.unwrap_or_else(|| rt.alloc_ordinary_object());
        let motion = rt.global_member("Motion").object_handle().expect("Motion");
        if let Variant::Object(class) = rt.object_member(motion, name) {
            if rt.object_super_class(h).is_none() && class != h {
                rt.set_object_super_class(h, class);
            }
        }
        rt.add_object_class_info(h, name);
        init(rt, Some(h), a)?;
        Ok(Variant::Object(h))
    });
    rt.add_object_class_info(c, name);
    rt.set_object_member(c, name, Variant::Closure(Closure::new(c, None)));
    rt.set_object_member(motion, name, Variant::Object(c));
    c
}

pub fn install(rt: &mut Rt) {
    if matches!(rt.global_member("Motion"), Variant::Object(_)) {
        return;
    }
    let motion = rt.alloc_ordinary_object();
    rt.add_object_class_info(motion, "Motion");
    rt.set_global_member("Motion", Variant::Object(motion));
    for (n, v) in CONSTANTS {
        rt.set_object_member(motion, *n, Variant::Integer(*v));
    }
    methods(
        rt,
        motion,
        // k2 PlayerLayerQuery.cpp:716-725 reproduces the retail static
        // callback. It rejects calls without a player with TJS_E_INVALIDPARAM.
        &[("doAlphaMaskOperation", |_, _, _| Err(TjsError::invalid_param()))],
    );

    let rm = class(rt, motion, "ResourceManager", |rt, t, _| {
        let h = this_of(rt, t, "Motion.ResourceManager")?;
        rt.host_mut().motion.managers.entry(h.0).or_default();
        Ok(Variant::Void)
    });
    methods(
        rt,
        rm,
        &[
            ("load", |rt, t, a| {
                let h = this_of(rt, t, "ResourceManager.load")?;
                let name = string(&a, 0, "ResourceManager.load")?;
                load(rt, h, &name)
            }),
            ("unload", |rt, t, a| {
                let h = this_of(rt, t, "ResourceManager.unload")?;
                let name = string(&a, 0, "ResourceManager.unload")?;
                let m = rt.host_mut().motion.managers.entry(h.0).or_default();
                if let Some(l) = m.get_mut(&name) {
                    l.refs -= 1;
                    if l.refs == 0 {
                        m.remove(&name);
                    }
                }
                Ok(Variant::Void)
            }),
            // Parsed sources are owned by load references; there is no extra cache.
            ("clearCache", |_, _, _| Ok(Variant::Void)),
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "ResourceManager.finalize")?;
                rt.host_mut().motion.managers.remove(&h.0);
                Ok(Variant::Void)
            }),
        ],
    );

    bindings::manager(rt, rm);
    bindings::install(rt, motion);
    geometry::install(rt, motion);
    for name in ["Player", "EmotePlayer", "D3DEmotePlayer"] {
        let init: crate::natives::Native = if name != "Player" {
            |rt, t, a| construct_player(rt, t, a, true)
        } else {
            |rt, t, a| construct_player(rt, t, a, false)
        };
        let c=class(rt,motion,name,init);
        for (n, v) in [("TimelinePlayFlagParallel", 1), ("TimelinePlayFlagDifference", 2)] {
            rt.set_object_member(c, n, Variant::Integer(v));
        }
        install_player(rt, c, name != "Player");
        bindings::player_members(rt, c);
        if name != "EmotePlayer" {
            rt.set_global_member(name, Variant::Object(c));
        }
    }
    for name in ["SeparateLayerAdaptor", "LayerAdaptor", "D3DAdaptor"] {
        let c = class(rt, motion, name, |rt, t, a| {
            let h = this_of(rt, t, "Motion.LayerAdaptor")?;
            let owner = match a.first() {
                Some(Variant::Closure(c)) => c.object,
                Some(Variant::Object(h)) => *h,
                _ => return Err(err("LayerAdaptor requires owner layer")),
            };
            let owner = rt.bound_this(owner).unwrap_or(owner);
            if let Some(window) = rt.host().windows.get(&owner.0) {
                if a.len() < 5 {
                    return Err(TjsError::bad_param_count());
                }
                let parent = window.primary;
                rt.host_mut().create_layer(h, owner.0, parent)?;
                if let Some(class) = rt.global_member("Layer").object_handle() {
                    rt.set_object_super_class(h, class);
                }
                rt.add_object_class_info(h, "Layer");
                bindings::adaptor(rt, h, owner);
                bindings::resize(rt, h, &a[3..])?;
                let layer = rt.host_mut().layer_mut(h)?;
                layer.left = int(&a, 1, 0)?;
                layer.top = int(&a, 2, 0)?;
                layer.visible = true;
                return Ok(Variant::Void);
            }
            let layer = rt.host().layer(owner)?.clone();
            rt.host_mut().create_layer(h, layer.window, Some(owner.0))?;
            if let Some(class) = rt.global_member("Layer").object_handle() {
                rt.set_object_super_class(h, class)
            }
            rt.add_object_class_info(h, "Layer");
            rt.host_mut().layer_mut(h)?.kind = 2;
            rt.host_mut().motion.adaptors.insert(h.0, owner.0);
            refit(rt, h)?;
            bindings::adaptor(rt, h, owner);
            rt.register_object_native(h, "getSubImageLayers", |_: &mut Rt, _, _| Ok(Variant::Void));
            Ok(Variant::Void)
        });
        methods(
            rt,
            c,
            &[
                ("getSubImageLayers", |_, _, _| Ok(Variant::Void)),
                ("finalize", |rt, t, _| {
                    let h = this_of(rt, t, "LayerAdaptor.finalize")?;
                    rt.host_mut().motion.adaptors.remove(&h.0);
                    rt.host_mut().motion.requested.remove(&h.0);
                    rt.host_mut().motion.drawing.remove(&h.0);
                    Ok(Variant::Void)
                }),
            ],
        );
    }
}

fn resource_object(rt: &mut Rt, name: &str, resource: Option<&Resource>) -> Variant {
    let r = rt.alloc_ordinary_object();
    rt.add_object_class_info(r, "MotionResource");
    rt.set_object_member(r, "name", Variant::String(name.into()));
    let metadata = resource
        .and_then(|r| r.model.psb().root.field("metadata"))
        .map(|m| value(rt, m))
        .unwrap_or(Variant::Void);
    rt.set_object_member(r, "metadata", metadata);
    Variant::Object(r)
}
fn load(rt: &mut Rt, h: ObjectHandle, name: &str) -> Result<Variant> {
    rt.set_object_member(h, "__motionLastPath", Variant::String(name.into()));
    let existing = rt
        .host_mut()
        .motion
        .managers
        .entry(h.0)
        .or_default()
        .get_mut(name)
        .map(|l| {
            l.refs += 1;
            l.result
        });
    if let Some(result) = existing {
        return Ok(Variant::Object(result));
    }
    if rt
        .host()
        .motion
        .loading
        .as_ref()
        .is_some_and(|p| rt.host().can_suspend || (p.manager == h.0 && p.name == name))
    {
        return Err(err("motion load already pending"));
    }
    let bytes = rt.read_storage_binary(name, "").map_err(err)?;
    if !rt.host().can_suspend {
        // A native callback needs its model and metadata before returning.
        // Only the owner can publish textures, before it drains draw requests.
        #[cfg(not(target_arch = "wasm32"))]
        let model = rt
            .host_mut()
            .motion
            .workers()?
            .load(bytes)
            .and_then(|job| job.wait())
            .map_err(err)?;
        #[cfg(target_arch = "wasm32")]
        let model = Arc::new(MotionModel::from_vec(bytes).map_err(err)?);
        let resource = admit(rt, model, name).map_err(err)?;
        let result = resource_object(rt, name, Some(&resource));
        let state = &mut rt.host_mut().motion;
        state.unpublished.retain(|w| w.strong_count() > 0);
        state.unpublished.push(Arc::downgrade(&resource));
        state.managers.entry(h.0).or_default().insert(
            name.into(),
            Loaded {
                result: result.object_handle().unwrap(),
                refs: 1,
                resource,
            },
        );
        return Ok(result);
    }
    let job = rt.host_mut().motion.workers()?.load(bytes).map_err(err)?;
    let result = resource_object(rt, name, None);
    rt.host_mut().motion.loading = Some(PendingLoad {
        manager: h.0,
        name: name.into(),
        result: result.object_handle().unwrap(),
        job,
    });
    rt.request_suspend();
    Ok(result)
}
fn player(rt: &Rt, h: ObjectHandle) -> Result<&Player> {
    rt.host()
        .motion
        .players
        .get(&h.0)
        .ok_or_else(|| err("player was finalized"))
}
fn player_mut(rt: &mut Rt, h: ObjectHandle) -> Result<&mut Player> {
    rt.host_mut()
        .motion
        .players
        .get_mut(&h.0)
        .ok_or_else(|| err("player was finalized"))
}
fn real(args: &[Variant], i: usize, default: f64) -> Result<f64> {
    match args.get(i) {
        None | Some(Variant::Void) => Ok(default),
        Some(v) => v.to_real(),
    }
}
fn construct_player(rt:&mut Rt,t:Option<ObjectHandle>,a:Vec<Variant>,emote:bool)->Result<Variant>{
    let h = this_of(rt, t, "Motion.Player")?;
    let manager = a
        .first()
        .and_then(object_arg)
        .map(|v| rt.bound_this(v).unwrap_or(v))
        .map(|v| v.0)
        .unwrap_or(0);
    rt.host_mut().motion.players.insert(
        h.0,
        Player {
            manager,
            object: String::new(),
            animation: String::new(),
            clip_label: String::new(),
            color: MotionColor::default(),
            view: view::View::default(),
            sync_active: false,
            sync_waiting: false,
            sequence: Arc::new(()),
            edits: BTreeMap::new(),
            bindings: BTreeMap::new(),
            event_variables: BTreeMap::new(),
            resource: None,
            clock: MotionClock {
                tick: 0.,
                speed: 1.,
                playing: false,
                timing: MotionTiming {
                    duration: 0.,
                    loop_start: None,
                },
            },
            control: MotionControl::new(),
            written: BTreeSet::new(),
            stealth_motion: String::new(),
            outline: String::new(),
            physics_rules: None,
            speed_ratio: emote.then_some(state::DEFAULT_RATIO),
            mask_mode: MASK_ALPHA,
            affine: [1., 0., 0., 1., 0., 0.],
            opacity: 1.,
            visible: true,
            completion: 0,
            step: None,
        },
    );
    Ok(Variant::Void)
}

fn resolve_motion(rt:&Rt,manager:usize,object:&str,animation:&str)->Result<Arc<Resource>> {
    rt.host().motion.managers.get(&manager).and_then(|m|{
        m.values().find(|l|{
            let chara=if object.is_empty(){l.resource.model.base_object()}else{object};
            l.resource.model.timing(chara,animation).is_ok()
        })
    }).map(|l|l.resource.clone()).ok_or_else(||err(format!("motion {object}/{animation} not loaded")))
}
// PlayerCore::setMotion invalidates the old motion and its controllers.
// Resolve the new model before replacing any live state.
fn select_motion(rt: &mut Rt, h: ObjectHandle, animation: String) -> Result<()> {
    let p = player(rt, h)?;
    if animation == p.animation {
        return Ok(());
    }
    let mut object = p.object.clone();
    let (resource, control, timing) = if animation.is_empty() {
        (None, MotionControl::new(), MotionTiming { duration: 0., loop_start: None })
    } else {
        let resource = resolve_motion(rt, p.manager, &object, &animation)?;
        if object.is_empty() {
            object = resource.model.base_object().to_owned();
        }
        let timing = resource.model.timing(&object, &animation).map_err(err)?;
        let control = MotionControl::for_model(&resource.model);
        (Some(resource), control, timing)
    };
    let p = player_mut(rt, h)?;
    let speed = p.clock.speed;
    p.resource = resource;
    p.object = object;
    p.animation = animation;
    let queued = p.control.player().queuing();
    p.control = control;
    p.control.player_mut().set_queuing(queued);
    p.physics_rules = None;
    p.written.clear();
    p.edits.clear();
    p.sequence=Arc::new(());
    p.bindings.clear();
    p.affine = [1., 0., 0., 1., 0., 0.];
    p.step = None;
    p.clock = MotionClock::new(timing);
    p.clock.speed = speed;
    p.clock.playing = p.resource.is_some();
    p.event_variables = p.sample_variables();
    Ok(())
}

// The default lookup and play share the native selection/transition path.
// A script override may populate the manager before the model is resolved.
fn play(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "play")?;
    if rt
        .object_member(h, "onFindMotion")
        .object_handle()
        .is_some()
        && !rt.object_member(h, "__motionFinding").is_truthy()
    {
        let mut name = optional_label(&a)?;
        if name.is_empty() {
            name = player(rt, h)?.clip_label.clone();
        }
        let flags = int(&a, 1, PLAY_FORCE)?;
        rt.set_object_member(h, "__motionFinding", Variant::Integer(1));
        let response = rt.call_object_method(
            h,
            "onFindMotion",
            vec![Variant::String(name), Variant::Integer(flags)],
        );
        if rt.object_valid(h) {
            rt.delete_object_member(h, "__motionFinding");
        }
        response?;
    }
    find_and_play(rt, t, a)
}

fn find_and_play(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Motion.Player.play")?;
    let animation = if player(rt, h)?.speed_ratio.is_some() {
        let label = optional_label(&a)?;
        if label.is_empty() {
            player(rt, h)?.clip_label.clone()
        } else {
            label
        }
    } else {
        string(&a, 0, "play")?
    };
    let flags = int(&a, 1, PLAY_FORCE)?;
    if flags & !(PLAY_FORCE | PLAY_JOIN | PLAY_CHAIN | PLAY_AS_CAN | PLAY_STEALTH) != 0 {
        return Err(err(format!("unknown play flags {flags:#x}")));
    }
    // A stealth request only records the motion (no load, no
    // playback change).
    if flags & PLAY_STEALTH != 0 {
        player_mut(rt, h)?.stealth_motion = animation;
        return Ok(Variant::Void);
    }
    let p = player(rt, h)?;
    let manager = p.manager;
    let object = p.object.clone();
    let resource = resolve_motion(rt, manager, &object, &animation)?;
    let object = if object.is_empty() {
        resource.model.base_object().to_owned()
    } else {
        object
    };
    let timing = resource.model.timing(&object, &animation).map_err(err)?;
    let p = player_mut(rt, h)?;
    let same_model = p
        .resource
        .as_ref()
        .is_some_and(|r| Arc::ptr_eq(&r.model, &resource.model));
    // The requested motion already playing is kept unless the
    // play forces a restart.
    if same_model
        && p.object == object
        && p.animation == animation
        && flags & (PLAY_FORCE | PLAY_AS_CAN) == 0
    {
        return Ok(Variant::Void);
    }
    // PlayerMotionLoad.cpp 7149e207: Join has no special
    // reload path after the same-key fast path above.
    if !same_model {
        // A new model brings its own timelines, variables and
        // controllers; script-written variables carry over.
        let mut control = MotionControl::for_model(&resource.model);
        for name in &p.written {
            if let Some(v) = p.control.player().variable_value(name) {
                control.player_mut().set_variable_timed(name, v, 0., 0.);
            }
        }
        control
            .player_mut()
            .set_queuing(p.control.player().queuing());
        p.control = control;
        p.physics_rules = None;
    }
    let speed = p.clock.speed;
    // A chained play continues from the current time.
    let tick = (flags & PLAY_CHAIN != 0).then_some(p.clock.tick);
    p.clock = MotionClock::new(timing);
    p.clock.speed = speed;
    if let Some(tick) = tick {
        p.clock.tick = tick.min(p.clock.timing.duration);
    }
    p.resource = Some(resource);
    if p.speed_ratio.is_some() {
        p.clip_label = animation.clone();
    }
    p.animation = animation;
    p.object = object;
    p.event_variables = p.sample_variables();
    p.edits.clear();
    p.sequence = Arc::new(());
    if flags & PLAY_JOIN != 0 {
        if let (Some((key, scene)), Some(r)) = (&mut p.step, &p.resource) {
            if !same_model {
                *scene = Arc::new(scene.join_seed(r.model.psb()));
            }
            *key = step_key(&r.model, &p.object, &p.animation);
        }
    } else {
        p.step = None;
    }
    Ok(Variant::Void)
}

fn install_player(rt: &mut Rt, c: ObjectHandle, emote: bool) {
    for key in ["chara", "motion", "motionKey"] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let h = this_of(rt, t, key)?;
                let p = player(rt, h)?;
                Ok(Variant::String(if key == "chara" {
                    p.object.clone()
                } else if emote && !p.clip_label.is_empty() {
                    p.clip_label.clone()
                } else {
                    p.animation.clone()
                }))
            },
            move |rt: &mut Rt, t, v| {
                let h = this_of(rt, t, key)?;
                let s = v.to_tjs_string()?;
                if key != "chara" {
                    if emote {
                        player_mut(rt, h)?.clip_label = s;
                        return Ok(());
                    }
                    return select_motion(rt, h, s);
                }
                player_mut(rt, h)?.object = s;
                Ok(())
            },
        );
    }
    for key in ["playing", "allplaying", "animating"] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let h = this_of(rt, t, key)?;
                let p = player(rt, h)?;
                let control = p.control.player();
                // `playing` is the main motion clock; `allplaying` adds the
                // playing timelines; `animating` also counts variable
                // transitions and settling controllers.
                let on = match key {
                    "playing" => p.clock.playing,
                    "allplaying" => p.clock.playing || control.is_timeline_playing(""),
                    _ => p.clock.playing || control.is_timeline_playing("") || control.is_animating() || p.view.active(),
                };
                Ok(Variant::Integer(on as i64))
            },
            read_only,
        );
    }
    for key in [
        "speed",
        "tickCount",
        "frameTickCount",
        "lastTime",
        "frameLastTime",
        "loopTime",
        "frameLoopTime",
        "opacity",
        "visible",
        "completionType",
        "colorWeight",
        "maskMode",
    ] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let h = this_of(rt, t, key)?;
                let p = player(rt, h)?;
                let n = match key {
                    "speed" => p.clock.speed,
                    "tickCount" => p.clock.tick / 0.06,
                    "frameTickCount" => p.clock.tick,
                    "lastTime" => p.clock.timing.duration / 0.06,
                    "frameLastTime" => p.clock.timing.duration,
                    "loopTime" => p.clock.timing.loop_start.map(|v| v / 0.06).unwrap_or(-1.),
                    "frameLoopTime" => p.clock.timing.loop_start.unwrap_or(-1.),
                    "opacity" => f64::from(p.opacity) * 255.,
                    "visible" => p.visible as i32 as f64,
                    "completionType" => p.completion as f64,
                    "colorWeight" => f64::from(p.color.argb()),
                    "maskMode" => p.mask_mode as f64,
                    _ => unreachable!(),
                };
                Ok(Variant::Real(n))
            },
            move |rt: &mut Rt, t, v| {
                let h = this_of(rt, t, key)?;
                let n = v.to_real()?;
                if !n.is_finite() {
                    return Err(err("nonfinite player property"));
                }
                let p = player_mut(rt, h)?;
                match key {
                    "lastTime" | "frameLastTime" if n >= 0. => {
                        p.clock.timing.duration = if key == "lastTime" { n * 0.06 } else { n };
                    }
                    "loopTime" | "frameLoopTime" => {
                        p.clock.timing.loop_start =
                            (n >= 0.).then_some(if key == "loopTime" { n * 0.06 } else { n });
                    }
                    "speed" if n >= 0. => p.clock.speed = n,
                    "tickCount" if n >= 0. => p.clock.tick = n * 0.06,
                    "frameTickCount" if n >= 0. => p.clock.tick = n,
                    "opacity" if (0. ..=255.).contains(&n) => p.opacity = n as f32 / 255.,
                    "visible" => p.visible = v.is_truthy(),
                    "completionType" if n == 0. || n == 1. || n == 2. => p.completion = n as i64,
                    "colorWeight" => p.color.set(n as i64 as u32, 0., 0.),
                    "maskMode" if n == MASK_ALPHA as f64 || n == MASK_STENCIL as f64 || n == 2. => {
                        p.mask_mode = n as i64
                    }
                    _ => {
                        return Err(err(format!("invalid Motion.Player.{key} value {n}")))
                    }
                }
                Ok(())
            },
        );
    }
    rt.register_object_native_property(
        c,
        "resourceManager",
        |rt: &mut Rt, t| {
            let h = this_of(rt, t, "resourceManager")?;
            Ok(Variant::Object(ObjectHandle(player(rt, h)?.manager)))
        },
        |rt: &mut Rt, t, v: Variant| {
            let h = this_of(rt, t, "resourceManager")?;
            let manager = object_arg(&v).ok_or_else(TjsError::invalid_param)?;
            if !rt.host().motion.managers.contains_key(&manager.0) {
                return Err(TjsError::invalid_param());
            }
            player_mut(rt, h)?.manager = manager.0;
            Ok(())
        },
    );
    // Legacy Player exposes the historical `varibleKeys` spelling. Static
    // registration in the owner DLL binds it to a real own-variable array
    // getter (+0x2e8, 0x30-byte records); source audit retains that evidence.
    for key in ["variableKeys", "varibleKeys"] {
        rt.register_object_native_property(c,key,
            move |rt: &mut Rt,t| {
                let h=this_of(rt,t,key)?;
                let values=player(rt,h)?.control.player().variables().keys().cloned().map(Variant::String).collect();
                Ok(Variant::Object(rt.alloc_array_object(values)))
            },read_only);
    }
    // main.cpp at 7149e207 exposes both spellings on the player.
    for name in ["queing", "queuing"] {
        rt.register_object_native_property(c, name,
            |rt,t| Ok(Variant::Integer(control(rt,t,"queing")?.queuing().into())),
            |rt,t,v| {
                control_mut(rt,t,"queing")?.set_queuing(v.is_truthy());
                Ok(())
            },
        );
    }
    rt.register_object_native_property(
        c,
        "outline",
        |rt,t| {
            let h=this_of(rt,t,"outline")?;
            Ok(Variant::String(player(rt,h)?.outline.clone()))
        },
        |rt,t,v| {
            let h=this_of(rt,t,"outline")?;
            player_mut(rt,h)?.outline=if matches!(v,Variant::Void|Variant::Null){String::new()}else{v.to_tjs_string()?};
            Ok(())
        },
    );
    methods(
        rt,
        c,
        &[
            ("play", play),
            ("onFindMotion", find_and_play),
            ("stop", |rt, t, _| {
                let h = this_of(rt, t, "stop")?;
                player_mut(rt, h)?.clock.playing = false;
                Ok(Variant::Void)
            }),
            ("progress", progress),
            ("frameProgress", |rt, t, a| {
                progress(rt, t, vec![Variant::Real(real(&a, 0, 0.)? / 0.06)])
            }),
            ("skipToSync", |rt, t, _| {
                let h = this_of(rt, t, "skipToSync")?;
                let p = player_mut(rt, h)?;
                if p.resource.is_none(){return Ok(Variant::Void)}
                p.clock.tick = p.clock.timing.duration;
                p.control
                    .player_mut()
                    .seek_sync(p.clock.timing.duration as f32)
                    .map_err(err)?;
                p.event_variables = p.sample_variables();
                p.step = None;
                p.sequence = Arc::new(());
                Ok(Variant::Void)
            }),
            ("getVariable", |rt, t, a| {
                let h = this_of(rt, t, "getVariable")?;
                let name = string(&a, 0, "getVariable")?;
                // The evaluated value: timeline, difference and controller
                // outputs included.
                let control = player(rt, h)?.control.player();
                let value = control
                    .evaluated_variable_values()
                    .get(&name)
                    .copied()
                    .or_else(|| control.variable_value(&name));
                Ok(Variant::Real(value.unwrap_or(0.) as f64))
            }),
            ("setDrawAffineTranslateMatrix", |rt, t, a| {
                let h = this_of(rt, t, "setDrawAffineTranslateMatrix")?;
                let m = view::matrix(rt,&a)?;
                player_mut(rt, h)?.affine = m;
                Ok(Variant::Void)
            }),
            ("draw", draw),
            ("clear", |rt, t, a| {
                let h = this_of(rt, t, "clear")?;
                let argb = int(
                    &a,
                    1,
                    rt.object_member(h, "__lp_neutralColor").to_integer()?,
                )?;
                let target = target_arg(rt, &a)?;
                refit(rt, target)?;
                let l = rt.host().layer(target)?;
                let size = [l.image_width.max(1) as f32, l.image_height.max(1) as f32];
                let rect = [0, 0, l.width, l.height, argb];
                crate::natives::layer_fill_rect(rt, Some(target), rect.into_iter().map(Variant::Integer).collect())?;
                rt.set_object_member(target, "__lp_neutralColor", Variant::Integer(argb));
                let state = &mut rt.host_mut().motion;
                state.requested.remove(&target.0);
                state.drawing.remove(&target.0);
                state.published.remove(&target.0);
                state.clears.insert(target.0, size);
                Ok(Variant::Void)
            }),
            ("setColor", |rt, t, a| {
                let h = this_of(rt, t, "setColor")?;
                let color = crate::natives::need_int(&a, 0, "setColor")? as u32;
                let ticks = finite(&a, 1, 0., "setColor")?;
                let ease = finite(&a, 2, 0., "setColor")?;
                player_mut(rt, h)?.color.set(color, ticks, ease);
                Ok(Variant::Void)
            }),
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Player.finalize")?;
                rt.host_mut().motion.players.remove(&h.0);
                Ok(Variant::Void)
            }),
        ],
    );
    rt.set_object_member(c, "tags", Variant::Void);
    // PlayerLayerQuery.cpp: default event handlers only trace. Ground
    // correction has no destination node on a direct call from a script.
    for key in ["onSync", "onAction", "onGroundCorrection"] {
        rt.register_object_native(c, key, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, key)?;
            player(rt, h)?;
            if std::env::var_os("CRYSIRROR_KRKR_TRACE_MOTION").is_some() {
                eprintln!("[motion] player={} event={key} argc={}", h.0, a.len());
            }
            Ok(Variant::Void)
        });
    }
    install_control(rt, c, emote);
    // A layer adaptor can supply its own sub-image list. Single-image
    // canvases, including the built-in adaptor, have no separate planes.
    rt.register_object_native(c, "getSubImageLayers", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "Motion.Player.getSubImageLayers")?;
        if let Some(layer) = player(rt, h)?.view.canvas
            && layer != h && rt.object_valid(layer)
            && rt.object_member(layer, "getSubImageLayers").object_handle().is_some()
        {
            return rt.call_object_method(layer, "getSubImageLayers", a);
        }
        Ok(Variant::Void)
    });
    view::install(rt,c);
    query::install(rt,c);
}
fn progress(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Motion.Player.progress")?;
    let ms = real(&a, 0, 0.)?;
    let p = player_mut(rt, h)?;
    let ms=match p.speed_ratio {
        Some(ratio) if ratio==state::DEFAULT_RATIO => ms,
        Some(ratio) if ratio>0. => ms*(state::DEFAULT_RATIO/ratio),
        Some(_) => 0.,
        None => ms,
    };
    let ticks=(ms*0.06*p.clock.speed) as f32;
    if !ticks.is_finite()||ticks<0.{return Err(err("invalid motion delta"))}
    let (finished, mut events) = if let Some(resource) = &p.resource
        && resource.model.has_driven_events(&p.object, &p.animation)
    {
        // Follow the control at authored 60 Hz boundaries, including turns
        // and wraps hidden by identical values at the two ends of a long call.
        let mut control = p.control.clone();
        let mut clock = p.clock.clone();
        let mut values = p.event_variables.clone();
        let mut events = Vec::new();
        let mut finished = false;
        let mut elapsed = 0.;
        let mut elapsed_ms = 0.;
        if ticks > 65536. {
            return Err(err("motion event traversal limit"));
        }
        for index in 1..=(ticks.ceil() as usize).max(1) {
            let end = ticks.min(index as f32);
            let end_ms = if end == ticks {
                ms
            } else {
                ms * f64::from(end) / f64::from(ticks)
            };
            control.progress(end - elapsed).map_err(err)?;
            let next = p.bound_variables(&control);
            let (done, batch) = resource
                .model
                .advance_sampled(
                    &p.object,
                    &p.animation,
                    &mut clock,
                    end_ms - elapsed_ms,
                    &values,
                    &next,
                )
                .map_err(err)?;
            if events.len() + batch.len() > 4096 {
                return Err(err("motion event delivery limit"));
            }
            finished |= done;
            events.extend(batch);
            values = next;
            elapsed = end;
            elapsed_ms = end_ms;
        }
        p.clock = clock;
        p.event_variables = values;
        p.control = control;
        (finished, events)
    } else {
        let result = if let Some(resource) = &p.resource {
            resource
                .model
                .advance_with_events(&p.object, &p.animation, &mut p.clock, ms)
                .map_err(err)?
        } else {
            (p.clock.advance_ms(ms).map_err(err)?, Vec::new())
        };
        p.control.progress(ticks).map_err(err)?;
        result
    };
    // Publish progress before invoking handlers that may re-enter or release the player.
    p.color.progress(ticks);
    p.view.progress(ticks);
    p.sync_active=p.sync_waiting && (p.clock.playing || p.control.player().is_timeline_playing(""));
    if finished{events.push(MotionEvent::Sync)}
    for event in events{
        if !rt.object_valid(h)||!rt.host().motion.players.contains_key(&h.0){break}
        let (key,args)=match event{
            MotionEvent::Action{action,layer}=>("onAction",vec![Variant::String(action.to_string()),Variant::String(layer.to_string())]),
            MotionEvent::Sync=>("onSync",Vec::new()),
        };
        if !matches!(rt.object_member(h,key),Variant::Void|Variant::Null){
            rt.call_object_method(h,key,args)?;
        }
    }
    Ok(Variant::Void)
}
fn target_arg(rt: &Rt, a: &[Variant]) -> Result<ObjectHandle> {
    let h = a
        .first()
        .and_then(object_arg)
        .ok_or_else(|| err("draw target Layer required"))?;
    let h = rt.bound_this(h).unwrap_or(h);
    rt.host().layer(h)?;
    Ok(h)
}
fn refit(rt: &mut Rt, target: ObjectHandle) -> Result<()> {
    if let Some(owner) = rt.host().motion.adaptors.get(&target.0).copied() {
        let parent = rt.host().layer(ObjectHandle(owner))?.clone();
        let size = [parent.width.max(1), parent.height.max(1)];
        let old = rt.host().layer(target)?;
        if [old.image_width, old.image_height] != size {
            rt.host_mut()
                .reset_surface(target, size[0], size[1], [0; 4])?;
        }
        let l = rt.host_mut().layer_mut(target)?;
        l.width = size[0];
        l.height = size[1];
        l.visible = true;
        l.dirty = true;
    }
    Ok(())
}
fn draw(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Motion.Player.draw")?;
    draw_sample(rt,h,&a,None)
}
fn capture(rt: &mut Rt, h: ObjectHandle, a: &[Variant]) -> Result<()> {
    let target = target_arg(rt, a)?;
    let (mut sample, _) = make_sample(rt, h, target, None)?;
    let p = player(rt, h)?;
    let key = step_key(&sample.model, &sample.object, &sample.animation);
    sample.previous = p
        .step
        .as_ref()
        .filter(|(k, _)| *k == key)
        .map(|(_, s)| s.clone());
    let history = p
        .view
        .canvas
        .and_then(|canvas| rt.host().motion.captures.get(&canvas.0))
        .filter(|c| c.key == key && c.sequence.ptr_eq(&Arc::downgrade(&p.sequence)))
        .map(|c| c.history.clone());
    let result = rt
        .host_mut()
        .motion
        .workers()?
        .capture(sample, history)
        .map_err(err)?;
    crate::psbfile_plugin::defer_rgba(
        rt,
        target,
        result.texture.size,
        result.texture.rgba.to_vec(),
    )?;
    player_mut(rt, h)?.view.canvas = Some(target);
    Ok(())
}

fn make_sample(
    rt: &Rt,
    h: ObjectHandle,
    target: ObjectHandle,
    matrix: Option<[f32; 6]>,
) -> Result<(MotionSample, Arc<Resource>)> {
    let layer = rt.host().layer(target)?;
    let size = [
        layer.image_width.max(1) as f32,
        layer.image_height.max(1) as f32,
    ];
    let p = player(rt, h)?;
    let resource = p
        .resource
        .clone()
        .ok_or_else(|| err("draw called before play"))?;
    let [alpha, r, g, b] = p.color.argb().to_be_bytes();
    let variables = p.sample_variables();
    let (affine, opacity) = bindings::view_parameters(rt, h, p, matrix)?;
    let sample = MotionSample {
        edits: p.edits.clone(),
        outline: view::outline(&p.outline),
        model: resource.model.clone(),
        object: p.object.clone(),
        animation: p.animation.clone(),
        tick: p.clock.tick,
        variables,
        rgb: [r, g, b],
        affine,
        size,
        opacity: opacity * f32::from(alpha) / 255.,
        // Filled when the job launches, from the player's latest step.
        previous: None,
        coverage_masks: p.mask_mode == MASK_ALPHA,
    };
    Ok((sample, resource))
}
fn draw_sample(
    rt: &mut Rt,
    h: ObjectHandle,
    a: &[Variant],
    matrix: Option<[f32; 6]>,
) -> Result<Variant> {
    let target = target_arg(rt, a)?;
    let target = rt
        .object_member(target, "__motionTarget")
        .object_handle()
        .filter(|t| rt.host().layers.contains_key(&t.0))
        .unwrap_or(target);
    refit(rt, target)?;
    let (sample, resource) = make_sample(rt, h, target, matrix)?;
    let p = player(rt, h)?;
    if std::env::var_os("CRYSIRROR_KRKR_TRACE_MOTION").is_some() {
        eprintln!(
            "[motion] sample layer={} {}/{} tick={:.1} dur={:.1} loop={:?} playing={} opacity={} vars={:?} affine={:?} size={:?}",
            target.0, sample.object, sample.animation, sample.tick, p.clock.timing.duration,
            p.clock.timing.loop_start, p.clock.playing, sample.opacity, sample.variables, sample.affine, sample.size
        );
    }
    let sequence=p.sequence.clone();
    player_mut(rt,h)?.view.canvas=Some(target);
    rt.host_mut().motion.clears.remove(&target.0);
    rt.host_mut()
        .motion
        .requested
        .insert(target.0, (target, h.0, resource, sample, sequence));
    let l = rt.host_mut().layer_mut(target)?;
    l.has_image = true;
    l.blank = false;
    l.full_alpha = None;
    l.dirty = true;
    Ok(Variant::Void)
}
fn reserve(rt: &Rt, bytes: u64, count: u64) -> anyhow::Result<TextureLease> {
    let ledger = rt.host().motion.textures.clone();
    {
        use std::sync::atomic::Ordering::Acquire;
        anyhow::ensure!(
            ledger.bytes.load(Acquire) + bytes <= 512 * 1024 * 1024,
            "motion client texture budget exceeded"
        );
        anyhow::ensure!(
            ledger.count.load(Acquire) + count <= 4096,
            "motion client texture count exceeded"
        );
    }
    ledger
        .bytes
        .fetch_add(bytes, std::sync::atomic::Ordering::AcqRel);
    ledger
        .count
        .fetch_add(count, std::sync::atomic::Ordering::AcqRel);
    Ok(TextureLease {
        ledger,
        bytes,
        count,
        paths: Vec::new(),
    })
}

fn admit(rt: &Rt, model: Arc<MotionModel>, name: &str) -> anyhow::Result<Arc<Resource>> {
    let bytes = model
        .textures()
        .iter()
        .map(|t| t.rgba.len() as u64)
        .sum::<u64>();
    let textures = reserve(rt, bytes, model.textures().len() as u64)?;
    if let Some(dir) = std::env::var_os("CRYSIRROR_KRKR_DUMP_MOTION") {
        fn json(v: &PsbValue) -> serde_json::Value {
            match v {
                PsbValue::Object(o) => o
                    .iter()
                    .map(|(k, v)| (k.clone(), json(v)))
                    .collect::<serde_json::Map<_, _>>()
                    .into(),
                PsbValue::List(l) => l.iter().map(json).collect::<Vec<_>>().into(),
                PsbValue::Int(i) => (*i).into(),
                PsbValue::Float(f) => (*f).into(),
                PsbValue::Double(f) => (*f).into(),
                PsbValue::Bool(b) => (*b).into(),
                PsbValue::String(s) => s.clone().into(),
                other => format!("{other:?}")
                    .chars()
                    .take(64)
                    .collect::<String>()
                    .into(),
            }
        }
        let name = name.replace(['/', '>'], "_");
        let path = std::path::Path::new(&dir).join(format!("model-{name}.json"));
        let _ = std::fs::write(path, serde_json::to_vec(&json(&model.psb().root))?);
    }
    Ok(Arc::new(Resource {
        model,
        textures: std::sync::Mutex::new(textures),
    }))
}

fn publish_pixels(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
    size: [u32; 2],
    rgba: Arc<[u8]>,
) -> anyhow::Result<String> {
    let counter = rt.host().motion.next_texture;
    let slot = 0x5000_0000u32
        .checked_add(counter)
        .ok_or_else(|| anyhow::anyhow!("motion resource slots exhausted"))?;
    rt.host_mut().motion.next_texture = counter
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("motion texture counter overflow"))?;
    let image = crysirror_core::image_processing::RgbaImage::new(client, size, rgba)?;
    Ok(host
        .publish_image_resource(client, slot, Arc::new(image))?
        .path
        .relative()
        .to_owned())
}

fn publish(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
    resource: &Resource,
) -> anyhow::Result<()> {
    let mut textures = resource.textures.lock().unwrap_or_else(|e| e.into_inner());
    for texture in resource.model.textures().iter().skip(textures.paths.len()) {
        textures.paths.push(publish_pixels(
            rt,
            host,
            client,
            [texture.width, texture.height],
            texture.rgba.clone(),
        )?);
    }
    Ok(())
}

/// Owner completion boundary. CPU workers never mutate a VM or engine layers.
pub fn poll(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<bool> {
    anyhow::ensure!(
        !rt.host().motion.cancelled_load,
        "motion load owner invalidated before publication"
    );
    for weak in std::mem::take(&mut rt.host_mut().motion.unpublished) {
        if let Some(resource) = weak.upgrade() {
            publish(rt, host, client, &resource)?;
        }
    }
    let mut loading = false;
    if let Some(mut pending) = rt.host_mut().motion.loading.take() {
        match pending.job.try_take()? {
            None => {
                rt.host_mut().motion.loading = Some(pending);
                loading = true;
            }
            Some(model) => {
                anyhow::ensure!(
                    rt.host().motion.managers.contains_key(&pending.manager),
                    "motion manager invalidated during load"
                );
                let resource = admit(rt, model, &pending.name)?;
                publish(rt, host, client, &resource)?;
                let metadata = resource
                    .model
                    .psb()
                    .root
                    .field("metadata")
                    .map(|m| value(rt, m))
                    .unwrap_or(Variant::Void);
                rt.set_object_member(pending.result, "metadata", metadata);
                rt.host_mut()
                    .motion
                    .managers
                    .get_mut(&pending.manager)
                    .unwrap()
                    .insert(
                        pending.name,
                        Loaded {
                            result: pending.result,
                            refs: 1,
                            resource,
                        },
                    );
            }
        }
    }
    let clears = std::mem::take(&mut rt.host_mut().motion.clears);
    for (target, size) in clears {
        rt.host_mut().motion.drawing.remove(&target);
        rt.host_mut().motion.captures.remove(&target);
        rt.host_mut().motion.echoes.remove(&target);
        rt.host_mut().motion.requested.remove(&target);
        if let Ok(layer) = rt.host().layer(ObjectHandle(target)) {
            host.present_puppet_frame(
                client,
                layer.presentation(),
                &serde_json::to_vec(&PuppetFrame {
                    size,
                    ..Default::default()
                })?,
            )?;
        }
    }
    let targets: Vec<usize> = rt.host().motion.drawing.keys().copied().collect();
    for target in targets {
        let mut job = rt.host_mut().motion.drawing.remove(&target).unwrap();
        if !rt.host().layers.contains_key(&target) {
            continue;
        }
        if let Some(step) = job.job.try_take()? {
            if let Some(p) = rt.host_mut().motion.players.get_mut(&job.player) {
                // Physics follows the published pose and drives the next
                // (a pose of a model the player has since left is skipped).
                if Arc::ptr_eq(&job.sequence,&p.sequence) && p.resource.as_ref().is_some_and(|r| step_key(&r.model, &p.object, &p.animation) == job.key) {
                    p.control.publish(&step.scene);
                    p.step = Some((job.key.clone(), step.scene));
                }
            }
            let mut frame = step.frame;
            let mut paths = job
                .resource
                .textures
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .paths
                .clone();
            let prior = rt.host_mut().motion.captures.remove(&target);
            let mut echo = None;
            if frame.textures.len() > paths.len() {
                let mut prior =
                    prior.ok_or_else(|| anyhow::anyhow!("motion capture lost during draw"))?;
                let texture = prior.history.texture;
                let path = publish_pixels(rt, host, client, texture.size, texture.rgba)?;
                paths.push(path.clone());
                prior.lease.paths.push(path);
                echo = Some(prior.lease);
            }
            if let Some(history) = step.history {
                let lease = reserve(rt, history.texture.rgba.len() as u64, 1)?;
                rt.host_mut().motion.captures.insert(
                    target,
                    Capture {
                        sequence: Arc::downgrade(&job.sequence),
                        key: job.key,
                        history,
                        lease,
                    },
                );
            }
            frame.bind_layers(&paths, frame.coverage_masks);
            frame.validate()?;
            let layer = rt
                .host()
                .layer(job.target)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if std::env::var_os("CRYSIRROR_KRKR_TRACE_MOTION").is_some() {
                eprintln!(
                    "[motion] publish layer={target} attached={} parts={} size={:?}",
                    layer.attached,
                    frame.parts.len(),
                    frame.size
                );
            }
            // Diagnostic: CRYSIRROR_KRKR_DUMP_MOTION=<dir> keeps the latest
            // published frame of each target layer as JSON.
            if let Some(dir) = std::env::var_os("CRYSIRROR_KRKR_DUMP_MOTION") {
                let path = std::path::Path::new(&dir).join(format!("motion-{target}.json"));
                let _ = std::fs::write(path, serde_json::to_vec(&frame)?);
            }
            if layer.attached {
                host.present_puppet_frame(
                    client,
                    layer.presentation(),
                    &serde_json::to_vec(&frame)?,
                )?;
                let state = &mut rt.host_mut().motion;
                state.published.insert(target);
                state.echoes.remove(&target);
                if let Some(lease) = echo {
                    state.echoes.insert(target, lease);
                }
            }
        } else {
            rt.host_mut().motion.drawing.insert(target, job);
        }
    }
    let targets: Vec<usize> = rt.host().motion.requested.keys().copied().collect();
    for target in targets {
        if rt.host().motion.drawing.contains_key(&target) {
            continue;
        }
        let (handle, player, resource, mut sample, sequence) =
            rt.host_mut().motion.requested.remove(&target).unwrap();
        let key = step_key(&sample.model, &sample.object, &sample.animation);
        sample.previous = rt
            .host()
            .motion
            .players
            .get(&player)
            .filter(|p|Arc::ptr_eq(&p.sequence,&sequence))
            .and_then(|p| p.step.as_ref())
            .filter(|(k, _)| *k == key)
            .map(|(_, scene)| scene.clone());
        let history = rt
            .host()
            .motion
            .captures
            .get(&target)
            .filter(|c| c.key == key && c.sequence.ptr_eq(&Arc::downgrade(&sequence)))
            .map(|c| c.history.clone());
        let job = rt
            .host_mut()
            .motion
            .workers()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .sample_with_history(sample, history)?;
        rt.host_mut().motion.drawing.insert(
            target,
            DrawJob {
                sequence,
                target: handle,
                player,
                key,
                resource,
                job,
            },
        );
    }
    Ok(!loading)
}

impl State {
    /// Managers, players, adaptors and in-flight loads/draws.
    pub(crate) fn gc_roots(&self, out: &mut Vec<ObjectHandle>) {
        out.extend(
            self.managers
                .values()
                .flat_map(|m| m.values().map(|l| l.result)),
        );
        out.extend(self.managers.keys().map(|k| ObjectHandle(*k)));
        out.extend(self.players.iter().flat_map(|(k, p)| [ObjectHandle(*k), ObjectHandle(p.manager)]));
        out.extend(self.adaptors.iter().flat_map(|(k, v)| [ObjectHandle(*k), ObjectHandle(*v)]));
        if let Some(l) = &self.loading {
            out.extend([ObjectHandle(l.manager), l.result]);
        }
        out.extend(self.requested.iter().flat_map(|(k, (h, ..))| [ObjectHandle(*k), *h]));
        out.extend(self.drawing.iter().flat_map(|(k, j)| [ObjectHandle(*k), j.target]));
        out.extend(self.published.iter().map(|k| ObjectHandle(*k)));
        out.extend(self.clears.keys().map(|k| ObjectHandle(*k)));
    }
}

fn control<'a>(rt: &'a Rt, t: Option<ObjectHandle>, what: &str) -> Result<&'a eluna::ElunaPlayer> {
    let h = this_of(rt, t, what)?;
    Ok(player(rt, h)?.control.player())
}
fn control_mut<'a>(rt: &'a mut Rt, t: Option<ObjectHandle>, what: &str) -> Result<&'a mut eluna::ElunaPlayer> {
    let h = this_of(rt, t, what)?;
    Ok(player_mut(rt, h)?.control.player_mut())
}
fn finite(args: &[Variant], i: usize, default: f64, what: &str) -> Result<f32> {
    let n = real(args, i, default)?;
    if !(n as f32).is_finite() {
        return Err(err(format!("{what}: nonfinite argument {i}")));
    }
    Ok(n as f32)
}
fn need_real(args: &[Variant], i: usize, what: &str) -> Result<f32> {
    if args.len() <= i {
        return Err(TjsError::bad_param_count());
    }
    finite(args, i, 0., what)
}
fn optional_label(args: &[Variant]) -> Result<String> {
    match args.first() {
        None | Some(Variant::Void) => Ok(String::new()),
        Some(v) => v.to_tjs_string(),
    }
}
fn strings(rt: &mut Rt, items: Vec<String>) -> Variant {
    let items = items.into_iter().map(Variant::String).collect();
    Variant::Object(rt.alloc_array_object(items))
}
fn index(args: &[Variant], i: usize, what: &str) -> Result<usize> {
    let n = int(args, i, 0)?;
    usize::try_from(n).map_err(|_| err(format!("{what}: negative index {n}")))
}
fn write_variable(rt: &mut Rt, t: Option<ObjectHandle>, a: &[Variant], ticks: f32, easing: f32) -> Result<Variant> {
    let h = this_of(rt, t, "setVariable")?;
    let name = string(a, 0, "setVariable")?;
    let value = need_real(a, 1, "setVariable")?;
    let p = player_mut(rt, h)?;
    p.control.player_mut().set_variable_timed(&name, value, ticks.max(0.), easing);
    p.written.insert(name);
    Ok(Variant::Void)
}
/// Timeline, variable-transition and physics members over the shared E-mote
/// control runtime. Times are 1/60 s frames and easing is the E-mote easing
/// value, as the control runtime takes them.
fn install_control(rt: &mut Rt, c: ObjectHandle, emote: bool) {
    if emote {
        methods(rt, c, &[("setVariable", |rt, t, a| {
            let ticks = finite(&a, 2, 0., "setVariable")?;
            let easing = finite(&a, 3, 0., "setVariable")?;
            write_variable(rt, t, &a, ticks, easing)
        })]);
    } else {
        // The motion Player's third argument is a write mode, not a
        // transition time.
        methods(rt, c, &[("setVariable", |rt, t, a| {
            let h = this_of(rt, t, "setVariable")?;
            let mode = int(&a, 2, 0)? as i32;
            let name = string(&a, 0, "setVariable")?;
            let value = need_real(&a, 1, "setVariable")?;
            if name.is_empty() { return Ok(Variant::Void); }
            let p = player_mut(rt, h)?;
            p.control.player_mut().set_variable_timed(&name, value, 0., 0.);
            // PlayerVariable::splitParameterLabel gives :: priority over /.
            if let Some((_, id)) = name.rsplit_once("::").or_else(|| name.rsplit_once('/'))
                && !id.is_empty() {
                p.bindings.insert(id.to_owned(), (name.clone(), mode));
            }
            p.bindings.insert(name.clone(), (name.clone(), mode));
            p.written.insert(name);
            Ok(Variant::Void)
        })]);
    }
    for key in ["hairScale", "partsScale", "bustScale"] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let p = control(rt, t, key)?;
                Ok(Variant::Real(f64::from(match key {
                    "hairScale" => p.hair_scale(),
                    "partsScale" => p.parts_scale(),
                    _ => p.bust_scale(),
                })))
            },
            move |rt: &mut Rt, t, v| {
                let n = v.to_real()?;
                if !n.is_finite() {
                    return Err(err(format!("nonfinite {key}")));
                }
                let p = control_mut(rt, t, key)?;
                match key {
                    "hairScale" => p.set_hair_scale(n as f32),
                    "partsScale" => p.set_parts_scale(n as f32),
                    _ => p.set_bust_scale(n as f32),
                }
                Ok(())
            },
        );
    }
    rt.register_object_native_property(
        c,
        "stealthMotion",
        |rt: &mut Rt, t| {
            let h = this_of(rt, t, "stealthMotion")?;
            Ok(Variant::String(player(rt, h)?.stealth_motion.clone()))
        },
        |rt: &mut Rt, t, v| {
            let h = this_of(rt, t, "stealthMotion")?;
            player_mut(rt, h)?.stealth_motion = v.to_tjs_string()?;
            Ok(())
        },
    );
    methods(
        rt,
        c,
        &[
            ("playTimeline", |rt, t, a| {
                let label = string(&a, 0, "playTimeline")?;
                let flags = int(&a, 1, 0)?;
                if !(0..=3).contains(&flags) {
                    return Err(err(format!("playTimeline: unknown timeline flags {flags:#x}")));
                }
                // A label the model does not define starts nothing.
                control_mut(rt, t, "playTimeline")?.play_timeline(&label, TimelinePlayMode::from_flags(flags as u32));
                Ok(Variant::Void)
            }),
            ("stopTimeline", |rt, t, a| {
                let label = optional_label(&a)?;
                control_mut(rt, t, "stopTimeline")?.stop_timeline(&label);
                Ok(Variant::Void)
            }),
            ("getTimelinePlaying", |rt, t, a| {
                let label = optional_label(&a)?;
                Ok(Variant::Integer(control(rt, t, "getTimelinePlaying")?.is_timeline_playing(&label) as i64))
            }),
            ("isTimelinePlaying", |rt, t, a| {
                let label = optional_label(&a)?;
                Ok(Variant::Integer(control(rt, t, "isTimelinePlaying")?.is_timeline_playing(&label) as i64))
            }),
            ("setTimelineBlendRatio", |rt, t, a| {
                let label = string(&a, 0, "setTimelineBlendRatio")?;
                let ratio = need_real(&a, 1, "setTimelineBlendRatio")?;
                let ticks = finite(&a, 2, 0., "setTimelineBlendRatio")?;
                let easing = finite(&a, 3, 0., "setTimelineBlendRatio")?;
                let stop = a.get(4).is_some_and(|v| v.is_truthy());
                control_mut(rt, t, "setTimelineBlendRatio")?
                    .set_timeline_blend_ratio(&label, ratio, ticks.max(0.), easing, stop);
                Ok(Variant::Void)
            }),
            ("getTimelineBlendRatio", |rt, t, a| {
                let label = string(&a, 0, "getTimelineBlendRatio")?;
                Ok(Variant::Real(f64::from(control(rt, t, "getTimelineBlendRatio")?.timeline_blend_ratio(&label))))
            }),
            ("fadeInTimeline", |rt, t, a| {
                let label = string(&a, 0, "fadeInTimeline")?;
                let ticks = finite(&a, 1, 0., "fadeInTimeline")?;
                let easing = finite(&a, 2, 0., "fadeInTimeline")?;
                control_mut(rt, t, "fadeInTimeline")?.fade_in_timeline(&label, ticks.max(0.), easing);
                Ok(Variant::Void)
            }),
            ("fadeOutTimeline", |rt, t, a| {
                let label = string(&a, 0, "fadeOutTimeline")?;
                let ticks = finite(&a, 1, 0., "fadeOutTimeline")?;
                let easing = finite(&a, 2, 0., "fadeOutTimeline")?;
                control_mut(rt, t, "fadeOutTimeline")?.fade_out_timeline(&label, ticks.max(0.), easing);
                Ok(Variant::Void)
            }),
            ("getMainTimelineLabelList", |rt, t, _| {
                let v = control(rt, t, "getMainTimelineLabelList")?.main_timeline_labels().into_iter().map(str::to_owned).collect();
                Ok(strings(rt, v))
            }),
            ("getDiffTimelineLabelList", |rt, t, _| {
                let v = control(rt, t, "getDiffTimelineLabelList")?.diff_timeline_labels().into_iter().map(str::to_owned).collect();
                Ok(strings(rt, v))
            }),
            ("countMainTimelines", |rt, t, _| {
                Ok(Variant::Integer(control(rt, t, "countMainTimelines")?.main_timeline_labels().len() as i64))
            }),
            ("countDiffTimelines", |rt, t, _| {
                Ok(Variant::Integer(control(rt, t, "countDiffTimelines")?.diff_timeline_labels().len() as i64))
            }),
            ("getMainTimelineLabelAt", |rt, t, a| {
                let i = index(&a, 0, "getMainTimelineLabelAt")?;
                let v = control(rt, t, "getMainTimelineLabelAt")?.main_timeline_labels().get(i).map(|s| s.to_string());
                Ok(Variant::String(v.unwrap_or_default()))
            }),
            ("getDiffTimelineLabelAt", |rt, t, a| {
                let i = index(&a, 0, "getDiffTimelineLabelAt")?;
                let v = control(rt, t, "getDiffTimelineLabelAt")?.diff_timeline_labels().get(i).map(|s| s.to_string());
                Ok(Variant::String(v.unwrap_or_default()))
            }),
            ("getPlayingTimelineInfoList", |rt, t, _| {
                let entries=control(rt,t,"getPlayingTimelineInfoList")?.timeline_info(false);
                Ok(value(rt,&PsbValue::List(entries)))
            }),
            ("countPlayingTimelines", |rt, t, _| {
                Ok(Variant::Integer(control(rt, t, "countPlayingTimelines")?.playing_timeline_info().len() as i64))
            }),
            ("getPlayingTimelineLabelAt", |rt, t, a| {
                let i = index(&a, 0, "getPlayingTimelineLabelAt")?;
                let info = control(rt, t, "getPlayingTimelineLabelAt")?.playing_timeline_info();
                Ok(Variant::String(info.into_iter().nth(i).map(|(l, _)| l).unwrap_or_default()))
            }),
            ("getPlayingTimelineFlagsAt", |rt, t, a| {
                let i = index(&a, 0, "getPlayingTimelineFlagsAt")?;
                let info = control(rt, t, "getPlayingTimelineFlagsAt")?.playing_timeline_info();
                Ok(Variant::Integer(info.into_iter().nth(i).map_or(0, |(_, f)| i64::from(f))))
            }),
            ("getLoopTimeline", |rt, t, a| {
                let label = string(&a, 0, "getLoopTimeline")?;
                Ok(Variant::Integer(control(rt, t, "getLoopTimeline")?.is_loop_timeline(&label) as i64))
            }),
            ("isLoopTimeline", |rt, t, a| {
                let label = string(&a, 0, "isLoopTimeline")?;
                Ok(Variant::Integer(control(rt, t, "isLoopTimeline")?.is_loop_timeline(&label) as i64))
            }),
            ("getTimelineTotalFrameCount", |rt, t, a| {
                let label = string(&a, 0, "getTimelineTotalFrameCount")?;
                let n = control(rt, t, "getTimelineTotalFrameCount")?.timeline_total_frame_count(&label);
                Ok(Variant::Real(f64::from(n.unwrap_or(0.))))
            }),
            ("getVariableRange", |rt, t, a| {
                let label = string(&a, 0, "getVariableRange")?;
                let range = control(rt, t, "getVariableRange")?
                    .variables()
                    .get(&label)
                    .and_then(|v| Some((v.info.min_value?, v.info.max_value?)));
                Ok(match range {
                    Some((lo, hi)) => {
                        let items = vec![Variant::Real(f64::from(lo)), Variant::Real(f64::from(hi))];
                        Variant::Object(rt.alloc_array_object(items))
                    }
                    None => Variant::Void,
                })
            }),
            ("getVariableFrameList", |rt, t, a| {
                let label = string(&a, 0, "getVariableFrameList")?;
                let frames = control(rt, t, "getVariableFrameList")?
                    .variables()
                    .get(&label)
                    .map(|v| v.info.frames.clone())
                    .unwrap_or_default();
                let mut items = Vec::new();
                for frame in frames {
                    let d = rt.alloc_dictionary_object();
                    rt.set_object_member(d, "label", Variant::String(frame.label));
                    rt.set_object_member(d, "value", Variant::Real(f64::from(frame.value)));
                    items.push(Variant::Object(d));
                }
                Ok(Variant::Object(rt.alloc_array_object(items)))
            }),
            ("countVariables", |rt, t, _| {
                Ok(Variant::Integer(control(rt, t, "countVariables")?.variables().len() as i64))
            }),
            ("getVariableLabelAt", |rt, t, a| {
                let i = index(&a, 0, "getVariableLabelAt")?;
                let v = control(rt, t, "getVariableLabelAt")?.variables().keys().nth(i).cloned();
                Ok(Variant::String(v.unwrap_or_default()))
            }),
            ("countVariableFrameAt", |rt, t, a| {
                let i = index(&a, 0, "countVariableFrameAt")?;
                let n = control(rt, t, "countVariableFrameAt")?.variables().values().nth(i).map_or(0, |v| v.info.frames.len());
                Ok(Variant::Integer(n as i64))
            }),
            ("getVariableFrameLabelAt", |rt, t, a| {
                let (i, j) = (index(&a, 0, "getVariableFrameLabelAt")?, index(&a, 1, "getVariableFrameLabelAt")?);
                let v = control(rt, t, "getVariableFrameLabelAt")?
                    .variables().values().nth(i).and_then(|v| v.info.frames.get(j)).map(|f| f.label.clone());
                Ok(Variant::String(v.unwrap_or_default()))
            }),
            ("getVariableFrameValueAt", |rt, t, a| {
                let (i, j) = (index(&a, 0, "getVariableFrameValueAt")?, index(&a, 1, "getVariableFrameValueAt")?);
                let v = control(rt, t, "getVariableFrameValueAt")?
                    .variables().values().nth(i).and_then(|v| v.info.frames.get(j)).map(|f| f.value);
                Ok(Variant::Real(f64::from(v.unwrap_or(0.))))
            }),
            ("initPhysics", state::physics),
            ("serialize", state::serialize),
            ("unserialize", state::unserialize),
            ("startWind", |rt, t, a| {
                let mut v = [0f32; 5];
                for (i, slot) in v.iter_mut().enumerate() {
                    *slot = need_real(&a, i, "startWind")?;
                }
                control_mut(rt, t, "startWind")?.start_wind(v[0], v[1], v[2], v[3], v[4]);
                Ok(Variant::Void)
            }),
            ("stopWind", |rt, t, _| {
                control_mut(rt, t, "stopWind")?.stop_wind();
                Ok(Variant::Void)
            }),
            ("setOuterForce", |rt, t, a| {
                let label = string(&a, 0, "setOuterForce")?;
                let x = need_real(&a, 1, "setOuterForce")?;
                let y = need_real(&a, 2, "setOuterForce")?;
                let ticks = finite(&a, 3, 0., "setOuterForce")?;
                let easing = finite(&a, 4, 0., "setOuterForce")?;
                control_mut(rt, t, "setOuterForce")?.set_outer_force(&label, x, y, ticks.max(0.), easing);
                Ok(Variant::Void)
            }),
            ("getOuterForce", |rt, t, a| {
                let label = optional_label(&a)?;
                let label = if label.is_empty() { "bust".to_owned() } else { label };
                let [x, y] = control(rt, t, "getOuterForce")?.outer_force(&label);
                let items = vec![Variant::Real(f64::from(x)), Variant::Real(f64::from(y))];
                Ok(Variant::Object(rt.alloc_array_object(items)))
            }),
            ("setHairScale", |rt, t, a| {
                let v = need_real(&a, 0, "setHairScale")?;
                control_mut(rt, t, "setHairScale")?.set_hair_scale(v);
                Ok(Variant::Void)
            }),
            ("setPartsScale", |rt, t, a| {
                let v = need_real(&a, 0, "setPartsScale")?;
                control_mut(rt, t, "setPartsScale")?.set_parts_scale(v);
                Ok(Variant::Void)
            }),
            ("setBustScale", |rt, t, a| {
                let v = need_real(&a, 0, "setBustScale")?;
                control_mut(rt, t, "setBustScale")?.set_bust_scale(v);
                Ok(Variant::Void)
            }),
            ("skip", |rt, t, _| {
                let h=this_of(rt,t,"skip")?;
                let p=player_mut(rt,h)?;
                p.control.player_mut().skip();
                p.view.progress(f32::MAX);
                p.color.progress(f32::MAX);
                Ok(Variant::Void)
            }),
            ("pass", |rt, t, _| {
                let h = this_of(rt, t, "pass")?;
                let p = player_mut(rt, h)?;
                p.control.player_mut().pass();
                p.sync_active = false;
                p.sync_waiting = false;
                Ok(Variant::Void)
            }),
        ],
    );
}
