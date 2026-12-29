// SPDX-License-Identifier: MPL-2.0 AND Apache-2.0
//! `model.json` and `keyforms.json` (format v4 `livliv-model` and v3
//! `livemaker-puppet` in one form). Adaptation of krkrlivliv 167b98e4
//! `src/core/Model.{h,cpp}` (LivLiv Player, Apache-2.0; see the module
//! notice). The content is untrusted: values out of range or of the wrong
//! type fail the model with the original's messages.
use super::params::{TUNING_INFOS, Tuning};
use super::{Box4, Vec2, Vec3, base64_decode, js_round};
use anyhow::{Result, anyhow, bail};
pub use crysirror_puppet_physics::chain::ChainDef;
pub use crysirror_puppet_physics::livliv::BodyAnchors;
pub use crysirror_puppet_physics::soft::{Lobe, PartCut, PartDef, PartKind, PartMask, PartPin};
use serde_json::Value as J;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Group {
    #[default]
    Head,
    Body,
    HairBack,
    HairSide,
    HairFront,
    HairInner,
}
impl Group {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "head" => Self::Head,
            "body" => Self::Body,
            "hair_back" => Self::HairBack,
            "hair_side" => Self::HairSide,
            "hair_front" => Self::HairFront,
            "hair_inner" => Self::HairInner,
            _ => return None,
        })
    }
    pub fn is_hair(self) -> bool {
        self != Self::Head && self != Self::Body
    }
}

