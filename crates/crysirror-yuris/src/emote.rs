// SPDX-License-Identifier: MPL-2.0
//! ERIS stand-sprite command admission over CrySirror's shared Eluna player and
//! layer services. Vendor binaries are not loaded.
use crate::{
    CANVAS,
    source::{blocks, command, line_code, relative, string},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices},
    state::ClientId,
};
use crysirror_puppet::{PlayOptions, PuppetSource};
use crysirror_puppet_eluna::ElunaPuppet;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
};

pub(crate) const FIRST_LAYER: u32 = 0x7960;
/// PSB key of the `emotedriver.dll` shipped with the YU-RIS 0.495 SDK
/// (`system/forE-mote`), found by key search against its `emote_test.psb`;
/// the driver derives it internally rather than storing it as a constant.
pub(crate) const YURIS_SDK_EMOTE_KEY: u32 = 0x1750_58C9;

/// The key for an E-mote PSB: the key derived from the file (encrypted
/// header, or a plain v2 header over an encrypted body as in 0.480 titles,
/// whose `emotedriver.dll` keys differ per product), else the SDK driver key
/// (plain PSBs ignore it).
pub(crate) fn psb_key(data: &[u8]) -> u32 {
    crysirror_puppet_eluna::derive_emote_key(data).unwrap_or(YURIS_SDK_EMOTE_KEY)
}
const CHANNELS: usize = 8;
const MAX_PSB_BYTES: usize = 32 * 1024 * 1024;
const MAX_OPERATIONS: usize = 64;
const MAX_TIME: u64 = 60_000;

type Textures = Vec<(u32, u32, Arc<[u8]>)>;
enum Loaded {
    Picture(String),
    Model(Box<ElunaPuppet>, Textures),
}
struct PendingSprite {
    channel: usize,
    ops: Vec<Op>,
    load: Receiver<Result<Loaded, String>>,
}

#[derive(Clone, Copy)]
struct Tween {
    start: f32,
    end: f32,
    from: u64,
    duration: u64,
}
impl Tween {
    fn fixed(value: f32) -> Self {
        Self {
            start: value,
            end: value,
            from: 0,
            duration: 0,
        }
    }
    fn to(&mut self, val: f32, relative: bool, now: u64, duration: u64) {
        let start = self.at(now);
        *self = Self {
            start,
            end: if relative { start + val } else { val },
            from: now,
            duration,
        };
    }
    fn at(&self, now: u64) -> f32 {
        let elapsed = now.saturating_sub(self.from);
        if elapsed >= self.duration {
            return self.end;
        }
        self.start + (self.end - self.start) * (elapsed as f32 / self.duration as f32)
    }
}

#[derive(Debug)]
enum Op {
    Load(String, u64),
    Pos(usize, f32, bool, u64),
    Scale([f32; 2]),
    Alpha(f32, u64),
    Blend(bool),
    Variable(String, f32, u64),
    Play(String),
    Stop(String),
    Mix(String, u64, f32),
    Unmix(String, u64),
    BindVoice(String, u32),
}

enum SpriteArt {
    Image {
        path: String,
        size: [u32; 2],
    },
    Model {
        player: Box<ElunaPuppet>,
        textures: Vec<String>,
    },
}
struct Sprite {
    art: SpriteArt,
    xyz: [Tween; 3],
    scale: [f32; 2],
    opacity: Tween,
    add: bool,
    last_ms: u64,
    queue_end: u64,
    voice: Option<(String, u32, f32)>,
    last_rect: Option<[f32; 4]>,
    last_alpha: Option<u8>,
    last_order: Option<[i32; 2]>,
    last_add: Option<bool>,
    tone: [u8; 3],
}

#[derive(Default)]
pub(crate) struct Sprites {
    pending: Vec<Op>,
    loading: Option<PendingSprite>,
    layers: BTreeMap<usize, Sprite>,
    texture_id: u32,
    shade: Option<[u8; 3]>,
    camera: Tween,
    next_camera: Option<(f32, u64)>,
    voice_character: u32,
    voice_routes: VoiceRoutes,
    stand_routes: StandRoutes,
}
impl Default for Tween {
    fn default() -> Self {
        Self::fixed(0.)
    }
}

pub(crate) enum Outcome {
    Unhandled,
    Continue,
    Wait(u64),
    Voice(String),
}

