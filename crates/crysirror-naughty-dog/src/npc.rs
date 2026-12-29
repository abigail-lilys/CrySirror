// SPDX-License-Identifier: MPL-2.0
//! NPC agents (PPU `game/ai/agent/npc.cpp`): the fields script natives
//! write on the `Npc` object, its configuration (`m_pConfiguration`,
//! Npc +0x2660) and knowledge (`m_pKnowledge`, +0x2664), and the orders
//! of the scripted skill (skill 2, `sub_2A10B0(npc+0x1864, 2)`).
//!
//! The natives look the NPC up in the NPC manager (`sub_1E2968`), which
//! tracks process lifetime separately from HP. Only live AI is
//! stepped. Engine motion (path following, turning) is
//! stepped by the host each frame; the native skill drives animation
//! controllers with root motion, so the speeds here are approximations.
use glam::Vec3;
use std::collections::HashMap;

/// Two independent bits in the BCAS25009 actor’s +0x578 word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RetailMeleeInitiative {
    configured: bool,
    effective: bool,
    explicit_script: bool,
}
impl RetailMeleeInitiative {
    // 137258 copies one explicit script Boolean into bits 16 and 17.
    pub(crate) const fn from_setting(allowed: bool) -> Self {
        Self { configured: allowed, effective: allowed, explicit_script:true }
    }
    // E7078 and E7088 fill both original bits from the matching scenario
    // birth value, not from an authored script write.
    pub(crate) const fn from_retail_birth() -> Self {
        Self { configured:true, effective:true, explicit_script:false }
    }
    // EF3B8 reads the transient bit only; 196768/196774 distinguish them.
    pub(crate) const fn effective(self) -> bool { self.effective }

    // 196860–196870 restores bit 17 from the authored bit 16 only after
    // the stock PlayerMeleeSkillNew guard accepts the handoff.
    pub(crate) fn restore_after_native_handoff(&mut self) {
        self.effective = self.configured;
    }
}

/// A report originally written by the BCAS25009 `npc-add-combat-contact`:
/// its contact kind 5 is not interchangeable with common confirmed status 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RetailContactKind { ScriptCombat }

/// Movement types of `npc-move-to(-spawner)`: argument 0 walk, 1 run,
/// 2 sprint map to the native motion codes 1, 3 and 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Walk = 1,
    Run = 3,
    Sprint = 5,
}

impl Motion {
    /// The script argument's motion (`sub_226530`: 0 walk, 2 sprint,
    /// anything else run).
    pub fn from_arg(value: u32) -> Self {
        match value {
            0 => Self::Walk,
            2 => Self::Sprint,
            _ => Self::Run,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Walk => "walk",
            Self::Run => "run",
            Self::Sprint => "sprint",
        }
    }
    /// Ground speed, metres per second. Not native: the scripted skill
    /// moves by the locomotion clips' root motion.
    pub fn speed(self) -> f32 {
        match self {
            Self::Walk => 1.5,
            Self::Run => 3.8,
            Self::Sprint => 5.5,
        }
    }
}

/// What the NPC does on arrival (`npc-move-to-spawner`'s fourth
/// argument: 1 stop and face the spawner's direction, 2 continue, else
/// stop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Stop,
    /// Original positional mode 0, independently of the spawner ABI.
    PositionalStop,
    StopAndFace,
    Continue,
    /// Positional script mode 2. 2C89E0 → 2C9094 reports an arrived
    /// route without requesting the stop animation or snapping the actor.
    PositionalPassThrough,
}

impl Goal {
    pub fn from_arg(value: u32) -> Self {
        match value {
            1 => Self::StopAndFace,
            2 => Self::Continue,
            _ => Self::Stop,
        }
    }
}

/// Knowledge states written by natives (`sub_1D6580`, Knowledge +0x1450).
pub const KNOWLEDGE_UNAWARE: u32 = 0;
pub const KNOWLEDGE_PREOCCUPIED: u32 = 1;
pub const KNOWLEDGE_COMBAT: u32 = 4;

/// BCAS20097 Faction values (85AD4: Object=0, Player=1, Soldier=2).
/// 86020 builds the single-player default relation table; 85A58 reads
/// [lhs][rhs] before director overrides. Preserve the distinct neutral
/// diagonals 10→10 and 11→11. Unknown classes do not prove a relation.
pub const PLAYER_FACTION: u32 = 1;
const FRIEND_ROW: [u8; 12] = [0,1,2,2,1,1,1,1,1,1,2,1];
pub(crate) const DEFAULT_RELATIONS: [[u8; 12]; 12] = [
    [0; 12],
    FRIEND_ROW,
    [0,2,1,2,2,2,2,2,2,2,2,2],
    [0,2,2,1,2,2,2,2,2,2,2,2],
    FRIEND_ROW, FRIEND_ROW, FRIEND_ROW, FRIEND_ROW, FRIEND_ROW, FRIEND_ROW,
    [0,2,2,2,2,2,2,2,2,2,0,2],
    [0,1,2,2,1,1,1,1,1,1,2,0],
];

fn default_relation(lhs: Option<u32>, rhs: Option<u32>) -> Option<u8> {
    DEFAULT_RELATIONS.get(lhs? as usize)?.get(rhs? as usize).copied()
}
pub fn default_relation_to_player(faction:Option<u32>) -> Option<u8> {
    default_relation(faction, Some(PLAYER_FACTION))
}
/// Native class constructors call F36C4 *before* common AI setup.
/// In particular Flynn (1F562C) starts at 8, not 1. A subsequent
/// npc-set-to-player-faction (228868) is a distinct director action.
pub fn spawn_faction(kind:u32)->Option<u32> {
    use crate::dc::sid;
    if kind==sid("SecurityGuard") || kind==sid("Soldier") {Some(2)}
    else if kind==sid("SlaBeast") {Some(3)}
    else if kind==sid("Flynn") {Some(8)}
    else if kind==sid("Rescuer") {Some(1)} // 1FB5E8@1FB634, before common AI spawn
    else {None}
}

/// BCAS25009 faction byte. UC3 uses a separate 18-entry table; raw 2
/// is Player here, not an enemy under the twelve-entry UC2 mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RetailUc3Faction(u8);
impl RetailUc3Faction {
    pub(crate) const PLAYER: Self = Self(2);
    pub(crate) const SOLDIER: Self = Self(3);
    pub(crate) const SULLIVAN: Self = Self(6);
    pub(crate) const CUTTER: Self = Self(7);
    // 38B8C..38D40 decodes the native symmetric table at D79BA7.
    // 66F7F4's known dynamic relation 3 ↔ 6 does not affect Player row 2.
    const DEFAULT_RELATIONS: [&'static [u8; 18]; 18] = [
        b".-..........-.....",
        b"-.----------------",
        b".-+--+++++++-+-..-",
        b".--++---------+..+",
        b".--++.--------+..+",
        b".-+-.+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b".-+--+++++++-+-..-",
        b"------------------",
        b".-+--+++++++-+----",
        b".--++---------+---",
        b".-..........---+--",
        b".-..........----+-",
        b".--++------------+",
    ];
    pub(crate) fn new(raw: u32) -> Option<Self> { (raw < 18).then(|| Self(raw as u8)) }
    pub(crate) fn hostile_to_player(self) -> bool {
        Self::DEFAULT_RELATIONS[usize::from(Self::PLAYER.0)][usize::from(self.0)] == b'-'
    }
    pub(crate) fn known_spawn(kind: u32) -> Option<Self> {
        use crate::dc::sid;
        // EuroThug +0x10 → 10DFE0 (Soldier); Cutter 1025A4, Sullivan
        // 10FE0C. All use the native faction setter through +0x114.
        if kind == sid("EuroThug") { Some(Self::SOLDIER) }
        else if kind == sid("Cutter") { Some(Self::CUTTER) }
        else if kind == sid("Sullivan") { Some(Self::SULLIVAN) }
        else { None }
    }
}

/// Contact status codes of `npc-override-contact-status` (argument 0, 1,
/// 2 → `sub_1D6748` status 1, 2, 3).
pub fn contact_status(arg: u32) -> Option<u32> {
    (arg <= 2).then(|| arg + 1)
}

/// `m_pConfiguration` fields scripts set.
#[derive(Clone, Debug, PartialEq)]
pub struct Configuration {
    /// Word +0 bit 58: flinching on hits (`npc-disable-flinch` clears it).
    pub flinch: bool,
    /// +0x20: bit mask of granted skills (`npc-add-skill`/`-remove-skill`).
    pub skills: u64,
    /// +C8: requested cinematic action-pack spawner. Not occupancy.
    pub cine_ap: u32,
    /// +0x30 bit 29: shooting disabled (`npc-enable-shooting`).
    pub shooting_disabled: bool,
    /// +0x38: damage dealt by this NPC's shots.
    pub shot_damage_multiplier: f32,
    /// +0xCC: zone update method (3 follows a zone marker spawner).
    pub zone_update_method: u32,
    /// +0xD0: the zone marker's frame when following one.
    pub zone_marker: Option<[f32; 3]>,
    /// 0x29CCC captures the body and its lifetime along with the last pose.
    pub zone_marker_binding: Option<crate::ss::FrameBinding>,
}

impl Default for Configuration {
    fn default() -> Self {
        Self { flinch: true, skills: 0, cine_ap: 0, shooting_disabled: false, shot_damage_multiplier: 1., zone_update_method: 0, zone_marker: None, zone_marker_binding: None }
    }
}

/// One of the two zones at Npc +0x2680 (`sub_1B0EC0`/`sub_1B0E90`/
/// `sub_1B2DA0`, 32 bytes each): where the NPC may fight.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zone {
    pub center: Option<[f32; 3]>,
    pub radius: f32,
    pub y_threshold: f32,
}

