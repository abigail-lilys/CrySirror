// SPDX-License-Identifier: MPL-2.0
//! State-script processes (PPU `game/state-script/ss-*.cpp`) and the
//! script natives that act on them.
//!
//! DC layout: `state-script {name, variable dictionary, initial-state, ?, options, state
//! count, states}`; a state is `{name, block count, blocks}`; a block is
//! `{kind, event, 0, track-group}` with kinds 0 `begin`, 1 `end`, 2 event
//! (name in `event`) and 3 `update` (names from `sub_7DEB70`); a track
//! group is `{track count, tracks}`; a track is `{name, lambda count,
//! [(label, script-lambda)]}`. A track runs its lambdas in order; a wait
//! native suspends the lambda mid-way and the track resumes it when the
//! wait completes (`sub_153618` status 1). `go` posts the `go` event to
//! the calling process and abandons the lambda (status 2): the old
//! state's `end` block runs, then the new state's `begin` block.
//!
//! Engine effects go through [`World`]. Natives without an implementation
//! return 0 and are counted in [`Runtime::missing`] so callers see every
//! gap.
use crate::dc::{Dc, TYPE_STATE_SCRIPT, sid};
use crate::native_names::NATIVES;
use crate::script::{MAX_ARGS, Natives, Outcome, Status, Thread};
use crate::task::Graph;
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

#[path = "ss_npc.rs"]
mod npc_natives;
#[path = "ss_player.rs"]
pub mod player_natives;
#[path = "ss_object.rs"]
pub mod object_natives;
#[path = "ss_sound.rs"]
pub mod sound_natives;
#[path = "ss_vehicle.rs"]
pub mod vehicle_natives;
#[path = "ss_misc.rs"]
pub mod misc_natives;
#[path = "ss_camera.rs"]
mod camera_natives;
#[doc(hidden)]
pub use camera_natives::{AnimatedCameraRequest, CameraRequester, CameraSuccessor};
use camera_natives::{Applied as CameraApplied, Handoff as CameraHandoff, Requests as CameraRequests};
#[path = "ss_rail.rs"]
pub mod rail_natives;
#[path = "ss_uc3.rs"]
mod uc3_natives;
#[path = "ss_uc3_joypad.rs"]
mod uc3_joypad;
#[path = "ss_uc1.rs"]
pub(crate) mod uc1_natives;

/// A script setting override and its inclusive expiration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    value: u32,
    until: SettingClock,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SettingClock {
    HostFrame(u64),
    Uc3GameTick(u64),
}

impl Setting {
    fn through_frame(value: u32, until: u64) -> Self {
        Self { value, until: SettingClock::HostFrame(until) }
    }
    fn uc3_through_tick(value: u32, now: f64, ticks: u64) -> Self {
        Self { value, until: SettingClock::Uc3GameTick(Self::uc3_tick(now).saturating_add(ticks)) }
    }
    fn uc3_tick(now: f64) -> u64 {
        // Same session game clock used by the player graph (900/300 = 3 s).
        (now * 300.).round() as u64
    }
    fn active(self, frame: u64, now: f64) -> bool {
        match self.until {
            SettingClock::HostFrame(until) => frame <= until,
            SettingClock::Uc3GameTick(until) => Self::uc3_tick(now) <= until,
        }
    }
}

/// Native PlayerMelee attack list selector, not the NPC's forced list.
pub(crate) const UC3_PLAYER_ATTACK_LIST: u32 = 0x7b8e_670d;
pub(crate) const UC3_PLAYER_BRAWL: u32 = sid("player-enable-brawl-mode");
pub(crate) const UC3_STEALTH_TRAINING_GATE: u32 = sid("melee-disable-neckbreak");

pub const KIND_BEGIN: u32 = 0;
pub const KIND_END: u32 = 1;
pub const KIND_EVENT: u32 = 2;
/// The `Attack` event and the record type standing for an undecoded
/// attack type.
pub const EVENT_NPC_DEATH: u32 = 0x80618d78;
const EVENT_ATTACK: u32 = 0x0539_335e;
pub const ATTACK_TYPE_UNKNOWN: u32 = 0xffff_ffff;
pub const KIND_UPDATE: u32 = 3;
/// `wait-frames` converts frames at 1/30 s (`*(toc-0x7cb4)` = 0.0333).
const FRAME_SECONDS: f32 = 1. / 30.;
const MAX_ERRORS: usize = 256;
/// Type of UC3 entity groups (`{count, names}`, e.g. `npc-upstairs` in
/// `ss-london`); its type name is not among the recovered strings.
const UC3_ENTITY_GROUP: u32 = 0x0372_cf7e;
/// State changes applied per process and frame.
const MAX_TRANSITIONS: usize = 8;

/// A spawner schema property value.
#[derive(Clone, Debug, PartialEq)]
pub enum Property {
    Int(i32),
    Float(f32),
    Sid(u32),
    Str(String),
    Vec4([f32; 4]),
}

/// Parameter names of `set-single-shader-instance-param` and the
/// `(vector, component)` of `g_optionalInstanceParameters` each sets
/// (`sub_13DBD8` → `sub_F65D0`; the names are not in the `StringId`
/// database).
const INSTANCE_PARAMS: [(u32, usize, usize); 16] = [
    (0xccb3_9f64, 0, 0), (0xc872_82d3, 0, 1), (0xc531_a40a, 0, 2), (0xf4fc_22d9, 0, 3),
    (0xcd6b_33e3, 1, 0), (0xc9aa_2e54, 1, 1), (0xc4e9_088d, 1, 2), (0xf524_8e5e, 1, 3),
    (0xcf02_c66a, 2, 0), (0xcbc3_dbdd, 2, 1), (0xc680_fd04, 2, 2), (0xf74d_7bd7, 2, 3),
    (0xceda_6aed, 3, 0), (0xca1b_775a, 3, 1), (0xc758_5183, 3, 2), (0xf695_d750, 3, 3),
];

const INSTANCE_VECTORS: [u32; 4] = [0x80b9_5849, 0x8478_45fe, 0x893b_6327, 0x8dfa_7e90];

/// How a script light obtains its locator on each frame.
#[derive(Clone, Copy, Debug)]
pub enum LightLocator {
    Frame([f32; 3], [f32; 4]),
    Joint { object: u32, joint: u32 },
}

/// A script particle request, served by the engine after the frame's
/// scripts.
#[derive(Clone, Debug, PartialEq)]
pub enum ParticleRequest {
    Spawn { handle: u32, group: u32, position: [f32; 3], rotation: [f32; 4] },
    Kill { handle: u32 },
}

/// 221188 stores a point. 222EF8 keeps re-evaluating an attachment.
#[derive(Clone, Copy, Debug)]
pub enum LookTarget {
    Object { name: u32, joint: u32 },
    Point([f32; 3]),
}

/// Concrete NPC ScriptSkill +164 or independent +188 waiter. As in 7BF860, completion
/// and retirement may both wake the old track; neither wakes a new
/// track by actor name. Dropping the track does not cancel the actor.
#[derive(Clone, Debug)]
struct ScriptedApReceipt(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl PartialEq for ScriptedApReceipt {
    fn eq(&self, other: &Self) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) }
}

impl ScriptedApReceipt {
    fn pair() -> (Self, ScriptedApCompletion) {
        let object = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        (Self(object.clone()), ScriptedApCompletion(object))
    }

    fn received(&self) -> bool { self.0.load(std::sync::atomic::Ordering::Acquire) }
}

/// Unique sender, retained only by its admitted AP order (entry or exit).
pub struct ScriptedApCompletion(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for ScriptedApCompletion {
    fn drop(&mut self) { self.0.store(true, std::sync::atomic::Ordering::Release); }
}

/// Separate admission to the native ScriptSkill +188 service.
pub enum ScriptedApExitAdmission {
    Receipt,
    Legacy,
    Refused,
}

/// Engine services natives use. Names are `StringId`s.
pub trait World {
    /// Presence of a live, title-specific NPC configuration, not a mesh alone.
    fn uc1_npc_control_ready(&self, _object: u32) -> bool { false }
    fn uc1_npc_control(&mut self, _object: u32) -> Option<&mut crate::uc1_npc::ScriptControl> { None }
    /// Reports whether all three original Jungle birth calls have a real
    /// resident factory, before the stock callback consumes its one-shot.
    fn uc1_jungle_wave_ready(&self) -> bool { false }
    fn uc1_jungle_combat_birth(&mut self, _object: u32) -> bool { false }

    /// Seconds since the level started.
    fn now(&self) -> f64;
    /// 0x97DF4: selected content region and active language channels.
    fn is_japan(&self) -> bool { false }
    fn real_seconds(&self) -> f64 { self.now() }
    /// Script 13C84C consumes an authorized, selected save destination.
    fn request_script_autosave(&mut self) {}
    /// UC3 PlayerMelee component time stamp; no effect on NPCs.
    fn uc3_delay_air_punch(&mut self, _owner: u32, _ticks: u64) {}
    fn print(&mut self, text: &str);
    fn level_spawned(&self, level: u32) -> bool;
    /// 140E50 resolves the primary player's current incarnation and its
    /// active process component before checking the requested level list.
    fn level_spawn_player_ready(&self) -> bool { false }
    fn object_spawned(&self, name: u32) -> bool;
    fn spawn(&mut self, name: u32) -> bool;
    fn kill(&mut self, name: u32) -> bool;
    /// Spawner position and rotation quaternion (x, y, z, w).
    fn locator(&self, name: u32) -> Option<([f32; 3], [f32; 4])>;
    /// A named spawner may have a parented, physical locator separate from
    /// its animation AP. Returns the original locator and its live owner.
    fn spawner_locator(&self, name:u32)->Option<(([f32;3],[f32;4]),Option<u32>)> {
        self.locator(name).map(|f|(f,None))
    }
    fn binding_parent(&self, _object: u32) -> Option<u32> { None }
    fn binding_generation(&self, _object: u32) -> u64 { 0 }
    fn property(&self, spawner: u32, prop: u32) -> Option<Property>;
    /// A resident ScriptedActionPack object is not an actor holding it.
    fn scripted_ap_registered(&self, _spawner: u32) -> bool { false }
    /// Original reference and navigation only, not the live actor controller.
    fn scripted_ap_placed(&self, _spawner: u32) -> bool { false }
    /// The proved controller path alone may accept the +164 receiver.
    /// This hook does not license static locator/Move compatibility.
    fn begin_scripted_ap(
        &mut self, _who: u32, _ap: u32, _completion: Option<ScriptedApCompletion>,
    ) -> bool { false }
    fn begin_scripted_ap_exit(&mut self, _who: u32, _completion: ScriptedApCompletion) -> ScriptedApExitAdmission {
        ScriptedApExitAdmission::Legacy
    }
    /// Fade the screen to `color` at `alpha` (1 opaque) over `seconds`.
    fn fade(&mut self, color: [f32; 3], alpha: f32, seconds: f32);
    fn camera(&mut self, name: u32, seconds: f32);
    #[doc(hidden)]
    fn uc1_camera_command(&mut self, _request: crate::uc1_camera::Command, _fixed_default: Option<f32>) {}
    fn named_follow_camera(&mut self,name:u32,seconds:f32){self.camera(name,seconds);}
    fn pivot_camera(&mut self, name: u32, seconds: f32) { self.camera(name, seconds); }
    fn semi_fixed_camera(&mut self,name:u32,seconds:f32){self.camera(name,seconds);}
    fn camera_rail(&mut self,name:u32,_mode:u32,seconds:f32,_rate:f32,_duration:f32){ self.camera(name,seconds); }
    fn animated_camera(&mut self, name: u32, seconds: f32) { self.camera(name, seconds); }
    #[doc(hidden)]
    fn camera_spawner_revision(&self, _name: u32) -> Option<u64> { None }
    #[doc(hidden)]
    fn remember_scripted_animated_camera(&mut self, _request: AnimatedCameraRequest) {}
    #[doc(hidden)]
    fn active_scripted_animated_camera(&self) -> Option<AnimatedCameraRequest> { None }
    #[doc(hidden)]
    fn replace_scripted_animated_camera(
        &mut self, _from: AnimatedCameraRequest, _next: CameraSuccessor, _seconds: f32,
    ) -> bool { false }
    fn set_e3_loading_screen(&mut self, _enabled: bool) {}
    fn reset_primary_actor(&mut self) {}
    fn secondary_gadgetry(&mut self,_actor:u32,_enabled:bool) {}
    fn external_leg_contact(&mut self,_actor:u32,_enabled:bool) {}
    fn store_camera_locator(&mut self) {}
    fn suppress_cover_camera(&mut self) {}
    fn suppress_in_place_jump(&mut self) {}
    fn force_shorter_jumps(&mut self) {}
    fn suppress_top_ledge_grab(&mut self) {}
    fn force_hanging(&mut self) {}
    fn force_dyno_jump_up(&mut self) {}
    fn select_balance_spawner(&mut self,_spawner:u32) {}
    fn set_follow_profile(&mut self, _distance: f32, _horizontal_fov: f32) {}
    fn restore_camera_locator(&mut self) {}
    fn set_camera_aim_point(&mut self, _point: Option<[f32; 3]>) {}
    /// Release scripted camera `name` (`None`: every scripted camera).
    fn camera_disable(&mut self, _name: Option<u32>) {}
    fn camera_fade_owner(&mut self,name:u32,_seconds:f32){self.camera_disable(Some(name));}
    /// Refresh a named camera request. Blend and hold are 300 Hz ticks.
    fn camera_animation(&mut self, _name: u32, _clip: u32, _blend: i64, _hold: Option<i64>) {}
    fn camera_animation_disable(&mut self, _name: u32, _fade: i64) {}
    fn explosion_impulse(&mut self,_who:u32,_origin:[f32;3],_strength:f32)->Result<()> {Ok(())}
    fn predict_on_physics_driven(&mut self,_object:u32,_on:bool)->bool {false}
    fn freeze_nonphysical_binding(&mut self,_object:u32,_freeze:bool)->bool { false }
    fn player_focus_ignored(&self) -> bool { false }
    fn uc3_current_visibility(&self, _observer: u32, _target: u32) -> bool { false }
    /// Current posed slot zero for an ordinary player contact, if available.
    fn player_contact_point(&self) -> Option<[f32; 3]> { None }
    fn set_focusable(&mut self, _object: u32, _grapple: bool, _enabled: bool) -> bool { false }
    fn set_rope_collision_timeout(&mut self, _object: u32, _seconds: Option<f32>) -> bool { false }
    fn detach_platform(&mut self, _object: u32) -> bool { false }
    /// A scripted walk owns its wait until it arrives or another order replaces it.
    fn walk_player_to(&mut self, _point: [f32; 3]) -> Option<u64> { None }
    fn player_walk_pending(&self, _order: u64) -> bool { false }
    fn uc2_walk_player_to(&mut self, _point: [f32; 3], _keep_speed: bool) -> Option<u64> { None }
    fn uc2_player_walk_completed(&mut self, _order: u64) -> bool { false }
    fn uc2_turn_player_to(&mut self, _point: [f32; 3]) -> Option<u64> { None }
    fn uc2_player_turn_completed(&mut self, _order: u64) -> bool { false }
    fn uc3_movement_row_exists(&self, _gait: u32) -> bool { false }
    fn uc3_queue_directed_move(&mut self, _target: [f32; 3], _rotation: [f32; 4], _speed: f32) -> bool { false }
    // Returns recognition of an authored route, not an arrival/track receipt.
    fn uc3_queue_precise_move(&mut self, _target: [f32; 3], _rotation: [f32; 4]) -> bool { false }
    fn player_controls(&mut self, enabled: bool);
    /// sub_673FC8 sends a selector, not an explicit restriction bitset.
    fn player_control_preset(&mut self, preset: u32) { self.player_controls(preset == 5); }
    fn player_control_mask(&mut self, mask: u32) { self.player_controls(mask == 0); }
    /// Left and right stick (x, y in −1…1) of a controller.
    fn sticks(&self, pad: u32) -> [f32; 4];
    /// Play clip `clip` on `object` (a spawner name or `player`).
    /// False when the object is unknown.
    fn animate(&mut self, _object: u32, _clip: u32, _options: &Animate) -> bool {
        false
    }
    /// Phase (0–1) of the script animation `object` is playing; `None`
    /// once it has ended (or none plays).
    fn update_ap_ref(&mut self, _object: u32, _frame: ([f32; 3], [f32; 4]), _binding: Option<FrameBinding>) {}
    fn animation_phase(&self, _object: u32) -> Option<f32> {
        None
    }
    /// Identity of the request currently occupying a SimpleAnimator.
    fn animation_token(&self,_object:u32)->u64 {0}
    fn foreground_animation(&self, _object: u32) -> Option<u32> { None }
    fn uc3_start_direct_melee(&mut self, _roles: [u32;2], _action: u32,
        _locator: ([f32;3],[f32;4])) -> bool { false }
    fn uc3_start_london_escape(&mut self, _roles: [u32; 2], _action: u32) -> bool { false }
    /// Capture the dispatched instance and request before the script yields.
    fn animation_wait_receipt(&self, object: u32) -> (u32, u64) {
        (object, self.animation_token(object))
    }
    /// Publish controller receipts from preceding script dispatches.
    fn service_animation_receipts(&mut self) {}
    /// Poll the captured instance, not the script role/name used at dispatch.
    fn animation_request_finished(&self, owner: u32, request: u64) -> bool {
        self.animation_token(owner) != request || self.animation_wait_complete(owner)
    }
    /// A stock UC1 @~done callback requires the exact loaded animation.
    /// The ordinary waiter also wakes on failure or replacement.
    fn uc1_igc_clip_finished(&self, _instance: u32, _serial: u64) -> bool { false }
    /// Whether the first requested playthrough has reached its end event.
    /// A looping animation can continue playing after the waiting script wakes.
    fn animation_wait_complete(&self, object: u32) -> bool {
        self.animation_phase(object).is_none()
    }
    /// Whether `object` (`player`, a spawner) stands in trigger region
    /// `region` (a region name `StringId`).
    fn in_region(&self, _object: u32, _region: u32) -> bool {
        false
    }
    /// UC1 OldPlayer queries the already-updated region contact list.
    fn uc1_encounter_spawnable(&self, _actor: u32, _limits: &[u32]) -> Option<bool> { None }
    fn uc1_encounter_draw(&mut self) -> Option<u32> { None }
    fn uc1_ocean_camera_supported(&self) -> bool { false }
    fn uc1_ocean_camera_active(&mut self, _active: bool) {}
    fn uc1_spawn_mist_boat(&mut self, _actor: u32) -> Result<bool, &'static str> {
        Err("stock pirate-boat mist controller is not implemented")
    }
    fn uc1_sync_wheelhouse_task(&mut self, _active: bool) {}
    fn uc1_dive_ground_task_blend_started(&mut self, _task: u32, _flags: u32) {}
    fn uc1_dive_prop_event(&mut self, _object: u32, _event: u32) -> bool { false }
    fn uc1_wheelhouse_event(&mut self, _object: u32, _event: u32) -> bool { false }
    fn uc1_rescue_tail_ready(&self) -> bool { false }
    fn uc1_rescue_lock_observed(&self) -> bool { false }
    fn uc1_rescue_releases_observed(&self) -> bool { false }
    fn uc1_apply_dive_scene_scalar(&mut self, _object: u32, _event: u32, _value: f32) -> bool { false }
    fn uc1_arm_swim_igc(&mut self, _id: u32) -> bool { false }
    fn uc1_set_swim_enabled(&mut self, _enabled: bool) {}
    fn uc1_request_walk_mode(&mut self, _mode: u32) {}
    fn uc1_amazon_head_nod(&mut self) -> bool { false }
    fn uc1_amazon_motion_finished(&self, instance:u32,serial:u64)->bool{
        self.uc1_igc_clip_finished(instance,serial)
    }
    fn uc1_action_pack_reference(&self, _object: u32, _clip: u32) -> Option<([f32; 3], [f32; 4])> { None }


    fn uc1_encounter_actor_alive(&self, _actor: u32) -> Option<bool> { None }
    fn uc1_encounter_crew_reply(&self, _actor: u32) -> Option<crate::uc1_encounter::CrewReply> { None }
    fn uc1_player_in_region(&self, _region: u32) -> bool { false }
    /// 8B8BF4: resolve the gameplay spawner's current weak pair. Scene
    /// cast handles come from the admitted manager's separately ordered slots.
    fn cutscene_game_actor(&self, _name: u32) -> Option<crate::cutscene::WeakActor> { None }
    /// Resolve an existing weak slot directly (never through a name again).
    fn cutscene_actor_is_current(&self, _weak: crate::cutscene::WeakActor) -> bool { false }
    /// 81FFC/709D10 reject retired recipients independently of weak lookup.
    fn cutscene_actor_accepts_event(&self, _actor: crate::cutscene::Actor) -> bool { false }
    /// Feed the actor's event consumer, not ordinary world's visibility,
    /// collision, contact, or a speculative renderer-layer substitute.
    fn cutscene_actor_event(&mut self, _actor: crate::cutscene::Actor, _event: crate::cutscene::ActorEvent) {}
    /// Show or hide a spawned object's entities. False when unknown.
    fn set_visible(&mut self, _object: u32, _visible: bool) -> bool {
        false
    }
    /// Whether `object` (`player`, a character) stands on `support`'s
    /// collision body.
    fn object_on_object(&self, _object: u32, _support: u32) -> bool {
        false
    }
    /// Spawner `name`'s NPC while its process exists: `Some(dead)`.
    fn npc(&self, _name: u32) -> Option<bool> {
        None
    }
    /// NPC predicate 2296A8. Requires an owned player pair, not any
    /// attack, animation, generic contact, or KO.
    fn character_in_melee(&self, name: u32) -> bool {
        self.npc_in_melee_with_player(name)
    }
    /// UC3's event-94/definition flag query. None means a present owner
    /// with an unsupported transition program, not an interruptible owner.
    fn uc3_melee_interrupt_lock(&self, _name: u32) -> Option<bool> { Some(false) }
    fn npc_in_melee_with_player(&self, _name: u32) -> bool {
        false
    }
    /// Whether spawner `name`'s NPC was killed; kept after its process
    /// is gone (the spawner's flag 0x2000_0000).
    fn npc_killed(&self, _name: u32) -> bool {
        false
    }
    /// Kill spawner `name`'s NPC. False when it has none.
    fn npc_die(&mut self, _name: u32) -> bool {
        false
    }
    /// 22B8B8: argument one requests no physics via 1A113C. Distinguish
    /// explicit script deaths from other sources using the common event.
    fn scripted_npc_die(&mut self,name:u32,_disable_physics:bool)->bool{
        self.npc_die(name)
    }
    /// UC1's named ScriptDamage path, not a weapon hit or crew aggregate.
    fn uc1_scripted_npc_die(&mut self, _name: u32, _dont_ragdoll: bool) -> bool { false }
    /// The UC1 lookup reads only the current resident object's terminal state.
    fn uc1_npc_killed(&self, name: u32) -> bool { self.npc(name) == Some(true) }
    /// Live NPC processes.
    fn npc_alive_count(&self) -> u32 {
        0
    }
    /// World frame of joint `joint` of `object` (`player` or a spawner).
    fn joint_locator(&self, _object: u32, _joint: u32) -> Option<([f32; 3], [f32; 4])> {
        None
    }
    /// Add a point light (zero cone) or spot light (cone angle in degrees).
    fn add_dynamic_light(&mut self, _name: u32, _locator: LightLocator, _radius: f32, _cone: f32, _enabled: bool) {}
    /// Move an existing light to a fixed locator, keeping its type and gain.
    fn update_dynamic_light(&mut self, _name: u32, _locator: LightLocator, _radius: f32, _cone: f32) {}
    /// Recolour dynamic light `name`. False when it does not exist.
    fn dynamic_light_color(&mut self, _name: u32, _color: [f32; 3], _gain: f32) -> bool {
        false
    }
    fn remove_dynamic_light(&mut self, _name: u32) {}
    /// Start effect group `group` at a frame; returns its handle (0 when
    /// unsupported).
    fn spawn_particles(&mut self, _group: u32, _position: [f32; 3], _rotation: [f32; 4]) -> u32 {
        0
    }
    fn kill_particles(&mut self, _handle: u32) {}
    /// Set component `component` of instance parameter `vector` of
    /// `object`'s shaders. False when unknown.
    fn set_instance_param(&mut self, _object: u32, _vector: usize, _component: usize, _value: f32) -> bool {
        false
    }
    fn set_instance_vector(&mut self, _object: u32, _vector: usize, _value: [f32; 4]) -> bool {
        false
    }
    /// Whether a world point lies in the presented camera's view frustum.
    fn on_screen(&self, _point: [f32; 3]) -> bool {
        false
    }
    /// UC1's water manager resolves a resident unit by its numeric id.
    fn water_enabled(&self, _id: u32) -> bool { false }
    fn set_water_enabled(&mut self, _id: u32, _enabled: bool) -> anyhow::Result<()> {
        anyhow::bail!("world does not provide UC1 water units")
    }
    /// Read/write the original UC1 water unit's numeric ID offset. It
    /// is a different ABI from the sequel's named spawner command.
    fn uc1_water_offset(&self, _id: u32) -> [f32; 3] { [0.; 3] }
    fn uc1_set_water_offset(&mut self, _id: u32, _offset: [f32; 3]) {}
    /// Move water object `name` to its spawner plus `offset`. False when
    /// unknown.
    fn set_water_offset(&mut self, _name: u32, _offset: [f32; 3]) -> bool {
        false
    }
    /// `speaker` says vox `id`; false when no line plays.
    fn preroll_speech(&mut self, _speaker: u32, _id: u32) {}
    /// Rebind voice references when the original vox-mp top-level requests sync.
    fn sync_mp_voices(&mut self, _voices: crate::vox::VoxTable) {}
    fn say(&mut self, _speaker: u32, _id: u32) -> bool {
        false
    }
    fn start_uc1_igc_speech(&mut self, _speaker: u32, _id: u32) -> Option<crate::vox::SpeechReceipt> {
        None
    }
    fn start_wait_speech(&mut self, speaker: u32, id: u32) -> crate::vox::SpeechStart {
        if self.say(speaker, id) { crate::vox::SpeechStart::Legacy } else { crate::vox::SpeechStart::Unavailable }
    }
    fn speaking(&self, _speaker: u32) -> bool {
        false
    }
    /// The script's instantaneous query; not the non-NPC duration wait.
    fn script_is_speaking(&self, speaker: u32) -> bool {
        self.speaking(speaker)
    }
    fn stop_speaking(&mut self, _speaker: u32) {}
    /// Synchronous NPC voice-controller event, not a queued SSC event.
    fn stop_npc_voice_event(&mut self, _speaker: u32) -> bool { false }
    /// The script's render-settings record (and a second one with its
    /// blend), or `None` for the regions' choice.
    fn set_render_settings(&mut self, _choice: Option<(u32, Option<(u32, f32)>)>) {}
    /// Seconds of the current frame.
    fn frame_seconds(&self) -> f32 {
        FRAME_SECONDS
    }
    /// Show HUD element `name` (`display-button-hud`) for this frame;
    /// `None` hides the hint element (`hide-hint`).
    fn display_hud(&mut self, _name: Option<u32>) {}
    fn uc1_display_button_hud(&mut self, name: u32) { self.display_hud(Some(name)); }
    /// An explosion of `kind` at a frame.
    fn spawn_explosion(&mut self, _kind: u32, _position: [f32; 3], _rotation: [f32; 4]) {}
    /// Show text `id` as an on-screen message.
    fn message(&mut self, _id: u32) {}
    fn registered_message(&mut self,id:u32,_text:u32){self.message(id)}
    /// `spawn-message` with a HUD element: show `element` with text `text`
    /// until `despawn-message` of `id` (the `hint` script's
    /// `(spawn-message id text *hud-hint* 1)`).
    fn show_message(&mut self, _id: u32, _text: u32, _element: u32) {}
    fn hide_message(&mut self, _id: u32) {}
    fn kill_all_breakables(&mut self) {}
    /// The vehicles (tanks, helicopters) by object name.
    fn vehicles(&mut self) -> Option<&mut crate::vehicle::Vehicles> {
        None
    }
    fn vehicles_ref(&self) -> Option<&crate::vehicle::Vehicles> {
        None
    }
    /// Start sound `id`; returns its handle (0 when nothing plays).
    fn play_sound(&mut self, _id: u32, _at: sound_natives::SoundAt, _volume: f32, _pitch: f32) -> u32 {
        0
    }
    /// UC1 PlaySound takes a literal Scream name rather than an audio.bin ID.
    fn play_uc1_sound(&mut self, _name: &str, _volume: f32, _pitch: f32) {}
    fn play_uc1_positioned_sound(&mut self, _name: &str, _position: [f32; 3], _volume: f32, _pitch: f32) {}
    fn stop_sound(&mut self, _handle: u32) {}
    fn set_mixer(&mut self, _mixer: u32) {}
    fn request_audio_rain(&mut self, _level: i32) {}
    /// F44D0: update the live object's navigation shape request. This
    /// does not disable rigid-body collision or write a polygon.
    fn request_nav_blocker_shape(&mut self, _name: u32, _enable: bool) -> bool {
        false
    }
    /// F4348: clear or replace the polygon mark separately owned by
    /// the live object; do not change its shape request.
    fn mark_nav_polygon_under_object(&mut self, _name: u32, _mark: bool) -> bool {
        false
    }
    /// Remove (false) or restore the cover points on object `name`.
    fn object_cover(&mut self, _name: u32, _enabled: bool) -> bool {
        false
    }
    fn enable_action_pack(&mut self, _ap: u32, _enabled: bool) {}
    /// Every value spawner `spawner` has for tag `prop`.
    fn properties(&self, spawner: u32, prop: u32) -> Vec<Property> {
        self.property(spawner, prop).into_iter().collect()
    }
    /// Move spawned object `name` to a frame.
    fn place(&mut self, _name: u32, _position: [f32; 3], _rotation: [f32; 4]) {}
    /// Stop object `name` acting; false when unknown.
    fn make_inert(&mut self, _name: u32) -> bool {
        false
    }
    /// The optional argument selects one of two independent target slots,
    /// not an animation blend. Clearing the high slot reveals the low slot.
    fn look_at(&mut self, _character: u32, _slot: u32, _target: Option<LookTarget>) {}
    fn set_mesh_visible(&mut self, _object: u32, _mesh: u32, _visible: bool) -> bool {
        false
    }
    fn camera_shake(&mut self, _shake: object_natives::Shake) {}
    fn uc1_grenade_camera_shake(&mut self, _amount: f32) -> bool { false }
    fn set_collision_layer(&mut self, _object: u32, _layer: u32) -> bool {
        false
    }
    /// Health fraction of a breakable or rail vehicle.
    fn object_health(&self, _object: u32) -> Option<f32> {
        None
    }
    fn set_player_health_parameters(&mut self, _delay: f32, _rate: f32, _max: i32, _current: i32) -> bool {
        false
    }
    /// Whole points (player component +0x24); do not round a fraction here.
    fn player_hit_points(&self) -> i32 {
        crate::combat::PLAYER_HEALTH as i32
    }
    /// Character health fraction (component +0x3C, A265C).
    fn player_health(&self) -> f32 {
        self.player_hit_points().max(0) as f32 / crate::combat::PLAYER_HEALTH
    }
    /// Stop the selected animation tracks; 6 is the original all-track selector.
    fn stop_animation(&mut self, _object: u32, _selector: u32, _blend: f32) {}
    fn set_animation_speed(&mut self, _object: u32, _speed: f32) -> bool {
        false
    }
    fn set_track_animation_speed(&mut self, object: u32, speed: f32, _selector: u32) -> bool {
        self.set_animation_speed(object, speed)
    }
    fn activate_spline(&mut self, _spline: u32, _active: bool) -> bool {
        false
    }
    /// The id of the object the player carries.
    fn player_carried(&self) -> Option<u32> {
        None
    }
    /// The player process's native state class (`StringId`).
    /// UC1 0x18ff70 looks up the literal name and reads the current native
    /// object's virtual state; it is not a lookup in the UC2 script table.
    fn uc1_object_state(&self, _name: &str) -> Option<u32> { None }
    fn uc3_live_melee_base_state(&self) -> Option<u32> { None }
    fn uc3_victorian_back_attack_root(&self, _player: u32, _actor: u32, _degrees: f32) -> bool { false }
    fn uc3_victorian_ai_interrupt(&mut self, _actor: u32, _active: bool) {}
    fn player_state(&self) -> Option<u32> {
        None
    }
    fn force_death_camera(&mut self, _through_tick: i64) {}
    fn kill_player(&mut self, _ragdoll: bool, _death_camera: bool, _delay: f32) {}
    /// Angle (radians) between a joint's current local rotation and its
    /// bind rotation; `None` when the object has no such joint.
    fn joint_bind_angle(&self, _object: u32, _joint: u32) -> Option<f32> {
        None
    }
    /// The object type (process type) of spawner `name`.
    fn object_type(&self, _name: u32) -> Option<u32> {
        None
    }
    /// Resolve the actual native combat behavior; unknown explicit choices
    /// enter the original fallback, never a made-up movement policy.
    fn npc_combat_behavior_exists(&self, _key: u32) -> bool { false }
    /// The live NPC agents (the NPC manager, `sub_1E2968`).
    fn agents(&mut self) -> Option<&mut crate::npc::Agents> {
        None
    }
    fn request_npc_script_bind(&mut self, who: u32, owner: u32, _wait: bool) -> Option<crate::npc::BindReceipt> {
        self.agents()?.get_mut(who)?.bind_script_owner(owner);
        None
    }
    /// Poll new NPC controller receipts once before visiting script groups.
    fn service_npc_order_receipts(&mut self) {}
    fn agents_ref(&self) -> Option<&crate::npc::Agents> {
        None
    }
    fn uc3_npc_demeanor_request(&mut self,_actor:u32,_slot:u32,_assigned:Option<u32>)->bool {false}
    /// Corners of a navigation path from `from` to `to` ending at `to`;
    /// `None` when either point is off the nav meshes.
    fn nav_path(&self, _from: [f32; 3], _to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
        None
    }
    fn scripted_nav_path(&self, from:[f32;3], to:[f32;3])->Option<Vec<[f32;3]>>{
        self.nav_path(from,to)
    }
    /// If an accepted wait-npc-move-to must outlive an airborne start,
    /// return the identity of the script root that must first be released.
    fn pending_scripted_move(&self, _who: u32, _target: [f32; 3], _producer: u32) -> Option<u64> { None }

    /// A supported one-way action may also beat a valid walking route.
    /// Returns only the walk to the entry and the action ID.
    fn scripted_nav_crossing(&self, _who: u32, _from: [f32;3], _to: [f32;3], _walk: Option<&[[f32;3]]>) -> Option<(Vec<[f32;3]>, u32)> { None }
    /// The cover point nearest `point` (facing away from `threat` when
    /// given).
    fn closest_cover(&self, _point: [f32; 3], _threat: Option<[f32; 3]>) -> Option<[f32; 3]> {
        None
    }
    fn scripted_npc_cover(&self, _who: u32, point: [f32; 3], threat: Option<[f32; 3]>) -> Option<[f32; 3]> {
        self.closest_cover(point, threat)
    }
    /// Position and unit tangent of spline `spline` at arc distance
    /// `distance` (`sub_35A20`).
    fn spline_at(&self, _spline: u32, _distance: f32) -> Option<([f32; 3], [f32; 3])> {
        None
    }
    /// Arc distance along spline `spline` of its point closest to `point`.
    fn spline_distance(&self, _spline: u32, _point: [f32; 3]) -> Option<f32> {
        None
    }
    /// 22DBC8 → 1CDFC0 writes +BC/+C0 and re-enters the skill selector.
    /// Return false for routes not implemented by the named-event controller.
    fn set_named_patrol(&mut self, _actor: u32, _route: u32, _start: i32) -> bool {
        false
    }
    fn spline_length(&self, _spline: u32) -> Option<f32> {
        None
    }
    /// The spline passing within 2 m of `point`, with the point's arc
    /// distance on it.
    fn closest_spline(&self, _point: [f32; 3]) -> Option<(u32, f32)> {
        None
    }
    /// Spawned objects of a process type.
    fn spawned_of_type(&self, _kind: u32) -> Vec<u32> {
        Vec::new()
    }
    fn followers(&mut self) -> Option<&mut crate::follow::Followers> {
        None
    }
    fn followers_ref(&self) -> Option<&crate::follow::Followers> {
        None
    }
    /// The player's ground speed (m/s), the body it stands on or holds,
    /// and seconds since it was last hurt.
    fn stumble_clearance(&self, _position: glam::Vec3, _direction: glam::Vec3, _distance: f32) -> Result<bool> {
        anyhow::bail!("stumble query needs the level collision world")
    }
    fn player_ground_snow_contacts(&self) -> Result<u32> { Ok(0) }
    fn player_ankles(&self) -> Option<[glam::Vec3; 2]> { None }
    fn player_clip(&self, _clip: u32) -> Option<&crate::player::ClipInfo> {
        None
    }
    fn player_speed(&self) -> Option<f32> {
        None
    }
    /// Active EdgePush receiver and the live action animation channel.
    /// Contact alone is not a push (BCAS20097 555030 / 674DFC).
    fn player_edge_push(&self) -> Option<(u32, f32)> { None }
    fn player_support(&self) -> Option<u32> {
        None
    }
    fn player_hit_age(&self) -> f32 {
        f32::INFINITY
    }
    /// The grabbable edge closest to `point` within `reach` metres, as a
    /// frame on it facing out of the wall.
    fn closest_edge(&self, _point: [f32; 3], _reach: f32) -> Option<([f32; 3], [f32; 4])> {
        None
    }
    /// Seconds since the last physical rising edge for a script button.
    fn button_press_interval(&self, _pad: u32, _button: u32) -> f32 {
        f32::MAX
    }
    fn uc1_button_press_interval(&self, pad: u32, button: u32) -> f32 {
        self.button_press_interval(pad, button)
    }
    /// The camera's forward direction.
    fn camera_forward(&self) -> Option<[f32; 3]> {
        None
    }
    /// Retail 6748B8 asks for a category-1 controller action, not whether
    /// an enemy is inside the host's generic Square radius. A backend without
    /// a verified candidate must not release the teaching script.
    fn initiate_melee(&mut self) {}
    fn player_can_melee(&mut self, _script_owner:Option<u32>) -> bool { false }
    fn player_request(&mut self, _request: player_natives::PlayerRequest) {}
    /// UC1 0x195368 sends only to the live generation of OldPlayer.
    fn uc1_has_live_weapon_controller(&self) -> bool { false }
    /// 673B28 -> 5792D8 resolves the current weak primary actor. A
    /// back-end locator alone cannot admit the C8887624 message.
    fn request_primary_kill(&mut self) -> bool { false }
    /// Retail script words: rising edge, falling edge, held. Each word
    /// is a single game-script action selected by sub_137B28, not a
    /// CellPad or host input mask.
    fn pad_buttons(&self, _pad: u32) -> [u32; 3] {
        [0; 3]
    }
    /// UC3 uses physical rising, falling and held masks for the coupled
    /// command profile. Legacy pad-get-info has already reduced them to
    /// one action and is not a suitable source for this path.
    fn uc3_joypad_pad(&self) -> crate::pad::Pad { crate::pad::Pad::default() }
    fn uc3_joypad_extra_buttons(&self) -> [u32;3] { [0;3] }
    /// Time the physical digital bit became fresh, not the last time a
    /// script queried or approved that command. Zero is the reset value.
    fn uc3_joypad_press_at(&self, _mask: u32) -> Option<f64> { None }
    /// A scripted shot from `shooter` at an object or point
    /// (`fire-weapon-at-target`, `emit-bullet-from-spawner`, …); resolved
    /// by the combat step.
    fn scripted_shot(&mut self, _shooter: u32, _target: crate::vehicle::Target) {}
    /// A grenade thrown from `from` to land at `to`.
    fn throw_grenade(&mut self, _from: [f32; 3], _to: [f32; 3]) {}
    /// An explosion that damages NPCs only (`spawn-explosion-npc-only`).
    fn npc_blast(&mut self, _at: [f32; 3]) {}
    /// The camera's eye and orientation.
    fn camera_frame(&self) -> Option<([f32; 3], [f32; 4])> {
        None
    }
}