/// ERIS voice actor and folder metadata are intentionally separate from playback.
#[derive(Clone, Default)]
pub(crate) struct VoiceRoutes {
    prefixes: BTreeMap<String, (String, u32)>,
    other: Option<(String, u32)>,
}
impl VoiceRoutes {
    pub(crate) fn parse(input: Option<&str>) -> Result<Self> {
        let mut out = Self::default();
        let mut tags = Vec::new();
        let mut dir = String::new();
        let mut other_dir = String::new();
        let folder = |value: &str| -> Result<String> {
            let value = string(value).trim_end_matches('/');
            if !value.is_empty() {
                relative(value)?;
            }
            Ok(value.to_owned())
        };
        let character = |value: &str| -> Result<u32> {
            let value = string(value).parse::<u32>()?;
            ensure!((1..=256).contains(&value), "ERIS voice character limit");
            Ok(value)
        };
        for line in blocks(input.unwrap_or(""))?
            .lines()
            .map(line_code)
            .map(str::trim)
            .filter(|line| line.starts_with(r"\VO."))
        {
            let (name, a) = command(line)?;
            match (name, a.as_slice()) {
                ("VO.PATH.STR", items) if (1..=4).contains(&items.len()) => {
                    tags = items
                        .iter()
                        .map(|v| symbol(v).map(|v| v.to_ascii_lowercase()))
                        .collect::<Result<_>>()?;
                }
                ("VO.PATH.FOLDER", [value]) => dir = folder(value)?,
                ("VO.PATHDEF", [value]) => {
                    let actor = character(value)?;
                    for tag in tags.drain(..) {
                        ensure!(
                            out.prefixes.insert(tag, (dir.clone(), actor)).is_none(),
                            "duplicate ERIS voice tag"
                        );
                    }
                    dir.clear();
                }
                ("VO.OTHER.PATH.FOLDER", [value]) => other_dir = folder(value)?,
                ("VO.OTHER.PATHDEF", [value]) => {
                    out.other = Some((other_dir.clone(), character(value)?))
                }
                _ => {}
            }
        }
        Ok(out)
    }
    fn resolve(&self, voice: &str) -> Result<(String, u32)> {
        relative(voice)?;
        let voice = voice.to_ascii_lowercase();
        let (dir, actor) = self
            .prefixes
            .iter()
            .filter(|(tag, _)| voice.starts_with(tag.as_str()))
            .max_by_key(|(tag, _)| tag.len())
            .map(|(_, route)| route)
            .or(self.other.as_ref())
            .context("ERIS voice actor mapping is missing")?;
        let path = if dir.is_empty() {
            voice
        } else {
            format!("{dir}/{voice}")
        };
        relative(&path)?;
        Ok((path, *actor))
    }
}

/// Stock ERIS stand filename prefix/suffix mappings.
#[derive(Clone, Default)]
pub(crate) struct StandRoutes(Vec<(String, String, String)>);
impl StandRoutes {
    pub(crate) fn parse(input: Option<&str>) -> Result<Self> {
        let mut routes = Vec::new();
        for line in blocks(input.unwrap_or(""))?
            .lines()
            .map(line_code)
            .map(str::trim)
            .filter(|line| line.starts_with(r"\SP.ST.FOLDER.DEF("))
        {
            let (_, fields) = command(line)?;
            let [prefix, suffix, dir] = fields.as_slice() else {
                bail!("ERIS stand folder definition");
            };
            let dir = string(dir).trim_end_matches('/');
            if !dir.is_empty() {
                relative(dir)?;
            }
            routes.push((
                string(prefix).to_ascii_lowercase(),
                string(suffix).to_ascii_lowercase(),
                dir.to_owned(),
            ));
        }
        Ok(Self(routes))
    }
    fn resolve(&self, name: &str) -> String {
        let folded = name.to_ascii_lowercase();
        match self
            .0
            .iter()
            .find(|(prefix, suffix, _)| folded.starts_with(prefix) && folded.ends_with(suffix))
        {
            Some((_, _, dir)) if !dir.is_empty() => format!("{dir}/{name}"),
            _ => name.into(),
        }
    }
}

pub(crate) const VOICE_CHANNEL: u32 = 100;

