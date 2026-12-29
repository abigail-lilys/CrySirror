// SPDX-License-Identifier: MPL-2.0
//! LB_EN named scenes. The resource worker builds immutable sprites. The
//! host owns the clock, input, published handles and outstanding VM receipt.
mod baseball;
mod effects;
mod games;
use super::*;
use crate::vm::task::{Call, Kind};
use crysirror_core::image_processing::{ImageResource, RgbaImage};
use games::Control;
use std::collections::BTreeMap;
use worker::Banks;

const BASE: u32 = 0x4c56_0000;
const STRIDE: u32 = 512;
type Writes = Vec<(u16, i32)>;
#[derive(Default)]
enum Motion {
    #[default]
    Still,
    Slide(f32, f32),
    Zoom(f32),
    Spin(f32),
    Pulse,
    Pan(f32, f32),
    Ball(f32, f32, f32),
    Sequence(u32, u32),
    Strip(u32, bool),
}
struct Sprite {
    image: Option<Arc<RgbaImage>>,
    path: String,
    rect: [f32; 4],
    uv: Option<[f32; 4]>,
    paint: serde_json::Value,
    motion: Motion,
    opacity: u8,
    flip: u8,
}
impl Sprite {
    fn new(rect: [f32; 4], paint: serde_json::Value) -> Self {
        Self {
            image: None,
            path: String::new(),
            rect,
            uv: None,
            paint,
            motion: Motion::Still,
            opacity: 255,
            flip: 0,
        }
    }
    fn at(&mut self, x: f32, y: f32) -> &mut Self {
        self.rect[0] = x;
        self.rect[1] = y;
        self
    }
    fn size(&mut self, w: f32, h: f32) -> &mut Self {
        self.rect[2] = w;
        self.rect[3] = h;
        self
    }
    fn motion(&mut self, m: Motion) -> &mut Self {
        self.motion = m;
        self
    }
    fn row(&mut self, i: u32, count: u32) -> &mut Self {
        let n = count as f32;
        self.uv = Some([0., i as f32 / n, 1., (i + 1) as f32 / n]);
        self.rect[3] /= n;
        self
    }
    fn alpha(&mut self, v: u8) -> &mut Self {
        self.opacity = v;
        self
    }
    fn render(
        &self,
        id: u32,
        order: [u32; 2],
        t: f32,
        alpha: f32,
        font: &str,
    ) -> serde_json::Value {
        let [mut x, mut y, w, h] = self.rect;
        let (mut scale, mut rotate, mut opacity, mut uv) =
            (1., 0., self.opacity as f32 * alpha, self.uv);
        match self.motion {
            Motion::Still => {}
            Motion::Zoom(end) => scale = 1. + (end - 1.) * t,
            Motion::Slide(dx, dy) => {
                x += dx * (1. - t);
                y += dy * (1. - t);
            }
            Motion::Pan(dx, dy) => {
                x += dx * t;
                y += dy * t;
            }
            Motion::Spin(angle) => rotate = angle * t,
            Motion::Pulse => opacity *= (t * std::f32::consts::TAU).sin().abs(),
            Motion::Ball(dx, dy, peak) => {
                x += dx * t;
                y += dy * t - 4. * peak * t * (1. - t);
            }
            Motion::Sequence(i, n) => {
                if (t * n as f32).floor().min(n as f32 - 1.) as u32 != i {
                    opacity = 0.
                }
            }
            Motion::Strip(n, reverse) => {
                let f = if reverse { 1. - t } else { t };
                let k = (f * n as f32).floor().min(n as f32 - 1.);
                uv = Some([0., k / n as f32, 1., (k + 1.) / n as f32]);
            }
        }
        let mut paint = if self.path.is_empty() {
            self.paint.clone()
        } else {
            json!({"kind":"image","asset":self.path})
        };
        if paint["kind"] == "text" {
            paint["font"] = json!(font);
        }
        let sx = if self.flip & 1 != 0 { -scale } else { scale };
        let sy = if self.flip & 2 != 0 { -scale } else { scale };
        let mut layer = json!({"id":id,"order":order,"rect":[x,y,w,h],"paint":paint,
 "opacity":opacity.round().clamp(0.,255.)as u8,"transform":{"scale_x":sx,"scale_y":sy,"rotate":rotate,"pivot_x":w/2.,"pivot_y":h/2.}});
        if let Some(v) = uv {
            layer["uv"] = json!(v);
        }
        json!({"op":"put","layer":layer})
    }
}

