// SPDX-License-Identifier: MPL-2.0
//! wamsoft/resourceRW 4a2c872acc32a207362e490a67785f3751f63ca2.
//! ResourceReader and ResourceWriter own data snapshots. Metadata uses shared PE codecs.
mod metadata;
use crate::natives::{Rt, this_of};
use crysirror_resource::pe::{
    PeData, PeRawResource as Row, PeResourceName as Key, ResourceDirectoryFull,
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};

#[derive(Default)]
pub(crate) struct File {
    lang: u16,
    icon: Option<crysirror_resource::pe_metadata::IconDirectory>,
    version: Option<crysirror_resource::pe_metadata::VersionInfo>,
    open: Option<Document>,
}
struct Document {
    path: String,
    original: Option<Vec<u8>>,
    rows: Vec<(Key, Row)>,
    dirty: bool,
}
impl Document {
    fn bytes(&self) -> usize {
        self.original.as_ref().map_or(0, Vec::len)
            + self.rows.iter().map(|(_, r)| r.bytes.len()).sum::<usize>()
    }
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("resourceRW: {e}"))
}
fn key(v: &V) -> Result<Key> {
    match v {
        V::String(s) if !s.is_empty() && s.len() <= 1024 && !s.contains('\0') => {
            if let Some(id) = s.strip_prefix('#').and_then(|n| n.parse::<u16>().ok()) {
                return Ok(Key::Id(id.into()));
            }
            Ok(Key::Name(s.clone()))
        }
        V::Integer(n) => Ok(Key::Id(u16::try_from(*n).map_err(err)?.into())),
        _ => Err(err("invalid name or type")),
    }
}
fn equal(a: &Key, b: &Key) -> bool {
    match (a, b) {
        (Key::Name(a), Key::Name(b)) => a.eq_ignore_ascii_case(b),
        _ => a == b,
    }
}
fn value(k: &Key) -> V {
    match k {
        Key::Id(n) => V::Integer((*n).into()),
        Key::Name(s) => V::String(s.clone()),
    }
}
fn language(v: &V, sub: bool) -> Result<u16> {
    let V::String(s) = v else {
        return u16::try_from(v.to_integer()?).map_err(err);
    };
    let s = s.to_ascii_uppercase();
    let n = s
        .strip_prefix(if sub { "SUBLANG_" } else { "LANG_" })
        .unwrap_or(&s);
    Ok(match (sub, n) {
        (_, "NEUTRAL") => 0,
        (
            true,
            "DEFAULT"
            | "JAPANESE_JAPAN"
            | "CHINESE_TRADITIONAL"
            | "ENGLISH_US"
            | "KOREAN"
            | "GERMAN"
            | "FRENCH",
        ) => 1,
        (true, "SYS_DEFAULT" | "CHINESE_SIMPLIFIED" | "ENGLISH_UK") => 2,
        (true, "CHINESE_HONGKONG") => 3,
        (true, "CHINESE_SINGAPORE") => 4,
        (true, "CHINESE_MACAU") => 5,
        (false, "JAPANESE") => 17,
        (false, "CHINESE") => 4,
        (false, "ENGLISH") => 9,
        (false, "KOREAN") => 18,
        (false, "GERMAN") => 7,
        (false, "FRENCH") => 12,
        (false, "RUSSIAN") => 25,
        (false, "INVARIANT") => 127,
        _ => return Err(err("unknown language name")),
    })
}
fn arg(a: &[V], i: usize) -> Result<&V> {
    a.get(i).ok_or_else(TjsError::bad_param_count)
}
fn open(rt: &mut Rt, h: H, a: &[V], writer: bool) -> Result<V> {
    let path = arg(a, 0)?.to_tjs_string()?;
    let clean = writer && a.get(1).is_some_and(V::is_truthy);
    let bytes = rt.read_storage_binary(&path, "")?;
    let pe = PeData::parse(&bytes).map_err(err)?;
    let mut rows = vec![];
    let mut total = 0;
    if !clean {
        for kind in pe.resource_types().map_err(err)? {
            for row in pe.raw_resources(&kind, &|| Ok(())).map_err(err)? {
                total += row.bytes.len();
                if total > 32 * 1024 * 1024 || rows.len() >= 1024 {
                    return Err(err("resource limits"));
                }
                rows.push((kind.clone(), row));
            }
        }
    }
    let doc = Document {
        path,
        original: writer.then_some(bytes),
        rows,
        dirty: clean,
    };
    let files = &mut rt.host_mut().resource_files;
    let others = files
        .iter()
        .filter(|(k, _)| **k != h.0)
        .filter_map(|(_, f)| f.open.as_ref());
    if others.map(Document::bytes).sum::<usize>() + doc.bytes() > 96 * 1024 * 1024 {
        return Err(err("session byte limit"));
    }
    files
        .get_mut(&h.0)
        .ok_or_else(|| err("invalid instance"))?
        .open = Some(doc);
    Ok(V::Integer(h.0 as i64 + 1))
}
fn method(rt: &mut Rt, t: Option<H>, a: Vec<V>, op: &str, writer: bool) -> Result<V> {
    let h = this_of(rt, t, op)?;
    if op == "open" {
        return open(rt, h, &a, writer);
    }
    let file = rt
        .host()
        .resource_files
        .get(&h.0)
        .ok_or_else(|| err("invalid instance"))?;
    if op == "setLang" {
        let lang = language(arg(&a, 0)?, false)?
            | (a.get(1)
                .map(|v| language(v, true))
                .transpose()?
                .unwrap_or(0)
                << 10);
        rt.host_mut().resource_files.get_mut(&h.0).unwrap().lang = lang;
        return Ok(V::Integer(lang.into()));
    }
    if op == "close" || op == "finalize" {
        if writer
            && op == "close"
            && a.first().is_none_or(V::is_truthy)
            && let Some(d) = &file.open
            && d.dirty
        {
            let original = d.original.as_deref().ok_or_else(|| err("not a writer"))?;
            match PeData::parse(original).and_then(|pe| pe.with_resources(&d.rows)) {
                Ok(data) => {
                    let path = d.path.clone();
                    crate::binary_stream::commit(rt, &path, &data)?;
                }
                // No PE growth. Discard the entire edit and close normally,
                // without publishing even an unchanged copy to the save mount.
                Err(e) if e.is::<ResourceDirectoryFull>() => {}
                Err(e) => return Err(err(e)),
            }
        }
        rt.host_mut().resource_files.get_mut(&h.0).unwrap().open = None;
        return Ok(V::Void);
    }
    let Some(doc) = &file.open else {
        if op == "isExistentResource" {
            return Ok(V::Integer(0));
        }
        return Err(err("target not opened"));
    };
    if writer != doc.original.is_some() {
        return Err(err("incorrect resource object"));
    }
    let lang = file.lang;
    let rows = &doc.rows;
    if matches!(op, "enumTypes" | "enumNames" | "enumLangs") {
        let kind = if op == "enumTypes" {
            None
        } else {
            Some(key(arg(&a, 0)?)?)
        };
        let name = if op == "enumLangs" {
            Some(key(arg(&a, 1)?)?)
        } else {
            None
        };
        let mut keys = Vec::new();
        for (k, r) in rows {
            if kind.as_ref().is_some_and(|x| !equal(k, x))
                || name.as_ref().is_some_and(|x| !equal(&r.name, x))
            {
                continue;
            }
            let item = match op {
                "enumTypes" => k.clone(),
                "enumNames" => r.name.clone(),
                _ => Key::Id(r.language.into()),
            };
            if !keys.contains(&item) {
                keys.push(item);
            }
        }
        return Ok(V::Object(
            rt.alloc_array_object(keys.iter().map(value).collect()),
        ));
    }
    let kind = key(arg(&a, 0)?)?;
    let name = key(arg(&a, 1)?)?;
    let matches = |k: &Key, r: &Row| equal(k, &kind) && equal(&r.name, &name);
    let index = rows
        .iter()
        .position(|(k, r)| matches(k, r) && r.language == lang);
    if writer {
        let payload = match op {
            "clear" => None,
            "writeFromText" => {
                let text = arg(&a, 2)?.to_tjs_string()?;
                Some(if a.get(3).is_some_and(V::is_truthy) {
                    text.into_bytes()
                } else {
                    text.encode_utf16()
                        .chain([0])
                        .flat_map(u16::to_le_bytes)
                        .collect()
                })
            }
            "writeFromOctet" => {
                let V::Octet(bytes) = arg(&a, 2)? else {
                    return Err(err("expected octet"));
                };
                Some(bytes.clone())
            }
            "writeFromFile" => Some(rt.read_storage_binary(&arg(&a, 2)?.to_tjs_string()?, "")?),
            _ => return Err(err("unknown writer operation")),
        };
        let files = &mut rt.host_mut().resource_files;
        let used = files
            .values()
            .filter_map(|f| f.open.as_ref())
            .map(Document::bytes)
            .sum::<usize>();
        let d = files
            .get_mut(&h.0)
            .and_then(|f| f.open.as_mut())
            .ok_or_else(|| err("closed writer"))?;
        if let Some(bytes) = payload {
            let old = index.map_or(0, |i| d.rows[i].1.bytes.len());
            let size = d.rows.iter().map(|(_, r)| r.bytes.len()).sum::<usize>();
            if (index.is_none() && d.rows.len() >= 1024)
                || size - old + bytes.len() > 32 * 1024 * 1024
                || used - old + bytes.len() > 96 * 1024 * 1024
            {
                return Err(err("resource limits"));
            }
            if let Some(i) = index {
                d.rows[i].1.bytes = bytes
            } else {
                d.rows.push((
                    kind,
                    Row {
                        name,
                        language: lang,
                        bytes,
                    },
                ));
            }
        } else if let Some(i) = index {
            d.rows.remove(i);
        } else {
            return Err(err("resource not found"));
        }
        d.dirty = true;
        return Ok(V::Void);
    }
    let found = index.or_else(|| {
        if lang == 0 {
            rows.iter()
                .enumerate()
                .filter(|(_, (k, r))| matches(k, r))
                .min_by_key(|(_, (_, r))| match r.language {
                    0x411 => 0,
                    0x409 => 1,
                    _ => 2,
                })
                .map(|(i, _)| i)
        } else {
            None
        }
    });
    if op == "isExistentResource" {
        return Ok(V::Integer(found.is_some().into()));
    }
    let data = &rows[found.ok_or_else(|| err("resource not found"))?]
        .1
        .bytes;
    match op {
        "readToOctet" => Ok(V::Octet(data.clone())),
        "readToText" => {
            let text = if a.get(2).is_some_and(V::is_truthy) {
                std::str::from_utf8(data.split(|&n| n == 0).next().unwrap())
                    .map_err(err)?
                    .to_owned()
            } else {
                let units = data
                    .chunks_exact(2)
                    .map(|u| u16::from_le_bytes([u[0], u[1]]))
                    .take_while(|&n| n != 0)
                    .collect::<Vec<_>>();
                String::from_utf16(&units).map_err(err)?
            };
            Ok(V::String(text))
        }
        "readToFile" => {
            let path = arg(&a, 2)?.to_tjs_string()?;
            let bytes = data.clone();
            crate::binary_stream::commit(rt, &path, &bytes)?;
            Ok(V::Integer(bytes.len() as i64))
        }
        _ => Err(err("unknown reader operation")),
    }
}
pub(crate) fn install(rt: &mut Rt) {
    metadata::install(rt);
    for (name, id) in [
        ("Cursor", 1),
        ("Bitmap", 2),
        ("Icon", 3),
        ("Menu", 4),
        ("Dialog", 5),
        ("String", 6),
        ("FontDir", 7),
        ("Font", 8),
        ("Accelerator", 9),
        ("RcData", 10),
        ("MessageTable", 11),
        ("GroupCursor", 12),
        ("GroupIcon", 14),
        ("Version", 16),
        ("AniCursor", 21),
        ("AniIcon", 22),
        ("Html", 23),
    ] {
        rt.set_global_member(&format!("rt{name}"), V::Integer(id));
    }
    for (class, writer) in [("ResourceReader", false), ("ResourceWriter", true)] {
        let ctor = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, a: Vec<V>| {
            let h = t
                .map(|h| rt.bound_this(h).unwrap_or(h))
                .filter(|h| *h != rt.global_handle())
                .unwrap_or_else(|| rt.alloc_ordinary_object());
            let files = &mut rt.host_mut().resource_files;
            if files.len() >= 128 {
                return Err(err("instance limit"));
            }
            files.insert(h.0, File::default());
            if !matches!(a.first(), None | Some(V::Void))
                && let Err(e) = open(rt, h, &a, writer)
            {
                rt.host_mut().resource_files.remove(&h.0);
                return Err(e);
            }
            rt.add_object_class_info(h, class);
            let extra: &[&'static str] = if writer {
                &["clear", "writeFromText", "writeFromOctet", "writeFromFile"]
            } else {
                &[
                    "isExistentResource",
                    "readToText",
                    "readToOctet",
                    "readToFile",
                    "enumTypes",
                    "enumNames",
                    "enumLangs",
                ]
            };
            for op in ["open", "close", "finalize", "setLang"]
                .into_iter()
                .chain(extra.iter().copied())
            {
                rt.register_object_native(h, op, move |rt: &mut Rt, t, a| {
                    method(rt, t, a, op, writer)
                });
            }
            Ok(V::Object(h))
        });
        rt.add_object_class_info(ctor, class);
        rt.set_global_member(class, V::Object(ctor));
    }
}
