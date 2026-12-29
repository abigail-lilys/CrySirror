// SPDX-License-Identifier: MPL-2.0
use super::{
    CANVAS, Config, ENGINE_ID, Profile,
    design::{self, Action, SoundBank},
    emote::{Outcome, Sprites, StandRoutes, VOICE_CHANNEL, VoiceRoutes},
    legacy,
    source::*,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{
        AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, AudioSourceMeterSpec,
        ClientStorage, EngineQuery, HostServices, InputFrame, buttons,
    },
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

const BG: u32 = 0x7900;
const CURTAIN: u32 = 0x7901;
const TEXT: u32 = 0x7902;
const TEXT_BACK: u32 = 0x7903;
const LEGACY_DATE: u32 = 0x7904;
const STYLED_TEXT: u32 = 0x7980;
const STYLED_TEXT_SLOTS: u32 = 48;
const TITLE: u32 = 0x7920;
const CHOICE: u32 = 0x7940;
const LEGACY_PORTRAIT: u32 = 0x79c0;
const LEGACY_PORTRAIT_LAYERS: u32 = 32;
const LEGACY_SPRITE: u32 = 0x79e0;
const LEGACY_SPRITE_SLOTS: u32 = 32;
const PORTRAIT_LIVE_ROOT: u32 = 0x7a00;
const PORTRAIT_OLD_ROOT: u32 = 0x7a01;
const PORTRAIT_OLD: u32 = 0x7a20;

// β3 LSP descriptions are staged until START. Rendering stays in the
// shared compositor; this records only the legacy command's timeline.
#[derive(Clone, Copy)]
struct LspTrack<const N: usize> {
    from: [i32; N],
    to: [i32; N],
    ms: u64,
}

impl<const N: usize> LspTrack<N> {
    fn sample(self, elapsed: u64) -> [f32; N] {
        if elapsed >= self.ms {
            return self.to.map(|v| v as f32);
        }
        let elapsed = (elapsed * 30 / 1000) as f32 * (1000. / 30.);
        let rate = elapsed / self.ms as f32;
        std::array::from_fn(|i| self.from[i] as f32 + (self.to[i] - self.from[i]) as f32 * rate)
    }
}

struct LspFrame {
    path: String,
    size: [i32; 2],
}

struct LspArt {
    frames: Vec<LspFrame>,
    blend: &'static str,
}

struct LspShown {
    rect: [f32; 4],
    opacity: u8,
    visible: bool,
    frame: usize,
}

#[derive(Default)]
struct LegacySprite {
    pending_art: Option<LspArt>,
    pending_xy: Option<(LspTrack<2>, bool)>,
    pending_alpha: Option<LspTrack<1>>,
    pending_zoom: Option<LspTrack<1>>,
    xy: Option<(u64, LspTrack<2>)>,
    centered: bool,
    alpha: Option<(u64, LspTrack<1>)>,
    zoom: Option<(u64, LspTrack<1>)>,
    art: Option<LspArt>,
    shown: Option<LspShown>,
    pending_animation: bool,
    pending_frame_ms: Option<u64>,
    animation: Option<(u64, u64)>,
    animation_hold: usize,
    frame_ms: Option<u64>,
}
impl LegacySprite {
    fn frame_index(&self, now: u64, count: usize) -> usize {
        self.animation
            .map_or(self.animation_hold, |(since, frame_ms)| {
                (now.saturating_sub(since) / frame_ms % count as u64) as usize
            })
    }

    fn finish(&mut self, now: u64) {
        fn end_track<const N: usize>(track: &mut Option<(u64, LspTrack<N>)>, now: u64) {
            if let Some((start, track)) = track {
                *start = now;
                track.from = track.to;
                track.ms = 0;
            }
        }
        end_track(&mut self.xy, now);
        end_track(&mut self.alpha, now);
        end_track(&mut self.zoom, now);
        if let Some(art) = &self.art {
            // The β3 guide gives endpoints for scalar tracks, but no final
            // frame for a repeating clip. Keep the sampled frame as a stable
            // compatibility behavior, not a claim of vendor parity.
            self.animation_hold = self.frame_index(now, art.frames.len());
        }
        self.animation = None;
    }

    fn end(&self) -> u64 {
        self.xy
            .map_or(0, |(t, v)| t.saturating_add(v.ms))
            .max(self.alpha.map_or(0, |(t, v)| t.saturating_add(v.ms)))
            .max(self.zoom.map_or(0, |(t, v)| t.saturating_add(v.ms)))
    }
}

const ADVANCE: u64 = buttons::ENTER | buttons::SPACE | buttons::MOUSE_LEFT;
const LIMIT: usize = 2 * 1024 * 1024;
const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceBundle {
    scripts: Vec<String>,
    title: String,
    selection: String,
    transitions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folders: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    voices: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stands: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_macros: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_main: Option<String>,
}

struct Sources {
    code: Program,
    title: Vec<design::Button>,
    choices: design::ChoiceGeometry,
    legacy_starts: BTreeMap<i32, String>,
    title_bgm: Option<String>,
    rules: BTreeMap<u16, (String, u16)>,
    sound_folders: design::SoundFolders,
    voice_routes: VoiceRoutes,
    stand_routes: StandRoutes,
    portraits: legacy::Portraits,
    date_design: Option<legacy::DateDesign>,
    message_sizes: BTreeMap<String, u16>,
    identity: [u8; 32],
    bundle: SourceBundle,
}

impl Sources {
    fn load(
        storage: &dyn ClientStorage,
        cfg: &Config,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self> {
        let mut remaining = LIMIT;
        let mut load = |path: &str| -> Result<String> {
            ensure!(!cancelled(), "ERIS boot cancelled");
            let reader = storage.open_asset(&VfsPath::new(Mount::Asset, path)?)?;
            let length = usize::try_from(reader.len()?)?;
            ensure!(
                (1..=remaining.min(256 * 1024)).contains(&length),
                "ERIS loose source byte limit"
            );
            remaining -= length;
            let mut data = vec![0; length];
            let mut offset = 0;
            while offset < length {
                ensure!(!cancelled(), "ERIS boot cancelled");
                let end = (offset + 65536).min(length);
                let n = reader.read_at(offset as u64, &mut data[offset..end])?;
                ensure!(n > 0 && n <= end - offset, "incomplete ERIS source read");
                offset += n;
            }
            decode(&data).with_context(|| format!("ERIS source {path}"))
        };
        let mut text = Vec::with_capacity(cfg.scripts.len());
        for path in &cfg.scripts {
            text.push(load(path)?);
        }
        let folders = format!("{}/script/UserDefine/フォルダ定義.txt", cfg.root);
        let folders = storage
            .metadata(Mount::Asset, &folders)?
            .map(|_| load(&folders))
            .transpose()?;
        let mut optional_definition = |file: &str| -> Result<Option<String>> {
            let path = format!("{}/script/UserDefine/{file}", cfg.root);
            storage
                .metadata(Mount::Asset, &path)?
                .map(|_| load(&path))
                .transpose()
        };
        let (voices, legacy_macros) = match cfg.profile {
            Profile::Eris092 => (None, optional_definition("macro.txt")?),
            Profile::Eris4 => (optional_definition("キャラ番号・音声定義.txt")?, None),
        };
        let stands = optional_definition("立ち絵定義.txt")?;
        let legacy_main = if cfg.profile == Profile::Eris092 {
            optional_definition("メイン設計.txt")?
        } else {
            None
        };
        Self::assemble(
            SourceBundle {
                scripts: text,
                title: load(&format!("{}/{}", cfg.root, cfg.profile.title_definition()))?,
                selection: load(&format!("{}/{}", cfg.root, cfg.profile.choice_definition()))?,
                transitions: load(&format!(
                    "{}/script/UserDefine/トランジション定義.txt",
                    cfg.root
                ))?,
                folders,
                voices,
                stands,
                legacy_macros,
                legacy_main,
            },
            cfg,
        )
    }

    fn assemble(bundle: SourceBundle, cfg: &Config) -> Result<Self> {
        ensure!(
            bundle.scripts.len() == cfg.scripts.len(),
            "ERIS source count mismatch"
        );
        let mut hash = Sha256::new();
        let mut total = 0usize;
        for piece in bundle
            .scripts
            .iter()
            .chain([&bundle.title, &bundle.selection, &bundle.transitions])
            .chain(bundle.folders.iter())
            .chain(bundle.voices.iter())
            .chain(bundle.stands.iter())
            .chain(bundle.legacy_macros.iter())
            .chain(bundle.legacy_main.iter())
        {
            total = total
                .checked_add(piece.len())
                .context("ERIS decoded byte overflow")?;
            ensure!(
                !piece.is_empty()
                    && piece.len() <= 512 * 1024
                    && total <= LIMIT * 2
                    && !piece.as_bytes().contains(&0),
                "ERIS decoded source budget"
            );
            hash.update((piece.len() as u64).to_le_bytes());
            hash.update(piece.as_bytes());
        }
        let code = Program::parse(&bundle.scripts)?;
        let (title, legacy_starts, title_bgm, choices) = match cfg.profile {
            Profile::Eris4 => (
                design::title(&bundle.title).context("parse loose ERIS title design")?,
                BTreeMap::new(),
                None,
                design::selection(&bundle.selection)
                    .context("parse loose ERIS selection definition")?,
            ),
            Profile::Eris092 => {
                let parsed =
                    legacy::Title::parse(&bundle.title).context("parse ERIS 0.92 title design")?;
                for label in parsed.starts.values() {
                    code.target(label)?;
                }
                (
                    parsed.buttons,
                    parsed.starts,
                    parsed.bgm,
                    legacy::selection(&bundle.selection)
                        .context("parse ERIS 0.92 selection design")?,
                )
            }
        };
        let rules = transition_rules(&bundle.transitions)
            .context("parse loose ERIS transition definition")?;
        let sound_folders = design::sound_folders(bundle.folders.as_deref())?;
        let voice_routes = VoiceRoutes::parse(bundle.voices.as_deref())?;
        let (stand_routes, portraits) = match cfg.profile {
            Profile::Eris092 => (
                StandRoutes::default(),
                legacy::Portraits::parse(
                    bundle.legacy_macros.as_deref(),
                    bundle.stands.as_deref(),
                )?,
            ),
            Profile::Eris4 => (
                StandRoutes::parse(bundle.stands.as_deref())?,
                legacy::Portraits::default(),
            ),
        };
        let date_design = bundle
            .legacy_main
            .as_deref()
            .map(legacy::DateDesign::parse)
            .transpose()?
            .flatten();
        let message_sizes = bundle
            .legacy_main
            .as_deref()
            .map(legacy::message_sizes)
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            code,
            title,
            choices,
            legacy_starts,
            title_bgm,
            rules,
            sound_folders,
            voice_routes,
            stand_routes,
            portraits,
            date_design,
            message_sizes,
            identity: hash.finalize().into(),
            bundle,
        })
    }
}