/// The owning platform of a native bound frame (+8), and the locator
/// expressed in its space (+48). A recycled process name is a new frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameBinding {
    parent: u32,
    generation: u64,
    local: glam::Mat4,
    /// Original get-spawner-locator (+0xC8 body, not the parent's AP).
    /// When present, local is relative to this spawner, not the parent AP.
    source_spawner: Option<u32>,
}

impl FrameBinding {
    fn parent_pose(world: &dyn World, parent: u32) -> Option<glam::Mat4> {
        if !world.object_spawned(parent) { return None; }
        let (p, q) = world.locator(parent)?;
        Some(glam::Mat4::from_rotation_translation(glam::Quat::from_array(q), p.into()))
    }

    pub(crate) fn resolve(self, world: &dyn World) -> Option<glam::Mat4> {
        if world.binding_generation(self.parent) != self.generation { return None; }
        if let Some(name)=self.source_spawner {
            let ((t,q),owner)=world.spawner_locator(name)?;
            return (owner==Some(self.parent)).then(||
                glam::Mat4::from_rotation_translation(glam::Quat::from_array(q),t.into()) * self.local);
        }
        Some(Self::parent_pose(world, self.parent)? * self.local)
    }
}

/// Options of `(animate object clip key value …)`. The keys seen in the
/// level scripts include 2 (blend-in seconds), 4 (blend-out seconds), 7 (an
/// action-pack reference locator, `get-ap-ref-locator` /
/// `get-spawner-locator`) and 11 (force loop).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Animate {
    /// Script that issued this request and whether it waits for completion.
    /// Used to identify the longer synchronized camera take, not as clip state.
    pub producer: Option<u32>,
    #[doc(hidden)]
    pub(crate) camera_request: Option<AnimatedCameraRequest>,
    pub waited: bool,
    /// PPU Animate request +0x24 (option 9). Mode 2 exits to a climb edge.
    pub exit_mode: u32,
    /// Option 8 selects the request track (+4); zero owns the full body.
    pub track: u32,
    /// Option 1, request +08. A signed per-clip rate; zero means hold.
    pub rate: Option<f32>,
    /// Option 6, request +18. 1 carries phase, 2 mirrors it on a clip change.
    pub phase_mode: u32,
    pub blend_in: Option<f32>,
    pub blend_out: Option<f32>,
    /// Option 5: normalized initial phase, request +0x1c. Not seconds.
    pub start_phase: f32,
    /// Option 11 forces the state loop bit even on a one-shot clip.
    pub force_loop: bool,
    /// Option 12 disables a clip's inherent loop on ScriptController.
    pub force_once: bool,
    /// Position and rotation quaternion (x, y, z, w) to play at.
    pub locator: Option<([f32; 3], [f32; 4])>,
    pub binding: Option<FrameBinding>,
}

#[derive(Clone, Debug, PartialEq)]
enum Wait {
    None,
    Until(f64),
    Frame(u64),
    Signal(u32),
    /// Until process variable `var` of `process` equals `value`.
    Var { process: usize, var: u32, value: u32 },
    /// Concrete actor and request, independent of later role lookup.
    Animation(u32, u64),
    PlayerWalk(u64),
    Uc2PlayerTurn(u64),
    Uc2PlayerWalk(u64),
    /// Existing role-level busy observation for separate NPC natives.
    Npc(u32),
    /// ScriptSkill +164 acceptance binds the concrete actor/request to this
    /// track. A different order/actor is not what this waiter observes.
    NpcScriptOrder(crate::npc::ScriptOrderTicket),
    NpcScriptedAp(ScriptedApReceipt),
    NpcScriptedApExit(ScriptedApReceipt),
    NpcBind(crate::npc::BindReceipt),
    /// Legacy voice wait outside the audited NPC voice controller.
    Speech(u32),
    /// Selected SSC track receives a particular voice terminal receipt. Only
    /// refusal uses the original not-played deadline.
    SpeechReceipt(crate::vox::SpeechReceipt, f64),
    /// Until vehicle `name`'s order completes.
    Vehicle(u32),
    /// Until `object` is `distance` along its spline (or leaves it).
    Spline { object: u32, distance: f32 },
}

struct Track {
    lambdas: u32,
    count: u32,
    next: u32,
    thread: Option<Thread>,
    wait: Wait,
    /// A `jump` made by the suspended lambda.
    jump: Option<u32>,
}

#[derive(Clone)]
enum EventArgs {
    /// Native posts are values already, never SS tag/value pairs.
    Words(Vec<u32>),
    BoundFrame(u32),
    AppliedCamera(CameraApplied),
    Script { words: Vec<u32>, tags: Vec<u8> },
}

impl EventArgs {
    /// BCAS20097 83DA8 -> 83430 -> 82FF0, also 854F4 (network flag).
    /// The SS stack carries pairs. The receiving group indexes *records*
    /// (81EEC), not the original words, and tag 4 is not itself a symbol.
    fn from_script(raw: &[u32], network: bool) -> Self {
        if raw.is_empty() {
            return Self::Words(Vec::new());
        }
        let mut words = Vec::with_capacity(raw.len() / 2);
        let mut tags = Vec::with_capacity(raw.len() / 2);
        for pair in raw.chunks_exact(2) {
            let v = pair[1];
            let (tag, payload) = match pair[0] {
                0 => (1, u32::from(v != 0)),
                1 => (2, v),
                2 | 4 => (3, v),
                3 => (6, v),
                // 82F9C copies a vector into a non-scalar record. Keep its
                // place; no vector getter is implemented, never expose the
                // caller's transient address as a symbol or bound frame.
                5 if !network && v != 0 => (8, 0),
                6 => (11, v),
                _ => continue,
            };
            words.push(payload);
            tags.push(tag);
        }
        Self::Script { words, tags }
    }

    fn scalar(&self, index: usize, getter: &str) -> Option<u32> {
        let value = *self.words().get(index)?;
        let Self::Script { tags, .. } = self else { return Some(value) };
        let tag = tags[index];
        match getter {
            "event-arg-symbol" if tag == 3 => Some(value), // 82E4C
            "event-arg-float" => match tag {                // 8506C
                2 => Some((value as i32 as f32).to_bits()),
                3 => Some((value as f32).to_bits()),
                6 => Some(value),
                _ => None,
            },
            "event-arg-int32" | "event-arg-boolean" => {  // 82C04, 83C00
                let integer = match tag {
                    1..=3 => value,
                    6 => f32::from_bits(value) as i32 as u32,
                    _ => return None,
                };
                Some(if getter == "event-arg-boolean" { u32::from(integer != 0) } else { integer })
            }
            _ => None,
        }
    }

    fn words(&self) -> &[u32] {
        match self {
            Self::Words(words) | Self::Script { words, .. } => words,
            Self::BoundFrame(frame) => std::slice::from_ref(frame),
            Self::AppliedCamera(_) => &[],
        }
    }

    fn bound_frame(&self, index: usize) -> Option<u32> {
        match self {
            Self::BoundFrame(frame) if index == 0 => Some(*frame),
            Self::Script { words, tags } if tags.get(index) == Some(&11) => Some(words[index]), // 84EB8
            _ => None,
        }
    }
}

/// 7C8DA8 -> 7DDEF0 -> 7C81D0 creates an SsTrackGroupProcess
/// (B80F53F8) per block invocation, not per SS script or world. Its
/// context at +88 owns the signal queue at +44. 7DD8A0 -> 7D8A34
/// resets +452 even when the same script's begin block runs again.
#[derive(Default)]
struct Signals {
    pending: Vec<(u32, bool)>,
    seen: Vec<u32>,
    recent: Vec<u32>,
}

impl Signals {
    fn post(&mut self, key: u32, transient: bool) {
        // 7D94F8: equal delivery time, ordered by +844 sequence.
        if self.pending.len() < 16 {
            self.pending.push((key, transient));
        }
    }

