// SPDX-License-Identifier: MPL-2.0
//! IMGUI passes and their repaint output.
//!
//! After LateUpdate every enabled OnGUI script runs once per event: a
//! Layout pass precedes each input event of the frame (mouse buttons, scroll
//! wheel, key presses and typed characters) and the closing Repaint. Each
//! call is bracketed by `GUIUtility.BeginGUI(0, instanceID, 1)` and
//! `EndGUI(1)`, with the master event made current once per frame through
//! `Event.Internal_MakeMasterEventCurrent(0)`. Input passes visit scripts
//! front to back (ascending `GUI.depth`) and stop once the event is used;
//! Repaint visits them back to front, so draws are recorded in paint order.
//! `ExitGUIException` ends a script's pass silently, as in the player.
//!
//! During Repaint, `Graphics.Internal_DrawTexture` and the GUIStyle draws
//! record screen polygons with `GUI.matrix`, the GUIClip offset and its clip
//! rect applied; the finished list is presented above the canvases. A
//! GUIStyle draws the selected state's background (nine-sliced by `border`,
//! grown by `overflow`), then its content image and text inside `padding`,
//! laid out by the shared text generator. `Graphics.DrawTexture` without a
//! material uses the GUI texture shader's doubled colour (neutral 0.5);
//! `GUI.DrawTexture` reads a GUI material first and keeps a unit colour.
use super::{Engine, R, Shared, event, host, on, ptr, state::{Gui, gui}};
use crate::native::bind::{extras::get_field, material::texture_size, text, values::NativeValue};
use crate::native::math::{bool_arg, put};
use crate::native::render::{Clip, Corner, clip_polygon};
use crysirror_dotnet::clr::{Error, MethodHandle, Runtime, Value};
use glam::{Mat4, Vec2, Vec3, Vec4};

/// One recorded draw: convex polygons in bottom-left screen pixels.
pub(crate) struct Draw {
    pub texture: Option<i32>,
    pub polys: Vec<Vec<Corner>>,
}

const MOUSE_DOWN: i32 = 0;
const MOUSE_UP: i32 = 1;
const KEY_DOWN: i32 = 4;
const SCROLL_WHEEL: i32 = 6;
const REPAINT: i32 = 7;
const LAYOUT: i32 = 8;
const USED: i32 = 12;

fn screen_height(e: &Engine) -> f32 {
    crate::native::bind::core::screen_size(e).y
}

// ---- passes ----

/// The pass bracket: the 4.x+ static calls, or the 2.x/3.x ones which take
/// the managed event and id list.
enum Bracket {
    Current([MethodHandle; 3]),
    Legacy(super::legacy::Passes),
}

fn passes(e: &Engine, vm: &mut Runtime) -> R<Bracket> {
    if let Some(m) = e.bags()?.passes.clone() {
        return Ok(Bracket::Current(m));
    }
    if (2..=3).contains(&crate::native::bind::generated_wrappers::release(&e.unity_version))
        && let Some(p) = super::legacy::Passes::find(e, vm)?
    {
        return Ok(Bracket::Legacy(p));
    }
    let u = e.managed_type(vm, "UnityEngine.GUIUtility")?;
    // In 6000.7 Event lives in UICommon. The IMGUI module registers
    // current-event and control resolvers from this companion's .cctor.
    let master = "UnityEngine.EventIMGUIBindings";
    let (ev, event_type) = match e.managed_type_if_loaded(vm, master)? {
        Some(ty) => (ty, master),
        None => (e.managed_type(vm, "UnityEngine.Event")?, "UnityEngine.Event"),
    };
    let m = [
        vm.find_method(u.assembly, "UnityEngine.GUIUtility", "BeginGUI", 3)?,
        // In 6000.7 the managed EndGUI() chooses Layout itself.
        vm.find_method(u.assembly, "UnityEngine.GUIUtility", "EndGUI", 1)
            .or_else(|_| vm.find_method(u.assembly, "UnityEngine.GUIUtility", "EndGUI", 0))?,
        // The display index operand came with multi-display events.
        match vm.find_method(ev.assembly, event_type, "Internal_MakeMasterEventCurrent", 1) {
            Ok(m) => m,
            Err(_) => vm.find_method(ev.assembly, event_type, "Internal_MakeMasterEventCurrent", 0)?,
        },
    ];
    e.bags()?.passes = Some(m.clone());
    Ok(Bracket::Current(m))
}

/// Run the frame's OnGUI passes; the Repaint output replaces the presented list.
pub(crate) fn on_gui(e: &Engine, vm: &mut Runtime) -> R<()> {
    let scripts = crate::native::lifecycle::receivers(e, vm, "OnGUI")?;
    let mut live = Vec::with_capacity(scripts.len());
    for id in scripts {
        if crate::native::lifecycle::receives(e, id)? {
            live.push(id);
        }
    }
    if live.is_empty() {
        gui(e)?.presented.clear();
        return Ok(());
    }
    let methods = passes(e, vm)?;
    if let Bracket::Current(methods) = &methods {
        let master = methods[2].clone();
        let args = master_arguments(vm, &master)?;
        crate::native::lifecycle::guarded(e, vm, "Event.Internal_MakeMasterEventCurrent", |vm| vm.invoke(master, args))?;
    }
    queued_passes(e, vm, &live, &methods, &mut run_script)?;
    let h = screen_height(e);
    let input = e.input()?.clone();
    let mouse = Vec2::new(input.mouse.x, h - input.mouse.y);
    let mut events = Vec::new();
    for b in 0..3 {
        if input.pressed[b] {
            events.push(event::Delivery { raw_type: MOUSE_DOWN, button: b as i32, ..Default::default() });
        }
    }
    if input.scroll != Vec2::ZERO {
        events.push(event::Delivery { raw_type: SCROLL_WHEEL, delta: Vec2::new(input.scroll.x, -input.scroll.y), ..Default::default() });
    }
    let mut keys: Vec<i32> = input.keys_down.iter().copied().collect();
    keys.sort_unstable();
    for k in keys {
        events.push(event::Delivery { raw_type: KEY_DOWN, key: k as u16, ..Default::default() });
    }
    for ch in input.text.encode_utf16() {
        events.push(event::Delivery { raw_type: KEY_DOWN, character: ch, ..Default::default() });
    }
    for b in 0..3 {
        if input.released[b] {
            events.push(event::Delivery { raw_type: MOUSE_UP, button: b as i32, ..Default::default() });
        }
    }
    events.push(event::Delivery { raw_type: REPAINT, ..Default::default() });
    for d in events {
        pass(e, vm, &live, &methods, event::Delivery { raw_type: LAYOUT, ..Default::default() }, mouse, &mut run_script)?;
        pass(e, vm, &live, &methods, d, mouse, &mut run_script)?;
    }
    Ok(())
}

