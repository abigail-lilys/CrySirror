// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Native handles/properties only; layout, radio groups, drawing and input are
//! reusable engine MenuSpec/UiSystem operations, independent of this VM.
use crate::{
    host::KrkrHost,
    natives::{Rt, methods, native_class, need_int, properties, read_only, this_of, unsupported},
};
use crysirror_scene::ui::menu::{MenuBitmap, MenuItemSpec, MenuSpec};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use serde_json::{Value, json};
#[derive(Clone)]
pub struct MenuState {
    pub id: u32,
    pub window: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    caption: String,
    checked: bool,
    enabled: bool,
    visible: bool,
    radio: bool,
    group: u32,
    shortcut: String,
    bitmaps:[Option<MenuBitmap>;3],
}
fn state(rt: &Rt, h: ObjectHandle) -> Result<&MenuState> {
    rt.host()
        .menus
        .get(&h.0)
        .ok_or_else(|| TjsError::runtime("MenuItem is not constructed"))
}
fn state_mut(rt: &mut Rt, h: ObjectHandle) -> Result<&mut MenuState> {
    rt.host_mut().menus_revision += 1;
    rt.host_mut()
        .menus
        .get_mut(&h.0)
        .ok_or_else(|| TjsError::runtime("MenuItem is not constructed"))
}
fn make(rt: &mut Rt, h: ObjectHandle, window: usize, caption: String) -> Result<()> {
    if rt.host().menus.contains_key(&h.0) {
        return Ok(());
    }
    if !rt.host().windows.contains_key(&window) {
        return Err(TjsError::runtime("MenuItem owner is not an engine Window"));
    }
    let id = (1..=1024)
        .find(|id| !rt.host().menus.values().any(|m| m.id == *id))
        .ok_or_else(|| TjsError::runtime("native menu limit"))?;
    rt.host_mut().menus_revision += 1;
    rt.host_mut().menus.insert(
        h.0,
        MenuState {
            id,
            window,
            parent: None,
            children: vec![],
            caption,
            checked: false,
            enabled: true,
            visible: true,
            radio: false,
            group: 0,
            shortcut: String::new(),
            bitmaps:Default::default(),
        },
    );
    rt.set_object_member(h,"owner",Variant::Object(ObjectHandle(window)));
    let children = rt.alloc_array_object(vec![]);
    rt.set_object_member(h, "__crysirror_menu_children", Variant::Object(children));
    rt.set_object_member(
        h,
        "__crysirror_menu_window",
        Variant::Object(ObjectHandle(window)),
    );
    Ok(())
}
pub fn root(rt: &mut Rt, window: ObjectHandle) -> Result<ObjectHandle> {
    let class = rt
        .global_member("MenuItem")
        .object_handle()
        .ok_or_else(|| TjsError::runtime("MenuItem class unavailable"))?;
    let h = rt.alloc_ordinary_object();
    rt.set_object_super_class(h, class);
    rt.add_object_class_info(h, "MenuItem");
    make(rt, h, window.0, String::new())?;
    rt.set_object_member(window, "__crysirror_menu_root", Variant::Object(h));
    Ok(h)
}
fn children_array(rt: &Rt, h: ObjectHandle) -> Result<ObjectHandle> {
    rt.object_member(h, "__crysirror_menu_children")
        .object_handle()
        .ok_or_else(|| TjsError::runtime("menu children missing"))
}
fn detach(rt: &mut Rt, child: ObjectHandle) -> Result<()> {
    let parent = state(rt, child)?.parent;
    if let Some(parent) = parent {
        state_mut(rt, ObjectHandle(parent))?
            .children
            .retain(|c| *c != child.0);
        let array = children_array(rt, ObjectHandle(parent))?;
        rt.array_remove_value(array, &Variant::Object(child));
    }
    state_mut(rt, child)?.parent = None;
    Ok(())
}
fn attach(rt: &mut Rt, parent: ObjectHandle, child: ObjectHandle, index: usize) -> Result<()> {
    let window = state(rt, parent)?.window;
    if state(rt, child)?.window != window {
        return Err(TjsError::runtime("menu items belong to different windows"));
    }
    let mut ancestor = Some(parent.0);
    let mut depth = 0;
    while let Some(h) = ancestor {
        if h == child.0 {
            return Err(TjsError::runtime("menu parent cycle"));
        }
        ancestor = state(rt, ObjectHandle(h))?.parent;
        depth += 1;
        if depth > 16 {
            return Err(TjsError::runtime("menu nesting limit"));
        }
    }
    detach(rt, child)?;
    let index = index.min(state(rt, parent)?.children.len());
    state_mut(rt, parent)?.children.insert(index, child.0);
    state_mut(rt, child)?.parent = Some(parent.0);
    let array = children_array(rt, parent)?;
    rt.array_insert(array, index, Variant::Object(child));
    Ok(())
}
fn checked(rt: &mut Rt, h: ObjectHandle, value: bool) -> Result<()> {
    let siblings = state(rt, h)?
        .parent
        .and_then(|p| rt.host().menus.get(&p))
        .map(|m| m.children.clone())
        .unwrap_or(vec![h.0]);
    let mut items = siblings
        .iter()
        .map(|id| item(rt.host(), *id, 0))
        .collect::<Result<Vec<_>>>()?;
    MenuItemSpec::set_checked(&mut items, state(rt, h)?.id, value);
    fn apply(host: &mut KrkrHost, items: &[MenuItemSpec]) {
        for item in items {
            if let Some(m) = host.menus.values_mut().find(|m| m.id == item.id) {
                m.checked = item.checked;
            }
            apply(host, &item.children);
        }
    }
    apply(rt.host_mut(), &items);
    rt.host_mut().menus_revision += 1;
    Ok(())
}
fn label(caption: &str) -> String {
    // Drop "(&X)" accelerator suffixes (X alphanumeric ASCII) in one pass.
    let chars: Vec<char> = caption.chars().collect();
    let mut caption = String::with_capacity(caption.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '(' && chars.get(i + 1) == Some(&'&') && chars.get(i + 2).is_some_and(char::is_ascii_alphanumeric) && chars.get(i + 3) == Some(&')') {
            i += 4;
            continue;
        }
        caption.push(chars[i]);
        i += 1;
    }
    let mut out = String::new();
    let mut chars = caption.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn control_bitmap(rt:&mut Rt,value:&Variant)->Result<Option<MenuBitmap>>{
    use crysirror_core::image_processing::ImageInput;
    let image = if let Some(layer) = value.object_handle() {
        let input = crate::image_api::input(rt, layer)?;
        let bitmap = match input {
            ImageInput::Asset { path, .. } => MenuBitmap::Asset(path),
            ImageInput::Solid { size, color } => MenuBitmap::sample(size, |_| Ok(color))
                .map_err(|e| TjsError::runtime(e.to_string()))?,
            ImageInput::Resource(r) => MenuBitmap::sample(r.size(), |point| {
                r.pixel_at(point)
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?
                    .ok_or_else(|| anyhow::anyhow!("missing menu pixel"))
            })
            .map_err(|e| TjsError::runtime(e.to_string()))?,
            _ => return Err(unsupported("menu bitmap", "a resident Layer or asset")),
        };
        Some(bitmap)
    } else {
        None
    };
    Ok(image)
}

pub(crate) fn set_bitmap(rt: &mut Rt, h: ObjectHandle, name: &str, value: &Variant) -> Result<()> {
    let image=control_bitmap(rt,value)?;
    if rt.host().menus.contains_key(&h.0) {
        let slot = match name {
            "bmpChecked" => 1,
            "bmpUnchecked" => 2,
            _ => 0,
        };
        state_mut(rt, h)?.bitmaps[slot] = image;
    }
    Ok(())
}

fn item(host: &KrkrHost, h: usize, depth: u8) -> Result<MenuItemSpec> {
    if depth > 16 {
        return Err(TjsError::runtime("menu nesting limit"));
    }
    let m = host
        .menus
        .get(&h)
        .ok_or_else(|| TjsError::runtime("menu reference invalidated"))?;
    Ok(MenuItemSpec {
        id: m.id,
        label: label(&m.caption),
        bitmap:m.bitmaps[if m.checked {1}else{2}].as_ref().or(m.bitmaps[0].as_ref()).cloned(),
        visible: m.visible,
        enabled: m.enabled,
        checked: m.checked,
        radio: m.radio,
        group: m.group,
        separator: m.caption == "-",
        shortcut: m.shortcut.clone(),
        children: m
            .children
            .iter()
            .map(|h| item(host, *h, depth + 1))
            .collect::<Result<_>>()?,
    })
}
fn spec(host: &KrkrHost, root: usize, context: bool) -> Result<MenuSpec> {
    let m = host
        .menus
        .get(&root)
        .ok_or_else(|| TjsError::runtime("menu root missing"))?;
    Ok(MenuSpec {
        id: m.id + if context { 32768 } else { 0 },
        rect:host.windows.get(&m.window).filter(|w|!w.output).map_or([0.,0.,host.canvas[0] as f32,24.],|w|[w.origin[0] as f32,w.origin[1] as f32,w.inner[0] as f32,24.]),
        font: host.font.clone(),
        text_size: 18,
        cell_width: 100.,
        popup_width: 260.,
        row_height: 24.,
        visible: m.visible && host.windows.get(&m.window).is_some_and(|w| w.presented()),
        context,
        items: m
            .children
            .iter()
            .map(|h| item(host, *h, 0))
            .collect::<Result<_>>()?,
    })
}
pub fn sync(host: &mut KrkrHost) -> Result<()> {
    let windows: Vec<(usize, bool)> = host
        .windows
        .iter()
        .filter(|(_, w)| w.menu.is_some() && (w.output || w.presented()))
        .map(|(id, w)| (*id, w.presented()))
        .collect();
    let key = (host.menus_revision, windows, host.canvas);
    if host.menus_synced.as_ref() == Some(&key) {
        return Ok(());
    }
    host.menus_synced = Some(key);
    let specs = host
        .windows
        .values()
        // Invisible Window-derived controller objects retain native menu data
        // but do not allocate menu bars on the single presenting host.
        .filter(|w| w.output || w.presented() && w.menu.and_then(|h|host.menus.get(&h)).is_some_and(|m|!m.children.is_empty()))
        .filter_map(|w| w.menu)
        .map(|root| spec(host, root, false))
        .collect::<Result<Vec<_>>>();
    let mut specs = specs?;
    if !host.modal_windows.is_empty(){for menu in &mut specs {for item in &mut menu.items {item.enabled=false;}}}
    let value = json!(specs);
    if host.menus_last.as_ref() != Some(&value) {
        let old = host
            .menus_last
            .as_ref()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for old in old {
            if !specs.iter().any(|s| old["id"] == s.id) {
                host.ui_op(json!({"op":"remove_menu","id":old["id"]}));
            }
        }
        for spec in &specs {
            host.ui_op(json!({"op":"set_menu","menu":spec}));
        }
        host.menus_last = Some(value);
    }
    Ok(())
}
pub fn dispatch(rt: &mut Rt, bytes: &[u8]) -> Result<()> {
    let events: Vec<crysirror_scene::ui::UiEvent> =
        serde_json::from_slice(bytes).map_err(|e| TjsError::runtime(e.to_string()))?;
    rt.host_mut().pending_menu_events.extend(events);
    if !rt.host().modal_windows.is_empty(){return Ok(());}
    while let Some(event)=rt.host_mut().pending_menu_events.pop_front() {
        let h = rt
            .host()
            .menus
            .iter()
            .find(|(_, m)| m.id == event.widget.id)
            .map(|(h, _)| ObjectHandle(*h));
        if let Some(h) = h {
            checked(rt, h, event.value > 0.5)?;
            rt.call_object_method(h, "onClick", vec![])?;
            if rt.is_suspended(){break;}
        }
    }
    Ok(())
}
pub fn install(rt: &mut Rt) {
    let class = native_class(rt, "MenuItem", |rt, this, args| {
        let h = this_of(rt, this, "MenuItem")?;
        // The VM invokes native bases without arguments before script subclass initialization.
        if args.is_empty() {
            return Ok(Variant::Void);
        }
        let owner = args
            .first()
            .and_then(Variant::object_handle)
            .ok_or_else(|| TjsError::runtime("MenuItem owner required"))?;
        let owner = rt.bound_this(owner).unwrap_or(owner);
        make(
            rt,
            h,
            owner.0,
            args.get(1)
                .map(Variant::to_tjs_string)
                .transpose()?
                .unwrap_or_default(),
        )?;
        Ok(Variant::Void)
    });
    methods(
        rt,
        class,
        &[
            ("finalize", |_, _, _| Ok(Variant::Void)), // Native base finalizer is explicitly empty.
            ("onClick", |_, _, _| Ok(Variant::Void)), // Default event handler; script subclasses override it.
            ("click", |rt, this, _| {
                let h = this_of(rt, this, "MenuItem.click")?;
                if state(rt, h)?.enabled {
                    rt.call_object_method(h, "onClick", vec![])?;
                }
                Ok(Variant::Void)
            }),
            ("add", |rt, this, args| {
                let h = this_of(rt, this, "MenuItem.add")?;
                let child = args
                    .first()
                    .and_then(Variant::object_handle)
                    .ok_or_else(|| TjsError::runtime("MenuItem.add child required"))?;
                let child = rt.bound_this(child).unwrap_or(child);
                attach(rt, h, child, usize::MAX)?;
                Ok(Variant::Object(child))
            }),
            ("insert", |rt, this, args| {
                let h = this_of(rt, this, "MenuItem.insert")?;
                let child = args
                    .first()
                    .and_then(Variant::object_handle)
                    .ok_or_else(|| TjsError::runtime("MenuItem.insert child required"))?;
                let child = rt.bound_this(child).unwrap_or(child);
                let index = need_int(&args, 1, "MenuItem.insert")?.max(0) as usize;
                attach(rt, h, child, index)?;
                Ok(Variant::Object(child))
            }),
            ("remove", |rt, this, args| {
                let parent = this_of(rt, this, "MenuItem.remove")?;
                let child = args
                    .first()
                    .and_then(Variant::object_handle)
                    .ok_or_else(|| TjsError::runtime("MenuItem.remove child required"))?;
                let child = rt.bound_this(child).unwrap_or(child);
                if state(rt, child)?.parent != Some(parent.0) {
                    return Err(TjsError::runtime(
                        "MenuItem.remove child belongs to another parent",
                    ));
                }
                detach(rt, child)?;
                Ok(Variant::Void)
            }),
            ("clear", |rt, this, _| {
                let h = this_of(rt, this, "MenuItem.clear")?;
                for child in state(rt, h)?.children.clone() {
                    detach(rt, ObjectHandle(child))?;
                }
                Ok(Variant::Void)
            }),
            ("popup", |rt, t, a| popup(rt, t, a, false)),
        ],
    );
    properties(
        rt,
        class,
        &[
            (
                "caption",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.caption")?;
                    Ok(Variant::String(state(rt, h)?.caption.clone()))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.caption")?;
                    let caption = v.to_tjs_string()?;
                    if caption.len() > 4096 || caption.contains(['\0', '\n', '\r']) {
                        return Err(TjsError::runtime("menu caption limit"));
                    }
                    state_mut(rt, h)?.caption = caption;
                    Ok(())
                },
            ),
            (
                "checked",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.checked")?;
                    Ok(Variant::Integer(state(rt, h)?.checked as i64))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.checked")?;
                    checked(rt, h, v.is_truthy())
                },
            ),
            (
                "visible",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.visible")?;
                    Ok(Variant::Integer(state(rt, h)?.visible as i64))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.visible")?;
                    let visible = v.is_truthy();
                    if state(rt, h)?.visible != visible { state_mut(rt, h)?.visible = visible; }
                    Ok(())
                },
            ),
            (
                "enabled",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.enabled")?;
                    Ok(Variant::Integer(state(rt, h)?.enabled as i64))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.enabled")?;
                    let enabled = v.is_truthy();
                    if state(rt, h)?.enabled != enabled { state_mut(rt, h)?.enabled = enabled; }
                    Ok(())
                },
            ),
            (
                "radio",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.radio")?;
                    Ok(Variant::Integer(state(rt, h)?.radio as i64))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.radio")?;
                    state_mut(rt, h)?.radio = v.is_truthy();
                    if state(rt, h)?.checked {
                        checked(rt, h, true)?;
                    }
                    Ok(())
                },
            ),
            (
                "group",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.group")?;
                    Ok(Variant::Integer(state(rt, h)?.group as i64))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.group")?;
                    state_mut(rt, h)?.group = u32::try_from(v.to_integer()?)
                        .map_err(|_| TjsError::runtime("menu group"))?;
                    if state(rt, h)?.checked {
                        checked(rt, h, true)?;
                    }
                    Ok(())
                },
            ),
            (
                "parent",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.parent")?;
                    Ok(state(rt, h)?
                        .parent
                        .map(|h| Variant::Object(ObjectHandle(h)))
                        .unwrap_or_default())
                },
                read_only,
            ),
            (
                "children",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.children")?;
                    let array = children_array(rt, h)?;
                    let children = state(rt, h)?.children.clone();
                    rt.array_clear(array);
                    for child in children {
                        rt.array_push(array, Variant::self_bound(ObjectHandle(child)));
                    }
                    Ok(Variant::Object(array))
                },
                read_only,
            ),
            (
                "index",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.index")?;
                    let m = state(rt, h)?;
                    Ok(Variant::Integer(
                        m.parent
                            .and_then(|p| {
                                rt.host().menus[&p].children.iter().position(|c| *c == h.0)
                            })
                            .unwrap_or(0) as i64,
                    ))
                },
                |rt, this, v| {
                    let h = this_of(rt, this, "MenuItem.index")?;
                    if let Some(parent) = state(rt, h)?.parent {
                        let max = state(rt, ObjectHandle(parent))?
                            .children
                            .len()
                            .saturating_sub(1);
                        attach(
                            rt,
                            ObjectHandle(parent),
                            h,
                            (v.to_integer()?.max(0) as usize).min(max),
                        )?;
                    }
                    Ok(())
                },
            ),
            (
                "shortcut",
                |rt, this| {
                    let h = this_of(rt, this, "MenuItem.shortcut")?;
                    Ok(Variant::String(state(rt, h)?.shortcut.clone()))
                },
                |rt, this, value| {
                    let h = this_of(rt, this, "MenuItem.shortcut")?;
                    let text = value.to_tjs_string()?;
                    if text.len() > 64 {
                        return Err(TjsError::runtime("MenuItem.shortcut too long"));
                    }
                    state_mut(rt, h)?.shortcut = text;
                    Ok(())
                },
            ),
        ],
    );
}

