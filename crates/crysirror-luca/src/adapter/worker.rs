// SPDX-License-Identifier: MPL-2.0
//! The worker owns the script and client readers only while the owner
//! has no outstanding VM receipt to resolve. It never borrows host services.
use super::*;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_resource::{Archive, ArchiveFormat, luca_pak::LucaPak};
use crysirror_tasks::Cancellation;

// The Windows release splits the voice ID space across two numeric
// directories. Never retry a decode error against another bank.
struct VoiceBanks {
    low: Box<dyn Archive>,
    high: Box<dyn Archive>,
    entries: Vec<crysirror_resource::ArchiveEntry>,
}
impl VoiceBanks {
    fn new(low: Box<dyn Archive>, high: Box<dyn Archive>) -> Result<Self> {
        ensure!(
            low.entries().iter().all(|e| e.id < 65000)
                && high.entries().iter().all(|e| e.id >= 65000),
            "invalid LB_EN voice ID ranges"
        );
        let entries = low
            .entries()
            .iter()
            .chain(high.entries())
            .cloned()
            .collect();
        Ok(Self { low, high, entries })
    }
}
impl Archive for VoiceBanks {
    fn entries(&self) -> &[crysirror_resource::ArchiveEntry] {
        &self.entries
    }
    fn entry_metadata(&self, id: u32) -> serde_json::Value {
        if id < 65000 {
            self.low.entry_metadata(id)
        } else {
            self.high.entry_metadata(id)
        }
    }
    fn open(
        &self,
        id: u32,
        cx: &DecodeContext,
    ) -> Result<Arc<dyn crysirror_core::service::AssetReader>> {
        if id < 65000 {
            self.low.open(id, cx)
        } else {
            self.high.open(id, cx)
        }
    }
}

pub(super) struct Banks {
    lb_en: bool,
    movie_dir: Option<(Arc<dyn ClientStorage>, String)>,
    pub(super) other: Box<dyn Archive>,
    movies: Box<dyn Archive>,
    pub(super) windows: Option<window::Backgrounds>,
    pub(super) stills: Vec<Arc<dyn Archive>>,
    pub(super) voices: Arc<dyn Archive>,
    pub(super) speakers: Option<Arc<speakers::Speakers>>,
    pub(super) system_effects: Option<Box<dyn Archive>>,
    pub(super) music: Box<dyn Archive>,
    pub(super) effects: Box<dyn Archive>,
}

pub(super) struct Machine {
    pub(super) preloads: crate::stage::Preloads,
    pub(super) vm: Scenario,
    pub(super) backing: crate::save::Backing,
    pub(super) banks: Arc<Banks>,
    pub(super) game: Harmonia,
    pub(super) language: Language,
}

pub(super) enum Command {
    Anime(Event, Vec<anime::Frame>),
    Densen(Event, densen::Prepared),
    Moji(Event, Option<moji::Sheet>),
    Scene(Event, Box<scene::Prepared>),
    Battle(Event, battle::Action),
    Interlude(Event, Box<interlude::Assets>),
    Credits(Event, credits::Assets),
    Movie(film::Request),
    Picture(Prepared),
    Face(Event, Option<crate::stage::Bitmap>),
    Horror(Event, Clip),
    Voice(LogVoice),
    Message(Event, Option<Clip>),
    Speech(Event, u16, Clip),
    Sound(Event, Sound),
    Owner(Event),
    PreparedOnly(Event),
    End,
}

impl Banks {
    pub(super) fn images(&self, first: u32) -> Result<&dyn Archive> {
        self.stills
            .iter()
            .find(|bank| bank.entries().first().is_some_and(|e| e.id == first))
            .map(|bank| &**bank)
            .with_context(|| format!("missing LUCA image bank {first}"))
    }
    pub(super) fn pictures(&self) -> Result<Pictures<'_>> {
        let stills = self.stills.iter().map(|bank| &**bank).collect::<Vec<_>>();
        Ok(Pictures::new(&*self.other, &*self.movies, &stills)?.with_lb_en(self.lb_en))
    }
}
pub(super) fn resolve_asset(
    storage: &dyn ClientStorage,
    cx: &DecodeContext,
    dir: &str,
    name: &str,
) -> Result<String> {
    cx.check_cancelled()?;
    let mut entries = storage
        .list(Mount::Asset, dir)?
        .into_iter()
        .filter(|v| v.eq_ignore_ascii_case(name));
    let found = entries
        .next()
        .with_context(|| format!("missing LUCA {dir}/{name}"))?;
    ensure!(entries.next().is_none(), "ambiguous LUCA {dir}/{name}");
    Ok(if dir.is_empty() {
        found
    } else {
        format!("{dir}/{found}")
    })
}