fn master_arguments(vm: &Runtime, master: &MethodHandle) -> R<&'static [Value]> {
    let arity = vm.assembly(master.assembly)?.method(master.token)?.signature.params.len();
    Ok(&[Value::I32(0)][..arity])
}

type Runner<'a> = &'a mut dyn FnMut(&Engine, &mut Runtime, i32) -> R<bool>;

// Never keep the queue lock while calling OnGUI. Scripts may peek, pop
// or post events themselves. Limit this frame to the initial batch size.
fn queued_passes(e: &Engine, vm: &mut Runtime, scripts: &[i32], m: &Bracket, run: Runner) -> R<()> {
    let count = e.bags()?.queued_events.len();
    for _ in 0..count {
        let Some((d, mouse, snapshot)) = event::queue::take(e)? else { break };
        if d.raw_type != LAYOUT {
            pass(e, vm, scripts, m, event::Delivery { raw_type: LAYOUT, ..Default::default() }, mouse, run)?;
        }
        let saved = event::queue::master(e)?;
        let result = pass_event(e, vm, scripts, m, d, mouse, Some(&snapshot), run);
        event::queue::prime(e, &saved)?;
        result?;
    }
    Ok(())
}

fn pass(e: &Engine, vm: &mut Runtime, scripts: &[i32], m: &Bracket, d: event::Delivery, mouse: Vec2, run: Runner) -> R<()> {
    pass_event(e, vm, scripts, m, d, mouse, None, run)
}

#[allow(clippy::too_many_arguments)]
fn pass_event(e: &Engine, vm: &mut Runtime, scripts: &[i32], m: &Bracket, d: event::Delivery, mouse: Vec2, queued: Option<&event::EventData>, run: Runner) -> R<()> {
    let repaint = d.raw_type == REPAINT;
    let mut order: Vec<(i32, i32)> = {
        let g = gui(e)?;
        scripts.iter().map(|&id| (g.depths.get(&id).copied().unwrap_or(0), id)).collect()
    };
    if repaint {
        order.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
    } else {
        order.sort_by_key(|&(depth, _)| depth);
    }
    {
        let mut g = gui(e)?;
        g.in_gui = true;
        g.repaint = repaint;
        if repaint {
            g.draws.clear();
        }
    }
    let result = (|| -> R<()> {
        // Input reaches the 2.x/3.x windows before any script.
        if let Bracket::Legacy(p) = m
            && !repaint
        {
            super::legacy::Passes::prime(e, vm, d, mouse)?;
            reset_draw_state(e, 0)?;
            let eaten = p.begin_windows(e, vm)?;
            if eaten && d.raw_type != LAYOUT {
                return Ok(());
            }
        }
        for (depth, id) in order {
            if id != 0 && !crate::native::lifecycle::receives(e, id)? {
                continue;
            }
            reset_draw_state(e, depth)?;
            let m = match m {
                Bracket::Current(m) => m,
                Bracket::Legacy(p) => {
                    super::legacy::Passes::prime(e, vm, d, mouse)?;
                    crate::native::lifecycle::guarded(e, vm, "GUIUtility.BeginGUI", |vm| p.begin(e, vm, id).map(|()| None))?;
                    if run(e, vm, id)? {
                        p.unwind(vm)?;
                    } else {
                        crate::native::lifecycle::guarded(e, vm, "GUIUtility.EndGUI", |vm| p.end(e, vm, id, true, false).map(|()| None))?;
                    }
                    let mut g = gui(e)?;
                    let depth = g.depth;
                    g.depths.insert(id, depth);
                    drop(g);
                    if !repaint && d.raw_type != LAYOUT && super::legacy::Passes::event_type(e, vm)? == USED {
                        return Ok(());
                    }
                    continue;
                }
            };
            if let Some(snapshot) = queued {
                event::queue::prime(e, snapshot)?;
            } else {
                event::prime(e, d, mouse)?;
            }
            let (begin, end) = (m[0].clone(), m[1].clone());
            let owner = {
                let sig = vm.assembly(begin.assembly)?.method(begin.token)?.signature.params[1].clone();
                crate::native::bind::entity_ids::typed(vm, begin.assembly, &sig, Value::I32(id))?
            };
            crate::native::lifecycle::guarded(e, vm, "GUIUtility.BeginGUI", |vm| vm.invoke(begin, &[Value::I32(0), owner, Value::I32(1)]))?;
            run(e, vm, id)?;
            let args: &[Value] = if vm.assembly(end.assembly)?.method(end.token)?.signature.params.is_empty() {
                &[]
            } else {
                &[Value::I32(1)]
            };
            crate::native::lifecycle::guarded(e, vm, "GUIUtility.EndGUI", |vm| vm.invoke(end, args))?;
            {
                let mut g = gui(e)?;
                let depth = g.depth;
                g.depths.insert(id, depth);
            }
            if !repaint && d.raw_type != LAYOUT && event::current_type(e)? == USED {
                break;
            }
        }
        if let Bracket::Legacy(p) = m {
            super::legacy::Passes::prime(e, vm, d, mouse)?;
            reset_draw_state(e, 0)?;
            p.end_windows(e, vm)?;
        }
        Ok(())
    })();
    let mut g = gui(e)?;
    g.in_gui = false;
    g.repaint = false;
    if repaint {
        g.presented = std::mem::take(&mut g.draws);
    }
    result
}

fn reset_draw_state(e: &Engine, depth: i32) -> R<()> {
    let mut g = gui(e)?;
    g.depth = depth;
    g.matrix = Mat4::IDENTITY;
    g.clips.clear();
    g.transforms.clear();
    g.scissor = None;
    g.gui_material = false;
    Ok(())
}

/// Run a script's OnGUI; true when `ExitGUIException` ended it.
fn run_script(e: &Engine, vm: &mut Runtime, id: i32) -> R<bool> {
    let (wrapper, ty) = {
        let w = e.world()?;
        let Ok(o) = w.obj(id) else { return Ok(false) };
        (o.wrapper.object(), o.ty.clone())
    };
    let Some(method) = e.message(vm, &ty, "OnGUI")? else { return Ok(false) };
    match vm.invoke(method, &[Value::Object(wrapper)]) {
        Ok(_) => Ok(false),
        Err(Error::Managed { type_name, .. }) if type_name == "UnityEngine.ExitGUIException" => Ok(true),
        Err(err @ Error::Managed { .. }) => {
            crate::native::lifecycle::guarded_with(e, vm, |vm| format!("{}.OnGUI", vm.type_name(&ty).unwrap_or_default()), |_| Err(err))?;
            Ok(false)
        }
        Err(err) => Err(err),
    }
}

// ---- geometry ----

