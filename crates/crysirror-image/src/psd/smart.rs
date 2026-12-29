// SPDX-License-Identifier: MPL-2.0
//! Replay the SoLd descriptor only when the document has no rendered channels.
//! Descriptor keys and filter identifiers follow ag-psd 27.0.0 additionalInfo.ts.
pub(super) mod artwork;
mod kernel;
mod mask;
mod special;
use super::*;
use crate::{ImageSurface, fixed_raster, layer_blend, warp};

fn object<'a>(d: &'a Descriptor, key: &str) -> Option<&'a Descriptor> {
    if let Some(Item::Object(o)) = d.get(key) {
        Some(o)
    } else {
        None
    }
}
fn number(d: &Descriptor, key: &str, fallback: f64) -> f64 {
    d.get(key).and_then(Item::number).unwrap_or(fallback)
}
fn enabled(d: &Descriptor) -> bool {
    d.get("enab").and_then(Item::boolean).unwrap_or(true)
}

#[derive(Clone, Debug, Default)]
pub(super) struct Effects {
    mesh: Option<Mesh>,
    filters: Vec<Filter>,
    mask: Option<mask::Options>,
    error: Option<String>,
}
impl Effects {
    pub(super) fn read(d: &Descriptor) -> Self {
        // An unknown filter does not invalidate cached pixels.
        Self::parse(d).unwrap_or_else(|e| Self {
            error: Some(e.to_string()),
            ..Default::default()
        })
    }
    fn parse(d: &Descriptor) -> Result<Self> {
        let mut result = Self::default();
        if let Some(w) = object(d, "quiltWarp").or_else(|| object(d, "warp")) {
            if let Some(env) = object(w, "customEnvelopeWarp") {
                result.mesh = Some(Mesh::read(w, env)?);
            } else if let Some(Item::Enum(style)) = w.get("warpStyle")
                && style != "warpNone"
            {
                result.mesh = Some(Mesh::preset(w, style)?);
            }
        }
        if let Some(stack) = object(d, "filterFX").filter(|v| enabled(v))
            && let Some(Item::List(filters)) = stack.get("filterFXList")
        {
            if stack
                .get("filterMaskEnable")
                .and_then(Item::boolean)
                .unwrap_or(true)
            {
                result.mask = Some(mask::Options::read(d, stack));
            }
            ensure!(filters.len() <= 64, "PSD smart filter count");
            for f in filters.iter().rev() {
                let Item::Object(info) = f else {
                    bail!("PSD smart filter descriptor")
                };
                if enabled(info) {
                    result.filters.push(Filter::read(info)?)
                }
            }
        }
        Ok(result)
    }
    pub(super) fn bind_maps(&mut self, mut load: impl FnMut(&str) -> Option<std::sync::Arc<[u8]>>) {
        for f in &mut self.filters {
            if let Some(special::Effect::Displace { path, data, .. }) = f.special.as_deref_mut()
                && data.is_none()
                && let Some(name) = path
            {
                *data = load(name);
            }
        }
    }
    pub(super) fn render(
        &self,
        src: ImageSurface,
        quad: [[f32; 2]; 4],
        rect: &Rect,
        masks: Option<(&[u8], bool)>,
        budget: &mut u64,
    ) -> Result<Vec<u8>> {
        let size = [rect.width() as u32, rect.height() as u32];
        if let Some(reason) = &self.error {
            bail!("cannot render PSD smart object: {reason}")
        }
        let mut image = if let Some(mesh) = &self.mesh {
            mesh.render(&src, quad, size, budget)?
        } else {
            src.perspective_into(quad, size, &|| Ok(()))?
        };
        let masked = if let (Some(options), Some((bytes, large))) = (
            self.mask.as_ref().filter(|_| !self.filters.is_empty()),
            masks,
        ) {
            ensure!(image.rgba.len() <= 64 << 20, "PSD masked filter surface");
            options
                .decode(bytes, large, rect, budget)?
                .map(|mask| (mask, image.rgba.clone()))
        } else {
            None
        };
        for filter in &self.filters {
            filter.apply(&mut image, budget)?;
        }
        if let Some((mask, original)) = masked {
            mask.mix(&mut image, &original);
        }
        Ok(image.rgba)
    }
}

