// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! krkr2 dec49af9, src/plugins/win32. Native entry points use the calling
//! runtime's storage, display, script context and layer surface.
use crate::natives::{Rt, int, object_arg, string, this_of};
use base64::{Engine, engine::general_purpose::STANDARD};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

fn global(rt: &Rt, name: &str) -> Result<H> {
    rt.global_member(name)
        .object_handle()
        .ok_or_else(|| TjsError::runtime(format!("missing {name}")))
}
fn class(rt: &mut Rt, name: &str) -> H {
    let c = rt.alloc_ordinary_object();
    rt.add_object_class_info(c, name);
    rt.set_global_member(name, V::Object(c));
    c
}
fn encoding(a: &[V]) -> Result<&'static encoding_rs::Encoding> {
    match string(a, 1, "Encode")?.as_str() {
        "Shift_JIS" => Ok(encoding_rs::SHIFT_JIS),
        "UTF-8" => Ok(encoding_rs::UTF_8),
        "EUC-JP" => Ok(encoding_rs::EUC_JP),
        name => Err(TjsError::runtime(format!(
            "{name}は不明なエンコーディングです"
        ))),
    }
}

pub(crate) fn install(rt: &mut Rt, name: &str) -> Result<()> {
    match name {
        "base64.dll" => {
            let c = class(rt, "Base64");
            rt.register_object_native(c, "encode", |rt: &mut Rt, _, a: Vec<V>| {
                let file = string(&a, 0, "Base64.encode")?;
                let data = rt.read_storage_binary(&file, "")?;
                Ok(V::String(STANDARD.encode(data)))
            });
            rt.register_object_native(c, "decode", |rt: &mut Rt, _, a: Vec<V>| {
                let data = string(&a, 0, "Base64.decode")?;
                let file = string(&a, 1, "Base64.decode")?;
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|e| TjsError::runtime(e.to_string()))?;
                crate::binary_stream::commit(rt, &file, &bytes)?;
                Ok(V::String(crate::plugin_ports::scripts_ex::md5_hex(&bytes)))
            });
        }
        "encode.dll" => {
            let c = class(rt, "Encode");
            rt.register_object_native(c, "encode", |_: &mut Rt, _, a: Vec<V>| {
                let enc = encoding(&a)?;
                let Some(V::String(s)) = a.first() else {
                    return Err(TjsError::invalid_param());
                };
                let (data, _, bad) = enc.encode(s);
                if bad {
                    return Err(TjsError::runtime("unrepresentable input to Encode.encode"));
                }
                Ok(V::Octet(data.into_owned()))
            });
            rt.register_object_native(c, "decode", |_: &mut Rt, _, a: Vec<V>| {
                let enc = encoding(&a)?;
                let Some(V::Octet(data)) = a.first() else {
                    return Err(TjsError::invalid_param());
                };
                let (s, _) = enc.decode_without_bom_handling(data);
                Ok(V::String(s.into_owned()))
            });
        }
        "qrcode.dll" => {
            let layer = global(rt, "Layer")?;
            rt.register_object_native(layer, "drawQRCode", |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, "drawQRCode")?;
                let text = string(&a, 0, "drawQRCode")?;
                let (bytes, _, bad) = encoding_rs::SHIFT_JIS.encode(&text);
                if !bad
                    && let Some((side, rgba)) = crysirror_image::qrcode::qr_shift_jis(
                        &bytes,
                        int(&a, 1, 0)?,
                        int(&a, 2, 0)?,
                        int(&a, 3, 1)? != 0,
                        int(&a, 4, -1)?,
                    )
                {
                    crate::psbfile_plugin::defer_rgba(rt, h, [side, side], rgba)?;
                    return Ok(V::Void);
                }
                Ok(V::String(
                    "データが存在しないか、容量をオーバーしています".into(),
                ))
            });
        }
        "imgsav.dll" | "imagesaver.dll" => {
            rt.register_global_native("saveLayerImage", |rt: &mut Rt, _, a: Vec<V>| {
                if string(&a, 2, "saveLayerImage")? != "bmp" {
                    return Err(TjsError::runtime("Not supported format."));
                }
                crate::image_api::save_layer_image(
                    rt,
                    a.first().and_then(object_arg),
                    a[1..3].to_vec(),
                )
            });
        }
        "registory.dll" | "registry.dll" => {
            crate::system_ex::install_registry(rt, global(rt, "System")?)
        }
        "getabout.dll" => {
            rt.register_object_native(
                global(rt, "System")?,
                "getAboutString",
                crate::plugin_ports::window_ex::system_get_about_string,
            );
        }
        "adjustmoni.dll" => {
            rt.register_global_native("AdjustMoni", adjust_monitor);
        }
        "wmrdump.dll" => {
            for (name, enable) in [("wmrStartDump", true), ("wmrStopDump", false)] {
                rt.register_global_native(name, move |rt: &mut Rt, _, a: Vec<V>| {
                    let h = a
                        .first()
                        .and_then(object_arg)
                        .ok_or_else(TjsError::invalid_param)?;
                    if !rt.host().windows.contains_key(&h.0) {
                        return Err(TjsError::invalid_param());
                    }
                    rt.set_object_member(h, "__messageDump", V::Integer(enable.into()));
                    if enable {
                        let id = crate::messenger::id(rt, h);
                        rt.host_mut().push_log(format!("Window handle {id:08X}"));
                    }
                    Ok(V::Void)
                });
            }
        }
        "tasktray.dll" => tray(rt, global(rt, "Window")?),
        "htmlhelp.dll" => {
            let c = class(rt, "HtmlHelp");
            rt.register_object_native(c, "displayTopic", topic);
        }
        "wsh.dll" => {
            let scripts = global(rt, "Scripts")?;
            // wsh/main.cpp WindowsScriptHost::addProgId/getProgId.
            // An alias selects a local engine, never a process-wide COM server.
            rt.register_object_native(scripts, "addProgId", |rt: &mut Rt, _, a: Vec<V>| {
                let ext = string(&a, 0, "addProgId")?.to_lowercase();
                let prog = string(&a, 1, "addProgId")?;
                let map = &mut rt.host_mut().scripts.wsh_extensions;
                if ext.is_empty()
                    || ext.len() > 256
                    || prog.len() > 256
                    || (map.len() >= 1024 && !map.contains_key(&ext))
                {
                    return Err(TjsError::invalid_param());
                }
                map.insert(ext, prog);
                Ok(V::Void)
            });
            for (method, target, storage) in [
                ("execWSH", "execJS", false),
                ("execStorageWSH", "execStorageJS", true),
            ] {
                rt.register_object_native(scripts, method, move |rt: &mut Rt, _, a: Vec<V>| {
                    let source = string(&a, 0, method)?;
                    let language = if storage && matches!(a.get(1), None | Some(V::Void)) {
                        source.rsplit_once('.').map_or("", |(_, s)| s).to_owned()
                    } else {
                        string(&a, 1, method)?
                    };
                    let language = rt
                        .host()
                        .scripts
                        .wsh_extensions
                        .get(&language.to_lowercase())
                        .cloned()
                        .unwrap_or(language);
                    let lang = language.to_ascii_lowercase();
                    let run: Option<fn(&mut Rt, &str) -> Result<V>> = match lang.as_str() {
                        "vbs" | "vbscript" | "{b54f3741-5b07-11cf-a4b0-00aa004a55e8}" =>
                            Some(crate::script_plugins::vbs::run),
                        "rb" | "rbs" | "rubyscript" => Some(crate::script_plugins::ruby::run),
                        "pl" | "pls" | "perlscript" => Some(crate::script_plugins::perl::run),
                        "js" | "jscript" | "javascript" | "{f414c260-6ac0-11cf-b6d1-00aa00bbbb58}" => None,
                        _ => return Err(TjsError::runtime(format!("unsupported WSH language {language}"))),
                    };
                    if let Some(run) = run {
                        let code = if storage { rt.read_storage_text(&source, "")? } else { source };
                        return run(rt, &code);
                    }
                    crate::script_plugins::wsh_js(rt)?;
                    rt.call_object_method(scripts, target, vec![V::String(source)])
                });
            }
        }
        _ => return Err(TjsError::invalid_param()),
    }
    Ok(())
}