fn number(value: &str) -> Result<f32> {
    let x = value.parse::<f32>()?;
    ensure!(
        x.is_finite() && x.abs() <= 8192.,
        "ERIS stand numeric limit"
    );
    Ok(x)
}
fn ms(arg: Option<&&str>) -> Result<u64> {
    let value = arg
        .filter(|v| !v.is_empty())
        .map_or(Ok(0), |v| v.parse::<u64>())?;
    ensure!(value <= MAX_TIME, "ERIS stand duration limit");
    Ok(value)
}
fn channel(id: &str) -> Result<usize> {
    let id = string(id).to_ascii_uppercase();
    let value: usize = id
        .strip_prefix("CH_")
        .context("expected ERIS stand channel")?
        .parse()?;
    ensure!((1..=CHANNELS).contains(&value), "ERIS stand channel limit");
    Ok(value - 1)
}
fn symbol(arg: &str) -> Result<String> {
    let value = string(arg);
    ensure!(
        !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control),
        "invalid ERIS E-mote name"
    );
    Ok(value.into())
}

fn plain_model_header(header: [u8; 8]) -> bool {
    &header[..4] == b"PSB\0"
        && header[6..8] == [0, 0]
        && matches!(u16::from_le_bytes([header[4], header[5]]), 2..=4)
}

fn load(storage: &dyn ClientStorage, root: &str, name: &str) -> Result<Loaded> {
    let stem = format!("{root}/cg/stand/{name}");
    let mut candidates = Vec::new();
    if name.to_ascii_lowercase().ends_with(".psb") || name.to_ascii_lowercase().ends_with(".png") {
        candidates.push(stem.clone());
    } else {
        // Do not silently resolve ambiguous stem collisions.
        candidates.extend([format!("{stem}.png"), format!("{stem}.psb")]);
    }
    let mut path = None;
    for candidate in candidates {
        if storage.metadata(Mount::Asset, &candidate)?.is_some() {
            ensure!(path.is_none(), "ambiguous ERIS stand resource {name}");
            path = Some(candidate);
        }
    }
    let path = path.with_context(|| format!("missing ERIS stand resource: {name}"))?;
    if path.to_ascii_lowercase().ends_with(".png") {
        return Ok(Loaded::Picture(path));
    }
    let reader = storage.open_asset(&VfsPath::new(Mount::Asset, &path)?)?;
    let length = usize::try_from(reader.len()?)?;
    ensure!(
        (40..=MAX_PSB_BYTES).contains(&length),
        "ERIS PSB byte limit"
    );
    let mut header = [0u8; 8];
    let mut offset = 0;
    while offset < header.len() {
        let n = reader.read_at(offset as u64, &mut header[offset..])?;
        ensure!(
            n > 0 && n <= header.len() - offset,
            "incomplete ERIS PSB header"
        );
        offset += n;
    }
    // Validate the envelope before reading or handing the resource to Eluna.
    ensure!(plain_model_header(header), "unsupported non-plain ERIS PSB");
    let mut data = vec![0u8; length];
    data[..header.len()].copy_from_slice(&header);
    while offset < length {
        let tail = (offset + 65536).min(length);
        let n = reader.read_at(offset as u64, &mut data[offset..tail])?;
        ensure!(n > 0 && n <= tail - offset, "incomplete ERIS PSB read");
        offset += n;
    }
    let player = ElunaPuppet::from_psb(&[&data], Some(psb_key(&data)))?;
    let count = player.texture_names().len();
    ensure!(count <= 64, "ERIS PSB texture count");
    let mut total = 0;
    let textures = (0..count)
        .map(|i| {
            let (w, h, data) = player
                .texture_rgba(i as u32)
                .context("missing ERIS PSB texture")?;
            total += data.len();
            ensure!(total <= 64 * 1024 * 1024, "ERIS PSB decoded texture limit");
            Ok((w, h, Arc::from(data)))
        })
        .collect::<Result<_>>()?;
    Ok(Loaded::Model(Box::new(player), textures))
}

impl Sprites {
    pub(crate) fn set_routes(&mut self, voice: VoiceRoutes, stand: StandRoutes) {
        self.voice_character = 0;
        self.voice_routes = voice;
        self.stand_routes = stand;
    }
    pub(crate) fn loading(&self) -> bool {
        self.loading.is_some()
    }
    pub(crate) fn live(&self) -> bool {
        !self.layers.is_empty()
            || !self.pending.is_empty()
            || self.loading.is_some()
            || self.next_camera.is_some()
            || self.camera.end != 0.
    }

