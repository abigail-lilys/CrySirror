// SPDX-License-Identifier: MPL-2.0
//! IMGUI global state: GUI colours, enabled/changed/depth, control ids,
//! hot and keyboard control, the clip stack, the copy buffer and immediate
//! button/toggle hit tests from the frame's pointer state.
use super::{Engine, R, Shared, host, on};
use crate::native::bind::extras::{get_field, put_fields};
use crate::native::math::{bool_arg, boolean};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec2;

pub(crate) struct Gui {
    pub color: [f32; 4],
    pub background: [f32; 4],
    pub content: [f32; 4],
    pub enabled: bool,
    pub changed: bool,
    pub depth: i32,
    pub next_id: i32,
    pub hot: i32,
    pub keyboard: i32,
    pub(super) containers56: containers56::Containers,
    pub clips: Vec<[f32; 4]>,
    pub(super) windows: std::collections::HashMap<i32, [f32; 4]>,
    pub(super) moved_windows: std::collections::HashMap<i32, [f32; 4]>,
    // 5.6 object and clipping matrices are independent of GUI.matrix.
    pub(super) transforms: Vec<ClipTransform>,
    /// Visible area when it differs from the clip offset (2.x and 3.x).
    pub(super) scissor: Option<[f32; 4]>,
    pub(super) legacy: super::legacy::State,
    pub copy_buffer: String,
    pub frame: i32,
    /// `GUI.matrix` (GUIClip user matrix).
    pub matrix: glam::Mat4,
    /// Inside an OnGUI pass, and whether that pass is a Repaint.
    pub in_gui: bool,
    pub repaint: bool,
    /// `GUI.blendMaterial`/`blitMaterial` was read for the next draw.
    pub gui_material: bool,
    /// Draws of the running Repaint pass, then of the last finished one.
    pub draws: Vec<super::draw::Draw>,
    pub presented: Vec<super::draw::Draw>,
    /// `GUI.depth` of each OnGUI script after its last pass.
    pub depths: std::collections::HashMap<i32, i32>,
}

pub(super) struct ClipTransform {
    pub depth: usize,
    pub clip: glam::Mat4,
    pub object: glam::Mat4,
    pub rect: [f32; 4],
    pub offset: Vec2,
}
impl Gui {
    pub(super) fn pop_clip(&mut self) {
        self.clips.pop();
        self.transforms.retain(|t| t.depth <= self.clips.len());
    }
    pub(super) fn object_matrix(&self) -> glam::Mat4 {
        let offset = self
            .clips
            .last()
            .map_or(Vec2::ZERO, |c| Vec2::new(c[0], c[1]));
        let (m, d) = self.transforms.last().map_or((self.matrix, offset), |t| {
            (t.object * self.matrix, offset - t.offset)
        });
        m * glam::Mat4::from_translation(d.extend(0.0))
    }
}

impl Default for Gui {
    fn default() -> Self {
        Self {
            color: [1.0; 4],
            background: [1.0; 4],
            content: [1.0; 4],
            enabled: true,
            changed: false,
            depth: 0,
            next_id: 0,
            hot: 0,
            keyboard: 0,
            containers56: Default::default(),
            clips: Vec::new(),
            windows: Default::default(),
            moved_windows: Default::default(),
            transforms: Vec::new(),
            scissor: None,
            legacy: Default::default(),
            copy_buffer: String::new(),
            frame: 0,
            matrix: glam::Mat4::IDENTITY,
            in_gui: false,
            repaint: false,
            gui_material: false,
            draws: Vec::new(),
            presented: Vec::new(),
            depths: Default::default(),
        }
    }
}

pub(crate) fn gui(e: &Engine) -> R<std::sync::MutexGuard<'_, Gui>> {
    // Control ids restart every frame, as each OnGUI pass reassigns them.
    let frame = e.clock()?.frame;
    let mut g = e.gui.try_lock().map_err(|_| host("IMGUI state lock"))?;
    if g.frame != frame {
        g.frame = frame;
        g.next_id = 0;
    }
    Ok(g)
}

