// SPDX-License-Identifier: MPL-2.0
//! LITBUS_WIN32 named interludes. The worker resolves script variables and
//! prepares atlas regions. The host owns publication until the fade ends.
mod info;
mod mgna;
mod practice;
use super::*;
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;
use crysirror_scene::{animation::ScalarTween, layer::Easing};

const BASE: u32 = 0x4c55_4000;
const IMPACT: u64 = 64;
const HOLD: u64 = IMPACT + 4 + 8;
const TIMEOUT: u64 = HOLD + 200;
const FADE: u64 = 30;
const TICK: u32 = 201395;
const HIT: u32 = 201396;
const MEIGEN: u32 = 201445;
const MEIGEN_SLOT: u8 = 22;

enum Kind {
    BattleVS([Clip; 2]),
    Calendar,
    Info(info::Choice),
    Mg(Box<mgna::Game>),
    Practice(Box<practice::Practice>),
    Results(Clip),
    Popup(String, Option<(u32, Clip)>),
    Meigen(Clip),
    Mission(Option<(u32, Clip)>),
}
struct Tile {
    image: Arc<RgbaImage>,
    xy: [i32; 2],
}

pub(super) struct Assets {
    tiles: Vec<Tile>,
    kind: Kind,
}

// Win32 0x579970. The two portrait offset tables are indexed by the
// resolved image, including costume variants. Units are 960-wide.
fn portrait(actor: u16, mut var: impl FnMut(u16) -> u16) -> Result<u32> {
    let base = *[
        30230, 30231, 30232, 30233, 30234, 30235, 30237, 30238, 30239, 30243, 30244, 30245, 30246,
        30247,
    ]
    .get(actor as usize)
    .context("invalid BattleVS actor")?;
    let variant = match actor {
        5 => var(1003),
        8 => *[0, 3, 1, 2]
            .get(usize::from(var(6037)))
            .context("invalid BattleVS costume")?,
        13 => var(6042),
        _ => 0,
    };
    ensure!(
        actor == 8 || variant <= 1,
        "invalid BattleVS portrait variant"
    );
    Ok(base + u32::from(variant))
}

fn offset(id: u32, top: bool) -> i32 {
    let x = match (id, top) {
        (30234, true) => 28,
        (30236, true) => 140,
        (30246, true) => -20,
        (_, true) => -4,
        (30234, false) => -212,
        (30236, false) => -100,
        (30246, false) => -32,
        (_, false) => -244,
    };
    1280 * x / 960
}

