// SPDX-License-Identifier: MPL-2.0
//! `Painter2D` of 2022: a path with stroke and fill state behind a handle.
use super::{mesh::Mesh, uir};
use crate::native::{Engine, R, Shared, bind::{on, physics::member}, host, math::{bool_arg, boolean, f32_arg}};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_image::{path_mesh::{self, Clip, LineCap, LineJoin, PathMesh, StrokeStyle}, vector::PathCommand};
use glam::{Mat4, Vec2, Vec4};

const PAINTER: &str = "UnityEngine.UIElements.UIPainter2D";
/// Largest distance between a curve and its chords, in panel units.
const TOLERANCE: f32 = 0.1;

/// What fills a shape; the mesh maps its points into the paint. The managed
/// side keeps the ramp or texture and draws the mesh with it.
#[derive(Clone, Copy)]
enum Paint {
    Color,
    Linear { start: Vec2, end: Vec2 },
    Radial { center: Vec2, radius: f32 },
    Texture,
}

impl Paint {
    fn read(e: &Engine, vm: &mut Runtime, gradient: &Value) -> R<Self> {
        let mut vector = |name: &str| -> R<Vec2> {
            let v = member(vm, gradient, &format!("<{name}>k__BackingField"))?;
            e.layouts.vec2(vm, &v)
        };
        let (start, end, center) = (vector("start")?, vector("end")?, vector("center")?);
        Ok(if member(vm, gradient, "<gradientType>k__BackingField")?.as_i32()? == 1 {
            Self::Radial { center, radius: f32_arg(&member(vm, gradient, "<radius>k__BackingField")?)? }
        } else {
            Self::Linear { start, end }
        })
    }

    /// Linear ramps run along u; radial ones fill the unit square's circle.
    fn uv(self, p: Vec2, transform: &Mat4) -> Vec2 {
        match self {
            Self::Color => Vec2::ZERO,
            Self::Linear { start, end } => {
                let along = end - start;
                Vec2::new((p - start).dot(along) / along.length_squared().max(1e-12), 0.)
            }
            Self::Radial { center, radius } => (p - center) / radius.max(1e-6) * 0.5 + 0.5,
            Self::Texture => transform.transform_point3(p.extend(0.)).truncate(),
        }
    }
}

pub(super) struct Painter {
    measured: bool,
    width: f32,
    stroke: Vec4,
    fill: Vec4,
    cap: i32,
    join: i32,
    miter: f32,
    opacity: f32,
    dashes: Vec<f32>,
    dash_offset: f32,
    stroke_paint: Paint,
    fill_paint: Paint,
    fill_transform: Mat4,
    clips: Vec<Clip>,
    path: Vec<PathCommand>,
    start: Vec2,
    at: Option<Vec2>,
    /// Left, top, right, bottom of everything drawn.
    bounds: Option<[f32; 4]>,
    /// Meshes of `Take*Snapshot`, collected later by a job.
    snapshots: Vec<Mesh>,
}

impl Painter {
    fn new(measured: bool) -> Self {
        let black = Vec4::W;
        Self { measured, width: 1., stroke: black, fill: black, cap: 0, join: 0, miter: 10., opacity: 1., dashes: Vec::new(), dash_offset: 0., stroke_paint: Paint::Color, fill_paint: Paint::Color, fill_transform: Mat4::IDENTITY, clips: Vec::new(), path: Vec::new(), start: Vec2::ZERO, at: None, bounds: None, snapshots: Vec::new() }
    }

    fn move_to(&mut self, p: Vec2) {
        self.path.push(PathCommand::Move { to: p.into() });
        (self.start, self.at) = (p, Some(p));
    }

    /// Without a current point, a segment starts at its first own point.
    fn from(&mut self, p: Vec2) -> Vec2 {
        if self.at.is_none() {
            self.move_to(p);
        } else if matches!(self.path.last(), Some(PathCommand::Close)) {
            self.move_to(self.start);
        }
        self.at.unwrap_or(p)
    }

    fn line_to(&mut self, p: Vec2) {
        self.from(p);
        self.path.push(PathCommand::Line { to: p.into() });
        self.at = Some(p);
    }

