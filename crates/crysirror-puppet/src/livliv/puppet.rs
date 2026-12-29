// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! The character body: every picture layer on one lattice, vertices moved
//! by pose, springs and expressions, and the draw list. Adaptation of
//! krkrlivliv 167b98e4 `src/core/Puppet.{h,cpp}` (LivLiv Player,
//! Apache-2.0; see the module notice); drawing, touch and view mapping are
//! in [`draw`] (`PuppetDraw.cpp`). The solvers are the shared ones of
//! `crysirror_puppet_physics`.
mod draw;

pub use draw::{Blend, DrawItem, DrawList, Stencil};

use super::analysis::{Nasal, alpha_grid, body_cover_of, closed_lash_line, cover_at, lid_curve_fits, nasal_room};
use super::model::{Anchors, BrowLine, BrowStyle, Group, Keyforms, LayerDef, ModelDef, ToggleDef, limits};
use super::params::{
    OPEN_SHUT_BELOW, PARAM_INFOS, Params, PartsGains, Tuning, effects_of, fringe_scale, parts_gains, patch_alpha, smile_eyes, smile_eyes_alpha, smile_eyes_shown,
    step_smile_eyes,
};
use super::params::Effects;
use super::{Box4, ImagePtr, INF, PI, Random, Vec2, Vec3, clamp01, clampd, js_round, random_seed, sign, smooth};
use anyhow::{Result, bail};
use crysirror_puppet_physics::chain::{
    CHAIN_THROW, Chain, ChainDef, ChainRoot, Drive, EyeJelly, HairField, HairFieldInput, HairRig, LashSpring, Skin, Spring5, SpringPair, Sway, step_eye_jelly,
    step_spring2,
};
use crysirror_puppet_physics::livliv::{
    FB_ANKLE, FB_ANKLE_BAND0, FB_ANKLE_BAND1, FB_CAM_SWAY, FB_GAIN, FB_HEM_C, FB_HEM_K, FB_HEM_LAG, FB_HEM_MAX, FB_HEM_WIND, FB_HIP_BACK, FB_HIP_C,
    FB_HIP_IDLE, FB_HIP_K, FB_HIP_REACH, FB_HIP_SLIDE, FB_HIP_TILT, FB_SHOULDER_ANSWER, FB_WAIST, Field, FullBody, Hang, brow_curve_delta, compute_talk_coupling,
    facial_relief_z, full_body_hem_wave, full_body_of, full_body_torso_twist, glasses_relief_z, hanging_cells, shoulder_twist_dy, sway_weight,
};
use crysirror_puppet_physics::soft::{FOLD_SHARE, SoftInput, SoftRig, SoftRun, pull_slopes, vertex_data};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const MOUTH_AT0: f64 = 0.12;
const MOUTH_AT1: f64 = 0.5;
const MOUTH_HYST: f64 = 0.04;
const MOUTH_HOLD: f64 = 0.055;
const VOWEL_IN: f64 = 0.65;
const VOWEL_OUT: f64 = 0.35;
const TALK_LATCH: f64 = 0.4;
const NECK_SHADOW: f64 = 0.3;
const PROC_JAW: f64 = 0.015;
const CHIN_NECK: f64 = 0.08;
const CHIN_X0: f64 = 0.2;
const CHIN_X1: f64 = 0.34;
const NECK_FOLLOW: f64 = 0.2;
const NECK_FOLLOW_Y: f64 = 0.6;
const NECK_X0: f64 = 0.6;
const NECK_X1: f64 = 1.3;
const IRIS_DROP: f64 = 0.3;
const NASAL_NARROW: f64 = 0.7;
const SIDE_AT0: f64 = 0.5;
const SIDE_AT1: f64 = 0.85;
const REACT_IN: f64 = 0.12;
const REACT_OUT: f64 = 0.2;
const REACT_SEED: u32 = 0x51ed2701;

fn interp(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    for i in 1..xs.len() {
        if x <= xs[i] {
            return ys[i - 1] + (ys[i] - ys[i - 1]) * (x - xs[i - 1]) / (xs[i] - xs[i - 1]);
        }
    }
    ys[ys.len() - 1]
}
fn brow_wx(b: &Box4, x: f64) -> f64 {
    1. - smooth(0., (b[2] - b[0]) * 0.45, (b[0] - x).max(x - b[2]).max(0.))
}
fn brow_up(b: &Box4) -> f64 {
    (b[3] - b[1]) * 1.6 + 6.
}
fn brow_weight(b: &Box4, l: &BrowLine, x: f64, y: f64) -> f64 {
    if y < b[1] {
        return brow_wx(b, x) * (1. - smooth(0., brow_up(b), b[1] - y));
    }
    let bot = interp(&l.x, &l.bottom, x);
    if y <= bot { brow_wx(b, x) } else { brow_wx(b, x) * (1. - smooth(bot, interp(&l.x, &l.lid, x), y)) }
}
fn brow_limits(a: &Anchors, amp: f64) -> (f64, f64) {
    let (mut up, mut down) = (amp, amp);
    let mut any = false;
    for (s, b) in a.brows.iter().enumerate() {
        let (Some(b), Some(Some(l))) = (b, a.brow_lines.get(s)) else { continue };
        any = true;
        up = up.min(0.6 * brow_up(b));
        for k in 0..l.x.len() {
            down = down.min(0.6 * (l.lid[k] - l.bottom[k]) / 1e-3f64.max(brow_wx(b, l.x[k])));
        }
    }
    if any { (up, down) } else { (0., 0.) }
}
fn twinkle(t: f64) -> f64 {
    let k = (t / 5.3).floor();
    let u = t - k * 5.3 - (k * 7919.) % 13. / 13. * 3.5;
    1. + 0.03 * (t * 2.1).sin() + 0.12 * if u > 0. && u < 0.35 { (u / 0.35 * PI).sin() } else { 0. }
}
/// 0 for a role ending `_L`, 1 for `_R`, else -1.
fn side_of(role: &str) -> i32 {
    let b = role.as_bytes();
    let n = b.len();
    if n > 2 && b[n - 2] == b'_' {
        match b[n - 1] {
            b'L' => 0,
            b'R' => 1,
            _ => -1,
        }
    } else {
        -1
    }
}

/// The hair-shine source: bright colour away from line art and white
/// (premultiplied rgb, composited additively).
fn shine_image(src: &super::Image) -> ImagePtr {
    let mut px = vec![0u8; src.rgba.len()];
    const TINT: [f64; 3] = [1.0, 0.99, 0.97];
    for i in (0..src.rgba.len()).step_by(4) {
        let a = f64::from(src.rgba[i + 3]) / 255.;
        let c: [f64; 3] = std::array::from_fn(|k| f64::from(src.rgba[i + k]) / 255. * a);
        let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        let g = smooth(0.09, 0.24, lum) * (1. - 0.55 * smooth(0.78, 0.98, lum)) * a;
        for k in 0..3 {
            px[i + k] = clampd(js_round((c[k] * 0.54 + TINT[k] * 0.46) * g * 255.), 0., 255.) as u8;
        }
        px[i + 3] = 255;
    }
    Arc::new(super::Image { w: src.w, h: src.h, rgba: Arc::new(px) })
}

/// The pictures of one layer (absent ones are `None`).
#[derive(Clone, Debug, Default)]
pub struct LayerImages {
    pub main: Option<ImagePtr>,
    pub frames: Vec<Option<ImagePtr>>,
    pub mask: Option<ImagePtr>,
    pub talk: Option<ImagePtr>,
    pub brow: Option<ImagePtr>,
}

// ---------------------------------------------------------------- toggles
#[derive(Clone, Debug, Default, PartialEq)]
struct Slot {
    id: String,
    group: String,
    label: String,
    def: bool,
    target: f64,
    shown: f64,
}
/// Outfit and accessory switches (`ToggleStore`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToggleStore {
    slots: Vec<Slot>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleInfo {
    pub id: String,
    pub group: String,
    pub label: String,
    pub def: bool,
    pub on: bool,
}
impl ToggleStore {
    pub fn new(defs: &[ToggleDef]) -> Self {
        let mut s = Self::default();
        let mut group_on = BTreeSet::new();
        for d in defs {
            if s.slots.iter().any(|x| x.id == d.id) {
                continue;
            }
            let mut on = d.on;
            if on && !d.group.is_empty() {
                on = group_on.insert(d.group.clone());
            }
            let v = if on { 1. } else { 0. };
            s.slots.push(Slot { id: d.id.clone(), group: d.group.clone(), label: d.label.clone(), def: on, target: v, shown: v });
        }
        s
    }
    pub fn list(&self) -> Vec<ToggleInfo> {
        self.slots.iter().map(|s| ToggleInfo { id: s.id.clone(), group: s.group.clone(), label: s.label.clone(), def: s.def, on: s.target > 0.5 }).collect()
    }
    pub fn alpha(&self, id: &str) -> f64 {
        self.slots.iter().find(|s| s.id == id).map_or(0., |s| s.shown)
    }
    pub fn set(&mut self, id: &str, on: bool, immediate: bool) -> bool {
        let Some(k) = self.slots.iter().position(|s| s.id == id) else { return false };
        let s = &mut self.slots[k];
        s.target = if on { 1. } else { 0. };
        if immediate {
            s.shown = s.target;
        }
        let group = s.group.clone();
        if on && !group.is_empty() {
            for (j, o) in self.slots.iter_mut().enumerate() {
                if j != k && o.group == group {
                    o.target = 0.;
                    if immediate {
                        o.shown = 0.;
                    }
                }
            }
        }
        true
    }
    pub fn step(&mut self, dt: f64) {
        if !(dt > 0.) {
            return;
        }
        let d = dt / 0.18;
        for s in &mut self.slots {
            if s.shown != s.target {
                s.shown = if (s.target - s.shown).abs() <= d { s.target } else { s.shown + sign(s.target - s.shown) * d };
            }
        }
    }
}

/// The expression shown when a cheek is touched.
#[derive(Clone, Debug, PartialEq)]
pub struct TouchReaction {
    pub expression: String,
    pub weight: f64,
    pub tap: f64,
    pub gap: f64,
    pub pool: Vec<String>,
    pub poke: String,
    pub many: String,
    pub hold: String,
    pub poke_from: i32,
    pub many_from: i32,
    pub hold_after: f64,
}
impl Default for TouchReaction {
    fn default() -> Self {
        Self {
            expression: "shy".into(),
            weight: 0.8,
            tap: 1.2,
            gap: 2.,
            pool: vec![],
            poke: String::new(),
            many: String::new(),
            hold: String::new(),
            poke_from: 3,
            many_from: 6,
            hold_after: 0.8,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct InPart {
    k: usize,
    i: Vec<i32>,
    d: Vec<f32>,
}
#[derive(Clone, Debug, Default)]
struct Layer {
    def: LayerDef,
    tex: i32,
    mask: i32,
    talk: i32,
    brow_tex: i32,
    shine: i32,
    frames: Vec<i32>,
    rest: Vec<f32>,
    out: Vec<f32>,
    uv: Vec<f32>,
    out_b: Vec<f32>,
    tri: Vec<u32>,
    w_head: Vec<f32>,
    w_phys1: Vec<f32>,
    w_phys2: Vec<f32>,
    w_front: Vec<f32>,
    w_sway: Vec<f32>,
    w_hold: Vec<f32>,
    dep: Vec<f32>,
    w_brow: Vec<f32>,
    brow_u: Vec<f32>,
    brow_cap: Vec<f32>,
    w_jaw: Vec<f32>,
    w_neck: Vec<f32>,
    w_twist: Vec<f32>,
    fol: Vec<f32>,
    fol_b: Vec<f32>,
    alt: Vec<f32>,
    brow_side: Vec<i8>,
    piv_y: Vec<f32>,
    piv_c: f64,
    iris_ref: i32,
    soft: f64,
    has_eye_zone: bool,
    eye_zone: [f32; 8],
    kf: Vec<Vec<f32>>,
    skin: Option<Skin>,
    alt_skin: Option<Skin>,
    in_parts: Vec<InPart>,
}
#[derive(Clone, Copy, Debug)]
struct KeyRef {
    param: i32,
    value: f64,
    scale: f64,
}
#[derive(Clone, Debug, PartialEq)]
struct ReactFace {
    id: String,
    shown: f64,
    going: bool,
}
#[derive(Clone, Copy, Debug)]
struct FbPose {
    roll: f64,
    yaw: f64,
    cr: f64,
    dp: f64,
    mx: f64,
    hs: f64,
    tilt: f64,
    aw: f64,
    cw: f64,
    sw: f64,
    aa: f64,
    ca: f64,
    sa: f64,
    x: f64,
    y: f64,
    dip: f64,
}
impl Default for FbPose {
    fn default() -> Self {
        let n = f64::NAN;
        Self { roll: n, yaw: n, cr: n, dp: n, mx: n, hs: n, tilt: n, aw: 0., cw: 1., sw: 0., aa: 0., ca: 1., sa: 0., x: 0., y: 0., dip: 0. }
    }
}
#[derive(Clone, Copy, Debug)]
struct Trig {
    ax: f64,
    ay: f64,
    az: f64,
    t: f64,
    n: f64,
    cy: f64,
    sy: f64,
    cp: f64,
    sp: f64,
    cr: f64,
    sr: f64,
}
impl Default for Trig {
    fn default() -> Self {
        let n = f64::NAN;
        Self { ax: n, ay: n, az: n, t: n, n, cy: 1., sy: 0., cp: 1., sp: 0., cr: 1., sr: 0. }
    }
}
#[derive(Clone, Copy, Debug, Default)]
struct Fbm {
    hs: f64,
    hv: f64,
    tilt: f64,
    tan_tilt: f64,
    hem: f64,
    hem_v: f64,
    breath: f64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Hem {
    #[default]
    None,
    Merged,
    Split,
}
/// What a hair point's placement needs once per frame.
struct PlaceCtx {
    neck: Vec2,
    wave_on: bool,
    side_on: bool,
    s_wave_f: f64,
    s_wave_b: f64,
}

/// Which box a view is fitted to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Frame,
    Whole,
    Knee,
}
/// Touch phases on the soft parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Down,
    Move,
    Up,
    Cancel,
}
/// A layer mesh for numeric comparison with the original.
pub struct MeshView<'a> {
    pub def: &'a LayerDef,
    pub rest: &'a [f32],
    pub out: &'a [f32],
    pub shown: bool,
}

/// `Puppet`.
#[derive(Clone)]
pub struct Puppet {
    pub params: Params,
    pub tuning: Tuning,
    /// Expression weights other than the smile.
    pub expr: BTreeMap<String, f64>,
    pub physics_scale: f64,
    pub hidden: BTreeSet<String>,
    /// The caller chose to show the smile.
    pub smile_chosen: bool,
    pub away: f64,
    pub parts_seed: Option<u32>,
    pub touch_reaction: Option<TouchReaction>,
    pub toggles: ToggleStore,
    pub fb_idle: f64,

