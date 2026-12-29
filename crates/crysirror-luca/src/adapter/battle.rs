// SPDX-License-Identifier: MPL-2.0
//! Win32 0x56C1A0. Script-directed battle commands share the scene,
//! mixer and VM clock. Interactive equipment selection is a different task.
mod cutin;
use super::*;
use crate::script::{string, word};
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use crysirror_resource::Archive;
use crysirror_scene::{animation::ScalarTween, layer::Easing};

const BASE: u32 = 0x4c55_4100;
const MINI: u32 = 3;
const FULL: u32 = 4;
const LOG: u32 = 6;
const FX: u32 = 7;
const FADE: u32 = 8;
const HP: u32 = 9;
const SPEAKER: u32 = 11;
const MARKER: u32 = 12;
const BURST: u32 = 13;
const BANNER: u32 = 14;

pub(super) struct Sprite {
    id: u32,
    image: Arc<RgbaImage>,
    at: [i32; 2],
}
impl Sprite {
    fn crop(
        bank: &dyn Archive,
        id: u32,
        asset: u32,
        origin: [u32; 2],
        size: [u32; 2],
        at: [i32; 2],
        cx: &DecodeContext,
    ) -> Result<Self> {
        let region = crate::stage::read_cz(bank, asset, cx)?.region(origin, size)?;
        Ok(Self {
            id,
            image: Arc::new(RgbaImage::new(cx.client, size, region.rgba.into())?),
            at,
        })
    }
    fn actor(
        vm: &Scenario,
        banks: &Banks,
        side: u16,
        small: bool,
        pose: usize,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let asset = vm.battle_pose(side, small, pose, cx)?;
        Self::from_id(banks, asset, small, cx)
    }
    fn from_id(banks: &Banks, asset: u32, small: bool, cx: &DecodeContext) -> Result<Self> {
        let bank = banks.images(if small { 30001 } else { 10001 })?;
        let (place, surface) = crate::stage::picture(bank, asset, cx)?;
        let [x, y] = place.origin.map(i32::from);
        let at = if small {
            [x, y + 490]
        } else {
            [x, y + 720 - place.canvas[1] as i32]
        };
        Ok(Self {
            id: if small { MINI } else { FULL },
            image: Arc::new(RgbaImage::new(
                cx.client,
                place.visible,
                surface.rgba.into(),
            )?),
            at,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Counter {
    Stat { start: i32, delta: i32, steps: u64 },
    Recovery { start: i32, target: i32 },
}

impl Counter {
    fn sample(self, ticks: u64) -> (i32, bool) {
        match self {
            Self::Stat {
                start,
                delta,
                steps,
            } => (
                (start + delta * ticks.min(steps) as i32).max(0),
                ticks >= steps,
            ),
            Self::Recovery { start, target } => {
                // 0x572390 compares HP+1 with the target, clamps it, then
                // adds one more even on the tick that ends the wait.
                if ticks == 0 {
                    return (start, false);
                }
                if ticks > ((target - start).max(0) / 2) as u64 {
                    (target + 1, true)
                } else {
                    (start + 2 * ticks as i32, false)
                }
            }
        }
    }
}

pub(super) enum Action {
    Begin(Vec<Sprite>),
    Cutin(cutin::Cutin, Vec<Sprite>),
    Caption(u16, Vec<Sprite>),
    Clear,
    Line(String, Option<Clip>),
    Wait(u16),
    Audio(Sound),
    Pose(u16, Vec<Sprite>),
    Impact(i32, i32),
    Shake(u16, i32),
    Counter {
        id: u16,
        counter: Counter,
        marker: Option<Sprite>,
    },
    Burst {
        selector: u16,
        side: u16,
        sprite: Sprite,
    },
    End,
}
impl Action {
    pub(super) fn prepare(
        vm: &Scenario,
        mut data: &[u8],
        banks: &Banks,
        voices: &dyn Archive,
        lang: Language,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let selector = word(&mut data)?;
        let arg = |idx: usize| -> Result<i32> {
            Ok(i32::from_le_bytes(
                data.get(idx * 4..idx * 4 + 4)
                    .context("missing battle argument")?
                    .try_into()?,
            ))
        };
        Ok(match selector {
            10 | 500 => return cutin::Cutin::prepare(selector, vm, banks.images(30001)?, cx),
            1 => {
                let bank = banks.images(30001)?;
                let mut tiles = vec![Sprite::crop(
                    bank,
                    0,
                    30046,
                    [0, 0],
                    [1280, 105],
                    [0, 0],
                    cx,
                )?];
                for side in 0..2 {
                    let actor = vm.assigned(6168 + side).unwrap_or(0);
                    ensure!((0..14).contains(&actor), "invalid battle actor {actor}");
                    let variant = match actor {
                        5 => vm.assigned(1003).unwrap_or(0),
                        8 => *[0, 3, 1, 2]
                            .get(vm.assigned(6037).unwrap_or(0) as usize)
                            .context("battle costume")?,
                        13 => vm.assigned(6042).unwrap_or(0),
                        _ => 0,
                    };
                    ensure!((0..=3).contains(&variant), "invalid costume");
                    let id = 30181
                        + 2 * (actor as u32
                            + u32::from(actor > 5)
                            + 3 * u32::from(actor > 8)
                            + variant as u32)
                        + u32::from(side);
                    tiles.push(Sprite::crop(
                        bank,
                        u32::from(side) + 1,
                        id,
                        [0, 0],
                        [226, 105],
                        [1054 * i32::from(side), 0],
                        cx,
                    )?);
                }
                tiles.push(Sprite::crop(
                    bank,
                    5,
                    30046,
                    [0, 585],
                    [1280, 88],
                    [0, 633],
                    cx,
                )?);
                for (i, x) in [10, 499].into_iter().enumerate() {
                    tiles.push(Sprite::crop(
                        bank,
                        HP + i as u32,
                        30046,
                        [x, 136],
                        [450, 18],
                        [[74, 494][i], 24],
                        cx,
                    )?);
                }
                // 0x5760E0. Keep the three speaker states in a single atlas.
                tiles.push(Sprite::crop(
                    bank,
                    SPEAKER,
                    30158,
                    [0, 0],
                    [160, 366],
                    [2, 442],
                    cx,
                )?);
                Self::Begin(tiles)
            }
            2..=5 => {
                // 0x57ABA0, atlas rectangles at 0x804500..0x8045B0.
                let (y, h, widths): (u32, u32, &[u32]) = match selector {
                    2 => (0, 96, &[68, 50, 79, 80, 64, 49]),
                    3 => (185, 90, &[102, 96, 53, 54]),
                    4 => (275, 89, &[59, 46, 92, 72, 73, 74]),
                    _ => (96, 89, &[72, 49, 70, 72, 73, 74]),
                };
                let gap = if selector >= 4 { 30 } else { 0 };
                let mut x = 0;
                let first = (1280 - widths.iter().sum::<u32>() - gap) / 2;
                let mut sprites = vec![];
                for (i, &w) in widths.iter().enumerate() {
                    let at = first + x + if i >= 4 { gap } else { 0 };
                    sprites.push(Sprite::crop(
                        banks.images(30001)?,
                        BANNER + i as u32,
                        30044,
                        [x, y],
                        [w, h],
                        [at as i32, 228],
                        cx,
                    )?);
                    x += w;
                }
                Self::Caption(selector, sprites)
            }
            6 => Self::Caption(selector, vec![]),
            100 => Self::Clear,
            101..=103 => {
                let voice = if selector == 101 { word(&mut data)? } else { 0 };
                let ja = string(&mut data)?;
                let en = string(&mut data)?;
                let text = if lang == Language::English && !en.is_empty() {
                    en
                } else {
                    ja
                };
                let clip = (voice != 0)
                    .then(|| Clip::load(voices, u32::from(voice), cx, 64 << 20))
                    .transpose()?;
                Self::Line(text, clip)
            }
            110..=112 => Self::Wait(selector),
            113 | 114 => {
                let ch = arg(0)?;
                ensure!((0..24).contains(&ch), "invalid battle sound channel");
                let args = [ch as u8, 0];
                Self::Audio(if selector == 113 {
                    Sound::control(0x73, &args[..1])?
                } else {
                    Sound::control(0x72, &args)?
                })
            }
            200 | 201 => {
                let side = selector - 200;
                Self::Pose(
                    selector,
                    vec![
                        Sprite::actor(vm, banks, side, true, 6, cx)?,
                        Sprite::actor(vm, banks, 1 - side, false, 6, cx)?,
                    ],
                )
            }
            202 => Self::Pose(
                selector,
                vec![
                    Sprite::actor(vm, banks, 0, true, 6, cx)?,
                    Sprite::actor(vm, banks, 1, false, 6, cx)?,
                ],
            ),
            203 | 215 => Self::Pose(selector, vec![Sprite::actor(vm, banks, 1, false, 6, cx)?]),
            214 => Self::Pose(selector, Vec::new()),
            240 | 241 => Self::Pose(
                selector,
                vec![
                    Sprite::from_id(banks, word(&mut data)?.into(), selector == 240, cx)?,
                    Sprite::from_id(banks, word(&mut data)?.into(), selector == 241, cx)?,
                ],
            ),
            242..=245 => Self::Pose(
                selector,
                vec![Sprite::from_id(
                    banks,
                    u32::from(word(&mut data)?),
                    selector % 2 == 0,
                    cx,
                )?],
            ),
            250..=253 => Self::Wait(selector),
            210..=213 | 220..=223 | 230..=233 | 260..=263 => Self::Pose(
                selector,
                vec![Sprite::actor(
                    vm,
                    banks,
                    (selector % 10) / 2,
                    selector % 2 == 0,
                    if selector >= 260 {
                        5
                    } else if selector >= 230 {
                        4
                    } else if selector >= 220 {
                        3
                    } else {
                        6
                    },
                    cx,
                )?],
            ),
            300 => {
                ensure!(
                    (0..=3).contains(&arg(0)?) && (0..=1).contains(&arg(1)?),
                    "unsupported BATTLE 300 arguments"
                );
                Self::Impact(arg(0)?, arg(1)?)
            }
            301 | 302 => {
                ensure!((0..=2).contains(&arg(0)?), "unsupported battle shake");
                Self::Shake(selector, arg(0)?)
            }
            // 0x56C1A0 falls through the switch default for the empty
            // selector 234 between the 230..233 and 240..245 groups.
            234 => Self::Pose(selector, vec![]),
            400 | 420 => {
                let side = u16::try_from(arg(0)?)?;
                ensure!(side < 2, "invalid BATTLE counter side");
                if selector == 400 {
                    let stat = u16::try_from(arg(1)?)?;
                    ensure!(stat < 9, "invalid BATTLE stat");
                    let id = 8192 + side + 2 * stat;
                    let delta = if arg(2)? == 0 { 1 } else { -1 };
                    let steps = u64::try_from(arg(3)?)?;
                    ensure!(steps <= 32767, "invalid BATTLE counter length");
                    let marker = Sprite::crop(
                        banks.images(30001)?,
                        MARKER,
                        30045,
                        [0, if delta < 0 { 32 } else { 0 }],
                        [32, 32],
                        [
                            [300, 416][side as usize],
                            [230, 350][side as usize] + 22 * (i32::from(stat) + 1) - 8,
                        ],
                        cx,
                    )?;
                    Self::Counter {
                        id,
                        counter: Counter::Stat {
                            start: i32::from(vm.assigned(id).unwrap_or(0)),
                            delta,
                            steps,
                        },
                        marker: Some(marker),
                    }
                } else {
                    let id = 8188 + side;
                    let start = i32::from(vm.assigned(id).unwrap_or(0));
                    let target = arg(1)?;
                    ensure!(
                        (0..32767).contains(&target),
                        "invalid BATTLE recovery target"
                    );
                    Self::Counter {
                        id,
                        counter: Counter::Recovery { start, target },
                        marker: None,
                    }
                }
            }
            410 | 510 => {
                let side = if selector == 410 {
                    u16::try_from(arg(0)?)?
                } else {
                    1
                };
                ensure!(side < 2, "invalid BATTLE effect side");
                let (asset, size) = if selector == 410 {
                    (30419, [608, 264])
                } else {
                    (30180, [400, 968])
                };
                let sprite = Sprite::crop(
                    banks.images(30001)?,
                    BURST,
                    asset,
                    [0, 0],
                    size,
                    [[103, 1069][side as usize], 243],
                    cx,
                )?;
                Self::Burst {
                    selector,
                    side,
                    sprite,
                }
            }
            65535 => Self::End,
            _ => bail!("unsupported BATTLE {selector}"),
        })
    }
}

struct Published {
    path: String,
    at: [i32; 2],
    size: [u32; 2],
    key: u32,
}
#[derive(Default)]
pub(super) struct Scene {
    shown: bool,
    hp: Option<[u32; 2]>,
    caption: Option<u64>,
    flash_shown: bool,
    fade_shown: bool,
    tiles: std::collections::BTreeMap<u32, Published>,
    lines: Vec<String>,
    pending: Option<(Event, u64, u16)>,
    counter: Option<(u16, Counter)>,
    cutin: Option<cutin::Cutin>,
    burst: Option<(u16, u64)>,
    speaker: u32,
    slide: Option<(u64, bool)>,
    shake: Option<(u64, u32, i32)>,
    impact: Option<(u64, i32, i32)>,
}
fn send(
    host: &mut dyn HostServices,
    client: ClientId,
    layers: Vec<serde_json::Value>,
) -> Result<()> {
    if !layers.is_empty() {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
    }
    Ok(())
}
fn solid(id: u32, opacity: u64, white: u8) -> serde_json::Value {
    json!({"op":"put","layer":{"id":BASE+id,"rect":[0,0,1920,1080],"order":[50,id],"opacity":opacity,"paint":{"kind":"solid","color":[white,white,white,255]}}})
}
fn elapsed(t: u64, at: u64) -> u64 {
    t.saturating_sub(at).saturating_mul(5994) / 100000
}
impl Scene {
    pub(super) fn active(&self) -> bool {
        self.shown
    }
    fn draw(&self, id: u32, now: u64) -> Result<serde_json::Value> {
        let sprite = self.tiles.get(&id).context("missing battle image")?;
        let [mut x, mut y] = sprite.at.map(|n| n as f32);
        if id >= cutin::FIRST
            && let Some(scene) = &self.cutin
        {
            return Ok(scene.draw(
                id,
                sprite,
                elapsed(now, self.pending.as_ref().context("missing cutin event")?.1),
            ));
        }
        if id >= BANNER
            && let Some(at) = self.caption
        {
            x += ScalarTween::new(1280., 0., u64::from(id - BANNER) * 4, 30, Easing::EaseOut)?
                .sample(elapsed(now, at));
        }
        if id == FULL
            && let Some((at, from_left)) = self.slide
        {
            x += ScalarTween::new(
                if from_left { -1280. } else { 1280. },
                0.,
                0,
                30,
                Easing::EaseOut,
            )?
            .sample(elapsed(now, at));
        }
        if let Some((at, target, mag)) = self.shake
            && target == id
        {
            let t = elapsed(now, at);
            if t < 24 {
                let delta = (mag + 1) as f32 * (24 - t) as f32 * 0.6;
                x += if t % 4 < 2 { delta } else { -delta };
                y += if t % 6 < 3 { delta / 2. } else { -delta / 2. };
            }
        }
        let [w, h] = sprite.size.map(|n| n as f32 * 1.5);
        if id == BURST
            && let Some((selector, start)) = self.burst
        {
            let t = elapsed(now, start);
            // Native animation descriptors at 0x895D08 and 0x895C60.
            let (ox, oy, w, h) = if selector == 410 {
                let frame = (t / 2) % 10;
                (frame % 5 * 120, frame / 5 * 130, 120, 130)
            } else {
                [
                    (0, 0, 90, 90),
                    (0, 90, 216, 216),
                    (0, 306, 262, 262),
                    (0, 568, 400, 400),
                ][(t / 2).min(3) as usize]
            };
            return Ok(
                json!({"op":"put","layer":{"id":BASE+id,"rect":[x*1.5,y*1.5,w as f32*1.5,h as f32*1.5],
                "source_crop":[ox,oy,w,h],"order":[50,7],"paint":{"kind":"image","asset":sprite.path}}}),
            );
        }
        if id == SPEAKER {
            return Ok(
                json!({"op":"put","layer":{"id":BASE+id,"rect":[x*1.5,y*1.5,w,h/3.],"source_crop":[0,self.speaker*122,160,122],"order":[50,4],"paint":{"kind":"image","asset":sprite.path}}}),
            );
        }
        let order = match id {
            MINI | FULL => 0,
            HP | 10 => 3,
            BANNER.. => 6,
            0 => 1,
            _ => id,
        };
        Ok(
            json!({"op":"put","layer":{"id":BASE+id,"rect":[x*1.5,y*1.5,w,h],"order":[50,order],"paint":{"kind":"image","asset":sprite.path}}}),
        )
    }
    fn publish(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        sprites: Vec<Sprite>,
    ) -> Result<()> {
        for s in sprites {
            let key = if self.tiles.get(&s.id).is_some_and(|p| p.key == BASE + s.id) {
                BASE + 32 + s.id
            } else {
                BASE + s.id
            };
            let size = s.image.size();
            let h = host.publish_image_resource(client, key, s.image)?;
            let old = self.tiles.insert(
                s.id,
                Published {
                    key,
                    path: h.path.relative().to_owned(),
                    size,
                    at: s.at,
                },
            );
            let layer = self.draw(s.id, host.now_ms())?;
            send(host, client, vec![layer])?;
            if let Some(old) = old {
                host.release_image_resource(client, &old.path)?;
            }
        }
        Ok(())
    }
    pub(super) fn admit(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        event: Event,
        action: Action,
        font: &str,
        mixer: &mut Mixer,
    ) -> Result<()> {
        ensure!(
            vm.owns(&event)
                && self.pending.is_none()
                && self.shown != matches!(action, Action::Begin(_)),
            "unexpected BATTLE state"
        );
        let now = host.now_ms();
        let client = vm.client;
        match action {
            Action::Burst {
                selector,
                side,
                sprite,
            } => {
                if selector == 410 {
                    vm.refresh_battle_bounds(&event, side)?;
                }
                self.burst = Some((selector, now));
                self.publish(host, client, vec![sprite])?;
            }
            Action::Counter {
                id,
                counter,
                marker,
            } => {
                let selector = if let Some(marker) = marker {
                    self.publish(host, client, vec![marker])?;
                    400
                } else {
                    420
                };
                self.counter = Some((id, counter));
                self.pending = Some((event, now, selector));
                return Ok(());
            }
            Action::Cutin(scene, sprites) => {
                self.pending = Some((event, now, scene.selector));
                self.cutin = Some(scene);
                self.publish(host, client, sprites)?;
                return Ok(());
            }
            Action::Begin(sprites) => {
                self.shown = true;
                self.publish(host, client, sprites)?;
            }
            Action::Pose(selector, sprites) => {
                let speaker = match selector {
                    203 | 214 => Some(0),
                    200 | 202 | 210 | 220 | 230 | 240 | 242 | 243 | 260 => Some(1),
                    201 | 212 | 222 | 232 | 241 | 244 | 245 | 262 => Some(2),
                    _ => None,
                };
                if let Some(row) = speaker {
                    self.speaker = row;
                    send(host, client, vec![self.draw(SPEAKER, now)?])?;
                }
                if selector == 203
                    && let Some(old) = self.tiles.remove(&MINI)
                {
                    send(host, client, vec![json!({"op":"remove","id":BASE+MINI})])?;
                    host.release_image_resource(client, &old.path)?;
                    if self.shake.is_some_and(|(_, id, _)| id == MINI) {
                        self.shake = None;
                    }
                }
                if sprites.iter().any(|s| s.id == FULL) {
                    self.slide = matches!(selector, 200 | 201 | 215 | 240 | 241)
                        .then_some((now, matches!(selector, 201 | 241)));
                }
                self.publish(host, client, sprites)?;
            }
            Action::Caption(n, sprites) => {
                if n == 6 {
                    let ids = self
                        .tiles
                        .keys()
                        .copied()
                        .filter(|id| *id >= BANNER)
                        .collect::<Vec<_>>();
                    send(
                        host,
                        client,
                        ids.iter()
                            .map(|id| json!({"op":"remove","id":BASE+id}))
                            .collect(),
                    )?;
                    for id in ids {
                        if let Some(s) = self.tiles.remove(&id) {
                            host.release_image_resource(client, &s.path)?;
                        }
                    }
                    self.caption = None;
                } else {
                    self.caption = Some(now);
                    self.publish(host, client, sprites)?;
                }
                self.pending = Some((event, now, n));
                return Ok(());
            }
            Action::Clear => {
                if self.lines.is_empty() {
                    return vm.complete(event);
                }
                self.lines.clear();
                send(host, client, vec![json!({"op":"remove","id":BASE+LOG})])?;
            }
            Action::Line(text, clip) => {
                if self.lines.len() >= 3 {
                    self.lines.remove(0);
                }
                self.lines.push(text);
                let text = self.lines.join("\n");
                send(
                    host,
                    client,
                    vec![
                        json!({"op":"put","layer":{"id":BASE+LOG,"rect":[279,939,1410,139],"order":[50,LOG],"paint":{"kind":"text","text":text,"font":font,"size":30,"color":[255,255,255,255]}}}),
                    ],
                )?;
                if let Some(clip) = clip {
                    return mixer.admit(host, vm, event, Sound::battle_voice(clip), false);
                }
            }
            Action::Wait(n) => {
                if matches!(n, 111 | 112) && self.tiles.contains_key(&FULL) {
                    self.shake = Some((now, FULL, 1));
                }
                self.pending = Some((event, now, n));
                return Ok(());
            }
            Action::End => {
                self.pending = Some((event, now, 65535));
                return Ok(());
            }
            Action::Audio(sound) => return mixer.admit(host, vm, event, sound, false),
            Action::Impact(kind, option) => self.impact = Some((now, kind, option)),
            Action::Shake(which, level) => {
                self.shake = Some((now, if which == 301 { FULL } else { MINI }, level))
            }
        }
        vm.complete(event)
    }
    pub(super) fn poll(
        &mut self,
        host: &mut dyn HostServices,
        vm: &mut Scenario,
        advance: bool,
        skip: bool,
    ) -> Result<bool> {
        if !self.shown {
            return Ok(true);
        }
        let now = host.now_ms();
        let mut layers = vec![];
        if let Some(scene) = self.cutin.as_mut() {
            let (event, start, _) = self.pending.as_ref().context("missing cutin")?;
            let t = elapsed(now, *start);
            let done = scene.update(vm, event, t, advance, skip)?;
            let ids = self
                .tiles
                .range(cutin::FIRST..)
                .map(|(&id, _)| id)
                .collect::<Vec<_>>();
            if done {
                for id in ids {
                    self.remove_tile(host, vm.client, id)?;
                }
                self.cutin = None;
                let (event, _, _) = self.pending.take().context("missing cutin event")?;
                vm.complete(event)?;
                return Ok(true);
            }
            for id in ids {
                layers.push(self.draw(id, now)?);
            }
            send(host, vm.client, layers)?;
            return Ok(false);
        }
        if let Some(at) = self.caption {
            for &id in self.tiles.keys().filter(|id| **id >= BANNER) {
                layers.push(self.draw(id, now)?);
            }
            if elapsed(now, at) >= 50 {
                self.caption = None;
            }
        }
        if let Some((selector, start)) = self.burst {
            if elapsed(now, start) >= if selector == 410 { 60 } else { 8 } {
                self.burst = None;
                self.remove_tile(host, vm.client, BURST)?;
            } else {
                layers.push(self.draw(BURST, now)?);
            }
        }
        if let Some((id, counter)) = self.counter {
            let (event, start, _) = self.pending.as_ref().context("missing battle counter")?;
            let ticks = if skip { u64::MAX } else { elapsed(now, *start) };
            let (value, finished) = counter.sample(ticks);
            vm.battle_counter(event, id, value)?;
            if finished {
                self.counter = None;
                self.remove_tile(host, vm.client, MARKER)?;
            }
        }
        // 0x5750C0. Clip the two 450-pixel meters from opposite edges.
        let hp = [0, 1].map(|side| {
            let current = i32::from(vm.assigned(8188 + side).unwrap_or(0));
            let max = i32::from(vm.assigned(8190 + side).unwrap_or(0)).max(1);
            (450 * current.clamp(0, max) / max) as u32
        });
        if self.hp != Some(hp) {
            for (i, width) in hp.into_iter().enumerate() {
                let id = HP + i as u32;
                let src = self.tiles.get(&id).context("missing battle HP")?;
                let cut = if i == 0 { 0 } else { 450 - width.max(1) };
                let x = (src.at[0] as u32 + cut) as f32 * 1.5;
                layers.push(
                    json!({"op":"put","layer":{"id":BASE+id,"order":[50,3],"visible":width>0,
                    "rect":[x,36,width.max(1) as f32*1.5,27],"source_crop":[cut,0,width.max(1),18],
                    "paint":{"kind":"image","asset":src.path}}}),
                );
            }
            self.hp = Some(hp);
        }
        if let Some((at, _)) = self.slide {
            layers.push(self.draw(FULL, now)?);
            if elapsed(now, at) >= 30 {
                self.slide = None;
            }
        }
        if let Some((at, id, _)) = self.shake {
            layers.push(self.draw(id, now)?);
            if elapsed(now, at) >= 24 {
                self.shake = None;
            }
        }
        if let Some((at, kind, opt)) = self.impact {
            let t = elapsed(now, at);
            let len = 10 + kind as u64 * 2;
            if t >= len {
                self.impact = None;
            }
            self.flash_shown = true;
            layers.push(solid(
                FX,
                (len - t.min(len)) * 160 / len,
                if opt == 0 { 255 } else { 0 },
            ));
        }
        let mut done = false;
        let mut end = false;
        if let Some((_, at, n)) = &self.pending {
            let t = elapsed(now, *at);
            if (250..=253).contains(n) {
                let id = if n % 2 == 0 { MINI } else { FULL };
                if self.tiles.contains_key(&id) {
                    layers.push(
                        json!({"op":"set_opacity","id":BASE+id,"opacity":(60-t.min(60))*255/60}),
                    );
                }
            }
            end = *n == 65535;
            done = skip
                || match *n {
                    400 | 420 => self.counter.is_none(),
                    110 => advance || !host.audio_playing(vm.client, sound::BATTLE_VOICE)?,
                    250..=253 => t >= 60,
                    111 | 112 => t >= 40 || advance,
                    65535 => {
                        self.fade_shown = true;
                        layers.push(solid(FADE, t.min(30) * 255 / 30, 0));
                        t >= 30
                    }
                    6 => t >= 1,
                    _ => t >= 50,
                };
        }
        send(host, vm.client, layers)?;
        if done {
            let (event, _, _) = self.pending.take().context("missing BATTLE wait")?;
            if end {
                self.close(host, vm.client)?;
            }
            vm.complete(event)?;
        }
        Ok(self.pending.is_none())
    }
    fn remove_tile(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
    ) -> Result<()> {
        if let Some(tile) = self.tiles.remove(&id) {
            send(host, client, vec![json!({"op":"remove","id":BASE+id})])?;
            host.release_image_resource(client, &tile.path)?;
        }
        Ok(())
    }
    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.shown {
            send(
                host,
                client,
                self.tiles
                    .keys()
                    .copied()
                    .chain((!self.lines.is_empty()).then_some(LOG))
                    .chain(self.flash_shown.then_some(FX))
                    .chain(self.fade_shown.then_some(FADE))
                    .map(|i| json!({"op":"remove","id":BASE+i}))
                    .collect(),
            )?;
            for p in std::mem::take(&mut self.tiles).into_values() {
                host.release_image_resource(client, &p.path)?;
            }
        }
        *self = Self::default();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Counter;

    #[test]
    fn stat_wait_runs_to_completion_even_when_clamped() {
        let down = Counter::Stat {
            start: 2,
            delta: -1,
            steps: 4,
        };
        assert_eq!(down.sample(1), (1, false));
        assert_eq!(down.sample(3), (0, false));
        assert_eq!(down.sample(4), (0, true));
        let up = Counter::Stat {
            start: 2,
            delta: 1,
            steps: 4,
        };
        assert_eq!(up.sample(u64::MAX), (6, true));
    }

    #[test]
    fn recovery_compares_before_the_second_increment() {
        let even = Counter::Recovery {
            start: 10,
            target: 14,
        };
        assert_eq!(even.sample(0), (10, false));
        assert_eq!(even.sample(2), (14, false));
        assert_eq!(even.sample(3), (15, true));
        let odd = Counter::Recovery {
            start: 10,
            target: 13,
        };
        assert_eq!(odd.sample(2), (14, true));
        assert_eq!(odd.sample(u64::MAX), (14, true));
    }
}
