// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! layerExSave.dll facade (wamsoft/layerExSave b0939dc9: Main.cpp,
//! utils.cpp, savepng.cpp, savetlg5.cpp) over `crysirror_image::layer_save`.
//!
//! Layer: getCropRect, getCropRectZero, getDiffRect, getDiffPixel,
//! oozeColor, copyBlueToAlpha, isBlank, clearAlpha, getAverageColor,
//! getFingerPrintValue, getShrinkVectorOctet, saveLayerImagePng,
//! saveLayerImagePngOctet, saveLayerImageTlg5, saveProvinceImage.
//! Math.octetVectorSum. Window: startSaveLayerImage, cancelSaveLayerImage,
//! stopSaveLayerImage with onSaveLayerImageProgress/onSaveLayerImageDone
//! `(handler, percent|canceled, layer, filename)`.
//!
//! The asynchronous save copies the layer into a new `Layer(window,
//! primaryLayer)` named `saveLayer:<filename>` (the native's
//! `assignImages` copy, passed back in the events), encodes on an engine
//! worker and writes through the savedata overlay. Done is delivered once
//! the write has completed, as the native writes before posting it. Files
//! ending in `.png` use the streaming PNG writer, any other name TLG5.
//! TLG tag strings are narrowed to Shift_JIS (the native uses the system
//! code page).
use crate::natives::{Rt, methods, object_arg, this_of};
use crysirror_core::{
    image_processing::{ImageInput, RgbaImage},
    service::{StorageWrite, StorageWriteState},
    state::ClientId,
};
use crysirror_image::layer_save as ls;
use crysirror_tasks::{Task, TaskPool};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn given(a: &[Variant], i: usize) -> Option<&Variant> {
    a.get(i).filter(|v| !matches!(v, Variant::Void))
}
fn int(a: &[Variant], i: usize, default: i64) -> Result<i64> {
    given(a, i).map_or(Ok(default), Variant::to_integer)
}
fn layer_of(rt: &Rt, v: Option<&Variant>, what: &str) -> Result<ObjectHandle> {
    let h = v
        .and_then(object_arg)
        .map(|h| rt.bound_this(h).unwrap_or(h))
        .ok_or_else(|| TjsError::runtime(what.to_owned()))?;
    if !rt.host().layer(h).is_ok_and(|l| l.has_image) {
        return Err(TjsError::runtime(what.to_owned()));
    }
    Ok(h)
}
/// The resident RGBA of a drawable layer (`GetLayerBufferAndSize`).
fn pixels(rt: &mut Rt, h: ObjectHandle, what: &str) -> Result<([u32; 2], Arc<[u8]>)> {
    if !rt.host().layer(h).is_ok_and(|l| l.has_image) {
        return Err(TjsError::runtime(what.to_owned()));
    }
    crate::province_ex::pixels(rt, h, what)
}
fn replace(rt: &mut Rt, h: ObjectHandle, size: [u32; 2], rgba: Vec<u8>) -> Result<Variant> {
    let image = RgbaImage::new(ClientId(rt.host().client), size, rgba.into()).map_err(err)?;
    crate::image_api::queue_chain(rt, h, ImageInput::Resource(Arc::new(image)), vec![])
}
fn rect_dict(rt: &mut Rt, r: Option<[i64; 4]>) -> Variant {
    let Some([x, y, w, h]) = r else { return Variant::Void };
    let d = rt.alloc_dictionary_object();
    for (k, v) in [("x", x), ("y", y), ("w", w), ("h", h)] {
        rt.set_object_member(d, k, Variant::Integer(v));
    }
    Variant::Object(d)
}
/// One synchronous write into the savedata overlay; the script resumes
/// after it lands (the native returns once the stream is closed).
fn write_file(rt: &mut Rt, name: &str, bytes: Vec<u8>, what: &str) -> Result<()> {
    if crate::storage::overlay_path(name).map_err(err)?.is_none() {
        return Err(TjsError::runtime(format!("{name}:can't open")));
    }
    if !rt.host().can_suspend {
        return Err(crate::natives::unsupported(what, "a resumable atomic write"));
    }
    if rt.host().writes.len() >= 64 {
        return Err(TjsError::runtime("native write queue budget"));
    }
    let job = rt.host().storage()?.begin_write(name, bytes.into()).map_err(err)?;
    rt.host_mut().writes.push_back(job);
    rt.request_suspend();
    Ok(())
}