/// Modal state owns script roots until the engine closes the scoped context tree.
pub(crate) struct Popup {
    system:Option<ObjectHandle>,
    pub(crate) roots: Vec<usize>,
    id: u32,
    flags: u32,
    extended: bool,
    choices: std::collections::BTreeMap<u32, Variant>,
}

fn bound_item(id:usize)->Variant {
    let h=ObjectHandle(id);
    Variant::Closure(crysirror_tjs2::runtime::Closure::new(h,Some(h)))
}

fn from_list(
    rt: &Rt,
    list: ObjectHandle,
    popup: &mut Popup,
    depth: u8,
) -> Result<Vec<MenuItemSpec>> {
    if depth > 16 {
        return Err(TjsError::runtime("popupEx menu depth"));
    }
    let values = rt
        .array_elements(list)
        .ok_or_else(|| TjsError::runtime("popupEx expects an array"))?;
    let mut items = Vec::new();
    for value in values {
        let Some(h) = value.object_handle() else {
            continue;
        };
        let h = rt.bound_this(h).unwrap_or(h);
        if popup.roots.len() > 1024 {
            return Err(TjsError::runtime("popupEx menu item limit"));
        }
        let id = 0x4000 + popup.roots.len() as u32;
        popup.roots.push(h.0);
        // TJS strict equality includes a closure's receiver. Preserve the
        // caller's variant, including an explicit or self-bound receiver.
        if let Variant::Closure(c)=value && let Some(t)=c.this_obj && t!=h{
            popup.roots.push(t.0)
        }
        if let Some(o)=value.object_handle().filter(|&o|o!=h){popup.roots.push(o.0)}
        popup.choices.insert(id,value.clone());
        if rt.host().menus.contains_key(&h.0) {
            let mut spec = item(rt.host(), h.0, depth)?;
            fn retain(host: &KrkrHost, popup: &mut Popup, tree: &mut MenuItemSpec) -> Result<()> {
                let handle = host
                    .menus
                    .iter()
                    .find(|(_, m)| m.id == tree.id)
                    .map(|(h, _)| *h)
                    .ok_or_else(|| TjsError::runtime("unknown popupEx item"))?;
                if popup.roots.len() > 1024 {
                    return Err(TjsError::runtime("popupEx menu item limit"));
                }
                tree.id = 0x4000 + popup.roots.len() as u32;
                popup.roots.push(handle);
                popup.choices.insert(tree.id, bound_item(handle));
                for child in &mut tree.children {
                    retain(host, popup, child)?;
                }
                Ok(())
            }
            spec.id = id;
            for child in &mut spec.children {
                retain(rt.host(), popup, child)?;
            }
            items.push(spec);
            continue;
        }
        let get = |key: &str| rt.object_member(h, key);
        let enabled = |key: &str| match get(key) {
            Variant::Void => true,
            v => v.is_truthy(),
        };
        if !enabled("visible") {
            continue;
        }
        let caption = get("caption").to_tjs_string()?;
        let group = get("group").to_integer()?.max(0) as u32;
        let children = match get("children").object_handle() {
            Some(list) => from_list(rt, list, popup, depth + 1)?,
            None => vec![],
        };
        items.push(MenuItemSpec {
            id,
            label: label(&caption),
            bitmap:None,
            enabled: enabled("enabled"),
            visible: true,
            checked: get("checked").is_truthy(),
            radio: group > 0,
            group,
            separator: caption == "-",
            shortcut: String::new(),
            children,
        });
    }
    Ok(items)
}

