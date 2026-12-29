//! Kimaten room services. The scenario chooses the map, enabled actions and branch destinations.
use crate::mes::{
    Module,
    machine::{Event, Library, Machine, Value},
};
use crate::profile::{Area, CANVAS, areas, read, resource_name as resource, verify_bytes};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::ClientStorage;
use crate::sound::MusicCommand;
use std::collections::BTreeMap;
mod checkpoint;
pub(crate) mod recall;
mod ending;
pub(crate) mod progress;
mod evidence;
mod message_face;
pub(crate) use message_face::MessageFace;
mod highlight;
pub(crate) mod notebook;
mod surface;
pub(crate) mod display_flash;
pub(crate) mod staff;
pub(crate) mod spin;
use display_flash::{DisplayFlash, FlashKind};
pub(crate) mod soot;
pub(crate) mod canvas_effect;
pub(crate) mod floating_lights;
pub(crate) mod impact;
pub(crate) mod text_effect;
pub(crate) use surface::{read_rule, RuleMask, SurfaceTask, SurfaceTween};
mod voice;
pub(crate) use highlight::ActiveHighlight;
pub(crate) use voice::VoiceTrack;
#[cfg(test)]
mod tests;
pub(crate) use checkpoint::LIMIT as CHECKPOINT_LIMIT;

// The first Group 41 argument is a scene mode, not a ceiling on CAREA IDs.
fn hotspot_count(member: &str, mode: i32) -> Result<u8> {
    match (member, mode) {
        ("BG004_A.CAREA", 0) => Ok(5),
        ("HG020000_A.CAREA", 5) => Ok(2),
        ("HG020100_A.CAREA", 6) => Ok(3),
        ("BG006_A.CAREA", 1) => Ok(7),
        ("HG020300_A.CAREA", 8) => Ok(2),
        ("BG007_A.CAREA", 2) => Ok(2),
        ("BG008_A.CAREA", 3) => Ok(3),
        ("HG020200_A.CAREA", 7) => Ok(2),
        ("BG009_03_A.CAREA" | "BG009_A.CAREA", 1..=254) => Ok(mode as u8),
        _ => bail!("unreviewed hotspot mode {mode} for {member}"),
    }
}

pub(crate) struct Maps {
    pub(crate) actions: Vec<Area>,
    pub(crate) evidence_controls: Vec<Area>,
    pub(crate) navigation_controls: Vec<Area>,
    pub(crate) hotspot_controls: Vec<Area>,
    pub(crate) notebook_controls: Vec<Area>,
    masks: BTreeMap<String, Vec<u8>>,
    highlights: BTreeMap<(String, u8), highlight::Highlight>,
}

impl Maps {
    pub(crate) fn load(storage: &dyn ClientStorage) -> Result<Self> {
        let actions = areas(
            storage,
            "ACTSELECT",
            "3d06504de37460fd0c7d9b35ec190467051db517505565d9cd58a92289095e54",
        )?;
        let navigation_controls = areas(storage, "MAPSELECT",
            "6d28aa53f22553d74e49888117dd0029c59a78036e897d5b5f8f57bc455009c5")?;
        let mut masks = BTreeMap::new();
        for (name, sha) in [
            ("HG020100_A.CAREA", "e871b4c265aa3676bfe865504ec7c80745ac6cf61769b0adf01825bad02afc38"),
            ("BG006_A.CAREA", "f9b48ea39e3cf9b4be5158cb24d3ec98468ead966fb03efb52f4d1a7e74c55bf"),
            ("HG020300_A.CAREA", "06ad2c3f4f364ea4a231415864a9d5418eba30afab29c281c993960b3ec9ad6e"),
            ("BG007_A.CAREA", "1912d24db6c268cb2f2e77fe8b6b89fd8d3918332c64b4f4c95459cb97a45514"),
            ("BG008_A.CAREA", "b38b1c8bb991895a5d3b8df3b689d9c31e7e61abd88419b78b28e4aba3ca2932"),
            ("HG020200_A.CAREA", "214f44f932d9d1de7c1809004296cdb82bd4f453492c2f1e1274b2edc24feda5"),
            (
                "BG009_03_A.CAREA",
                "2ddad7e823873296114fab2727035570eb0c64001067ab5c38d323f0cc25cdfb",
            ),
            ("BG004_A.CAREA", "879e478a52c6848407dc3ce184b9c98f018c4ebb31f2d15cca6cad94f78402dd"),
            ("HG020000_A.CAREA", "8196794d15106d26dc18cbc44b304d3498af2205c87098d6ea494ead3759459d"),
            (
                "BG009_A.CAREA",
                "76a6efba88d61730fb7832cdfc36fb062cdd6e349f70d86840a2d3abc27914fa",
            ),
        ] {
            let bytes = read(
                storage,
                &format!("silky/data/{name}"),
                u64::from(CANVAS[0] * CANVAS[1]),
            )?;
            ensure!(
                bytes.len() == (CANVAS[0] * CANVAS[1]) as usize,
                "invalid room map dimensions"
            );
            verify_bytes(&bytes, sha, name)?;
            masks.insert(name.to_owned(), bytes);
        }
        let hotspot_controls = areas(
            storage,
            "AREASELECT",
            "a13617053756e2079b6762834b17bf6f92bb993bd7caa7cf22c6a6086a305d2b",
        )?;
        let mut highlights = BTreeMap::new();
        for (name, mask) in &masks {
            let last = mask.iter().copied().filter(|&pixel| pixel != 255).max().unwrap_or(0);
            for id in 1..=last {
                if let Some(region) = highlight::Highlight::from_map(mask, CANVAS, id) {
                    highlights.insert((name.clone(), id), region);
                }
            }
        }
        Ok(Self {
            actions,
            evidence_controls: areas(storage, "ITEMSELECT",
                "7bd62c1bfc61fc7d217d29eb3d8fe2189b7cb52d76a978c9ddf50f524cc0f6b5")?,
            navigation_controls,
            hotspot_controls,
            notebook_controls: areas(storage, "NOTEBOOK", "9d72a66aa13e7de918ff395f6c7d29a12730df3bfc206e9ab815a69de02aef7b")?,
            masks,
            highlights,
        })
    }

    pub(crate) fn controls(&self, wait: &Wait) -> &[Area] {
        match wait {
            Wait::Evidence(_) => &self.evidence_controls,
            Wait::Navigation { .. } => &self.navigation_controls,
            Wait::Hotspot { .. } => &self.hotspot_controls,
            _ => &self.actions,
        }
    }