    m: ModelDef,
    textures: Vec<ImagePtr>,
    layers: Vec<Layer>,
    bangs: i32,
    kf_file: Option<Arc<Keyforms>>,
    keys: Vec<KeyRef>,
    kf_pair: Vec<i32>,
    kf_off: bool,
    chain_defs: Vec<ChainDef>,
    chains: Vec<Chain>,
    chain_front: SpringPair,
    chain_back: SpringPair,
    chain_side: SpringPair,
    hair_field: HairField,
    jelly: [EyeJelly; 2],
    last_head: Vec2,
    drive: crysirror_puppet_physics::track::SmoothTracker,
    sway: Sway,
    sway_bottom: f64,
    body_cover: Field,
    hair_hang: Option<Hang>,
    body_yaw: f64,
    body_roll: f64,
    time: f64,
    move_x: f64,
    move_y: f64,
    move_s: f64,
    act_s: f64,
    crouch: f64,
    dip: f64,
    cut_bottom: bool,
    fb: Option<FullBody>,
    fbm: Fbm,
    fb_parts: bool,
    has_split_skirt: bool,
    fb_hem_mode: Hem,
    fb_skirt_top: Option<f64>,
    pv: Cell<FbPose>,
    trig: Cell<Trig>,
    fx: Effects,
    bangs_depth: f64,
    smile_shown: f64,
    smile_eyes: f64,
    smile_eyes_drawn: f64,
    smile_eyes_w: f64,
    react_smile: f64,
    smile_eyes_on: bool,
    brow_style: BrowStyle,
    lash: LashSpring,
    lid_curve_active: bool,
    mouth_frame: i32,
    mouth_amp: i32,
    mouth_shape: i32,
    mouth_held: f64,
    talk_left: f64,
    mouth_w: Vec<f64>,
    frame_jaw: Vec<f64>,
    frame_kind: Vec<String>,
    vis_round: i32,
    vis_wide: i32,
    vis_shut: i32,
    soft: Option<SoftRig>,
    soft_roll: Vec2,
    react_faces: Vec<ReactFace>,
    press_n: i32,
    run_face: String,
    own_face: String,
    react_random: Random,
    nasal: [Option<Nasal>; 2],
}

impl Default for Puppet {
    fn default() -> Self {
        Self {
            params: Params::default(),
            tuning: Tuning::default(),
            expr: BTreeMap::new(),
            physics_scale: 1.,
            hidden: BTreeSet::new(),
            smile_chosen: false,
            away: 0.,
            parts_seed: None,
            touch_reaction: Some(TouchReaction::default()),
            toggles: ToggleStore::default(),
            fb_idle: 1.,
            m: ModelDef::default(),
            textures: vec![],
            layers: vec![],
            bangs: -1,
            kf_file: None,
            keys: vec![],
            kf_pair: vec![],
            kf_off: false,
            chain_defs: vec![],
            chains: vec![],
            chain_front: SpringPair::default(),
            chain_back: SpringPair::default(),
            chain_side: SpringPair::default(),
            hair_field: HairField::default(),
            jelly: [EyeJelly::default(); 2],
            last_head: [0.; 2],
            drive: Default::default(),
            sway: Sway::default(),
            sway_bottom: 0.,
            body_cover: Field::default(),
            hair_hang: None,
            body_yaw: 0.,
            body_roll: 0.,
            time: 0.,
            move_x: 0.,
            move_y: 0.,
            move_s: 1.,
            act_s: 1.,
            crouch: 0.,
            dip: 0.,
            cut_bottom: false,
            fb: None,
            fbm: Fbm::default(),
            fb_parts: false,
            has_split_skirt: false,
            fb_hem_mode: Hem::None,
            fb_skirt_top: None,
            pv: Cell::new(FbPose::default()),
            trig: Cell::new(Trig::default()),
            fx: Effects::default(),
            bangs_depth: 0.,
            smile_shown: 0.,
            smile_eyes: 0.,
            smile_eyes_drawn: 0.,
            smile_eyes_w: 0.,
            react_smile: 0.,
            smile_eyes_on: false,
            brow_style: BrowStyle::default(),
            lash: LashSpring::default(),
            lid_curve_active: false,
            mouth_frame: 0,
            mouth_amp: 0,
            mouth_shape: 0,
            mouth_held: 1.,
            talk_left: 0.,
            mouth_w: vec![],
            frame_jaw: vec![],
            frame_kind: vec![],
            vis_round: -1,
            vis_wide: -1,
            vis_shut: -1,
            soft: None,
            soft_roll: [1., 0.],
            react_faces: vec![],
            press_n: 0,
            run_face: String::new(),
            own_face: String::new(),
            react_random: Random::default(),
            nasal: [None, None],
        }
    }
}

const SIDES: [&str; 2] = ["L", "R"];

impl Puppet {
    pub fn model(&self) -> &ModelDef {
        &self.m
    }
    pub fn textures(&self) -> &[ImagePtr] {
        &self.textures
    }
    pub fn grounded(&self) -> bool {
        self.fb.is_some()
    }
    pub fn has_parts(&self) -> bool {
        self.soft.is_some()
    }
    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn talking(&self) -> bool {
        self.talk_left > 0.
    }
    pub fn touching(&self) -> bool {
        self.soft.as_ref().is_some_and(|s| s.held().is_some())
    }
    pub fn touch_reaction_smile(&self) -> f64 {
        self.react_smile
    }
    pub fn reacting(&self) -> bool {
        !self.react_faces.is_empty()
    }
    pub fn set_brow_style(&mut self, s: BrowStyle) {
        self.brow_style = s;
    }
    pub fn meshes(&self) -> Vec<MeshView<'_>> {
        self.layers.iter().map(|l| MeshView { def: &l.def, rest: &l.rest, out: &l.out, shown: self.shown(l) }).collect()
    }

    fn add_texture(&mut self, img: &Option<ImagePtr>) -> i32 {
        match img {
            Some(i) if !i.empty() => {
                self.textures.push(i.clone());
                self.textures.len() as i32 - 1
            }
            _ => -1,
        }
    }
    fn layer_index(&self, id: &str) -> i32 {
        self.layers.iter().position(|l| l.def.id == id).map_or(-1, |i| i as i32)
    }

    /// `images` follow `model.layers`; keyforms are optional. A failure
    /// keeps the previous character.
    pub fn load(&mut self, model: ModelDef, images: &[LayerImages], keyforms: Option<Arc<Keyforms>>) -> Result<()> {
        if images.len() != model.layers.len() {
            bail!("LivLiv: images do not match the layers");
        }
        let mut texels = 0f64;
        let mut check = |i: &Option<ImagePtr>| -> Result<()> {
            let Some(i) = i else { return Ok(()) };
            texels += f64::from(i.w) * f64::from(i.h);
            if i.w > limits::TEXTURE || i.h > limits::TEXTURE || texels > limits::TEXELS {
                bail!("LivLiv: this model's images are too large");
            }
            Ok(())
        };
        for i in images {
            if i.main.as_ref().is_none_or(|m| m.empty()) {
                bail!("LivLiv: a layer has no image");
            }
            check(&i.main)?;
            check(&i.mask)?;
            check(&i.talk)?;
            check(&i.brow)?;
            for f in &i.frames {
                check(f)?;
            }
        }
        let mut n = Puppet {
            physics_scale: self.physics_scale,
            hidden: self.hidden.clone(),
            parts_seed: self.parts_seed,
            touch_reaction: self.touch_reaction.clone(),
            time: self.time,
            fb_idle: self.fb_idle,
            m: model,
            ..Puppet::default()
        };
        let main = |i: usize| images[i].main.as_ref().expect("checked above");
        let a = n.m.anchors.clone();
        let fw = a.face[2] - a.face[0];
        let mut low = -INF;
        let mut body_index = None;
        for (i, l) in n.m.layers.iter().enumerate() {
            if matches!(l.group, Group::HairBack | Group::HairSide | Group::HairInner) && l.rigid.is_none() {
                low = low.max(l.y + l.h);
            }
            if body_index.is_none() && l.id == "body" {
                body_index = Some(i);
            }
        }
        n.sway_bottom = (if a.body.is_some() { a.hair_bottom_y.unwrap_or(a.bottom_y) } else { a.bottom_y }).min(if low > -INF { low } else { a.bottom_y });
        if let Some(b) = body_index {
            n.body_cover = body_cover_of(main(b), &n.m.layers[b], n.m.canvas_w, n.m.canvas_h, fw);
        }
        n.build_hang(images);
        for d in &n.m.rig.chains {
            n.chains.push(Chain::new(d));
            n.chain_defs.push(d.clone());
        }
        // The mouth picture kinds and how far the jaw drops for each.
        let mouth = n.m.layers.iter().find(|l| l.role == "mouth").cloned();
        const KINDS: [&str; 3] = ["closed", "half", "open"];
        let c = mouth.as_ref().filter(|m| !m.frames.is_empty()).map_or(3, |m| m.frames.len());
        for i in 0..c {
            let v = mouth.as_ref().and_then(|m| m.visemes.get(i)).filter(|v| !v.is_empty());
            n.frame_kind.push(v.cloned().unwrap_or_else(|| KINDS.get(i).copied().unwrap_or("").into()));
        }
        let mut any_jaw = false;
        for k in &n.frame_kind {
            let j = match a.jaw {
                Some(jaw) if k != "closed" && (k != "half" || jaw.open > 0.) => jaw.of(k),
                _ => 0.,
            };
            n.frame_jaw.push(j);
            any_jaw |= j > 0.;
        }
        let proc = n.m.rig.jaw.unwrap_or(PROC_JAW);
        if a.jaw.is_some() && proc > 0. && !any_jaw {
            for (i, k) in n.frame_kind.iter().enumerate() {
                n.frame_jaw[i] = proc
                    * (a.face[3] - a.face[1])
                    * match k.as_str() {
                        "half" => 0.45,
                        "open" => 1.,
                        "round" => 0.7,
                        "wide" => 0.35,
                        _ => 0.,
                    };
            }
        }
        for (i, k) in n.frame_kind.iter().enumerate() {
            match k.as_str() {
                "round" => n.vis_round = i as i32,
                "wide" => n.vis_wide = i as i32,
                "shut" => n.vis_shut = i as i32,
                _ => {}
            }
        }

        let fi = n.m.layers.iter().position(|l| l.group == Group::HairFront);
        n.bangs_depth = fi.map_or(0., |f| n.m.layers[f].depth);
        for i in 0..n.m.layers.len() {
            let l = &n.m.layers[i];
            let over = fi.is_some() && (l.id == "brows" || l.role == "expr_brows" || !l.brow_tex.is_empty());
            let bangs = if over { fi.map(|f| (main(f).clone(), n.m.layers[f].clone())) } else { None };
            n.build_layer(i, &images[i], bangs.as_ref().map(|b| (&*b.0, &b.1)));
        }
        let mut most = -1f64;
        for (i, l) in n.layers.iter().enumerate() {
            let d = &l.def;
            if d.group == Group::HairFront && d.w * d.h > most {
                most = d.w * d.h;
                n.bangs = i as i32;
            }
        }
        if n.bangs >= 0 {
            let s = Some(shine_image(main(n.bangs as usize)));
            n.layers[n.bangs as usize].shine = n.add_texture(&s);
        }
        n.tuning = n.m.tuning;
        n.build_soft();

        // How far each iris can move towards the nose.
        if a.eyes.len() >= 2 {
            let mid = a.eyes.iter().map(|b| (b[0] + b[2]) / 2.).sum::<f64>() / a.eyes.len() as f64;
            for i in 0..n.m.layers.len() {
                let li = &n.m.layers[i];
                let s = if li.role_starts("iris_") { side_of(&li.role) } else { -1 };
                let j = if li.clip.is_empty() { -1 } else { n.layer_index(&li.clip) };
                if s < 0 || li.range.is_none() || j < 0 || n.nasal[s as usize].is_some() {
                    continue;
                }
                let Some(mask) = &images[j as usize].mask else { continue };
                n.nasal[s as usize] = nasal_room(main(i), li, mask, &n.m.layers[j as usize], if mid > li.x + li.w / 2. { 1. } else { -1. });
            }
        }
        for s in SIDES {
            if let Some(iris) = n.layers.iter().position(|l| l.def.role_is("iris_", s)) {
                for l in &mut n.layers {
                    if l.def.role_is("shine_", s) {
                        l.iris_ref = iris as i32;
                    }
                }
            }
        }
        // The area of a smile picture where only the eyes switch.
        let boxes: Vec<(LayerDef,)> = n.layers.iter().map(|l| (l.def.clone(),)).collect();
        for p in &mut n.layers {
            let d = &p.def;
            if d.role != "expr" || (!d.param.is_empty() && d.param != "smile") {
                continue;
            }
            let mut any = false;
            for k in 0..2 {
                let (mut x0, mut y0, mut x1, mut y1) = (INF, INF, -INF, -INF);
                for (e,) in &boxes {
                    let s = SIDES[k];
                    if !e.role_is("eye_", s) && !e.role_is("lid_", s) && !e.role_is("iris_", s) && !e.role_is("shine_", s) {
                        continue;
                    }
                    x0 = x0.min(e.x);
                    y0 = y0.min(e.y);
                    x1 = x1.max(e.x + e.w);
                    y1 = y1.max(e.y + e.h);
                }
                let z = &mut p.eye_zone[4 * k..4 * k + 4];
                if !(x1 > x0 && y1 > y0) {
                    z.copy_from_slice(&[-9., -9., 1., 1.]);
                    continue;
                }
                let g = 1. + smile_eyes::MARGIN;
                z[0] = (((x0 + x1) / 2. - d.x) / d.w) as f32;
                z[1] = (((y0 + y1) / 2. - d.y) / d.h) as f32;
                z[2] = ((x1 - x0) / 2. * g / d.w) as f32;
                z[3] = ((y1 - y0) / 2. * g / d.h) as f32;
                any = true;
            }
            p.has_eye_zone = any;
        }
        if lid_curve_fits(&n.m) {
            for s in SIDES {
                let Some(i) = n.m.layers.iter().position(|l| l.role_is("lid_", s)) else { continue };
                let Some(line) = closed_lash_line(main(i), &n.m.layers[i]) else { continue };
                n.lid_curve_active = true;
                for l in &mut n.layers {
                    if !l.def.role_is("eye_", s) && !l.def.role_is("iris_", s) && !l.def.role_is("shine_", s) {
                        continue;
                    }
                    l.piv_y = (0..l.rest.len() / 2).map(|k| line.at(f64::from(l.rest[2 * k])) as f32).collect();
                    l.piv_c = line.at(l.def.x + l.def.w / 2.);
                }
            }
        }
        n.brow_style = n.m.brow_style;
        n.toggles = ToggleStore::new(&n.m.toggles);
        n.mouth_w = vec![0.; n.frame_kind.len()];
        n.mouth_w[0] = 1.;
        if let Some(b) = &a.body {
            n.fb = Some(full_body_of(a.face, b, a.frame, n.m.canvas_w, n.m.canvas_h));
        }
        n.has_split_skirt = n.fb.is_some() && n.layers.iter().any(|l| l.def.role == "skirt");
        n.cut_bottom = n.fb.is_none() && a.bottom_y >= n.m.canvas_h - 4.;
        n.reset_physics();
        n.kf_file = keyforms;
        if n.kf_file.is_some() {
            n.prepare_keyforms();
        }
        *self = n;
        Ok(())
    }