pub(super) struct Prepared {
    pub(super) voice: Option<Clip>,
    group: u32,
    reactions: Vec<(String, Clip)>,
    reaction: Option<(usize, u64)>,
    clear: Vec<u32>,
    sprites: Vec<Sprite>,
    duration: u64,
    fade: u64,
    hold: bool,
    repeat: bool,
    blocking: bool,
    control: Option<Control>,
    writes: Writes,
    portrait: Option<i32>,
    repose: Option<i32>,
    compare: Option<i32>,
    bytes: usize,
}
impl Prepared {
    fn new(group: u32) -> Self {
        Self {
            voice: None,
            group,
            reactions: Vec::new(),
            reaction: None,
            clear: vec![],
            sprites: vec![],
            duration: 0,
            fade: 0,
            hold: false,
            repeat: false,
            blocking: false,
            control: None,
            writes: vec![],
            portrait: None,
            repose: None,
            compare: None,
            bytes: 0,
        }
    }
    fn timed(&mut self, ms: u64, fade: u64, blocking: bool) {
        self.duration = ms;
        self.fade = fade.min(ms / 2);
        self.blocking = blocking;
    }
    fn interactive(&mut self, control: Control) {
        self.control = Some(control);
        self.blocking = true;
    }
    fn add(&mut self, rect: [f32; 4], paint: serde_json::Value) -> &mut Sprite {
        self.sprites.push(Sprite::new(rect, paint));
        self.sprites.last_mut().unwrap()
    }
    fn solid(&mut self, rect: [f32; 4], color: [u8; 4]) -> &mut Sprite {
        self.add(rect, json!({"kind":"solid","color":color}))
    }
    fn text(&mut self, rect: [f32; 4], text: impl Into<String>, size: u32) -> &mut Sprite {
        self.add(
            rect,
            json!({"kind":"text","text":text.into(),"size":size,"color":[255,255,255,255]}),
        )
    }
}
struct Source<'a> {
    banks: &'a Banks,
    cx: &'a DecodeContext,
    vm: &'a Scenario,
    en: u32,
}
impl Source<'_> {
    fn v(&self, id: u16) -> i32 {
        self.vm.assigned(id).unwrap_or(0).into()
    }
    fn image<'a>(&self, p: &'a mut Prepared, id: u32) -> Result<&'a mut Sprite> {
        self.cx.check_cancelled()?;
        let bank = match id {
            30001..=31000 => self.banks.images(30001)?,
            32001..=33000 => self.banks.images(32001)?,
            _ => &*self.banks.other,
        };
        let (placement, surface) = crate::stage::picture(bank, id, self.cx)
            .with_context(|| format!("LB task image {id}"))?;
        p.bytes += surface.rgba.len();
        ensure!(
            p.bytes <= 96 << 20,
            "LUCA scene exceeds decoded image budget"
        );
        let image = Arc::new(RgbaImage::new(
            self.cx.client,
            placement.visible,
            surface.rgba.into(),
        )?);
        let [w, h] = image.size().map(|v| v as f32 * 1.5);
        let s = p.add(
            [(1920. - w) / 2., (1080. - h) / 2., w, h],
            serde_json::Value::Null,
        );
        s.image = Some(image);
        Ok(s)
    }
}
// 0x4AED30 / 0x547760: retained frame at the bottom of the 720-line canvas.
// Sprite field +1227 reflects X and Y independently (0x5C7CB0).
const FRAME_WINDOW: u32 = 60;
pub(super) fn frame_window(bitmap: Option<crate::stage::Bitmap>, alpha: i8, style: u8) -> Prepared {
    let mut plan = Prepared::new(FRAME_WINDOW);
    if let Some(bitmap) = bitmap {
        plan.hold = true;
        let [w, h] = bitmap.image.size().map(|n| n as f32 * 1.5);
        let sprite = plan.add([0., 780., w, h], serde_json::Value::Null);
        sprite.image = Some(bitmap.image);
        sprite.flip = style;
        sprite.opacity = if alpha < 0 { 255 } else { alpha as u8 };
    } else {
        plan.clear.push(FRAME_WINDOW);
    }
    plan
}
pub(super) fn prepare(
    vm: &Scenario,
    call: &Call,
    banks: &Banks,
    language: Language,
    cx: &DecodeContext,
) -> Result<Prepared> {
    use Kind::*;
    let source = Source {
        vm,
        banks,
        cx,
        en: u32::from(language != Language::Japanese),
    };
    let mut p = Prepared::new(call.kind as u32);
    match call.kind {
        Gm | GmMeeting | BattleRanking | BtRankWin => baseball::prepare(&source, &mut p, call)?,
        MgGsT | MgGsN | MgGs1 | MgGs2 | MgGsE | MgGsTK | MgHz | Lb | LbFloor | LbOver | LbStart
        | LbHeal | LbMap | ExInfo => games::prepare(&source, &mut p, call)?,
        _ => effects::prepare(&source, &mut p, call)?,
    }
    ensure!(
        p.sprites.len() + 16 < STRIDE as usize,
        "too many LB task layers"
    );
    Ok(p)
}