    pub(crate) fn diagnostics(&self) -> Value {
        Value::Array(self.layers.iter().map(|(i,s)| {
            if let SpriteArt::Model {player,..} = &s.art {
                let frame = player.presented_scene();
                json!({"layer":FIRST_LAYER + *i as u32,"timelines":player.playing_timeline_weights(),
                    "visible_parts":frame.map(|f| f.sprites.iter().filter(|p| p.visible).count()),
                    "voice":s.voice.as_ref().map(|(_,c,v)| (*c,*v))})
            } else { json!({"layer":FIRST_LAYER + *i as u32,"image":true}) }
        }).collect())
    }

    pub(crate) fn clear(&mut self, h: &mut dyn HostServices, client: ClientId) -> Result<()> {
        for index in self.layers.keys().copied().collect::<Vec<_>>() {
            self.remove(h, client, index)?;
        }
        self.loading = None;
        self.pending.clear();
        self.camera = Tween::default();
        self.next_camera = None;
        self.shade = None;
        if self.voice_character != 0 {
            h.submit_audio(
                client,
                crysirror_core::service::AudioRequest::Stop {
                    channel: VOICE_CHANNEL,
                    fade_ms: 0.,
                },
            )?;
        }
        self.voice_character = 0;
        Ok(())
    }