impl Machine {
    pub(super) fn open(
        storage: Arc<dyn ClientStorage>,
        client: ClientId,
        config: Config,
        cancel: Cancellation,
    ) -> Result<(Self, Option<font::Encoded>, Settings)> {
        let cx = DecodeContext::new(client).with_cancellation(cancel);
        let resolve = |dir: &str, name: &str| resolve_asset(&*storage, &cx, dir, name);
        let direct = config.scenario.is_some();
        let present = |dir: &str, name: &str| -> Result<bool> {
            cx.check_cancelled()?;
            Ok(storage
                .list(Mount::Asset, dir)?
                .iter()
                .any(|item| item.eq_ignore_ascii_case(name)))
        };
        let root = if let Some(cfg) = &config.scenario
            && present(&config.root, &cfg.archive)?
        {
            config.root.clone()
        } else {
            resolve(&config.root, "files")?
        };
        let read = |dir: &str, name: &str| -> Result<_> {
            let path = resolve(dir, name)?;
            Ok(storage.open_read(&VfsPath::new(Mount::Asset, &path)?)?)
        };
        let game = match &config.scenario {
            Some(cfg) => Harmonia::direct(read(&root, &cfg.archive)?, cfg, &cx)?,
            None => Harmonia::open(read(&root, "SCRIPT.PAK")?, read(&root, "PARAM.PAK")?, &cx)?,
        };
        let mut vm = Scenario::start(&game, &cx)?;
        if game.lb_en() && present(&config.root, "LITBUS_WIN32.exe")? {
            vm.battle_source(read(&config.root, "LITBUS_WIN32.exe")?);
        }
        let archive = |group: &str, name: &str| -> Result<Box<dyn Archive>> {
            let reader = if game.lb_en() && present(&root, name)? {
                read(&root, name)?
            } else {
                if direct && (!present(&root, group)? || !present(&resolve(&root, group)?, name)?) {
                    return Ok(Box::new(crate::EmptyBank));
                }
                read(&resolve(&root, group)?, name)?
            };
            match &game.dialect {
                Some(d) => d.open_archive(reader, &cx),
                None => LucaPak.open(reader, &cx),
            }
            .with_context(|| format!("LUCA {name}"))
        };
        let voices: Box<dyn Archive> = if game.lb_en() {
            Box::new(VoiceBanks::new(
                archive("voice", "VOICE0.PAK")?,
                archive("voice", "VOICE2.PAK")?,
            )?)
        } else {
            archive("voice", "VOICE.PAK")?
        };
        let samples = (config.title && game.params.resolve("_voice_param").is_some())
            .then(|| archive("voice", "SYSVOICE.PAK"))
            .transpose()?;
        let language = config.language;
        let mut settings = Settings::new(config);
        if !direct {
            settings.load(storage.as_ref())?;
        }
        let config = &settings.config;
        let speakers = if direct {
            None
        } else {
            speakers::Speakers::load(&game, &*voices, samples.as_deref(), &settings, &cx)?
        };
        let group = if config.language == Language::SimplifiedChinese {
            "fontzc_win32_1920"
        } else {
            "font_win32_1920"
        };
        let prefix = if config.language == Language::SimplifiedChinese {
            "FONTZC"
        } else {
            "FONT"
        };
        // Explicit project faces stay authoritative. Script-only projects
        // with no font archives use their configured host alias.
        let has_font_banks = !direct
            && storage.list(Mount::Asset, &root)?.iter().any(|name| {
                name.eq_ignore_ascii_case("font_win32_1920")
                    || name.eq_ignore_ascii_case("fontzc_win32_1920")
            });
        let strikes = if config.font == "default" && has_font_banks {
            let source = font::Source {
                info: archive(group, &format!("{prefix}__INFO.PAK"))?.into(),
                dir: resolve(&root, group)?,
                language,
            };
            let strikes = source.load(&*storage, settings.style(), &cx)?;
            settings.fonts = Some(source);
            Some(strikes)
        } else {
            None
        };
        let mut stills = [
            "BGCG.PAK",
            "EVENTCG.PAK",
            "CHARCG.PAK",
            "SYSCG.PAK",
            "SYSCG2.PAK",
            "PARTS.PAK",
            "MANUAL.PAK",
        ]
        .iter()
        .map(|name| archive("image", name).map(Arc::<dyn Archive>::from))
        .collect::<Result<Vec<_>>>()?;
        if game.lb_en() {
            for name in ["FACECG.PAK", "GENCG.PAK", "BATTLE.PAK", "GM.PAK", "PT.PAK"] {
                stills.push(Arc::from(archive("image", name)?));
            }
        }
        let banks = Banks {
            lb_en: game.lb_en(),
            other: archive("image", "OTHCG.PAK")?,
            movie_dir: if game.lb_en() && present(&root, "movie")? {
                Some((storage.clone(), resolve(&root, "movie")?))
            } else {
                None
            },
            movies: archive("image", "BGMOVIE.PAK")?,
            windows: if direct {
                None
            } else {
                window::backgrounds(&*stills[5], has_font_banks || samples.is_some(), &cx)?
            },
            stills,
            voices: voices.into(),
            speakers,
            system_effects: if config.title || (game.lb_en() && present(&root, "SYSSE.PAK")?) {
                Some(if game.lb_en() {
                    archive("se", "SYSSE.PAK")?
                } else {
                    LucaPak.open(read(&root, "SYSSE.PAK")?, &cx)?
                })
            } else {
                None
            },
            music: archive("music", "MUSIC.PAK")?,
            effects: archive("se", "SE.PAK")?,
        };
        let backing = if direct {
            crate::save::Backing::script_only(storage)
        } else {
            crate::save::Backing::open(storage, &game, &cx, &mut vm)?
        };
        Ok((
            Self {
                preloads: Default::default(),
                backing,
                vm,
                banks: Arc::new(banks),
                game,
                language,
            },
            strikes,
            settings,
        ))
    }

