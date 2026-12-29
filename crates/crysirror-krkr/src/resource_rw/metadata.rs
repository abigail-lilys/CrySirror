// SPDX-License-Identifier: MPL-2.0
//! Wamsoft resourceRW 4a2c872a, ResourceRW.hpp helper classes.
use super::{File, H, Result, Rt, V, arg, err, this_of};
use crysirror_resource::pe_metadata::{IconDirectory, VersionInfo};
fn bytes(v: &V) -> Result<&[u8]> {
    match v {
        V::Octet(b) => Ok(b),
        _ => Err(err("expected octet")),
    }
}
fn file(rt: &mut Rt, h: H) -> Result<&mut File> {
    rt.host_mut()
        .resource_files
        .get_mut(&h.0)
        .ok_or_else(|| err("invalid resource instance"))
}
fn icon(rt: &mut Rt, h: H) -> Result<&mut IconDirectory> {
    file(rt, h)?.icon.as_mut().ok_or_else(|| err("not an icon"))
}
fn image_budget(rt: &Rt, h: H, new: usize) -> Result<()> {
    let others = rt
        .host()
        .resource_files
        .iter()
        .filter(|(k, _)| **k != h.0)
        .filter_map(|(_, f)| f.icon.as_ref())
        .map(IconDirectory::data_len)
        .sum::<usize>();
    if new > 64 * 1024 * 1024 - others {
        return Err(err("icon session limit"));
    }
    Ok(())
}
fn icon_op(rt: &mut Rt, h: H, a: &[V], op: &str, group: bool) -> Result<V> {
    match op {
        "fromOctet" => {
            let d = IconDirectory::parse(bytes(arg(a, 0)?)?, group).unwrap_or_default();
            image_budget(rt, h, d.data_len())?;
            let n = d.count();
            *icon(rt, h)? = d;
            Ok(V::Integer(n as i64))
        }
        "toOctet" => Ok(V::Octet(icon(rt, h)?.encode(group))),
        "fromIcon" => {
            let src = arg(a, 0)?
                .object_handle()
                .ok_or_else(|| err("expected icon"))?;
            let d = icon(rt, src)?.directory_only(true);
            let n = d.count();
            *icon(rt, h)? = d;
            Ok(V::Integer(n as i64))
        }
        "toIcon" => {
            let d = icon(rt, h)?.directory_only(false);
            let v = rt.construct(rt.global_member("ResourceIconImage"), vec![])?;
            *icon(
                rt,
                v.object_handle().ok_or_else(|| err("icon constructor"))?,
            )? = d;
            Ok(v)
        }
        _ => {
            let i = arg(a, 0)?.to_integer()? as usize;
            let d = icon(rt, h)?;
            Ok(match op {
                "getID" => V::Integer(d.id(i).unwrap_or(-1).into()),
                "setID" => V::Integer(d.set_id(i, arg(a, 1)?.to_integer()? as i32).into()),
                "getHotSpot" => {
                    if let Some([x, y]) = d.hotspot(i) {
                        V::Object(
                            rt.alloc_array_object(vec![V::Integer(x.into()), V::Integer(y.into())]),
                        )
                    } else {
                        V::Void
                    }
                }
                "setHotSpot" => V::Integer(
                    d.set_hotspot(
                        i,
                        arg(a, 1)?.to_integer()? as u16,
                        arg(a, 2)?.to_integer()? as u16,
                    )
                    .into(),
                ),
                "getImage" => d.image(i).map_or(V::Void, |b| V::Octet(b.to_vec())),
                "setImage" => {
                    let Some(old) = d.image(i) else {
                        return Ok(V::Integer(0));
                    };
                    let b = bytes(arg(a, 1)?)?;
                    let len = d.data_len() - old.len() + b.len();
                    image_budget(rt, h, len)?;
                    V::Integer(icon(rt, h)?.set_image(i, b.to_vec()).map_err(err)?.into())
                }
                _ => return Err(err("unknown icon operation")),
            })
        }
    }
}
fn version_op(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V> {
    let f = file(rt, h)?;
    if op == "fromOctet" {
        let Ok(v) = VersionInfo::parse(bytes(arg(a, 0)?)?) else {
            return Ok(V::Integer(0));
        };
        f.version = Some(v);
        return Ok(V::Integer(1));
    }
    if op == "getLangList" {
        let list = f
            .version
            .as_ref()
            .map(VersionInfo::languages)
            .unwrap_or_default();
        return Ok(V::Object(rt.alloc_array_object(
            list.into_iter().map(|v| V::Integer(v.into())).collect(),
        )));
    }
    let Some(mut v) = f.version.clone() else {
        return Ok(if op == "toOctet" {
            V::Void
        } else {
            V::Integer(0)
        });
    };
    let lang = |i| -> Result<u32> { Ok(arg(a, i)?.to_integer()? as u32) };
    let changed = match op {
        "toOctet" => return Ok(V::Octet(v.encode().map_err(err)?)),
        "changeInfo" => v.change_info(
            &arg(a, 0)?.to_tjs_string()?,
            arg(a, 1)?.to_integer()? as u64,
        ),
        "changeString" => v.change_string(
            &arg(a, 0)?.to_tjs_string()?,
            &arg(a, 1)?.to_tjs_string()?,
            lang(2)?,
        ),
        "addLang" => v.change_language(None, Some(lang(0)?)),
        "removeLang" => v.change_language(Some(lang(0)?), None),
        "copyLang" => v.change_language(Some(lang(0)?), Some(lang(1)?)),
        _ => return Err(err("unknown version operation")),
    };
    if changed {
        // Validate all WORD lengths before committing the changed tree.
        v.encode().map_err(err)?;
        f.version = Some(v);
    }
    Ok(V::Integer(changed.into()))
}
pub(super) fn install(rt: &mut Rt) {
    for class in [
        "ResourceIconImage",
        "ResourceIconGroup",
        "ResourceVersionInfo",
    ] {
        let group = class == "ResourceIconGroup";
        let version = class == "ResourceVersionInfo";
        let ctor = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, a: Vec<V>| {
            let h = t
                .map(|h| rt.bound_this(h).unwrap_or(h))
                .filter(|h| *h != rt.global_handle())
                .unwrap_or_else(|| rt.alloc_ordinary_object());
            if rt.host().resource_files.len() >= 128 {
                return Err(err("instance limit"));
            }
            let mut f = File::default();
            if version {
                if let Some(V::Integer(lang)) = a.first() {
                    f.version = Some(VersionInfo::new(*lang as u32));
                }
            } else {
                let d = match a.first() {
                    Some(V::Octet(b)) => IconDirectory::parse(b, group).unwrap_or_default(),
                    Some(v) if group && v.object_handle().is_some() => {
                        icon(rt, v.object_handle().unwrap())?.directory_only(true)
                    }
                    _ => IconDirectory::default(),
                };
                image_budget(rt, h, d.data_len())?;
                f.icon = Some(d);
            }
            rt.host_mut().resource_files.insert(h.0, f);
            rt.add_object_class_info(h, class);
            let methods: &[&'static str] = if version {
                &[
                    "changeInfo",
                    "changeString",
                    "addLang",
                    "removeLang",
                    "copyLang",
                    "getLangList",
                ]
            } else if group {
                &["fromIcon", "toIcon"]
            } else {
                &[
                    "getID",
                    "setID",
                    "getHotSpot",
                    "setHotSpot",
                    "getImage",
                    "setImage",
                ]
            };
            for op in ["fromOctet", "toOctet"]
                .into_iter()
                .chain(methods.iter().copied())
            {
                rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
                    let h = this_of(rt, t, op)?;
                    if version {
                        version_op(rt, h, &a, op)
                    } else {
                        icon_op(rt, h, &a, op, group)
                    }
                });
            }
            if !group && !version {
                for key in ["count", "isCursor"] {
                    rt.register_object_native_property(
                        h,
                        key,
                        move |rt, t| {
                            let h = this_of(rt, t, key)?;
                            let d = icon(rt, h)?;
                            Ok(V::Integer(if key == "count" {
                                d.count() as i64
                            } else {
                                d.is_cursor().into()
                            }))
                        },
                        move |rt, t, v| {
                            if key == "count" {
                                return Err(err("read-only icon count"));
                            }
                            let h = this_of(rt, t, key)?;
                            icon(rt, h)?.set_cursor(v.is_truthy());
                            Ok(())
                        },
                    );
                }
            }
            Ok(V::Object(h))
        });
        rt.add_object_class_info(ctor, class);
        rt.set_global_member(class, V::Object(ctor));
    }
}