    fn build_hang(&mut self, images: &[LayerImages]) {
        let cell = self.m.lattice();
        let box_of = |l: &LayerDef| {
            [(l.x / cell).floor() as i32, (l.y / cell).floor() as i32, ((l.x + l.w) / cell).ceil() as i32, ((l.y + l.h) / cell).ceil() as i32]
        };
        let (mut ox, mut oy, mut ex, mut ey) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        let mut hair = vec![];
        for (i, l) in self.m.layers.iter().enumerate() {
            if !l.group.is_hair() || l.rigid.is_some() {
                continue;
            }
            hair.push(i);
            let b = box_of(l);
            ox = ox.min(b[0]);
            oy = oy.min(b[1]);
            ex = ex.max(b[2]);
            ey = ey.max(b[3]);
        }
        if hair.is_empty() {
            return;
        }
        let (w, h) = (ex - ox, ey - oy);
        let mut cells = vec![0u8; w as usize * h as usize];
        for i in hair {
            let l = &self.m.layers[i];
            let b = box_of(l);
            let (cols, rows) = (b[2] - b[0], b[3] - b[1]);
            let mut im: Vec<&super::Image> = vec![images[i].main.as_deref().expect("checked")];
            im.extend(images[i].frames.iter().flatten().map(|f| &**f));
            let occ = alpha_grid(&im, cols, rows, (l.x - f64::from(b[0]) * cell) / cell, (l.y - f64::from(b[1]) * cell) / cell, l.w / cell, l.h / cell);
            for r in 0..rows {
                for c in 0..cols {
                    if occ[(r * cols + c) as usize] != 0 {
                        cells[((b[1] - oy + r) * w + b[0] - ox + c) as usize] = 1;
                    }
                }
            }
        }
        let face = (self.m.anchors.face[2] - self.m.anchors.face[0]).max(0.).min(self.m.canvas_w);
        let r = hanging_cells(&cells, w, h, (self.m.anchors.neck_y / cell).floor() as i32 - oy, clampd(js_round(0.12 * face / cell), 1., 64.) as i32);
        self.hair_hang = Some(Hang { ox, oy, w, h, r });
    }

    fn build_layer(&mut self, index: usize, im: &LayerImages, bangs: Option<(&super::Image, &LayerDef)>) {
        let l = self.m.layers[index].clone();
        let a = &self.m.anchors;
        let brow_layer = self.m.layers.iter().any(|x| x.id == "brows");
        let cell = self.m.lattice();
        let gx0 = (l.x / cell).floor() as i32;
        let gy0 = (l.y / cell).floor() as i32;
        let cols = ((l.x + l.w) / cell).ceil() as i32 - gx0;
        let rows = ((l.y + l.h) / cell).ceil() as i32 - gy0;
        let main = im.main.as_deref().expect("checked");
        let mut pics: Vec<&super::Image> = vec![main];
        pics.extend(im.frames.iter().flatten().map(|f| &**f));
        let occ = alpha_grid(&pics, cols, rows, (l.x - f64::from(gx0) * cell) / cell, (l.y - f64::from(gy0) * cell) / cell, l.w / cell, l.h / cell);
        let mut g = Layer { tex: -1, mask: -1, talk: -1, brow_tex: -1, shine: -1, iris_ref: -1, ..Layer::default() };
        let mut vid = vec![-1i32; (cols as usize + 1) * (rows as usize + 1)];
        let mut vert = |g: &mut Layer, c: i32, r: i32| -> u32 {
            let v = &mut vid[r as usize * (cols as usize + 1) + c as usize];
            if *v < 0 {
                *v = (g.rest.len() / 2) as i32;
                let (x, y) = (f64::from(gx0 + c) * cell, f64::from(gy0 + r) * cell);
                g.rest.extend([x as f32, y as f32]);
                g.uv.extend([((x - l.x) / l.w) as f32, ((y - l.y) / l.h) as f32]);
            }
            *v as u32
        };
        for r in 0..rows {
            for c in 0..cols {
                if occ[(r * cols + c) as usize] == 0 {
                    continue;
                }
                let (p, b, d, e) = (vert(&mut g, c, r), vert(&mut g, c + 1, r), vert(&mut g, c, r + 1), vert(&mut g, c + 1, r + 1));
                g.tri.extend([p, b, d, b, e, d]);
            }
        }
        let n = g.rest.len() / 2;
        g.out = g.rest.clone();
        for v in [&mut g.w_head, &mut g.w_phys1, &mut g.w_phys2, &mut g.w_front, &mut g.w_sway, &mut g.dep, &mut g.w_brow, &mut g.brow_u, &mut g.w_jaw] {
            *v = vec![0.; n];
        }
        g.brow_side = vec![-1; n];
        g.brow_cap = vec![f32::INFINITY; n];
        if !self.body_cover.a.is_empty() && l.group.is_hair() {
            g.w_hold = vec![0.; n];
        }
        if l.group == Group::Body {
            g.w_neck = vec![0.; n];
            if self.m.rig.neck_twist.is_some_and(|t| t > 0.) {
                g.w_twist = vec![0.; n];
            }
        }
        if let Some((bi, bd)) = bangs {
            if l.id == "brows" || l.role == "expr_brows" {
                g.fol = cover_at(main, &l, bi, bd, &g.rest, cell);
            }
            if let Some(brow) = &im.brow {
                g.fol_b = cover_at(brow, &l, bi, bd, &g.rest, cell);
                g.out_b = g.rest.clone();
            }
        }
        let has_alt = !g.fol.is_empty() || !g.fol_b.is_empty();
        if has_alt {
            g.alt = vec![0.; 5 * n];
        }
        let fw = a.face[2] - a.face[0];
        let fh = a.face[3] - a.face[1];
        let hair_top = a.neck_y - 0.1 * a.ry;
        let hair_len = 1f64.max((if a.body.is_some() { a.hair_bottom_y.unwrap_or(a.bottom_y) } else { a.bottom_y }) - hair_top);
        let sway_top = a.neck_y + 0.5 * a.ry;
        let sway_len = self.sway_bottom - sway_top;
        let jaw_moves = self.frame_jaw.iter().any(|&j| j > 0.);
        let rest = g.rest.clone();
        for i in 0..n {
            let (x, y) = (f64::from(rest[2 * i]), f64::from(rest[2 * i + 1]));
            let rr = ((x - a.cx) / a.rx).hypot((y - a.cy) / a.ry);
            g.dep[i] = (match l.group {
                Group::Head => l.depth,
                Group::HairFront => l.depth * smooth(l.fall_end.unwrap_or(1.), l.fall.unwrap_or(0.55), rr),
                _ => l.depth * smooth(l.fall_end.unwrap_or(1.), if l.fall_end.is_some() { l.fall.unwrap_or(0.7) } else { 0.7 }, rr),
            }) as f32;
            let long_head = 1. - smooth(a.neck_y + 0.05 * a.ry, a.neck_y + 1.1 * a.ry, y);
            let tl = clamp01((y - hair_top) / hair_len);
            let lp1 = smooth(0., 0.55, tl);
            let lp2 = smooth(0.25, 1., tl).powf(1.3);
            let f = smooth(0.95, 0.7, rr) * (1. - smooth(a.neck_y - 0.2 * a.ry, a.neck_y + 0.3 * a.ry, y));
            let tb = smooth(a.hair_root_y + 0.25 * a.ry, a.cy + 0.7 * a.ry, y);
            if l.group == Group::Head {
                g.w_head[i] = 1.;
            } else if l.group != Group::Body {
                g.w_head[i] = (f + (1. - f) * long_head) as f32;
                g.w_phys1[i] = (f * tb + (1. - f) * lp1) as f32;
                g.w_phys2[i] = (f * tb * tb + (1. - f) * lp2) as f32;
                g.w_front[i] = f as f32;
                if l.group == Group::HairInner {
                    g.w_head[i] = (f64::from(g.w_head[i]) * 0.5) as f32;
                    g.w_phys1[i] = (f64::from(g.w_phys1[i]) * 0.35) as f32;
                    g.w_phys2[i] = (f64::from(g.w_phys2[i]) * 0.35) as f32;
                }
                let cover = self.body_cover.at(x, y);
                if !g.w_hold.is_empty() {
                    g.w_hold[i] = ((1. - f) * cover * smooth(a.neck_y - 0.1 * a.ry, a.neck_y + 0.35 * a.ry, y)) as f32;
                }
                if self.hair_hang.as_ref().is_none_or(|h| h.at(js_round(x / cell) as i32, js_round(y / cell) as i32)) {
                    g.w_sway[i] = sway_weight(y, sway_top, sway_len, f, cover) as f32;
                }
            }
            if has_alt && let Some((_, bd)) = bangs {
                let al = &mut g.alt[5 * i..5 * i + 5];
                al[0] = (bd.depth * smooth(1., bd.fall.unwrap_or(0.55), rr)) as f32;
                al[1] = (f + (1. - f) * long_head) as f32;
                al[2] = (f * tb + (1. - f) * lp1) as f32;
                al[3] = (f * tb * tb + (1. - f) * lp2) as f32;
                al[4] = f as f32;
            }
            let hair_front = l.group == Group::HairSide || l.group == Group::HairFront;
            let vx = 1. - smooth(0.22 * fw, 0.5 * fw, (x - a.cx).abs());
            if let Some(jaw) = a.jaw {
                if (l.id == "face" || l.role == "expr" || hair_front || l.role == "mouth" || l.role == "neck_shadow") && jaw_moves {
                    g.w_jaw[i] = (smooth(jaw.top - 0.02 * a.ry, jaw.chin, y) * if hair_front { 1. - smooth(jaw.chin, jaw.chin + 0.15 * a.ry, y) } else { 1. } * vx) as f32;
                }
                if l.role == "neck_shadow" {
                    let k = 1. - smooth(jaw.chin, jaw.chin + NECK_SHADOW * fh, y);
                    g.w_head[i] = k as f32;
                    g.w_jaw[i] = (f64::from(g.w_jaw[i]) * k) as f32;
                }
            }
            let chin_x = 1. - smooth(CHIN_X0 * fw, CHIN_X1 * fw, (x - a.cx).abs());
            if l.group == Group::Body
                && let Some(jaw) = a.jaw
            {
                let w = (1. - smooth(jaw.chin, jaw.chin + CHIN_NECK * fh, y)) * chin_x;
                if w > 0. {
                    g.w_head[i] = w as f32;
                    if jaw_moves {
                        g.w_jaw[i] = (smooth(jaw.top - 0.02 * a.ry, jaw.chin, y) * vx * w) as f32;
                    }
                }
            }
            if !g.w_neck.is_empty() {
                g.w_neck[i] = 0f64.max(
                    NECK_FOLLOW * (1. - smooth(a.neck_y, a.neck_y + NECK_FOLLOW_Y * fh, y)) * (1. - smooth(NECK_X0 * fw, NECK_X1 * fw, (x - a.cx).abs())) - f64::from(g.w_head[i]),
                ) as f32;
            }
            if !g.w_twist.is_empty() {
                let cy = a.jaw.map_or(a.neck_y, |j| j.chin);
                let twist = self.m.rig.neck_twist.unwrap_or(0.);
                g.w_twist[i] = 0f64.max(twist * (1. - smooth(cy, cy + self.m.rig.neck_reach * fh, y)) * chin_x - f64::from(g.w_head[i])) as f32;
            }
            if a.has_brows && l.group == Group::Head && !l.role_starts("iris_") && (!brow_layer || l.id == "brows") {
                for (s, b) in a.brows.iter().enumerate() {
                    let (Some(b), Some(Some(bl))) = (b, a.brow_lines.get(s)) else { continue };
                    let w = brow_weight(b, bl, x, y);
                    if w > f64::from(g.w_brow[i]) {
                        g.w_brow[i] = w as f32;
                        g.brow_side[i] = s as i8;
                        g.brow_cap[i] = if bl.cap.is_empty() { f32::INFINITY } else { interp(&bl.x, &bl.cap, x) as f32 };
                        let u = clamp01((x - b[0]) / 1e-3f64.max(b[2] - b[0]));
                        g.brow_u[i] = (if (b[0] + b[2]) * 0.5 < a.cx { 1. - u } else { u }) as f32;
                    }
                }
            }
        }
        if !l.bones.is_empty() {
            g.skin = self.skin_of(&l.bones, &rest);
        }
        let reaching = l.bones.iter().all(|id| self.chain_defs.iter().find(|c| &c.id == id).is_some_and(|c| c.reach.is_some()));
        if (g.skin.is_some() && !reaching) || l.rigid.is_some() {
            g.w_phys1.fill(0.);
            g.w_phys2.fill(0.);
        }
        if has_alt
            && let Some((_, bd)) = bangs
            && !bd.bones.is_empty()
        {
            g.alt_skin = self.skin_of(&bd.bones, &rest);
            if g.alt_skin.is_some() {
                for i in 0..n {
                    g.alt[5 * i + 2] = 0.;
                    g.alt[5 * i + 3] = 0.;
                }
            }
        }
        g.tex = self.add_texture(&im.main);
        for f in &im.frames {
            let t = self.add_texture(f);
            g.frames.push(t);
        }
        g.mask = self.add_texture(&im.mask);
        g.talk = self.add_texture(&im.talk);
        g.brow_tex = self.add_texture(&im.brow);
        g.def = l;
        self.layers.push(g);
    }

