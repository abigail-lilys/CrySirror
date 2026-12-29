// SPDX-License-Identifier: MPL-2.0
//! EMF+ Only writer. Each EMR_COMMENT contains one complete plus record.
//! Object slots are re-used only after the corresponding draw is emitted.
use super::*;

#[derive(Default)]
struct Bytes(Vec<u8>);
impl Bytes {
    fn u(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f(&mut self, v: f32) {
        self.u(v.to_bits());
    }
    fn words<const N: usize>(&mut self, vs: [u32; N]) {
        for v in vs {
            self.u(v);
        }
    }
    fn floats<const N: usize>(&mut self, vs: [f32; N]) {
        for v in vs {
            self.f(v);
        }
    }
    fn color(&mut self, [r, g, b, a]: Color) {
        self.u(u32::from_le_bytes([b, g, r, a]));
    }
    fn pad(&mut self) {
        while self.0.len() % 4 != 0 {
            self.0.push(0);
        }
    }
    fn stops(&mut self, stops: &[Stop]) {
        self.u(stops.len() as u32);
        for s in stops {
            self.f(s.offset);
        }
        for s in stops {
            self.color(s.color);
        }
    }
    fn region(&mut self, area: &Region, parent: Affine2) -> Result<()> {
        use region::Node;
        let m = geo::append_affine(area.transform, parent)?;
        match area.node.as_ref() {
            Node::Empty => self.u(0x10000002),
            Node::Infinite => self.u(0x10000003),
            Node::Binary(op, a, b) => {
                self.u(*op);
                self.region(a, m)?;
                self.region(b, m)?;
            }
            Node::Path(commands, odd) => {
                let mut cmds = commands.clone();
                let map = |p: &mut Point| *p = geo::transform_point(m, *p);
                for cmd in &mut cmds {
                    match cmd {
                        Cmd::Move { to } | Cmd::Line { to } => map(to),
                        Cmd::Quad { control, to } => {
                            map(control);
                            map(to);
                        }
                        Cmd::Cubic {
                            control1,
                            control2,
                            to,
                        } => {
                            map(control1);
                            map(control2);
                            map(to);
                        }
                        Cmd::Close => {}
                    }
                }
                let bytes = path(&cmds, *odd)?;
                self.words([0x10000001, bytes.0.len() as u32]);
                self.0.extend(bytes.0);
            }
        }
        Ok(())
    }
    fn bitmap(&mut self, texture: &dyn ImageResource, crop: Option<[f32; 4]>) -> Result<()> {
        let [w, h] = texture.size();
        let rgba = texture.rgba();
        ensure!(
            crate::rgba_len(w, h)? == rgba.len(),
            "invalid recording texture"
        );
        let png = if let Some([x, y, cw, ch]) = crop {
            ensure!(
                [x, y, cw, ch].iter().all(|v| *v >= 0. && v.fract() == 0.)
                    && x + cw <= w as f32
                    && y + ch <= h as f32,
                "non-integral texture brush crop"
            );
            let (x, y, cw, ch) = (x as usize, y as usize, cw as usize, ch as usize);
            let mut sub = Vec::with_capacity(crate::rgba_len(cw as u32, ch as u32)?);
            for row in y..y + ch {
                let offset = (row * w as usize + x) * 4;
                sub.extend_from_slice(&rgba[offset..offset + cw * 4]);
            }
            crate::encode_png_pixels(cw as u32, ch as u32, &sub)?
        } else {
            crate::encode_png_pixels(w, h, &rgba)?
        };
        ensure!(png.len() <= MAX_BYTES, "embedded bitmap budget");
        self.words([VERSION, 1, 0, 0, 0, 0, 1]);
        self.0.extend(png);
        self.pad();
        Ok(())
    }
    fn brush(&mut self, brush: &Brush, texture: Option<&dyn ImageResource>) -> Result<()> {
        self.u(VERSION);
        match brush {
            Brush::Solid { color } => {
                self.u(0);
                self.color(*color);
            }
            Brush::Hatch { style, fore, back } => {
                let index = (0..=52)
                    .find(|i| crate::hatch::hatch_style(*i) == Some(*style))
                    .context("custom hatch pattern")?;
                self.words([1, index as u32]);
                self.color(*fore);
                self.color(*back);
            }
            Brush::Texture {
                wrap,
                transform,
                source,
                ..
            } => {
                self.words([2, 2, wrap_code(*wrap)]);
                self.floats(*transform);
                let image = texture.context("missing texture")?;
                let [w, h] = image.size();
                self.bitmap(
                    image,
                    (*source != [0., 0., w as f32, h as f32]).then_some(*source),
                )?;
            }
            Brush::Bitmap {
                transform, spread, ..
            } => {
                self.words([2, 2, spread_code(*spread)]);
                self.floats(*transform);
                self.bitmap(texture.context("missing bitmap")?, None)?;
            }
            Brush::LinearGradient {
                start,
                end,
                stops,
                spread,
                transform,
            } => {
                let first = stops.first().context("empty linear gradient")?;
                let last = stops.last().context("empty linear gradient")?;
                let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
                let axis = [dx, dy, -dy, dx, start[0], start[1]];
                self.words([4, 6, spread_code(*spread)]);
                self.floats([0., 0., 1., 1.]);
                self.color(first.color);
                self.color(last.color);
                self.words([0, 0]);
                self.floats(geo::append_affine(axis, *transform)?);
                self.stops(stops);
            }
            Brush::PathGradient {
                points,
                center,
                center_color,
                surround,
                focus,
                focus_y,
                gamma,
                blend,
                preset,
                wrap,
                transform,
            } => {
                let flags = 2
                    | 64
                    | if *gamma { 128 } else { 0 }
                    | if !preset.is_empty() {
                        4
                    } else if !blend.is_empty() {
                        8
                    } else {
                        0
                    };
                self.words([3, flags, wrap_code(*wrap)]);
                self.color(*center_color);
                self.floats(*center);
                self.u(surround.len() as u32);
                for color in surround {
                    self.color(*color);
                }
                self.u(points.len() as u32);
                for p in points {
                    self.floats(*p);
                }
                self.floats(*transform);
                if !preset.is_empty() {
                    self.stops(preset);
                } else if !blend.is_empty() {
                    self.u(blend.len() as u32);
                    for p in blend {
                        self.f(p[0]);
                    }
                    for p in blend {
                        self.f(p[1]);
                    }
                }
                self.u(2);
                self.floats([*focus, focus_y.unwrap_or(*focus)]);
            }
            Brush::RadialGradient { .. } => {
                bail!("radial gradients require a path-gradient boundary")
            }
        }
        Ok(())
    }
    fn pen(&mut self, p: &Pen, texture: Option<&dyn ImageResource>) -> Result<()> {
        let unit = p.width.max(1e-3);
        let mut flags = 0x29e;
        if !p.dash.is_empty() {
            flags |= 0x160;
        }
        if !p.compound.is_empty() {
            flags |= 0x400;
        }
        if matches!(p.start_cap, Some(End::Arrow { .. })) {
            flags |= 0x800;
        }
        if matches!(p.end_cap, Some(End::Arrow { .. })) {
            flags |= 0x1000;
        }
        self.words([VERSION, 0, flags, 0]);
        self.f(p.width);
        self.words([
            cap_code(p.start_cap),
            cap_code(p.end_cap),
            match p.join {
                Join::Miter => 0,
                Join::Bevel => 1,
                Join::Round => 2,
                Join::MiterClip => 3,
            },
        ]);
        self.f(p.miter_limit);
        if !p.dash.is_empty() {
            self.words([
                5,
                match p.cap {
                    Cap::Round => 2,
                    Cap::Triangle => 3,
                    _ => 0,
                },
            ]);
        }
        self.f(p.dash_offset / unit);
        if !p.dash.is_empty() {
            self.u(p.dash.len() as u32);
            for n in &p.dash {
                self.f(*n / unit);
            }
        }
        self.u(if p.side < 0 {
            3
        } else if p.side > 0 {
            4
        } else if p.inset {
            1
        } else if p.outset {
            2
        } else {
            0
        });
        if !p.compound.is_empty() {
            self.u(p.compound.len() as u32);
            for n in &p.compound {
                self.f(*n);
            }
        }
        for cap in [p.start_cap, p.end_cap] {
            if let Some(End::Arrow {
                width,
                height,
                middle_inset,
                filled,
            }) = cap
            {
                self.words([60, VERSION, 1]);
                self.floats([width / unit, height / unit, middle_inset / unit]);
                self.words([u32::from(filled), 0, 0, 0]);
                self.floats([10., 1., 0., 0., 0., 0.]);
            }
        }
        self.brush(&p.brush, texture)
    }
}
fn cap_code(cap: Option<End>) -> u32 {
    match cap.unwrap_or(End::Flat) {
        End::Flat => 0,
        End::Square => 1,
        End::Round => 2,
        End::Triangle => 3,
        End::SquareAnchor => 17,
        End::RoundAnchor => 18,
        End::DiamondAnchor => 19,
        End::ArrowAnchor => 20,
        End::Arrow { .. } => 255,
    }
}
fn wrap_code(w: Wrap) -> u32 {
    match w {
        Wrap::Tile => 0,
        Wrap::TileFlipX => 1,
        Wrap::TileFlipY => 2,
        Wrap::TileFlipXy => 3,
        Wrap::Clamp => 4,
    }
}
fn spread_code(s: Spread) -> u32 {
    match s {
        Spread::Pad => 4,
        Spread::Repeat => 0,
        Spread::Reflect => 3,
    }
}

fn path(commands: &[Cmd], odd: bool) -> Result<Bytes> {
    let mut pts = Bytes::default();
    let mut types = vec![];
    let mut prev = [0.; 2];
    let mut start = [0.; 2];
    for cmd in commands {
        match *cmd {
            Cmd::Move { to } => {
                types.push(0u8);
                pts.floats(to);
                prev = to;
                start = to;
            }
            Cmd::Line { to } => {
                types.push(1);
                pts.floats(to);
                prev = to;
            }
            Cmd::Quad { control, to } => {
                // Exact degree elevation of the quadratic segment.
                let elevate =
                    |p: Point| [(p[0] + 2. * control[0]) / 3., (p[1] + 2. * control[1]) / 3.];
                pts.floats(elevate(prev));
                pts.floats(elevate(to));
                pts.floats(to);
                types.extend([3, 3, 3]);
                prev = to;
            }
            Cmd::Cubic {
                control1,
                control2,
                to,
            } => {
                pts.floats(control1);
                pts.floats(control2);
                pts.floats(to);
                types.extend([3, 3, 3]);
                prev = to;
            }
            Cmd::Close => {
                *types.last_mut().context("close before move")? |= 0x80;
                prev = start;
            }
        }
    }
    ensure!(types.len() <= MAX_COMMANDS, "EMF+ path budget");
    let mut data = Bytes::default();
    data.words([VERSION, types.len() as u32, if odd { 0 } else { 0x2000 }]);
    data.0.extend(pts.0);
    data.0.extend(types);
    data.pad();
    Ok(data)
}

struct Writer {
    file: Bytes,
    count: u32,
}
impl Writer {
    fn emit(&mut self, tag: u16, flags: u16, data: &[u8]) -> Result<()> {
        ensure!(
            data.len() % 4 == 0
                && self.file.0.len() + 28 + data.len() + 20 <= MAX_BYTES
                && (self.count as usize) < MAX_RECORDS - 1,
            "EMF+ output limit"
        );
        let n = data.len() as u32;
        self.file.words([
            70,
            28 + n,
            16 + n,
            PLUS,
            u32::from(tag) | (u32::from(flags) << 16),
            12 + n,
            n,
        ]);
        self.file.0.extend_from_slice(data);
        self.count += 1;
        Ok(())
    }
    fn object(&mut self, kind: u16, slot: u16, data: Bytes) -> Result<()> {
        let flags = (kind << 8) | slot;
        let mut rest = data.0.as_slice();
        // Keep each comment below the GDI+ 16 KiB recording buffer.
        const PART: usize = 0x3f00;
        while rest.len() > PART {
            let mut part = Bytes::default();
            part.u(data.0.len() as u32);
            part.0.extend_from_slice(&rest[..PART]);
            self.emit(0x4008, flags | 0x8000, &part.0)?;
            rest = &rest[PART..];
        }
        self.emit(0x4008, flags, rest)
    }
    fn matrix(&mut self, m: Affine2) -> Result<()> {
        let mut b = Bytes::default();
        b.floats(m);
        self.emit(0x402a, 0, &b.0)
    }
    fn draw_image(
        &mut self,
        texture: &dyn ImageResource,
        src: [f32; 4],
        m: Affine2,
        smooth: bool,
    ) -> Result<()> {
        let mut image = Bytes::default();
        image.bitmap(texture, None)?;
        self.object(5, 3, image)?;
        self.emit(0x4021, if smooth { 3 } else { 5 }, &[])?;
        self.matrix(m)?;
        let mut args = Bytes::default();
        args.words([u32::MAX, 2]);
        args.floats(src);
        args.floats([0., 0., src[2], src[3]]);
        self.emit(0x401a, 3, &args.0)
    }
    fn node(
        &mut self,
        node: &VectorNode,
        texture: Option<&dyn ImageResource>,
        parent: Affine2,
    ) -> Result<()> {
        match node {
            VectorNode::Path {
                commands,
                transform,
                fill,
                stroke,
                even_odd,
                anti_alias,
            } => {
                let m = geo::append_affine(*transform, parent)?;
                self.emit(0x401e, if *anti_alias { 9 } else { 2 }, &[])?;
                if let Some(Brush::Texture {
                    source,
                    wrap: Wrap::Clamp,
                    transform: tile,
                    smoothing,
                    ..
                }) = fill
                    && stroke.is_none()
                    && is_tile_rect(commands, *source, *tile)
                {
                    return self.draw_image(
                        texture.context("missing image")?,
                        *source,
                        geo::append_affine(*tile, m)?,
                        *smoothing,
                    );
                }
                self.matrix(m)?;
                self.object(3, 0, path(commands, *even_odd)?)?;
                if let Some(brush) = fill {
                    let mut b = Bytes::default();
                    b.brush(brush, texture)?;
                    self.object(1, 1, b)?;
                    self.emit(0x4014, 0, &1u32.to_le_bytes())?;
                }
                if let Some(p) = stroke {
                    let mut b = Bytes::default();
                    b.pen(p, texture)?;
                    self.object(2, 2, b)?;
                    self.emit(0x4015, 0, &2u32.to_le_bytes())?;
                }
            }
            VectorNode::Bitmap {
                transform,
                smoothing,
                opacity,
                ..
            } => {
                ensure!(*opacity == 1., "unsupported bitmap opacity");
                let image = texture.context("missing bitmap")?;
                let [w, h] = image.size();
                self.draw_image(
                    image,
                    [0., 0., w as f32, h as f32],
                    geo::append_affine(*transform, parent)?,
                    *smoothing,
                )?;
            }
            VectorNode::Group {
                nodes,
                transform,
                opacity,
                blend,
                color_transform,
                filters,
                clip,
                mask,
            } => {
                ensure!(
                    *opacity == 1.
                        && matches!(blend, crysirror_core::vector_scene::VectorBlend::SourceOver)
                        && color_transform.is_none()
                        && filters.is_empty()
                        && mask.is_none(),
                    "unsupported metafile group"
                );
                let m = geo::append_affine(*transform, parent)?;
                let id = self.count.to_le_bytes();
                self.emit(0x4025, 0, &id)?;
                if let Some(rect) = clip {
                    ensure!(m[1] == 0. && m[2] == 0., "rotated clip");
                    self.matrix(m)?;
                    let mut b = Bytes::default();
                    b.floats(*rect);
                    self.emit(0x4032, 0, &b.0)?;
                }
                for child in nodes {
                    self.node(child, texture, m)?;
                }
                self.emit(0x4026, 0, &id)?;
            }
        }
        Ok(())
    }
}
fn is_tile_rect(commands: &[Cmd], src: [f32; 4], m: Affine2) -> bool {
    let [
        Cmd::Move { to: a },
        Cmd::Line { to: b },
        Cmd::Line { to: c },
        Cmd::Line { to: d },
        Cmd::Close,
    ] = commands
    else {
        return false;
    };
    let (w, h) = (src[2], src[3]);
    [a, b, c, d]
        .into_iter()
        .zip([[0., 0.], [w, 0.], [w, h], [0., h]])
        .all(|(p, q)| *p == geo::transform_point(m, q))
}
pub(super) fn encode(
    record: &Recording,
    [w, h]: [u32; 2],
    textures: &[Arc<dyn ImageResource>],
) -> Result<Vec<u8>> {
    crate::rgba_len(w, h)?;
    ensure!(
        textures.len() == record.texture_inputs().count(),
        "texture count mismatch"
    );
    let mut file = Bytes::default();
    let frame = |px: u32| (px * 2540 + 48) / 96;
    // ENHMETAHEADER (108 bytes), including the frame in .01 millimetres.
    file.words([
        1,
        108,
        0,
        0,
        w - 1,
        h - 1,
        0,
        0,
        frame(w),
        frame(h),
        EMF,
        0x10000,
        0,
        0,
        1,
        0,
        0,
        0,
        // Reference device resolution is independent of picture size.
        960,
        960,
        254,
        254,
        0,
        0,
        0,
        254000,
        254000,
    ]);
    let mut out = Writer { file, count: 1 };
    let mut header = Bytes::default();
    header.words([VERSION, 1, 96, 96]);
    out.emit(0x4001, 0, &header.0)?;
    out.emit(0x4030, 2, &1f32.to_le_bytes())?;
    let [r, g, b, a] = record.color;
    out.emit(0x4009, 0, &[b, g, r, a])?;
    let mut images = textures.iter();
    let mut copy = false;
    // EMF+ has no ROP3 instruction. Preserve the rendered appearance of
    // destination-dependent draws on export, without emitting a second stream.
    if record.passes.iter().any(|p| !p.raster.is_empty()) {
        let mut result = crate::ImageSurface::filled(w, h, record.color)?;
        for pass in &record.passes {
            let bitmap = if pass.source.is_some() {
                let image = images.next().context("missing GDI texture")?;
                let [width, height] = image.size();
                Some(crate::ImageSurface {
                    width,
                    height,
                    rgba: image.rgba().to_vec(),
                })
            } else {
                None
            };
            let maps = bitmap
                .as_ref()
                .map(|b| BTreeMap::from([(0, b)]))
                .unwrap_or_default();
            result =
                crate::vector_scene::draw_onto(&result, &pass.replay_nodes()?, &maps, &|| Ok(()))?;
        }
        let png = crate::encode_png_pixels(w, h, &result.rgba)?;
        ensure!(png.len() <= MAX_BYTES, "GDI snapshot size");
        let mut image = Bytes::default();
        image.words([VERSION, 1, 0, 0, 0, 0, 1]);
        image.0.extend(png);
        image.pad();
        out.object(5, 3, image)?;
        out.emit(0x4023, 1, &[])?;
        out.matrix(IDENTITY)?;
        let mut args = Bytes::default();
        args.words([u32::MAX, 2]);
        for _ in 0..2 {
            args.floats([0., 0., w as f32, h as f32]);
        }
        out.emit(0x401a, 3, &args.0)?;
    } else {
        for pass in &record.passes {
            let image = if pass.source.is_some() {
                Some(images.next().context("missing texture")?.as_ref())
            } else {
                None
            };
            for (index, node) in pass.nodes.iter().enumerate() {
                if copy != pass.copies.contains(&index) {
                    copy = !copy;
                    out.emit(0x4023, u16::from(copy), &[])?;
                }
                let clip = pass.clips.get(&index);
                if let Some(area) = clip {
                    let mut data = Bytes::default();
                    data.words([VERSION, area.children()]);
                    data.region(area, IDENTITY)?;
                    out.object(4, 4, data)?;
                    out.matrix(IDENTITY)?;
                    out.emit(0x4034, 4, &[])?;
                }
                out.node(node, image, IDENTITY)?;
                if clip.is_some() {
                    out.emit(0x4031, 0, &[])?;
                }
            }
        }
    }
    out.emit(0x4002, 0, &[])?;
    out.file.words([14, 20, 0, 16, 20]);
    let mut bytes = out.file.0;
    let len = bytes.len() as u32;
    bytes[48..52].copy_from_slice(&len.to_le_bytes());
    bytes[52..56].copy_from_slice(&(out.count + 1).to_le_bytes());
    Ok(bytes)
}
