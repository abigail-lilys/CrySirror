// SPDX-License-Identifier: MPL-2.0
//! The remaining IMGUI engine services: windows (drawn with their style and
//! title, then run inside their clip), control names and focus, tooltips,
//! permanent control ids, window/screen point mapping, the 2017.4 GUIClip
//! transform calls and the UIElements container hooks. The GUI debugger
//! (an editor tool) and the editor-only toggles record nothing.
use super::{Engine, R, Shared, draw, on, state::gui};
use crate::native::math::{boolean, put};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Mat4, Vec2, Vec3};

#[derive(Default)]
pub(crate) struct Services {
    next_name: String,
    focused: String,
    tooltip: String,
    permanent_id: i32,
    parents: Vec<Mat4>,
    srgb: bool,
}

fn services() -> R<std::sync::MutexGuard<'static, Services>> {
    static S: std::sync::OnceLock<std::sync::Mutex<Services>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default).lock().map_err(|_| crate::native::host("IMGUI services lock"))
}

fn string_arg(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() { Ok(String::new()) } else { crate::native::text(vm, v) }
}

/// GUI.Window/ModalWindow: the frame is the style drawn with the title; the
/// function then runs inside the window's clip with the window id.
fn do_window(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = a[0].as_i32()?;
    let client = e.layouts.rect(vm, &a[2])?;
    let rect = {
        let mut g = gui(e)?;
        let rect = g.moved_windows.remove(&id).unwrap_or(client);
        g.windows.insert(id, rect);
        rect
    };
    if let Value::Object(style) = &a[5] {
        let p = super::ptr(vm, &Value::Object(*style))?;
        draw::window_frame(e, vm, p, &a[4], rect)?;
    }
    // The player's managed helper selects an ID-specific layout list, enters
    // the supplied skin, runs the delegate and sizes the window on Layout.
    // The 6000.4+ injected EntityId is byref here but passed by value there.
    let ty = e.managed_type(vm, "UnityEngine.GUI")?;
    let callback = vm.find_method(ty.assembly, "UnityEngine.GUI", "CallWindowDelegate", 8);
    let owner = crate::native::math::deref(vm, &a[1])?;
    let force = if a.len() == 9 { a[7].as_i32()? } else { 1 };
    let depth = {
        let mut g = gui(e)?;
        let depth = g.clips.len();
        g.clips.push(rect);
        depth
    };
    let result = match callback {
        Ok(method) => vm.invoke(method, &[
            a[3].clone(), Value::I32(id), owner, a[6].clone(), Value::I32(force),
            Value::F32(rect[2]), Value::F32(rect[3]), a[5].clone(),
        ]).map(|_| ()),
        Err(_) if !a[3].is_null() => super::state::invoke(e, vm, &a[3], Value::I32(id)),
        Err(_) => Ok(()),
    };
    let updated = {
        let mut g = gui(e)?;
        while g.clips.len() > depth {
            g.pop_clip();
        }
        // Layout may have called Internal_MoveWindow during the callback.
        g.windows.get(&id).copied().unwrap_or(rect)
    };
    result?;
    e.layouts.put_rect(vm, &a[a.len() - 1], updated)?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const G: &str = "UnityEngine.GUI";
    on(vm, e, G, &["Internal_DoWindow_Injected", "INTERNAL_CALL_Internal_DoWindow"], 9, true, |e, vm, a| do_window(e, vm, a));
    on(vm, e, G, &["Internal_DoModalWindow_Injected", "INTERNAL_CALL_Internal_DoModalWindow"], 8, true, |e, vm, a| do_window(e, vm, a));
    on(vm, e, G, &["INTERNAL_CALL_DragWindow"], 1, true, |_, _, _| Ok(None));
    for name in ["BringWindowToBack", "BringWindowToFront"] {
        on(vm, e, G, &[name], 1, true, |_, _, _| Ok(None));
    }
    for name in ["UnfocusWindow", "InitializeGUIClipTexture", "Internal_BeginWindows", "Internal_EndWindows"] {
        on(vm, e, G, &[name], 0, true, |_, _, _| Ok(None));
    }
    on(vm, e, G, &["SetNextControlName"], 1, true, |_, vm, a| {
        services()?.next_name = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["FocusControl"], 1, true, |_, vm, a| {
        services()?.focused = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["GetNameOfFocusedControl"], 0, true, |e, vm, _| {
        let name = services()?.focused.clone();
        e.string(vm, &name)
    });
    on(vm, e, G, &["Internal_GetTooltip", "Internal_GetMouseTooltip"], 0, true, |e, vm, _| {
        let t = services()?.tooltip.clone();
        e.string(vm, &t)
    });
    on(vm, e, G, &["Internal_SetTooltip"], 1, true, |_, vm, a| {
        services()?.tooltip = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, G, &["Internal_Concatenate"], 2, true, |e, vm, a| {
        let mut out = String::new();
        for c in &a[..2] {
            if let Value::Object(o) = c {
                let t = vm.get_field(*o, "m_Text")?;
                out.push_str(&string_arg(vm, &t)?);
            }
        }
        e.string(vm, &out)
    });

    const S: &str = "UnityEngine.GUIStyle";
    on(vm, e, S, &["INTERNAL_CALL_SetMouseTooltip"], 3, true, |_, vm, a| {
        services()?.tooltip = string_arg(vm, &a[1])?;
        Ok(None)
    });
    on(vm, e, S, &["INTERNAL_CALL_SetMouseTooltip"], 2, true, |_, vm, a| {
        services()?.tooltip = string_arg(vm, &a[0])?;
        Ok(None)
    });
    on(vm, e, S, &["Internal_GetHyperlinksRect_Injected"], 2, false, |e, vm, _| {
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });

    const L: &str = "UnityEngine.GUILayoutUtility";
    on(vm, e, L, &["GetWindowsBounds_Injected", "INTERNAL_CALL_GetWindowsBounds"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        e.layouts.put_rect(vm, &a[0], [0.0, 0.0, s.x, s.y])?;
        Ok(None)
    });
    on(vm, e, L, &["Internal_GetWindowRect_Injected", "INTERNAL_CALL_Internal_GetWindowRect"], 2, true, |e, vm, a| {
        let r = gui(e)?.windows.get(&a[0].as_i32()?).copied().unwrap_or([0.0; 4]);
        e.layouts.put_rect(vm, &a[1], r)?;
        Ok(None)
    });
    on(vm, e, L, &["Internal_MoveWindow_Injected", "INTERNAL_CALL_Internal_MoveWindow"], 2, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[1])?;
        let id = a[0].as_i32()?;
        let mut g = gui(e)?;
        g.windows.insert(id, r);
        g.moved_windows.insert(id, r);
        Ok(None)
    });

    const U: &str = "UnityEngine.GUIUtility";
    on(vm, e, U, &["Internal_ExitGUI", "SetKeyboardControlToFirstControlId", "SetKeyboardControlToLastControlId", "UpdateUndoName"], 0, true, |_, _, _| Ok(None));
    on(vm, e, U, &["BeginContainerFromOwner", "BeginContainer", "SetDidGUIWindowsEatLastEvent"], 1, true, |_, _, _| Ok(None));
    on(vm, e, U, &["Internal_GetBuiltinSkin"], 1, true, |e, vm, _| draw::default_skin(e, vm).map(Some));
    on(vm, e, U, &["GetChanged"], 0, true, |e, _, _| Ok(boolean(gui(e)?.changed)));
    on(vm, e, U, &["SetChanged"], 1, true, |e, _, a| {
        gui(e)?.changed = a[0].as_i32()? != 0;
        Ok(None)
    });
    on(vm, e, U, &["CheckForTabEvent"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, U, &["OwnsId"], 1, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, U, &["GetPermanentControlID"], 0, true, |_, _, _| {
        let mut s = services()?;
        s.permanent_id += 1;
        Ok(Some(Value::I32(0x4000_0000 + s.permanent_id)))
    });
    on(vm, e, U, &["HasFocusableControls", "get_hasModalWindow", "get_mouseUsed", "get_textFieldInput"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, U, &["Internal_GetPixelsPerPoint"], 0, true, |_, _, _| Ok(Some(Value::F32(1.0))));
    on(vm, e, U, &["get_manualTex2SRGBEnabled"], 0, true, |_, _, _| Ok(boolean(services()?.srgb)));
    on(vm, e, U, &["set_manualTex2SRGBEnabled"], 1, true, |_, _, a| {
        services()?.srgb = a[0].as_i32()? != 0;
        Ok(None)
    });
    for name in ["InternalScreenToWindowPoint_Injected", "InternalWindowToScreenPoint_Injected"] {
        on(vm, e, U, &[name], 2, true, |e, vm, a| {
            let p = e.layouts.vec2(vm, &a[0])?;
            e.layouts.put_vec2(vm, &a[1], p)?;
            Ok(None)
        });
    }
    on(vm, e, U, &["Internal_MultiplyPoint_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[0])?;
        let m = e.layouts.mat4(vm, &a[1])?;
        e.layouts.put_vec3(vm, &a[2], m.transform_point3(p))?;
        Ok(None)
    });
    on(vm, e, U, &["get_s_EditorScreenPointOffset_Injected"], 1, true, |e, vm, a| {
        e.layouts.put_vec2(vm, &a[0], Vec2::ZERO)?;
        Ok(None)
    });
    on(vm, e, U, &["set_s_EditorScreenPointOffset_Injected"], 1, true, |_, _, _| Ok(None));

    const C: &str = "UnityEngine.GUIClip";
    on(vm, e, C, &["INTERNAL_CALL_GetTransform"], 1, true, |e, vm, a| {
        let m = gui(e)?.matrix;
        e.layouts.put_mat4(vm, &a[0], m)?;
        Ok(None)
    });
    if e.unity_version.starts_with("5.6.") {
        on(vm, e, C, &["INTERNAL_CALL_SetTransform"], 3, true, |e, vm, a| {
            let clip = e.layouts.mat4(vm, &a[0])?;
            let object = e.layouts.mat4(vm, &a[1])?;
            let rect = e.layouts.rect(vm, &a[2])?;
            let mut g = gui(e)?;
            let depth = g.clips.len();
            if let Some(c) = g.clips.last() {
                let offset = Vec2::new(c[0], c[1]);
                g.transforms.retain(|t| t.depth < depth);
                g.transforms.push(super::state::ClipTransform { depth, clip, object, rect, offset });
            }
            Ok(None)
        });
    }
    on(vm, e, C, &["INTERNAL_CALL_SetTransform"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        gui(e)?.matrix = m;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_get_visibleRect"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        let r = gui(e)?.clips.last().map_or([0.0, 0.0, s.x, s.y], |c| [0.0, 0.0, c[2], c[3]]);
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_get_topmostRect"], 1, true, |e, vm, a| {
        let s = crate::native::bind::core::screen_size(e);
        let r = gui(e)?.clips.last().copied().unwrap_or([0.0, 0.0, s.x, s.y]);
        e.layouts.put_rect(vm, &a[0], r)?;
        Ok(None)
    });
    on(vm, e, C, &["INTERNAL_CALL_Internal_Clip_Rect"], 1, true, |e, vm, a| {
        let r = e.layouts.rect(vm, &a[0])?;
        let o = gui(e)?.clips.last().map_or(Vec2::ZERO, |c| Vec2::new(c[0], c[1]));
        e.layouts.put_rect(vm, &a[0], [r[0] - o.x, r[1] - o.y, r[2], r[3]])?;
        Ok(None)
    });
    // UIElements parent clips: a transform and clip rect around nested GUI.
    on(vm, e, C, &["Internal_PushParentClip_Injected"], 2, true, |e, vm, a| {
        let m = e.layouts.mat4(vm, &a[0])?;
        let r = e.layouts.rect(vm, &a[1])?;
        let mut g = gui(e)?;
        services()?.parents.push(g.matrix);
        g.matrix *= m;
        g.clips.push(r);
        Ok(None)
    });
    // 2021.2 separates the input transform; both are the element's.
    if let Some(push) = crate::native::bind::generated_wrappers::shared(vm, e, C, "Internal_PushParentClip_Injected", 2, true) {
        on(vm, e, C, &["Internal_PushParentClip_Injected"], 3, true, move |_, vm, a| push(vm, &[a[0].clone(), a[2].clone()]));
    }
    on(vm, e, C, &["Internal_PopParentClip"], 0, true, |e, _, _| {
        let mut g = gui(e)?;
        if let Some(m) = services()?.parents.pop() {
            g.matrix = m;
            g.pop_clip();
        }
        Ok(None)
    });

    const D: &str = "UnityEngine.GUIDebugger";
    on(vm, e, D, &["LogEndProperty", "LogLayoutEndGroup"], 0, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogBeginProperty_Injected", "LogLayoutEntry_Injected"], 3, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutGroupEntry_Injected"], 4, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutEntry_Injected"], 6, true, |_, _, _| Ok(None));
    on(vm, e, D, &["LogLayoutGroupEntry_Injected"], 7, true, |_, _, _| Ok(None));

    const EV: &str = "UnityEngine.Event";
    super::event::queue::install(vm, e);
    on(vm, e, EV, &["InitPtr"], 1, false, |_, vm, a| {
        vm.set_field(a[0].as_object()?, "m_Ptr", a[1].clone())?;
        Ok(None)
    });
    let _ = (put, Vec3::ZERO);
}

#[test]
#[ignore = "requires GuiWindow.cs compiled against original player modules"]
fn original_imgui_window_layout_and_callback() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    let mut vm = Runtime::with_game_config(Default::default());
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    for name in ["mscorlib", "netstandard", "Unity.Scripting", "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule", "UnityEngine.ScriptingModule", "UnityEngine.CoreModule",
        "UnityEngine.TextRenderingModule", "UnityEngine.UICommonModule", "UnityEngine.IMGUIModule"] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(std::env::var("GUI_WINDOW_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?, [640, 360], Some(24),
    );
    bind::install(&mut vm, &e);
    // The standalone module harness has no serialized player resources.
    // Supply an actual GUISkin before BeginGUI requests the default skin.
    let skin = vm.invoke_static(asm, "GuiWindowProbe", "MakeSkin", &[])?.unwrap();
    e.bags()?.default_skin = Some(vm.root(skin.as_object()?)?);
    let ty = e.managed_type(&vm, "UnityEngine.Event")?;
    let event_method = |vm: &Runtime, name, arity| {
        vm.find_method(ty.assembly, "UnityEngine.Event", name, arity)
    };
    if let Ok(enqueue) = event_method(&vm, "QueueEvent", 1) {
        // Exercise the real managed Event.current and Use inside BeginGUI,
        // after mutating the source of the enqueued KeyDown.
        let input = Value::Object(vm.new_object(&ty)?);
        let _root = vm.root(input.as_object()?)?;
        vm.invoke(event_method(&vm, ".ctor", 0)?, &[input.clone()])?;
        vm.invoke(event_method(&vm, "set_type", 1)?, &[input.clone(), Value::I32(4)])?;
        vm.invoke(event_method(&vm, "set_keyCode", 1)?, &[input.clone(), Value::I32(97)])?;
        vm.invoke(enqueue, &[input.clone()])?;
        vm.invoke(event_method(&vm, "set_keyCode", 1)?, &[input, Value::I32(98)])?;
        let mut events = Vec::new();
        draw::test_hooks::layout_and_repaint(&e, &mut vm, &mut |_, vm| {
            let current = vm.invoke(event_method(vm, "get_current", 0)?, &[])?.unwrap();
            let args = std::slice::from_ref(&current);
            let get = event_method(vm, "get_type", 0)?;
            let kind = vm.invoke(get.clone(), args)?.unwrap().as_i32()?;
            events.push(kind);
            if kind == 4 {
                assert_eq!(vm.invoke(event_method(vm, "get_keyCode", 0)?, args)?, Some(Value::I32(97)));
                vm.invoke(event_method(vm, "Use", 0)?, args)?;
                assert_eq!(vm.invoke(get, args)?, Some(Value::I32(12)));
            }
            Ok(())
        })?;
        assert_eq!(events, [8, 4, 8, 7]);
        assert_eq!(vm.invoke(event_method(&vm, "GetEventCount", 0)?, &[])?, Some(Value::I32(0)));
    }
    let paint = vm.find_method(asm, "GuiWindowProbe", "Paint", 0)?;
    let mut calls = Vec::new();
    draw::test_hooks::layout_and_repaint(&e, &mut vm, &mut |e, vm| {
        let value = vm.invoke(paint.clone(), &[])?.expect("paint result");
        calls.push(value.as_i32()?);
        assert!(gui(e)?.clips.is_empty());
        Ok(())
    })?;
    assert_eq!(calls, [12, 1212]);
    let g = gui(&e)?;
    let mut corners = Vec::new();
    for poly in g.presented.iter().flat_map(|draw| &draw.polys) {
        let min = poly.iter().fold(Vec2::splat(f32::MAX), |p, v| p.min(v.p));
        let max = poly.iter().fold(Vec2::splat(f32::MIN), |p, v| p.max(v.p));
        if (max - min - Vec2::new(11., 7.)).length() < 0.01 {
            corners.push((min.x.round() as i32, (360. - max.y).round() as i32));
        }
    }
    assert_eq!(corners, [(13, 45), (173, 65)]);
    Ok(())
}