    fn skin_of(&self, ids: &[String], rest: &[f32]) -> Option<Skin> {
        let cs: Vec<usize> = ids.iter().filter_map(|id| self.chain_defs.iter().position(|c| &c.id == id)).collect();
        let pts: Vec<[f64; 2]> = rest.chunks_exact(2).map(|p| [f64::from(p[0]), f64::from(p[1])]).collect();
        Skin::bind(&self.chains, &self.chain_defs, &cs, &pts)
    }

    fn build_soft(&mut self) {
        if self.m.rig.parts.is_empty() {
            return;
        }
        let cell = self.m.lattice();
        let box_of = |l: &LayerDef| {
            [(l.x / cell).floor() * cell, (l.y / cell).floor() * cell, ((l.x + l.w) / cell).ceil() * cell, ((l.y + l.h) / cell).ceil() * cell]
        };
        let (mut vertices, mut work) = (0f64, 0f64);
        let mut runs = vec![];
        let parts = self.m.rig.parts.clone();
        for p in parts {
            let r = SoftRun::new(p.clone());
            let b = r.field.bbox;
            let mut v = 0.;
            for l in &self.m.layers {
                let lb = box_of(l);
                let (x0, y0, x1, y1) = (b[0].max(lb[0]), b[1].max(lb[1]), b[2].min(lb[2]), b[3].min(lb[3]));
                if x1 < x0 || y1 < y0 {
                    continue;
                }
                v += ((x1 / cell).floor() - (x0 / cell).ceil() + 1.) * ((y1 / cell).floor() - (y0 / cell).ceil() + 1.);
            }
            if vertices + v > limits::PART_VERTICES || work + v * (r.field.cost + 1.) > limits::PART_WORK {
                self.m.warnings.push(format!("part {} is not played: its field is too large", p.id));
                continue;
            }
            vertices += v;
            work += v * (r.field.cost + 1.);
            runs.push(r);
        }
        if runs.is_empty() {
            return;
        }
        let a = &self.m.anchors;
        let mid_x = if a.eyes.len() >= 2 { a.eyes.iter().map(|e| (e[0] + e[2]) / 2.).sum::<f64>() / a.eyes.len() as f64 } else { (a.face[0] + a.face[2]) / 2. };
        let seed = self.parts_seed.unwrap_or_else(random_seed);
        self.react_random = Random::new(if self.parts_seed.is_some() { seed ^ REACT_SEED } else { random_seed() });
        let soft = SoftRig::new(runs, a.cx, mid_x, self.time, seed);
        let mut steep: BTreeMap<usize, f64> = BTreeMap::new();
        let mut ways: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
        for l in &mut self.layers {
            for (k, r) in soft.runs.iter().enumerate() {
                let lb = box_of(&l.def);
                let b = r.field.bbox;
                if b[0] > lb[2] || b[2] < lb[0] || b[1] > lb[3] || b[3] < lb[1] || r.def.avoid.contains(&(l.def.group as u8)) {
                    continue;
                }
                let mut s = InPart { k, ..InPart::default() };
                let mut w = vec![0f32; l.rest.len() / 2];
                for i in 0..w.len() {
                    let (x, y) = (f64::from(l.rest[2 * i]), f64::from(l.rest[2 * i + 1]));
                    if x < b[0] || x > b[2] || y < b[1] || y > b[3] {
                        continue;
                    }
                    let q = r.at(x, y);
                    if q > 1e-3 {
                        s.i.push(i as i32);
                        vertex_data(r, x, y, q, &mut s.d);
                        w[i] = q as f32;
                    }
                }
                if s.i.is_empty() {
                    continue;
                }
                if r.is_cheek() {
                    pull_slopes(&l.rest, &l.tri, &w, steep.entry(k).or_insert(0.), ways.entry(k).or_default());
                }
                l.in_parts.push(s);
            }
        }
        let mut soft = soft;
        let cap = |s: f64| if s > 0. { FOLD_SHARE / s } else { INF };
        for (k, s) in steep {
            let r = &mut soft.runs[k];
            r.cap = cap(s);
            for w in &ways[&k] {
                r.caps.push(cap(*w));
            }
        }
        self.soft = Some(soft);
    }

    fn prepare_keyforms(&mut self) {
        let kf = self.kf_file.clone().expect("keyforms");
        let save = (self.params, self.body_yaw, self.body_roll, self.smile_shown, self.mouth_w.clone(), self.chain_front, self.chain_back, self.chain_side, self.fx);
        for key in &kf.keys {
            self.params = Params::default();
            if key.param == 0 {
                self.params.angle_x = key.value;
            } else if key.param == 1 {
                self.params.angle_y = key.value;
            }
            self.body_yaw = self.params.angle_x * self.m.rig.body_yaw * self.tuning.turn;
            self.body_roll = 0.;
            self.chain_front = SpringPair::default();
            self.chain_back = SpringPair::default();
            self.chain_side = SpringPair::default();
            self.mouth_w.fill(0.);
            self.mouth_w[0] = 1.;
            self.smile_shown = 0.;
            self.fx = Effects::default();
            self.kf_off = true;
            self.deform(None);
            self.kf_off = false;
            self.fx = save.8;
            let same = |g: &str| key.same.iter().any(|s| s == g);
            for l in &mut self.layers {
                let g: String = if key.fields.contains_key(&l.def.id) {
                    l.def.id.clone()
                } else if l.def.group == Group::Head {
                    "head".into()
                } else if l.def.group.is_hair() {
                    "hair".into()
                } else if key.fields.contains_key("torso") || same("torso") {
                    "torso".into()
                } else {
                    l.def.id.clone()
                };
                let mut it = key.fields.get(&g);
                if it.is_none() && same(&g) {
                    it = key.fields.get("head");
                }
                l.kf.push(vec![]);
                let Some(field) = it else { continue };
                let mk = kf.mask.get(&g);
                let mut d = vec![0f32; l.rest.len()];
                for i in (0..d.len()).step_by(2) {
                    let (rx, ry) = (f64::from(l.rest[i]), f64::from(l.rest[i + 1]));
                    let s = kf.sample(field, rx, ry);
                    let w = mk.map_or(1., |m| kf.sample_mask(m, rx, ry));
                    d[i] = ((rx + s[0] - f64::from(l.out[i])) * w) as f32;
                    d[i + 1] = ((ry + s[1] - f64::from(l.out[i + 1])) * w) as f32;
                }
                *l.kf.last_mut().expect("pushed") = d;
            }
            let nod = key.param == 1;
            let t = self.tuning;
            self.keys.push(KeyRef { param: key.param, value: key.value, scale: t.turn * if nod { t.nod } else { 1. } / (kf.turn * if nod { kf.nod } else { 1. }) });
        }
        (self.params, self.body_yaw, self.body_roll, self.smile_shown, self.mouth_w, self.chain_front, self.chain_back, self.chain_side) =
            (save.0, save.1, save.2, save.3, save.4, save.5, save.6, save.7);
        self.kf_pair.clear();
        if kf.hermite {
            for k in &self.keys {
                let mut j = -1;
                if k.param != 2 {
                    if let Some(o) = self.keys.iter().position(|o| o.param == k.param && o.value == -k.value) {
                        j = o as i32;
                    }
                }
                self.kf_pair.push(j);
            }
        }
        self.pv.set(FbPose::default());
    }

    /// Call after changing turn, nod or fringe (re-measures the keyforms).
    pub fn retune(&mut self) {
        if self.kf_file.is_none() {
            return;
        }
        // Measure with springs and parts at rest only.
        let keep = (
            self.chains.clone(),
            self.chain_front,
            self.chain_back,
            self.chain_side,
            self.hair_field,
            self.jelly,
            self.last_head,
            self.drive,
            self.body_yaw,
            self.body_roll,
            self.crouch,
            self.dip,
            self.fbm,
            self.sway,
            self.lash,
            self.react_faces.clone(),
            self.press_n,
            self.react_smile,
        );
        let soft = self.soft.take();
        self.reset_physics();
        self.keys.clear();
        self.kf_pair.clear();
        for l in &mut self.layers {
            l.kf.clear();
        }
        self.prepare_keyforms();
        (
            self.chains,
            self.chain_front,
            self.chain_back,
            self.chain_side,
            self.hair_field,
            self.jelly,
            self.last_head,
            self.drive,
            self.body_yaw,
            self.body_roll,
            self.crouch,
            self.dip,
            self.fbm,
            self.sway,
            self.lash,
            self.react_faces,
            self.press_n,
            self.react_smile,
        ) = keep;
        self.soft = soft;
        self.pv.set(FbPose::default());
    }