#[derive(Clone, Debug)]
struct Filter {
    id: i32,
    kernel: Option<kernel::Kernel>,
    special: Option<Box<special::Effect>>,
    radius: f32,
    amount: f32,
    threshold: f32,
    opacity: f32,
    mode: BlendMode,
}
impl Filter {
    fn read(d: &Descriptor) -> Result<Self> {
        let id = d
            .get("filterID")
            .and_then(Item::int)
            .context("PSD smart filter ID")?;
        let args = object(d, "Fltr").unwrap_or(d);
        let blend = object(d, "blendOptions").unwrap_or(d);
        let mut kernel = None;
        let mut special = None;
        let radius = match id {
            1098281575 => 0., // Average
            1114403360 | 1399353968 | 1399353933 | 1399353925 => 1.,
            1114403405 => 2.,
            1299407648 => number(args, "ClSz", 1.),
            697 | 698 | 702 | 1198747202 | 1214736464 | 1433301837 => number(args, "Rds ", 1.),
            _ => {
                if let Some(effect) = special::Effect::read(id, args)? {
                    special = Some(Box::new(effect));
                } else {
                    kernel = Some(kernel::Kernel::read(id, args)?);
                }
                0.
            }
        };
        Ok(Self {
            id,
            kernel,
            special,
            radius: radius.clamp(0., 1024.) as f32,
            amount: if id == 1399353933 {
                2.
            } else {
                number(args, "Amnt", 100.).clamp(0., 500.) as f32 / 100.
            },
            threshold: number(args, "Thsh", if id == 1399353925 { 10. } else { 0. }).clamp(0., 255.)
                as f32,
            opacity: number(blend, "Opct", 100.).clamp(0., 100.) as f32 / 100.,
            mode: adjust::style::mode(blend, "Md  ", BlendMode::Normal)?,
        })
    }
    fn apply(&self, image: &mut ImageSurface, budget: &mut u64) -> Result<()> {
        if self.opacity == 0. {
            return Ok(());
        }
        let (w, h) = (image.width as usize, image.height as usize);
        *budget = budget
            .checked_sub((w * h) as u64)
            .context("PSD filter budget")?;
        ensure!(image.rgba.len() <= 64 << 20, "PSD filter scratch limit");
        if let Some(effect) = &self.special {
            let result = effect.render(image, budget)?;
            for (p, q) in image
                .rgba
                .chunks_exact_mut(4)
                .zip(result.rgba.chunks_exact(4))
            {
                self.mix(p, [q[0], q[1], q[2]], q[3]);
            }
            return Ok(());
        }
        if let Some(kernel) = &self.kernel {
            let source = image.clone();
            for (i, pixel) in image.rgba.chunks_exact_mut(4).enumerate() {
                let [r, g, b, a] = kernel.pixel(&source, (i % w) as i32, (i / w) as i32);
                self.mix(pixel, [r, g, b], a);
            }
            return Ok(());
        }
        let mut src = image.rgba.clone();
        for p in src.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            for v in &mut p[..3] {
                *v = ((u16::from(*v) * a + 127) / 255) as u8;
            }
        }
        let mut out = vec![0; src.len()];
        if matches!(self.id, 1098281575 | 1299407648) {
            let cell = if self.id == 1098281575 {
                w.max(h)
            } else {
                self.radius.round().max(1.) as usize
            };
            for y in (0..h).step_by(cell) {
                for x in (0..w).step_by(cell) {
                    let (right, bottom) = ((x + cell).min(w), (y + cell).min(h));
                    let count = ((right - x) * (bottom - y)) as u64;
                    let mut sum = [0u64; 4];
                    for row in y..bottom {
                        for p in src[4 * (row * w + x)..4 * (row * w + right)].chunks_exact(4) {
                            for (v, c) in sum.iter_mut().zip(p) {
                                *v += u64::from(*c)
                            }
                        }
                    }
                    let average = sum.map(|v| ((v + count / 2) / count) as u8);
                    for row in y..bottom {
                        for p in out[4 * (row * w + x)..4 * (row * w + right)].chunks_exact_mut(4) {
                            p.copy_from_slice(&average);
                        }
                    }
                }
            }
        } else {
            let mut work = vec![0; src.len()];
            if matches!(self.id, 697 | 1114403360 | 1114403405) {
                let r = self.radius.round() as i32;
                fixed_raster::linear_blur(&src, &mut work, w, h, r, false)?;
                fixed_raster::linear_blur(&work, &mut out, w, h, r, true)?;
            } else {
                fixed_raster::gaussian_box_blur(
                    &src,
                    &mut work,
                    &mut out,
                    w,
                    h,
                    self.radius,
                    self.radius,
                )?;
            }
        }
        for (pixel, blur) in image.rgba.chunks_exact_mut(4).zip(out.chunks_exact(4)) {
            let rgb = std::array::from_fn(|i| {
                let old = f32::from(pixel[i]);
                let smooth = if blur[3] == 0 {
                    old
                } else {
                    f32::from(blur[i]) * 255. / f32::from(blur[3])
                };
                let diff = old - smooth;
                let value = match self.id {
                    1214736464 => 128. + diff,
                    698 | 1399353968 | 1399353933 | 1399353925 | 1433301837 => {
                        if diff.abs() >= self.threshold {
                            old + self.amount * diff
                        } else {
                            old
                        }
                    }
                    _ => smooth,
                };
                value.round() as u8
            });
            self.mix(pixel, rgb, pixel[3]);
        }
        Ok(())
    }

    fn mix(&self, pixel: &mut [u8], rgb: [u8; 3], alpha: u8) {
        let base = [pixel[0], pixel[1], pixel[2]];
        let blended = layer_blend::color(self.mode, base, rgb);
        let [r, g, b] = blended;
        mix_coverage(pixel, &[r, g, b, alpha], self.opacity);
    }
}

