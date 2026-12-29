// SPDX-License-Identifier: MPL-2.0
//! Worker side of visual requests. No HostServices or device handles.
use super::*;
use crate::{
    Language,
    media::{ImageLoad, Media},
    movie::MovieSource,
};
use crysirror_core::image_processing::RgbaImage;
use crysirror_image::luca_cz::CzImage;
use crysirror_resource::{Archive, DecodeContext, read_all};
use std::sync::Arc;

/// Immutable client-scoped image banks. Other media namespaces can reuse
/// these numbers. Only the OTHCG bank supplies title-specific image pairs.
pub struct Pictures<'a> {
    pub(super) by_id: BTreeMap<u32, (&'a dyn Archive, bool)>,
    pub(super) other: &'a dyn Archive,
    preloads: Option<&'a Preloads>,
    lb_en: bool,
}

pub(crate) struct Bitmap {
    pub(super) address: Address,
    pub id: u16,
    pub plane: u8,
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub image: Arc<RgbaImage>,
}

pub(super) enum Payload {
    Secondary(Option<Address>, [i16; 2]),
    Bitmaps(Vec<Bitmap>),
    Sequence(Address, u8, sequence::Frames),
    Update(Bitmap, bool),
    Storm(Vec<Arc<RgbaImage>>),
    Noise(noise::Request),
    SoftFilter,
    Movie(Address, MovieSource),
    Solid(Address, [u8; 4], u16),
    Quake(quake::Quake),
    SgQuake(Address, Option<quake::Quake>),
    Zoom(quake::Zoom),
    Stop(i8, i8),
    Effect(effects::Effect),
    Display(i8, i8, bool),
    Curve(Address, u8, Option<Arc<RgbaImage>>),
    Crop(Address, u16),
    ClearDelay(Address),
    SkipMove(Address),
    Plane(Address, plane::Control),
    Shake(u8, Vec<u8>),
    SplineEnd(Address, u16),
    Swap(Address, Address),
    VerticalDrift(Address),
    Rotation(Address, u16, i16),
    Scissor(Address, [u16; 4]),
    Arc(arc::ArcMotion),
    Wipe(u16, Arc<RgbaImage>),
    Blinds(u16, Arc<RgbaImage>),
    Command(Scene),
    Wait(i16),
}

/// One completion containing the original scenario receipt. The owner
/// rejects late results from another client or scenario before publication.
pub struct Prepared {
    pub(super) client: ClientId,
    pub(super) event: Event,
    pub(super) payload: Payload,
}

pub(super) fn storm_images(parts: &dyn Archive, cx: &DecodeContext) -> Result<Vec<Arc<RgbaImage>>> {
    let mut images = Vec::with_capacity(7);
    for i in 0..7 {
        cx.check_cancelled()?;
        let (placement, surface) = decode(parts, 64000 + i as u32, cx)?;
        ensure!(
            placement.visible == storm::size(i)
                && placement.origin == [0, 0]
                && placement.canvas == placement.visible,
            "unsupported LUCA SandStorm texture"
        );
        images.push(Arc::new(RgbaImage::new(
            cx.client,
            placement.visible,
            surface.rgba.into(),
        )?));
    }
    Ok(images)
}

// Built-in fills at RVA 0x2D5430.
pub(super) fn solid(id: u16) -> Option<[u8; 4]> {
    Some(match id {
        // Also initialized by LITBUS_WIN32 at 0x5139A2 and 0x5139E7.
        65000 => [255; 4],
        65001 => [0, 0, 0, 255],
        65002 => [255, 0, 0, 255],
        65004 => [75, 75, 75, 255],
        65006 => [253, 255, 252, 255],
        65005 => [0; 4],
        _ => return None,
    })
}