// WindowEx::modifySystemMenu (main.cpp:1471) rebuilds the array on
// every WM_INITMENUPOPUP. Keep TJS choices rooted until host dismissal.
// A caption click starts a host event with no suspended TJS return slot.
pub(crate) fn system_menu(
    rt: &mut Rt,
    window: ObjectHandle,
    list: Option<ObjectHandle>,
    point: [i64; 2],
) -> anyhow::Result<()> {
    if rt.host().popup.is_some() {
        return Ok(());
    }
    let Some(w) = rt.host().windows.get(&window.0) else {
        return Ok(());
    };
    let Some(root) = w.menu else { return Ok(()) };
    let mut menu = spec(rt.host(), root, true)?;
    let mut popup = Popup {
        system: Some(window),
        roots: vec![window.0],
        id: menu.id,
        flags: 0,
        extended: true,
        choices: Default::default(),
    };
    menu.items = Vec::new();
    for (id, text, enabled) in [
        (0xf120, "Restore", w.placement.mode != 0),
        (
            0xf020,
            "Minimize",
            w.placement.mode != 1 && w.placement.minimize_box,
        ),
        (
            0xf030,
            "Maximize",
            w.placement.mode != 2 && w.placement.maximize_box,
        ),
        (0xf060, "Close", true),
    ] {
        menu.items.push(MenuItemSpec {
            id,
            label: text.into(),
            bitmap: None,
            enabled,
            visible: true,
            checked: false,
            radio: false,
            group: 0,
            separator: false,
            shortcut: String::new(),
            children: vec![],
        });
    }
    if let Some(h) = list.filter(|h| rt.array_elements(*h).is_some()) {
        menu.items.extend(from_list(rt, h, &mut popup, 0)?);
    }
    menu.visible = true;
    menu.validate()?;
    let canvas = rt.host().canvas;
    let pos = [
        (point[0] as f32).clamp(0., (canvas[0] as f32 - menu.popup_width).max(0.)),
        (point[1] as f32).clamp(
            0.,
            (canvas[1] as f32 - menu.row_height * menu.items.len() as f32).max(0.),
        ),
    ];
    if crate::plugin_ports::window_ex::dispatch_message(rt, window, 0x211, 1, 0)? {
        return Ok(());
    }
    rt.host_mut().ui_op(json!({"op":"set_menu","menu":menu}));
    rt.host_mut()
        .ui_op(json!({"op":"open_menu","id":popup.id,"position":pos}));
    rt.host_mut().popup = Some(popup);
    Ok(())
}
pub(crate) fn reset_system_menu(rt: &mut Rt, h: ObjectHandle) {
    if rt
        .host()
        .popup
        .as_ref()
        .is_some_and(|p| p.system == Some(h))
    {
        let popup = rt.host_mut().popup.take().unwrap();
        rt.host_mut()
            .ui_op(json!({"op":"remove_menu","id":popup.id}));
    }
}