fn adjust_monitor(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    let options = a
        .first()
        .and_then(object_arg)
        .ok_or_else(TjsError::invalid_param)?;
    let [width, height] = rt.host().display_rects().0;
    let field = |name: &str| rt.object_member(options, name);
    let dest = if let Some(h) = field("window2").object_handle() {
        let w = rt
            .host()
            .windows
            .get(&h.0)
            .ok_or_else(TjsError::invalid_param)?;
        Some((w.origin, w.inner))
    } else if !matches!(field("left2"), V::Void) {
        let x = field("left2").to_integer()?;
        let y = field("top2").to_integer()?;
        let size = if matches!(field("right2"), V::Void) {
            [
                field("width2").to_integer()?,
                field("height2").to_integer()?,
            ]
        } else {
            [
                field("right2").to_integer()?.saturating_sub(x),
                field("bottom2").to_integer()?.saturating_sub(y),
            ]
        };
        Some(([x, y], size))
    } else {
        None
    };
    let out = rt.alloc_array_object(vec![]);
    if let Some(([x, y], [w, h])) = dest {
        let fit = |pos: i64, size: i64, max: i64| {
            if pos.saturating_add(size) > max {
                max.saturating_sub(size)
            } else {
                pos.max(0)
            }
        };
        rt.set_object_member(out, "x", V::Integer(fit(x, w, width)));
        rt.set_object_member(out, "y", V::Integer(fit(y, h, height)));
    } else {
        for (name, value) in [
            ("left", 0),
            ("top", 0),
            ("right", width),
            ("bottom", height),
        ] {
            rt.set_object_member(out, name, V::Integer(value));
        }
    }
    Ok(V::Object(out))
}