/// pHYs/oFFs/vpAg chunks from a tag dictionary, plus its `comp_lv`.
fn png_tags(rt: &mut Rt, info: Option<&Variant>) -> Result<(ls::PngTags, Option<i64>)> {
    let mut tags = ls::PngTags::default();
    let Some(d) = info.and_then(Variant::object_handle) else { return Ok((tags, None)) };
    let has = |rt: &mut Rt, k: &str| -> Result<bool> {
        Ok(!matches!(rt.resolve_object_member(d, k)?, Variant::Void))
    };
    for (kind, x, y, unit, one) in [
        (*b"pHYs", "reso_x", "reso_y", "reso_unit", "meter"),
        (*b"oFFs", "offs_x", "offs_y", "offs_unit", "micrometer"),
        (*b"vpAg", "vpag_w", "vpag_h", "vpag_unit", "micrometer"),
    ] {
        if has(rt, x)? || has(rt, y)? {
            let n = |rt: &mut Rt, k: &str| -> Result<i32> {
                Ok(match rt.resolve_object_member(d, k)? {
                    Variant::Void => 0,
                    v => v.to_integer()? as i32,
                })
            };
            let (vx, vy) = (n(rt, x)?, n(rt, y)?);
            let u = match rt.resolve_object_member(d, unit)? {
                Variant::Void => String::new(),
                v => v.to_tjs_string()?.to_string(),
            };
            tags.chunks.push((kind, vx, vy, u8::from(u == one)));
        }
    }
    let level = match rt.resolve_object_member(d, "comp_lv")? {
        Variant::Void => None,
        v => Some(v.to_integer()?),
    };
    Ok((tags, level))
}
/// `name.GetNarrowStrLen():name=value.GetNarrowStrLen():value,` entries.
fn tlg_tags(rt: &mut Rt, info: Option<&Variant>) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
    let Some(d) = info.and_then(Variant::object_handle) else { return Ok(Vec::new()) };
    let narrow = |s: &str| encoding_rs::SHIFT_JIS.encode(s).0.into_owned();
    let mut out = Vec::new();
    for (k, v) in rt.object_members(d) {
        if rt.variant_is_property(&v) {
            continue;
        }
        out.push((narrow(&k), narrow(&v.to_tjs_string()?)));
    }
    Ok(out)
}
/// The LodePNG path's compression choice: an integer, or a dictionary's
/// `comp_lv`; `None` keeps the encoder default. Levels above 9 fail to
/// initialise zlib, so nothing is produced (`Err(())`).
fn sync_level(info: Option<&Variant>, dict_level: Option<i64>) -> Result<std::result::Result<Option<i32>, ()>> {
    let level = match info {
        None => None,
        Some(v) if v.object_handle().is_some() => dict_level,
        Some(v) => Some(v.to_integer()?),
    };
    Ok(match level {
        Some(n) if n > 9 => Err(()),
        Some(n) if n >= 0 => Ok(Some(n as i32)),
        _ => Ok(None),
    })
}

