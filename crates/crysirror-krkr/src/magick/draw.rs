// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9 magickpp/drawable.cpp. The factory values own a snapshot
//! of their parameters. A malformed list never publishes a partial image.
use super::*;
use crysirror_image::{
    canvas2d::{Canvas2d, Cap, Join, PatternSource, Style},
    vector_geometry as mat,
};

const OPS: &[(&str, usize)] = &[
    ("Point", 2),
    ("PointSize", 1),
    ("PushGraphicContext", 0),
    ("PopGraphicContext", 0),
    ("PushPattern", 5),
    ("PopPattern", 0),
    ("Rectangle", 4),
    ("RoundRectangle", 6),
    ("Rotation", 1),
    ("Scaling", 2),
    ("SkewX", 1),
    ("SkewY", 1),
    ("Translation", 2),
    ("Viewbox", 4),
    ("DashArray", 1),
    ("DashOffset", 1),
    ("StrokeLineCap", 1),
    ("StrokeLineJoin", 1),
    ("MiterLimit", 1),
    ("StrokeAntialias", 1),
    ("StrokeColor", 1),
    ("StrokeOpacity", 1),
    ("StrokeWidth", 1),
    ("TextAntialias", 1),
    ("TextDecoration", 1),
    ("TextUnderColor", 1),
    ("FillColor", 1),
    ("FillPattern", 1),
    ("StrokePattern", 1),
    ("Line", 4),
    ("Text", 3),
    ("Circle", 4),
];
pub(super) fn install(rt: &mut Rt, module: H) {
    let class = rt.alloc_ordinary_object();
    rt.add_object_class_info(class, "Drawable");
    for &(name, n) in OPS {
        rt.register_object_native(class, name, move |rt: &mut Rt, _, mut a: Vec<V>| {
            if a.len() != n {
                return Err(TjsError::bad_param_count());
            }
            if name.ends_with("Color")
                && let Some(h) = a[0].object_handle()
            {
                a[0] = V::Octet(rgba(rt, h)?.to_vec());
            }
            if name == "DashArray" {
                let d = rt
                    .array_elements(arg(&a, 0)?)
                    .ok_or_else(TjsError::invalid_param)?
                    .to_vec();
                a[0] = V::Object(rt.alloc_array_object(d));
            }
            let op = rt.alloc_ordinary_object();
            rt.add_object_class_info(op, "Drawable");
            rt.set_object_member(op, "__operation", V::String(name.into()));
            let args = rt.alloc_array_object(a);
            rt.set_object_member(op, "__args", V::Object(args));
            Ok(V::Object(op))
        });
    }
    rt.set_object_member(module, "Drawable", V::Object(class));
    for (name, n) in [
        ("ButtCap", 1),
        ("RoundCap", 2),
        ("SquareCap", 3),
        ("MiterJoin", 1),
        ("RoundJoin", 2),
        ("BevelJoin", 3),
        ("NoDecoration", 1),
        ("UnderlineDecoration", 2),
        ("OverlineDecoration", 3),
        ("LineThroughDecoration", 4),
    ] {
        rt.set_object_member(module, name, V::Integer(n));
    }
}
pub(super) fn attach(rt: &mut Rt, h: H) {
    let fill = color(rt, [0.; 4]);
    let stroke = color(rt, [0., 0., 0., 1.]);
    rt.set_object_member(h, "fillColor", fill);
    rt.set_object_member(h, "strokeColor", stroke);
    for (k, v) in [
        ("strokeWidth", 1),
        ("strokeAntiAlias", 1),
        ("strokeMiterLimit", 10),
        ("strokeLineCap", 1),
        ("strokeLineJoin", 1),
        ("strokeDashOffset", 0),
        ("fontPointsize", 12),
        ("textAntiAlias", 1),
    ] {
        rt.set_object_member(h, k, V::Integer(v))
    }
    rt.register_object_native(h, "draw", draw);
}
#[derive(Clone)]
struct Text {
    size: u16,
    aa: bool,
    decoration: i64,
    background: [u8; 4],
}
fn text(rt: &Rt, c: &mut Canvas2d, t: &Text, x: f32, y: f32, s: &str) -> Result<()> {
    let host = rt.host();
    let lib = host
        .fonts
        .library
        .as_deref()
        .ok_or_else(|| error("missing font library"))?;
    let layout = host
        .text_measurement
        .as_deref()
        .ok_or_else(|| error("missing font layout"))?;
    let span = crysirror_text::simple_ink::Span {
        font: &host.font,
        text: s,
        size: t.size,
        offset_y: 0,
        style: [false, t.decoration == 2, t.decoration == 4],
    };
    let Some(cell) =
        crysirror_text::simple_ink::raster(lib, layout, [span].into_iter()).map_err(error)?
    else {
        return Ok(());
    };
    let (left, top) = (
        x + cell.origin[0] as f32,
        y - t.size as f32 + cell.origin[1] as f32,
    );
    let (w, h) = (cell.width, cell.height);
    if t.background[3] > 0 {
        c.save();
        c.state.fill = Style::Color(t.background);
        c.fill_rect(left, top, w as f32, h as f32);
        c.restore();
    }
    if t.decoration == 3 {
        c.fill_rect(left, top, w as f32, 1.)
    }
    let mask: Vec<u8> = cell
        .coverage
        .into_iter()
        .map(|x| {
            if t.aa {
                (x * 255.).round() as u8
            } else if x >= 0.5 {
                255
            } else {
                0
            }
        })
        .collect();
    c.draw_coverage(&mask, w, h, left, top, 1., false)
        .map_err(error)
}
fn style(rt: &Rt, v: &V) -> Result<Style> {
    Ok(Style::Color(match v {
        V::Octet(b) => b.as_slice().try_into().map_err(error)?,
        V::String(s) if s.eq_ignore_ascii_case("none") => [0; 4],
        V::Integer(n) => {
            let [_, r, g, b] = (*n as u32).to_be_bytes();
            [r, g, b, 255]
        }
        _ => rgba(rt, v.object_handle().ok_or_else(TjsError::invalid_param)?)?,
    }))
}
fn cap(n: i64) -> Cap {
    match n {
        2 => Cap::Round,
        3 => Cap::Square,
        _ => Cap::Butt,
    }
}
fn join(n: i64) -> Join {
    match n {
        2 => Join::Round,
        3 => Join::Bevel,
        _ => Join::Miter,
    }
}
fn draw(rt: &mut Rt, this: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, this, "draw")?;
    let list = arg(&a, 0)?;
    let ops = rt.array_elements(list).unwrap_or(&a);
    if ops.len() > 65536 {
        return Err(error("drawable limit"));
    }
    let s = image(rt, h)?;
    let mut c = Canvas2d::new(s.width, s.height).map_err(error)?;
    c.state.transform = operations::matrix(rt, h)?;
    c.replace_rgba(&s.rgba).map_err(error)?;
    let property = |k: &str| rt.object_member(h, k);
    c.state.fill = style(rt, &property("fillColor"))?;
    c.state.stroke = style(rt, &property("strokeColor"))?;
    c.state.line_width = property("strokeWidth").to_real()? as f32;
    c.state.anti_alias = property("strokeAntiAlias").is_truthy();
    c.state.miter_limit = property("strokeMiterLimit").to_real()? as f32;
    c.state.cap = cap(property("strokeLineCap").to_integer()?);
    c.state.join = join(property("strokeLineJoin").to_integer()?);
    c.state.dash_offset = property("strokeDashOffset").to_real()? as f32;
    let mut t = Text {
        size: property("fontPointsize").to_integer()?.clamp(1, 1024) as u16,
        aa: property("textAntiAlias").is_truthy(),
        decoration: 0,
        background: [0; 4],
    };
    let mut stack = Vec::new();
    let mut patterns = std::collections::BTreeMap::new();
    let mut tile = None;
    let mut tile_area = 0u64;
    for op in ops {
        let d = op.object_handle().ok_or_else(TjsError::invalid_param)?;
        let k = rt.object_member(d, "__operation").to_tjs_string()?;
        let args = rt
            .object_member(d, "__args")
            .object_handle()
            .and_then(|h| rt.array_elements(h))
            .ok_or_else(TjsError::invalid_param)?;
        if !OPS.contains(&(k.as_str(), args.len())) {
            return Err(error(format!("invalid drawable {k}")));
        }
        let n = |i: usize| -> Result<f32> {
            let x = args[i].to_real()? as f32;
            if x.is_finite() {
                Ok(x)
            } else {
                Err(error("non-finite coordinate"))
            }
        };
        let matrix = match k.as_str() {
            "Translation" => Some([1., 0., 0., 1., n(0)?, n(1)?]),
            "Rotation" => Some(mat::rotation(n(0)?).map_err(error)?),
            "Scaling" => Some([n(0)?, 0., 0., n(1)?, 0., 0.]),
            "SkewX" => Some(mat::shearing(n(0)?.to_radians().tan(), 0.)),
            "SkewY" => Some(mat::shearing(0., n(0)?.to_radians().tan())),
            "Viewbox" => {
                let (x, y) = (n(0)?, n(1)?);
                let (sx, sy) = (
                    c.width() as f32 / (n(2)? - x),
                    c.height() as f32 / (n(3)? - y),
                );
                if !sx.is_finite() || !sy.is_finite() {
                    return Err(error("empty viewbox"));
                }
                Some([sx, 0., 0., sy, -x * sx, -y * sy])
            }
            _ => None,
        };
        if let Some(m) = matrix {
            c.state.transform = mat::combine(c.state.transform, m, false);
            continue;
        }
        match k.as_str() {
            "PushGraphicContext" => {
                if stack.len() >= 64 {
                    return Err(error("context depth limit"));
                }
                c.save();
                stack.push(t.clone())
            }
            "PopGraphicContext" => {
                t = stack.pop().ok_or_else(|| error("empty graphic context"))?;
                c.restore()
            }
            "PushPattern" => {
                if tile.is_some() {
                    return Err(error("nested pattern"));
                }
                let (w, h) = (n(3)? as u32, n(4)? as u32);
                tile_area = tile_area.saturating_add(w as u64 * h as u64);
                if tile_area > 16 << 20 || w == 0 || h == 0 {
                    return Err(error("pattern size limit"));
                }
                let mut next = Canvas2d::new(w, h).map_err(error)?;
                next.state = c.state.clone();
                next.state.transform = [1., 0., 0., 1., -n(1)?, -n(2)?];
                tile = Some((
                    c,
                    args[0].to_tjs_string()?,
                    t.clone(),
                    std::mem::take(&mut stack),
                    n(1)?,
                    n(2)?,
                ));
                c = next;
            }
            "PopPattern" => {
                let (old, id, old_text, old_stack, x, y) =
                    tile.take().ok_or_else(|| error("no pattern"))?;
                let source = PatternSource(c.source().ok_or_else(|| error("empty pattern"))?);
                patterns.insert(
                    id,
                    Style::Pattern {
                        source,
                        repeat_x: true,
                        repeat_y: true,
                        transform: [1., 0., 0., 1., x, y],
                    },
                );
                c = old;
                t = old_text;
                stack = old_stack;
            }
            "FillPattern" | "StrokePattern" => {
                let p = patterns
                    .get(&args[0].to_tjs_string()?)
                    .ok_or_else(|| error("unknown pattern"))?
                    .clone();
                if k == "FillPattern" {
                    c.state.fill = p
                } else {
                    c.state.stroke = p
                }
            }
            "FillColor" => c.state.fill = style(rt, &args[0])?,
            "StrokeColor" => c.state.stroke = style(rt, &args[0])?,
            "StrokeWidth" => c.state.line_width = n(0)?.max(0.),
            "StrokeAntialias" => c.state.anti_alias = args[0].is_truthy(),
            "StrokeLineCap" => c.state.cap = cap(args[0].to_integer()?),
            "StrokeLineJoin" => c.state.join = join(args[0].to_integer()?),
            "MiterLimit" => c.state.miter_limit = n(0)?.max(1.),
            "StrokeOpacity" => {
                if let Style::Color(ref mut p) = c.state.stroke {
                    p[3] = (255. * n(0)?.clamp(0., 1.)).round() as u8
                }
            }
            "DashArray" => {
                let items = rt
                    .array_elements(arg(args, 0)?)
                    .ok_or_else(TjsError::invalid_param)?;
                if items.len() > 1024 {
                    return Err(error("dash limit"));
                }
                c.state.dash = items
                    .iter()
                    .map(|v| Ok(v.to_real()? as f32))
                    .collect::<Result<_>>()?;
            }
            "DashOffset" => c.state.dash_offset = n(0)?,
            "PointSize" => t.size = n(0)?.clamp(1., 1024.) as u16,
            "TextAntialias" => t.aa = args[0].is_truthy(),
            "TextDecoration" => t.decoration = args[0].to_integer()?,
            "TextUnderColor" => {
                if let Style::Color(p) = style(rt, &args[0])? {
                    t.background = p
                }
            }
            "Text" => text(rt, &mut c, &t, n(0)?, n(1)?, &args[2].to_tjs_string()?)?,
            "Point" => c.fill_rect(n(0)?, n(1)?, 1., 1.),
            "Line" | "Rectangle" | "RoundRectangle" | "Circle" => {
                let (x, y, r, b) = (n(0)?, n(1)?, n(2)?, n(3)?);
                c.begin_path();
                match k.as_str() {
                    "Line" => {
                        c.move_to(x, y);
                        c.line_to(r, b)
                    }
                    "Circle" => c.arc(x, y, (r - x).hypot(b - y), 0., std::f32::consts::TAU, false),
                    "RoundRectangle" => {
                        c.round_rect(x, y, r - x, b - y, [(n(4)? + n(5)?) * 0.5; 4])
                    }
                    _ => c.rect(x, y, r - x, b - y),
                }
                if k != "Line" {
                    c.fill(false)
                }
                if c.state.line_width > 0. {
                    c.stroke()
                }
            }
            _ => return Err(error("invalid drawable")),
        }
    }
    if tile.is_some() {
        return Err(error("unterminated pattern"));
    }
    publish(
        rt,
        h,
        Surface {
            width: c.width(),
            height: c.height(),
            rgba: c.to_rgba(),
        },
    )?;
    Ok(V::Void)
}