pub(crate) fn trace(rt: &mut Rt, h: H, msg: i64, w: i64, l: i64) {
    if rt.object_member(h, "__messageDump").is_truthy() {
        rt.host_mut().push_log(format!(
            "Message: msg={:08X}, WParam={:08X}, LParam={:08X}",
            msg as u32, w as u32, l as u32
        ));
    }
}

// tasktray/main.cpp registers WM_APP + 2591. Notifications use the existing
// host tooltip and share its lifetime and client-space hit rectangle.
pub(crate) struct TrayPopup {
    pub(crate) owner: H,
    bounds: [f32; 4],
    expires: u64,
    pressed: Option<i64>,
    last_click: Option<(i64, u64)>,
}
fn tray_event(mouse: i64) -> Option<(&'static str, i64)> {
    if !(0x201..=0x209).contains(&mouse) {
        return None;
    }
    let event = [
        "onTasktrayMouseDown",
        "onTasktrayMouseUp",
        "onTasktrayDoubleClick",
    ];
    Some((event[((mouse - 0x201) % 3) as usize], (mouse - 0x201) / 3))
}
pub(crate) fn tray_message(rt: &mut Rt, h: H, msg: i64, l: i64) -> Result<bool> {
    use crysirror_core::service::buttons;
    if msg != 0x8000 + 2591 || !rt.object_member(h, "__trayEnabled").is_truthy() {
        return Ok(false);
    }
    let Some((event, button)) = tray_event(l) else {
        return Ok(false);
    };
    if !rt.has_object_member(h, event) {
        return Ok(false);
    }
    let input = &rt.host().input;
    let bits = input.buttons_down | input.buttons_pressed;
    let shift = i64::from(bits & buttons::SHIFT != 0)
        | (i64::from(bits & buttons::ALT != 0) << 1)
        | (i64::from(bits & buttons::CTRL != 0) << 2);
    let args = [
        input.pointer_x as i64,
        input.pointer_y as i64,
        button,
        shift,
    ]
    .map(V::Integer)
    .to_vec();
    rt.call_object_method(h, event, args)?;
    Ok(true)
}
pub(crate) fn tray_pointer(
    rt: &mut Rt,
    h: H,
    mouse: i64,
    x: i64,
    y: i64,
) -> Option<(&'static str, i64)> {
    let (mut event, button) = tray_event(mouse)?;
    let now = rt.host().now;
    let tip = rt.host_mut().tray_popup.as_mut()?;
    if tip.owner != h {
        return None;
    }
    let [x0, y0, x1, y1] = tip.bounds;
    if mouse == 0x202 || mouse == 0x205 || mouse == 0x208 {
        if tip.pressed != Some(button) {
            return None;
        }
        tip.pressed = None;
        tip.last_click = Some((button, now));
    } else {
        if now >= tip.expires || !(x0..x1).contains(&(x as f32)) || !(y0..y1).contains(&(y as f32))
        {
            return None;
        }
        tip.pressed = Some(button);
        if tip
            .last_click
            .take()
            .is_some_and(|(b, at)| b == button && now.saturating_sub(at) <= 500)
        {
            event = "onTasktrayDoubleClick";
        }
    }
    Some((event, button))
}