    fn cubic_to(&mut self, a: Vec2, b: Vec2, to: Vec2) {
        self.from(a);
        self.path.push(PathCommand::Cubic { control1: a.into(), control2: b.into(), to: to.into() });
        self.at = Some(to);
    }

    fn quad_to(&mut self, a: Vec2, to: Vec2) {
        self.from(a);
        self.path.push(PathCommand::Quad { control: a.into(), to: to.into() });
        self.at = Some(to);
    }

    fn close(&mut self) {
        if self.at.is_some() && !matches!(self.path.last(), Some(PathCommand::Close)) {
            self.path.push(PathCommand::Close);
            self.at = Some(self.start);
        }
    }

    /// Angles grow clockwise on screen, as y points down.
    fn arc(&mut self, center: Vec2, radius: f32, start: f32, end: f32, counter: bool) {
        let turn = std::f32::consts::TAU;
        let mut sweep = end - start;
        if sweep.abs() >= turn {
            sweep = if counter { -turn } else { turn };
        } else if counter && sweep > 0. {
            sweep -= turn;
        } else if !counter && sweep < 0. {
            sweep += turn;
        }
        let at = |angle: f32| center + radius * Vec2::from_angle(angle);
        if self.at.is_some() {
            self.line_to(at(start));
        } else {
            self.move_to(at(start));
        }
        if radius <= 0. || sweep == 0. {
            return;
        }
        let pieces = (sweep.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.);
        let step = sweep / pieces;
        let reach = 4. / 3. * (step / 4.).tan() * radius;
        for i in 0..pieces as u32 {
            let (a, b) = (start + step * i as f32, start + step * (i + 1) as f32);
            self.cubic_to(at(a) + reach * Vec2::from_angle(a).perp(), at(b) - reach * Vec2::from_angle(b).perp(), at(b));
        }
    }

    /// The circle of `radius` tangent to both lines through `corner`.
    fn arc_to(&mut self, corner: Vec2, to: Vec2, radius: f32) {
        let from = self.from(corner);
        let (a, b) = ((from - corner).normalize_or_zero(), (to - corner).normalize_or_zero());
        let turn = a.perp_dot(b);
        if a == Vec2::ZERO || b == Vec2::ZERO || turn.abs() < 1e-6 || radius <= 0. {
            self.line_to(corner);
            return;
        }
        let half = a.dot(b).clamp(-1., 1.).acos() * 0.5;
        let (first, last) = (corner + a * (radius / half.tan()), corner + b * (radius / half.tan()));
        let center = corner + (a + b).normalize() * (radius / half.sin());
        let angle = |p: Vec2| (p - center).to_angle();
        self.arc(center, radius, angle(first), angle(last), turn > 0.);
    }

    fn mesh(&mut self, e: &Engine, fill: Option<bool>) -> Mesh {
        let drawn = self.path.iter().any(|c| !matches!(c, PathCommand::Move { .. } | PathCommand::Close));
        let built = match fill {
            _ if !drawn => Ok(PathMesh::default()),
            Some(even_odd) => path_mesh::fill_mesh(&self.path, even_odd, &self.clips, TOLERANCE),
            None if self.width <= 0. => Ok(PathMesh::default()),
            None => {
                let style = StrokeStyle {
                    width: self.width,
                    cap: if self.cap == 1 { LineCap::Round } else { LineCap::Butt },
                    join: [LineJoin::Miter, LineJoin::Bevel, LineJoin::Round][self.join.clamp(0, 2) as usize],
                    miter_limit: self.miter.max(1.),
                    dashes: self.dashes.clone(),
                    dash_offset: self.dash_offset,
                };
                path_mesh::stroke_mesh(&self.path, &style, &self.clips, TOLERANCE)
            }
        };
        let mesh = built.unwrap_or_else(|err| {
            // Degenerate paths have no area.
            e.warn(format!("Painter2D path: {err:#}"));
            PathMesh::default()
        });
        if self.measured
            && let Some(b) = mesh.bounds()
        {
            let a = self.bounds.unwrap_or(b);
            self.bounds = Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        }
        let (color, paint) = if fill.is_some() { (self.fill, self.fill_paint) } else { (self.stroke, self.stroke_paint) };
        let mut tint = if matches!(paint, Paint::Color) { color } else { Vec4::ONE };
        tint.w *= self.opacity;
        let mut mesh = Mesh::from_path(mesh, tint);
        if !matches!(paint, Paint::Color) {
            mesh.map_uv(|p| paint.uv(p, &self.fill_transform));
        }
        mesh
    }
}