    pub(super) fn voices(&self) -> Arc<dyn Archive> {
        self.banks.voices.clone()
    }

    pub(super) fn slots(
        &self,
        pool: &TaskPool,
        storage: Arc<dyn ClientStorage>,
        mode: slots::Mode,
    ) -> Result<slots::Browser> {
        let parts = self.banks.stills.get(5).context("missing LUCA PARTS")?;
        slots::Browser::open(
            pool,
            self.vm.client,
            self.game.clone(),
            self.language,
            storage,
            parts.clone(),
            mode,
        )
    }

    pub(super) fn album(&self, pool: &TaskPool) -> Result<album::Album> {
        let [_, events, _, ui, thumbs, ..] = self.banks.stills.as_slice() else {
            bail!("missing LUCA gallery banks")
        };
        album::Album::open(
            pool,
            &self.vm,
            self.game.clone(),
            self.language,
            events.clone(),
            ui.clone(),
            thumbs.clone(),
        )
    }

    pub(super) fn next(
        mut self,
        cancel: Cancellation,
        skipping: bool,
        return_to_title: bool,
    ) -> Result<(Self, Command)> {
        let cx = DecodeContext::new(self.vm.client).with_cancellation(cancel);
        let chapter = self.vm.location().chapter;
        let event = self.vm.run(&cx, |id| match id {
            // Harmonia 0x2D6500 routes #24003 to the fast-forward check.
            // Fresh LB_EN scenario banks. Host callbacks still require
            // an explicit implementation and cannot default to zero.
            1..=23999 | 26001..=29999 if self.game.lb_en() => Ok(0),
            24003 if self.game.lb_en() => Ok(i32::from(skipping)),
            24004 if self.game.lb_en() => Ok(3),
            _ if self.game.dialect.is_some() => bail!("unbound LUCA script variable {id}"),
            24003 => Ok(i32::from(skipping)),
            24005 => Ok(6),
            // FHD story banks start zeroed. A prior write or a restored
            // value is resolved in the VM before the host is consulted.
            1 | 8001..=8002 | 26001..=26041 | 28001 | 30001..=30032 => Ok(0),
            _ => bail!("unbound LUCA variable {id}"),
        })?;
        if event.is_none() || chapter != self.vm.location().chapter {
            self.backing.flush(&mut self.vm, &cx)?;
        }
        let Some(event) = event else {
            if return_to_title {
                // Keep the same guarded save backing and registered banks. Only
                // the next playthrough's script session and transient state reset.
                let mut fresh = Scenario::start(&self.game, &cx)?;
                fresh.import_system(
                    self.vm
                        .system
                        .take()
                        .context("missing LUCA title profile")?,
                )?;
                self.vm = fresh;
                self.preloads = Default::default();
            }
            return Ok((self, Command::End));
        };
        let location = event.location;
        if let Operation::Native {
            opcode: opcode @ (0x85 | 0x86),
            operands,
        } = &event.operation
        {
            self.preloads
                .update(
                    &self.banks.pictures()?,
                    self.language,
                    &cx,
                    *opcode,
                    operands,
                )
                .with_context(|| format!("LUCA chapter {} PC {}", location.chapter, location.pc))?;
            return Ok((self, Command::PreparedOnly(event)));
        }
        let command = self
            .prepare(event, &cx)
            .with_context(|| format!("LUCA chapter {} PC {}", location.chapter, location.pc))?;
        Ok((self, command))
    }

