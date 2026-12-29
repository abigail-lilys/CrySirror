// SPDX-License-Identifier: MPL-2.0
//! IMGUI of the 2.x and 3.x releases, where `Event`, `GUIStyle` and
//! `RectOffset` keep their values in managed fields and an `IDList` names
//! each script's control ids.
//!
//! A pass hands the managed event and the script's id list to
//! `GUIUtility.BeginGUI`/`EndGUI`. `GUI.BeginWindows` gives input to the
//! windows before the scripts, and the `EndGUI` with its window operand set
//! lays out and paints them after the scripts. 2.x keeps the clip stack in
//! C# and only sends the resulting pixel matrix and clip rect; 3.x moved the
//! same stack behind internal calls, so its rules here are the 2.6.1 IL's.
use super::{Engine, R, Shared, draw, event::Delivery, font, host, on, state::{Gui, gui}};
use crate::native::bind::{framework_before, values::NativeValue};
use crate::native::math::{bool_arg, boolean, f32_arg};
use crysirror_dotnet::clr::{MethodHandle, ObjectRef, Runtime, Value, heap::RootedObject, metadata::TypeSig};
use glam::{Mat4, Vec2, Vec3};

const STYLE: &str = "UnityEngine.GUIStyle";
const CLIP: &str = "UnityEngine.GUIClip";
const UTILITY: &str = "UnityEngine.GUIUtility";
const SCROLL_WHEEL: i32 = 6;

/// Classes whose managed bodies stay in charge before 4.0; later releases
/// moved the same public names to internal calls.
pub(crate) fn managed_class(ty: &str) -> bool {
    matches!(
        ty,
        "UnityEngine.Event" | "UnityEngine.GUI" | CLIP | STYLE | UTILITY | "UnityEngine.GUIStyleState" | "UnityEngine.GUILayoutUtility" | "UnityEngine.RectOffset"
    )
}

/// Whether the framework defines this method with a managed body.
pub(crate) fn has_body(vm: &Runtime, ty: &str, name: &str, arity: usize, is_static: bool) -> bool {
    let Some((module, asm)) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine") else { return false };
    let Ok(def) = vm.find_type(module, ty).and_then(|t| asm.type_def(t.token)) else { return false };
    def.methods.iter().filter_map(|t| asm.method(*t).ok()).any(|m| {
        m.name == name && m.signature.params.len() == arity && m.signature.has_this != is_static && m.body.is_some()
    })
}

/// Whether instances of the class carry this managed field.
pub(crate) fn has_field(vm: &Runtime, assembly: usize, token: u32, field: &str) -> bool {
    let Ok(asm) = vm.assembly(assembly) else { return false };
    asm.type_def(token).is_ok_and(|def| def.fields.iter().any(|f| asm.field(*f).is_ok_and(|f| f.name == field)))
}

// ---- passes ----

#[derive(Clone)]
struct Call {
    method: MethodHandle,
    params: Vec<TypeSig>,
}

#[derive(Clone)]
pub(super) struct Passes {
    arguments: Option<Call>,
    begin: Call,
    end: Call,
    windows: Call,
    unwind: Call,
    /// The id-list class, absent before 2.5.
    list: Option<crysirror_dotnet::clr::TypeHandle>,
}

#[derive(Default)]
pub(crate) struct State {
    passes: Option<Passes>,
    event: Option<RootedObject>,
    lists: std::collections::HashMap<i32, RootedObject>,
    clips: Vec<ClipState>,
    absolute: Vec2,
    last_absolute: Vec2,
    enabled: bool,
    inverse: Mat4,
    ate_event: bool,
    keyboard_direction: i32,
    keyboard_script: i32,
    current_script: i32,
    mouse_used: bool,
    text_input: bool,
    text_cursor: Vec2,
    /// The clip rect awaiting its 2.x pixel matrix.
    rect: [f32; 4],
}

/// `GUIClip` of 2.6.1: the visible area in unscrolled GUI space.
#[derive(Clone, Copy, Default)]
struct ClipState {
    physical: [f32; 4],
    scroll: Vec2,
    render: Vec2,
    global: Vec2,
}

