// SPDX-License-Identifier: MPL-2.0
//! Uncached PDF and PDF-compatible Illustrator placements. Page numbers in
//! both PlLd and SoLd are one-based. The renderer sees only the bound bytes.
use super::*;

pub(in crate::psd) fn pdf(
    data: &[u8],
    index: usize,
    [width, height]: [u32; 2],
    budget: &mut u64,
) -> Result<ImageSurface> {
    ensure!(data.len() <= 32 << 20, "PSD embedded PDF byte limit");
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        pixels > 0 && pixels <= 16 << 20 && width.max(height) <= 16384,
        "PSD PDF surface limit"
    );
    *budget = budget.checked_sub(pixels).context("PSD PDF work limit")?;
    let pdf = hayro::hayro_syntax::Pdf::new(data.to_vec())
        .map_err(|e| anyhow::anyhow!("PSD embedded PDF: {e:?}"))?;
    let page = pdf
        .pages()
        .iter()
        .nth(index)
        .context("PSD embedded PDF page")?;
    let (w, h) = page.render_dimensions();
    ensure!(
        w.is_finite() && h.is_finite() && w > 0.001 && h > 0.001,
        "PSD PDF page dimensions"
    );
    // hayro truncates the scaled page bounds to u16. Round the scale
    // upwards by one ULP to avoid losing the final row or column.
    let pixmap = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &hayro::PixmapSettings {
            x_scale: (width as f32 / w).next_up(),
            y_scale: (height as f32 / h).next_up(),
            ..Default::default()
        },
    );
    ensure!(
        u32::from(pixmap.width()) == width && u32::from(pixmap.height()) == height,
        "PSD PDF raster dimensions"
    );
    let mut rgba = pixmap.data_as_u8_slice().to_vec();
    for p in rgba.chunks_exact_mut(4) {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(ImageSurface {
        width,
        height,
        rgba,
    })
}