    pub fn reset_physics(&mut self) {
        for c in &mut self.chains {
            c.reset();
        }
        self.chain_front = SpringPair::default();
        self.chain_back = SpringPair::default();
        self.chain_side = SpringPair::default();
        self.hair_field = HairField::default();
        self.jelly = [EyeJelly::default(); 2];
        self.last_head = [0.; 2];
        self.drive.started = false;
        self.sway = Sway::default();
        self.body_yaw = 0.;
        self.body_roll = 0.;
        self.fbm = Fbm::default();
        self.crouch = 0.;
        self.dip = 0.;
        self.pv.set(FbPose::default());
        if let Some(s) = &mut self.soft {
            s.reset();
        }
        self.react_faces.clear();
        self.press_n = 0;
        self.react_smile = 0.;
        self.lash = LashSpring { prev_l: self.drawn_open(self.params.eye_l_open), prev_r: self.drawn_open(self.params.eye_r_open), ..LashSpring::default() };
    }

    // ------------------------------------------------------------ shaping
    fn drawn_open(&self, open: f64) -> f64 {
        if self.m.open_shut {
            if open < OPEN_SHUT_BELOW { 0. } else { 1. }
        } else {
            open
        }
    }
    fn head_trig(&self) -> Trig {
        let c = self.trig.get();
        let r = &self.m.rig;
        let (tt, nd) = (self.tuning.turn, self.tuning.nod);
        let p = &self.params;
        if c.ax != p.angle_x || c.ay != p.angle_y || c.az != p.angle_z || c.t != tt || c.n != nd {
            let py = p.angle_y / 30.;
            let yaw = p.angle_x / 30. * r.yaw * tt;
            let pitch = py * (1. - r.pitch_ease * py * py) * r.pitch * tt * nd;
            let roll = p.angle_z * PI / 180. * r.roll * tt;
            let c = Trig { ax: p.angle_x, ay: p.angle_y, az: p.angle_z, t: tt, n: nd, cy: yaw.cos(), sy: yaw.sin(), cp: pitch.cos(), sp: pitch.sin(), cr: roll.cos(), sr: roll.sin() };
            self.trig.set(c);
            return c;
        }
        c
    }
    fn head_xform(&self, x: f64, y: f64, depth: f64) -> Vec2 {
        let a = &self.m.anchors;
        let r = &self.m.rig;
        let (u, v) = ((x - a.cx) / a.rx, (y - a.cy) / a.ry);
        let q = r.bulge_shape;
        let e = &r.bulge_extent;
        let mut ex = if e.is_empty() { 1. } else { e[0] };
        if e.len() > 3 && v > 0. {
            let t = (v / (e[2] * if e.len() > 4 { e[4] } else { 1. })).min(1.);
            ex += (e[3] - e[0]) * t * t * (3. - 2. * t);
        }
        let bu = if e.is_empty() { u } else { u / ex };
        let bv = if e.is_empty() { v } else { v / if v < 0. { e[1] } else { e[2] } };
        let bulge = r.bulge * 0f64.max(if q == 1. { 1. - bu * bu - bv * bv } else { 1. - (bu * bu + bv * bv).powf(q) });
        let relief = self.fx.relief;
        let c = self.head_trig();
        let z = bulge + depth + if relief > 0. && c.sy.hypot(c.sp) > 1e-4 { facial_relief_z(u, v, relief, c.sy) } else { 0. };
        let z2 = -u * c.sy + z * c.cy;
        let mut u2 = u * c.cy + z * c.sy;
        let mut v2 = v * c.cp - z2 * c.sp;
        if relief > 0. && c.sy.abs() > 1e-4 {
            let jaw = smooth(0.56, 0.94, u.abs()).max(smooth(0.18, 0.62, v)) * (1. - smooth(0.95, 1.25, u.hypot(v)));
            if jaw > 0. {
                let s = 1. / 0.88f64.max(1. - 0.16 * jaw * relief * clampd(-u * c.sy, -0.45, 0.45));
                u2 *= s;
                v2 *= 1. + 0.14 * (s - 1.);
            }
        }
        u2 += r.drift[0] * c.sy;
        v2 -= r.drift[1] * c.sp;
        let dx = a.cx + u2 * a.rx - a.cx;
        let dy = a.cy + v2 * a.ry - a.neck_y;
        [a.cx + dx * c.cr - dy * c.sr, a.neck_y + dx * c.sr + dy * c.cr]
    }
    fn fb(&self) -> &FullBody {
        self.fb.as_ref().expect("full body")
    }
    fn fb_waist(&self, y: f64) -> f64 {
        let f = self.fb();
        smooth(f.hy + FB_WAIST * f.fw, f.hy - FB_WAIST * f.fw, y)
    }
    fn fb_ankle(&self, y: f64) -> f64 {
        let f = self.fb();
        smooth(f.ankle_y - FB_ANKLE_BAND0 * f.fw, f.ankle_y - FB_ANKLE_BAND1 * f.fw, y)
    }
    fn fb_pose(&self) -> FbPose {
        let mut v = self.pv.get();
        if v.roll == self.body_roll && v.yaw == self.body_yaw && v.cr == self.crouch && v.dp == self.dip && v.mx == self.move_x && v.hs == self.fbm.hs && v.tilt == self.fbm.tilt {
            return v;
        }
        let f = self.fb();
        let lean = self.body_roll * FB_GAIN * PI / 180.;
        let lim = FB_CAM_SWAY * PI / 180.;
        let cam = lim * ((self.move_x * f.uw).atan2(1f64.max(f.ankle_y - self.m.anchors.neck_y)) / lim).tanh();
        v.roll = self.body_roll;
        v.yaw = self.body_yaw;
        v.cr = self.crouch;
        v.dp = self.dip;
        v.mx = self.move_x;
        v.hs = self.fbm.hs;
        v.tilt = self.fbm.tilt;
        v.aw = lean * (1. - FB_ANKLE) - FB_SHOULDER_ANSWER * self.fbm.tilt + self.body_yaw / 30. * 0.042 * self.fx.waist;
        v.aa = lean * FB_ANKLE + cam;
        v.cw = v.aw.cos();
        v.sw = v.aw.sin();
        v.ca = v.aa.cos();
        v.sa = v.aa.sin();
        v.x = self.fbm.hs;
        v.y = -self.crouch * f.uh;
        v.dip = -self.dip * f.uh;
        self.pv.set(v);
        v
    }
    fn breath_amount(&self) -> f64 {
        self.params.breath * self.tuning.breath * self.m.rig.breath * self.m.rig.body_breath
    }
    fn upper_offset(&self, x: f64, y: f64, t: f64, w: f64, v: &FbPose) -> Vec2 {
        let a = &self.m.anchors;
        let f = self.fb();
        let br = self.breath_amount();
        let yaw = self.body_yaw / 30. * FB_GAIN;
        let bw = 1.4 * f.fw;
        let u = clampd((x - a.cx) / bw, -1.6, 1.6);
        let mut dx = (x - a.cx) * 0.01 * br * t;
        let mut dy = -br * 0.024 * a.ry * t.powf(1.3);
        if self.fx.twist > 0. && yaw != 0. && t > 0. {
            let q = full_body_torso_twist(u, t, yaw, bw, a.ry, self.fx.twist);
            dx += q[0];
            dy += q[1];
        } else {
            dx += yaw * bw * 0.16 * t.powf(1.2) * (1. - 0.18 * u * u) + yaw * (x - a.cx) * -0.04 * sign(u) * t;
        }
        if v.aw != 0. && w > 0. {
            let (rx, ry) = (x - f.hx, y - f.hy);
            dx += (rx * (v.cw - 1.) - ry * v.sw) * w;
            dy += (rx * v.sw + ry * (v.cw - 1.)) * w;
        }
        [dx, dy]
    }
    fn body_offset(&self, x: f64, y: f64) -> Vec2 {
        self.body_offset_bust(x, y, true)
    }
    fn body_offset_bust(&self, x: f64, y: f64, bust: bool) -> Vec2 {
        let a = &self.m.anchors;
        let br = self.breath_amount();
        let chest = |o: &mut Vec2| {
            let (Some(c), true) = (a.chest, bust) else { return };
            let (ux, uy) = ((x - c[0]) / c[2], (y - c[1]) / c[3]);
            let w = 1. - smooth(0.2, 1.15, (ux * ux + uy * uy).sqrt());
            if w > 0. {
                o[1] -= br * 0.012 * a.ry * w * 0.4;
            }
        };
        if let Some(f) = &self.fb {
            let t = smooth(f.hy, a.neck_y, y);
            let w = self.fb_waist(y);
            let v = self.fb_pose();
            let mut o = self.upper_offset(x, y, t, w, &v);
            chest(&mut o);
            if v.x != 0. || v.y != 0. {
                let wl = clamp01((f.ankle_y - y) / (f.ankle_y - f.hy));
                o[0] += v.x * wl;
                o[1] += v.y * wl;
            }
            if v.dip != 0. {
                o[1] += v.dip * w;
            }
            if self.fb_parts {
                self.parts_offset(x, y, &mut o);
            }
            if v.aa != 0. {
                let wa = self.fb_ankle(y);
                if wa > 0. {
                    let (xx, yy) = (x + o[0] - f.ax, y + o[1] - f.ay);
                    let top = f.ankle_y - FB_ANKLE_BAND1 * f.fw;
                    let wl = clamp01((top - y) / 1f64.max(top - f.hy));
                    o[0] += (xx * (v.ca - 1.) - yy * v.sa) * wa;
                    o[1] += (xx * v.sa * wl + yy * (v.ca - 1.)) * wa;
                }
            }
            return o;
        }
        let t = smooth(a.bottom_y, a.neck_y, y);
        let yaw = self.body_yaw / 30.;
        let bw = 1.4 * (a.face[2] - a.face[0]);
        let u = clampd((x - a.cx) / bw, -1.6, 1.6);
        let mut o = [(x - a.cx) * 0.01 * br * t, -br * 0.024 * a.ry * t.powf(1.3)];
        o[0] += yaw * bw * 0.16 * t.powf(1.2) * (1. - 0.18 * u * u) + yaw * (x - a.cx) * (-0.04 - 0.055 * self.fx.twist) * sign(u) * t;
        if self.fx.twist > 0. && yaw != 0. {
            o[1] += shoulder_twist_dy(u, t, yaw, a.ry, self.fx.twist);
        }
        let ang = self.body_roll * PI / 180. * t;
        if ang != 0. {
            let rx = x - a.cx;
            let ry = y - (a.bottom_y + 0.4 * (a.bottom_y - a.neck_y));
            let (c, s) = (ang.cos(), ang.sin());
            o[0] += rx * (c - 1.) - ry * s;
            o[1] += rx * s + ry * (c - 1.);
        }
        chest(&mut o);
        o
    }
    fn parts_offset(&self, x: f64, y: f64, o: &mut Vec2) {
        let b = self.m.anchors.body.as_ref().expect("full body");
        let f = self.fb();
        let fw = f.fw;
        if self.fbm.tilt != 0. {
            o[1] += self.fbm.tan_tilt
                * (x - f.hx)
                * if y < f.hy { smooth(f.hy - 1.3 * fw, f.hy - 0.2 * fw, y) } else { clamp01((f.ankle_y - y) / 1f64.max(f.ankle_y - f.hy)) };
        }
        if self.fx.hem > 0. {
            if self.fb_hem_mode != Hem::None {
                full_body_hem_wave(
                    x,
                    y,
                    f,
                    b,
                    self.fbm.hem,
                    self.fbm.hem_v,
                    self.fbm.breath,
                    self.body_yaw,
                    self.time,
                    self.physics_scale,
                    self.fx.hem,
                    o,
                    self.fb_hem_mode == Hem::Split,
                    self.fb_skirt_top,
                );
            }
            return;
        }
        let top = f.hy - 0.4 * fw;
        let Some(hem) = b.hem_y else { return };
        if !(y > top) {
            return;
        }
        let g = if y <= hem { clamp01((y - top) / 1f64.max(hem - top)).powf(1.6) } else { 1. - smooth(hem, hem + 0.45 * fw, y) };
        if g > 0. {
            o[0] += (self.fbm.hem + (x - b.hem_x.map_or(f.hx, |h| (h[0] + h[1]) / 2.)) * 0.012 * self.fbm.breath) * g;
        }
    }
    fn chain_root(&self, k: usize, nb: Vec2) -> [f64; 3] {
        let d = &self.chain_defs[k];
        let (rx, ry) = (d.points[0][0], d.points[0][1]);
        if d.to_body {
            let b = self.body_offset(rx, ry);
            let rho = if self.fb.is_some() {
                let v = self.fb_pose();
                v.aw * self.fb_waist(ry) + v.aa * self.fb_ankle(ry)
            } else {
                self.body_roll * PI / 180. * smooth(self.m.anchors.bottom_y, self.m.anchors.neck_y, ry)
            };
            [rx + b[0], ry + b[1], rho]
        } else {
            let h = self.head_xform(rx, ry, d.depth);
            [h[0] + nb[0], h[1] + nb[1], self.params.angle_z * PI / 180. * self.m.rig.roll * self.tuning.turn]
        }
    }