/// GUI point (top-left origin, current clip space) to bottom-left screen pixels.
fn to_screen(g: &Gui, h: f32, p: Vec2) -> Vec2 {
    let q = if g.transforms.is_empty() {
        let offset = g.clips.last().map_or(Vec2::ZERO, |c| Vec2::new(c[0], c[1]));
        g.matrix.transform_point3((p + offset).extend(0.0))
    } else {
        g.object_matrix().transform_point3(p.extend(0.0))
    };
    Vec2::new(q.x, h - q.y)
}

/// The innermost GUIClip rect in bottom-left screen pixels.
fn clip_rect(g: &Gui, h: f32) -> Option<Clip> {
    if let Some(t) = g.transforms.last() {
        if t.depth == g.clips.len() { return None; }
        let c = g.clips.last()?;
        let lo = to_screen(g, h, Vec2::ZERO);
        let hi = to_screen(g, h, Vec2::new(c[2],c[3]));
        return Some([lo.x.min(hi.x),lo.y.min(hi.y),lo.x.max(hi.x),lo.y.max(hi.y)]);
    }
    let c = g.scissor.as_ref().or(g.clips.last())?;
    let a = g.matrix.transform_point3(Vec3::new(c[0], c[1], 0.0));
    let b = g.matrix.transform_point3(Vec3::new(c[0] + c[2], c[1] + c[3], 0.0));
    Some([a.x.min(b.x), h - a.y.max(b.y), a.x.max(b.x), h - a.y.min(b.y)])
}

/// A GUI-space quad: rect (x, y, w, h; y down) and uv rect (u, v, w, h; y up).
fn quad(g: &Gui, h: f32, r: [f32; 4], uv: [f32; 4], color: Vec4) -> Vec<Corner> {
    let corner = |x: f32, y: f32, u: f32, v: f32| Corner { p: to_screen(g, h, Vec2::new(x, y)), uv: Vec2::new(u, v), color };
    vec![
        corner(r[0], r[1], uv[0], uv[1] + uv[3]),
        corner(r[0] + r[2], r[1], uv[0] + uv[2], uv[1] + uv[3]),
        corner(r[0] + r[2], r[1] + r[3], uv[0] + uv[2], uv[1]),
        corner(r[0], r[1] + r[3], uv[0], uv[1]),
    ]
}

/// Nine-slice `rect` by pixel borders (left, right, top, bottom) of a
/// `size` texture; corners keep their pixel size, shrinking evenly when the
/// rect is smaller than the borders.
pub(crate) fn nine_slice(g: &Gui, h: f32, r: [f32; 4], uv: [f32; 4], border: [i32; 4], size: (i32, i32), color: Vec4) -> Vec<Vec<Corner>> {
    let [l, rt, t, b] = border.map(|v| v.max(0) as f32);
    if l + rt + t + b == 0.0 || size.0 <= 0 || size.1 <= 0 {
        return vec![quad(g, h, r, uv, color)];
    }
    let sx = if l + rt > r[2] && l + rt > 0.0 { r[2] / (l + rt) } else { 1.0 };
    let sy = if t + b > r[3] && t + b > 0.0 { r[3] / (t + b) } else { 1.0 };
    let xs = [r[0], r[0] + l * sx, r[0] + r[2] - rt * sx, r[0] + r[2]];
    let ys = [r[1], r[1] + t * sy, r[1] + r[3] - b * sy, r[1] + r[3]];
    let (tw, th) = (size.0 as f32, size.1 as f32);
    let us = [uv[0], uv[0] + l / tw, uv[0] + uv[2] - rt / tw, uv[0] + uv[2]];
    // v runs upward while GUI rows run downward.
    let vs = [uv[1] + uv[3], uv[1] + uv[3] - t / th, uv[1] + b / th, uv[1]];
    let mut out = Vec::new();
    for j in 0..3 {
        for i in 0..3 {
            let cell = [xs[i], ys[j], xs[i + 1] - xs[i], ys[j + 1] - ys[j]];
            if cell[2] <= 0.0 || cell[3] <= 0.0 {
                continue;
            }
            let cuv = [us[i], vs[j + 1], us[i + 1] - us[i], vs[j] - vs[j + 1]];
            out.push(quad(g, h, cell, cuv, color));
        }
    }
    out
}

// Clip in each mask's own coordinates, including rotated and sheared
// masks. Transforming a screen-space bounding box leaks pixels at corners.
fn transformed_clip(g: &Gui, h: f32, mut p: Vec<Corner>) -> Vec<Corner> {
    for t in &g.transforms {
        let [x, y, w, d] = t.rect;
        if !(w > 0. && d > 0.) || t.clip.determinant() == 0. {
            return Vec::new();
        }
        let inverse = t.clip.inverse();
        for v in &mut p {
            v.p = inverse
                .transform_point3(Vec3::new(v.p.x, h - v.p.y, 0.))
                .truncate();
        }
        p = clip_polygon(p, [x, y, x + w, y + d]);
        for v in &mut p {
            let q = t.clip.transform_point3(v.p.extend(0.));
            v.p = Vec2::new(q.x, h - q.y);
        }
    }
    p
}

pub(super) fn hit(g: &Gui, h: f32, mouse: Vec2, rect: [f32; 4]) -> bool {
    let p = Vec3::new(mouse.x, h - mouse.y, 0.);
    let inside =
        |p: Vec3, [x, y, w, d]: [f32; 4]| p.x >= x && p.y >= y && p.x < x + w && p.y < y + d;
    let m = g.object_matrix();
    m.determinant() != 0.
        && inside(m.inverse().transform_point3(p), rect)
        && g.transforms.iter().all(|t| {
            t.clip.determinant() != 0. && inside(t.clip.inverse().transform_point3(p), t.rect)
        })
}

fn record(g: &mut Gui, h: f32, texture: Option<i32>, polys: Vec<Vec<Corner>>) {
    let clip = clip_rect(g, h);
    let polys: Vec<Vec<Corner>> = polys
        .into_iter()
        .map(|p| match clip {
            Some(c) => clip_polygon(p, c),
            None => p,
        })
        .map(|p| transformed_clip(g,h,p))
        .filter(|p| p.len() >= 3)
        .collect();
    if !polys.is_empty() {
        g.draws.push(Draw { texture, polys });
    }
}

pub(super) fn text_rect(e: &Engine, p: Vec2, size: Vec2, color: [f32; 4], clip: Option<[f32; 4]>) -> R<()> {
    let mut a = p;
    let mut b = p + size;
    if let Some([x, y, w, h]) = clip {
        a = a.max(Vec2::new(x, y));
        b = b.min(Vec2::new(x + w, y + h));
    }
    if b.x > a.x && b.y > a.y {
        let height = screen_height(e);
        let mut g = gui(e)?;
        let poly = quad(&g, height, [a.x, a.y, b.x - a.x, b.y - a.y],
            [0., 0., 1., 1.], Vec4::from_array(color));
        record(&mut g, height, None, vec![poly]);
    }
    Ok(())
}