    fn deliver(&mut self, tracks: &mut [Track]) -> u64 {
        let mut ready = 0;
        for (key, transient) in self.pending.drain(..) {
            // 7D9E88 -> 7D9D18 / 7D9BAC: distinct retained and
            // this-update lists. 7DB738 notifies every parked waiter,
            // even for a transient signal or a full retained list.
            if !transient && self.seen.len() < 16 && !self.seen.contains(&key) {
                self.seen.push(key);
            }
            if self.recent.len() < 8 && !self.recent.contains(&key) {
                self.recent.push(key);
            }
            for (i, track) in tracks.iter_mut().enumerate() {
                if track.wait == Wait::Signal(key) {
                    track.wait = Wait::None;
                    ready |= 1u64 << i;
                }
            }
        }
        ready
    }
}

/// 7DD308 → 7DD098 puts the old track's indexed @~done in that
/// receiving group's queue. A replacement is visible here as retirement
/// of its specific request, not as a global script event or an actor's
/// new busy state. No old group can retain a ticket after it is dropped.
fn deliver_npc_order_receipts(world:&dyn World, tracks:&mut [Track]) -> u64 {
    let mut ready=0;
    let agents=world.agents_ref();
    for (i,track) in tracks.iter_mut().enumerate() {
        let done = match &track.wait {
            Wait::NpcScriptOrder(ticket) => !agents.is_some_and(|a|a.script_order_pending(*ticket)),
            Wait::NpcBind(receipt) => receipt.received(),
            Wait::NpcScriptedAp(receipt) | Wait::NpcScriptedApExit(receipt) => receipt.received(),
            _ => false,
        };
        if done {
            track.wait=Wait::None;
            ready|=1<<i;
        }
    }
    ready
}

struct Group {
    signals: Signals,
    /// A delivery to --all-- that has not started yet. Once entered,
    /// even a suspended handler retires with the rest of the state.
    pending_common_event: bool,
    kind: u32,
    event: u32,
    args: EventArgs,
    /// The process that sent the event (`event-sender`).
    sender: Option<u32>,
    tracks: Vec<Track>,
}

pub struct Process {
    pub name: u32,
    pub script: u32,
    /// Spawner whose properties `tag-*` read.
    pub spawner: Option<u32>,
    pub state: Option<u32>,
    common_state: Option<u32>,
    pub vars: HashMap<u32, u32>,
    /// Immutable class tag defaults (zero discriminator at declaration +8).
    tag_defaults: HashMap<u32, Option<Property>>,
    groups: Vec<Group>,
    events: VecDeque<(u32, EventArgs, Option<u32>)>,
    pending_go: Option<u32>,
    pending_camera_ack: Option<CameraApplied>,
    pub dead: bool,
    /// When the current state began (`wait-until-frame` counts from it).
    pub state_start: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TaskIncarnation {
    task: (usize, usize),
    generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProgressionSaveEntry(TaskIncarnation);

/// A current manager address from TaskManager publication, revalidated
/// on receipt. A chapter/subnode name does not identify an incarnation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PlayerDeathManager {
    owner: TaskIncarnation,
    manager: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrdinaryDeathRecovery {
    /// This manager's predecessor or persistent policy is not implemented.
    Legacy,
    /// A stale manager or an already-owned task transition cannot be retried here.
    Discard,
    Checkpoint,
}

/// A Fail notification targets the live manager (13F388 → 825F0),
/// not a subsequent incarnation of an identically named checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TaskRetry {
    task: (usize, usize),
    generation: u64,
    record: u32,
}

/// Accepted original Dive Boat Fail, held separately from the UC2
/// immediate retry path and the normal task-complete record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Uc1DiveFail {
    owner: TaskIncarnation,
    target: (usize, usize),
    ready_after: u64,
}

/// Runtime state outside the DC memory (so natives can borrow both).
pub struct Inner {
    pub procs: Vec<Process>,
    /// Handles allocated by task entry, distinct from region/spawner processes.
    task_processes: HashMap<(usize, usize), usize>,
    /// Explicit completions of running, script-only arms on this playthrough.
    side_completed:HashSet<(usize,usize)>,
    side_needs_scan:bool,
    bound_frames: HashMap<u32, FrameBinding>,
    native_ids: HashMap<u32, u32>,
    cutscene: crate::cutscene::Director,
    pub frame: u64,
    pub tasks: Graph,
    /// Current `(node, subnode)`.
    pub task: Option<(usize, usize)>,
    pub missing: BTreeMap<&'static str, u32>,
    pub errors: Vec<String>,
    /// A task change requested by `task-subnode-complete` (current task)
    /// or `task-subnode-play`.
    pub task_change: Option<(usize, usize)>,
    task_generation: u64,
    camera_vm: u64,
    camera_request_number: u64,
    // Exclusion only: a solo, named request is necessary for the certified
    // two-owner path. No priority arbitration or camera stack outside it.
    camera_requests: CameraRequests,
    task_retry: Option<TaskRetry>,
    uc1_dive_fail: Option<Uc1DiveFail>,
    /// Module names requested by `add-load-module`/`add-import-module`.
    pub module_requests: Vec<u32>,
    /// Exact names currently mounted for the UC1 DC loader. Shared with Game.
    pub(crate) uc1_module_catalog: std::sync::Arc<HashMap<u32, String>>,
    /// UC1 global AI atom truth values (0x1067e7b0). Checkpoint
    /// serialization/restoration of that table is separate.
    uc1_ai_atoms: HashSet<u32>,
    pub(crate) uc1_messages: crate::hud::Uc1Messages,
    /// `pad-get-info` records by pad (one 28-byte heap record each).
    pads: HashMap<u32, u32>,
    uc3_joypad_filter: uc3_joypad::Filter,
    /// Player movement types from `set-walk-type`/`set-run-type`.
    pub movement: [u32; 2],
    move_tracker: Option<player_natives::MoveTracker>,
    pub prints: Vec<String>,
    /// State of the scripts' random numbers (xorshift).
    rng: u32,
    /// Game statistics by `(stat, qualifier)` (`stat-value?`).
    stats: HashMap<(u32, u32), i32>,
    /// Names of `StringId`s the runtime has seen (natives' names, loaded
    /// symbols), for `string<-string-id`.
    pub names: HashMap<u32, String>,
    /// Script setting overrides by setting id.
    pub settings: HashMap<u32, Setting>,
    /// The player's weapons and their ammo (-1: the weapon's full load).
    pub weapons: BTreeMap<u32, i32>,
    uc1_starting_weapon_set: Option<player_natives::Uc1StartingSet>,
    /// Existing host progression-save request, distinct from script autosave.
    pub save_requested: bool,
    /// The weapon the player holds (the last given).
    pub current_weapon: Option<u32>,
    /// Physical weapon-controller state, independent from the selected inventory slot.
    pub holstered: bool,
    /// Events sent to objects without a script process: target, event,
    /// arguments (drained by the host).
    pub native_events: Vec<(u32, u32, Vec<u32>)>,
    /// `set-move-mode`'s `*player-move-modes*` entry.
    pub move_mode: Option<u32>,
    /// Prone settings record chosen by `player-set-prone-mode`.
    pub prone: Option<u32>,
    /// World time at the last tick.
    now: f64,
    /// The `-disc` command-line id and the FMA flag of the game state.
    pub disc: Option<u32>,
    pub fma: bool,
    /// Task graphs logged in by `game-task-graph-login` (addresses).
    pub task_graphs: Vec<u32>,
    /// The chapter menu needs rebuilding.
    pub task_menu_dirty: bool,
    /// Retail +0x1DE0 (sub_57040): very easy, easy, normal, hard, crushing (0..4).
    pub difficulty: u32,
    /// Retail profile +0x1DEC. Single-player default from the profile constructor.
    pub tutorial_hints: bool,
    /// Game state natives write (journal, HUD, weather, ropes, …).
    pub game: misc_natives::GameState,
}

pub struct Runtime {
    pub dc: Dc,
    pub inner: Inner,
}

/// Native call context: the calling process and the wait it requests.
struct Ctx<'a> {
    inner: &'a mut Inner,
    world: &'a mut dyn World,
    proc: Option<usize>,
    wait: Wait,
    /// Running track's (label/lambda pairs, count, live group index).
    track: Option<(u32, u32, usize)>,
    group_kind: Option<u32>,
    camera_handoff: Option<CameraHandoff>,
    /// Entry index a `jump` continues the track at.
    jump: Option<u32>,
}

/// PPU 0x7c96d4 tests declaration +8 as a discriminator, not an array
/// length: zero is a class tag; nonzero is a process variable. 0x7c981c,
/// 0x7c99a0 and 0x7c9fac fall back to the zero-kind typed value after
/// looking for overrides. They do not share mutable variable storage.
fn process_defaults(dc: &Dc, script: u32) -> Result<(HashMap<u32,u32>,HashMap<u32,Option<Property>>)> {
    let (mut vars,mut tags)=(HashMap::new(),HashMap::new());
    let dict=dc.mem.u32(script+4)?;
    if dict==0 { return Ok((vars,tags)); }
    let count=dc.mem.u32(dict)?;
    ensure!(count<=65536,"state script declaration count");
    if count==0 { return Ok((vars,tags)); }
    let records=dc.mem.u32(dict+4)?;
    dc.mem.bytes(records,count as usize*16)?;
    for i in 0..count {
        let row=records+i*16;
        let (key,ty,variable,ptr)=(dc.mem.u32(row)?,dc.mem.u32(row+4)?,dc.mem.u32(row+8)?!=0,dc.mem.u32(row+12)?);
        if ptr==0 {continue;}
        if !variable {tags.insert(key,None);}
        let (bits,value)=if ty==sid("boolean") || ty==sid("int32") {
            let v=dc.mem.u32(ptr)?;(v,Property::Int(v as i32))
        } else if ty==sid("float") {
            let v=dc.mem.u32(ptr)?;(v,Property::Float(f32::from_bits(v)))
        } else if dc.uc3 && ty==sid("symbol") {
            // BCAS25009 DcTagSymbol 9c2544 -> 9bb164 -> 9badcc(kind 0).
            // For a c4ab6121 declaration, 9bb214 reads the data
            // pointer and 9bb228 returns its first word, including a
            // valid zero SID. UC2 identifier wraps its SID at +4.
            let v=dc.mem.u32(ptr)?;(v,Property::Sid(v))
        } else if ty==sid("identifier") {
            let v=dc.mem.u32(ptr+4)?;(v,Property::Sid(v))
        } else {continue};
        if variable {vars.insert(key,bits);} else {tags.insert(key,Some(value));}
    }
    Ok((vars,tags))
}

