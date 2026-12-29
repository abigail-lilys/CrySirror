// SPDX-License-Identifier: MPL-2.0
//! Framing, object lifetime, graphics state stack and drawing instructions.
use super::objects::Object;
use super::*;
#[path = "gdi.rs"]
mod gdi;

#[derive(Clone)]
struct State {
    world: Affine2,
    page: Affine2,
    copy: bool,
    aa: bool,
    smooth: bool,
    clip: Option<Region>,
    origin: Point,
    pen: Option<u32>,
    brush: Option<u32>,
}
impl State {
    fn matrix(&self) -> Result<Affine2> {
        geo::append_affine(self.world, self.page)
    }
    fn multiply(&mut self, m: Affine2, flags: u16) -> Result<()> {
        self.world = if flags & 0x2000 == 0 {
            geo::append_affine(m, self.world)?
        } else {
            geo::append_affine(self.world, m)?
        };
        Ok(())
    }
}
struct Reader<'a> {
    layout: &'a MetafileLayout<'a>,
    depth: usize,
    state: State,
    stack: Vec<(u32, State)>,
    objects: BTreeMap<u32, (Object, usize)>,
    continued: Option<(u16, usize, Vec<u8>)>,
    recording: Recording,
    dpi: Option<[u32; 2]>,
    effect: Option<effects::Effect>,
    done: bool,
    records: usize,
    expanded: std::cell::Cell<usize>,
}
pub(super) fn decode(bytes: &[u8], depth: usize, layout: &MetafileLayout<'_>) -> Result<Recording> {
    ensure!(
        depth <= MAX_DEPTH && bytes.len() <= MAX_BYTES,
        "metafile nesting or size limit"
    );
    let mut file = Input(bytes);
    ensure!(file.dword()? == 1, "missing EMR_HEADER");
    let header = file.count(bytes.len())?;
    ensure!(header >= 88 && header % 4 == 0, "invalid EMF header size");
    let bounds = [
        file.dword()? as i32,
        file.dword()? as i32,
        file.dword()? as i32,
        file.dword()? as i32,
    ];
    let frame = [
        file.dword()? as i32,
        file.dword()? as i32,
        file.dword()? as i32,
        file.dword()? as i32,
    ];
    ensure!(
        file.dword()? == EMF && file.dword()? == 0x10000,
        "invalid EMF signature"
    );
    let total = file.count(bytes.len())?;
    let count = file.count(MAX_RECORDS)?;
    ensure!(total >= header && count >= 2, "invalid EMF record count");
    file.take(16)?;
    let pixels = [file.dword()?, file.dword()?];
    let mm = [file.dword()?, file.dword()?];
    // GDI can leave the GDI-only bounds empty in an EMF+ Only file.
    // In that case recover pixel bounds from the frame in 0.01 mm.
    let mut size = [0; 2];
    let mut origin = [0.; 2];
    for axis in 0..2 {
        let extent = i64::from(bounds[axis + 2]) - i64::from(bounds[axis]) + 1;
        if extent > 0 {
            size[axis] = u32::try_from(extent)?;
            origin[axis] = bounds[axis] as f32;
        } else {
            ensure!(mm[axis] > 0 && pixels[axis] > 0, "invalid EMF device size");
            let scale = f64::from(pixels[axis]) / (100. * f64::from(mm[axis]));
            let extent = f64::from(frame[axis + 2]) - f64::from(frame[axis]);
            size[axis] = (extent * scale).round() as u32;
            origin[axis] = (f64::from(frame[axis]) * scale).round() as f32;
        }
    }
    crate::rgba_len(size[0], size[1])?;
    let mut reader = Reader {
        layout,
        depth,
        state: State {
            world: IDENTITY,
            page: IDENTITY,
            copy: false,
            aa: false,
            smooth: true,
            clip: None,
            origin: [0.; 2],
            pen: None,
            brush: None,
        },
        stack: vec![],
        objects: BTreeMap::new(),
        continued: None,
        recording: Recording::default(),
        dpi: None,
        effect: None,
        done: false,
        records: 0,
        expanded: Default::default(),
    };
    reader.recording.origin = origin;
    reader.recording.intrinsic = Some(size);
    let mut dc = false;
    let mut plain = Vec::new();
    let mut plus = false;
    file = Input(&bytes[header..total]);
    for i in 1..count {
        let record = file.0;
        let kind = file.dword()?;
        let length = file.count(MAX_BYTES)?;
        ensure!(length >= 8 && length % 4 == 0, "invalid EMF record size");
        let mut body = Input(file.take(length - 8)?);
        if (!plus || dc) && !matches!(kind, 14 | 70) {
            plain.push((kind, &record[..length]));
        }
        if kind == 70 {
            let n = body.count(MAX_BYTES)?;
            let mut comment = Input(body.take(n)?);
            if n >= 4 && comment.dword()? == PLUS {
                if dc {
                    let previous = reader.state.clone();
                    reader.state.copy = false;
                    reader.state.world = reader.state.matrix()?;
                    reader.state.page = IDENTITY;
                    gdi::replay(&mut reader, std::mem::take(&mut plain), pixels, mm)?;
                    reader.state = previous;
                } else {
                    plain.clear();
                }
                plus = true;
                while !comment.0.is_empty() {
                    let tag = comment.word()?;
                    dc = tag == 0x4004;
                    let flags = comment.word()?;
                    let size = comment.count(MAX_BYTES)?;
                    let payload = comment.count(MAX_BYTES)?;
                    ensure!(
                        size >= 12
                            && size % 4 == 0
                            && payload <= size - 12
                            && size - 12 - payload <= 3,
                        "invalid EMF+ record size"
                    );
                    let data = &comment.take(size - 12)?[..payload];
                    reader
                        .record(tag, flags, Input(data))
                        .with_context(|| format!("EMF+ record {tag:#06x}"))?;
                }
            }
        }
        ensure!((kind == 14) == (i + 1 == count), "misplaced EMR_EOF");
        if kind == 14 {
            ensure!(length >= 20, "short EMR_EOF");
        }
    }
    if !plus {
        gdi::replay(&mut reader, plain, pixels, mm)?;
        reader.done = true;
    }
    ensure!(
        file.0.is_empty() && reader.done && reader.continued.is_none(),
        "incomplete EMF+ stream"
    );
    reader.recording.intrinsic = Some(size);
    reader.recording.origin = origin;
    Ok(reader.recording)
}