pub(crate) fn popup(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
    extended: bool,
) -> Result<Variant> {
    let method = if extended {
        "MenuItem.popupEx"
    } else {
        "MenuItem.popup"
    };
    let root = this_of(rt, t, method)?;
    if !extended && a.len() < 3 {
        return Err(TjsError::bad_param_count());
    }
    if !rt.host().can_suspend {
        return Err(unsupported(method, "a resumable script boundary"));
    }
    if rt.host().popup.is_some() {
        return Err(TjsError::runtime("another context menu is active"));
    }
    let mut menu = spec(rt.host(), root.0, true)?;
    let flags = crate::natives::int(&a, 0, 0)? as u32;
    let mut popup = Popup {
        system:None,
        roots: vec![root.0],
        flags,
        extended,
        id: menu.id,
        choices: Default::default(),
    };
    if extended {
        if let Some(list) = a.get(5).and_then(Variant::object_handle) {
            menu.items = from_list(rt, list, &mut popup, 0)?;
        }
    }
    if !menu
        .items
        .iter()
        .any(|item| item.visible && !item.separator)
    {
        return Err(TjsError::runtime(format!("{method}: empty popup menu")));
    }
    menu.visible = true;
    menu.validate()
        .map_err(|e| TjsError::runtime(e.to_string()))?;
    let input = rt.host().input;
    let mut pos = [input.pointer_x as f32, input.pointer_y as f32];
    let mut window = ObjectHandle(state(rt, root)?.window);
    if extended && let Some(w) = a.get(3).and_then(Variant::object_handle) {
        window = rt.bound_this(w).unwrap_or(w);
    }
    let inner = rt
        .host()
        .windows
        .get(&window.0)
        .ok_or_else(|| TjsError::runtime("popup window missing"))?
        .inner;
    let canvas = rt.host().canvas;
    let origin = ["left", "top"].map(|k| {
        if extended {
            crate::plugin_ports::window_ex::window_number(rt, window, k) as f32
        } else {
            0.
        }
    });
    let convert = |n: usize, v: f32| (v - origin[n]) * canvas[n] as f32 / inner[n].max(1) as f32;
    let extent = [
        menu.popup_width,
        menu.row_height * menu.items.iter().filter(|i| i.visible).count() as f32,
    ];
    for i in 0..2 {
        if let Some(value) = a.get(i + 1).filter(|v| !matches!(v, Variant::Void)) {
            pos[i] = convert(i, value.to_integer()? as f32);
        }
        let align = (flags >> (2 + 2 * i)) & 3;
        if align == 1 {
            pos[i] -= extent[i] / 2.;
        } else if align == 2 {
            pos[i] -= extent[i];
        }
        pos[i] = pos[i].clamp(0., (canvas[i] as f32 - extent[i]).max(0.));
    }
    if extended && let Some(rect) = a.get(4).and_then(Variant::object_handle) {
        let mut bounds = [0.; 4];
        for (i, name) in ["left", "top", "right", "bottom"].iter().enumerate() {
            bounds[i] = convert(i % 2, rt.object_member(rect, name).to_integer()? as f32);
        }
        if pos[0] < bounds[2]
            && pos[0] + extent[0] > bounds[0]
            && pos[1] < bounds[3]
            && pos[1] + extent[1] > bounds[1]
        {
            pos[1] = if bounds[3] + extent[1] <= canvas[1] as f32 {
                bounds[3]
            } else {
                (bounds[1] - extent[1]).max(0.)
            };
        }
    }
    rt.host_mut().ui_op(json!({"op":"set_menu","menu":menu}));
    rt.host_mut()
        .ui_op(json!({"op":"open_menu","id":popup.id,"position":pos}));
    rt.host_mut().popup = Some(popup);
    rt.request_suspend();
    Ok(Variant::Void)
}

