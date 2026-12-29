// SPDX-License-Identifier: MPL-2.0
//! Cotopha object mode. VM PCs are byte offsets into the image record.
mod save;
use crate::{
    image::{Image, Reader, Text},
    value::Value,
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Debug, PartialEq)]
pub(crate) enum Movie {
    Open(Text),
    Close,
    Play(bool),
    Stop,
    IsPlaying,
    Seek(u64),
    Current,
    Total,
    Duration,
}
#[derive(Debug, PartialEq)]
pub(crate) enum Effect {
    Next,
    Halt,
    Sleep(u64),
    LoadImage(Arc<u32>, Text),
    SkinImage(Arc<u32>, Text),
    Draw(Arc<u32>, Arc<u32>, Box<Draw>),
    Sound(Arc<u32>, Sound),
    Movie(Arc<u32>, Movie),

    Trace(Text),
    LocalTime,
    Thumbnail(usize, Arc<u32>, [u32; 2]),
    OpenFile(usize, Text),
    Commit(usize, Text, Vec<u8>, u64, i64, i64),
    Exists(Text),
    LoadSkin(usize, Text),
    FontList(usize, i64),
    MountArchive(Text, Text),
    EnableArchive(Text, bool),
    Message {
        message: Text,
        caption: Text,
        style: i64,
    },
}