fn with<T>(e: &Engine, handle: &Value, f: impl FnOnce(&mut Painter) -> T) -> R<T> {
    let mut u = uir(e)?;
    let painter = u.painters.get_mut(&handle.as_native_int()?).ok_or_else(|| host("released Painter2D"))?;
    Ok(f(painter))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2022, 1) {
        return;
    }
    let create = |e: &Engine, measured: bool| -> R<Option<Value>> {
        let mut u = uir(e)?;
        let id = u.handle();
        u.painters.insert(id, Painter::new(measured));
        Ok(Some(Value::NativeInt(id)))
    };
    on(vm, e, PAINTER, &["Create"], 0, true, move |e, _, _| create(e, false));
    on(vm, e, PAINTER, &["Create"], 1, true, move |e, _, a| {
        // 2022.1 and 2022.2 pass the longest arc radius instead of a flag.
        create(e, !matches!(a[0], Value::F32(_)) && bool_arg(&a[0])?)
    });
    on(vm, e, PAINTER, &["Destroy"], 1, true, |e, _, a| {
        uir(e)?.painters.remove(&a[0].as_native_int()?);
        Ok(None)
    });
    on(vm, e, PAINTER, &["Reset"], 1, true, |e, _, a| {
        with(e, &a[0], |p| {
            let snapshots = std::mem::take(&mut p.snapshots);
            *p = Painter { snapshots, ..Painter::new(p.measured) };
        })?;
        Ok(None)
    });
    type Float = fn(&mut Painter) -> &mut f32;
    let floats: [(&str, Float); 4] = [("LineWidth", |p| &mut p.width), ("MiterLimit", |p| &mut p.miter), ("Opacity", |p| &mut p.opacity), ("DashOffset", |p| &mut p.dash_offset)];
    for (name, field) in floats {
        on(vm, e, PAINTER, &[&format!("Get{name}")], 1, true, move |e, _, a| Ok(Some(Value::F32(with(e, &a[0], |p| *field(p))?))));
        on(vm, e, PAINTER, &[&format!("Set{name}")], 2, true, move |e, _, a| {
            let value = f32_arg(&a[1])?;
            with(e, &a[0], |p| *field(p) = value)?;
            Ok(None)
        });
    }
    type Int = fn(&mut Painter) -> &mut i32;
    let ints: [(&str, Int); 2] = [("LineCap", |p| &mut p.cap), ("LineJoin", |p| &mut p.join)];
    for (name, field) in ints {
        on(vm, e, PAINTER, &[&format!("Get{name}")], 1, true, move |e, _, a| Ok(Some(Value::I32(with(e, &a[0], |p| *field(p))?))));
        on(vm, e, PAINTER, &[&format!("Set{name}")], 2, true, move |e, _, a| {
            let value = a[1].as_i32()?;
            with(e, &a[0], |p| *field(p) = value)?;
            Ok(None)
        });
    }
    type Color = fn(&mut Painter) -> (&mut Vec4, &mut Paint);
    let colors: [(&str, Color); 2] = [("StrokeColor", |p| (&mut p.stroke, &mut p.stroke_paint)), ("FillColor", |p| (&mut p.fill, &mut p.fill_paint))];
    for (name, field) in colors {
        on(vm, e, PAINTER, &[&format!("Get{name}_Injected")], 2, true, move |e, vm, a| {
            let c = with(e, &a[0], |p| *field(p).0)?;
            e.layouts.write(vm, "UnityEngine.Color", &a[1], &c.to_array())?;
            Ok(None)
        });
        on(vm, e, PAINTER, &[&format!("Set{name}_Injected")], 2, true, move |e, vm, a| {
            let c = e.layouts.color(vm, &a[1])?.into();
            // The paint set last is the one used.
            with(e, &a[0], |p| {
                let (color, paint) = field(p);
                (*color, *paint) = (c, Paint::Color);
            })?;
            Ok(None)
        });
    }
    type Slot = fn(&mut Painter) -> &mut Paint;
    let paints: [(&str, Slot); 2] = [("StrokeFillGradient", |p| &mut p.stroke_paint), ("FillGradient", |p| &mut p.fill_paint)];
    for (name, slot) in paints {
        on(vm, e, PAINTER, &[&format!("Has{name}")], 1, true, move |e, _, a| {
            Ok(boolean(with(e, &a[0], |p| matches!(slot(p), Paint::Linear { .. } | Paint::Radial { .. }))?))
        });
        on(vm, e, PAINTER, &[&format!("Set{name}")], 2, true, move |e, vm, a| {
            let paint = Paint::read(e, vm, &a[1])?;
            with(e, &a[0], |p| *slot(p) = paint)?;
            Ok(None)
        });
    }
    on(vm, e, PAINTER, &["HasFillTexture"], 1, true, |e, _, a| Ok(boolean(with(e, &a[0], |p| matches!(p.fill_paint, Paint::Texture))?)));
    on(vm, e, PAINTER, &["SetHasFillTexture"], 2, true, |e, _, a| {
        let on = bool_arg(&a[1])?;
        with(e, &a[0], |p| {
            if on {
                p.fill_paint = Paint::Texture;
            } else if matches!(p.fill_paint, Paint::Texture) {
                p.fill_paint = Paint::Color;
            }
        })?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["GetFillTransform"], 1, true, |e, vm, a| {
        let m = with(e, &a[0], |p| p.fill_transform)?;
        e.layouts.new_mat4(vm, m).map(Some)
    });
    on(vm, e, PAINTER, &["SetFillTransform"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[1])?;
        with(e, &a[0], |p| p.fill_transform = m)?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["SetDashPattern"], 2, true, |e, vm, a| {
        let pattern = crate::native::bind::renamed6000::elements(vm, &a[1])?.iter().map(f32_arg).collect::<R<Vec<_>>>()?;
        with(e, &a[0], |p| p.dashes = pattern)?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["SetDashGapPattern"], 3, true, |e, _, a| {
        let pattern = vec![f32_arg(&a[1])?, f32_arg(&a[2])?];
        with(e, &a[0], |p| p.dashes = pattern)?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["PushClip"], 1, true, |e, _, a| {
        with(e, &a[0], |p| p.clips.push(Clip { commands: p.path.clone(), even_odd: false }))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["PopClip"], 1, true, |e, _, a| {
        with(e, &a[0], |p| p.clips.pop())?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["GetClipCount"], 1, true, |e, _, a| Ok(Some(Value::I32(with(e, &a[0], |p| p.clips.len() as i32)?))));
    on(vm, e, PAINTER, &["GetStrokeGradient"], 1, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, PAINTER, &["SetStrokeGradient"], 2, true, |e, _, a| {
        if !a[1].is_null() {
            e.warn("Painter2D stroke gradients are drawn in the stroke colour");
        }
        Ok(None)
    });
    on(vm, e, PAINTER, &["BeginPath"], 1, true, |e, _, a| {
        with(e, &a[0], |p| {
            p.path.clear();
            p.at = None;
        })?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["ClosePath"], 1, true, |e, _, a| {
        with(e, &a[0], Painter::close)?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["MoveTo_Injected"], 2, true, |e, vm, a| {
        let to = e.layouts.vec2(vm, &a[1])?;
        with(e, &a[0], |p| p.move_to(to))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["LineTo_Injected"], 2, true, |e, vm, a| {
        let to = e.layouts.vec2(vm, &a[1])?;
        with(e, &a[0], |p| p.line_to(to))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["ArcTo_Injected"], 4, true, |e, vm, a| {
        let (corner, to, radius) = (e.layouts.vec2(vm, &a[1])?, e.layouts.vec2(vm, &a[2])?, f32_arg(&a[3])?);
        with(e, &a[0], |p| p.arc_to(corner, to, radius))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["Arc_Injected"], 6, true, |e, vm, a| {
        let center = e.layouts.vec2(vm, &a[1])?;
        let (radius, start, end) = (f32_arg(&a[2])?, f32_arg(&a[3])?, f32_arg(&a[4])?);
        let counter = a[5].as_i32()? == 1;
        with(e, &a[0], |p| p.arc(center, radius, start, end, counter))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["BezierCurveTo_Injected"], 4, true, |e, vm, a| {
        let (b, c, to) = (e.layouts.vec2(vm, &a[1])?, e.layouts.vec2(vm, &a[2])?, e.layouts.vec2(vm, &a[3])?);
        with(e, &a[0], |p| p.cubic_to(b, c, to))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["QuadraticCurveTo_Injected"], 3, true, |e, vm, a| {
        let (b, to) = (e.layouts.vec2(vm, &a[1])?, e.layouts.vec2(vm, &a[2])?);
        with(e, &a[0], |p| p.quad_to(b, to))?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["GetBBox_Injected"], 2, true, |e, vm, a| {
        let b = with(e, &a[0], |p| p.bounds)?.unwrap_or_default();
        e.layouts.write(vm, "UnityEngine.Rect", &a[1], &[b[0], b[1], b[2] - b[0], b[3] - b[1]])?;
        Ok(None)
    });
    // 2023.2: (handle[, fill rule]) returns the index of the snapshot.
    for (name, arity) in [("TakeStrokeSnapshot", 1), ("TakeFillSnapshot", 2)] {
        on(vm, e, PAINTER, &[name], arity, true, |e, _, a| {
            let fill = match a.get(1) {
                Some(rule) => Some(rule.as_i32()? == 1),
                None => None,
            };
            let index = with(e, &a[0], |p| {
                let mesh = p.mesh(e, fill);
                p.snapshots.push(mesh);
                p.snapshots.len() - 1
            })?;
            Ok(Some(Value::I32(index as i32)))
        });
    }
    on(vm, e, PAINTER, &["ClearSnapshots"], 1, true, |e, _, a| {
        with(e, &a[0], |p| p.snapshots.clear())?;
        Ok(None)
    });
    on(vm, e, PAINTER, &["ExecuteSnapshotFromJob_Injected"], 3, true, |e, vm, a| {
        let index = super::count(&a[1])?;
        let mesh = with(e, &a[0], |p| p.snapshots.get_mut(index).map(std::mem::take))?.ok_or_else(|| host("Painter2D snapshot index"))?;
        mesh.publish(e, vm, 0., &a[2])?;
        Ok(None)
    });
    // Later releases also say whether the painter is detached.
    for arity in [2, 3] {
        on(vm, e, PAINTER, &["Stroke_Injected"], arity, true, move |e, vm, a| {
            let mesh = with(e, &a[0], |p| p.mesh(e, None))?;
            mesh.publish(e, vm, 0., &a[arity - 1])?;
            Ok(None)
        });
    }
    on(vm, e, PAINTER, &["Fill_Injected"], 3, true, |e, vm, a| {
        let even_odd = a[1].as_i32()? == 1;
        let mesh = with(e, &a[0], |p| p.mesh(e, Some(even_odd)))?;
        mesh.publish(e, vm, 0., &a[2])?;
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(p: &Painter) -> f32 {
        let m = path_mesh::fill_mesh(&p.path, false, &[], 0.001).unwrap();
        m.indices.chunks_exact(3).map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec2::from(m.points[i as usize]));
            (b - a).perp_dot(c - a) * 0.5
        }).sum()
    }

    #[test]
    fn arcs_sweep_in_their_direction() {
        use std::f32::consts::{FRAC_PI_2, PI, TAU};
        let sector = |counter| {
            let mut p = Painter::new(false);
            p.move_to(Vec2::ZERO);
            p.arc(Vec2::ZERO, 2., 0., FRAC_PI_2, counter);
            p.close();
            area(&p)
        };
        assert!((sector(false) - PI).abs() < 0.01 && (sector(true) - 3. * PI).abs() < 0.02);
        let mut whole = Painter::new(false);
        whole.arc(Vec2::ONE, 1., 0., TAU, false);
        assert!((area(&whole) - PI).abs() < 0.01);
    }

    #[test]
    fn arc_to_rounds_a_corner() {
        let mut p = Painter::new(false);
        p.move_to(Vec2::ZERO);
        p.arc_to(Vec2::new(10., 0.), Vec2::new(10., 10.), 2.);
        p.line_to(Vec2::new(10., 10.));
        p.line_to(Vec2::new(0., 10.));
        p.close();
        assert!((area(&p) - (100. - 4. * (1. - std::f32::consts::FRAC_PI_4))).abs() < 0.01, "{}", area(&p));
    }
}