    pub(crate) fn at(&self, wait: &Wait, x: i32, y: i32) -> Option<i32> {
        let controls = self.controls(wait);
        let area = controls.iter().find(|a| a.hit(x, y)).map(|a| a.id);
        match wait {
            Wait::Navigation { enabled, cancel, .. } => match area? {
                256 if *cancel => Some(100),
                id if enabled.get(id as usize) == Some(&true) => Some(id as i32 + 1),
                _ => None,
            },
            Wait::Action(enabled) => {
                enabled.iter().enumerate().filter(|(_, on)| **on).nth(area? as usize)
                    .map(|(id, _)| id as i32 + 1)
            }
            Wait::Evidence(_) => wait.evidence_items().nth(area? as usize)
                .map(|(index, _)| index as i32 + 1),
            Wait::Choice { topics, options } => {
                if *topics && self.hotspot_controls.iter().any(|a| a.id == 256 && a.hit(x, y)) { return Some(100); }
                options.iter().enumerate().find_map(|(i, (id, _))| {
                    let [lx, ty, w, h] = super::ui::choice_rect(options.len(), i);
                    ((lx as i32..(lx+w) as i32).contains(&x) && (ty as i32..(ty+h) as i32).contains(&y)).then_some(*id)
                })
            }
            Wait::Hotspot { member, count } => {
                if area == Some(256) {
                    return Some(100);
                }
                if area.is_some_and(|id| id >= 0xf00) {
                    return None;
                }
                let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
                if x >= CANVAS[0] || y >= CANVAS[1] {
                    return None;
                }
                let id = *self.masks.get(member)?.get((y * CANVAS[0] + x) as usize)?;
                (id > 0 && id <= *count).then_some(i32::from(id))
            }
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Wait {
    Dispatch,
    Action([bool; 4]),
    Evidence([bool; 5]),
    Choice { topics: bool, options: Vec<(i32, String)> },
    InputFrame,
    Navigation { enabled: [bool; 6], marked: [bool; 6], cancel: bool },
    Hotspot { member: String, count: u8 },
    LoadVoice(String),
    LoadModule(String),
    ReturnTitle(usize),
    Cover { rgb: u32, reveal: bool, steps: u32, step: u32, #[serde(default)] rule: Option<u16> },
    Delay(u32),
    ScreenShift { x: i32, y: i32 },
    ConfirmDelay { held: bool },
    PlayEffect { lane: u8, path: String },
    EffectPlaying(u8),
    StopEffect { lane: u8, fade_steps: Option<u32> },
    PlayVoice(String),
    StopVoice { lane: u8, fade_steps: Option<u32> },
    VoicePlaying,
    PollInput(u16),
    SkipActive,
    MovieSetting,
    MovieOpen(String),
    MovieWait,
    MovieClose,
    Staff,
    PresentationFade { step: u32, steps: u32 },
    AutoRead,
    CgAnimation,
    ClearStandingCache,
    CgLoad,
    CgTransition,
    ShowNotices,
    NoticesActive,
    DismissNotices,
    NotebookHint,
    EvidenceCards(evidence::EvidenceCards),
    TextEffect,
    RuleFlash { step: u8 },
    DisplayFlash(DisplayFlash),
    ZoomFlash { step: u8 },
    LightExit { step: u8 },
    LoadCutInSurface(String),
    PrepareCutInLayer(String),
    CutIn { entering: bool, step: u8 },
    MessageFaceLoad,
    MessageFaceFade { show: bool, step: u8, steps: u8 },
    Surface,
    RevealStrip { mask: RuleMask, frames: u32, step: u32, hold_ms: u32 },
    Frame,
    Message,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct StandingChange {
    pub source: crate::story::Scene,
    pub pc: usize,
    pub steps: u32,
    pub step: u32,
}

impl StandingChange {
    pub(crate) fn channel(&self, from: u8, to: u8) -> u8 {
        if self.steps == 0 { return to; }
        let delta = i64::from(to) - i64::from(from);
        (i64::from(from) + delta * i64::from(self.step) / i64::from(self.steps)) as u8
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Room {
    scenario: String,
    #[serde(skip)]
    detached_recall: bool,
    #[serde(skip)]
    loaded_module: Option<std::sync::Arc<Module>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    previous_reads: BTreeMap<String, std::collections::BTreeSet<i32>>,
    #[serde(default)]
    read_labels: std::collections::BTreeSet<i32>,
    vm: Machine,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    main_flags_initialized: bool,
    #[serde(skip)]
    pub(crate) staff: Option<staff::Staff>,
    #[serde(skip)]
    movie_interrupted: bool,
    pub(crate) wait: Wait,
    #[serde(skip)]
    pub(crate) hover: Option<i32>,
    #[serde(skip)]
    pub(crate) pressed_door: Option<i32>,
    #[serde(skip)]
    pub(crate) evidence_fade: evidence::EvidenceFade,
    #[serde(skip)]
    wheel_count: i32,
    pub(crate) scene: crate::story::Scene,
    #[serde(default)]
    pub(crate) cg: crate::dynamic_cg::CgController,
    #[cfg(test)]
    #[serde(skip)]
    cg_calls: Vec<(String, Option<i32>, usize, crate::dynamic_cg::CgCommand)>,
    #[serde(skip)]
    pub(crate) alternate_cg_data: bool,
    #[serde(skip)]
    pub(crate) display_speed: u8,
    text: String,
    speaker: Option<String>,
    voice: Option<String>,
    lip_curve: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retained_lip_curve: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retained_lip_banks: Option<[String; 2]>,
    #[serde(default)]
    pub(crate) voice_track: Option<VoiceTrack>,
    model: Option<(i32, crate::story::StandingModels)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) standing_change: Option<StandingChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message_face: Option<MessageFace>,
    #[serde(default)]
    face_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outgoing_face: Option<MessageFace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cut_in_surface: Option<String>,
    #[serde(skip)]
    pub(crate) cut_in_surface_bounds: Option<[u32; 4]>,
    #[serde(skip)]
    pub(crate) cut_in_layer_bounds: Option<[u32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cut_in_layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) soot: Option<soot::Soot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) canvas_effect: Option<canvas_effect::CanvasEffect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lights: Option<floating_lights::FloatingLights>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) burst: Option<impact::Burst>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) shake: Option<impact::Shake>,
    #[serde(skip)]
    pub(crate) shift_surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) spin: Option<spin::Spin>,
    #[serde(skip)]
    pub(crate) text_effect: text_effect::TextEffect,
    #[serde(skip)]
    pub(crate) gallery_requests: Vec<String>,
    #[serde(skip)]
    pub(crate) music_commands: Vec<MusicCommand>,
    // 29/961 controls two independent one-shots. Its starts are gated by
    // /Config/SceneSkip and must not replay when a checkpoint is loaded.
    #[serde(skip)]
    pub(crate) background_voices: Vec<(u8, Option<String>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged_music: Option<u8>,
    pending_background: Option<String>,
    // 12/10 prepares a transient image for 12/2 or 12/11. It is not a
    // replacement for surface 2, which can still be needed by 1002/6.
    #[serde(skip)]
    preloaded_background: Option<String>,
    staged_background: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) revealed_strips: Vec<(String, [u32; 4])>,
    #[serde(skip)]
    surface: surface::SurfaceTask,
    cover: Option<u32>,
    acknowledged: bool,
    pub(crate) page: Option<crate::story::Page>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) surface_behind_standing: bool,
    #[serde(skip)]
    last_page: Option<crate::story::Page>,
    // Render-only lifetime. Never promote an acknowledged message to an
    // interactive page, a second voice start or a new save opportunity.
    #[serde(skip)]
    effect_caption: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) notices: Vec<String>,
}

impl Room {
    pub(crate) fn requested_rule(&self, slot: usize) -> Option<(RuleMask, &str)> {
        if let Wait::DisplayFlash(flash) = self.wait {
            return flash.rule(slot);
        }
        if slot != 0 {
            return None;
        }
        if let Wait::Cover { rule: Some(index), .. } = self.wait {
            return Some((RuleMask::full(index), "silky/layer/BLACK.AKB"));
        }
        if matches!(self.wait, Wait::RuleFlash { .. }) {
            return Some((RuleMask::full(20), "silky/layer/EFF00.AKB"));
        }
        if let Wait::RevealStrip { mask, .. } = self.wait {
            return Some((mask, self.pending_background.as_deref()?));
        }
        let (incoming, tween) = self.surface_tween()?;
        Some((RuleMask::full(tween.rule?), incoming))
    }

    pub(crate) fn surface_tween(&self) -> Option<(&str, surface::SurfaceTween)> {
        if let surface::SurfaceTask::Running(tween) = self.surface {
            Some((self.staged_background.as_deref()?, tween))
        } else {
            None
        }
    }

    pub(crate) fn advance_surface(&mut self, skip: bool) -> Result<()> {
        let surface::SurfaceTask::Running(tween) = &mut self.surface else {
            bail!("no surface task is attached");
        };
        tween.advance(skip);
        Ok(())
    }

    pub(crate) fn cover_rule_offset(&self) -> Option<u32> {
        let Wait::Cover { rule: Some(_), step, steps, .. } = self.wait else { return None; };
        // The native rule blitter truncates the accumulated f32 phase (0x4ccf40).
        if step >= steps { return Some(512); }
        let increment = 512.0_f32 / steps.saturating_sub(1).max(1) as f32;
        Some((0..step).fold(0.0_f32, |phase, _| phase + increment) as u32)
    }

    pub(crate) fn cover_color(&self) -> Option<[u8; 4]> {
        let (rgb, alpha) = if let Wait::Cover { rgb, reveal, step, steps, .. } = self.wait {
            let progress = (255 * u64::from(step) / u64::from(steps)) as u8;
            (rgb, if reveal { 255 - progress } else { progress })
        } else {
            (self.cover?, 255)
        };
        let [_, r, g, b] = rgb.to_be_bytes();
        Some([r, g, b, alpha])
    }
    fn navigation(&self, mode: i32) -> Wait {
        Wait::Navigation {
            enabled: std::array::from_fn(|i| self.vm.vars.byte(i) != 0),
            marked: std::array::from_fn(|i| self.vm.vars.byte(810 + i) != 0),
            cancel: mode == 1,
        }
    }

    pub(crate) fn wait_pc(&self) -> usize {
        self.vm.pc
    }
    pub(crate) fn recall_grants(&self, flags: &[u32; 8]) -> u8 {
        flags.iter().enumerate().fold(0, |mask, (i, &flag)| {
            mask | (u8::from(self.vm.vars.byte(flag as usize) != 0) << i)
        })
    }