pub(crate) fn poll(
    rt: &mut Rt,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
) -> anyhow::Result<bool> {
    use crysirror_core::service::EngineQuery;
    let Some(id) = rt.host().popup.as_ref().map(|p| p.id) else {
        return Ok(true);
    };
    let open: Option<bool> =
        serde_json::from_slice(&host.query_engine(client, EngineQuery::ContextMenuOpen(id))?)?;
    if open != Some(false) {
        return Ok(false);
    }
    let events: Vec<crysirror_scene::ui::UiEvent> =
        serde_json::from_slice(&host.query_engine(client, EngineQuery::MenuEvents)?)?;
    let popup = rt.host_mut().popup.take().unwrap();
    rt.host_mut().ui_op(json!({"op":"remove_menu","id":id}));
    if let Some(window) = popup.system {
        use crate::plugin_ports::window_ex::dispatch_message;
        let mut picked = None;
        for e in events {
            if e.menu_bar == Some(id) && e.widget.owner == client.0 {
                picked = Some(e.widget.id)
            } else {
                rt.host_mut().pending_menu_events.push_back(e)
            }
        }
        dispatch_message(rt, window, 0x212, 1, 0)?;
        if let Some(item) = picked
            && rt.object_valid(window)
        {
            if let Some(value) = popup.choices.get(&item) {
                // MenuItemEx assigns custom commands downwards from 0xefff.
                let command = 0xefff - i64::from(item - 0x4001);
                if !dispatch_message(rt, window, 0x112, command, 0)?
                    && crate::plugin_ports::window_ex::member_in_class_chain(
                        rt,
                        window,
                        "onExSystemMenuSelected",
                    )
                    && value.object_handle().is_some_and(|h|rt.object_valid(h))
                {
                    rt.call_object_method_during_suspend(
                        window,
                        "onExSystemMenuSelected",
                        vec![value.clone()],
                    )?;
                }
            } else if item == 0xf060 {
                if !dispatch_message(rt, window, 0x112, 0xf060, 0)?
                    && !dispatch_message(rt, window, 0x10, 0, 0)?
                {
                    rt.call_object_method_during_suspend(window, "close", vec![])?;
                }
            } else {
                crate::window_stack::system_command(rt, window, item.into(), 0)?
            }
        }
        return Ok(true);
    }
    let mut result = if popup.extended {
        Variant::Void
    } else {
        Variant::Integer(0)
    };
    for event in events {
        if event.menu_bar != Some(id) || event.widget.owner != client.0 {
            rt.host_mut().pending_menu_events.push_back(event);
            continue;
        }
        let item = event.widget.id;
        if popup.extended {
            let choice = popup.choices.get(&item).cloned().or_else(|| {
                rt.host()
                    .menus
                    .iter()
                    .find(|(_, m)| m.id == item)
                    .map(|(h, _)| bound_item(*h))
            });
            if let Some(value) = choice {
                result = value;
            }
        } else if popup.flags & 0x100 != 0 {
            result = Variant::Integer(i64::from(item));
        } else {
            result = Variant::Integer(1);
            if popup.flags & 0x80 == 0 {
                rt.host_mut().pending_menu_events.push_back(event);
            }
        }
    }
    rt.set_resume_value(result);
    Ok(true)
}
