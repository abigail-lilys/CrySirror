// SPDX-License-Identifier: MPL-2.0
//! LayerExDraw owns the TJS lifetime, the shared image service resolves
//! textures, and the existing encoder pool owns parsing and serialization.
use super::*;
use crysirror_core::image_processing::ImageResource;
use crysirror_image::vector_record::Recording;
use crysirror_tasks::{Task, TaskPool};
use std::sync::Arc;

pub(super) enum Transfer {
    Encode {
        name: String,
        size: [u32; 2],
        record: Recording,
        textures: Vec<Arc<dyn ImageResource>>,
        bytes: usize,
    },
    Decode(Task<(Recording, ImageInput)>),
    Replay(Recording),
}
fn pool(rt: &mut Rt) -> anyhow::Result<&TaskPool> {
    if rt.host().image_encoders.is_none() {
        rt.host_mut().image_encoders = Some(TaskPool::new("krkr.encode", 1, 1)?);
    }
    Ok(rt.host().image_encoders.as_ref().unwrap())
}

fn check_available(rt: &mut Rt) -> Result<()> {
    before_bitmap_call(rt)?;
    if !rt.host().can_suspend || rt.host().image_save.is_some() {
        return Err(TjsError::runtime(
            "metafile operation unavailable in this callback",
        ));
    }
    Ok(())
}

fn start(rt: &mut Rt, h: ObjectHandle, transfer: Transfer) -> Result<Variant> {
    // Original layerExDraw returns false from loadRecord even on success.
    let result = matches!(transfer, Transfer::Encode { .. });
    rt.host_mut().image_save = Some(LayerImageSave {
        layer: h.0,
        destination: LayerImageDestination::Record(Box::new(transfer)),
        format: None,
        encoding: None,
        input: None,
        job: None,
    });
    rt.request_suspend();
    Ok(Variant::Integer(result.into()))
}
pub(crate) fn save_record(
    rt: &mut Rt,
    h: ObjectHandle,
    name: String,
    record: Recording,
    size: [u32; 2],
) -> Result<Variant> {
    if crate::storage::overlay_path(&name)
        .map_err(|e| TjsError::runtime(e.to_string()))?
        .is_none()
    {
        return Ok(Variant::Integer(0));
    }
    check_available(rt)?;
    start(
        rt,
        h,
        Transfer::Encode {
            name,
            size,
            record,
            textures: vec![],
            bytes: 0,
        },
    )
}
pub(crate) fn load_record(
    rt: &mut Rt,
    h: ObjectHandle,
    bytes: Vec<u8>,
    size: [u32; 2],
    view: [f32; 6],
) -> Result<Variant> {
    check_available(rt)?;
    let fonts = rt.host().fonts.library.clone();
    let fallback = rt.host().font.clone();
    let task = pool(rt)
        .and_then(|pool| {
            pool.spawn(move |cancel| {
                cancel.check()?;
                let record =
                    crysirror_runtime::vector::load_recording(bytes, fonts.as_deref(), &fallback)?;
                let input = record.replay(size, view)?;
                cancel.check()?;
                Ok((record, input))
            })
        })
        .map_err(|e| TjsError::runtime(e.to_string()))?;
    start(rt, h, Transfer::Decode(task))
}

pub(super) fn poll(
    rt: &mut Rt,
    host: &mut dyn HostServices,
    client: ClientId,
    mut save: LayerImageSave,
) -> anyhow::Result<bool> {
    let LayerImageDestination::Record(state) = &mut save.destination else {
        unreachable!()
    };
    let prepare = |rt: &Rt, input| -> anyhow::Result<_> {
        Ok(rt
            .host()
            .images
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("image service absent"))?
            .begin_process(input, Arc::from(&b"[]"[..]))?)
    };
    match state.as_mut() {
        Transfer::Decode(task) => match task.try_take() {
            Ok(None) => {}
            Ok(Some((record, input))) => {
                save.job = Some(prepare(rt, input)?);
                **state = Transfer::Replay(record);
            }
            Err(e) => {
                rt.host_mut().log.push(format!("Layer.loadRecord: {e:#}"));
                return Ok(true);
            }
        },
        Transfer::Replay(record) => {
            match save.job.as_mut().unwrap().poll()? {
                ImageProcessState::Pending => {}
                ImageProcessState::Failed(e) => {
                    rt.host_mut().log.push(format!("Layer.loadRecord: {e}"));
                    return Ok(true);
                }
                ImageProcessState::Ready(image) => {
                    // Publish the parsed stream only after its image succeeds.
                    commit_result(rt, host, client, save.layer, image, [false; 2], true)?;
                    rt.host_mut()
                        .draws
                        .records
                        .insert(save.layer, std::mem::take(record));
                    crate::draw_plugin::after_redraw(rt, ObjectHandle(save.layer))?;
                    return Ok(true);
                }
            }
        }
        Transfer::Encode {
            name,
            size,
            record,
            textures,
            bytes,
        } => {
            if let Some(job) = save.job.as_mut() {
                match job.poll()? {
                    ImageProcessState::Pending => {
                        rt.host_mut().image_save = Some(save);
                        return Ok(false);
                    }
                    ImageProcessState::Failed(e) => anyhow::bail!("metafile texture: {e}"),
                    ImageProcessState::Ready(image) => {
                        anyhow::ensure!(image.client() == client, "foreign metafile image");
                        let [w, h] = image.size();
                        *bytes = bytes
                            .checked_add(crysirror_image::rgba_len(w, h)?)
                            .ok_or_else(|| anyhow::anyhow!("metafile texture size"))?;
                        anyhow::ensure!(*bytes <= 128 << 20, "metafile texture budget");
                        textures.push(image);
                        save.job = None;
                    }
                }
            }
            let next = record.texture_inputs().nth(textures.len()).cloned();
            if let Some(input) = next {
                save.job = Some(prepare(rt, input)?);
            } else {
                let size = *size;
                let record = std::mem::take(record);
                let textures = std::mem::take(textures);
                save.encoding = Some(pool(rt)?.spawn(move |cancel| {
                    cancel.check()?;
                    let emf = record.encode_emf_plus(size, &textures)?;
                    cancel.check()?;
                    Ok(emf)
                })?);
                save.destination = LayerImageDestination::File(std::mem::take(name));
            }
        }
    }
    rt.host_mut().image_save = Some(save);
    Ok(false)
}
