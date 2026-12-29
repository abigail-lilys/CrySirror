//! MES controls startup, title dispatch and module transfers. The host only
//! resumes a suspended service after publishing its result.
use super::stage::{Actor, Cursor, Planes, Track};
use crate::room::SurfaceTask;
use crate::{
    mes::{
        Module,
        machine::{Event, Library, Machine, Value},
    },
    profile::{self, fuyukuru as spec},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) struct Scripts {
    modules: BTreeMap<String, Module>,
    pub tracks: BTreeMap<String, ([u8; 32], Track)>,
    empty: Library,
    library: Library,
}

impl Scripts {
    pub fn load(mut read: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let mut modules = BTreeMap::new();
        for (name, _) in spec::MODULES {
            modules.insert(name.to_string(), spec::module(name, read(name)?)?);
        }
        let library = Library::load(modules.remove("LIBLARY.LIB").context("missing library")?)?;
        Ok(Self {
            tracks: BTreeMap::new(),
            modules,
            library,
            empty: Library::unregistered(),
        })
    }
    pub fn bind_tracks(&mut self, mut read: impl FnMut(&str) -> Result<Vec<u8>>) -> Result<()> {
        for module in self.modules.values() {
            let mut pc = 0;
            while pc < module.code().len() {
                let (ins, next) = module.fetch(pc)?;
                pc = next;
                if ins.op != 0x33 || !ins.string.to_ascii_uppercase().ends_with(b".VO") {
                    continue;
                }
                let path = profile::resource_name(ins.string, "data", ".VO")?;
                if !self.tracks.contains_key(&path) {
                    let data = read(&path)?;
                    self.tracks.insert(
                        path,
                        (Sha256::digest(&data).into(), super::stage::parse(&data)?),
                    );
                }
            }
        }
        Ok(())
    }
    fn get(&self, name: &str) -> Result<&Module> {
        self.modules
            .get(name)
            .with_context(|| format!("unreviewed scenario {name}"))
    }
}