impl Assets {
    // 0x5596D0, 0x559A40. Tone zero is silent.
    pub(super) fn popup(
        pair: &[String; 2],
        tone: u16,
        se: &dyn Archive,
        lang: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let cue = if tone == 0 {
            None
        } else {
            let id = 201440 + u32::from(tone);
            Some((id, Clip::load(se, id, cx, 8 << 20)?))
        };
        Ok(Self {
            tiles: vec![],
            kind: Kind::Popup(pair[usize::from(lang == Language::English)].clone(), cue),
        })
    }
    // 0x551D50. The eight-pixel strip spans the canvas behind the label.
    pub(super) fn mission(
        bank: &dyn Archive,
        se: &dyn Archive,
        index: u8,
        cx: &DecodeContext,
    ) -> Result<Self> {
        ensure!(index <= 3, "invalid Mission index");
        let mut tiles = Vec::new();
        for id in [25191 + u32::from(index >= 3), 25193 + u32::from(index)] {
            let src = crate::stage::read_cz(bank, id, cx)?;
            let [w, h] = src.size();
            let region = src.region([0, 0], [w, h])?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, [w, h], region.rgba.into())?),
                xy: [640 - w as i32 / 2, 380 - h as i32 / 2],
            });
        }
        let cue = if index > 0 {
            let id = 0x312dd + u32::from(index);
            Some((id, Clip::load(se, id, cx, 64 << 20)?))
        } else {
            None
        };
        Ok(Self {
            tiles,
            kind: Kind::Mission(cue),
        })
    }

    // 0x551060. Each quotation has a Japanese and an English tile.
    pub(super) fn meigen(
        bank: &dyn Archive,
        se: &dyn Archive,
        language: Language,
        index: u8,
        cx: &DecodeContext,
    ) -> Result<Self> {
        ensure!(index <= 6, "invalid Meigen index");
        let text = 25211 + 2 * u32::from(index) + u32::from(language != Language::Japanese);
        let mut tiles = Vec::new();
        for id in [25209, 25210, text] {
            let src = crate::stage::read_cz(bank, id, cx)?;
            let [w, h] = src.size();
            let region = src.region([0, 0], [w, h])?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, [w, h], region.rgba.into())?),
                xy: [640 - w as i32 / 2, 360 - h as i32 / 2],
            });
        }
        Ok(Self {
            tiles,
            kind: Kind::Meigen(Clip::load(se, MEIGEN, cx, 64 << 20)?),
        })
    }

    // 0x548FF0, 0x549660. The first day in the strip is May 13.
    pub(super) fn calendar(vm: &Scenario, bank: &dyn Archive, cx: &DecodeContext) -> Result<Self> {
        let get = |id| vm.assigned(id).context("missing LUCA calendar variable");
        let date = match (get(6002)?, get(6003)?) {
            (10, 23) => 17,
            (_, day @ 13..=30) => day - 13,
            _ => bail!("unsupported LUCA calendar date"),
        };
        let weekday = get(6004)?;
        ensure!((0..7).contains(&weekday), "invalid calendar weekday");
        let mut tiles = vec![];
        for (id, row, rows, xy) in [
            (25863, 0, 1, [0, 0]),
            (25864, weekday as u32, 7, [36, 720]),
            (25865, date as u32, 18, [394, 664]),
        ] {
            let image = crate::stage::read_cz(bank, id, cx)?;
            let [width, height] = image.size();
            let h = height / rows;
            let size = [width, h];
            let region = image.region([0, h * row], size)?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
                xy: [xy[0], xy[1] - if rows == 1 { 0 } else { h as i32 }],
            });
        }
        Ok(Self {
            tiles,
            kind: Kind::Calendar,
        })
    }

    pub(super) fn prepare(
        vm: &Scenario,
        bank: &dyn Archive,
        se: &dyn Archive,
        language: Language,
        mode: u8,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let var = |id| vm.assigned(id).unwrap_or(0) as u16;
        let actors = [var(6169), var(6168)];
        let mut tiles = Vec::new();
        let mut tile = |id, origin, crop: Option<[u32; 2]>, xy| -> Result<()> {
            let src = crate::stage::read_cz(bank, id, cx)?;
            let size = crop.unwrap_or(src.size());
            let region = src.region(origin, size)?;
            tiles.push(Tile {
                image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
                xy,
            });
            Ok(())
        };
        for (y, h, screen) in [(0, 720, 0), (720, 46, 0), (766, 46, 674), (812, 12, 354)] {
            tile(30228, [0, y], Some([1280, h]), [0, screen])?;
        }
        for (side, actor) in actors.into_iter().enumerate() {
            let id = portrait(actor, var)?;
            tile(id, [0, 0], None, [offset(id, side == 0), [46, 366][side]])?;
        }
        tile(30229, [0, 0], None, [532, 285])?;
        for (side, actor) in actors.into_iter().enumerate() {
            let name = 30250 + 2 * u32::from(actor) + u32::from(language != Language::Japanese);
            tile(name, [0, 0], None, [[21, 112], [1248, 581]][side])?;
        }
        if mode == 1 {
            for (side, actor) in actors.into_iter().enumerate() {
                let rank = u32::from(var(6451 + actor));
                ensure!(rank < 19, "invalid BattleVS rank {rank}");
                tile(30278, [0, 0], None, [498, [234, 453][side]])?;
                tile(
                    30279,
                    [120 * (rank / 10), 80 * (rank % 10)],
                    Some([120, 80]),
                    [722, [205, 426][side]],
                )?;
            }
        }
        Ok(Self {
            tiles,
            kind: Kind::BattleVS([
                Clip::load(se, TICK, cx, 64 << 20)?,
                Clip::load(se, HIT, cx, 64 << 20)?,
            ]),
        })
    }
}