impl Zone {
    /// 254B98 compares vertical distance and squared XZ distance separately;
    /// equality is allowed on both boundaries. Input is in the zone's frame.
    pub(crate) fn contains(self, goal: Vec3) -> bool {
        let Some(center) = self.center else { return false };
        let d = goal - Vec3::from_array(center);
        d.y.abs() <= self.y_threshold && d.x.mul_add(d.x, d.z * d.z) <= self.radius * self.radius
    }
}

/// Ordinary navigation for the native BuddyFollowDrakeSkill (skill index
/// 37); intentionally separate from script orders polled by wait-npc.
#[derive(Clone, Debug, PartialEq)]
pub struct BuddyPath {
    goal: Vec3,
    path: Vec<[f32; 3]>,
    motion: Motion,
    pub(crate) action: Option<u32>,
}

mod patrol;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CineWalk {
    pub(crate) spawner: u32,
    path: Vec<[f32; 3]>,
}

/// Autonomous skill 31; not a script order and must not block wait-npc.
/// An initial unparented walk or its script-selected patrol continuation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EntryPatrol {
    pub(crate) route: u32,
    /// The start marker is a projection anchor, not a teleport destination.
    pub(crate) next: usize,
    named: Option<patrol::Cursor>,
    path: Vec<[f32; 3]>,
}

impl EntryPatrol {
    pub(crate) fn from_start(route: &crate::nav::Spline, position: [f32; 3]) -> Option<Self> {
        // 23DC90: C3A0A758=0 -> native motion 1 (Walk),
        // 47DD87A8=1 -> terminate (neither loop 0 nor ping-pong 2).
        // Don't flatten routes carrying knot messages, APs or waits.
        if route.flags != 0 || route.parent.is_some() || route.has_point_properties
            || route.points.len() < 3 || route.properties.len() != 2
            || !route.properties.contains(&(0xc3a0_a758, 1, 0))
            || !route.properties.contains(&(0x47dd_87a8, 1, 1))
        {
            return None;
        }
        // 23B1E8 uses floor(max(1, segment_length * .5)). The one-step
        // branch goes to the *end* of this segment. Other branches and
        // interior start projections require their own route cursors.
        let mut start = 0.;
        for &end in &route.cumulative {
            let length = end - start;
            if !(length > 0. && length < 4.) { return None; }
            start = end;
        }
        if route.cumulative.len() != route.segments()
            || route.closest_distance(position.into()) != 0.
        {
            return None;
        }
        Some(Self { route: route.id, next: 1, path: Vec::new(), named: None })
    }
}

/// The ordinary action-point reservation is not a ScriptSkill order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PerchPhase {
    Approach,
    Stand,
    Confirm,
    Occupied,
}

/// The original unconditional idle edge exposed by the active lower
/// controller. It acknowledges nav's ordinary stop independently of
/// render weight. Not an animation lifetime or a timer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveStop {
    pub(crate) from: u32,
    pub(crate) to: u32,
    pub(crate) fade: f32,
}

/// The concrete actor and instance of an admitted ScriptSkill primary
/// (+164) request, independent of subsequent script-role lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScriptOrderTicket { actor:u32, serial:u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptOrderKind {
    Motion,
    WaitNotBusy,
}

/// An order of the scripted skill.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// `sub_29A170`/`sub_29A2C8`: follow `path` (nav corners ending at
    /// the target) at `motion`'s speed, then `goal` (with the facing).
    Move { path: Vec<[f32; 3]>, motion: Motion, goal: Goal, face: Option<f32>, radius: f32 },
    /// 29A2C8 admits a goal before 299170 submits movement. A preceding
    /// one-shot AP may still own the root, with no walkable start yet.
    AwaitRoot { request: u64, target: [f32; 3], motion: Motion, goal: Goal },
    /// Scripted movement across a separately authored, animated navigation
    /// link. Walking stops at its entry. The host starts the native clip
    /// there and only routes from the observed landing, not a projected warp.
    Traverse {
        approach: Vec<[f32; 3]>, action: u32, request: Option<u64>,
        target: [f32; 3], motion: Motion, goal: Goal, face: Option<f32>, radius: f32,
    },
    /// 2C8C34 → 21C8E0 requests idle; 2C7238 does not release
    /// until a separate controller observation. Replacement of this
    /// order drops the old ticket rather than completing the new move.
    AwaitStop { edge: MoveStop, consumed: bool },
    /// `sub_299E34`: turn in place to face a yaw (radians).
    Turn { yaw: f32 },
    /// `sub_299994`: occupy scripted action pack `spawner`.
    UseAp { spawner: u32 },
    /// `sub_299C14`: move into the nearest cover.
    Cover { path: Vec<[f32; 3]> },
}

/// Turn rate for scripted turns, radians per second (not native).
const TURN_RATE: f32 = std::f32::consts::PI * 1.5;
/// Yaw within which a turn is complete.
const TURN_DONE: f32 = 0.05;

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub position: [f32; 3],
    /// Heading about +Y, radians; zero faces +Z.
    pub yaw: f32,
    /// Npc +0x26E4 (`npc-set-accuracy-multiplier`, default 1).
    pub accuracy_multiplier: f32,
    pub config: Configuration,
    /// PathFindPs +24, independent of the NPC skill set. 2AD9A4
    /// initially admits all classes; scripts can remove or restore one.
    pub traversal_mask: u32,
    /// Knowledge +0x1450.
    pub knowledge: u32,
    /// Contact statuses by process name (`npc-override-contact-status`).
    pub contacts: HashMap<u32, u32>,
    uc3_player_script_contact: bool,
    // BCAS25009 13BAA8 stores the observer's 300Hz clock for the
    // visual script row. Keep the target incarnation separately from LOS.
    uc3_player_script_visual: Option<(u64, u32)>,
    /// Posed point of the last ordinary player report (contact +64),
    /// from perception or script. A report does not select a primary.
    pub player_sight_point: Option<[f32; 3]>,
    /// Knowledge +0x1190 preferred target (`npc-prefer-target`).
    pub prefer_target: Option<u32>,
    /// Requested demeanour 0–2 (`sub_1A3EE4`).
    pub demeanor: u8,
    contact_demeanor_revision: u64,
    /// The only effective stance currently resolved is the original
    /// standard unarmed guard's ambient-to-aware slot-zero request.
    guard_stance: Option<GuardStance>,
    /// Native animation controller posture, independent of contact knowledge.
    /// None means its actor class has not supplied the native value yet.
    pub anim_gunout: Option<bool>,
    /// `npc-set-combat-behavior` (a behaviour `StringId`).
    pub combat_behavior: u32,
    /// Retail configuration+0x90: engine tick at the last distinct selection.
    pub combat_behavior_since: u32,
    /// Health component's invulnerability toggle (+0x15C vtable +0x4C).
    pub can_die: bool,
    pub can_be_hit: bool,
    /// Script overrides belong to this live actor, not its spawner or team.
    /// UC3 keeps targeting and initiating on different native objects.
    pub(crate) ai_off: bool,
    /// BCAS25009 scripted AI binding, separate from Off. The bound
    /// actor is still present for explicit movement, pose and attacks.
    pub(crate) uc3_ai_interrupt: bool,
    pub(crate) uc3_demeanor: Option<crate::uc3_npc_demeanor::Slots>,
    pub(crate) melee_blocked: bool,
    pub(crate) melee_initiative: Option<RetailMeleeInitiative>,
    /// UC3 NPC +0x938, script-selected attack list (zero clears it).
    pub(crate) forced_melee_list: u32,
    pub(crate) finisher_disabled: bool,
    /// Targeting flag bit 14 (`npc-set-ignore`).
    pub ignored: bool,
    /// Focusable +0x38 bit 7. The actor is already in a grapple.
    pub grappled: bool,
    /// Npc +0x1858 bit 42 (`npc-mark-as-defunct`).
    pub defunct: bool,
    /// Faction 0–11 (`set-object-faction`, `sub_F36C4`).
    pub faction: Option<u32>,
    pub(crate) uc3_faction: Option<RetailUc3Faction>,
    pub zones: [Zone; 2],
    /// +0x1858 bit 30. Without a secondary override 0x1CDAE0
    /// copies all three primary fields, even on static zones.
    pub separate_secondary_zone: bool,
    pub weapon_visible: bool,
    /// The facial clip playing (`npc-play-facial-anim`).
    pub facial: Option<u32>,
    /// Script process the scripted skill is bound to (`wait-npc-bind`).
    pub bound: Option<u32>,
    pub order: Option<Order>,
    script_order: Option<(u64, ScriptOrderKind)>,
    bind_slot: BindSlot,
    pub buddy: Option<BuddyPath>,
    /// Scripted action pack occupied after `UseAp` arrives.
    pub ap: Option<u32>,
    pub(crate) ordinary_ap: Option<PerchPhase>,
    /// Current ground speed (presentation).
    pub speed: f32,
    /// Original class service +0x54, set only for the verified locomotion
    /// controller; unrelated movers retain their existing behavior.
    pub(crate) guard_stop_allowance: Option<f32>,
    pub(crate) guard_stop_command: bool,
    /// One-tick offer from a compatible, available live lower graph.
    pub(crate) move_stop_offer: Option<MoveStop>,
    /// Health fraction (`get-object-health`: health component vtable
    /// +0x3C).
    pub health: f32,
    /// The spawner's `archetype` (`ai-archetype` record) and hit points.
    pub archetype: u32,
    pub hit_points: f32,
    pub max_hit_points: f32,
    /// Lazily allocated only after an explicit set-health-parameters.
    point_health: Option<Box<crate::combat::Health>>,
    pub gun: crate::combat::Gun,
    /// Patrol route (a spline) and the arc distance and direction walked
    /// (`npc-set-patrol-route`, `sub_1CDFC0`).
    pub patrol: Option<(u32, f32, f32)>,
    pub(crate) entry_patrol: Option<EntryPatrol>,
    pub(crate) uc3_retained_patrol_route: Option<u32>,
    // Ordinary first sight belongs to this actor, not the generic
    // combat knowledge table or another generation of the spawner.
    pub(crate) uc3_first_contact: Option<crate::vision::Uc3FirstContact>,
    pub(crate) uc3_ordinary_visibility: Option<crate::vision::Uc3CurrentVisibility>,
    /// Skill 26 navigation only. Not a skill-2 script order or a
    /// completed action. Occupancy needs an animation-owner callback.
    pub(crate) cine_walk: Option<CineWalk>,
    /// Navigation skill actually dispatched this tick. Not the mask of
    /// grants, nor every skill with a pending request.
    nav_owner: Option<u32>,
    /// Combat cover was sought.
    pub took_cover: bool,
    /// `npc-set-perfect-aim`: every shot hits.
    pub perfect_aim: bool,
    /// `npc-lower-weapon`: holds fire until combat resumes.
    pub weapon_lowered: bool,
    /// When the NPC last fired (world seconds; `npc-fired-recently?`).
    pub last_shot: f64,
    /// Script parameters recorded without a consumer (vision settings,
    /// sniper areas, radio delays, comm groups, lead/advance splines,
    /// hit reactions, …) by native name `StringId`.
    pub params: std::collections::BTreeMap<u32, u32>,
}