// 0x187780 case 32 registers full-screen fills with 0xC0690.
// Harmonia's header has one line word and no explicit dimensions.
pub(super) fn color_bg(data: &[u8], id: u16) -> Result<[u8; 4]> {
    let mut entries = data.chunks_exact(12);
    ensure!(entries.remainder().is_empty(), "truncated LUCA COLORBG_SET");
    let mut found = None;
    for entry in &mut entries {
        let &[12, 0, 0x20, 1, _, _, lo, hi, a, r, g, b] = entry else {
            bail!("unsupported LUCA COLORBG_SET layout")
        };
        if u16::from_le_bytes([lo, hi]) == id {
            ensure!(found.is_none(), "duplicate LUCA COLORBG_SET {id}");
            found = Some([r, g, b, a]);
        }
    }
    found.with_context(|| format!("unregistered LUCA COLORBG_SET {id}"))
}

impl Prepared {
    pub(crate) fn interlude_exit(event: Event, client: ClientId) -> Result<Self> {
        Ok(Self {
            client,
            event,
            payload: Payload::Solid(Address::new(0, 0)?, [0, 0, 0, 255], 65001),
        })
    }

    pub(crate) fn color_bg(
        event: Event,
        game: &crate::Harmonia,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let Operation::Media(Media::Image(load)) = &event.operation else {
            bail!("expected LUCA IMAGELOAD")
        };
        ensure!(
            load.options.iter().all(|&v| v == 0),
            "unsupported solid placement"
        );
        let table = game
            .scripts
            .resolve("_colorbg")
            .context("missing LUCA _colorbg")?;
        let data = read_all(&*game.scripts.open(table, cx)?, 65536)?;
        let payload = Payload::Solid(
            Address::new(load.slot, load.mode)?,
            color_bg(&data, load.id)?,
            load.id,
        );
        Ok(Self {
            client: cx.client,
            event,
            payload,
        })
    }

    pub(crate) fn soft_filter(
        event: Event,
        game: &crate::Harmonia,
        cx: &DecodeContext,
    ) -> Result<Self> {
        ensure!(
            matches!(&event.operation,Operation::Native{opcode:0x7c,operands} if operands.as_slice()==[5,0,0,0,255,255,0,0]),
            "unsupported LUCA SoftFilter request"
        );
        let tasks = game.scripts.open(18, cx)?;
        let names = read_all(&*tasks, 4096)?;
        ensure!(
            names.split(|&b| b == 0).nth(4) == Some(b"task::SoftFilter".as_slice()),
            "unexpected LUCA soft filter task"
        );
        Ok(Self {
            client: cx.client,
            event,
            payload: Payload::SoftFilter,
        })
    }
    pub(crate) fn noise(event: Event, game: &crate::Harmonia, cx: &DecodeContext) -> Result<Self> {
        let Operation::Native {
            opcode: 0x7c,
            operands,
        } = &event.operation
        else {
            bail!("expected LUCA TASK")
        };
        let task = noise::Request::parse(operands)?;
        let tasks = game.scripts.open(18, cx)?;
        let names = read_all(&*tasks, 4096)?;
        ensure!(
            names.split(|&b| b == 0).nth(3) == Some(b"task::CollapseNoise".as_slice()),
            "unexpected LUCA noise task"
        );
        Ok(Self {
            client: cx.client,
            event,
            payload: Payload::Noise(task),
        })
    }
    pub(crate) fn sandstorm(
        event: Event,
        game: &crate::Harmonia,
        parts: &dyn Archive,
        cx: &DecodeContext,
    ) -> Result<Self> {
        let Operation::Native {
            opcode: 0x7c,
            operands,
        } = &event.operation
        else {
            bail!("expected LUCA TASK")
        };
        ensure!(
            operands.as_slice() == [2, 0, 0, 2, 255, 255, 2, 0],
            "unsupported LUCA TASK layout"
        );
        let tasks = game.scripts.open(18, cx)?;
        let names = read_all(&*tasks, 4096)?;
        ensure!(
            names.split(|&b| b == 0).nth(1) == Some(b"task::SandStorm".as_slice()),
            "unexpected LUCA TASK table"
        );
        let images = storm_images(parts, cx)?;
        Ok(Self {
            client: cx.client,
            event,
            payload: Payload::Storm(images),
        })
    }

