// SPDX-License-Identifier: MPL-2.0
//! Magick++ Blob values are immutable snapshots. No native data pointer.
use super::*;
use pixel_edit::profiles::Profiles;
fn blob(rt: &mut Rt, data: Vec<u8>) -> V {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "Blob");
    let len = data.len() as i64;
    rt.set_object_member(h, "__blob", V::Octet(data));
    rt.register_object_native_property(h, "length", move |_, _| Ok(V::Integer(len)), read_only);
    V::Object(h)
}
pub(super) fn install(rt: &mut Rt, module: H) {
    let c = rt.alloc_native_constructor(|rt: &mut Rt, _, _| Ok(blob(rt, vec![])));
    rt.set_object_member(module, "Blob", V::Object(c));
}
fn key(s: &str) -> String {
    let name = s.to_ascii_uppercase();
    format!("__profile:{}", if name == "ICM" { "ICC" } else { &name })
}
fn bytes(rt: &Rt, h: H, name: &str) -> Vec<u8> {
    if let V::Octet(b) = rt.object_member(h, &key(name)) {
        b
    } else {
        vec![]
    }
}
fn set(rt: &mut Rt, h: H, name: &str, v: V) -> Result<()> {
    let b = v.object_handle().ok_or_else(TjsError::invalid_param)?;
    if !rt.object_class_infos(b).iter().any(|s| s == "Blob") {
        return Err(TjsError::invalid_type());
    }
    let V::Octet(data) = rt.object_member(b, "__blob") else {
        return Err(TjsError::invalid_type());
    };
    if name.is_empty() || name.len() > 128 || data.len() > 8 << 20 {
        return Err(TjsError::invalid_param());
    }
    if data.is_empty() {
        if name == "*" {
            clear(rt, h)
        } else {
            rt.delete_object_member(h, &key(name));
        }
    } else {
        rt.set_object_member(h, key(name), V::Octet(data));
    }
    Ok(())
}
fn clear(rt: &mut Rt, h: H) {
    for (k, _) in rt.object_members(h) {
        if k.starts_with("__profile:") {
            rt.delete_object_member(h, &k);
        }
    }
}
pub(super) fn copy(rt: &mut Rt, src: H, dest: H) {
    for (k, v) in rt.object_members(src) {
        if k.starts_with("__profile:") || k.starts_with("__attr:") || k.starts_with("__def:") {
            rt.set_object_member(dest, k, v);
        }
    }
}
pub(super) fn load(rt: &mut Rt, h: H, data: &[u8]) {
    clear(rt, h);
    // Bad optional metadata cannot invalidate an already decoded frame.
    if let Ok(p) = Profiles::read(data) {
        for (name, v) in [("ICC", p.icc), ("EXIF", p.exif), ("IPTC", p.iptc)] {
            if !v.is_empty() {
                rt.set_object_member(h, key(name), V::Octet(v));
            }
        }
    }
}
pub(super) fn write(rt: &mut Rt, h: H, file: &str, quality: i64) -> Result<()> {
    let p = Profiles {
        icc: bytes(rt, h, "ICC"),
        exif: bytes(rt, h, "EXIF"),
        iptc: bytes(rt, h, "IPTC"),
    };
    if p == Profiles::default() {
        return crate::plugin_images::write(rt, h, file, quality);
    }
    let s = image(rt, h)?;
    let out = match file
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => p.png(s),
        "jpg" | "jpeg" => p.jpeg(s, quality.clamp(1, 100) as u8),
        _ => return crate::plugin_images::write(rt, h, file, quality),
    }
    .map_err(error)?;
    crate::binary_stream::commit(rt, file, &out)
}
pub(super) fn attach(rt: &mut Rt, h: H) {
    for (name, k) in [
        ("exifProfile", "EXIF"),
        ("iccColorProfile", "ICC"),
        ("iptcProfile", "IPTC"),
    ] {
        rt.register_object_native_property(
            h,
            name,
            move |rt, _| Ok(blob(rt, bytes(rt, h, k))),
            move |rt, _, v| set(rt, h, k, v),
        );
    }
    rt.register_object_native(h, "getProfile", move |rt: &mut Rt, _, a: Vec<V>| {
        let k = string(&a, 0, "getProfile")?;
        Ok(blob(rt, bytes(rt, h, &k)))
    });
    rt.register_object_native(h, "setProfile", move |rt: &mut Rt, _, a: Vec<V>| {
        set(
            rt,
            h,
            &string(&a, 0, "setProfile")?,
            a.get(1).ok_or_else(TjsError::bad_param_count)?.clone(),
        )?;
        Ok(V::Void)
    });
}