fn install_layer(rt: &mut Rt) {
    let Some(class) = rt.global_member("Layer").object_handle() else { return };
    methods(rt, class, &[
        ("getCropRect", |rt, t, _| {
            let h = this_of(rt, t, "Layer.getCropRect")?;
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            let r = ls::crop_rect(&px, s[0], s[1], false);
            Ok(rect_dict(rt, r))
        }),
        ("getCropRectZero", |rt, t, _| {
            let h = this_of(rt, t, "Layer.getCropRectZero")?;
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            let r = ls::crop_rect(&px, s[0], s[1], true);
            Ok(rect_dict(rt, r))
        }),
        ("getDiffRect", |rt, t, a| {
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, "Layer.getDiffRect")?;
            let base = layer_of(rt, a.first(), "Invalid layer image.")?;
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            let (bs, bp) = pixels(rt, base, "Invalid layer image.")?;
            if s != bs {
                return Err(TjsError::runtime("Different layer size."));
            }
            let r = ls::diff_rect(&px, &bp, s[0], s[1]);
            Ok(rect_dict(rt, r))
        }),
        ("getDiffPixel", |rt, t, a| {
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, "Layer.getDiffPixel")?;
            let same = given(&a, 1).map(|v| v.to_integer().map(|n| n as u32)).transpose()?;
            let diff = given(&a, 2).map(|v| v.to_integer().map(|n| n as u32)).transpose()?;
            let base = layer_of(rt, a.first(), "Invalid layer image.")?;
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            let (bs, bp) = pixels(rt, base, "Invalid layer image.")?;
            if s != bs {
                return Err(TjsError::runtime("Different layer size."));
            }
            let mut out = px.to_vec();
            let count = ls::diff_pixel(&mut out, &bp, same, diff);
            if same.is_some() || diff.is_some() {
                replace(rt, h, s, out)?;
                rt.set_resume_value(Variant::Integer(count));
            }
            Ok(Variant::Integer(count))
        }),
        ("oozeColor", |rt, t, a| {
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, "Layer.oozeColor")?;
            let level = a[0].to_integer()?;
            if level <= 0 {
                return Err(TjsError::runtime("Invalid level count."));
            }
            let threshold = int(&a, 1, 1)?;
            let fill = int(&a, 2, 0)? as u32;
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            let mut out = px.to_vec();
            ls::ooze_color(&mut out, s[0], s[1], level, threshold, fill).map_err(err)?;
            replace(rt, h, s, out)
        }),
        ("copyBlueToAlpha", |rt, t, a| {
            let h = this_of(rt, t, "Layer.copyBlueToAlpha")?;
            let src = layer_of(rt, a.first(), "src must be Layer.")?;
            let (ss, sp) = pixels(rt, src, "src must be Layer.")?;
            let (ds, dp) = pixels(rt, h, "dest must be Layer.")?;
            let mut out = dp.to_vec();
            ls::copy_blue_to_alpha(&mut out, ds, &sp, ss);
            replace(rt, h, ds, out)
        }),
        ("isBlank", |rt, t, a| {
            if a.len() < 4 {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, "Layer.isBlank")?;
            let (s, px) = pixels(rt, h, "src must be Layer.")?;
            let r = [a[0].to_integer()?, a[1].to_integer()?, a[2].to_integer()?, a[3].to_integer()?];
            Ok(Variant::Integer(i64::from(ls::is_blank(&px, s, r))))
        }),
        ("clearAlpha", |rt, t, a| {
            let h = this_of(rt, t, "Layer.clearAlpha")?;
            let threshold = match a.first() {
                None => 0,
                Some(v) => v.to_integer()?,
            };
            let fill = int(&a, 1, 0)? as u32;
            let (s, px) = pixels(rt, h, "dest must be Layer.")?;
            let mut out = px.to_vec();
            ls::clear_alpha(&mut out, threshold, fill);
            replace(rt, h, s, out)
        }),
        ("getAverageColor", |rt, t, a| {
            if a.len() < 4 {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, "Layer.getAverageColor")?;
            let (s, px) = pixels(rt, h, "src must be Layer.")?;
            let r = [a[0].to_integer()?, a[1].to_integer()?, a[2].to_integer()?, a[3].to_integer()?];
            ls::average_color(&px, s, r).map(Variant::Integer).map_err(err)
        }),
        ("getFingerPrintValue", |rt, t, a| {
            let h = this_of(rt, t, "Layer.getFingerPrintValue")?;
            let lazy = match given(&a, 0) {
                None => true,
                Some(v) => v.is_truthy(),
            };
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            Ok(Variant::Integer(ls::fingerprint(&px, s[0], s[1], lazy) as i64))
        }),
        ("getShrinkVectorOctet", |rt, t, a| {
            let h = this_of(rt, t, "Layer.getShrinkVectorOctet")?;
            let (w, hh) = (int(&a, 0, 16)?, int(&a, 1, 16)?);
            if w <= 0 || hh <= 0 {
                return Err(TjsError::invalid_param());
            }
            let (s, px) = pixels(rt, h, "Invalid layer image.")?;
            ls::shrink_vector(&px, s[0], s[1], w as u32, hh as u32).map(Variant::Octet).map_err(err)
        }),
        ("saveLayerImagePng", |rt, t, a| {
            const M: &str = "Layer.saveLayerImagePng";
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, M)?;
            let name = a[0].to_tjs_string()?.to_string();
            let info = given(&a, 1);
            let (tags, dict_level) = png_tags(rt, info)?;
            let Ok(level) = sync_level(info, dict_level)? else { return Ok(Variant::Void) };
            let Ok((s, px)) = pixels(rt, h, "Invalid layer image.") else { return Ok(Variant::Void) };
            let bytes = ls::encode_png_sync(&px, s[0], s[1], &tags, level).map_err(err)?;
            write_file(rt, &name, bytes, M)?;
            Ok(Variant::Void)
        }),
        ("saveLayerImagePngOctet", |rt, t, a| {
            let h = this_of(rt, t, "Layer.saveLayerImagePngOctet")?;
            let info = given(&a, 0);
            let (tags, dict_level) = png_tags(rt, info)?;
            let empty = Variant::String(String::new().into());
            let Ok(level) = sync_level(info, dict_level)? else { return Ok(empty) };
            let Ok((s, px)) = pixels(rt, h, "Invalid layer image.") else { return Ok(empty) };
            ls::encode_png_sync(&px, s[0], s[1], &tags, level).map(Variant::Octet).map_err(err)
        }),
        ("saveLayerImageTlg5", |rt, t, a| {
            const M: &str = "Layer.saveLayerImageTlg5";
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, M)?;
            let name = a[0].to_tjs_string()?.to_string();
            let tags = tlg_tags(rt, given(&a, 1))?;
            let (s, px) = pixels(rt, h, &format!("{name}:invalid layer"))?;
            let bytes = ls::encode_tlg5(&px, s[0], s[1], &tags, |_| false).expect("never cancelled");
            write_file(rt, &name, bytes, M)?;
            Ok(Variant::Void)
        }),
        ("saveProvinceImage", |rt, t, a| {
            const M: &str = "Layer.saveProvinceImage";
            if a.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let h = this_of(rt, t, M)?;
            let name = a[0].to_tjs_string()?.to_string();
            let client = rt.host().client;
            let layer = rt.host().layer(h)?;
            if !layer.province_allocated {
                return Err(TjsError::runtime("no province image"));
            }
            let size = layer.regions.size();
            let labels = layer.regions.labels(client, [0, 0, size[0], size[1]]).map_err(err)?;
            let labels: Vec<u8> = labels.into_iter().map(|v| v as u8).collect();
            let bytes = ls::encode_province_png(&labels, size[0], size[1]).map_err(err)?;
            write_file(rt, &name, bytes, M)?;
            Ok(Variant::Void)
        }),
    ]);
    if let Some(math) = rt.global_member("Math").object_handle() {
        methods(rt, math, &[("octetVectorSum", |rt, _, a| {
            if a.len() < 2 {
                return Err(TjsError::bad_param_count());
            }
            let Variant::Octet(x) = &a[0] else { return Err(TjsError::invalid_param()) };
            let y = match &a[1] {
                Variant::Octet(y) => Some(y.as_slice()),
                _ => None,
            };
            let w = ls::octet_vector_sum(x, y).ok_or_else(TjsError::invalid_param)?;
            let items = w.iter().map(|&v| Variant::Integer(v)).collect();
            Ok(Variant::Object(rt.alloc_array_object(items)))
        })]);
    }
}