fn mix_coverage(dst: &mut [u8], src: &[u8], coverage: f32) {
    let a = f32::from(dst[3]) * (1. - coverage);
    let b = f32::from(src[3]) * coverage;
    let total = a + b;
    for (v, t) in dst[..3].iter_mut().zip(src) {
        *v = if total > 0. {
            ((f32::from(*v) * a + f32::from(*t) * b) / total).round() as u8
        } else {
            0
        };
    }
    dst[3] = total.round() as u8;
}

#[derive(Clone, Debug)]
struct Mesh {
    cols: usize,
    rows: usize,
    points: Vec<[f64; 2]>,
    slices: [Vec<f64>; 2],
}
impl Mesh {
    fn read(w: &Descriptor, env: &Descriptor) -> Result<Self> {
        let bounds = object(w, "bounds").context("PSD warp bounds")?;
        let get = |k| {
            bounds
                .get(k)
                .and_then(Item::number)
                .context("PSD warp axis")
        };
        let (x, y) = (get("Left")?, get("Top ")?);
        let (width, height) = (get("Rght")? - x, get("Btom")? - y);
        ensure!(width > 0. && height > 0., "empty PSD warp");
        let mesh = object(env, "meshPoints").context("PSD mesh points")?;
        let list = |key| match mesh.get(key) {
            Some(Item::List(l)) => Ok(l),
            _ => bail!("PSD mesh axis"),
        };
        let (xs, ys) = (list("Hrzn")?, list("Vrtc")?);
        let cols = number(w, "deformNumCols", 4.) as usize;
        let rows = number(w, "deformNumRows", 4.) as usize;
        ensure!(
            (4..=64).contains(&cols)
                && (4..=64).contains(&rows)
                && (cols - 1) % 3 == 0
                && (rows - 1) % 3 == 0
                && xs.len() == cols * rows
                && ys.len() == xs.len(),
            "PSD cubic warp dimensions"
        );
        let mut points = Vec::with_capacity(xs.len());
        for (u, v) in xs.iter().zip(ys) {
            let p = [
                (u.number().context("PSD mesh x")? - x) / width,
                (v.number().context("PSD mesh y")? - y) / height,
            ];
            ensure!(p.iter().all(|v| v.abs() <= 32.), "PSD warp coordinate");
            points.push(p);
        }
        let slices = |name: &str, origin: f64, extent: f64, n: usize| -> Result<Vec<f64>> {
            let Some(Item::List(items)) = object(env, name).and_then(|o| o.get(name)) else {
                return Ok(vec![]);
            };
            if items.is_empty() {
                return Ok(vec![]);
            }
            let mut knots = vec![0.];
            for item in items {
                let x = (item.number().context("PSD quilt slice")? - origin) / extent;
                if x > 1e-6 && x < 1. - 1e-6 && x - knots[knots.len() - 1] > 1e-6 {
                    knots.push(x)
                }
            }
            knots.push(1.);
            ensure!(knots.len() == (n - 1) / 3 + 1, "PSD quilt slice count");
            Ok(knots)
        };
        Ok(Self {
            cols,
            rows,
            points,
            slices: [
                slices("quiltSliceX", x, width, cols)?,
                slices("quiltSliceY", y, height, rows)?,
            ],
        })
    }
    // Presets without authored control points use a sampled approximation
    // in the same normalized surface as the custom envelope.
    fn preset(w: &Descriptor, style: &str) -> Result<Self> {
        let bend = (number(w, "warpValue", 0.) / 100.).clamp(-1., 1.);
        let perspective = (number(w, "warpPerspective", 0.) / 100.).clamp(-1., 1.);
        let cross = (number(w, "warpPerspectiveOther", 0.) / 100.).clamp(-1., 1.);
        let vertical = matches!(w.get("warpRotate"),Some(Item::Enum(v)) if v=="Vrtc");
        let mut points = vec![];
        const N: usize = 13;
        for j in 0..N {
            for i in 0..N {
                let (i, j) = if vertical { (j, i) } else { (i, j) };
                let x = i as f64 / 6. - 1.;
                let y = j as f64 / 6. - 1.;
                let d = bend * (1. - x * x);
                let radial = (1. - x * x) * (1. - y * y);
                let (a, b) = match style {
                    "warpArc" => (x * (1. - bend * y * 0.35), y - d),
                    "warpArch" => (x, y - d),
                    "warpArcLower" | "warpShellLower" => (x, y + d * (1. + y) * 0.5),
                    "warpArcUpper" | "warpShellUpper" => (x, y - d * (1. - y) * 0.5),
                    "warpBulge" => (x, y * (1. + d)),
                    "warpFlag" => (x, y + bend * (x * std::f64::consts::PI).sin()),
                    "warpWave" => (x, y + bend * (x * std::f64::consts::TAU).sin() * 0.5),
                    "warpFish" => (x, y * (1. - bend * x * 0.7)),
                    "warpRise" => (x, y - bend * x),
                    "warpFisheye" | "warpInflate" | "warpSqueeze" => {
                        let k =
                            1. + bend * radial * if style == "warpSqueeze" { -0.8 } else { 0.8 };
                        (x * k, y * k)
                    }
                    "warpTwist" => {
                        let (s, c) = (bend * radial * std::f64::consts::PI).sin_cos();
                        (x * c - y * s, x * s + y * c)
                    }
                    "warpCylinder" => (
                        (1. - bend) * x + bend * (x * std::f64::consts::FRAC_PI_2).sin(),
                        y,
                    ),
                    _ => bail!("unsupported PSD warp preset {style}"),
                };
                let u = 0.5 + 0.5 * a * (1. + perspective * y);
                let v = 0.5 + 0.5 * b * (1. + cross * x);
                points.push(if vertical { [v, u] } else { [u, v] });
            }
        }
        Ok(Self {
            cols: N,
            rows: N,
            points,
            slices: Default::default(),
        })
    }