fn warn_outside(e: &Engine, what: &str) {
    static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if WARNED.set(()).is_ok() {
        e.warn(format!("{what} outside an OnGUI Repaint pass is not presented"));
    }
}

/// A Color or Color32 value as linear 0..1 components.
fn color_value(e: &Engine, vm: &mut Runtime, v: &Value) -> R<Vec4> {
    let ty = match v {
        Value::Struct(s) => vm.type_name(&s.ty)?,
        _ => return Err(host("expected a colour")),
    };
    if ty == "UnityEngine.Color32" {
        let c = ["r", "g", "b", "a"].map(|n| get_field(vm, v, n).ok().and_then(|x| x.as_i32().ok()).unwrap_or(0));
        return Ok(Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32) / 255.0);
    }
    Ok(Vec4::from_array(e.layouts.color(vm, v)?))
}

fn draw_texture(e: &Engine, vm: &mut Runtime, args: &Value) -> R<()> {
    let args = crate::native::math::deref(vm, args)?;
    let field = |vm: &Runtime, n: &str| get_field(vm, &args, n);
    let border = ["leftBorder", "rightBorder", "topBorder", "bottomBorder"].map(|n| field(vm, n).ok().and_then(|v| v.as_i32().ok()).unwrap_or(0));
    let (screen, source, color) = (field(vm, "screenRect")?, field(vm, "sourceRect")?, field(vm, "color")?);
    let texture = field(vm, "texture")?;
    let material = field(vm, "mat").unwrap_or(Value::Null);
    draw_texture_parts(e, vm, [&screen, &source], border, Some(&color), &texture, &material)
}

/// The operands of `Graphics.DrawTexture`; no colour is the neutral grey
/// its shorter C# overloads pass.
fn draw_texture_parts(e: &Engine, vm: &mut Runtime, rects: [&Value; 2], border: [i32; 4], color: Option<&Value>, texture: &Value, material: &Value) -> R<()> {
    let gui_material = std::mem::take(&mut gui(e)?.gui_material);
    let (in_gui, repaint) = {
        let g = gui(e)?;
        (g.in_gui, g.repaint)
    };
    if !in_gui || !repaint {
        if !in_gui {
            warn_outside(e, "Graphics.DrawTexture");
        }
        return Ok(());
    }
    let screen = e.layouts.rect(vm, rects[0])?;
    let source = e.layouts.rect(vm, rects[1])?;
    let mut color = match color {
        Some(v) => color_value(e, vm, v)?,
        None => Vec4::splat(0.5),
    };
    let texture = e.world()?.try_id(texture);
    if material.is_null() && !gui_material {
        color = (color * 2.0).min(Vec4::ONE);
    }
    let size = match texture {
        Some(t) => texture_size(e, t)?,
        None => (0, 0),
    };
    let h = screen_height(e);
    let mut g = gui(e)?;
    let polys = nine_slice(&g, h, screen, source, border, size, color);
    record(&mut g, h, texture, polys);
    Ok(())
}

// ---- 2019 UIElements ImmediateStylePainter ----

/// Whether immediate painting records now (an OnGUI Repaint pass).
fn painting(e: &Engine, what: &str) -> R<bool> {
    let (in_gui, repaint) = {
        let g = gui(e)?;
        (g.in_gui, g.repaint)
    };
    if !in_gui {
        warn_outside(e, what);
    }
    Ok(in_gui && repaint)
}

/// A solid rect, or its frame when border widths are given (left, top,
/// right, bottom). Corner radii are not rounded.
fn paint_rect(e: &Engine, r: [f32; 4], color: Vec4, border: Vec4) {
    let h = screen_height(e);
    let Ok(mut g) = gui(e) else { return };
    let rects = if border == Vec4::ZERO {
        vec![r]
    } else {
        vec![
            [r[0], r[1], border.x, r[3]],
            [r[0] + r[2] - border.z, r[1], border.z, r[3]],
            [r[0], r[1], r[2], border.y],
            [r[0], r[1] + r[3] - border.w, r[2], border.w],
        ]
    };
    let polys = rects.into_iter().filter(|q| q[2] > 0. && q[3] > 0.).map(|q| quad(&g, h, q, [0., 0., 1., 1.], color)).collect();
    record(&mut g, h, None, polys);
}

fn install_painter_2019(vm: &mut Runtime, e: &Shared) {
    const P: &str = "UnityEngine.UIElements.ImmediateStylePainter";
    on(vm, e, P, &["DrawRect_Injected"], 4, true, |e, vm, a| {
        if !painting(e, "ImmediateStylePainter.DrawRect")? {
            return Ok(None);
        }
        let r = e.layouts.rect(vm, &a[0])?;
        let color = Vec4::from_array(e.layouts.color(vm, &a[1])?);
        let border = e.layouts.vec4(vm, &a[2])?;
        paint_rect(e, r, color, border);
        Ok(None)
    });
    on(vm, e, P, &["DrawTexture_Injected"], 11, true, |e, vm, a| {
        if !painting(e, "ImmediateStylePainter.DrawTexture")? {
            return Ok(None);
        }
        let screen = e.layouts.rect(vm, &a[0])?;
        let texture = e.world()?.try_id(&a[1]);
        let source = e.layouts.rect(vm, &a[2])?;
        let color = Vec4::from_array(e.layouts.color(vm, &a[3])?);
        let border = [a[6].as_i32()?, a[8].as_i32()?, a[7].as_i32()?, a[9].as_i32()?];
        let size = match texture { Some(t) => texture_size(e, t)?, None => (0, 0) };
        let h = screen_height(e);
        let mut g = gui(e)?;
        let polys = nine_slice(&g, h, screen, source, border, size, color);
        record(&mut g, h, texture, polys);
        Ok(None)
    });
    on(vm, e, P, &["DrawText_Injected"], 11, true, |e, vm, a| {
        if !painting(e, "ImmediateStylePainter.DrawText")? {
            return Ok(None);
        }
        let area = e.layouts.rect(vm, &a[0])?;
        let label = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        let mut font = a[2].clone();
        if e.world()?.try_id(&font).is_none() {
            font = text::builtin_font(e, vm)?;
        }
        let color = Vec4::from_array(e.layouts.color(vm, &a[5])?);
        let wrap = bool_arg(&a[7])?;
        let extents = Vec2::new(if wrap { crate::native::math::f32_arg(&a[8])? } else { area[2] }, area[3]).max(Vec2::ZERO);
        let Some((atlas, quads)) = text::gui_text(e, vm, &font, &label, a[3].as_i32()?, a[4].as_i32()? as u8, bool_arg(&a[9])?, wrap, a[6].as_i32()?, extents)? else {
            return Ok(None);
        };
        let h = screen_height(e);
        let mut g = gui(e)?;
        let mut polys: Vec<Vec<Corner>> = quads
            .into_iter()
            .map(|q| q.iter().map(|&(pos, uv, run)| {
                let tint = if run == [255; 4] { color } else { Vec4::new(run[0] as f32, run[1] as f32, run[2] as f32, run[3] as f32 * color.w) / 255.0 };
                Corner { p: to_screen(&g, h, Vec2::new(area[0] + pos.x, area[1] - pos.y)), uv, color: tint }
            }).collect())
            .collect();
        // TextClipping.Clip is 1.
        if a[10].as_i32()? == 1 {
            let lo = to_screen(&g, h, Vec2::new(area[0], area[1]));
            let hi = to_screen(&g, h, Vec2::new(area[0] + area[2], area[1] + area[3]));
            let c = [lo.x.min(hi.x), lo.y.min(hi.y), lo.x.max(hi.x), lo.y.max(hi.y)];
            polys = polys.into_iter().map(|p| clip_polygon(p, c)).collect();
        }
        record(&mut g, h, Some(atlas), polys);
        Ok(None)
    });
}