// Older Illustrator/EPS artwork stores paths as numeric operands and paint
// operators. Do not interpret PostScript, expand procedures or open resources.
pub(in crate::psd) fn illustrator(
    data: &[u8],
    size: [u32; 2],
    budget: &mut u64,
) -> Result<ImageSurface> {
    use crysirror_core::vector_scene::{
        PathCommand as Cmd, VectorBrush, VectorLineCap, VectorLineJoin, VectorNode,
        VectorSceneSpec, VectorStroke,
    };
    ensure!(data.len() <= 8 << 20, "PSD Illustrator byte limit");
    let pixels = u64::from(size[0]) * u64::from(size[1]);
    ensure!(
        pixels > 0 && pixels <= 16 << 20,
        "PSD Illustrator dimensions"
    );
    *budget = budget
        .checked_sub(pixels)
        .context("PSD Illustrator work limit")?;
    let text = String::from_utf8_lossy(data);
    let lines = || text.split(['\r', '\n']).map(str::trim);
    let bounds = |key: &str| {
        lines().find_map(|line| {
            let mut words = line.strip_prefix(key)?.split_ascii_whitespace();
            let mut bounds = [0f32; 4];
            for v in &mut bounds {
                *v = words.next()?.parse().ok()?;
                if !v.is_finite() || v.abs() > 1e7 {
                    return None;
                }
            }
            Some(bounds)
        })
    };
    let [left, bottom, right, top] = bounds("%%HiResBoundingBox:")
        .or_else(|| bounds("%%BoundingBox:"))
        .context("PSD Illustrator bounding box")?;
    ensure!(
        right - left > 0.001 && top - bottom > 0.001,
        "PSD Illustrator bounds"
    );
    let sx = size[0] as f32 / (right - left);
    let sy = size[1] as f32 / (top - bottom);
    let transform = [sx, 0., 0., -sy, -left * sx, top * sy];
    let mut nodes = vec![];
    let mut path = vec![];
    let mut current = [0.; 2];
    let mut fill = [0, 0, 0, 255];
    let mut stroke = fill;
    let mut width = 1f32;
    let mut state = Vec::new();
    let mut operands = Vec::with_capacity(8);
    let mut skip = false;
    let mut count = 0;
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    for line in lines() {
        if line.starts_with("%%BeginProlog")
            || line.starts_with("%%BeginSetup")
            || line.starts_with("%%BeginDocument")
        {
            skip = true;
        } else if line.starts_with("%%EndProlog")
            || line.starts_with("%%EndSetup")
            || line.starts_with("%%EndDocument")
        {
            skip = false;
        }
        if skip || line.starts_with('%') {
            continue;
        }
        let line = line.split('%').next().unwrap_or_default();
        if line.contains(['{', '}', '(', ')', '/']) {
            operands.clear();
            continue;
        }
        for token in line.split_ascii_whitespace() {
            if let Ok(n) = token.parse::<f32>() {
                ensure!(n.is_finite() && n.abs() <= 1e7, "PSD Illustrator operand");
                if operands.len() == 8 {
                    operands.clear();
                }
                operands.push(n);
                continue;
            }
            let color = match (token, operands.as_slice()) {
                ("g" | "G" | "setgray", [g]) => Some([byte(*g), byte(*g), byte(*g), 255]),
                ("Xa" | "XA" | "rg" | "RG" | "setrgbcolor", [r, g, b]) => {
                    Some([byte(*r), byte(*g), byte(*b), 255])
                }
                ("k" | "K" | "setcmykcolor", [c, m, y, k]) => Some([
                    byte((1. - c) * (1. - k)),
                    byte((1. - m) * (1. - k)),
                    byte((1. - y) * (1. - k)),
                    255,
                ]),
                _ => None,
            };
            if let Some(color) = color {
                if token.starts_with("set") {
                    fill = color;
                    stroke = color;
                } else if token.as_bytes()[token.len() - 1].is_ascii_uppercase() {
                    stroke = color;
                } else {
                    fill = color;
                }
            }
            match (token, operands.as_slice()) {
                ("q" | "gsave", _) => {
                    ensure!(state.len() < 128, "PSD Illustrator state stack");
                    state.push((fill, stroke, width));
                }
                ("Q" | "grestore", _) => {
                    if let Some(saved) = state.pop() {
                        (fill, stroke, width) = saved;
                    }
                }
                ("w" | "setlinewidth", [v]) => width = v.clamp(0.01, 4096.),
                ("m" | "moveto", [x, y]) => {
                    current = [*x, *y];
                    path.push(Cmd::Move { to: current });
                }
                ("l" | "L" | "lineto", [x, y]) => {
                    current = [*x, *y];
                    path.push(Cmd::Line { to: current });
                }
                ("c" | "C" | "curveto", [a, b, c, d, x, y]) => {
                    current = [*x, *y];
                    path.push(Cmd::Cubic {
                        control1: [*a, *b],
                        control2: [*c, *d],
                        to: current,
                    });
                }
                ("v" | "V" | "y" | "Y", [a, b, x, y]) => {
                    let to = [*x, *y];
                    let (control1, control2) = if matches!(token, "v" | "V") {
                        (current, [*a, *b])
                    } else {
                        ([*a, *b], to)
                    };
                    path.push(Cmd::Cubic {
                        control1,
                        control2,
                        to,
                    });
                    current = to;
                }
                ("re" | "rectfill" | "rectstroke", [x, y, w, h]) => {
                    current = [*x, *y];
                    path.extend([
                        Cmd::Move { to: current },
                        Cmd::Line { to: [x + w, *y] },
                        Cmd::Line { to: [x + w, y + h] },
                        Cmd::Line { to: [*x, y + h] },
                        Cmd::Close,
                    ]);
                }
                ("h" | "closepath", _) => path.push(Cmd::Close),
                ("n" | "N" | "newpath", _) => path.clear(),
                _ => {}
            }
            operands.clear();
            let paint_fill = matches!(
                token,
                "f" | "F" | "B" | "b" | "fill" | "eofill" | "rectfill"
            );
            let paint_stroke = matches!(token, "s" | "S" | "B" | "b" | "stroke" | "rectstroke");
            ensure!(path.len() <= 131072, "PSD Illustrator path limit");
            if (paint_fill || paint_stroke) && !path.is_empty() {
                if matches!(token, "s" | "b" | "f") {
                    path.push(Cmd::Close);
                }
                count += path.len();
                ensure!(
                    nodes.len() < 8192 && count <= 262144,
                    "PSD Illustrator drawing limit"
                );
                nodes.push(VectorNode::Path {
                    commands: std::mem::take(&mut path),
                    transform,
                    fill: paint_fill.then_some(VectorBrush::Solid { color: fill }),
                    stroke: paint_stroke.then(|| VectorStroke {
                        brush: VectorBrush::Solid { color: stroke },
                        width,
                        cap: VectorLineCap::Butt,
                        join: VectorLineJoin::Miter,
                        miter_limit: 10.,
                        dash: vec![],
                        dash_offset: 0.,
                        start_cap: None,
                        end_cap: None,
                        inset: false,
                        outset: false,
                        side: 0,
                        compound: vec![],
                        min_device_width: 0.,
                    }),
                    even_odd: token == "eofill",
                    anti_alias: true,
                });
            }
        }
    }
    ensure!(!nodes.is_empty(), "PSD Illustrator has no supported paths");
    crate::vector_scene::render(
        &VectorSceneSpec {
            size,
            clear: [0; 4],
            bitmaps: BTreeMap::new(),
            nodes,
        },
        &|| Ok(()),
    )
}