    fn sample_axis(&self, i: usize, axis: usize, n: usize) -> f64 {
        let knots = &self.slices[axis];
        if knots.is_empty() {
            return i as f64 / n as f64;
        }
        let cell = (i / 16).min(knots.len() - 2);
        knots[cell] + (knots[cell + 1] - knots[cell]) * (i - cell * 16) as f64 / 16.
    }
    fn point(&self, u: f64, v: f64) -> [f64; 2] {
        let axis = |t: f64, n: usize| {
            let cells = (n - 1) / 3;
            let pos = t * cells as f64;
            let i = (pos as usize).min(cells - 1);
            let b = pos - i as f64;
            let a = 1. - b;
            (
                i * 3,
                [a * a * a, 3. * a * a * b, 3. * a * b * b, b * b * b],
            )
        };
        let (x, bx) = axis(u, self.cols);
        let (y, by) = axis(v, self.rows);
        let mut result = [0.; 2];
        for (j, t) in by.into_iter().enumerate() {
            for (i, s) in bx.into_iter().enumerate() {
                let p = self.points[(y + j) * self.cols + x + i];
                for k in 0..2 {
                    result[k] += s * t * p[k]
                }
            }
        }
        result
    }
    fn render(
        &self,
        src: &ImageSurface,
        quad: [[f32; 2]; 4],
        [width, height]: [u32; 2],
        budget: &mut u64,
    ) -> Result<ImageSurface> {
        warp::validate_quad(&quad)?;
        let m = warp::rect_to_quad([0., 0., 1., 1.], quad.map(|p| p.map(f64::from)))
            .context("PSD warp projection")?;
        let mut out = ImageSurface::filled(width, height, [0; 4])?;
        let nx = (self.cols - 1) / 3 * 16;
        let ny = (self.rows - 1) / 3 * 16;
        let mut previous = Vec::new();
        // Subdivide each bicubic patch, then use barycentric coordinates to
        // look up the original, unwarped source. Charge even clipped triangles.
        let mut work = (u64::from(width) * u64::from(height) * 12).max(65536);
        *budget = budget
            .checked_sub(u64::from(width) * u64::from(height))
            .context("PSD warp budget")?;
        for j in 0..=ny {
            let mut row = Vec::with_capacity(nx + 1);
            for i in 0..=nx {
                let (u, v) = (i as f64 / nx as f64, j as f64 / ny as f64);
                let [x, y] = self.point(u, v);
                let d = m[6] * x + m[7] * y + m[8];
                ensure!(d.abs() > 1e-10, "singular PSD warp");
                let p = [
                    (m[0] * x + m[1] * y + m[2]) / d,
                    (m[3] * x + m[4] * y + m[5]) / d,
                    self.sample_axis(i, 0, nx),
                    self.sample_axis(j, 1, ny),
                ];
                if i > 0 && j > 0 {
                    triangle(src, &mut out, [previous[i - 1], previous[i], p], &mut work)?;
                    triangle(src, &mut out, [previous[i - 1], p, row[i - 1]], &mut work)?;
                }
                row.push(p);
            }
            previous = row;
        }
        Ok(out)
    }
}
fn triangle(
    src: &ImageSurface,
    out: &mut ImageSurface,
    [a, b, c]: [[f64; 4]; 3],
    budget: &mut u64,
) -> Result<()> {
    let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if det.abs() < 1e-12 {
        return Ok(());
    }
    let bounds = |k: usize, max: u32| {
        let lo = (a[k].min(b[k]).min(c[k]).floor() as u32).min(max);
        let hi = (a[k].max(b[k]).max(c[k]).ceil() as u32).min(max);
        lo..hi
    };
    let xs = bounds(0, out.width);
    let ys = bounds(1, out.height);
    *budget = budget
        .checked_sub(xs.len() as u64 * ys.len() as u64)
        .context("PSD warp work limit")?;
    for y in ys {
        for x in xs.clone() {
            let (dx, dy) = (f64::from(x) + 0.5 - a[0], f64::from(y) + 0.5 - a[1]);
            let s = (dx * (c[1] - a[1]) - dy * (c[0] - a[0])) / det;
            let t = ((b[0] - a[0]) * dy - (b[1] - a[1]) * dx) / det;
            if s.min(t) < -1e-8 || s + t > 1. + 1e-8 {
                continue;
            }
            let uv = |i: usize| a[i] + s * (b[i] - a[i]) + t * (c[i] - a[i]);
            let at = ((y * out.width + x) * 4) as usize;
            src.sample_projected(uv(2), uv(3), &mut out.rgba[at..at + 4]);
        }
    }
    Ok(())
}