// ---- GUIStyle ----

fn property(e: &Engine, owner: isize, name: &str) -> R<Value> {
    Ok(e.bags()?.values.get(&(owner, name.to_owned())).map_or(Value::Null, |(v, _)| v.clone()))
}

fn int_property(e: &Engine, owner: isize, name: &str) -> R<i32> {
    Ok(property(e, owner, name)?.as_i32().unwrap_or(0))
}

fn offset(e: &Engine, style: isize, index: i32) -> R<[i32; 4]> {
    let Some(p) = e.bags()?.offsets.get(&(style, index)).copied() else { return Ok([0; 4]) };
    match e.native_get(p)? {
        NativeValue::Offset(o) => Ok(o),
        _ => Err(host("GUIStyle offset is not a RectOffset")),
    }
}

fn state(e: &Engine, style: isize, index: i32) -> R<Option<isize>> {
    Ok(e.bags()?.states.get(&(style, index)).copied())
}

/// GUIStyle state selection: the flag-matching state when it has a
/// background, else normal/onNormal.
fn pick_state(e: &Engine, style: isize, hover: bool, active: bool, on: bool, focus: bool) -> R<Option<isize>> {
    let base = if on { 4 } else { 0 };
    let has_background = |i: i32| -> R<bool> {
        Ok(match state(e, style, base + i)? {
            Some(s) => {
                let v = property(e, s, "background")?;
                e.world()?.try_id(&v).is_some()
            }
            None => false,
        })
    };
    let index = if active && hover && has_background(2)? {
        2
    } else if focus && has_background(3)? {
        3
    } else if hover && has_background(1)? {
        1
    } else {
        0
    };
    state(e, style, base + index)
}

pub(super) struct StyleDraw {
    pub rect: [f32; 4],
    pub hover: bool,
    pub active: bool,
    pub on: bool,
    pub focus: bool,
}

pub(super) fn draw_style(e: &Engine, vm: &mut Runtime, style: isize, content: &Value, s: StyleDraw) -> R<()> {
    draw_style_selection(e, vm, style, content, s, None)
}

pub(super) struct Selection {
    pub active: usize,
    pub anchor: usize,
    pub cursor_color: [f32;4],
    pub highlight: [f32;4],
    pub composition: bool,
}

fn draw_style_selection(e: &Engine, vm: &mut Runtime, style: isize, content: &Value,
    s: StyleDraw, selection: Option<Selection>) -> R<()> {
    let image = match content {
        Value::Object(o) => {
            let image = vm.get_field(*o, "m_Image")?;
            e.world()?.try_id(&image)
        }
        _ => None,
    };
    draw_parts(e, vm, style, content, image, s, selection)
}