    fn remove(&mut self, h: &mut dyn HostServices, client: ClientId, index: usize) -> Result<()> {
        if let Some(sprite) = self.layers.remove(&index) {
            let id = FIRST_LAYER + index as u32;
            if sprite.last_rect.is_some() {
                submit(h, client, json!([{"op":"remove","id":id}]))?;
            }
            if let SpriteArt::Model { textures, .. } = sprite.art {
                for path in textures {
                    h.release_image_resource(client, &path)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn command(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        root: &str,
        name: &str,
        a: &[&str],
    ) -> Result<Outcome> {
        let time = |i| ms(a.get(i));
        match (name, a) {
            ("SP.SKDEF", ["0", "0"]) => return Ok(Outcome::Continue),
            ("MD", []) => {
                self.shade = None;
                return Ok(Outcome::Continue);
            }
            ("MD", [color]) => {
                let value =
                    u32::from_str_radix(color.strip_prefix("0x").context("ERIS stand RGB")?, 16)?;
                ensure!(value <= 0xff_ffff, "ERIS stand RGB");
                self.shade = Some([(value >> 16) as u8, (value >> 8) as u8, value as u8]);
                return Ok(Outcome::Continue);
            }
            ("CM.SX", [value, _]) => {
                self.next_camera = Some((number(value)?, time(1)?));
                return Ok(Outcome::Continue);
            }
            ("CM.GO", []) => {
                if let Some((value, length)) = self.next_camera.take() {
                    let now = h.now_ms();
                    ensure!(
                        (self.camera.at(now) + value).abs() <= 8192.,
                        "ERIS camera x limit"
                    );
                    self.camera.to(value, true, now, length);
                }
                return Ok(Outcome::Continue);
            }
            ("CM.WA", []) => {
                return Ok(Outcome::Wait(
                    self.camera.from.saturating_add(self.camera.duration),
                ));
            }
            ("VO", [voice]) if self.layers.values().any(|s| s.voice.is_some()) => {
                let (path, character) = self.voice_routes.resolve(string(voice))?;
                self.voice_character = character;
                return Ok(Outcome::Voice(path));
            }
            ("SP.GO", [slot]) => {
                let index = channel(slot)?;
                let ops = std::mem::take(&mut self.pending);
                let mut files = ops.iter().filter_map(|op| match op {
                    Op::Load(name, _) => Some(name),
                    _ => None,
                });
                if let Some(name) = files.next() {
                    ensure!(
                        files.next().is_none(),
                        "multiple ERIS stand loads in one queue"
                    );
                    let storage = h.storage(client)?;
                    let (tx, rx) = mpsc::sync_channel(1);
                    let (root, name) = (root.to_owned(), self.stand_routes.resolve(name));
                    std::thread::Builder::new()
                        .name("crysirror-eris-stand".into())
                        .spawn(move || {
                            let _ = tx.send(
                                load(storage.as_ref(), &root, &name).map_err(|e| format!("{e:#}")),
                            );
                        })?;
                    self.loading = Some(PendingSprite {
                        channel: index,
                        ops,
                        load: rx,
                    });
                } else {
                    self.apply(h, client, index, ops, None)?;
                }
                return Ok(Outcome::Continue);
            }
            ("SP.WA", [slot]) => {
                return Ok(Outcome::Wait(
                    self.layers.get(&channel(slot)?).map_or(0, |s| s.queue_end),
                ));
            }
            ("SP.DEL", [slot]) => {
                self.remove(h, client, channel(slot)?)?;
                return Ok(Outcome::Continue);
            }
            _ => {}
        }
        let mut ops = match (name, a) {
            ("SP.ST", [file, ..]) if a.len() <= 2 => {
                let file = string(file);
                relative(file)?;
                ensure!(!file.contains('/'), "ERIS stand directory profile");
                vec![Op::Load(file.into(), time(1)?)]
            }
            ("SP.ZBXY", [x, y, "0"]) => vec![Op::Scale([number(x)? / 100., number(y)? / 100.])],
            ("SP.ZXYZ", [x, y, z, _]) => vec![
                Op::Pos(0, number(x)?, false, time(3)?),
                Op::Pos(1, number(y)?, false, time(3)?),
                Op::Pos(2, number(z)?, false, time(3)?),
            ],
            ("SP.SX" | "SP.SY" | "SP.SZ", [value, _]) => vec![Op::Pos(
                match name {
                    "SP.SX" => 0,
                    "SP.SY" => 1,
                    _ => 2,
                },
                number(value)?,
                true,
                time(1)?,
            )],
            ("SP.ZA", [value, _]) => {
                let value = number(value)?;
                ensure!((0. ..=256.).contains(&value), "ERIS stand alpha");
                vec![Op::Alpha(value / 256., time(1)?)]
            }
            ("SP.BL", [flag @ ("0" | "1")]) => vec![Op::Blend(*flag == "1")],
            ("SP.EM.VAR", [var, value, _]) => {
                vec![Op::Variable(symbol(var)?, number(value)?, time(2)?)]
            }
            ("SP.EM.PLAY", [name]) => vec![Op::Play(symbol(name)?)],
            ("SP.EM.STOP", [name]) => vec![Op::Stop(symbol(name)?)],
            ("SP.EM.DPLAY", [name, _, ratio]) => {
                vec![Op::Mix(symbol(name)?, time(1)?, number(ratio)?)]
            }
            ("SP.EM.DSTOP", [name, _]) => vec![Op::Unmix(symbol(name)?, time(1)?)],
            ("SP.EM.VO", [name, number]) => vec![Op::BindVoice(symbol(name)?, number.parse()?)],
            _ => return Ok(Outcome::Unhandled),
        };
        ensure!(
            self.pending.len() + ops.len() <= MAX_OPERATIONS,
            "ERIS stand queue limit"
        );
        self.pending.append(&mut ops);
        Ok(Outcome::Continue)
    }

    fn apply(
        &mut self,
        h: &mut dyn HostServices,
        client: ClientId,
        index: usize,
        ops: Vec<Op>,
        loaded: Option<Loaded>,
    ) -> Result<()> {
        let now = h.now_ms();
        if let Some(loaded) = loaded {
            let (xyz, scale, add) = self.layers.get(&index).map_or(
                (
                    [Tween::fixed(0.), Tween::fixed(0.), Tween::fixed(200.)],
                    [1.; 2],
                    false,
                ),
                |s| (s.xyz.map(|x| Tween::fixed(x.at(now))), s.scale, s.add),
            );
            self.remove(h, client, index)?;
            let art = match loaded {
                Loaded::Picture(path) => SpriteArt::Image {
                    size: h.image_size(client, &path)?,
                    path,
                },
                Loaded::Model(player, assets) => {
                    let mut textures = Vec::new();
                    for (w, height, rgba) in assets {
                        let sequence = self
                            .texture_id
                            .checked_add(0x7900_0000)
                            .context("ERIS texture sequence")?;
                        self.texture_id += 1;
                        match h.upload_rgba_lease(client, sequence, w, height, rgba) {
                            Ok(path) => textures.push(path.relative().to_owned()),
                            Err(error) => {
                                for path in textures {
                                    h.release_image_resource(client, &path)?;
                                }
                                return Err(error.into());
                            }
                        }
                    }
                    SpriteArt::Model { player, textures }
                }
            };
            self.layers.insert(
                index,
                Sprite {
                    art,
                    xyz,
                    scale,
                    opacity: Tween::fixed(0.),
                    add,
                    last_ms: now,
                    queue_end: now,
                    voice: None,
                    last_rect: None,
                    last_alpha: None,
                    last_order: None,
                    last_add: None,
                    tone: self.shade.unwrap_or([128; 3]),
                },
            );
        }
        if ops.is_empty() {
            return Ok(());
        }
        let s = self
            .layers
            .get_mut(&index)
            .context("ERIS stand channel has no sprite")?;
        for op in ops {
            let mut duration = 0;
            match op {
                Op::Load(_, ms) => {
                    s.opacity.to(1., false, now, ms);
                    duration = ms;
                }
                Op::Pos(i, value, relative, ms) => {
                    ensure!(
                        !relative || (s.xyz[i].at(now) + value).abs() <= 8192.,
                        "ERIS stand placement"
                    );
                    s.xyz[i].to(value, relative, now, ms);
                    duration = ms;
                }
                Op::Scale(v) => {
                    ensure!(
                        v.into_iter().all(|scale| (0.01..=16.).contains(&scale)),
                        "ERIS stand scale"
                    );
                    ensure!(
                        !matches!(s.art, SpriteArt::Model { .. }) || v[0] == v[1],
                        "ERIS E-mote nonuniform stand scale"
                    );
                    s.scale = v;
                }
                Op::Alpha(val, ms) => {
                    s.opacity.to(val, false, now, ms);
                    duration = ms;
                }
                Op::Blend(add) => s.add = add,
                op => {
                    let SpriteArt::Model { player, .. } = &mut s.art else {
                        bail!("E-mote command on ordinary image");
                    };
                    match op {
                        Op::Variable(name, value, ms) => {
                            player.set_parameter(&name, value, ms as f32)?;
                            duration = ms;
                        }
                        Op::Play(name) => {
                            player.play(
                                &name,
                                PlayOptions {
                                    looping: None,
                                    weight: 1.,
                                },
                            )?;
                        }
                        Op::Stop(name) => {
                            player.hold_normal_timeline_pose(&name)?;
                        }
                        Op::Mix(name, ms, ratio) => {
                            player.play_weighted_difference(&name, ms as f32, ratio)?;
                            duration = ms;
                        }
                        Op::Unmix(name, ms) => {
                            player.stop_weighted_difference(&name, ms as f32)?;
                            duration = ms;
                        }
                        Op::BindVoice(name, character) => {
                            ensure!(
                                character > 0 && player.parameter_value(&name).is_some(),
                                "unsupported ERIS voice binding"
                            );
                            s.voice = Some((name, character, 0.));
                        }
                        _ => unreachable!(),
                    }
                }
            }
            s.queue_end = s.queue_end.max(now.saturating_add(duration));
        }
        Ok(())
    }

    pub(crate) fn tick(&mut self, h: &mut dyn HostServices, client: ClientId) -> Result<bool> {
        let mut waiting = false;
        if let Some(load) = &self.loading {
            match load.load.try_recv() {
                Ok(loaded) => {
                    let p = self.loading.take().expect("pending stand load");
                    self.apply(
                        h,
                        client,
                        p.channel,
                        p.ops,
                        Some(loaded.map_err(anyhow::Error::msg)?),
                    )?;
                }
                Err(TryRecvError::Empty) => waiting = true,
                Err(TryRecvError::Disconnected) => bail!("ERIS stand load worker disconnected"),
            };
        }
        let now = h.now_ms();
        let camera = self.camera.at(now);
        let voice_level = if self.voice_character != 0 && h.audio_playing(client, VOICE_CHANNEL)? {
            // Shared host reports the delayed stereo mean absolute PCM16 level.
            h.audio_source_level(client, VOICE_CHANNEL)?
                .map_or(0., |[l, r]| (l as f32 + r as f32) * 3. / 65536.)
        } else {
            0.
        };
        for (index, s) in &mut self.layers {
            let id = FIRST_LAYER + *index as u32;
            let alpha = (s.opacity.at(now) * 255.).round() as u8;
            let [x, y, z] = s.xyz.map(|v| v.at(now));
            let order = [100 + z.round() as i32, *index as i32];
            let size = CANVAS.map(|v| v as f32);
            let (rect, paint, frame) = match &mut s.art {
                SpriteArt::Model { player, textures } => {
                    if let Some((variable, character, value)) = &mut s.voice {
                        let goal = if *character == self.voice_character {
                            voice_level
                        } else {
                            0.
                        };
                        *value += (goal - *value).clamp(-1., 1.);
                        player.set_sdk_variable(variable, *value)?;
                    }
                    let elapsed = now.saturating_sub(s.last_ms);
                    let mut left = elapsed;
                    // The shared SDK advances in 60 Hz ticks. If delivery
                    // falls behind, keep its ordinary per-call interval bounded.
                    while left > 100 {
                        player.advance_windows_sdk_ms(100)?;
                        left -= 100;
                    }
                    // Scope: flat stand coordinates. ERIS perspective remains
                    // separate from native E-mote model-space deformation.
                    player.set_placement([x - camera, y], s.scale[0])?;
                    player.set_windows_player_rgb(s.tone);
                    player.advance_windows_sdk_ms(left)?;
                    let mut frame = player.frame_on_canvas(size)?;
                    frame.textures = textures.clone();
                    (
                        [0., 0., size[0], size[1]],
                        json!({"kind":"solid","color":[0,0,0,0]}),
                        Some(frame),
                    )
                }
                SpriteArt::Image { path, size: img } => (
                    [
                        size[0] * 0.5 + x - camera - img[0] as f32 * s.scale[0] * 0.5,
                        size[1] * 0.5 + y - img[1] as f32 * s.scale[1] * 0.5,
                        img[0] as f32 * s.scale[0],
                        img[1] as f32 * s.scale[1],
                    ],
                    json!({"kind":"image","asset":path}),
                    None,
                ),
            };
            s.last_ms = now;
            let blend = if s.add { "add" } else { "normal" };
            if s.last_rect.is_none() {
                submit(
                    h,
                    client,
                    json!([{"op":"put","layer":{"id":id,"rect":rect,"paint":paint,"order":order,"opacity":alpha,"blend":blend}}]),
                )?;
            } else {
                let mut changes = Vec::new();
                if s.last_rect != Some(rect) {
                    changes.push(json!({"op":"set_rect","id":id,"rect":rect}));
                }
                if s.last_order != Some(order) {
                    changes.push(json!({"op":"set_order","id":id,"order":order}));
                }
                if s.last_alpha != Some(alpha) {
                    changes.push(json!({"op":"set_opacity","id":id,"opacity":alpha}));
                }
                if s.last_add != Some(s.add) {
                    changes.push(json!({"op":"set_blend","id":id,"blend":blend}));
                }
                if !changes.is_empty() {
                    submit(h, client, json!(changes))?;
                }
            }
            s.last_rect = Some(rect);
            s.last_order = Some(order);
            s.last_alpha = Some(alpha);
            s.last_add = Some(s.add);
            if let Some(frame) = frame {
                h.present_puppet_frame(client, id, &serde_json::to_vec(&frame)?)?;
            }
        }
        Ok(waiting)
    }
}

fn submit(h: &mut dyn HostServices, client: ClientId, layers: Value) -> Result<()> {
    Ok(h.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_protected_flag_and_non_psb_wrapper() {
        assert!(plain_model_header(*b"PSB\0\x02\0\0\0"));
        assert!(!plain_model_header(*b"PSB\0\x02\0\x01\0"));
        assert!(!plain_model_header(*b"other123"));
    }

    #[test]
    fn voice_and_stand_routes_preserve_authored_directories() {
        let voices = VoiceRoutes::parse(Some(
            r#"
            \VO.PATH.STR("ERI_", "other_")
            \VO.PATH.FOLDER("ERI/")
            \VO.PATHDEF(02)
            \VO.OTHER.PATHDEF(09)
        "#,
        ))
        .unwrap();
        assert_eq!(
            voices.resolve("ERI_0030").unwrap(),
            ("ERI/eri_0030".into(), 2)
        );
        assert_eq!(voices.resolve("xxx").unwrap(), ("xxx".into(), 9));
        assert!(voices.resolve("../voice").is_err());
        let stands = StandRoutes::parse(Some(r#"\SP.ST.FOLDER.DEF("yuu",,"yuu/")"#)).unwrap();
        assert_eq!(stands.resolve("yuu_1a01"), "yuu/yuu_1a01");
        assert_eq!(stands.resolve("emote_test"), "emote_test");
    }
}