    pub(crate) fn message_key(&self) -> Option<(&str, i32)> {
        if self.wait != Wait::Message { return None; }
        Some((&self.scenario, self.vm.label?))
    }
    pub(crate) fn current_line_read(&self) -> bool {
        self.vm
            .label
            .is_some_and(|label| self.read_labels.contains(&label))
    }
    pub(crate) fn label(&self) -> Option<i32> {
        self.vm.label
    }

    pub(crate) fn diagnostics(&self, script: &Module, library: &Library) -> serde_json::Value {
        let script = self.loaded_module.as_deref().unwrap_or(script);
        let wait = match &self.wait {
            Wait::Dispatch => "dispatch",
            Wait::Frame => "frame",
            Wait::Action(_) => "action",
            Wait::Evidence(_) => "evidence",
            Wait::Choice { .. } => "choice",
            Wait::InputFrame => "input_frame",
            Wait::Navigation { .. } => "navigation",
            Wait::Hotspot { .. } => "hotspot",
            Wait::Message => "message",
            Wait::LoadVoice(_) => "load_voice_events",
            Wait::LoadModule(_) => "load_scenario",
            Wait::ReturnTitle(_) => "return_title",
            Wait::Cover { .. } => "screen_fade",
            Wait::Delay(_) => "timer",
            Wait::ScreenShift { .. } => "screen_shift",
            Wait::ConfirmDelay { .. } => "confirm_delay",
            Wait::Surface if self.surface_tween().is_some_and(|(_, t)| t.rule.is_none()) => "opacity_fade",
            Wait::Surface => "rule_wipe",
            Wait::RevealStrip { .. } => "reveal_strip",
            Wait::PlayEffect { .. } | Wait::StopEffect { .. } => "sound_effect",
            Wait::PlayVoice(_) => "voice_start",
            Wait::StopVoice { .. } => "voice_stop",
            Wait::VoicePlaying => "voice_playing",
            Wait::EffectPlaying(_) => "effect_playing",
            Wait::PollInput(_) => "poll_input",
            Wait::SkipActive => "skip_active",
            Wait::MovieSetting => "movie_setting",
            Wait::MovieOpen(_) => "movie_open",
            Wait::MovieWait => "movie",
            Wait::MovieClose => "movie_close",
            Wait::Staff => "staff_roll",
            Wait::PresentationFade { .. } => "presentation_fade",
            Wait::AutoRead => "auto_read_setting",
            Wait::ClearStandingCache => "clear_standing_preloads",
            Wait::CgAnimation => "cg_animation_setting",
            Wait::CgLoad => "cg_model_load",
            Wait::CgTransition => "cg_transition",
            Wait::ShowNotices => "show_notices",
            Wait::NoticesActive => "notices_active",
            Wait::DismissNotices => "dismiss_notices",
            Wait::NotebookHint => "notebook_hint",
            Wait::LoadCutInSurface(_) | Wait::PrepareCutInLayer(_) => "cut_in_load",
            Wait::EvidenceCards(_) => "evidence_cards",
            Wait::TextEffect => "text_effect",
            Wait::RuleFlash { .. } => "rule_flash",
            Wait::DisplayFlash(_) => "display_flash",
            Wait::ZoomFlash { .. } => "zoom_flash",
            Wait::LightExit { .. } => "light_exit",
            Wait::CutIn { .. } => "cut_in_slide",
            Wait::MessageFaceLoad => "message_portrait_load",
            Wait::MessageFaceFade { .. } => "message_portrait_fade",
        };
        let mut state = serde_json::json!({
            "module":self.vm.module_name(script,library), "pc":self.vm.pc, "label":self.vm.label,
            "wait":wait, "dynamic_cg":self.cg, "hover":self.hover, "flags_100_106":(100..=106).map(|i|self.vm.vars.byte(i)).collect::<Vec<_>>(),
            "flags_110_113":(110..=113).map(|i|self.vm.vars.byte(i)).collect::<Vec<_>>(),
            "notebook_acquired":self.notebook_acquired(), "first_six_entries":(0..6).map(|row|self.entry_status(row)).collect::<Vec<_>>(),
            "navigation":if matches!(self.wait, Wait::Navigation { .. }) {Some(&self.wait)} else {None},
            "actions":if let Wait::Action(enabled)=&self.wait {Some(enabled)}else{None},
            "evidence":if let Wait::Evidence(enabled)=&self.wait {Some(enabled)}else{None},
            "map":if let Wait::Hotspot{member,..}=&self.wait {Some(member)}else{None},
            "background":self.scene.background,"portrait":self.scene.portrait,"music":self.scene.music,
            "cut_in": self.cut_in_layer, "standing_offset": self.scene.standing_offset,
            "message_portrait":self.message_face.as_ref().map(|face| serde_json::json!({
                "visible":face.visible, "banks":face.models.banks(), "current":face.scene.portrait,
                "face":face.scene.face,"overlays":face.scene.overlays,"pose":face.scene.pose,"idle":face.scene.idle
            })),
            "standing_change":self.standing_change.as_ref().map(|c| serde_json::json!({
                "pc":c.pc,"step":c.step,"steps":c.steps,"from":c.source.portrait,
                "outgoing_alpha":c.channel(255,0),"incoming_alpha":c.channel(0,255),
                "outgoing_rgb":c.channel(128,255),"incoming_rgb":c.channel(255,128)
            }))
        });
        if let Some(track) = self.voice_track.as_ref().filter(|t| t.transfers_speech()) {
            state["voice_track"] = serde_json::json!({
                "cursor": track, "standing_exit": track.standing_exit(),
                "message_alpha": track.message_alpha(),
            });
        }
        if let Some(soot) = &self.soot {
            state["surface_particles"] = serde_json::json!({
                "style":soot.style,"ticks":soot.ticks,
                "sprites":soot.sprites().collect::<Vec<_>>(),
                "transition":self.surface_tween().map(|(asset, t)| serde_json::json!({
                    "asset":asset, "rule":t.rule, "offset":t.offset(), "opacity":t.opacity()
                })),
            });
        }
        if let Some(effect) = &self.canvas_effect {
            state["canvas_effect"] = effect.state();
        }
        if let Some(lights) = &self.lights {
            state["light_positions"] = serde_json::json!(lights.positions());
        }
        if let Some(spin) = &self.spin {
            state["spin"] = serde_json::json!({"source":spin.source, "degrees":spin.angle()});
        }
        if self.wait == Wait::TextEffect {
            state["text_effect"] = self.text_effect.state();
        }
        state
    }
    // MAIN sets bits 3, 2, 7 and 11 at 0x189, 0xc15, 0xc44 and 0xc68.
    // The opening runs outside Machine. Import these input flags once. Old
    // SK02 slots already have the script-controlled bit 7, including waits
    // where it is clear. Later scripts can also deliberately clear bit 11.
    fn initialize_main_flags(&mut self, entering: bool) -> Result<()> {
        if !self.main_flags_initialized && crate::profile::scenarios::admitted(&self.scenario) {
            let retained = self.vm.vars.global_int(55)?;
            let flags = 0x0004 | 0x0008 | 0x0800 | if entering { 0x0080 } else { 0 };
            self.vm.vars.set_global_int(55, retained | flags);
            self.main_flags_initialized = true;
        }
        Ok(())
    }

    pub(crate) fn movie_controls(&self) -> Result<(bool, bool)> {
        // 23/3 (0x4b6ca0) gates all three inputs on bit 11. Only the
        // modifier query (0x4a0951) additionally checks bit 14.
        let flags = self.vm.vars.global_int(55)?;
        Ok((flags & 0x800 != 0, flags & 0x4000 == 0))
    }

    pub(crate) fn enter(
        script: &Module,
        library: &Library,
        scene: &crate::story::Scene,
    ) -> Result<Self> {
        let mut room = Self::new_at(script, scene, script.label(crate::story::MESSAGES)?);
        room.initialize_main_flags(true)?;
        room.drive(script, library)?;
        Ok(room)
    }

