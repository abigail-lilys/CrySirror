// SPDX-License-Identifier: MPL-2.0
//! Presentation cases 58, 64–66. Commit effect parameters with the same
//! image batch as the corresponding DRAW, including a zero-duration flush.
use super::*;
use crysirror_scene::{animation::sample_integer_line, layer::filters::LumaTone};

const BACKDROP: u32 = 0x4c55_0600;

// At 0x1976B0 these three values are stored as binary16. Preserve the
// original bit patterns across a load, even when a color overlay hides them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Gain([u16; 3]);

impl Gain {
    pub(super) const UNIT: Self = Self([0x3c00; 3]);

    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() == 6, "invalid LUCA tone size");
        let gain = Self(std::array::from_fn(|i| {
            u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])
        }));
        ensure!(
            gain.channels()
                .into_iter()
                .all(|v| v.is_finite() && v >= 0.),
            "invalid LUCA tone gain"
        );
        Ok(gain)
    }

    fn channels(self) -> [f32; 3] {
        self.0.map(|bits| half::f16::from_bits(bits).to_f32())
    }

    pub(super) fn write(self, row: &mut [u8]) {
        for (out, v) in row[112..118].chunks_exact_mut(2).zip(self.0) {
            out.copy_from_slice(&v.to_le_bytes());
        }
    }
}

// Preserve the original binary16 values at +118 and +120. The renderer
// quantizes them separately (0x1EF570 and 0x1EF610).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Adjustments {
    pub saturation: u16,
    pub contrast: u16,
    pub negative: bool,
}
impl Default for Adjustments {
    fn default() -> Self {
        Self {
            saturation: 0x3c00,
            contrast: 0,
            negative: false,
        }
    }
}
impl Adjustments {
    pub(super) fn filter(self) -> Result<Value> {
        let sat = half::f16::from_bits(self.saturation).to_f32();
        let contrast = half::f16::from_bits(self.contrast).to_f32();
        ensure!(
            sat.is_finite() && sat <= 1. && contrast.is_finite() && contrast <= 0.,
            "unsupported LUCA enhanced saturation or contrast"
        );
        let mono = 1. - (sat * 128.).clamp(0., 128.).trunc() / 128.;
        let gray = 1. - (contrast * 127. + 128.).clamp(0., 128.).trunc() / 128.;
        Ok(json!({"invert":if self.negative {1.} else {0.},"mono":mono,
            "color_rate":gray,"color":[0.5,0.5,0.5]}))
    }
}

pub(super) enum Effect {
    Display(Address, bool),
    Scroll(Address, bool),
    Mask(Address, u8, bool),
    Spin(i8, i8, i16),
    Priority(Address, i16),
    Saturation(Address, u16),
    Contrast(Address, u16),
    Negative(Address, bool),
    Palette([u8; 9]),
    Curve(Address, u8),
    Tone(Address, Gain),
    Color(Address, [u8; 4]),
    Strength(Option<Address>, u8),
    Plane(u8, u8),
    Blend(Address, bool),
    Flash(Address, u32),
    Repeat(Address, repeat::Pattern),
}