fn transition_rules(src: &str) -> Result<BTreeMap<u16, (String, u16)>> {
    let mut out = BTreeMap::new();
    let (mut asset, mut width) = (None, 128u16);
    for line in src
        .lines()
        .map(line_code)
        .map(str::trim)
        .filter(|x| x.starts_with("\\TR"))
    {
        let (name, a) = command(line)?;
        match (name, a.as_slice()) {
            ("TR.FILE", [name]) => {
                let name = string(name);
                if name.is_empty() {
                    asset = None;
                } else {
                    relative(name)?;
                    asset = Some(name.to_owned());
                }
            }
            ("TR.A", [x]) => {
                width = string(x).parse()?;
            }
            ("TRDEF", [id]) => {
                if let (Ok(id), Some(asset)) = (string(id).parse::<u16>(), asset.take())
                    && id != 0
                {
                    ensure!((1..=4096).contains(&width), "ERIS transition width");
                    out.insert(id, (asset, width));
                }
                width = 128;
            }
            _ => {}
        }
    }
    Ok(out)
}

struct Boot {
    receiver: Receiver<Result<Sources, String>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Boot {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
enum Wait {
    Run,
    Text,
    Title(u16),
    LegacyTitle,
    Choice(Vec<String>),
    Delay { until: u64, click: bool },
    LegacyDelay { until: u64, ctrl: bool },
    End,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    pc: usize,
    wait: Wait,
    selection: usize,
    variables: BTreeMap<u16, i32>,
    choice_targets: Vec<String>,
    transcript: String,
    curtain: bool,
    last_label: String,
    layers: BTreeSet<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_choice_mask: Option<Vec<bool>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    legacy_globals: BTreeMap<u16, i32>,
    #[serde(default)]
    legacy_keep_text: bool,
    #[serde(default)]
    legacy_lsp_disable_skip: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_date: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_next_size: Option<u16>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    legacy_portrait_offsets: BTreeMap<u32, i32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    identity: [u8; 32],
    config: Config,
    state: State,
    source: SourceBundle,
}

pub(crate) struct Runtime {
    client: ClientId,
    config: Config,
    sources: Option<Sources>,
    boot: Option<Boot>,
    state: Option<State>,
    title_rects: Vec<[i32; 4]>,
    choice_rects: Vec<[i32; 4]>,
    audio: Option<u64>,
    sprites: Sprites,
    pending_portraits: BTreeMap<u32, legacy::Portrait>,
    legacy_sprites: BTreeMap<u32, LegacySprite>,
    embedded_yst: Option<Box<crate::yst::Runtime>>,
}
impl Runtime {
    pub(crate) fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            sources: None,
            boot: None,
            state: None,
            title_rects: vec![],
            choice_rects: vec![],
            audio: None,
            sprites: Sprites::default(),
            pending_portraits: BTreeMap::new(),
            legacy_sprites: BTreeMap::new(),
            embedded_yst: None,
        })
    }

    fn load_poll(&mut self, h: &mut dyn HostServices) -> Result<bool> {
        if self.sources.is_some() {
            return Ok(true);
        }
        if self.boot.is_none() {
            let storage = h.storage(self.client)?;
            let config = self.config.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("crysirror-eris-source".into())
                .spawn(move || {
                    let _ = tx.send(
                        Sources::load(storage.as_ref(), &config, || flag.load(Ordering::Acquire))
                            .map_err(|e| format!("{e:#}")),
                    );
                })?;
            self.boot = Some(Boot { receiver: rx, stop });
            return Ok(false);
        }
        let data = match self.boot.as_ref().unwrap().receiver.try_recv() {
            Ok(r) => r.map_err(anyhow::Error::msg)?,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => bail!("ERIS source worker stopped"),
        };
        self.state = Some(State {
            pc: data.code.target("SCENARIO_START")?,
            wait: Wait::Run,
            selection: 0,
            choice_targets: vec![],
            variables: BTreeMap::new(),
            transcript: String::new(),
            curtain: false,
            last_label: "SCENARIO_START".into(),
            layers: BTreeSet::new(),
            legacy_choice_mask: None,
            legacy_globals: BTreeMap::new(),
            legacy_keep_text: false,
            legacy_lsp_disable_skip: false,
            legacy_date: None,
            legacy_next_size: None,
            legacy_portrait_offsets: BTreeMap::new(),
        });
        self.sprites
            .set_routes(data.voice_routes.clone(), data.stand_routes.clone());
        self.sources = Some(data);
        self.boot = None;
        Ok(true)
    }

    fn s(&self) -> &State {
        self.state.as_ref().expect("prepared ERIS state")
    }
    fn s_mut(&mut self) -> &mut State {
        self.state.as_mut().expect("prepared ERIS state")
    }
    fn src(&self) -> &Sources {
        self.sources.as_ref().expect("loaded ERIS source")
    }

    fn submit(&mut self, h: &mut dyn HostServices, mut commands: Vec<Value>) -> Result<()> {
        // The layer store rejects removal of a missing layer. Retain only
        // removals for this adapter's already published owned layer IDs.
        let mut layers = self.s().layers.clone();
        commands.retain(|op| match op["op"].as_str() {
            Some("remove") => op["id"]
                .as_u64()
                .is_some_and(|id| layers.remove(&(id as u32))),
            Some("put") => {
                layers.insert(
                    op["layer"]["id"]
                        .as_u64()
                        .expect("typed ERIS layer identity") as u32,
                );
                true
            }
            _ => true,
        });
        if !commands.is_empty() {
            h.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":commands}))?,
            )?;
            self.s_mut().layers = layers;
        }
        Ok(())
    }

    fn asset(
        &self,
        h: &mut dyn HostServices,
        base: &str,
        name: &str,
        extensions: &[&str],
    ) -> Result<String> {
        relative(name)?;
        let storage = h.storage(self.client)?;
        for ext in extensions.iter().copied().chain(std::iter::once("")) {
            let candidate = if base.is_empty() {
                format!("{}/{name}{ext}", self.config.root)
            } else {
                format!("{}/{base}/{name}{ext}", self.config.root)
            };
            relative(&candidate)?;
            if storage.metadata(Mount::Asset, &candidate)?.is_some() {
                return Ok(candidate);
            }
        }
        bail!("missing ERIS asset in {base}: {name}")
    }

    fn image(
        &self,
        h: &mut dyn HostServices,
        path: &str,
        xy: [i32; 2],
        id: u32,
        z: i32,
    ) -> Result<(Value, [i32; 4])> {
        let [w, height] = h.image_size(self.client, path)?;
        ensure!(
            w <= 8192 && height <= 8192 && xy.iter().all(|v| (-8192..=8192).contains(v)),
            "ERIS image bounds"
        );
        let rect = [xy[0], xy[1], w as i32, height as i32];
        Ok((put(id, z, rect, json!({"kind":"image","asset":path})), rect))
    }

    fn jump(&mut self, to: &str) -> Result<()> {
        let pc = self.src().code.target(to)?;
        self.s_mut().pc = pc;
        self.s_mut().last_label = normalize(to);
        Ok(())
    }

    fn paint_title(&mut self, h: &mut dyn HostServices, replace: bool) -> Result<()> {
        let mut ops = Vec::new();
        if replace {
            ops.extend([BG, CURTAIN].into_iter().map(remove));
            ops.extend(clear_dialogue());
            ops.extend((LEGACY_DATE..LEGACY_DATE + 4).map(remove));
            ops.extend((0..24).map(|i| remove(TITLE + i)));
            ops.extend(self.end_portrait_fade());
            ops.extend((0..LEGACY_PORTRAIT_LAYERS).map(|i| remove(LEGACY_PORTRAIT + i)));
            ops.push(remove(PORTRAIT_LIVE_ROOT));
            ops.extend((0..LEGACY_SPRITE_SLOTS).map(|i| remove(LEGACY_SPRITE + i)));
        }
        let mut rects = Vec::new();
        for (i, item) in self.src().title.iter().enumerate() {
            let resource = if let Some(over) = &item.over {
                if self.s().selection == i {
                    over.clone()
                } else {
                    item.resource.clone()
                }
            } else if matches!(item.action, Action::Background) {
                item.resource.clone()
            } else {
                let suffix = if self.s().selection == i {
                    "_over"
                } else {
                    "_off"
                };
                format!("{}{suffix}", item.resource)
            };
            let path = if item.over.is_some() {
                self.asset(h, "", &resource, &[".png", ".jpg"])?
            } else {
                self.asset(h, "cgsys", &resource, &[".png"])?
            };
            let (command, rect) = self.image(h, &path, item.xy, TITLE + i as u32, item.z)?;
            ops.push(command);
            rects.push(rect);
        }
        self.submit(h, ops)?;
        self.title_rects = rects;
        Ok(())
    }

    fn paint_choices(&mut self, h: &mut dyn HostServices, labels: &[String]) -> Result<()> {
        let style = &self.src().choices;
        let n = i32::try_from(labels.len())?;
        let mut cmds = if self.config.profile == Profile::Eris092 {
            Vec::new()
        } else {
            vec![remove(TEXT), remove(TEXT_BACK)]
        };
        let mut rects = vec![];
        for (i, label) in labels.iter().enumerate() {
            let i = i as i32;
            // Original ES.SEL.REF uses the number of bars, not n-1.
            let y = style.center_y
                - if style.centered {
                    n * style.step / 2
                } else {
                    0
                }
                + i * style.step;
            let focused = self.s().selection == i as usize;
            let path = if let Some(arts) = &style.arts {
                self.asset(h, "", &arts[usize::from(focused)], &[".png", ".jpg"])?
            } else {
                let state = if focused { "over" } else { "off" };
                self.asset(h, "cgsys", &format!("select/btn_select_{state}"), &[".png"])?
            };
            let (img, rect) = self.image(h, &path, [style.x, y], CHOICE + i as u32 * 2, 1000)?;
            cmds.push(img);
            rects.push(rect);
            cmds.push(put(CHOICE+i as u32*2+1,1001,[rect[0]+14,rect[1]+style.text_y,rect[2]-28,rect[3]-style.text_y-3],
                json!({"kind":"text","text":label,"font":self.config.font,"size":style.text_size,"color":[136,204,238,255]})));
        }
        self.submit(h, cmds)?;
        self.choice_rects = rects;
        Ok(())
    }

    fn end_portrait_fade(&self) -> Vec<Value> {
        if !self.s().layers.contains(&PORTRAIT_OLD_ROOT) {
            return Vec::new();
        }
        let mut ops = vec![json!({"op":"end_crossfade","id":PORTRAIT_OLD_ROOT})];
        ops.extend((0..LEGACY_PORTRAIT_LAYERS).map(|i| remove(PORTRAIT_OLD + i)));
        ops.push(remove(PORTRAIT_OLD_ROOT));
        ops.push(json!({"op":"set_visible","id":PORTRAIT_LIVE_ROOT,"visible":true}));
        ops
    }

    fn poll_portrait_fade(&mut self, h: &mut dyn HostServices) -> Result<()> {
        if self.s().layers.contains(&PORTRAIT_OLD_ROOT) {
            let fade: Value = serde_json::from_slice(
                &h.query_engine(self.client, EngineQuery::LayerCrossfade(PORTRAIT_OLD_ROOT))?,
            )?;
            let finished = fade.is_null()
                || fade["elapsed_ms"]
                    .as_u64()
                    .context("ERIS portrait fade clock")?
                    >= fade["duration_ms"]
                        .as_u64()
                        .context("ERIS portrait fade duration")?;
            if finished {
                self.submit(h, self.end_portrait_fade())?;
            }
        }
        Ok(())
    }

    fn portrait_root(id: u32, visible: bool) -> Value {
        json!({"op":"put","layer":{"id":id,"rect":[0,0,CANVAS[0],CANVAS[1]],
            "order":[500,0],"visible":visible,"paint":{"kind":"group"}}})
    }

    fn publish_portraits(&mut self, h: &mut dyn HostServices) -> Result<()> {
        if self.pending_portraits.is_empty() {
            return Ok(());
        }
        let mut changes = BTreeMap::new();
        for pose in self.pending_portraits.values() {
            let slot = (pose.actor - 1) * 2;
            let body = self.asset(h, "", &pose.body, &[".png", ".jpg"])?;
            let face = self.asset(h, "", &pose.face, &[".png", ".jpg"])?;
            let (base, [bx, by, bw, bh]) =
                self.image(h, &body, pose.at, LEGACY_PORTRAIT + slot, 500 + slot as i32)?;
            let (expression, [fx, fy, fw, fh]) = self.image(
                h,
                &face,
                pose.face_at,
                LEGACY_PORTRAIT + slot + 1,
                501 + slot as i32,
            )?;
            ensure!(
                fx >= bx && fy >= by && fx + fw <= bx + bw && fy + fh <= by + bh,
                "legacy portrait expression exceeds body bounds"
            );
            changes.insert(LEGACY_PORTRAIT + slot, base["layer"].clone());
            changes.insert(LEGACY_PORTRAIT + slot + 1, expression["layer"].clone());
        }
        let mut before = BTreeMap::new();
        for id in LEGACY_PORTRAIT..LEGACY_PORTRAIT + LEGACY_PORTRAIT_LAYERS {
            if self.s().layers.contains(&id) {
                let layer: Value =
                    serde_json::from_slice(&h.query_engine(self.client, EngineQuery::Layer(id))?)?;
                ensure!(
                    layer["id"].as_u64() == Some(u64::from(id)),
                    "missing ERIS portrait layer"
                );
                before.insert(id, layer);
            }
        }
        // The stock route often repeats the same expression. Do not
        // restart a running fade when the requested art/placement is unchanged.
        changes.retain(|id, layer| {
            !before.get(id).is_some_and(|old| {
                old["paint"]["asset"] == layer["paint"]["asset"]
                    && (0..4).all(|i| old["rect"][i].as_f64() == layer["rect"][i].as_f64())
                    && old["parent"].as_u64() == Some(u64::from(PORTRAIT_LIVE_ROOT))
            })
        });
        if !changes.is_empty() {
            let mut ops = self.end_portrait_fade();
            let ms = self.src().portraits.fade;
            if ms > 0 {
                ops.push(Self::portrait_root(PORTRAIT_OLD_ROOT, true));
                for (&id, layer) in &before {
                    let mut old = layer.clone();
                    old["id"] = json!(PORTRAIT_OLD + id - LEGACY_PORTRAIT);
                    old["parent"] = json!(PORTRAIT_OLD_ROOT);
                    ops.push(json!({"op":"put","layer":old}));
                }
            }
            ops.push(Self::portrait_root(PORTRAIT_LIVE_ROOT, ms == 0));
            // Rootless poses from older checkpoints move under the shared
            // group too. Existing canonical children otherwise remain owned.
            for (&id, layer) in &before {
                if !changes.contains_key(&id)
                    && layer["parent"].as_u64() != Some(u64::from(PORTRAIT_LIVE_ROOT))
                {
                    ops.push(json!({"op":"set_parent","id":id,"parent":PORTRAIT_LIVE_ROOT}));
                }
            }
            for mut layer in changes.into_values() {
                layer["parent"] = json!(PORTRAIT_LIVE_ROOT);
                ops.push(json!({"op":"put","layer":layer}));
            }
            if ms > 0 {
                ops.push(json!({"op":"begin_crossfade","id":PORTRAIT_OLD_ROOT,
                    "source":PORTRAIT_LIVE_ROOT,"duration_ms":ms}));
            }
            self.submit(h, ops)?;
        }
        self.pending_portraits.clear();
        Ok(())
    }

    fn dialogue(&mut self, h: &mut dyn HostServices, text: &str) -> Result<()> {
        let keep = self.config.profile == Profile::Eris092 && self.s().legacy_keep_text;
        let text = if keep {
            text.strip_suffix(r"\c").unwrap_or(text)
        } else {
            text
        };
        ensure!(text.chars().count() < 240, "ERIS long page");
        self.publish_portraits(h)?;
        let mut ops = clear_dialogue();
        ops.push(put(
            TEXT_BACK,
            1200,
            [18, 425, 764, 157],
            json!({"kind":"solid","color":[0,0,0,140]}),
        ));
        let scoped_size = self.s().legacy_next_size;
        if self.config.profile == Profile::Eris092 && (text.contains('\\') || scoped_size.is_some())
        {
            let runs = legacy::message_runs(
                text,
                &self.src().message_sizes,
                scoped_size.unwrap_or(legacy::MESSAGE_SIZE),
            )?;
            let plain: String = runs.iter().map(|r| r.text.as_str()).collect();
            ops.extend(self.styled_text(h, &runs)?);
            self.s_mut().transcript = plain;
        } else {
            ensure!(!text.contains('\\'), "unsupported ERIS inline text control");
            ops.push(put(TEXT,1201,[41,451,716,107],json!({"kind":"text","text":text,"font":self.config.font,"size":23,"color":[239,246,255,255]})));
            self.s_mut().transcript = text.into();
        }
        self.submit(h, ops)?;
        self.s_mut().legacy_next_size = None;
        if !keep {
            self.s_mut().wait = Wait::Text;
        }
        Ok(())
    }

    fn styled_text(
        &self,
        h: &mut dyn HostServices,
        runs: &[legacy::MessageRun],
    ) -> Result<Vec<Value>> {
        let font = h.text_measurement(self.client)?;
        let name = &self.config.font;
        let mut lines = vec![Vec::<(legacy::MessageRun, f32, f32, f32)>::new()];
        let mut width = 0.0;
        for run in runs {
            if run.text == "\n" {
                lines.push(Vec::new());
                width = 0.;
                continue;
            }
            let mut fragment = run.clone();
            fragment.text.clear();
            for c in run.text.chars() {
                fragment.text.push(c);
                if width
                    + font
                        .measure_simple(name, run.size.into(), &fragment.text)?
                        .advance
                    > 716.
                {
                    fragment.text.pop();
                    if !fragment.text.is_empty() {
                        let m = font.measure_simple(name, run.size.into(), &fragment.text)?;
                        lines.last_mut().unwrap().push((
                            fragment.clone(),
                            m.advance,
                            m.ascent,
                            m.line_height,
                        ));
                    }
                    lines.push(Vec::new());
                    width = 0.;
                    fragment.text.clear();
                    fragment.text.push(c);
                }
            }
            if !fragment.text.is_empty() {
                let m = font.measure_simple(name, run.size.into(), &fragment.text)?;
                width += m.advance;
                lines
                    .last_mut()
                    .unwrap()
                    .push((fragment, m.advance, m.ascent, m.line_height));
            }
        }
        let mut draws = vec![];
        let mut y = 451.0_f32;
        for line in lines {
            let ascent = line.iter().map(|part| part.2).fold(0., f32::max);
            let line_height = line.iter().map(|part| part.3).fold(23., f32::max);
            let mut x = 41.0_f32;
            for (run, advance, run_ascent, _) in line {
                ensure!(
                    draws.len() < STYLED_TEXT_SLOTS as usize,
                    "ERIS styled text layer budget"
                );
                let top = y + ascent - run_ascent;
                if top < 558. {
                    draws.push(json!({"op":"put","layer":{
                        "id":STYLED_TEXT + draws.len() as u32,
                        "rect":[x,top,(757.-x).max(1.),(558.-top).max(1.)],
                        "order":[1201,draws.len()],
                        "paint":{"kind":"text","text":run.text,"font":name,"size":run.size,"color":run.color}
                    }}));
                }
                x += advance;
            }
            y += line_height;
        }
        Ok(draws)
    }

    fn boot_title(&mut self, h: &mut dyn HostServices, variable: Option<u16>) -> Result<()> {
        self.sprites.clear(h, self.client)?;
        self.pending_portraits.clear();
        self.legacy_sprites.clear();
        self.s_mut().legacy_next_size = None;
        self.s_mut().legacy_portrait_offsets.clear();
        let index = self
            .src()
            .title
            .iter()
            .position(|b| matches!(b.action, Action::Start(_)))
            .context("ERIS title start button")?;
        self.s_mut().selection = index;
        self.paint_title(h, true)?;
        self.s_mut().wait = variable.map_or(Wait::LegacyTitle, Wait::Title);
        if let Some(sound) = self.src().title_bgm.clone() {
            self.start_audio(
                h,
                &sound,
                SoundBank::MUSIC,
                0,
                AudioParameters {
                    looping: true,
                    ..Default::default()
                },
            )?;
        }
        self.s_mut().curtain = false;
        self.s_mut().transcript.clear();
        Ok(())
    }

    fn leave_title(&mut self, h: &mut dyn HostServices) -> Result<()> {
        self.submit(
            h,
            (0..self.src().title.len())
                .map(|i| remove(TITLE + i as u32))
                .collect(),
        )?;
        self.title_rects.clear();
        Ok(())
    }

    fn poll(
        &mut self,
        h: &mut dyn HostServices,
        input: &mut InputFrame,
    ) -> Result<Option<VmYield>> {
        if let Some(ticket) = self.audio {
            let p = h.audio_preparation(self.client, ticket)?;
            match p.phase {
                AudioPreparePhase::Pending => return Ok(Some(VmYield::BudgetExhausted)),
                AudioPreparePhase::Failed => {
                    h.release_audio(self.client, ticket)?;
                    self.audio = None;
                    bail!("ERIS audio preparation failed: {:?}", p.error);
                }
                AudioPreparePhase::Ready => {
                    h.release_audio(self.client, ticket)?;
                    self.audio = None;
                }
            }
        }
        let wait = self.s().wait.clone();
        let title_variable = match wait {
            Wait::Title(value) => Some(value),
            _ => None,
        };
        match wait {
            Wait::Run => return Ok(None),
            Wait::End => return Ok(Some(VmYield::Halted)),
            Wait::Delay { until, click }
                if h.now_ms() < until && !(click && input.buttons_pressed & ADVANCE != 0) =>
            {
                return Ok(Some(VmYield::WaitUntil(until)));
            }
            Wait::LegacyDelay { until, ctrl }
                if h.now_ms() < until
                    && !(ctrl
                        && (input.buttons_down | input.buttons_pressed) & buttons::CTRL != 0) =>
            {
                return Ok(Some(VmYield::WaitUntil(until)));
            }
            Wait::Delay { .. } | Wait::LegacyDelay { .. } => {}
            Wait::Text => {
                if input.buttons_pressed & ADVANCE == 0 {
                    return Ok(Some(VmYield::WaitForInput));
                }
                self.submit(h, clear_dialogue())?;
                self.s_mut().transcript.clear();
            }
            Wait::Title(_) | Wait::LegacyTitle => {
                if self.title_rects.is_empty() {
                    self.paint_title(h, false)?;
                }
                let actions = self
                    .src()
                    .title
                    .iter()
                    .map(|b| !matches!(b.action, Action::Background))
                    .collect::<Vec<_>>();
                let (next, execute) =
                    interact(input, &self.title_rects, &actions, self.s().selection);
                if next != self.s().selection {
                    self.s_mut().selection = next;
                    self.paint_title(h, false)?;
                }
                let action = if input.buttons_pressed & buttons::ESCAPE != 0 {
                    Some(Action::End)
                } else if execute {
                    Some(self.src().title[next].action.clone())
                } else {
                    None
                };
                match action {
                    None => return Ok(Some(VmYield::WaitForInput)),
                    Some(Action::Start(value)) => {
                        self.leave_title(h)?;
                        if let Some(variable) = title_variable {
                            self.s_mut().variables.insert(variable, value);
                        } else {
                            let label = self
                                .src()
                                .legacy_starts
                                .get(&value)
                                .cloned()
                                .context("missing ERIS 0.92 title route")?;
                            h.submit_audio(
                                self.client,
                                AudioRequest::Stop {
                                    channel: SoundBank::MUSIC.channel(0),
                                    fade_ms: 1000.0,
                                },
                            )?;
                            self.jump(&label)?;
                        }
                    }
                    Some(Action::End) => {
                        self.s_mut().wait = Wait::End;
                        return Ok(Some(VmYield::Halted));
                    }
                    Some(Action::Load) => bail!(
                        "ERIS original save screen is unsupported; F9 restores a CrySirror snapshot"
                    ),
                    Some(Action::Unsupported(s)) => {
                        bail!("ERIS title action {s} is not implemented")
                    }
                    Some(Action::Background) => return Ok(Some(VmYield::WaitForInput)),
                }
            }
            Wait::Choice(labels) => {
                if self.choice_rects.is_empty() {
                    self.paint_choices(h, &labels)?;
                }
                let (next, execute) = interact(
                    input,
                    &self.choice_rects,
                    &vec![true; labels.len()],
                    self.s().selection,
                );
                if next != self.s().selection {
                    self.s_mut().selection = next;
                    self.paint_choices(h, &labels)?;
                }
                if !execute {
                    return Ok(Some(VmYield::WaitForInput));
                }
                let dest = self.s().choice_targets[next].clone();
                self.jump(&dest)?;
                self.submit(
                    h,
                    (0..labels.len() as u32 * 2)
                        .map(|i| remove(CHOICE + i))
                        .collect(),
                )?;
                self.s_mut().choice_targets.clear();
                self.choice_rects.clear();
                if self.config.profile == Profile::Eris092 {
                    self.submit(h, clear_dialogue())?;
                    self.s_mut().transcript.clear();
                }
            }
        }
        input.buttons_pressed &= !ADVANCE;
        self.s_mut().wait = Wait::Run;
        Ok(None)
    }

    fn transition(
        &mut self,
        h: &mut dyn HostServices,
        ms: u64,
        mode: u16,
        mut ops: Vec<Value>,
    ) -> Result<()> {
        if ms > 0 {
            let effect = if mode == 0 {
                json!({"kind":"crossfade"})
            } else {
                let (asset, vague) = self
                    .src()
                    .rules
                    .get(&mode)
                    .with_context(|| format!("unsupported ERIS transition {mode}"))?;
                let path = self.asset(h, "cg/tr", asset, &[".png"])?;
                json!({"kind":"mask","asset":path,"vague":vague})
            };
            ops.insert(
                0,
                json!({"op":"transition","transition":{"effect":effect,"duration_ms":ms}}),
            );
        }
        self.submit(h, ops)
    }

    fn start_audio(
        &mut self,
        h: &mut dyn HostServices,
        name: &str,
        bank: SoundBank,
        slot: u32,
        parameters: AudioParameters,
    ) -> Result<()> {
        let path = self.asset(
            h,
            self.src().sound_folders.path(bank),
            name,
            &[".ogg", ".wav"],
        )?;
        self.audio = Some(h.begin_audio(
            self.client,
            AudioRequest::PlayAsset {
                channel: bank.channel(slot),
                source: AudioAsset {
                    path: VfsPath::new(Mount::Asset, &path)?,
                    frame_limit: None,
                },
                intro: None,
                parameters,
            },
        )?);
        Ok(())
    }

    fn sound(&mut self, h: &mut dyn HostServices, name: &str, fields: &[&str]) -> Result<bool> {
        if self.config.profile == Profile::Eris092 && !matches!(name, "BGM" | "SE") {
            return Ok(false);
        }
        let stop = name.ends_with(".STOP");
        let op = name.strip_suffix(".STOP").unwrap_or(name);
        let Some((bank, slot)) = SoundBank::alias(op) else {
            return Ok(false);
        };
        let channel = bank.channel(slot);
        if stop {
            ensure!(fields.len() <= 1, "unsupported ERIS audio stop operands");
            h.submit_audio(
                self.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: Self::duration(fields.first())? as f32,
                },
            )?;
            return Ok(true);
        }
        ensure!(fields.len() <= 5, "unsupported ERIS sound operands");
        let file = fields.first().map_or("", |v| string(v));
        let fade_ms = Self::duration(fields.get(1).filter(|v| **v != "-1"))? as f32;
        let option = |i| {
            fields
                .get(i)
                .copied()
                .filter(|v: &&str| !v.is_empty() && *v != "-1")
                .map(num)
                .transpose()
        };
        let gain = option(2)?;
        let passes = option(3)?;
        ensure!(
            gain.is_none_or(|n| (0..=256).contains(&n))
                && passes.is_none_or(|n| matches!(n, 0 | 1))
                && option(4)?.is_none_or(|n| n == 0),
            "unsupported ERIS audio volume, repeat, or end wait"
        );
        if file.is_empty() {
            if let Some(gain) = gain {
                h.submit_audio(
                    self.client,
                    AudioRequest::SetGain {
                        channel,
                        gain: gain as f32 / 256.0,
                        fade_ms,
                    },
                )?;
            } else {
                h.submit_audio(self.client, AudioRequest::Stop { channel, fade_ms })?;
            }
        } else {
            self.start_audio(
                h,
                file,
                bank,
                slot,
                AudioParameters {
                    gain: gain.unwrap_or(256) as f32 / 256.0,
                    looping: passes.map_or_else(|| bank.loops_by_default(), |n| n == 0),
                    fade_ms,
                    ..Default::default()
                },
            )?;
        }
        Ok(true)
    }

    fn duration(a: Option<&&str>) -> Result<u64> {
        let Some(a) = a.filter(|s| !s.is_empty()) else {
            return Ok(0);
        };
        let t = a.parse()?;
        ensure!(t <= 60_000, "ERIS native duration budget");
        Ok(t)
    }

    fn lsp_frame(&self, h: &mut dyn HostServices, name: &str) -> Result<LspFrame> {
        let path = self.asset(h, "cg", name, &[".png", ".jpg"])?;
        let [w, height] = h.image_size(self.client, &path)?.map(i32::try_from);
        let size = [w?, height?];
        ensure!(
            size.into_iter().all(|v| (1..=8192).contains(&v)),
            "ERIS LSP image bounds"
        );
        Ok(LspFrame { path, size })
    }

    fn lsp_blend(mode: Option<&&str>) -> Result<&'static str> {
        Ok(match mode.copied().unwrap_or("0") {
            "0" => "normal",
            "1" => "add",
            "2" => "subtract",
            value => bail!("unsupported ERIS β3 sprite blend {value}"),
        })
    }

    fn tick_legacy_sprites(&mut self, h: &mut dyn HostServices, now: u64) -> Result<()> {
        let mut ops = Vec::new();
        for (&slot, sprite) in &mut self.legacy_sprites {
            let Some(art) = &sprite.art else {
                continue;
            };
            let [x, y] = sprite
                .xy
                .map_or([0., 0.], |(t, v)| v.sample(now.saturating_sub(t)));
            let [alpha] = sprite
                .alpha
                .map_or([256.], |(t, v)| v.sample(now.saturating_sub(t)));
            let opacity = (alpha * (255. / 256.)).round() as u8;
            let [zoom] = sprite
                .zoom
                .map_or([100.], |(t, v)| v.sample(now.saturating_sub(t)));
            let index = sprite.frame_index(now, art.frames.len());
            let frame = &art.frames[index];
            let [w, height] = frame.size.map(|n| n as f32 * zoom / 100.);
            let anchor = if sprite.centered { 0.5 } else { 0. };
            let visible = zoom > 0.;
            // The shared layer API requires positive rectangles. Zero zoom
            // hides the owned drawable instead of submitting invalid geometry.
            let rect = [
                x - w * anchor,
                y - height * anchor,
                w.max(1.),
                height.max(1.),
            ];
            let id = LEGACY_SPRITE + slot - 1;
            if let Some(old) = &sprite.shown {
                if old.frame != index {
                    ops.push(json!({"op":"set_paint","id":id,"paint":{"kind":"image","asset":frame.path}}));
                }
                if old.rect != rect {
                    ops.push(json!({"op":"set_rect","id":id,"rect":rect}));
                }
                if old.opacity != opacity {
                    ops.push(json!({"op":"set_opacity","id":id,"opacity":opacity}));
                }
                if old.visible != visible {
                    ops.push(json!({"op":"set_visible","id":id,"visible":visible}));
                }
            } else {
                ops.push(
                    json!({"op":"put","layer":{"id":id,"rect":rect,"opacity":opacity,
                    "order":[600+slot as i32,0],"visible":visible,"blend":art.blend,
                    "paint":{"kind":"image","asset":frame.path}}}),
                );
            }
            sprite.shown = Some(LspShown {
                rect,
                opacity,
                visible,
                frame: index,
            });
        }
        self.submit(h, ops)
    }

    fn legacy_sprite_command(
        &mut self,
        h: &mut dyn HostServices,
        name: &str,
        fields: &[&str],
    ) -> Result<()> {
        if name == "LSP.SKIPMODE" {
            self.s_mut().legacy_lsp_disable_skip = match fields {
                ["0"] => true,
                ["1"] => false,
                _ => bail!("ERIS LSP skip mode must be 0 or 1"),
            };
            return Ok(());
        }
        let (slot, args) = fields.split_first().context("ERIS LSP sprite number")?;
        let slot: u32 = slot.parse()?;
        ensure!(
            (1..=LEGACY_SPRITE_SLOTS).contains(&slot),
            "ERIS LSP slot bounds"
        );
        let now = h.now_ms();
        match (name, args) {
            ("LSP.CG", [art] | [art, _]) => {
                let blend = Self::lsp_blend(args.get(1))?;
                let frames = vec![self.lsp_frame(h, string(art))?];
                self.legacy_sprites.entry(slot).or_default().pending_art =
                    Some(LspArt { frames, blend });
            }
            ("LSP.ANCG", [prefix, count] | [prefix, count, _]) => {
                let blend = Self::lsp_blend(args.get(2))?;
                let count: u8 = count.parse()?;
                ensure!((1..=99).contains(&count), "ERIS LSP animation frame count");
                let prefix = string(prefix);
                relative(prefix)?;
                let frames = (1..=count)
                    .map(|index| self.lsp_frame(h, &format!("{prefix}{index:02}")))
                    .collect::<Result<Vec<_>>>()?;
                self.legacy_sprites.entry(slot).or_default().pending_art =
                    Some(LspArt { frames, blend });
            }
            ("LSP.ANSP", [_]) => {
                let ms = Self::duration(args.first())?;
                ensure!(ms >= 10, "ERIS LSP minimum animation period");
                self.legacy_sprites
                    .entry(slot)
                    .or_default()
                    .pending_frame_ms = Some(ms);
            }
            ("LSP.ANSTART", []) => {
                self.legacy_sprites
                    .entry(slot)
                    .or_default()
                    .pending_animation = true;
            }
            ("LSP.XYL" | "LSP.XYC", [x0, y0, x1, y1, _]) => {
                let [x0, y0, x1, y1] = [
                    integer_expr(x0)?,
                    integer_expr(y0)?,
                    integer_expr(x1)?,
                    integer_expr(y1)?,
                ];
                ensure!(
                    [x0, y0, x1, y1]
                        .into_iter()
                        .all(|v| (-8192..=8192).contains(&v)),
                    "ERIS LSP coordinates"
                );
                self.legacy_sprites.entry(slot).or_default().pending_xy = Some((
                    LspTrack {
                        from: [x0, y0],
                        to: [x1, y1],
                        ms: Self::duration(args.get(4))?,
                    },
                    name == "LSP.XYC",
                ));
            }
            ("LSP.A", [from, to, _]) => {
                let (from, to) = (num(from)?, num(to)?);
                ensure!(
                    (0..=256).contains(&from) && (0..=256).contains(&to),
                    "ERIS LSP opacity"
                );
                self.legacy_sprites.entry(slot).or_default().pending_alpha = Some(LspTrack {
                    from: [from],
                    to: [to],
                    ms: Self::duration(args.get(2))?,
                });
            }
            ("LSP.ZOOM", [from, to, _]) => {
                let (from, to) = (num(from)?, num(to)?);
                ensure!(
                    (0..=1000).contains(&from) && (0..=1000).contains(&to),
                    "ERIS LSP zoom"
                );
                self.legacy_sprites.entry(slot).or_default().pending_zoom = Some(LspTrack {
                    from: [from],
                    to: [to],
                    ms: Self::duration(args.get(2))?,
                });
            }
            ("LSP.START", []) => {
                let s = self
                    .legacy_sprites
                    .get_mut(&slot)
                    .context("ERIS LSP START without a sprite")?;
                if let Some(art) = s.pending_art.take() {
                    s.art = Some(art);
                    s.shown = None;
                    s.animation = None;
                    s.animation_hold = 0;
                }
                ensure!(s.art.is_some(), "ERIS LSP START without artwork");
                if let Some(ms) = s.pending_frame_ms.take() {
                    s.frame_ms = Some(ms);
                }
                if std::mem::take(&mut s.pending_animation) {
                    // The supplied β3 demo omits the period for a secondary
                    // two-frame sprite. Reuse 100 ms as a compatibility
                    // fallback; only explicit periods are vendor-documented.
                    s.animation = Some((now, s.frame_ms.unwrap_or(100)));
                }
                if let Some((track, centered)) = s.pending_xy.take() {
                    s.xy = Some((now, track));
                    s.centered = centered;
                }
                if let Some(track) = s.pending_zoom.take() {
                    s.zoom = Some((now, track));
                }
                if let Some(track) = s.pending_alpha.take() {
                    s.alpha = Some((now, track));
                }
                self.tick_legacy_sprites(h, now)?;
            }
            ("LSP.WAIT", []) => {
                let until = self.legacy_sprites.get(&slot).map_or(0, LegacySprite::end);
                if now < until {
                    self.s_mut().wait = Wait::Delay {
                        until,
                        click: false,
                    };
                }
            }
            ("LSP.FINISH", []) => {
                if let Some(sprite) = self.legacy_sprites.get_mut(&slot) {
                    sprite.finish(now);
                    self.tick_legacy_sprites(h, now)?;
                }
            }
            ("LSP.DEL", []) => {
                self.legacy_sprites.remove(&slot);
                self.submit(h, vec![remove(LEGACY_SPRITE + slot - 1)])?;
            }
            _ => bail!("unsupported ERIS β3 sprite command {name}"),
        }
        Ok(())
    }

    fn legacy_date_show(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let design = self
            .src()
            .date_design
            .as_ref()
            .context("no authored ERIS date design")?;
        let [month, day, weekday] = self.s().legacy_date.context("ERIS date not set")?;
        let tail = [
            String::new(),
            format!("{month:02}"),
            format!("{day:02}"),
            ["sun", "mon", "tue", "wed", "thu", "fri", "sat"][usize::from(weekday)].to_owned(),
        ];
        let ops = design
            .art
            .iter()
            .zip(tail)
            .enumerate()
            .map(|(index, ((prefix, xy), suffix))| {
                let path = self.asset(h, "", &format!("{prefix}{suffix}"), &[".png", ".jpg"])?;
                Ok(self
                    .image(
                        h,
                        &path,
                        *xy,
                        LEGACY_DATE + index as u32,
                        1150 + index as i32,
                    )?
                    .0)
            })
            .collect::<Result<Vec<_>>>()?;
        self.submit(h, ops)
    }

    fn execute(&mut self, h: &mut dyn HostServices, raw: &str) -> Result<()> {
        if raw.is_empty() {
            bail!("ERIS scenario reached file end without a transfer");
        }
        if self.config.profile == Profile::Eris092 && raw.starts_with("@G.I(") {
            let (dst, value) = raw
                .split_once('=')
                .context("ERIS global integer assignment")?;
            let index = legacy_global(dst.trim())?;
            let value = num(value.trim())?;
            let globals = &mut self.s_mut().legacy_globals;
            if value == 0 {
                globals.remove(&index);
            } else {
                ensure!(
                    globals.contains_key(&index) || globals.len() < 4096,
                    "ERIS global bank budget"
                );
                globals.insert(index, value);
            }
            return Ok(());
        }
        if self.config.profile == Profile::Eris092
            && (raw.starts_with(r"\TC(") || raw.starts_with(r"\TS("))
            && raw.find(')').is_some_and(|end| end + 1 < raw.len())
        {
            return self.dialogue(h, raw);
        }
        if !raw.starts_with('\\') {
            return self.dialogue(h, raw);
        }
        let (name, a) = command(raw)?;
        let upper = name.to_ascii_uppercase();
        if self.config.profile == Profile::Eris092 && upper.starts_with("LSP.") {
            return self.legacy_sprite_command(h, &upper, &a);
        }
        if self.config.profile == Profile::Eris092
            && let Some((pose, offset)) =
                self.src()
                    .portraits
                    .resolve(name, &a, &self.s().legacy_portrait_offsets)?
        {
            let old = self
                .s_mut()
                .legacy_portrait_offsets
                .entry(pose.actor)
                .or_default();
            *old = offset;
            self.pending_portraits.insert(pose.actor, pose);
            return Ok(());
        }
        if self.config.profile == Profile::Eris4 {
            match self
                .sprites
                .command(h, self.client, &self.config.root, &upper, &a)?
            {
                Outcome::Unhandled => {}
                Outcome::Continue => return Ok(()),
                Outcome::Wait(until) => {
                    if h.now_ms() < until {
                        self.s_mut().wait = Wait::Delay {
                            until,
                            click: false,
                        };
                    }
                    return Ok(());
                }
                Outcome::Voice(name) => {
                    let path = self.asset(h, "voice", &name, &[".ogg", ".wav"])?;
                    self.audio = Some(h.begin_metered_audio(
                        self.client,
                        AudioRequest::PlayAsset {
                            channel: VOICE_CHANNEL,
                            source: AudioAsset {
                                path: VfsPath::new(Mount::Asset, &path)?,
                                frame_limit: None,
                            },
                            intro: None,
                            parameters: AudioParameters::default(),
                        },
                        AudioSourceMeterSpec {
                            reference_rate: 60_000,
                            window_frames: 1000,
                            history_windows: 2,
                        },
                    )?);
                    return Ok(());
                }
            }
        }
        match (upper.as_str(), a.as_slice()) {
            ("GO", [dest]) => self.jump(string(dest))?,
            ("ERIS.OFF", [entry]) if self.config.profile == Profile::Eris092 => {
                ensure!(
                    self.legacy_sprites.is_empty() && self.pending_portraits.is_empty(),
                    "unsupported ERIS handoff with active sprites"
                );
                let child = crate::yst::Runtime::for_eris(
                    h,
                    self.client,
                    &self.config.root,
                    string(entry),
                    self.s().variables.clone(),
                )?;
                let layers = self.s().layers.iter().copied().map(remove).collect();
                self.submit(h, layers)?;
                self.s_mut().legacy_portrait_offsets.clear();
                self.s_mut().legacy_next_size = None;
                self.embedded_yst = Some(Box::new(child));
            }
            ("GO.IF", [test, yes, no]) if self.config.profile == Profile::Eris092 => {
                let (l, r) = test
                    .split_once("==")
                    .context("unsupported ERIS conditional expression")?;
                let value = self
                    .s()
                    .variables
                    .get(&legacy_local(l.trim())?)
                    .copied()
                    .unwrap_or(0);
                self.jump(string(if value == num(r.trim())? { yes } else { no }))?;
            }
            ("TS", [preset]) if self.config.profile == Profile::Eris092 => {
                let size = *self
                    .src()
                    .message_sizes
                    .get(string(preset))
                    .context("unknown legacy ERIS size preset")?;
                self.s_mut().legacy_next_size = Some(size);
            }
            ("TS", []) if self.config.profile == Profile::Eris092 => {
                self.s_mut().legacy_next_size = None;
            }
            ("DATE", [month, day, week]) if self.config.profile == Profile::Eris092 => {
                let week = ["日", "月", "火", "水", "木", "金", "土"]
                    .iter()
                    .position(|value| *value == string(week))
                    .context("unsupported ERIS weekday")?;
                let (month, day) = (num(month)?, num(day)?);
                ensure!(
                    (1..=12).contains(&month) && (1..=31).contains(&day),
                    "ERIS date bounds"
                );
                self.s_mut().legacy_date = Some([month as u8, day as u8, week as u8]);
                if self.s().layers.contains(&LEGACY_DATE) {
                    self.legacy_date_show(h)?;
                }
            }
            ("DATE.SHOW", []) if self.config.profile == Profile::Eris092 => {
                self.legacy_date_show(h)?
            }
            ("DATE.HIDE", []) if self.config.profile == Profile::Eris092 => {
                self.submit(h, (LEGACY_DATE..LEGACY_DATE + 4).map(remove).collect())?;
            }
            ("GO.IF", [test, dest]) => {
                let (l, r) = test
                    .split_once("==")
                    .context("unsupported ERIS conditional expression")?;
                if *self.s().variables.get(&local(l.trim())?).unwrap_or(&0) == num(r.trim())? {
                    self.jump(string(dest))?;
                }
            }
            ("TITLE", [v, "-1"]) if self.config.profile == Profile::Eris4 => {
                self.boot_title(h, Some(local(v)?))?
            }
            ("TITLE", []) if self.config.profile == Profile::Eris092 => self.boot_title(h, None)?,
            ("AUTOCRP", [v @ ("0" | "1")]) if self.config.profile == Profile::Eris092 => {
                self.s_mut().legacy_keep_text = *v == "0";
            }
            ("SEL.E", mask)
                if self.config.profile == Profile::Eris092 && (1..=8).contains(&mask.len()) =>
            {
                let mask = mask
                    .iter()
                    .map(|v| {
                        Ok(match *v {
                            "1" => true,
                            "0" => false,
                            v if v.starts_with("@G.I(") => self
                                .s()
                                .legacy_globals
                                .get(&legacy_global(v)?)
                                .is_some_and(|value| *value != 0),
                            _ => bail!("unsupported legacy ERIS selection expression {v}"),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.s_mut().legacy_choice_mask = Some(mask);
            }
            ("GO.TITLE", []) => self.jump("SCENARIO_TITLE")?,
            ("END", []) => {
                self.sprites.clear(h, self.client)?;
                self.s_mut().wait = Wait::End;
            }
            ("SEL.GO", targets) if !targets.is_empty() && targets.len() <= 12 => {
                for t in targets {
                    self.src().code.target(string(t))?;
                }
                self.s_mut().choice_targets =
                    targets.iter().map(|t| normalize(string(t))).collect();
            }
            ("SEL", labels)
                if !labels.is_empty() && labels.len() == self.s().choice_targets.len() =>
            {
                ensure!(
                    labels
                        .iter()
                        .all(|s| !s.is_empty() && s.chars().count() <= 60),
                    "ERIS choice label bounds"
                );
                let mut labels = labels
                    .iter()
                    .map(|s| string(s).to_string())
                    .collect::<Vec<_>>();
                if let Some(mask) = self.s_mut().legacy_choice_mask.take() {
                    ensure!(
                        mask.len() == labels.len(),
                        "legacy ERIS selection condition count"
                    );
                    let mut bits = mask.iter().copied();
                    labels.retain(|_| bits.next().unwrap());
                    let mut bits = mask.into_iter();
                    self.s_mut().choice_targets.retain(|_| bits.next().unwrap());
                }
                ensure!(!labels.is_empty(), "ERIS selection has no available entry");
                self.s_mut().selection = 0;
                self.paint_choices(h, &labels)?;
                self.s_mut().wait = Wait::Choice(labels);
            }
            ("WA", fields)
                if (1..=4).contains(&fields.len())
                    && fields.iter().skip(1).all(|v| matches!(*v, "" | "0" | "1")) =>
            {
                self.publish_portraits(h)?;
                let until = h.now_ms().saturating_add(Self::duration(a.first())?);
                self.s_mut().wait = if self.config.profile == Profile::Eris092 {
                    Wait::LegacyDelay {
                        until,
                        ctrl: a.get(1) != Some(&"1") && !self.s().legacy_lsp_disable_skip,
                    }
                } else {
                    Wait::Delay {
                        until,
                        click: a.get(2).is_none_or(|v| *v != "1"),
                    }
                };
            }
            ("BG.CMXYZ", ["0", "0", "0"]) => { /* The supported background always uses the stock zero transform. */
            }
            ("BG", fields)
                if self.config.profile == Profile::Eris092 && (1..=5).contains(&fields.len()) =>
            {
                ensure!(
                    a.get(3).is_none_or(|f| f.is_empty())
                        && a.get(4).is_none_or(|f| matches!(*f, "" | "0" | "1")),
                    "unsupported ERIS 0.92 background flags"
                );
                self.publish_portraits(h)?;
                let asset = self.asset(h, "cg/bg", string(a[0]), &[".jpg", ".png"])?;
                let (op, _) = self.image(h, &asset, [0, 0], BG, 0)?;
                let ms = Self::duration(a.get(1))?;
                let mode = a
                    .get(2)
                    .filter(|v| !v.is_empty())
                    .map(|v| v.parse::<u16>())
                    .transpose()?
                    .unwrap_or(0);
                self.transition(h, ms, mode, vec![op])?;
                if ms != 0 {
                    self.s_mut().wait = Wait::Delay {
                        until: h.now_ms().saturating_add(ms),
                        click: false,
                    };
                }
            }
            ("BG", fields) if (1..=7).contains(&fields.len()) => {
                ensure!(
                    a.iter().skip(4).take(2).all(|x| x.is_empty())
                        && a.get(6).is_none_or(|f| matches!(*f, "" | "0" | "1")),
                    "unsupported ERIS background arguments"
                );
                let name = string(a[0]);
                // The second native operand is camera depth, not a delay.
                // Only the distributed sample's flat initial logo witness
                // accepts depth 200, and the stock E-mote scene uses
                // a flat 800×600 background at 150. Perspective is separate.
                let depth = a
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| num(s))
                    .transpose()?
                    .unwrap_or(-1);
                ensure!(
                    matches!(depth, -1 | 0)
                        || (depth == 150
                            && name == "bg_040"
                            && self.s().last_label.starts_with("EMOTE_"))
                        || (depth == 200
                            && name == "logo"
                            && self.s().last_label == "SCENARIO_START"),
                    "unsupported ERIS background camera depth {depth}"
                );
                let path = self.asset(h, "cg/bg", name, &[".jpg", ".png"])?;
                let (op, _) = self.image(h, &path, [0, 0], BG, 0)?;
                let length = Self::duration(a.get(2))?;
                let mode = a
                    .get(3)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(0);
                self.transition(h, length, mode, vec![op])?;
                let delay = length;
                if delay > 0 {
                    self.s_mut().wait = Wait::Delay {
                        until: h.now_ms().saturating_add(delay),
                        click: false,
                    };
                }
            }
            ("FIN" | "FOUT", fields) if (1..=2).contains(&fields.len()) => {
                let dark = name.eq_ignore_ascii_case("FOUT");
                let delay = Self::duration(a.first())?;
                let mode = a
                    .get(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(0);
                let op = if dark {
                    put(
                        CURTAIN,
                        900,
                        [0, 0, CANVAS[0] as i32, CANVAS[1] as i32],
                        json!({"kind":"solid","color":[0,0,0,255]}),
                    )
                } else {
                    remove(CURTAIN)
                };
                self.transition(h, delay, mode, vec![op])?;
                self.s_mut().curtain = dark;
                if delay > 0 {
                    self.s_mut().wait = Wait::Delay {
                        until: h.now_ms().saturating_add(delay),
                        click: false,
                    };
                }
            }
            (name, fields) => {
                if !self.sound(h, name, fields)? {
                    fail(raw)?;
                }
            }
        }
        Ok(())
    }

    fn run(&mut self, h: &mut dyn HostServices, mut i: InputFrame, budget: u32) -> Result<VmYield> {
        if !self.load_poll(h)? {
            return Ok(VmYield::BudgetExhausted);
        }
        if let Some(yst) = &mut self.embedded_yst {
            let (yielded, returned) = yst.step_eris(h, i, budget)?;
            let Some((label, locals)) = returned else {
                return Ok(yielded);
            };
            self.jump(&label)?;
            self.s_mut().variables = locals;
            self.embedded_yst = None;
            h.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({
                    "ui":[{"op":"set_cursor_visible","visible":true}]
                }))?,
            )?;
            return Ok(VmYield::BudgetExhausted);
        }
        self.poll_portrait_fade(h)?;
        if !self.legacy_sprites.is_empty() {
            let now = h.now_ms();
            self.tick_legacy_sprites(h, now)?;
        }
        if self.sprites.tick(h, self.client)? {
            return Ok(VmYield::BudgetExhausted);
        }
        for _ in 0..budget.min(1024) {
            if let Some(y) = self.poll(h, &mut i)? {
                return Ok(y);
            }
            let line = self
                .src()
                .code
                .lines
                .get(self.s().pc)
                .context("ERIS invalid scenario program counter")?
                .clone();
            self.s_mut().pc += 1;
            self.execute(h, &line.source)
                .with_context(|| format!("{}:{}", self.config.scripts[line.path], line.number))?;
            // A freshly admitted stand load delays later commands; drawing is
            // published on the next host tick once resources settle.
            if self.sprites.loading() || self.embedded_yst.is_some() {
                return Ok(VmYield::BudgetExhausted);
            }
            // One edge cannot advance a wait created on the same tick.
            if self.s().wait != Wait::Run || self.audio.is_some() {
                i.buttons_pressed = 0;
                return Ok(self.poll(h, &mut i)?.unwrap_or(VmYield::BudgetExhausted));
            }
        }
        Ok(VmYield::BudgetExhausted)
    }

    fn validate_state(s: &State, p: &Sources) -> Result<()> {
        ensure!(
            s.pc <= p.code.lines.len()
                && s.transcript.len() <= 2048
                && s.variables.len() <= 4096
                && s.variables.keys().all(|v| *v < 20_000)
                && s.legacy_next_size.is_none_or(|v| (6..=96).contains(&v))
                && s.legacy_portrait_offsets.len() <= 16
                && s.legacy_portrait_offsets
                    .iter()
                    .all(|(id, x)| (1..=16).contains(id) && (-4096..=4096).contains(x))
                && s.legacy_globals.len() <= 4096
                && s.legacy_globals.iter().all(|(k, v)| *k < 20_000 && *v != 0)
                && (s.legacy_globals.is_empty() || !p.legacy_starts.is_empty())
                && s.choice_targets.len() <= 12
                && s.legacy_date.is_none_or(|[m, d, w]| (1..=12).contains(&m)
                    && (1..=31).contains(&d)
                    && w < 7)
                && s.layers.len()
                    <= 58 + STYLED_TEXT_SLOTS as usize + 2 * LEGACY_PORTRAIT_LAYERS as usize
                && s.layers.iter().all(|id| matches!(
                    *id,
                    BG | CURTAIN | TEXT | TEXT_BACK | PORTRAIT_LIVE_ROOT | PORTRAIT_OLD_ROOT
                ) || (LEGACY_DATE..LEGACY_DATE + 4).contains(id)
                    || (STYLED_TEXT..STYLED_TEXT + STYLED_TEXT_SLOTS).contains(id)
                    || (PORTRAIT_OLD..PORTRAIT_OLD + LEGACY_PORTRAIT_LAYERS).contains(id)
                    || (TITLE..TITLE + 24).contains(id)
                    || (CHOICE..CHOICE + 24).contains(id)
                    || (LEGACY_PORTRAIT..LEGACY_PORTRAIT + LEGACY_PORTRAIT_LAYERS).contains(id)),
            "invalid ERIS snapshot bounds"
        );
        p.code.target(&s.last_label)?;
        for target in &s.choice_targets {
            p.code.target(target)?;
        }
        match &s.wait {
            Wait::Title(v) => ensure!(
                *v < 20_000 && s.selection < p.title.len(),
                "invalid ERIS title snapshot"
            ),
            Wait::LegacyTitle => ensure!(
                !p.legacy_starts.is_empty() && s.selection < p.title.len(),
                "invalid ERIS 0.92 title snapshot"
            ),
            Wait::Choice(labels) => ensure!(
                !labels.is_empty()
                    && s.selection < labels.len()
                    && labels.len() == s.choice_targets.len()
                    && labels
                        .iter()
                        .all(|l| l.chars().count() <= 60 && !l.is_empty()),
                "invalid ERIS choice snapshot"
            ),
            Wait::Text => ensure!(!s.transcript.is_empty(), "invalid ERIS text snapshot"),
            Wait::End => {}
            _ => bail!("ERIS snapshot was not made at a stable wait"),
        }
        Ok(())
    }
}

fn put(id: u32, z: i32, rect: [i32; 4], paint: Value) -> Value {
    json!({"op":"put","layer":{"id":id,"rect":rect,"order":[z,0],"paint":paint}})
}
fn clear_dialogue() -> Vec<Value> {
    [TEXT, TEXT_BACK]
        .into_iter()
        .chain(STYLED_TEXT..STYLED_TEXT + STYLED_TEXT_SLOTS)
        .map(remove)
        .collect()
}
fn remove(id: u32) -> Value {
    json!({"op":"remove","id":id})
}

fn interact(
    i: &InputFrame,
    rects: &[[i32; 4]],
    buttons_on: &[bool],
    current: usize,
) -> (usize, bool) {
    if i.buttons_pressed & buttons::MOUSE_LEFT != 0 {
        if let Some(idx) = rects.iter().enumerate().rev().position(|(idx, r)| {
            buttons_on[idx]
                && r[0] <= i.pointer_x
                && i.pointer_x < r[0] + r[2]
                && r[1] <= i.pointer_y
                && i.pointer_y < r[1] + r[3]
        }) {
            return (rects.len() - idx - 1, true);
        }
    }
    if i.buttons_pressed & (buttons::UP | buttons::DOWN) != 0 {
        let n = rects.len();
        let up = i.buttons_pressed & buttons::UP != 0;
        for delta in 1..=n {
            let ix = if up {
                (current + n - delta) % n
            } else {
                (current + delta) % n
            };
            if buttons_on[ix] {
                return (ix, false);
            }
        }
    }
    (
        current,
        i.buttons_pressed & (buttons::ENTER | buttons::SPACE) != 0 && buttons_on[current],
    )
}

fn error(e: anyhow::Error) -> Error {
    Error::Io(format!("{e:#}"))
}

impl VmAdapter for Runtime {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        self.sources.is_none()
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        // The host can settle source preparation without advancing the scenario.
        if self.sources.is_none() {
            self.load_poll(host).map_err(error)?;
            return Ok(VmYield::BudgetExhausted);
        }
        self.run(host, input, budget).map_err(error)
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        let (Some(s), Some(src)) = (&self.state, &self.sources) else {
            return Err(Error::Unsupported("ERIS boot snapshot"));
        };
        if self.embedded_yst.is_some() {
            return Err(Error::Unsupported("ERIS snapshot during YST handoff"));
        }
        if !self.pending_portraits.is_empty() {
            return Err(Error::Unsupported("ERIS pending legacy portrait snapshot"));
        }
        if self.audio.is_some() {
            return Err(Error::Unsupported("ERIS pending audio snapshot"));
        }
        if self.sprites.live() || !self.legacy_sprites.is_empty() {
            return Err(Error::Unsupported(
                "ERIS snapshot with a live stand sprite or camera",
            ));
        }
        Self::validate_state(s, src).map_err(error)?;
        let payload = serde_json::to_vec(&Snapshot {
            identity: src.identity,
            config: self.config.clone(),
            state: s.clone(),
            source: src.bundle.clone(),
        })
        .map_err(|e| Error::Io(e.to_string()))?;
        if payload.len() > MAX_SNAPSHOT {
            return Err(Error::Invalid("ERIS snapshot byte budget"));
        }
        Ok(payload)
    }
    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        if bytes.len() > MAX_SNAPSHOT {
            return Err(Error::Invalid("ERIS snapshot byte budget"));
        }
        let saved: Snapshot =
            serde_json::from_slice(bytes).map_err(|e| Error::Io(e.to_string()))?;
        if saved.config != self.config {
            return Err(Error::Invalid("ERIS snapshot config mismatch"));
        }
        if self.audio.is_some()
            || self.embedded_yst.is_some()
            || self.boot.is_some()
            || self.sprites.live()
            || !self.legacy_sprites.is_empty()
        {
            return Err(Error::Unsupported(
                "ERIS direct restore with pending workers or live sprites",
            ));
        }
        // Framework restore deliberately provides no file access to the
        // staged adapter. Decode our bounded logical scenario from the save,
        // not from a Windows process and not through a widened host capability.
        let loaded = Sources::assemble(saved.source, &self.config).map_err(error)?;
        if loaded.identity != saved.identity
            || self
                .sources
                .as_ref()
                .is_some_and(|source| source.identity != loaded.identity)
        {
            return Err(Error::Invalid("ERIS snapshot source identity mismatch"));
        }
        Self::validate_state(&saved.state, &loaded).map_err(error)?;
        self.sprites
            .set_routes(loaded.voice_routes.clone(), loaded.stand_routes.clone());
        self.pending_portraits.clear();
        self.sources = Some(loaded);
        self.state = Some(saved.state);
        self.title_rects.clear();
        self.choice_rects.clear();
        Ok(())
    }
    fn diagnostics(&self) -> Vec<u8> {
        self.state.as_ref().map(|s|serde_json::to_vec(&json!({"scenario":s.last_label,"pc":s.pc,
            "wait":s.wait,"dialogue":s.transcript,"selected":s.selection,"stand":self.sprites.diagnostics(),"scope":"eris-loose-source"})).unwrap_or_default()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transition_zero_needs_no_asset_but_a_nonzero_rule_keeps_its_width() {
        let src = r#"\TR.FILE("")
\TR.A(0)
\TRDEF("0")
\TR.FILE("cell")
\TR.A(128)
\TRDEF("23")"#;
        for fade_asset in ["", "ysr000"] {
            let rule_source = src.replacen(
                r#"\TR.FILE("")"#,
                &format!(r#"\TR.FILE("{fade_asset}")"#),
                1,
            );
            let rules = transition_rules(&rule_source).unwrap();
            assert!(!rules.contains_key(&0));
            assert_eq!(rules[&23], ("cell".into(), 128));
        }
        let zero_width_mask = src.replace(r#"\TR.A(128)"#, r#"\TR.A(0)"#);
        assert!(transition_rules(&zero_width_mask).is_err());
    }
}
