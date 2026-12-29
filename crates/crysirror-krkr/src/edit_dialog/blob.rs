// SPDX-License-Identifier: MPL-2.0
//! The plugin uses byte offsets in a 32-bit buffer. Pointer-shaped values
//! identify a live buffer or a text slot in this client, never process memory.
use super::*;
use std::collections::BTreeMap;
#[derive(Default)]
pub(crate) struct Blobs {
    next: u32,
    views: BTreeMap<ObjectHandle, View>,
    owners: BTreeMap<u32, ObjectHandle>,
    tickets: BTreeMap<ObjectHandle, u32>,
    // TJS strings and octets are values. Keep a small ring of snapshots
    // live until the caller has converted the ticket to a Blob.
    pinned: std::collections::VecDeque<(ObjectHandle, usize)>,
}
impl Blobs {
    pub(crate) fn invalidate(&mut self, h: ObjectHandle) {
        self.views.remove(&h);
        self.views.retain(|_, view| view.layer != h);
        if let Some(ticket) = self.tickets.remove(&h) {
            self.owners.remove(&ticket);
            self.pinned.retain(|(owner, _)| *owner != h)
        }
    }
    pub(crate) fn roots(&self, out: &mut Vec<ObjectHandle>) {
        out.extend(self.pinned.iter().map(|e| e.0));
    }
    pub(crate) fn pin(&mut self, h: ObjectHandle, len: usize) {
        while self.pinned.len() >= 64
            || self.pinned.iter().map(|e| e.1).sum::<usize>() + len > 8 << 20
        {
            if self.pinned.pop_front().is_none() {
                break;
            }
        }
        self.pinned.push_back((h, len));
    }
}
fn invalid() -> TjsError {
    TjsError::runtime("WIN32Dialog.Blob: invalid buffer or offset")
}
pub(crate) fn create(rt: &mut Rt, h: ObjectHandle, size: i64) -> Result<()> {
    let n = usize::try_from(size).map_err(|_| invalid())?;
    let blobs = &mut rt.host_mut().dialog_blobs;
    if n > 4 << 20 || blobs.owners.len() >= 4096 {
        return Err(invalid());
    }
    blobs.next = blobs
        .next
        .checked_add(1)
        .filter(|n| *n <= 0x7fff_ffff)
        .ok_or_else(invalid)?;
    let ticket = blobs.next;
    blobs.invalidate(h);
    blobs.owners.insert(ticket, h);
    blobs.tickets.insert(h, ticket);
    rt.set_object_member(h, "__blobId", Variant::Integer(ticket.into()));
    rt.set_object_member(h, "data", Variant::Octet(vec![0; n]));
    Ok(())
}
fn lookup(rt: &Rt, token: i64) -> Result<ObjectHandle> {
    let token = u32::try_from(token).map_err(|_| invalid())?;
    rt.host()
        .dialog_blobs
        .owners
        .get(&token)
        .copied()
        .filter(|h| rt.object_valid(*h))
        .ok_or_else(invalid)
}
pub(crate) fn refer(rt: &mut Rt, _: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    Ok(Variant::Object(lookup(rt, args[0].to_integer()?)?))
}
pub(crate) fn pointer(rt: &mut Rt, this: Option<ObjectHandle>) -> Result<Variant> {
    Ok(rt.object_member(this_of(rt, this, "Blob.pointer")?, "__blobId"))
}
fn read_text(rt: &Rt, h: ObjectHandle, bytes: &[u8]) -> Result<String> {
    let token = u32::from_le_bytes(bytes.try_into().map_err(|_| invalid())?);
    if token == 0 {
        return Ok(String::new());
    }
    match rt.object_member(h, &format!("__blobText{token}")) {
        Variant::String(s) => Ok(s),
        _ if token < 0x80000000 => {
            let ptr = lookup(rt, token.into())?;
            let Variant::Octet(data) = rt.object_member(ptr, "data") else {
                return Err(invalid());
            };
            let units = data
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|&n| n != 0);
            Ok(char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect())
        }
        _ => Err(invalid()),
    }
}
pub(crate) fn access(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant> {
    let h = this_of(rt, this, "WIN32Dialog.Blob")?;
    let pos = usize::try_from(args[0].to_integer()?).map_err(|_| invalid())?;
    let kind = &name[3..];
    let width = match kind {
        "Byte" => 1,
        "Word" => 2,
        "DWordLong" => 8,
        _ => 4,
    };
    if let Some(view) = rt.host().dialog_blobs.views.get(&h).copied() {
        if kind == "Text" {
            return Err(invalid());
        }
        return view.access(
            rt,
            pos,
            width,
            if name.starts_with("get") {
                None
            } else {
                Some(args[1].to_integer()?)
            },
        );
    }
    let Variant::Octet(mut data) = rt.object_member(h, "data") else {
        return Err(invalid());
    };
    let slot = data
        .get_mut(pos..pos.checked_add(width).ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    if name.starts_with("get") {
        if kind == "Text" {
            return Ok(Variant::String(read_text(rt, h, slot)?));
        }
        let mut bytes = [0; 8];
        bytes[..width].copy_from_slice(slot);
        return Ok(Variant::Integer(i64::from_le_bytes(bytes)));
    }
    if kind == "Text" {
        let token = 0x80000000u32 | pos as u32;
        let text = args[1].to_tjs_string()?;
        if text.len() > 65536 {
            return Err(invalid());
        }
        rt.set_object_member(h, format!("__blobText{token}"), Variant::String(text));
        slot.copy_from_slice(&token.to_le_bytes())
    } else {
        slot.copy_from_slice(&args[1].to_integer()?.to_le_bytes()[..width]);
    }
    rt.set_object_member(h, "data", Variant::Octet(data));
    Ok(Variant::Void)
}

pub(super) fn write(rt: &mut Rt, token: i64, bytes: &[u8]) -> Result<()> {
    let h = lookup(rt, token)?;
    let Variant::Octet(mut data) = rt.object_member(h, "data") else {
        return Err(invalid());
    };
    data.get_mut(..bytes.len())
        .ok_or_else(invalid)?
        .copy_from_slice(bytes);
    rt.set_object_member(h, "data", Variant::Octet(data));
    Ok(())
}

pub(super) fn word(rt: &Rt, token: i64) -> Result<u16> {
    let h = lookup(rt, token)?;
    let Variant::Octet(bytes) = rt.object_member(h, "data") else {
        return Err(invalid());
    };
    let [lo, hi, ..] = bytes.as_slice() else {
        return Err(invalid());
    };
    Ok(u16::from_le_bytes([*lo, *hi]))
}

pub(super) fn bytes(rt: &Rt, token: i64) -> Result<Vec<u8>> {
    let h = lookup(rt, token)?;
    let Variant::Octet(bytes) = rt.object_member(h, "data") else {
        return Err(invalid());
    };
    Ok(bytes)
}
pub(super) fn fields(rt: &Rt, token: i64) -> Result<Vec<u32>> {
    let h = lookup(rt, token)?;
    let Variant::Octet(data) = rt.object_member(h, "data") else {
        return Err(invalid());
    };
    Ok(data
        .chunks_exact(4)
        .take(64)
        .map(|p| u32::from_le_bytes(p.try_into().unwrap()))
        .collect())
}
pub(super) fn string_field(rt: &Rt, token: i64, ptr: u32, ansi: bool) -> Result<String> {
    let h = lookup(rt, token)?;
    if !ansi || ptr == 0 || ptr >= 0x80000000 {
        return read_text(rt, h, &ptr.to_le_bytes());
    }
    let target = lookup(rt, ptr.into())?;
    let Variant::Octet(data) = rt.object_member(target, "data") else {
        return Err(invalid());
    };
    let end = data.iter().position(|&v| v == 0).unwrap_or(data.len());
    Ok(encoding_rs::SHIFT_JIS.decode(&data[..end]).0.into_owned())
}
pub(super) fn put_field(
    rt: &mut Rt,
    token: i64,
    pos: usize,
    ptr: u32,
    cap: u32,
    ansi: bool,
    text: &str,
) -> Result<i64> {
    if ptr >= 0x80000000 {
        let h = lookup(rt, token)?;
        access(
            rt,
            Some(h),
            vec![Variant::Integer(pos as i64), Variant::String(text.into())],
            "setText",
        )?;
        return Ok(text.encode_utf16().count() as i64);
    }
    if cap == 0 || ptr == 0 {
        return Ok(0);
    }
    let max = (cap - 1) as usize;
    if ansi {
        let mut data = Vec::new();
        for c in text.chars() {
            let mut buf = [0; 4];
            let bytes = encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut buf)).0;
            if data.len() + bytes.len() > max {
                break;
            }
            data.extend_from_slice(&bytes);
        }
        let n = data.len();
        data.push(0);
        write(rt, ptr.into(), &data)?;
        Ok(n as i64)
    } else {
        let mut data = Vec::new();
        for c in text.chars() {
            if data.len() / 2 + c.len_utf16() > max {
                break;
            }
            data.extend(
                c.encode_utf16(&mut [0; 2])
                    .iter()
                    .flat_map(|v| v.to_le_bytes()),
            );
        }
        let n = data.len() / 2;
        data.extend([0; 2]);
        write(rt, ptr.into(), &data)?;
        Ok(n as i64)
    }
}