struct Sprite {
    path: String,
    xy: [i32; 2],
    size: [u32; 2],
}
pub(super) struct Task {
    event: Event,
    sprites: Vec<Sprite>,
    kind: Kind,
    start: u64,
    last: Option<u64>,
    fade: u64,
}

impl Task {
    pub(super) fn calendar(&self) -> bool {
        matches!(self.kind, Kind::Calendar)
    }
    pub(super) fn battle_vs(&self) -> bool {
        matches!(self.kind, Kind::BattleVS(_))
    }
    pub(super) fn meigen(&self) -> bool {
        matches!(self.kind, Kind::Meigen(_))
    }

    pub(super) fn holds_scene(&self) -> bool {
        matches!(self.event.task, Some(crate::vm::LbTask::Mgna(0)))
            || (self.last.is_some() && self.persistent_popup())
    }
    fn persistent_popup(&self) -> bool {
        matches!(&self.event.task,Some(crate::vm::LbTask::Popup(p)) if matches!(p.mode,4|5))
    }
    pub(super) fn popup(&self) -> bool {
        matches!(self.kind, Kind::Popup(..))
    }
    pub(super) fn results(&self) -> bool {
        matches!(self.kind, Kind::Results(_))
    }
    pub(super) fn practice(&self) -> Option<serde_json::Value> {
        if let Kind::Practice(game) = &self.kind {
            Some(game.status())
        } else {
            None
        }
    }
    pub(super) fn mgna(&self) -> Option<serde_json::Value> {
        if let Kind::Mg(g) = &self.kind {
            Some(g.status())
        } else {
            None
        }
    }
    pub(super) fn selection(&self) -> Option<usize> {
        if let Kind::Info(choice) = &self.kind {
            Some(choice.selected)
        } else {
            None
        }
    }
    pub(super) fn overlay(&self) -> bool {
        matches!(
            self.kind,
            Kind::Popup(..) | Kind::Mission(_) | Kind::Info(_) | Kind::Mg(_)
        )
    }
    pub(super) fn mission(&self) -> bool {
        matches!(self.kind, Kind::Mission(_))
    }