// ---------------------------------------------------------------------------
// Window.startSaveLayerImage

struct Shared {
    canceled: AtomicBool,
    progress: Mutex<Vec<i64>>,
}
enum Stage {
    Encoding(Task<Option<Vec<u8>>>),
    Writing(Box<dyn StorageWrite>),
}
struct Saver {
    layer: ObjectHandle,
    filename: String,
    shared: Arc<Shared>,
    stage: Option<Stage>,
}
#[derive(Default)]
pub(crate) struct State {
    pool: Option<TaskPool>,
    windows: BTreeMap<usize, Vec<Option<Saver>>>,
    /// Stopped saves finish their encode and write without events.
    detached: Vec<Saver>,
}
impl State {
    pub(crate) fn gc_roots(&self, out: &mut Vec<ObjectHandle>) {
        for (window, slots) in &self.windows {
            if slots.iter().any(Option::is_some) {
                out.push(ObjectHandle(*window));
            }
            out.extend(slots.iter().flatten().map(|s| s.layer));
        }
        out.extend(self.detached.iter().map(|s| s.layer));
    }
    /// `~WindowSaveImage`: running saves are stopped, without events.
    pub(crate) fn invalidate(&mut self, handle: usize) {
        if let Some(slots) = self.windows.remove(&handle) {
            for saver in slots.into_iter().flatten() {
                saver.shared.canceled.store(true, Ordering::Release);
                self.detached.push(saver);
            }
        }
    }
}