/// Exact +212 receiver. It survives with the issued script track, not an
/// actor name, and is independent of the +164 primary-order receipt.
#[derive(Clone, Debug)]
pub struct BindReceipt(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl PartialEq for BindReceipt {
    fn eq(&self, other: &Self) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) }
}

impl BindReceipt {
    fn new() -> Self { Self(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))) }
    fn deliver(self) { self.0.store(true, std::sync::atomic::Ordering::Relaxed); }
    pub(crate) fn received(&self) -> bool { self.0.load(std::sync::atomic::Ordering::Relaxed) }
}

#[derive(Clone, Debug, PartialEq)]
struct BindRequest {
    receiver: Option<BindReceipt>,
    wake: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct BindSlot {
    pending: Option<BindRequest>,
    selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GuardStance {
    generation: u64,
    request_floor: u64,
    effective: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GuardAwarenessTicket {
    pub(crate) generation: u64,
    revision: u64,
}

impl Agent {
    pub fn new(position: [f32; 3], rotation: [f32; 4]) -> Self {
        let forward = glam::Quat::from_array(rotation).normalize() * Vec3::Z;
        Self {
            position,
            yaw: forward.x.atan2(forward.z),
            accuracy_multiplier: 1.,
            config: Configuration::default(),
            traversal_mask: u32::MAX,
            knowledge: KNOWLEDGE_UNAWARE,
            contacts: HashMap::new(),
            uc3_player_script_contact:false,
            uc3_player_script_visual:None,
            player_sight_point: None,
            prefer_target: None,
            demeanor: 0,
            contact_demeanor_revision: 0,
            guard_stance: None,
            anim_gunout: None,
            combat_behavior: 0,
            combat_behavior_since: 0,
            can_die: true,
            can_be_hit: true,
            ai_off: false,
            uc3_ai_interrupt: false,
            uc3_demeanor: None,
            melee_blocked: false,
            melee_initiative: None,
            forced_melee_list: 0,
            finisher_disabled: false,
            ignored: false,
            grappled: false,
            defunct: false,
            faction: None,
            uc3_faction: None,
            zones: [Zone::default(); 2],
            separate_secondary_zone: false,
            weapon_visible: true,
            facial: None,
            bound: None,
            order: None, script_order:None, bind_slot: BindSlot::default(),
            buddy: None,
            ap: None,
            ordinary_ap: None,
            speed: 0., guard_stop_allowance:None, guard_stop_command:false, move_stop_offer:None,
            health: 1.,
            archetype: 0,
            hit_points: 100.,
            max_hit_points: 100.,
            point_health: None,
            gun: crate::combat::Gun { ammo: 30, ..Default::default() },
            patrol: None,
            entry_patrol: None,
            uc3_retained_patrol_route: None,
            uc3_first_contact: None,
            uc3_ordinary_visibility: None,
            cine_walk: None,
            nav_owner: None,
            took_cover: false,
            perfect_aim: false,
            weapon_lowered: false,
            last_shot: f64::NEG_INFINITY,
            params: std::collections::BTreeMap::new(),
        }
    }

    pub(crate) fn initialize_archetype_health(&mut self, now: f64, maximum: u32, rate: f32) {
        self.max_hit_points = maximum.max(1) as f32;
        if rate.is_finite() {
            self.point_health = Some(Box::new(crate::combat::Health::ordinary_npc(now, self.max_hit_points, rate)));
        }
        self.publish_points(self.max_hit_points);
    }

    fn publish_points(&mut self, value: f32) {
        self.hit_points = value;
        // A265C: nonnegative numerator, but no upper clamp.
        self.health = if self.max_hit_points > 0. { value.max(0.) / self.max_hit_points } else { 0. };
    }
    pub(crate) fn set_points(&mut self, value: f32) {
        if let Some(component) = self.point_health.as_mut() {
            component.set_points(value);
        }
        self.publish_points(value);
    }
    pub(crate) fn set_health_parameters(&mut self, now: f64, delay: f32, rate: f32, max: i32, current: i32) {
        let component = self.point_health.get_or_insert_with(Default::default);
        component.advance_to(now);
        component.apply_script(delay, rate, max, current);
        self.max_hit_points = component.maximum();
        self.publish_points(current as f32);
    }
    pub(crate) fn advance_health(&mut self, now: f64) {
        if let Some(component) = self.point_health.as_mut() {
            component.advance_to(now);
            let value = component.value;
            self.publish_points(value);
        }
    }
    pub(crate) fn damage_points(&mut self, dealt: f32) {
        // A297C: the +3C death veto is a floor of one point, not a
        // deferred death test after publishing a zero health fraction.
        self.set_points((self.hit_points - dealt).max(if self.can_die { 0. } else { 1. }));
    }

    /// The native 0x1cab78 selector cannot execute a skill outside the
    /// live mask. 0x2a13f0 slot 16 -> 0x271704, name "CoverSkill".
    /// This gate applies only to autonomous generic cover; ScriptSkill
    /// can still explicitly request an order, independently of slot 16.
    pub fn allows_autonomous_cover(&self) -> bool {
        self.config.skills & (1 << 16) != 0
    }

    pub fn rotation(&self) -> [f32; 4] {
        glam::Quat::from_rotation_y(self.yaw).to_array()
    }

    /// Retail 0x1ce988 calls 0x1cdae0 on each NPC update. The primary
    /// combat-zone origin can follow this NPC (1), the live player (2),
    /// or its configured marker frame (3). Store world coordinates here:
    /// this backend also stores all actor positions in world coordinates.
    /// A missing live actor does not zero or replace the previous zone.
    pub fn update_primary_zone(&mut self, player: Option<[f32; 3]>) {
        let center = match self.config.zone_update_method {
            1 => Some(self.position),
            2 => player,
            3 => self.config.zone_marker,
            _ => None,
        };
        if let Some(p) = center { self.zones[0].center = Some(p); }
        if !self.separate_secondary_zone { self.zones[1] = self.zones[0]; }
    }

    /// This backend implements autonomous follow for the selected companion
    /// slot in live free control only; the host must let scripted/root-motion
    /// performances, active combat, APs and explicit orders keep ownership.
    pub fn update_buddy_follow(&mut self, player: Option<Vec3>, free: bool, dt: f32,
        route: impl FnOnce(Vec3,Vec3)->Option<(Vec<[f32;3]>,Option<u32>)>) -> Option<u32> {
        if !free || self.config.skills & (1u64<<37)==0 || default_relation_to_player(self.faction)!=Some(1)
            || self.config.zone_update_method!=2 || self.order.is_some() || self.bound.is_some()
            || self.ap.is_some() || self.patrol.is_some() || self.in_combat() || self.defunct
            || self.grappled || self.health<=0. {
            self.buddy=None; return None;
        }
        let (Some(player),Some(center))=(player,self.zones[0].center.map(Vec3::from_array)) else {
            self.buddy=None; return None;
        };
        // 0x264e2c -> 0x254a14: player constrained to the active combat
        // zone, then offset horizontally by 2m on this NPC's own side.
        let d=player-center;
        let planar=Vec3::new(d.x,0.,d.z).clamp_length_max(self.zones[0].radius);
        let center=center + planar + Vec3::Y*d.y.clamp(-self.zones[0].y_threshold,self.zones[0].y_threshold);
        let from=Vec3::from_array(self.position);
        let d=from-center;
        let Some(side)=Vec3::new(d.x,0.,d.z).try_normalize() else { self.buddy=None; return None };
        let goal=center+2.*side;
        let distance=goal.distance(from);
        // 0x264d48 / 0x265628, requested locomotion codes at 0x265b38.
        let mode=if distance>4. { Some(Motion::Run) }
            else if distance>2. && distance<4. {Some(Motion::Walk)} else {None};
        if mode.is_some() && self.buddy.as_ref().is_none_or(|b|b.goal.distance(goal)>1.) {
            let (path,action)=route(from,goal).unwrap_or_default();
            self.buddy=Some(BuddyPath{goal,path,motion:mode.unwrap(),action});
        }
        if let Some(b)=&mut self.buddy {
            if let Some(m)=mode {b.motion=m;}
            if !b.path.is_empty() {
                let speed=b.motion.speed();
                let done=follow(&mut self.position,&mut self.yaw,&mut b.path,speed*dt.clamp(0.,0.25),0.);
                if !done {self.speed=speed;}
            }
            if b.path.is_empty() && b.action.is_some() {
                let action=b.action.take();
                self.buddy=None;
                return action;
            }
            if mode.is_none() && b.path.is_empty() {self.buddy=None;}
        }
        None
    }

    pub(crate) fn request_demeanor(&mut self, requested: u8) {
        // 1A3EE4 compares the requested selector first. A same-state
        // request in the audited lane does not replace the pending ticket.
        if self.guard_stance.is_some_and(|g| self.effective_guard_demeanor(g.generation).is_some())
            && self.demeanor == requested { return; }
        // A request writes +54, not the effective +14. In particular it
        // does not let contact publication borrow the effective birth value.
        self.contact_demeanor_revision = self.contact_demeanor_revision.checked_add(1)
            .expect("NPC demeanor receipt revision");
        self.demeanor = requested;
    }

    pub(crate) fn contact_demeanor_revision(&self) -> u64 { self.contact_demeanor_revision }

    /// 1CF7A8 -> 219B0C writes both fields on a genuine birth.
    pub(crate) fn initialize_unarmed_guard_stance(&mut self, generation: u64) {
        if self.guard_stance.is_none_or(|o| o.generation != generation) {
            self.demeanor = 0;
            self.guard_stance = Some(GuardStance {
                generation, request_floor: self.contact_demeanor_revision, effective: 0,
            });
        }
    }

    pub(crate) fn effective_guard_demeanor(&self, generation: u64) -> Option<u8> {
        let guard = self.guard_stance?;
        // Only birth and its first stable 0 -> 1 are audited. A different
        // request sequence (including 1 -> 2 -> 1) must remain on the
        // prior host path instead of reusing an unproven durable state.
        let birth = self.demeanor == 0 && self.contact_demeanor_revision == guard.request_floor;
        let first = self.demeanor == 1 && Some(self.contact_demeanor_revision) == guard.request_floor.checked_add(1);
        (guard.generation == generation && (birth || first)).then_some(guard.effective)
    }

    pub(crate) fn guard_awareness_ticket(&self, generation: u64) -> Option<GuardAwarenessTicket> {
        let guard = self.guard_stance?;
        (self.effective_guard_demeanor(generation) == Some(0) && self.demeanor == 1
            && self.contact_demeanor_revision > guard.request_floor).then_some(GuardAwarenessTicket {
                generation, revision: self.contact_demeanor_revision,
            })
    }

    /// 21D798@21D8E0 consumes the graph acceptance, not elapsed visual
    /// blend. Only the proven stable request is handled; a different
    /// value submitted while a real retail ticket is in flight has a
    /// separate replacement contract.
    pub(crate) fn accept_guard_awareness(&mut self, ticket: GuardAwarenessTicket) -> bool {
        if self.guard_awareness_ticket(ticket.generation) != Some(ticket) { return false; }
        self.guard_stance.as_mut().expect("matched guard stance").effective = 1;
        true
    }

    /// 0x1cf650 does not restart a valid behavior when asked for the same
    /// name again. An unresolved explicit change selects the distinct native
    /// fallback (0x23a730) and stamps the clock even if already there.
    pub fn select_combat_behavior(&mut self, known: Option<u32>, now: f64) {
        if known.is_some_and(|k| k == self.combat_behavior) { return; }
        self.combat_behavior = known.unwrap_or(2107705225);
        self.combat_behavior_since = (now * 300.).round() as u32;
    }

    pub fn combat_behavior_seconds(&self, now: f64) -> f32 {
        ((now * 300.).round() as u32).wrapping_sub(self.combat_behavior_since) as f32 / 300.
    }

    /// `npc-in-combat?` (`sub_1BB62C`: knowledge state 4).
    pub fn in_combat(&self) -> bool {
        self.knowledge == KNOWLEDGE_COMBAT
    }

    /// 0x227828: a nonzero object checks its own contact record, not the
    /// actor's overall knowledge. An explicit null asks about any record.
    pub fn has_confirmed_contact(&self, object: u32) -> bool {
        confirmed(&self.contacts, object)
    }

    pub(crate) fn can_oppose_player(&self) -> bool {
        // An unfactioned scripted encounter can still explicitly grant
        // permission. Never acquire a known companion or neutral object.
        if let Some(faction) = self.uc3_faction { return faction.hostile_to_player(); }
        default_relation_to_player(self.faction).is_none_or(|relation| relation == 2)
    }

    pub(crate) fn record_uc3_script_combat_contact(&mut self, target:u32) {
        if target==crate::dc::sid("player") && self.has_confirmed_contact(target)
            && !self.defunct && self.hit_points>0. {
            self.uc3_player_script_contact=true;
        }
    }

    pub(crate) fn uc3_confirmed_contact_kind(&self, target:u32) -> Option<RetailContactKind> {
        (target==crate::dc::sid("player") && self.uc3_player_script_contact
            && self.has_confirmed_contact(target) && !self.defunct && self.hit_points>0.)
            .then_some(RetailContactKind::ScriptCombat)
    }

    pub(crate) fn autonomous_ai_enabled(&self) -> bool {
        !self.ai_off && !self.uc3_ai_interrupt
    }

    pub(crate) fn melee_targetable(&self) -> bool {
        !self.melee_blocked && !self.ignored && !self.grappled && !self.defunct && self.health > 0.
    }

    /// Only an explicit permission plus an active controller is evidence of
    /// script-authorized initiation. Targetability is a separate decision.
    pub(crate) fn scripted_melee_allowed(&self) -> bool {
        self.melee_initiative.is_some_and(|v|v.explicit_script && v.effective()) && !self.ai_off && !self.defunct
            && !self.grappled && self.health > 0.
    }

    /// `npc-is-player-in-front?` (`sub_228A40`): the player is within 2 m
    /// and the unit offset's dot with the NPC's forward is at least 0.5.
    pub fn in_front(&self, point: [f32; 3]) -> bool {
        let d = Vec3::from_array(point) - Vec3::from_array(self.position);
        let distance = d.length();
        if !(distance < 2.) {
            return false;
        }
        let forward = glam::Quat::from_rotation_y(self.yaw) * Vec3::Z;
        let unit = if distance > f32::EPSILON { d / distance } else { Vec3::ZERO };
        unit.dot(forward) >= 0.5
    }

    /// 1CAB78 resolves skill 29 (combat) before skill 31. The route
    /// produces navigation goals, not offsets added to the actor or a
    /// spline sample replacing its pose. Keep ordinary host locomotion
    /// and collision/path limits; its speed is still approximate.
    pub(crate) fn step_entry_patrol(
        &mut self, dt: f32, available: bool, spline: Option<&crate::nav::Spline>,
        nav: &crate::nav::Navigation,
    ) -> Option<crate::nav::Terminal> {
        let free = available && self.config.skills & (1 << 31) != 0
            && !self.in_combat() && self.order.is_none() && self.bound.is_none()
            && self.ap.is_none() && self.patrol.is_none() && !self.defunct
            && !self.grappled && self.health > 0. && self.hit_points > 0.;
        let Some(cursor) = self.entry_patrol.as_mut() else { return None };
        let Some(spline) = spline.filter(|s| free && s.id == cursor.route) else {
            cursor.path.clear();
            return None;
        };
        self.nav_owner = Some(31);
        if cursor.named.is_some() {
            let (notice, retired) = cursor.step_named(dt, spline, nav,
                &mut self.position, &mut self.yaw, &mut self.speed);
            if !cursor.assigned_skill() { self.nav_owner = None; }
            if retired { self.entry_patrol = None; }
            return notice;
        }
        let at = Vec3::from_array(self.position);
        let Some(&target) = spline.points.get(cursor.next) else {
            self.entry_patrol = None;
            return None;
        };
        // 23B068 tests strictly < 1 squared while the move is active.
        // 23D318 emits Continue for the intermediate goal, Stop for the
        // last. Never skip a fresh goal, even when its leg is short.
        if !cursor.path.is_empty() && cursor.next + 1 < spline.points.len()
            && at.distance_squared(target) < 1.
        {
            cursor.next += 1;
            cursor.path.clear();
        }
        if cursor.path.is_empty() {
            let Some(path) = nav.path(at, spline.points[cursor.next]) else { return None; };
            cursor.path = path.into_iter().map(|p| p.to_array()).collect();
        }
        let speed = Motion::Walk.speed();
        let done = follow(&mut self.position, &mut self.yaw, &mut cursor.path,
            speed * dt.clamp(0., 0.25), 0.);
        if done && cursor.next + 1 == spline.points.len() {
            // On completion 296524 consumes configuration+BC. The final
            // Stop target belongs to locomotion even as the skill ends.
            self.entry_patrol = None;
            self.speed = 0.;
        } else {
            if done { cursor.next += 1; }
            self.speed = speed;
        }
        None
    }

    /// 22DEBC compares the requested slot with the current owner.
    /// Report only the movement owners that this host actually runs.
    pub(crate) fn movement_skill(&self) -> Option<u32> {
        if self.order.is_some() { Some(2) } else { self.nav_owner }
    }

    /// On a marked final walk, 23D9F0 can issue the arrival callback
    /// *before* locomotion stops. 1CAB78 selects the valid 26E210
    /// request ahead of skill 31 even while the route key remains set.
    /// Keep the current walking motion: 1A5E18 +96 = 2 means
    /// GoalReached::Continue (2C5698), **not** a speed override.
    pub(crate) fn step_cine_walk(
        &mut self, dt: f32, free: bool, nav: &crate::nav::Navigation, goal: Option<Vec3>,
    ) {
        if self.cine_walk.as_ref().is_some_and(|w| w.spawner != self.config.cine_ap) {
            self.cine_walk = None;
        }
        if !free || self.config.skills & (1 << 26) == 0 || self.order.is_some()
            || self.bound.is_some() || self.ap.is_some() || self.patrol.is_some()
            || self.defunct || self.grappled || self.in_combat() || self.health <= 0.
            || self.hit_points <= 0.
        {
            return;
        }
        if self.cine_walk.is_none() {
            let Some(goal) = goal else { return };
            let Some(path) = nav.path(self.position.into(), goal) else { return };
            self.cine_walk = Some(CineWalk {
                spawner: self.config.cine_ap,
                path: path.into_iter().map(|p| p.to_array()).collect(),
            });
            self.entry_patrol = None;
        }
        let Some(walk) = &mut self.cine_walk else { return };
        if walk.path.is_empty() { return; }
        self.nav_owner = Some(26);
        self.speed = Motion::Walk.speed();
        follow(&mut self.position, &mut self.yaw, &mut walk.path, self.speed * dt, 0.);
        // Reaching the nav goal is not a synthetic +10C = 3. Do not
        // start the loop or report npc-entered-action-pack? here.
    }

    pub(crate) fn step_ordinary_ap(&mut self, dt: f32, path: Vec<Vec3>) -> bool {
        let mut path = path.into_iter().map(|p| p.to_array()).collect();
        self.nav_owner = Some(9);
        let speed = Motion::Walk.speed();
        let done = follow_with_radius(&mut self.position, &mut self.yaw,
            &mut path, speed * dt.clamp(0., 0.25), 0.);
        self.speed = if done { 0. } else { speed };
        done
    }

    pub(crate) fn would_finish_ordinary_stop(&self, dt:f32) -> bool {
        let Some(Order::Move { path,motion,goal,face,radius }) = self.order.as_ref() else { return false; };
        if !(*goal==Goal::PositionalStop || (*goal==Goal::Stop && face.is_some())) { return false; }
        // The host planner may include the actor's exact current point
        // as its first zero-cost corner. The walker consumes it without
        // motion; it is not a separate approach or traversal.
        let mut legs=path.iter().skip_while(|p| **p==self.position);
        let Some(last)=legs.next() else {return false;};
        if legs.next().is_some() {return false;}
        Vec3::from_array(self.position).distance((*last).into())
            <= radius.max(0.05).max(motion.speed()*dt.clamp(0.,0.25))
    }

    pub(crate) fn stop_ticket(&self) -> Option<MoveStop> {
        match self.order {
            Some(Order::AwaitStop { edge, consumed:false }) => Some(edge),
            _ => None,
        }
    }

    pub(crate) fn observe_stop(&mut self, edge: MoveStop) {
        if let Some(Order::AwaitStop { edge: issued, consumed }) = self.order.as_mut()
            && *issued == edge
        {
            *consumed = true;
        }
    }

    /// A new primary action (or real retirement), not a phase change
    /// of the same navigation request.
    pub(crate) fn replace_order(&mut self, order:Option<Order>) {
        self.script_order=None;
        self.order=order;
    }

    /// 299FAC retires the previous +164 request when ScriptSkill accepts
    /// a bind. This is the receipt, not a simulated lower-controller stop.
    pub(crate) fn bind_script_owner(&mut self, owner: u32) {
        if let Some(receiver) = self.bind_slot.pending.take().and_then(|b| b.receiver) {
            receiver.deliver();
        }
        self.retire_script_primary();
        self.bound = Some(owner);
    }

    /// The +164 receiver can be retired while its lower controller is
    /// still animating or accepting a separate stop command.
    fn retire_script_primary(&mut self) {
        self.script_order = None;
    }

    /// 29BA40 → 29B0E0 retires the existing primary order waiter
    /// before the independent +188 leave response can be registered.
    /// This is not the controller's exit completion.
    pub(crate) fn leave_scripted_ap(&mut self) {
        if self.config.skills & (1 << 2) != 0 {
            self.retire_script_primary();
        }
        self.ap = None;
        if matches!(self.order, Some(Order::UseAp { .. })) {
            self.replace_order(None);
        }
    }

    pub(crate) fn request_script_bind(&mut self, owner: u32, wait: bool) -> Option<BindReceipt> {
        self.bind_script_owner(owner);
        let receipt = wait.then(BindReceipt::new);
        if self.bind_slot.selected {
            if let Some(receiver) = receipt.clone() { receiver.deliver(); }
        } else {
            // 1B116C asks the real NPC dispatch to arbitrate the
            // ScriptSkill; storing the request is not its activation.
            self.bind_slot.pending = Some(BindRequest { receiver: receipt.clone(), wake: true });
        }
        receipt
    }

    /// Called on the same live actor's NPC dispatch, not while polling SSC.
    /// For the audited classes, low mask slot 0 is absent; slot 1 is the
    /// genuine BuddyDrakeDiedSkill and precedes ScriptSkill (slot 2).
    pub(crate) fn dispatch_script_bind(&mut self, drake_dead: bool) {
        if self.defunct || self.grappled || self.hit_points <= 0. || !self.uncontested_script_bind() { return; }
        if self.bound.is_none() { self.bind_slot.selected = false; }
        let Some(request) = self.bind_slot.pending.as_mut().filter(|r| r.wake) else { return; };
        request.wake = false;
        let skills = self.config.skills;
        if skills & 4 == 0 || skills & 1 != 0 || (skills & 2 != 0 && drake_dead) { return; }
        self.bind_slot.selected = true;
        if let Some(receiver) = self.bind_slot.pending.take().and_then(|b| b.receiver) {
            receiver.deliver();
        }
    }

    pub(crate) fn uncontested_script_bind(&self) -> bool {
        self.bind_slot.selected || (self.order.is_none() && self.ordinary_ap.is_none()
            && self.ap.is_none() && self.buddy.is_none() && self.nav_owner.is_none())
    }

    pub(crate) fn retire_script_bind_incarnation(&mut self) {
        self.bind_slot = BindSlot::default();
    }

    /// Lower-controller retirement or autonomous handoff is independent of
    /// the state-7 ScriptSkill registration (29B194 observes its result).
    pub(crate) fn replace_lower_order(&mut self, order: Option<Order>) {
        if matches!(self.script_order, Some((_, ScriptOrderKind::Motion))) {
            self.script_order=None;
        }
        self.order=order;
    }

    fn controller_busy_for_script_wait(&self) -> bool {
        match &self.order {
            // P517 models the actual idle-controller acknowledgment, not
            // merely the surviving navigation record or its visual fade.
            Some(Order::AwaitStop { consumed, .. }) => !*consumed,
            // No new controller classification for still-unmapped paths.
            // Preserve their previous wait policy until porting the actual
            // +198 sources for that action, e.g. Warzone's cover animation.
            other => other.is_some(),
        }
    }

    /// Advance the current order by `dt` seconds; true when it completed
    /// this step.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0., 0.25);
        self.nav_owner = None;
        let was_walking=self.speed>0.;
        self.guard_stop_command=false;
        let stop_offer = self.move_stop_offer.take();
        self.speed = 0.;
        let Some(order) = self.order.as_mut() else { return false };
        match order {
            Order::Move { path, motion, goal, face, radius } => {
                let speed = motion.speed();
                if *goal == Goal::PositionalPassThrough {
                    // At the original final adjusting state, mode 2
                    // compares 3 cm of signed travel along the final
                    // tangent, without the stop-controller allowance.
                    // Hosted movement stays on its ordered segments,
                    // where the remaining length equals that projection.
                    let Some(end) = path.last().copied() else { self.replace_lower_order(None); return true };
                    if path.len() == 1 && Vec3::from_array(self.position).distance(end.into()) <= 0.03 {
                        self.speed = speed;
                        self.replace_lower_order(None);
                        return true;
                    }
                    // Do not report completion on the player's script
                    // scheduler while this tick is still producing a
                    // movement sample. Evaluate the observed final
                    // segment next time, without stopping or imposing
                    // a position/facing on the arrival event itself.
                    if follow_with_radius(&mut self.position, &mut self.yaw, path, speed * dt, 0.) {
                        path.push(end);
                    }
                    self.speed = speed;
                    return false;
                }
                if let (Some(allowance),Motion::Walk,Goal::Stop,Some(_),[last])=
                    (self.guard_stop_allowance,*motion,*goal,*face,path.as_slice()) && was_walking {
                    // 2C89E0: signed projected remaining distance on the final straight
                    // segment. 219AD4 tells the controller to stop; it does NOT snap the
                    // world pose or instantly resolve wait-npc. Keep route ownership separate.
                    let d=Vec3::from_array(*last)-Vec3::from_array(self.position);
                    let heading=Vec3::new(self.yaw.sin(),0.,self.yaw.cos());
                    // 2CAD00 first enters Adjusting only for the final path leg
                    // with remaining travel <= max(0.5, virtual allowance)+radius.
                    self.guard_stop_command=d.length()<=allowance.max(0.5)+*radius
                        && d.dot(heading)<=allowance+*radius+0.03;
                }
                let done = follow(&mut self.position, &mut self.yaw, path, speed * dt, *radius);
                self.speed = if done && *goal != Goal::Continue { 0. } else { speed };
                if done {
                    if let (Goal::StopAndFace, Some(f)) = (*goal, *face) {
                        self.order = Some(Order::Turn { yaw: f });
                        return false;
                    }
                    // Route endpoints/root motion policy stay unchanged:
                    // only separate arrival from acknowledgement when
                    // there is a real, supported stop edge to issue.
                    if (*goal == Goal::PositionalStop || (*goal == Goal::Stop && face.is_some()))
                        && let Some(edge) = stop_offer
                    {
                        self.order = Some(Order::AwaitStop { edge, consumed:false });
                        return false;
                    }
                    self.replace_lower_order(None);
                    return true;
                }
                false
            }
            Order::AwaitStop { consumed, .. } => {
                if !*consumed { return false; }
                self.replace_lower_order(None);
                true
            }
            Order::AwaitRoot { .. } => false,
            Order::Traverse { approach, request, motion, .. } => {
                if request.is_none() && !approach.is_empty() {
                    let v = motion.speed();
                    let arrived = follow(&mut self.position, &mut self.yaw, approach, v * dt, 0.);
                    self.speed = if arrived { 0. } else { v };
                }
                // The wait-npc-move-to owner must remain blocked while
                // the root drive and the subsequent walking order run.
                false
            }
            Order::Cover { path } => {
                let done = follow(&mut self.position, &mut self.yaw, path, Motion::Run.speed() * dt, 0.);
                self.speed = if done { 0. } else { Motion::Run.speed() };
                if done {
                    self.replace_lower_order(None);
                }
                done
            }
            Order::Turn { yaw } => {
                let delta = wrap(*yaw - self.yaw);
                let step = TURN_RATE * dt;
                if delta.abs() <= step.max(TURN_DONE) {
                    self.yaw = *yaw;
                    self.replace_lower_order(None);
                    return true;
                }
                self.yaw = wrap(self.yaw + step.copysign(delta));
                false
            }
            // The AP's entry animation is not played: the NPC occupies it.
            Order::UseAp { spawner } => {
                self.ap = Some(*spawner);
                self.replace_lower_order(None);
                true
            }
        }
    }
}

fn wrap(a: f32) -> f32 {
    let t = std::f32::consts::TAU;
    (a + std::f32::consts::PI).rem_euclid(t) - std::f32::consts::PI
}

/// Move `position` up to `distance` along `path` (consumed corner by
/// corner), facing the motion; true once within `radius` of the end.
fn follow(position: &mut [f32; 3], yaw: &mut f32, path: &mut Vec<[f32; 3]>, distance: f32, radius: f32) -> bool {
    follow_with_radius(position, yaw, path, distance, radius.max(0.05))
}

// The ordinary perch checks the stance after navigation, not the
// scripted move's existing 5 cm 'close enough' completion.
pub(crate) fn follow_with_radius(position: &mut [f32; 3], yaw: &mut f32, path: &mut Vec<[f32; 3]>, mut distance: f32, radius: f32) -> bool {
    let mut p = Vec3::from_array(*position);
    while let Some(&next) = path.first() {
        let target = Vec3::from_array(next);
        let d = target - p;
        let length = d.length();
        let last = path.len() == 1;
        if last && length <= radius {
            path.clear();
            break;
        }
        if length <= distance {
            p = target;
            distance -= length;
            path.remove(0);
            continue;
        }
        let flat = Vec3::new(d.x, 0., d.z);
        if flat.length_squared() > 1e-6 {
            *yaw = flat.x.atan2(flat.z);
        }
        p += d / length * distance;
        break;
    }
    *position = p.to_array();
    path.is_empty()
}

/// NpcManager's dispatch list, not the order of entries in the AI hash map.
/// 1D0820 / 1DE91C append once. 1DDBE8 fills a vacancy with the last
/// entry, without renumbering the cursor. 1DF050 takes a rotated copy
/// before calling 1CE988; a skill can't alter the current iteration.
/// BCAS20097 uses at most 32 entries. Keep larger custom casts intact.
#[derive(Debug, Default)]
pub(crate) struct Dispatch {
    active: Vec<u32>,
    cursor: usize,
}

impl Dispatch {
    pub(crate) fn register(&mut self, id: u32) {
        if !self.active.contains(&id) {
            self.active.push(id);
        }
    }

    pub(crate) fn remove(&mut self, id: u32) {
        if let Some(index) = self.active.iter().position(|&other| id == other) {
            self.active.swap_remove(index);
        }
    }

    pub(crate) fn prune(&mut self, live: &HashMap<u32, Agent>) {
        // 1DEAD8..1DEB58 advances the index even after a swap. A stale
        // tail moved into a vacant slot is skipped by the consumer and
        // cleared on the next frame, not compacted a second time here.
        let mut index = 0;
        while index < self.active.len() {
            if !live.contains_key(&self.active[index]) {
                self.active.swap_remove(index);
            }
            index += 1;
        }
    }

    pub(crate) fn advance(&mut self, dt: f32) -> Vec<u32> {
        // 1DEB5C / 1E0DB8: don't advance normal AI on a frozen clock.
        if dt <= 0. { return Vec::new(); }
        self.cursor += 1;
        if self.cursor >= self.active.len() { self.cursor = 0; }
        let (head, tail) = self.active.split_at(self.cursor);
        tail.iter().chain(head).copied().collect()
    }
}

pub(crate) fn confirmed(contacts: &HashMap<u32, u32>, object: u32) -> bool {
    if object == 0 { contacts.values().any(|&s| s == 3) }
    else { contacts.get(&object) == Some(&3) }
}

/// The live NPCs by spawner name.
#[derive(Clone, Debug, Default)]
pub struct Agents {
    pub agents: HashMap<u32, Agent>,
    // Registry-wide lifetime: recycled concrete actor names must not
    // collide with requests bound to an earlier actor.
    next_script_order_serial: u64,
    /// Death (+128) is not process removal (+58/+5C → 1DDBE8).
    /// Only keep the +2664 contacts of registered, defeated owners,
    /// not their AI, navigation orders or animation controllers.
    defeated_contacts: HashMap<u32, HashMap<u32, u32>>,
    /// A scripted party role and its task-specific continue spawner name the
    /// same live NPC. Keep one agent/order, including when polling a wait.
    pub(crate) party_roles: HashMap<u32, u32>,
}

impl Agents {
    pub(crate) fn object_name(&self, name: u32) -> u32 {
        self.party_roles.get(&name).copied().unwrap_or(name)
    }
    pub fn get(&self, name: u32) -> Option<&Agent> {
        self.agents.get(&self.object_name(name))
    }
    pub fn get_mut(&mut self, name: u32) -> Option<&mut Agent> {
        let name = self.object_name(name);
        self.agents.get_mut(&name)
    }
    pub(crate) fn issue_move(&mut self, name:u32, order:Order) -> Option<ScriptOrderTicket> {
        let ticket=self.issue_script_order(name,order)?;
        self.agents.get_mut(&ticket.actor).expect("just issued").ap=None;
        Some(ticket)
    }

    /// 29A170/29A2C8/299E34 retire +164 before assigning its new
    /// request. Reissuing an identical destination is a new instance.
    pub(crate) fn issue_script_order(&mut self, name:u32, order:Order) -> Option<ScriptOrderTicket> {
        let ticket=self.issue_primary(name, ScriptOrderKind::Motion)?;
        self.agents.get_mut(&ticket.actor).expect("just issued").order=Some(order);
        Some(ticket)
    }

    /// 29987C reserves the same +164 as motion, but it queues state 7
    /// rather than asking the old ticket whether it has completed.
    pub(crate) fn issue_wait_not_busy(&mut self, name:u32) -> Option<ScriptOrderTicket> {
        self.issue_primary(name, ScriptOrderKind::WaitNotBusy)
    }

    fn issue_primary(&mut self, name:u32, kind:ScriptOrderKind) -> Option<ScriptOrderTicket> {
        let actor=self.object_name(name);
        let agent=self.agents.get_mut(&actor)?;
        self.next_script_order_serial=self.next_script_order_serial.checked_add(1).expect("NPC ScriptSkill ticket overflow");
        let serial=self.next_script_order_serial;
        agent.script_order=Some((serial,kind));
        Some(ScriptOrderTicket{actor,serial})
    }

    /// The state-7 observer consumes its own record once before script
    /// dispatch. The retained lower-controller command is not a waiter.
    pub(crate) fn observe_wait_not_busy(&mut self, additional: impl Fn(u32,&Agent)->bool) {
        for (&actor,agent) in &mut self.agents {
            if matches!(agent.script_order, Some((_,ScriptOrderKind::WaitNotBusy)))
                && !agent.controller_busy_for_script_wait() && !additional(actor,agent)
            {
                agent.script_order=None;
            }
        }
    }

    pub(crate) fn script_order_pending(&self, ticket:ScriptOrderTicket) -> bool {
        // Do not use get(): it resolves the *current* party role.
        self.agents.get(&ticket.actor).is_some_and(|a|
            a.script_order.is_some_and(|(id,kind)|id==ticket.serial
                && (kind==ScriptOrderKind::WaitNotBusy || a.order.is_some())))
    }

    pub(crate) fn on_defeat(&mut self, name: u32) {
        if let Some(a) = self.agents.get_mut(&name) {
            a.uc3_player_script_contact=false;
            a.uc3_player_script_visual=None;
            self.defeated_contacts.insert(name, std::mem::take(&mut a.contacts));
        }
    }

    pub(crate) fn release_contacts(&mut self, name: u32) {
        self.defeated_contacts.remove(&name);
        if name==crate::dc::sid("player") {
            for agent in self.agents.values_mut() {
                agent.uc3_player_script_contact=false;
                agent.uc3_player_script_visual=None;
            }
        }
        for contacts in self.defeated_contacts.values_mut() {
            contacts.remove(&name);
        }
    }

    /// Both 227D88 and 227828 look up knowledge through the generation-
    /// checked manager slot, not the actor's health predicate.
    pub(crate) fn contacts(&self, name: u32) -> Option<&HashMap<u32, u32>> {
        let name = self.object_name(name);
        self.defeated_contacts.get(&name).or_else(|| self.agents.get(&name).map(|a| &a.contacts))
    }

    /// BCAS25009 13B9B4→159394: script-sourced contact kind 5 and
    /// 13BAA8's observer clock, distinct from directly observed sight.
    /// Only the resolved hostile Soldier→Player branch is owned here.
    /// The optional native demeanor request has its own clock predicate.
    pub(crate) fn uc3_script_visual_player(&mut self, who:u32, generation:u64, now:u32) {
        let name=self.object_name(who);
        let player=crate::dc::sid("player");
        if name==player || self.defeated_contacts.contains_key(&name) {return;}
        let Some(actor)=self.agents.get_mut(&name).filter(|a|
            a.uc3_faction==Some(RetailUc3Faction::SOLDIER) && !a.defunct && a.hit_points>0.)
            else {return};
        actor.contacts.insert(player,3);
        actor.uc3_player_script_contact=false;
        actor.uc3_player_script_visual=Some((generation,now));
    }

    #[cfg(test)]
    pub(crate) fn uc3_script_visual_stamp(&self, who:u32, generation:u64)->Option<u32> {
        let actor=self.get(who)?;
        let (target,now)=actor.uc3_player_script_visual?;
        (target==generation && actor.has_confirmed_contact(crate::dc::sid("player"))).then_some(now)
    }

    pub(crate) fn override_contact(&mut self, who: u32, contact: u32, status: u32, player_point: Option<[f32; 3]>) -> bool {
        let name = self.object_name(who);
        let contact = self.object_name(contact);
        // 1D6748 checks identity, faction and the *target* focusable
        // (+38 & 4000) before looking up an existing knowledge slot. An
        // ignored observer may still learn about another actor; +80
        // (grappled) is a separate flag. Keep legacy admission for an
        // unresolved faction (e.g. a defeated, still registered owner).
        if name == contact { return false; }
        let observer = self.agents.get(&name).and_then(|a| a.faction);
        let target = self.agents.get(&contact);
        let faction = if contact == crate::dc::sid("player") {
            Some(PLAYER_FACTION)
        } else {
            target.and_then(|a| a.faction)
        };
        if target.is_some_and(|a| a.ignored)
            || default_relation(observer, faction).is_some_and(|r| r != 2) {
            return false;
        }
        // Only statuses 2/3 can allocate (+1D1F50); 1 updates an
        // existing slot without creating an otherwise absent contact.
        if status == 1 && !self.contacts(who).is_some_and(|c| c.contains_key(&contact)) {
            return false;
        }
        if let Some(table) = self.defeated_contacts.get_mut(&name) {
            table.insert(contact, status);
        } else if let Some(agent) = self.agents.get_mut(&name) {
            agent.contacts.insert(contact, status);
            // A generic projection alone is not proof of an exact class-5
            // row even when it keeps the same status. Only the typed
            // caller can restore that witness after this write.
            if contact == crate::dc::sid("player") {
                agent.uc3_player_script_contact=false;
                agent.uc3_player_script_visual=None;
                // 1D6B60..1D6B94 and 1D6CDC..1D6D08 use 23A97C for
                // both a new and an existing contact, even at equal status.
                // Never substitute the player's origin or reuse a stale pose.
                agent.player_sight_point = player_point;
            }
        } else {
            return false;
        }
        true
    }

    /// Step every order; returns the agents whose order completed.
    pub fn step(&mut self, dt: f32) -> Vec<u32> {
        let mut done = Vec::new();
        for (&name, agent) in &mut self.agents {
            if agent.step(dt) {
                done.push(name);
            }
        }
        done
    }
}

/// How an NPC was hit, for the reaction and death clips of
/// `anim-soldier.pak` (`stand-hit-reaction-*`, `death-stand-*`). The
/// native choice (`s_hit-reaction-state`/`s_death-state` play a
/// code-chosen clip) is not decoded: clips are picked by direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Bullet,
    Explosion,
}

fn variant(prefix: &str, count: u8, seed: u32) -> String {
    format!("{prefix}-{}", char::from(b'a' + (seed % u32::from(count)) as u8))
}

/// The hit-reaction clip for a hit from `behind` (or the front).
pub fn reaction_clip(hit: Hit, behind: bool, seed: u32) -> String {
    match (hit, behind) {
        (Hit::Explosion, true) => "explosion-reaction-small-from-behind".into(),
        (Hit::Explosion, false) => "explosion-reaction-small-from-front".into(),
        (Hit::Bullet, true) => variant("stand-hit-reaction-back", 6, seed),
        (Hit::Bullet, false) => variant("stand-hit-reaction-light", 14, seed),
    }
}

/// The death clip for a kill from `behind` (or the front), moving or not.
pub fn death_clip(hit: Hit, behind: bool, moving: bool, seed: u32) -> String {
    match (hit, behind, moving) {
        (Hit::Explosion, true, _) => variant("death-stand-explosion-back", 3, seed),
        (Hit::Explosion, false, _) => variant("death-stand-explosion", 10, seed),
        (Hit::Bullet, _, true) => variant("death-while-running", 2, seed),
        (Hit::Bullet, true, false) => variant("death-stand-light-back", 7, seed),
        (Hit::Bullet, false, false) => variant("death-stand-light-front", 9, seed),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cover_zone_applies_both_inclusive_limits_after_offset() {
        let z = Zone { center: Some([5., 2., -4.]), radius: 0.5, y_threshold: 2. };
        assert!(z.contains(Vec3::new(5.5, 4., -4.)));
        assert!(z.contains(Vec3::new(5., 0., -4.5)));
        assert!(!z.contains(Vec3::new(5.4, 2., -4.4)));
        assert!(!z.contains(Vec3::new(5., 4.01, -4.)));
        assert!(!z.contains(Vec3::new(5., -0.01, -4.)));
        assert!(!Zone::default().contains(Vec3::ZERO));
    }

    #[test]
    fn manager_dispatch_matches_registered_ppu_slots_and_swapped_removals() {
        let mut m = Dispatch::default();
        m.register(7);
        assert_eq!(m.advance(0.016), [7]);
        for id in [6, 5, 7] { m.register(id); }
        assert_eq!(m.advance(0.016), [6, 5, 7]);
        assert!(m.advance(0.).is_empty());
        assert_eq!(m.advance(0.016), [5, 7, 6]);
        assert_eq!(m.advance(0.016), [7, 6, 5]);
        m.remove(7);
        assert_eq!(m.advance(0.016), [6, 5]);
        m.register(8);
        assert_eq!(m.advance(0.016), [8, 5, 6]);
        m.remove(6);
        assert_eq!(m.advance(0.016), [5, 8]);
        m.remove(5);
        assert_eq!(m.advance(0.016), [8]);
        for id in [7, 5, 6] { m.register(id); }
        let live = [5, 7].into_iter()
            .map(|id| (id, Agent::new([0.; 3], [0., 0., 0., 1.])))
            .collect();
        m.prune(&live);
        assert_eq!(m.active, [6, 7, 5]);
        m.prune(&live);
        assert_eq!(m.active, [5, 7]);
    }

    #[test]
    fn retail_security_walk_stop_requests_idle_before_completion_and_not_on_a_remote_corner() {
        use super::*;
        let make=|dist:f32,face:Option<f32>| {
            let mut a=Agent::new([0.;3],glam::Quat::IDENTITY.to_array());a.guard_stop_allowance=Some(0.25);
            a.speed=1.5;a.order=Some(Order::Move{path:vec![[0.,0.,dist]],motion:Motion::Walk,goal:Goal::Stop,face,radius:0.});a
        };
        for (d,face,stop) in [(0.281,Some(0.),false),(0.279,Some(0.),true),(0.279,None,false),(-2.,Some(0.),false)] {
            let mut a=make(d,face);assert!(!a.step(0.016));assert_eq!(a.guard_stop_command,stop);assert!(a.order.is_some());
        }
        let mut a=make(0.279,Some(0.));a.guard_stop_allowance=None;assert!(!a.step(0.016));assert!(!a.guard_stop_command);
    }


    #[test]
    fn faction_defaults_follow_the_original_actor_and_matrix() {
        use crate::dc::sid;
        for (name,id) in [("Soldier",2),("SecurityGuard",2),("SlaBeast",3)] {
            assert_eq!(spawn_faction(sid(name)),Some(id));
            assert_eq!(default_relation_to_player(Some(id)),Some(2));
        }
        assert_eq!(spawn_faction(sid("Flynn")),Some(8));
        assert_eq!(default_relation(Some(8),Some(2)), Some(2));
        assert_eq!(default_relation(Some(2),Some(8)), Some(2));
        assert_eq!(default_relation(Some(8),Some(1)), Some(1));
        assert_eq!(default_relation(Some(10),Some(10)), Some(0));
        assert_eq!(default_relation(Some(11),Some(11)), Some(0));
        assert_eq!(default_relation(Some(2),Some(12)), None);
        assert_eq!(spawn_faction(sid("Locator")),None);
        assert_eq!(default_relation_to_player(None),None);
        assert_eq!(default_relation_to_player(Some(12)),None);
        assert_eq!((0..12).map(|f|default_relation_to_player(Some(f)).unwrap()).collect::<Vec<_>>(),
            vec![0,1,2,2,1,1,1,1,1,1,2,1]);
    }

    #[test]
    fn hit_clips_stay_within_the_soldier_variants() {
        // Variant letters present in `anim-soldier.pak`.
        for seed in 0..64 {
            let last = |c: String| c.chars().last().unwrap();
            assert!(last(reaction_clip(Hit::Bullet, false, seed)) <= 'n');
            assert!(last(reaction_clip(Hit::Bullet, true, seed)) <= 'f');
            assert!(last(death_clip(Hit::Bullet, false, false, seed)) <= 'i');
            assert!(last(death_clip(Hit::Bullet, true, false, seed)) <= 'g');
            assert!(last(death_clip(Hit::Explosion, false, false, seed)) <= 'j');
            assert!(last(death_clip(Hit::Explosion, true, false, seed)) <= 'c');
            assert!(last(death_clip(Hit::Bullet, false, true, seed)) <= 'b');
        }
        assert_eq!(death_clip(Hit::Bullet, false, false, 0), "death-stand-light-front-a");
    }
    use super::*;

    #[test]
    fn npc_bind_dispatch_does_not_complete_a_destroyed_incarnation() {
        let mut a = Agent::new([0.; 3], [0., 0., 0., 1.]);
        a.config.skills = 4;
        let retired = a.request_script_bind(77,true).unwrap();
        assert!(!retired.received());
        a.retire_script_bind_incarnation(); // reused actor storage, no old callback
        let current = a.request_script_bind(77,true).unwrap();
        assert_ne!(retired,current);
        a.dispatch_script_bind(false);
        assert!(current.received());
        assert!(!retired.received());
        assert!(a.request_script_bind(91,true).unwrap().received(),
            "currently selected ScriptSkill acknowledges its independent rebind");
    }

    #[test]
    fn motion_and_goal_codes_follow_the_native_argument_decoding() {
        assert_eq!(Motion::from_arg(0), Motion::Walk);
        assert_eq!(Motion::from_arg(1), Motion::Run);
        assert_eq!(Motion::from_arg(2), Motion::Sprint);
        assert_eq!(Motion::from_arg(7), Motion::Run);
        assert_eq!(Goal::from_arg(1), Goal::StopAndFace);
        assert_eq!(Goal::from_arg(2), Goal::Continue);
        assert_eq!(Goal::from_arg(0), Goal::Stop);
        assert_eq!(contact_status(2), Some(3));
        assert_eq!(contact_status(3), None);
        assert_eq!(contact_status(u32::MAX), None);
    }

    #[test]
    fn confirmed_contact_is_target_specific_and_independent_of_combat_knowledge() {
        let mut a = Agent::new([0.;3], glam::Quat::IDENTITY.to_array());
        a.knowledge = KNOWLEDGE_COMBAT;
        assert!(!a.has_confirmed_contact(0));
        a.contacts.insert(8, 3); a.contacts.insert(7, 2);
        assert!(a.has_confirmed_contact(0));
        assert!(!a.has_confirmed_contact(7));
        assert!(a.has_confirmed_contact(8));
        a.knowledge = KNOWLEDGE_UNAWARE;
        assert!(a.has_confirmed_contact(8));
        a.contacts.remove(&8);
        assert!(!a.has_confirmed_contact(0));
    }

    #[test]
    fn party_role_shares_live_agent_and_cannot_revive_a_removed_spawner() {
        let mut npcs = Agents::default();
        npcs.party_roles.insert(1, 2);
        assert!(npcs.get(1).is_none());
        npcs.agents.insert(2, Agent::new([0.;3], [0.,0.,0.,1.]));
        npcs.get_mut(1).unwrap().faction = Some(5);
        assert_eq!(npcs.get(2).unwrap().faction, Some(5));
        assert_eq!(npcs.agents.len(), 1);
        npcs.agents.remove(&2);
        assert!(npcs.get(1).is_none());
    }
    #[test]
    fn scripted_crossing_stays_at_entry_until_root_drive_consumes_order() {
        let mut a = Agent::new([0.; 3], [0., 0., 0., 1.]);
        a.order = Some(Order::Traverse { approach: vec![[0., 0., 0.25]], action: 17,
            request: None, target: [0., 0., 8.], motion: Motion::Walk, goal: Goal::Stop,
            face: None, radius: 0. });
        for _ in 0..10 { assert!(!a.step(0.1)); }
        assert!((a.position[2] - 0.25).abs() < 1e-5);
        let Some(Order::Traverse { approach, request, .. }) = a.order.as_mut() else { panic!("wait released early") };
        assert!(approach.is_empty()); *request = Some(27);
        assert!(!a.step(0.1));
        assert!((a.position[2] - 0.25).abs() < 1e-5);
    }

    #[test]
    fn movement_ticket_follows_phases_but_not_new_owner_or_recycled_actor() {
        let mut roster=Agents::default();
        let actor=10;
        let role=1;
        let make=||Agent::new([0.;3],glam::Quat::IDENTITY.to_array());
        let create=||Order::Move {path:vec![[0.,0.,0.015]],motion:Motion::Walk,
            goal:Goal::StopAndFace,face:Some(1.0),radius:0.};
        roster.agents.insert(actor,make());
        roster.party_roles.insert(role,actor);
        let original=roster.issue_move(role,create()).unwrap();
        let next=roster.issue_move(actor,create()).unwrap();
        assert!(!roster.script_order_pending(original));
        assert!(roster.script_order_pending(next));
        roster.agents.insert(11,make());
        roster.party_roles.insert(role,11);
        let unrelated=roster.issue_move(role,create()).unwrap();
        let a=roster.agents.get_mut(&actor).unwrap();
        if let Some(Order::Move{path,..})=&mut a.order {path[0][2]=0.04;}
        assert!(!a.step(0.016));
        assert!(matches!(a.order,Some(Order::Turn{..})));
        assert!(roster.script_order_pending(next));
        assert!(roster.script_order_pending(unrelated));
        // An ownership change within one route retains its ticket;
        // a new scripted action or reused object identifier does not.
        roster.agents.get_mut(&actor).unwrap().replace_order(Some(Order::Cover{path:vec![[0.,0.,1.]]}));
        assert!(!roster.script_order_pending(next));
        let old=roster.issue_move(actor,create()).unwrap();
        roster.agents.insert(actor,make());
        let recycled=roster.issue_move(actor,create()).unwrap();
        assert!(!roster.script_order_pending(old));
        assert!(roster.script_order_pending(recycled));
    }

    #[test]
    fn move_order_follows_corners_then_faces() {
        let mut a = Agent::new([0.; 3], [0., 0., 0., 1.]);
        a.order = Some(Order::Move { path: vec![[0., 0., 2.], [2., 0., 2.]], motion: Motion::Walk, goal: Goal::StopAndFace, face: Some(1.0), radius: 0. });
        let mut steps = 0;
        while a.order.is_some() && steps < 1000 {
            a.step(0.1);
            steps += 1;
        }
        assert!(a.order.is_none());
        assert!((Vec3::from_array(a.position) - Vec3::new(2., 0., 2.)).length() < 1e-4);
        assert!((a.yaw - 1.0).abs() < 1e-6);
        // 4 m at 1.5 m/s plus the turn.
        assert!((27..40).contains(&steps), "{steps}");
    }

    #[test]
    fn buddy_skill_requests_two_metre_standoff_on_its_own_side_and_yields_to_script() {
        let mut a=Agent::new([0.,0.,0.],[0.,0.,0.,1.]);
        a.config.zone_update_method=2; a.zones[0].radius=3.;
        let player=Vec3::new(8.,0.,0.); a.update_primary_zone(Some(player.to_array()));
        a.faction=Some(PLAYER_FACTION);
        a.update_buddy_follow(Some(player),true,0.1,|_,_|panic!("ungranted skill"));
        a.config.skills=1<<37;
        a.update_buddy_follow(Some(player),true,0.1,|_,g|{assert_eq!(g,Vec3::new(6.,0.,0.));Some((vec![g.to_array()],None))});
        assert_eq!(a.buddy.as_ref().unwrap().motion,Motion::Run);
        assert!(a.position[0]>0. && a.position[0]<1.);
        a.update_buddy_follow(Some(player),true,0.1,|_,_|panic!("unchanged goal re-routed"));
        let before=a.position;
        a.order=Some(Order::Turn{yaw:0.});
        a.update_buddy_follow(Some(player),true,0.1,|_,_|panic!("script must win"));
        assert!(a.buddy.is_none());assert_eq!(a.position,before);
        a.order=None;
        a.update_buddy_follow(Some(player),true,0.1,|_,_|None);
        assert_eq!(a.position,before,"cannot walk a straight fallback over a missing corridor");
    }

    #[test]
    fn primary_zone_tracks_selected_reference_without_moving_its_actor() {
        let mut a=Agent::new([2.,3.,4.],[0.,0.,0.,1.]);
        a.zones[0]=Zone{center:Some([1.;3]),radius:3.,y_threshold:7.};
        a.separate_secondary_zone = true;
        a.zones[1]=Zone{center:Some([8.;3]),..Zone::default()};
        for (method,player,expected) in [(0,Some([5.;3]),[1.;3]),(1,None,[2.,3.,4.]),(2,None,[2.,3.,4.]),(2,Some([6.;3]),[6.;3]),(3,None,[9.;3])] {
            a.config.zone_marker=Some([9.;3]); a.config.zone_update_method=method;
            a.update_primary_zone(player);
            assert_eq!(a.zones[0],Zone{center:Some(expected),radius:3.,y_threshold:7.});
            assert_eq!(a.zones[1].center,Some([8.;3]));
            assert_eq!(a.position,[2.,3.,4.]);
        }
    }

    #[test]
    fn contact_override_refreshes_the_report_not_the_primary() {
        let mut agents = Agents::default();
        let player = crate::dc::sid("player");
        let mut guard = Agent::new([0.; 3], [0., 0., 0., 1.]);
        guard.faction = Some(2);
        let original = (guard.knowledge, guard.prefer_target, guard.demeanor);
        agents.agents.insert(7, guard);
        let point = |a: &Agents| a.get(7).unwrap().player_sight_point;
        agents.override_contact(7, player, 1, Some([1.; 3]));
        assert!(agents.contacts(7).unwrap().is_empty());
        assert_eq!(point(&agents), None);
        for (status, sample) in [
            (3, [2., 5., 7.]), (3, [3., 2., 4.]), (1, [4., 7., 12.]), (2, [6., 2., 9.]),
        ] {
            agents.override_contact(7, player, status, Some(sample));
            assert_eq!(point(&agents), Some(sample));
            assert_eq!(agents.contacts(7).unwrap()[&player], status);
        }
        let guard = agents.get_mut(7).unwrap();
        assert_eq!((guard.knowledge, guard.prefer_target, guard.demeanor), original);
        guard.faction = Some(PLAYER_FACTION);
        agents.override_contact(7, player, 3, None);
        assert_eq!(point(&agents), Some([6., 2., 9.]));
        agents.get_mut(7).unwrap().faction = Some(2);
        agents.override_contact(7, player, 3, None);
        assert_eq!(point(&agents), None);
    }

    #[test]
    fn player_in_front_needs_distance_and_cone() {
        let a = Agent::new([0.; 3], [0., 0., 0., 1.]);
        assert!(a.in_front([0., 0., 1.5]));
        assert!(!a.in_front([0., 0., 2.5]));
        assert!(!a.in_front([1.5, 0., 0.5]));
        assert!(!a.in_front([0., 0., -1.]));
    }
}

#[cfg(test)]
#[test]
fn uc3_retail_initiative_restores_configured_not_last_effective_value() {
    let mut on = RetailMeleeInitiative::from_setting(true);
    on.effective = false;
    on.restore_after_native_handoff();
    assert!(on.effective());
    let mut off = RetailMeleeInitiative::from_setting(false);
    off.effective = true;
    off.restore_after_native_handoff();
    assert!(!off.effective());
}
