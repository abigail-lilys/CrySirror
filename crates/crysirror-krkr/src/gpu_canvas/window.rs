// SPDX-License-Identifier: MPL-2.0
//! SDLGpuDrawDevice.cpp and ScriptMgnIntf.cpp. The TJS device owns the
//! script objects, the host owns presentation, capture fences and surfaces.
use super::*;
use crysirror_core::{
    image_processing::{ImageJob, ImageProcessState},
    service::HostServices,
    state::ClientId,
};
use serde_json::json;

// Native layer majors are consecutive even numbers starting at zero.
// Keep the output outside the captured prefix to avoid a feedback loop.
const OUTPUT: i32 = 1_000_000;
const WIN: &str = "__gpuWindow";
const TEX: &str = "__gpuLayerTexture";
const COMP: &str = "__gpuCompositor";
const SCREEN: &str = "__gpuOutput";

pub(super) struct Capture {
    pub owner: H,
    pub window: H,
    input: ImageJob,
}
fn linked(rt: &Rt, d: H, key: &str) -> Option<H> {
    obj_of(rt, &rt.object_member(d, key)).filter(|h| rt.object_valid(*h))
}
fn event(rt: &mut Rt, d: H, name: &str) -> Result<()> {
    if matches!(rt.object_member(d, name), V::Void | V::Null) {
        return Ok(());
    }
    let prev = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let result = rt.call_object_method(d, name, vec![]);
    rt.host_mut().can_suspend = prev;
    result.map(|_| ())
}
fn ensure_canvas(rt: &mut Rt, d: H) -> Result<()> {
    if linked(rt, d, COMP).is_some() {
        return Ok(());
    }
    let Some(w) = linked(rt, d, WIN) else {
        return Ok(());
    };
    let comp = rt.construct(rt.global_member("GLCompositor"), vec![V::Object(w)])?;
    rt.set_object_member(d, COMP, comp);
    Ok(())
}
fn members(rt: &mut Rt, d: H) {
    for (prop, key) in [("canvas", COMP), ("window", WIN), ("texture", TEX)] {
        let property = rt.register_object_native_property(
            d,
            prop,
            move |rt: &mut Rt, t| {
                let h = this_of(rt, t, prop)?;
                let Some(src) = linked(rt, h, key) else {
                    return Ok(V::Void);
                };
                if key == COMP {
                    Ok(rt.object_member(src, "__canvas"))
                } else {
                    Ok(V::self_bound(src))
                }
            },
            crate::natives::read_only,
        );
        rt.set_object_member(
            d,
            prop,
            V::Closure(crysirror_tjs2::runtime::Closure::new(property, Some(d))),
        );
    }
    for prop in [
        "sdlVideoPresenterHost",
        "viewportBackgroundHost",
        "dialogRendererHost",
    ] {
        rt.register_object_native_property(
            d,
            prop,
            move |_, _| Err(crate::natives::unsupported(prop, "native host pointers")),
            crate::natives::read_only,
        );
    }
    method(rt, d, "createCanvas", |rt, t, _| {
        let d = this_of(rt, t, "createCanvas")?;
        rt.set_object_member(d, "__gpuRequested", V::Integer(1));
        ensure_canvas(rt, d)?;
        Ok(V::Void)
    });
    method(rt, d, "resumeOnDraw", |rt, t, _| {
        let d = this_of(rt, t, "resumeOnDraw")?;
        rt.set_object_member(d, "__gpuErrors", V::Integer(0));
        Ok(V::Void)
    });
}
pub(super) fn install(rt: &mut Rt) {
    let Some(w) = rt.global_member("Window").object_handle() else {
        return;
    };
    for name in ["GPUDrawDevice", "OGLDrawDevice"] {
        let class = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, _| {
            let d = t
                .map(|v| rt.bound_this(v).unwrap_or(v))
                .filter(|h| *h != rt.global_handle())
                .unwrap_or_else(|| rt.alloc_ordinary_object());
            rt.add_object_class_info(d, name);
            rt.set_object_member(d, "__crysirror_device", V::Integer(1));
            rt.set_object_member(d, "__gpuDevice", V::Integer(1));
            crate::natives::draw_device_members(rt, d);
            members(rt, d);
            Ok(V::Object(d))
        });
        rt.add_object_class_info(class, name);
        crate::natives::draw_device_members(rt, class);
        members(rt, class);
        rt.set_object_member(w, name, V::Object(class));
    }
}
fn hide(rt: &mut Rt, d: H) {
    if let Some(b) = linked(rt, d, SCREEN)
        && let Ok(l) = rt.host().layer(b)
    {
        let id = l.presentation();
        rt.host_mut().canvas_op(json!({"op":"hide","layer":id}));
    }
}
pub(crate) fn change(rt: &mut Rt, w: H, value: &V) -> Result<()> {
    let old = linked(rt, w, "__drawDevice");
    let next = obj_of(rt, value);
    if old == next {
        return Ok(());
    }
    let gpu = next.filter(|d| rt.object_member(*d, "__gpuDevice").is_truthy());
    if let Some(d) = gpu
        && linked(rt, d, WIN).is_some_and(|other| other != w)
    {
        return Err(err("GPU draw device already has a Window"));
    }
    if let Some(d) = old.filter(|d| rt.object_member(*d, "__gpuDevice").is_truthy()) {
        if linked(rt, d, WIN).is_some() {
            if rt.object_member(d, "__gpuChanging").is_truthy() {
                return Err(err("recursive draw device replacement"));
            }
            rt.set_object_member(d, "__gpuChanging", V::Integer(1));
            let result = event(rt, d, "onDone");
            rt.set_object_member(d, "__gpuChanging", V::Integer(0));
            result?;
            rt.set_object_member(d, WIN, V::Void);
            hide(rt, d);
            rt.set_object_member(d, COMP, V::Void);
            rt.set_object_member(d, TEX, V::Void);
            rt.set_object_member(d, SCREEN, V::Void);
        }
    }
    if let Some(d) = gpu {
        rt.set_object_member(d, WIN, V::Object(w));
        rt.set_object_member(d, "__gpuInit", V::Integer(1));
        if rt.object_member(d, "__gpuRequested").is_truthy() {
            ensure_canvas(rt, d)?;
        }
    }
    Ok(())
}
fn active(rt: &Rt) -> Option<(H, H)> {
    let w = H(*rt.host().windows.iter().find(|(_, v)| v.output)?.0);
    let d = linked(rt, w, "__drawDevice")?;
    (linked(rt, d, WIN) == Some(w)).then_some((w, d))
}
fn surfaces(rt: &mut Rt, d: H, size: [u32; 2]) -> Result<()> {
    let fit = linked(rt, d, TEX)
        .and_then(|h| rt.host().gpu.textures.get(&h.0))
        .is_some_and(|t| t.mem == size);
    if fit && linked(rt, d, SCREEN).is_some() {
        return Ok(());
    }
    let args = size.map(|v| V::Integer(v.into())).to_vec();
    let texture = rt.construct(rt.global_member("Texture"), args.clone())?;
    let output = rt.construct(rt.global_member("Bitmap"), args)?;
    hide(rt, d);
    rt.set_object_member(d, TEX, texture);
    if let Some(bitmap) = obj_of(rt, &output) {
        rt.set_object_member(bitmap, "__gpuScreen", V::Integer(1));
    }
    rt.set_object_member(d, SCREEN, output);
    Ok(())
}
pub(crate) fn attached(rt: &Rt) -> bool {
    active(rt).is_some()
}
/// After layer paints and host submission, freeze the scene below the output.
pub(crate) fn start(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<bool> {
    let Some((w, d)) = active(rt) else {
        return Ok(false);
    };
    let window = &rt.host().windows[&w.0];
    let primary = window.primary.and_then(|i| rt.host().layers.get(&i));
    let size = primary
        .map_or(window.inner, |l| [l.width, l.height])
        .map(|n| u32::try_from(n).unwrap_or(0));
    let populated = primary.is_some();
    if size.contains(&0) {
        hide(rt, d);
        return Ok(false);
    }
    surfaces(rt, d, size).map_err(|e| anyhow::anyhow!("{e}"))?;
    if rt.object_member(d, "__gpuInit").is_truthy() {
        rt.set_object_member(d, "__gpuInit", V::Integer(0));
        event(rt, d, "onInit").map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    if active(rt) != Some((w, d)) {
        return Ok(false);
    }
    if !rt.host().windows[&w.0].visible || linked(rt, d, COMP).is_none() {
        hide(rt, d);
        return Ok(false);
    }
    if populated {
        let input = match host.begin_layer_prefix_image(client, size, [OUTPUT, 0]) {
            Ok(job) => job,
            Err(crysirror_core::Error::Io(_) | crysirror_core::Error::Unsupported(_)) => {
                // Persistent targets, live transitions and puppet meshes cannot
                // be frozen into a static layer prefix. Use a presenter fence.
                let screen = linked(rt, d, SCREEN)
                    .ok_or_else(|| anyhow::anyhow!("missing draw device output"))?;
                let layer = rt
                    .host()
                    .layer(screen)
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .presentation();
                host.begin_frame_without_layer(client, layer)?
            }
            Err(e) => return Err(e.into()),
        };
        st(rt).screen_job = Some(Capture {
            owner: d,
            window: w,
            input,
        });
    }
    Ok(true)
}
/// No script runs between requesting the prefix and finishing its upload.
pub(crate) fn render(rt: &mut Rt) -> anyhow::Result<bool> {
    let Some((w, d)) = active(rt) else {
        st(rt).screen_job = None;
        return Ok(true);
    };
    if let Some(mut job) = st(rt).screen_job.take() {
        if (job.window, job.owner) != (w, d) {
            return Ok(true);
        }
        match job.input.poll()? {
            ImageProcessState::Pending => {
                st(rt).screen_job = Some(job);
                return Ok(false);
            }
            ImageProcessState::Failed(e) => anyhow::bail!("GPU draw-device capture: {e}"),
            ImageProcessState::Ready(image) => {
                let tex = linked(rt, d, TEX)
                    .and_then(|h| rt.host().gpu.textures.get(&h.0))
                    .ok_or_else(|| anyhow::anyhow!("draw device lost its texture"))?;
                let id = tex.id;
                let size = tex.mem;
                let [width, height] = image.size();
                let rgba = image.rgba().to_vec();
                let rgba = if size == [width, height] {
                    rgba
                } else {
                    let src = crysirror_image::ImageSurface {
                        width,
                        height,
                        rgba,
                    };
                    src.apply_effect(&crysirror_image::effects::ImageEffect::ResizeRegion {
                        source: [0., 0., width as f64, height as f64],
                        width: size[0],
                        height: size[1],
                        bilinear: true,
                        filter: None,
                    })?
                    .rgba
                };
                push(
                    rt,
                    Op::Upload {
                        id,
                        at: [0, 0],
                        size,
                        rgba,
                    },
                )
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
    }
    let (Some(comp), Some(screen)) = (linked(rt, d, COMP), linked(rt, d, SCREEN)) else {
        return Ok(true);
    };
    canvas::compositor_capture(rt, comp, &[V::Object(screen)], Some(d))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(true)
}
pub(super) fn on_draw(rt: &mut Rt, d: H) -> Result<V> {
    let count = rt.object_member(d, "__gpuErrors").to_integer().unwrap_or(0);
    if count < 10 {
        let next = match event(rt, d, "onDraw") {
            Ok(()) => 0,
            Err(e) => {
                rt.host_mut().push_log(format!("GPUDrawDevice.onDraw: {e}"));
                count + 1
            }
        };
        rt.set_object_member(d, "__gpuErrors", V::Integer(next));
    }
    Ok(V::Void)
}
pub(crate) fn present(rt: &mut Rt) {
    let Some((w, d)) = active(rt) else { return };
    if !rt.host().windows[&w.0].visible {
        hide(rt, d);
        return;
    }
    if let Some(b) = linked(rt, d, SCREEN)
        && let Ok(l) = rt.host().layer(b)
    {
        let (slot, id) = (l.slot, l.presentation());
        rt.host_mut().canvas_op(
            json!({"op":"present","id":slot,"layer":id,"order":OUTPUT,"position":[0,0]}),
        );
    }
}