enum Encoding {
    Png { tags: ls::PngTags, level: i32 },
    Tlg { tags: Vec<(Vec<u8>, Vec<u8>)> },
}

fn start_save(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    const M: &str = "Window.startSaveLayerImage";
    if a.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let window = this_of(rt, t, M)?;
    let source = a[0].clone();
    let filename = a[1].to_tjs_string()?.to_string();
    let info = given(&a, 2).filter(|v| v.object_handle().is_some()).cloned();
    if crate::storage::overlay_path(&filename).map_err(err)?.is_none() {
        return Err(TjsError::runtime(format!("{filename}:can't open")));
    }
    // Read the pixels first: a pending capture retries this call before any
    // copy layer exists.
    let source_layer = layer_of(rt, Some(&source), &format!("{filename}:invalid layer"))?;
    let (size, rgba) = pixels(rt, source_layer, &format!("{filename}:invalid layer"))?;
    let png = std::path::Path::new(&filename)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    let encoding = if png {
        let (tags, level) = png_tags(rt, info.as_ref())?;
        let level = level.unwrap_or(-1);
        if !(-1..=9).contains(&level) {
            return Err(TjsError::runtime("deflate initialize"));
        }
        Encoding::Png { tags, level: level as i32 }
    } else {
        Encoding::Tlg { tags: tlg_tags(rt, info.as_ref())? }
    };
    let primary = rt.resolve_object_member(window, "primaryLayer")?;
    let class = rt.global_member("Layer");
    let copy = rt
        .construct(class, vec![Variant::Object(window), primary])
        .map_err(|_| TjsError::runtime("保存処理用レイヤの生成に失敗しました"))?;
    let copy = copy.object_handle().ok_or_else(|| TjsError::runtime("保存処理用レイヤの生成に失敗しました"))?;
    rt.put_object_member(copy, "name", Variant::String(format!("saveLayer:{filename}").into()))?;
    rt.call_object_method(copy, "assignImages", vec![source])
        .map_err(|_| TjsError::runtime("保存処理用レイヤへの画像の複製に失敗しました"))?;

    let shared = Arc::new(Shared { canceled: AtomicBool::new(false), progress: Mutex::new(Vec::new()) });
    let worker = shared.clone();
    let state = &mut rt.host_mut().layer_save;
    if state.pool.is_none() {
        state.pool = Some(TaskPool::new("krkr.layersave", 1, 16).map_err(|e| TjsError::runtime(format!("{M}: {e}")))?);
    }
    let task = state
        .pool
        .as_ref()
        .unwrap()
        .spawn(move |_| {
            let mut last = None;
            let progress = |p: i64| {
                if last != Some(p) {
                    last = Some(p);
                    worker.progress.lock().unwrap().push(p);
                }
                worker.canceled.load(Ordering::Acquire)
            };
            Ok(match encoding {
                Encoding::Png { tags, level } => ls::encode_png_stream(&rgba, size[0], size[1], &tags, level, progress)?,
                Encoding::Tlg { tags } => ls::encode_tlg5(&rgba, size[0], size[1], &tags, progress),
            })
        })
        .map_err(|e| TjsError::runtime(format!("{M}: {e}")))?;
    let slots = state.windows.entry(window.0).or_default();
    let handler = slots.iter().position(Option::is_none).unwrap_or(slots.len());
    if handler == slots.len() {
        slots.push(None);
    }
    slots[handler] = Some(Saver { layer: copy, filename, shared, stage: Some(Stage::Encoding(task)) });
    Ok(Variant::Integer(handler as i64))
}

fn slot(rt: &mut Rt, t: Option<ObjectHandle>, a: &[Variant], what: &str) -> Result<Option<(usize, usize)>> {
    let window = this_of(rt, t, what)?;
    let handler = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
    Ok(usize::try_from(handler)
        .ok()
        .filter(|&h| rt.host().layer_save.windows.get(&window.0).is_some_and(|s| s.get(h).is_some_and(Option::is_some)))
        .map(|h| (window.0, h)))
}