#[derive(Default, Serialize, Deserialize, Debug, PartialEq, Eq, Clone)]
pub(super) struct Picture {
    pub path: String,
    pub offset: [i32; 2],
    pub zoom: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Command {
    Frame,
    Delay(u32),
    Music(String),
    Fade(usize, u32),
    StopAux(u8, u32),
    Effect(u8, String),
    EffectBusy(u8),
    Poll(u16),
    Open(String),
    Movie,
    Close,
    Cover {
        steps: u32,
        reveal: bool,
        rule: Option<u16>,
    },
    Blend(u32),
    Title,
    Message,
    Boundary,
    MusicBusy,
    Loop(String),
    Choice,
    Join(u32),
    Surface(Option<u16>, u32),
    Spin(u32, bool),
    Flash(u32, u32),
    Impact,
    Slash(String),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Flow {
    pub vm: Machine,
    pub module: String,
    registered: bool,
    channels: [u8; 4],
    surfaces: u8,
    pub bg: Picture,
    pub previous: Option<Picture>,
    staged: Option<Picture>,
    pub title_alt: Option<String>,
    pub covered: bool,
    pub music: Option<String>,
    pub speaker: String,
    pub text: String,
    pub voice: Option<String>,
    pub body: Option<String>,
    pub face: Option<String>,
    pub portrait: Option<[String; 2]>,
    acknowledged: bool,
    pub movies: bool,
    pub results: Vec<i32>,
    pub pages: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub planes: Planes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<(i32, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looping: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snow: Option<u32>,
    #[serde(skip)]
    pub pending: Option<Planes>,
    #[serde(skip)]
    pub duration: u32,
    #[serde(skip)]
    pub gesture: Option<(i32, usize, i32)>,
    #[serde(skip)]
    pub task: SurfaceTask,
    #[serde(skip)]
    pub flash_asset: Option<String>,
    #[serde(skip)]
    pub shift: Option<[i32; 2]>,
    #[serde(skip)]
    pub white: bool,
    #[serde(skip)]
    pub legacy: bool,
}

impl Flow {
    pub fn new(seed: u32, movies: bool) -> Self {
        Self {
            vm: Machine::bootstrap(seed),
            module: "START.MES".into(),
            registered: false,
            channels: [0; 4],
            surfaces: 0,
            bg: Picture::default(),
            previous: None,
            staged: None,
            title_alt: None,
            covered: false,
            music: None,
            speaker: String::new(),
            text: String::new(),
            voice: None,
            body: None,
            face: None,
            portrait: None,
            acknowledged: false,
            movies,
            results: vec![],
            pages: 0,
            planes: Planes::new(),
            track: None,
            history: vec![],
            choices: vec![],
            looping: None,
            snow: None,
            pending: None,
            duration: 0,
            gesture: None,
            task: SurfaceTask::Empty,
            flash_asset: None,
            shift: None,
            white: false,
            legacy: false,
        }
    }
    pub fn reply(&mut self, result: Option<i32>) -> Result<()> {
        self.vm
            .complete(self.vm.arguments().len(), result.map(Value::Int))
    }
    pub fn select(&mut self, id: i32) -> Result<()> {
        ensure!(
            self.choices.iter().any(|(i, _)| *i == id) && self.history.len() < 16,
            "invalid selection"
        );
        self.reply(Some(id))?;
        self.history.push(id);
        self.choices.clear();
        self.clear();
        Ok(())
    }
    pub fn finish_join(&mut self) -> Result<()> {
        self.planes = self.pending.take().context("unpaired plane join")?;
        self.duration = 0;
        self.gesture = None;
        Ok(())
    }
    pub fn finish_surface(&mut self) -> Result<()> {
        let SurfaceTask::Running(t) = &mut self.task else {
            bail!("surface join out of order")
        };
        t.advance(true);
        Ok(())
    }
    pub fn turn(&mut self, scripts: &Scripts) -> Result<()> {
        self.tick_track(&scripts.tracks, 0, true)?;
        self.track = None;
        self.acknowledged = true;
        self.clear();
        self.reply(None)
    }
    fn clear(&mut self) {
        self.text.clear();
        self.voice = None;
        self.speaker.clear();
    }
    pub fn movie_result(&mut self, outcome: i32) -> Result<()> {
        ensure!(
            matches!(outcome, 0 | 1) && self.results.len() < 8,
            "invalid movie result"
        );
        self.results.push(outcome);
        self.reply(Some(outcome))
    }
    pub fn drive(&mut self, scripts: &Scripts) -> Result<Command> {
        use Command::*;
        use Value::{Bytes, Int};
        let mut budget = 50_000;
        if spec::end_of_preview(&self.module, self.vm.label, self.acknowledged) {
            return Ok(Boundary);
        }
        loop {
            let m = scripts.get(&self.module)?;
            let library = if self.registered {
                &scripts.library
            } else {
                &scripts.empty
            };
            let id = match self.vm.run(m, library, &mut budget)? {
                Event::Text { bytes, compact } => {
                    self.text.push_str(&crate::story::decode(bytes, compact)?);
                    ensure!(self.text.len() <= 4096, "message too long");
                    continue;
                }
                Event::Newline(0) => {
                    self.text.push('\n');
                    continue;
                }
                e @ (Event::End | Event::Newline(_)) => {
                    bail!("{}:{:#x}: unexpected {e:?}", self.module, self.vm.pc)
                }
                Event::System(id) => id,
            };
            let mut result = None;
            let a = self.vm.arguments();
            match (id, a) {
                (21, [Bytes(lib), Int(2)])
                    if !self.registered && lib.eq_ignore_ascii_case(b"LIBLARY.LIB") =>
                {
                    ensure!(
                        self.surfaces == 255 && self.channels == [1, 5, 4, 3],
                        "incomplete host setup"
                    );
                    self.registered = true;
                }
                (21, [Bytes(name), Int(0)]) if self.registered => {
                    let next = scripts.get(&std::str::from_utf8(name)?.to_ascii_uppercase())?;
                    self.vm.transfer(next)?;
                    self.module = next.name().to_owned();
                    continue;
                }
                (14, [Int(100), Int(25000), Int(300), Int(4096), Int(0)]) if !self.registered => {
                    self.vm.vars = Default::default();
                }
                (14, [Int(n), Int(start), Int(0), Int(3)]) if *n >= 0 && *start >= 0 => {
                    self.vm.vars.clear_bytes(*start as usize, *n as usize)?;
                }
                (14, [Int(1), Int(slot @ (53 | 56 | 57)), Int(0), Int(6)]) => {
                    self.vm.vars.set_global_int(*slot as usize, 0);
                }
                (14, [Int(0), Int(1000), Int(0), Int(14)]) => self.vm.vars.clear_secondary(),
                (14, [Int(0), Int(11)]) => self.clear(),
                (15..=18, [Int(n @ 1..=5), Int(0)]) if !self.registered => {
                    self.channels[(id - 15) as usize] = *n as u8
                }
                (
                    19,
                    [
                        Int(0 | 1),
                        Int(-1 | 0 | 12),
                        Int(720 | 1440 | 4048),
                        Int(1280 | 2048),
                        Int(slot @ 0..=7),
                        Int(0),
                    ],
                ) if !self.registered => {
                    self.surfaces |= 1 << slot;
                }
                // Fixed canvas, font metrics and presenter capacity are profile
                // constants. Reject other allocations instead of ignoring them.
                (10, [Int(28), Int(28), Int(0)] | [Int(12), Int(12), Int(1)])
                | (19, [Int(0), Int(2)])
                | (22, [Int(497), Int(0)] | [Int(1)])
                | (24, [Int(60000), Int(0)] | [Int(2)])
                | (26, [Int(2 | 3)] | [Int(0), Int(4)]) => {}
                (2, [Int(1)] | [Int(0 | 1), Int(2)]) => return Ok(Frame),
                (2, [Int(_), Int(0), Int(3)]) if self.acknowledged => {
                    self.acknowledged = false;
                    result = Some(0);
                }
                (25, [Int(0), Bytes(key), Int(1)])
                    if matches!(
                        &key[..],
                        b"/Config/OneMes" | b"/Config/AutoRead" | b"/Config/SceneSkip"
                    ) => {}
                (25, [Int(_), Bytes(key), Int(0)]) => {
                    result = Some(match &key[..] {
                        b"/Config/Movie/Play" => i32::from(self.movies),
                        b"/Language" | b"/Config/SceneSkip" | b"/Config/AutoRead"
                        | b"/Config/OneMes" => 0,
                        _ => bail!("unknown configuration at {:#x}", self.vm.pc),
                    })
                }
                (26, [Int(ms @ 0..=60000), Int(0)]) => return Ok(Delay(*ms as u32)),
                (26, [Int(key @ 0x100..=0x103), Int(1)]) => return Ok(Poll(*key as u16)),
                (15, [Int(0), Int(2)]) => {
                    self.music = None;
                    return Ok(Fade(0, 0));
                }
                (15, [Int(0), Int(7)]) => return Ok(MusicBusy),
                (16, [Int(n @ 0..=4), Int(2)]) => return Ok(Fade(2 + *n as usize, 0)),
                (15, [Int(0), Bytes(file), Int(1)]) => {
                    let path = profile::resource_name(file, "music", ".WAV")?;
                    self.music = Some(path.clone());
                    return Ok(Music(path));
                }
                (15, [Int(0), Int(steps @ 0..=255), Int(3)]) => {
                    self.music = None;
                    return Ok(Fade(0, *steps as u32));
                }
                (16, [Int(lane @ 0..=4), Bytes(file), Int(1)]) => {
                    return Ok(Effect(
                        *lane as u8,
                        profile::resource_name(file, "effect", ".WAV")?,
                    ));
                }
                (16, [Int(lane @ 0..=4), Int(7)]) => return Ok(EffectBusy(*lane as u8)),
                (16, [Int(lane @ 0..=4), Int(steps @ 0..=255), Int(3)]) => {
                    return Ok(Fade(2 + *lane as usize, *steps as u32));
                }
                (18, [Int(0), Bytes(file), Int(5)]) => {
                    self.voice = Some(profile::resource_name(file, "voice", ".OGG")?)
                }
                (18, [Int(0), Int(2)]) => {
                    self.voice = None;
                    return Ok(Fade(1, 0));
                }
                (18, [Int(0), Int(steps @ 0..=255), Int(3)]) => {
                    self.voice = None;
                    return Ok(Fade(1, *steps as u32));
                }
                (18, [Int(lane @ 1..=2), Int(32), Int(3)]) if self.vm.label.is_none() => {
                    return Ok(StopAux(*lane as u8, 32));
                }
                (23, [Bytes(file), Int(0)]) => {
                    return Ok(Open(profile::resource_name(file, "movie", ".VSD")?));
                }
                (23, [Int(3)]) => return Ok(Movie),
                (23, [Int(1), Bytes(file), Int(1)]) => {
                    let path = profile::resource_name(file, "movie", ".VSD")?;
                    ensure!(self.looping.is_none(), "overlapping movies");
                    self.looping = Some(path.clone());
                    return Ok(Loop(path));
                }
                (23, [Int(2)]) => {
                    self.looping = None;
                    return Ok(Close);
                }
                (20, [Int(4)]) => result = Some(i32::from(self.covered)),
                (20, [Int(n @ 1..=256), Int(0), Int(0)]) => {
                    return Ok(Cover {
                        steps: *n as u32,
                        reveal: false,
                        rule: None,
                    });
                }
                (20, [Int(n @ 1..=255), Int(1)]) => {
                    return Ok(Cover {
                        steps: *n as u32,
                        reveal: true,
                        rule: None,
                    });
                }
                (
                    20,
                    [
                        Int(n @ 2..=255),
                        Int(rule @ (0 | 1 | 18 | 19 | 43 | 44)),
                        Int(0),
                        Int(2),
                    ],
                ) => {
                    return Ok(Cover {
                        steps: *n as u32,
                        reveal: false,
                        rule: Some(*rule as u16),
                    });
                }
                (
                    20,
                    [
                        Int(n @ 2..=255),
                        Int(rule @ (0 | 1 | 18 | 19 | 43 | 44)),
                        Int(3),
                    ],
                ) => {
                    return Ok(Cover {
                        steps: *n as u32,
                        reveal: true,
                        rule: Some(*rule as u16),
                    });
                }
                (19, [Int(6), Bytes(file), Int(1)]) => {
                    self.flash_asset = Some(profile::resource_name(file, "layer", ".AKB")?)
                }
                (
                    19,
                    [
                        Int(0),
                        Int(6),
                        Int(0),
                        Int(0),
                        Int(0),
                        Int(720),
                        Int(1280),
                        Int(0),
                        Int(0),
                        Int(3),
                    ],
                ) if matches!(self.task, SurfaceTask::Released) => {
                    self.previous = None;
                }
                (19, args)
                    if matches!(args, [Int(6), Int(16)])
                        || !matches!(self.task, SurfaceTask::Empty) =>
                {
                    if let Some(Int(answer)) = self.task.command(args)? {
                        result = Some(answer)
                    }
                    if let SurfaceTask::Running(t) = self.task {
                        ensure!(self.previous.is_some(), "rule without a saved canvas");
                        return Ok(Surface(t.rule, t.steps()));
                    }
                }
                (19, [Int(3), Bytes(file), Int(1)]) => {
                    self.title_alt = Some(profile::resource_name(file, "layer", ".AKB")?)
                }
                (
                    19,
                    [
                        Int(1),
                        Int(2),
                        Int(0),
                        Int(0),
                        Int(0 | 6),
                        Int(720),
                        Int(1280),
                        Int(0),
                        Int(0),
                        Int(3),
                    ],
                ) => {
                    self.previous =
                        (!self.bg.path.is_empty() && !self.covered).then(|| self.bg.clone());
                    if self.covered
                        && let Some(staged) = self.staged.take()
                    {
                        self.bg = staged;
                    }
                }
                (29, [Bytes(file), Int(0), Int(12)]) => {
                    self.staged = Some(Picture {
                        path: profile::resource_name(file, "layer", ".AKB")?,
                        offset: [0; 2],
                        zoom: 100,
                        overlay: None,
                    });
                }
                (29, [Int(0), Int(0), Bytes(file), Int(1), Int(12)]) => {
                    if !self.covered && self.previous.is_none() {
                        self.previous = Some(self.bg.clone());
                    }
                    self.staged.get_or_insert_with(|| self.bg.clone()).overlay =
                        Some(profile::resource_name(file, "layer", ".AKB")?);
                }
                (29, [Bytes(file), Int(10), Int(12)]) if self.looping.is_some() => {
                    self.bg = Picture {
                        path: profile::resource_name(file, "layer", ".AKB")?,
                        zoom: 100,
                        ..Default::default()
                    };
                    self.previous = None;
                }
                (29, [Int(y @ -720..=720), Int(x @ -1280..=1280), Int(4), Int(12)]) => {
                    if !self.covered && self.previous.is_none() && !self.legacy {
                        self.previous = Some(self.bg.clone())
                    }
                    self.staged.get_or_insert_with(|| self.bg.clone()).offset = [*x, *y];
                }
                (29, [Int(z @ 100..=200), Int(5), Int(12)]) => {
                    self.staged.get_or_insert_with(|| self.bg.clone()).zoom = *z as u32;
                }
                (29, [Int(11), Int(12)]) if self.staged.is_some() || !self.bg.path.is_empty() => {}
                (29, [Int(2), Int(12)]) => {
                    if let Some(picture) = self.staged.take() {
                        self.bg = picture;
                    }
                    ensure!(!self.bg.path.is_empty(), "empty background publish");
                }
                (29, [Int(n @ 1..=255), Int(3), Int(12)]) => {
                    if let Some(staged) = self.staged.take() {
                        self.bg = staged;
                    }
                    if self.previous.is_some() && !self.covered && !self.white {
                        return Ok(Blend(*n as u32));
                    }
                    self.previous = None;
                }
                (29, [Bytes(file), Int(6), Int(10)]) => {
                    self.body = Some(profile::resource_name(file, "layer", ".AKB")?)
                }
                (29, [Bytes(file), Int(7), Int(10)]) => {
                    self.face = Some(profile::resource_name(file, "layer", ".AKB")?)
                }
                (29, [Int(9), Int(10)]) => {
                    self.portrait = Some([
                        self.body.clone().context("missing body")?,
                        self.face.clone().context("missing face")?,
                    ])
                }
                (29, [Int(11 | 14), Int(10)]) => {
                    self.body = None;
                    self.face = None;
                    self.portrait = None;
                }
                (29, [Bytes(name), Int(11)]) => self.speaker = crate::story::decode(name, false)?,
                (22, [Int(2)]) if !self.legacy => {
                    self.text.clear();
                    self.speaker.clear();
                }
                (22, [Int(2)]) | (29, [Int(4), Int(10)] | [Int(14)]) => self.clear(),
                (22, [Int(3)]) if !self.text.is_empty() => {
                    ensure!(self.vm.label.is_some(), "unlabelled story wait");
                    ensure!(
                        matches!(self.task, SurfaceTask::Empty)
                            && self.pending.is_none()
                            && !self.white
                            && self.shift.is_none()
                            && self.flash_asset.is_none(),
                        "unsettled message wait"
                    );
                    self.pages += 1;
                    return Ok(Message);
                }
                (22, [Int(3)]) if self.vm.label.is_none() => {} // MAIN toggles the empty presenter
                (29, [Int(0), Int(110)])
                    if self.title_alt.is_some() && !self.bg.path.is_empty() =>
                {
                    return Ok(Title);
                }
                (1, [Int(-1), Int(0)]) => self.vm.prepare_choices()?,
                (29, [Bytes(line), Bytes(name), Int(20)]) => {
                    self.choices = self.vm.choice_options(m)?;
                    ensure!(self.choices.len() <= 2, "unreviewed choice layout");
                    self.speaker = crate::story::decode(name, false)?;
                    self.text = crate::story::decode(line, false)?.replace('\\', "\n");
                    return Ok(Choice);
                }
                (29, [Bytes(file), Int(0), Int(1007)]) => {
                    let path = profile::resource_name(file, "data", ".VO")?;
                    let (hash, events) = scripts.tracks.get(&path).context("unbound VO member")?;
                    ensure!(
                        self.track.is_none() && self.voice.is_some(),
                        "VO without matching voice wait"
                    );
                    self.track = Some(Cursor {
                        member: path,
                        digest: *hash,
                        elapsed: 0,
                        voice_frame: Some(0),
                        applied: vec![false; events.len()],
                    });
                }
                (
                    29,
                    [
                        Int(steps @ 1..=255),
                        Int(scale @ 1..=100),
                        Bytes(file),
                        Int(slot @ 0..=2),
                        Int(0),
                        Int(13),
                    ],
                ) => {
                    let body = profile::resource_name(file, "layer", ".AKB")?;
                    let (steps, scale, slot) = (*steps, *scale, *slot);
                    self.edit(steps)
                        .insert(slot, Actor::new(body, scale, [0; 2]));
                }
                (
                    29,
                    [
                        Int(y @ -720..=720),
                        Int(x @ -1280..=1280),
                        Int(steps @ 1..=255),
                        Int(scale @ 1..=100),
                        Bytes(file),
                        Int(slot @ 0..=2),
                        Int(14),
                        Int(13),
                    ],
                ) => {
                    let body = profile::resource_name(file, "layer", ".AKB")?;
                    let (steps, scale, slot, off) = (*steps, *scale, *slot, [*x, *y]);
                    self.edit(steps).insert(slot, Actor::new(body, scale, off));
                }
                (
                    29,
                    [
                        Int(steps @ 1..=255),
                        Int(slot @ 0..=2),
                        Bytes(file),
                        Int(1),
                        Int(13),
                    ],
                ) => {
                    let face = profile::resource_name(file, "layer", ".AKB")?;
                    let (steps, slot) = (*steps, *slot);
                    self.edit(steps)
                        .get_mut(&slot)
                        .context("expression without body")?
                        .face = Some(face);
                }
                (29, [Int(steps @ 1..=255), Int(slot @ 0..=2), Int(3), Int(13)]) => {
                    let slot = *slot;
                    self.edit(*steps).remove(&slot);
                }
                (29, [Int(steps @ 1..=255), Int(4), Int(13)]) => {
                    if self.pending.is_some() || !self.planes.is_empty() {
                        self.edit(*steps).clear();
                    }
                }
                (
                    29,
                    [
                        Int(amount @ -640..=640),
                        Int(axis @ 0..=1),
                        Int(slot @ 0..=2),
                        Int(7),
                        Int(13),
                    ],
                ) => {
                    let (slot, axis, amount) = (*slot, *axis as usize, *amount);
                    ensure!(
                        self.pending
                            .as_ref()
                            .unwrap_or(&self.planes)
                            .contains_key(&slot),
                        "gesture without actor"
                    );
                    self.gesture = Some((slot, axis, amount));
                    self.edit(4);
                }
                (
                    29,
                    [
                        Int(steps @ 1..=255),
                        Int(to @ 0..=2),
                        Int(from @ 0..=2),
                        Int(10),
                        Int(13),
                    ],
                ) => {
                    let (to, from) = (*to, *from);
                    let edit = self.edit(*steps);
                    let mut actor = edit.remove(&from).context("move without actor")?;
                    actor.offset = [0; 2];
                    edit.insert(to, actor);
                }
                (29, [Int(2), Int(13)]) => {
                    if self.pending.is_some() {
                        return Ok(Join(self.duration));
                    }
                }
                (29, [Int(11), Int(1006)]) => ensure!(self.pending.is_none(), "unfinished stage"),
                (29, [Int(steps @ 1..=255), Int(mode @ 0..=1), Int(112)]) => {
                    return Ok(Spin(*steps as u32, *mode == 1));
                }
                (
                    29,
                    [
                        Int(-16777216),
                        Int(steps @ 1..=256),
                        Int(rule @ 12),
                        Int(111),
                    ],
                ) => return Ok(Flash(*steps as u32, *rule as u32)),
                (29, [Int(113)]) => return Ok(Impact),
                (29, [Int(114)]) => {
                    return Ok(Slash(
                        self.flash_asset.take().context("missing effect surface")?,
                    ));
                }
                (29, [Int(mode @ 0..=1), Int(115)]) => self.snow = (*mode == 0).then_some(0),
                (3, [Int(0)]) => self.shift = Some([0; 2]),
                (3, [Int(y @ -32..=32), Int(x @ -32..=32), Int(1)]) if self.shift.is_some() => {
                    self.shift = Some([*x, *y]);
                    return Ok(Frame);
                }
                (3, [Int(2)]) if self.shift.is_some() => self.shift = None,
                // MAIN stops both auxiliary lanes before issuing its own
                // fade. On a script return the previous canvas is visible.
                (29, [Int(lane @ 0..=1), Int(1), Int(961)])
                    if self.module == "MAIN.MES" && self.vm.label.is_none() =>
                {
                    return Ok(StopAux(*lane as u8 + 1, 0));
                }
                (3, [Int(0), Int(0), Int(1)] | [Int(2)])
                | (
                    19,
                    [
                        Int(1),
                        Int(0),
                        Int(6),
                        Int(720),
                        Int(1280),
                        Int(0),
                        Int(0),
                        Int(6),
                    ]
                    | [Int(6), Int(11)]
                    | [Int(12), Int(6), Int(13)],
                )
                | (
                    29,
                    [Int(1), Int(116 | 1003 | 993)]
                    | [Int(128), Int(4), Int(1003)]
                    | [Int(5), Int(10)]
                    | [Int(7 | 6), Int(12)],
                ) if self.vm.label.is_none() && self.covered => {
                    self.previous = None;
                }
                _ => bail!(
                    "{}:{:#x} label {:?}: unsupported service {id} {:?}",
                    self.vm.module_name(m, library),
                    self.vm.pc,
                    self.vm.label,
                    a
                ),
            }
            self.reply(result)?;
        }
    }
}