    pub(crate) fn command(event: Event, cx: &DecodeContext, lb_en: bool) -> Result<Self> {
        cx.check_cancelled()?;
        let payload = match &event.operation {
            Operation::Native {
                opcode: crate::profile::LB_MOVE2,
                operands,
            } if lb_en => {
                let &[g, i, _, _, _, xl, xh, yl, yh] = operands.as_slice() else {
                    bail!("invalid LB_EN MOVE2")
                };
                let address = if (g as i8) < 0 {
                    None
                } else {
                    Some(Address::new(g as i8, i as i8)?)
                };
                Payload::Secondary(
                    address,
                    [i16::from_le_bytes([xl, xh]), i16::from_le_bytes([yl, yh])],
                )
            }
            Operation::Native {
                opcode: 0x63,
                operands,
            } => {
                let &[g, i, 0, 0, 0, 0, 0x80, 7, lo, hi] = operands.as_slice() else {
                    bail!("unsupported LUCA UVWH layout")
                };
                let height = u16::from_le_bytes([lo, hi]);
                ensure!((1..=1080).contains(&height), "invalid LUCA UVWH height");
                Payload::Crop(Address::new(g as i8, i as i8)?, height)
            }
            Operation::Native {
                opcode: 0x3c,
                operands,
            } => {
                let &[g, i, lo, hi, 0, 0, 0, 0, a, b] = operands.as_slice() else {
                    bail!("unsupported LUCA ROT layout")
                };
                let frames = u16::from_le_bytes([lo, hi]);
                ensure!(frames <= i16::MAX as u16, "negative LUCA rotation duration");
                Payload::Rotation(
                    Address::new(g as i8, i as i8)?,
                    frames,
                    i16::from_le_bytes([a, b]),
                )
            }
            Operation::Native {
                opcode: 0x45,
                operands,
            } if operands.first() == Some(&255) => {
                let (a, control) = plane::parse(0x45, operands)?;
                Payload::Plane(a, control)
            }
            Operation::Native {
                opcode: op @ (0x3d | 0x42 | 0x53 | 0x55),
                operands,
            } => {
                let (a, control) = plane::parse(*op, operands)?;
                Payload::Plane(a, control)
            }
            Operation::Native {
                opcode: 0x4f,
                operands,
            } => {
                let &[255, index @ 1..=3, a, b, c, d, e, f, g, h] = operands.as_slice() else {
                    bail!("unsupported LUCA SCISSOR layout")
                };
                let rect = [[a, b], [c, d], [e, f], [g, h]].map(u16::from_le_bytes);
                validate_clip(rect)?;
                Payload::Scissor(Address::screen(index), rect)
            }
            Operation::Native {
                opcode: 0x3b,
                operands,
            } => {
                let &[g, i] = operands.as_slice() else {
                    bail!("unsupported LUCA MOVE_SKIP options")
                };
                Payload::SkipMove(Address::new(g as i8, i as i8)?)
            }
            Operation::Native {
                opcode: 0x56,
                operands,
            } => {
                let &[g, i, 0, 0, lo, hi] = operands.as_slice() else {
                    bail!("unsupported LUCA timed SPLINE")
                };
                Payload::SplineEnd(
                    Address::new(g as i8, i as i8)?,
                    u16::from_le_bytes([lo, hi]),
                )
            }
            Operation::Native {
                opcode: 0x5d,
                operands,
            } => {
                let &[g, i, h, j] = operands.as_slice() else {
                    bail!("unsupported LUCA SWAP options")
                };
                Payload::Swap(
                    Address::new(g as i8, i as i8)?,
                    Address::new(h as i8, j as i8)?,
                )
            }
            Operation::Native {
                opcode: 0x50,
                operands,
            } => {
                let &[g, i, 0, 0] = operands.as_slice() else {
                    bail!("unsupported LUCA DELAY layout")
                };
                Payload::ClearDelay(Address::new(g as i8, i as i8)?)
            }
            Operation::Native {
                opcode: 0x39,
                operands,
            } => Payload::Arc(arc::ArcMotion::parse(operands)?),
            Operation::Native {
                opcode: 0x5c,
                operands,
            } if operands.as_slice() == [0, 0, 2, 0] => Payload::VerticalDrift(Address(0)),
            Operation::Native {
                opcode: op @ (0x40 | 0x41),
                operands,
            } => Payload::Shake(*op, operands.clone()),
            Operation::Native {
                opcode: 0x57,
                operands,
            } => {
                let &[g, i, ref rest @ ..] = operands.as_slice() else {
                    bail!("short LUCA DISP")
                };
                ensure!(g < 8 && rest.len() <= 1, "invalid LUCA DISP");
                Payload::Display(
                    g as i8,
                    i as i8,
                    rest.first().copied().unwrap_or(0) & 1 != 0,
                )
            }
            Operation::Native {
                opcode:
                    op @ (0x43..=0x47
                    | 0x51
                    | 0x58
                    | 0x64
                    | 0x52
                    | 0x54
                    | 0x5a..=0x5c
                    | 0x60..=0x62
                    | 0x65
                    | 0x66),
                operands,
            } => Payload::Effect(effects::Effect::parse(*op, operands)?),
            Operation::Native {
                opcode: 0x88,
                operands,
            } => Payload::Zoom(quake::Zoom::parse(operands)?),
            Operation::Native {
                opcode: crate::profile::LB_QUAKE,
                operands,
            } if lb_en => {
                let (address, quake) = quake::Quake::sg(operands)?;
                Payload::SgQuake(address, quake)
            }
            Operation::Native {
                opcode: 0x6a,
                operands,
            } => Payload::Quake(quake::Quake::parse(operands)?),
            Operation::Native {
                opcode: 0x36,
                operands,
            } => {
                let &[group, index] = operands.as_slice() else {
                    bail!("unsupported LUCA STOP layout")
                };
                Payload::Stop(group as i8, index as i8)
            }
            Operation::Scene(Scene::Draw {
                frames,
                effect: effect @ (3 | 10002),
                option: 0,
            }) if (*effect == 10002) == lb_en => {
                // Win64 0x111BE0 draws the remaining OLD scene from the
                // right edge of each 60 px band. There is an extra offscreen
                // iteration at x=1920. In tenths of a pixel the first new
                // column opens after (32+2)*10 - 32*8 = 84 out of 920.
                // LB_EN 0x4B3A70 -> 0x4556A0. 42 full 30px strips
                // and a partial strip, traversed from right to left.
                let mask = if *effect == 10002 {
                    crysirror_image::sprite_alpha::staggered_blinds(1280, 30, 104, 10, 8, 720)?
                } else {
                    crysirror_image::sprite_alpha::staggered_blinds(1920, 60, 84, 10, 8, 920)?
                };
                Payload::Blinds(
                    *frames,
                    Arc::new(RgbaImage::new(
                        cx.client,
                        [mask.width, mask.height],
                        mask.rgba.into(),
                    )?),
                )
            }
            Operation::Scene(scene) => Payload::Command(*scene),
            Operation::Wait(frames) => Payload::Wait(*frames),
            _ => bail!("not a LUCA scene operation"),
        };
        Ok(Self {
            client: cx.client,
            event,
            payload,
        })
    }
}

