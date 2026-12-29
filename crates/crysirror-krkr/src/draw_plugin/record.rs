// SPDX-License-Identifier: MPL-2.0
//! LayerExDraw.cpp @ dec49af9: drawing and view transforms are independent.
//! EmfTypeEmfPlusOnly streams are read and written by the shared image crate.
use super::*;
use crysirror_image::vector_record::Recording;

pub(super) fn stage(
    rt: &Rt,
    h: ObjectHandle,
    nodes: &[VectorNode],
    source: Option<&Source>,
) -> Result<Option<Recording>> {
    let Some(mut record) = rt.host().draws.records.get(&h.0).cloned() else {
        return Ok(None);
    };
    let bitmap = match source {
        Some(Source::Asset(img)) => Some((img.input.clone(), img.size)),
        Some(Source::Layer(src, size)) => Some((crate::image_api::input(rt, *src)?, *size)),
        None => None,
    };
    record
        .append(nodes.to_vec(), bitmap, rt.host().draws.layers[&h.0].view)
        .map_err(err)?;
    Ok(Some(record))
}

fn size(rt: &Rt, h: ObjectHandle) -> Result<[u32; 2]> {
    let l = rt.host().layer(h)?;
    if !l.has_image {
        return Err(err("record requires a drawable layer"));
    }
    Ok([l.image_width as u32, l.image_height as u32])
}
pub(super) fn redraw(rt: &mut Rt, h: ObjectHandle) -> Result<bool> {
    let Some(rec) = rt.host().draws.records.get(&h.0) else {
        return Ok(false);
    };
    let input = rec
        .replay(size(rt, h)?, rt.host().draws.layers[&h.0].view)
        .map_err(err)?;
    crate::image_api::queue_chain(rt, h, input, vec![])?;
    after_draw(rt, h, None);
    Ok(true)
}
fn image(rt: &mut Rt, h: ObjectHandle) -> Result<Variant> {
    let Some(rec) = rt.host().draws.records.get(&h.0) else {
        return Ok(Variant::Void);
    };
    let size = size(rt, h)?;
    let input = rec.replay(size, IDENTITY).map_err(err)?;
    classes::budget(rt.host().draws.images.len(), "Image")?;
    let obj = rt.alloc_ordinary_object();
    let flavor = rt.host().draws.flavor;
    let img = Img {
        path: format!("record://{}", obj.0),
        size,
        orientation: IDENTITY,
        dpi: None,
        input,
    };
    classes::new_image(rt, obj, Some(img), flavor);
    Ok(Variant::Object(obj))
}
pub(super) fn install(rt: &mut Rt, layer: ObjectHandle, flavor: Flavor) {
    rt.register_object_native(layer, "getRecordImage", |rt: &mut Rt, t, _| {
        let h = this_of(rt, t, "getRecordImage")?;
        image(rt, h)
    });
    if flavor != Flavor::Gdi {
        return;
    }
    crate::natives::methods(
        rt,
        layer,
        &[
            ("redrawRecord", |rt, t, _| {
                let h = this_of(rt, t, "redrawRecord")?;
                Ok(Variant::Integer(redraw(rt, h)? as i64))
            }),
            ("saveRecord", |rt, t, a| {
                let h = this_of(rt, t, "saveRecord")?;
                let name = crate::natives::string(&a, 0, "saveRecord")?;
                let Some(rec) = rt.host().draws.records.get(&h.0).cloned() else {
                    return Ok(Variant::Integer(0));
                };
                let dimensions = size(rt, h)?;
                crate::image_api::save_record(rt, h, name, rec, dimensions)
            }),
            ("loadRecord", |rt, t, a| {
                let h = this_of(rt, t, "loadRecord")?;
                let name = crate::natives::string(&a, 0, "loadRecord")?;
                let bytes = match read_bytes(rt, &name) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        rt.host_mut().log.push(format!("Layer.loadRecord: {e}"));
                        return Ok(Variant::Integer(0));
                    }
                };
                let view = data(rt, h)?.view;
                let dimensions = size(rt, h)?;
                crate::image_api::load_record(rt, h, bytes, dimensions, view)
            }),
        ],
    );
}

fn read_bytes(rt: &Rt, name: &str) -> Result<Vec<u8>> {
    let files = rt.host().storage()?;
    let resolved = if files.save_exists(name) {
        name.to_owned()
    } else {
        files
            .resolve(name)
            .ok_or_else(|| err(format!("cannot open: {name}")))?
    };
    files.read_limited(&resolved, 32 << 20).map_err(err)
}

pub(super) enum Pending {
    Reading(String, crysirror_tasks::Task<Img>),
    Ready(String, anyhow::Result<Img>),
}
/// Same retry boundary as asynchronous image metadata. The original
/// instruction receives a catchable exception if the file cannot be decoded.
pub(crate) fn poll_metafile(rt: &mut Rt) -> bool {
    let slot = &mut rt.host_mut().draws.metafile;
    let Some(Pending::Reading(name, task)) = slot else {
        return true;
    };
    let result = match task.try_take() {
        Ok(None) => return false,
        Ok(Some(img)) => Ok(img),
        Err(e) => Err(e),
    };
    *slot = Some(Pending::Ready(std::mem::take(name), result));
    true
}
pub(super) fn metafile(rt: &mut Rt, name: &str) -> Result<Img> {
    let slot = &mut rt.host_mut().draws.metafile;
    if let Some(Pending::Ready(key, _)) = slot
        && key.as_str() == name
    {
        let Some(Pending::Ready(_, result)) = slot.take() else {
            unreachable!()
        };
        return result.map_err(err);
    }
    if slot.is_some() {
        return Err(err("metafile reader already active"));
    }
    if !rt.host().can_suspend {
        return Err(err("metafile read requires a resumable callback"));
    }
    let bytes = read_bytes(rt, name)?;
    let fonts = rt.host().fonts.library.clone();
    let fallback = rt.host().font.clone();
    let path = name.to_owned();
    if rt.host().image_encoders.is_none() {
        rt.host_mut().image_encoders =
            Some(crysirror_tasks::TaskPool::new("krkr.encode", 1, 1).map_err(err)?);
    }
    let task = rt
        .host()
        .image_encoders
        .as_ref()
        .unwrap()
        .spawn(move |cancel| {
            cancel.check()?;
            let rec = vector::load_recording(bytes, fonts.as_deref(), &fallback)?;
            let (input, size) = rec.as_image()?;
            cancel.check()?;
            Ok(Img {
                input,
                size,
                path,
                orientation: IDENTITY,
                dpi: None,
            })
        })
        .map_err(err)?;
    rt.host_mut().draws.metafile = Some(Pending::Reading(name.to_owned(), task));
    Err(TjsError::resource_pending("waiting for EMF+ image"))
}