impl Reader<'_> {
    fn get(&self, id: u32) -> Result<&Object> {
        let (item, bytes) = self.objects.get(&id).context("missing EMF+ object")?;
        // Repeated use of a large path or gradient must not multiply its
        // retained memory without bound.
        let total = self.expanded.get().saturating_add(*bytes);
        ensure!(total <= MAX_BYTES * 2, "EMF+ expanded object budget");
        self.expanded.set(total);
        Ok(item)
    }
    fn object(&mut self, flags: u16, mut r: Input) -> Result<()> {
        let id = u32::from(flags & 255);
        let kind = (flags >> 8) & 127;
        ensure!(id < 64, "EMF+ object ID out of range");
        let key = flags & 0x7fff;
        let more = flags & 0x8000 != 0;
        let size = if more {
            Some(r.count(MAX_BYTES)?)
        } else {
            None
        };
        let mut combined;
        let data = if let Some((prior, n, bytes)) = self.continued.take() {
            ensure!(
                prior == key && size.is_none_or(|s| s == n),
                "invalid object continuation"
            );
            combined = bytes;
            ensure!(combined.len() + r.0.len() <= n + 3, "oversized EMF+ object");
            combined.extend_from_slice(r.0);
            if more {
                self.continued = Some((key, n, combined));
                return Ok(());
            }
            combined.get(..n).context("truncated continued object")?
        } else if let Some(n) = size {
            ensure!(n > r.0.len(), "invalid EMF+ object length");
            self.continued = Some((key, n, r.0.to_vec()));
            return Ok(());
        } else {
            r.0
        };
        let item = objects::parse(
            kind,
            data,
            self.depth,
            self.layout,
            self.dpi.context("missing DPI")?[1],
        )?;
        if matches!(item, Object::Fill(..)) {
            self.state.brush = Some(id);
        }
        if matches!(item, Object::Stroke(..)) {
            self.state.pen = Some(id);
        }
        self.objects.insert(id, (item, data.len()));
        Ok(())
    }
    fn path(
        &mut self,
        cmds: Vec<Cmd>,
        odd: bool,
        fill: Option<Brush>,
        stroke: Option<Pen>,
        source: Option<Bitmap>,
        matrix: Affine2,
    ) -> Result<()> {
        if cmds.is_empty() {
            return Ok(());
        }
        let mut fill = fill;
        let mut stroke = stroke;
        let mut source = source;
        // Hatch phase is fixed in device space. A shifted hatch is stored as
        // a tile so that the origin survives EMF+ serialization.
        let [x, y] = self.state.origin;
        if [x, y] != [0.; 2] && source.is_none() {
            for paint in fill
                .iter_mut()
                .chain(stroke.iter_mut().map(|pen| &mut pen.brush))
            {
                let Brush::Hatch { style, fore, back } = paint else {
                    continue;
                };
                let mut tile = Vec::with_capacity(256);
                for row in style.rows() {
                    for bit in 0..8 {
                        tile.extend_from_slice(if row & (128 >> bit) != 0 { fore } else { back });
                    }
                }
                let size = [8, 8];
                source = Some((
                    ImageInput::Encoded {
                        name: "hatch".into(),
                        bytes: crate::encode_png_pixels(8, 8, &tile)?.into(),
                        size,
                    },
                    size,
                ));
                *paint = Brush::Texture {
                    id: 0,
                    source: [0., 0., 8., 8.],
                    wrap: Wrap::Tile,
                    transform: geo::append_affine(
                        geo::translation(x.rem_euclid(8.), y.rem_euclid(8.))?,
                        geo::invert_affine(matrix).context("invalid hatch transform")?,
                    )?,
                    smoothing: false,
                };
                break;
            }
        }
        let count = cmds.len();
        let node = VectorNode::Path {
            commands: cmds,
            transform: matrix,
            fill,
            stroke,
            even_odd: odd,
            anti_alias: self.state.aa,
        };
        self.recording.append(vec![node], source, IDENTITY)?;
        if self.state.copy {
            let rec = &mut self.recording;
            let (n, c) = self.state.clip.as_ref().map_or((0, 0), Region::cost);
            rec.nodes += n + 3;
            rec.commands += c + count;
            ensure!(
                rec.nodes <= MAX_NODES && rec.commands <= MAX_COMMANDS,
                "source copy expansion limit"
            );
            let pass = rec.passes.last_mut().context("empty copy pass")?;
            pass.copies.insert(pass.nodes.len() - 1);
        }
        if let Some(clip) = &self.state.clip {
            let rec = &mut self.recording;
            let (n, c) = clip.cost();
            rec.nodes += n;
            rec.commands += c;
            ensure!(
                rec.nodes <= MAX_NODES && rec.commands <= MAX_COMMANDS,
                "recording clip budget"
            );
            let pass = rec.passes.last_mut().context("missing recording pass")?;
            pass.clips.insert(pass.nodes.len() - 1, clip.clone());
        }
        Ok(())
    }
    fn clip(&mut self, tag: u16, flags: u16, mut r: Input) -> Result<()> {
        let id = u32::from(flags & 255);
        let region = match tag {
            0x4032 => Region::path(geo::gdi_rectangle(r.floats()?), false)?,
            0x4033 => {
                let Object::Path(cmds, odd) = self.get(id)? else {
                    bail!("clip path expected")
                };
                Region::path(cmds.clone(), *odd)?
            }
            0x4034 => {
                let Object::Region(region) = self.get(id)? else {
                    bail!("clip region expected")
                };
                region.clone()
            }
            _ => unreachable!(),
        }
        .mapped(self.state.matrix()?)?;
        let a = self.state.clip.take().unwrap_or_else(Region::infinite);
        self.state.clip = Some(a.combine(u32::from(flags >> 8 & 15), region)?);
        Ok(())
    }
    fn shape(&mut self, tag: u16, flags: u16, mut r: Input) -> Result<()> {
        let id = u32::from(flags & 255);
        let is_fill = matches!(
            tag,
            0x400a | 0x400c | 0x400e | 0x4010 | 0x4013 | 0x4014 | 0x4016
        );
        let mut style = None;
        let (fill, mut stroke, source) = if is_fill {
            if flags & 0x8000 != 0 {
                (Some(Brush::Solid { color: r.color()? }), None, None)
            } else {
                let brush_id = r.dword()?;
                self.state.brush = Some(brush_id);
                let Object::Fill(brush, bitmap) = self.get(brush_id)? else {
                    bail!("brush expected")
                };
                (Some(brush.clone()), None, bitmap.clone())
            }
        } else {
            let pen = if tag == 0x4015 { r.dword()? } else { id };
            self.state.pen = Some(pen);
            let Object::Stroke(pen, bitmap, config) = self.get(pen)? else {
                bail!("pen expected")
            };
            style = Some(config.clone());
            (None, Some(pen.clone()), bitmap.clone())
        };
        let mut odd = flags & 0x2000 == 0;
        let mut commands = match tag {
            0x400a | 0x400b => {
                let count = r.count(MAX_COMMANDS / 5)?;
                let mut path = vec![];
                for _ in 0..count {
                    path.extend(geo::gdi_rectangle(r.rect(flags)?));
                }
                path
            }
            0x400e | 0x400f => geo::gdi_ellipse(r.rect(flags)?),
            0x4010..=0x4012 => {
                let [start, sweep] = r.floats()?;
                let rect = r.rect(flags)?;
                if tag == 0x4012 {
                    geo::gdi_arc(rect, start, sweep)
                } else {
                    geo::gdi_pie(rect, start, sweep)
                }
            }
            0x4013 => {
                let Object::Region(region) = self.get(id)? else {
                    bail!("fill region expected")
                };
                let m = self.state.matrix()?;
                let area = region.clone().mapped(m)?;
                let old = self.state.clip.take();
                self.state.clip = Some(match &old {
                    Some(clip) => clip.clone().combine(1, area)?,
                    None => area,
                });
                let result = self.path(region::plane(), false, fill, None, source, m);
                self.state.clip = old;
                return result;
            }
            0x4014 | 0x4015 => {
                let Object::Path(path, even_odd) = self.get(id)? else {
                    bail!("path expected")
                };
                odd = *even_odd;
                path.clone()
            }
            _ => {
                let tension = if matches!(tag, 0x4016..=0x4018) {
                    r.float()?
                } else {
                    0.
                };
                let range = if tag == 0x4018 {
                    Some((r.count(MAX_COMMANDS)?, r.count(MAX_COMMANDS)?))
                } else {
                    None
                };
                let n = r.count(MAX_COMMANDS)?;
                let pts = r.points(n, flags)?;
                match tag {
                    0x400c => geo::gdi_polygon(&pts),
                    0x400d if flags & 0x2000 != 0 => geo::gdi_polygon(&pts),
                    0x400d => geo::gdi_lines(&pts),
                    0x4016 | 0x4017 => geo::gdi_closed_curve(&pts, tension),
                    0x4018 => geo::gdi_curve(&pts, tension, range),
                    0x4019 => geo::gdi_beziers(&pts),
                    _ => bail!("unsupported drawing instruction"),
                }
            }
        };
        let mut matrix = self.state.matrix()?;
        if let (Some(style), Some(pen)) = (style, &mut stroke) {
            matrix = geo::append_affine(style.matrix, matrix)?;
            let decorations = style.prepare(&mut commands, pen)?;
            if !decorations.is_empty() {
                let brush = pen.brush.clone();
                self.path(commands, odd, fill, stroke, source.clone(), matrix)?;
                for cap in decorations {
                    if let Some((path, odd)) = cap.fill {
                        self.path(path, odd, Some(brush.clone()), None, source.clone(), matrix)?;
                    }
                    if let Some((path, line)) = cap.line {
                        self.path(path, false, None, Some(line), source.clone(), matrix)?;
                    }
                }
                return Ok(());
            }
        }
        self.path(commands, odd, fill, stroke, source, matrix)
    }
    fn text(&mut self, driver: bool, flags: u16, mut r: Input) -> Result<()> {
        let Object::Font(family, em, unit, style) = self.get(u32::from(flags & 255))? else {
            bail!("font expected")
        };
        let (brush, bitmap) = if flags & 0x8000 != 0 {
            (Brush::Solid { color: r.color()? }, None)
        } else {
            let Object::Fill(brush, bitmap) = self.get(r.dword()?)? else {
                bail!("text brush expected")
            };
            (brush.clone(), bitmap.clone())
        };
        let (format, alignment, bounds, text, glyphs) = if driver {
            let options = r.dword()?;
            let matrix = r.count(1)?;
            let count = r.count(65536)?;
            ensure!(options & !15 == 0 && count > 0, "invalid driver string");
            let values = (0..count).map(|_| r.word()).collect::<Result<Vec<_>>>()?;
            let realized = options & 4 != 0;
            let positions = r.points(if realized { 1 } else { count }, 0)?;
            let matrix = if matrix == 1 { r.matrix()? } else { IDENTITY };
            (
                options & 2,
                [0, 0],
                [0.; 4],
                String::new(),
                Some(DriverGlyphs {
                    values,
                    positions,
                    cmap: options & 1 != 0,
                    realized,
                    matrix,
                }),
            )
        } else {
            let format_id = r.dword()?;
            let (format, alignment) = if format_id == u32::MAX {
                (0, [0, 0])
            } else {
                let Object::Format(f, a) = self.get(format_id)? else {
                    bail!("string format expected")
                };
                (*f, *a)
            };

            let n = r.count(1 << 18)?;
            let bounds = r.floats()?;
            let text = r.string(n)?;
            (format, alignment, bounds, text, None)
        };
        let scale = unit_scale(*unit, self.dpi.context("missing DPI")?[1])?;
        let run = (self.layout)(MetafileText {
            family: family.clone(),
            em: *em * scale,
            style: *style,
            text,
            bounds,
            alignment,
            no_wrap: format & 0x1000 != 0,
            rtl: format & 1 != 0,
            vertical: format & 2 != 0,
            driver: glyphs,
        })?;
        let m = geo::append_affine(
            geo::translation(run.origin[0], run.origin[1])?,
            self.state.matrix()?,
        )?;
        let stroke = (run.embolden > 0.).then(|| Pen {
            brush: brush.clone(),
            width: run.embolden,
            cap: Cap::Round,
            join: Join::Round,
            miter_limit: 1.,
            dash: vec![],
            dash_offset: 0.,
            start_cap: None,
            end_cap: None,
            inset: false,
            outset: false,
            side: 0,
            compound: vec![],
            min_device_width: 0.,
        });
        let old = self.state.clip.clone();
        if !driver && format & 0x4000 == 0 && bounds[2] > 0. && bounds[3] > 0. {
            let area =
                Region::path(geo::gdi_rectangle(bounds), false)?.mapped(self.state.matrix()?)?;
            self.state.clip = Some(match &old {
                Some(clip) => clip.clone().combine(1, area)?,
                None => area,
            });
        }
        let result = self.path(run.commands, false, Some(brush), stroke, bitmap, m);
        self.state.clip = old;
        result
    }
    fn draw_image(&mut self, tag: u16, flags: u16, mut r: Input) -> Result<()> {
        let Object::Image(bitmap) = self.get(u32::from(flags & 255))? else {
            bail!("image expected")
        };
        let mut bitmap = bitmap.clone();
        let attrs = r.dword()?;
        if attrs != u32::MAX {
            ensure!(
                matches!(self.get(attrs)?, Object::Attributes),
                "invalid image attributes"
            );
        }
        ensure!(r.dword()? == 2, "non-pixel source");
        let [sx, sy, w, h] = r.floats()?;
        ensure!(w > 0. && h > 0., "invalid image crop");
        let [a, b, c] = if tag == 0x401a {
            let [x, y, w, h] = r.rect(flags)?;
            [[x, y], [x + w, y], [x, y + h]]
        } else {
            ensure!(r.dword()? == 3, "invalid destination triangle");
            let pts = r.points(3, flags)?;
            [pts[0], pts[1], pts[2]]
        };
        let m = [
            (b[0] - a[0]) / w,
            (b[1] - a[1]) / w,
            (c[0] - a[0]) / h,
            (c[1] - a[1]) / h,
            a[0],
            a[1],
        ];
        let pad = if tag == 0x401b && flags & 0x2000 != 0 {
            let fx = self
                .effect
                .as_ref()
                .context("missing serialized image effect")?;
            let size = bitmap.1.map(|v| v + fx.padding * 2);
            crate::rgba_len(size[0], size[1])?;
            bitmap = (
                ImageInput::Process {
                    input: Box::new(bitmap.0),
                    effects: fx.data.clone(),
                },
                size,
            );
            fx.padding as f32
        } else {
            0.
        };
        let [bw, bh] = bitmap.1;
        let (x, y) = (sx.max(0.), sy.max(0.));
        let (cw, ch) = (
            (sx + w + 2. * pad).min(bw as f32) - x,
            (sy + h + 2. * pad).min(bh as f32) - y,
        );
        if cw <= 0. || ch <= 0. {
            return Ok(());
        }
        let fill = Brush::Texture {
            id: 0,
            source: [x, y, cw, ch],
            wrap: Wrap::Clamp,
            transform: IDENTITY,
            smoothing: self.state.smooth,
        };
        let m = geo::append_affine(geo::translation(x - sx - pad, y - sy - pad)?, m)?;
        self.path(
            geo::gdi_rectangle([0., 0., cw, ch]),
            true,
            Some(fill),
            None,
            Some(bitmap),
            geo::append_affine(m, self.state.matrix()?)?,
        )
    }
    // StrokeFillPath has no independent pen/brush definitions. In streams
    // that use it, approximate the current styles by their last object slots.
    fn stroke_fill(&mut self, flags: u16, r: Input) -> Result<()> {
        ensure!(r.0.is_empty(), "unknown StrokeFillPath payload");
        let id = u32::from(flags & 255);
        let Object::Path(path, odd) = self.get(id)? else {
            bail!("path expected")
        };
        let odd = *odd;
        let mut closed = vec![];
        for cmd in path {
            if matches!(cmd, Cmd::Move { .. }) && !matches!(closed.last(), None | Some(Cmd::Close))
            {
                closed.push(Cmd::Close);
            }
            closed.push(cmd.clone());
        }
        if !matches!(closed.last(), None | Some(Cmd::Close)) {
            closed.push(Cmd::Close);
        }
        let brush = self.state.brush.context("no current brush")?;
        let pen = self.state.pen.context("no current pen")?;
        // Use the normal shape path so transformed pens, textures and the
        // current clip work identically. Restore the original open path.
        let slot = self.objects.get_mut(&id).context("path missing")?;
        let old = std::mem::replace(&mut slot.0, Object::Path(closed, odd));
        let result = self
            .shape(0x4014, flags & 255, Input(&brush.to_le_bytes()))
            .and_then(|_| self.shape(0x4015, flags & 255, Input(&pen.to_le_bytes())));
        self.objects.get_mut(&id).context("path missing")?.0 = old;
        result
    }
    fn record(&mut self, tag: u16, flags: u16, mut r: Input) -> Result<()> {
        self.records += 1;
        ensure!(
            self.records <= MAX_RECORDS && !self.done && (self.dpi.is_some() || tag == 0x4001),
            "invalid EMF+ sequence"
        );
        ensure!(
            self.continued.is_none() || tag == 0x4008,
            "interrupted object"
        );
        match tag {
            0x4001 => {
                ensure!(self.dpi.is_none(), "repeated EMF+ header");
                r.version()?;
                r.dword()?;
                self.dpi = Some([r.dword()?, r.dword()?]);
            }
            0x4002 => self.done = true,
            0x4003 | 0x4004 | 0x401f | 0x4020 | 0x4022 | 0x4024 => {}
            0x4008 => self.object(flags, r)?,
            0x4009 => {
                let (size, origin) = (self.recording.intrinsic, self.recording.origin);
                self.recording.clear(r.color()?);
                self.recording.intrinsic = size;
                self.recording.origin = origin;
            }
            0x400a..=0x4019 => self.shape(tag, flags, r)?,
            0x401a | 0x401b => self.draw_image(tag, flags, r)?,
            0x401c | 0x4036 => self.text(tag == 0x4036, flags, r)?,
            0x401d => self.state.origin = [r.dword()? as i32 as f32, r.dword()? as i32 as f32],
            0x401e => self.state.aa = flags & 1 != 0,
            0x4021 => self.state.smooth = flags & 255 != 5,
            0x4023 => {
                ensure!(flags & 255 <= 1, "unknown compositing mode");
                self.state.copy = flags & 255 == 1;
            }
            0x4025 | 0x4027 | 0x4028 => {
                ensure!(self.stack.len() < 256, "EMF+ graphics stack limit");
                let old = self.state.clone();
                if tag == 0x4027 {
                    let [x, y, w, h] = r.floats()?;
                    let [sx, sy, sw, sh] = r.floats()?;
                    self.state.multiply(
                        [w / sw, 0., 0., h / sh, x - sx * w / sw, y - sy * h / sh],
                        0,
                    )?;
                }
                self.stack.push((r.dword()?, old));
            }
            0x4026 | 0x4029 => {
                let id = r.dword()?;
                let i = self
                    .stack
                    .iter()
                    .rposition(|(key, _)| *key == id)
                    .context("missing graphics state")?;
                self.state = self.stack[i].1.clone();
                self.stack.truncate(i);
            }
            0x402a => self.state.world = r.matrix()?,
            0x402b => self.state.world = IDENTITY,
            0x402c => self.state.multiply(r.matrix()?, flags)?,
            0x402d | 0x402e => {
                let [x, y] = r.floats()?;
                self.state.multiply(
                    if tag == 0x402d {
                        geo::translation(x, y)?
                    } else {
                        geo::scaling(x, y)?
                    },
                    flags,
                )?;
            }
            0x402f => self.state.multiply(geo::rotation(r.float()?)?, flags)?,
            0x4030 => {
                let scale = r.float()?;
                let unit = match flags & 255 {
                    1 | 2 => None,
                    3 => Some(72.),
                    4 => Some(1.),
                    5 => Some(300.),
                    6 => Some(25.4),
                    _ => bail!("unsupported page unit"),
                };
                let [sx, sy] = self
                    .dpi
                    .context("missing DPI")?
                    .map(|dpi| scale * unit.map_or(1., |div| dpi as f32 / div));
                self.state.page = geo::scaling(sx, sy)?;
            }
            0x4031 => self.state.clip = None,
            0x4032..=0x4034 => self.clip(tag, flags, r)?,
            0x4035 => {
                let [dx, dy] = r.floats()?;
                let [a, b, c, d, _, _] = self.state.matrix()?;
                if let Some(clip) = self.state.clip.take() {
                    self.state.clip =
                        Some(clip.mapped(geo::translation(dx * a + dy * c, dx * b + dy * d)?)?);
                }
            }
            0x4037 => self.stroke_fill(flags, r)?,
            0x4038 => self.effect = Some(effects::read(r)?),
            0x4039 => {
                self.state.aa = matches!(r.byte()?, 2 | 4 | 5);
                r.byte()?;
                self.state.copy = r.byte()? == 1;
                r.byte()?;
                self.state.origin = [r.word()? as i16 as f32, r.word()? as i16 as f32];
                r.word()?;
                self.state.smooth = r.byte()? != 5;
                r.byte()?;
                self.state.world = r.matrix()?;
                self.state.page = IDENTITY;
            }
            0x403a => {
                let count = flags & 0x7fff;
                ensure!(count <= 8192 / 5, "TS clip rectangle limit");
                let mut previous = [0i32; 4];
                let mut commands = vec![];
                for _ in 0..count {
                    let mut v = [0i32; 4];
                    for i in 0..4 {
                        let head = r.byte()?;
                        let delta = if head & 128 != 0 {
                            ((head << 1) as i8 >> 1) as i32
                        } else {
                            ((u16::from_be_bytes([head, r.byte()?]) << 1) as i16 >> 1) as i32
                        };
                        v[i] = delta + if i == 3 { v[1] } else { previous[i] };
                    }
                    previous = v;
                    let [l, t, right, bottom] = v.map(|x| x as f32);
                    commands.extend(geo::gdi_rectangle([l, t, right - l, bottom - t]));
                }
                self.state.clip = Some(Region::path(commands, false)?);
            }
            _ => bail!("unsupported EMF+ record {tag:#06x}"),
        }
        Ok(())
    }
}