struct Active {
    plan: Prepared,
    start: u64,
    shown: usize,
    last: Option<u64>,
}
fn submit(
    host: &mut dyn HostServices,
    client: ClientId,
    layers: Vec<serde_json::Value>,
) -> Result<()> {
    if !layers.is_empty() {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"layers":layers}))?)?;
    }
    Ok(())
}
impl Active {
    fn base(&self) -> u32 {
        BASE + self.plan.group * STRIDE
    }
    fn release(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let base = self.base();
        submit(
            host,
            client,
            (0..self.shown)
                .map(|i| json!({"op":"remove","id":base+i as u32}))
                .collect(),
        )?;
        self.shown = 0;
        for sprite in &mut self.plan.sprites {
            if !sprite.path.is_empty() {
                host.release_image_resource(client, &sprite.path)?;
                sprite.path.clear();
            }
        }
        Ok(())
    }
    fn draw(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        font: &str,
        elapsed: u64,
    ) -> Result<()> {
        let base = self.base();
        let p = &mut self.plan;
        if self.last == Some(elapsed) && p.control.is_none() {
            return Ok(());
        }
        let ms = p.duration.max(1);
        let tick = if p.repeat {
            elapsed % ms
        } else {
            elapsed.min(ms)
        };
        let t = tick as f32 / ms as f32;
        let alpha = if p.fade == 0 {
            1.
        } else {
            let phase = if p.hold { tick } else { tick.min(ms - tick) };
            (phase as f32 / p.fade as f32).min(1.)
        };
        for (i, s) in p.sprites.iter_mut().enumerate() {
            let id = base + i as u32;
            if let Some(image) = s.image.take() {
                s.path = host
                    .publish_image_resource(client, id, image)?
                    .path
                    .relative()
                    .to_owned();
            }
        }
        let mut overlays = match &p.control {
            Some(c) => c.overlays(elapsed, &p.sprites)?,
            None => vec![],
        };
        if let Some((i, until)) = p.reaction
            && elapsed < until
        {
            let caption = &p.reactions[i].0;
            if !caption.is_empty() {
                let subtitle = Sprite::new(
                    [180., 906., 1560., 130.],
                    json!({"kind":"text","text":caption,"size":36,"color":[255,255,255,255]}),
                );
                overlays.push(subtitle);
            }
        }
        // Retained effects and portraits sit underneath the message
        // window (plane 8) and choices (plane 10). Own input above both.
        let plane = if p.hold || p.repeat { 7 } else { 24 };
        let mut layers = vec![];
        for (i, s) in p.sprites.iter().chain(&overlays).enumerate() {
            let id = base + i as u32;
            layers.push(s.render(id, [plane, 20 + id - BASE], t, alpha, font));
        }
        let count = layers.len();
        layers.extend((count..self.shown).map(|i| json!({"op":"remove","id":base+i as u32})));
        submit(host, client, layers)?;
        self.shown = count;
        self.last = Some(elapsed);
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Director {
    groups: BTreeMap<u32, Active>,
    wait: Option<(u32, Event)>,
    prompt: Option<u64>,
    portrait: Option<i32>,
}
impl Director {
    pub(super) fn running(&self) -> bool {
        self.wait.is_some()
            || self
                .groups
                .values()
                .any(|a| a.plan.repeat || !a.plan.hold || a.last.unwrap_or(0) < a.plan.duration)
    }
    fn remove(&mut self, g: u32, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if let Some(a) = self.groups.get_mut(&g) {
            a.release(host, client)?;
        }
        self.groups.remove(&g);
        Ok(())
    }
    pub(super) fn admit(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        event: Event,
        mut p: Prepared,
        font: &str,
    ) -> Result<()> {
        ensure!(
            vm.owns(&event) && self.wait.is_none(),
            "stale scene receipt"
        );
        // A pose change keeps the entering side and never creates an
        // actor after the portrait group has been dismissed.
        if let Some(actor) = p.repose {
            let previous = self
                .groups
                .get(&p.group)
                .and_then(|a| a.plan.sprites.first());
            let Some(old) = previous.filter(|_| self.portrait == Some(actor)) else {
                return vm.complete(event);
            };
            if let Some(sprite) = p.sprites.first_mut()
                && old.rect[0] == 0.
            {
                sprite.rect[0] = 0.;
            }
        }
        if let Some(value) = p.compare {
            p.writes
                .push((22001, i32::from(self.portrait.unwrap_or(-1) == value)));
        }
        if let Some(id) = p.portrait {
            self.portrait = Some(id);
        }
        for g in p.clear.drain(..) {
            self.remove(g, host, vm.client)?;
        }
        let group = p.group;
        if p.sprites.is_empty() && p.control.is_none() {
            if !p.writes.is_empty() {
                vm.task_write(&event, &p.writes)?;
            }
            return vm.complete(event);
        }
        self.remove(group, host, vm.client)?;
        let mut a = Active {
            plan: p,
            start: host.now_ms(),
            shown: 0,
            last: None,
        };
        if let Err(e) = a.draw(host, vm.client, font, 0) {
            a.release(host, vm.client)?;
            return Err(e);
        }
        let block = a.plan.blocking;
        if !block && !a.plan.writes.is_empty() {
            vm.task_write(&event, &a.plan.writes)?;
        }
        self.groups.insert(group, a);
        if block {
            self.wait = Some((group, event));
            Ok(())
        } else {
            vm.complete(event)
        }
    }
    pub(super) fn advance(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        font: &str,
        skip: bool,
    ) -> Result<()> {
        let mut expired = vec![];
        for (&g, a) in &mut self.groups {
            if a.plan.blocking {
                continue;
            }
            let ms = a.plan.duration;
            let elapsed = host.now_ms().saturating_sub(a.start);
            if !a.plan.repeat && (skip || elapsed >= ms) {
                if a.plan.hold {
                    a.draw(host, client, font, ms)?;
                } else {
                    expired.push(g);
                }
            } else {
                a.draw(host, client, font, elapsed)?;
            }
        }
        for g in expired {
            self.remove(g, host, client)?;
        }
        Ok(())
    }
    pub(super) fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        input: InputFrame,
        mixer: &mut Mixer,
        font: &str,
        skip: bool,
    ) -> Result<bool> {
        self.advance(host, vm.client, font, skip)?;
        let Some((g, _)) = &self.wait else {
            return Ok(true);
        };
        let a = self.groups.get_mut(g).context("lost active scene")?;
        let cancel = input.buttons_pressed & (buttons::ESCAPE | buttons::MOUSE_RIGHT) != 0;
        const PROMPT: u32 = BASE + STRIDE * 85;
        if let Some(start) = self.prompt {
            if !cancel && input.buttons_pressed & ADVANCE == 0 {
                return Ok(false);
            }
            submit(
                host,
                vm.client,
                vec![
                    json!({"op":"remove","id":PROMPT}),
                    json!({"op":"remove","id":PROMPT+1}),
                ],
            )?;
            self.prompt = None;
            if cancel {
                a.start += host.now_ms().saturating_sub(start);
                return Ok(false);
            }
            let (_, event) = self.wait.take().unwrap();
            vm.concede(&event)?;
            self.close(host, vm.client)?;
            return Ok(true);
        }
        if cancel && vm.can_concede() && matches!(*g, 66..=69 | 71) {
            self.prompt = Some(host.now_ms());
            submit(
                host,
                vm.client,
                vec![
                    json!({"op":"put","layer":{"id":PROMPT,"order":[82,1],"rect":[440,434,1040,164],"paint":{"kind":"solid","color":[14,23,42,244]}}}),
                    json!({"op":"put","layer":{"id":PROMPT+1,"order":[82,2],"rect":[496,492,960,82],"paint":{"kind":"text","text":"Give up?    Enter   Yes      Esc   No","font":font,"size":40,"color":[255,255,255,255]}}}),
                ],
            )?;
            return Ok(false);
        }
        let elapsed = host.now_ms().saturating_sub(a.start);
        let done = if let Some(c) = &mut a.plan.control {
            let before = c.damage_count();
            let done = c.poll(input, elapsed, &mut a.plan.writes)?;
            if !skip && c.damage_count() > before && !a.plan.reactions.is_empty() {
                let i = (elapsed ^ before) as usize % a.plan.reactions.len();
                mixer.task_voice(host, a.plan.reactions[i].1.clone())?;
                a.plan.reaction = Some((i, elapsed + 1800));
            }
            done
        } else {
            skip || elapsed >= a.plan.duration
        };
        if !done {
            a.draw(host, vm.client, font, elapsed)?;
            return Ok(false);
        }
        let (g, event) = self.wait.take().unwrap();
        vm.task_write(&event, &a.plan.writes)?;
        if a.plan.hold {
            a.plan.blocking = false;
            a.plan.control = None;
            a.draw(host, vm.client, font, a.plan.duration)?;
        } else {
            self.remove(g, host, vm.client)?;
        }
        vm.complete(event)?;
        Ok(true)
    }
    pub(super) fn close(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        self.wait = None;
        self.portrait = None;
        if self.prompt.take().is_some() {
            let id = BASE + STRIDE * 85;
            submit(
                host,
                client,
                vec![
                    json!({"op":"remove","id":id}),
                    json!({"op":"remove","id":id+1}),
                ],
            )?;
        }
        for a in self.groups.values_mut() {
            a.release(host, client)?;
        }
        self.groups.clear();
        Ok(())
    }
}
