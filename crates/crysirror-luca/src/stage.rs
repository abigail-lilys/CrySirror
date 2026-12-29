// SPDX-License-Identifier: MPL-2.0
//! Owner side of Harmonia's staged 8 x 10 image table. The shared layer
//! service owns composition, interpolation and screen transitions.
mod arc;
mod curve;
mod effects;
mod noise;
mod plane;
mod prepare;
pub(crate) use prepare::{Bitmap, Preloads, localized_id, picture, read_cz};
mod quake;
mod repeat;
pub(crate) mod restore;
mod sequence;
mod shake;
mod slots;
mod storm;
use crate::{
    movie::MovieLayer,
    scene::Scene,
    vm::{Event, Operation, Scenario},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use crysirror_scene::layer::{Easing, MotionProperty as Property};
use prepare::Payload;
pub use prepare::{Pictures, Prepared};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use storm::Storm;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Address(u8);

impl Address {
    fn new(group: i8, index: i8) -> Result<Self> {
        ensure!(
            (0..8).contains(&group) && (0..10).contains(&index),
            "unsupported LUCA layer ({group},{index})"
        );
        Ok(Self((10 * group + index) as u8))
    }
    // Screen parents occupy separate IDs after the eighty picture slots.
    fn screen(index: u8) -> Self {
        Self(80 + index)
    }
    fn id(self) -> u32 {
        0x4c55_0000 + u32::from(self.0)
    }
    // The signed priority is below the group in the native sort key
    // (0x136897). Preserve the slot as the tie breaker.
    fn draw_order(self, priority: i16) -> [i32; 2] {
        let [group, slot] = self.order();
        [group.into(), i32::from(priority) * 10 + i32::from(slot)]
    }
    fn order(self) -> [u8; 2] {
        [self.0 / 10, self.0 % 10]
    }
}

const IMAGE_BUDGET: usize = 128 << 20;
const SOFT: u32 = 0x4c55_0670;

enum Resource {
    Soft(String, u16),
    Still(String, u16),
    Horror(String, u16),
    Sequence(sequence::Sequence),
    Movie { handle: MovieLayer, path: String },
    Solid([u8; 4], u16),
    Screen([u16; 4]),
    Storm(Storm),
    Noise(Box<noise::Noise>),
}

struct Picture {
    plane: u8,
    pivot: [f32; 2],
    update: bool,
    resource: Resource,
    rect: [f32; 4],
}
impl Picture {
    fn screen(plane: u8, clip: [u16; 4], x: f32, y: f32) -> Self {
        Self {
            plane,
            pivot: [960., 540.],
            update: false,
            resource: Resource::Screen(clip),
            rect: [x, y, 1920., 1080.],
        }
    }
    fn screen_child(&self) -> bool {
        self.plane != 0 && matches!(self.resource, Resource::Still(..))
    }
    fn put(&self, address: Address) -> Value {
        let paint = match &self.resource {
            Resource::Still(path, _)
            | Resource::Soft(path, _)
            | Resource::Horror(path, _)
            | Resource::Movie { path, .. } => {
                json!({"kind":"image","asset":path})
            }
            Resource::Storm(_) | Resource::Noise(_) | Resource::Sequence(_) => {
                json!({"kind":"solid","color":[0,0,0,0]})
            }
            Resource::Screen(clip) => {
                return json!({"op":"put","layer":{"id":address.id(),"rect":self.rect,"clip":clip,"paint":{"kind":"solid","color":[0,0,0,0]}}});
            }
            Resource::Solid(color, _) => json!({"kind":"solid","color":color}),
        };
        if self.update {
            return json!({"op":"set_paint","id":address.id(),"paint":paint});
        }
        json!({"op":"put","layer":{"id":address.id(),"order":address.order(),"rect":self.rect,"paint":paint,"transform":{"pivot_x":self.pivot[0],"pivot_y":self.pivot[1]}}})
    }
    fn put_soft(&self, address: Address, commands: &mut Vec<Value>) {
        let Resource::Soft(path, _) = &self.resource else {
            return;
        };
        // 0x353210 draws two copies at ±0.5 display pixels. The
        // parent doubles local displacements in this profile.
        for (id, x) in [(SOFT, -0.25), (SOFT + 1, 0.25)] {
            commands.push(
                json!({"op":"put","layer":{"id":id,"parent":address.id(),"order":address.order(),
                "rect":[x,0,self.rect[2],self.rect[3]],"opacity":100,
                "paint":{"kind":"image","asset":path}}}),
            );
        }
    }
    fn release(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        match self.resource {
            Resource::Still(path, _) | Resource::Soft(path, _) | Resource::Horror(path, _) => {
                Ok(host.release_image_resource(client, &path)?)
            }
            Resource::Movie { handle, .. } => handle.remove(host),
            Resource::Sequence(seq) => seq.release(host, client),
            Resource::Storm(storm) => storm.release(host, client),
            Resource::Solid(..) | Resource::Screen(_) | Resource::Noise(_) => Ok(()),
        }
    }
}

#[derive(Default)]
struct Change {
    // Immediate and timed values occupy distinct native fields. Both can be
    // set before the same DRAW (RVA 0x1EA6D0, applied at 0x109640).
    initial: Option<f32>,
    target: Option<(f32, u16, u16, bool)>,
    easing: Easing,
}

#[derive(Clone, Copy)]
struct Motion {
    target: f32,
    start_ms: u64,
    delay: u16,
    frames: u16,
    elapsed: u64,
    reset: bool,
}

enum Gate {
    Ready,
    Movie(Address, MovieLayer),
    Timer(u64),
    Animation,
}

pub struct Stage {
    session: Arc<()>,
    client: ClientId,
    now: u64,
    pub(crate) fast_forward: bool,
    quake: Option<quake::Quake>,
    caption_quake: Option<quake::Quake>,
    zoom: Option<quake::Zoom>,
    queued_quake: Option<quake::Quake>,
    soft_filter: bool,
    effects: effects::Effects,
    curves: BTreeMap<u8, String>,
    arcs: BTreeMap<Address, arc::ArcMotion>,
    queued_arcs: BTreeMap<Address, arc::ArcMotion>,
    shakes: BTreeMap<Address, shake::Active>,
    queued_shakes: BTreeMap<Address, shake::Shake>,
    blinds: Option<String>,
    wipe: Option<String>,
    live: BTreeMap<Address, Picture>,
    // None is a queued INIT. Old pictures remain resident until DRAW.
    changes: BTreeMap<Address, Option<Picture>>,
    secondary: BTreeMap<Address, [f32; 2]>,
    tracks: BTreeMap<(Address, Property), Change>,
    motions: BTreeMap<(Address, Property), Motion>,
    pending: Option<(Event, Gate)>,
}

// 0x1A8B30 converts logical coordinates to display pixels. UVWH
// already uses the physical extent of the loaded surface.
fn position(value: f32) -> f32 {
    (value * 1.5).trunc()
}

fn millis(frames: u16) -> u64 {
    (u64::from(frames) * 1000).div_ceil(60)
}

impl Stage {
    pub fn new(vm: &Scenario) -> Self {
        Self {
            session: vm.session.clone(),
            client: vm.client,
            now: 0,
            fast_forward: false,
            quake: None,
            caption_quake: None,
            zoom: None,
            queued_quake: None,
            soft_filter: false,
            effects: Default::default(),
            curves: Default::default(),
            arcs: Default::default(),
            queued_arcs: Default::default(),
            shakes: Default::default(),
            queued_shakes: Default::default(),
            blinds: None,
            wipe: None,
            live: BTreeMap::new(),
            changes: BTreeMap::new(),
            secondary: BTreeMap::new(),
            tracks: BTreeMap::new(),
            motions: BTreeMap::new(),
            pending: None,
        }
    }

    fn send(&self, host: &mut dyn HostServices, layers: Vec<Value>) -> Result<()> {
        if !layers.is_empty() {
            host.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":layers}))?,
            )?;
        }
        Ok(())
    }

    pub(crate) fn attach_horror(&mut self) -> Result<()> {
        let picture = self
            .changes
            .get_mut(&Address::new(5, 0)?)
            .and_then(Option::as_mut)
            .context("missing LUCA flash task target")?;
        let Resource::Still(path, id) = &mut picture.resource else {
            bail!("unexpected LUCA flash target")
        };
        picture.resource = Resource::Horror(std::mem::take(path), *id);
        Ok(())
    }
    pub(crate) fn horror_live(&self) -> bool {
        self.live
            .get(&Address(50))
            .is_some_and(|p| matches!(p.resource, Resource::Horror(..)))
    }
    fn queue(
        &mut self,
        host: &mut dyn HostServices,
        address: Address,
        picture: Option<Picture>,
    ) -> Result<()> {
        let loading = picture.is_some();
        if let Some(Some(old)) = self.changes.insert(address, picture) {
            old.release(host, self.client)?;
        }
        self.secondary.remove(&address);
        self.effects.reset(address, loading);
        self.queued_arcs.remove(&address);
        self.queued_shakes.remove(&address);
        self.tracks.retain(|(a, _), _| *a != address);
        Ok(())
    }

    /// Supply the same monotonic simulation time used by the host. Poll even
    /// when another service holds the VM, so deferred motion keeps advancing.
    pub fn poll(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        now_ms: u64,
    ) -> Result<()> {
        ensure!(
            Arc::ptr_eq(&self.session, &vm.session),
            "foreign LUCA stage owner"
        );
        if let Some((event, _)) = &self.pending {
            ensure!(vm.owns(event), "stale LUCA stage owner");
        }
        self.advance(host, now_ms)?;
        let Some((_, gate)) = &self.pending else {
            return Ok(());
        };
        let movie = match gate {
            Gate::Movie(_, layer) => {
                let Some(path) = layer.surface(host)? else {
                    return Ok(());
                };
                Some(path.relative().to_owned())
            }
            Gate::Timer(end) if now_ms < *end => return Ok(()),
            Gate::Animation => {
                if !self.motions.is_empty()
                    || self.plane_active()
                    || self.effects.playing()
                    || self.shakes.values().any(|s| s.track.finite())
                    || !self.arcs.is_empty()
                {
                    return Ok(());
                }
                if self.transition_active(host)? {
                    return Ok(());
                }
                None
            }
            _ => None,
        };
        let (event, gate) = self.pending.take().unwrap();
        if let Gate::Movie(address, handle) = gate {
            let [w, h] = handle.display();
            self.queue(
                host,
                address,
                Some(Picture {
                    plane: 0,
                    update: false,
                    resource: Resource::Movie {
                        handle,
                        path: movie.context("missing LUCA movie path")?,
                    },
                    pivot: [w as f32 / 2., h as f32 / 2.],
                    rect: [0., 0., w as f32, h as f32],
                }),
            )?;
        }
        vm.complete(event)
    }

    fn publish_curve(
        &mut self,
        host: &mut dyn HostServices,
        id: u8,
        table: Arc<crysirror_core::image_processing::RgbaImage>,
    ) -> Result<()> {
        if let std::collections::btree_map::Entry::Vacant(slot) = self.curves.entry(id) {
            let upload =
                host.publish_image_resource(self.client, 0x4c55_2000 + u32::from(id), table)?;
            slot.insert(upload.path.relative().to_owned());
        }
        Ok(())
    }

    fn transition_active(&self, host: &mut dyn HostServices) -> Result<bool> {
        let transition: Option<crysirror_scene::layer::ActiveTransition> =
            serde_json::from_slice(&host.query_engine(self.client, EngineQuery::LayerTransition)?)?;
        Ok(transition.is_some())
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Admit one worker result. A foreign or expired receipt cannot change
    /// layer state. A synchronous command completes in this call.
    pub fn submit(
        &mut self,
        vm: &mut Scenario,
        host: &mut dyn HostServices,
        job: Prepared,
        now_ms: u64,
    ) -> Result<()> {
        ensure!(
            self.pending.is_none()
                && job.client == self.client
                && Arc::ptr_eq(&self.session, &vm.session)
                && vm.owns(&job.event),
            "unexpected LUCA stage completion"
        );
        self.advance(host, now_ms)?;
        // INIT restores slot defaults (0x193B70). An unconditional
        // update before DRAW takes those defaults, including placement.
        let payload = match job.payload {
            Payload::Update(bitmap, false)
                if matches!(self.changes.get(&bitmap.address), Some(None)) =>
            {
                Payload::Bitmaps(vec![bitmap])
            }
            payload => payload,
        };
        let gate =
            match payload {
                Payload::Secondary(address, xy) => {
                    if let Some(address) = address {
                        self.move_secondary(host, address, xy)?;
                    }
                    Gate::Ready
                }
                Payload::Sequence(address, plane, frames) => {
                    let seq = frames.publish(host, self.client, address)?;
                    self.queue(
                        host,
                        address,
                        Some(Picture {
                            plane,
                            update: false,
                            resource: Resource::Sequence(seq),
                            pivot: [960., 540.],
                            rect: [0., 0., 1920., 1080.],
                        }),
                    )?;
                    Gate::Ready
                }
                Payload::SoftFilter => {
                    ensure!(!self.soft_filter, "duplicate LUCA SoftFilter request");
                    self.soft_filter = true;
                    Gate::Ready
                }
                Payload::Noise(noise::Request::Attach(address, mode)) => {
                    ensure!(
                        !self
                            .live
                            .values()
                            .chain(self.changes.values().flatten())
                            .any(|p| matches!(p.resource, Resource::Noise(_))),
                        "duplicate LUCA noise owner"
                    );
                    let picture = self
                        .changes
                        .get_mut(&address)
                        .and_then(Option::as_mut)
                        .context("missing LUCA noise target")?;
                    ensure!(
                        matches!(picture.resource, Resource::Solid([0, 0, 0, 0], 65005)),
                        "LUCA noise requires a transparent fill"
                    );
                    picture.resource = Resource::Noise(Box::new(noise::Noise::new(mode)?));
                    Gate::Ready
                }
                Payload::Noise(noise::Request::Density(mode)) => {
                    let (address, task) = self
                        .live
                        .iter_mut()
                        .find_map(|(&address, p)| match &mut p.resource {
                            Resource::Noise(task) => Some((address, task)),
                            _ => None,
                        })
                        .context("LUCA noise change without live owner")?;
                    let mut commands = Vec::new();
                    task.change(address, mode, self.now, &mut commands)?;
                    self.send(host, commands)?;
                    Gate::Ready
                }
                Payload::Storm(images) => {
                    let address = Address::new(0, 2)?;
                    let target = self
                        .changes
                        .get_mut(&address)
                        .and_then(Option::as_mut)
                        .context("missing LUCA SandStorm target")?;
                    ensure!(
                        matches!(target.resource, Resource::Solid([0, 0, 0, 0], 65005)),
                        "LUCA SandStorm requires staged transparent slot (0,2)"
                    );
                    target.resource = Resource::Storm(Storm::publish(host, self.client, images)?);
                    Gate::Ready
                }
                Payload::Update(bitmap, true) if !self.live.contains_key(&bitmap.address) => {
                    Gate::Ready
                }
                Payload::Update(bitmap, _) => {
                    let address = bitmap.address;
                    let existing = self
                        .live
                        .get(&address)
                        .context("LUCA update on empty layer")?;
                    ensure!(
                        !self.changes.contains_key(&address)
                            && matches!(existing.resource, Resource::Still(..)),
                        "unsupported LUCA update geometry"
                    );
                    let upload =
                        host.publish_image_resource(self.client, address.id(), bitmap.image)?;
                    self.changes.insert(
                        address,
                        Some(Picture {
                            plane: existing.plane,
                            update: true,
                            resource: Resource::Still(upload.path.relative().to_owned(), bitmap.id),
                            pivot: bitmap.pivot,
                            rect: bitmap.rect,
                        }),
                    );
                    Gate::Ready
                }
                Payload::Bitmaps(images) => {
                    let mut group = Vec::new();
                    for bitmap in images {
                        let address = bitmap.address;
                        match host.publish_image_resource(self.client, address.id(), bitmap.image) {
                            Ok(upload) => group.push((
                                address,
                                Picture {
                                    plane: bitmap.plane,
                                    update: false,
                                    resource: Resource::Still(
                                        upload.path.relative().to_owned(),
                                        bitmap.id,
                                    ),
                                    pivot: bitmap.pivot,
                                    rect: bitmap.rect,
                                },
                            )),
                            Err(error) => {
                                for (_, picture) in group {
                                    picture.release(host, self.client)?;
                                }
                                return Err(error.into());
                            }
                        }
                    }
                    for (address, picture) in group {
                        self.queue(host, address, Some(picture))?;
                    }
                    Gate::Ready
                }
                Payload::VerticalDrift(a) => {
                    // 0x2DAC60 runs after DRAW on top of the live horizontal pan.
                    ensure!(
                        !self.changes.contains_key(&a)
                            && self
                                .live
                                .get(&a)
                                .is_some_and(|p| matches!(p.resource, Resource::Still(..)))
                            && self.motions.keys().all(|(addr, prop)| *addr != a
                                || matches!(prop, Property::X | Property::Y)),
                        "unsupported LUCA vertical drift target"
                    );
                    let layer: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
                        &host.query_engine(self.client, EngineQuery::Layer(a.id()))?,
                    )?;
                    self.effects.vertical(a, now_ms, layer.transform)?;
                    Gate::Ready
                }
                Payload::Rotation(a, frames, degrees) => {
                    // 0x196220 stores the reduced angle for subsequent script
                    // reads, but sends the full turn to 0x1ED460 and 0x109640.
                    let frames = if self.fast_forward { 0 } else { frames };
                    self.track(
                        a,
                        Property::RotationZ,
                        f32::from(degrees).to_radians(),
                        frames,
                        0,
                        false,
                    );
                    Gate::Ready
                }
                Payload::Plane(address, op) => {
                    let index = address.0 - 80;
                    if let plane::Control::Size([w, h]) = op {
                        let [w, h] = [w, h].map(|v| position(f32::from(v)) as u16);
                        let mut pic = Picture::screen(index, [0, 0, w, h], 0., 0.);
                        pic.rect = [0., 0., f32::from(w), f32::from(h)];
                        self.queue(host, address, Some(pic))?;
                    } else if !self
                        .changes
                        .get(&address)
                        .map_or_else(|| self.live.contains_key(&address), Option::is_some)
                    {
                        self.queue(
                            host,
                            address,
                            Some(Picture::screen(index, [0, 0, 1920, 1080], 0., 0.)),
                        )?;
                    }
                    self.effects.plane_control(address, op)?;
                    Gate::Ready
                }
                Payload::Scissor(address, clip) => {
                    self.queue(
                        host,
                        address,
                        Some(Picture::screen(address.0 - 80, clip, 0., 0.)),
                    )?;
                    Gate::Ready
                }
                Payload::Solid(address, color, id) => {
                    self.queue(
                        host,
                        address,
                        Some(Picture {
                            plane: 0,
                            update: false,
                            resource: Resource::Solid(color, id),
                            pivot: [960., 540.],
                            rect: [0., 0., 1920., 1080.],
                        }),
                    )?;
                    Gate::Ready
                }
                Payload::Movie(address, source) => {
                    // The live generation, a staged replacement and a load in
                    // flight can coexist. No VM pointer crosses into the worker.
                    let mut free = None;
                    for base in [128, 208, 288] {
                        let id = base + u32::from(address.0);
                        match host.media_info(self.client, id) {
                            Err(crysirror_core::Error::NotFound) => {
                                free = Some(id);
                                break;
                            }
                            Ok(_) => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                    Gate::Movie(
                        address,
                        source.play(host, free.context("no LUCA movie handle")?)?,
                    )
                }
                Payload::Arc(motion) => {
                    let a = motion.address;
                    ensure!(
                        self.live.contains_key(&a)
                            && !self.arcs.contains_key(&a)
                            && !self.queued_arcs.contains_key(&a),
                        "LUCA ARC without idle target"
                    );
                    self.queued_arcs.insert(a, motion);
                    Gate::Ready
                }
                Payload::Crop(a, height) => {
                    let picture = self
                        .changes
                        .get_mut(&a)
                        .and_then(Option::as_mut)
                        .context("LUCA UVWH requires a staged fill")?;
                    ensure!(
                        matches!(picture.resource, Resource::Solid(..)),
                        "unsupported LUCA textured UVWH"
                    );
                    picture.rect[3] = f32::from(height);
                    Gate::Ready
                }
                Payload::Shake(op, args) => {
                    let (a, track) = shake::Shake::parse(op, &args, vm)?;
                    if vm.lb_en() && a.0 >= 80 {
                        // A Win32 screen addresses the complete layer group.
                        // Apply the same list to each present child.
                        for i in 0..10 {
                            let target = Address(10 * (a.0 - 80) + i);
                            if self
                                .changes
                                .get(&target)
                                .map_or_else(|| self.live.contains_key(&target), Option::is_some)
                            {
                                self.queued_shakes.insert(target, track.clone());
                            }
                        }
                    } else {
                        self.queued_shakes.insert(a, track);
                    }
                    Gate::Ready
                }
                Payload::SkipMove(a) => {
                    self.skip_move(host, a)?;
                    Gate::Ready
                }
                Payload::SplineEnd(a, id) => {
                    self.spline_end(host, a, vm.tables.spline_end(id)?)?;
                    Gate::Ready
                }
                Payload::Swap(a, b) => {
                    self.swap(host, a, b)?;
                    Gate::Ready
                }
                Payload::ClearDelay(a) => {
                    ensure!(
                        self.changes.get(&a).is_some_and(Option::is_some)
                            && !self
                                .tracks
                                .iter()
                                .any(|((t, _), c)| *t == a && c.target.is_some()),
                        "LUCA DELAY reset requires a fresh slot"
                    );
                    Gate::Ready
                }
                Payload::Curve(a, id, table) => {
                    if let Some(table) = table {
                        self.publish_curve(host, id, table)?;
                    }
                    self.effects.stage(effects::Effect::Curve(a, id), vm)?;
                    Gate::Ready
                }
                Payload::Display(group, index, visible) => {
                    // 0x198930 updates occupied slots only on a group broadcast.
                    for i in 0..10 {
                        if (0..10).contains(&index) && i != index {
                            continue;
                        }
                        let a = Address::new(group, i)?;
                        if self
                            .changes
                            .get(&a)
                            .map_or_else(|| self.live.contains_key(&a), Option::is_some)
                        {
                            self.effects
                                .stage(effects::Effect::Display(a, visible), vm)?;
                        }
                    }
                    Gate::Ready
                }
                Payload::Effect(effect) => {
                    self.effects.stage(effect, vm)?;
                    Gate::Ready
                }
                Payload::Zoom(zoom) => {
                    if !self.fast_forward {
                        self.start_zoom(host, zoom)?;
                    }
                    Gate::Ready
                }
                Payload::SgQuake(target, quake) => {
                    self.start_sg(host, target, quake)?;
                    Gate::Ready
                }
                Payload::Quake(quake) => {
                    if quake.plane != 1 {
                        ensure!(
                            self.queued_quake.is_none()
                                && (quake.plane == 0 || self.zoom.is_none()),
                            "overlapping LUCA screen QUAKE"
                        );
                        self.queued_quake = Some(quake);
                    } else {
                        let queued = self
                            .queued_quake
                            .as_mut()
                            .context("independent LUCA plane 1 QUAKE")?;
                        ensure!(
                            queued.plane == 0
                                && !queued.paired
                                && queued.same_motion(&quake)
                                && self.zoom.is_none(),
                            "unsupported LUCA paired QUAKE"
                        );
                        queued.paired = true;
                    }
                    Gate::Ready
                }
                Payload::Stop(-1, 0) => {
                    self.end_quake(host)?;
                    Gate::Ready
                }
                Payload::Stop(group, index) => {
                    let target = Address::new(group, index)?;
                    ensure!(
                        !self
                            .motions
                            .keys()
                            .chain(self.tracks.keys())
                            .any(|(a, _)| *a == target),
                        "unsupported LUCA STOP on moving picture"
                    );
                    Gate::Ready
                }
                Payload::Wipe(frames, mask) => {
                    // 0x1EB1E0 installs a single current rule. Two WIPEs can
                    // arrive without an intervening WAIT during fast-forward.
                    if self.wipe.is_some() {
                        if self.transition_active(host)? {
                            self.send(host, vec![json!({"op":"end_transition"})])?;
                        }
                        self.release_wipe(host)?;
                    }
                    let upload = host.publish_image_resource(self.client, 0x4c55_0401, mask)?;
                    let asset = upload.path.relative().to_owned();
                    // maskRev1 at 0x63F640 gives the old image opacity
                    // clamp(3*(1-progress)-2*level). The shared edge width
                    // is in 8-bit levels, so round 255/2 to 128.
                    let effect = json!({"kind":"mask","asset":asset,"fade":0,"vague":128});
                    self.wipe = Some(asset);
                    self.draw(host, frames, Some(effect))?;
                    Gate::Ready
                }
                Payload::Blinds(frames, mask) => {
                    // Keep a single generation for all default-pitch blinds in this session.
                    if self.blinds.is_none() && frames > 0 {
                        let upload = host.publish_image_resource(self.client, 0x4c55_0400, mask)?;
                        self.blinds = Some(upload.path.relative().to_owned());
                    }
                    let effect = json!({"kind":"mask","asset":self.blinds,"fade":0});
                    self.draw(host, frames, Some(effect))?;
                    Gate::Ready
                }
                Payload::Command(command) => {
                    self.command(host, command, vm.lb_en())?;
                    Gate::Ready
                }
                Payload::Wait(frames) => {
                    ensure!(frames >= -1, "unsupported LUCA wait {frames}");
                    self.flush(host)?;
                    if frames < 0 {
                        Gate::Animation
                    } else {
                        Gate::Timer(now_ms.saturating_add(millis(frames as u16)))
                    }
                }
            };
        self.pending = Some((job.event, gate));
        self.poll(vm, host, now_ms)
    }

    fn command(&mut self, host: &mut dyn HostServices, command: Scene, lb_en: bool) -> Result<()> {
        match command {
            // 0x48E320 allows a negative group to initialize screen zero.
            Scene::Init {
                group: -1,
                index: 0,
            } if lb_en => self.queue(host, Address::screen(0), None)?,
            Scene::Init {
                group: -1,
                index: index @ 1..=3,
            } => self.queue(host, Address::screen(index as u8), None)?,
            Scene::Init { group, index: -1 } => {
                for index in 0..10 {
                    self.queue(host, Address::new(group, index)?, None)?;
                }
            }
            Scene::Init { group, index } => self.queue(host, Address::new(group, index)?, None)?,
            Scene::Fade {
                group,
                index,
                opacity,
                frames,
                flags,
                delay,
                reset,
            } => {
                ensure!(
                    matches!(flags, [0 | 1, 0])
                        && delay >= 0
                        && (!reset || frames > 0 && opacity == 0),
                    "unsupported LUCA FADE mode"
                );
                let address = Address::new(group, index)?;
                self.track(
                    address,
                    Property::Opacity,
                    f32::from(opacity),
                    frames,
                    delay as u16,
                    reset,
                );
            }
            Scene::Move {
                group,
                index,
                axis: 0,
                mode: mode @ (0 | 2 | 10),
                frames,
                position: [x, y],
            } => {
                let address = match (group, index) {
                    (-1, 1..=3) => Address::screen(index as u8),
                    _ => Address::new(group, index)?,
                };
                let picture = self
                    .changes
                    .get(&address)
                    .map_or_else(|| self.live.get(&address), Option::as_ref)
                    .context("LUCA MOVE on empty layer")?;
                let [px, py] = picture.pivot;
                ensure!(
                    x.abs() < 32760. && y.abs() < 32760.,
                    "unsupported LUCA MOVE sentinel"
                );
                let duration = if self.fast_forward && mode < 10 {
                    0
                } else {
                    frames
                };
                for (property, value) in [
                    (Property::X, 960. - px + position(x)),
                    (Property::Y, 540. - py + position(y)),
                ] {
                    let track = self.track(address, property, value, duration, 0, false);
                    if duration > 0 {
                        track.easing = if mode == 2 {
                            Easing::EaseOut
                        } else {
                            Easing::Linear
                        };
                    }
                }
            }
            Scene::Move { axis, mode, .. } => {
                bail!("unsupported LUCA MOVE axis {axis} mode {mode}")
            }
            Scene::Scale {
                group,
                index,
                frames,
                scale: [x, y],
                force_duration,
                ease_out,
            } => {
                let frames = if self.fast_forward && !force_duration {
                    0
                } else {
                    frames
                };
                let address = Address::new(group, index)?;
                ensure!(
                    x > 0. && y > 0. && x <= 16. && y <= 16.,
                    "unsupported LUCA scale"
                );
                for (property, target) in [(Property::ScaleX, x), (Property::ScaleY, y)] {
                    let track = self.track(address, property, target, frames, 0, false);
                    if frames != 0 {
                        track.easing = if ease_out {
                            Easing::EaseOut
                        } else {
                            Easing::Linear
                        };
                    }
                }
            }
            Scene::Draw {
                frames,
                // 0x1E4CD0 case 28 draws the previous snapshot with
                // alpha 255*(1-progress) through 0x110440.
                effect: -1 | 28,
                option: 0,
            } => self.draw(host, frames, None)?,
            Scene::Draw { effect, option, .. } => {
                bail!("unsupported LUCA DRAW effect {effect} option {option}")
            }
        }
        Ok(())
    }

    fn track(
        &mut self,
        address: Address,
        property: Property,
        value: f32,
        frames: u16,
        delay: u16,
        reset: bool,
    ) -> &mut Change {
        let change = self.tracks.entry((address, property)).or_default();
        if frames == 0 {
            change.initial = Some(value);
        } else {
            change.target = Some((value, frames, delay, reset));
        }
        change
    }

    fn detach_children(&self, address: Address, commands: &mut Vec<Value>) {
        match self.live.get(&address).map(|p| &p.resource) {
            Some(Resource::Storm(_)) => Storm::remove(commands),
            Some(Resource::Noise(task)) => task.remove(commands),
            Some(Resource::Soft(..)) => {
                commands.extend([SOFT, SOFT + 1].map(|id| json!({"op":"remove","id":id})))
            }
            _ => {}
        }
    }

    // Both WAIT and MESSAGE commit deferred changes without an explicit DRAW.
    // 0x48E8A0 stores an independent offset. Mode and duration are read
    // but do not schedule a second pan. Resolve inherited axes at MOVE2.
    fn move_secondary(
        &mut self,
        host: &mut dyn HostServices,
        a: Address,
        xy: [i16; 2],
    ) -> Result<()> {
        let picture = self
            .changes
            .get(&a)
            .map_or_else(|| self.live.get(&a), Option::as_ref);
        let Some(picture) = picture else {
            return Ok(());
        };
        let pending = self
            .changes
            .get(&a)
            .is_some_and(|p| p.as_ref().is_some_and(|p| !p.update));
        let layer = if pending {
            None
        } else {
            Some(serde_json::from_slice::<crysirror_scene::layer::LayerSpec>(
                &host.query_engine(self.client, EngineQuery::Layer(a.id()))?,
            )?)
        };
        let mut offset = [0.; 2];
        for (axis, property) in [Property::X, Property::Y].into_iter().enumerate() {
            let coordinate = if xy[axis] == i16::MIN {
                let value = self
                    .tracks
                    .get(&(a, property))
                    .and_then(|c| c.target.map(|v| v.0).or(c.initial))
                    .or_else(|| {
                        self.motions
                            .get(&(a, property))
                            .filter(|_| !pending)
                            .map(|m| m.target)
                    })
                    .unwrap_or_else(|| layer.as_ref().map_or(picture.rect[axis], |l| l.rect[axis]));
                let centered = (value + picture.pivot[axis] - [960., 540.][axis]) / 1.5;
                centered.round()
                    + if a.order()[0] == 1 {
                        [640., 720.][axis]
                    } else {
                        0.
                    }
            } else {
                f32::from(xy[axis])
            };
            offset[axis] = position(coordinate);
        }
        if let Some(layer) = layer {
            self.send(
                host,
                vec![Self::secondary_transform(a, layer.transform, offset)],
            )?;
        } else {
            self.secondary.insert(a, offset);
        }
        Ok(())
    }
    fn secondary_transform(
        a: Address,
        mut transform: crysirror_scene::layer::SpriteTransform,
        [x, y]: [f32; 2],
    ) -> Value {
        let pose = transform.pose_offset.get_or_insert_with(Default::default);
        pose.translation[0] = x;
        pose.translation[1] = y;
        json!({"op":"set_transform","id":a.id(),"transform":transform})
    }

    pub(crate) fn flush(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.soft_filter
            || !self.queued_arcs.is_empty()
            || !self.queued_shakes.is_empty()
            || self.effects.dirty()
            || self.queued_quake.is_some()
            || !self.changes.is_empty()
            || !self.tracks.is_empty()
        {
            self.draw(host, 0, None)?;
        }
        Ok(())
    }

    fn draw(
        &mut self,
        host: &mut dyn HostServices,
        frames: u16,
        effect: Option<Value>,
    ) -> Result<()> {
        let mut commands = Vec::new();
        if self.soft_filter {
            // 0x353180 selects the horizontal pass before staging IMAGELOAD.
            let bg = Address(0);
            let Some(Some(pic)) = self.changes.get_mut(&bg) else {
                bail!("missing LUCA SoftFilter picture")
            };
            let Resource::Still(path, id) = &mut pic.resource else {
                bail!("unexpected LUCA SoftFilter target")
            };
            ensure!(
                !pic.update
                    && pic.plane == 0
                    && [Property::ScaleX, Property::ScaleY].iter().all(|p| self
                        .tracks
                        .get(&(bg, *p))
                        .is_some_and(|m| m.initial == Some(2.) && m.target.is_none())),
                "unsupported LUCA SoftFilter geometry"
            );
            pic.resource = Resource::Soft(std::mem::take(path), *id);
            self.soft_filter = false;
        }
        if self.queued_quake.is_some() && !self.plane_active() {
            self.attach_plane(&mut commands);
        }
        if let Some(quake) = &mut self.queued_quake {
            quake.begin(self.now);
            for (&a, p) in &self.live {
                if p.screen_child() {
                    continue;
                }
                let before = self
                    .quake
                    .as_ref()
                    .map_or(p.plane == 0, |q| q.affects(p.plane));
                if quake.affects(p.plane) != before {
                    commands.push(quake::parent(a, quake.affects(p.plane)));
                }
            }
        }
        let mut motions = self.motions.clone();
        // The host validates SetParent at the point of the command.
        // Create screen parents first and retire them after their children.
        let screen_load = |(_, p): &(&Address, &Option<Picture>)| {
            p.as_ref()
                .is_some_and(|p| matches!(p.resource, Resource::Screen(_)))
        };
        for (&address, change) in self
            .changes
            .iter()
            .filter(screen_load)
            .chain(self.changes.iter().filter(|e| !screen_load(e)))
        {
            if !change.as_ref().is_some_and(|p| p.update) {
                motions.retain(|(a, _), _| *a != address);
            }
            self.detach_children(address, &mut commands);
            if let Some(picture) = change {
                if picture.update {
                    let old = self
                        .live
                        .get(&address)
                        .context("missing LUCA update target")?;
                    if old.pivot != picture.pivot || old.rect[2..] != picture.rect[2..] {
                        // The new CZ can crop a different part of a differently
                        // sized canvas. Re-anchor at DRAW using the live position.
                        ensure!(
                            ![Property::X, Property::Y]
                                .iter()
                                .any(|p| motions.contains_key(&(address, *p))),
                            "LUCA geometry change during active pan"
                        );
                        let id = address.id();
                        let layer: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
                            &host.query_engine(self.client, EngineQuery::Layer(id))?,
                        )?;
                        let mut rect = picture.rect;
                        for axis in 0..2 {
                            rect[axis] = layer.rect[axis] + old.pivot[axis] - picture.pivot[axis];
                        }
                        let mut transform = layer.transform;
                        [transform.pivot_x, transform.pivot_y] = picture.pivot;
                        commands.push(json!({"op":"set_rect","id":id,"rect":rect}));
                        commands.push(json!({"op":"set_transform","id":id,"transform":transform}));
                    }
                }
                commands.push(picture.put(address));
                if picture.screen_child() {
                    let parent = Address::screen(picture.plane);
                    ensure!(
                        self.changes
                            .get(&parent)
                            .map_or_else(|| self.live.contains_key(&parent), Option::is_some),
                        "LUCA still without screen {}",
                        picture.plane
                    );
                    commands
                        .push(json!({"op":"set_parent","id":address.id(),"parent":parent.id()}));
                    continue;
                }
                let follows = self
                    .queued_quake
                    .as_ref()
                    .or(self.quake.as_ref())
                    .map_or(self.zoom.is_some() && picture.plane == 0, |q| {
                        q.affects(picture.plane)
                    });
                if !picture.update && follows {
                    commands.push(quake::parent(address, true));
                }
                if let Resource::Sequence(seq) = &picture.resource {
                    seq.present(address, &mut commands);
                }
                if let Some(&offset) = self.secondary.get(&address) {
                    let transform = crysirror_scene::layer::SpriteTransform {
                        pivot_x: picture.pivot[0],
                        pivot_y: picture.pivot[1],
                        ..Default::default()
                    };
                    commands.push(Self::secondary_transform(address, transform, offset));
                }
                picture.put_soft(address, &mut commands);
                if let Resource::Storm(storm) = &picture.resource {
                    storm.put(address, &mut commands);
                }
            } else if self.live.contains_key(&address) {
                commands.push(json!({"op":"remove","id":address.id()}));
            }
        }
        for (&address, picture) in &mut self.changes {
            if let Some(Picture {
                resource: Resource::Noise(task),
                ..
            }) = picture
            {
                task.begin(address, self.now, &mut commands)?;
            }
        }
        for (&(address, property), change) in &self.tracks {
            let exists = self
                .changes
                .get(&address)
                .map_or_else(|| self.live.contains_key(&address), Option::is_some);
            // 0x1EA6D0 can set zero alpha on a vacant native slot.
            // It has no pixels or timer, and INIT resets it before reuse.
            if !exists
                && property == Property::Opacity
                && change.initial == Some(0.)
                && change.target.is_none()
            {
                continue;
            }
            ensure!(
                exists,
                "LUCA {property:?} on empty layer {:?}",
                address.order()
            );
            let id = address.id();
            motions.remove(&(address, property));
            if let Some(initial) = change.initial {
                commands.push(json!({"op":"begin_motion","id":id,"track":{"property":property,"to":initial,"duration":0,"external":true}}));
            }
            if let Some((target, duration, delay, reset)) = change.target {
                commands.push(json!({"op":"begin_motion","id":id,"track":{"property":property,"to":target,"duration":duration,"external":true,"easing":change.easing}}));
                motions.insert(
                    (address, property),
                    Motion {
                        target,
                        start_ms: self.now,
                        delay,
                        frames: duration,
                        elapsed: 0,
                        reset,
                    },
                );
            }
        }
        let mut arcs = self.arcs.clone();
        for (a, picture) in &self.changes {
            if !picture.as_ref().is_some_and(|p| p.update) {
                arcs.remove(a);
            }
        }
        for (&a, motion) in &self.queued_arcs {
            let mut arc = motion.clone();
            arc.begin(self.now, self.client, host)?;
            arcs.insert(a, arc);
        }
        for (a, arc) in &mut arcs {
            if let Some(change) = self.changes.get(a) {
                let next = change
                    .as_ref()
                    .filter(|p| p.update)
                    .context("LUCA ARC target replaced")?;
                arc.reanchor(self.live.get(a).context("missing LUCA ARC base")?, next);
            }
            ensure!(
                ![Property::X, Property::Y]
                        .iter()
                        .any(|p| motions.contains_key(&(*a, *p))
                            || self.tracks.contains_key(&(*a, *p))),
                "LUCA ARC overlaps another geometry change"
            );
        }
        let mut effects = self.effects.clone();
        effects.draw(self, &mut commands)?;
        let mut shakes = self.shakes.clone();
        for (&a, p) in &self.changes {
            if !p.as_ref().is_some_and(|p| p.update) {
                shakes.remove(&a);
            }
        }
        for (&a, track) in &self.queued_shakes {
            let rect = match self.changes.get(&a) {
                Some(Some(p)) if !p.update => p.rect,
                None if self.live.contains_key(&a) => {
                    if let Some(old) = shakes.get(&a) {
                        old.rect
                    } else {
                        let layer: crysirror_scene::layer::LayerSpec = serde_json::from_slice(
                            &host.query_engine(self.client, EngineQuery::Layer(a.id()))?,
                        )?;
                        layer.rect
                    }
                }
                _ => bail!("LUCA shake on absent or updated slot"),
            };
            let active = shake::Active {
                track: track.clone(),
                rect,
                start: self.now,
            };
            active.advance(a, self.now, false, &mut commands)?;
            shakes.insert(a, active);
        }
        for a in shakes.keys() {
            ensure!(
                !arcs.contains_key(a)
                    && effects.cycle(*a).is_none()
                    && ![Property::X, Property::Y]
                        .iter()
                        .any(|&p| motions.contains_key(&(*a, p))
                            || self.tracks.contains_key(&(*a, p))),
                "LUCA shake overlaps movement"
            );
        }
        if frames > 0 {
            let effect = effect.unwrap_or_else(|| json!({"kind":"crossfade"}));
            commands.push(json!({"op":"transition","transition":{"effect":effect,"duration_ms":millis(frames)}}));
        }
        self.send(host, commands)?;
        if let Some(quake) = self.queued_quake.take() {
            self.quake = Some(quake);
        }
        self.arcs = arcs;
        self.queued_arcs.clear();
        self.queued_shakes.clear();
        self.shakes = shakes;
        self.effects = effects;
        self.motions = motions;
        self.secondary.clear();
        self.tracks.clear();
        let mut retired = Vec::new();
        for (address, change) in std::mem::take(&mut self.changes) {
            if let Some(old) = self.live.remove(&address) {
                retired.push(old);
            }
            if let Some(mut next) = change {
                if let Resource::Sequence(seq) = &mut next.resource {
                    seq.start = self.now;
                }
                self.live.insert(address, next);
            }
        }
        for old in retired {
            old.release(host, self.client)?;
        }
        Ok(())
    }

    pub(crate) fn advance(&mut self, host: &mut dyn HostServices, now_ms: u64) -> Result<()> {
        ensure!(now_ms >= self.now, "LUCA stage clock moved backwards");
        if self.wipe.is_some() && !self.transition_active(host)? {
            self.release_wipe(host)?;
        }
        if now_ms == self.now {
            return Ok(());
        }
        let mut commands = Vec::new();
        self.sample_plane(host, now_ms, &mut commands)?;
        let mut jitter = None;
        let mut retired = Vec::new();
        for (&a, picture) in &mut self.live {
            if let Resource::Noise(task) = &mut picture.resource {
                jitter = task.advance(a, now_ms, &mut commands)?;
            }
            if let Resource::Sequence(seq) = &mut picture.resource
                && seq.advance(a, self.now, now_ms, self.fast_forward, &mut commands)?
            {
                retired.push(a);
            }
        }
        if let Some(offset) = jitter
            && let Some(overlay) = self.live.get(&Address(1))
        {
            let mut rect = overlay.rect;
            rect[1] += offset;
            commands.push(json!({"op":"set_rect","id":Address(1).id(),"rect":rect}));
        }
        self.effects
            .advance(now_ms, self.fast_forward, &mut commands)?;
        let mut finished_shakes = Vec::new();
        for (&a, active) in &self.shakes {
            if !active.advance(a, now_ms, self.fast_forward, &mut commands)? {
                finished_shakes.push(a);
            }
        }
        let mut ended = Vec::new();
        for (&a, arc) in &self.arcs {
            if arc.sample(now_ms, &mut commands)? {
                ended.push(a);
            }
        }
        let mut next = self.motions.clone();
        for (&(address, property), motion) in &mut next {
            let ticks = (now_ms - motion.start_ms).saturating_mul(60) / 1000;
            let elapsed = ticks
                .saturating_sub(u64::from(motion.delay))
                .min(u64::from(motion.frames));
            if elapsed > motion.elapsed {
                commands.push(json!({"op":"set_motion_elapsed","id":address.id(),"property":property,"elapsed":elapsed}));
                motion.elapsed = elapsed;
                if motion.reset
                    && elapsed == u64::from(motion.frames)
                    && !retired.contains(&address)
                {
                    retired.push(address);
                }
            }
        }
        for address in &retired {
            self.detach_children(*address, &mut commands);
        }
        self.effects.detach_masks(self, &retired, &mut commands)?;
        commands.extend(retired.iter().map(|a| json!({"op":"remove","id":a.id()})));
        self.send(host, commands)?;
        next.retain(|(a, _), m| !retired.contains(a) && m.elapsed < u64::from(m.frames));
        for a in ended {
            self.arcs.remove(&a);
        }
        for a in finished_shakes {
            self.shakes.remove(&a);
        }
        self.motions = next;
        self.now = now_ms;
        for address in retired {
            self.arcs.remove(&address);
            self.shakes.remove(&address);
            self.effects.reset(address, false);
            self.effects.retire(address);
            if let Some(old) = self.live.remove(&address) {
                old.release(host, self.client)?;
            }
        }
        Ok(())
    }

    fn release_wipe(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if let Some(path) = &self.wipe {
            host.release_image_resource(self.client, path)?;
            self.wipe = None;
        }
        Ok(())
    }

    /// Cancel outstanding movie work, detach layers, then retire resources.
    /// The owner discards the matching scenario on shutdown.
    pub fn close(mut self, host: &mut dyn HostServices) -> Result<()> {
        self.end_quake(host)?;
        let mut commands = Vec::new();
        self.effects.close(&mut commands);
        for &address in self.live.keys() {
            self.detach_children(address, &mut commands);
            commands.push(json!({"op":"remove","id":address.id()}));
        }
        if self.transition_active(host)? {
            commands.push(json!({"op":"end_transition"}));
        }
        self.send(host, commands)?;
        self.release_wipe(host)?;
        for path in self.curves.into_values() {
            host.release_image_resource(self.client, &path)?;
        }
        if let Some(path) = self.blinds.take() {
            host.release_image_resource(self.client, &path)?;
        }
        if let Some((_, Gate::Movie(_, layer))) = self.pending.take() {
            layer.remove(host)?;
        }
        for picture in self
            .live
            .into_values()
            .chain(self.changes.into_values().flatten())
        {
            picture.release(host, self.client)?;
        }
        Ok(())
    }
}