impl Effect {
    pub(super) fn parse(op: u8, data: &[u8]) -> Result<Self> {
        Ok(match (op, data) {
            (0x60..=0x62, &[g, i, lo, hi]) => {
                let a = Address::new(g as i8, i as i8)?;
                let bits = u16::from_le_bytes([lo, hi]);
                match op {
                    0x60 => Self::Saturation(a, bits),
                    0x61 => Self::Contrast(a, bits),
                    _ => Self::Priority(a, bits as i16),
                }
            }
            (0x66, &[g, i, ref args @ ..]) if args.len() <= 1 => Self::Negative(
                Address::new(g as i8, i as i8)?,
                args.first().copied().unwrap_or(0) & 1 != 0,
            ),
            (0x65, &[g, i]) => Self::Color(Address::new(g as i8, i as i8)?, [0; 4]),
            (0x65, &[g, i, level, r, green, b]) => {
                Self::Color(Address::new(g as i8, i as i8)?, [r, green, b, level])
            }
            (0x58, &[g, i, ref tail @ ..]) if tail.len() <= 2 => {
                let index = tail.first().copied().unwrap_or(255);
                let enabled = tail.get(1).copied().unwrap_or_default();
                ensure!(
                    (index < 10 || index == 255)
                        && enabled <= 1
                        && (enabled == 0 || (index < 10 && index != i)),
                    "unsupported LUCA MASK parameters"
                );
                Self::Mask(Address::new(g as i8, i as i8)?, index & 15, enabled == 1)
            }
            (0x64, &[g, i]) | (0x64, &[g, i, 0]) => {
                Self::Scroll(Address::new(g as i8, i as i8)?, false)
            }
            (0x64, &[g, i, _]) => Self::Scroll(Address::new(g as i8, i as i8)?, true),
            (0x45, &[g, i, lo, hi]) if g < 8 && (i < 10 || i == 255) => {
                Self::Spin(g as i8, i as i8, i16::from_le_bytes([lo, hi]))
            }
            (0x44 | 0x46 | 0x51, data) => {
                let (a, pattern) = repeat::Pattern::native(op, data)?;
                Self::Repeat(a, pattern)
            }
            (0x43, data) => {
                let (a, pattern) = repeat::Pattern::movement(data)?;
                Self::Repeat(a, pattern)
            }
            (0x47, data) => {
                let (a, pattern) = repeat::Pattern::opacity(data)?;
                Self::Repeat(a, pattern)
            }
            (0x5c, &[g, i, 3, 0]) => {
                Self::Repeat(Address::new(g as i8, i as i8)?, repeat::Pattern::Drift)
            }
            (0x5b, bytes) if bytes.len() == 9 => Self::Palette(bytes.try_into()?),
            (0x5a, &[255, 0, amount]) => Self::Strength(None, amount),
            (0x5a, &[255, index @ 1..=3, amount]) => Self::Plane(index, amount),
            (0x5a, &[group, index, amount]) => {
                Self::Strength(Some(Address::new(group as i8, index as i8)?), amount)
            }
            (0x52, &[g, i, ref rgb @ ..]) => {
                Self::Tone(Address::new(g as i8, i as i8)?, Gain::parse(rgb)?)
            }
            (0x54, &[group, index, mode @ 0..=1]) => {
                Self::Blend(Address::new(group as i8, index as i8)?, mode == 1)
            }
            (0x5c, &[group, index, 1, 0, a, b, c, d, 1]) => {
                let rise = u32::from_le_bytes([a, b, c, d]);
                ensure!(rise <= i16::MAX as u32, "invalid LUCA flash rise");
                Self::Flash(
                    Address::new(group as i8, index as i8)?,
                    if rise == 0 { 3 } else { rise },
                )
            }
            _ => bail!("unsupported LUCA effect {op:#x} ({} bytes)", data.len()),
        })
    }
}

// 0x2DAD20 reads #8001 and #8002 in milliseconds, truncating to 60 Hz.
// Use the remaining duration on the falling side to truncate the result.
#[derive(Clone, Copy)]
struct Flash {
    rise: i64,
    fall_start: i64,
    end: i64,
    start_ms: u64,
}
impl Flash {
    fn new(vm: &Scenario, rise: u32) -> Result<Self> {
        let ticks = |id| -> Result<i64> {
            let value = vm.assigned(id).context("unassigned LUCA flash timing")?;
            ensure!(value >= 0, "negative LUCA flash timing");
            Ok(i64::from(value) * 60 / 1000)
        };
        let rise = i64::from(rise);
        let fall_start = rise + ticks(8002)?;
        let end = fall_start + ticks(8001)?;
        ensure!(end > fall_start, "zero LUCA flash decay");
        Ok(Self {
            rise,
            fall_start,
            end,
            start_ms: 0,
        })
    }
    fn opacity(&self, tick: i64) -> i64 {
        if tick < self.rise {
            sample_integer_line(tick, 0, 0, self.rise, 200)
        } else {
            sample_integer_line(self.end - tick, 0, 0, self.end - self.fall_start, 200)
        }
    }
}