#[derive(Debug, PartialEq)]
pub(crate) enum Sound {
    Load(Text),
    Release,
    Volume([f32; 2]),
    Envelope([[f32; 3]; 4], u64),
    CancelEnvelope,
    PendingEnvelope,
    Play(i64, i32),
    Stop,
    Pause(bool),
    Playing,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Draw {
    pub frame: i32,
    pub clip: Option<[i32; 4]>,
    pub position: [f32; 2],
    pub scale: [f32; 2],
    pub angle: f32,
    pub alpha: u8,
}
#[derive(Default)]
struct Scope {
    label: Text,
    catch: Option<usize>,
    base: usize,
    names: BTreeMap<Text, usize>,
}
#[derive(Default)]
struct Frame {
    resume: usize,
    base: usize,
    scopes: Vec<Scope>,
    args: Vec<Value>,
}

#[derive(Default)]
pub(crate) struct Fiber {
    callback: Option<([i32; 2], bool)>,
    owner: Option<usize>,
    wake: u64,
    quantum: u8,
    event_wait: Option<(usize, Option<u64>)>,
    event_result: Option<i64>,
    join: Option<(usize, Option<u64>)>,
    startup: Vec<usize>,
    command_wait: Option<(u32, usize, bool, Option<u64>)>,
    input_wait: Option<(usize, usize, Option<u64>)>,
    pub pc: usize,
    stack: Vec<Value>,
    frame: Frame,
    callers: Vec<Frame>,
    pub result: Option<Value>,
    pub halted: bool,
}
pub(crate) struct Vm {
    pub task: Fiber,
    index: crate::value::TextIndex,
    mouse: Option<(std::sync::Weak<u32>, usize)>,
    mouse_pos: [i32; 2],
    mouse_down: [bool; 2],
    callbacks: std::collections::VecDeque<Fiber>,
    queue: std::collections::VecDeque<Fiber>,
    events: BTreeMap<usize, bool>,
    results: BTreeMap<usize, Value>,
    image: Arc<Image>,
    pub variables: crate::image::Variables,
    filters: BTreeMap<usize, crate::filter::Filter>,
    pub skins: BTreeMap<usize, crate::form::Skin>,
    writable: BTreeMap<usize, Text>,
    previews: std::collections::BTreeSet<usize>,
    memory_files: std::collections::BTreeSet<usize>,
    encodings: BTreeMap<usize, &'static encoding_rs::Encoding>,
    open_files: BTreeMap<usize, std::io::Cursor<Vec<u8>>>,
    pub steps: u64,
}

impl Vm {
    pub fn new(mut image: Image) -> Result<Self> {
        let mut startup = std::mem::take(&mut image.startup);
        let pc = startup.pop().context("empty CSX program")?;
        Ok(Self {
            variables: std::mem::take(&mut image.variables),
            image: Arc::new(image),
            index: Default::default(),
            task: Fiber {
                startup,
                pc,
                ..Fiber::default()
            },
            mouse: None,
            mouse_pos: [0; 2],
            mouse_down: [false; 2],
            callbacks: Default::default(),
            queue: Default::default(),
            events: Default::default(),
            results: Default::default(),
            filters: BTreeMap::new(),
            skins: BTreeMap::new(),
            open_files: BTreeMap::new(),
            writable: Default::default(),
            previews: Default::default(),
            memory_files: Default::default(),
            encodings: BTreeMap::new(),
            steps: 0,
        })
    }
    fn base(&self) -> usize {
        self.task
            .frame
            .scopes
            .last()
            .map_or(self.task.frame.base, |s| s.base + s.names.len())
    }
    fn pop(&mut self) -> Result<Value> {
        ensure!(
            self.task.stack.len() > self.base(),
            "operand stack underflow"
        );
        self.task.stack.pop().context("empty stack")
    }
    fn resolve(&self, mut v: Value) -> Result<Value> {
        for _ in 0..32 {
            v = match v {
                Value::Slot(i) => self
                    .variables
                    .slots
                    .get(i)
                    .context("invalid global reference")?
                    .clone(),
                Value::Ref(i) => self
                    .task
                    .stack
                    .get(i)
                    .context("invalid local reference")?
                    .clone(),
                other => return Ok(other),
            };
        }
        bail!("cyclic or deep Cotopha reference")
    }
    fn scalar(&mut self) -> Result<Value> {
        let v = self.pop()?;
        Ok(self.resolve(v)?.operand())
    }
    pub fn push(&mut self, v: Value) -> Result<()> {
        ensure!(
            self.task.stack.len() < self.image.stack_limit,
            "Cotopha stack limit"
        );
        self.task.stack.push(v);
        Ok(())
    }
    fn local(&mut self, name: Text, v: Value) -> Result<()> {
        ensure!(
            self.task.stack.len() == self.base(),
            "temporaries below new local"
        );
        let index = self.task.stack.len();
        let scope = self
            .task
            .frame
            .scopes
            .last_mut()
            .context("local outside Enter")?;
        ensure!(scope.names.insert(name, index).is_none(), "duplicate local");
        self.push(v)
    }
    fn default_value(&mut self, r: &mut Reader, ty: u8) -> Result<Value> {
        Ok(match ty {
            0 => {
                let class = r.literal(&self.image.constants)?;
                self.variables.create(&class, 0)?
            }
            9 => {
                let (class, _) = self.variables.class_at(r.word()?)?;
                self.variables.create(&class, 0)?
            }
            1 => Value::Null,
            2 => self.variables.new_array()?,
            3 => self.variables.new_hash()?,
            4 => Value::Int(0),
            5 | 19 | 20 => Value::Real(0.),
            10..=16 => Value::typed_integer(ty, 0)?,
            6 => Value::Str("".into()),
            _ => bail!("unsupported variable type {ty}"),
        })
    }
    fn selector(&self, r: &mut Reader, ty: u8) -> Result<Value> {
        Ok(match ty {
            4 => Value::Int(r.word()? as i32 as i64),
            6 => Value::Str(r.literal(&self.image.constants)?),
            _ => bail!("unsupported element selector {ty}"),
        })
    }
    fn load(&mut self, r: &mut Reader) -> Result<Value> {
        let mode = r.byte()?;
        let ty = r.byte()?;
        if mode == 2 {
            let base = self
                .task
                .frame
                .scopes
                .first()
                .context("this outside Enter")?
                .base;
            let this = self.resolve(Value::Ref(base))?;
            if ty == 1 {
                return Ok(this);
            }
            let Value::Table(id) = this else {
                bail!("non-structure this")
            };
            let key = self.selector(r, ty)?;
            return Ok(Value::Slot(self.variables.lookup(id, key)?));
        }
        if mode == 3 || mode == 4 {
            let table = usize::from(mode - 3);
            if ty == 1 {
                return Ok(Value::Table(table));
            }
            let key = self.selector(r, ty)?;
            return Ok(Value::Slot(self.variables.lookup(table, key)?));
        }
        if mode == 1 {
            let i = match ty {
                4 => {
                    let relative = r.word()? as i32;
                    let base = if relative < 0 {
                        self.task.stack.len()
                    } else {
                        self.task
                            .frame
                            .scopes
                            .first()
                            .context("no active scope")?
                            .base
                    };
                    base.checked_add_signed(relative as isize)
                        .context("invalid local index")?
                }
                6 => {
                    let name = r.literal(&self.image.constants)?;
                    *self
                        .task
                        .frame
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|s| s.names.get(&name))
                        .with_context(|| format!("unknown local {name}"))?
                }
                _ => bail!("local selector {ty}"),
            };
            ensure!(
                (self.task.frame.base..self.task.stack.len()).contains(&i),
                "local outside frame"
            );
            // A Reference parameter can alias a caller's lvalue until return.
            // Expose the original slot to mutating string and scalar methods.
            return Ok(match self.task.stack.get(i) {
                Some(v @ (Value::Slot(_) | Value::Ref(_))) => v.clone(),
                _ => Value::Ref(i),
            });
        }
        ensure!(mode == 0, "unsupported load mode {mode}");
        Ok(match ty {
            0..=3 | 9 => self.default_value(r, ty)?,
            4 | 15 => Value::Int(r.word()? as i32 as i64),
            5 => Value::Real(f64::from_le_bytes(r.take(8)?.try_into()?)),
            6 => Value::Str(r.literal(&self.image.constants)?),
            7 => Value::Int(i64::from_le_bytes(r.take(8)?.try_into()?)),
            10 | 11 => Value::Int(r.byte()? as i8 as i64),
            12 => Value::Int(r.byte()? as i64),
            13 => Value::Int(i16::from_le_bytes(r.take(2)?.try_into()?) as i64),
            14 => Value::Int(u16::from_le_bytes(r.take(2)?.try_into()?) as i64),
            16 => Value::Int(r.word()? as i64),
            _ => bail!("unsupported immediate type {ty}"),
        })
    }
    fn invoke(&mut self, r: &mut Reader, addr: usize, args: Vec<Value>) -> Result<()> {
        ensure!(self.task.callers.len() < 256, "Cotopha recursion limit");
        let frame = Frame {
            base: self.task.stack.len(),
            resume: r.at,
            args,
            ..Default::default()
        };
        self.task
            .callers
            .push(std::mem::replace(&mut self.task.frame, frame));
        r.at = addr;
        Ok(())
    }
    fn resource(&mut self, id: usize, name: &str, args: &[Value]) -> Result<Effect> {
        match (name, args) {
            ("LoadResource", [Value::Str(path)]) => {
                self.skins.remove(&id);
                return Ok(Effect::LoadSkin(id, path.clone()));
            }
            ("DeleteContents", []) => {
                self.skins.remove(&id);
            }
            ("CreateFormPage", [sprite, page]) => {
                let key = page.text()?;
                let Some(page) = self.skins.get(&id).and_then(|s| s.pages.get(&key)) else {
                    // A missing optional page returns an ESLError to the caller.
                    self.push(Value::Int(1))?;
                    return Ok(Effect::Next);
                };
                let form = page
                    .as_ref()
                    .map_err(|e| anyhow::anyhow!("form {key}: {e}"))?;
                self.variables.scene.form(**sprite.handle()?, form)?;
            }
            _ => bail!("unsupported ResourceManager.{name}/{}", args.len()),
        }
        self.push(Value::Int(0))?;
        Ok(Effect::Next)
    }
    fn vector(&mut self, t: usize, dimension: usize) -> Result<[f32; 3]> {
        let mut p = [0.; 3];
        for (key, axis) in ["x", "y", "z"].into_iter().zip(&mut p).take(dimension) {
            if key == "z" && self.variables.length(t)? == 2 {
                break;
            }
            let i = self.variables.lookup(t, Value::Str(key.into()))?;
            *axis = self.variables.slots[i].clone().operand().real()? as f32;
            ensure!(
                axis.is_finite() && axis.abs() <= 1.0e9,
                "invalid vector coordinate"
            );
        }
        Ok(p)
    }
    fn curve(
        &mut self,
        value: &Value,
        dimension: usize,
    ) -> Result<Option<Vec<crysirror_scene::animation::CubicBezierPath>>> {
        if matches!(value, Value::Null) {
            return Ok(None);
        }
        let Value::Table(t) = value else {
            bail!("invalid curve")
        };
        let count = self.variables.length(*t)?;
        ensure!(
            (4..=3073).contains(&count) && (count - 1) % 3 == 0,
            "invalid cubic chain length {count}"
        );
        let mut paths = Vec::with_capacity((count - 1) / 3);
        for start in (0..count - 1).step_by(3) {
            let mut control = [[0.; 3]; 4];
            for (j, p) in control.iter_mut().enumerate() {
                let slot = self.variables.lookup(*t, Value::Int((start + j) as i64))?;
                if dimension == 1 {
                    p[0] = self.variables.slots[slot].clone().operand().real()? as f32;
                } else {
                    let Value::Table(point) = self.variables.slots[slot] else {
                        bail!("invalid curve point")
                    };
                    *p = self.vector(point, dimension)?;
                }
            }
            let path = crysirror_scene::animation::CubicBezierPath { control };
            path.validate()?;
            paths.push(path);
        }
        Ok(Some(paths))
    }
    fn get_volume(&mut self, id: u32, left: Option<Value>, right: Option<Value>) -> Result<Effect> {
        for (out, gain) in [left, right]
            .into_iter()
            .zip(self.variables.scene.stereo(id)?)
        {
            let slot = match out {
                Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                _ => None,
            }
            .context("GetVolume requires two writable real arguments")?;
            ensure!(matches!(slot, Value::Real(_)), "invalid volume output");
            *slot = Value::Real(gain.into());
        }
        self.push(Value::Int(0))?;
        Ok(Effect::Next)
    }
    fn member(&mut self, id: u32, name: &str, args: &[Value], now: u64) -> Result<Effect> {
        if self.variables.scene.class(id)? == "MovieSprite" {
            let action = match (name, args) {
                ("OpenMovie", [path]) => Some(Movie::Open(path.text()?)),
                ("CloseMovie", []) => Some(Movie::Close),
                ("PlayMovie", a) if a.len() <= 2 => {
                    if let Some(mode) = a.get(1) {
                        mode.integer()?;
                    }
                    Some(Movie::Play(
                        a.first().map(Value::integer).transpose()?.unwrap_or(0) & 2 != 0,
                    ))
                }
                ("StopMovie", []) => Some(Movie::Stop),
                ("IsMoviePlaying", []) => Some(Movie::IsPlaying),
                ("SeekFrame", a) if a.len() <= 1 => Some(Movie::Seek(
                    a.first()
                        .map(Value::integer)
                        .transpose()?
                        .unwrap_or(0)
                        .try_into()?,
                )),
                ("GetCurrentFrame", []) => Some(Movie::Current),
                ("GetTotalFrame", []) => Some(Movie::Total),
                ("GetTotalTime", []) => Some(Movie::Duration),
                _ => None,
            };
            if let Some(action) = action {
                let owner = self
                    .variables
                    .scene
                    .owner_handle(id)?
                    .upgrade()
                    .context("released movie")?;
                return Ok(Effect::Movie(owner, action));
            }
        }

        if let (
            "SetEffectParameter",
            [Value::Table(t)] | [Value::Table(t), Value::Null | Value::Object(_)],
        ) = (name, args)
            && self.variables.scene.class(id)? == "SuperSprite"
            && self.variables.class_name(*t) == Some("EffectParam")
        {
            let slot = self.variables.lookup(*t, Value::Str("strType".into()))?;
            let kind = self.variables.slots[slot].text()?;
            let slot = self.variables.lookup(*t, Value::Str("nFlags".into()))?;
            let flags = self.variables.slots[slot].clone().operand().integer()?;
            self.variables.scene.set_color_effect(id, &kind, flags)?;
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if let ("SetBlendingEnvelope", [v @ Value::Table(_)]) = (name, args) {
            let segments = self.curve(v, 1)?.context("missing blend curve")?;
            self.variables.scene.blend_curve(id, segments)?;
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if let ("SetVolumeEnvelope", [v, ms]) = (name, args) {
            let path = self.curve(v, 2)?.context("missing volume curve")?;
            ensure!(path.len() == 1, "multi-segment audio envelope");
            let owner = self
                .variables
                .scene
                .owner_handle(id)?
                .upgrade()
                .context("expired audio object")?;
            return Ok(Effect::Sound(
                owner,
                Sound::Envelope(path[0].control, ms.integer()?.max(0) as u64),
            ));
        }
        if let ("Set3DViewCamera", [Value::Table(view), Value::Table(target), angle]) = (name, args)
        {
            let view = self.vector(*view, 3)?;
            let target = self.vector(*target, 3)?;
            self.variables
                .scene
                .camera(id, view, target, angle.real()? as f32)?;
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if let ("SetCameraCurve", [view, target, tail @ ..]) = (name, args) {
            let a = self.curve(view, 3)?;
            let b = self.curve(target, 3)?;
            ensure!(tail.len() <= 1, "SetCameraCurve arity");
            let roll = self.curve(tail.first().unwrap_or(&Value::Null), 1)?;
            self.variables.scene.rotation_curve(id, roll, true)?;
            self.variables.scene.camera_curves(id, a, b)?;
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if let ("SetBezierCurve", [position, tail @ ..]) = (name, args) {
            let motion = self.curve(position, 3)?;
            ensure!(tail.len() <= 2, "SetBezierCurve arity");
            let rotation = self.curve(tail.first().unwrap_or(&Value::Null), 1)?;
            let scale = self.curve(tail.get(1).unwrap_or(&Value::Null), 2)?;
            self.variables.scene.rotation_curve(id, rotation, false)?;
            self.variables.scene.scale_curve(id, scale)?;
            self.variables.scene.motion_curve(id, motion)?;
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if name == "GetNormalWindowPosition" && self.variables.scene.class(id)? == "Window" {
            ensure!((1..=2).contains(&args.len()), "window placement arity");
            for (arg, method) in args.iter().zip(["GetPosition", "GetDisplaySize"]) {
                let Value::Table(t) = arg else {
                    bail!("invalid window placement output")
                };
                let (Value::Fields(class, fields), _) =
                    self.variables.scene.call(id, method, &[], now)?
                else {
                    bail!("missing window placement")
                };
                self.variables.store_fields(*t, class, &fields)?;
            }
            self.push(Value::boolean(true))?;
            return Ok(Effect::Next);
        }
        if name == "SetMouseInterface" && self.variables.scene.class(id)? == "Window" {
            self.mouse = match args {
                [Value::Table(t)] if self.variables.mouse_offset(*t).is_some() => {
                    Some((self.variables.scene.owner_handle(id)?, *t))
                }
                [Value::Null] => None,
                _ => bail!("expected SpriteMouseInterface"),
            };
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }
        if let ("DrawImage", [src, Value::Table(param), rest @ ..]) = (name, args)
            && rest.len() <= 2
        {
            let vars = &mut self.variables;
            let source = src.handle()?.clone();
            if !vars.scene.writable(id)? {
                self.push(Value::Int(1))?;
                return Ok(Effect::Next);
            }
            let frame = rest
                .first()
                .map(Value::integer)
                .transpose()?
                .unwrap_or(0)
                .try_into()?;
            let mut field = |table, key: &str| -> Result<Value> {
                let slot = vars.lookup(table, Value::Str(key.into()))?;
                Ok(vars.slots[slot].clone().operand())
            };
            let clip = match rest.get(1) {
                Some(Value::Table(t)) => {
                    let mut rect = [0; 4];
                    for (dst, key) in rect.iter_mut().zip(["left", "top", "right", "bottom"]) {
                        *dst = field(*t, key)?.integer()?.try_into()?;
                    }
                    Some(rect)
                }
                None | Some(Value::Null) => None,
                _ => bail!("expected DrawImage rectangle"),
            };
            let flags = field(*param, "nFlags")?.integer()?;
            ensure!(
                matches!(flags & !0x4040, 0 | 0x88000000),
                "unsupported DrawImage flags {flags:#x}"
            );
            let unit = if flags & 64 != 0 { 65536. } else { 1. };
            let scale = [
                field(*param, "rHorzUnit")?.real()? as f32,
                field(*param, "rVertUnit")?.real()? as f32,
            ];
            let angle = (field(*param, "rRevAngle")?.real()? as f32).to_radians();
            ensure!(
                scale
                    .iter()
                    .all(|s| s.is_finite() && s.abs() <= 1024. && *s != 0.)
                    && angle.is_finite(),
                "invalid DrawImage transform"
            );
            let alpha = ((256 - field(*param, "nTransparency")?.integer()?.clamp(0, 256)) * 255
                / 256) as u8;
            let mut point = |key| -> Result<glam::Vec2> {
                let Value::Table(t) = field(*param, key)? else {
                    bail!("expected DrawImage point")
                };
                Ok(glam::vec2(
                    field(t, "x")?.integer()? as f32,
                    field(t, "y")?.integer()? as f32,
                ) / unit)
            };
            let position = (point("ptDstPos")?
                - glam::Mat2::from_angle(angle)
                    * (point("ptRevCenter")? * glam::Vec2::from(scale)))
            .to_array();
            return Ok(Effect::Draw(
                vars.scene
                    .owner_handle(id)?
                    .upgrade()
                    .context("expired draw receiver")?,
                source,
                Box::new(Draw {
                    frame,
                    clip,
                    position,
                    scale,
                    angle,
                    alpha,
                }),
            ));
        }
        if matches!(name, "GetParameter" | "SetParameter")
            && let [Value::Table(table)] = args
            && self.variables.class_name(*table) == Some("SpriteParam")
        {
            let vars = &mut self.variables;
            let (mut pos, mut alpha) = vars.scene.position_alpha(id)?;
            let read = name == "GetParameter";
            let mut flags = vars.scene.draw_flags(id)?;
            let mut projection = vars.scene.projection(id)?;
            // Static image sprites use the EGL image transform defaults.
            // Reject transforms outside the retained 2D subset on write.
            for (key, value) in [
                ("nFlags", flags),
                ("rHorzUnit", 1),
                ("rVertUnit", 1),
                ("rRevAngle", 0),
                ("rCrossingAngle", 90),
                ("rgbDimColor", 0),
                ("rgbLightColor", 0xffffff),
                ("rZOrder", 0),
                ("rgbColorParam1", 0),
                ("rZScale", 0),
                ("nTransparency", i64::from(alpha)),
            ] {
                let i = vars.lookup(*table, Value::Str(key.into()))?;
                if let Some(idx) = ["rHorzUnit", "rVertUnit", "rZOrder", "rZScale"]
                    .iter()
                    .position(|&s| s == key)
                {
                    if read {
                        vars.slots[i] = Value::Real(projection[idx] as f64);
                    } else {
                        projection[idx] = vars.slots[i].clone().operand().real()? as f32;
                    }
                } else if read {
                    vars.slots[i] = vars.slots[i].assign(Value::Int(value))?;
                } else if key == "nFlags" {
                    flags = vars.slots[i].clone().operand().integer()?;
                    // EGL flagMultiThreading is a scheduling hint, not a blend mode.
                    ensure!(
                        // EGL_DRAW_A_MOVE uses the retained sprite alpha channel.
                        matches!(flags & !0xc040, 0 | 0x88000000),
                        "unsupported SpriteParam flags {flags:#x}"
                    );
                } else if key == "nTransparency" {
                    alpha = vars.slots[i].clone().operand().integer()?.clamp(0, 256) as u16;
                } else {
                    ensure!(
                        vars.slots[i].clone().operand().real()? == value as f64,
                        "unsupported SpriteParam {key}"
                    );
                }
            }
            let mut center = vars.scene.center(id)?;
            for (key, coords) in [("ptDstPos", &mut pos), ("ptRevCenter", &mut center)] {
                let i = vars.lookup(*table, Value::Str(key.into()))?;
                let Value::Table(point) = vars.slots[i] else {
                    bail!("invalid SpriteParam point")
                };
                for (axis, coord) in ["x", "y"].into_iter().zip(coords) {
                    let slot = vars.lookup(point, Value::Str(axis.into()))?;
                    if read {
                        vars.slots[slot] =
                            vars.slots[slot].assign(Value::Int(i64::from(*coord)))?;
                    } else {
                        *coord = vars.slots[slot].clone().operand().integer()? as i32;
                    }
                }
            }
            if !read {
                vars.scene.set_center(id, center)?;
                vars.scene.set_projection(id, projection)?;
                vars.scene.set_draw_flags(id, flags)?;
                vars.scene.set_position_alpha(id, pos, alpha)?;
            }
            self.push(if read {
                Value::Table(*table)
            } else {
                Value::Int(0)
            })?;
            return Ok(Effect::Next);
        }
        if self.variables.scene.class(id)? == "MessageSprite" {
            match (name, args) {
                ("AttachMessageStyle", [Value::Table(manager), Value::Str(key)]) => {
                    let style = self
                        .skins
                        .get(manager)
                        .and_then(|s| s.text_styles.get(key))
                        .with_context(|| format!("unknown text style {key}"))?;
                    self.variables.scene.message_style(id, *style)?;
                    self.push(Value::Int(0))?;
                    return Ok(Effect::Next);
                }
                ("CreateMessage", [w, h, rest @ ..]) if rest.len() <= 2 => {
                    let view = match rest.first() {
                        Some(Value::Table(t)) if self.variables.class_name(*t) == Some("Rect") => {
                            let mut field = |key: &str| -> Result<i32> {
                                let i = self.variables.lookup(*t, Value::Str(key.into()))?;
                                Ok(self.variables.slots[i]
                                    .clone()
                                    .operand()
                                    .integer()?
                                    .try_into()?)
                            };
                            let x = field("left")?;
                            let y = field("top")?;
                            let right = i64::from(field("right")?)
                                .saturating_add(1)
                                .min(w.integer()?);
                            let bottom =
                                if rest.get(1).map(Value::truth).transpose()?.unwrap_or(false) {
                                    (i64::from(field("bottom")?) + 1).min(h.integer()?)
                                } else {
                                    h.integer()?
                                };
                            ensure!(
                                x >= 0
                                    && y >= 0
                                    && right > x as i64
                                    && bottom > y as i64
                                    && right <= 8192
                                    && bottom <= 8192,
                                "invalid message rectangle"
                            );
                            Some([x, y, right as i32 - x, bottom as i32 - y])
                        }
                        None | Some(Value::Null) => None,
                        _ => bail!("expected message Rect"),
                    };
                    let (value, _) = self.variables.scene.call(id, name, &args[..2], now)?;
                    self.variables.scene.message_view(id, view)?;
                    self.push(value)?;
                    return Ok(Effect::Next);
                }
                _ => {}
            }
        }
        if self.variables.scene.class(id)? == "Window" && name == "ProcessUserInput" {
            ensure!(args.len() <= 1, "Window.ProcessUserInput arity");
            let timeout = args.first().map(Value::integer).transpose()?.unwrap_or(30);
            // The host pumps the command queue on each tick. Return control
            // to it without blocking the render or device thread.
            self.push(Value::Int(0))?;
            return Ok(Effect::Sleep(timeout.max(0) as u64));
        }
        if self.variables.scene.class(id)? == "Window" && name == "GetCommand" {
            let [Value::Table(out), timeout, rest @ ..] = args else {
                bail!("Window.GetCommand arguments")
            };
            ensure!(
                rest.len() <= 1 && self.variables.class_name(*out) == Some("WndSpriteCmd"),
                "expected WndSpriteCmd"
            );
            let remove = rest.first().map(Value::integer).transpose()?.unwrap_or(1) != 0;
            let timeout = timeout.integer()? as u32;
            self.task.command_wait = Some((
                id,
                *out,
                remove,
                (timeout != u32::MAX).then(|| now.saturating_add(timeout as u64)),
            ));
            return self.poll_command(now);
        }
        let (result, effect) = self.variables.scene.call(id, name, args, now)?;
        if !matches!(effect, Effect::LoadImage(..) | Effect::Sound(..)) {
            self.push(result)?;
        }
        Ok(effect)
    }
    fn call(&mut self, r: &mut Reader, extended: bool, now: u64) -> Result<Effect> {
        let (mode, count, ty) = if extended {
            let count = r.word()?;
            ensure!(r.byte()? == 0, "unsupported ExCall address mode");
            (3, count, r.byte()?)
        } else {
            (r.byte()?, r.word()?, 6)
        };
        ensure!(count <= 256, "Cotopha argument limit");
        if ty == 4 {
            let addr = r.word()? as usize;
            let mut args = (0..count).map(|_| self.pop()).collect::<Result<Vec<_>>>()?;
            args.reverse();
            self.invoke(r, addr, args)?;
            return Ok(Effect::Next);
        }
        let receiver = self.task.stack.last().cloned();
        let output = self.task.stack.iter().rev().nth(1).cloned();
        let last = self.task.stack.iter().rev().nth(2).cloned();
        let mut args = (0..count)
            .map(|_| self.scalar())
            .collect::<Result<Vec<_>>>()?;
        if extended {
            args.reverse()
        }
        ensure!(ty == 6, "unsupported ExCall target {ty}");
        let name = r.literal(&self.image.constants)?;
        if !extended && matches!(r.data.get(r.at..r.at + 2), Some([9, 3])) {
            args.reverse();
            loop {
                while let Some(mut scope) = self.task.frame.scopes.pop() {
                    self.task.stack.truncate(scope.base);
                    if let Some(pc) = scope.catch.take() {
                        self.task.frame.scopes.push(scope);
                        self.task.frame.args = args;
                        r.at = pc;
                        return Ok(Effect::Next);
                    }
                }
                self.task.stack.truncate(self.task.frame.base);
                self.task.frame = self
                    .task
                    .callers
                    .pop()
                    .context("uncaught Cotopha exception")?;
            }
        }
        if !extended && matches!(r.data.get(r.at..r.at + 2), Some([9, 2])) {
            bail!("unsupported goto call {name}")
        }
        if mode == 2 {
            if let Some(Value::Object(id) | Value::Message(id)) = args.first()
                && &*name != "MessageBox"
            {
                if name.as_ref() == "GetVolume"
                    && count == 3
                    && self.variables.scene.class(**id)? == "Resource"
                {
                    return self.get_volume(**id, output, last);
                }
                return self.member(**id, &name, &args[1..], now);
            }
            if let Some(Value::Int(n)) = args.first() {
                self.integer_method(receiver, *n, &name, &args[1..])?;
                return Ok(Effect::Next);
            }
            if let Some(Value::Str(s)) = args.first() {
                self.string_method(receiver, output, s, &name, &args[1..])?;
                return Ok(Effect::Next);
            }
            if let Some(Value::Table(table)) = args.first()
                && let Some(class) = self.variables.class_name(*table)
            {
                if class == "InputFilter" {
                    return self.filter_call(*table, &name, &args[1..], now);
                }
                if class == "ResourceManager" {
                    return self.resource(*table, &name, &args[1..]);
                }
                if class == "Setup" {
                    return self.setup(&name, &args[1..]);
                }
                if class == "ThreadEvent" {
                    return self.event_call(*table, &name, &args[1..], now);
                }
                if class == "Thread" {
                    return self.thread_call(*table, &name, &args[1..], now);
                }
                if class == "File" {
                    return self.file_call(*table, &name, &args[1..], output, &mut r.at, now);
                }
                let addr = self
                    .variables
                    .method(*table, &name, args.len() - 1)?
                    .with_context(|| {
                        format!("unbound Cotopha method {class}.{name}/{}", args.len() - 1)
                    })?;
                self.invoke(r, addr, args)?;
                return Ok(Effect::Next);
            }
            if let Some(Value::Table(t)) = args.first()
                && matches!(
                    name.as_ref(),
                    "Push" | "Insert" | "Remove" | "Pop" | "Detach" | "Swap" | "IsEmpty"
                )
            {
                let result = self.variables.array_call(*t, &name, &args[1..])?;
                self.push(result)?;
                return Ok(Effect::Next);
            }
            if let [Value::Table(table)] = args.as_slice()
                && &*name == "GetLength"
            {
                self.push(Value::Int(self.variables.length(*table)? as i64))?;
                return Ok(Effect::Next);
            }
            ensure!(
                matches!(args.first(),Some(Value::Object(id)) if self.variables.scene.class(**id)?=="Window")
                    && &*name == "MessageBox",
                "unsupported member {name}"
            );
            ensure!((2..=4).contains(&args.len()), "Window.MessageBox arity");
            return Ok(Effect::Message {
                message: args[1].text()?,
                caption: args
                    .get(2)
                    .map(Value::text)
                    .transpose()?
                    .unwrap_or_default(),
                style: args.get(3).map(Value::integer).transpose()?.unwrap_or(0),
            });
        }
        ensure!(
            matches!(mode, 3 | 5),
            "unsupported call mode {mode} for {name}"
        );
        if let Some(&pc) = self.image.functions.get(&name) {
            self.invoke(r, pc, args)?;
            return Ok(Effect::Next);
        }
        self.builtin(name, args, now)
    }
    fn builtin(&mut self, name: Text, args: Vec<Value>, now: u64) -> Result<Effect> {
        let mut result = 0;
        let effect = match (&*name, args.as_slice()) {
            ("EnableArchiveFilePath", [id, on]) => {
                return Ok(Effect::EnableArchive(id.text()?, on.integer()? != 0));
            }
            ("OpenToAddArchiveFile", [file, ..]) if args.len() <= 3 => {
                ensure!(
                    args.get(1)
                        .map(Value::text)
                        .transpose()?
                        .unwrap_or_default()
                        .is_empty(),
                    "expected plain NOA"
                );
                return Ok(Effect::MountArchive(
                    file.text()?,
                    args.get(2)
                        .map(Value::text)
                        .transpose()?
                        .unwrap_or_default(),
                ));
            }
            ("Sleep", [ms]) => Effect::Sleep(ms.integer()?.max(0) as u64),
            ("Trace", [x]) => Effect::Trace(x.text()?),
            ("GetLocalTime", []) => return Ok(Effect::LocalTime),
            ("GetCurrentTime", []) => {
                result = now as u32 as i64;
                Effect::Next
            }
            ("Exit", []) => {
                self.task.halted = true;
                return Ok(Effect::Halt);
            }
            _ => bail!("unsupported Cotopha function {name}/{}", args.len()),
        };
        self.push(Value::Int(result))?;
        Ok(effect)
    }
    fn execute(&mut self, r: &mut Reader) -> Result<Effect> {
        let op = r.byte()?;
        match op {
            0 => {
                ensure!(r.byte()? == 1, "unsupported New storage");
                let ty = r.byte()?;
                let v = self.default_value(r, ty)?;
                self.local(r.literal(&self.image.constants)?, v)?;
            }
            1 => {
                self.pop()?;
            }
            2 => {
                let v = self.load(r)?;
                self.push(v)?;
            }
            3 => {
                let operation = r.byte()?;
                let value = self.scalar()?;
                let dst = self
                    .task
                    .stack
                    .len()
                    .checked_sub(1)
                    .filter(|&i| {
                        i >= self
                            .task
                            .frame
                            .scopes
                            .last()
                            .map_or(self.task.frame.base, |s| s.base)
                    })
                    .context("missing store target")?;
                let file = if let Value::Table(t) = value
                    && self.variables.class_name(t) == Some("File")
                {
                    Some(t)
                } else {
                    None
                };
                let value_at = match self.task.stack[dst] {
                    Value::Slot(i) => self.variables.slots.get_mut(i),
                    Value::Ref(i) => self.task.stack.get_mut(i),
                    _ => self.task.stack.get_mut(dst),
                }
                .context("invalid store destination")?;
                // ECSFile::OperateString reads one line, advancing the receiver.
                let value = if let (255, Value::Str(_) | Value::StringCursor(..), Some(t)) =
                    (operation, &*value_at, file)
                {
                    Value::Str(read_line(
                        self.open_files.get_mut(&t).context("closed Cotopha file")?,
                        self.encodings
                            .get(&t)
                            .copied()
                            .unwrap_or(encoding_rs::SHIFT_JIS),
                    )?)
                } else {
                    value
                };
                if let (0, Value::Table(t)) = (operation, &*value_at) {
                    let t = *t;
                    self.variables.array_call(t, "Push", &[value])?;
                    return Ok(Effect::Next);
                }
                if let (255, Value::Table(dst), Value::Table(src)) = (operation, &*value_at, &value)
                {
                    let dst = *dst;
                    self.variables.copy_structure(dst, *src)?;
                    return Ok(Effect::Next);
                }
                if let (255, Value::Table(t), Value::Fields(class, fields)) =
                    (operation, &*value_at, &value)
                {
                    let table = *t;
                    self.variables.store_fields(table, class, fields)?;
                    return Ok(Effect::Next);
                }
                *value_at = if operation == 255 {
                    value_at.assign(value)?
                } else {
                    let result = value_at.clone().operand().binary(operation, value)?;
                    if matches!(value_at, Value::Masked(..)) {
                        value_at.assign(result)?
                    } else {
                        result
                    }
                };
            }
            4 => {
                let name = r.literal(&self.image.constants)?;
                let count = r.word()?;
                if &*name == "@TRY" {
                    ensure!(
                        count == u32::MAX && r.byte()? == 0 && self.task.frame.scopes.len() < 256,
                        "unsupported catch type or nesting"
                    );
                    let delta = r.word()? as i32;
                    let pc =
                        r.at.checked_add_signed(delta as isize)
                            .filter(|pc| *pc < r.data.len())
                            .context("invalid catch target")?;
                    self.task.frame.scopes.push(Scope {
                        label: name.clone(),
                        base: self.task.stack.len(),
                        catch: Some(pc),
                        ..Default::default()
                    });
                    return Ok(Effect::Next);
                }
                ensure!(
                    count <= 256 && self.task.frame.scopes.len() < 256,
                    "Enter limit or extended scope"
                );
                let args = std::mem::take(&mut self.task.frame.args);
                ensure!(args.len() <= count as usize, "too many arguments to {name}");
                self.task.frame.scopes.push(Scope {
                    label: name.clone(),
                    base: self.task.stack.len(),
                    ..Default::default()
                });
                for i in 0..count as usize {
                    let ty = r.byte()?;
                    let default = self.default_value(r, ty)?;
                    let name = r.literal(&self.image.constants)?;
                    let value = if let Some(arg) = args.get(i) {
                        if ty == 1
                            && matches!(arg, Value::Ref(_) | Value::Slot(_))
                            && matches!(
                                self.resolve(arg.clone())?,
                                Value::Str(_) | Value::StringCursor(..)
                            )
                        {
                            arg.clone()
                        } else {
                            default.assign(self.resolve(arg.clone())?.operand())?
                        }
                    } else {
                        default
                    };
                    self.local(name, value)?;
                }
            }
            5 => {
                self.task.stack.truncate(
                    self.task
                        .frame
                        .scopes
                        .pop()
                        .context("Leave outside Enter")?
                        .base,
                );
            }
            6 | 7 => {
                let flags = if op == 7 { r.byte()? } else { 0 };
                let delta = r.word()? as i32;
                let flag = op == 7 && self.scalar()?.truth()?;
                if op == 6 || flag == (flags & 1 != 0) {
                    r.at =
                        r.at.checked_add_signed(delta as isize)
                            .context("jump before image")?;
                    if flags & 2 != 0 {
                        self.push(Value::boolean(flag))?
                    }
                }
            }
            9 | 0x12 => {
                let mode = r.byte()?;
                ensure!(mode <= 1, "unsupported return mode {mode}");
                let result = if (mode == 0) == (op == 9) {
                    Some(self.scalar()?)
                } else {
                    None
                };
                self.task.stack.truncate(self.task.frame.base);
                if let Some(parent) = self.task.callers.pop() {
                    r.at = self.task.frame.resume;
                    self.task.frame = parent;
                    if let Some(v) = result {
                        self.push(v)?
                    }
                } else if let Some(next) = self.task.startup.pop() {
                    self.task.frame = Frame::default();
                    r.at = next;
                } else {
                    self.task.result = result;
                    self.task.halted = true;
                    return Ok(Effect::Halt);
                }
            }
            10 | 11 => {
                let key = if op == 10 {
                    let ty = r.byte()?;
                    self.selector(r, ty)?
                } else {
                    self.scalar()?
                };
                match self.scalar()? {
                    Value::Table(id) => {
                        if let Value::Str(name) = &key
                            && let Some(skin) = self.skins.get(&id)
                        {
                            let path = skin
                                .images
                                .get(name)
                                .with_context(|| format!("unknown skin image {name}"))?
                                .clone();
                            let obj = self.variables.scene.create("Resource")?;
                            return Ok(Effect::SkinImage(obj.handle()?.clone(), path));
                        }
                        let slot = self.variables.lookup(id, key)?;
                        self.push(Value::Slot(slot))?
                    }
                    Value::Fields(class, fields) => {
                        let field = match key {
                            Value::Str(s) => fields.iter().find(|(name, _)| *name == s.as_ref()),
                            Value::Int(i) => {
                                let index = usize::try_from(i)?;
                                if let Some(key) = self.variables.field_name(class, index) {
                                    fields.iter().find(|(name, _)| *name == key)
                                } else {
                                    fields.get(index)
                                }
                            }
                            _ => None,
                        }
                        .with_context(|| format!("unknown {class} member"))?;
                        self.push(Value::Int(field.1.into()))?;
                    }
                    _ => bail!("indexing a non-container"),
                }
            }
            12 | 14 => {
                let code = r.byte()?;
                let b = self.scalar()?;
                let a = self.scalar()?;
                self.push(if op == 12 {
                    a.binary(code, b)?
                } else {
                    a.compare(code, b)?
                })?;
            }
            13 => {
                let code = r.byte()?;
                let a = self.scalar()?;
                self.push(a.unary(code)?)?;
            }
            15 => {
                let code = r.byte()?;
                if code <= 1 {
                    let default = self.scalar()?;
                    ensure!(
                        self.task.stack.len() > self.task.frame.base,
                        "missing array destination"
                    );
                    let Value::Table(t) = self.resolve(self.task.stack.last().unwrap().clone())?
                    else {
                        bail!("expected array")
                    };
                    if code == 1 {
                        self.variables.dimension(t, &[], default)?;
                        return Ok(Effect::Next);
                    }
                    let count = r.word()?;
                    ensure!((1..=32).contains(&count), "invalid array rank");
                    let shape = (0..count).map(|_| r.word()).collect::<Result<Vec<_>>>()?;
                    self.variables.dimension(t, &shape, default)?;
                    return Ok(Effect::Next);
                }
                ensure!(code == 2, "unsupported extended assignment {code}");
                // MoveReference aliases the object and leaves its destination
                // address on the stack. Never keep another frame's stack index.
                let value = self.scalar()?;
                ensure!(
                    self.task.stack.len() > self.base(),
                    "missing reference target"
                );
                match *self.task.stack.last().unwrap() {
                    Value::Slot(slot) => {
                        *self
                            .variables
                            .slots
                            .get_mut(slot)
                            .context("invalid reference slot")? = value
                    }
                    Value::Ref(local) => {
                        *self
                            .task
                            .stack
                            .get_mut(local)
                            .context("invalid local reference")? = value
                    }
                    _ => bail!("MoveReference requires an lvalue"),
                }
            }
            16 => {
                let code = r.byte()?;
                if code == 0 {
                    let op = self.pop()?;
                    let value = match op {
                        Value::Slot(i) => std::mem::replace(
                            self.variables
                                .slots
                                .get_mut(i)
                                .context("invalid detach slot")?,
                            Value::Null,
                        ),
                        Value::Ref(i) => std::mem::replace(
                            self.task.stack.get_mut(i).context("invalid detach local")?,
                            Value::Null,
                        ),
                        _ => Value::Null,
                    };
                    self.push(value)?;
                    return Ok(Effect::Next);
                }
                if code == 4 {
                    // StaticCast carries signed field offset, field bound and
                    // method offset. A prefix base shares its original lvalue and virtual dispatch.
                    let view = [r.word()?, r.word()?, r.word()?];
                    if view != [0; 3] {
                        let op = self.task.stack.last().context("missing cast operand")?;
                        ensure!(
                            matches!(self.resolve(op.clone())?,Value::Table(t) if (view[0]==0 && view[2]==0 && view[1]<=self.variables.length(t)? as u32) || (view[..2]==[0,0] && self.variables.mouse_offset(t)==Some(view[2]))),
                            "unsupported Cotopha class view {view:?}"
                        );
                    }
                    ensure!(self.task.stack.len() > self.base(), "missing cast operand");
                    return Ok(Effect::Next);
                }
                let a = self.scalar()?;
                self.push(match code {
                    1 => Value::boolean(a.truth()?),
                    2 => Value::Int(match a {
                        Value::Int(_) | Value::Real(_) => 8,
                        Value::Str(s) => s.encode_utf16().count() as i64,
                        Value::Table(id) => self.variables.length(id)? as i64,
                        _ => bail!("unsupported sizeof target"),
                    }),
                    3 => Value::Str(
                        match a {
                            Value::Int(_) => "Integer",
                            Value::Real(_) => "Real",
                            Value::Str(_) => "String",
                            Value::Object(id) | Value::Message(id) => {
                                self.variables.scene.class(*id)?
                            }
                            Value::Fields(class, _) => class,
                            _ => bail!("unsupported typeof target"),
                        }
                        .into(),
                    ),
                    5 => {
                        let target = r.literal(&self.image.constants)?;
                        let compatible = match &a {
                            Value::Table(t) => {
                                self.variables.class_name(*t) == Some(target.as_ref())
                            }
                            Value::Object(id) | Value::Message(id) => {
                                self.variables.scene.instance_of(**id, &target)?
                            }
                            Value::Fields(class, _) => *class == target.as_ref(),
                            Value::Null => false,
                            _ => bail!("unsupported dynamic cast to {target}"),
                        };
                        if compatible { a } else { Value::Null }
                    }
                    6 => a,
                    _ => bail!("unsupported extended unary {code}"),
                })?;
            }
            21 => {
                r.byte()?;
                let a = r.word()? as usize;
                let b = r.word()? as usize;
                let len = self.task.stack.len();
                ensure!(a.max(b) < len - self.base(), "Swap outside operands");
                self.task.stack.swap(len - 1 - a, len - 1 - b);
            }
            _ => bail!("unsupported Cotopha opcode {op:#04x}"),
        }
        Ok(Effect::Next)
    }
    pub fn complete_open(&mut self, id: usize, data: Option<Vec<u8>>) -> Result<()> {
        if self.variables.class_name(id) == Some("InputFilter") {
            let status = if let Some(bytes) = data {
                self.filters.entry(id).or_default().load(&bytes)?;
                0
            } else {
                1
            };
            return self.push(Value::Int(status));
        }
        let failed = data.is_none();
        if let Some(bytes) = data {
            ensure!(
                self.open_files.len() < 128
                    && self
                        .open_files
                        .values()
                        .map(|f| f.get_ref().len())
                        .sum::<usize>()
                        + bytes.len()
                        <= 64 * 1024 * 1024,
                "Cotopha open file limit"
            );
            self.open_files.insert(id, std::io::Cursor::new(bytes));
        }
        self.push(Value::Int(failed as i64))
    }
    pub fn pointer(&mut self, pos: [i32; 2], pressed: [bool; 2], down: [bool; 2]) -> Result<bool> {
        let moved = self.mouse_pos != pos;
        self.mouse_pos = pos;
        let prev = std::mem::replace(&mut self.mouse_down, down);
        let Some((window, t)) = &self.mouse else {
            return Ok(false);
        };
        let Some(handle) = window.upgrade() else {
            self.mouse = None;
            return Ok(false);
        };
        let point = self.variables.scene.window_point(*handle, pos)?;
        for (fire, slot, name) in [
            (moved, 0, "OnMouseMove"),
            (pressed[0], 3, "OnLButtonDown"),
            ((prev[0] || pressed[0]) && !down[0], 4, "OnLButtonUp"),
            (pressed[1], 6, "OnRButtonDown"),
            ((prev[1] || pressed[1]) && !down[1], 7, "OnRButtonUp"),
        ] {
            if !fire {
                continue;
            }
            ensure!(self.callbacks.len() < 256, "Cotopha callback backlog");
            let pc = self.variables.mouse_method(*t, slot, name)?;
            let args = vec![
                Value::Table(*t),
                Value::Object(handle.clone()),
                Value::Int(point[0].into()),
                Value::Int(point[1].into()),
            ];
            self.callbacks.push_back(Fiber {
                pc,
                frame: Frame {
                    args,
                    ..Frame::default()
                },
                callback: Some((pos, slot == 3)),
                ..Default::default()
            });
        }
        Ok(pressed[0])
    }
    pub fn release(&mut self, device: i32, key: i32) {
        for filter in self.filters.values_mut() {
            filter.release(device, key);
        }
    }
    pub fn press(&mut self, device: i32, key: i32) {
        let event = crate::filter::Event::press(device, key);
        for filter in self.filters.values_mut() {
            filter.press(&event);
        }
    }
    fn read_event(
        vars: &mut crate::image::Variables,
        table: usize,
    ) -> Result<crate::filter::Event> {
        let mut field = |key: &str| -> Result<Value> {
            let i = vars.lookup(table, Value::Str(key.into()))?;
            Ok(vars.slots[i].clone().operand())
        };
        Ok(crate::filter::Event {
            device: field("idType")?.integer()?.try_into()?,
            number: field("iDevNum")?.integer()?.try_into()?,
            key: field("iKeyNum")?.integer()?.try_into()?,
            command: field("strCommand")?.text()?,
        })
    }
    fn write_event(&mut self, table: usize, event: crate::filter::Event) -> Result<()> {
        for (key, value) in [
            ("idType", Value::Int(event.device.into())),
            ("iDevNum", Value::Int(event.number.into())),
            ("iKeyNum", Value::Int(event.key.into())),
            ("strCommand", Value::Str(event.command)),
        ] {
            let i = self.variables.lookup(table, Value::Str(key.into()))?;
            self.variables.slots[i] = self.variables.slots[i].assign(value)?;
        }
        Ok(())
    }
    fn filter_call(&mut self, id: usize, name: &str, args: &[Value], now: u64) -> Result<Effect> {
        ensure!(
            self.filters.len() < 128 || self.filters.contains_key(&id),
            "input filter limit"
        );
        let filter = self.filters.entry(id).or_default();
        match (name, args) {
            ("LoadInputFilter", [path]) => return Ok(Effect::OpenFile(id, path.text()?)),
            ("AddFilter", [Value::Table(a), Value::Table(b)]) => filter.set(
                Self::read_event(&mut self.variables, *a)?,
                Some(Self::read_event(&mut self.variables, *b)?),
            )?,
            ("RemoveFilter", [Value::Table(a)]) => {
                filter.set(Self::read_event(&mut self.variables, *a)?, None)?
            }
            ("GetFilter", [Value::Table(a)]) => {
                let event = filter.mapped(&Self::read_event(&mut self.variables, *a)?);
                let Value::Table(t) = self.variables.create(&"InputEvent".into(), 0)? else {
                    bail!("expected InputEvent structure")
                };
                self.write_event(t, event)?;
                self.push(Value::Table(t))?;
                return Ok(Effect::Next);
            }
            ("DeleteInputFilter", []) => filter.clear(),
            ("OpenFilter", [mode, rest @ ..]) if rest.len() <= 1 => {
                let _mode = mode.integer()?;
                if let Some(window) = rest.first() {
                    ensure!(
                        self.variables.scene.class(**window.handle()?)? == "Window",
                        "filter window"
                    );
                }
                filter.window = rest
                    .first()
                    .map(|v| v.handle().map(std::sync::Arc::downgrade))
                    .transpose()?;
                filter.active = true;
            }
            ("CloseFilter", []) => {
                filter.active = false;
                filter.window = None;
            }
            ("GetCursorPos", []) => {
                let [x, y] = if let Some(handle) =
                    filter.window.as_ref().and_then(std::sync::Weak::upgrade)
                {
                    self.variables.scene.window_point(*handle, self.mouse_pos)?
                } else {
                    self.mouse_pos
                };
                self.push(Value::Fields("Point", vec![("x", x), ("y", y)].into()))?;
                return Ok(Effect::Next);
            }
            ("FlushJoyButtonPushed" | "ResetJoyButtonPushing", _) if args.len() <= 2 => {
                let dev = args.first().map(Value::integer).transpose()?.unwrap_or(0);
                let key = args.get(1).map(Value::integer).transpose()?.unwrap_or(-1);
                filter.reset_joy(
                    dev.try_into()?,
                    key.try_into()?,
                    name == "ResetJoyButtonPushing",
                );
            }
            ("GetJoyButtonPushed" | "IsJoyButtonPushing", [key, rest @ ..]) if rest.len() <= 1 => {
                let dev = rest.first().map(Value::integer).transpose()?.unwrap_or(0);
                let v = filter.joy(
                    dev.try_into()?,
                    key.integer()?.try_into()?,
                    name == "IsJoyButtonPushing",
                );
                self.push(Value::Int(v))?;
                return Ok(Effect::Next);
            }
            ("FlushInputQueue", [limit]) => filter.flush(limit.integer()?)?,
            ("GetInputEvent", [Value::Table(table), timeout]) => {
                let timeout = timeout.integer()? as u32;
                let deadline = (timeout != u32::MAX).then(|| now.saturating_add(timeout as u64));
                self.task.input_wait = Some((id, *table, deadline));
                return self.poll_input(now);
            }
            _ => bail!("unsupported InputFilter.{name}/{}", args.len()),
        }
        self.push(Value::Int(0))?;
        Ok(Effect::Next)
    }
    fn poll_command(&mut self, now: u64) -> Result<Effect> {
        let (id, out, remove, end) = self
            .task
            .command_wait
            .take()
            .context("missing pending window command")?;
        if let Some(cmd) = self.variables.scene.command(id, remove)? {
            let short = cmd.id.rsplit(['/', '\\']).next().unwrap_or_default();
            for (key, v) in [
                ("strID", Value::Str(short.into())),
                ("strFullID", Value::Str(cmd.id)),
                ("nNotification", Value::Int(cmd.notification as i64)),
                ("nParameter", Value::Int(cmd.parameter as i64)),
            ] {
                let i = self.variables.lookup(out, Value::Str(key.into()))?;
                self.variables.slots[i] = self.variables.slots[i].assign(v)?;
            }
            self.push(Value::Int(0))?;
            return Ok(Effect::Next);
        }

        if end.is_some_and(|t| now >= t) {
            self.push(Value::Int(4))?;
            return Ok(Effect::Next);
        }
        self.task.command_wait = Some((id, out, remove, end));
        Ok(Effect::Sleep(0))
    }
    fn poll_input(&mut self, now: u64) -> Result<Effect> {
        let (id, table, deadline) = self.task.input_wait.context("missing pending input")?;
        if let Some(event) = self
            .filters
            .get_mut(&id)
            .context("missing input filter")?
            .pop()
        {
            self.write_event(table, event)?;
            self.push(Value::Int(0))?;
        } else if deadline.is_some_and(|end| now >= end) {
            self.push(Value::Int(4))?;
        } else {
            return Ok(Effect::Sleep(0));
        }
        self.task.input_wait = None;
        Ok(Effect::Next)
    }
    fn file_call(
        &mut self,
        id: usize,
        name: &str,
        args: &[Value],
        output: Option<Value>,
        pc: &mut usize,
        now: u64,
    ) -> Result<Effect> {
        use std::io::{Seek, SeekFrom};
        let encoding = self
            .encodings
            .get(&id)
            .copied()
            .unwrap_or(encoding_rs::SHIFT_JIS);
        match (name, args) {
            ("SetCharacterEncoding", [Value::Str(label)]) => {
                let enc = encoding_rs::Encoding::for_label(label.as_bytes())
                    .with_context(|| format!("unsupported file encoding {label}"))?;
                ensure!(
                    enc.is_ascii_compatible(),
                    "unsupported non-ASCII-compatible file encoding {label}"
                );
                self.encodings.insert(id, enc);
                self.push(Value::Int(0))?;
                return Ok(Effect::Next);
            }
            ("GetCharacterEncoding", []) => {
                self.push(Value::Str(encoding.name().into()))?;
                return Ok(Effect::Next);
            }
            _ => {}
        }
        let result = match (name, args) {
            ("LoadContext", [] | [_]) | ("LoadContextTitle", [_]) => {
                let result = self.load_save(id, pc, output, name == "LoadContextTitle", now);
                if let Err(err) = result {
                    self.push(Value::Int(1))?;
                    return Ok(Effect::Trace(format!("File.{name}: {err}").into()));
                }
                0
            }
            ("SaveThumbnailImage", [source, rest @ ..]) if rest.len() <= 2 => {
                let handle = source.handle()?.clone();
                let mut dims = [0; 2];
                for (v, field) in rest.iter().zip(&mut dims) {
                    *field = u32::try_from(v.integer()?)?;
                }
                if self.open_files.contains_key(&id)
                    && (self.writable.contains_key(&id) || self.memory_files.contains(&id))
                {
                    return Ok(Effect::Thumbnail(id, handle, dims));
                }
                1
            }
            ("SaveContext", a) if a.len() <= 2 => {
                // Never flush a preview on close after the context failed.
                self.previews.remove(&id);
                if let Some(flag) = a.get(1) {
                    flag.integer()?;
                }
                let data = match self.encode_save(id, a.first().unwrap_or(&Value::Null), *pc, now) {
                    Ok(data) => data,
                    Err(err) => {
                        self.push(Value::Int(1))?;
                        return Ok(Effect::Trace(format!("File.SaveContext: {err}").into()));
                    }
                };
                return self.write_bytes(id, &data, 0, 1);
            }
            ("Write", [v, ..]) | ("WriteText", [v]) if args.len() <= 2 => {
                let bytes = save::encode(
                    v,
                    name == "WriteText",
                    args.get(1).map(Value::integer).transpose()?.unwrap_or(0),
                    encoding,
                )?;
                return self.write_bytes(id, &bytes, bytes.len() as i64, 0);
            }
            ("CreateMemoryFile", a) if a.len() <= 1 => {
                let capacity =
                    usize::try_from(a.first().map(Value::integer).transpose()?.unwrap_or(0x4000))?;
                ensure!(
                    capacity <= 16 * 1024 * 1024
                        && (self.open_files.len() < 128 || self.open_files.contains_key(&id)),
                    "memory file limit"
                );
                self.open_files.insert(
                    id,
                    std::io::Cursor::new(Vec::with_capacity(capacity.min(16384))),
                );
                self.previews.remove(&id);
                self.writable.remove(&id);
                self.memory_files.insert(id);
                0
            }
            ("GetLength" | "GetPosition", []) if !self.open_files.contains_key(&id) => 0,
            ("IsEndOfFile", []) if !self.open_files.contains_key(&id) => -1,
            ("IsExisting", [path]) => return Ok(Effect::Exists(path.text()?)),
            ("Open", [path, ..]) if args.len() <= 2 => {
                let mode = args.get(1).map(Value::integer).transpose()?.unwrap_or(18);
                ensure!(
                    matches!(mode & !0x30, 2 | 4..=7),
                    "unsupported File.Open mode {mode}"
                );
                self.previews.remove(&id);
                self.writable.remove(&id);
                self.memory_files.remove(&id);
                self.open_files.remove(&id);
                if mode & 4 != 0 {
                    self.writable.insert(id, path.text()?);
                    if mode & 1 != 0 {
                        self.complete_open(id, Some(Vec::new()))?;
                        return Ok(Effect::Next);
                    }
                }
                return Ok(Effect::OpenFile(id, path.text()?));
            }
            ("Close", []) => {
                let preview = self.previews.remove(&id);
                let path = self.writable.remove(&id);
                self.memory_files.remove(&id);
                if let Some(file) = self.open_files.remove(&id)
                    && preview
                    && let Some(path) = path
                {
                    return Ok(Effect::Commit(id, path, file.into_inner(), 0, 0, 1));
                }
                0
            }
            _ => {
                let file = self
                    .open_files
                    .get_mut(&id)
                    .context("closed Cotopha file")?;
                match (name, args) {
                    ("Read", [_, rest @ ..]) if rest.len() <= 1 => {
                        let dest = match output {
                            Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                            Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                            _ => None,
                        }
                        .context("File.Read needs a writable destination")?;
                        let count = rest.first().map(Value::integer).transpose()?.unwrap_or(0);
                        read_binary(file, dest, count, encoding)? as i64
                    }
                    ("GetLength", []) => file.get_ref().len() as i64,
                    ("GetPosition", []) => file.position() as i64,
                    ("IsEndOfFile", []) => {
                        -i64::from(file.position() >= file.get_ref().len() as u64)
                    }
                    ("Seek", [offset, ..]) if args.len() <= 2 => {
                        let off = offset.integer()?;
                        let from = match args.get(1).map(Value::integer).transpose()?.unwrap_or(0) {
                            0 => SeekFrom::Start(off.try_into()?),
                            1 => SeekFrom::Current(off),
                            2 => SeekFrom::End(off),
                            _ => bail!("invalid File.Seek origin"),
                        };
                        i64::try_from(file.seek(from)?)?
                    }
                    _ => bail!("unsupported File.{name}/{}", args.len()),
                }
            }
        };
        self.push(Value::Int(result))?;
        Ok(Effect::Next)
    }
    fn integer_method(
        &mut self,
        receiver: Option<Value>,
        n: i64,
        name: &str,
        args: &[Value],
    ) -> Result<()> {
        if let ("SetBit" | "ResetBit", [index]) = (name, args) {
            let i = index.integer()?;
            ensure!((0..64).contains(&i), "invalid bit number");
            let mut v = Value::Int(if name == "SetBit" {
                n | (1_i64 << i)
            } else {
                n & !(1_i64 << i)
            });
            if let Some(dest) = match receiver {
                Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                _ => None,
            } {
                *dest = dest.assign(v)?;
                v = dest.clone().operand();
            }
            return self.push(v);
        }
        self.push(Value::integer_call(n, name, args)?)
    }
    fn string_method(
        &mut self,
        receiver: Option<Value>,
        output: Option<Value>,
        s: &Text,
        name: &str,
        args: &[Value],
    ) -> Result<()> {
        let indexed = s.len() >= 4096
            && matches!(
                name,
                "GetIndex"
                    | "SeekIndex"
                    | "Find"
                    | "Middle"
                    | "GetLength"
                    | "Left"
                    | "Char"
                    | "Right"
            );
        if indexed {
            self.index.use_text(s);
            if !matches!(name, "GetIndex" | "SeekIndex") {
                return self.push(Value::string_units(&self.index.units, name, args)?);
            }
        }
        if let ("Separate", [Value::Table(t), rest @ ..]) = (name, args)
            && rest.len() <= 1
        {
            let sep = rest
                .first()
                .map(Value::text)
                .transpose()?
                .unwrap_or_default();
            if sep.is_empty() {
                let mut pos = 0;
                loop {
                    let (value, end) = crate::value::scan(s, pos, "NextToken", &[])?;
                    if end == pos || value.text()?.is_empty() {
                        break;
                    }
                    self.variables.array_call(*t, "Push", &[value])?;
                    pos = end;
                }
            } else {
                for part in s.split(sep.as_ref()) {
                    self.variables
                        .array_call(*t, "Push", &[Value::Str(part.into())])?;
                }
            }
            return self.push(Value::Int(0));
        }
        if matches!(name, "Calculate" | "Execute") && args.len() <= 1 {
            let result = if name == "Execute" {
                self.variables.execute_expression(s)
            } else {
                crate::value::calculate(s, |key| self.variables.global_constant(key))
            };
            if let [Value::Str(_)] = args {
                let out = match output {
                    Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                    Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                    _ => None,
                };
                if let Some(out) = out {
                    *out = Value::Str(
                        result
                            .as_ref()
                            .err()
                            .map(ToString::to_string)
                            .unwrap_or_default()
                            .into(),
                    );
                }
            }
            // Call_Calculate returns a null reference on a compiler error.
            return self.push(result.unwrap_or(Value::Null));
        }
        if matches!(
            name,
            "NextString"
                | "NextChar"
                | "SeekNext"
                | "GetIndex"
                | "SeekIndex"
                | "NextNeedChar"
                | "NextEnclosedString"
                | "NextToken"
        ) {
            let dest = match receiver {
                Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                _ => None,
            };
            let start = match dest.as_deref() {
                Some(Value::StringCursor(_, i)) => *i,
                _ => 0,
            };
            let (result, end) = match (indexed, name, args) {
                (true, "GetIndex", []) => (Value::Int(self.index.index(start) as i64), start),
                (true, "SeekIndex", a) if a.len() <= 1 => self.index.seek(
                    a.first()
                        .map(Value::integer)
                        .transpose()?
                        .unwrap_or(0)
                        .max(0) as usize,
                )?,
                _ => crate::value::scan(s, start, name, args)?,
            };
            if let Some(dest) = dest {
                let text = match dest {
                    Value::Str(t) | Value::StringCursor(t, _) => t.clone(),
                    _ => bail!("invalid string cursor"),
                };
                *dest = Value::StringCursor(text, end);
            }
            if name == "NextToken"
                && args.len() == 1
                && let Value::Str(t) = &result
            {
                let code = Value::Int(crate::value::token_kind(t));
                if let Some(out) = match output {
                    Some(Value::Slot(i)) => self.variables.slots.get_mut(i),
                    Some(Value::Ref(i)) => self.task.stack.get_mut(i),
                    _ => None,
                } {
                    *out = out.assign(code)?;
                }
            }
            return self.push(result);
        }
        if matches!(name, "MakeLower" | "MakeUpper" | "TrimLeft" | "TrimRight") && args.is_empty() {
            let text = match name {
                "MakeLower" => s.to_ascii_lowercase(),
                "MakeUpper" => s.to_ascii_uppercase(),
                "TrimLeft" => s.trim_start().to_string(),
                _ => s.trim_end().to_string(),
            };
            let new = Value::Str(text.into());
            match receiver {
                Some(Value::Slot(i)) => {
                    *self.variables.slots.get_mut(i).context("string slot")? = new
                }
                Some(Value::Ref(i)) => *self.task.stack.get_mut(i).context("string local")? = new,
                _ => {}
            }
            return self.push(Value::Int(0));
        }
        if name != "IsMatchUsage" {
            return self.push(Value::string_call(s, name, args)?);
        }
        // Cotopha's anchored literal + numeric capture, used for form IDs.
        let [Value::Str(pattern), Value::Table(t), Value::Null] = args else {
            bail!("unsupported IsMatchUsage outputs")
        };
        let full = pattern.ends_with('\\');
        let (head, casefold) = if let Some(p) = pattern.strip_prefix("&+") {
            (p, true)
        } else {
            (pattern.strip_prefix('&').context("usage anchor")?, false)
        };
        let prefix = head
            .trim_end_matches('\\')
            .strip_suffix("&(%n)")
            .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .context("unsupported Cotopha usage pattern")?;
        let matched = s.get(..prefix.len()).is_some_and(|s| {
            if casefold {
                s.eq_ignore_ascii_case(prefix)
            } else {
                s == prefix
            }
        });
        let tail = s.get(prefix.len()..).unwrap_or("");
        let digits = &tail[..tail.bytes().take_while(u8::is_ascii_digit).count()];
        if matched && !digits.is_empty() && (!full || digits.len() == tail.len()) {
            self.variables.array_call(*t, "Remove", &[])?;
            self.variables
                .array_call(*t, "Push", &[Value::Str(digits.into())])?;
            self.push(Value::Str("".into()))
        } else {
            self.push(Value::Str("usage mismatch".into()))
        }
    }
    fn setup(&mut self, name: &str, args: &[Value]) -> Result<Effect> {
        match (name, args) {
            ("GetFontList", [Value::Table(out), rest @ ..]) if rest.len() <= 1 => {
                Ok(Effect::FontList(
                    *out,
                    rest.first().map(Value::integer).transpose()?.unwrap_or(0),
                ))
            }
            _ => bail!("unsupported Setup.{name}/{}", args.len()),
        }
    }
    fn event_call(&mut self, id: usize, name: &str, args: &[Value], now: u64) -> Result<Effect> {
        let arg = args.first().map(Value::integer).transpose()?;
        let result = match (name, args) {
            ("Create", [] | [_]) => {
                if let std::collections::btree_map::Entry::Vacant(e) = self.events.entry(id) {
                    e.insert(arg.unwrap_or(0) != 0);
                    0
                } else {
                    1
                }
            }
            ("Set", [] | [_]) | ("Reset" | "Delete", []) => {
                let set = name == "Set" && arg.unwrap_or(1) != 0;
                if name == "Delete" {
                    self.events.remove(&id);
                } else if let Some(v) = self.events.get_mut(&id) {
                    *v = set;
                }
                if set || name == "Delete" {
                    // Manual-reset events release every current waiter, even
                    // if the signaling context resets before its next yield.
                    for f in &mut self.queue {
                        if f.event_wait.is_some_and(|(key, _)| key == id) {
                            f.event_wait = None;
                            f.event_result = Some(i64::from(!set));
                        }
                    }
                }
                0
            }
            ("Wait", [] | [_]) => {
                let ms = arg.unwrap_or(-1) as u32;
                match self.events.get(&id) {
                    None => 1,
                    Some(true) => 0,
                    Some(false) if ms == 0 => 4,
                    Some(false) => {
                        self.task.event_wait =
                            Some((id, (ms != u32::MAX).then(|| now.saturating_add(ms.into()))));
                        return Ok(Effect::Next);
                    }
                }
            }
            ("Value", []) => self.events.get(&id).map_or(-1, |&v| i64::from(v)),
            _ => bail!("unsupported ThreadEvent.{name}/{}", args.len()),
        };
        self.push(Value::Int(result))?;
        Ok(Effect::Next)
    }
    fn thread_call(&mut self, id: usize, name: &str, args: &[Value], now: u64) -> Result<Effect> {
        let running = self.task.owner == Some(id) || self.queue.iter().any(|f| f.owner == Some(id));
        let value = match (name, args) {
            ("BeginThread", [target, rest @ ..]) => {
                if running {
                    Value::Int(1)
                } else {
                    ensure!(self.queue.len() < 32, "Cotopha worker limit");
                    let (pc, params) = match target {
                        Value::Str(s) => (
                            *self
                                .image
                                .functions
                                .get(s)
                                .context("unknown thread function")?,
                            rest.to_vec(),
                        ),
                        Value::Table(t) if rest.is_empty() => (
                            self.variables
                                .method(*t, &"Run".into(), 0)?
                                .context("missing ThreadProcedure.Run")?,
                            vec![target.clone()],
                        ),
                        _ => bail!("invalid ThreadProcedure"),
                    };
                    self.results.remove(&id);
                    self.queue.push_back(Fiber {
                        owner: Some(id),
                        pc,
                        frame: Frame {
                            args: params,
                            ..Frame::default()
                        },
                        ..Fiber::default()
                    });
                    Value::Int(0)
                }
            }
            ("IsThreadRunning", []) => Value::boolean(running),
            ("GetThreadResult", [] | [_]) => {
                let timeout = args.first().map(Value::integer).transpose()?.unwrap_or(-1) as u32;
                if running && timeout != 0 {
                    ensure!(
                        self.task.owner != Some(id),
                        "Cotopha worker cannot join itself"
                    );
                    self.task.join = Some((
                        id,
                        (timeout != u32::MAX).then(|| now.saturating_add(timeout.into())),
                    ));
                    return Ok(Effect::Next);
                }
                self.results.get(&id).cloned().unwrap_or(Value::Null)
            }
            _ => bail!("unsupported Thread.{name}/{}", args.len()),
        };
        self.push(value)?;
        Ok(Effect::Next)
    }

    fn collect(&mut self) {
        let mut roots = Vec::new();
        if let Some((_, t)) = self.mouse {
            roots.push(Value::Table(t));
        }
        for f in std::iter::once(&self.task)
            .chain(&self.callbacks)
            .chain(&self.queue)
        {
            roots.extend(
                f.stack
                    .iter()
                    .chain(&f.frame.args)
                    .chain(f.callers.iter().flat_map(|c| &c.args))
                    .chain(f.result.iter())
                    .cloned(),
            );
            for id in [
                f.owner,
                f.join.map(|v| v.0),
                f.event_wait.map(|v| v.0),
                f.command_wait.map(|v| v.1),
                f.input_wait.map(|v| v.0),
                f.input_wait.map(|v| v.1),
            ]
            .into_iter()
            .flatten()
            {
                roots.push(Value::Table(id));
            }
        }
        let live = self.variables.collect(roots, &self.results);
        let keep = |i: &usize| live.get(*i).copied().unwrap_or(false);
        self.results.retain(|id, _| keep(id));
        self.events.retain(|id, _| keep(id));
        self.open_files.retain(|id, _| keep(id));
        self.memory_files.retain(keep);
        self.previews.retain(|i| keep(i));
        self.writable.retain(|i, _| keep(i));
        self.encodings.retain(|id, _| keep(id));
        self.skins.retain(|id, _| keep(id));
        self.filters.retain(|id, _| keep(id));
    }
    // Script contexts share globals, objects and the scene. Only rotate at
    // instruction boundaries: asynchronous host replies belong to the context
    // that requested them, so it remains current until the reply is pushed.
    pub fn step(&mut self, now: u64) -> Result<Effect> {
        if self.task.halted {
            return Ok(Effect::Halt);
        }
        if self.steps != 0 && self.steps % 16384 == 0 {
            self.collect();
        }
        if self.task.callback.is_none()
            && !self.queue.iter().any(|f| f.callback.is_some())
            && let Some(cb) = self.callbacks.pop_front()
        {
            self.queue.push_front(std::mem::replace(&mut self.task, cb));
        }
        let ready = |t: &Fiber, results: &BTreeMap<usize, Value>| {
            t.wake <= now
                && t.event_wait
                    .is_none_or(|(_, end)| end.is_some_and(|d| now >= d))
                && t.join.is_none_or(|(id, end)| {
                    results.contains_key(&id) || end.is_some_and(|d| d <= now)
                })
        };
        if !ready(&self.task, &self.results) || self.task.quantum >= 128 {
            if let Some(i) = self.queue.iter().position(|t| ready(t, &self.results)) {
                let next = self.queue.remove(i).unwrap();
                self.task.quantum = 0;
                self.queue
                    .push_back(std::mem::replace(&mut self.task, next));
            } else if !ready(&self.task, &self.results) {
                let deadline = std::iter::once(&self.task)
                    .chain(&self.queue)
                    .filter_map(|t| t.event_wait.or(t.join).map_or(Some(t.wake), |(_, end)| end))
                    .min()
                    .context("Cotopha thread deadlock")?;
                return Ok(Effect::Sleep(deadline.saturating_sub(now)));
            } else {
                self.task.quantum = 0;
            }
        }
        if self.task.event_wait.take().is_some() {
            self.push(Value::Int(4))?;
        }
        if let Some(status) = self.task.event_result.take() {
            self.push(Value::Int(status))?;
        }
        if let Some((id, _)) = self.task.join.take() {
            self.push(self.results.get(&id).cloned().unwrap_or(Value::Null))?;
        }
        self.task.quantum += 1;
        match self.instruction(now)? {
            Effect::Halt if self.task.callback.is_some() => {
                let (pos, click) = self.task.callback.unwrap();
                if click
                    && !self
                        .task
                        .result
                        .as_ref()
                        .map(Value::truth)
                        .transpose()?
                        .unwrap_or(false)
                {
                    self.variables.scene.interact(0, false, pos, true)?;
                }
                self.task = self.queue.pop_front().context("missing mouse caller")?;
                Ok(Effect::Next)
            }
            Effect::Halt if self.task.owner.is_some() => {
                let id = self.task.owner.unwrap();
                self.results
                    .insert(id, self.task.result.take().unwrap_or(Value::Null));
                self.task = self.queue.pop_front().context("missing primary thread")?;
                Ok(Effect::Next)
            }
            Effect::Sleep(ms) if !self.queue.is_empty() => {
                self.task.wake = now.saturating_add(ms.max(1));
                Ok(Effect::Next)
            }
            effect => Ok(effect),
        }
    }
    fn instruction(&mut self, now: u64) -> Result<Effect> {
        if self.task.halted {
            return Ok(Effect::Halt);
        }
        if self.task.command_wait.is_some() {
            return self.poll_command(now);
        }
        if self.task.input_wait.is_some() {
            return self.poll_input(now);
        }
        let image = self.image.clone();
        let mut r = Reader {
            data: &image.code,
            at: self.task.pc,
        };
        let effect = (|| {
            let op = *r.data.get(r.at).context("PC outside image")?;
            if op == 29 {
                r.at += 1;
                let n = r.word()?;
                ensure!(n <= 256, "Cotopha argument limit");
                let name = image
                    .imports
                    .get(r.word()? as usize)
                    .context("missing Cotopha native import")?
                    .clone();
                let mut args = (0..n).map(|_| self.scalar()).collect::<Result<Vec<_>>>()?;
                args.reverse();
                self.builtin(name, args, now)
            } else if matches!(op, 19 | 20) {
                r.at += 1;
                let count = r.word()?;
                ensure!((1..=256).contains(&count), "invalid member arity");
                let (class, def) = self.variables.class_at(r.word()?)?;
                let index = r.word()? as usize;
                let (name, addr) = def
                    .indexed
                    .get(index)
                    .with_context(|| format!("invalid method {class}#{index}"))?;
                let last = self.task.stack.last().cloned();
                let output = self
                    .task
                    .stack
                    .len()
                    .checked_sub(count as usize)
                    .and_then(|i| self.task.stack.get(i + 1))
                    .cloned();
                let receiver = self
                    .task
                    .stack
                    .iter()
                    .rev()
                    .nth(count as usize - 1)
                    .cloned();
                let mut args = (0..count)
                    .map(|_| self.scalar())
                    .collect::<Result<Vec<_>>>()?;
                args.reverse();
                match &args[0] {
                    Value::Table(t)
                        if class.as_ref() == "Hash"
                            && name.as_ref() == "Remove"
                            && args.len() == 2 =>
                    {
                        self.variables.remove_hash(*t, &args[1].text()?)?;
                        self.push(Value::Int(0))?;
                        Ok(Effect::Next)
                    }
                    Value::Table(t)
                        if matches!(class.as_ref(), "Hash" | "Global")
                            && name.as_ref() == "IsEmpty"
                            && args.len() == 2 =>
                    {
                        self.push(Value::boolean(self.variables.missing(*t, &args[1])?))?;
                        Ok(Effect::Next)
                    }
                    Value::Table(t)
                        if matches!(class.as_ref(), "Hash" | "Global")
                            && name.as_ref() == "GetLength"
                            && args.len() == 1 =>
                    {
                        self.push(Value::Int(self.variables.length(*t)? as i64))?;
                        Ok(Effect::Next)
                    }
                    Value::Table(t)
                        if class.as_ref() == "Hash"
                            && name.as_ref() == "RemoveAll"
                            && args.len() == 1 =>
                    {
                        self.variables.clear_hash(*t)?;
                        self.push(Value::Int(0))?;
                        Ok(Effect::Next)
                    }
                    Value::Table(t) if class.as_ref() == "Array" => {
                        let result = self.variables.array_call(*t, name, &args[1..])?;
                        self.push(result)?;
                        Ok(Effect::Next)
                    }
                    Value::Int(n) if class.as_ref() == "Integer" => {
                        self.integer_method(receiver, *n, name, &args[1..])?;
                        Ok(Effect::Next)
                    }
                    Value::Str(s) if class.as_ref() == "String" => {
                        self.string_method(receiver, output, s, name, &args[1..])?;
                        Ok(Effect::Next)
                    }
                    Value::Table(id) if self.variables.class_name(*id) == Some(class.as_ref()) => {
                        if class.as_ref() == "InputFilter" && def.native {
                            return self.filter_call(*id, name, &args[1..], now);
                        }
                        if class.as_ref() == "ResourceManager" && def.native {
                            return self.resource(*id, name, &args[1..]);
                        }
                        if class.as_ref() == "Setup" && def.native {
                            return self.setup(name, &args[1..]);
                        }
                        if class.as_ref() == "ThreadEvent" && def.native {
                            return self.event_call(*id, name, &args[1..], now);
                        }
                        if class.as_ref() == "Thread" && def.native {
                            return self.thread_call(*id, name, &args[1..], now);
                        }
                        if class.as_ref() == "File" && def.native {
                            return self.file_call(*id, name, &args[1..], output, &mut r.at, now);
                        }
                        self.invoke(
                            &mut r,
                            addr.with_context(|| format!("unbound {class}.{name}"))?,
                            args,
                        )?;
                        Ok(Effect::Next)
                    }
                    Value::Object(id) | Value::Message(id)
                        if self.variables.scene.instance_of(**id, &class)? =>
                    {
                        if name.as_ref() == "GetVolume"
                            && count == 3
                            && class.as_ref() == "Resource"
                        {
                            return self.get_volume(**id, output, last);
                        }
                        self.member(**id, name, &args[1..], now)
                    }
                    Value::Table(id) if op == 19 && !def.native => {
                        let pc = self.variables.virtual_method(*id, &class, index, name)?;
                        self.invoke(&mut r, pc, args)?;
                        Ok(Effect::Next)
                    }
                    _ => bail!("unsupported receiver for {class}.{name}"),
                }
            } else if op == 8 || op == 17 {
                r.at += 1;
                self.call(&mut r, op == 17, now)
            } else {
                self.execute(&mut r)
            }
        })()
        .with_context(|| format!("Cotopha image PC {:#x}", self.task.pc))?;
        self.task.pc = r.at;
        self.steps += 1;
        Ok(effect)
    }
}

pub(crate) fn read_line(
    file: &mut std::io::Cursor<Vec<u8>>,
    encoding: &'static encoding_rs::Encoding,
) -> Result<Text> {
    use std::io::BufRead;
    let bytes = file.fill_buf()?;
    let n = bytes
        .iter()
        .position(|&v| v == b'\n')
        .unwrap_or(bytes.len());
    ensure!(n <= crate::image::STRING_LIMIT, "Cotopha line length");
    let consumed = n + usize::from(n < bytes.len());
    let line = bytes[..n].strip_suffix(b"\r").unwrap_or(&bytes[..n]);
    let text = decode_text(line, encoding)?;
    file.consume(consumed);
    Ok(text)
}
fn decode_text(line: &[u8], encoding: &'static encoding_rs::Encoding) -> Result<Text> {
    let text = Text::from(
        encoding
            .decode_without_bom_handling_and_without_replacement(line)
            .context("invalid Cotopha text encoding")?
            .as_ref(),
    );
    ensure!(
        text.len() <= crate::image::STRING_LIMIT,
        "Cotopha decoded line length"
    );
    Ok(text)
}
pub(crate) fn read_binary(
    file: &mut std::io::Cursor<Vec<u8>>,
    dest: &mut Value,
    count: i64,
    encoding: &'static encoding_rs::Encoding,
) -> Result<usize> {
    use std::io::BufRead;
    let max = match dest {
        Value::Str(_) | Value::StringCursor(..) => usize::try_from(count)?,
        Value::Int(_) | Value::Masked(..) => {
            if count <= 0 {
                4
            } else {
                count.min(8) as usize
            }
        }
        Value::Real(_) => match count {
            1..=3 => 0,
            4..=7 => 4,
            _ => 8,
        },
        _ => bail!("unsupported File.Read destination"),
    };
    let buf = file.fill_buf()?;
    let bytes = &buf[..max.min(buf.len())];
    let n = bytes.len();
    let value = if matches!(dest, Value::Str(_) | Value::StringCursor(..)) {
        ensure!(n <= crate::image::STRING_LIMIT, "File.Read string bound");
        Value::Str(decode_text(bytes, encoding)?)
    } else {
        let mut b = [0u8; 8];
        b[..n].copy_from_slice(bytes);
        if matches!(dest, Value::Real(_)) {
            Value::Real(if max == 4 {
                f32::from_le_bytes(b[..4].try_into()?) as f64
            } else {
                f64::from_le_bytes(b)
            })
        } else {
            Value::Int(i64::from_le_bytes(b))
        }
    };
    *dest = dest.assign(value)?;
    file.consume(n);
    Ok(n)
}