    fn new_at(script: &Module, scene: &crate::story::Scene, entry: usize) -> Self {
        let mut scene = scene.clone();
        scene.portrait = None;
        Self {
            scenario: script.name().to_owned(),
            detached_recall: false,
            loaded_module: None,
            previous_reads: Default::default(),
            read_labels: Default::default(),
            vm: Machine::new(entry),
            main_flags_initialized: false,
            staff: None,
            movie_interrupted: false,
            wait: Wait::Frame,
            hover: None,
            pressed_door: None,
            evidence_fade: Default::default(),
            wheel_count: 0,
            scene,
            cg: Default::default(),
            #[cfg(test)]
            cg_calls: Vec::new(),
            alternate_cg_data: false,
            display_speed: 0,
            text: String::new(),
            speaker: None,
            voice: None,
            lip_curve: None,
            retained_lip_curve: None,
            retained_lip_banks: None,
            voice_track: None,
            model: None,
            standing_change: None,
            message_face: None,
            face_generation: 0,
            outgoing_face: None,
            cut_in_surface: None,
            cut_in_surface_bounds: None,
            cut_in_layer_bounds: None,
            cut_in_layer: None,
            soot: None,
            canvas_effect: None,
            lights: None,
            burst: None,
            shake: None,
            shift_surface: None,
            spin: None,
            text_effect: Default::default(),
            pending_background: None,
            preloaded_background: None,
            gallery_requests: Vec::new(),
            music_commands: Vec::new(),
            background_voices: Vec::new(),
            staged_music: None,
            staged_background: None,
            revealed_strips: Vec::new(),
            surface: Default::default(),
            cover: None,
            acknowledged: false,
            page: None,
            surface_behind_standing: false,
            last_page: None,
            effect_caption: false,
            notices: Vec::new(),
        }
    }

    /// Dragging outside a door cancels its activation. Saving never persists a held button.
    pub(crate) fn navigation_click(&mut self, hit: Option<i32>, pressed: bool, held: bool) -> Option<i32> {
        if pressed { self.pressed_door = hit; }
        if held { return None; }
        self.pressed_door.take().filter(|target| Some(*target) == hit)
    }

    pub(crate) fn wheel_motion(&mut self, up: bool, down: bool) {
        self.wheel_count = self.wheel_count.wrapping_add(i32::from(up) - i32::from(down));
    }

    pub(crate) fn reply(
        &mut self,
        script: &Module,
        library: &Library,
        answer: Option<i32>,
    ) -> Result<()> {
        let count = match (&self.wait, answer) {
            (Wait::Action(enabled), Some(n)) if n >= 1 && n <= 4 && enabled[n as usize - 1] => 2,
            (Wait::Action(_), Some(100)) if self.can_skip_action() => 2,
            (Wait::Evidence(enabled), Some(n @ 1..=5)) if enabled[n as usize - 1] => 1,
            (Wait::Navigation { enabled, cancel, .. }, Some(n))
                if (n == 100 && *cancel) || ((1..=6).contains(&n) && enabled[n as usize - 1]) => 2,
            (Wait::Hotspot { count, .. }, Some(n))
                if n == 100 || (1..=i32::from(*count)).contains(&n) =>
            {
                3
            }
            (Wait::Frame, None) => 2,
            (Wait::InputFrame, None) => 1,
            (Wait::ScreenShift { .. }, None) => 3,
            (Wait::Choice { topics, options }, Some(n)) if (*topics && n == 100) || options.iter().any(|(id,_)| *id == n) => 1,
            (Wait::EvidenceCards(cards), None) if cards.finished() => self.vm.arguments().len(),
            (Wait::RuleFlash { step: 11 }, None) => 3,
            (Wait::DisplayFlash(flash), None) if flash.finished() => flash.arguments(),
            (Wait::ZoomFlash { step: 8 }, None) => 2,
            (Wait::LightExit { step: 48 }, None) => 3,
            (Wait::TextEffect, None) if self.text_effect.finished() => {
                self.text_effect = Default::default();
                2
            }
            (Wait::LoadCutInSurface(path), None) => {
                self.cut_in_surface = Some(path.clone());
                3
            }
            (Wait::PrepareCutInLayer(path), None) => {
                self.preloaded_background = Some(path.clone());
                3
            }
            (Wait::CutIn { entering, step: 8 }, None) => {
                if !entering { self.cut_in_layer = None; self.cut_in_layer_bounds = None; }
                2
            }
            (Wait::MessageFaceLoad, None) => 4,
            (Wait::MessageFaceFade { show, step, steps }, None) if step == steps => {
                if !show { self.message_face = None; }
                self.outgoing_face = None;
                2
            }
            (Wait::ShowNotices | Wait::DismissNotices | Wait::NotebookHint, None) => 2,
            (Wait::Cover { rgb, reveal, steps, step, rule }, None) if steps == step => {
                self.cover = (!reveal).then_some(*rgb);
                if rule.is_some() { 4 } else if *reveal { 2 } else { 3 }
            }
            (Wait::RevealStrip { mask, step, frames, .. }, None) if step == frames => {
                let source = self.pending_background.clone().context("missing strip source")?;
                ensure!(self.revealed_strips.len() < 64, "too many visible surface regions");
                self.revealed_strips.push((source, mask.rect));
                8
            }
            (Wait::Delay(_) | Wait::ConfirmDelay { .. } | Wait::StopVoice { fade_steps: None, .. }, None) => 2,
            (Wait::StopVoice { fade_steps: Some(_), .. }, None) => 3,
            (Wait::VoicePlaying | Wait::EffectPlaying(_) | Wait::PollInput(_), Some(0 | 1)) => 2,
            (Wait::SkipActive, Some(0 | 1)) => 1,
            (Wait::Surface, None) if self.surface_tween().is_some_and(|(_, t)| t.done()) => 3,
            (Wait::PlayVoice(_) | Wait::PlayEffect { .. } | Wait::StopEffect { fade_steps: Some(_), .. }, None) => 3,
            (Wait::StopEffect { fade_steps: None, .. }, None) => 2,
            (Wait::AutoRead | Wait::CgAnimation | Wait::MovieSetting, Some(0 | 1)) => 3,
            (Wait::MovieOpen(_) | Wait::MovieClose, None) => {
                // 0x42de35 sets the active bit at actual playback start.
                // The matching release (0x42e063) clears it. Both reset 54.
                let flags = self.vm.vars.global_int(55)?;
                let opening = matches!(self.wait, Wait::MovieOpen(_));
                self.vm.vars.set_global_int(54, 0);
                self.vm.vars.set_global_int(55, if opening { flags | 0x2000 } else { flags & !0x2000 });
                if opening { 2 } else { 1 }
            }
            (Wait::MovieWait, Some(result @ (0 | 1))) => {
                self.movie_interrupted = result == 1;
                1
            }
            (Wait::Staff, Some(result)) if self.staff.and_then(staff::Staff::result) == Some(result) => 2,
            (Wait::PresentationFade { step, steps }, None) if step == steps => {
                self.scene.background = self.staged_background.take().context("missing presentation fade source")?;
                self.pending_background = None;
                self.revealed_strips.clear();
                self.staff = None;
                3
            }
            (Wait::NoticesActive, Some(0 | 1)) => 2,
            (Wait::ClearStandingCache, None) => 2,
            (Wait::CgLoad, None) => 3,
            (Wait::CgTransition, None) => self.cg.finish_transition()?,
            (Wait::Message, None) => 1,
            _ => bail!("invalid input for MES wait {:?}", self.wait),
        };
        let answer = if matches!(self.wait, Wait::PollInput(0x102 | 0x103) | Wait::SkipActive)
            && self.vm.vars.global_int(55)? & 0x4000 != 0
        {
            Some(0)
        } else {
            answer
        };
        let acknowledged = matches!(self.wait, Wait::Message);
        if acknowledged {
            self.finish_voice_track()?;
            self.last_page = self.page.take();
        }
        self.acknowledged = acknowledged;
        if self.acknowledged
            && let Some(label) = self.vm.label
        {
            self.read_labels.insert(label);
        }
        self.vm.complete(count, answer.map(Value::Int))?;
        if matches!(self.wait, Wait::Evidence(_)) {
            self.evidence_fade = Default::default();
        }
        self.page = None;
        self.hover = None;
        self.pressed_door = None;
        self.drive(script, library)?;
        if self.wait != Wait::MovieClose {
            self.movie_interrupted = false;
        }
        Ok(())
    }