pub type Weights = BTreeMap<String, f64>;
pub type Labels = BTreeMap<String, String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerDef {
    pub id: String,
    pub name: String,
    pub texture: String,
    pub frames: Vec<String>,
    pub visemes: Vec<String>,
    pub bones: Vec<String>,
    pub mask: String,
    pub talk: String,
    pub brow_tex: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub depth: f64,
    pub group: Group,
    pub role: String,
    pub clip: String,
    pub param: String,
    pub brows: String,
    pub toggle: String,
    /// The height at which an eye closes.
    pub pivot: Option<Vec2>,
    pub range: Option<Vec2>,
    /// The root of a hanging layer.
    pub rigid: Option<Vec2>,
    pub webp: bool,
    pub blush: Option<Weights>,
    pub show: Option<Weights>,
    pub hide: Option<Weights>,
    pub toggle_show: Option<Weights>,
    pub fall: Option<f64>,
    pub fall_end: Option<f64>,
}
impl LayerDef {
    pub fn role_is(&self, prefix: &str, side: &str) -> bool {
        self.role.len() == prefix.len() + side.len() && self.role.starts_with(prefix) && self.role.ends_with(side)
    }
    pub fn role_starts(&self, prefix: &str) -> bool {
        self.role.starts_with(prefix)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowLine {
    pub x: Vec<f64>,
    pub bottom: Vec<f64>,
    pub lid: Vec<f64>,
    pub cap: Vec<f64>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Jaw {
    pub top: f64,
    pub chin: f64,
    pub half: f64,
    pub open: f64,
    pub round: f64,
    pub wide: f64,
}
impl Jaw {
    pub fn of(&self, kind: &str) -> f64 {
        match kind {
            "half" => self.half,
            "open" => self.open,
            "round" => self.round,
            "wide" => self.wide,
            _ => 0.,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anchors {
    /// The head ellipse.
    pub cx: f64,
    pub cy: f64,
    pub rx: f64,
    pub ry: f64,
    pub face: Box4,
    pub neck_y: f64,
    pub top_y: f64,
    pub bottom_y: f64,
    pub hair_root_y: f64,
    pub hair_bottom_y: Option<f64>,
    pub collar_y: Option<f64>,
    pub eyes: Vec<Box4>,
    pub brows: Vec<Option<Box4>>,
    pub brow_lines: Vec<Option<BrowLine>>,
    pub has_brows: bool,
    pub jaw: Option<Jaw>,
    /// cx, cy, rx, ry.
    pub chest: Option<Box4>,
    pub body: Option<BodyAnchors>,
    pub frame: Option<Box4>,
}
impl Default for Anchors {
    fn default() -> Self {
        Self {
            cx: 0.,
            cy: 0.,
            rx: 1.,
            ry: 1.,
            face: [0.; 4],
            neck_y: 0.,
            top_y: 0.,
            bottom_y: 0.,
            hair_root_y: 0.,
            hair_bottom_y: None,
            collar_y: None,
            eyes: vec![],
            brows: vec![],
            brow_lines: vec![],
            has_brows: false,
            jaw: None,
            chest: None,
            body: None,
            frame: None,
        }
    }
}

pub type Spring5 = [f64; 5];
#[derive(Clone, Debug, PartialEq)]
pub struct Rig {
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub bulge: f64,
    pub hair_front: Spring5,
    pub hair_back: Spring5,
    pub hair_side: Option<Spring5>,
    pub hair_limit: f64,
    pub hair_drive: Option<Vec3>,
    pub wind: f64,
    pub breath: f64,
    pub sway: f64,
    pub brow: f64,
    pub body_yaw: f64,
    pub body_roll: f64,
    pub body_breath: f64,
    pub chains: Vec<ChainDef>,
    pub pitch_ease: f64,
    pub bulge_shape: f64,
    pub drift: Vec2,
    /// 3 to 5 values; empty means 1, 1, 1.
    pub bulge_extent: Vec<f64>,
    pub neck_twist: Option<f64>,
    pub neck_reach: f64,
    pub jaw: Option<f64>,
    pub lattice: Option<f64>,
    pub parts: Vec<PartDef>,
}
impl Default for Rig {
    fn default() -> Self {
        Self {
            yaw: 0.27,
            pitch: 0.22,
            roll: 0.5,
            bulge: 0.6,
            hair_front: [140., 11., 0.022, 70., 7.],
            hair_back: [48., 5.5, 0.06, 24., 3.5],
            hair_side: None,
            hair_limit: 0.25,
            hair_drive: None,
            wind: 1.,
            breath: 1.,
            sway: 1.,
            brow: 0.06,
            body_yaw: 0.35,
            body_roll: 0.3,
            body_breath: 1.,
            chains: vec![],
            pitch_ease: 0.25,
            bulge_shape: 1.,
            drift: [0.12, 0.08],
            bulge_extent: vec![],
            neck_twist: None,
            neck_reach: 0.45,
            jaw: None,
            lattice: None,
            parts: vec![],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToggleDef {
    pub id: String,
    pub group: String,
    pub on: bool,
    pub label: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpressionDef {
    pub id: String,
    pub label: String,
    pub labels: Labels,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BrowStyle {
    pub over_bangs_alpha: Option<f64>,
    pub curve: Option<Vec3>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelDef {
    pub name: String,
    pub version: i32,
    pub canvas_w: f64,
    pub canvas_h: f64,
    pub anchors: Anchors,
    pub layers: Vec<LayerDef>,
    pub rig: Rig,
    pub tuning: Tuning,
    pub brow_style: BrowStyle,
    pub toggles: Vec<ToggleDef>,
    pub expressions: Vec<ExpressionDef>,
    pub profile_id: String,
    pub profile_facing: String,
    pub has_profile: bool,
    pub profile_glasses: bool,
    pub open_shut: bool,
    pub keyforms: String,
    /// The mark the distributor asks for: "" none, "livliv" or "text".
    pub watermark: String,
    pub watermark_text: String,
    pub watermark_center: bool,
    pub author: String,
    pub license: String,
    pub license_text: String,
    pub warnings: Vec<String>,
}
impl ModelDef {
    pub fn lattice(&self) -> f64 {
        self.rig.lattice.unwrap_or_else(|| 6f64.max(js_round(self.canvas_w.max(self.canvas_h) / 128.)))
    }
    pub fn find(&self, id: &str) -> Option<&LayerDef> {
        self.layers.iter().find(|l| l.id == id)
    }
}

/// Shapes per head direction (`keyforms.json`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyformKey {
    /// 0 angleX, 1 angleY, 2 diagonal.
    pub param: i32,
    pub value: f64,
    pub fields: BTreeMap<String, Arc<Vec<i16>>>,
    pub same: Vec<String>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Keyforms {
    pub cell: f64,
    pub units: f64,
    pub turn: f64,
    pub nod: f64,
    pub cols: i32,
    pub rows: i32,
    pub hermite: bool,
    pub keys: Vec<KeyformKey>,
    pub mask: BTreeMap<String, Arc<Vec<u8>>>,
}

pub mod limits {
    pub const CANVAS: f64 = 8192.;
    pub const LAYERS: usize = 512;
    pub const IMAGES: usize = 2048;
    pub const EXPRESSIONS: usize = 256;
    pub const EYES: usize = 16;
    pub const CHAINS: usize = 64;
    pub const POINTS: usize = 256;
    pub const TEXTURE: i32 = 8192;
    pub const TEXELS: f64 = 64.0 * 1048576.;
    pub const VERTICES: f64 = 2097152.;
    pub const SKINNED: f64 = 1048576.;
    pub const MODEL_JSON: usize = 4 << 20;
    pub const KEYFORMS: usize = 32 << 20;
    pub const PART_VERTICES: f64 = 262144.;
    pub const PART_WORK: f64 = 4194304.;
}

const BIG: f64 = 1e6;

fn bad(why: impl AsRef<str>) -> anyhow::Error {
    anyhow!("LivLiv: model is not valid: {}", why.as_ref())
}
/// The first 60 bytes, as the original's `substr(0, 60)` on UTF-8.
fn cut(s: &str) -> String {
    String::from_utf8_lossy(&s.as_bytes()[..s.len().min(60)]).into_owned()
}
fn get<'a>(o: &'a J, k: &str) -> Option<&'a J> {
    o.as_object()?.get(k).filter(|v| !v.is_null())
}
fn is_num(v: &J) -> Option<f64> {
    v.as_f64().filter(|f| f.is_finite())
}
fn num(v: &J, what: &str) -> Result<f64> {
    match is_num(v) {
        Some(f) if f.abs() <= BIG => Ok(f),
        _ => Err(bad(format!("{what} is not a number in range"))),
    }
}
fn need(o: &J, k: &str, what: &str) -> Result<f64> {
    let v = get(o, k).ok_or_else(|| bad(format!("{what}.{k} is missing")))?;
    num(v, &format!("{what}.{k}"))
}
fn opt(o: &J, k: &str, out: &mut f64, what: &str) -> Result<()> {
    if let Some(v) = get(o, k) {
        *out = num(v, &format!("{what}.{k}"))?;
    }
    Ok(())
}
fn opt_some(o: &J, k: &str, out: &mut Option<f64>, what: &str) -> Result<()> {
    if let Some(v) = get(o, k) {
        *out = Some(num(v, &format!("{what}.{k}"))?);
    }
    Ok(())
}
fn nums(v: &J, lo: usize, hi: usize, what: &str) -> Result<Vec<f64>> {
    let a = v.as_array().ok_or_else(|| bad(format!("{what} is not a list")))?;
    if a.len() < lo || a.len() > hi {
        return Err(bad(format!("{what} has a wrong count of numbers")));
    }
    a.iter().map(|e| num(e, what)).collect()
}
fn fixed<const N: usize>(v: &J, what: &str) -> Result<[f64; N]> {
    let a = nums(v, N, N, what)?;
    Ok(std::array::from_fn(|i| a[i]))
}
fn opt_fixed<const N: usize>(o: &J, k: &str, out: &mut Option<[f64; N]>, what: &str) -> Result<()> {
    if let Some(v) = get(o, k) {
        *out = Some(fixed::<N>(v, &format!("{what}.{k}"))?);
    }
    Ok(())
}
fn list<'a>(v: Option<&'a J>, most: usize, what: &str) -> Result<&'a [J]> {
    let Some(v) = v else { return Ok(&[]) };
    match v.as_array() {
        Some(a) if a.len() <= most => Ok(a),
        _ => Err(bad(format!("{what} is not a list of at most {most}"))),
    }
}
fn str_(o: &J, k: &str, what: &str) -> Result<String> {
    match get(o, k) {
        None => Ok(String::new()),
        Some(J::String(s)) => Ok(s.clone()),
        Some(_) => Err(bad(format!("{what}.{k} is not text"))),
    }
}
fn strs(o: &J, k: &str, most: usize, what: &str) -> Result<Vec<String>> {
    list(get(o, k), most, &format!("{what}.{k}"))?
        .iter()
        .map(|e| e.as_str().map(str::to_owned).ok_or_else(|| bad(format!("{what}.{k} is not text"))))
        .collect()
}
fn weights(o: &J, k: &str, what: &str) -> Result<Option<Weights>> {
    let Some(v) = get(o, k) else { return Ok(None) };
    let m = v.as_object().ok_or_else(|| bad(format!("{what}.{k} is not an object")))?;
    let mut w = Weights::new();
    for (key, e) in m {
        if !e.is_null() {
            w.insert(key.clone(), num(e, &format!("{what}.{k}.{}", cut(key)))?);
        }
    }
    Ok(Some(w))
}
fn name_char(c: u8, first: bool) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || (!first && (c == b'.' || c == b'-'))
}
/// `[A-Za-z0-9_][A-Za-z0-9_.-]*`
fn name_part(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.iter().enumerate().all(|(i, &c)| name_char(c, i == 0))
}
/// A path inside the package (no `..`, no absolute path).
fn inside_path(p: &str) -> bool {
    p.len() <= 512 && p.split('/').all(name_part)
}
fn image_path(p: &str) -> bool {
    if p.len() > 512 {
        return false;
    }
    let Some(name) = p.strip_prefix("textures/") else { return false };
    if !name_part(name) {
        return false;
    }
    // The regex backtracks: the name is `X*.webp` or `X*.png` with a
    // non-empty stem.
    [".webp", ".png"].iter().any(|ext| name.len() > ext.len() && name.ends_with(ext))
}
fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

/// `pickLabel`: the label for a BCP 47 language tag.
pub fn pick_label(labels: &Labels, lang: &str, fallback: &str) -> String {
    if labels.is_empty() {
        return fallback.to_owned();
    }
    let tag = lower(if lang.is_empty() { "en" } else { lang });
    let base = tag.split('-').next().unwrap_or("").to_owned();
    let hant = base == "zh" && {
        // std::regex_search("-(hant|tw|hk|mo)\\b"): a word boundary follows.
        let b = tag.as_bytes();
        ["-hant", "-tw", "-hk", "-mo"].iter().any(|k| {
            tag.match_indices(k).any(|(i, _)| b.get(i + k.len()).is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_')))
        })
    };
    let mut order = vec![tag.clone()];
    if base == "zh" {
        order.push(if hant { "zh-hant" } else { "zh-hans" }.into());
    }
    order.push(base);
    if hant {
        order.push("zh".into());
    }
    order.push("en".into());
    order.push("zh".into());
    for t in &order {
        for (k, v) in labels {
            if lower(k) == *t && !v.is_empty() {
                return v.clone();
            }
        }
    }
    labels.values().next().cloned().unwrap_or_default()
}
fn labels_of(v: Option<&J>) -> Labels {
    let mut out = Labels::new();
    if let Some(m) = v.and_then(J::as_object) {
        for (k, e) in m {
            if let Some(s) = e.as_str() {
                out.insert(k.clone(), s.to_owned());
            }
        }
    }
    out
}

fn read_anchors(a: &J, m: &mut ModelDef) -> Result<()> {
    let (Some(head), Some(face)) = (get(a, "head"), get(a, "face")) else {
        bail!(bad("its anchors are missing"));
    };
    let x = &mut m.anchors;
    x.cx = need(head, "cx", "anchors.head")?;
    x.cy = need(head, "cy", "anchors.head")?;
    x.rx = need(head, "rx", "anchors.head")?;
    x.ry = need(head, "ry", "anchors.head")?;
    if !(x.rx > 1e-3 && x.ry > 1e-3) {
        bail!(bad("anchors.head has no size"));
    }
    x.face = fixed::<4>(face, "anchors.face")?;
    x.neck_y = need(a, "neck_y", "anchors")?;
    x.top_y = need(a, "top_y", "anchors")?;
    x.bottom_y = need(a, "bottom_y", "anchors")?;
    x.hair_root_y = need(a, "hair_root_y", "anchors")?;
    opt_some(a, "collar_y", &mut x.collar_y, "anchors")?;
    opt_some(a, "hair_bottom_y", &mut x.hair_bottom_y, "anchors")?;
    opt_fixed::<4>(a, "frame", &mut x.frame, "anchors")?;
    let (w, h) = (m.canvas_w, m.canvas_h);
    if let Some(f) = x.frame
        && !(f[0] >= -w && f[1] >= -h && f[2] <= 2. * w && f[3] <= 2. * h && f[2] - f[0] >= 16. && f[3] - f[1] >= 16.)
    {
        bail!(bad("anchors.frame is not a box on the canvas"));
    }
    if let Some(b) = get(a, "body") {
        let at = "anchors.body.";
        let point = |k: &str| -> Result<Vec3> {
            let v = get(b, k).ok_or_else(|| bad(format!("{at}{k} is missing")))?;
            fixed::<3>(v, &format!("{at}{k}"))
        };
        let mut q = BodyAnchors { hip_l: point("hip_l")?, hip_r: point("hip_r")?, ankle_l: point("ankle_l")?, ankle_r: point("ankle_r")?, ..BodyAnchors::default() };
        opt_fixed::<3>(b, "knee_l", &mut q.knee_l, "anchors.body")?;
        opt_fixed::<3>(b, "knee_r", &mut q.knee_r, "anchors.body")?;
        q.ground_y = need(b, "ground_y", "anchors.body")?;
        opt_some(b, "hem_y", &mut q.hem_y, "anchors.body")?;
        opt_fixed::<2>(b, "hem_x", &mut q.hem_x, "anchors.body")?;
        if q.hip_l[1].max(q.hip_r[1]) >= q.ankle_l[1].min(q.ankle_r[1]) {
            bail!(bad("anchors.body has its hips below its ankles"));
        }
        if q.hip_l[1].min(q.hip_r[1]) <= x.neck_y + 1. {
            bail!(bad("anchors.body has its hips above its neck"));
        }
        if !(x.face[2] > x.face[0]) {
            bail!(bad("anchors.face has no width"));
        }
        if x.frame.is_none() {
            bail!(bad("anchors.body comes without anchors.frame"));
        }
        x.body = Some(q);
    }
    if let Some(j) = get(a, "jaw") {
        let mut q = Jaw::default();
        opt(j, "top", &mut q.top, "anchors.jaw")?;
        opt(j, "chin", &mut q.chin, "anchors.jaw")?;
        opt(j, "half", &mut q.half, "anchors.jaw")?;
        opt(j, "open", &mut q.open, "anchors.jaw")?;
        opt(j, "round", &mut q.round, "anchors.jaw")?;
        opt(j, "wide", &mut q.wide, "anchors.jaw")?;
        x.jaw = Some(q);
    }
    if let Some(c) = get(a, "chest") {
        x.chest = Some([need(c, "cx", "anchors.chest")?, need(c, "cy", "anchors.chest")?, need(c, "rx", "anchors.chest")?, need(c, "ry", "anchors.chest")?]);
    }
    for e in list(get(a, "eyes"), limits::EYES, "anchors.eyes")? {
        x.eyes.push(fixed::<4>(e, "anchors.eyes")?);
    }
    x.has_brows = get(a, "brows").is_some();
    for e in list(get(a, "brows"), limits::EYES, "anchors.brows")? {
        x.brows.push(if e.is_null() { None } else { Some(fixed::<4>(e, "anchors.brows")?) });
    }
    for e in list(get(a, "brow_lines"), limits::EYES, "anchors.brow_lines")? {
        if e.is_null() {
            x.brow_lines.push(None);
            continue;
        }
        let what = "a brow line";
        let (Some(px), Some(pb), Some(pd)) = (get(e, "x"), get(e, "bottom"), get(e, "lid")) else {
            bail!(bad("a brow line has no points"));
        };
        let mut l = BrowLine { x: nums(px, 1, limits::POINTS, what)?, ..BrowLine::default() };
        let n = l.x.len();
        l.bottom = nums(pb, n, n, what)?;
        l.lid = nums(pd, n, n, what)?;
        if let Some(c) = get(e, "cap") {
            l.cap = nums(c, n, n, what)?;
        }
        x.brow_lines.push(Some(l));
    }
    Ok(())
}

// ---------------------------------------------------------------- rig.parts
struct Range {
    name: &'static str,
    field: fn(&mut PartDef) -> &mut f64,
    def: f64,
    lo: f64,
    hi: f64,
}
macro_rules! range {
    ($n:literal, $f:ident, $d:expr, $lo:expr, $hi:expr) => {
        Range { name: $n, field: |p| &mut p.$f, def: $d, lo: $lo, hi: $hi }
    };
}
static EAR: [Range; 8] = [
    range!("feather", feather, 0.35, 0., 2.),
    range!("bend", bend, 1., 0.05, 1.),
    range!("hz", hz, 5., 0.5, 20.),
    range!("damp", damp, 0.5, 0., 2.),
    range!("drive", drive, 4., 0., 20.),
    range!("max_angle", max_angle, 12., 0., 45.),
    range!("hang", hang, 0., 0., 1.),
    range!("twitch", twitch, 7., 0., 30.),
];
static CHEEK: [Range; 6] = [
    range!("core", core, 0.4, 0.05, 0.95),
    range!("hz", hz, 5., 0.5, 20.),
    range!("damp", damp, 0.3, 0.05, 2.),
    range!("inward", inward, 0.4, 0., 1.),
    range!("press", press, 0.45, 0., 1.),
    range!("squish", squish, 0.5, 0., 1.),
];
static MASS: [Range; 7] = [
    range!("hz", hz, 2., 0.5, 6.),
    range!("damp", damp, 0.3, 0.05, 1.5),
    range!("swing", swing, 0.12, 0., 0.5),
    range!("squash", squash, 0.15, 0., 0.5),
    range!("drive", drive, 0.5, 0., 3.),
    range!("side", side, 1., 0., 1.5),
    range!("lag", lag, 0.05, 0., 0.3),
];
fn ranges_of(k: PartKind) -> &'static [Range] {
    match k {
        PartKind::Ear => &EAR,
        PartKind::Cheek => &CHEEK,
        PartKind::Mass => &MASS,
    }
}
fn known_field(k: PartKind, f: &str) -> bool {
    const SHARED: [&str; 7] = ["kind", "id", "needs", "cuts", "pins", "mask", "avoid"];
    let extra: &[&str] = match k {
        PartKind::Ear => &["spine", "width", "twitch_every"],
        PartKind::Cheek => &["center", "radius", "reach"],
        PartKind::Mass => &["lobes", "band", "pair", "head", "breath", "talk", "max"],
    };
    SHARED.contains(&f) || extra.contains(&f) || ranges_of(k).iter().any(|r| r.name == f)
}

fn read_part(d: &J, kind: PartKind, id: &str, w: f64, h: f64) -> Result<PartDef> {
    let side = w.max(h);
    let mut p = PartDef { kind, id: id.to_owned(), ..PartDef::default() };
    let fail = |why: &str| anyhow!("part {id} is not played: {why}");
    let finite = |v: &J, why: &str| is_num(v).ok_or_else(|| fail(why));
    let point = |v: Option<&J>, why: &str| -> Result<Vec2> {
        match v.and_then(J::as_array) {
            Some(a) if a.len() == 2 => Ok([finite(&a[0], why)?, finite(&a[1], why)?]),
            _ => Err(fail(why)),
        }
    };
    let on_canvas = |q: Vec2, why: &str| -> Result<Vec2> {
        if q[0] >= -w && q[0] <= 2. * w && q[1] >= -h && q[1] <= 2. * h { Ok(q) } else { Err(fail(why)) }
    };
    let above = |q: Vec2, why: &str| -> Result<Vec2> { if q[0] > 0. && q[1] > 0. { Ok(q) } else { Err(fail(why)) } };
    let line = |v: Option<&J>, why: &str| -> Result<Vec<Vec2>> {
        match v.and_then(J::as_array) {
            Some(a) if (2..=16).contains(&a.len()) => a.iter().map(|e| on_canvas(point(Some(e), why)?, why)).collect(),
            _ => Err(fail(why)),
        }
    };
    let list_of = |k: &str, most: usize| -> Result<&[J]> {
        match get(d, k) {
            None => Ok(&[]),
            Some(v) => match v.as_array() {
                Some(a) if a.len() <= most => Ok(a),
                _ => Err(fail("a list is wrong")),
            },
        }
    };
    for c in list_of("cuts", 4)? {
        let (ax, f, t) = (get(c, "axis"), get(c, "from"), get(c, "to"));
        let (Some(J::String(ax)), Some(f), Some(t)) = (ax, f, t) else { bail!(fail("a cut is wrong")) };
        if ax != "x" && ax != "y" {
            bail!(fail("a cut is wrong"));
        }
        let q = PartCut { axis_x: ax == "x", from: finite(f, "a cut is wrong")?, to: finite(t, "a cut is wrong")? };
        if q.from == q.to {
            bail!(fail("a cut is wrong"));
        }
        p.cuts.push(q);
    }
    for c in list_of("pins", 8)? {
        let l = line(get(c, "line"), "a pin's line is wrong")?;
        let (Some(n), Some(f)) = (get(c, "near"), get(c, "far")) else { bail!(fail("a pin has no near and far")) };
        let q = PartPin { line: l, near: finite(n, "a pin is wrong")?, far: finite(f, "a pin is wrong")? };
        if !(q.near >= 0. && q.far > q.near) {
            bail!(fail("a pin's near and far are wrong"));
        }
        p.pins.push(q);
    }
    if let Some(m) = get(d, "mask") {
        let o = on_canvas(point(get(m, "origin"), "its mask is wrong")?, "its mask is wrong")?;
        let size = point(get(m, "size"), "its mask is wrong")?;
        let (Some(st), Some(J::String(text))) = (get(m, "step"), get(m, "data")) else { bail!(fail("its mask is wrong")) };
        let n = size[0] * size[1];
        if !(size[0] >= 1. && size[1] >= 1. && size[0] == size[0].floor() && size[1] == size[1].floor() && n <= 16384.) {
            bail!(fail("its mask's size is wrong"));
        }
        let mut ok = false;
        if text.len() == 4 * (n / 3.).ceil() as usize {
            let step = super::clampd(finite(st, "its mask is wrong")?, 2., 64.);
            if let Some(data) = base64_decode(text).filter(|b| b.len() == n as usize) {
                p.mask = Some(PartMask { x0: o[0], y0: o[1], step, w: size[0] as i32, h: size[1] as i32, data });
                ok = true;
            }
        }
        if !ok {
            bail!(fail("its mask's data is not base64 of its size"));
        }
    }
    for g in list_of("avoid", 6)? {
        match g.as_str().and_then(Group::parse) {
            Some(q) => p.avoid.push(q as u8),
            None => bail!(fail("its avoid is wrong")),
        }
    }
    for r in ranges_of(kind) {
        let v = match get(d, r.name) {
            Some(v) => super::clampd(finite(v, "a field is not a number")?, r.lo, r.hi),
            None => r.def,
        };
        *(r.field)(&mut p) = v;
    }
    match kind {
        PartKind::Ear => {
            p.spine = line(get(d, "spine"), "its spine is wrong")?;
            let len: f64 = p.spine.windows(2).map(|s| (s[1][0] - s[0][0]).hypot(s[1][1] - s[0][1])).sum();
            if !(len >= 4.) {
                bail!(fail("its spine is shorter than 4 px"));
            }
            p.width = above(point(get(d, "width"), "its width is wrong")?, "its width is wrong")?;
            for v in &mut p.width {
                *v = v.min(side);
            }
            if let Some(ev) = get(d, "twitch_every") {
                let q = point(Some(ev), "its twitch_every is wrong")?;
                let a = super::clampd(q[0], 1., 120.);
                p.twitch_every = [a, super::clampd(q[1], a, 120.)];
            }
        }
        PartKind::Cheek => {
            p.center = on_canvas(point(get(d, "center"), "its center is wrong")?, "its center is wrong")?;
            p.radius = above(point(get(d, "radius"), "its radius is wrong")?, "its radius is wrong")?;
            for v in &mut p.radius {
                *v = super::clampd(*v, 1., side);
            }
            let q = match get(d, "reach") {
                Some(r) => finite(r, "its reach is wrong")?,
                None => 0.16 * p.radius[0],
            };
            if !(q > 0.) {
                bail!(fail("its reach is wrong"));
            }
            p.reach = q.min(side);
        }
        PartKind::Mass => {
            let l = list_of("lobes", 2)?;
            if l.is_empty() {
                bail!(fail("it has no lobes"));
            }
            for e in l {
                let center = on_canvas(point(get(e, "center"), "a lobe is wrong")?, "a lobe is wrong")?;
                let mut radius = above(point(get(e, "radius"), "a lobe is wrong")?, "a lobe is wrong")?;
                for v in &mut radius {
                    *v = super::clampd(*v, 1., side);
                }
                p.lobes.push(Lobe { center, radius });
            }
            p.lobes.sort_by(|a, b| a.center[0].partial_cmp(&b.center[0]).unwrap_or(std::cmp::Ordering::Equal));
            let mx = get(d, "max").ok_or_else(|| fail("its max is wrong"))?;
            let mxv = finite(mx, "its max is wrong")?;
            if !(mxv > 0.) {
                bail!(fail("its max is wrong"));
            }
            p.max = mxv.min(side);
            if let Some(v) = get(d, "breath") {
                p.breath = super::clampd(finite(v, "its breath is wrong")?, 0., side / 50.);
            }
            if let Some(v) = get(d, "talk") {
                p.talk = super::clampd(finite(v, "its talk is wrong")?, 0., side / 2.);
            }
            let three = |k: &str, def: Vec3, lo: f64, hi: f64| -> Result<Vec3> {
                let Some(v) = get(d, k) else { return Ok(def) };
                match v.as_array() {
                    Some(a) if a.len() == 3 => {
                        let mut q = [0.; 3];
                        for i in 0..3 {
                            q[i] = super::clampd(finite(&a[i], "three numbers are wrong")?, lo, hi);
                        }
                        Ok(q)
                    }
                    _ => Err(fail("three numbers are wrong")),
                }
            };
            p.head = three("head", [0., 0., 0.], 0., side / 50.)?;
            p.band = three("band", [1.2, 0.9, 0.9], 0.2, 3.)?;
            p.pair_hz = 0.92;
            p.pair_gain = 0.9;
            if let Some(v) = get(d, "pair") {
                if !v.is_object() {
                    bail!(fail("its pair is wrong"));
                }
                if let Some(q) = get(v, "hz") {
                    p.pair_hz = super::clampd(finite(q, "its pair is wrong")?, 0.7, 1.);
                }
                if let Some(q) = get(v, "gain") {
                    p.pair_gain = super::clampd(finite(q, "its pair is wrong")?, 0.5, 1.);
                }
            }
        }
    }
    Ok(p)
}

fn id_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 64 && b[0].is_ascii_alphabetic() && b[1..].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

fn read_parts(raw: Option<&J>, m: &mut ModelDef) {
    let Some(raw) = raw else { return };
    let Some(items) = raw.as_array().filter(|a| a.len() <= 32) else {
        m.warnings.push("rig.parts is not a list of at most 32: none of it is played".into());
        return;
    };
    let mut ids = BTreeSet::new();
    let mut count = [0; 3];
    let most = [8, 4, 2];
    let mut mask_bytes = 0usize;
    for d in items {
        let Some(J::String(ks)) = get(d, "kind") else { continue };
        let kind = match ks.as_str() {
            "ear" => PartKind::Ear,
            "cheek" => PartKind::Cheek,
            "mass" => PartKind::Mass,
            _ => continue,
        };
        if let Some(n) = get(d, "needs") {
            let known = n.as_array().is_some_and(|a| a.len() <= 16 && a.iter().all(|f| f.as_str().is_some_and(|f| known_field(kind, f))));
            if !known {
                // A part for a newer player.
                continue;
            }
        }
        let id = match get(d, "id") {
            Some(J::String(s)) if id_ok(s) && !ids.contains(s) => s.clone(),
            _ => {
                m.warnings.push("a part has no valid id".into());
                continue;
            }
        };
        let result = read_part(d, kind, &id, m.canvas_w, m.canvas_h).and_then(|p| {
            let bytes = mask_bytes + p.mask.as_ref().map_or(0, |q| q.data.len());
            if count[kind as usize] >= most[kind as usize] || bytes > 65536 {
                bail!("part {} is not played: too many parts", p.id);
            }
            Ok((p, bytes))
        });
        match result {
            Ok((p, bytes)) => {
                mask_bytes = bytes;
                count[kind as usize] += 1;
                ids.insert(p.id.clone());
                m.rig.parts.push(p);
            }
            Err(e) => m.warnings.push(e.to_string()),
        }
    }
}

fn read_rig(r: Option<&J>, m: &mut ModelDef) -> Result<()> {
    let Some(r) = r else { return Ok(()) };
    if !r.is_object() {
        bail!(bad("rig is not an object"));
    }
    let x = &mut m.rig;
    opt(r, "yaw", &mut x.yaw, "rig")?;
    opt(r, "pitch", &mut x.pitch, "rig")?;
    opt(r, "roll", &mut x.roll, "rig")?;
    opt(r, "bulge", &mut x.bulge, "rig")?;
    opt(r, "bulge_shape", &mut x.bulge_shape, "rig")?;
    opt(r, "hair_limit", &mut x.hair_limit, "rig")?;
    opt(r, "wind", &mut x.wind, "rig")?;
    opt(r, "breath", &mut x.breath, "rig")?;
    opt(r, "sway", &mut x.sway, "rig")?;
    opt(r, "brow", &mut x.brow, "rig")?;
    opt(r, "pitch_ease", &mut x.pitch_ease, "rig")?;
    opt_some(r, "jaw", &mut x.jaw, "rig")?;
    if let Some(v) = get(r, "bulge_extent") {
        x.bulge_extent = nums(v, 3, 5, "rig.bulge_extent")?;
    }
    if let Some(v) = get(r, "drift") {
        x.drift = fixed::<2>(v, "rig.drift")?;
    }
    opt_fixed::<3>(r, "hair_drive", &mut x.hair_drive, "rig")?;
    if let Some(b) = get(r, "body") {
        opt(b, "yaw", &mut x.body_yaw, "rig.body")?;
        opt(b, "roll", &mut x.body_roll, "rig.body")?;
        opt(b, "breath", &mut x.body_breath, "rig.body")?;
    }
    if let Some(n) = get(r, "neck") {
        opt_some(n, "twist", &mut x.neck_twist, "rig.neck")?;
        opt(n, "reach", &mut x.neck_reach, "rig.neck")?;
    }
    opt_some(r, "lattice", &mut x.lattice, "rig")?;
    if let Some(l) = x.lattice
        && !(l == l.floor() && (6. ..=256.).contains(&l))
    {
        bail!(bad("rig.lattice is not a whole number from 6 to 256"));
    }
    if let Some(h) = get(r, "hair") {
        if let Some(v) = get(h, "front") {
            x.hair_front = fixed::<5>(v, "rig.hair.front")?;
        }
        if let Some(v) = get(h, "back") {
            x.hair_back = fixed::<5>(v, "rig.hair.back")?;
        }
        if let Some(v) = get(h, "side") {
            x.hair_side = Some(fixed::<5>(v, "rig.hair.side")?);
        }
    }
    for c in list(get(r, "chains"), limits::CHAINS, "rig.chains")? {
        let mut q = ChainDef { id: str_(c, "id", "a chain")?, ..ChainDef::default() };
        if q.id.is_empty() {
            bail!(bad("a chain has no id"));
        }
        let what = format!("chain {}", cut(&q.id));
        for p in list(get(c, "points"), limits::POINTS, &format!("{what}'s points"))? {
            q.points.push(fixed::<2>(p, &format!("{what}'s points"))?);
        }
        if q.points.len() < 2 {
            bail!(bad(format!("{what} has fewer than two points")));
        }
        let k = get(c, "k").ok_or_else(|| bad(format!("{what} has no k")))?;
        q.k = fixed::<2>(k, &format!("{what}'s k"))?;
        q.damp = need(c, "damp", &what)?;
        q.drive = need(c, "drive", &what)?;
        q.hang = need(c, "hang", &what)?;
        q.wind = need(c, "wind", &what)?;
        opt(c, "depth", &mut q.depth, &what)?;
        opt_some(c, "freq", &mut q.freq, &what)?;
        opt_some(c, "limit", &mut q.limit, &what)?;
        opt_some(c, "sigma", &mut q.sigma, &what)?;
        opt_some(c, "reach", &mut q.reach, &what)?;
        q.to_body = str_(c, "attach", &what)? == "body";
        if let Some(w) = weights(c, "bias", &what)? {
            q.bias = w.into_iter().collect();
        }
        x.chains.push(q);
    }
    read_parts(get(r, "parts"), m);
    Ok(())
}

fn read_layers(root: &J, v4: bool, m: &mut ModelDef) -> Result<()> {
    let layers = list(get(root, "layers"), limits::LAYERS, "layers")?;
    if layers.is_empty() {
        bail!(bad("it has no layers"));
    }
    let (w, h, cell) = (m.canvas_w, m.canvas_h, m.lattice());
    let mut images = 0;
    for l in layers {
        let mut q = LayerDef { id: str_(l, "id", "a layer")?, ..LayerDef::default() };
        if q.id.is_empty() {
            bail!(bad("a layer has no id"));
        }
        let what = format!("layer {}", cut(&q.id));
        q.name = if v4 { pick_label(&labels_of(get(l, "label")), "en", &q.id) } else { str_(l, "name", &what)? };
        q.x = need(l, "x", &what)?;
        q.y = need(l, "y", &what)?;
        q.w = need(l, "w", &what)?;
        q.h = need(l, "h", &what)?;
        if !(q.w > 0. && q.h > 0.) || q.x < -w || q.y < -h || q.x + q.w > 2. * w || q.y + q.h > 2. * h {
            bail!(bad(format!("{what}'s box is out of range")));
        }
        q.texture = str_(l, "texture", &what)?;
        q.mask = str_(l, "mask", &what)?;
        q.talk = str_(l, "talk", &what)?;
        q.brow_tex = str_(l, "brow_tex", &what)?;
        q.frames = strs(l, "frames", limits::IMAGES, &what)?;
        q.visemes = strs(l, "visemes", limits::IMAGES, &what)?;
        if q.texture.is_empty() {
            bail!(bad(format!("{what} has no texture")));
        }
        for p in [&q.texture, &q.mask, &q.talk, &q.brow_tex].into_iter().chain(&q.frames) {
            if p.is_empty() {
                continue;
            }
            if !(if v4 { image_path(p) } else { inside_path(p) }) {
                let shown = String::from_utf8_lossy(&p.as_bytes()[..p.len().min(80)]).into_owned();
                bail!(bad(format!("{what}: \"{shown}\" is not a path inside the package")));
            }
            images += 1;
            if images > limits::IMAGES {
                bail!(bad("it names too many images"));
            }
        }
        q.group = Group::parse(&str_(l, "group", &what)?).ok_or_else(|| bad(format!("{what}'s group is not one a player knows")))?;
        q.role = str_(l, "role", &what)?;
        q.clip = str_(l, "clip", &what)?;
        q.brows = str_(l, "brows", &what)?;
        q.toggle = str_(l, "toggle", &what)?;
        q.param = str_(l, if v4 { "expression" } else { "param" }, &what)?;
        opt(l, "depth", &mut q.depth, &what)?;
        opt_some(l, "fall", &mut q.fall, &what)?;
        opt_some(l, "fall_end", &mut q.fall_end, &what)?;
        opt_fixed::<2>(l, "range", &mut q.range, &what)?;
        opt_fixed::<2>(l, "rigid", &mut q.rigid, &what)?;
        opt_fixed::<2>(l, "pivot", &mut q.pivot, &what)?;
        q.blush = weights(l, "blush", &what)?;
        q.show = weights(l, "show", &what)?;
        q.hide = weights(l, "hide", &what)?;
        q.toggle_show = weights(l, "toggle_show", &what)?;
        if let Some(v) = get(l, "webp") {
            q.webp = v.as_bool() == Some(true);
        }
        q.bones = strs(l, "bones", limits::CHAINS, &what)?;
        if q.bones.iter().collect::<BTreeSet<_>>().len() != q.bones.len() {
            bail!(bad(format!("{what} names a chain twice")));
        }
        m.layers.push(q);
    }
    let bangs = m.layers.iter().find(|l| l.group == Group::HairFront).map_or(0, |l| l.bones.len());
    let (mut vertices, mut skinned, mut read) = (0., 0., 0.);
    for l in &m.layers {
        let v = (((l.x + l.w) / cell).ceil() - (l.x / cell).floor() + 1.) * (((l.y + l.h) / cell).ceil() - (l.y / cell).floor() + 1.);
        let over = l.id == "brows" || l.role == "expr_brows" || !l.brow_tex.is_empty();
        vertices += v;
        skinned += v * (l.bones.len() + if over { bangs } else { 0 }) as f64;
        if over {
            read += l.w * l.h;
        }
    }
    if vertices > limits::VERTICES || skinned > limits::SKINNED || read > limits::TEXELS {
        bail!(bad("its layers are too large"));
    }
    Ok(())
}

/// `readModel`: invalid input fails.
pub fn read_model(json: &[u8], lang: &str) -> Result<ModelDef> {
    if json.len() > limits::MODEL_JSON {
        bail!(bad("model.json is too large"));
    }
    let root: J = match serde_json::from_slice(json) {
        Ok(v @ J::Object(_)) => v,
        Ok(_) => bail!("LivLiv: model.json is not JSON: "),
        Err(e) => {
            let e = e.to_string();
            bail!("LivLiv: model.json is not JSON: {}", &e[..e.len().min(200)])
        }
    };
    let format = if get(&root, "format").is_some() { str_(&root, "format", "model")? } else { "livemaker-puppet".into() };
    let v4 = format == "livliv-model";
    if !v4 && format != "livemaker-puppet" {
        bail!("LivLiv: not a LivLiv model (format \"{}\")", cut(&format));
    }
    let mut version = if v4 { 0. } else { 3. };
    opt(&root, "version", &mut version, "model")?;
    if if v4 { !(version >= 1.) } else { version > 3. } {
        bail!(bad("its version is wrong"));
    }
    if version > 4. {
        bail!("LivLiv: this model is a newer format version than this player reads");
    }
    let mut m = ModelDef {
        name: str_(&root, "name", "model")?,
        version: version as i32,
        canvas_w: 0.,
        canvas_h: 0.,
        anchors: Anchors::default(),
        layers: vec![],
        rig: Rig::default(),
        tuning: Tuning::default(),
        brow_style: BrowStyle::default(),
        toggles: vec![],
        expressions: vec![],
        profile_id: String::new(),
        profile_facing: String::new(),
        has_profile: false,
        profile_glasses: false,
        open_shut: false,
        keyforms: String::new(),
        watermark: String::new(),
        watermark_text: String::new(),
        watermark_center: true,
        author: String::new(),
        license: String::new(),
        license_text: String::new(),
        warnings: vec![],
    };
    if v4 {
        for f in strs(&root, "requires", 256, "model")? {
            if f != "full_body" && f != "toggles" {
                bail!("LivLiv: this model needs {}, which this player does not have", cut(&f));
            }
        }
    }
    let c = get(&root, "canvas").ok_or_else(|| bad("it has no canvas"))?;
    let size = fixed::<2>(c, "canvas")?;
    (m.canvas_w, m.canvas_h) = (size[0], size[1]);
    if !(size[0] > 0. && size[1] > 0. && size[0] <= limits::CANVAS && size[1] <= limits::CANVAS) {
        bail!(bad("its canvas is out of range"));
    }
    let a = get(&root, "anchors").ok_or_else(|| bad("it has no anchors"))?;
    read_anchors(a, &mut m)?;
    read_rig(get(&root, "rig"), &mut m)?;
    read_layers(&root, v4, &mut m)?;
    if let Some(t) = get(&root, "tuning") {
        for i in &TUNING_INFOS {
            let Some(v) = get(t, if v4 { i.snake } else { i.name }) else { continue };
            let q = num(v, &format!("tuning.{}", i.name))?;
            if q >= 0. {
                *(i.field)(&mut m.tuning) = q;
            }
        }
    }
    if let Some(b) = get(&root, "brow_style") {
        if let Some(v) = get(b, "over_bangs_alpha") {
            let q = num(v, "brow_style.over_bangs_alpha")?;
            if !(0. ..=1.).contains(&q) {
                bail!(bad("brow_style.over_bangs_alpha is not a number in 0..1"));
            }
            if q < 1. {
                m.brow_style.over_bangs_alpha = Some(q);
            }
        }
        if let Some(v) = get(b, "curve") {
            let q = fixed::<3>(v, "brow_style.curve")?;
            if q.iter().any(|e| !(-1. ..=1.).contains(e)) {
                bail!(bad("brow_style.curve values must be in -1..1"));
            }
            if q.iter().any(|&e| e != 0.) {
                m.brow_style.curve = Some(q);
            }
        }
    }
    for t in list(get(&root, "toggles"), limits::EXPRESSIONS, "toggles")? {
        let mut d = ToggleDef { id: str_(t, "id", "a toggle")?, group: str_(t, "group", "a toggle")?, on: true, label: String::new() };
        if d.id.is_empty() || d.id.len() > 64 {
            bail!(bad("a toggle has no valid id"));
        }
        if let Some(v) = get(t, "default") {
            d.on = v.as_bool().ok_or_else(|| bad("a toggle's default is not a boolean"))?;
        }
        d.label = pick_label(&labels_of(get(t, "label")), lang, &d.id);
        m.toggles.push(d);
    }
    for e in list(get(&root, "expressions"), limits::EXPRESSIONS, "expressions")? {
        let mut d = ExpressionDef { id: str_(e, "id", "an expression")?, ..ExpressionDef::default() };
        if d.id.is_empty() {
            bail!(bad("an expression has no id"));
        }
        let l = get(e, "label");
        d.labels = labels_of(if v4 { l } else { get(e, "labels") });
        d.label = if v4 {
            pick_label(&d.labels, lang, &d.id)
        } else {
            l.and_then(J::as_str).map_or_else(|| d.id.clone(), str::to_owned)
        };
        m.expressions.push(d);
    }
    if let Some(p) = get(&root, "profile") {
        m.has_profile = true;
        m.profile_id = str_(p, "id", "profile")?;
        m.open_shut = str_(p, "eyelids", "profile")? == "open_shut";
        let input = if v4 { Some(p) } else { get(p, "class").and_then(|c| get(c, "input")) };
        if let Some(i) = input {
            m.profile_facing = str_(i, "facing", "profile")?;
            m.profile_glasses = get(i, "glasses").and_then(J::as_bool) == Some(true);
        }
    }
    if v4 {
        if let Some(f) = get(&root, "files") {
            m.keyforms = str_(f, "keyforms", "files")?;
        }
        if let Some(meta) = get(&root, "meta") {
            if let Some(w) = get(meta, "watermark") {
                let k = str_(w, "kind", "watermark")?;
                if k == "livliv" || k == "text" {
                    m.watermark = k;
                }
                m.watermark_text = str_(w, "text", "watermark")?;
                m.watermark_center = get(w, "center").and_then(J::as_bool) != Some(false);
            }
            if let Some(w) = get(meta, "author") {
                m.author = str_(w, "name", "author")?;
            }
            if let Some(w) = get(meta, "license") {
                m.license = str_(w, "id", "license")?;
                m.license_text = str_(w, "text", "license")?;
            }
        }
    } else {
        m.keyforms = str_(&root, "keyforms", "model")?;
        m.watermark_text = str_(&root, "watermark", "model")?;
        m.watermark = match m.watermark_text.as_str() {
            "" => String::new(),
            "LivLiv" => "livliv".into(),
            _ => "text".into(),
        };
    }
    if m.watermark == "text" && m.watermark_text.is_empty() {
        m.watermark.clear();
    }
    if !m.keyforms.is_empty() && !inside_path(&m.keyforms) {
        bail!(bad("keyforms is not a path inside the package"));
    }
    Ok(m)
}

/// `readKeyforms`: `None` for a shape it cannot read.
pub fn read_keyforms(json: &[u8]) -> Option<Arc<Keyforms>> {
    if json.is_empty() || json.len() > limits::KEYFORMS {
        return None;
    }
    let root: J = serde_json::from_slice(json).ok().filter(J::is_object)?;
    let at = "keyforms";
    let need = |k: &str| need(&root, k, at).ok();
    if need("version")? != 1. {
        return None;
    }
    let (cols, rows) = (need("cols")?, need("rows")?);
    if !(cols >= 2. && rows >= 2. && cols <= 4096. && rows <= 4096. && cols * rows <= 4194304. && cols == cols.floor() && rows == rows.floor()) {
        return None;
    }
    let mut k = Keyforms { cols: cols as i32, rows: rows as i32, cell: need("cell")?, units: need("units")?, turn: need("turn")?, nod: need("nod")?, hermite: false, keys: vec![], mask: BTreeMap::new() };
    if !(k.cell > 0. && k.units > 0. && k.turn > 0. && k.nod > 0.) {
        return None;
    }
    k.hermite = str_(&root, "interp", at).ok()? == "hermite";
    let n = k.cols as usize * k.rows as usize;
    // Each distinct string is decoded once.
    let mut seen: BTreeMap<String, Arc<Vec<i16>>> = BTreeMap::new();
    let mut field = |v: &J| -> Option<Arc<Vec<i16>>> {
        let s = v.as_str()?;
        if let Some(f) = seen.get(s) {
            return Some(f.clone());
        }
        let b = base64_decode(s).filter(|b| b.len() == 4 * n)?;
        let f = Arc::new(b.chunks_exact(2).map(|q| i16::from_le_bytes([q[0], q[1]])).collect::<Vec<_>>());
        seen.insert(s.to_owned(), f.clone());
        Some(f)
    };
    for key in list(get(&root, "keys"), 32, at).ok()? {
        let p = str_(key, "param", at).ok()?;
        let param = match p.as_str() {
            "angleX" => 0,
            "angleY" => 1,
            "diag" => 2,
            _ => return None,
        };
        let value = need_of(key, "value", at)?;
        if param != 2 && value == 0. {
            return None;
        }
        let f = get(key, "fields")?.as_object()?;
        let mut fields = BTreeMap::new();
        for (name, e) in f {
            fields.insert(name.clone(), field(e)?);
        }
        let same = strs(key, "same", 1024, at).ok()?;
        k.keys.push(KeyformKey { param, value, fields, same });
    }
    if let Some(mk) = get(&root, "mask") {
        for (name, e) in mk.as_object()? {
            let b = base64_decode(e.as_str()?).filter(|b| b.len() == n)?;
            k.mask.insert(name.clone(), Arc::new(b));
        }
    }
    Some(Arc::new(k))
}
fn need_of(o: &J, k: &str, what: &str) -> Option<f64> {
    need(o, k, what).ok()
}

struct Bilinear {
    c: i32,
    r: i32,
    tx: f64,
    ty: f64,
}
impl Keyforms {
    fn at(&self, x: f64, y: f64) -> Bilinear {
        let gx = (f64::from(self.cols) - 1.001).min(0f64.max(x / self.cell));
        let gy = (f64::from(self.rows) - 1.001).min(0f64.max(y / self.cell));
        let (c, r) = (gx.floor() as i32, gy.floor() as i32);
        Bilinear { c, r, tx: gx - f64::from(c), ty: gy - f64::from(r) }
    }
    pub fn sample(&self, f: &[i16], x: f64, y: f64) -> Vec2 {
        let b = self.at(x, y);
        let mut o = [0.; 2];
        for (k, ok) in o.iter_mut().enumerate() {
            let v = |c: i32, r: i32| f64::from(f[2 * (r as usize * self.cols as usize + c as usize) + k]);
            *ok = ((v(b.c, b.r) * (1. - b.tx) + v(b.c + 1, b.r) * b.tx) * (1. - b.ty) + (v(b.c, b.r + 1) * (1. - b.tx) + v(b.c + 1, b.r + 1) * b.tx) * b.ty) * self.units;
        }
        o
    }
    pub fn sample_mask(&self, m: &[u8], x: f64, y: f64) -> f64 {
        let b = self.at(x, y);
        let v = |c: i32, r: i32| f64::from(m[r as usize * self.cols as usize + c as usize]);
        ((v(b.c, b.r) * (1. - b.tx) + v(b.c + 1, b.r) * b.tx) * (1. - b.ty) + (v(b.c, b.r + 1) * (1. - b.tx) + v(b.c + 1, b.r + 1) * b.tx) * b.ty) / 255.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model() -> J {
        json!({"format":"livliv-model","version":4,"canvas":[64,64],
            "anchors":{"head":{"cx":32,"cy":20,"rx":12,"ry":14},"face":[20,8,44,34],
                "neck_y":36,"top_y":4,"bottom_y":60,"hair_root_y":8},
            "layers":[{"id":"face","x":0,"y":0,"w":64,"h":64,"texture":"textures/face.png","group":"head"}]})
    }

    #[test]
    fn a_valid_model_reads_and_lenient_inputs_fail() {
        let m = read_model(model().to_string().as_bytes(), "ja").unwrap();
        assert_eq!((m.version, m.layers[0].group, m.lattice()), (4, Group::Head, 6.));
        let mut j = model();
        j["layers"][0].as_object_mut().unwrap().remove("group");
        let e = read_model(j.to_string().as_bytes(), "ja").unwrap_err().to_string();
        assert_eq!(e, "LivLiv: model is not valid: layer face's group is not one a player knows");
        let mut j = model();
        j["anchors"]["head"].as_object_mut().unwrap().remove("rx");
        assert!(read_model(j.to_string().as_bytes(), "ja").unwrap_err().to_string().contains("anchors.head.rx is missing"));
        let mut j = model();
        j["anchors"].as_object_mut().unwrap().remove("face");
        assert!(read_model(j.to_string().as_bytes(), "ja").unwrap_err().to_string().contains("its anchors are missing"));
        let mut j = model();
        j["layers"][0]["texture"] = json!("../face.png");
        assert!(read_model(j.to_string().as_bytes(), "ja").unwrap_err().to_string().contains("is not a path inside the package"));
    }

    #[test]
    fn labels_follow_the_language_order() {
        let l: Labels = [("en", "Smile"), ("ja", "笑顔"), ("zh-Hant", "微笑")].into_iter().map(|(a, b)| (a.into(), b.into())).collect();
        assert_eq!(pick_label(&l, "ja", "x"), "笑顔");
        assert_eq!(pick_label(&l, "zh-TW", "x"), "微笑");
        assert_eq!(pick_label(&l, "fr", "x"), "Smile");
        assert!(image_path("textures/a.png") && !image_path("textures/.png") && !image_path("textures/a/b.png"));
    }

    #[test]
    fn keyforms_sample_bilinear_offsets() {
        let n = 4;
        let mut b = Vec::new();
        for i in 0..n {
            b.extend_from_slice(&(i as i16 * 10).to_le_bytes());
            b.extend_from_slice(&0i16.to_le_bytes());
        }
        use std::fmt::Write;
        let mut s = String::new();
        let t = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        for c in b.chunks(3) {
            let v = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for k in 0..4 {
                if k <= c.len() {
                    s.write_char(t[(v >> (18 - 6 * k) & 63) as usize] as char).unwrap();
                } else {
                    s.push('=');
                }
            }
        }
        let j = json!({"version":1,"cols":2,"rows":2,"cell":10,"units":0.5,"turn":30,"nod":20,
            "keys":[{"param":"angleX","value":30,"fields":{"face":s}}]});
        let k = read_keyforms(j.to_string().as_bytes()).unwrap();
        let f = &k.keys[0].fields["face"];
        assert_eq!(k.sample(f, 0., 0.), [0., 0.]);
        assert!((k.sample(f, 5., 0.)[0] - 2.5).abs() < 1e-9);
    }
}