#[derive(Default, Clone)]
pub(super) struct Effects {
    palette: Option<[u8; 9]>,
    screen: u8,
    screen_tints: BTreeMap<u8, u8>,
    slots: BTreeMap<Address, u8>,
    curves: BTreeMap<Address, u8>,
    gains: BTreeMap<Address, Gain>,
    pending_strength: BTreeMap<Address, u8>,
    colors: BTreeMap<Address, [u8; 4]>,
    pending_colors: BTreeMap<Address, [u8; 4]>,
    display: BTreeMap<Address, bool>,
    masks: BTreeMap<Address, (u8, bool)>,
    no_scroll: std::collections::BTreeSet<Address>,
    pub(super) planes: plane::Planes,
    pending_spin: BTreeMap<Address, i16>,
    spin: BTreeMap<Address, (u64, i16)>,
    priority: BTreeMap<Address, i16>,
    adjustments: BTreeMap<Address, Adjustments>,
    blends: BTreeMap<Address, bool>,
    flashes: BTreeMap<Address, Flash>,
    transient: std::collections::BTreeSet<Address>,
    queued: BTreeMap<Address, Flash>,
    pending: BTreeMap<Address, repeat::Pattern>,
    repeating: BTreeMap<Address, repeat::Repeat>,
    dirty: bool,
    visible: bool,
}