fn tray(rt: &mut Rt, window: H) {
    for (name, key, hint) in [
        ("tasktrayEnable", "__trayEnabled", false),
        ("tasktrayHint", "__trayHint", true),
    ] {
        rt.register_object_native_property(
            window,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                Ok(match rt.object_member(h, key) {
                    V::Void if hint => V::String(String::new()),
                    V::Void => V::Integer(0),
                    v => v,
                })
            },
            move |rt, t, v| {
                let h = this_of(rt, t, name)?;
                let v = if hint {
                    V::String(v.to_tjs_string()?)
                } else {
                    V::Integer(v.is_truthy().into())
                };
                if !hint
                    && !v.is_truthy()
                    && rt.host().tray_popup.as_ref().is_some_and(|p| p.owner == h)
                {
                    rt.host_mut().tray_popup = None;
                    rt.host_mut()
                        .ui_op(serde_json::json!({"op":"hide_tooltip","id":u32::MAX}));
                }
                rt.set_object_member(h, key, v);
                Ok(())
            },
        );
    }
    rt.register_object_native(window, "popupTasktrayInfo", popup);
}

fn popup(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    use serde_json::json;
    let h = this_of(rt, t, "popupTasktrayInfo")?;
    if a.len() < 4 {
        return Err(TjsError::bad_param_count());
    }
    if !rt.object_member(h, "__trayEnabled").is_truthy() {
        return Ok(V::Void);
    }
    let mut title = string(&a, 1, "popupTasktrayInfo")?;
    if title.is_empty() {
        title = rt.object_member(h, "__trayHint").to_tjs_string()?;
    }
    let msg = string(&a, 2, "popupTasktrayInfo")?;
    let body = format!("{title} {msg}");
    let text = body
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(1024)
        .collect::<String>();
    if text.is_empty() {
        return Ok(V::Void);
    }
    let host = rt.host_mut();
    let Some(extent) = host
        .text_measurement
        .as_ref()
        .and_then(|m| m.measure_simple(&host.font, 16.0, &text).ok())
    else {
        host.push_log(format!("[tasktray] {text}"));
        return Ok(V::Void);
    };
    let id = u32::MAX;
    let pos = [host.input.pointer_x as f32, host.input.pointer_y as f32];
    let icon = int(&a, 0, 0)?;
    let border = match icon {
        2 => [220, 152, 32, 255],
        3 => [205, 60, 60, 255],
        _ => [80, 140, 215, 255],
    };
    let duration = int(&a, 3, 5000)?.clamp(1, 60000);
    let [cw, ch] = host.canvas.map(|x| x as f32);
    let width = (extent.advance.max(1.) + 14.).min(cw);
    let height = (extent.line_height.max(1.) + 10.).min(ch);
    let x = (pos[0] + 12.).clamp(0., cw - width);
    let y = (pos[1] + 20.).clamp(0., ch - height);
    host.tray_popup = Some(TrayPopup {
        owner: h,
        bounds: [x, y, x + width, y + height],
        expires: host.now.saturating_add(duration as u64),
        pressed: None,
        last_click: None,
    });
    host.ui_op(json!({"op":"put_tooltip","tooltip":{"id":id,"text":text,"font":host.font,"delay_ms":0,"lifetime_ms":duration,"border":border}}));
    host.ui_op(json!({"op":"show_tooltip","id":id,"position":pos}));
    Ok(V::Void)
}

