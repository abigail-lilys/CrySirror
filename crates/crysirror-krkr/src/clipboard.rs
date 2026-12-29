// SPDX-License-Identifier: MPL-2.0
//! krkrz fd5c4baa ClipboardIntf.cpp, clipboardEx dd20fc87 main.cpp,
//! clipboardExFixAsText 6b049926. The presenter handles public formats.
//! Private TJS values never execute clipboard text or cross client boundaries.
use crate::natives::{Rt, object_arg, this_of};
use crysirror_core::{
    image_processing::{ImageInput, RgbaImage},
    service::{
        DesktopRequest as Request, DesktopRequestJob, DesktopRequestState, DesktopResponse,
        HostServices,
    },
    state::ClientId,
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use std::sync::Arc;
#[derive(Default)]
struct Contents {
    text: Option<String>,
    image: Option<([u32; 2], Arc<[u8]>)>,
    tjs: Option<Vec<u8>>,
}
#[derive(Default)]
pub(crate) struct State {
    contents: Contents,
    pending: Option<Request>,
    job: Option<Box<dyn DesktopRequestJob>>,
    local: bool,
    read_ready: bool,
    pub changed: bool,
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn publish(rt: &mut Rt, data: Contents) -> Result<()> {
    let request = if let Some(text) = &data.text {
        Request::ClipboardWrite { text: text.clone() }
    } else if let Some((size, rgba)) = &data.image {
        Request::ClipboardImage {
            size: *size,
            rgba: rgba.clone(),
        }
    } else {
        Request::ClipboardClear
    };
    request.validate().map_err(err)?;
    let can_suspend = rt.host().can_suspend;
    let c = &mut rt.host_mut().clipboard;
    c.contents = data;
    c.changed = true;
    c.read_ready = false;
    if !c.local {
        c.pending = Some(request);
        if can_suspend {
            rt.request_suspend();
        }
    }
    Ok(())
}
fn text(rt: &mut Rt) -> Result<V> {
    let can_suspend = rt.host().can_suspend;
    let c = &mut rt.host_mut().clipboard;
    if !c.local
        && can_suspend
        && !std::mem::take(&mut c.read_ready)
        && c.pending.is_none()
        && c.job.is_none()
    {
        c.pending = Some(Request::ClipboardRead);
        return Err(TjsError::resource_pending("Clipboard.asText"));
    }
    Ok(c.contents.text.clone().map_or(V::Void, V::String))
}
pub(crate) fn poll(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<bool> {
    let c = &mut rt.host_mut().clipboard;
    if c.job.is_none()
        && let Some(req) = c.pending.take()
    {
        match host.begin_desktop_request(client, req) {
            Ok(j) => c.job = Some(j),
            Err(crysirror_core::Error::Unsupported(_)) => {
                c.local = true;
                rt.host_mut()
                    .push_log("Clipboard: presenter unavailable, using client clipboard".into());
                return Ok(true);
            }
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(job) = c.job.as_mut() {
        match job.poll()? {
            DesktopRequestState::Pending => return Ok(false),
            DesktopRequestState::Ready(DesktopResponse::Text(s)) => {
                let next = (!s.is_empty()).then_some(s);
                if c.contents.text != next {
                    c.contents = Contents {
                        text: next,
                        ..Default::default()
                    };
                    c.changed = true;
                }
                c.read_ready = true;
            }
            DesktopRequestState::Ready(DesktopResponse::ClipboardWritten) => {}
            _ => anyhow::bail!("unexpected clipboard response"),
        }
        c.job = None;
    }
    Ok(c.pending.is_none())
}
fn data(rt: &Rt, v: &V) -> Result<Vec<u8>> {
    let h = object_arg(v).ok_or_else(|| err("expected TJS dictionary"))?;
    if !matches!(rt.object_member(h, "type"), V::String(_)) || !rt.has_object_member(h, "body") {
        return Err(err("TJS clipboard requires type and body"));
    }
    let encoded = rt.encode_tjs_ns0_body(&V::Object(h), 0, false)?;
    if encoded.len() > 1 << 20 {
        return Err(err("TJS clipboard budget"));
    }
    Ok(encoded)
}
fn picture(rt: &mut Rt, v: &V) -> Result<([u32; 2], Arc<[u8]>)> {
    let layer = object_arg(v).ok_or_else(|| err("expected Layer"))?;
    crate::province_ex::pixels(rt, layer, "Clipboard")
}
pub(crate) fn install(rt: &mut Rt) {
    let h = rt.alloc_ordinary_object();
    rt.set_global_member("Clipboard", V::Object(h));
    rt.register_object_native_property(
        h,
        "asText",
        |rt, _| text(rt),
        |rt, _, v| {
            publish(
                rt,
                Contents {
                    text: Some(v.to_tjs_string()?),
                    ..Default::default()
                },
            )
        },
    );
    rt.register_object_native(h, "hasFormat", |rt: &mut Rt, _, a: Vec<V>| {
        let f = a
            .first()
            .ok_or_else(TjsError::bad_param_count)?
            .to_integer()?;
        let has = match f {
            1 => !matches!(text(rt)?, V::Void),
            2 => rt.host().clipboard.contents.image.is_some(),
            3 => rt.host().clipboard.contents.tjs.is_some(),
            _ => false,
        };
        Ok(V::Integer(has.into()))
    });
}
pub(crate) fn extend(rt: &mut Rt) -> Result<()> {
    let h = rt
        .global_member("Clipboard")
        .object_handle()
        .ok_or_else(|| err("Clipboard missing"))?;
    rt.set_global_member("cbfBitmap", V::Integer(2));
    rt.set_global_member("cbfTJS", V::Integer(3));
    rt.register_object_native_property(
        h,
        "asTJS",
        |rt, _| {
            let Some(b) = rt.host().clipboard.contents.tjs.clone() else {
                return Ok(V::Void);
            };
            rt.decode_tjs_ns0_body(&b, 0, false)
        },
        |rt, _, v| {
            let b = data(rt, &v)?;
            publish(
                rt,
                Contents {
                    tjs: Some(b),
                    ..Default::default()
                },
            )
        },
    );
    rt.register_object_native(h, "setMultipleData", |rt: &mut Rt, _, a: Vec<V>| {
        let d = a
            .first()
            .and_then(object_arg)
            .ok_or_else(TjsError::bad_param_count)?;
        let mut c = Contents::default();
        if rt.has_object_member(d, "text") {
            c.text = Some(rt.object_member(d, "text").to_tjs_string()?);
        }
        if rt.has_object_member(d, "tjs") {
            c.tjs = Some(data(rt, &rt.object_member(d, "tjs"))?);
        }
        for key in ["layer", "bitmap"] {
            if rt.has_object_member(d, key) {
                c.image = Some(picture(rt, &rt.object_member(d, key))?);
                break;
            }
        }
        if c.text.is_none() && c.image.is_none() && c.tjs.is_none() {
            return Err(err("no supported clipboard format"));
        }
        publish(rt, c)?;
        Ok(V::Void)
    });
    rt.register_object_native(h, "setAsBitmap", |rt: &mut Rt, _, a: Vec<V>| {
        let image = picture(rt, a.first().ok_or_else(TjsError::bad_param_count)?)?;
        publish(
            rt,
            Contents {
                image: Some(image),
                ..Default::default()
            },
        )?;
        Ok(V::Void)
    });
    rt.register_object_native(h, "getAsBitmap", |rt: &mut Rt, _, a: Vec<V>| {
        let layer = a
            .first()
            .and_then(object_arg)
            .ok_or_else(TjsError::bad_param_count)?;
        let Some((size, rgba)) = rt.host().clipboard.contents.image.clone() else {
            return Ok(V::Integer(0));
        };
        let image = RgbaImage::new(ClientId(rt.host().client), size, rgba).map_err(err)?;
        let [w, h] = size.map(i64::from);
        rt.host().layer(layer)?;
        crate::image_api::queue_chain(rt, layer, ImageInput::Resource(Arc::new(image)), vec![])?;
        rt.host_mut().reset_surface(layer, w, h, [0; 4])?;
        let target = rt.host_mut().layer_mut(layer)?;
        target.width = w;
        target.height = h;
        Ok(V::Integer(1))
    });
    if let Some(w) = rt.global_member("Window").object_handle() {
        rt.register_object_native_property(
            w,
            "clipboardWatchEnabled",
            |rt, t| {
                let h = this_of(rt, t, "clipboardWatchEnabled")?;
                Ok(V::Integer(
                    rt.object_member(h, "__watchClipboard").is_truthy().into(),
                ))
            },
            |rt, t, v| {
                let h = this_of(rt, t, "clipboardWatchEnabled")?;
                rt.set_object_member(h, "__watchClipboard", V::Integer(v.is_truthy().into()));
                Ok(())
            },
        );
    }
    Ok(())
}
pub(crate) fn watchers(rt: &mut Rt) -> Vec<H> {
    if !std::mem::take(&mut rt.host_mut().clipboard.changed) {
        return Vec::new();
    }
    rt.host()
        .windows
        .keys()
        .map(|&h| H(h))
        .filter(|&h| {
            rt.object_member(h, "__watchClipboard").is_truthy()
                && rt
                    .object_member(h, "onDrawClipboard")
                    .object_handle()
                    .is_some()
        })
        .collect()
}