    fn drive(&mut self, script: &Module, library: &Library) -> Result<()> {
        use Value::{Bytes, Int};
        let opening = script;
        let mut budget = 65_536;
        let from_message = self.wait == Wait::Message;
        let mut keep_caption = from_message || self.effect_caption;
        let after_flash = matches!(
            self.wait,
            Wait::DisplayFlash(flash) if flash.stages_replacement()
        );
        self.effect_caption = false;
        self.wait = Wait::Dispatch;
        let mut replaced_standing = None;
        loop {
            let loaded = self.loaded_module.clone();
            let script = loaded.as_deref().unwrap_or(opening);
            ensure!(self.scenario == script.name(), "missing active MES module {}", self.scenario);
            match self.vm.run(script, library, &mut budget)? {
                Event::End if self.detached_recall => {
                    ensure!(self.vm.module_name(script, library) == script.name()
                        && self.vm.pc + 1 == script.code().len(), "unexpected early end of static recall");
                    return Ok(());
                }
                Event::End => {
                    let parent = self.vm.return_scenario()?;
                    self.activate(parent, opening);
                }
                Event::Text { compact, bytes } => {
                    ensure!(self.text.len() < 8192, "room dialogue exceeds limit");
                    self.text.push_str(&crate::story::decode(bytes, compact)?);
                }
                Event::Newline(0) => self.text.push('\n'),
                Event::Newline(n) => bail!("unhandled MES newline {n} at {:#x}", self.vm.pc),
                Event::System(id) => {
                    let args = self.vm.arguments();
                    let count = args.len();
                    let mut result = None;
                    match (id, args) {
                        (21, [.., Bytes(file), Int(0 | 1)]) => {
                            let member = resource(file, "script", ".MES")?;
                            self.wait = Wait::LoadModule(member);
                            return Ok(());
                        }
                        (29, [Bytes(member), Int(0), Int(1007)]) => {
                            self.wait = Wait::LoadVoice(resource(member, "data", ".VO")?);
                            return Ok(());
                        }
                        (1, [Int(-1), Int(0)]) => self.vm.prepare_choices()?,
                        (1, [Int(2)]) | (29, [Int(45)]) => {
                            let options = self.vm.choice_options(script)?;
                            ensure!(options.len() <= 5, "unsupported number of visible choices");
                            if id == 1 {
                                self.page = self.last_page.take();
                                if let Some(page) = &mut self.page {
                                    page.pc = self.vm.pc;
                                    page.scene = self.scene.clone();
                                    page.voice = None;
                                    page.lip_curve = None;
                                    page.effect = None;
                                    page.mouth.clear();
                                }
                            }
                            self.wait = Wait::Choice { topics: id == 29, options };
                            return Ok(());
                        }
                        (2, [Int(1)]) => {
                            self.wait = Wait::InputFrame;
                            return Ok(());
                        }
                        // SYS 3 (0x431390) captures the same canvas into surfaces
                        // 100 and 101. The installed call uses a bare still.
                        (3, [Int(0)]) => {
                            ensure!(
                                self.scene.portrait.is_none() && self.scene.cg_load_pc.is_none()
                                    && self.cover.is_none() && self.message_face.is_none()
                                    && self.pending_background.is_none() && !self.scene.background.is_empty(),
                                "screen shift requires a static canvas"
                            );
                            self.shift_surface = Some(self.scene.background.clone());
                        }
                        (3, [Int(y), Int(x), Int(1)]) => {
                            ensure!(self.shift_surface.is_some(), "screen shift before capture");
                            self.wait = Wait::ScreenShift { x: *x, y: *y };
                            return Ok(());
                        }
                        (3, [Int(2)]) => self.shift_surface = None,
                        (29, [Int(1), Int(1007)]) => self.voice_track = None,
                        // Mode zero omits the auxiliary 0x100 control. Both modes
                        // use the same four script-owned investigation choices.
                        (29, [Int(0 | 1), Int(42)]) => {
                            self.wait =
                                Wait::Action(std::array::from_fn(|i| self.vm.vars.byte(i) != 0));
                            return Ok(());
                        }
                        (29, [Int(mode @ (0 | 1)), Int(43)]) => {
                            self.wait = self.navigation(*mode);
                            return Ok(());
                        }
                        (29, [Int(count), Bytes(name), Int(41)]) => {
                            let member = std::str::from_utf8(name)?.to_ascii_uppercase();
                            let count = hotspot_count(&member, *count)?;
                            self.wait = Wait::Hotspot { member, count };
                            return Ok(());
                        }
                        (25, [Int(_), Bytes(key), Int(0)]) if key == b"/Config/Movie/Play" => {
                            self.wait = Wait::MovieSetting;
                            return Ok(());
                        }
                        (23, [Bytes(file), Int(0)]) => {
                            self.wait = Wait::MovieOpen(resource(file, "movie", ".VSD")?);
                            return Ok(());
                        }
                        (23, [Int(3)]) => { self.wait = Wait::MovieWait; return Ok(()); }
                        (23, [Int(2)]) => { self.wait = Wait::MovieClose; return Ok(()); }
                        (29, [Int(mode @ (0 | 1)), Int(990)]) => {
                            self.start_staff(*mode == 1);
                            return Ok(());
                        }
                        (25, [Int(_), Bytes(key), Int(0)]) if key == b"/Config/SceneSkip" => {
                            // Native save reconstruction may suppress presentation. SK02
                            // restores detached state and resumes directly in live mode.
                            result = Some(Int(0))
                        }
                        (25, [Int(_), Bytes(key), Int(0)]) if key == b"/Config/IsEmote_CG" => {
                            self.wait = Wait::CgAnimation;
                            return Ok(());
                        }
                        (25, [Int(_), Bytes(key), Int(0)]) if key == b"/Config/AutoRead" => {
                            self.wait = Wait::AutoRead;
                            return Ok(());
                        }
                        (15, [Int(0), Int(2)]) => {
                            self.scene.music = None;
                            self.staged_music = None;
                            self.music_commands.push(MusicCommand::FadeOut(0));
                        }
                        (15, [Int(0), Int(steps), Int(3)]) if *steps >= 0 => {
                            self.scene.music = None;
                            self.staged_music = None;
                            self.music_commands.push(MusicCommand::FadeOut(*steps as u32));
                        }
                        (15, [Int(0), Int(steps), Int(4)]) if *steps > 0 => {
                            let staged = self.staged_music.take();
                            if staged.is_some() {
                                self.scene.music = staged;
                            }
                            self.music_commands.push(MusicCommand::FadeIn { staged, steps: *steps as u32 });
                        }
                        (15, [Int(0), Bytes(file), Int(operation @ (1 | 5))]) => {
                            let name = std::str::from_utf8(file)?.to_ascii_uppercase();
                            let track = name
                                .strip_prefix("KIMA_")
                                .and_then(|s| s.strip_suffix(".WAV"))
                                .context("unknown room music")?;
                            let track = track.parse()?;
                            if *operation == 5 {
                                self.staged_music = Some(track);
                            } else {
                                self.scene.music = Some(track);
                                self.music_commands.push(MusicCommand::Play(track));
                            }
                        }
                        (16, [Int(lane @ (0..=2 | 4)), Int(7)]) => {
                            self.wait = Wait::EffectPlaying(*lane as u8);
                            return Ok(());
                        }
                        (16, [Int(lane @ (0..=2 | 4)), Bytes(file), Int(1)]) => {
                            // Posting a sound alone does not erase the message window.
                            self.effect_caption = from_message && keep_caption;
                            self.wait = Wait::PlayEffect { lane: *lane as u8, path: resource(file, "effect", ".WAV")? };
                            return Ok(());
                        }
                        (16, [Int(lane @ 0..=4), Int(2)]) => {
                            self.wait = Wait::StopEffect { lane: *lane as u8, fade_steps: None };
                            return Ok(());
                        }
                        (16, [Int(lane @ 0..=4), Int(steps), Int(3)]) if *steps >= 0 => {
                            self.wait = Wait::StopEffect { lane: *lane as u8, fade_steps: Some(*steps as u32) };
                            return Ok(());
                        }
                        (29, [Int(4), Int(10)]) => {
                            self.text.clear();
                            self.speaker = None;
                        }
                        // Group 10/10 clears the native message surface before a topic list.
                        (29, [Int(10), Int(10)]) => {
                            self.page = None;
                            self.last_page = None;
                        }
                        (29, [Int(2), Int(44)]) => {
                            self.wait = Wait::DismissNotices;
                            return Ok(());
                        }
                        (29, [Int(4), Int(44)]) => {
                            self.wait = Wait::NoticesActive;
                            return Ok(());
                        }
                        (29, [Int(3), Int(44)]) => self.notices.clear(),
                        (29, [Bytes(text), Int(0), Int(44)]) => {
                            ensure!(self.notices.len() < 32 && text.len() <= 512, "oversized notebook notification list");
                            self.notices.push(crate::story::decode(text, false)?);
                        }
                        (29, [Int(1), Int(44)]) => {
                            self.wait = Wait::ShowNotices;
                            return Ok(());
                        }
                        (29, [Bytes(second), Bytes(first), Int(6), Int(10)]) => {
                            let banks = [
                                resource(first, "data", ".PSB")?,
                                resource(second, "data", ".PSB")?,
                            ];
                            self.bind_message_face(banks)?;
                            self.wait = Wait::MessageFaceLoad;
                            return Ok(());
                        }
                        (29, [Int(blush), Int(face), Int(7), Int(10)]) => {
                            self.message_face.as_mut().context("message expression without model")?
                                .expression(*face, *blush)?;
                        }
                        (29, [Int(arm), Int(16), Int(10)]) => {
                            self.message_face.as_mut().context("message arm without model")?.arm(*arm)?;
                        }
                        (29, [Int(action), Int(op @ (13 | 17)), Int(10)]) => {
                            let face = self.message_face.as_mut().context("message motion without model")?;
                            let index = usize::try_from(*action).ok();
                            if *op == 13 {
                                face.scene.pose = index;
                                face.scene.pose_pc = Some(self.vm.pc);
                                face.scene.idle = None;
                                face.scene.idle_pc = None;
                            } else {
                                face.scene.idle = index;
                                face.scene.idle_pc = Some(self.vm.pc);
                            }
                        }
                        (29, [Int(9), Int(10)]) => {
                            let face = self.message_face.as_mut().context("presenting an unloaded message model")?;
                            if !face.visible {
                                face.visible = true;
                                self.wait = Wait::MessageFaceFade {
                                    show: true, step: 0, steps: if self.outgoing_face.is_some() { 8 } else { 16 },
                                };
                                return Ok(());
                            }
                        }
                        (29, [Int(11 | 12), Int(10)]) => {
                            if args[0] == Int(11) && self.message_face.as_ref().is_some_and(|f| f.visible) {
                                self.wait = Wait::MessageFaceFade { show: false, step: 0, steps: 16 };
                                return Ok(());
                            }
                            self.message_face = None;
                            self.outgoing_face = None;
                        }
                        (29, [Int(15), Int(10)]) => {
                            self.wait = Wait::NotebookHint;
                            return Ok(());
                        }
                        (29, [Int(14)]) => {
                            keep_caption = false;
                            self.page = None;
                        }
                        (2, [Int(0 | 1), Int(2)]) => {
                            self.wait = Wait::Frame;
                            return Ok(());
                        }
                        (2, [Int(_mask), Int(0), Int(3)]) if self.acknowledged => {
                            result = Some(Int(0));
                            self.acknowledged = false;
                        }
                        (20, [Int(4)]) => result = Some(Int(i32::from(self.cover.is_some()))),
                        // LIB 22 in 06_1 and 06_TRUE covers the composed scene in black.
                        (20, [Int(128), Int(61), Int(0), Int(2)]) => {
                            if self.cover.is_none() {
                                self.wait = Wait::Cover {
                                    rgb: 0, reveal: false, rule: Some(61),
                                    steps: self.effective_display_steps(128), step: 0,
                                };
                                return Ok(());
                            }
                        }
                        (20, [Int(duration), Int(rgb), Int(0)])
                            if *duration >= 0 && (0..=0xffffff).contains(rgb) =>
                        {
                            if *duration > 0 {
                                self.wait = Wait::Cover { rgb: *rgb as u32, reveal: false, steps: *duration as u32, step: 0, rule: None };
                                return Ok(());
                            }
                            self.cover = Some(*rgb as u32);
                        }
                        (20, [Int(duration), Int(1)]) if *duration >= 0 => {
                            if let Some(rgb) = self.cover && *duration > 0 {
                                self.wait = Wait::Cover { rgb, reveal: true, steps: *duration as u32, step: 0, rule: None };
                                return Ok(());
                            }
                            self.cover = None;
                        }
                        (12, [Int(value), Int(5)]) => self.wheel_count = *value,
                        (12, [Int(4)]) => result = Some(Int(self.wheel_count)),
                        (29, [Int(1009)]) => {
                            self.wait = Wait::SkipActive;
                            return Ok(());
                        }
                        (26, [Int(key @ 0x100..=0x103), Int(1)]) => {
                            self.wait = Wait::PollInput(*key as u16);
                            return Ok(());
                        }
                        (26, [Int(ms), Int(0)]) => {
                            self.wait = if *ms > 0 {
                                Wait::Delay(*ms as u32)
                            } else {
                                Wait::ConfirmDelay { held: false }
                            };
                            return Ok(());
                        }
                        // LIB's room reset dismisses all three object controllers, even
                        // when none has created an object. Active CGs require their own
                        // fade and release. Group 13 and 1006 creators remain unsupported.
                        (29, [Int(46)]) => {
                            self.wait = self.evidence_wait()?;
                            return Ok(());
                        }
                        (29, [Int(first @ 0..=5), Int(0), Int(47)]) => {
                            self.wait = Wait::EvidenceCards(evidence::EvidenceCards::new(*first as u8, None));
                            return Ok(());
                        }
                        (29, [Int(second @ -1..=5), Int(first @ 0..=5), Int(mode), Int(47)]) if *mode != 0 => {
                            self.wait = Wait::EvidenceCards(evidence::EvidenceCards::new(*first as u8, u8::try_from(*second).ok()));
                            return Ok(());
                        }
                        (29, [.., Int(48)]) => {
                            let command = crate::dynamic_cg::CgCommand::from_arguments(args)
                                .with_context(|| format!("{}:{:#x} group 48", self.vm.module_name(script, library), self.vm.pc))?;
                            #[cfg(test)]
                            self.cg_calls.push((self.vm.module_name(script, library).to_owned(), self.vm.label, self.vm.pc, command.clone()));
                            match self.cg.apply(&command, self.vm.pc, self.alternate_cg_data)? {
                                crate::dynamic_cg::CgPhase::Ready => {}
                                crate::dynamic_cg::CgPhase::Prepare => { self.wait = Wait::CgLoad; return Ok(()); }
                                crate::dynamic_cg::CgPhase::Transition => { self.wait = Wait::CgTransition; return Ok(()); }
                            }
                        }
                        // 0x458910 searches by object ID before scheduling a fade.
                        // No group 13 creator can enter this state (see above), so
                        // every lookup misses and the native call returns immediately.
                        (29, [Int(duration), Int(_id), Int(3), Int(13)]) if *duration >= 0 => {}
                        (29, [Int(duration), Int(4), Int(13)]) if *duration >= 0 => {}
                        (29, [Int(2), Int(13)] | [Int(11), Int(1006)]) => {}
                        (
                            19,
                            [
                                Int(1),
                                Int(2),
                                Int(0),
                                Int(0),
                                Int(dest @ (0 | 6)),
                                Int(720),
                                Int(1280),
                                Int(0),
                                Int(0),
                                Int(3),
                            ],
                        ) => {
                            // LIB 28 copies the whole source surface. In the reviewed room
                            // path the load preceding the copy supplied its background.
                            let source = self
                                .pending_background
                                .as_ref()
                                .unwrap_or(&self.scene.background);
                            if *dest == 6 {
                                self.staged_background = Some(source.clone());
                            } else {
                                self.scene.background = source.clone();
                                self.revealed_strips.clear();
                            }
                        }
                        (19, [Int(2), Bytes(file), Int(1)]) => {
                            self.wait = Wait::LoadCutInSurface(resource(file, "layer", ".AKB")?);
                            return Ok(());
                        }
                        (29, [Int(0), Int(999)]) => {
                            self.cut_in_layer = Some(self.cut_in_surface.clone().context("cut-in source surface 2 has not been loaded")?);
                            self.cut_in_layer_bounds = self.cut_in_surface_bounds;
                            self.wait = Wait::CutIn { entering: true, step: 0 };
                            return Ok(());
                        }
                        (29, [Int(1), Int(999)]) => {
                            if self.cut_in_layer.is_some() {
                                self.wait = Wait::CutIn { entering: false, step: 0 };
                                return Ok(());
                            }
                        }
                        (29, [Int(3), Int(999)]) => {
                            // 0x498944 destroys the cut-in immediately, without
                            // running 999/1's slide or clearing source surface 2.
                            self.cut_in_layer = None;
                            self.cut_in_layer_bounds = None;
                        }
                        (29, [Bytes(file), Int(10), Int(12)]) => {
                            self.wait = Wait::PrepareCutInLayer(resource(file, "layer", ".AKB")?);
                            return Ok(());
                        }
                        (19, [Int(0), Int(6), Int(0), Int(0), Int(0), Int(720), Int(1280), Int(0), Int(0), Int(3)])
                            if matches!(self.surface, surface::SurfaceTask::Released) => {
                            self.scene.background = self.staged_background.clone().context("missing surface 6")?;
                            self.revealed_strips.clear();
                        }
                        (19, [Int(priority @ (0 | 12)), Int(6), Int(13)]) => {
                            // The door event lowers surface 6 for a VO background fade,
                            // then restores its normal priority after the dialogue.
                            self.surface_behind_standing = *priority == 0;
                        }
                        (19, _) if self.staged_background.is_some() => {
                            result = self.surface.command(args).with_context(|| format!(
                                "{}:{:#x} label {:?}", self.vm.module_name(script, library), self.vm.pc, self.vm.label
                            ))?;
                            if matches!(self.surface, surface::SurfaceTask::Running(_)) {
                                self.wait = Wait::Surface;
                                return Ok(());
                            }
                            if matches!(self.surface, surface::SurfaceTask::Empty) {
                                self.staged_background = None;
                            }
                        }
                        (29, [Bytes(name), Int(11)]) => {
                            self.speaker = Some(crate::story::decode(name, false)?)
                        }
                        (29, [Int(1), Int(1002)]) => {
                            self.wait = Wait::TextEffect;
                            return Ok(());
                        }
                        (29, [Int(0), Int(2), Int(1002)]) => {
                            self.wait = Wait::RuleFlash { step: 0 };
                            return Ok(());
                        }
                        (29, [Int(mode @ (2 | 3)), Int(2), Int(1002)]) => {
                            self.effect_caption = *mode == 2 && keep_caption;
                            self.begin_flash(if *mode == 2 { FlashKind::Expanding } else { FlashKind::OffsetPulse })?;
                            return Ok(());
                        }
                        (29, [Int(mode @ (0 | 2)), Int(4), Int(1002)]) => {
                            self.begin_flash(if *mode == 0 { FlashKind::PairedRules } else { FlashKind::SplitPulse })?;
                            return Ok(());
                        }
                        (29, [Int(op @ (5 | 6)), Int(1002)]) => {
                            self.begin_flash(if *op == 5 { FlashKind::LeadPulse } else { FlashKind::DelayedRise })?;
                            return Ok(());
                        }
                        (29, [Int(3), Int(1002)]) => {
                            ensure!(self.cut_in_layer.is_none(), "unsupported composite source for surface-two zoom");
                            self.wait = Wait::ZoomFlash { step: 0 };
                            return Ok(());
                        }
                        (29, [Int(0), Int(993)]) => self.shake = Some(Default::default()),
                        (29, [Int(0), Int(2), Int(993)]) => {
                            let shake = self.shake.as_mut().context("capture without shake surface")?;
                            shake.background = Some(self.scene.background.clone());
                        }
                        (29, [Int(3), Int(993)]) => {
                            let shake = self.shake.as_mut().context("start without shake surface")?;
                            ensure!(shake.background.is_some(), "shake without captured background");
                            shake.active = true;
                        }
                        (29, [Int(1), Int(993)]) => self.shake = None,
                        (29, [Int(kind @ (0 | 1 | 4)), Int(0), Int(1001)]) => {
                            self.burst = None;
                            self.spin = None;
                            self.lights = None;
                            let style = match kind {
                                0 => soot::SootStyle::StillAir,
                                1 => soot::SootStyle::Draft,
                                _ => soot::SootStyle::Pale,
                            };
                            self.soot = Some(soot::Soot::start(style)?);
                            self.canvas_effect = None;
                        }
                        (29, [Int(2), Int(0), Int(1001)]) => {
                            self.burst = None;
                            self.spin = None;
                            self.lights = None;
                            self.canvas_effect = Some(Default::default());
                            self.soot = None;
                        }
                        (29, [Int(3), Int(0), Int(1001)]) => {
                            self.burst = None;
                            self.spin = None;
                            self.lights = None;
                            self.canvas_effect.get_or_insert_with(Default::default).waves = true;
                            self.soot = None;
                        }
                        (29, [Int(5), Int(0), Int(1001)]) => {
                            self.burst = None;
                            self.spin = None;
                            self.soot = None;
                            self.canvas_effect = None;
                            self.lights = Some(Default::default());
                        }
                        (29, [Int(6), Int(0), Int(1001)]) => {
                            let lights = self.lights.as_mut().context("light exit without active lights")?;
                            lights.departing = true;
                            self.wait = Wait::LightExit { step: 0 };
                            return Ok(());
                        }
                        (29, [Int(7), Int(0), Int(1001)]) => {
                            let source = self.pending_background.as_deref().unwrap_or(&self.scene.background);
                            self.spin = Some(spin::Spin::start(source));
                            self.burst = None;
                            self.lights = None;
                            self.soot = None;
                            self.canvas_effect = None;
                        }
                        (29, [Int(8), Int(0), Int(1001)]) => {
                            self.spin = None;
                            self.soot = None;
                            self.canvas_effect = None;
                            self.lights = None;
                            self.burst = Some(Default::default());
                        }
                        (29, [Int(1 | 2), Int(1001)]) => {
                            self.burst = None;
                            self.spin = None;
                            self.lights = None;
                            self.soot = None;
                            self.canvas_effect = None;
                        }
                        (29, [Int(hold), Int(frames), Int(rule), Int(h), Int(w), Int(y), Int(x), Int(1000)]) => {
                            let mask = RuleMask { index: u16::try_from(*rule)?,
                                rect: [u32::try_from(*x)?, u32::try_from(*y)?, u32::try_from(*w)?, u32::try_from(*h)?] };
                            ensure!(mask.valid() && self.pending_background.is_some()
                                && *frames > 0 && *hold >= 0,
                                "invalid animated surface region");
                            self.wait = Wait::RevealStrip { mask, frames: *frames as u32, step: 0, hold_ms: *hold as u32 };
                            return Ok(());
                        }
                        (29, [Bytes(file), Int(0), Int(12)]) => {
                            let image = resource(file, "layer", ".AKB")?;
                            if self.staff.and_then(staff::Staff::result) == Some(0) {
                                self.staff = None;
                            }
                            // An explicit load can immediately follow a gallery-only
                            // commit of the same file in this VM step.
                            if self.gallery_requests.last() != Some(&image) {
                                self.gallery_requests.push(image.clone());
                            }
                            self.pending_background = Some(image);
                            self.preloaded_background = None;
                        }
                        (29, [Int(11), Int(12)]) if self.preloaded_background.is_some() => {
                            // Group 12/10 stages the gallery key (0x497967).
                            // 12/11 commits it (0x497939 -> 0x453920) without
                            // publishing a replacement scene background.
                            if let Some(image) = self.preloaded_background.take() {
                                self.gallery_requests.push(image);
                            }
                        }
                        (29, [Int(11), Int(12)]) if self.pending_background.as_ref()
                            .is_none_or(|path| path == &self.scene.background || Some(path) == self.cut_in_layer.as_ref()) => {
                            self.pending_background = None;
                        }
                        (29, [Int(2), Int(12)]) => {
                            if let Some(image) = self.preloaded_background.take() {
                                self.pending_background = Some(image);
                            }
                            // A copy to the auxiliary surface leaves the displayed
                            // surface intact until the task is joined and copied back.
                            if self.staged_background.is_none()
                                && let Some(name) = self.pending_background.clone() {
                                self.scene.background = name;
                                self.revealed_strips.clear();
                            }
                        }
                        (29, [Int(duration), Int(3), Int(12)]) => {
                            if self.replacement_fade(*duration, after_flash) {
                                self.effect_caption = after_flash && keep_caption;
                                return Ok(());
                            }
                            if let Some(name) = self.pending_background.take() {
                                self.staff = None;
                                self.scene.background = name;
                                self.revealed_strips.clear();
                            }
                        }
                        (
                            29,
                            [
                                Int(_duration),
                                Int(scale),
                                Bytes(second),
                                Bytes(first),
                                Int(plane),
                                Int(0),
                                Int(40),
                            ],
                        ) => {
                            ensure!((0..4).contains(plane), "invalid standing plane");
                            self.standing_change = None;
                            replaced_standing = self.scene.portrait.as_ref().map(|_| self.scene.clone());
                            let model = crate::story::StandingModels::new([
                                resource(first, "data", ".PSB")?,
                                resource(second, "data", ".PSB")?,
                            ]);
                            self.scene.scale = u8::try_from(*scale)?;
                            self.scene.standing_plane = *plane as u8;
                            self.scene.standing_offset = [0, 0];
                            self.scene.pose = None;
                            self.scene.idle = None;
                            self.scene.pose_pc = None;
                            self.scene.idle_pc = None;
                            model.publish(&mut self.scene);
                            self.model = Some((*plane, model));
                        }
                        (29, [Int(plane), Int(steps), Int(100), Int(40)]) => {
                            ensure!(self.model.as_ref().is_some_and(|(p, _)| p == plane),
                                "standing change at {:#x} targets an unloaded plane {plane}", self.vm.pc);
                            let source = replaced_standing.take().with_context(||
                                format!("missing outgoing standing object at {:#x}", self.vm.pc))?;
                            self.standing_change = Some(StandingChange {
                                source, pc: self.vm.pc, steps: u32::try_from(*steps)?, step: 0,
                            });
                        }
                        (29, [Int(plane), Int(blush), Int(face), Int(1), Int(40)]) => {
                            if let Some((_, m)) = self.model.as_mut().filter(|(p, _)| p == plane) {
                                m.expression(*face, *blush)?;
                                m.publish(&mut self.scene);
                            }
                        }
                        (29, [Int(dy), Int(dx), Int(plane), Int(8), Int(40)]) => {
                            if self.model.as_ref().is_some_and(|(p, _)| p == plane) {
                                let [x, y] = self.scene.standing_offset;
                                self.scene.standing_offset = [x.wrapping_add(*dx), y.wrapping_add(*dy)];
                            }
                        }
                        (29, [Int(arm), Int(plane), Int(14), Int(40)]) => {
                            if let Some((_, m)) = self.model.as_mut().filter(|(p, _)| p == plane) {
                                m.arm(*arm)?;
                                m.publish(&mut self.scene);
                            }
                        }
                        (29, [Int(action), Int(plane), Int(kind @ (13 | 15)), Int(40)]) => {
                            if self.model.as_ref().is_some_and(|(p, _)| p == plane) {
                                let value = usize::try_from(*action).ok();
                                if *kind == 13 {
                                    self.scene.idle = value;
                                    self.scene.idle_pc = Some(self.vm.pc);
                                } else {
                                    self.scene.pose = value;
                                    self.scene.pose_pc = Some(self.vm.pc);
                                    self.scene.idle = None;
                                    self.scene.idle_pc = None;
                                }
                            }
                        }
                        (29, [Int(31), Int(40)]) => {
                            if !self.retained_curve_applies() {
                                self.retained_lip_curve = None;
                                self.retained_lip_banks = None;
                            }
                            self.wait = Wait::ClearStandingCache;
                            return Ok(());
                        }
                        (29, [Int(2), Int(40)]) => {
                            if let Some((_, m)) = &self.model {
                                m.publish(&mut self.scene);
                            }
                        }
                        (29, [Int(_duration), Int(plane), Int(3), Int(40)]) => {
                            if self.model.as_ref().is_some_and(|(p, _)| p == plane) {
                                self.retire_standing();
                            }
                        }
                        (29, [Int(_duration), Int(4), Int(40)]) => {
                            self.retire_standing();
                        }
                        (29, [Bytes(file), Int(16), Int(40)]) => {
                            let curve = resource(file, "data", ".CSV")?;
                            self.retained_lip_curve = Some(curve.clone());
                            self.retained_lip_banks = self.model.as_ref().map(|(_, model)| model.banks().clone());
                            self.lip_curve = Some(curve);
                        }
                        (29, [Int(21), Int(40)]) => {
                            // The standing, message and CG controllers rewind their
                            // loaded face_talk arrays to sample zero. No CSV is read
                            // from the script stack by this operation.
                            self.lip_curve = self.retained_lip_curve.as_ref()
                                .filter(|_| self.retained_curve_applies()).cloned();
                        }
                        (29, [Int(lane @ 0..=1), Bytes(file), Int(0), Int(961)]) => {
                            let path = resource(file, "voice", ".OGG")?;
                            self.background_voices.push((*lane as u8, Some(path)));
                        }
                        (29, [Int(lane @ 0..=1), Int(1), Int(961)]) => {
                            self.background_voices.push((*lane as u8, None));
                        }
                        (18, [Int(0), Bytes(member), Int(1)]) => {
                            self.wait = Wait::PlayVoice(resource(member, "voice", ".OGG")?);
                            return Ok(());
                        }
                        (18, [Int(0), Int(7)]) => {
                            self.wait = Wait::VoicePlaying;
                            return Ok(());
                        }
                        (18, [Int(lane @ 0..=2), Int(2)]) => {
                            if *lane == 0 { self.voice = None; }
                            self.wait = Wait::StopVoice { lane: *lane as u8, fade_steps: None };
                            return Ok(());
                        }
                        (18, [Int(lane @ 0..=2), Int(steps), Int(3)]) if *steps >= 0 => {
                            if *lane == 0 { self.voice = None; }
                            self.wait = Wait::StopVoice { lane: *lane as u8, fade_steps: Some(*steps as u32) };
                            return Ok(());
                        }
                        (18, [Int(0), Bytes(member), Int(5)]) => {
                            self.voice = Some(resource(member, "voice", ".OGG")?)
                        }
                        (22, [Int(2)]) => {
                            keep_caption = false;
                            self.text.clear();
                            self.speaker = None;
                        }
                        (22, [Int(3)]) => {
                            ensure!(!self.text.is_empty(), "message wait without text");
                            self.page = Some(crate::story::Page {
                                scene: self.scene.clone(),
                                voice: self.voice.take(),
                                lip_curve: self.lip_curve.take(),
                                mouth: Vec::new(),
                                effect: None,
                                stop_effect: false,
                                pc: self.vm.pc,
                                text: std::mem::take(&mut self.text),
                                speaker: self.speaker.take(),
                            });
                            self.wait = Wait::Message;
                            return Ok(());
                        }
                        _ => bail!(
                            "{}:{:#x} label {:?}: unsupported syscall {id}, execution state {}",
                            self.vm.module_name(script, library),
                            self.vm.pc,
                            self.vm.label, self.vm.context()
                        ),
                    }
                    self.vm.complete(count, result)?;
                }
            }
        }
    }