/// `content` is a GUIContent, or the bare text with its image beside it.
pub(super) fn draw_parts(e: &Engine, vm: &mut Runtime, style: isize, content: &Value, image: Option<i32>,
    s: StyleDraw, selection: Option<Selection>) -> R<()> {
    let (in_gui, repaint, gui_color, background_color, content_color, enabled) = {
        let g = gui(e)?;
        (g.in_gui, g.repaint, Vec4::from_array(g.color), Vec4::from_array(g.background), Vec4::from_array(g.content), g.enabled)
    };
    if !in_gui || !repaint {
        if !in_gui {
            warn_outside(e, "GUIStyle.Draw");
        }
        return Ok(());
    }
    let h = screen_height(e);
    let dim = if enabled { 1.0 } else { 0.5 };
    let st = pick_state(e, style, s.hover, s.active, s.on, s.focus)?;
    // Background.
    let background = match st {
        Some(st) => {
            let v = property(e, st, "background")?;
            e.world()?.try_id(&v)
        }
        None => None,
    };
    if let Some(tex) = background {
        let o = offset(e, style, 3)?;
        let r = [s.rect[0] - o[0] as f32, s.rect[1] - o[2] as f32, s.rect[2] + (o[0] + o[1]) as f32, s.rect[3] + (o[2] + o[3]) as f32];
        let mut color = background_color * gui_color;
        color.w *= dim;
        let border = offset(e, style, 0)?;
        let size = texture_size(e, tex)?;
        let mut g = gui(e)?;
        let polys = nine_slice(&g, h, r, [0.0, 0.0, 1.0, 1.0], border, size, color);
        record(&mut g, h, Some(tex), polys);
    }
    if content.is_null() && image.is_none() {
        return Ok(());
    }
    if let Some(sel) = selection.filter(|_| s.focus) {
        if !sel.composition {
            super::font::selection(e, vm, style, s.rect, content, sel.active, sel.anchor, sel.highlight)?;
        }
        super::font::draw_cursor(e, vm, style, s.rect, content, sel.active, sel.cursor_color)?;
    }
    let label = String::from_utf16_lossy(&super::font::content_text(vm, content)?);
    let p = offset(e, style, 2)?;
    let shift = property(e, style, "contentOffset")?;
    let shift = if shift.is_null() { Vec2::ZERO } else { e.layouts.vec2(vm, &shift)? };
    let mut area = [s.rect[0] + p[0] as f32 + shift.x, s.rect[1] + p[2] as f32 + shift.y, s.rect[2] - (p[0] + p[1]) as f32, s.rect[3] - (p[2] + p[3]) as f32];
    let image_position = int_property(e, style, "imagePosition")?;
    let mut tint = content_color * gui_color;
    tint.w *= dim;
    if let Some(img) = image.filter(|_| image_position != 3) {
        let (iw, ih) = texture_size(e, img)?;
        if iw > 0 && ih > 0 && area[2] > 0.0 && area[3] > 0.0 {
            let only = label.is_empty() || image_position == 2;
            let room = if only || image_position != 0 { [area[2], area[3]] } else { [area[3].min(area[2]), area[3]] };
            let scale = (room[0] / iw as f32).min(room[1] / ih as f32).min(1.0);
            let (w, hh) = (iw as f32 * scale, ih as f32 * scale);
            let x = if only { area[0] + (area[2] - w) / 2.0 } else { area[0] };
            let y = area[1] + (area[3] - hh) / 2.0;
            let mut g = gui(e)?;
            let q = quad(&g, h, [x, y, w, hh], [0.0, 0.0, 1.0, 1.0], tint);
            record(&mut g, h, Some(img), vec![q]);
            if !only && image_position == 0 {
                area[0] += w;
                area[2] -= w;
            }
        }
    }
    if label.is_empty() || image_position == 2 {
        return Ok(());
    }
    let mut text_color = match st {
        Some(st) => {
            let c = property(e, st, "textColor")?;
            if c.is_null() { Vec4::new(0.0, 0.0, 0.0, 1.0) } else { Vec4::from_array(e.layouts.color(vm, &c)?) }
        }
        None => Vec4::new(0.0, 0.0, 0.0, 1.0),
    };
    text_color *= tint;
    let mut font = property(e, style, "font")?;
    if e.world()?.try_id(&font).is_none() {
        font = e.bags()?.default_font.as_ref().map_or(Value::Null, |r| Value::Object(r.object()));
    }
    if e.world()?.try_id(&font).is_none() {
        font = text::builtin_font(e, vm)?;
    }
    let size = int_property(e, style, "fontSize")?;
    let font_style = int_property(e, style, "fontStyle")? as u8;
    let rich = int_property(e, style, "richText")? != 0;
    let wrap = int_property(e, style, "wordWrap")? != 0;
    let anchor = int_property(e, style, "alignment")?;
    let clipped = int_property(e, style, "clipping")? == 1;
    let Some((atlas, quads)) = text::gui_text(e, vm, &font, &label, size, font_style, rich, wrap, anchor, Vec2::new(area[2].max(0.0), area[3].max(0.0)))? else {
        return Ok(());
    };
    if quads.is_empty() && label.chars().any(|c| !c.is_whitespace()) {
        static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if WARNED.set(()).is_ok() {
            e.warn("IMGUI text has no glyphs: its font has no face data and no game font with data is registered yet".to_owned());
        }
    }
    let mut g = gui(e)?;
    let mut polys = Vec::with_capacity(quads.len());
    for q in quads {
        let corners: Vec<Corner> = q
            .iter()
            .map(|&(pos, uv, run)| {
                let color = if run == [255; 4] {
                    text_color
                } else {
                    Vec4::new(run[0] as f32, run[1] as f32, run[2] as f32, run[3] as f32 * text_color.w) / 255.0
                };
                Corner { p: to_screen(&g, h, Vec2::new(area[0] + pos.x, area[1] - pos.y)), uv, color }
            })
            .collect();
        polys.push(corners);
    }
    if clipped {
        let a = to_screen(&g, h, Vec2::new(area[0], area[1]));
        let b = to_screen(&g, h, Vec2::new(area[0] + area[2], area[1] + area[3]));
        let c = [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)];
        polys = polys.into_iter().map(|p| clip_polygon(p, c)).collect();
    }
    record(&mut g, h, Some(atlas), polys);
    Ok(())
}

/// A window's frame: its style drawn over the window rect with the title.
pub(super) fn window_frame(e: &Engine, vm: &mut Runtime, style: isize, title: &Value, rect: [f32; 4]) -> R<()> {
    let (in_gui, repaint) = {
        let g = gui(e)?;
        (g.in_gui, g.repaint)
    };
    if !in_gui || !repaint {
        return Ok(());
    }
    // The frame belongs to the window's parent clip, not its client clip.
    draw_style(e, vm, style, title, StyleDraw { rect, hover: false, active: false, on: false, focus: false })
}

/// Hover/active/focus of a control id, as GUIStyle.Draw(rect, content, id, on).
pub(super) fn control_flags(e: &Engine, rect: [f32; 4], id: i32) -> R<(bool, bool, bool)> {
    let h = screen_height(e);
    let mouse = e.input()?.mouse;
    let g = gui(e)?;
    let inside = hit(&g, h, mouse, rect);
    Ok((inside && (g.hot == 0 || g.hot == id), g.hot == id, g.keyboard == id))
}

// ---- default skin ----

/// GUIUtility.Internal_GetDefaultSkin: the built-in `GameSkin` GUISkin of
/// the player's default resources.
pub(super) fn default_skin(e: &Engine, vm: &mut Runtime) -> R<Value> {
    if let Some(r) = e.bags()?.default_skin.as_ref() {
        return Ok(Value::Object(r.object()));
    }
    let file = e.files()?.player_file("library/unity default resources").map_err(crate::native::anyhow_err)?;
    let ids: Vec<i64> = e.files()?.files[file].file.objects.iter().filter(|o| o.class_id == 114).map(|o| o.path_id).collect();
    for path_id in ids {
        // MonoBehaviour: m_GameObject (12 bytes), m_Enabled (4, aligned),
        // m_Script (12), then the m_Name string.
        let name = {
            let files = e.files()?;
            let source = crate::native::assets::Source { file, path_id };
            files.info(source).ok().and_then(|info| files.files[file].file.bytes(&info).ok()).and_then(|b| {
                let len = u32::from_le_bytes(b.get(28..32)?.try_into().ok()?) as usize;
                String::from_utf8(b.get(32..32 + len)?.to_vec()).ok()
            })
        };
        if name.as_deref() == Some("GameSkin") {
            let v = crate::native::loader::load_pptr(e, vm, file, crate::PPtr { file_id: 0, path_id })?;
            if let Value::Object(o) = &v {
                e.bags()?.default_skin = Some(vm.root(*o)?);
            }
            return Ok(v);
        }
    }
    Err(host("default resources have no GameSkin"))
}