fn topic_bytes(bytes: Vec<u8>, path: &str) -> anyhow::Result<Vec<u8>> {
    use std::io::{Cursor, Read};
    const LIMIT: usize = 2 * 1024 * 1024;
    let data = if bytes.starts_with(b"ITSF") {
        let archive = chm_rs::Chm::from_source(Cursor::new(bytes))?;
        let key = if path.is_empty() {
            archive
                .metadata()?
                .default_topic
                .unwrap_or_else(|| b"/index.htm".to_vec())
        } else {
            format!("/{}", path.trim_start_matches('/')).into_bytes()
        };
        let entry = archive
            .entry(&key)
            .ok_or_else(|| anyhow::anyhow!("CHM topic not found"))?;
        let mut data = Vec::new();
        archive
            .open_entry(&entry)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?;
        data
    } else {
        bytes
    };
    anyhow::ensure!(data.len() <= LIMIT, "help topic too large");
    Ok(data)
}

fn topic(rt: &mut Rt, _: Option<H>, a: Vec<V>) -> Result<V> {
    use crysirror_html::dom::{Dom, Kind};
    use crysirror_scene::ui::dialog::{DialogButton, DialogSpec};
    let target = string(&a, 0, "HtmlHelp.displayTopic")?.replace('\\', "/");
    let path = target.split('#').next().unwrap_or("");
    let (name, topic) = path.split_once("::").unwrap_or((path, ""));
    let bytes = rt.read_storage_binary(name, "")?;
    let data = topic_bytes(bytes, topic).map_err(|e| TjsError::runtime(e.to_string()))?;
    let html = crate::storage::decode_text(&data).map_err(|e| TjsError::runtime(e.to_string()))?;
    let mut dom = Dom::new();
    let root = dom.root;
    // Parse static content only. Help scripts and external resources are inert.
    crysirror_html::parse::append(&mut dom, root, &html);
    let mut message = String::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = dom.get(id) else { continue };
        match &node.kind {
            Kind::Text { text, .. } => message.push_str(text),
            Kind::Br | Kind::Div if !message.ends_with('\n') => message.push('\n'),
            _ => {}
        }
        stack.extend(node.children.iter().rev());
    }
    if rt
        .host()
        .text_measurement
        .as_ref()
        .is_none_or(|m| m.measure_simple(&rt.host().font, 18.0, "OK").is_err())
    {
        rt.host_mut()
            .push_log(format!("[HtmlHelp] {}", message.trim()));
        return Ok(V::Void);
    }
    let dialog = DialogSpec {
        id: 0,
        title: name.rsplit('/').next().unwrap_or("").to_owned(),
        message: message.trim().to_owned(),
        buttons: vec![DialogButton {
            id: 1,
            label: "OK".into(),
        }],
        default: 1,
        cancel: Some(1),
        font: rt.host().font.clone(),
        text_size: 18,
    };
    crate::message_dialog::open(rt, "HtmlHelp.displayTopic", dialog)
}