    // ------------------------------------------------------------ expression weights
    fn expr_of(&self, p: &str) -> f64 {
        let mut w = if p == "smile" { self.smile_shown } else { self.expr.get(p).copied().unwrap_or(0.) };
        for f in &self.react_faces {
            if f.id == p && f.shown > w {
                w = f.shown;
            }
        }
        w
    }
    fn expr_alpha(&self, d: &LayerDef) -> f64 {
        patch_alpha(if d.param.is_empty() { self.expr_of("smile") } else { self.expr_of(&d.param) })
    }
    fn eyes_alpha(&self, l: &Layer, a: f64) -> f64 {
        if l.has_eye_zone { smile_eyes_alpha(self.smile_eyes_drawn, a) } else { a }
    }
    fn mood_alpha(&self, d: &LayerDef) -> f64 {
        if d.show.is_none() && d.hide.is_none() && d.toggle.is_empty() && d.toggle_show.is_none() {
            return 1.;
        }
        let sum = |w: &BTreeMap<String, f64>, skip: bool| {
            let (mut a, mut n) = (0., 0);
            for (k, v) in w {
                if !skip || k != "x_toggle" {
                    n += 1;
                    a += v * self.expr_of(k);
                }
            }
            if n != 0 || !skip { clamp01(a) } else { 1. }
        };
        let inv = d.toggle.starts_with('!');
        let mut a = 1.;
        if !d.toggle.is_empty() {
            a = self.toggles.alpha(if inv { &d.toggle[1..] } else { &d.toggle });
            if inv {
                a = 1. - a;
            }
        }
        if let Some(s) = &d.show {
            a *= sum(s, !d.toggle.is_empty());
        }
        if let Some(s) = &d.toggle_show {
            a *= sum(s, false);
        }
        if let Some(h) = &d.hide {
            a *= 1. - sum(h, false);
        }
        a
    }
    fn blush_of(&self, d: &LayerDef) -> f64 {
        d.blush.as_ref().map_or(0., |b| b.iter().map(|(k, v)| v * self.expr_of(k)).sum())
    }
    fn shown(&self, l: &Layer) -> bool {
        let d = &l.def;
        if self.hidden.contains(&d.id) || self.mood_alpha(d) <= 0.01 {
            return false;
        }
        if d.role == "expr" {
            let a = self.expr_alpha(d);
            return a.max(self.eyes_alpha(l, a)) > 0.01;
        }
        if d.role == "expr_brows" {
            return self.expr_alpha(d) > 0.01;
        }
        if d.role_starts("lid_") {
            return 1. - smooth(0.05, 0.35, self.drawn_open(if d.role == "lid_L" { self.params.eye_l_open } else { self.params.eye_r_open })) > 0.01;
        }
        d.role != "blush" || self.blush_of(d) > 0.01
    }

    // ------------------------------------------------------------ one frame
    fn step_body(&mut self, dt: f64) {
        let k = (dt * 5.).min(1.);
        let r = &self.m.rig;
        let ty = self.params.body_x + self.params.angle_x * r.body_yaw * self.tuning.turn;
        let tr = self.params.body_z + self.params.angle_z * r.body_roll * self.tuning.turn;
        self.body_yaw += (ty - self.body_yaw) * k;
        self.body_roll += (tr - self.body_roll) * k;
    }
    fn step_physics(&mut self, dt: f64) {
        let a = self.m.anchors.clone();
        let p = self.params;
        let ht = self.head_xform(a.cx, a.hair_root_y, 0.);
        let inv = 1. / dt.max(1e-4);
        let (vx, vy) = ((ht[0] - self.last_head[0]) * inv, (ht[1] - self.last_head[1]) * inv);
        self.last_head = ht;
        if self.m.rig.hair_drive.is_some() {
            let fp = self.head_xform(a.cx, a.cy, 0.);
            self.drive.update(fp, dt);
        }
        let (dax, day) = (self.drive.ax, self.drive.ay);
        let r = &self.m.rig;
        let lim = a.ry * r.hair_limit;
        let time = self.time;
        let run = |c: &mut SpringPair, k: Spring5, kind: usize, s: f64| {
            let wind = (match kind {
                2 => (time * 1.5 + 0.7).sin() * 1.2,
                0 => (time * 1.9).sin() * 0.6,
                _ => (time * 1.15).sin() * 1.8,
            }) * s
                * r.wind;
            let d = r.hair_drive.map_or(0., |h| h[kind]);
            step_spring2(c, dt, k, &CHAIN_THROW, &Drive { vx, vy, ax: dax, ay: day, drive: d, wind, grav: -p.angle_z * 0.2 * s, scale: s, limit: lim });
        };
        let (sf, sb) = (self.physics_scale * self.tuning.front(), self.physics_scale * self.tuning.back());
        run(&mut self.chain_front, r.hair_front, 0, sf);
        run(&mut self.chain_back, r.hair_back, 1, sb);
        if let Some(side) = r.hair_side {
            run(&mut self.chain_side, side, 2, sf);
        }
        let rig = HairRig { front: r.hair_front, back: r.hair_back, side: r.hair_side, drive: r.hair_drive };
        let input = HairFieldInput {
            dt,
            time,
            angle_x: p.angle_x,
            angle_z: p.angle_z,
            front_gain: self.tuning.front(),
            back_gain: self.tuning.back(),
            wind_scale: r.wind,
            limit: lim,
            physics_scale: self.physics_scale,
            hair_wave: self.fx.hair_wave,
            vx,
            vy,
            ax: dax,
            ay: day,
            full_body: self.fb.is_some(),
        };
        self.hair_field.step(&rig, &input);
        let open = [self.drawn_open(p.eye_l_open), self.drawn_open(p.eye_r_open)];
        step_eye_jelly(&mut self.jelly, dt, open, [p.eye_ball_x, p.eye_ball_y], 40f64.max(a.face[2] - a.face[0]), [vx, vy], self.physics_scale, self.fx.jelly);
        let npx = 0.5 * ht[0] + 0.5 * (a.cx + self.body_offset(a.cx, a.neck_y)[0]);
        let strength = self.physics_scale * self.tuning.back() * self.tuning.sway();
        self.sway.step(npx, dt, strength, a.face[2] - a.face[0]);
    }
    fn step_chains(&mut self, dt: f64) {
        if self.chains.is_empty() || !(dt > 0.) {
            return;
        }
        let nb = self.body_offset(self.m.anchors.cx, self.m.anchors.neck_y);
        let g = self.physics_scale * self.tuning.back();
        for k in 0..self.chains.len() {
            let r = self.chain_root(k, nb);
            let bias: f64 = self.chain_defs[k].bias.iter().map(|(e, w)| w * self.expr_of(e)).sum();
            let root = ChainRoot { x: r[0], y: r[1], rho: r[2], bias, gain: g, wind: self.m.rig.wind, time: self.time };
            let def = &self.chain_defs[k];
            self.chains[k].step(def, &root, dt);
        }
    }
    fn step_fb(&mut self, dt: f64) {
        let f = *self.fb();
        let fw = f.fw;
        let k = self.physics_scale;
        let t = self.time;
        let neck = self.m.anchors.neck_y;
        let v = self.fb_pose();
        let split = self.has_split_skirt && self.fx.hem > 0.;
        let wave = if split { self.fx.hem } else { 0. };
        let slide = self.body_yaw / 30. * FB_GAIN * 1.4 * fw * 0.16;
        let lean = v.aw.sin() * (f.hy - neck);
        let idle = FB_HIP_IDLE * fw * ((t * 2. * PI / 8.6).sin() * 0.75 + (t * 2. * PI / 3.9 + 1.1).sin() * 0.25);
        let target = k * (FB_HIP_SLIDE * slide - FB_HIP_BACK * lean + self.fb_idle * idle);
        let m = &mut self.fbm;
        m.hv += (-FB_HIP_K * (m.hs - target) - FB_HIP_C * m.hv) * dt;
        m.hs += m.hv * dt;
        m.tilt = -FB_HIP_TILT * clampd(m.hs / (FB_HIP_REACH * fw), -1.2, 1.2);
        m.tan_tilt = m.tilt.tan();
        if self.m.anchors.body.as_ref().is_none_or(|b| b.hem_y.is_none()) {
            return;
        }
        let m = &mut self.fbm;
        m.breath = (t * 1.7).sin() * k;
        let leg = (f.ankle_y - f.hy) * v.aa.sin();
        let (push, wind, lim, kk, c, extra);
        if split {
            push = -k * FB_HEM_LAG * (1. + 0.12 * wave) * (m.hs + leg * 0.45 + lean * 0.12 * wave + slide * 0.32 * wave);
            wind = k * FB_HEM_WIND * (1. + 0.10 * wave) * fw * ((t * 1.25).sin() + 0.45 * (t * 2.7 + 0.6).sin());
            lim = FB_HEM_MAX * 0.72 * fw;
            kk = FB_HEM_K * 1.15;
            c = FB_HEM_C * 1.25;
            extra = m.hv * 0.18 * wave;
        } else {
            push = -k * FB_HEM_LAG * (m.hs + leg * 0.6);
            wind = k * FB_HEM_WIND * fw * ((t * 1.3).sin() + 0.5 * (t * 2.9 + 0.6).sin());
            lim = FB_HEM_MAX * fw;
            kk = FB_HEM_K;
            c = FB_HEM_C;
            extra = 0.;
        }
        m.hem_v += (-kk * (m.hem - push - wind) - c * m.hem_v - extra) * dt;
        m.hem = clampd(m.hem + m.hem_v * dt, -lim, lim);
    }
    fn step_mouth(&mut self, dt: f64) {
        let mo = clamp01(self.params.mouth_open);
        let v = clampd(self.params.vowel, -1., 1.);
        let (h, t1, t2) = (MOUTH_HYST, MOUTH_AT0, MOUTH_AT1);
        self.mouth_held += dt;
        let mut a = self.mouth_amp;
        if a == 0 && mo > t1 + h {
            a = if mo > t2 + h { 2 } else { 1 };
        } else if a == 1 && (mo < t1 - h || mo > t2 + h) {
            a = if mo < t1 - h { 0 } else { 2 };
        } else if a == 2 && mo < t2 - h {
            a = if mo < t1 - h { 0 } else { 1 };
        }
        let mut s = self.mouth_shape;
        if s == 0 || (if s < 0 { v > -VOWEL_OUT } else { v < VOWEL_OUT }) {
            s = if v < -VOWEL_IN {
                -1
            } else if v > VOWEL_IN {
                1
            } else {
                0
            };
        }
        let vis = if s < 0 {
            self.vis_round
        } else if s > 0 {
            self.vis_wide
        } else {
            -1
        };
        let mut want = if a > 0 && vis >= 0 { vis } else { a };
        if want == 0 && self.talk_left > 0. && self.vis_shut >= 0 {
            want = self.vis_shut;
        }
        if want == self.mouth_frame {
            self.mouth_amp = a;
            self.mouth_shape = s;
        } else if self.mouth_held >= MOUTH_HOLD {
            self.mouth_frame = want;
            self.mouth_amp = a;
            self.mouth_shape = s;
            self.mouth_held = 0.;
        }
        self.talk_left = if self.mouth_frame > 0 && self.mouth_frame != self.vis_shut { TALK_LATCH } else { (self.talk_left - dt).max(0.) };
        let mf = self.mouth_frame;
        for (i, w) in self.mouth_w.iter_mut().enumerate() {
            *w += ((if i as i32 == mf { 1. } else { 0. }) - *w) * (dt * 28.).min(1.);
        }
    }
    fn frame_ease(&self, i: usize, mo: f64) -> f64 {
        match self.frame_kind[i].as_str() {
            "half" => smooth(MOUTH_AT0, MOUTH_AT1, mo),
            "open" => smooth(MOUTH_AT1, 1., mo),
            _ => smooth(MOUTH_AT0, 1., mo),
        }
    }
    fn step_soft_ears(&mut self, dt: f64, t: f64, gain: f64) {
        let nb = self.body_offset(self.m.anchors.cx, self.m.anchors.neck_y);
        let roll = self.params.angle_z * PI / 180. * self.m.rig.roll * self.tuning.turn;
        let n = self.soft.as_ref().map_or(0, |s| s.runs.len());
        for i in 0..n {
            let s = self.soft.as_ref().expect("soft");
            if !s.runs[i].is_ear() {
                continue;
            }
            let root = s.runs[i].root;
            let h = self.head_xform(root[0], root[1], 0.);
            let input = SoftInput { dt, time: t, gain, root: [h[0] + nb[0], h[1] + nb[1]], roll, ..SoftInput::default() };
            self.soft.as_mut().expect("soft").step_ear(i, &input);
        }
        self.soft.as_mut().expect("soft").settle();
    }
    fn step_shifts(&mut self, dt: f64, t: f64, cheek: f64, mass: f64) {
        let breath = self.breath_amount();
        let n = self.soft.as_ref().map_or(0, |s| s.runs.len());
        for i in 0..n {
            let s = self.soft.as_ref().expect("soft");
            let r = &s.runs[i];
            if r.is_ear() {
                continue;
            }
            let mut w = r.anchor;
            let is_mass = r.is_mass();
            if is_mass {
                let o = self.body_offset_bust(w[0], w[1], false);
                let h: Vec3 = r.def.head;
                w[0] += o[0];
                w[1] += o[1];
                if self.fb.is_none() {
                    let f = self.fit_box(Fit::Frame);
                    w[0] += self.move_x * (f[2] - f[0]);
                    w[1] -= self.move_y * (f[3] - f[1]);
                }
                w[0] += h[0] * self.params.angle_x + h[2] * self.params.angle_z;
                w[1] -= h[1] * self.params.angle_y;
            }
            let input = SoftInput { dt, time: t, gain: if is_mass { mass } else { cheek }, root: w, roll: 0., mouth: self.params.mouth_open, breath };
            self.soft.as_mut().expect("soft").step_shift(i, &input);
        }
    }
    fn reaction_expression(&self, name: &str) -> String {
        if name.is_empty() {
            return String::new();
        }
        if self.m.expressions.iter().any(|e| e.id == name) {
            return name.into();
        }
        if name != "shy" {
            return String::new();
        }
        // The shy expression under its English or Japanese labels.
        let shy = |v: &str| {
            let v = v.trim_matches(' ').to_ascii_lowercase();
            v == "shy" || v == "\u{5bb3}\u{7f9e}" || v == "\u{7167}\u{308c}"
        };
        for e in &self.m.expressions {
            if shy(&e.label) || e.labels.values().any(|l| shy(l)) {
                return e.id.clone();
            }
        }
        String::new()
    }
    fn step_reaction(&mut self, dt: f64, cheek_gain: f64) {
        self.react_smile = 0.;
        let Some(soft) = &self.soft else {
            self.react_faces.clear();
            return;
        };
        if !soft.has_cheeks || !(cheek_gain > 0.) {
            self.react_faces.clear();
            return;
        }
        let held = soft.held().is_some();
        let has = |e: &str| !e.is_empty() && self.m.expressions.iter().any(|x| x.id == e);
        let mut id = String::new();
        let mut on = 0.;
        if let Some(r) = &self.touch_reaction {
            let (dn, up, cancel) = (soft.touch_down_t, soft.touch_up_t, soft.touch_cancel);
            id = if has(&r.hold) && !cancel && (if held { self.time - dn } else { up - dn }) >= r.hold_after {
                r.hold.clone()
            } else if has(&r.many) && self.press_n >= r.many_from {
                r.many.clone()
            } else if has(&r.poke) && self.press_n >= r.poke_from {
                r.poke.clone()
            } else if !self.run_face.is_empty() {
                self.run_face.clone()
            } else {
                self.reaction_expression(&r.expression)
            };
            let other = (self.smile_chosen && id != "smile") || self.expr.iter().any(|(k, v)| *k != id && *v > 0.01);
            if !id.is_empty() && !other && (held || (up >= dn && !cancel && self.time - up < r.tap)) {
                on = clamp01(r.weight) * clamp01(1. - self.away);
            }
        }
        if dt > 0. {
            let pick = !id.is_empty() && on > 0.;
            let faces = &mut self.react_faces;
            if pick && faces.last().is_none_or(|f| f.id != id) {
                let mut s = 0.;
                if let Some(i) = faces.iter().position(|f| f.id == id) {
                    s = faces[i].shown;
                    faces.remove(i);
                }
                faces.push(ReactFace { id: id.clone(), shown: s, going: false });
            }
            let top = if pick { faces.last().map_or(0., |f| f.shown) } else { 0. };
            let now = if pick {
                if on > top { on.min(top + dt / REACT_IN) } else { on.max(top - dt / REACT_OUT) }
            } else {
                0.
            };
            let mut next = vec![];
            let n = faces.len();
            for (i, f) in faces.iter().enumerate() {
                let mut f = f.clone();
                if pick && i + 1 == n {
                    next.push(ReactFace { id: f.id, shown: now, going: false });
                    continue;
                }
                f.going |= !pick || now >= on;
                if f.going {
                    f.shown = (f.shown - dt / REACT_OUT).max(0.);
                }
                if f.shown > 0. {
                    next.push(f);
                }
            }
            *faces = next;
        }
        self.react_smile = if id == "smile" { on } else { 0. };
    }