mod painter;
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2019, 1) {
        install_painter_2019(vm, e);
    }
    painter::install(vm,e);
    on(vm, e, "UnityEngine.Graphics", if super::super::generated_wrappers::release(&e.unity_version) <= 5 { &["DrawTexture", "Internal_DrawTexture"] } else { &["Internal_DrawTexture"] }, 1, true, |e, vm, a| {
        draw_texture(e, vm, &a[0])?;
        Ok(None)
    });
    // 2.0 has no colour operand; 2.1-2.6 pass every operand by value.
    for arity in [8usize, 9] {
        if crate::native::bind::native_entry(vm, crate::native::bind::engine_module(vm), "UnityEngine.Graphics", "DrawTexture", arity).is_none() {
            continue;
        }
        on(vm, e, "UnityEngine.Graphics", &["DrawTexture"], arity, true, move |e, vm, a| {
            let border = [a[3].as_i32()?, a[4].as_i32()?, a[5].as_i32()?, a[6].as_i32()?];
            let color = (arity == 9).then(|| &a[7]);
            draw_texture_parts(e, vm, [&a[0], &a[2]], border, color, &a[1], &a[arity - 1])?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.GUIUtility", &["Internal_GetDefaultSkin"], 1, true, |e, vm, _| default_skin(e, vm).map(Some));

    const GS: &str = "UnityEngine.GUIStyle";
    on(vm, e, GS, &["Internal_Draw_Injected"], 6, false, |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let s = StyleDraw { rect, hover: bool_arg(&a[3])?, active: bool_arg(&a[4])?, on: bool_arg(&a[5])?, focus: bool_arg(&a[6])? };
        let style = ptr(vm, &a[0])?;
        draw_style(e, vm, style, &a[2], s)?;
        Ok(None)
    });
    on(vm, e, GS, &["Internal_DrawWithTextSelection_Injected"], 11, false, |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let s = StyleDraw { rect, hover: bool_arg(&a[3])?, active: bool_arg(&a[4])?, on: bool_arg(&a[5])?, focus: bool_arg(&a[6])? };
        let style = ptr(vm, &a[0])?;
        let selection = Selection {
            active: a[8].as_i32()?.max(0) as usize, anchor: a[9].as_i32()?.max(0) as usize,
            composition: bool_arg(&a[7])?, cursor_color: e.layouts.color(vm,&a[10])?,
            highlight: e.layouts.color(vm,&a[11])?,
        };
        draw_style_selection(e, vm, style, &a[2], s, Some(selection))?;
        Ok(None)
    });
    // 2017.4: static calls taking an argument struct with the style pointer.
    for name in ["Internal_Draw", "Internal_DrawWithTextSelection"] {
        on(vm, e, GS, &[name], 2, true, move |e, vm, a| {
            let args = crate::native::math::deref(vm, &a[1])?;
            let flag = |vm: &Runtime, n: &str| get_field(vm, &args, n).ok().and_then(|v| v.as_i32().ok()).unwrap_or(0) != 0;
            let style = get_field(vm, &args, "target")?.as_native_int()?;
            let rect = { let v = get_field(vm, &args, "position")?; e.layouts.rect(vm, &v)? };
            let s = StyleDraw { rect, hover: flag(vm, "isHover"), active: flag(vm, "isActive"), on: flag(vm, "on"), focus: flag(vm, "hasKeyboardFocus") };
            let selection = if name == "Internal_DrawWithTextSelection" {
                let cursor = get_field(vm, &args, "cursorColor")?;
                let color = get_field(vm, &args, "selectionColor")?;
                Some(Selection {
                    active: get_field(vm,&args,"firstPos")?.as_i32()?.max(0) as usize,
                    anchor: get_field(vm,&args,"lastPos")?.as_i32()?.max(0) as usize,
                    composition: flag(vm,"drawSelectionAsComposition"),
                    cursor_color: e.layouts.color(vm,&cursor)?, highlight: e.layouts.color(vm,&color)?,
                })
            } else { None };
            draw_style_selection(e, vm, style, &a[0], s, selection)?;
            Ok(None)
        });
    }
    let draw2 = |e: &Engine, vm: &mut Runtime, style: isize, a: &[Value]| -> R<Option<Value>> {
        let rect = e.layouts.rect(vm, &a[0])?;
        let id = a[2].as_i32()?;
        let (hover, active, focus) = control_flags(e, rect, id)?;
        draw_style(e, vm, style, &a[1], StyleDraw { rect, hover, active, on: bool_arg(&a[3])?, focus })?;
        Ok(None)
    };
    on(vm, e, GS, &["Internal_Draw2_Injected"], 4, false, move |e, vm, a| {
        let style = ptr(vm, &a[0])?;
        draw2(e, vm, style, &a[1..])
    });
    on(vm, e, GS, &["INTERNAL_CALL_Internal_Draw2", "INTERNAL_CALL_Internal_DrawPrefixLabel"], 5, true, move |e, vm, a| draw2(e, vm, a[0].as_native_int()?, &a[1..]));
    const C: &str = "UnityEngine.GUIClip";
    on(vm, e, C, &["GetMatrix_Injected", "INTERNAL_CALL_GetMatrix"], 1, true, |e, vm, a| {
        let m = gui(e)?.matrix;
        e.layouts.put_mat4(vm, &a[0], m)?;
        Ok(None)
    });
    on(vm, e, C, &["SetMatrix_Injected", "INTERNAL_CALL_SetMatrix"], 1, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gui(e)?.matrix = m;
        Ok(None)
    });
    on(vm, e, C, &["GetParentMatrix_Injected"], 1, true, |e, vm, a| {
        e.layouts.put_mat4(vm, &a[0], Mat4::IDENTITY)?;
        Ok(None)
    });
    on(vm, e, C, &["get_enabled"], 0, true, |e, _, _| Ok(crate::native::math::boolean(!gui(e)?.clips.is_empty())));
    on(vm, e, C, &["Internal_GetCount"], 0, true, |e, _, _| Ok(Some(Value::I32(gui(e)?.clips.len() as i32))));
    on(vm, e, C, &["Reapply"], 0, true, |_, _, _| Ok(None));
    let top = |e: &Engine| -> R<[f32; 4]> {
        let s = crate::native::bind::core::screen_size(e);
        Ok(gui(e)?.clips.last().copied().unwrap_or([0.0, 0.0, s.x, s.y]))
    };
    on(vm, e, C, &["GetTopRect_Injected", "INTERNAL_CALL_GetTopRect", "get_topmostRect_Injected"], 1, true, move |e, vm, a| {
        let r = top(e)?;
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    // Window space is the screen; unclipping adds the clip offset.
    fn shift(e: &Engine, sign: f32) -> R<Vec2> {
        Ok(gui(e)?.clips.last().map_or(Vec2::ZERO, |c| Vec2::new(c[0], c[1])) * sign)
    }
    for (names, sign) in [
        (&["Unclip_Vector2_Injected", "UnclipToWindow_Vector2_Injected"][..], 1.0f32),
        (&["Clip_Vector2_Injected", "ClipToWindow_Vector2_Injected"][..], -1.0),
    ] {
        on(vm, e, C, names, 2, true, move |e, vm, a| {
            let p = e.layouts.vec2(vm, &a[0])? + shift(e, sign)?;
            e.layouts.put_vec2(vm, &a[1], p)?;
            Ok(None)
        });
    }
    for (names, sign) in [
        (&["Unclip_Rect_Injected", "UnclipToWindow_Rect_Injected"][..], 1.0f32),
        (&["Internal_Clip_Rect_Injected", "ClipToWindow_Rect_Injected"][..], -1.0),
    ] {
        on(vm, e, C, names, 2, true, move |e, vm, a| {
            let r = e.layouts.rect(vm, &a[0])?;
            let d = shift(e, sign)?;
            e.layouts.put_rect(vm, &a[1], [r[0] + d.x, r[1] + d.y, r[2], r[3]])?;
            Ok(None)
        });
    }
    for (names, sign) in [
        (&["INTERNAL_CALL_Unclip_Vector2", "INTERNAL_CALL_UnclipToWindow_Vector2"][..], 1.0f32),
        (&["INTERNAL_CALL_Clip_Vector2", "INTERNAL_CALL_ClipToWindow_Vector2"][..], -1.0),
    ] {
        on(vm, e, C, names, 1, true, move |e, vm, a| {
            let p = e.layouts.vec2(vm, &a[0])? + shift(e, sign)?;
            e.layouts.put_vec2(vm, &a[0], p)?;
            Ok(None)
        });
    }
    for (names, sign) in [
        (&["INTERNAL_CALL_Unclip_Rect", "INTERNAL_CALL_UnclipToWindow_Rect"][..], 1.0f32),
        (&["INTERNAL_CALL_ClipToWindow_Rect"][..], -1.0),
    ] {
        on(vm, e, C, names, 1, true, move |e, vm, a| {
            let r = e.layouts.rect(vm, &a[0])?;
            let d = shift(e, sign)?;
            e.layouts.put_rect(vm, &a[0], [r[0] + d.x, r[1] + d.y, r[2], r[3]])?;
            Ok(None)
        });
    }
    on(vm, e, C, &["Internal_GetAbsoluteMousePosition_Injected", "Internal_GetAbsoluteMousePosition"], 1, true, |e, vm, a| {
        let h = screen_height(e);
        let m = e.input()?.mouse;
        e.layouts.put_vec2(vm, &a[0], Vec2::new(m.x, h - m.y))?;
        Ok(None)
    });
    let _ = put;
}

/// The last finished Repaint as presentation parts (bottom-left pixels in,
/// top-left vertex positions out), in paint order.
pub(crate) fn presented(e: &Engine, screen: Vec2) -> R<Vec<crate::native::render::DrawPart>> {
    Ok(parts(&gui(e)?.presented, screen, "IMGUI"))
}

pub(crate) fn parts(draws: &[Draw], screen: Vec2, label: &str) -> Vec<crate::native::render::DrawPart> {
    use crysirror_scene::projected_mesh::{Part, Vertex};
    let mut out = Vec::with_capacity(draws.len());
    for d in draws {
        let mut part = Part { program: None, depth_test: false, depth_write: false, vertices: Vec::new(), indices: Vec::new(), texture: None, blend: None, add: [0.0; 3], linear: true };
        for poly in &d.polys {
            let start = part.vertices.len() as u32;
            for c in poly {
                part.vertices.push(Vertex { varyings: Vec::new(), position: [c.p.x, screen.y - c.p.y, 0.5, 1.0], uv: [c.uv.x, 1.0 - c.uv.y], color: c.color.to_array() });
            }
            for k in 1..poly.len() as u32 - 1 {
                part.indices.extend([start, start + k, start + k + 1]);
            }
        }
        out.push(crate::native::render::DrawPart { texture: d.texture, part, label: crate::native::render::draw_report().map(|_| label.to_owned()) });
    }
    out
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use super::*;

    pub(crate) fn clipped_quad(e:&Engine,rect:[f32;4],point:Vec2)->R<(Vec<Vec2>,bool)> {
        let g=gui(e)?;
        let q=quad(&g,100.,rect,[0.,0.,1.,1.],Vec4::ONE);
        Ok((transformed_clip(&g,100.,q).into_iter().map(|v|v.p).collect(),hit(&g,100.,point,rect)))
    }

    /// Run `f` as the OnGUI body of a script with instance id 0 through a
    /// Layout and a Repaint pass.
    pub(crate) fn layout_and_repaint(e: &Engine, vm: &mut Runtime, f: &mut dyn FnMut(&Engine, &mut Runtime) -> R<()>) -> R<()> {
        let m = passes(e, vm)?;
        if let Bracket::Current(m) = &m {
            let args = master_arguments(vm, &m[2])?;
            vm.invoke(m[2].clone(), args)?;
        }
        let mut run = |e: &Engine, vm: &mut Runtime, _: i32| f(e, vm).map(|()| false);
        queued_passes(e, vm, &[0], &m, &mut run)?;
        for ty in [LAYOUT, REPAINT] {
            pass(e, vm, &[0], &m, event::Delivery { raw_type: ty, ..Default::default() }, Vec2::ZERO, &mut run)?;
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires original UnityEngine.CoreModule"]
fn original_graphics_draw_texture_repaint() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as Field};
    use crate::native::{bind, session, world::{Kind, Asset}};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib", "netstandard", "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule", "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule", "UnityEngine.IMGUIModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() { vm.load_assembly(&std::fs::read(file)?)?; }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?, [640, 360], Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let texture = vm.new_object(&ty)?;
    let id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let fields = Fields(vec![("m_Width".into(), Field::Int(32)), ("m_Height".into(), Field::Int(32))]);
        w.insert(&mut vm, id, texture, 28, ty.clone(), "Image".into(),
            Kind::Asset(Asset { source: None, fields: Some(fields) }))?;
        id
    };
    let draw = vm.find_method(ty.assembly, "UnityEngine.Graphics", "DrawTexture", 2)?;
    let rect = e.layouts.new_rect(&mut vm, [20., 40., 150., 60.])?;
    reset_draw_state(&e, 0)?;
    gui(&e)?.in_gui = true;
    for repaint in [false, true] {
        gui(&e)?.repaint = repaint;
        vm.invoke(draw.clone(), &[rect.clone(), Value::Object(texture)])?;
        assert_eq!(gui(&e)?.draws.len(), usize::from(repaint));
    }
    let g = gui(&e)?;
    let batch = &g.draws[0];
    assert_eq!(batch.texture, Some(id));
    assert_eq!(batch.polys.len(), 1);
    let q = &batch.polys[0];
    assert_eq!(q.len(), 4);
    assert_eq!(q[0].p, Vec2::new(20., 320.));
    assert_eq!(q[2].p, Vec2::new(170., 260.));
    assert_eq!(q[0].uv, Vec2::new(0., 1.));
    assert_eq!(q[2].uv, Vec2::new(1., 0.));
    Ok(())
}