    pub(super) fn prepare(&self, event: Event, cx: &DecodeContext) -> Result<Command> {
        let banks = &self.banks;
        match &event.operation {
            Operation::Native {
                opcode: crate::profile::LB_FW,
                operands,
            } if self.game.lb_en() => {
                let &[lo, hi, alpha, variant] = operands.as_slice() else {
                    bail!("invalid LB_EN FW")
                };
                let id = u16::from_le_bytes([lo, hi]);
                let bitmap = (id != 0)
                    .then(|| {
                        banks
                            .pictures()?
                            .with_preloads(&self.preloads)
                            .still(id, self.language, cx)
                    })
                    .transpose()?;
                Ok(Command::Scene(
                    event,
                    Box::new(scene::frame_window(bitmap, alpha as i8, variant)),
                ))
            }
            Operation::Native {
                opcode: crate::profile::LB_PT,
                operands,
            } => {
                let assets = interlude::Assets::practice(
                    &self.vm,
                    operands,
                    banks.images(31001)?,
                    &*banks.effects,
                    self.language,
                    cx,
                )?;
                Ok(Command::Interlude(event, Box::new(assets)))
            }
            Operation::Native {
                opcode: op @ crate::profile::LB_GMFUNC,
                operands,
            } => Err(crate::profile::missing_game_owner(*op, operands)),
            Operation::Native {
                opcode: crate::profile::LB_KOEP,
                operands,
            } => {
                let sound = Sound::koep(operands, &*banks.voices, &*banks.effects, cx)?;
                Ok(Command::Sound(event, sound))
            }
            Operation::Native {
                opcode: crate::profile::LB_BATTLE,
                operands,
            } => {
                let action = battle::Action::prepare(
                    &self.vm,
                    operands,
                    banks,
                    &*banks.voices,
                    self.language,
                    cx,
                )?;
                Ok(Command::Battle(event, action))
            }
            Operation::Native {
                opcode: crate::profile::LB_TASK,
                ..
            } if self.game.lb_en() => {
                use crate::vm::LbTask;
                let assets = match *event.task.as_ref().context("missing resolved LUCA task")? {
                    LbTask::Scene(ref call) => {
                        let plan = scene::prepare(&self.vm, call, banks, self.language, cx)?;
                        return Ok(Command::Scene(event, Box::new(plan)));
                    }
                    LbTask::Moji(op) => {
                        let sheet = moji::prepare(op, self.language, &*banks.other, cx)?;
                        return Ok(Command::Moji(event, sheet));
                    }
                    LbTask::Densen(base) => {
                        let frames = densen::prepare(base, &*banks.other, cx)?;
                        return Ok(Command::Densen(event, frames));
                    }
                    LbTask::Anime(ref op) => {
                        let frames = anime::prepare(op, &*banks.other, cx)?;
                        return Ok(Command::Anime(event, frames));
                    }
                    LbTask::Popup(ref popup) => interlude::Assets::popup(
                        &popup.text,
                        popup.tone,
                        &*banks.effects,
                        self.language,
                        cx,
                    )?,
                    LbTask::Results(mode) => interlude::Assets::results(
                        &self.vm,
                        mode,
                        banks.images(31001)?,
                        &*banks.effects,
                        self.language,
                        cx,
                    )?,
                    LbTask::InfoSelect(index) => interlude::Assets::info(
                        &*banks.other,
                        banks
                            .system_effects
                            .as_deref()
                            .context("missing SYSSE.PAK for InfoSelect")?,
                        self.language,
                        index,
                        cx,
                    )?,
                    LbTask::Mgna(mode) => {
                        let score = if mode == 0 {
                            None
                        } else {
                            Some(
                                self.vm
                                    .assigned(6005)
                                    .context("missing MgNA result")?
                                    .try_into()?,
                            )
                        };
                        interlude::Assets::mgna(
                            &*banks.other,
                            &*banks.effects,
                            self.language,
                            score,
                            cx,
                        )?
                    }
                    LbTask::Mission(index) => {
                        interlude::Assets::mission(&*banks.other, &*banks.effects, index, cx)?
                    }
                    LbTask::Meigen(index) => interlude::Assets::meigen(
                        &*banks.other,
                        &*banks.effects,
                        self.language,
                        index,
                        cx,
                    )?,
                    LbTask::Calendar => interlude::Assets::calendar(&self.vm, &*banks.other, cx)?,
                    LbTask::BattleVs(mode) => interlude::Assets::prepare(
                        &self.vm,
                        banks.images(30001)?,
                        &*banks.effects,
                        self.language,
                        mode,
                        cx,
                    )?,
                };
                Ok(Command::Interlude(event, Box::new(assets)))
            }
            Operation::Media(crate::media::Media::Image(load)) if load.id >= 65100 => {
                Ok(Command::Picture(Prepared::color_bg(event, &self.game, cx)?))
            }
            Operation::Native { opcode: 0x77, .. } if self.game.lb_en() => {
                let (storage, dir) = banks
                    .movie_dir
                    .as_ref()
                    .context("missing LUCA movie directory")?;
                Ok(Command::Movie(film::Request::webm(
                    event,
                    &**storage,
                    dir,
                    &banks.pictures()?,
                    self.language,
                    cx,
                )?))
            }
            Operation::Native { opcode: 0x77, .. } => Ok(Command::Movie(film::Request::prepare(
                event,
                &*banks.movies,
                &banks.pictures()?.with_preloads(&self.preloads),
                self.language,
                cx,
            )?)),
            Operation::Native {
                opcode: 0x59,
                operands,
            } => {
                let id = match operands.as_slice() {
                    [] => 0,
                    &[lo, hi] => u16::from_le_bytes([lo, hi]),
                    _ => bail!("unsupported LUCA FACE layout"),
                };
                let picture = (id != 0)
                    .then(|| {
                        banks
                            .pictures()?
                            .with_preloads(&self.preloads)
                            .still(id, self.language, cx)
                    })
                    .transpose()?;
                Ok(Command::Face(event, picture))
            }
            op if Pictures::accepts(op) => {
                let job = if matches!(
                    op,
                    Operation::Media(_)
                        | Operation::Native {
                            opcode: 0x4b | 0x67,
                            ..
                        }
                ) {
                    banks.pictures()?.with_preloads(&self.preloads).prepare(
                        event,
                        self.language,
                        cx,
                    )?
                } else {
                    Prepared::command(event, cx, self.game.lb_en())?
                };
                Ok(Command::Picture(job))
            }
            Operation::Native {
                opcode: 0x7c,
                operands,
            } if operands.as_slice() == [3, 0, 5, 0, 255, 255] => {
                let tasks = self.game.scripts.open(18, cx)?;
                let names = crysirror_resource::read_all(&*tasks, 4096)?;
                ensure!(
                    names.split(|&b| b == 0).nth(2) == Some(b"task::SionaHorrorFlash".as_slice()),
                    "unexpected LUCA flash task"
                );
                Ok(Command::Horror(
                    event,
                    Clip::load(&*banks.effects, horror::THUNDER, cx, 64 << 20)?,
                ))
            }
            Operation::Native {
                opcode: 0x7c,
                operands,
            } if operands.starts_with(&[4, 0]) => {
                Ok(Command::Picture(Prepared::noise(event, &self.game, cx)?))
            }
            Operation::Native {
                opcode: 0x7c,
                operands,
            } if operands.starts_with(&[5, 0]) => Ok(Command::Picture(Prepared::soft_filter(
                event, &self.game, cx,
            )?)),
            Operation::Native {
                opcode: 0x7c,
                operands,
            } if operands.as_slice() == [6, 0] => Ok(Command::Credits(
                event,
                credits::Assets::prepare(
                    &self.game,
                    &*banks.other,
                    &*banks.music,
                    self.language,
                    cx,
                )?,
            )),
            Operation::Native { opcode: 0x7c, .. } => {
                let parts = banks
                    .stills
                    .iter()
                    .find(|bank| bank.entries().first().is_some_and(|e| e.id == 64000))
                    .context("missing LUCA PARTS")?;
                Ok(Command::Picture(Prepared::sandstorm(
                    event, &self.game, &**parts, cx,
                )?))
            }
            Operation::Native {
                opcode: 0x1c,
                operands,
            } => {
                let end = operands
                    .iter()
                    .position(|&b| b == 0)
                    .context("unterminated LUCA TASKSCRVAR name")?;
                let (name, rest) = operands.split_at(end);
                let &[0, selector, ref data @ ..] = rest else {
                    bail!("short LUCA TASKSCRVAR")
                };
                let mut data = &data[..];
                let _value = crate::script::string(&mut data)?;
                ensure!(
                    data.is_empty() && selector <= 5,
                    "unsupported LUCA TASKSCRVAR layout"
                );
                let list = self.game.scripts.open(18, cx)?;
                let names = crysirror_resource::read_all(&*list, 4096)?;
                ensure!(
                    names == crate::save::TASK_NAMES
                        && !name.is_empty()
                        && names
                            .split(|&b| b == 0)
                            .any(|task| task.eq_ignore_ascii_case(name)),
                    "unsupported LUCA TASKSCRVAR target"
                );
                // 0x187780 case 28. All six FHD tasks have empty slots
                // 15/16/19. Slots 17/18 only react to integer lifecycle
                // codes (1,4,6,11), never to the passed string object.
                Ok(Command::PreparedOnly(event))
            }
            Operation::Native {
                opcode: 0x82,
                operands,
            } => {
                // 0x1F0294 reads the count followed by an initial byte vector.
                // FHD declares only the default profile and no role overrides.
                ensure!(
                    matches!(operands.as_slice(), [] | [0, 0]),
                    "unsupported LUCA CHAR_VOLUME index"
                );
                let params = &self.game.params;
                let id = params
                    .resolve("_char_volume")
                    .context("missing LUCA character volume table")?;
                let source = params.open(id, cx)?;
                let bytes = crysirror_resource::read_all(&*source, 4096)?;
                ensure!(
                    bytes == [1, 0, 0, 0, 0, 0, 0, 0],
                    "unsupported LUCA character volume profiles"
                );
                Ok(Command::PreparedOnly(event))
            }
            Operation::Native {
                opcode: opcode @ (0x6c | 0x6d | 0x70 | 0x72..=0x76),
                operands,
            } => {
                let sound = Sound::control(*opcode, operands)?;
                Ok(Command::Sound(event, sound))
            }
            Operation::Media(media) => {
                let sound = Sound::prepare(media, banks, cx)?;
                Ok(Command::Sound(event, sound))
            }
            Operation::Native {
                opcode: 0x2e,
                operands,
            } if operands.len() == 2 && operands != &[0, 0] => {
                let id = u16::from_le_bytes(operands.as_slice().try_into()?);
                let clip = crate::voice::source(
                    &*banks.voices,
                    id,
                    cx,
                    speakers::levels(&banks.speakers),
                )?;
                Ok(Command::Speech(event, id, clip))
            }
            Operation::Text(line)
                if matches!(line.kind, Kind::Log(0)) && line.voice == 0 && line.control == 0x10 =>
            {
                Ok(Command::Owner(event))
            }
            Operation::Text(line) if matches!(line.kind, Kind::Log(_)) => {
                Ok(Command::Voice(LogVoice::prepare_with_levels(
                    event,
                    &*banks.voices,
                    cx,
                    speakers::levels(&banks.speakers),
                )?))
            }
            Operation::Text(line) => {
                let source = (line.voice != 0)
                    .then(|| {
                        crate::voice::source(
                            &*banks.voices,
                            line.voice,
                            cx,
                            speakers::levels(&banks.speakers),
                        )
                    })
                    .transpose()?;
                Ok(Command::Message(event, source))
            }
            _ => Ok(Command::Owner(event)),
        }
    }
}