impl<'a> Pictures<'a> {
    pub fn new(
        other: &'a dyn Archive,
        movies: &'a dyn Archive,
        banks: &[&'a dyn Archive],
    ) -> Result<Self> {
        let mut by_id = BTreeMap::new();
        for (bank, is_movie) in [(other, false), (movies, true)]
            .into_iter()
            .chain(banks.iter().map(|&b| (b, false)))
        {
            for entry in bank.entries() {
                ensure!(
                    by_id.insert(entry.id, (bank, is_movie)).is_none(),
                    "ambiguous LUCA picture {}",
                    entry.id
                );
            }
        }
        Ok(Self {
            by_id,
            other,
            preloads: None,
            lb_en: false,
        })
    }

    pub(crate) fn with_lb_en(mut self, lb_en: bool) -> Self {
        self.lb_en = lb_en;
        self
    }

    pub(crate) fn with_preloads(mut self, preloads: &'a Preloads) -> Self {
        self.preloads = Some(preloads);
        self
    }

    pub fn accepts(op: &Operation) -> bool {
        matches!(
            op,
            Operation::Media(Media::Image(_) | Media::Update(_) | Media::Opening(_))
                | Operation::Native {
                    opcode: crate::profile::LB_MOVE2 | 0x36
                        | 0x39 | 0x3b
                        | 0x3c
                        | 0x3d | 0x40..=0x47 | 0x51 | 0x53 | 0x55 | 0x64
                        | 0x4b
                        | 0x4f
                        | 0x50
                        | 0x52
                        | 0x54
                        | 0x56..=0x58 | 0x5a..=0x5d | 0x60..=0x63 | 0x65..=0x67 | 0x6a | 0x88 | crate::profile::LB_QUAKE,
                    ..
                }
                | Operation::Scene(_)
                | Operation::Wait(_)
        )
    }

    pub fn prepare(
        &self,
        event: Event,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Prepared> {
        cx.check_cancelled()?;
        let payload = match &event.operation {
            Operation::Native {
                opcode: 0x67,
                operands,
            } => {
                let &[g, i, id, 0] = operands.as_slice() else {
                    bail!("unsupported LUCA TONECURVE layout")
                };
                let address = Address::new(g as i8, i as i8)?;
                let table = if id == 0 {
                    None
                } else {
                    let (bank, _) = self.by_id.get(&64000).context("missing LUCA PARTS")?;
                    Some(curve::prepare(*bank, id, cx)?)
                };
                Payload::Curve(address, id, table)
            }
            Operation::Native {
                opcode: 0x4b,
                operands,
            } => {
                let &[13, 0, a, b, c, d] = operands.as_slice() else {
                    bail!("unsupported LUCA WIPE layout")
                };
                let id = u32::from(u16::from_le_bytes([a, b]));
                let frames = u16::from_le_bytes([c, d]);
                ensure!(
                    (25001..=25006).contains(&id) && (1..=32767).contains(&frames),
                    "unsupported LUCA WIPE parameters"
                );
                let image = read_cz(self.other, id, cx)?;
                let place = image.placement().context("missing LUCA WIPE extent")?;
                ensure!(
                    image.size() == [1920, 1080]
                        && place.visible == image.size()
                        && place.origin == [0, 0]
                        && place.canvas == image.size(),
                    "unsupported LUCA WIPE mask"
                );
                let surface = image.index_mask()?;
                Payload::Wipe(
                    frames,
                    Arc::new(RgbaImage::new(
                        cx.client,
                        place.visible,
                        surface.rgba.into(),
                    )?),
                )
            }
            Operation::Media(Media::Image(load)) => {
                // Native solid-color entries registered at RVA 0x2D5430.
                if let Some(color) = solid(load.id) {
                    ensure!(
                        load.options.iter().all(|&n| n == 0),
                        "unsupported solid placement"
                    );

                    Payload::Solid(Address::new(load.slot, load.mode)?, color, load.id)
                } else {
                    let (bank, is_movie) = *self
                        .by_id
                        .get(&u32::from(load.id))
                        .with_context(|| format!("missing or special LUCA image {}", load.id))?;
                    if let Some((key, plane)) = sequence::placement(load.id) {
                        let address = Address::new(load.slot, load.mode)?;
                        let valid = match plane {
                            0 => load.options.iter().all(|&v| v == 0),
                            _ => load.options == [plane],
                        };
                        ensure!(
                            address.order() == key && valid,
                            "unsupported LUCA sequence placement"
                        );
                        Payload::Sequence(
                            address,
                            plane,
                            sequence::Frames::prepare(self.other, load.id, cx, IMAGE_BUDGET)?,
                        )
                    } else if is_movie {
                        Payload::Movie(
                            Address::new(load.slot, load.mode)?,
                            MovieSource::prepare(load, bank, cx)?,
                        )
                    } else {
                        Payload::Bitmaps(vec![self.bitmap(load, bank, language, cx)?])
                    }
                }
            }
            Operation::Media(Media::Update(load)) => {
                // Presentation case 30 uses -32768 for preserved X/Y and
                // 32767 for the existing word. The last flag tests the live ID.
                let conditional = match load.options.as_slice() {
                    [] => false,
                    [0, 0, 0, 0, 0, 0xc7, 0, 0, 0, 0xc7, 0xff, 0x7f, 1] => true,
                    _ => bail!("unsupported LUCA IMAGEUPDATE overrides"),
                };
                let &(bank, movie) = self
                    .by_id
                    .get(&u32::from(load.id))
                    .context("LUCA update image")?;
                ensure!(!movie, "unsupported movie update");
                let base = ImageLoad {
                    slot: load.slot,
                    mode: load.mode,
                    id: load.id,
                    options: vec![],
                };
                Payload::Update(self.bitmap(&base, bank, language, cx)?, conditional)
            }
            Operation::Media(Media::Opening(opening)) => {
                let pair = opening.images(self.other, language)?;
                Payload::Bitmaps(
                    pair.iter()
                        .map(|load| self.bitmap(load, self.other, language, cx))
                        .collect::<Result<_>>()?,
                )
            }
            op if Self::accepts(op) => return Prepared::command(event, cx, self.lb_en),
            _ => bail!("not a LUCA presentation request at {:?}", event.location),
        };
        cx.check_cancelled()?;
        Ok(Prepared {
            client: cx.client,
            event,
            payload,
        })
    }
}

pub(super) fn validate_clip([x, y, w, h]: [u16; 4]) -> Result<()> {
    ensure!(
        w > 0
            && h > 0
            && u32::from(x) + u32::from(w) <= 1920
            && u32::from(y) + u32::from(h) <= 1080,
        "invalid LUCA screen clip"
    );
    Ok(())
}

pub(super) fn display_position(offsets: [f32; 2]) -> Result<[f32; 2]> {
    let xy = offsets.map(position);
    ensure!(
        xy.iter()
            .all(|n| n.is_finite() && *n != -32768. && n.abs() <= 65535.),
        "unsupported LUCA IMAGELOAD position"
    );
    Ok(xy)
}

// 0x189E40 cases 107/108. A Machine owns decoded resources for one
// language and client. Only the resource worker populates or evicts them.
#[derive(Default)]
pub(crate) struct Preloads(BTreeMap<u16, (Placement, Arc<RgbaImage>)>);
impl Preloads {
    pub(crate) fn update(
        &mut self,
        pictures: &Pictures<'_>,
        language: Language,
        cx: &DecodeContext,
        opcode: u8,
        mut args: &[u8],
    ) -> Result<()> {
        let mode = if args.is_empty() {
            0
        } else {
            crate::script::word(&mut args)?
        };
        let count = if args.is_empty() {
            0
        } else {
            crate::script::word(&mut args)? as usize
        };
        let audio = opcode == 0x86 && mode == 1;
        ensure!(
            opcode == 0x85 || mode <= 1,
            "unsupported LUCA preload bank {mode}"
        );
        ensure!(
            args.len() == count * if audio { 4 } else { 2 },
            "invalid LUCA preload list"
        );
        // Audio streams have no retained file cache in this adapter.
        if audio {
            return Ok(());
        }
        let mut staged = BTreeMap::new();
        let size = |p: Placement| p.visible[0] as u64 * p.visible[1] as u64 * 4;
        let mut bytes: u64 = self.0.values().map(|(p, _)| size(*p)).sum();
        for _ in 0..count {
            cx.check_cancelled()?;
            let id = crate::script::word(&mut args)?;
            if opcode == 0x86 {
                self.0.remove(&id);
            } else if !self.0.contains_key(&id) && !staged.contains_key(&id) {
                let &(bank, movie) = pictures
                    .by_id
                    .get(&u32::from(id))
                    .context("missing LUCA prefetch texture")?;
                ensure!(
                    !movie && sequence::placement(id).is_none(),
                    "LUCA prefetch requires a still"
                );
                let entry = decoded(bank, id, language, cx)?;
                bytes += size(entry.0);
                ensure!(
                    bytes <= IMAGE_BUDGET as u64,
                    "LUCA prefetch budget exceeded"
                );
                staged.insert(id, entry);
            }
        }
        self.0.append(&mut staged);
        Ok(())
    }
}

fn decoded(
    bank: &dyn Archive,
    id: u16,
    language: Language,
    cx: &DecodeContext,
) -> Result<(Placement, Arc<RgbaImage>)> {
    let id = localized_id(bank, u32::from(id), language)?;
    let (place, surface) = picture(bank, id, cx)?;
    let image = Arc::new(RgbaImage::new(
        cx.client,
        place.visible,
        surface.rgba.into(),
    )?);
    Ok((place, image))
}

impl Pictures<'_> {
    pub(crate) fn after_movie(
        &self,
        event: Event,
        id: u16,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Prepared> {
        let payload = if let Some(color) = solid(id) {
            Payload::Solid(Address(0), color, id)
        } else {
            Payload::Bitmaps(vec![self.still(id, language, cx)?])
        };
        Ok(Prepared {
            client: cx.client,
            event,
            payload,
        })
    }

    pub(crate) fn still(&self, id: u16, language: Language, cx: &DecodeContext) -> Result<Bitmap> {
        let &(bank, is_movie) = self
            .by_id
            .get(&u32::from(id))
            .with_context(|| format!("missing LUCA still {id}"))?;
        ensure!(
            !is_movie && sequence::placement(id).is_none(),
            "expected LUCA still {id}"
        );
        self.bitmap(
            &ImageLoad {
                slot: 0,
                mode: 0,
                id,
                options: vec![],
            },
            bank,
            language,
            cx,
        )
    }
    pub(super) fn bitmap(
        &self,
        load: &ImageLoad,
        bank: &dyn Archive,
        language: Language,
        cx: &DecodeContext,
    ) -> Result<Bitmap> {
        let address = Address::new(load.slot, load.mode)?;
        let mut plane = 0;
        let [x, y] = match load.options.as_slice() {
            [] | [0] => [0., 0.],
            [id @ 0..=3, 0, rest @ ..] if rest.len() == 8 => {
                plane = *id;
                let offsets = [
                    f32::from_le_bytes(rest[..4].try_into()?),
                    f32::from_le_bytes(rest[4..].try_into()?),
                ];
                display_position(offsets)?
            }
            _ => bail!("unsupported LUCA IMAGELOAD options"),
        };
        let (place, image) = match self.preloads.and_then(|preloads| preloads.0.get(&load.id)) {
            Some(pair) => pair.clone(),
            None => decoded(bank, load.id, language, cx)?,
        };
        let [w, h] = place.visible;
        let [cw, ch] = place.canvas;
        ensure!(
            cw > 0 && ch > 0 && cw <= 8192 && ch <= 8192,
            "unsupported LUCA virtual canvas"
        );
        let scale = if self.lb_en { 1.5 } else { 1. };
        // display_position has already converted logical script units.
        let rect = [
            x + scale * f32::from(place.origin[0]) + (1920. - scale * cw as f32) * 0.5,
            y + scale * f32::from(place.origin[1]) + (1080. - scale * ch as f32) * 0.5,
            scale * w as f32,
            scale * h as f32,
        ];
        Ok(Bitmap {
            id: load.id,
            address,
            plane,
            pivot: [960. + x - rect[0], 540. + y - rect[1]],
            rect,
            image,
        })
    }
}
use crysirror_image::{ImageSurface, keyed_over::keyed_over, luca_cz::Placement};

pub(crate) fn read_cz(bank: &dyn Archive, id: u32, cx: &DecodeContext) -> Result<CzImage> {
    let reader = bank.open(id, cx)?;
    let bytes = read_all(
        &*reader,
        cx.limits
            .max_entry_size
            .min(crysirror_image::MAX_DECODED_BYTES as u64),
    )?;
    cx.check_cancelled()?;
    CzImage::decode(&bytes)
}

fn decode(bank: &dyn Archive, id: u32, cx: &DecodeContext) -> Result<(Placement, ImageSurface)> {
    let image = read_cz(bank, id, cx)?;
    let place = image.placement().context("unsupported LUCA CZ placement")?;
    let surface = if image.size() == place.visible {
        image.into_surface()?
    } else {
        image.region([0, 0], place.visible)?
    };
    cx.check_cancelled()?;
    Ok((place, surface))
}

// A linked image is a partial update of its named base, independent of
// whichever expression was on screen before the command (RVA 0x1E9FF0).
pub(crate) fn picture(
    bank: &dyn Archive,
    id: u32,
    cx: &DecodeContext,
) -> Result<(Placement, ImageSurface)> {
    let (place, patch) = decode(bank, id, cx)?;
    let Some(base) = bank.entry_metadata(id)["luca_link"].as_u64() else {
        return Ok((place, patch));
    };
    let base = u32::try_from(base)?;
    ensure!(
        bank.entry_metadata(base)["luca_link"].is_null(),
        "nested LUCA image link"
    );
    let (whole, mut surface) = decode(bank, base, cx)?;
    let at = [0, 1].map(|i| i32::from(place.origin[i]) - i32::from(whole.origin[i]));
    ensure!(
        whole.canvas == place.canvas
            && (0..2).all(|i| at[i] >= 0 && at[i] as u32 + place.visible[i] <= whole.visible[i]),
        "LUCA patch outside base"
    );
    keyed_over(&mut surface, None, &patch, None, at)?;
    Ok((whole, surface))
}

// The directory marks the base of a language triplet. Other names that
// happen to end in _en or _zc can be separate, explicitly selected assets.
pub(crate) fn localized_id(bank: &dyn Archive, id: u32, language: Language) -> Result<u32> {
    let Some(n) = bank.entry_metadata(id)["luca_variants"].as_u64() else {
        return Ok(id);
    };
    ensure!(n == 3, "unsupported LUCA image variants {n}");
    let (offset, suffix) = match language {
        Language::Japanese => return Ok(id),
        Language::English => (1, "_en"),
        Language::SimplifiedChinese => (2, "_zc"),
    };
    let base = bank
        .entries()
        .iter()
        .find(|e| e.id == id)
        .context("missing LUCA base image")?;
    let variant = bank
        .resolve(&format!("{}{suffix}", base.path))
        .context("missing LUCA language variant")?;
    ensure!(
        id.checked_add(offset) == Some(variant),
        "unexpected LUCA language order"
    );
    Ok(variant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_colors_preserve_alpha_and_reject_invalid_tables() -> Result<()> {
        let record = [12, 0, 0x20, 1, 3, 0, 0x4c, 0xfe, 192, 1, 2, 3];
        assert_eq!(color_bg(&record, 65100)?, [1, 2, 3, 192]);
        assert!(color_bg(&record, 65101).is_err());
        assert!(color_bg(&record[..11], 65100).is_err());
        assert!(color_bg(&[record, record].concat(), 65100).is_err());
        let mut other = record;
        other[2] = 0x21;
        assert!(color_bg(&other, 65100).is_err());
        Ok(())
    }
}