fn call(vm: &Runtime, owner: &str, name: &str) -> Option<Call> {
    let (module, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let def = asm.type_def(vm.find_type(module, owner).ok()?.token).ok()?;
    let mut found = def.methods.iter().filter_map(|t| asm.method(*t).ok()).filter(|m| m.name == name && m.body.is_some());
    let m = found.next()?;
    if found.next().is_some() {
        return None;
    }
    Some(Call { method: MethodHandle::new(module, m.token), params: m.signature.params.clone() })
}

/// The id list every script and the in-game windows (id 0) keep.
fn list(e: &Engine, vm: &mut Runtime, passes: &Passes, id: i32) -> R<Value> {
    let Some(ty) = &passes.list else { return Ok(Value::Null) };
    if let Some(r) = gui(e)?.legacy.lists.get(&id) {
        return Ok(Value::Object(r.object()));
    }
    let obj = crate::native::serial::construct(e, vm, ty)?;
    vm.set_field(obj, "m_GuiState", Value::NativeInt(list_handle(id)))?;
    let root = vm.root(obj)?;
    gui(e)?.legacy.lists.insert(id, root);
    Ok(Value::Object(obj))
}

/// `m_GuiState` of the list owned by an instance id; never null.
fn list_handle(id: i32) -> isize {
    0x1_0000_0000 | id as u32 as isize
}

fn list_owner(v: &Value) -> R<i32> {
    match v.as_native_int()? {
        p if p >> 32 == 1 => Ok(p as u32 as i32),
        _ => Err(host("unknown IMGUI id list")),
    }
}

impl Passes {
    pub(super) fn find(e: &Engine, vm: &Runtime) -> R<Option<Self>> {
        if let Some(p) = &gui(e)?.legacy.passes {
            return Ok(Some(p.clone()));
        }
        // 4.0 dropped the managed event operand together with the lists.
        let (Some(begin), Some(end), Some(windows), Some(unwind)) =
            (call(vm, UTILITY, "BeginGUI"), call(vm, UTILITY, "EndGUI"), call(vm, "UnityEngine.GUI", "BeginWindows"), call(vm, CLIP, "EndThroughException").or_else(|| native_unwind(vm)))
        else {
            return Ok(None);
        };
        let arguments = call(vm, UTILITY, "SetBeginGUIArguments");
        let first = arguments.as_ref().unwrap_or(&begin);
        if !matches!(first.params.first(), Some(TypeSig::Class(_))) {
            return Ok(None);
        }
        let module = begin.method.assembly;
        let list = match (first.params.len(), first.params.last()) {
            (4.., Some(TypeSig::Class(token))) => Some(crysirror_dotnet::clr::TypeHandle::new(module, *token)),
            _ => None,
        };
        let p = Self { arguments, begin, end, windows, unwind, list };
        gui(e)?.legacy.passes = Some(p.clone());
        Ok(Some(p))
    }

    fn event(e: &Engine, vm: &mut Runtime) -> R<ObjectRef> {
        if let Some(r) = &gui(e)?.legacy.event {
            return Ok(r.object());
        }
        let ty = e.managed_type(vm, "UnityEngine.Event")?;
        let obj = crate::native::serial::construct(e, vm, &ty)?;
        let root = vm.root(obj)?;
        gui(e)?.legacy.event = Some(root);
        Ok(obj)
    }

    pub(super) fn prime(e: &Engine, vm: &mut Runtime, d: Delivery, mouse: Vec2) -> R<()> {
        let obj = Self::event(e, vm)?;
        let (at, delta) = (e.layouts.new_vec2(vm, mouse)?, e.layouts.new_vec2(vm, d.delta)?);
        for (name, value) in [
            ("m_Type", Value::I32(d.raw_type)),
            ("m_MousePosition", at),
            ("m_Delta", delta),
            ("m_Button", Value::I32(d.button)),
            ("m_Modifiers", Value::I32(0)),
            ("m_ClickCount", Value::I32(i32::from(matches!(d.raw_type, 0 | 1)))),
            ("m_Character", Value::I32(i32::from(d.character))),
            ("m_KeyCode", Value::I32(i32::from(d.key as i16))),
        ] {
            vm.set_field(obj, name, value)?;
        }
        Ok(())
    }

    pub(super) fn event_type(e: &Engine, vm: &mut Runtime) -> R<i32> {
        let obj = Self::event(e, vm)?;
        Ok(vm.get_field(obj, "m_Type")?.as_i32()?)
    }

    pub(super) fn begin(&self, e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
        gui(e)?.legacy.current_script = id;
        let args = self.begin_operands(e, vm, id)?;
        let begin = self.begin.method.clone();
        match &self.arguments {
            Some(set) => {
                vm.invoke(set.method.clone(), &args)?;
                vm.invoke(begin, &[])?;
            }
            None => {
                vm.invoke(begin, &args)?;
            }
        }
        Ok(())
    }

    fn begin_operands(&self, e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<Value>> {
        let first = self.arguments.as_ref().unwrap_or(&self.begin);
        let mut args = vec![Value::Object(Self::event(e, vm)?), Value::I32(0), Value::I32(id)];
        // 3.0 added useGUILayout before the list.
        if first.params.len() == 5 {
            args.push(Value::I32(1));
        }
        if self.list.is_some() {
            args.push(list(e, vm, self, id)?);
        }
        if args.len() != first.params.len() {
            return Err(host("unknown GUIUtility.BeginGUI operands"));
        }
        Ok(args)
    }

    pub(super) fn end(&self, e: &Engine, vm: &mut Runtime, id: i32, layout: bool, windows: bool) -> R<()> {
        let mut args = vec![Value::I32(layout.into()), Value::I32(windows.into())];
        if self.end.params.len() == 3 {
            args.push(list(e, vm, self, id)?);
        }
        vm.invoke(self.end.method.clone(), &args)?;
        Ok(())
    }

    /// Drop the clips an `ExitGUIException` left behind.
    pub(super) fn unwind(&self, vm: &mut Runtime) -> R<()> {
        vm.invoke(self.unwind.method.clone(), &[])?;
        Ok(())
    }

    /// Offer an input event to the windows; true when one took it.
    pub(super) fn begin_windows(&self, e: &Engine, vm: &mut Runtime) -> R<bool> {
        gui(e)?.legacy.ate_event = false;
        self.begin(e, vm, 0)?;
        let mut args = Vec::new();
        let event = matches!(self.windows.params.first(), Some(TypeSig::Class(_)));
        if event {
            args.push(Value::Object(Self::event(e, vm)?));
        }
        args.push(Value::I32(0));
        if self.list.is_some() {
            args.push(list(e, vm, self, 0)?);
        }
        if args.len() + 1 == self.windows.params.len() {
            args.push(Value::I32(0));
        }
        vm.invoke(self.windows.method.clone(), &args)?;
        self.end(e, vm, 0, false, false)?;
        Ok(gui(e)?.legacy.ate_event)
    }

    /// Lay out or paint the windows the scripts declared.
    pub(super) fn end_windows(&self, e: &Engine, vm: &mut Runtime) -> R<()> {
        self.begin(e, vm, 0)?;
        self.end(e, vm, 0, false, true)
    }
}

/// 3.x implements the unwind as an internal call.
fn native_unwind(vm: &Runtime) -> Option<Call> {
    let (module, _) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let method = vm.find_method(module, CLIP, "EndThroughException", 0).ok()?;
    Some(Call { method, params: Vec::new() })
}

// ---- clips ----

fn intersect(top: ClipState, rect: [f32; 4], mut scroll: Vec2, render: Vec2, reset: bool) -> ClipState {
    let p = top.physical;
    let mut min = Vec2::new(rect[0] + p[0], rect[1] + p[1]) + top.scroll;
    let mut max = min + Vec2::new(rect[2], rect[3]);
    let (low, high) = (Vec2::new(p[0], p[1]), Vec2::new(p[0] + p[2], p[1] + p[3]));
    if min.x < low.x {
        scroll.x += min.x - low.x;
        min.x = low.x;
    }
    if min.y < low.y {
        scroll.y += min.y - low.y;
        min.y = low.y;
    }
    max = max.min(high).max(min);
    ClipState {
        physical: [min.x, min.y, max.x - min.x, max.y - min.y],
        scroll,
        render: if reset { min + scroll + render } else { top.render },
        global: top.global + scroll,
    }
}

fn point(m: Mat4, p: Vec2) -> Vec2 {
    m.transform_point3(p.extend(0.0)).truncate()
}

fn contains(r: [f32; 4], p: Vec2) -> bool {
    p.x >= r[0] && p.y >= r[1] && p.x < r[0] + r[2] && p.y < r[1] + r[3]
}

fn clip_point(g: &Gui, p: Vec2) -> R<Vec2> {
    let top = g.legacy.clips.last().ok_or_else(|| host("empty GUIClip stack"))?;
    Ok(point(g.legacy.inverse, p) - top.scroll - Vec2::new(top.physical[0], top.physical[1]))
}

/// Make the top clip current: drawing state, then the event's local mouse.
fn apply(e: &Engine, vm: &mut Runtime, event: &Value) -> R<()> {
    let (mouse, last) = {
        let mut g = gui(e)?;
        let Some(top) = g.legacy.clips.last().copied() else { return Ok(()) };
        let origin = Vec2::new(top.physical[0], top.physical[1]) + top.scroll;
        g.clips = vec![[origin.x, origin.y, top.physical[2], top.physical[3]]];
        g.scissor = Some(top.physical);
        g.legacy.enabled = contains(top.physical, point(g.legacy.inverse, g.legacy.absolute));
        (clip_point(&g, g.legacy.absolute)?, clip_point(&g, g.legacy.last_absolute)?)
    };
    let Value::Object(event) = event else { return Ok(()) };
    let at = e.layouts.new_vec2(vm, mouse)?;
    vm.set_field(*event, "m_MousePosition", at)?;
    if vm.get_field(*event, "m_Type")?.as_i32()? != SCROLL_WHEEL {
        let delta = e.layouts.new_vec2(vm, mouse - last)?;
        vm.set_field(*event, "m_Delta", delta)?;
    }
    Ok(())
}

fn set_matrix(e: &Engine, m: Mat4) -> R<bool> {
    let inverse = m.inverse();
    if m.determinant() == 0.0 || !inverse.is_finite() {
        e.warn("Ignoring invalid matrix assigned to GUI.matrix: it must be invertible".to_owned());
        return Ok(false);
    }
    let mut g = gui(e)?;
    g.matrix = m;
    g.legacy.inverse = inverse;
    Ok(true)
}

fn install_clips(vm: &mut Runtime, e: &Shared) {
    // 2.x: the managed stack's result. The visible rect arrives in the same
    // local space the following pixel matrix maps to the viewport.
    on(vm, e, CLIP, &["SetGUIClipRect", "INTERNAL_CALL_SetGUIClipRect"], 1, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let mut g = gui(e)?;
        g.legacy.rect = r;
        g.scissor = Some(r);
        Ok(None)
    });
    on(vm, e, CLIP, &["LoadPixelMatrix"], 5, true, |e, vm, a| {
        let (l, r, b, t) = (f32_arg(&a[0])?, f32_arg(&a[1])?, f32_arg(&a[2])?, f32_arg(&a[3])?);
        let m = e.layouts.mat4(vm, &a[4])?;
        let s = crate::native::bind::core::screen_size(e);
        let mut g = gui(e)?;
        let rect = g.legacy.rect;
        if r == l || b == t {
            // An empty clip area: nothing can be drawn through it.
            g.matrix = Mat4::IDENTITY;
            g.clips = vec![[0.0; 4]];
            g.scissor = Some([0.0; 4]);
            return Ok(None);
        }
        g.matrix = Mat4::from_scale(Vec3::new(s.x / (r - l), s.y / (b - t), 1.0)) * Mat4::from_translation(Vec3::new(-l, -t, 0.0)) * m;
        g.clips = vec![[0.0, 0.0, rect[2], rect[3]]];
        g.scissor = Some(rect);
        Ok(None)
    });

    on(vm, e, CLIP, &["Begin"], 2, true, |e, vm, a| {
        let event = a[0].as_object()?;
        let (at, delta) = (vm.get_field(event, "m_MousePosition")?, vm.get_field(event, "m_Delta")?);
        let (at, delta) = (e.layouts.vec2(vm, &at)?, e.layouts.vec2(vm, &delta)?);
        {
            let mut g = gui(e)?;
            g.matrix = Mat4::IDENTITY;
            let l = &mut g.legacy;
            l.inverse = Mat4::IDENTITY;
            l.absolute = at;
            l.last_absolute = at - delta;
            l.clips = vec![ClipState { physical: [-10000.0, -10000.0, 40000.0, 40000.0], scroll: Vec2::splat(10000.0), render: Vec2::ZERO, global: Vec2::ZERO }];
        }
        apply(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_Push"], 6, true, |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[2])?;
        let (scroll, render) = (e.layouts.vec2(vm, &a[3])?, e.layouts.vec2(vm, &a[4])?);
        let reset = bool_arg(&a[5])?;
        {
            let mut g = gui(e)?;
            let top = *g.legacy.clips.last().ok_or_else(|| host("GUIClip.Push outside a GUI pass"))?;
            g.legacy.clips.push(intersect(top, rect, scroll, render, reset));
        }
        apply(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["Pop"], 2, true, |e, vm, a| {
        {
            let mut g = gui(e)?;
            if g.legacy.clips.len() < 2 {
                return Err(host("GUIClip.Pop without a matching Push"));
            }
            g.legacy.clips.pop();
        }
        apply(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["Reapply"], 2, true, |e, vm, a| {
        apply(e, vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["End"], 1, true, |e, _, a| {
        let count = gui(e)?.legacy.clips.len();
        let ty = a[0].as_i32()?;
        if count != 1 && !matches!(ty, 11 | 12) {
            let (more, less) = if count > 1 { ("pushing", "popping") } else { ("popping", "pushing") };
            e.warn(format!("GUI Error: You are {more} more GUIClips than you are {less}. Make sure they are balanced (type:{ty})"));
            return Ok(None);
        }
        gui(e)?.legacy.clips.pop();
        Ok(None)
    });
    on(vm, e, CLIP, &["EndThroughException"], 0, true, |e, _, _| {
        gui(e)?.legacy.clips.clear();
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_SetMatrix"], 3, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[2])?;
        if set_matrix(e, m)? {
            apply(e, vm, &a[0])?;
        }
        Ok(None)
    });
    on(vm, e, CLIP, &["get_enabled"], 0, true, |e, _, _| Ok(boolean(gui(e)?.legacy.enabled)));
    on(vm, e, CLIP, &["set_enabled"], 1, true, |e, _, a| {
        gui(e)?.legacy.enabled = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_SetAbsoluteMousePosition"], 1, true, |e, vm, a| {
        let p = e.layouts.vec2(vm, &a[0])?;
        gui(e)?.legacy.absolute = p;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_GetAbsoluteMousePosition"], 1, true, |e, vm, a| {
        let p = gui(e)?.legacy.absolute;
        e.layouts.put_vec2(vm, &a[0], p)?;
        Ok(None)
    });
    let top = |e: &Engine| -> R<ClipState> { gui(e)?.legacy.clips.last().copied().ok_or_else(|| host("empty GUIClip stack")) };
    on(vm, e, CLIP, &["get_topmostRect"], 0, true, move |e, vm, _| Ok(Some(e.layouts.new_rect(vm, top(e)?.physical)?)));
    on(vm, e, CLIP, &["get_visibleRect"], 0, true, move |e, vm, _| {
        let c = top(e)?;
        Ok(Some(e.layouts.new_rect(vm, [-c.scroll.x, -c.scroll.y, c.physical[2], c.physical[3]])?))
    });
    on(vm, e, CLIP, &["GetMatrix"], 0, true, |e, vm, _| {
        let m = gui(e)?.matrix;
        Ok(Some(e.layouts.new_mat4(vm, m)?))
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_Unclip_Vector2", "INTERNAL_CALL_Unclip_Vector2_icall"], 1, true, move |e, vm, a| {
        let p = e.layouts.vec2(vm, &a[0])?;
        let c = top(e)?;
        let m = gui(e)?.matrix;
        e.layouts.put_vec2(vm, &a[0], point(m, p) + c.scroll + Vec2::new(c.physical[0], c.physical[1]))?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_Clip_Vector2", "INTERNAL_CALL_Clip_Vector2_icall"], 1, true, |e, vm, a| {
        let p = e.layouts.vec2(vm, &a[0])?;
        let p = clip_point(&*gui(e)?, p)?;
        e.layouts.put_vec2(vm, &a[0], p)?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_Unclip_Rect", "INTERNAL_CALL_Unclip_Rect_icall"], 1, true, move |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let c = top(e)?;
        e.layouts.put_rect(vm, &a[0], [r[0] + c.scroll.x + c.physical[0], r[1] + c.scroll.y + c.physical[1], r[2], r[3]])?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_Clip_Rect", "INTERNAL_CALL_Clip_Rect_icall"], 1, true, move |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let c = top(e)?;
        Ok(Some(e.layouts.new_rect(vm, [r[0] - c.global.x - c.physical[0], r[1] - c.global.y - c.physical[1], r[2], r[3]])?))
    });
}

// ---- styles ----

fn store(e: &Engine, vm: &mut Runtime, owner: isize, name: &str, v: Value) -> R<()> {
    let root = match &v {
        Value::Object(o) => Some(vm.root(*o)?),
        _ => None,
    };
    e.bags()?.values.insert((owner, name.to_owned()), (v, root));
    Ok(())
}

/// The managed style values in `Internal_ApplyToCache` order.
struct Cached {
    style: isize,
    states: [Value; 8],
    /// Border, padding, margin, overflow.
    offsets: [Value; 4],
    values: Vec<(&'static str, Value)>,
}

fn cache(e: &Engine, vm: &mut Runtime, c: Cached) -> R<()> {
    for (i, state) in c.states.iter().enumerate() {
        let Value::Object(state) = state else { continue };
        let p = super::style::state_ptr(e, c.style, i as i32)?;
        for (field, name) in [("m_Background", "background"), ("m_TextColor", "textColor")] {
            let v = vm.get_field(*state, field)?;
            store(e, vm, p, name, v)?;
        }
    }
    for (offset, index) in c.offsets.iter().zip([0, 2, 1, 3]) {
        let Value::Object(offset) = offset else { continue };
        let mut sides = [0; 4];
        for (side, field) in sides.iter_mut().zip(["m_Left", "m_Right", "m_Top", "m_Bottom"]) {
            *side = vm.get_field(*offset, field)?.as_i32()?;
        }
        let p = super::style::offset_ptr(e, c.style, index)?;
        e.native_set(p, NativeValue::Offset(sides))?;
    }
    for (name, v) in c.values {
        store(e, vm, c.style, name, v)?;
    }
    Ok(())
}

const STATES: [&str; 8] = ["m_Normal", "m_Hover", "m_Active", "m_Focused", "m_OnNormal", "m_OnHover", "m_OnActive", "m_OnFocused"];

fn image(e: &Engine, v: &Value) -> R<Option<i32>> {
    Ok(e.world()?.try_id(v))
}

fn install_styles(vm: &mut Runtime, e: &Shared) {
    on(vm, e, STYLE, &["Internal_ApplyToCache"], 1, true, |e, vm, a| {
        let o = a[0].as_object()?;
        let mut states = [const { Value::Null }; 8];
        for (v, name) in states.iter_mut().zip(STATES) {
            *v = vm.get_field(o, name)?;
        }
        let mut offsets = [const { Value::Null }; 4];
        for (v, name) in offsets.iter_mut().zip(["m_Border", "m_Padding", "m_Margin", "m_Overflow"]) {
            *v = vm.get_field(o, name)?;
        }
        let mut values = Vec::new();
        for (field, name) in [
            ("m_Font", "font"), ("m_FontSize", "fontSize"), ("m_FontStyle", "fontStyle"), ("m_WordWrap", "wordWrap"), ("m_Alignment", "alignment"),
            ("m_TextClipping", "clipping"), ("m_ContentOffset", "contentOffset"), ("m_ImagePosition", "imagePosition"),
            ("m_FixedWidth", "fixedWidth"), ("m_FixedHeight", "fixedHeight"),
        ] {
            // 3.0 introduced dynamic font sizes.
            values.push((name, match vm.get_field(o, field) {
                Ok(v) => v,
                Err(_) if matches!(name, "fontSize" | "fontStyle") => Value::I32(0),
                Err(err) => return Err(err.into()),
            }));
        }
        let style = super::ptr(vm, &a[0])?;
        cache(e, vm, Cached { style, states, offsets, values })?;
        Ok(None)
    });
    // 2.x passes the fields; 2.5 inserted clipOffset after contentOffset.
    for arity in [21usize, 22] {
        on(vm, e, STYLE, &["Internal_ApplyToCache"], arity, true, move |e, vm, a| {
            let tail = arity - 3;
            let c = Cached {
                style: a[0].as_native_int()?,
                states: std::array::from_fn(|i| a[2 + i].clone()),
                offsets: std::array::from_fn(|i| a[10 + i].clone()),
                values: vec![
                    ("font", a[1].clone()), ("wordWrap", a[14].clone()), ("alignment", a[15].clone()), ("clipping", a[16].clone()),
                    ("contentOffset", a[17].clone()), ("imagePosition", a[tail].clone()), ("fixedWidth", a[tail + 1].clone()), ("fixedHeight", a[tail + 2].clone()),
                ],
            };
            cache(e, vm, c)?;
            Ok(None)
        });
    }

    let flags = |a: &[Value], rect| -> R<draw::StyleDraw> {
        Ok(draw::StyleDraw { rect, hover: bool_arg(&a[0])?, active: bool_arg(&a[1])?, on: bool_arg(&a[2])?, focus: bool_arg(&a[3])? })
    };
    on(vm, e, STYLE, &["Internal_Draw"], 8, true, move |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let image = image(e, &a[3])?;
        draw::draw_parts(e, vm, a[0].as_native_int()?, &a[2], image, flags(&a[4..], rect)?, None)?;
        Ok(None)
    });
    on(vm, e, STYLE, &["Internal_DrawWithTextSelection"], 12, true, move |e, vm, a| {
        let rect = e.layouts.rect(vm, &a[1])?;
        let image = image(e, &a[3])?;
        let selection = draw::Selection {
            active: a[8].as_i32()?.max(0) as usize,
            anchor: a[9].as_i32()?.max(0) as usize,
            cursor_color: e.layouts.color(vm, &a[10])?,
            highlight: e.layouts.color(vm, &a[11])?,
            composition: false,
        };
        draw::draw_parts(e, vm, a[0].as_native_int()?, &a[2], image, flags(&a[4..], rect)?, Some(selection))?;
        Ok(None)
    });
    // 3.x: a struct of operands. 3.5 moved the text out of it, and its
    // selection form gained the composition flag.
    for (name, arity, separate, selecting) in [
        ("Internal_Draw", 5, false, false),
        ("Internal_Draw", 6, true, false),
        ("Internal_DrawWithTextSelection", 5, false, true),
        ("Internal_DrawWithTextSelection", 6, true, true),
        ("Internal_DrawWithTextSelection", 7, true, true),
    ] {
        // Six operands are either (args, text, 4 flags) or, for a selection
        // before 3.5, (args, 4 flags, composition).
        on(vm, e, STYLE, &[name], arity, true, move |e, vm, a| {
            let args = crate::native::math::deref(vm, &a[0])?;
            let field = |vm: &Runtime, n: &str| crate::native::bind::extras::get_field(vm, &args, n);
            let separate = separate && (a[1].is_null() || matches!(a[1], Value::Object(_)));
            let text = if separate { a[1].clone() } else { field(vm, "text")? };
            let states = &a[1 + usize::from(separate)..];
            let position = field(vm, "position")?;
            let rect = e.layouts.rect(vm, &position)?;
            let image = image(e, &field(vm, "image")?)?;
            let selection = if selecting {
                let (cursor, highlight) = (field(vm, "cursorColor")?, field(vm, "selectionColor")?);
                Some(draw::Selection {
                    active: field(vm, "firstPos")?.as_i32()?.max(0) as usize,
                    anchor: field(vm, "lastPos")?.as_i32()?.max(0) as usize,
                    cursor_color: e.layouts.color(vm, &cursor)?,
                    highlight: e.layouts.color(vm, &highlight)?,
                    composition: states.get(4).map(bool_arg).transpose()?.unwrap_or(false),
                })
            } else {
                None
            };
            let style = field(vm, "target")?.as_native_int()?;
            draw::draw_parts(e, vm, style, &text, image, flags(states, rect)?, selection)?;
            Ok(None)
        });
    }
    on(vm, e, STYLE, &["Internal_DrawCursor", "INTERNAL_CALL_Internal_DrawCursor"], 6, true, |e, vm, a| {
        let color = e.layouts.color(vm, &a[5])?;
        let rect = e.layouts.rect(vm, &a[1])?;
        font::draw_cursor(e, vm, a[0].as_native_int()?, rect, &a[2], a[4].as_i32()?.max(0) as usize, color)?;
        Ok(None)
    });
    // Measuring calls carry the content as text and image. Only the text is
    // measured, as with GUIContent in later releases.
    let text_only = |a: &[Value]| -> Vec<Value> {
        let image = a.len().min(4) - 1;
        a.iter().enumerate().filter(|(i, _)| *i != image).map(|(_, v)| v.clone()).collect()
    };
    let measured = |a: &[Value]| -> Vec<Value> { a.iter().enumerate().filter(|(i, _)| *i != 2).map(|(_, v)| v.clone()).collect() };
    for (old, new, arity, positioned) in [
        ("INTERNAL_CALL_Internal_GetCursorPixelPosition", "INTERNAL_CALL_Internal_GetCursorPixelPosition", 6, true),
        ("Internal_GetCursorPixelPosition", "INTERNAL_CALL_Internal_GetCursorPixelPosition", 6, true),
        ("INTERNAL_CALL_Internal_GetCursorStringIndex", "INTERNAL_CALL_Internal_GetCursorStringIndex", 5, true),
        ("Internal_GetCursorStringIndex", "INTERNAL_CALL_Internal_GetCursorStringIndex", 5, true),
        ("Internal_CalcSize", "Internal_CalcSize", 4, false),
        ("Internal_CalcHeight", "Internal_CalcHeight", 4, false),
        ("Internal_CalcMinMaxWidth", "Internal_CalcMinMaxWidth", 5, false),
    ] {
        let Some(call) = vm.named_callback(STYLE, new, arity - 1, true) else { continue };
        on(vm, e, STYLE, &[old], arity, true, move |_, vm, a| {
            let args = if positioned { text_only(a) } else { measured(a) };
            call(vm, &args)
        });
    }
}

// ---- control ids and keyboard ----

fn install_ids(vm: &mut Runtime, e: &Shared) {
    on(vm, e, UTILITY, &["INTERNAL_set_textFieldCursorPos"], 1, true, |e, vm, a| {
        let p = e.layouts.vec2(vm, &a[0])?;
        gui(e)?.legacy.text_cursor = p;
        Ok(None)
    });
    on(vm, e, UTILITY, &["INTERNAL_get_textFieldCursorPos"], 1, true, |e, vm, a| {
        let p = gui(e)?.legacy.text_cursor;
        e.layouts.put_vec2(vm, &a[0], p)?;
        Ok(None)
    });
    on(vm, e, CLIP, &["INTERNAL_CALL_SetAbsoluteGUIScroll"], 1, true, |e, vm, a| {
        let scroll = e.layouts.vec2(vm, &a[0])?;
        let mut g = gui(e)?;
        let top = g.legacy.clips.last_mut().ok_or_else(|| host("GUI scroll outside GUI pass"))?;
        top.global = scroll;
        Ok(None)
    });
    for list in ["UnityEngine.IDList", "UnityEngine.GUIUtility+IDList"] {
        on(vm, e, list, &["GetContentsSize"], 1, true, |e, _, a| {
            let owner = list_owner(&a[0])?;
            Ok(Some(Value::I32(gui(e)?.containers56.contents_size(owner) as i32)))
        });
        on(vm, e, list, &["Internal_SkipToControlID"], 2, true, |e, _, a| {
            let owner = list_owner(&a[0])?;
            gui(e)?.containers56.skip_to(owner, a[1].as_i32()?);
            Ok(None)
        });
        on(vm, e, list, &["ResetIdx"], 1, true, |e, _, a| {
            let owner = list_owner(&a[0])?;
            gui(e)?.containers56.rewind(owner);
            Ok(None)
        });
        on(vm, e, list, &["CalculateNextFromHintList"], 2, true, |e, _, a| {
            let (owner, hint) = (list_owner(&a[0])?, a[1].as_i32()?);
            Ok(Some(Value::I32(gui(e)?.containers56.allocate_for(owner, hint)?)))
        });
    }
    on(vm, e, UTILITY, &["GetInGameWindowsIDList"], 0, true, |e, vm, _| {
        let Some(passes) = Passes::find(e, vm)? else { return Err(host("unknown IMGUI pass calls")) };
        Ok(Some(list(e, vm, &passes, 0)?))
    });
    on(vm, e, UTILITY, &["SetDidGUIWindowsEatLastEvent"], 1, true, |e, _, a| {
        gui(e)?.legacy.ate_event = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["GetKeyboardDirection"], 0, true, |e, _, _| Ok(Some(Value::I32(gui(e)?.legacy.keyboard_direction))));
    on(vm, e, UTILITY, &["SetKeyboardDirection"], 1, true, |e, _, a| {
        gui(e)?.legacy.keyboard_direction = a[0].as_i32()?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["SetKeyboardScriptInstanceID"], 1, true, |e, _, a| {
        gui(e)?.legacy.keyboard_script = a[0].as_i32()?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["CurrentScriptHasKeyboardFocus", "CurrentScriptHasKeyboardControl"], 0, true, |e, _, _| {
        let g = gui(e)?;
        Ok(boolean(g.legacy.keyboard_script == g.legacy.current_script))
    });
    // Tells the player window whether typed text belongs to the GUI. Input
    // here always reaches both, so nothing consumes the notification.
    on(vm, e, UTILITY, &["SetHasKeyboardControl"], 1, true, |_, _, _| Ok(None));
    on(vm, e, UTILITY, &["GetMouseUsed", "get_mouseUsed"], 0, true, |e, _, _| Ok(boolean(gui(e)?.legacy.mouse_used)));
    on(vm, e, UTILITY, &["SetMouseUsed", "set_mouseUsed"], 1, true, |e, _, a| {
        gui(e)?.legacy.mouse_used = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["get_textFieldInput"], 0, true, |e, _, _| Ok(boolean(gui(e)?.legacy.text_input)));
    on(vm, e, UTILITY, &["set_textFieldInput"], 1, true, |e, _, a| {
        gui(e)?.legacy.text_input = bool_arg(&a[0])?;
        Ok(None)
    });
    const G: &str = "UnityEngine.GUI";
    on(vm, e, G, &["Internal_SetEnabled"], 1, true, |e, _, a| {
        gui(e)?.enabled = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_UpdateColors", "INTERNAL_CALL_Internal_UpdateColors"], 3, true, |e, vm, a| {
        let (color, background, content) = (e.layouts.color(vm, &a[0])?, e.layouts.color(vm, &a[1])?, e.layouts.color(vm, &a[2])?);
        let mut g = gui(e)?;
        (g.color, g.background, g.content) = (color, background, content);
        Ok(None)
    });
}

fn install_event(vm: &mut Runtime, e: &Shared) {
    const EVENT: &str = "UnityEngine.Event";
    // The command name is a C string owned by the event; its address is a
    // key into this table and is never dereferenced.
    on(vm, e, EVENT, &["ConvertCStringToString"], 1, true, |e, vm, a| {
        let text = e.bags()?.commands.get(&a[0].as_native_int()?).cloned().unwrap_or_default();
        e.string(vm, &text)
    });
    on(vm, e, EVENT, &["ConvertStringToCString"], 2, true, |e, vm, a| {
        let text = if a[1].is_null() { String::new() } else { crate::native::text(vm, &a[1])? };
        let mut bags = e.bags()?;
        // A copied event shares its source's pointer, so the old text stays.
        let found = bags.commands.iter().find(|(_, t)| **t == text).map(|(p, _)| *p);
        let p = match found {
            Some(p) => p,
            None => {
                let p = bags.allocate();
                bags.commands.insert(p, text);
                p
            }
        };
        Ok(Some(Value::NativeInt(p)))
    });
    on(vm, e, EVENT, &["CopyInternal"], 2, true, |_, vm, a| {
        let (from, to) = (a[0].as_object()?, a[1].as_object()?);
        for name in ["m_Type", "m_MousePosition", "m_Delta", "m_Button", "m_Modifiers", "m_Pressure", "m_ClickCount", "m_Character", "m_KeyCode", "m_CommandName"] {
            let v = vm.get_field(from, name)?;
            vm.set_field(to, name, v)?;
        }
        for name in ["m_MouseRay", "m_LastMouseRay", "m_Camera"] {
            // Dropped in 3.0.
            if let Ok(v) = vm.get_field(from, name) {
                vm.set_field(to, name, v)?;
            }
        }
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if framework_before(vm, e, 4).is_none() {
        return;
    }
    install_clips(vm, e);
    install_styles(vm, e);
    install_ids(vm, e);
    install_event(vm, e);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: ClipState = ClipState { physical: [0.0, 0.0, 100.0, 80.0], scroll: Vec2::ZERO, render: Vec2::ZERO, global: Vec2::ZERO };

    #[test]
    fn a_clip_is_cut_by_its_parent_and_keeps_its_local_origin() {
        // Starts 10 left of the parent and ends past its right edge.
        let c = intersect(ROOT, [-10.0, 20.0, 200.0, 30.0], Vec2::ZERO, Vec2::ZERO, false);
        assert_eq!(c.physical, [0.0, 20.0, 100.0, 30.0]);
        // Local (0, 0) still lies at x = -10.
        assert_eq!(c.scroll, Vec2::new(-10.0, 0.0));
        let inner = intersect(c, [15.0, 5.0, 10.0, 10.0], Vec2::new(0.0, -4.0), Vec2::ZERO, false);
        assert_eq!(inner.physical, [5.0, 25.0, 10.0, 10.0]);
        assert_eq!(inner.scroll, Vec2::new(0.0, -4.0));
        assert_eq!(inner.global, Vec2::new(-10.0, -4.0));
    }

    #[test]
    fn a_clip_outside_its_parent_is_empty() {
        let c = intersect(ROOT, [150.0, 10.0, 20.0, 20.0], Vec2::ZERO, Vec2::ZERO, false);
        assert_eq!((c.physical[2], c.physical[3]), (0.0, 20.0));
    }

    #[test]
    fn list_handles_round_trip_negative_instance_ids() {
        for id in [0, 12, -34] {
            assert_eq!(list_owner(&Value::NativeInt(list_handle(id))).unwrap(), id);
        }
        assert!(list_owner(&Value::NativeInt(0)).is_err());
    }
}