/// Render supported SVG geometry in its own coordinate system before applying
/// the placement. No URI, script or external font is resolved.
pub(super) fn svg(data: &[u8], size: [u32; 2], budget: &mut u64) -> Result<ImageSurface> {
    ensure!(data.len() <= 8 << 20, "PSD SVG byte limit");
    let xml = std::str::from_utf8(data)?.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(xml)?;
    let root = doc.root_element();
    ensure!(root.tag_name().name() == "svg", "PSD vector object type");
    ensure!(
        doc.descendants().all(|n| !n.is_element()
            || matches!(
                n.tag_name().name(),
                "svg" | "g" | "path" | "rect" | "line" | "polyline" | "polygon" | "title"
            )),
        "unsupported PSD SVG element"
    );
    let view = if let Some(s) = root.attribute("viewBox") {
        let values = s
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|s| !s.is_empty())
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()?;
        <[f64; 4]>::try_from(values).map_err(|_| anyhow::anyhow!("PSD SVG viewBox"))?
    } else {
        let extent = |key| {
            root.attribute(key)
                .and_then(|s| s.trim_end_matches("px").parse::<f64>().ok())
        };
        [
            0.,
            0.,
            extent("width").unwrap_or(size[0] as f64),
            extent("height").unwrap_or(size[1] as f64),
        ]
    };
    let [x, y, w, h] = view;
    ensure!(
        view.iter().all(|v| v.is_finite()) && w > 0. && h > 0.,
        "PSD SVG dimensions"
    );
    *budget = budget
        .checked_sub(u64::from(size[0]) * u64::from(size[1]))
        .context("PSD SVG work limit")?;
    let sx = size[0] as f64 / w;
    let sy = size[1] as f64 / h;
    let paths = crate::agg_svg::AggSvg::parse(xml)?;
    let scene = crysirror_core::vector_scene::VectorSceneSpec {
        size,
        clear: [0; 4],
        bitmaps: BTreeMap::new(),
        nodes: paths.nodes([sx, 0., 0., sy, -x * sx, -y * sy]),
    };
    crate::vector_scene::render(&scene, &|| Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preset_bend_and_uneven_quilt_mapping() -> Result<()> {
        let d = Descriptor {
            items: vec![("warpValue".into(), Item::Double(50.))],
        };
        let mut mesh = Mesh::preset(&d, "warpArch")?;
        let center = mesh.point(0.5, 0.5);
        assert!((center[0] - 0.5).abs() < 1e-6 && (center[1] - 0.25).abs() < 1e-6);
        mesh.slices[0] = vec![0., 0.1, 0.35, 0.7, 1.];
        assert_eq!(mesh.sample_axis(16, 0, 64), 0.1);
        assert_eq!(mesh.sample_axis(32, 0, 64), 0.35);
        assert_eq!(mesh.sample_axis(64, 0, 64), 1.);
        assert!(Mesh::preset(&d, "warpUnknown").is_err());
        Ok(())
    }
}