impl Effects {
    pub(super) fn vertical(
        &mut self,
        a: Address,
        now: u64,
        transform: crysirror_scene::layer::SpriteTransform,
    ) -> Result<()> {
        ensure!(
            !self.repeating.contains_key(&a) && transform.pose_offset.is_none(),
            "overlapping LUCA vertical drift"
        );
        self.repeating
            .insert(a, repeat::Repeat::vertical(now, transform));
        Ok(())
    }
    pub(super) fn can_save(&self) -> bool {
        self.planes.can_save()
            && self.spin.is_empty()
            && self.visible == (self.screen != 0)
            && !self.dirty
            && self.pending.is_empty()
    }
    pub(super) fn transient(&self, a: Address) -> bool {
        self.transient.contains(&a)
    }
    pub(super) fn cycle(&self, a: Address) -> Option<&repeat::Repeat> {
        self.repeating.get(&a)
    }
    pub(super) fn start_cycle(
        &mut self,
        a: Address,
        mut cycle: repeat::Repeat,
        now: u64,
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        cycle.advance(a, now, commands)?;
        self.repeating.insert(a, cycle);
        Ok(())
    }
    pub(super) fn dirty(&self) -> bool {
        self.dirty
    }
    pub(super) fn playing(&self) -> bool {
        self.planes.playing() || !self.flashes.is_empty()
    }
    pub(super) fn retire(&mut self, address: Address) {
        self.flashes.remove(&address);
        self.transient.remove(&address);
        self.repeating.remove(&address);
        self.spin.remove(&address);
    }
    pub(super) fn reset(&mut self, address: Address, loading: bool) {
        // COLORLEVEL can precede IMAGELOAD in the same DRAW batch.
        if address.0 > 80 && !loading {
            self.screen_tints.remove(&(address.0 - 80));
        }
        self.colors.remove(&address);
        if !loading {
            self.pending_colors.remove(&address);
            self.pending_strength.remove(&address);
        }
        self.slots.remove(&address);
        self.curves.remove(&address);
        self.gains.remove(&address);
        self.blends.remove(&address);
        self.display.remove(&address);
        self.planes.clear(address);
        self.pending_spin.remove(&address);
        self.masks.remove(&address);
        self.no_scroll.remove(&address);
        self.priority.remove(&address);
        self.adjustments.remove(&address);
        self.queued.remove(&address);
        self.pending.remove(&address);
    }
    pub(super) fn plane_control(&mut self, a: Address, op: plane::Control) -> Result<()> {
        self.planes.stage(a, op)?;
        self.dirty = true;
        Ok(())
    }
    pub(super) fn stage(&mut self, effect: Effect, vm: &Scenario) -> Result<()> {
        match effect {
            Effect::Mask(a, index, enabled) => {
                self.masks.insert(a, (index, enabled));
            }
            Effect::Scroll(a, enabled) => {
                if enabled {
                    self.no_scroll.remove(&a);
                } else {
                    self.no_scroll.insert(a);
                }
            }
            Effect::Spin(g, i, period) => {
                for n in 0..10 {
                    if i < 0 || i == n {
                        self.pending_spin.insert(Address::new(g, n)?, period);
                    }
                }
            }
            Effect::Display(a, visible) => {
                self.display.insert(a, visible);
            }
            Effect::Priority(a, priority) => {
                self.priority.insert(a, priority);
            }
            Effect::Saturation(a, bits) => self.adjustments.entry(a).or_default().saturation = bits,
            Effect::Contrast(a, bits) => self.adjustments.entry(a).or_default().contrast = bits,
            Effect::Negative(a, enabled) => {
                self.adjustments.entry(a).or_default().negative = enabled
            }
            Effect::Color(a, color) => {
                self.pending_colors.insert(a, color);
            }
            Effect::Curve(a, id) => {
                self.curves.insert(a, id);
            }
            Effect::Tone(a, gain) => {
                self.gains.insert(a, gain);
            }
            Effect::Palette(bytes) => self.palette = Some(bytes),
            Effect::Strength(None, amount) => self.screen = amount,
            Effect::Plane(index, amount) => {
                self.screen_tints.insert(index, amount);
            }
            Effect::Strength(Some(a), amount) => {
                self.pending_strength.insert(a, amount);
            }
            Effect::Blend(a, add) => {
                self.blends.insert(a, add);
            }
            Effect::Repeat(a, pattern) => {
                self.pending.insert(a, pattern);
            }
            Effect::Flash(a, rise) => {
                self.queued.insert(a, Flash::new(vm, rise)?);
            }
        }
        self.dirty = true;
        Ok(())
    }
    // Keep the original nine bytes for native saves. 0x263570 converts
    // the last two RGB triples as signed bytes before setting c9–c11.
    fn tone(&self) -> LumaTone {
        let [r, g, b, dr, dg, db, pr, pg, pb] = self.palette();
        let signed = |x: u8| f32::from(x as i8) / 255.;
        LumaTone {
            weights: [0.299, 0.587, 0.114],
            gain: [r, g, b].map(|x| f32::from(x) / 255.),
            offset: [dr, dg, db].map(signed),
            exponent: [pr, pg, pb].map(|x| 1. + signed(x)),
        }
    }
    pub(super) fn palette(&self) -> [u8; 9] {
        // FHD title setup at 0x2D4380 and reset at 0x17AA80.
        self.palette.unwrap_or([184, 200, 198, 64, 20, 6, 0, 0, 0])
    }
    pub(super) fn saved_screen(&self, host: &mut dyn HostServices, client: ClientId) -> Result<u8> {
        if self.screen != 0 {
            let layer: crysirror_scene::layer::LayerSpec =
                serde_json::from_slice(&host.query_engine(client, EngineQuery::Layer(BACKDROP))?)?;
            ensure!(
                layer.visible
                    && layer.opacity == 255
                    && layer.parent.is_none()
                    && matches!(
                        layer.paint,
                        crysirror_scene::layer::Paint::Backdrop {
                            history: false,
                            mip_canvas: None
                        }
                    )
                    && layer.filter == serde_json::from_value(self.filter(self.screen)?)?,
                "unexpected LUCA screen tone"
            );
        }
        Ok(self.screen)
    }
    pub(super) fn plane_tint(&self, plane: u8) -> u8 {
        self.screen_tints.get(&plane).copied().unwrap_or(0)
    }
    pub(super) fn adjustments(&self, a: Address) -> Adjustments {
        self.adjustments.get(&a).copied().unwrap_or_default()
    }
    pub(super) fn unfiltered(&self, address: Address) -> bool {
        !self.masks.contains_key(&address)
            && !self
                .masks
                .iter()
                .any(|(a, &(i, on))| on && a.0 / 10 == address.0 / 10 && i == address.0 % 10)
            && !self.adjustments.contains_key(&address)
            && !self.colors.contains_key(&address)
            && !self.slots.contains_key(&address)
            && !self.curves.contains_key(&address)
            && !self.gains.contains_key(&address)
    }
    pub(super) fn saved_tone(
        &self,
        stage: &Stage,
        a: Address,
        layer: &crysirror_scene::layer::LayerSpec,
    ) -> Result<(u8, u8, [u8; 4], Gain)> {
        let expected: Option<crysirror_scene::layer::LayerFilter> =
            serde_json::from_value(self.slot_filter(stage, a)?)?;
        ensure!(
            layer.filter == expected,
            "unexpected LUCA layer filter at {:?}",
            a.order()
        );
        // Plane strength belongs only to the screen row, including when
        // it currently overrides a nonzero child strength.
        Ok((
            self.slots.get(&a).copied().unwrap_or_default(),
            self.curves.get(&a).copied().unwrap_or_default(),
            self.colors.get(&a).copied().unwrap_or_default(),
            self.gains.get(&a).copied().unwrap_or(Gain::UNIT),
        ))
    }
    fn plane(stage: &Stage, a: Address) -> Option<u8> {
        let picture = stage
            .changes
            .get(&a)
            .map_or_else(|| stage.live.get(&a), Option::as_ref)?;
        picture.screen_child().then_some(picture.plane)
    }
    fn slot_filter(&self, stage: &Stage, a: Address) -> Result<Value> {
        let mut filter = self.color_filter(stage, a)?;
        if let Some(wave) = self.cycle(a).and_then(|c| c.raster_filter(stage.now)) {
            ensure!(
                filter.is_null() && !self.mask(a).1,
                "LUCA raster overlaps a slot filter"
            );
            return Ok(wave);
        }
        let (index, true) = self.mask(a) else {
            return Ok(filter);
        };
        let source = Address::new((a.0 / 10) as i8, index as i8)?;
        let picture = |key| {
            stage
                .changes
                .get(&key)
                .map_or_else(|| stage.live.get(&key), Option::as_ref)
        };
        if let Some(mask) = picture(source) {
            let target = picture(a).context("vacant LUCA MASK destination")?;
            let Resource::Still(path, _) = &mask.resource else {
                bail!("LUCA MASK requires a still source")
            };
            ensure!(
                matches!(target.resource, Resource::Still(..))
                    && target.rect == mask.rect
                    && target.plane == mask.plane,
                "unsupported LUCA MASK geometry"
            );
            filter["mask"] = json!({"asset":path,"channel":"alpha","preserve_source_alpha":true});
        }
        Ok(filter)
    }
    pub(super) fn mask(&self, a: Address) -> (u8, bool) {
        self.masks.get(&a).copied().unwrap_or((15, false))
    }
    fn color_filter(&self, stage: &Stage, a: Address) -> Result<Value> {
        // 0x10FAF0 starts with local SEPIA then overrides it only when
        // the attached screen has a nonzero amount.
        let inherited = Self::plane(stage, a).map_or(0, |plane| self.plane_tint(plane));
        let strength = if inherited != 0 {
            inherited
        } else {
            self.slots.get(&a).copied().unwrap_or(0)
        };
        let id = self.curves.get(&a).copied().unwrap_or(0);
        let gain = self.gains.get(&a).copied().unwrap_or(Gain::UNIT);
        let color = self.colors.get(&a).copied().unwrap_or_default();
        let adjustment = self.adjustments(a);
        if adjustment != Adjustments::default() {
            ensure!(
                strength == 0 && id == 0 && gain == Gain::UNIT && color == [0; 4],
                "overlapping LUCA layer color effects"
            );
            return adjustment.filter();
        }
        let mix = color.map(|v| f32::from(v) / 255.);
        // 0x1480D0 / 0x14D7C0 choose 4..7 for a packed color alone.
        // 0x267170 does not substitute a lookup shader for those modes.
        if strength == 0 && color != [0; 4] {
            return Ok(json!({"color_rate":mix[3],"color":&mix[..3]}));
        }
        if id == 0 && gain == Gain::UNIT && color == [0; 4] {
            return self.filter(strength);
        }
        // 0x120E50 builds a local byte table. While active, it takes
        // priority over the base PARTS texture at draw time.
        let curve = if id != 0 && gain == Gain::UNIT {
            Some(
                stage
                    .curves
                    .get(&id)
                    .context("missing LUCA curve texture")?
                    .as_str(),
            )
        } else {
            None
        };
        let program = self.tone().with_adjustments(
            f32::from(strength) / 255.,
            curve,
            gain.channels(),
            mix,
        )?;
        Ok(json!({"program":program}))
    }
    fn filter(&self, strength: u8) -> Result<Value> {
        if strength == 0 {
            return Ok(Value::Null);
        }
        let tone = self.tone();
        let program = tone.layer_program(f32::from(strength) / 255.)?;
        Ok(json!({"program":program}))
    }
    pub(super) fn draw(&mut self, stage: &Stage, commands: &mut Vec<Value>) -> Result<()> {
        for (&a, next) in &stage.changes {
            if !next.as_ref().is_some_and(|p| p.update) {
                self.retire(a);
            }
        }
        // A plane change also affects existing children without an
        // IMAGELOAD. A zero entry stays until DRAW so the previous filter
        // can be removed or the child's own filter restored.
        let mut targets = std::collections::BTreeSet::new();
        if !self.screen_tints.is_empty() && (self.dirty || !stage.changes.is_empty()) {
            for &a in stage.live.keys().chain(stage.changes.keys()) {
                if Self::plane(stage, a).is_some_and(|p| self.screen_tints.contains_key(&p)) {
                    targets.insert(a);
                }
            }
        }
        // A referenced slot may have a new generation after IMAGEUPDATE.
        // Rebind in the same batch, before the old publication is released.
        for (&a, &(i, on)) in &self.masks {
            if on && stage.changes.contains_key(&Address(a.0 / 10 * 10 + i)) {
                targets.insert(a);
            }
        }
        if !self.dirty && targets.is_empty() {
            return Ok(());
        }
        for (a, period) in std::mem::take(&mut self.pending_spin) {
            if !stage
                .changes
                .get(&a)
                .map_or_else(|| stage.live.contains_key(&a), Option::is_some)
            {
                continue;
            }
            ensure!(
                !stage.tracks.contains_key(&(a, Property::RotationZ))
                    && !stage.motions.contains_key(&(a, Property::RotationZ)),
                "LUCA MCROT overlaps ROT"
            );
            if period == 0 {
                self.spin.remove(&a);
                Self::rotate(a, 0., commands);
            } else if self.spin.get(&a).map(|p| p.1) != Some(period) {
                self.spin.insert(a, (stage.now, period));
                Self::rotate(a, 0., commands);
            }
        }
        self.planes.draw(stage.now, commands)?;
        self.colors.append(&mut self.pending_colors);
        self.slots.append(&mut self.pending_strength);
        for a in self
            .slots
            .keys()
            .chain(self.curves.keys())
            .chain(self.gains.keys())
            .chain(self.colors.keys())
            .chain(self.display.keys())
            .chain(self.priority.keys())
            .chain(self.adjustments.keys())
            .chain(self.blends.keys())
            .chain(self.masks.keys())
            .chain(self.queued.keys())
        {
            ensure!(
                stage
                    .changes
                    .get(a)
                    .map_or_else(|| stage.live.contains_key(a), Option::is_some),
                "LUCA effect on vacant slot {:?}",
                a.order()
            );
        }
        targets.extend(
            self.slots
                .keys()
                .chain(self.curves.keys())
                .chain(self.gains.keys())
                .chain(self.colors.keys())
                .chain(self.adjustments.keys())
                .chain(self.masks.keys())
                .copied(),
        );
        for a in targets {
            let filter = self.slot_filter(stage, a)?;
            commands.push(json!({"op":"set_filter","id":a.id(),"filter":filter}));
        }
        self.masks.retain(|_, v| v.0 != 15);
        self.screen_tints.retain(|_, amount| *amount != 0);
        self.colors.retain(|_, color| *color != [0; 4]);
        self.gains.retain(|_, gain| *gain != Gain::UNIT);
        self.slots.retain(|_, amount| *amount != 0);
        self.curves.retain(|_, id| *id != 0);
        self.adjustments.retain(|_, v| *v != Adjustments::default());
        for (a, visible) in std::mem::take(&mut self.display) {
            commands.push(json!({"op":"set_visible","id":a.id(),"visible":visible}));
        }
        for (a, priority) in std::mem::take(&mut self.priority) {
            commands.push(json!({"op":"set_order","id":a.id(),"order":a.draw_order(priority)}));
        }
        for (a, add) in std::mem::take(&mut self.blends) {
            commands
                .push(json!({"op":"set_blend","id":a.id(),"blend":if add{"add"}else{"normal"}}));
        }
        for (a, mut flash) in std::mem::take(&mut self.queued) {
            ensure!(
                !stage.tracks.contains_key(&(a, Property::Opacity))
                    && !stage.motions.contains_key(&(a, Property::Opacity)),
                "LUCA flash overlaps FADE"
            );
            flash.start_ms = stage.now;
            commands.push(json!({"op":"set_opacity","id":a.id(),"opacity":0}));
            // CUSTOMMOVE mode 1 in this profile sets the reset byte.
            // 0x192587 clears the disk row while the flash is still visible.
            self.transient.insert(a);
            self.flashes.insert(a, flash);
        }
        for (a, pattern) in std::mem::take(&mut self.pending) {
            let pic = stage
                .changes
                .get(&a)
                .and_then(Option::as_ref)
                .filter(|p| {
                    !p.update && matches!(p.resource, Resource::Still(..) | Resource::Solid(..))
                })
                .context("LUCA repeated effect needs a staged still")?;
            if pattern.is_raster() {
                ensure!(self.unfiltered(a), "LUCA raster overlaps colour filter");
            }
            let mut active = pattern.start(stage.now, pic.rect, Default::default());
            if pattern.moves() {
                ensure!(
                    !stage.tracks.contains_key(&(a, Property::Y))
                        && !stage.tracks.contains_key(&(a, Property::X)),
                    "LUCA MCMOVE overlaps MOVE"
                );
            }
            let initial = |property| {
                stage
                    .tracks
                    .get(&(a, property))
                    .and_then(|track| track.initial)
            };
            let scale = [Property::ScaleX, Property::ScaleY].map(|p| initial(p).unwrap_or(1.));
            let noise = stage
                .changes
                .values()
                .flatten()
                .any(|p| matches!(p.resource, Resource::Noise(_)));
            active.bind(
                pic.pivot,
                noise.then_some(scale),
                initial(Property::Opacity).unwrap_or(255.) as u8,
            );
            self.start_cycle(a, active, stage.now, commands)?;
        }
        if self.screen != 0 {
            // Capture everything through group 7. Dialogue is in group 8.
            commands.push(
                json!({"op":"put","layer":{"id":BACKDROP,"rect":[0,0,1920,1080],
                "order":[7,10],"paint":{"kind":"backdrop"},"filter":self.filter(self.screen)?}}),
            );
            self.visible = true;
        } else {
            self.close(commands);
        }
        self.dirty = false;
        Ok(())
    }
    pub(super) fn detach_masks(
        &self,
        stage: &Stage,
        retired: &[Address],
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        for (&a, &(i, on)) in &self.masks {
            if on && retired.contains(&Address(a.0 / 10 * 10 + i)) && !retired.contains(&a) {
                commands.push(
                    json!({"op":"set_filter","id":a.id(),"filter":self.color_filter(stage,a)?}),
                );
            }
        }
        Ok(())
    }
    pub(super) fn scroll(&self, a: Address) -> bool {
        !self.no_scroll.contains(&a)
    }
    fn rotate(a: Address, angle: f32, commands: &mut Vec<Value>) {
        commands.push(json!({"op":"begin_motion","id":a.id(),"track":{"property":Property::RotationZ,"to":angle,"duration":0,"external":true}}));
    }
    pub(super) fn advance(
        &mut self,
        now: u64,
        skip: bool,
        commands: &mut Vec<Value>,
    ) -> Result<()> {
        self.planes.advance(now, skip, commands)?;
        // 0x1189E0 measures whole turns against the signed frame period.
        for (&a, &(start, period)) in &self.spin {
            Self::rotate(a, plane::rotation(now, start, period), commands);
        }
        for (&a, active) in &mut self.repeating {
            active.advance(a, now, commands)?;
        }
        self.flashes.retain(|a, flash| {
            let tick = (now.saturating_sub(flash.start_ms).saturating_mul(60) / 1000) as i64;
            let opacity = if skip { 0 } else { flash.opacity(tick) };
            commands.push(json!({"op":"set_opacity","id":a.id(),"opacity":opacity}));
            !skip && tick < flash.end
        });
        Ok(())
    }
    pub(super) fn removals(&self, commands: &mut Vec<Value>) {
        if self.visible {
            commands.push(json!({"op":"remove","id":BACKDROP}));
        }
    }
    pub(super) fn close(&mut self, commands: &mut Vec<Value>) {
        self.removals(commands);
        self.visible = false;
    }
}

#[test]
fn palette_preserves_unsigned_gains_and_signed_tone_adjustments() {
    let mut effects = Effects::default();
    assert_eq!(
        effects.palette(),
        [0xb8, 0xc8, 0xc6, 0x40, 0x14, 6, 0, 0, 0]
    );
    assert_eq!(effects.tone().exponent, [1.; 3]);
    let bytes = [255, 128, 0, 128, 255, 127, 1, 192, 0];
    effects.palette = Some(bytes);
    let tone = effects.tone();
    assert_eq!(tone.gain, [1., 128. / 255., 0.]);
    assert_eq!(tone.offset, [-128. / 255., -1. / 255., 127. / 255.]);
    assert_eq!(tone.exponent, [1. + 1. / 255., 1. - 64. / 255., 1.]);
    assert_eq!(effects.palette(), bytes);
}