// LayerIntf.cpp exposes scanline zero, not a copy. A ticket is tied to the
// layer, plane, access mode and extent. The portable layout is top-down BGRA
// (one byte per label for province); pitch is the actual byte stride.
#[derive(Clone, Copy)]
struct View {
    layer: ObjectHandle,
    province: bool,
    write: bool,
    size: [u32; 2],
}

fn extent(rt: &Rt, h: ObjectHandle, province: bool) -> Result<Option<[u32; 2]>> {
    let l = rt.host().layer(h)?;
    let present = if province {
        l.province_allocated
    } else {
        l.has_image
    };
    Ok((present && l.image_width > 0 && l.image_height > 0)
        .then_some([l.image_width as u32, l.image_height as u32]))
}

pub(crate) fn layer_buffers(rt: &mut Rt, class: ObjectHandle) {
    for (property, province, write, pitch) in [
        ("mainImageBuffer", false, false, false),
        ("mainImageBufferForWrite", false, true, false),
        ("mainImageBufferPitch", false, false, true),
        ("provinceImageBuffer", true, false, false),
        ("provinceImageBufferForWrite", true, true, false),
        ("provinceImageBufferPitch", true, false, true),
    ] {
        rt.register_object_native_property(
            class,
            property,
            move |rt, t| {
                let layer = this_of(rt, t, property)?;
                let Some(size) = extent(rt, layer, province)? else {
                    return Ok(Variant::Integer(0));
                };
                if pitch {
                    return Ok(Variant::Integer(
                        i64::from(size[0]) * if province { 1 } else { 4 },
                    ));
                }
                if write {
                    rt.host_mut().layer_mut(layer)?.image_modified = true;
                }
                let key = format!("__{property}");
                if let Variant::Object(h) = rt.object_member(layer, &key) {
                    let blobs = &rt.host().dialog_blobs;
                    if blobs.views.get(&h).is_some_and(|v| {
                        v.layer == layer
                            && v.write == write
                            && v.province == province
                            && v.size == size
                    }) && rt.object_valid(h)
                    {
                        return Ok(Variant::Integer(blobs.tickets[&h].into()));
                    }
                }
                let h = rt.alloc_ordinary_object();
                rt.add_object_class_info(h, "Blob");
                crate::plugin_ports::win32_dialog::install_blob_members(rt, h);
                create(rt, h, 0)?;
                rt.host_mut().dialog_blobs.views.insert(
                    h,
                    View {
                        layer,
                        province,
                        write,
                        size,
                    },
                );
                rt.set_object_member(layer, key, Variant::Object(h));
                pointer(rt, Some(h))
            },
            crate::natives::read_only,
        );
    }
}
impl View {
    fn access(self, rt: &mut Rt, pos: usize, width: usize, value: Option<i64>) -> Result<Variant> {
        if value.is_some() && !self.write {
            return Err(TjsError::access_denied());
        }
        if extent(rt, self.layer, self.province)? != Some(self.size) {
            return Err(invalid());
        }
        let [w, h] = self.size;
        let len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(if self.province { 1 } else { 4 }))
            .ok_or_else(invalid)?;
        if pos.checked_add(width).is_none_or(|end| end > len) {
            return Err(invalid());
        }
        let mut bytes = value.unwrap_or_default().to_le_bytes();
        if self.province {
            // At most eight bytes, including unaligned accesses across rows.
            let client = rt.host().client;
            for (i, b) in bytes[..width].iter_mut().enumerate() {
                let p = pos + i;
                let rect = [(p % w as usize) as u32, (p / w as usize) as u32, 1, 1];
                if value.is_some() {
                    crate::province_ex::paint(rt, self.layer, rect, vec![*b])?;
                } else {
                    *b = rt
                        .host()
                        .layer(self.layer)?
                        .regions
                        .labels(client, rect)
                        .map_err(|e| TjsError::runtime(e.to_string()))?[0]
                        as u8;
                }
            }
        } else {
            let (size, rgba) = crate::province_ex::pixels(rt, self.layer, "Layer.mainImageBuffer")?;
            if self.size != size || len != rgba.len() {
                return Err(invalid());
            }
            let offset = |i: usize| (i & !3) + [2, 1, 0, 3][i % 4];
            if value.is_some() {
                let mut rgba = rgba.to_vec();
                for i in 0..width {
                    rgba[offset(pos + i)] = bytes[i];
                }
                let image = crysirror_core::image_processing::RgbaImage::new(
                    crysirror_core::state::ClientId(rt.host().client),
                    size,
                    rgba.into(),
                )
                .map_err(|e| TjsError::runtime(e.to_string()))?;
                crate::image_api::queue_chain(
                    rt,
                    self.layer,
                    crysirror_core::image_processing::ImageInput::Resource(std::sync::Arc::new(
                        image,
                    )),
                    vec![],
                )?;
            } else {
                for i in 0..width {
                    bytes[i] = rgba[offset(pos + i)];
                }
            }
        }
        Ok(if value.is_some() {
            Variant::Void
        } else {
            Variant::Integer(i64::from_le_bytes(bytes))
        })
    }
}