fn state_by_name(dc: &Dc, script: u32, name: u32) -> Result<Option<u32>> {
    let (n, states) = (dc.mem.u32(script + 0x14)?, dc.mem.u32(script + 0x18)?);
    ensure!(n < 4096, "state count");
    for i in 0..n {
        let s = states + 12 * i;
        if name == 0 || dc.mem.u32(s)? == name {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// The track group of `state`'s block of `kind` (and `event`).
fn block(dc: &Dc, state: u32, kind: u32, event: u32) -> Result<Option<u32>> {
    let (n, blocks) = (dc.mem.u32(state + 4)?, dc.mem.u32(state + 8)?);
    ensure!(n < 4096, "block count");
    for i in 0..n {
        let b = blocks + 16 * i;
        if dc.mem.u32(b)? == kind && (kind != KIND_EVENT || dc.mem.u32(b + 4)? == event) {
            let g = dc.mem.u32(b + 12)?;
            return Ok((g != 0).then_some(g));
        }
    }
    Ok(None)
}

/// 0x7c8b74 -> 0x7ddfe0 looks up both the active state and --all--
/// (0x29ba234b), in that order. This is a second listener, not a
/// fallback, and events still carry their original sender and arguments.
fn event_handlers(dc:&Dc,p:&Process,state:u32,event:u32)->Result<[Option<u32>;2]>{
    Ok([block(dc,state,KIND_EVENT,event)?,match p.common_state.filter(|s|*s!=state){
        Some(common)=>block(dc,common,KIND_EVENT,event)?,None=>None
    }])
}

fn group(dc: &Dc, kind: u32, event: u32, args: EventArgs, g: u32) -> Result<Group> {
    let (n, tracks) = (dc.mem.u32(g)?, dc.mem.u32(g + 4)?);
    ensure!(n <= 64, "track count");
    let tracks = (0..n)
        .map(|i| {
            let t = tracks + 12 * i;
            Ok(Track { lambdas: dc.mem.u32(t + 8)?, count: dc.mem.u32(t + 4)?, next: 0, thread: None, wait: Wait::None, jump: None })
        })
        .collect::<Result<_>>()?;
    Ok(Group { signals: Signals::default(), pending_common_event: false, kind, event, args, sender: None, tracks })
}

/// BCUS-98103 b1a30 passes Normal=1 to b1928, which writes both
/// options words (+330/+334) on the same object as the title selection.
pub(crate) const DEFAULT_UC1_DIFFICULTY: u32 = 1;

impl Runtime {
    pub fn new(dc: Dc) -> Self {
        static NEXT_CAMERA_VM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let native_ids = crate::native_names::all_natives().map(|(i, n)| (sid(n), i)).collect();
        let difficulty = if dc.uc1 { DEFAULT_UC1_DIFFICULTY } else { 2 };
        Self {
            dc,
            inner: Inner {
                task_processes: HashMap::new(), side_completed:HashSet::new(), side_needs_scan:false,
                bound_frames: HashMap::new(),
                procs: Vec::new(),
                native_ids,
                cutscene: crate::cutscene::Director::default(),
                frame: 0,
                tasks: Graph::default(),
                task: None,
                missing: BTreeMap::new(),
                errors: Vec::new(),
                task_change: None,
                task_generation: 0,
                camera_vm: NEXT_CAMERA_VM.fetch_add(1,std::sync::atomic::Ordering::Relaxed),
                camera_request_number: 0,
                camera_requests: CameraRequests::default(),
                task_retry: None,
                uc1_dive_fail: None,
                module_requests: Vec::new(),
                uc1_module_catalog: Default::default(),
                uc1_ai_atoms: HashSet::new(),
                uc1_messages: Default::default(),
                prints: Vec::new(),
                pads: HashMap::new(),
                uc3_joypad_filter: Default::default(),
                movement: [0; 2],
                move_tracker: None,
                rng: 0x2545_f491,
                stats: HashMap::new(),
                names: crate::native_names::all_natives().map(|(_, n)| (sid(n), n.to_owned())).collect(),
                settings: HashMap::new(),
                weapons: BTreeMap::new(),
                uc1_starting_weapon_set: None,
                prone: None,
                current_weapon: None,
                holstered: true, // 0x6b3014: kNoWeapon; possessing a slot is not drawing it.
                native_events: Vec::new(),
                move_mode: None,
                save_requested: false,
                now: 0.,
                disc: None,
                fma: false,
                task_graphs: Vec::new(),
                task_menu_dirty: false,
                difficulty,
                tutorial_hints: true,
                game: misc_natives::GameState::new(),
            },
        }
    }

    #[cfg(all(test,feature="runtime"))]
    pub(crate) fn bump_camera_task_for_test(&mut self) { self.inner.task_generation += 1; }

    #[cfg(test)]
    pub(crate) fn call_for_test(&mut self, world: &mut dyn World, name: &str, args: &[u32]) -> Result<u32> {
        self.call_in_process_for_test(world, None, name, args)
    }

    #[cfg(test)]
    pub(crate) fn call_in_process_for_test(&mut self, world: &mut dyn World, proc: Option<usize>, name: &str, args: &[u32]) -> Result<u32> {
        let mut ctx = Ctx { inner: &mut self.inner, world, proc, wait: Wait::None, track: None, group_kind: None, camera_handoff: None, jump: None };
        let id = ctx.lookup(sid(name)).context("test native id")?;
        let mut padded = [0; MAX_ARGS];
        padded[..args.len()].copy_from_slice(args);
        let (value, _) = ctx.call(&mut self.dc, id, &padded, args.len() as u32)?;
        Ok(value)
    }

    #[cfg(test)]
    pub(crate) fn run_owned_lambda_for_test(&mut self,world:&mut dyn World,owner:usize,lambda:u32)->Result<Outcome> {
        let mut thread=Thread::new(&self.dc,lambda,&[])?;
        let mut ctx=Ctx{inner:&mut self.inner,world,proc:Some(owner),wait:Wait::None,track:None,group_kind:None,camera_handoff:None,jump:None};
        thread.run(&mut self.dc,&mut ctx)
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn isolate_authored_track_for_test(&mut self, owner: usize, pair: u32) {
        self.isolate_authored_track_count_for_test(owner, pair, 1);
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn isolate_authored_track_count_for_test(&mut self, owner: usize, pair: u32, count: u32) {
        let p = &mut self.inner.procs[owner];
        p.state = None;
        p.common_state = None;
        p.groups = vec![Group {
            signals: Signals::default(), pending_common_event: false, kind: KIND_BEGIN,
            event: 0, args: EventArgs::Words(Vec::new()), sender: None,
            tracks: vec![Track { lambdas: pair, count, next: 0, thread: None, wait: Wait::None, jump: None }],
        }];
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn isolate_feature_receiver_for_test(&mut self, owner: usize, state: u32) -> Result<()> {
        let p=&mut self.inner.procs[owner];
        p.state=state_by_name(&self.dc,p.script,state)?;
        ensure!(p.state.is_some(),"installed feature receiver state");
        p.groups.clear();
        p.events.clear();
        Ok(())
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn suspended_speech_track_for_test(&self, owner: usize) -> bool {
        let process=&self.inner.procs[owner];
        !process.dead && process.groups.iter().any(|g| g.tracks.iter().any(|track|
            track.thread.is_some() && matches!(track.wait, Wait::Speech(..)|Wait::SpeechReceipt(..)|Wait::Until(..))))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn waits_on_authored_time_for_test(&self, owner: usize, lambda_index: u32, until: f64) -> bool {
        self.inner.procs[owner].groups.iter().flat_map(|g| &g.tracks)
            .any(|track| track.next == lambda_index && track.thread.is_some()
                && matches!(track.wait, Wait::Until(time) if time == until))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn waits_for_uc2_script_walk_for_test(&self, owner: usize) -> bool {
        self.inner.procs[owner].groups.iter().flat_map(|g| &g.tracks)
            .any(|track| track.thread.is_some() && matches!(track.wait, Wait::Uc2PlayerWalk(_)))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn waits_for_uc2_script_turn_for_test(&self, owner: usize) -> bool {
        self.inner.procs[owner].groups.iter().flat_map(|g| &g.tracks)
            .any(|track| track.thread.is_some() && matches!(track.wait, Wait::Uc2PlayerTurn(_)))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn suspended_animation_track_for_test(&self, owner: usize) -> bool {
        self.inner.procs[owner].groups.iter().any(|g| g.tracks.iter().any(|track|
            track.thread.is_some() && matches!(track.wait, Wait::Animation(..))))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn waits_for_scripted_ap_for_test(&self, owner: usize) -> bool {
        self.inner.procs[owner].groups.iter().flat_map(|g| &g.tracks)
            .any(|track| matches!(track.wait, Wait::NpcScriptedAp(_)))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn waits_for_scripted_ap_exit_for_test(&self, owner: usize) -> bool {
        self.inner.procs[owner].groups.iter().flat_map(|g| &g.tracks)
            .any(|track| matches!(track.wait, Wait::NpcScriptedApExit(_)))
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn track_waits_for_signal_for_test(&self, owner: usize, signal: u32) -> bool {
        self.inner.procs[owner].groups.iter().any(|g| g.tracks.iter().any(|track|
            track.thread.is_some() && track.wait == Wait::Signal(signal)))
    }

    /// Run a top-level lambda (for example a module's `top-level`) to
    /// completion outside any process. A suspension is an error.
    pub fn run_lambda(&mut self, world: &mut dyn World, lambda: u32, args: &[u32]) -> Result<u32> {
        let mut t = Thread::new(&self.dc, lambda, args)?;
        let mut ctx = Ctx { inner: &mut self.inner, world, proc: None, wait: Wait::None, track: None, group_kind: None, camera_handoff: None, jump: None };
        match t.run(&mut self.dc, &mut ctx)? {
            Outcome::Returned(v) => Ok(v),
            other => anyhow::bail!("top-level lambda ended with {other:?}"),
        }
    }

    /// Prepare the script side of an already loaded realtime cutscene.
    /// `cast` holds original ordered actor slots, not actors guessed from
    /// `scenes.bin` arguments. Ordinary movie tasks must not call this API.
    pub fn prepare_scene_info(
        &mut self, name: u32, cast: &[(u32, crate::cutscene::WeakActor)],
    ) -> Result<Option<crate::cutscene::SceneInstance>> {
        self.inner.cutscene.prepare(&self.dc, name, cast)
    }

    /// 8BFAE8: scene-info entry is synchronous, before the bound
    /// gameplay-actor hide hooks. Repeating an old entry does nothing.
    pub fn enter_scene_info(
        &mut self, world: &mut dyn World, instance: crate::cutscene::SceneInstance,
    ) -> Result<Option<usize>> {
        let Some(callbacks) = self.inner.cutscene.entry(instance) else { return Ok(None); };
        let result = self.run_scene_callbacks(world, &callbacks);
        self.inner.cutscene.notify_bound_cast(world, crate::cutscene::ActorEvent::Hide);
        result.map(Some)
    }

    /// 8C1058: evaluate one advancing raw cutscene controller frame.
    pub fn advance_scene_info(
        &mut self, world: &mut dyn World, instance: crate::cutscene::SceneInstance, frame: f32,
    ) -> Result<Option<usize>> {
        let Some(callbacks) = self.inner.cutscene.advance(instance, frame) else { return Ok(None); };
        self.run_scene_callbacks(world, &callbacks).map(Some)
    }

    /// 8BE088: evaluate the exit rows before restoring exact bound actors.
    /// A prepared but unentered scope has no effects to unwind.
    pub fn exit_scene_info(
        &mut self, world: &mut dyn World, instance: crate::cutscene::SceneInstance,
    ) -> Result<Option<usize>> {
        let Some(callbacks) = self.inner.cutscene.exit(instance) else { return Ok(None); };
        let result = self.run_scene_callbacks(world, &callbacks);
        self.inner.cutscene.notify_bound_cast(world, crate::cutscene::ActorEvent::Show);
        self.inner.cutscene.retire();
        result.map(Some)
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn inner_cutscene_binding_for_test(
        &self, instance: crate::cutscene::SceneInstance, name: u32,
    ) -> Option<crate::cutscene::Actor> {
        self.inner.cutscene.bound_for_test(instance, name)
    }

    #[cfg(all(test, feature = "runtime"))]
    pub(crate) fn notify_cutscene_bound_for_test(&self, world: &mut dyn World, event: crate::cutscene::ActorEvent) {
        self.inner.cutscene.notify_bound_cast(world, event);
    }

    fn run_scene_callbacks(&mut self, world: &mut dyn World, callbacks: &[(u32, [u32; 3])]) -> Result<usize> {
        let mut ctx = Ctx { inner: &mut self.inner, world, proc: None, wait: Wait::None, track: None, group_kind: None, camera_handoff: None, jump: None };
        for (lambda, args) in callbacks {
            ctx.invoke(&mut self.dc, *lambda, args)?;
        }
        Ok(callbacks.len())
    }

    /// Region notifications carry the overlapping object's name as the
    /// first symbol argument (0x115424). Only already bound processes receive them.
    pub(crate) fn post_region_event(&mut self, target: u32, event: u32, object: u32) {
        if let Some(index) = self.process_by_name(target) {
            self.inner.procs[index].events.push_back((event, EventArgs::Words(vec![object]), None));
        }
    }

    /// The native traversal contact path 0x59eaa8 reads the three-word
    /// current feature used by 0x58c09c, resolves its owning object through
    /// 0x3784ac and posts this message with no arguments via 0x820d0.
    /// No broadcast: a script attached to the player or the scene isn't a
    /// substitute for the matched feature's owner.
    pub(crate) fn post_hold_acquired(&mut self, owner: u32) -> Result<bool> {
        self.post_feature_event(owner,0xa337_5591)
    }

    /// Native 0x587000 / 0x58fbe8 post player-climb-up through 0x820d0
    /// to the current collision feature's physical owner (0x3784ac).
    /// This is a separate event from first touching the handhold.
    pub(crate) fn post_pullup_started(&mut self,owner:u32)->Result<bool>{
        self.post_feature_event(owner,sid("player-climb-up"))
    }

    /// 0x6cc6cc sends a separate notification to the selected obstacle as
    /// the targeted ascent begins. Acquiring an arbitrary grip later is not it.
    pub(crate) fn post_obstacle_targeted(&mut self,owner:u32)->Result<bool>{
        self.post_feature_event(owner,0x68ca_61f4)
    }

    /// 5540B8 / 553E0C -> 4FF920: the active edge owner, not the
    /// nearest spawner, receives these even before it permits a push.
    pub(crate) fn post_edge_contact(&mut self, owner: u32, attached: bool) -> Result<bool> {
        self.post_feature_event(owner, if attached { 0x324c_26eb } else { 0xfb74_a996 })
    }

    /// 553C70 -> 820D0 is synchronous. No handler permits pushing; the
    /// reply to a queued (or earlier) event must not affect this query.
    /// Each of the 20 installed handlers is one immediate boolean lambda.
    /// Do not execute other kinds of script effects in a predicate.
    pub(crate) fn edge_push_veto(&mut self, owner: u32) -> Result<bool> {
        let Some(p) = self.process_by_name(owner).map(|i| &self.inner.procs[i]) else { return Ok(false) };
        let Some(active) = p.state else { return Ok(false) };
        let receivers = event_handlers(&self.dc, p, active, 0xf7cb_f005)?;
        for group in receivers.into_iter().flatten() {
            if self.dc.mem.u32(group)? != 1 { return Ok(true) }
            let track = self.dc.mem.u32(group + 4)?;
            if self.dc.mem.u32(track + 4)? != 1 { return Ok(true) }
            let lambda = self.dc.mem.u32(self.dc.mem.u32(track + 8)? + 4)?;
            let mut thread = Thread::new(&self.dc, lambda, &[])?;
            let mut reply = EdgePushReply::default();
            let outcome = thread.run_immediate(&mut self.dc, &mut reply);
            if !matches!(outcome, Ok(Outcome::Returned(_))) || reply.failed || reply.value != Some(false) {
                return Ok(true)
            }
        }
        Ok(false)
    }

    fn post_feature_event(&mut self,owner:u32,event:u32)->Result<bool>{
        let Some(i)=self.process_by_name(owner) else {return Ok(false);};
        let Some(active)=self.inner.procs[i].state else {return Ok(false);};
        if !event_handlers(&self.dc,&self.inner.procs[i],active,event)?.iter().any(Option::is_some) {return Ok(false);}
        self.inner.procs[i].events.push_back((event,EventArgs::Words(Vec::new()),None));
        Ok(true)
    }

    /// 23BEA4 resolves an explicit script recipient via 710C58 and
    /// posts a zero-argument 820D0 event. Never target every nearby NPC.
    pub(crate) fn post_patrol_arrival(&mut self, target: u32, event: u32) -> Result<bool> {
        self.post_feature_event(target,event)
    }

    /// Hint's A6368 posts one empty event to its +0xc4 callback process.
    pub(crate) fn post_native_hint_look(&mut self, owner: u32)->Result<bool>{
        self.post_feature_event(owner,0x3837_5bec)
    }

    /// Native player overhead-release (0x6EE100) posts a zero-argument
    /// 0x380E50B8 to the process bound to the former hold's owning object.
    pub(crate) fn post_hold_release(&mut self, owner: u32) -> bool {
        let Some(i)=self.process_by_name(owner) else {return false;};
        self.inner.procs[i].events.push_back((0x380e_50b8,EventArgs::Words(Vec::new()),None));
        true
    }

    /// Start a process running the state script named `script`.
    pub fn spawn(&mut self, name: u32, script: u32, spawner: Option<u32>) -> Result<usize> {
        let world_now = self.inner.now;
        let addr = *self.dc.symbols.get(&script).with_context(|| format!("state script {script:#010x} is not loaded"))?;
        ensure!(self.dc.mem.type_of(addr)? == TYPE_STATE_SCRIPT, "{script:#010x} is not a state-script");
        let initial = self.dc.mem.u32(addr + 8)?;
        let state = state_by_name(&self.dc, addr, initial)?.or(state_by_name(&self.dc, addr, 0)?);
        let (vars,tag_defaults)=process_defaults(&self.dc,addr)?;
        let mut p = Process { name, script: addr, spawner, state: None, common_state:state_by_name(&self.dc,addr,sid("--all--"))?, vars, tag_defaults, groups: Vec::new(), events: VecDeque::new(), pending_go: None, pending_camera_ack: None, dead: false, state_start: world_now };
        if let Some(s) = state {
            p.state = Some(s);
            if let Some(g) = block(&self.dc, s, KIND_BEGIN, 0)? {
                p.groups.push(group(&self.dc, KIND_BEGIN, 0, EventArgs::Words(Vec::new()), g)?);
            }
        }
        self.inner.procs.push(p);
        Ok(self.inner.procs.len() - 1)
    }

    /// Continue original script-only arms independently of foreground saves.
    /// 7E40B8 and descriptor E01590 -> 7E1B78 require every predecessor's
    /// +1C record to be completed (3); a subnode already active/done is not
    /// launched again. A join with the foreground is not a script-only arm.
    pub(crate) fn active_side_arms(&self,at:(usize,usize))->Vec<(usize,usize)>{
        let graph=&self.inner.tasks;let node=&graph.nodes[at.0];
        let mut queue=graph.parallel_scripts(at);let mut seen=HashSet::new();let mut live=Vec::new();
        let completed=&self.inner.side_completed;
        if completed.is_empty(){return queue}
        let fore_done=graph.completed_at(at);
        while let Some(side)=queue.pop(){
            if !seen.insert(side){continue}
            if !completed.contains(&side){live.push(side);continue}
            let from=node.subnodes[side.1].id;
            for &(_,to) in node.edges.iter().filter(|(source,_)|*source==from){
                let Some(i)=node.subnodes.iter().position(|s|s.id==to) else{continue};
                let next=&node.subnodes[i];
                if next.continue_player.is_some()||next.manager!=crate::task::Manager::None||
                    next.state_script.is_none()||next.on_start.is_some()||next.on_end.is_some(){continue}
                let ready=node.edges.iter().filter(|(_,d)|*d==to).all(|(pred,_)|{
                    node.subnodes.iter().position(|s|s.id==*pred).is_some_and(|j|{
                        let owner=(at.0,j);completed.contains(&owner)||fore_done.contains(&owner)
                    })
                });
                if ready{queue.push((at.0,i))}
            }
        }
        live
    }

    /// The currently selected UC3 primary pad's exact command restriction.
    /// Physical receivers opt in by command ID; never filter all buttons
    /// mapped to a given gesture when an unrelated command is suppressed.
    pub(crate) fn uc3_joypad_command_blocked(&self, command: u32) -> bool {
        self.dc.uc3 && self.inner.uc3_joypad_filter.blocks(command)
    }

    pub(crate) fn uc3_excludes_every_physical_command(&self) -> bool {
        self.dc.uc3 && self.inner.uc3_joypad_filter.excludes_every_command()
    }

    /// BCAS25009 3CF4D4/401BCC/6217E8 use melee-attack + query mode 0.
    /// Ask the mounted profile after the actual command gate; script mode
    /// 1 can independently read the same raw rising edge while this is off.
    pub(crate) fn uc3_physical_melee_requested(&self, world: &dyn World) -> bool {
        const MELEE_ATTACK: u32 = sid("melee-attack"); // 187BB094
        self.dc.uc3 && !self.uc3_joypad_command_blocked(MELEE_ATTACK)
            && uc3_joypad::active(&self.dc, MELEE_ATTACK, world)
    }

    /// 6188DC -> 842D2C -> 876A1C, physical filter mode 0.
    /// Independent of the script release command bound to the same button.
    pub(crate) fn uc3_london_struggle_pressed(&self, world:&dyn World)->bool {
        const STRUGGLE:u32=0x8340_9d18;
        self.dc.uc3 && !self.uc3_joypad_command_blocked(STRUGGLE)
            && uc3_joypad::active(&self.dc,STRUGGLE,world)
    }

    /// Advance every process by one frame.
    pub fn tick(&mut self, world: &mut dyn World) -> Result<()> {
        world.service_animation_receipts();
        world.service_npc_order_receipts();
        self.inner.frame += 1;
        if std::mem::take(&mut self.inner.side_needs_scan) && let Some(at)=self.inner.task {
            for side in self.active_side_arms(at){
                let owner=&self.inner.tasks.nodes[side.0].subnodes[side.1];
                if !owner.level.is_empty()&&!world.level_spawned(sid(&owner.level)){self.inner.side_needs_scan=true;continue}
                // 7E6AB0 → 7E40B8. A live process/foreground shortcut
                // cannot turn a pending join into a runnable side task.
                match self.inner.tasks.activation(&self.dc, side)? {
                    crate::task::Activation::Eligible => {
                        let record = self.dc.mem.u32(owner.address + 0x1c)?;
                        self.dc.mem.write_u32(record, 2)?;
                        self.start_task_process(side)?;
                    }
                    // select_task reconstructs an already active arm
                    // before its level becomes resident. Attach that
                    // process once, never restart an existing owner.
                    crate::task::Activation::Running if !self.inner.task_processes.contains_key(&side) => {
                        self.start_task_process(side)?;
                    }
                    _ => {}
                }
            }
        }
        self.inner.now = world.now();
        if let Some(tracker) = self.inner.move_tracker
            && let Some((position, _)) = world.locator(sid("player")) {
            let events = tracker.sample(position, self.inner.now);
            if events.iter().any(Option::is_some) {
                self.inner.move_tracker = None;
                for event in events.into_iter().flatten() { self.post_global_words(event, &[], None)?; }
            }
        }
        let frame = self.inner.frame;
        self.inner.game.wet_masks.advance(self.inner.now as f32, frame as u64);
        let contacts = if self.inner.game.wet_masks.ground_enabled { world.player_ground_snow_contacts()? } else { 0 };
        self.inner.game.wet_masks.accept_ground_contacts(contacts);
        let now = self.inner.now;
        self.inner.settings.retain(|_, s| s.active(frame, now));
        let mut i = 0;
        while i < self.inner.procs.len() {
            self.step_process(world, i)?;
            i += 1;
        }
        Ok(())
    }

    fn step_process(&mut self, world: &mut dyn World, i: usize) -> Result<()> {
        if self.inner.procs[i].dead {
            return Ok(());
        }
        // Events queued for this process start their handler groups. The
        // native NPC-death broadcaster (0x7cdab0) dispatches once per actor.
        // Do not replace an earlier actor's not-yet-run handler from this
        // same input batch. An older suspended handler may still be replaced.
        let entry_state = self.inner.procs[i].state;
        let mut activation_events = Vec::new();
        let mut received_death = false;
        while let Some((event, args, sender)) = self.inner.procs[i].events.pop_front() {
            if matches!(args,EventArgs::AppliedCamera(r) if !r.receiver_live(&self.inner,world,i)) {
                continue;
            }
            if let Some(state) = self.inner.procs[i].state {
                let listeners=event_handlers(&self.dc,&self.inner.procs[i],state,event)?;
                if listeners.iter().any(Option::is_some) {
                    if event != EVENT_NPC_DEATH || !received_death {
                        self.inner.procs[i].groups.retain(|x| !(x.kind == KIND_EVENT && x.event == event));
                    }
                    received_death |= event == EVENT_NPC_DEATH;
                    let mut arg=Some(args);
                    for (k,handler) in listeners.iter().enumerate().filter_map(|(i,g)|g.map(|g|(i,g))) {
                        let data=if listeners[k+1..].iter().any(Option::is_some) {arg.as_ref().unwrap().clone()} else {arg.take().unwrap()};
                        let mut g=group(&self.dc,KIND_EVENT,event,data,handler)?;
                        g.sender=sender;
                        g.pending_common_event = k == 1;
                        self.inner.procs[i].groups.push(g);
                    }
                } else if sender.is_some()
                    && self.dc.mem.u32(state)? == self.dc.mem.u32(self.inner.procs[i].script + 8)? {
                    // A concurrently activating peer can post its event before
                    // this receiver's first eligible update. Do not bind to an
                    // arbitrary future state: inspect only the state selected
                    // by this update and only for a directed script message.
                    activation_events.push((event, args, sender));
                }
            }
        }
        // `update` runs every frame from its first lambda once done.
        if let Some(state) = self.inner.procs[i].state {
            if !self.inner.procs[i].groups.iter().any(|g| g.kind == KIND_UPDATE) {
                if let Some(g) = block(&self.dc, state, KIND_UPDATE, 0)? {
                    let g = group(&self.dc, KIND_UPDATE, 0, EventArgs::Words(Vec::new()), g)?;
                    self.inner.procs[i].groups.push(g);
                }
            }
        }
        // A state change runs the new state's blocks in the same frame;
        // states that keep changing continue on the next frame.
        let mut common_updated = false;
        for _ in 0..MAX_TRANSITIONS {
            self.run_groups(world, i)?;
            // A go in the active state runs its transition before returning
            // to the process tick. A go in --all-- must not tick it again.
            let p = &self.inner.procs[i];
            if !common_updated && !p.dead && p.pending_go.is_none() {
                common_updated = true;
                self.run_common_update(world, i)?;
            }
            let Some(next) = self.inner.procs[i].pending_go.take() else { break };
            self.transition(world, i, next)?;
        }
        // The original sender addresses a process, not its boot state's
        // handler table (send-event 0x83da8 -> 0x48c78 -> 0x81ffc).
        // In the first train chapter the camera is earlier in our package
        // traversal than the input controller. At t=89.57 it posts the
        // wake-up while both leave their load-wait states. Preserve that
        // single handoff, without replaying events across later gameplay.
        if let Some(active) = self.inner.procs[i].state.filter(|s| Some(*s) != entry_state) {
            for (ev, args, from) in activation_events {
                if event_handlers(&self.dc,&self.inner.procs[i],active,ev)?.iter().any(Option::is_some) {
                    self.inner.procs[i].events.push_back((ev,args,from));
                }
            }
        }
        Ok(())
    }

    // 7C88B0 calls 7DDF44 on the active state, then on 29BA234B (--all--),
    // even when the active state has no update. 7DDF44 runs the first track
    // synchronously (7C81D0, stack context), sharing the owner's locals. It
    // neither resumes other groups a second time nor queues a coroutine.
    fn run_common_update(&mut self, world: &mut dyn World, i: usize) -> Result<()> {
        let p = &self.inner.procs[i];
        let Some(common) = p.common_state.filter(|s| Some(*s) != p.state) else { return Ok(()) };
        let Some(addr) = block(&self.dc, common, KIND_UPDATE, 0)? else { return Ok(()) };
        let update = group(&self.dc, KIND_UPDATE, 0, EventArgs::Words(Vec::new()), addr)?;
        if update.tracks.is_empty() { return Ok(()) }
        let index = p.groups.len();
        self.inner.procs[i].groups.push(update);
        let now = world.now();
        let result = self.run_track(world, i, index, 0, now);
        let update = self.inner.procs[i].groups.pop().expect("transient common update");
        result?;
        let track = &update.tracks[0];
        if track.thread.is_some() || track.next < track.count {
            self.inner.error(format!("process {:#010x}: suspended common update", self.inner.procs[i].name));
        }
        Ok(())
    }

    fn run_groups(&mut self, world: &mut dyn World, i: usize) -> Result<()> {
        let now = world.now();
        let mut gi = 0;
        while gi < self.inner.procs[i].groups.len() {
            // SimpleAnimator posts completion events independently for each
            // actor (0x16298c -> 0x7bf338). A go request aborts its calling
            // lambda and posts a state change (0x7d490c). Preserve sibling
            // completions already due in this dispatch before retiring its
            // tracks. 7D6914 registers a timed thread with 7DA8C0, not a
            // poll belonging to a different track. For example the museum
            // courtyard director releases its camera after 435 frames on
            // another track in the very update that the 14.5s actor ends.
            // Do not start a fresh old-state track or a not-yet-due timer.
            // 7DD5F8 -> 7D8A40 clears only the per-update signal list.
            if self.inner.procs[i].pending_go.is_none() {
                self.inner.procs[i].groups[gi].pending_common_event = false;
            }
            self.inner.procs[i].groups[gi].signals.recent.clear();
            let mut due=deliver_npc_order_receipts(world,&mut self.inner.procs[i].groups[gi].tracks);
            let tracks = &self.inner.procs[i].groups[gi].tracks;
            // The loader accepts at most 64 tracks per group.
            for (index, track) in tracks.iter().enumerate() {
                let already_due = match track.wait {
                    Wait::Animation(object,token) => world.animation_request_finished(object,token),
                    Wait::SpeechReceipt(ref receipt,not_played_until) => receipt.done(now,not_played_until),
                    Wait::Until(deadline) => now >= deadline,
                    _ => false,
                };
                if already_due { due |= 1 << index; }
            }
            for ti in 0..tracks.len() {
                if self.inner.procs[i].dead {
                    return Ok(());
                }
                if self.inner.procs[i].pending_go.is_some() && due & (1 << ti) == 0 {
                    continue;
                }
                self.run_track(world, i, gi, ti, now)?;
            }
            if self.inner.procs[i].pending_go.is_some() {
                return Ok(());
            }
            // 7DCC80 loops over newly due signals after the runnable
            // set. Resume the awakened waiters this update, but do not
            // tick unrelated tracks, including backwards jumps, twice.
            let mut passes = 0;
            loop {
                let g = &mut self.inner.procs[i].groups[gi];
                let mut ready=g.signals.deliver(&mut g.tracks)
                    | deliver_npc_order_receipts(world,&mut g.tracks);
                if ready==0 {break;}
                passes += 1;
                ensure!(passes <= 4096, "signal wake loop");
                while ready != 0 {
                    let ti = ready.trailing_zeros() as usize;
                    ready &= ready - 1;
                    self.run_track(world, i, gi, ti, now)?;
                    if self.inner.procs[i].dead || self.inner.procs[i].pending_go.is_some() {
                        return Ok(());
                    }
                }
            }
            let g = &self.inner.procs[i].groups[gi];
            if g.tracks.iter().all(|t| t.next >= t.count && t.thread.is_none()) {
                self.inner.procs[i].groups.remove(gi);
            } else {
                gi += 1;
            }
        }
        Ok(())
    }

    fn wait_done(&self, wait: &Wait, now: f64) -> bool {
        match wait {
            Wait::None => true,
            Wait::Until(t) => now >= *t,
            Wait::Frame(f) => self.inner.frame >= *f,
            // 7DB738 -> 7DA194 -> 7DAE90 wakes this track on delivery.
            Wait::Signal(_) => false,
            Wait::Var { process, var, value } => self.inner.procs.get(*process).is_none_or(|p| p.vars.get(var).copied().unwrap_or(0) == *value),
            // Resolved against the world in `run_track`.
            Wait::PlayerWalk(_) | Wait::Uc2PlayerTurn(_) | Wait::Uc2PlayerWalk(_) | Wait::Animation(..) | Wait::Npc(_) | Wait::NpcScriptOrder(_) | Wait::NpcBind(_) | Wait::NpcScriptedAp(_) | Wait::NpcScriptedApExit(_) | Wait::Speech(_) | Wait::SpeechReceipt(..) | Wait::Vehicle(_) | Wait::Spline { .. } => false,
        }
    }

    fn run_track(&mut self, world: &mut dyn World, i: usize, gi: usize, ti: usize, now: f64) -> Result<()> {
        let mut guard = 0;
        let mut camera_handoff = None;
        loop {
            let t = &self.inner.procs[i].groups[gi].tracks[ti];
            let done = match t.wait {
                Wait::PlayerWalk(order) => !world.player_walk_pending(order),
                Wait::Uc2PlayerTurn(order) => world.uc2_player_turn_completed(order),
                Wait::Uc2PlayerWalk(order) => world.uc2_player_walk_completed(order),
                Wait::Animation(object,token) => world.animation_request_finished(object,token),
                Wait::Speech(speaker) => !world.speaking(speaker),
                Wait::SpeechReceipt(ref receipt,not_played_until) => receipt.done(now,not_played_until),
                Wait::Vehicle(name) => world.vehicles_ref().and_then(|v| v.vehicles.get(&name)).is_none_or(|v| v.order.is_none()),
                Wait::Npc(name) => world.agents_ref().and_then(|a| a.get(name)).is_none_or(|a| a.order.is_none()),
                Wait::Spline { object, distance } => world.followers_ref().and_then(|f| f.objects.get(&object)).is_none_or(|f| f.spline.is_none() || f.distance >= distance),
                ref w => self.wait_done(w, now),
            };
            if !done {
                return Ok(());
            }
            let mut fresh_lambda = None;
            let mut thread = match self.inner.procs[i].groups[gi].tracks[ti].thread.take() {
                Some(th) => th,
                None => {
                    let t = &self.inner.procs[i].groups[gi].tracks[ti];
                    if t.next >= t.count {
                        return Ok(());
                    }
                    guard += 1;
                    ensure!(guard <= 4096, "track lambda loop");
                    let lambda = self.dc.mem.u32(t.lambdas + 8 * t.next + 4)?;
                    fresh_lambda = Some(lambda);
                    match Thread::new(&self.dc, lambda, &[]) {
                        Ok(th) => th,
                        Err(e) => {
                            // A track entry without a lambda (label only)
                            // has nothing to run.
                            if lambda != 0 {
                                self.inner.error(format!("process {:#010x}: {e:#}", self.inner.procs[i].name));
                            }
                            self.inner.procs[i].groups[gi].tracks[ti].next += 1;
                            continue;
                        }
                    }
                }
            };
            let pairs = {
                let t = &self.inner.procs[i].groups[gi].tracks[ti];
                (t.lambdas, t.count, gi)
            };
            let group_kind = Some(self.inner.procs[i].groups[gi].kind);
            let mut ctx = Ctx { inner: &mut self.inner, world, proc: Some(i), wait: Wait::None, track: Some(pairs), group_kind, camera_handoff: camera_handoff.take(), jump: None };
            let outcome = thread.run(&mut self.dc, &mut ctx);
            let wait = std::mem::replace(&mut ctx.wait, Wait::None);
            let jump = ctx.jump.take();
            let frame = self.inner.frame;
            let outcome = match outcome {
                Ok(o) => o,
                Err(e) => {
                    self.inner.error(format!("process {:#010x}: {e:#}", self.inner.procs[i].name));
                    Outcome::Aborted
                }
            };
            let Some(track) = self.inner.procs.get_mut(i).and_then(|p| p.groups.get_mut(gi)).and_then(|g| g.tracks.get_mut(ti)) else { return Ok(()) };
            match outcome {
                // After a `jump` the track continues at the label's entry
                // (`sub_7DACBC` stores entry − 1; the runner advances).
                // A backward jump waits for the next frame: loops whose
                // waits complete at once here would otherwise spin.
                Outcome::Returned(value) => {
                    let jump = jump.or(track.jump.take());
                    let current = track.next;
                    track.next = jump.unwrap_or(current + 1);
                    track.wait = if jump.is_some_and(|k| k <= current) { Wait::Frame(frame + 1) } else { Wait::None };
                    if value == 1 && jump.is_none() && track.next < track.count
                        && let Some(send) = fresh_lambda
                        && world.active_scripted_animated_camera().is_some()
                        && let Ok(next) = self.dc.mem.u32(track.lambdas+8*track.next+4)
                    {
                        camera_handoff = CameraHandoff::plan(self,world,i,send,next);
                    }
                }
                Outcome::Suspended => {
                    track.jump = jump.or(track.jump.take());
                    track.thread = Some(thread);
                    track.wait = wait;
                    return Ok(());
                }
                Outcome::Aborted => {
                    track.jump = None;
                    track.next = track.count;
                    return Ok(());
                }
            }
        }
    }

    fn transition(&mut self, world: &mut dyn World, i: usize, next: u32) -> Result<()> {
        let camera_ack = self.inner.procs[i].pending_camera_ack.take();
        let script = self.inner.procs[i].script;
        let Some(target) = state_by_name(&self.dc, script, next)? else {
            self.inner.error(format!("process {:#010x}: script {script:#010x} has no state {next:#010x}", self.inner.procs[i].name));
            return Ok(());
        };
        // 7C8B74 → 7C8828 / 7DDFE0 resolves --all-- independently for
        // each delivery. If two messages reach our queue together, a go
        // in the first can retire its own tracks, not erase a subsequent
        // untouched --all-- delivery. Keep its arguments, sender and
        // order. Never re-run a started handler or an old state's event.
        let mut pending = Vec::new();
        if let Some(old) = self.inner.procs[i].state {
            pending.extend(self.inner.procs[i].groups.drain(..).filter(|g| g.pending_common_event));
            if let Some(g) = block(&self.dc, old, KIND_END, 0)? {
                self.inner.procs[i].groups.push(group(&self.dc, KIND_END, 0, EventArgs::Words(Vec::new()), g)?);
                self.run_groups(world, i)?;
            }
        }
        let now = world.now();
        let camera_ack = camera_ack.filter(|r|r.begin_state(target) && r.receiver_live(&self.inner,world,i));
        let p = &mut self.inner.procs[i];
        p.groups.clear();
        p.state = Some(target);
        p.state_start = now;
        if let Some(g) = block(&self.dc, target, KIND_BEGIN, 0)? {
            let args = camera_ack.map_or_else(||EventArgs::Words(Vec::new()),EventArgs::AppliedCamera);
            self.inner.procs[i].groups.push(group(&self.dc,KIND_BEGIN,0,args,g)?);
        }
        // 7C8DA8 runs END and starts BEGIN before returning.
        self.inner.procs[i].groups.extend(pending);
        Ok(())
    }

    /// Native 0x7E6770 creates an SsProcess from subnode +0x30 before
    /// invoking +0x38. Keep its handle for subnode cleanup, not as a
    /// spawnable level object. 0x7E6770 passes the script StringId (not the
    /// task id) to 0x7CCB38. Retail region send-event targets this same id.
    pub(crate) fn start_task_process(&mut self, at: (usize, usize)) -> Result<Option<usize>> {
        let sub = &self.inner.tasks.nodes[at.0].subnodes[at.1];
        let Some(script) = sub.state_script else { return Ok(None) };
        if let Some(&i) = self.inner.task_processes.get(&at) {
            if self.inner.procs.get(i).is_some_and(|p| !p.dead) { return Ok(Some(i)); }
        }
        let index = self.spawn(script, script, None)?;
        self.inner.task_processes.insert(at, index);
        Ok(Some(index))
    }

    pub(crate) fn finish_task(&mut self, world: &mut dyn World, at: (usize, usize), complete: bool) -> Result<()> {
        let mut ctx = Ctx { inner: &mut self.inner, world, proc: None, wait: Wait::None, track: None, group_kind: None, camera_handoff: None, jump: None };
        ctx.finish_task(&mut self.dc, at, complete)
    }

    pub(crate) fn uc1_ai_atom(&self, id: u32) -> bool {
        self.dc.uc1 && self.inner.uc1_ai_atoms.contains(&id)
    }

    pub(crate) fn task_incarnation(&self) -> Option<TaskIncarnation> {
        Some(TaskIncarnation { task: self.inner.task?, generation: self.inner.task_generation })
    }

    /// A synchronous receipt for the exact task selected by change_task.
    pub(crate) fn progression_entry(
        &self, previous: Option<TaskIncarnation>, expected: (usize, usize),
    ) -> Option<ProgressionSaveEntry> {
        // A legacy fallback can enqueue a same-task change to restart,
        // but that is not a progression from another checkpoint.
        let from = previous?;
        self.task_incarnation()
            .filter(|owner| owner.task == expected && owner.task != from.task)
            .map(ProgressionSaveEntry)
    }

    /// Reject proved non-checkpoints before setting the existing host
    /// progression-save request. No new storage/profile consent is inferred
    /// from the task record. Explicit script and recovery requests are separate.
    pub(crate) fn request_progression_autosave(&mut self, entered: ProgressionSaveEntry) -> Result<bool> {
        if self.task_incarnation() != Some(entered.0)
            || !self.inner.tasks.progression_checkpoint_allows_autosave(&self.dc, entered.0.task)?
        {
            return Ok(false);
        }
        self.inner.save_requested = true;
        Ok(true)
    }

    /// Ordinary FF9959E6 source, queried only when the Stage has
    /// published its actual active manager and a living primary Player.
    pub(crate) fn player_death_manager(&self) -> Result<Option<PlayerDeathManager>> {
        let Some(owner) = self.task_incarnation() else { return Ok(None); };
        Ok(self.inner.tasks.primary_death_manager(&self.dc, owner.task)?
            .map(|manager| PlayerDeathManager { owner, manager }))
    }

    /// 7E9708's ordinary Active receiver; the Stage supplies current
    /// phase and Player generation separately. Script Fail is independent.
    pub(crate) fn allows_player_death(&self, bound: PlayerDeathManager) -> Result<bool> {
        Ok(self.player_death_manager()? == Some(bound) && self.inner.task_retry.is_none()
            && self.dc.mem.u32(bound.manager + 8)? & 1 != 0)
    }

    /// Select the proven self-checkpoint terminal of ordinary Fail:
    /// 7EB93C → 7E17B8 → 7E53C8 with reason 0. This method neither
    /// measures a phase clock nor chooses a predecessor.
    pub(crate) fn request_ordinary_death_recovery(&mut self, bound: PlayerDeathManager)
        -> Result<OrdinaryDeathRecovery>
    {
        use OrdinaryDeathRecovery::*;
        if self.player_death_manager()? != Some(bound)
            || self.inner.task_retry.is_some() || self.inner.task_change.is_some()
        {
            return Ok(Discard);
        }
        let task = bound.owner.task;
        let Some(record) = self.inner.tasks.current_retry_record(&self.dc, task)? else {
            return Ok(Legacy);
        };
        self.inner.task_retry = Some(TaskRetry { task, generation: bound.owner.generation, record });
        Ok(Checkpoint)
    }

    /// The stock encounter runner calls vtable +0x48 at end-of-table
    /// (51be04/51bf14 -> 525c58). That makes a TaskManager/Complete
    /// request for this running manager, not for the parallel common lane.
    /// Never promote a waiting or unsupported command to completion.
    pub(crate) fn complete_uc1_dive_wave(&mut self, world: &mut dyn World, owner: TaskIncarnation,
        encounter: u32, result: crate::uc1_encounter::Stop,
    ) -> Result<bool> {
        use crate::task::{Activation, Manager};
        let at = owner.task;
        if !self.dc.uc1 || result != crate::uc1_encounter::Stop::EndOfCommands
            || self.task_incarnation() != Some(owner) || self.inner.task_change.is_some()
            || self.inner.task_retry.is_some() || self.inner.uc1_dive_fail.is_some()
            || self.inner.tasks.activation(&self.dc, at)? != Activation::Running
        { return Ok(false); }
        let node = &self.inner.tasks.nodes[at.0];
        let sub = &node.subnodes[at.1];
        let next_id = match sub.name.as_str() {
            "encounter-first-wave" if encounter == sid("*dive-boat-encounter-first-wave*") => sid("encounter-second-wave"),
            "encounter-second-wave" if encounter == sid("*dive-boat-encounter-second-wave*") => sid("encounter-turret-boat"),
            "encounter-turret-boat" if encounter == sid("*dive-boat-encounter-turret-boat*") => sid("movie-1"),
            _ => return Ok(false),
        };
        if node.name != "dive-boat" || sub.level != "dive-boat"
            || !matches!(sub.manager, Manager::Uc1DiveBoatEncounter(id) if id == encounter)
            || !node.edges.contains(&(sub.id, next_id))
        { return Ok(false); }
        let Some(next) = self.inner.tasks.next(at).filter(|&next| next.0 == at.0
            && node.subnodes[next.1].id == next_id) else { return Ok(false); };
        if next_id == sid("movie-1")
            && !matches!(&node.subnodes[next.1].manager, Manager::PlayMovie(clip) if clip == "01c-01d-02a-sequence")
        { return Ok(false); }
        // Keep the original turret on_end lambda, which finishes the
        // parallel common task as a consequence of this foreground end.
        self.finish_task(world, at, true)?;
        if self.inner.task_change.is_none()
            && self.inner.tasks.activation(&self.dc, next)? == Activation::Eligible
        {
            self.inner.task_change = Some(next);
        }
        Ok(true)
    }

    /// Original Fail_StateCreator 5233d8 installs 100b0d38. Entry
    /// 524cc8 -> 526620 fixes the transition clock once; update
    /// 525518 uses max(v60 + 2s, v64 + 1s). Dive Boat's v60 is
    /// 2s (523270); the verified no-ragdoll swim-cue path has no
    /// combat hit on OldPlayer+853, so v64 is at most 3s. Do not
    /// offer this fixed clock to hit-driven deaths or other managers.
    pub(crate) fn queue_uc1_dive_swim_fail(&mut self, owner: TaskIncarnation, now: u64) -> Result<bool> {
        let at = owner.task;
        if self.task_incarnation() != Some(owner) || self.inner.uc1_dive_fail.is_some()
            || self.inner.task_change.is_some() || self.inner.task_retry.is_some()
            || self.inner.tasks.activation(&self.dc, at)? != crate::task::Activation::Running
        { return Ok(false); }
        let Some(target) = self.uc1_dive_playable_retry(at)? else { return Ok(false); };
        let Some(ready_after) = now.checked_add(1200) else { return Ok(false); };
        self.inner.uc1_dive_fail = Some(Uc1DiveFail { owner, target, ready_after });
        Ok(true)
    }

    /// The reverse selector and its result are separate from cold-load
    /// capability. Only a playable ship checkpoint with an authored
    /// Player is covered by this eligibility gate. A graph altered to
    /// select the movie does not make the gameplay restart a film.
    pub(crate) fn uc1_dive_playable_retry(&self, source: (usize, usize)) -> Result<Option<(usize, usize)>> {
        let Some(target) = self.inner.tasks.uc1_dive_retry_target(&self.dc, source)? else { return Ok(None); };
        let sub = &self.inner.tasks.nodes[target.0].subnodes[target.1];
        Ok((sub.continue_player.is_some() && sub.level == "dive-boat"
            && matches!(sub.manager, crate::task::Manager::Uc1DiveBoatEncounter(_))).then_some(target))
    }

    pub(crate) fn cancel_uc1_dive_swim_fail(&mut self, owner: TaskIncarnation) {
        if self.inner.uc1_dive_fail.is_some_and(|request| request.owner == owner) {
            self.inner.uc1_dive_fail = None;
        }
    }

    /// 525664 -> 51efc8 -> 521120 selects Cold Continue; the success
    /// callback is not run. Revalidate both the sending task and its
    /// independently selected checkpoint after the manager wait.
    pub(crate) fn consume_uc1_dive_swim_fail(&mut self, active: Option<(usize, usize)>, now: u64)
        -> Result<Option<(usize, usize)>>
    {
        let Some(fail) = self.inner.uc1_dive_fail else { return Ok(None); };
        let at = fail.owner.task;
        if active != Some(at) || self.task_incarnation() != Some(fail.owner)
            || self.inner.task_change.is_some()
            || self.inner.tasks.activation(&self.dc, at)? != crate::task::Activation::Running
            || self.uc1_dive_playable_retry(at)? != Some(fail.target)
        {
            self.inner.uc1_dive_fail = None;
            return Ok(None);
        }
        if now < fail.ready_after { return Ok(None); }
        self.inner.uc1_dive_fail = None;
        Ok(Some(fail.target))
    }

    /// Consume a reason-0 request only for the stage's current task and
    /// still-current manager. The stage calls the cold-entry path separately;
    /// this is neither the task's +3C success callback nor an autosave.
    pub(crate) fn consume_task_retry(&mut self, active: Option<(usize, usize)>) -> Result<bool> {
        let Some(request) = self.inner.task_retry.take() else { return Ok(false); };
        if active != Some(request.task) || self.inner.task != active
            || request.generation != self.inner.task_generation
            || self.inner.tasks.current_retry_record(&self.dc, request.task)? != Some(request.record)
        {
            return Ok(false);
        }
        self.dc.mem.write_u32(request.record, 0)?;
        if let Some(index) = self.inner.task_processes.remove(&request.task)
            && let Some(process) = self.inner.procs.get_mut(index)
        {
            process.dead = true;
        }
        Ok(true)
    }

    /// Make `at` the current task subnode. Completion is native runtime
    /// state in each subnode's +0x1c record: word 0 is 3 once complete
    /// (`task-subnode-complete?` in `task-defines.bin`). On a cold checkpoint,
    /// include task-only effects of skipped predecessors before scheduling.
    pub fn select_task(&mut self, at: (usize, usize)) -> Result<()> {
        let continuing=self.inner.task.is_some_and(|prev|prev==at || (prev.0==at.0 && self.inner.tasks.before(prev,at)));
        let completed = self.inner.tasks.completed_at(at);
        if !continuing {
            self.inner.side_completed = self.inner.tasks.restored_sides(&mut self.dc, at, &completed)?;
            self.inner.side_needs_scan = false;
        }
        let parallel = self.active_side_arms(at);
        let amazon_statue=self.inner.tasks.uc1_amazon_statue_side(&self.dc,at)?
            .filter(|side|!self.inner.side_completed.contains(side));
        let temple_forward=self.inner.tasks.uc1_temple_forward_side(&self.dc,at)?
            .filter(|side|!self.inner.side_completed.contains(side));
        // A background script survives advancing the other arm of the fork.
        // On leaving its scope retire just its task-owned process (the
        // script-only branches selected by parallel_scripts have no callbacks).
        self.inner.task_processes.retain(|owner, i| {
            if *owner == at || parallel.contains(owner) { return true; }
            if let Some(p) = self.inner.procs.get_mut(*i) { p.dead = true; }
            false
        });
        self.inner.task = Some(at);
        // This retail Chateau process uses nd-script-funcs EBEE8318,
        // which reads the original subnode +30 word, not the UC2
        // status-record pointer. Both ordered predicates must see the
        // same checkpoint closure: north-grounds complete takes the
        // earlier done branch; only cave-well complete enters post-IGC.
        // 9D8550 publishes complete (4); 9D87CC publishes running (3).
        if self.dc.uc3 && !self.dc.uc1 {
            let tasks = &self.inner.tasks;
            if let Some((node, _)) = tasks.find_in_node(sid("chateau"), sid("cha-manor-north-ai")) {
                let owner = &tasks.nodes[node];
                for name in [sid("cha-cave-well"), sid("cha-manor-north-grounds")] {
                    if let Some(index) = owner.subnodes.iter().position(|row| row.id == name) {
                        let selected = (node,index);
                        let status = if completed.contains(&selected) { 4 }
                            else if selected == at { 3 } else { 0 };
                        self.dc.mem.write_u32(owner.subnodes[index].native + 0x30, status)?;
                    }
                }
            }
        }
        // These two stock Docks rows are read through nd-script-funcs
        // EBEE8318 and 1A0506FC by the original first-runners process
        // (+3BC/+3D4/+3EC of ss-grave-03-docks-ai). The shadow record
        // below is not their +30 word. Re-entering mid already follows
        // intro and start in the original task graph: do not replay
        // the older wave. This does not publish mid's combat completion.
        if self.dc.uc3 && !self.dc.uc1 {
            let tasks = &self.inner.tasks;
            if let Some((node, side)) = tasks.find_in_node(sid("grave"), sid("grave-03-docks-ai"))
                && tasks.nodes[node].subnodes[side].level.is_empty()
                && tasks.nodes[node].subnodes[side].state_script == Some(sid("ss-grave-docks-ai"))
            {
                for id in [sid("grave-03-docks-intro"), sid("grave-03-docks-start")] {
                    if let Some(selected) = tasks.find_in_node(sid("grave"), id) {
                        let subnode = &tasks.nodes[selected.0].subnodes[selected.1];
                        if self.dc.mem.u32(subnode.native+4)? != id { continue; }
                        let status = if completed.contains(&selected) { 4 }
                            else if selected == at { 3 } else { 0 };
                        self.dc.mem.write_u32(subnode.native+0x30,status)?;
                    }
                }
            }
        }
        for i in 0..self.inner.tasks.nodes.len() {
            for j in 0..self.inner.tasks.nodes[i].subnodes.len() {
                let record = self.dc.mem.u32(self.inner.tasks.nodes[i].subnodes[j].address + 0x1c)?;
                if record != 0 {
                    let done = completed.contains(&(i,j)) || self.inner.side_completed.contains(&(i,j));
                    self.dc.mem.write_u32(record, if (i,j) == at || parallel.contains(&(i,j)) || amazon_statue==Some((i,j)) || temple_forward==Some((i,j)) { 2 } else if done { 3 } else { 0 })?;
                }
            }
        }
        self.inner.task_generation = self.inner.task_generation.wrapping_add(1);
        self.inner.task_retry = None;
        self.inner.uc1_dive_fail = None;
        Ok(())
    }

    /// Does this live foreground process currently consume native Attack?
    pub(crate) fn listens_for_attack(&self, target:u32)->Result<bool>{
        let Some(i)=self.process_by_name(target) else {return Ok(false)};
        let proc=&self.inner.procs[i];let Some(state)=proc.state else{return Ok(false)};
        Ok(!proc.dead && event_handlers(&self.dc,proc,state,EVENT_ATTACK)?.iter().any(Option::is_some))
    }

    /// Queue the `Attack` event (0x0539335E) on `target`'s process with an
    /// attack record (`sub_81ADC` layout: +4 attack type, +8 the source,
    /// +24 whole damage). The type enum (`DC::kAttackType…`, 0–8) is not
    /// decoded: the record holds 0xFFFFFFFF, which matches no type.
    pub fn post_attack(&mut self, target: u32, source: u32, damage: f32) -> Result<bool> {
        let Some(p) = self.inner.process(target) else { return Ok(false) };
        let at = self.dc.mem.alloc(32)?;
        self.dc.mem.write_u32(at + 4, ATTACK_TYPE_UNKNOWN)?;
        self.dc.mem.write_u32(at + 8, source)?;
        self.dc.mem.write_u32(at + 24, damage.round() as i32 as u32)?;
        self.inner.procs[p].events.push_back((EVENT_ATTACK, EventArgs::Words(vec![at]), Some(source)));
        Ok(true)
    }

    /// PPU 5DB3F8..5DB440: one type-3 actor name (+4C) broadcast
    /// on pair start via 7CDAB0, separately from the NPC's own packet.
    pub fn post_player_pair(&mut self, actor: u32) -> Result<usize> {
        self.post_global_words(0x4617_6a87, &[actor], None)
    }

    /// The NPC death path (PPU 0x1bd7c0) broadcasts 0x80618d78 to live
    /// state-script processes through 0x7cdab0, with the deceased actor's
    /// +0x4c name as a type-3 argument. This is distinct from an Attack
    /// posted only to the NPC's own script. Filter nonlisteners at dispatch.
    pub fn post_npc_death(&mut self, actor: u32) -> Result<usize> {
        self.post_global_words(EVENT_NPC_DEATH, &[actor], Some(actor))
    }

    fn post_global_words(&mut self, event: u32, words: &[u32], sender: Option<u32>) -> Result<usize> {
        let mut n = 0;
        for p in &mut self.inner.procs {
            if !p.dead && let Some(state) = p.state && event_handlers(&self.dc,p,state,event)?.iter().any(Option::is_some) {
                p.events.push_back((event, EventArgs::Words(words.to_vec()), sender));
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn reset_starting_weapons(&mut self) -> Result<()> {
        player_natives::reset_starting_weapons(&self.dc, &mut self.inner)
    }

    pub fn setting(&self, id: u32) -> Option<u32> {
        self.setting_at(id, self.inner.now)
    }

    /// Player ingress can run before this frame's script tick. Use the
    /// Stage game time for real-time overrides, not the VM's last sample.
    pub(crate) fn setting_at(&self, id: u32, now: f64) -> Option<u32> {
        self.inner.settings.get(&id).filter(|s| s.active(self.inner.frame, now)).map(|s| s.value)
    }

    /// Original SP forced branch of the stealth movement provider.
    /// Proximity / automatic stealth uses a different native query.
    pub(crate) fn uc3_forced_stealth_gait(&self, running: bool, now: f64) -> Option<u32> {
        use player_natives::{SETTING_FORCE_NO_STEALTH, SETTING_FORCE_STEALTH, UC3_STEALTH_GAIT};
        if !self.dc.uc3 || self.dc.uc1
            || self.setting_at(SETTING_FORCE_STEALTH, now) != Some(1)
            || self.setting_at(SETTING_FORCE_NO_STEALTH, now) == Some(1)
        {
            return None;
        }
        // 4BA47C (10E2308 +8) is the original stealth provider.
        // On its admitted SP force branch it dispatches +10 (run) or
        // +14 (walk): 4B8460 and 4B843C, respectively.
        Some(self.setting_at(UC3_STEALTH_GAIT[usize::from(running)], now)
            .unwrap_or_else(|| sid(if running { "run-stealth" } else { "walk-stealth" })))
    }

    pub fn missing(&self) -> &BTreeMap<&'static str, u32> {
        &self.inner.missing
    }

    pub fn process_by_name(&self, name: u32) -> Option<usize> {
        self.inner.procs.iter().position(|p| p.name == name && !p.dead)
    }

    /// The current state name of a process.
    pub fn state_name(&self, i: usize) -> Option<u32> {
        self.inner.procs[i].state.and_then(|s| self.dc.mem.u32(s).ok())
    }
}

impl Inner {
    pub fn stats_snapshot(&self) -> Vec<((u32, u32), i32)> {
        self.stats.iter().map(|(k, v)| (*k, *v)).collect()
    }
    pub fn restore_stats(&mut self, stats: &[((u32, u32), i32)]) {
        self.stats = stats.iter().copied().collect();
    }
    pub(crate) fn error(&mut self, message: String) {
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(message);
        }
    }
    fn process(&self, name: u32) -> Option<usize> {
        self.procs.iter().position(|p| p.name == name && !p.dead)
    }
}

impl Ctx<'_> {
    fn arg_f(args: &[u32; MAX_ARGS], i: usize) -> f32 {
        f32::from_bits(args[i])
    }
    /// The process `args[i]` names (`self` and absent arguments are the
    /// caller).
    fn target(&self, args: &[u32; MAX_ARGS], argc: u32, i: usize) -> Option<usize> {
        if (argc as usize) > i && args[i] != sid("self") {
            self.inner.process(args[i])
        } else {
            self.proc
        }
    }
    fn set_var(&mut self, args: &[u32; MAX_ARGS], argc: u32) -> u32 {
        if argc < 2 {
            return 0;
        }
        match self.target(args, argc, 2) {
            Some(p) => {
                self.inner.procs[p].vars.insert(args[0], args[1]);
                1
            }
            None => 0,
        }
    }
    fn get_var(&mut self, args: &[u32; MAX_ARGS], argc: u32) -> u32 {
        if argc < 1 {
            return 0;
        }
        match self.target(args, argc, 1) {
            Some(p) => self.inner.procs[p].vars.get(&args[0]).copied().unwrap_or(0),
            None => 0,
        }
    }
    fn tag(&mut self, prop: u32) -> Option<Property> {
        let spawner = self.inner.procs.get(self.proc?)?.spawner?;
        self.world.property(spawner, prop)
    }
    /// The original scalar tag readers first search the instance (PPU
    /// 0x7c981c/0x7c99a0/0x7c9fac), then the immutable class declaration
    /// selected by 0x7c96d4(kind=0). Keep the runtime-variable fallback
    /// for dynamically bound hints only after these authored sources.
    fn tag_value(&mut self, prop: u32) -> Option<Property> {
        self.tag(prop).or_else(|| self.inner.procs.get(self.proc?)?.tag_defaults.get(&prop).and_then(Clone::clone))
            .or_else(|| self.inner.procs.get(self.proc?)?.vars.get(&prop).map(|v| Property::Sid(*v)))
    }
    fn suspend(&mut self, wait: Wait) -> (u32, Status) {
        if self.proc.is_none() {
            self.inner.error("wait outside a state-script track".into());
            return (0, Status::Continue);
        }
        self.wait = wait;
        (1, Status::Suspend)
    }
    fn send(&mut self, event: u32, target: u32, args: Vec<u32>) -> u32 {
        self.dispatch_event(event, target, EventArgs::Words(args))
    }

    fn dispatch_event(&mut self, event: u32, target: u32, args: EventArgs) -> u32 {
        // "self" is a receiver designator, not a globally named native
        // object. The courtyard coordinator uses it to re-arm the tracker.
        let receiver = if target == sid("self") { self.proc } else { self.inner.process(target) };
        let Some(p) = receiver else {
            // BCAS20097 1A4FC0 / 1A54D8 sends this native event to
            // the concrete NPC VoxProcess owner synchronously.
            if event == 0x6f43_7411 && self.world.stop_npc_voice_event(target) {
                return 1;
            }
            // Objects without a script process (native processes such as
            // hints) get their events through the host.
            if self.inner.native_events.len() < 256 {
                self.inner.native_events.push((target, event, args.words().to_vec()));
            }
            return 0;
        };
        if event == sid("go") {
            self.inner.procs[p].pending_go = args.words().first().copied();
            self.inner.procs[p].pending_camera_ack = None;
        } else {
            let sender = self.proc.map(|q| self.inner.procs[q].name);
            self.inner.procs[p].events.push_back((event, args, sender));
        }
        1
    }
}

/// The NPC manager's built-in groups (`sub_A0E58`): `Some(None)` counts
/// every NPC, `Some(Some(type))` those of one process type.
fn builtin_group(group: u32) -> Option<Option<u32>> {
    match group {
        0x3766_5f0e => Some(Some(0x88db_cf2f)), // all-mercs
        0xfe8e_71e9 => Some(Some(0x88db_cf2f)),
        0x49e5_675b => Some(Some(0x7726_a8bc)), // all-villagers: Villager
        0x1a4e_b1ef => Some(Some(0xd86d_38aa)),
        0x26d8_ac33 => Some(None),
        0xab7a_1939 => Some(Some(0xfd2c_9c09)),
        _ => None,
    }
}

/// `ND_TRACE_NATIVES=substring` prints matching native calls (diagnostic).
pub(crate) fn trace_natives() -> Option<&'static String> {
    static FILTER: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    FILTER.get_or_init(|| std::env::var("ND_TRACE_NATIVES").ok()).as_ref()
}

impl Ctx<'_> {
    fn next_random(&mut self) -> u32 {
        let r = &mut self.inner.rng;
        *r ^= *r << 13;
        *r ^= *r >> 17;
        *r ^= *r << 5;
        *r
    }

    /// Members of an `entity-group` symbol (empty when it is none).
    /// The NPC a `npc-*` native names, or the calling process.
    fn npc_name(&self, a: &[u32], n: usize) -> u32 {
        if n > 0 { a[0] } else { self.proc.map_or(0, |p| self.inner.procs[p].name) }
    }

    // sub_7E6108 commits state 3 before invoking the subnode's +0x3c
    // lambda. A recursive completion must see the task as already ended.
    fn finish_task(&mut self, dc: &mut Dc, at: (usize, usize), complete: bool) -> Result<()> {
        let node = &self.inner.tasks.nodes[at.0];
        let sub = &node.subnodes[at.1];
        let (address, native, callback) = (sub.address, sub.native, sub.on_end);
        let record = dc.mem.u32(address + 0x1c)?;
        if record == 0 || dc.mem.u32(record)? == 3 { return Ok(()); }
        // Original Docks controller +6B8 completes exactly the current
        // Mid task. 9D8550 publishes native status before callbacks;
        // the shadow record alone cannot wake ss-grave-docks-combat.
        let docks_mid = complete && self.inner.task==Some(at) && dc.uc3 && !dc.uc1
            && node.id==sid("grave") && sub.id==sid("grave-03-docks-mid")
            && dc.mem.u32(native+4)?==sub.id && node.subnodes.iter().any(|source|
                source.id==sid("grave-03-docks-ai") && source.state_script==Some(sid("ss-grave-docks-ai")));
        let subnode_id=sub.id;
        if docks_mid { dc.mem.write_u32(native+0x30,4)?; }
        dc.mem.write_u32(record, 3)?;
        // Native 0x7E6108 releases the SSC process handle at runtime-record
        // +0xc before executing the end callback. Never retire a level actor.
        if complete && let Some(front)=self.inner.task
            && (self.inner.tasks.uc1_amazon_statue_side(dc,front)?==Some(at)
                || self.inner.tasks.uc1_temple_forward_side(dc,front)?==Some(at)
                || dc.uc1 && self.inner.tasks.uc1_jungle_intro_timer_side(front)==Some(at))
        {
            self.inner.side_completed.insert(at);
        }
        if let Some(index) = self.inner.task_processes.remove(&at) {
            if complete && self.inner.task!=Some(at) {
                self.inner.side_completed.insert(at);self.inner.side_needs_scan=true;
            }
            if let Some(p) = self.inner.procs.get_mut(index) { p.dead = true; }
        }
        if let Some(lambda) = callback {
            self.invoke(dc, lambda, &[native, u32::from(complete)])?;
        }
        if docks_mid {
            // 9D8698–9D86D8 sends TASK-COMPLETE after the callback,
            // with the actual finished subnode's +4 StringId, not its
            // object address. This is notification, not a state jump.
            let event=0x1546_9f61;
            for process in self.inner.procs.iter_mut().filter(|process|!process.dead) {
                let Some(state)=process.state else { continue; };
                if event_handlers(dc,process,state,event)?.iter().any(Option::is_some) {
                    process.events.push_back((event,EventArgs::Script {
                        words: vec![subnode_id], tags: vec![3],
                    },None));
                }
            }
        }
        Ok(())
    }

    fn group_members(dc: &Dc, name: u32) -> Result<Vec<u32>> {
        let Some(&group) = dc.symbols.get(&name) else { return Ok(Vec::new()) };
        let kind = dc.mem.type_of(group).ok();
        if kind != Some(sid("entity-group")) && kind != Some(UC3_ENTITY_GROUP) {
            return Ok(Vec::new());
        }
        let (count, array) = (dc.mem.u32(group)?, dc.mem.u32(group + 4)?);
        ensure!(count <= 4096, "entity-group size");
        // UC2 pairs each member with a word; UC3 lists the names alone.
        let stride = if kind == Some(UC3_ENTITY_GROUP) { 4 } else { 8 };
        (0..count).map(|i| dc.mem.u32(array + stride * i + stride - 4)).collect()
    }

    /// Call a native (by its script value) or a script lambda with `args`;
    /// for-group (0xA1BF0 via 0xA09AC) and task end (0x7E6108)
    /// both use 0x158288. Only the surrounding state track may suspend.
    fn invoke(&mut self, dc: &mut Dc, function: u32, args: &[u32]) -> Result<u32> {
        let mut regs = [0u32; MAX_ARGS];
        regs[..args.len().min(MAX_ARGS)].copy_from_slice(&args[..args.len().min(MAX_ARGS)]);
        if function >= crate::script::NATIVE_BASE && function != crate::script::NULL_SYMBOL {
            return Ok(self.call(dc, function - crate::script::NATIVE_BASE, &regs, args.len() as u32)?.0);
        }
        if function == 0 || function == crate::script::NULL_SYMBOL {
            return Ok(0);
        }
        let mut thread = Thread::new(dc, function, args)?;
        match thread.run_immediate(dc, self)? {
            Outcome::Returned(v) => Ok(v),
            other => {
                self.inner.error(format!("group lambda ended with {other:?}"));
                Ok(0)
            }
        }
    }
}

#[derive(Default)]
struct EdgePushReply {
    value: Option<bool>,
    failed: bool,
}
impl Natives for EdgePushReply {
    fn lookup(&self, s: u32) -> Option<u32> {
        if s != sid("event-return-boolean") { return None }
        NATIVES.iter().position(|(name, _)| *name == "event-return-boolean").map(|id| id as u32)
    }
    fn error(&mut self, _: String) { self.failed = true }
    fn call(&mut self, _: &mut Dc, id: u32, a: &[u32; MAX_ARGS], argc: u32) -> Result<(u32, Status)> {
        ensure!(argc == 1 && self.value.is_none() && NATIVES.get(id as usize).is_some_and(|r| r.0 == "event-return-boolean"),
            "unsupported feature query handler");
        self.value = Some(a[0] != 0);
        Ok((0, Status::Continue))
    }
}

impl Natives for Ctx<'_> {
    fn trace_ops(&self) -> bool {
        static PROC: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
        let want = *PROC.get_or_init(|| std::env::var("ND_TRACE_PROC").ok().and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()));
        want.is_some_and(|w| self.proc.is_some_and(|p| self.inner.procs[p].name == w))
    }
    fn lookup(&self, s: u32) -> Option<u32> {
        self.inner.native_ids.get(&s).copied()
    }
    fn error(&mut self, message: String) {
        self.inner.error(message);
    }
    fn call(&mut self, dc: &mut Dc, id: u32, a: &[u32; MAX_ARGS], argc: u32) -> Result<(u32, Status)> {
        let name = crate::native_names::native_name(id).context("native id")?;
        let n = argc as usize;
        let ok = |v: u32| Ok((v, Status::Continue));
        let b = |v: bool| Ok((u32::from(v), Status::Continue));
        let now = self.world.now();
        // Bound locators can be passed directly as native parameters or
        // kept by a script across yields. Refresh exactly the referenced
        // records, retaining their last world transform on handle loss.
        if !self.inner.bound_frames.is_empty() {
            for address in &a[..n.min(MAX_ARGS)] {
                if let Some(binding) = self.inner.bound_frames.get(address) {
                    if let Some(pose) = binding.resolve(self.world) {
                        let (_, q, p) = pose.to_scale_rotation_translation();
                        let words = p.to_array().into_iter().chain([1.]).chain(q.to_array());
                        for (i, value) in words.enumerate() {
                            dc.mem.write_u32(*address + i as u32 * 4, value.to_bits())?;
                        }
                    } else {
                        self.inner.bound_frames.remove(address);
                    }
                }
            }
        }
        if trace_natives().is_some_and(|f| name.contains(f.as_str())) {
            let proc = self.proc.map(|p| (self.inner.procs[p].name, self.inner.procs[p].state.unwrap_or(0)));
            eprintln!("[native {now:.2}] {proc:08x?}: ({name} {:08x?})", &a[..n.min(MAX_ARGS)]);
        }
        if let Some(reply) = self.npc_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.player_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.object_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.sound_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.vehicle_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.misc_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.rail_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.uc3_native(dc, name, a, n)? {
            return Ok(reply);
        }
        if let Some(reply) = self.uc1_native(dc, name, a, n)? {
            return Ok(reply);
        }
        match name {
            // (add-load-module 'name 'script): the host loads the module
            // after the calling lambda (`sub_1545A8` queues it).
            "add-load-module" | "add-import-module" => {
                if n == 0 || a[0] == 0 {
                    return ok(0);
                }
                self.inner.module_requests.push(a[0]);
                ok(1)
            }
            "go" => {
                let Some(p) = self.proc else { return ok(0) };
                self.inner.procs[p].pending_camera_ack = self.track
                    .and_then(|(_,_,gi)| self.inner.procs[p].groups.get(gi))
                    .and_then(|g| match g.args {
                        EventArgs::AppliedCamera(r) if g.kind == KIND_EVENT && r.matches_go(a[0]) => Some(r),
                        _ => None,
                    });
                self.inner.procs[p].pending_go = Some(a[0]);
                Ok((1, Status::Abort))
            }
            "wait" => {
                let s = Self::arg_f(a, 0);
                if n == 0 || s <= 0. { ok(0) } else { Ok(self.suspend(Wait::Until(now + f64::from(s)))) }
            }
            "wait-frames" => {
                let s = a[0] as i32 as f32 * FRAME_SECONDS;
                if n == 0 || s <= 0. { ok(0) } else { Ok(self.suspend(Wait::Until(now + f64::from(s)))) }
            }
            "wait-one-frame" => Ok(self.suspend(Wait::Frame(self.inner.frame + 1))),
            "wait-for" | "signal" | "signal-raised?" | "forget-signal" => {
                if n == 0 || a[0] == 0 { return ok(0); }
                // 7D4078 redirects only to a named SsTrackGroupProcess,
                // not to the owning SS process. No named group lookup yet.
                let target = match name {
                    "forget-signal" => 1,
                    "wait-for" => n,
                    _ => 2,
                };
                if n > target && a[target] != 0 {
                    *self.inner.missing.entry(name).or_default() += 1;
                    return ok(0);
                }
                let (Some(i), Some((_, _, gi))) = (self.proc, self.track) else { return ok(0) };
                let signals = &mut self.inner.procs[i].groups[gi].signals;
                let key = a[0];
                match name {
                    // 7D617C -> 7DA8C0 checks only the retained set.
                    "wait-for" if !signals.seen.contains(&key) => Ok(self.suspend(Wait::Signal(key))),
                    "wait-for" => ok(1),
                    "signal" => {
                        signals.post(key, n > 1 && a[1] != 0);
                        ok(1)
                    }
                    "forget-signal" => {
                        signals.seen.retain(|&id| id != key);
                        ok(1)
                    }
                    _ => b(signals.recent.contains(&key)
                        || ((n < 2 || a[1] == 0) && signals.seen.contains(&key))),
                }
            }
            "wait-boolean" | "wait-int32" => {
                let Some(p) = self.target(a, argc, 2) else { return ok(0) };
                if n==0 {return ok(0);}
                // PPU 0x7d7450 converts the bytecode's boolean literal
                // (often 0xffff) to a boolean before enqueuing the wait.
                let expected=if name=="wait-boolean" {u32::from(n>=2 && a[1]!=0)} else {a[1]};
                if self.inner.procs[p].vars.get(&a[0]).copied().unwrap_or(0)==expected {return ok(0);}
                Ok(self.suspend(Wait::Var { process:p, var:a[0], value:expected }))
            }
            "set-boolean" => {
                let mut args=*a; args[1]=u32::from(args[1]!=0);ok(self.set_var(&args,argc))
            }
            "set-int32" | "set-float" | "set-symbol" => ok(self.set_var(a, argc)),
            "get-boolean" => b(self.get_var(a,argc)!=0),
            "get-int32" | "get-float" | "get-symbol" => ok(self.get_var(a, argc)),
            "tag-symbol" | "tag-int32" | "tag-boolean" | "tag-float" => {
                let v = match self.tag_value(a[0]) {
                    Some(Property::Sid(s)) => s,
                    Some(Property::Int(i)) if name=="tag-float" => (i as f32).to_bits(),
                    Some(Property::Int(i)) => i as u32,
                    Some(Property::Float(f)) => if name == "tag-float" { f.to_bits() } else { f as i32 as u32 },
                    Some(Property::Str(s)) => sid(&s),
                    Some(Property::Vec4(_)) | None => {
                        self.inner.error(format!("{name}: no tag {:#010x}", a[0]));
                        0
                    }
                };
                ok(v)
            }
            // PPU 0x7ca114: after an instance override, a class tag is
            // specified iff its declaration carries a non-null data pointer.
            "tag-specified?" => b(self.tag(a[0]).is_some() || self.proc.is_some_and(|i|self.inner.procs[i].tag_defaults.contains_key(&a[0]))),
            "send-event" => {
                if n < 2 {
                    return ok(0);
                }
                let args = EventArgs::from_script(&a[2..n.min(MAX_ARGS)], false);
                ok(self.dispatch_event(a[0], a[1], args))
            }
            "event-arg-bound-frame" => {
                let frame = if n == 0 { None } else {
                    self.proc.and_then(|p| self.inner.procs[p].groups.iter().rev().find(|g| g.kind == KIND_EVENT))
                        .and_then(|g| g.args.bound_frame(a[0] as usize))
                };
                if frame.is_none() { self.inner.error("event-arg-bound-frame: no bound frame at that index".into()); }
                ok(frame.unwrap_or(0))
            }
            "event-arg-int32" | "event-arg-float" | "event-arg-symbol" | "event-arg-boolean" => {
                let i = a[0] as usize;
                let v = self.proc.and_then(|p| self.inner.procs[p].groups.iter().rev().find(|g| g.kind == KIND_EVENT)).and_then(|g| g.args.scalar(i, name));
                ok(v.unwrap_or(0))
            }
            "spawn-script" => {
                // The process starts with the next frame's tick.
                let Some(&addr) = dc.symbols.get(&a[0]) else {
                    self.inner.error(format!("spawn-script: {:#010x} not loaded", a[0]));
                    return ok(0);
                };
                if dc.mem.type_of(addr)? != TYPE_STATE_SCRIPT {
                    return ok(0);
                }
                let initial = dc.mem.u32(addr + 8)?;
                let state = state_by_name(dc, addr, initial)?.or(state_by_name(dc, addr, 0)?);
                let (vars,tag_defaults)=process_defaults(dc,addr)?;
                let mut p = Process { name: a[0], script: addr, spawner: None, state, common_state:state_by_name(dc,addr,sid("--all--"))?, vars, tag_defaults, groups: Vec::new(), events: VecDeque::new(), pending_go: None, pending_camera_ack: None, dead: false, state_start: now };
                if let Some(s) = state {
                    if let Some(g) = block(dc, s, KIND_BEGIN, 0)? {
                        p.groups.push(group(dc, KIND_BEGIN, 0, EventArgs::Words(Vec::new()), g)?);
                    }
                }
                self.inner.procs.push(p);
                ok(1)
            }
            "end-script" => {
                if let Some(p) = self.proc {
                    self.inner.procs[p].dead = true;
                }
                Ok((0, Status::Abort))
            }
            // (player-in-region? region) / (object-in-region? object region):
            // `sub_F7D94`, see `crate::trigger`.
            "player-in-region?" if n > 0 => {
                // BCAS20097 0x674a04: a literal self is resolved through the
                // active process before querying the player's region set.
                let region = if a[0] == sid("self") { self.object(a[0]) } else { a[0] };
                b(self.world.in_region(sid("player"), region))
            },
            "object-in-region?" if n > 1 => {
                let object = if a[0] == sid("player") { a[0] } else { self.inner.process(a[0]).and_then(|p| self.inner.procs[p].spawner).unwrap_or(a[0]) };
                b(self.world.in_region(object, a[1]))
            }
            // NPC bookkeeping. (npc-alive? name) asks the NPC manager's
            // process (`sub_1E2968`) for not-dead (vtable +0x128, ^1);
            // (npc-killed? name) for dead, else the spawner's killed flag
            // (`sub_22A900`). Without a name they use the caller.
            "npc-alive?" => {
                let who = self.npc_name(a, n);
                b(self.world.npc(who) == Some(false))
            }
            "npc-killed?" => {
                let who = self.npc_name(a, n);
                b(self.world.npc(who).unwrap_or(false) || self.world.npc_killed(who))
            }
            "npc-die" => {
                let who = self.npc_name(a, n);
                b(self.world.scripted_npc_die(who,n>1 && a[1]!=0))
            }
            // The manager's live count (`sub_221708`) and its fixed
            // capacity, 15 (`sub_221070`).
            "npc-alive-count" => ok(self.world.npc_alive_count()),
            "npc-max-count" => ok(15),
            // Group forms over an entity group's members (inferred from
            // the names; the natives are not decompiled).
            "npc-group-alive-count" | "npc-group-dead-count" | "npc-group-find-first-alive" if n > 0 => {
                let members = Self::group_members(dc, a[0])?;
                let alive = |w: &dyn World, m: u32| w.npc(m) == Some(false);
                let dead = |w: &dyn World, m: u32| w.npc(m).unwrap_or(false) || w.npc_killed(m);
                match name {
                    "npc-group-alive-count" => ok(members.iter().filter(|m| alive(&*self.world, **m)).count() as u32),
                    "npc-group-dead-count" => ok(members.iter().filter(|m| dead(&*self.world, **m)).count() as u32),
                    _ => ok(members.iter().copied().find(|m| alive(&*self.world, *m)).unwrap_or(0)),
                }
            }
            // (part-module-loaded? module): whether the particle module is
            // in the loaded-module table (`sub_765C50`).
            "part-module-loaded?" if n > 0 => b(dc.module(a[0]).is_some()),
            // Entity groups (`entity-group` symbols: `{count, {ptr,
            // member}…}`). (for-group group fn args…) calls `fn` (a native
            // or lambda) with each member and the args (`sub_A1BF0`);
            // (group-and group fn args…) is true while every call is
            // (`sub_A1A40`).
            "for-group" | "group-and" | "group-or" if n > 1 => {
                let members = Self::group_members(dc, a[0])?;
                let extra: Vec<u32> = a[2..n.min(MAX_ARGS)].to_vec();
                let mut all = true;
                let mut any = false;
                for m in members {
                    let args: Vec<u32> = std::iter::once(m).chain(extra.iter().copied()).collect();
                    let v = self.invoke(dc, a[1], &args)?;
                    all &= v != 0;
                    any |= v != 0;
                }
                match name {
                    "group-and" => b(all),
                    "group-or" => b(any),
                    _ => ok(0),
                }
            }
            // (group-is-member-symbol? group symbol), `sub_A13BC`.
            "group-is-member-symbol?" if n > 1 => b(Self::group_members(dc, a[0])?.contains(&a[1])),
            // (group-random group): a member chosen at random.
            "group-random" if n > 0 => {
                let members = Self::group_members(dc, a[0])?;
                if members.is_empty() {
                    return ok(0);
                }
                let r = self.next_random();
                ok(members[(r as usize) % members.len()])
            }
            // (symbol-eq? a b).
            "symbol-eq?" => b(n > 1 && a[0] == a[1]),
            // (lerp-scale a b c d x): `t = clamp((x − a) / (b − a), 0, 1)`,
            // `c (1 − t) + d t` (`sub_1416CC`, shared with the trees).
            "lerp-scale" if n == 5 => {
                let f = |i: usize| Self::arg_f(a, i);
                let t = ((f(4) - f(0)) / (f(1) - f(0))).max(0.);
                let t = if t.is_nan() { 0. } else { t.min(1.) };
                ok(((1. - t) * f(2) + t * f(3)).to_bits())
            }
            // (random-float): uniform in [0, 1) (`sub_90A9F0`).
            "random-float" => {
                let r = self.next_random();
                ok(((r >> 8) as f32 / (1u32 << 24) as f32).to_bits())
            }
            // (get-locator-distance a b): distance between two locator
            // records `{x, y, z, 1, …}`.
            "get-locator-distance" => {
                if n < 2 || a[0] == 0 || a[1] == 0 {
                    return ok(0f32.to_bits());
                }
                let v = |at: u32| -> Result<[f32; 3]> { Ok([f32::from_bits(dc.mem.u32(at)?), f32::from_bits(dc.mem.u32(at + 4)?), f32::from_bits(dc.mem.u32(at + 8)?)]) };
                let (p, q) = (v(a[0])?, v(a[1])?);
                ok(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt().to_bits())
            }
            // (set-visible object on?) (`sub_13AE98`: any non-zero shows).
            "set-visible" if n == 2 => {
                let object = self.inner.process(a[0]).and_then(|p| self.inner.procs[p].spawner).unwrap_or(a[0]);
                b(self.world.set_visible(object, a[1] != 0))
            }
            // (object-on-object? object support): the object stands on the
            // support's rigid body (`sub_143C54`).
            "object-on-object?" if n == 2 => {
                let object = |x: u32| self.inner.process(x).and_then(|p| self.inner.procs[p].spawner).unwrap_or(x);
                b(self.world.object_on_object(object(a[0]), object(a[1])))
            }
            // 144838 -> 710C58 -> 7C4C74: resolve explicit self on the
            // sender's stack before serializing the +76 identity. The
            // receiver would otherwise resolve the token against itself.
            "get-object-id" if n > 0 && a[0] == sid("self") => ok(self.object(a[0])),
            "get-object-id" => ok(if n > 0 { a[0] } else { self.proc.map_or(0, |p| self.inner.procs[p].name) }),
            // 1429e8 resolves the named *native object* (710c58), then 709b3c
            // reads its active process-class ID at +40h -> current -> +8 -> +c.
            // The player's Move/IdleAmbient classes are not state-script processes.
            // If there is no native player class, leave an unbound name unknown.
            "get-object-state" => {
                if n>0 && a[0]==sid("player") {
                    ok(self.world.player_state().unwrap_or(0))
                } else {
                    ok(self.target(a,argc,0).and_then(|p|self.inner.procs[p].state).map(|s|dc.mem.u32(s)).transpose()?.unwrap_or(0))
                }
            }
            // PPU 7D578C -> 710C58 -> 7C733C: this is the active
            // state-script symbol, NOT 1429E8's native locomotion class.
            // Both an independent SS process and a game object with an
            // attached SS component are valid. Missing or "self" targets
            // use the calling process only in the no-arg/self case.
            "get-script-state" => {
                let who=if n==0 || a[0]==sid("self"){None}else{Some(a[0])};
                let target=self.target(a,argc,0).or_else(||who.and_then(|id|
                    self.inner.procs.iter().position(|p|!p.dead && p.spawner==Some(id))));
                if let Some(p)=target {
                    ok(self.inner.procs[p].state.map(|state|dc.mem.u32(state)).transpose()?.unwrap_or(0))
                }else{
                    let message=format!("get-script-state: target {:#010x} has no active state script",who.unwrap_or(sid("self")));
                    if !self.inner.errors.contains(&message){self.inner.error(message);}
                    ok(0)
                }
            }
            "get-current-time" => ok((now as f32).to_bits()),
            // (pad-get-info pad) → `{pressed, released, held, left x, y,
            // right x, y}` (`sub_1459E8`); button words in the bit order
            // of `sub_137B28` (see `World::pad_buttons`).
            "pad-get-info" => {
                let pad = if n > 0 { a[0] } else { 0 };
                // UC1 195be8 and UC2 145a24 preserve ports 0–4 and
                // send out-of-range requests to the primary port (1).
                let legacy = !dc.uc3;
                let pad = if legacy && pad > 4 { 1 } else { pad };
                let at = match self.inner.pads.get(&pad) {
                    Some(at) => *at,
                    None => {
                        let at = dc.mem.alloc(28)?;
                        self.inner.pads.insert(pad, at);
                        at
                    }
                };
                for (k, v) in self.world.pad_buttons(pad).iter().enumerate() {
                    dc.mem.write_u32(at + 4 * k as u32, *v)?;
                }
                let mut sticks = self.world.sticks(pad);
                if legacy {
                    let [lx, ly, rx, ry] = sticks;
                    let [lx, ly] = crate::pad::retail_script_stick([lx, ly]);
                    let [rx, ry] = crate::pad::retail_script_stick([rx, ry]);
                    sticks = [lx, ly, rx, ry];
                }
                for (k, v) in sticks.into_iter().enumerate() {
                    dc.mem.write_u32(at + 12 + 4 * k as u32, v.to_bits())?;
                }
                ok(at)
            }
            // The movement-type table entry (`sub_678348`) is recorded; the
            // player movement does not use it yet.
            "set-walk-type" | "set-run-type" => {
                self.inner.movement[usize::from(name == "set-run-type")] = a[0];
                ok(0)
            }
            "print-string" => {
                let text = if a[0] == 0 { String::new() } else { dc.mem.cstr(a[0]).unwrap_or_default() };
                self.world.print(&text);
                self.inner.prints.push(text);
                ok(0)
            }
            "levels-fully-spawned?" | "levels-fully-spawned-ignore-player?" => b(
                (name == "levels-fully-spawned-ignore-player?" || self.world.level_spawn_player_ready())
                    && n > 0 && a[..n.min(MAX_ARGS)].iter()
                        .all(|&level| level != 0 && self.world.level_spawned(level)),
            ),
            "object-spawned?" => b(n > 0 && (self.world.object_spawned(a[0]) || self.inner.process(a[0]).is_some())),
            "spawn-entity" => b(n > 0 && self.world.spawn(a[0])),
            "kill-entity" => {
                let killed = n > 0 && self.world.kill(a[0]);
                if let Some(p) = self.inner.process(a[0]) {
                    self.inner.procs[p].dead = true;
                }
                b(killed)
            }
            // (animate object clip key value …) / (wait-animate …): the
            // object is a process (its spawner) or a spawner name.
            "animate" | "wait-animate" => {
                if n < 2 {
                    return ok(0);
                }
                let object = self.object(a[0]);
                let camera_request = self.world.active_scripted_animated_camera().filter(|r|
                    self.proc.and_then(|p|self.inner.camera_requester(self.world,p)) == Some(r.owner));
                let mut options = Animate {
                    producer:self.proc.map(|p|self.inner.procs[p].name),camera_request,
                    waited:name=="wait-animate",..Animate::default()
                };
                for k in (2..n.saturating_sub(1)).step_by(2) {
                    match a[k] {
                        1 => {
                            let rate = Self::arg_f(a, k + 1);
                            if rate.is_finite() { options.rate = Some(rate); }
                        }
                        2 => options.blend_in = Some(Self::arg_f(a, k + 1)),
                        4 => options.blend_out = Some(Self::arg_f(a, k + 1)),
                        5 => {
                            let phase = Self::arg_f(a, k + 1);
                            if phase.is_finite() { options.start_phase = phase.clamp(0., 1.); }
                        }
                        6 => options.phase_mode = a[k + 1],
                        8 => options.track = a[k + 1],
                        9 => options.exit_mode = a[k + 1],
                        11 => options.force_loop = a[k + 1] != 0,
                        12 => options.force_once = a[k + 1] != 0,
                        7 if a[k + 1] != 0 => {
                            let f = |i: u32| dc.mem.f32(a[k + 1] + 4 * i).unwrap_or(f32::NAN);
                            let (pos, rot) = ([f(0), f(1), f(2)], [f(4), f(5), f(6), f(7)]);
                            if pos.iter().chain(&rot).all(|v| v.is_finite()) {
                                options.locator = Some((pos, rot));
                                options.binding = self.inner.bound_frames.get(&a[k + 1]).copied();
                            }
                        }
                        _ => {}
                    }
                }
                let started = self.world.animate(object, a[1], &options);
                if name == "wait-animate" && started {
                    let (owner, request) = self.world.animation_wait_receipt(object);
                    Ok(self.suspend(Wait::Animation(owner, request)))
                } else {
                    b(started)
                }
            }
            // (get-animation-phase object): 0–1, 0 when nothing plays.
            "get-animation-phase" => {
                let object = self.object(a[0]);
                ok(self.world.animation_phase(object).unwrap_or(0.).to_bits())
            }
            // (get-object-locator object) / (get-ap-ref-locator ? object):
            // the object's locator; a process stands at its spawner and
            // `player` where the player is.
            "get-object-locator" | "get-ap-ref-locator" => {
                let i = usize::from(name == "get-ap-ref-locator" && n > 1);
                let object = self.object(a[i]);
                let Some((pos, rot)) = self.world.locator(object) else { return ok(0) };
                let at = dc.mem.alloc(32)?;
                for (k, v) in pos.iter().chain(&[1.]).chain(&rot).enumerate() {
                    dc.mem.write_u32(at + 4 * k as u32, v.to_bits())?;
                }
                ok(at)
            }
            // (spline-locator-at-distance spline distance): a locator at the
            // point, facing along the tangent (`sub_1666F8`).
            "spline-locator-at-distance" if n > 1 => {
                let Some((pos, tangent)) = self.world.spline_at(a[0], Self::arg_f(a, 1)) else {
                    self.inner.error(format!("{name}: no spline {:#010x}", a[0]));
                    return ok(0);
                };
                let forward = glam::Vec3::from_array(tangent);
                let rot = glam::Quat::from_rotation_arc(glam::Vec3::Z, forward.normalize_or(glam::Vec3::Z));
                let at = dc.mem.alloc(32)?;
                for (k, v) in pos.iter().chain(&[1.]).chain(&rot.to_array()).enumerate() {
                    dc.mem.write_u32(at + 4 * k as u32, v.to_bits())?;
                }
                ok(at)
            }
            // (spline-distance-locator spline locator) /
            // (spline-distance-spawner spline spawner): arc distance of the
            // closest point (`sub_165BE0` → `sub_37224`).
            "spline-distance-locator" | "spline-distance-spawner" if n > 1 && a[1] != 0 => {
                let point = if name == "spline-distance-locator" {
                    Some([dc.mem.f32(a[1])?, dc.mem.f32(a[1] + 4)?, dc.mem.f32(a[1] + 8)?])
                } else {
                    self.world.locator(a[1]).map(|(p, _)| p)
                };
                ok(point.and_then(|p| self.world.spline_distance(a[0], p)).unwrap_or(0.).to_bits())
            }
            // (get-joint-locator object joint) / (get-joint-position object
            // joint) / (get-object-position object): heap locator or
            // position records (`sub_138AC0`, `sub_14F708`, `sub_143240`).
            "get-joint-locator" | "get-joint-position" | "get-object-position" => {
                let object = self.npc_name(a, n);
                let frame = if name == "get-object-position" { self.world.locator(object) } else if n > 1 { self.world.joint_locator(object, a[1]) } else { None };
                let Some((pos, rot)) = frame else { return ok(0) };
                let at = dc.mem.alloc(32)?;
                let words: Vec<f32> = if name == "get-joint-locator" { pos.iter().chain(&[1.]).chain(&rot).copied().collect() } else { pos.iter().chain(&[1.]).copied().collect() };
                for (k, v) in words.iter().enumerate() {
                    dc.mem.write_u32(at + 4 * k as u32, v.to_bits())?;
                }
                ok(at)
            }
            // The optional float is the cone angle: sub_7B998 and
            // sub_7AE48 multiply it by π/180; zero on add selects a point.
            "add-dynamic-light" | "update-dynamic-light" if n > 2 && a[1] != 0 => {
                let mut frame = [0.; 8];
                for (i, value) in frame.iter_mut().enumerate() {
                    *value = dc.mem.f32(a[1] + 4 * i as u32)?;
                }
                let locator = LightLocator::Frame(
                    [frame[0], frame[1], frame[2]],
                    [frame[4], frame[5], frame[6], frame[7]],
                );
                let radius = Self::arg_f(a, 2);
                let cone = if n > 3 { Self::arg_f(a, 3) } else { 0. };
                if name == "add-dynamic-light" {
                    self.world.add_dynamic_light(a[0], locator, radius, cone, n < 5 || a[4] != 0);
                } else {
                    self.world.update_dynamic_light(a[0], locator, radius, cone);
                }
                ok(0)
            }
            "add-dynamic-light-joint" if n > 3 => {
                let object = self.inner.process(a[1]).and_then(|p| self.inner.procs[p].spawner).unwrap_or(a[1]);
                let joint = a[2];
                if self.world.joint_locator(object, joint).is_some() {
                    let cone = if n > 4 { Self::arg_f(a, 4) } else { 0. };
                    self.world.add_dynamic_light(a[0], LightLocator::Joint { object, joint }, Self::arg_f(a, 3), cone, n < 6 || a[5] != 0);
                }
                ok(0)
            }
            // (set-dynamic-light-color name r g b [gain]), sub_143678.
            "set-dynamic-light-color" if n > 3 => b(self.world.dynamic_light_color(
                a[0],
                [Self::arg_f(a, 1), Self::arg_f(a, 2), Self::arg_f(a, 3)],
                if n > 4 { Self::arg_f(a, 4) } else { 1. },
            )),
            "remove-dynamic-light" if n > 0 => {
                self.world.remove_dynamic_light(a[0]);
                ok(0)
            }
            // (spawn-particles-at-joint group object joint [parent] [flag]),
            // (spawn-particles-attached group object …) and
            // (spawn-particles-at-locator group locator …): start an effect
            // group, returning its handle (`sub_1392E0` sends the object a
            // spawn-particles event and returns the effect's id).
            "spawn-particles-at-joint" | "spawn-particles-attached" if n > 1 => {
                let frame = if name == "spawn-particles-at-joint" && n > 2 { self.world.joint_locator(a[1], a[2]).or_else(|| self.world.locator(a[1])) } else { self.world.locator(a[1]) };
                ok(frame.map_or(0, |(p, q)| self.world.spawn_particles(a[0], p, q)))
            }
            "spawn-particles-at-locator" if n > 1 && a[1] != 0 => {
                let f = |k: u32| dc.mem.f32(a[1] + 4 * k);
                let (p, q) = ([f(0)?, f(1)?, f(2)?], [f(4)?, f(5)?, f(6)?, f(7)?]);
                let q = if q.iter().all(|v| *v == 0.) { [0., 0., 0., 1.] } else { q };
                ok(self.world.spawn_particles(a[0], p, q))
            }
            // (kill-particles handle [immediately]) (`sub_13D7C8`); a
            // gradual stop (live particles finishing) is not reproduced.
            "kill-particles" if n > 0 => {
                self.world.kill_particles(a[0]);
                ok(0)
            }
            // Statistics (`sub_67D230` and neighbours): a table of
            // `{stat, qualifier}` counters; one argument means qualifier 0.
            // (increment-stat stat qualifier) adds 1; (reset-stat …) clears.
            "stat-value?" if n > 0 => ok(*self.inner.stats.get(&(a[0], if n > 1 { a[1] } else { 0 })).unwrap_or(&0) as u32),
            "increment-stat" | "increment-task-stat" | "increment-stat-difficulty" if n > 0 => {
                *self.inner.stats.entry((a[0], if n > 1 { a[1] } else { 0 })).or_default() += 1;
                b(true)
            }
            "reset-stat" if n > 0 => b(self.inner.stats.remove(&(a[0], if n > 1 { a[1] } else { 0 })).is_some()),
            // (get-dda): the dynamic difficulty value (`sub_57598`): the
            // least of the players' values below the global cap, else the
            // cap, 5.0 (the float at 0xe12ca0). Per-player adjustment is
            // not modelled, so the cap is returned.
            "get-dda" => ok(crate::combat::DEFAULT_DDA.to_bits()),
            // Rumble needs a host vibration service.
            "start-rumble" | "stop-rumble" | "do-rumble-ptr" | "stop-script-rumbles" => ok(0),
            // (set-single-shader-instance-param object name value): one
            // component of the object's `g_optionalInstanceParameters`.
            "set-single-shader-instance-param" if n > 2 => {
                let object = self.npc_name(a, n);
                match INSTANCE_PARAMS.iter().find(|(k, _, _)| *k == a[1]) {
                    Some(&(_, v, c)) => b(self.world.set_instance_param(object, v, c, Self::arg_f(a, 2))),
                    None => {
                        self.inner.error(format!("{name}: unknown parameter {:#010x}", a[1]));
                        ok(0)
                    }
                }
            }
            // (set-shader-instance-param object name x y z w), sub_145BB8.
            "set-shader-instance-param" if n > 5 => {
                let object = self.npc_name(a, n);
                match INSTANCE_VECTORS.iter().position(|&selector| selector == a[1]) {
                    Some(vector) => b(self.world.set_instance_vector(
                        object, vector, std::array::from_fn(|i| Self::arg_f(a, i + 2)),
                    )),
                    None => {
                        self.inner.error(format!("{name}: unknown parameter {:#010x}", a[1]));
                        ok(0)
                    }
                }
            }
            // (is-on-screen? locator): the point against the camera frustum
            // (`sub_14108C`).
            "is-on-screen?" if n > 0 && a[0] != 0 => b(self.world.on_screen([dc.mem.f32(a[0])?, dc.mem.f32(a[0] + 4)?, dc.mem.f32(a[0] + 8)?])),
            // (set-water-offset name vector): the named water body moves to
            // its locator plus the offset (`sub_13F068` → `sub_850BD0`,
            // `sub_8507E8`).
            "set-water-offset" if n > 1 && a[1] != 0 => {
                let offset = [dc.mem.f32(a[1])?, dc.mem.f32(a[1] + 4)?, dc.mem.f32(a[1] + 8)?];
                b(self.world.set_water_offset(a[0], offset))
            }
            // (camera-local-space): switches three camera settings through
            // the settings table (`sub_142788` → `sub_15F934`, `sub_15F480`);
            // the follow camera here has no such settings.
            "camera-local-space" => ok(0),
            "get-spawner-locator" | "get-spawner-position" | "get-spawner-locator-projected" => {
                let project = name == "get-spawner-locator-projected";
                if n == 0 { return ok(0); }
                // 14BF58 / 14C138 -> C0E60: "self" is the active
                // process stack's +40 spawner (7C4C74, 7C6970). A process
                // without a spawner is not a request for its live actor.
                // Explicit spawner names do not go through actor aliases.
                let spawner = if !project && a[0] == sid("self") {
                    self.proc.and_then(|p| self.inner.procs[p].spawner)
                } else {
                    Some(a[0])
                };
                let Some((source, ((pos,rot),owner))) = spawner.and_then(|id|
                    self.world.spawner_locator(id).map(|record| (id, record))) else {
                    self.inner.error(format!("{name}: no spawner {:#010x}", a[0]));
                    return ok(0);
                };
                // 14BBC4 → 7FA3C / 29CCC: same live locator and +C8 binding.
                // 14BD64..14BDD4 projects F39E0's actor position onto one
                // rotated axis, not onto the ground. 29940 writes the offset
                // once into the bound frame; it must not track the actor.
                let (pos, local) = if project {
                    let actor = if n == 1 { sid("player") } else { a[1] };
                    let Some((at, _)) = self.world.locator(actor).filter(|_| self.world.object_spawned(actor)) else {
                        self.inner.error(format!("{name}: no live actor {actor:#010x}"));
                        return ok(0);
                    };
                    let unit = match if n >= 3 { a[2] } else { 0 } {
                        1 => glam::Vec3::Y,
                        2 => glam::Vec3::Z,
                        _ => glam::Vec3::X,
                    };
                    let axis = glam::Quat::from_array(rot).normalize() * unit;
                    let origin = glam::Vec3::from_array(pos);
                    let along = (glam::Vec3::from_array(at) - origin).dot(axis);
                    ((origin + axis * along).to_array(), glam::Mat4::from_translation(unit * along))
                } else { (pos, glam::Mat4::IDENTITY) };
                let at = rail_natives::alloc_frame(dc, pos, rot)?;
                if name != "get-spawner-position" && let Some(parent)=owner {
                    self.inner.bound_frames.insert(at,FrameBinding{parent,generation:self.world.binding_generation(parent),local,source_spawner:Some(source)});
                }
                ok(at)
            }
            // (fade-to-black alpha seconds), `sub_87D20(160, alpha, seconds)`.
            "fade-to-black" | "fade-to-white" => {
                let white = name == "fade-to-white";
                self.world.fade(if white { [1.; 3] } else { [0.; 3] }, Self::arg_f(a, 0), if n > 1 { Self::arg_f(a, 1) } else { 0. });
                ok(0)
            }
            // (set-black-fade seconds on?): fade fully in or out.
            "set-black-fade" | "set-white-fade" => {
                let white = name == "set-white-fade";
                let on = n > 1 && a[1] != 0;
                self.world.fade(if white { [1.; 3] } else { [0.; 3] }, if on { 1. } else { 0. }, Self::arg_f(a, 0));
                ok(0)
            }
            "camera-enable" => {
                // 0x14c908 resolves the owner through 0x137ed4 and uses a
                // distinct animated-camera controller for mode 0x9cbea779.
                let owner = self.object(a[0]);
                // 14C990 -> 14CA44 passes arg[2] in f1 even for the animated
                // controller. Script defaults: TOC 14C978, 14C9AC, 14C9BC.
                let blend=if n>2{Self::arg_f(a,2)}else{0.5};
                if let Some(p) = self.proc
                    && let Some((_,_,g)) = self.track
                    && let Some(Group {kind:KIND_BEGIN,args:EventArgs::AppliedCamera(r),..}) = self.inner.procs[p].groups.get(g)
                    && r.matches_enable(owner, &a[..n.min(MAX_ARGS)])
                {
                    // The receiver executes the original Begin and all other
                    // side effects. Do not resubmit this exact already-applied
                    // controller, even if a later command now owns the lens.
                    self.inner.procs[p].groups[g].args = EventArgs::Words(Vec::new());
                    return ok(0);
                }
                if n > 0 { self.inner.camera_requests.note(owner); }
                if n > 1 && a[1] == sid("animated") {
                    self.world.animated_camera(owner, blend);
                    if n > 3 && a[0] == sid("self")
                        && let Some(requester) = self.proc.and_then(|p|self.inner.camera_requester(self.world,p))
                    {
                        self.inner.camera_request_number += 1;
                        self.world.remember_scripted_animated_camera(AnimatedCameraRequest{
                            owner:requester,priority:a[3] as i32,request:self.inner.camera_request_number,
                        });
                    }
                }
                else {
                    let mode=if n>1{a[1]}else{0};
                    if matches!(mode,crate::camera_rail::FOLLOW|crate::camera_rail::DAMPED|crate::camera_rail::TIMED) {
                        self.world.camera_rail(owner,mode,blend,if n>4{Self::arg_f(a,4)}else{1.},if n>5{Self::arg_f(a,5)}else{10.});
                    }else if mode==crate::camera_rail::PIVOT {
                        self.world.pivot_camera(owner, blend);
                    }else if mode==crate::camera_rail::SEMI_FIXED{ self.world.semi_fixed_camera(owner,blend); }
                    else if mode==sid("follow"){ self.world.named_follow_camera(owner,blend); }else{self.world.camera(owner,blend);}
                }
                ok(0)
            }
            "camera-disable" | "camera-abandon" => {
                let owner=(n > 0 && a[0] != 0).then(|| self.object(a[0]));
                // Unverified abandon/implicit disable does not certify an empty
                // original list. A named fade or explicit disable-all can.
                self.world.camera_disable(owner);
                ok(0)
            }
            "camera-disable-all" => {
                self.inner.camera_requests = CameraRequests::default();
                self.world.camera_disable(None);
                ok(0)
            }
            // 1423B0 -> 366730: optional blend, gain, hold, mode. The
            // fourth argument is NOT the lifetime; +1399C passes gain 1.
            // TODO: gain smoothing and mode still pending.
            "camera-animation-enable" => {
                let clip = if n > 1 && a[1] != 0 { a[1] } else { a[0] };
                let ticks = |i| (Self::arg_f(a, i) * 300.) as i32 as i64;
                let blend = if n > 2 { ticks(2) } else { 150 };
                let hold = if n > 4 { ticks(4) } else { 30 };
                self.world.camera_animation(a[0], clip, blend, Some(hold));
                ok(0)
            }
            // 1422E0 requires exactly (name, fade seconds); a missing name
            // is not a request to disable every camera animation.
            "camera-animation-disable" => {
                if n == 2 {
                    self.world.camera_animation_disable(a[0], (Self::arg_f(a, 1) * 300.) as i32 as i64);
                }
                ok(0)
            }
            "player-disable-controls" => {
                // UC3 50B2A4 only prints its deprecation diagnostic.
                // Its actual restrictions are owned by the joypad commands.
                if dc.uc3 { return ok(0); }
                let preset = if n == 0 { 0 } else { a[0] };
                if preset <= 5 {
                    self.world.player_control_preset(preset);
                }
                ok(0)
            }
            "task-find" => {
                // (task-find node subnode) → subnode record.
                let subnode = self.inner.tasks.node(a[0]).and_then(|node| node.subnodes.iter().find(|s| s.id == a[1]));
                ok(subnode.map_or(0, |s| s.address))
            }
            "task-subnode-complete" | "task-subnode-play" => {
                let uc1_complete = dc.uc1 && name == "task-subnode-complete";
                if uc1_complete && n != 1 { return ok(0); }
                let Some(at) = self.inner.tasks.nodes.iter().enumerate().find_map(|(i, nd)| nd.subnodes.iter().position(|s| s.address == a[0]).map(|j| (i, j))) else { return b(false) };
                if name == "task-subnode-play" {
                    self.inner.task_change = Some(at);
                    return b(true);
                }
                self.finish_task(dc, at, true)?;
                if let Some(front)=self.inner.task {
                    if let Some(side)=self.inner.tasks.uc1_amazon_statue_side(dc,front)? {
                        // The original chapter end has both tasks as
                        // prerequisites, regardless of which receipt arrives
                        // first. Never replace the live player with the side.
                        use crate::task::Activation::Complete;
                        if (at==front || at==side) && self.inner.tasks.activation(dc,front)?==Complete
                            && self.inner.tasks.activation(dc,side)?==Complete
                        { self.inner.task_change=self.inner.tasks.uc1_amazon_join_successor(dc,front)?; }
                    } else if let Some(side)=self.inner.tasks.uc1_temple_forward_side(dc,front)?
                        && self.inner.tasks.nodes[front.0].subnodes[front.1].id==sid("dais-room")
                    {
                        use crate::task::Activation::Complete;
                        if (at==front || at==side) && self.inner.tasks.activation(dc,front)?==Complete
                            && self.inner.tasks.activation(dc,side)?==Complete
                        { self.inner.task_change=self.inner.tasks.next(front); }
                    } else if front==at {
                        self.inner.task_change=self.inner.tasks.next(at);
                    }
                }
                // UC1 0x18e5d8 completes via 0x51e5a0 or posts
                // manager completion 0x2061c32f, but always returns zero.
                b(!uc1_complete)
            }
            "task-node-active?" => b(self.inner.task.is_some_and(|(i, _)| self.inner.tasks.nodes[i].id == a[0])),
            "task-subnode-active?" => {
                let Some(at) = self.inner.tasks.nodes.iter().enumerate().find_map(|(i, node)|
                    node.subnodes.iter().position(|s| s.address == a[0]).map(|j| (i, j)))
                    else { return b(false) };
                // 140EFC → 7E4020: an eligible subnode is already
                // visible to script queries before its process spawns.
                use crate::task::Activation;
                b(matches!(self.inner.tasks.activation(dc, at)?, Activation::Eligible | Activation::Running))
            }
            // (jump label): continue the current track at the entry
            // labelled `label` (`sub_7D4678`).
            "jump" => {
                if n == 0 {
                    self.inner.error("jump: not enough arguments".into());
                    return ok(0);
                }
                let Some((pairs, count, _)) = self.track.filter(|_| self.proc.is_some()) else {
                    self.inner.error("jump: Called outside state script context - ignored".into());
                    return ok(0);
                };
                if a[0] == 0 {
                    self.inner.error("jump: Null or empty label name".into());
                    return ok(0);
                }
                for k in 0..count {
                    if dc.mem.u32(pairs + 8 * k)? == a[0] {
                        self.jump = Some(k);
                        return ok(1);
                    }
                }
                self.inner.error(format!("jump: Unable to jump to non-existent label {:#010x}", a[0]));
                ok(0)
            }
            // (wait-until-frame frame): until `frame`/30 s into the state
            // (`sub_7D63B8`).
            "wait-until-frame" => {
                if n == 0 {
                    self.inner.error("wait-until-frame: Expected at least one argument: (abs-frame int32)".into());
                    return ok(0);
                }
                let Some(p) = self.proc else { return ok(1) };
                let at = self.inner.procs[p].state_start + f64::from(a[0] as i32 as f32 * FRAME_SECONDS);
                if now >= at {
                    return ok(1);
                }
                let (value, status) = self.suspend(Wait::Until(at));
                Ok((value, status))
            }
            // (tag-string tag): the calling process's spawner string tag
            // as a script string (`sub_7C9B24`).
            "tag-string" => {
                if n != 1 {
                    self.inner.error("tag-string: expected one argument".into());
                    return ok(0);
                }
                if self.proc.is_none() {
                    self.inner.error("tag-string: Called outside state script context - ignored".into());
                    return ok(0);
                }
                match self.tag(a[0]) {
                    Some(Property::Str(text)) => ok(dc.mem.alloc_str(&text)?),
                    _ => ok(0),
                }
            }
            // (string<-string-id id): the id's name from the `StringId`
            // table (`sub_84A2EC`); names the table lacks read "(#f)".
            "string<-string-id" => {
                let text = if n == 0 || a[0] == 0 { "(null)".to_owned() } else { self.inner.names.get(&a[0]).cloned().unwrap_or_else(|| "(#f)".into()) };
                ok(dc.mem.alloc_str(&text)?)
            }
            "print-symbol" => {
                let id = if n > 0 { a[0] } else { 0 };
                let text = format!("print-symbol: {} ({id})", self.inner.names.get(&id).map_or("(#f)", String::as_str));
                self.world.print(&text);
                self.inner.prints.push(text);
                ok(0)
            }
            "print-float" => {
                let text = format!("print-float: {:4.2}", if n > 0 { Self::arg_f(a, 0) } else { 0. });
                self.world.print(&text);
                self.inner.prints.push(text);
                ok(0)
            }
            // (ss-error format args…): a script error with up to two
            // arguments substituted (`sub_AC6504`).
            "ss-error" => {
                let format = if n > 0 && a[0] != 0 { dc.mem.cstr(a[0]).unwrap_or_default() } else { String::new() };
                let mut text = String::new();
                let mut args = a[1..n.clamp(1, 3)].iter();
                let mut chars = format.chars().peekable();
                while let Some(c) = chars.next() {
                    if c == '%' && chars.peek().is_some_and(|c| *c != '%') {
                        let spec = chars.next().unwrap_or('d');
                        let v = args.next().copied().unwrap_or(0);
                        match spec {
                            's' => text.push_str(&dc.mem.cstr(v).unwrap_or_default()),
                            'f' | 'g' => text.push_str(&f32::from_bits(v).to_string()),
                            'x' => text.push_str(&format!("{v:x}")),
                            _ => text.push_str(&(v as i32).to_string()),
                        }
                    } else if c == '%' {
                        chars.next();
                        text.push('%');
                    } else {
                        text.push(c);
                    }
                }
                self.inner.error(text);
                ok(0)
            }
            // (make-vector3 x y z): a heap vector, components default 0.
            "make-vector3" => {
                let at = dc.mem.alloc(12)?;
                for k in 0..3 {
                    dc.mem.write_u32(at + 4 * k as u32, if n > k { a[k] } else { 0 })?;
                }
                ok(at)
            }
            // (random-integer n): ⌊random-float × n⌋.
            "random-integer" => {
                if n == 0 {
                    self.inner.error("random-integer: Expected at least one argument - returning zero always".into());
                    return ok(0);
                }
                let r = (self.next_random() >> 8) as f32 / (1u32 << 24) as f32;
                ok((r * a[0] as i32 as f32).floor() as i32 as u32)
            }
            // (group-count group) / (group-at group index): entity groups;
            // the built-in groups count live NPCs by type (`sub_A0E58`).
            "group-count" | "group-at" => {
                let group = if n > 0 { a[0] } else { self.proc.map_or(0, |p| self.inner.procs[p].name) };
                if name == "group-count" {
                    if let Some(kind) = builtin_group(group) {
                        let count = self.world.agents_ref().map_or(0, |x| x.agents.keys().filter(|k| kind.is_none_or(|t| self.world.object_type(**k) == Some(t))).count());
                        return ok(count as u32);
                    }
                }
                let known = dc.symbols.get(&group).is_some_and(|g| matches!(dc.mem.type_of(*g).ok(), Some(t) if t == sid("entity-group") || t == UC3_ENTITY_GROUP));
                if !known {
                    self.inner.error(format!("group-count: Unknown group {group:#010x}"));
                    return ok(0);
                }
                let members = Self::group_members(dc, group)?;
                if name == "group-count" {
                    return ok(members.len() as u32);
                }
                let index = if n > 1 { a[1] as i32 } else { -1 };
                match usize::try_from(index).ok().and_then(|i| members.get(i)) {
                    Some(m) => ok(*m),
                    None => {
                        self.inner.error(format!("group-count: {group:#010x} Index out of bounds {index}"));
                        ok(0)
                    }
                }
            }
            "get-difficulty" => ok(self.inner.difficulty),
            // (disc? id): the `-disc` command-line id (game state +0x1DA0,
            // e.g. `e3`); unset on the retail disc.
            "is-japan?" => b(self.world.is_japan()),
            "disc?" => b(n > 0 && self.inner.disc.is_some_and(|d| d == a[0])),
            // UC3: the multiplayer beta build; never the retail disc.
            "is-mp-beta?" => b(false),
            // (is-fma): the game state's flag byte +0x1DC5.
            "is-fma" => b(self.inner.fma),
            // (game-task-graph-login graph): `sub_7E4518` logs a task graph
            // in; the graph of the boot module is already loaded.
            "game-task-graph-login" => {
                if n > 0 && a[0] != 0 && !self.inner.task_graphs.contains(&a[0]) {
                    self.inner.task_graphs.push(a[0]);
                }
                ok(0)
            }
            // (update-task-menu): refresh the chapter menu (`sub_7EC0F8`).
            "update-task-menu" => {
                self.inner.task_menu_dirty = true;
                ok(0)
            }
            // 13B210/13B27C -> 3564E0: missing duration uses 150 ticks
            // at 300 Hz. An explicit zero requests an immediate release.
            "camera-fade-out" => {
                let camera = if n > 0 && a[0] != sid("self") { a[0] } else { self.proc.map_or(0, |p| self.inner.procs[p].name) };
                let fade=if n>1{Self::arg_f(a,1)}else{0.5};
                if !self.camera_handoff.take().is_some_and(|guard|guard.apply(self,camera,fade)) {
                    self.world.camera_fade_owner(camera,fade);
                }
                if fade.is_finite() && fade >= 0. { self.inner.camera_requests.retire(camera); }
                ok(0)
            }
            // The guarded natives above with missing or null arguments
            // print the original message and return 0.
            "add-dynamic-light" | "update-dynamic-light" | "add-dynamic-light-joint" | "set-dynamic-light-color" | "remove-dynamic-light"
            | "spline-distance-locator" | "spline-distance-spawner" | "spline-locator-at-distance" | "is-on-screen?" | "set-water-offset"
            | "spawn-particles-at-locator" | "spawn-particles-at-joint" | "spawn-particles-attached" | "kill-particles"
            | "set-single-shader-instance-param" | "set-shader-instance-param" | "stat-value?" | "increment-stat" | "increment-task-stat"
            | "increment-stat-difficulty" | "reset-stat" | "player-in-region?" | "object-in-region?" | "set-visible" | "object-on-object?"
            | "for-group" | "group-and" | "group-or" | "group-is-member-symbol?" | "group-random" | "lerp-scale" | "part-module-loaded?"
            | "npc-group-alive-count" | "npc-group-dead-count" | "npc-group-find-first-alive" | "npc-mark-as-defunct" => {
                let detail = match name {
                    "add-dynamic-light" | "update-dynamic-light" if n > 2 => "boundframe not specified",
                    "spline-distance-locator" | "spline-distance-spawner" if n > 1 => "NULL or empty spline name.",
                    "is-on-screen?" => "passed NULL location.",
                    "set-water-offset" if n > 1 => "NULL offset vector",
                    "spawn-particles-at-locator" => "Expected two args: (effect-name string) (where locator)",
                    _ => "not enough arguments",
                };
                self.inner.error(format!("{name}: {detail}"));
                ok(0)
            }
            _ => {
                *self.inner.missing.entry(name).or_default() += 1;
                ok(0)
            }
        }
    }
}

#[cfg(test)]
mod event_argument_tests {
    use super::EventArgs;

    #[test]
    fn museum_flynn_signals_belong_to_one_live_group() {
        use super::{Signals, Track, Wait};
        let (a, b) = (0x1997_397e, 0xc793_118b);
        let waiter = |x| Track { lambdas: 0, count: 0, next: 0, thread: None,
                                 wait: Wait::Signal(x), jump: None };
        let mut tracks = [waiter(a), waiter(b), waiter(a)];
        let mut first = Signals::default();
        first.post(b, false);
        first.post(b, false);
        assert!(first.seen.is_empty());
        assert_eq!(first.deliver(&mut tracks), 2);
        assert_eq!(first.seen, [b]);
        first.recent.clear();
        first.post(a, false);
        assert_eq!(first.deliver(&mut tracks), 5);
        assert_eq!(first.seen, [b, a]);
        assert_eq!(first.recent, [a]);
        let mut second = Signals::default();
        let mut again = [waiter(a), waiter(b)];
        assert_eq!(second.deliver(&mut again), 0);
        second.post(b, true);
        assert_eq!(second.deliver(&mut again), 2);
        assert_eq!(second.recent, [b]);
        assert!(second.seen.is_empty());
        assert_eq!(again[0].wait, Wait::Signal(a));
        assert_eq!(first.seen, [b, a]);
    }

    #[test]
    fn museum_flynn_receiver_indexes_encoded_symbols_not_argv_tags() {
        // ss-museum +1C86C -> +1564C/+1565C/+1566C; replay_nd_museum_event_payload.py.
        let values = [0xd5c5_5b48, 0x3070_3ff1, 0xf1c8_6e47];
        let args = EventArgs::from_script(&values.map(|v| [4, v]).concat(), false);
        assert_eq!(args.words(), values);
        for (i, value) in values.into_iter().enumerate() {
            assert_eq!(args.scalar(i, "event-arg-symbol"), Some(value));
            assert_eq!(args.bound_frame(i), None);
        }
        assert_eq!(args.scalar(3, "event-arg-symbol"), None);
        assert_eq!(EventArgs::Words(vec![4, 6]).scalar(0, "event-arg-symbol"), Some(4));
    }

    #[test]
    fn typed_event_payload_preserves_positions_conversions_and_frame_ownership() {
        let ptr = 0x1200_0020;
        let raw = [0, 7, 1, (-2i32) as u32, 2, ptr, 3, 1.75f32.to_bits(),
                   4, ptr, 5, 0, 6, ptr, 5, ptr, 8, 9, 4];
        let args = EventArgs::from_script(&raw, false);
        assert_eq!(args.words().len(), 7);
        assert_eq!(args.scalar(0, "event-arg-boolean"), Some(1));
        assert_eq!(args.scalar(1, "event-arg-float"), Some((-2f32).to_bits()));
        assert_eq!(args.scalar(1, "event-arg-symbol"), None);
        assert_eq!(args.scalar(2, "event-arg-symbol"), Some(ptr));
        assert_eq!(args.scalar(3, "event-arg-int32"), Some(1));
        assert_eq!(args.scalar(4, "event-arg-symbol"), Some(ptr));
        assert_eq!(args.bound_frame(4), None);
        assert_eq!(args.bound_frame(5), Some(ptr));
        assert_eq!(args.scalar(5, "event-arg-symbol"), None);
        assert_eq!(args.scalar(6, "event-arg-int32"), None);
        assert_eq!(args.bound_frame(6), None);
        assert_eq!(EventArgs::from_script(&raw, true).words().len(), 6);
    }

    #[test]
    fn a_scalar_with_the_same_value_as_a_locator_is_not_a_frame_argument() {
        let address = 0x1200_0020;
        let typed = EventArgs::BoundFrame(address);
        let scalar = EventArgs::Words(vec![address]);
        assert_eq!(typed.words(), scalar.words());
        assert_eq!(typed.bound_frame(0), Some(address));
        assert_eq!(typed.bound_frame(1), None);
        assert_eq!(scalar.bound_frame(0), None);
    }
}

#[cfg(all(test, feature = "runtime"))]
mod p647_warzone_signals {
    use super::*;

    #[test]
    #[ignore = "installed BCAS20097 script and spawner data; SSC only"]
    fn installed_warzone_chloe_signal_is_posted_by_the_same_begin_group() -> Result<()> {
        use crate::{adapter::tests::installed_archive, mesh, npc, scene};
        struct Probe {
            now: f64,
            busy: bool,
            actors: npc::Agents,
            anchors: HashMap<u32, ([f32; 3], [f32; 4])>,
            calls: Vec<([f32;3],[f32;3])>,
        }
        impl World for Probe {
            fn now(&self)->f64 { self.now }
            fn print(&mut self, _:&str) {}
            fn level_spawned(&self, _:u32)->bool { false }
            fn object_spawned(&self, id:u32)->bool { self.actors.get(id).is_some() }
            fn spawn(&mut self, _:u32)->bool { false }
            fn kill(&mut self, _:u32)->bool { false }
            fn locator(&self, id:u32)->Option<([f32;3],[f32;4])> { self.anchors.get(&id).copied().or_else(|| self.actors.get(id).map(|a|(a.position,a.rotation()))) }
            fn property(&self, _:u32, _:u32)->Option<Property> { None }
            fn fade(&mut self, _:[f32;3], _:f32, _:f32) {}
            fn camera(&mut self, _:u32, _:f32) {}
            fn player_controls(&mut self, _:bool) {}
            fn sticks(&self, _:u32)->[f32;4] { [0.;4] }
            fn agents(&mut self)->Option<&mut npc::Agents> { Some(&mut self.actors) }
            fn agents_ref(&self)->Option<&npc::Agents> { Some(&self.actors) }
            fn service_npc_order_receipts(&mut self) {
                self.actors.observe_wait_not_busy(|_,_| self.busy);
            }
            fn throw_grenade(&mut self, from:[f32;3], to:[f32;3]) {
                // Observe only return from the authored script call. Do
                // not instantiate an attack, collision or other gameplay.
                self.calls.push((from,to));
            }
        }

        use crysirror_core::vfs::VfsProvider; use crysirror_resource::read_all;
        let dc=installed_archive("p647-script","dc1.psarc")?;
        let levels=installed_archive("p647-anchors","pak22.psarc")?;
        let bytes=read_all(dc.open("ss-warzone.bin")?.as_ref(),200_000_000)?;
        let area=mesh::Loaded::read(levels.open("war-4-highrise-ingame10.pak")?.as_ref(),200_000_000)?;
        let actor_id=0xf57f_1afd;
        let chloe=sid("chloe");
        let mut loc=None;
        let mut anchors=HashMap::new();
        for item in area.directory.items.iter().filter(|i|i.kind=="SPAWNER_GROUP") {
            for s in scene::spawner_records(&area,item.payload_offset as usize)? {
                let id=sid(&s.name);
                if id==actor_id { assert_eq!(s.process_type,sid("Chloe"));loc=Some((s.position,s.rotation)); }
                if [0xc70e_8560,0x4fde_40d5].contains(&id) { anchors.insert(id,(s.position,s.rotation)); }
            }
        }
        assert_eq!(anchors.len(),2);
        let (position,rotation)=loc.context("installed highrise Chloe")?;
        let script=0x4c4b_c538;
        let preparing=0x5cc8_c5ec;
        let action=sid("throw-grenade");
        let released=0x4812_7a5c;
        let following=0xb4e4_034e;
        let key=0x5928_354f;
        let ready=0x9e79_3b2d;
        for late_busy in [false,true] {
            let mut rt=Runtime::new(Dc::default());
            let base=rt.dc.load(sid("ss-warzone"),&bytes)?.base;
            let proc=rt.spawn(script,script,None)?;
            let decoy=rt.spawn(sid("p647 replaced group"),script,None)?;
            rt.isolate_feature_receiver_for_test(proc,preparing)?;
            rt.isolate_authored_track_for_test(decoy,base+0x1cbd0); // exact installed post in another context
            assert_eq!(rt.dc.mem.u32(base+0x1cba4)?,base+0x2735c);
            assert_eq!(rt.dc.mem.u32(base+0x1cbd4)?,base+0x273ac);
            for (offset,id) in [(0x41ce4,key),(0x41e1c,key),(0x41bb8,ready)] {
                assert_eq!(rt.dc.mem.u32(base+offset)?,id,"offset {offset:x}");
            }
            let mut w=Probe { now:0., busy:true, actors:npc::Agents::default(), anchors:anchors.clone(),calls:Vec::new() };
            let mut actor=npc::Agent::new(position,rotation);
            actor.bind_script_owner(script);
            w.actors.agents.insert(actor_id,actor);
            w.actors.party_roles.insert(chloe,actor_id);
            let bound=|w:&Probe| w.actors.get(chloe).unwrap().bound;
            let zone=|w:&Probe| w.actors.get(chloe).unwrap().config.zone_update_method;
            let state=|rt:&Runtime| rt.state_name(proc);
            let stays=|rt:&Runtime,w:&Probe,want:u32| {
                assert_eq!(state(rt),Some(want));assert_eq!(bound(w),Some(script));assert_eq!(zone(w),0);
            };
            // Event 48127A5C in the previous state starts the actual
            // handler but must not skip the separate readiness check.
            rt.inner.procs[proc].events.push_back((released,EventArgs::Words(Vec::new()),Some(0x4a16_cde4)));
            rt.tick(&mut w)?;
            stays(&rt,&w,preparing);
            assert_eq!(rt.inner.procs[proc].vars.get(&ready).copied().unwrap_or(0),0);
            assert!(matches!(rt.run_owned_lambda_for_test(&mut w,proc,base+0x272fc)?,Outcome::Returned(_)));
            assert_eq!(rt.inner.procs[proc].vars.get(&ready),Some(&1));
            rt.tick(&mut w)?;
            stays(&rt,&w,action);
            assert!(w.calls.is_empty());

            // The ready/not-busy receipt may be either before or after the
            // other track posts. Neither it, a global event, nor a post
            // in a fresh group can replace the actual sender.
            w.now=259./300.;
            w.busy=late_busy;
            let delivered=rt.post_global_words(key,&[],None)?;
            assert_eq!(delivered,0);
            rt.isolate_authored_track_for_test(decoy,base+0x1cbd0);
            rt.tick(&mut w)?;
            stays(&rt,&w,action);
            assert_eq!(rt.track_waits_for_signal_for_test(proc,key),!late_busy);
            assert!(w.calls.is_empty());

            w.now=260./300.;
            rt.tick(&mut w)?;
            stays(&rt,&w,action);
            assert!(w.calls.is_empty());
            w.now=261./300.;
            rt.tick(&mut w)?;
            assert_eq!(w.calls.len(),1,"state={:?} errors={:?} missing={:?} groups={:?}",
                state(&rt),rt.inner.errors,rt.missing(),
                rt.inner.procs[proc].groups.iter().map(|g|g.tracks.iter().map(|t|(t.count,t.next,format!("{:?}",t.wait))).collect::<Vec<_>>()).collect::<Vec<_>>());
            let expected=(anchors[&0xc70e_8560].0,anchors[&0x4fde_40d5].0);
            assert_eq!(w.calls,[expected],"ABI must preserve the order of the two actual BoundFrames");
            if late_busy {
                stays(&rt,&w,action);
                assert!(rt.inner.procs[proc].groups.iter().any(|group|group.signals.seen.contains(&key)));
                w.busy=false;
                w.now=270./300.;
                rt.tick(&mut w)?;
            }
            assert_eq!(state(&rt),Some(following),"go 48127A5C must run its new BEGIN, then continue");
            assert_eq!(bound(&w),None);
            assert_eq!(zone(&w),2);
            assert_eq!(w.actors.get(chloe).unwrap().zones[0].radius,11.);
            assert_eq!(w.actors.get(chloe).unwrap().position,position,"release is not motion");
            rt.tick(&mut w)?;
            assert_eq!(w.calls.len(),1,"post retires with the old group");
            assert!(rt.inner.procs[proc].groups.iter().all(|g|!g.signals.seen.contains(&key)));

            // A new invocation of the same state, same script name and
            // actor cannot inherit the just-delivered key.
            w.actors.get_mut(chloe).unwrap().bind_script_owner(script);
            w.actors.get_mut(chloe).unwrap().config.zone_update_method=0;
            rt.transition(&mut w,proc,action)?;
            rt.tick(&mut w)?;
            rt.tick(&mut w)?;
            stays(&rt,&w,action);
            assert!(rt.track_waits_for_signal_for_test(proc,key));
            assert_eq!(w.calls.len(),1);
            assert!(rt.inner.errors.is_empty(),"{:?}",rt.inner.errors);

            // Same real frames via the checked-in public native. Raw
            // optional metadata is not an address and is not run as code.
            let src=rail_natives::alloc_frame(&mut rt.dc,expected.0,anchors[&0xc70e_8560].1)?;
            let dst=rail_natives::alloc_frame(&mut rt.dc,expected.1,anchors[&0x4fde_40d5].1)?;
            let metadata=rt.dc.mem.u32(base+0x41df8)?;
            assert_eq!(metadata,0x28fa_de7a);
            for args in [&[src,dst,metadata][..], &[src,dst][..]] {
                assert_eq!(rt.call_for_test(&mut w,"throw-grenade",args)?,0);
                assert_eq!(w.calls.last(),Some(&expected));
            }
            assert_eq!(w.calls,[expected,expected,expected]);
            for args in [&[][..], &[src][..], &[0,dst,metadata][..], &[src,0,metadata][..]] {
                assert_eq!(rt.call_for_test(&mut w,"throw-grenade",args)?,0);
            }
            assert_eq!(w.calls,[expected,expected,expected],"no missing source or destination may dispatch");
        }
        Ok(())
    }
}