    pub fn update(&mut self, dt: f64) {
        if self.layers.is_empty() {
            return;
        }
        let dt = if dt >= 0. { dt } else { 0. };
        self.time += dt;
        for i in &PARAM_INFOS {
            let v = (i.field)(&mut self.params);
            if !v.is_finite() {
                *v = 0.;
            }
        }
        self.smile_shown += (self.params.smile - self.smile_shown) * (dt * 7.).min(1.);
        self.toggles.step(dt);
        self.step_mouth(dt);
        self.fx = effects_of(&self.tuning, self.m.profile_id == "mascot", !self.keys.is_empty(), self.physics_scale);
        let (ol, or) = (self.drawn_open(self.params.eye_l_open), self.drawn_open(self.params.eye_r_open));
        self.lash.trigger(dt, ol, or, self.lid_curve_active, self.fx.lash, self.physics_scale);
        let p = &mut self.params;
        p.angle_x = clampd(p.angle_x, -30., 30.);
        p.angle_y = clampd(p.angle_y, -30., 30.);
        p.angle_z = clampd(p.angle_z, -30., 30.);
        let steps = 1.max((dt / (1. / 120.)).ceil() as i32);
        let sub = dt / f64::from(steps);
        self.fb_parts = false;
        let g = parts_gains(&self.tuning);
        let on = self.soft.is_some() && g.on();
        if let Some(s) = &mut self.soft {
            if dt > 0. {
                s.frame(self.time, g.ear);
            }
            if !on {
                s.reset();
            }
        }
        for i in 0..steps {
            let t = self.time - dt + f64::from(i + 1) * sub;
            self.step_body(sub);
            self.step_physics(sub);
            self.step_chains(sub);
            if dt > 0. {
                self.lash.step(sub);
            }
            if on && self.soft.as_ref().is_some_and(|s| s.has_ears) {
                self.step_soft_ears(sub, t, g.ear);
            }
            if self.fb.is_some() {
                self.step_fb(sub);
            }
            if on && self.soft.as_ref().is_some_and(|s| s.has_shifts) {
                self.step_shifts(sub, t, g.cheek, g.mass);
            }
        }
        self.step_reaction(dt, g.cheek);
        let w = self.expr_of("smile");
        step_smile_eyes(&mut self.smile_eyes, &mut self.smile_eyes_on, w, dt);
        self.smile_eyes_drawn = smile_eyes_shown(self.smile_eyes_drawn, self.smile_eyes, w, self.params.smile.max(self.react_smile), dt, self.smile_eyes_w);
        self.smile_eyes_w = w;
        self.deform(Some(&g));
    }

    fn place(&self, c: &PlaceCtx, x: f64, y: f64, wh: f64, dep: f64, w1: f64, w2: f64, f: f64) -> Vec2 {
        let a = &self.m.anchors;
        let b = if wh < 1. { self.body_offset(x, y) } else { [0.; 2] };
        let (mut xx, mut yy) = (x + b[0], y + b[1]);
        if wh > 0. {
            let h = self.head_xform(x, y, dep);
            xx = xx * (1. - wh) + (h[0] + c.neck[0]) * wh;
            yy = yy * (1. - wh) + (h[1] + c.neck[1]) * wh;
        }
        if w1 > 0. || w2 > 0. {
            let mut sd = 0.;
            let h = if c.wave_on {
                let u = (x - a.cx) / 1f64.max(a.rx);
                sd = smooth(SIDE_AT0, SIDE_AT1, u.abs());
                self.hair_field.sample(u, self.time, self.fx.hair_wave, c.s_wave_f, c.s_wave_b, &self.chain_front, c.side_on.then_some(&self.chain_side), &self.chain_back)
            } else {
                if c.side_on {
                    sd = smooth(SIDE_AT0, SIDE_AT1, (x - a.cx).abs() / a.rx);
                }
                let mut h = [0.; 12];
                let mut o = 0;
                for p in [&self.chain_front, &self.chain_side, &self.chain_back] {
                    for k in 0..2 {
                        h[o] = p[k].x;
                        h[o + 1] = p[k].y;
                        o += 2;
                    }
                }
                h
            };
            let (ff, fs, fb) = (f * (1. - sd), f * sd, 1. - f);
            xx += (h[0] * ff + h[4] * fs + h[8] * fb) * w1 + (h[2] * ff + h[6] * fs + h[10] * fb) * w2;
            yy += (h[1] * ff + h[5] * fs + h[9] * fb) * w1 + (h[3] * ff + h[7] * fs + h[11] * fb) * w2;
        }
        [xx, yy]
    }