    // 0x551D50 uses a 30-tick entrance, a 120-tick hold and a 30-tick exit.
    fn draw_mission(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        t: u64,
        advance: bool,
    ) -> Result<bool> {
        if advance {
            self.fade = self.fade.min(t.max(30));
        }
        if t >= self.fade + 30 {
            return Ok(true);
        }
        if self.last == Some(t) {
            return Ok(false);
        }
        let mut layers = vec![];
        let exit = t.saturating_sub(self.fade);
        for (i, s) in self.sprites.iter().enumerate() {
            let [w, h] = s.size.map(|n| n as f32);
            let (x, w, enter) = if i == 0 {
                (0., 1280., 30)
            } else {
                let x = s.xy[0] as f32;
                (
                    ScalarTween::new(1280., x, 0, 30, Easing::Linear)?.sample(t)
                        - (1280. + x) * exit as f32 / 30.,
                    w,
                    20,
                )
            };
            let alpha = 255 * t.min(enter) / enter * (30 - exit) / 30;
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],"rect":[x*1.5,s.xy[1] as f32*1.5,w*1.5,h*1.5],
                "opacity":alpha,"paint":{"kind":"image","asset":s.path}}}));
        }
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.last = Some(t);
        Ok(false)
    }

    // 0x551060 / 0x5517E0. Approximate the reveal with a pan and fade
    // on shared image layers, keeping the original 512-line aperture.
    fn draw_meigen(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        t: u64,
        advance: bool,
    ) -> Result<bool> {
        if advance {
            self.fade = self.fade.min(t);
        }
        if t >= self.fade + 60 {
            return Ok(true);
        }
        if self.last == Some(t) {
            return Ok(false);
        }
        let mut layers = Vec::new();
        for (i, s) in self.sprites.iter().enumerate() {
            let [w, h] = s.size.map(|n| n as f32 * 1.5);
            let x = match i {
                0 => ScalarTween::new(0., 1280. - w / 1.5, 0, 720, Easing::Linear)?.sample(t),
                1 => ScalarTween::new(-w / 1.5, s.xy[0] as f32, 90, 360, Easing::Linear)?.sample(t),
                _ => s.xy[0] as f32,
            };
            let alpha = if i == 0 {
                t.min(90) * 255 / 90
            } else {
                t.saturating_sub(90).min(225) * 255 / 225
            };
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],"rect":[x*1.5,s.xy[1] as f32*1.5,w,h],
                "opacity":alpha,"paint":{"kind":"image","asset":s.path}}}));
        }
        for (i, y, h, opacity) in [
            (3, 0, 156, 255),
            (4, 924, 156, 255),
            (15, 0, 1080, t.saturating_sub(self.fade) * 255 / 60),
        ] {
            layers.push(json!({"op":"put","layer":{"id":BASE+i,"order":[60,i],"rect":[0,y,1920,h],"opacity":opacity,
                "paint":{"kind":"solid","color":[0,0,0,255]}}}));
        }
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.last = Some(t);
        Ok(false)
    }
    fn draw_calendar(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        t: u64,
        advance: bool,
    ) -> Result<bool> {
        if advance {
            self.fade = self.fade.min(t.max(36));
        }
        let duration = if self.fade < 216 { 20 } else { 60 };
        if t >= self.fade + duration {
            return Ok(true);
        }
        if self.last == Some(t) {
            return Ok(false);
        }
        let mut layers = vec![];
        for (i, s) in self.sprites.iter().enumerate() {
            let x = if i == 2 {
                ScalarTween::new(394., 266., 0, 36, Easing::Linear)?.sample(t)
            } else {
                s.xy[0] as f32
            };
            let [w, h] = s.size.map(|n| n as f32 * 1.5);
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],"rect":[x*1.5,s.xy[1] as f32*1.5,w,h],
                "opacity":if i==0{255}else{t.min(36)*255/36},"paint":{"kind":"image","asset":s.path}}}));
        }
        layers.push(json!({"op":"put","layer":{"id":BASE+15,"order":[60,15],"rect":[0,0,1920,1080],"opacity":t.saturating_sub(self.fade)*255/duration,
            "paint":{"kind":"solid","color":[0,0,0,255]}}}));
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        self.last = Some(t);
        Ok(false)
    }

    pub(super) fn begin(
        host: &mut dyn HostServices,
        client: ClientId,
        event: Event,
        assets: Assets,
    ) -> Result<Self> {
        let mut task = Self {
            event,
            sprites: Vec::new(),

            start: host.now_ms(),
            last: None,
            fade: match &assets.kind {
                Kind::Calendar => 216,
                Kind::Meigen(_) => 720,
                Kind::Popup(..)
                | Kind::Results(_)
                | Kind::Info(_)
                | Kind::Mg(_)
                | Kind::Practice(_) => 0,
                Kind::Mission(_) => 150,
                Kind::BattleVS(_) => TIMEOUT,
            },
            kind: assets.kind,
        };
        for (i, tile) in assets.tiles.into_iter().enumerate() {
            let size = tile.image.size();
            let published = host.publish_image_resource(client, BASE + i as u32, tile.image);
            let handle = match published {
                Ok(handle) => handle,
                Err(err) => {
                    task.close(host, client)?;
                    return Err(err.into());
                }
            };
            task.sprites.push(Sprite {
                path: handle.path.relative().to_owned(),
                xy: tile.xy,
                size,
            });
        }
        Ok(task)
    }

    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        mixer: &mut Mixer,
        font: &str,
        input: InputFrame,
        advance: bool,
        skip: bool,
    ) -> Result<bool> {
        ensure!(vm.owns(&self.event), "stale LUCA interlude receipt");
        let t = host
            .now_ms()
            .saturating_sub(self.start)
            .saturating_mul(5994)
            / 100000;
        if let Kind::Popup(line, cue) = &self.kind {
            if line.is_empty()
                || (!self.persistent_popup()
                    && (skip || t >= 240 || (advance && self.last.is_some())))
            {
                return Ok(true);
            }
            if self.last.is_none() {
                if let Some((id, clip)) = cue {
                    mixer.task_effect(host, *id, 23, clip.clone(), 1.)?;
                }
                let layers = json!({"layers":[
                    {"op":"put","layer":{"id":BASE,"order":[60,0],"rect":[180,428,1560,158],"paint":{"kind":"solid","color":[10,26,48,235]}}},
                    {"op":"put","layer":{"id":BASE+1,"order":[60,1],"rect":[222,467,1476,104],"paint":{"kind":"text","text":line,"font":font,"size":34,"color":[255,255,255,255]}}}
                ]});
                host.submit_engine(vm.client, 1, &serde_json::to_vec(&layers)?)?;
                self.last = Some(t);
            }
            return Ok(self.persistent_popup());
        }
        if let Kind::Results(clip) = &self.kind {
            if skip || (advance && self.last.is_some()) {
                return Ok(true);
            }
            if self.last.is_none() {
                mixer.task_effect(host, 201980, 25, clip.clone(), 1.)?;
                let layers:Vec<_>=self.sprites.iter().enumerate().map(|(i,s)|{
                    let [x,y]=s.xy.map(|v|v as f32*1.5);
                    let [w,h]=s.size.map(|v|v as f32*1.5);
                    json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],"rect":[x,y,w,h],"paint":{"kind":"image","asset":s.path}}})
                }).collect();
                host.submit_engine(
                    vm.client,
                    1,
                    &serde_json::to_vec(&json!({"layers":layers}))?,
                )?;
                self.last = Some(t);
            }
            return Ok(false);
        }
        if let Kind::Practice(game) = &mut self.kind {
            let done = game.poll(host, vm, mixer, &self.event, &self.sprites, t, input)?;
            if !done {
                self.last = Some(t);
            }
            return Ok(done);
        }
        if let Kind::Mg(game) = &mut self.kind {
            let done = game.poll(
                host,
                vm,
                mixer,
                &self.event,
                &self.sprites,
                t,
                self.last,
                input,
            )?;
            self.last = Some(t);
            return Ok(done);
        }
        if let Kind::Info(choice) = &mut self.kind {
            let done = choice.poll(host, vm, mixer, &self.event, &self.sprites, t, input)?;
            self.last = Some(t);
            return Ok(done);
        }
        if let Kind::Mission(cue) = &self.kind {
            if skip {
                return Ok(true);
            }
            if self.last.is_none()
                && let Some((id, clip)) = cue
            {
                mixer.task_effect(host, *id, 23, clip.clone(), 1.)?;
            }
            return self.draw_mission(host, vm.client, t, advance);
        }
        if let Kind::Meigen(clip) = &self.kind {
            if self.last.is_none() && !skip {
                mixer.task_effect(host, MEIGEN, MEIGEN_SLOT, clip.clone(), 1.)?;
            }
            let done = skip || self.draw_meigen(host, vm.client, t, advance)?;
            if done {
                mixer.stop_task_effect(host, MEIGEN_SLOT, MEIGEN)?;
            }
            return Ok(done);
        }
        if skip {
            return Ok(true);
        }
        let Kind::BattleVS(sounds) = &self.kind else {
            return self.draw_calendar(host, vm.client, t, advance);
        };
        if t >= self.fade + FADE {
            return Ok(true);
        }
        if advance && t >= HOLD {
            self.fade = self.fade.min(t);
        }
        if self.last == Some(t) {
            return Ok(false);
        }
        // Do not replay expired cues on a long host frame.
        let cue = t / 7;
        if (1..=4).contains(&cue) && self.last.is_none_or(|prev| prev / 7 < cue) {
            mixer.task_effect(host, TICK, 16 + cue as u8, sounds[0].clone(), 1.)?;
        }
        if t >= IMPACT && self.last.is_none_or(|prev| prev < IMPACT) {
            mixer.task_effect(host, HIT, 21, sounds[1].clone(), 1.)?;
        }
        let mut layers = Vec::new();
        for (i, s) in self.sprites.iter().enumerate() {
            let [mut x, mut y] = s.xy.map(|p| p as f32);
            let [w, h] = s.size.map(|v| v as f32);
            let mut opacity = 255;
            let mut scale = 1.;
            match i {
                0 | 3 => opacity = t.min(8) * 255 / 8,
                1 | 2 => {
                    y = ScalarTween::new(
                        if i == 1 { -46. } else { 720. },
                        y,
                        0,
                        16,
                        Easing::Linear,
                    )?
                    .sample(t)
                }
                4 | 5 => {
                    x = ScalarTween::new(
                        x + if i == 4 { -1280. } else { 1280. },
                        x,
                        32,
                        32,
                        Easing::Linear,
                    )?
                    .sample(t);
                    if t < 32 {
                        opacity = 0
                    }
                }
                6 => {
                    scale = ScalarTween::new(6., 1., 0, 40, Easing::Linear)?.sample(t);
                    opacity = t.min(40) * 255 / 40;
                }
                _ => {
                    if i == 8 {
                        x -= w;
                    }
                    opacity = t.saturating_sub(32).min(16) * 255 / 16;
                }
            }
            layers.push(json!({"op":"put","layer":{"id":BASE+i as u32,"order":[60,i],
                "rect":[x*1.5,y*1.5,w*1.5,h*1.5],"opacity":opacity,"paint":{"kind":"image","asset":s.path},
                "transform":{"pivot_x":w*0.75,"pivot_y":h*0.75,"scale_x":scale,"scale_y":scale}}}));
        }
        let flash = match t {
            64..=67 => (t - 64) * 255 / 4,
            68..=75 => (76 - t) * 255 / 8,
            _ => 0,
        };
        for (slot, color, opacity) in [
            (14, 255, flash),
            (15, 0, t.saturating_sub(self.fade) * 255 / FADE),
        ] {
            layers.push(json!({"op":"put","layer":{"id":BASE+slot,"order":[60,slot],"rect":[0,0,1920,1080],"opacity":opacity,"paint":{"kind":"solid","color":[color,color,color,255]}}}));
        }
        host.submit_engine(
            vm.client,
            1,
            &serde_json::to_vec(&json!({"layers":layers}))?,
        )?;
        self.last = Some(t);
        Ok(false)
    }

    pub(super) fn freeze(self) -> (Event, Frozen) {
        let popup = self.popup();
        (self.event, Frozen(self.sprites, popup))
    }
    pub(super) fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<Event> {
        if self.last.is_some() {
            let count = if self.popup() {
                2
            } else if matches!(self.kind, Kind::Practice(_)) {
                10
            } else if self.meigen() {
                5
            } else {
                self.sprites.len() as u32
            };
            let layers: Vec<_> = (0..count)
                .chain(self.battle_vs().then_some(14))
                .chain((self.calendar() || self.battle_vs() || self.meigen()).then_some(15))
                .map(|i| json!({"op":"remove","id":BASE+i}))
                .collect();
            host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        }
        for s in self.sprites {
            host.release_image_resource(client, &s.path)?;
        }
        Ok(self.event)
    }
}

/// Hold either meter sprites or two Popup layers across script waits.
pub(super) struct Frozen(Vec<Sprite>, pub(super) bool);
impl Frozen {
    pub(super) fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let layers: Vec<_> = (0..if self.1 { 2 } else { self.0.len() as u32 })
            .map(|i| json!({"op":"remove","id":BASE+i}))
            .collect();
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
        for s in self.0 {
            host.release_image_resource(client, &s.path)?;
        }
        Ok(())
    }
}