pub(crate) fn install(rt: &mut Rt) {
    install_layer(rt);
    let Some(class) = rt.global_member("Window").object_handle() else { return };
    methods(rt, class, &[
        ("startSaveLayerImage", start_save),
        ("cancelSaveLayerImage", |rt, t, a| {
            if let Some((w, h)) = slot(rt, t, &a, "Window.cancelSaveLayerImage")? {
                rt.host().layer_save.windows[&w][h].as_ref().unwrap().shared.canceled.store(true, Ordering::Release);
            }
            Ok(Variant::Void)
        }),
        ("stopSaveLayerImage", |rt, t, a| {
            if let Some((w, h)) = slot(rt, t, &a, "Window.stopSaveLayerImage")? {
                let state = &mut rt.host_mut().layer_save;
                let saver = state.windows.get_mut(&w).unwrap()[h].take().unwrap();
                saver.shared.canceled.store(true, Ordering::Release);
                state.detached.push(saver);
            }
            Ok(Variant::Void)
        }),
    ]);
}

/// Advance one save. `Ok(Some(canceled))` once it has finished.
fn advance(rt: &mut Rt, saver: &mut Saver) -> anyhow::Result<Option<bool>> {
    loop {
        match saver.stage.take() {
            None => return Ok(Some(true)),
            Some(Stage::Encoding(mut task)) => match task.try_take()? {
                None => {
                    saver.stage = Some(Stage::Encoding(task));
                    return Ok(None);
                }
                Some(None) => return Ok(Some(true)),
                Some(Some(bytes)) => {
                    let job = rt
                        .host()
                        .storage()
                        .map_err(|e| anyhow::anyhow!("{e}"))?
                        .begin_write(&saver.filename, bytes.into())
                        .map_err(|e| anyhow::anyhow!("{}:can't open: {e}", saver.filename))?;
                    saver.stage = Some(Stage::Writing(job));
                }
            },
            Some(Stage::Writing(mut job)) => match job.poll()? {
                StorageWriteState::Pending => {
                    saver.stage = Some(Stage::Writing(job));
                    return Ok(None);
                }
                StorageWriteState::Ready => return Ok(Some(false)),
                StorageWriteState::Failed(e) => anyhow::bail!("{}:can't open: {e}", saver.filename),
            },
        }
    }
}

/// Queue progress and completion as window events.
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<()> {
    let mut detached = std::mem::take(&mut rt.host_mut().layer_save.detached);
    let mut kept = Vec::new();
    for mut saver in detached.drain(..) {
        if advance(rt, &mut saver)?.is_none() {
            kept.push(saver);
        }
    }
    rt.host_mut().layer_save.detached.extend(kept);
    let mut windows = std::mem::take(&mut rt.host_mut().layer_save.windows);
    let mut events = Vec::new();
    let mut failure = None;
    for (&window, slots) in windows.iter_mut() {
        for (handler, slot) in slots.iter_mut().enumerate() {
            let Some(saver) = slot else { continue };
            let id = Variant::Integer(handler as i64);
            let layer = Variant::Object(saver.layer);
            let name = Variant::String(saver.filename.clone().into());
            for percent in std::mem::take(&mut *saver.shared.progress.lock().unwrap()) {
                events.push((window, "onSaveLayerImageProgress", vec![id.clone(), Variant::Integer(percent), layer.clone(), name.clone()]));
            }
            if failure.is_some() {
                continue;
            }
            match advance(rt, saver) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    let canceled = saver.shared.canceled.load(Ordering::Acquire);
                    *slot = None;
                    events.push((window, "onSaveLayerImageDone", vec![id, Variant::Integer(i64::from(canceled)), layer, name]));
                }
                Err(e) => failure = Some(e),
            }
        }
    }
    // Windows opened by event handlers in the meantime keep their slots.
    let state = &mut rt.host_mut().layer_save;
    for (window, slots) in std::mem::take(&mut state.windows) {
        windows.entry(window).or_insert(slots);
    }
    state.windows = windows;
    let queue = &mut rt.host_mut().http.events;
    queue.extend(events.into_iter().map(|(w, m, a)| (ObjectHandle(w), m, a)));
    failure.map_or(Ok(()), Err)
}
