// SPDX-License-Identifier: MPL-2.0
//! Saved picture rows are not IMAGELOAD operands. Validate the native state
//! before using the normal still-image placement and bank selection.
use super::*;
use crate::{
    Harmonia, Language,
    media::ImageLoad,
    save::{SceneTask, StoryFrame},
};
use crysirror_resource::{DecodeContext, read_all};

enum Source {
    Storm(Vec<Arc<crysirror_core::image_processing::RgbaImage>>),
    Noise(u8),
    Sequence(sequence::Frames),
    Solid([u8; 4], u16, [f32; 4]),
    Still(prepare::Bitmap),
}
// 0x1AC700 initializes the translation origin to zero. 0x1AC7F0
// resets scales, opacity and flags. The active byte (+96) is runtime-only.
fn screen_row(xy: [i16; 2], clip: [u16; 4], tint: u8, geometry: plane::Geometry) -> [u8; 96] {
    let mut row = [0; 96];
    for (offset, v) in [36, 38].into_iter().zip(xy) {
        row[offset..offset + 2].copy_from_slice(&v.to_le_bytes());
    }
    for (at, v) in [40, 42].into_iter().zip(geometry.base) {
        row[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    for (at, v) in [44, 46].into_iter().zip(geometry.size) {
        row[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    row[52..54].copy_from_slice(&geometry.spin.to_le_bytes());
    row[50] = 255;
    for (bytes, value) in row[60..68].chunks_exact_mut(2).zip(clip) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    for offset in [68, 72] {
        row[offset..offset + 4].copy_from_slice(&1f32.to_le_bytes());
    }
    row[88] = 0x10;
    row[90..92].copy_from_slice(&0x3c00u16.to_le_bytes());
    row[94] = tint;
    row
}

struct Screen {
    geometry: plane::Geometry,
    xy: [i16; 2],
    clip: [u16; 4],
    tint: u8,
}
impl Screen {
    fn parse(index: u8, row: &[u8; 96]) -> Result<Self> {
        let word = |n: usize| u16::from_le_bytes([row[n], row[n + 1]]);
        let xy = [word(36) as i16, word(38) as i16];
        let clip = [word(60), word(62), word(64), word(66)];
        let geometry = plane::Geometry {
            base: [word(40) as i16, word(42) as i16],
            size: [word(44), word(46)],
            spin: word(52) as i16,
        };
        ensure!(
            geometry.size == [0, 0]
                || ((1..=1280).contains(&geometry.size[0])
                    && (1..=720).contains(&geometry.size[1])),
            "invalid saved LUCA SIZE"
        );
        if index == 0 {
            ensure!(
                geometry == Default::default(),
                "unsupported LUCA primary screen geometry"
            );
            ensure!(
                xy == [0; 2] && clip == [0; 4],
                "unsupported primary LUCA screen transform"
            );
        } else {
            if clip != [0; 4] {
                prepare::validate_clip(clip)?;
            } else {
                ensure!(
                    geometry != Default::default(),
                    "missing LUCA screen rectangle"
                );
            }
        }
        let tint = row[94];
        ensure!(
            xy.iter().all(|v| v.unsigned_abs() < 32760)
                && *row == screen_row(xy, clip, tint, geometry),
            "unsupported saved LUCA screen transform"
        );
        Ok(Self {
            xy,
            clip,
            tint,
            geometry,
        })
    }
}

// The only TASK 3 and 5 layouts in the installed FHD scripts. Their
// owners are textured pictures, unlike the transparent storm/noise slots.
fn validate_picture_task(task: SceneTask, id: u16, plane: u8, scale: [f32; 2]) -> Result<()> {
    ensure!(
        plane == 0
            && match task {
                SceneTask::Horror => id == 25251 && scale == [1.; 2],
                SceneTask::Soft => id == 2 && scale == [2.; 2],
                _ => false,
            },
        "unsupported LUCA picture task owner or scale"
    );
    Ok(())
}

#[test]
fn picture_tasks_require_their_still_and_native_transform() -> Result<()> {
    for (task, id, scale) in [(SceneTask::Horror, 25251, 1.), (SceneTask::Soft, 2, 2.)] {
        validate_picture_task(task, id, 0, [scale; 2])?;
        assert!(validate_picture_task(task, 65005, 0, [scale; 2]).is_err());
        assert!(validate_picture_task(task, id, 1, [scale; 2]).is_err());
        assert!(validate_picture_task(task, id, 0, [scale, 1.5]).is_err());
    }
    Ok(())
}

pub(crate) struct SavedScene {
    pub(crate) task: SceneTask,
    screens: BTreeMap<u8, Screen>,
    pictures: Vec<SavedPicture>,
    curves: BTreeMap<u8, Arc<crysirror_core::image_processing::RgbaImage>>,
    palette: [u8; 9],
}
struct SavedPicture {
    mask: (u8, bool),
    scroll: bool,
    visible: bool,
    priority: i16,
    adjustments: effects::Adjustments,
    cycle: Option<repeat::Pattern>,
    plane: u8,
    tint: u8,
    curve: u8,
    gain: effects::Gain,
    color: [u8; 4],
    additive: bool,
    address: Address,
    scale: [f32; 2],
    opacity: u8,
    source: Source,
}

impl Pictures<'_> {
    pub(crate) fn saved(
        &self,
        game: &Harmonia,
        frame: &StoryFrame,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<SavedScene> {
        let task = SceneTask::parse(game, cx, frame.task_bytes())?;
        if let Some(owner) = task.owner() {
            ensure!(
                frame.images().iter().any(|(key, _)| *key == owner),
                "missing saved LUCA task owner"
            );
        }
        let mut screens = BTreeMap::new();
        for &(index, ref row) in frame.planes() {
            cx.check_cancelled()?;
            ensure!(index <= 3, "unsupported saved LUCA screen {index}");
            screens.insert(index, Screen::parse(index, row)?);
        }
        let mut curves = BTreeMap::new();
        let mut pictures = vec![];
        let mut bytes = 0usize;
        for &([group, index], ref row) in frame.images() {
            cx.check_cancelled()?;
            let address = Address::new(group as i8, index as i8)?;
            // Win64 0x17D420 reset and 0x192790 load. Reject extra motion,
            // rotation, attachment and unknown blend modes.
            let id = u16::from_le_bytes([row[76], row[77]]);
            let f = |at: usize| f32::from_le_bytes(row[at..at + 4].try_into().unwrap());
            let scale = [f(104), f(108)];
            ensure!(
                scale.iter().all(|n| n.is_finite() && *n > 0. && *n <= 16.),
                "unsupported LUCA scale on {group}:{index}"
            );
            ensure!(
                row[52..60]
                    .iter()
                    .chain(&row[64..72])
                    .chain(&row[78..84])
                    .chain(&row[102..104])
                    .chain(&row[124..125])
                    .chain(&row[126..134])
                    .chain(&row[138..])
                    .all(|&v| v == 0)
                    && matches!(row[134], 0 | 32)
                    && (row[135] < 10 || row[135] == 15)
                    && (row[136] & 8 == 0 || (row[135] < 10 && row[135] != address.0 % 10))
                    && row[136] & !15 == 0,
                "unsupported saved LUCA transform or task on {group}:{index}"
            );
            let visible = row[136] & 2 != 0;
            let priority = i16::from_le_bytes([row[92], row[93]]);
            let adjustments = effects::Adjustments {
                saturation: u16::from_le_bytes([row[118], row[119]]),
                contrast: u16::from_le_bytes([row[120], row[121]]),
                negative: row[136] & 1 != 0,
            };
            if adjustments != effects::Adjustments::default() {
                adjustments.filter()?;
                ensure!(
                    row[125] == 0
                        && row[137] == 0
                        && row[72..76] == [0; 4]
                        && screens.get(&row[123]).is_none_or(|screen| screen.tint == 0),
                    "overlapping saved LUCA color effects"
                );
            }
            let plane = row[123];
            let placement = sequence::placement(id);
            // Rain uses plane 1 for paired quake selection. It is not a
            // SCISSOR child and has no screen table entry of its own.
            let gain = effects::Gain::parse(&row[112..118])?;
            ensure!(
                adjustments == effects::Adjustments::default()
                    || gain == effects::Gain::UNIT && placement.is_none(),
                "unsupported saved LUCA adjustments"
            );
            if let Some((key, expected_plane)) = placement {
                ensure!(
                    [group, index] == key
                        && plane == expected_plane
                        && (plane == 0 || !screens.contains_key(&plane))
                        && f(48) == 0.
                        && f(60) == 0.
                        && scale == [1.; 2]
                        && row[94..102] == [0; 8]
                        && row[72..76] == [0; 4]
                        && gain == effects::Gain::UNIT
                        && row[125] == 0
                        && row[137] == 0,
                    "unsupported saved LUCA sequence placement or filter"
                );
            } else if plane != 0 {
                ensure!(id < 65000, "unsupported LUCA solid on screen");
                ensure!(screens.contains_key(&plane), "missing saved LUCA screen");
            }
            let curve = row[137];
            // 0x19A070 stores the RGB target followed by the amount.
            let color: [u8; 4] = row[72..76].try_into()?;
            if curve != 0
                && let std::collections::btree_map::Entry::Vacant(entry) = curves.entry(curve)
            {
                let (bank, _) = self.by_id.get(&64000).context("missing LUCA PARTS")?;
                entry.insert(curve::prepare(*bank, curve, cx)?);
            }
            let uvwh = &row[94..102];
            let owner = task.owner() == Some([group, index]);
            let textured = owner && matches!(task, SceneTask::Soft | SceneTask::Horror);
            if textured {
                validate_picture_task(task, id, plane, scale)?;
            }
            let source = if owner && !textured {
                ensure!(
                    id == 65005 && plane == 0 && f(48) == 0. && f(60) == 0. && uvwh == [0; 8],
                    "invalid saved LUCA task parent"
                );
                match task {
                    SceneTask::Storm => {
                        bytes += storm::image_bytes();
                        ensure!(bytes <= IMAGE_BUDGET, "LUCA restored images exceed budget");
                        let &(bank, false) =
                            self.by_id.get(&64000).context("missing LUCA PARTS")?
                        else {
                            bail!("unexpected LUCA SandStorm bank")
                        };
                        Source::Storm(prepare::storm_images(bank, cx)?)
                    }
                    SceneTask::Noise { mode, .. } => Source::Noise(mode),
                    SceneTask::Idle | SceneTask::Horror | SceneTask::Soft => unreachable!(),
                }
            } else if placement.is_some() {
                let frames = sequence::Frames::prepare(self.other, id, cx, IMAGE_BUDGET - bytes)?;
                bytes += frames.bytes();
                Source::Sequence(frames)
            } else if id >= 65000 {
                // 0x199EA0 stores UVWH in display pixels. MOVE still uses logical units.
                let height = match uvwh {
                    [0, 0, 0, 0, 0, 0, 0, 0] => 1080,
                    &[0, 0, 0, 0, 128, 7, lo, hi] => u16::from_le_bytes([lo, hi]),
                    _ => bail!("unsupported saved LUCA fill crop"),
                };
                ensure!(
                    (1..=1080).contains(&height),
                    "invalid saved LUCA fill height"
                );
                let [x, y] = prepare::display_position([f(48), f(60)])?;
                let color = if let Some(color) = prepare::solid(id) {
                    color
                } else {
                    let table = game
                        .scripts
                        .resolve("_colorbg")
                        .context("missing LUCA _colorbg")?;
                    prepare::color_bg(&read_all(&*game.scripts.open(table, cx)?, 65536)?, id)?
                };
                Source::Solid(color, id, [x, y, 1920., f32::from(height)])
            } else {
                ensure!(uvwh == [0; 8], "unsupported saved LUCA textured crop");
                let &(bank, movie) = self
                    .by_id
                    .get(&u32::from(id))
                    .with_context(|| format!("missing LUCA image {id}"))?;
                ensure!(!movie, "unsupported saved LUCA moving picture");
                let mut options = vec![plane, 0];
                options.extend(&row[48..52]);
                options.extend(&row[60..64]);
                let load = ImageLoad {
                    slot: group as i8,
                    mode: index as i8,
                    id,
                    options,
                };
                let bitmap = self.bitmap(&load, bank, language, cx)?;
                bytes += bitmap.rect[2] as usize * bitmap.rect[3] as usize * 4;
                ensure!(bytes <= IMAGE_BUDGET, "LUCA restored images exceed budget");
                Source::Still(bitmap)
            };
            let cycle = repeat::Pattern::saved(row)?;
            ensure!(
                cycle.is_none() || (!owner && matches!(source, Source::Still(_))),
                "LUCA motion on unsupported saved picture"
            );
            pictures.push(SavedPicture {
                mask: (row[135], row[136] & 8 != 0),
                scroll: row[136] & 4 != 0,
                visible,
                priority,
                adjustments,
                cycle,
                color,
                plane,
                tint: row[125],
                gain,
                additive: row[134] == 32,
                curve,
                address,
                opacity: row[122],
                scale,
                source,
            });
        }
        Ok(SavedScene {
            task,
            screens,
            pictures,
            curves,
            palette: frame.palette,
        })
    }
}
impl Stage {
    // Only build a retirement plan. The current stage is untouched until
    // the runtime installs the entire client replacement.
    pub(crate) fn retirement(
        &self,
        layers: &mut Vec<Value>,
        paths: &mut Vec<String>,
    ) -> Result<()> {
        ensure!(
            !self.plane_active()
                && self.pending.is_none()
                && self.changes.is_empty()
                && self.wipe.is_none(),
            "LUCA stage is not at a restore boundary"
        );
        self.effects.removals(layers);
        paths.extend(self.curves.values().chain(&self.blinds).cloned());
        for (&address, picture) in &self.live {
            match &picture.resource {
                Resource::Movie { .. } => bail!("cannot replace an active LUCA movie"),
                Resource::Soft(path, _) | Resource::Still(path, _) | Resource::Horror(path, _) => {
                    paths.push(path.clone())
                }
                Resource::Sequence(seq) => paths.extend(seq.paths.iter().cloned()),
                Resource::Storm(storm) => paths.extend(storm.0.iter().cloned()),
                Resource::Solid(..) | Resource::Screen(_) | Resource::Noise(_) => {}
            }
            self.detach_children(address, layers);
            layers.push(json!({"op":"remove","id":address.id()}));
        }
        Ok(())
    }

    pub(crate) fn restore_scene(
        &mut self,
        host: &mut dyn HostServices,
        vm: &Scenario,
        scene: SavedScene,
        layers: &mut Vec<Value>,
    ) -> Result<()> {
        use effects::Effect;
        self.now = host.now_ms();
        let mut effects = effects::Effects::default();
        effects.stage(Effect::Palette(scene.palette), vm)?;
        for (id, table) in scene.curves {
            self.publish_curve(host, id, table)?;
        }
        // Parent puts must precede every child, even when a slot is
        // replaced in place by a second native restore.
        for (index, screen) in scene.screens {
            if index == 0 {
                effects.stage(Effect::Strength(None, screen.tint), vm)?;
                continue;
            }
            let address = Address::screen(index);
            let [x, y] = screen.xy.map(|v| position(f32::from(v)));
            let geo = screen.geometry;
            let [w, h] = geo.extent();
            let clip = if screen.clip == [0; 4] {
                [0, 0, w as u16, h as u16]
            } else {
                screen.clip
            };
            let mut picture = Picture::screen(index, clip, x, y);
            picture.rect = [x, y, w, h];
            if geo.size != [0; 2] {
                effects.plane_control(address, plane::Control::Size(geo.size))?;
            }
            if geo.base != [0; 2] {
                effects.plane_control(address, plane::Control::Base(geo.base))?;
            }
            if geo.spin != 0 {
                effects.plane_control(address, plane::Control::Spin(geo.spin))?;
            }
            layers.push(picture.put(address));
            self.live.insert(address, picture);
            if screen.tint != 0 {
                effects.stage(Effect::Plane(index, screen.tint), vm)?;
            }
        }
        let noise = scene
            .pictures
            .iter()
            .any(|picture| matches!(picture.source, Source::Noise(_)));
        for SavedPicture {
            mask,
            scroll,
            visible,
            priority,
            adjustments,
            cycle,
            color,
            plane,
            tint,
            gain,
            curve,
            additive,
            address,
            scale,
            opacity,
            source,
        } in scene.pictures
        {
            let (resource, rect, pivot) = match source {
                Source::Storm(images) => (
                    Resource::Storm(Storm::publish(host, self.client, images)?),
                    [0., 0., 1920., 1080.],
                    [960., 540.],
                ),
                Source::Noise(mode) => (
                    Resource::Noise(Box::new(noise::Noise::new(mode)?)),
                    [0., 0., 1920., 1080.],
                    [960., 540.],
                ),
                Source::Sequence(frames) => {
                    let mut sequence = frames.publish(host, self.client, address)?;
                    sequence.start = self.now;
                    (
                        Resource::Sequence(sequence),
                        [0., 0., 1920., 1080.],
                        [960., 540.],
                    )
                }
                Source::Solid(color, id, rect) => (Resource::Solid(color, id), rect, [960., 540.]),
                Source::Still(b) => {
                    let upload = host.publish_image_resource(self.client, address.id(), b.image)?;
                    let path = upload.path.relative().to_owned();
                    let resource = match scene.task {
                        SceneTask::Soft if scene.task.owner() == Some(address.order()) => {
                            Resource::Soft(path, b.id)
                        }
                        SceneTask::Horror if scene.task.owner() == Some(address.order()) => {
                            Resource::Horror(path, b.id)
                        }
                        _ => Resource::Still(path, b.id),
                    };
                    (resource, b.rect, b.pivot)
                }
            };
            let mut picture = Picture {
                resource,
                rect,
                pivot,
                plane,
                update: false,
            };
            let mut put = picture.put(address);
            put["layer"]["opacity"] = json!(opacity);
            if mask.0 != 15 {
                effects.stage(Effect::Mask(address, mask.0, mask.1), vm)?;
            }
            if !scroll {
                effects.stage(Effect::Scroll(address, false), vm)?;
            }
            put["layer"]["visible"] = json!(visible);
            put["layer"]["order"] = json!(address.draw_order(priority));
            if adjustments != effects::Adjustments::default() {
                effects.stage(Effect::Negative(address, adjustments.negative), vm)?;
                effects.stage(Effect::Saturation(address, adjustments.saturation), vm)?;
                effects.stage(Effect::Contrast(address, adjustments.contrast), vm)?;
            }
            put["layer"]["transform"]["scale_x"] = json!(scale[0]);
            put["layer"]["transform"]["scale_y"] = json!(scale[1]);
            layers.push(put);
            picture.put_soft(address, layers);
            match &mut picture.resource {
                Resource::Sequence(sequence) => sequence.present(address, layers),
                Resource::Storm(storm) => storm.put(address, layers),
                Resource::Noise(task) => task.begin(address, self.now, layers)?,
                _ => {}
            }
            if picture.screen_child() {
                layers.push(json!({"op":"set_parent","id":address.id(),"parent":Address::screen(plane).id()}));
            }
            if let Some(pattern) = cycle {
                let mut active = pattern.start(
                    self.now,
                    rect,
                    crysirror_scene::layer::SpriteTransform {
                        scale_x: scale[0],
                        scale_y: scale[1],
                        pivot_x: pivot[0],
                        pivot_y: pivot[1],
                        ..Default::default()
                    },
                );
                active.bind(pivot, noise.then_some(scale), opacity);
                effects.start_cycle(address, active, self.now, layers)?;
            }
            self.live.insert(address, picture);
            if tint != 0 {
                effects.stage(Effect::Strength(Some(address), tint), vm)?;
            }
            if curve != 0 {
                effects.stage(Effect::Curve(address, curve), vm)?;
            }
            if gain != effects::Gain::UNIT {
                effects.stage(Effect::Tone(address, gain), vm)?;
            }
            if color != [0; 4] {
                effects.stage(Effect::Color(address, color), vm)?;
            }
            if additive {
                effects.stage(Effect::Blend(address, true), vm)?;
            }
        }
        effects.draw(self, layers)?;
        self.effects = effects;
        Ok(())
    }
}

impl Stage {
    // A modal panel retains the VM receipt. Retire the outgoing wipe and
    // temporary shake/zoom parent before the host prepares a replacement.
    pub(crate) fn settle_for_restore(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        if self.transition_active(host)? {
            return Ok(false);
        }
        let now = host.now_ms();
        self.advance(host, now)?;
        Ok(!self.plane_active() && self.wipe.is_none())
    }

    pub(crate) fn settle_for_save(&mut self, host: &mut dyn HostServices) -> Result<bool> {
        // A capture also needs the final picture positions and opacity.
        Ok(self.settle_for_restore(host)?
            && self.motions.is_empty()
            && self.arcs.is_empty()
            && !self.effects.playing()
            && !self
                .live
                .values()
                .any(|pic| matches!(&pic.resource, Resource::Sequence(seq) if seq.finite())))
    }

    pub(crate) fn snapshot(
        &self,
        host: &mut dyn HostServices,
    ) -> Result<crate::save::write::SceneRows> {
        use crysirror_scene::layer::{Blend, LayerSpec, SpriteTransform};
        ensure!(
            self.queued_quake.is_none(),
            "LUCA screen motion still pending"
        );
        ensure!(
            self.pending.is_none() && self.changes.is_empty() && self.tracks.is_empty(),
            "LUCA picture changes still pending"
        );
        ensure!(
            self.arcs.is_empty() && self.queued_arcs.is_empty(),
            "LUCA layer motion still active"
        );
        ensure!(
            self.shakes.is_empty() && self.queued_shakes.is_empty() && self.effects.can_save(),
            "LUCA picture effects still active"
        );
        // draw has already published the destination layers. A shared
        // crossfade or wipe only composites them with the outgoing frame.
        // Capture the destination for history even on a fast click. Slot
        // thumbnails still wait for settle_for_save before capture.
        let mut rows = crate::save::write::SceneRows {
            palette: self.effects.palette(),
            ..Default::default()
        };
        let screen = self.effects.saved_screen(host, self.client)?;
        if screen != 0 {
            rows.planes
                .push((0, screen_row([0; 2], [0; 4], screen, Default::default())));
        }
        for (&address, picture) in &self.live {
            // MOVE (0x194CD0), FADE (0x1940F0) and DRAW (0x194240)
            // store destinations in the scenario row while presentation
            // is still interpolating. Only change this private copy.
            if self.effects.transient(address) {
                continue;
            }
            let motion = |property| self.motions.get(&(address, property));
            if motion(Property::Opacity).is_some_and(|m| m.reset) {
                // FADE with reset clears the native row immediately.
                continue;
            }
            let mut layer: LayerSpec = serde_json::from_slice(
                &host.query_engine(self.client, EngineQuery::Layer(address.id()))?,
            )?;
            if let Some(m) = motion(Property::X) {
                layer.rect[0] = m.target;
            }
            if let Some(m) = motion(Property::Y) {
                layer.rect[1] = m.target;
            }
            if let Some(m) = motion(Property::ScaleX) {
                layer.transform.scale_x = m.target;
            }
            if let Some(m) = motion(Property::ScaleY) {
                layer.transform.scale_y = m.target;
            }
            if let Some(m) = motion(Property::Opacity) {
                layer.opacity = m.target as u8;
            }
            let plane = picture.plane;
            // Zoom and quake are temporary host parents, outside the
            // native scenario's screen hierarchy.
            if layer.parent == Some(quake::PLANE)
                && self.plane_active()
                && self.quake.as_ref().map_or(plane == 0, |q| q.affects(plane))
            {
                layer.parent = None;
            }
            let id = match picture.resource {
                Resource::Screen(clip) => {
                    let geometry =
                        self.effects
                            .planes
                            .geometry(address, self.now, layer.transform)?;
                    ensure!(
                        address == Address::screen(plane)
                            && layer.visible
                            && layer.opacity == 255
                            && layer.rect[2..] == geometry.extent()
                            && layer.parent.is_none()
                            && layer.clip == Some(clip.map(f32::from))
                            && layer.viewport_clip.is_none()
                            && layer.source_crop.is_none()
                            && layer.filter.is_none()
                            && layer.uv.is_none()
                            && layer.blend == Blend::Normal,
                        "unsupported LUCA screen state"
                    );
                    let xy = [layer.rect[0], layer.rect[1]].map(|v| (v / 1.5).round() as i16);
                    ensure!(
                        xy.iter().all(|v| v.unsigned_abs() < 32760)
                            && xy.map(|v| position(f32::from(v))) == layer.rect[..2],
                        "inexact LUCA screen position"
                    );
                    let implicit = [0, 0, layer.rect[2] as u16, layer.rect[3] as u16];
                    let clip = if geometry != Default::default() && clip == implicit {
                        [0; 4]
                    } else {
                        clip
                    };
                    rows.planes.push((
                        plane,
                        screen_row(xy, clip, self.effects.plane_tint(plane), geometry),
                    ));
                    continue;
                }
                Resource::Sequence(ref sequence) => {
                    ensure!(
                        sequence::placement(sequence.base) == Some((address.order(), plane))
                            && (plane == 0 || !self.live.contains_key(&Address::screen(plane)))
                            && layer.rect == [0., 0., 1920., 1080.]
                            && layer.transform.scale_x == 1.
                            && layer.transform.scale_y == 1.
                            && sequence.matches_layer(&layer)?,
                        "unexpected LUCA sequence state"
                    );
                    sequence.base
                }
                Resource::Storm(_) | Resource::Noise(_) => {
                    ensure!(
                        rows.task == SceneTask::Idle
                            && plane == 0
                            && layer.rect == [0., 0., 1920., 1080.],
                        "unsupported LUCA task parent"
                    );
                    rows.task = match &picture.resource {
                        Resource::Storm(_) => SceneTask::Storm,
                        Resource::Noise(task) => SceneTask::Noise {
                            slot: address.0,
                            mode: task.mode(),
                        },
                        _ => unreachable!(),
                    };
                    ensure!(
                        rows.task.owner() == Some(address.order()),
                        "unexpected LUCA task address"
                    );
                    65005
                }
                Resource::Soft(_, id) | Resource::Horror(_, id) => {
                    let task = if matches!(picture.resource, Resource::Soft(..)) {
                        SceneTask::Soft
                    } else {
                        SceneTask::Horror
                    };
                    ensure!(
                        rows.task == SceneTask::Idle && task.owner() == Some(address.order()),
                        "unexpected LUCA picture task attachment"
                    );
                    validate_picture_task(
                        task,
                        id,
                        plane,
                        [layer.transform.scale_x, layer.transform.scale_y],
                    )?;
                    rows.task = task;
                    id
                }
                Resource::Still(_, id) | Resource::Solid(_, id) => id,
                _ => bail!("unsupported moving LUCA picture at {address:?}"),
            };
            let parent = if picture.screen_child() {
                let parent = Address::screen(plane);
                ensure!(
                    self.live.contains_key(&parent),
                    "missing LUCA parent screen"
                );
                Some(parent.id())
            } else {
                None
            };
            let (tint, curve, color, gain) = if matches!(picture.resource, Resource::Sequence(_)) {
                ensure!(
                    self.effects.unfiltered(address),
                    "unsupported LUCA sequence color effect"
                );
                (0, 0, [0; 4], effects::Gain::UNIT)
            } else {
                self.effects.saved_tone(self, address, &layer)?
            };
            let cycle = self.effects.cycle(address);
            let mut t = layer.transform;
            if cycle.is_some_and(repeat::Repeat::is_vertical) {
                // Mode 2 adds a display-only offset above the independent pan.
                if let Some(offset) = t.pose_offset.take() {
                    let y = offset.translation[1];
                    ensure!(
                        (-2.0..=1.).contains(&y)
                            && offset
                                == crysirror_scene::layer::PoseOffset {
                                    translation: [0., y, 0.],
                                    ..Default::default()
                                },
                        "unexpected LUCA drift transform"
                    );
                }
            }
            let priority = i16::try_from(layer.order[1].div_euclid(10))?;
            ensure!(
                layer.order == address.draw_order(priority)
                    && [t.scale_x, t.scale_y].iter().all(|n| *n > 0. && *n <= 16.)
                    && layer.parent == parent
                    && layer.clip.is_none()
                    && layer.viewport_clip.is_none()
                    && layer.source_crop.is_none()
                    && layer.uv.is_none()
                    && matches!(layer.blend, Blend::Normal | Blend::Add)
                    && t == SpriteTransform {
                        scale_x: t.scale_x,
                        scale_y: t.scale_y,
                        pivot_x: picture.pivot[0],
                        pivot_y: picture.pivot[1],
                        ..Default::default()
                    },
                "unsupported LUCA picture transform at {address:?}"
            );
            // Reset values at 0x17D420. Only store the disk prefix, never a host handle.
            let mut row = [0; 140];
            // A task can animate the live transform on every tick. Save
            // the script's anchor so repeated loads do not accumulate
            // offsets from MCMOVE or the CollapseNoise overlay jitter.
            let rect = if address == Address(1)
                && self
                    .live
                    .values()
                    .any(|p| matches!(p.resource, Resource::Noise(_)))
            {
                picture.rect
            } else {
                cycle.and_then(repeat::Repeat::origin).unwrap_or(layer.rect)
            };
            let pixels = [rect[0] + t.pivot_x - 960., rect[1] + t.pivot_y - 540.];
            let logical = pixels.map(|px| px / 1.5);
            ensure!(
                prepare::display_position(logical)? == pixels,
                "inexact LUCA picture position"
            );
            for (offset, value) in [48, 60].into_iter().zip(logical) {
                row[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
            if matches!(picture.resource, Resource::Solid(..)) {
                let height = layer.rect[3] as u16;
                ensure!(
                    layer.rect[2] == 1920.
                        && (1..=1080).contains(&height)
                        && layer.rect[3] == f32::from(height),
                    "unsupported LUCA fill dimensions"
                );
                if height != 1080 {
                    row[98..100].copy_from_slice(&1920u16.to_le_bytes());
                    row[100..102].copy_from_slice(&height.to_le_bytes());
                }
            }
            row[72..76].copy_from_slice(&color);
            row[76..78].copy_from_slice(&id.to_le_bytes());
            row[104..108].copy_from_slice(&t.scale_x.to_le_bytes());
            row[108..112].copy_from_slice(&t.scale_y.to_le_bytes());
            gain.write(&mut row);
            let adjustments = self.effects.adjustments(address);
            row[92..94].copy_from_slice(&priority.to_le_bytes());
            row[118..120].copy_from_slice(&adjustments.saturation.to_le_bytes());
            row[120..122].copy_from_slice(&adjustments.contrast.to_le_bytes());
            row[122] = layer.opacity;
            row[123] = plane;
            row[125] = tint;
            row[134] = if layer.blend == Blend::Add { 32 } else { 0 };
            row[137] = curve;
            let (mask, enabled) = self.effects.mask(address);
            row[135] = mask;
            row[136] = u8::from(enabled) << 3
                | u8::from(self.effects.scroll(address)) << 2
                | u8::from(layer.visible) << 1
                | u8::from(adjustments.negative);
            if let Some(cycle) = cycle {
                ensure!(
                    matches!(picture.resource, Resource::Still(..)),
                    "LUCA cycle lost its still"
                );
                cycle.save(&mut row);
            }
            rows.images.push((address.order(), row));
        }
        Ok(rows)
    }
}