    fn deform(&mut self, gains: Option<&PartsGains>) {
        let p = self.params;
        let a = self.m.anchors.clone();
        self.fb_parts = false;
        let neck = self.body_offset(a.cx, a.neck_y);
        let (up, down) = brow_limits(&a, a.ry * self.m.rig.brow);
        let lift = |v: f64| if v > 0. { v.min(1.) * up } else { v.max(-1.) * down };
        let fx = self.fx;
        let jelly_on = fx.jelly > 0.;
        let shine_live = fx.shine > 0.;
        let talk = compute_talk_coupling(p.mouth_open, p.smile, p.vowel, self.time, 40f64.max(a.face[3] - a.face[1]), self.physics_scale, fx.talk);
        let brow_lift = [0, 1].map(|s| {
            lift(if s == 0 { p.brow_l_y } else { p.brow_r_y }) + if jelly_on { self.jelly[s].lo.max(0.) * 0.45 * up } else { 0. } + talk.brow_speech_lift * up
        });
        let mo = clamp01(p.mouth_open);
        let mut jaw_drop = 0.;
        for i in 0..self.mouth_w.len() {
            if self.mouth_w[i] > 0. && self.frame_jaw[i] > 0. {
                jaw_drop += self.mouth_w[i]
                    * self.frame_jaw[i]
                    * if self.frame_kind[i] == "half" { 0.6 + 0.4 * self.frame_ease(i, mo) } else { 0.75 + 0.25 * self.frame_ease(i, mo) };
            }
        }
        let sway_x = if self.kf_off { 0. } else { self.sway.x };
        let ctx = PlaceCtx {
            neck,
            wave_on: fx.hair_wave > 0.,
            side_on: self.m.rig.hair_side.is_some(),
            s_wave_f: self.physics_scale * self.tuning.front(),
            s_wave_b: self.physics_scale * self.tuning.back(),
        };
        let mut kw: Vec<f64> = vec![];
        if !self.kf_off {
            for k in &self.keys {
                kw.push(if k.param == 2 { 0. } else { clampd((if k.param != 0 { p.angle_y } else { p.angle_x }) * k.scale / k.value, 0., 2.) });
            }
        }
        if !self.kf_pair.is_empty() && !kw.is_empty() {
            let u = kw.clone();
            for k in 0..u.len() {
                let j = self.kf_pair[k];
                if j < 0 || u[k] <= 0. || u[k] >= 1. {
                    continue;
                }
                let t = u[k];
                let h = t * t * t - 2. * t * t + t;
                kw[k] = 3. * t * t - 2. * t * t * t + 0.5 * h + t * t * t - t * t;
                kw[j as usize] -= 0.5 * h;
            }
        }
        let roll = p.angle_z * PI / 180. * self.m.rig.roll * self.tuning.turn;
        let gz = if self.tuning.gaze >= 0. && self.tuning.gaze < 1. { self.tuning.gaze } else { 1. };
        let (rc, rs) = (roll.cos(), roll.sin());
        let mut chin_dx = 0.;
        if self.m.rig.neck_twist.is_some() {
            let cy = a.jaw.map_or(a.neck_y, |j| j.chin);
            chin_dx = self.head_xform(a.cx, cy, 0.)[0] + neck[0] - (a.cx + self.body_offset(a.cx, cy)[0]);
        }
        let fringe_b = fringe_scale(self.bangs_depth, self.tuning.fringe);
        let hold_k = self.tuning.rest();
        let pg = gains.copied().unwrap_or_else(|| parts_gains(&self.tuning));
        let soft_on = !self.kf_off && pg.on() && self.soft.as_ref().is_some_and(|s| !s.still());
        if self.soft.is_some() && !self.kf_off {
            self.soft_roll = [rc, rs];
        }
        let curve: Option<Vec3> = if self.kf_off { None } else { self.brow_style.curve };
        let split_on = self.has_split_skirt && fx.hem > 0.;
        let mut layers = std::mem::take(&mut self.layers);
        for li in 0..layers.len() {
            {
                let d = &layers[li].def;
                let skirt = d.role == "skirt";
                let body = d.group == Group::Body;
                self.fb_parts = self.fb.is_some() && body;
                self.fb_hem_mode = if !self.fb_parts {
                    Hem::None
                } else if split_on {
                    if skirt { Hem::Split } else { Hem::None }
                } else {
                    Hem::Merged
                };
                self.fb_skirt_top = skirt.then(|| d.y + 0.08 * d.h);
                if !self.kf_off && !self.shown(&layers[li]) {
                    continue;
                }
            }
            let sib_info = {
                let l = &layers[li];
                (l.def.role_starts("shine_") && l.iris_ref >= 0).then(|| {
                    let s = &layers[l.iris_ref as usize];
                    (s.def.clone(), s.soft, s.piv_y.is_empty(), s.piv_c)
                })
            };
            let l = &mut layers[li];
            let d = l.def.clone();
            let fringe_l = if d.group == Group::HairFront { fringe_scale(d.depth, self.tuning.fringe) } else { 1. };
            let n = l.rest.len() / 2;
            let side = side_of(&d.role);
            let eye = d.role_starts("eye_");
            let iris = d.role_starts("iris_");
            let shine = d.role_starts("shine_");
            let is_eye = eye || iris || shine;
            let open = match side {
                0 => self.drawn_open(p.eye_l_open),
                1 => self.drawn_open(p.eye_r_open),
                _ => 1.,
            };
            let j = (jelly_on && side >= 0).then(|| self.jelly[side as usize]);
            let squash = 0.12 + 0.88 * if eye { self.drawn_open(clampd(open - talk.eye_happy_squint * smooth(0.25, 0.75, open), 0., 1.06)) } else { open };
            let (mut ix, mut iy) = (0., 0.);
            if let Some(r) = d.range
                && (iris || (shine && (shine_live || !self.chains.is_empty())))
            {
                ix = p.eye_ball_x * r[0] * gz + j.map_or(0., |j| if iris { j.ix } else { j.sx });
                iy = -p.eye_ball_y * r[1] * gz + j.map_or(0., |j| if iris { j.iy } else { j.sy });
            }
            let (mut nx, mut nk) = (ix, 0.);
            if ix != 0.
                && side >= 0
                && let Some(z) = self.nasal[side as usize]
                && ix * z.sign > z.room
            {
                let far = (ix * z.sign).min(z.room + (1. - NASAL_NARROW) * z.w);
                nk = -(far - z.room) / z.w;
                nx = z.sign * z.room - nk * z.inner;
            }
            let travels = |e: &LayerDef| e.range.is_some_and(|r| r[0] > 0. || r[1] > 0.);
            let drop_of = |def: &LayerDef, piv_empty: bool, piv_c: f64| {
                IRIS_DROP * (1. - squash) * ((if piv_empty { def.pivot.map_or(0., |p| p[1]) } else { piv_c }) - (def.y + def.h / 2.))
            };
            let lid_iris = iris && d.pivot.is_some() && travels(&d);
            let lid_shine = shine && shine_live && d.pivot.is_some() && sib_info.as_ref().is_some_and(|s| s.0.pivot.is_some() && travels(&s.0));
            if lid_iris {
                iy += drop_of(&d, l.piv_y.is_empty(), l.piv_c);
            } else if lid_shine && let Some(s) = &sib_info {
                iy += drop_of(&s.0, s.2, s.3);
            }
            let j_sq = if iris && travels(&d) { j.map_or(0., |j| j.sq) } else { 0. };
            if iris {
                l.soft = 1f64.min(ix.hypot(iy) + j_sq.abs() * 12. + if lid_iris { (1. - squash) * d.h / 2. } else { 0. });
            } else if let Some(s) = &sib_info
                && shine_live
            {
                l.soft = s.1.max(j.map_or(0., |j| 1f64.min(j.sx.hypot(j.sy))));
            }
            let lash_off = if self.kf_off || !eye {
                0.
            } else if !l.piv_y.is_empty() {
                match side {
                    0 => self.lash.l,
                    1 => self.lash.r,
                    _ => 0.,
                }
            } else {
                j.map_or(0., |j| 0.88 * j.lo * smooth(0.15, 0.55, open))
            };
            let mut tw = 1.;
            if shine {
                let t = self.time + if side == 1 { 1.3 } else { 0. };
                if if shine_live { self.time > 0. } else { !self.chains.is_empty() } {
                    tw = twinkle(t);
                }
                if let Some(j) = j {
                    tw *= 1. + j.sp;
                }
            }
            let (tcx, tcy) = (d.x + d.w / 2., d.y + d.h / 2.);
            let ir_emo = if iris && travels(&d) { talk.iris_emotion_scale } else { 1. };
            let ir_sx = (1. - 0.55 * j_sq) * ir_emo;
            let ir_sy = (1. + j_sq) * ir_emo;
            let cheek_on = d.id == "face" && talk.cheek_lift_px > 0.;
            let glasses = if d.id == "glasses" || d.role == "glasses" { fx.relief } else { 0. };
            // A layer hung from one point: its root turns with the neck only.
            let mut hang = [0.; 2];
            if let Some(rg) = d.rigid {
                hang = self.head_xform(rg[0], rg[1], d.depth);
                hang[0] += neck[0];
                hang[1] += neck[1];
            }
            for i in 0..n {
                let (mut x, mut y) = (f64::from(l.rest[2 * i]), f64::from(l.rest[2 * i + 1]));
                if tw != 1. {
                    x = tcx + (x - tcx) * tw;
                    y = tcy + (y - tcy) * tw;
                }
                if j_sq != 0. || ir_emo != 1. {
                    x = tcx + (x - tcx) * ir_sx;
                    y = tcy + (y - tcy) * ir_sy;
                }
                if cheek_on {
                    let cu = (((x - a.cx) / 1f64.max(a.rx)).abs() - 0.50) / 0.28;
                    let cv = ((y - a.cy) / 1f64.max(a.ry) - 0.26) / 0.22;
                    let cw = (-(cu * cu + cv * cv)).exp();
                    if cw > 0.01 {
                        y -= talk.cheek_lift_px * cw;
                    }
                }
                if is_eye && let Some(pv) = d.pivot {
                    let py = if l.piv_y.is_empty() { pv[1] } else { f64::from(l.piv_y[i]) };
                    x += nx + nk * f64::from(l.rest[2 * i]);
                    y += iy;
                    if !(lid_iris || lid_shine) || y > py {
                        y = py + (y - py) * if lash_off != 0. && y < py { squash + lash_off } else { squash };
                    }
                }
                if l.brow_side[i] >= 0 {
                    let mut v = brow_lift[(l.brow_side[i] & 1) as usize];
                    if let Some(c) = curve {
                        v += brow_curve_delta(f64::from(l.brow_u[i]), c, up, down);
                    }
                    y -= sign(v) * v.abs().min(f64::from(l.brow_cap[i])) * f64::from(l.w_brow[i]);
                }
                if jaw_drop > 0. && l.w_jaw[i] > 0. {
                    y += jaw_drop * f64::from(l.w_jaw[i]);
                }
                let wh = if !l.w_hold.is_empty() && hold_k > 0. { f64::from(l.w_head[i]) * (1. - hold_k * f64::from(l.w_hold[i])) } else { f64::from(l.w_head[i]) };
                let mut pt;
                if let Some(rg) = d.rigid {
                    let (vx, vy) = (x - rg[0], y - rg[1]);
                    pt = [hang[0] + vx * rc - vy * rs, hang[1] + vx * rs + vy * rc];
                } else {
                    let dep = (if fringe_l == 1. { f64::from(l.dep[i]) } else { f64::from(l.dep[i]) * fringe_l })
                        + if glasses > 0. { glasses_relief_z((x - a.cx) / 1f64.max(a.rx), glasses) } else { 0. };
                    pt = self.place(&ctx, x, y, wh, dep, f64::from(l.w_phys1[i]), f64::from(l.w_phys2[i]), f64::from(l.w_front[i]));
                    if sway_x != 0. && l.w_sway[i] > 0. {
                        pt[0] += sway_x * f64::from(l.w_sway[i]);
                    }
                }
                if let Some(s) = &l.skin {
                    let so = s.offset(&self.chains, i);
                    pt[0] += so[0];
                    pt[1] += so[1];
                }
                let (mut xx, mut yy) = (pt[0], pt[1]);
                if !l.w_twist.is_empty() && l.w_twist[i] > 0. {
                    xx += chin_dx * f64::from(l.w_twist[i]);
                }
                if !l.w_neck.is_empty() && l.w_neck[i] > 0. {
                    let an = roll * f64::from(l.w_neck[i]);
                    let (c, s) = (an.cos(), an.sin());
                    let (cx, cy) = (a.cx + neck[0], a.neck_y + neck[1]);
                    let (dx, dy) = (xx - cx, yy - cy);
                    xx = cx + dx * c - dy * s;
                    yy = cy + dx * s + dy * c;
                }
                let c = l.fol.get(i).map_or(0., |v| f64::from(*v));
                let cb = l.fol_b.get(i).map_or(0., |v| f64::from(*v));
                if c > 0. || cb > 0. {
                    let al: [f64; 5] = std::array::from_fn(|k| f64::from(l.alt[5 * i + k]));
                    let (x0, y0) = (xx, yy);
                    let mut q = self.place(&ctx, x, y, al[1], if fringe_b == 1. { al[0] } else { al[0] * fringe_b }, al[2], al[3], al[4]);
                    if let Some(s) = &l.alt_skin {
                        let so = s.offset(&self.chains, i);
                        q[0] += so[0];
                        q[1] += so[1];
                    }
                    xx += (q[0] - x0) * c;
                    yy += (q[1] - y0) * c;
                    if !l.out_b.is_empty() {
                        l.out_b[2 * i] = (x0 + (q[0] - x0) * cb) as f32;
                        l.out_b[2 * i + 1] = (y0 + (q[1] - y0) * cb) as f32;
                    }
                } else if !l.out_b.is_empty() {
                    l.out_b[2 * i] = xx as f32;
                    l.out_b[2 * i + 1] = yy as f32;
                }
                if !kw.is_empty() {
                    let (mut dx, mut dy) = (0., 0.);
                    for k in 0..kw.len() {
                        if kw[k] != 0. && !l.kf[k].is_empty() {
                            dx += kw[k] * f64::from(l.kf[k][2 * i]);
                            dy += kw[k] * f64::from(l.kf[k][2 * i + 1]);
                        }
                    }
                    if dx != 0. || dy != 0. {
                        let an = roll * wh;
                        let (ca, sa) = (an.cos(), an.sin());
                        let (ox, oy) = (dx * ca - dy * sa, dx * sa + dy * ca);
                        xx += ox;
                        yy += oy;
                        if !l.out_b.is_empty() {
                            l.out_b[2 * i] += ox as f32;
                            l.out_b[2 * i + 1] += oy as f32;
                        }
                    }
                }
                l.out[2 * i] = xx as f32;
                l.out[2 * i + 1] = yy as f32;
            }
            if soft_on && let Some(s) = &self.soft {
                for part in &l.in_parts {
                    let ob = if l.out_b.is_empty() { None } else { Some(&mut l.out_b[..]) };
                    crysirror_puppet_physics::soft::move_vertices(&s.runs[part.k], &part.i, &part.d, &mut l.out, ob, rc, rs);
                }
            }
        }
        self.layers = layers;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggles_keep_one_per_group_and_fade() {
        let defs = [
            ToggleDef { id: "a".into(), group: "g".into(), on: true, label: String::new() },
            ToggleDef { id: "b".into(), group: "g".into(), on: true, label: String::new() },
        ];
        let mut t = ToggleStore::new(&defs);
        assert_eq!(t.alpha("a"), 1.);
        assert_eq!(t.alpha("b"), 0.);
        assert!(t.set("b", true, false));
        t.step(0.09);
        assert!((t.alpha("b") - 0.5).abs() < 1e-9);
        assert!((t.alpha("a") - 0.5).abs() < 1e-9);
        assert!(!t.set("nope", true, true));
        assert_eq!(side_of("eye_L"), 0);
        assert_eq!(side_of("iris_R"), 1);
        assert_eq!(side_of("mouth"), -1);
    }
}