    pub(crate) fn voice_loaded(
        &mut self,
        script: &Module,
        library: &Library,
        track: VoiceTrack,
    ) -> Result<()> {
        ensure!(
            matches!(&self.wait, Wait::LoadVoice(member) if member == track.member()),
            "unexpected room VO completion"
        );
        track.validate_handoff(self)?;
        self.voice_track = Some(track);
        self.vm.complete(3, None)?;
        self.drive(script, library)
    }

    pub(crate) fn module_loaded(
        &mut self,
        opening: &Module,
        library: &Library,
        module: Module,
    ) -> Result<()> {
        let Wait::LoadModule(path) = &self.wait else {
            bail!("unexpected scenario completion")
        };
        ensure!(
            path.strip_prefix("silky/script/") == Some(module.name()),
            "loaded a different scenario"
        );
        if path == crate::profile::TITLE_SCRIPT {
            let article = self.completed_ending()?;
            self.vm.transfer(&module)?;
            self.activate(Some(std::sync::Arc::new(module)), opening);
            // MAIN is the existing title controller. Do not drive its menu as a room.
            self.wait = Wait::ReturnTitle(article);
            return Ok(());
        }
        if self.vm.arguments().last() == Some(&Value::Int(1)) {
            self.vm.call_scenario(opening, self.loaded_module.clone(), &module, library)?;
        } else {
            self.vm.transfer(&module)?;
        }
        self.activate(Some(std::sync::Arc::new(module)), opening);
        self.drive(opening, library)
    }

    fn retire_standing(&mut self) {
        self.model = None;
        self.scene.portrait = None;
        self.standing_change = None;
    }

    fn retained_curve_applies(&self) -> bool {
        self.retained_lip_banks.as_ref().is_some_and(|banks|
            self.model.as_ref().is_some_and(|(_, model)| model.uses(banks)))
    }

    fn activate(&mut self, loaded: Option<std::sync::Arc<Module>>, opening: &Module) {
        let module = loaded.as_deref().unwrap_or(opening);
        if self.scenario != module.name() {
            let reads = self.previous_reads.remove(module.name()).unwrap_or_default();
            self.previous_reads.insert(
                self.scenario.clone(),
                std::mem::replace(&mut self.read_labels, reads),
            );
        }
        self.scenario = module.name().to_owned();
        self.loaded_module = loaded;
        self.last_page = None;
        self.acknowledged = false;
    }
}