/// Pointer inside a GUI rect (top-left screen coordinates, clip offset applied).
fn pointer_in(e: &Engine, rect: [f32; 4]) -> R<(bool, bool, bool)> {
    let h = e.screen.lock().map(|s| s[1] as f32).unwrap_or(720.0);
    let input = e.input()?;
    let g = gui(e)?;
    let inside = super::draw::hit(&g, h, input.mouse, rect);
    Ok((inside, input.pressed[0], input.released[0]))
}

fn next_id(e: &Engine, hint: i32) -> R<i32> {
    let mut g = gui(e)?;
    if g.containers56.active() {
        return g.containers56.allocate(hint);
    }
    g.next_id = g.next_id.checked_add(1).ok_or_else(|| host("IMGUI control ID exhausted"))?;
    let next = g.next_id;
    g.containers56.reserve(next);
    Ok(next)
}

pub(super) fn begin_container56(e: &Engine, owner: i32) -> R<()> {
    let mut g = gui(e)?;
    g.containers56.begin(owner)?;
    g.color = [1.; 4];
    g.background = [1.; 4];
    g.content = [1.; 4];
    g.changed = false;
    g.enabled = true;
    g.depth = 1;
    Ok(())
}


/// Press makes the control hot; release over it while hot is a click.
fn click(e: &Engine, id: i32, rect: [f32; 4]) -> R<bool> {
    let (inside, pressed, released) = pointer_in(e, rect)?;
    let mut g = gui(e)?;
    if !g.enabled {
        return Ok(false);
    }
    if pressed && inside {
        g.hot = id;
    }
    if released && g.hot == id {
        g.hot = 0;
        if inside {
            g.changed = true;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Invoke a one-argument delegate; guest exceptions are reported.
pub(super) fn invoke(e: &Engine, vm: &mut Runtime, d: &Value, arg: Value) -> R<()> {
    let ty = vm.runtime_type(d)?;
    let token = {
        let asm = vm.assembly(ty.assembly)?;
        asm.type_def(ty.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke"))
    };
    let Some(t) = token else { return Err(host("delegate without Invoke")) };
    let mut m = crysirror_dotnet::clr::MethodHandle::new(ty.assembly, t);
    m.type_args = (ty.generic_args.clone()).into();
    crate::native::lifecycle::guarded(e, vm, "GUI.Window function", |vm| vm.invoke(m, &[d.clone(), arg]))?;
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    focus55::install(vm, e);
    const G: &str = "UnityEngine.GUI";
    for (names, which, set) in [
        (&["get_color_Injected", "INTERNAL_get_color"][..], 0usize, false),
        (&["get_backgroundColor_Injected", "INTERNAL_get_backgroundColor"][..], 1, false),
        (&["get_contentColor_Injected", "INTERNAL_get_contentColor"][..], 2, false),
        (&["set_color_Injected", "INTERNAL_set_color"][..], 0, true),
        (&["set_backgroundColor_Injected", "INTERNAL_set_backgroundColor"][..], 1, true),
        (&["set_contentColor_Injected", "INTERNAL_set_contentColor"][..], 2, true),
    ] {
        on(vm, e, G, names, 1, true, move |e, vm, a| {
            if set {
                let c = e.layouts.read(vm, "UnityEngine.Color", &a[0])?;
                let c = [c[0], c[1], c[2], c[3]];
                let mut g = gui(e)?;
                match which { 0 => g.color = c, 1 => g.background = c, _ => g.content = c }
            } else {
                let c = { let g = gui(e)?; [g.color, g.background, g.content][which] };
                e.layouts.put_color(vm, &a[0], c)?;
            }
            Ok(None)
        });
    }
    on(vm, e, G, &["get_enabled"], 0, true, |e, _, _| Ok(boolean(gui(e)?.enabled)));
    on(vm, e, G, &["set_enabled"], 1, true, |e, _, a| { gui(e)?.enabled = bool_arg(&a[0])?; Ok(None) });
    on(vm, e, G, &["get_changed"], 0, true, |e, _, _| Ok(boolean(gui(e)?.changed)));
    on(vm, e, G, &["set_changed"], 1, true, |e, _, a| { gui(e)?.changed = bool_arg(&a[0])?; Ok(None) });
    on(vm, e, G, &["set_depth"], 1, true, |e, _, a| { gui(e)?.depth = a[0].as_i32()?; Ok(None) });
    on(vm, e, G, &["get_usePageScrollbars"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, G, &["get_depth"], 0, true, |e, _, _| Ok(Some(Value::I32(gui(e)?.depth))));
    // No material objects exist for the GUI shaders; reading one marks the
    // next DrawTexture as a GUI draw (unit colour), unlike Graphics.DrawTexture.
    for name in ["get_blendMaterial", "get_blitMaterial", "get_roundedRectMaterial", "get_roundedRectWithColorPerBorderMaterial"] {
        on(vm, e, G, &[name], 0, true, |e, _, _| {
            gui(e)?.gui_material = true;
            Ok(Some(Value::Null))
        });
    }
    on(vm, e, G, &["InternalRepaintEditorWindow"], 0, true, |_, _, _| Ok(None));
    on(vm, e, G, &["GrabMouseControl"], 1, true, |e, _, a| { gui(e)?.hot = a[0].as_i32()?; Ok(None) });
    on(vm, e, G, &["HasMouseControl"], 1, true, |e, _, a| Ok(boolean(gui(e)?.hot == a[0].as_i32()?)));
    on(vm, e, G, &["ReleaseMouseControl"], 0, true, |e, _, _| { gui(e)?.hot = 0; Ok(None) });
    on(vm, e, G, &["FocusWindow"], 1, true, |_, _, _| Ok(None));
    on(vm, e, G, &["DragWindow_Injected"], 1, true, |_, _, _| Ok(None));
    // Native controls: hit-test, then draw with the control's state in Repaint.
    on(vm, e, G, &["DoButton_Injected", "INTERNAL_CALL_DoButton"], 3, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let id = next_id(e, 0)?;
        let clicked = click(e, id, r)?;
        let (hover, active, focus) = super::draw::control_flags(e, r, id)?;
        let style = a[2].as_native_int()?;
        super::draw::draw_style(e, vm, style, &a[1], super::draw::StyleDraw { rect: r, hover, active, on: false, focus })?;
        Ok(boolean(clicked))
    });
    on(vm, e, G, &["DoLabel_Injected", "INTERNAL_CALL_DoLabel"], 3, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let style = a[2].as_native_int()?;
        super::draw::draw_style(e, vm, style, &a[1], super::draw::StyleDraw { rect: r, hover: false, active: false, on: false, focus: false })?;
        Ok(None)
    });
    on(vm, e, G, &["DoToggle_Injected", "INTERNAL_CALL_DoToggle"], 5, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let id = a[1].as_i32()?;
        let value = bool_arg(&a[2])?;
        let next = if click(e, id, r)? { !value } else { value };
        let (hover, active, focus) = super::draw::control_flags(e, r, id)?;
        let style = a[4].as_native_int()?;
        super::draw::draw_style(e, vm, style, &a[3], super::draw::StyleDraw { rect: r, hover, active, on: value, focus })?;
        Ok(boolean(next))
    });
    const C: &str = "UnityEngine.GUIClip";
    on(vm, e, C, &["Internal_Push_Injected", "INTERNAL_CALL_Internal_Push", "INTERNAL_CALL_Push"], 4, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let scroll = e.layouts.vec2(vm, &a[1])?;
        let base = gui(e)?.clips.last().copied().unwrap_or([0.0; 4]);
        gui(e)?.clips.push([base[0] + r[0] + scroll.x, base[1] + r[1] + scroll.y, r[2], r[3]]);
        Ok(None)
    });
    on(vm, e, C, &["Internal_Pop", "Pop"], 0, true, |e, _, _| { gui(e)?.pop_clip(); Ok(None) });
    on(vm, e, C, &["get_visibleRect_Injected"], 1, true, |e, vm, a| {
        let s = e.screen.lock().map(|s| *s).unwrap_or([1280, 720]);
        let r = gui(e)?.clips.last().map_or([0.0, 0.0, s[0] as f32, s[1] as f32], |c| [0.0, 0.0, c[2], c[3]]);
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.GUISettings", &["Internal_GetCursorFlashSpeed"], 0, true, |_, _, _| Ok(Some(Value::F32(2.0))));

    const U: &str = "UnityEngine.GUIUtility";
    if e.build_target == Some(19)
        && crate::player_objects::original_windows_mono56(vm, &e.unity_version)
    {
        on(vm, e, U, &["Internal_BeginContainer"], 1, true, |e, _, a| {
            begin_container56(e, a[0].as_i32()?)?;
            Ok(None)
        });
        on(vm, e, U, &["Internal_EndContainer"], 0, true, |e, _, _| {
            gui(e)?.containers56.end()?;
            Ok(None)
        });
    } else {
        on(vm, e, U, &["Internal_EndContainer"], 0, true, |_, _, _| Ok(None));
    }
    on(vm, e, U, &["GetControlID"], 2, true, |e, _, a| Ok(Some(Value::I32(next_id(e, a[0].as_i32()?)?))));
    on(vm, e, U, &["GetControlID_Injected", "INTERNAL_CALL_Internal_GetNextControlID2"], 3, true, |e, _, a| Ok(Some(Value::I32(next_id(e, a[0].as_i32()?)?))));
    on(vm, e, U, &["Internal_GetHotControl"], 0, true, |e, _, _| Ok(Some(Value::I32(gui(e)?.hot))));
    on(vm, e, U, &["Internal_SetHotControl"], 1, true, |e, _, a| { gui(e)?.hot = a[0].as_i32()?; Ok(None) });
    on(vm, e, U, &["Internal_GetKeyboardControl"], 0, true, |e, _, _| Ok(Some(Value::I32(gui(e)?.keyboard))));
    on(vm, e, U, &["Internal_SetKeyboardControl"], 1, true, |e, _, a| { gui(e)?.keyboard = a[0].as_i32()?; Ok(None) });
    // One while an OnGUI pass runs (GUI functions check it).
    on(vm, e, U, &["Internal_GetGUIDepth", "get_guiDepth"], 0, true, |e, _, _| {
        let gui = gui(e)?;
        Ok(Some(Value::I32(i32::from(gui.in_gui) + gui.containers56.depth())))
    });
    on(vm, e, U, &["get_pixelsPerPoint"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, U, &["set_mouseUsed"], 1, true, |_, _, _| Ok(None));
    on(vm, e, U, &["get_systemCopyBuffer"], 0, true, |e, vm, _| {
        let t = gui(e)?.copy_buffer.clone();
        e.string(vm, &t)
    });
    on(vm, e, U, &["set_systemCopyBuffer"], 1, true, |e, vm, a| {
        let t = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        gui(e)?.copy_buffer = t;
        Ok(None)
    });
    on(vm, e, U, &["AlignRectToDevice_Injected"], 4, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let aligned = [r[0].round(), r[1].round(), r[2].round(), r[3].round()];
        crate::native::math::put(vm, &a[1], Value::I32(aligned[2] as i32))?;
        crate::native::math::put(vm, &a[2], Value::I32(aligned[3] as i32))?;
        e.layouts.put_rect(vm, &a[3], aligned)?;
        Ok(None)
    });
    let _ = (get_field, put_fields);
}

mod containers56;
mod focus55;
