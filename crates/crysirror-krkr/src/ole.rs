// SPDX-License-Identifier: MPL-2.0
//! WIN32OLE dispatch (krkr2 dec49af9, win32ole/main.cpp) and the class
//! factories described in krkr2_extra_plugin a2b1f666 oleclass/manual.tjs.
//! No registry, native automation objects, process launch or arbitrary paths.
mod ado;
mod files;
mod constants;
mod dom;
pub(crate) use dom::DomState;
mod text;
use crate::natives::{Rt, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
pub(crate) use text::TextFile;

/// Registers an instance property whose accessors receive the instance.
/// An unbound property member is read with the caller frame's `this`
/// (`TJS_SELECT_OBJTHIS`), so the member is stored bound to `h`, as the
/// reference's native instances bind theirs (`tjsNative.cpp:343-360`).
fn instance_property<G, S>(rt: &mut Rt, h: H, name: &'static str, get: G, set: S)
where
    G: Fn(&mut Rt, Option<H>) -> Result<V> + Send + Sync + 'static,
    S: Fn(&mut Rt, Option<H>, V) -> Result<()> + Send + Sync + 'static,
{
    let property = rt.register_object_native_property(h, name, get, set);
    rt.set_object_member(h, name, V::Closure(crysirror_tjs2::runtime::Closure::new(property, Some(h))));
}

#[derive(Clone, Copy)]
enum Kind {
    Shell,
    FileSystem,
    RegExp,
    Dictionary,
    Stream,
    Dom,
    Http,
}
fn kind(name: &str) -> Option<Kind> {
    Some(match name.to_ascii_lowercase().as_str() {
        "wscript.shell" | "wscript.shell.1" | "{72c24dd5-d70a-438b-8a42-98424b88afb8}" => Kind::Shell,
        "scripting.filesystemobject" | "{0d43fe01-f093-11cf-8940-00a0c9054228}" => Kind::FileSystem,
        "vbscript.regexp" | "vbscript.regexp.55" => Kind::RegExp,
        "scripting.dictionary" | "{ee09b103-97e0-11cf-978f-00a02463e06f}" => Kind::Dictionary,
        "adodb.stream" | "{00000566-0000-0010-8000-00aa006d2ea4}" => Kind::Stream,
        "{2933bf90-7b36-11d2-b20e-00c04f983e60}"
        | "{88d96a05-f192-11d4-a65f-0040963251e5}"
        | "microsoft.xmldom"
        | "msxml2.domdocument"
        | "msxml2.domdocument.3.0"
        | "msxml2.domdocument.6.0" => Kind::Dom,
        "microsoft.xmlhttp" | "msxml2.xmlhttp" | "msxml2.xmlhttp.3.0" | "msxml2.xmlhttp.6.0" => {
            Kind::Http
        }
        _ => return None,
    })
}
fn error(s: &str) -> TjsError {
    TjsError::runtime(format!("WIN32OLE: {s}"))
}
fn arg(a: &[V], n: usize) -> Result<&V> {
    a.get(n).ok_or_else(TjsError::bad_param_count)
}
pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    crate::offline_plugins::install_win32ole(rt);
    let scripts = rt
        .global_member("Scripts")
        .object_handle()
        .ok_or_else(|| error("Scripts unavailable"))?;
    for (name, base) in [
        ("createOleClass", "WIN32OLE"),
        ("createActiveXClass", "ActiveX"),
    ] {
        rt.register_object_native(scripts, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let prog = arg(&a, 0)?.to_tjs_string()?;
            if base == "WIN32OLE" && kind(&prog).is_none() {
                return Err(error("unregistered ProgID"));
            }
            let ctor = rt.alloc_native_constructor(move |rt: &mut Rt, _, mut args: Vec<V>| {
                args.insert(0, V::String(prog.clone()));
                rt.construct(rt.global_member(base), args)
            });
            Ok(V::Object(ctor))
        });
    }
    Ok(())
}
pub(crate) fn bind(rt: &mut Rt, h: H, prog: &str) -> Result<bool> {
    let Some(k) = kind(prog) else {
        return Ok(false);
    };
    let (methods, props): (&[&'static str], &[&'static str]) = match k {
        Kind::Shell => (&["RegRead", "RegWrite", "RegDelete", "ExpandEnvironmentStrings"], &[]),
        Kind::FileSystem => (
            &[
                "BuildPath",
                "GetFileName",
                "GetBaseName",
                "GetExtensionName",
                "GetParentFolderName",
                "FileExists",
                "FolderExists",
                "GetFolder",
                "GetFile",
                "GetAbsolutePathName",
                "CreateTextFile",
                "OpenTextFile",
                "CopyFile",
                "MoveFile",
                "DeleteFile",
            ],
            &[],
        ),
        Kind::RegExp => (
            &["Test", "Replace", "Execute"],
            &["Pattern", "Global", "IgnoreCase", "Multiline"],
        ),
        Kind::Dictionary => {
            let entries = rt.alloc_array_object(vec![]);
            rt.set_object_member(h, "__ole_entries", V::Object(entries));
            rt.set_object_member(h, "__ole_compare", V::Integer(0));
            (
                &[
                    "Add",
                    "Item",
                    "Exists",
                    "Remove",
                    "RemoveAll",
                    "Keys",
                    "Items",
                ],
                &["CompareMode", "Count"],
            )
        }
        Kind::Stream => {
            if rt.host().ole_streams.len() >= 128 {
                return Err(error("stream limit"));
            }
            rt.host_mut().ole_streams.insert(
                h.0,
                Stream {
                    data: vec![],
                    pos: 0,
                    open: false,
                    ty: 2,
                    charset: "Unicode".into(),
                    separator: -1,
                },
            );
            (
                &[
                    "Open",
                    "Close",
                    "Read",
                    "Write",
                    "ReadText",
                    "SkipLine",
                    "CopyTo",
                    "WriteText",
                    "SetEOS",
                    "LoadFromFile",
                    "SaveToFile",
                ],
                &[
                    "Type",
                    "Position",
                    "State",
                    "EOS",
                    "Size",
                    "Charset",
                    "LineSeparator",
                ],
            )
        }
        Kind::Dom => {
            rt.host_mut().ole_dom.attach(h)?;
            (dom::METHODS, dom::PROPS)
        }
        Kind::Http => {
            crate::http_plugin::xhr::attach(rt, h, true);
            (
                &[
                    "open",
                    "send",
                    "abort",
                    "setRequestHeader",
                    "getResponseHeader",
                    "executeCallback",
                ],
                &[
                    "readyState",
                    "status",
                    "statusText",
                    "responseText",
                    "responseBody",
                ],
            )
        }
    };
    if !matches!(k, Kind::Http) {
        for &name in methods {
            rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, name)?;
                dispatch(rt, h, k, name, false, &a)
            });
        }
        for &name in props {
            instance_property(
                rt,
                h,
                name,
                move |rt, t| {
                    let h = this_of(rt, t, name)?;
                    dispatch(rt, h, k, name, false, &[])
                },
                move |rt, t, v| {
                    let h = this_of(rt, t, name)?;
                    dispatch(rt, h, k, name, true, &[v]).map(drop)
                },
            );
        }
    }
    if !matches!(k,Kind::Http) {
        rt.register_object_native(h,"getConstant",move |rt:&mut Rt,t,a:Vec<V>| {
            let owner=this_of(rt,t,"WIN32OLE.getConstant")?;
            let target=match a.first() {
                None|Some(V::Void)=>owner,
                Some(V::Null)=>return Ok(V::Void),
                Some(v)=>v.object_handle().ok_or_else(TjsError::invalid_param)?
            };
            if !rt.object_valid(target){return Err(error("invalid constant target"))}
            // win32ole/main.cpp getConstant(ITypeLib*, target) uses a raw
            // property write. Only expose enums of the local automation type.
            for &(name,value) in constants::values(k) {
                rt.set_object_member(target,name,V::Integer(value));
            }
            Ok(V::Void)
        });
    }
    for op in ["invoke", "get", "set"] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, mut a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let name = arg(&a, 0)?.to_tjs_string()?;
            a.remove(0);
            if matches!(k, Kind::Http) {
                if op != "set" {
                    if let Some(&p) = props.iter().find(|p| p.eq_ignore_ascii_case(&name)) {
                        return rt.resolve_object_member(h, p);
                    }
                    if let Some(&m) = methods.iter().find(|m| m.eq_ignore_ascii_case(&name)) {
                        return rt.call_object_method(h, m, a);
                    }
                }
                return Err(error("unknown XMLHTTP member"));
            }
            dispatch(rt, h, k, &name, op == "set", &a)
        });
    }
    Ok(true)
}
fn dispatch(rt: &mut Rt, h: H, k: Kind, name: &str, set: bool, a: &[V]) -> Result<V> {
    let n = name.to_ascii_lowercase();
    if matches!(k, Kind::Shell) {
        if set {return Err(error("unknown shell property"))}
        if n=="expandenvironmentstrings"{
            return crate::plugin_ports::window_ex::system_expand_env_string(rt,None,a.to_vec())
        }
        return crate::system_ex::shell_registry(rt,&n,a)
    }
    if matches!(k, Kind::Dom) {
        return dom::dispatch(rt, h, &n, set, a);
    }
    if matches!(k, Kind::FileSystem) && !set {
        return filesystem(rt, &n, a);
    }
    if matches!(k, Kind::RegExp) {
        return regexp(rt, h, &n, set, a);
    }
    if matches!(k, Kind::Stream) {
        return stream(rt, h, &n, set, a);
    }
    // TJS owns the array so object/closure values participate in normal GC,
    // including dictionaries that reference themselves.
    let array = rt
        .object_member(h, "__ole_entries")
        .object_handle()
        .ok_or_else(|| error("invalid dictionary"))?;
    let mode = rt.object_member(h, "__ole_compare").to_integer()?;
    let pairs = rt
        .array_elements(array)
        .ok_or_else(|| error("invalid entries"))?;
    if !pairs.len().is_multiple_of(2) {
        return Err(error("invalid entries"));
    }
    let find = |key: &V| {
        pairs
            .chunks_exact(2)
            .position(|p| match (&p[0], key) {
                (V::String(a), V::String(b)) if mode == 1 => a.to_lowercase() == b.to_lowercase(),
                (a, b) => a.discern_eq(b),
            })
            .map(|i| 2 * i)
    };
    match (n.as_str(), set) {
        ("count", false) => return Ok(V::Integer((pairs.len() / 2) as i64)),
        ("comparemode", false) => return Ok(V::Integer(mode)),
        ("comparemode", true) => {
            let v = arg(a, 0)?.to_integer()?;
            if !pairs.is_empty() || !(0..=1).contains(&v) {
                return Err(error("invalid CompareMode"));
            }
            rt.set_object_member(h, "__ole_compare", V::Integer(v));
        }
        ("keys" | "items", false) => {
            let values = pairs
                .iter()
                .skip(usize::from(n == "items"))
                .step_by(2)
                .cloned()
                .collect();
            return Ok(V::Object(rt.alloc_array_object(values)));
        }
        ("removeall", false) => {
            rt.array_clear(array);
        }
        ("exists", false) => return Ok(V::Integer(find(arg(a, 0)?).is_some().into())),
        ("item", _) | ("add" | "remove", false) | ("key", true) => {
            let key = arg(a, 0)?;
            let idx = find(key);
            if n == "item"
                && !set
                && a.len() == 1
                && let Some(i) = idx
            {
                return Ok(pairs[i + 1].clone());
            }
            if n == "add" && idx.is_some() {
                return Err(error("duplicate key"));
            }
            let value = if n == "remove" || (n == "item" && !set && a.len() == 1) {
                V::Void
            } else {
                arg(a, 1)?.clone()
            };
            if let Some(i) = idx {
                if n == "key" && find(&value).is_some_and(|j| j != i) {
                    return Err(error("duplicate key"));
                }
                let mut changed = pairs.to_vec();
                match n.as_str() {
                    "remove" => {
                        changed.drain(i..i + 2);
                    }
                    "key" => changed[i] = value,
                    _ => changed[i + 1] = value,
                }
                rt.array_clear(array);
                for v in changed {
                    rt.array_push(array, v);
                }
            } else {
                if matches!(n.as_str(), "remove" | "key") {
                    return Err(error("missing key"));
                }
                if pairs.len() >= 131072 {
                    return Err(error("dictionary limit"));
                }
                rt.array_push(array, key.clone());
                rt.array_push(array, value);
            }
        }
        _ => return Err(error("unknown or read-only Dictionary member")),
    }
    Ok(V::Void)
}
pub(crate) struct Stream {
    data: Vec<u8>,
    pos: usize,
    open: bool,
    ty: i64,
    charset: String,
    separator: i64,
}
const LIMIT: usize = 32 << 20;
fn encoding(s: &str) -> Result<&'static encoding_rs::Encoding> {
    if s.eq_ignore_ascii_case("unicode") {
        return Ok(encoding_rs::UTF_16LE);
    }
    encoding_rs::Encoding::for_label(s.as_bytes()).ok_or_else(|| error("unknown charset"))
}
fn stream(rt: &mut Rt, h: H, n: &str, set: bool, a: &[V]) -> Result<V> {
    if n == "copyto" && !set {
        return ado::copy(rt, h, a);
    }
    let s = rt
        .host_mut()
        .ole_streams
        .get_mut(&h.0)
        .ok_or_else(|| error("invalid stream"))?;
    match (n, set) {
        ("state", false) => return Ok(V::Integer(s.open.into())),
        ("type", false) => return Ok(V::Integer(s.ty)),
        ("type", true) if s.pos == 0 => {
            let v = arg(a, 0)?.to_integer()?;
            if !matches!(v, 1 | 2) {
                return Err(error("invalid type"));
            }
            s.ty = v;
        }
        ("lineseparator", false) => return Ok(V::Integer(s.separator)),
        ("lineseparator", true) => {
            let v = arg(a, 0)?.to_integer()?;
            if !matches!(v, -1 | 10 | 13) {
                return Err(error("invalid line separator"));
            }
            s.separator = v;
        }
        ("charset", false) => return Ok(V::String(s.charset.clone())),
        ("charset", true) if s.pos == 0 => {
            let v = arg(a, 0)?.to_tjs_string()?;
            encoding(&v)?;
            s.charset = v;
        }
        ("open", false) if !s.open && a.is_empty() => s.open = true,
        _ if !s.open => return Err(error("closed stream")),
        ("close", false) => {
            s.open = false;
            s.pos = 0;
            s.data = vec![];
        }
        ("position", false) => return Ok(V::Integer(s.pos as i64)),
        ("position", true) => {
            let p = arg(a, 0)?.to_integer()?;
            if !(0..=LIMIT as i64).contains(&p) {
                return Err(error("invalid position"));
            }
            s.pos = p as usize;
            if s.pos > s.data.len() {
                s.data.resize(s.pos, 0)
            }
        }
        ("size", false) => return Ok(V::Integer(s.data.len() as i64)),
        ("eos", false) => return Ok(V::Integer((s.pos == s.data.len()).into())),
        ("seteos", false) => s.data.truncate(s.pos),
        ("loadfromfile", false) => {
            let path = arg(a, 0)?.to_tjs_string()?;
            let data = rt.read_storage_binary(&path, "")?;
            if data.len() > LIMIT {
                return Err(error("stream limit"));
            }
            let s = rt
                .host_mut()
                .ole_streams
                .get_mut(&h.0)
                .ok_or_else(|| error("invalid stream"))?;
            s.data = data;
            s.pos = 0;
        }
        ("savetofile", false) => {
            let path = arg(a, 0)?.to_tjs_string()?;
            let mode = a.get(1).map(V::to_integer).transpose()?.unwrap_or(1);
            let bytes = s.data.clone();
            let storage = rt.host().storage()?;
            if !matches!(mode, 1 | 2)
                || (mode == 1 && (storage.save_exists(&path) || storage.resolve(&path).is_some()))
            {
                return Err(error("cannot create file"));
            }
            crate::binary_stream::commit(rt, &path, &bytes)?;
            if let Some(s) = rt.host_mut().ole_streams.get_mut(&h.0) {
                s.pos = 0;
            }
        }
        ("read", false) if s.ty == 1 => {
            let count = a.first().map(V::to_integer).transpose()?.unwrap_or(-1);
            if count < -1 {
                return Err(error("invalid count"));
            }
            let start = s.pos;
            s.pos = if count < 0 {
                s.data.len()
            } else {
                start.saturating_add(count as usize).min(s.data.len())
            };
            return Ok(V::Octet(s.data[start..s.pos].to_vec()));
        }
        ("readtext" | "skipline", false) if s.ty == 2 => {
            let count = if n == "skipline" {
                -2
            } else {
                a.first().map(V::to_integer).transpose()?.unwrap_or(-1)
            };
            let (text, next) = s.text(count)?;
            s.pos = next;
            if n == "readtext" {
                return Ok(text.map_or(V::Null, V::String));
            }
        }
        ("write" | "writetext", false) => {
            let data = match (n, s.ty, arg(a, 0)?) {
                ("write", 1, V::Octet(bytes)) => bytes.clone(),
                ("writetext", 2, V::String(text)) => {
                    if text.len() > LIMIT {
                        return Err(error("stream limit"));
                    }
                    let mut text = text.clone();
                    match a.get(1).map(V::to_integer).transpose()?.unwrap_or(0) {
                        1 => text.push_str(s.newline()),
                        0 => (),
                        _ => return Err(error("invalid write mode")),
                    }
                    ado::encode(&s.charset, &text, s.pos == 0)?
                }
                _ => return Err(error("stream type mismatch")),
            };
            s.write(&data)?;
        }
        _ => return Err(error("invalid Stream operation")),
    }
    Ok(V::Void)
}

fn filesystem(rt: &mut Rt, n: &str, a: &[V]) -> Result<V> {
    let path = arg(a, 0)?.to_tjs_string()?.replace('/', "\\");
    if matches!(n, "createtextfile" | "opentextfile") {
        return text::open(rt, path, n == "createtextfile", a);
    }
    let leaf = path.rsplit('\\').next().unwrap_or_default();
    let parts = leaf.rsplit_once('.');
    let s = rt.host().storage()?;
    let exists = |p: &str| s.save_exists(p) || s.exists_exact(p);
    let io = |e: anyhow::Error| error(&e.to_string());
    match n {
        "buildpath" => {
            let child = arg(a, 1)?.to_tjs_string()?.replace('/', "\\");
            Ok(V::String(if path.is_empty() {
                child
            } else if child.is_empty() {
                path
            } else {
                format!(
                    "{}\\{}",
                    path.trim_end_matches('\\'),
                    child.trim_start_matches('\\')
                )
            }))
        }
        "getfilename" => Ok(V::String(leaf.into())),
        "getbasename" => Ok(V::String(parts.map_or(leaf, |p| p.0).into())),
        "getextensionname" => Ok(V::String(parts.map_or("", |p| p.1).into())),
        "getparentfoldername" => Ok(V::String(
            path.rsplit_once('\\').map_or("", |(p, _)| p).into(),
        )),
        "fileexists" => Ok(V::Integer((exists(&path)&&!s.metadata(&path).ok().flatten().is_some_and(|m|m.is_directory)).into())),
        "folderexists"=>Ok(V::Integer(s.metadata(&path).ok().flatten().is_some_and(|m|m.is_directory).into())),
        "getabsolutepathname"=>Ok(V::String(s.full_name(&path).map_err(io)?.replace('/',"\\"))),
        "getfile"|"getfolder"=>files::entry(rt,path,n=="getfolder"),
        "deletefile" | "copyfile" | "movefile" => {
            if path.contains(['*', '?']) {
                return Err(error("wildcard file operation unavailable"));
            }
            let ok = if n == "deletefile" {
                s.delete_save(&path).map_err(io)?
            } else {
                let dst = arg(a, 1)?.to_tjs_string()?.replace('/', "\\");
                let dst = if dst.ends_with('\\') {
                    format!("{dst}{leaf}")
                } else {
                    dst
                };
                if dst.contains(['*', '?'])
                    || (exists(&dst)
                        && (n == "movefile" || a.get(2).is_some_and(|v| !v.is_truthy())))
                {
                    return Err(error("invalid or occupied destination"));
                }
                if n == "copyfile" {
                    s.copy_to_save(&path, &dst).map_err(io)?
                } else {
                    s.move_save(&path, &dst).map_err(io)?
                }
            };
            if !ok {
                return Err(error("file absent or outside writable storage"));
            }
            Ok(V::Void)
        }
        _ => Err(error("unknown FileSystemObject member")),
    }
}
fn collection(rt: &mut Rt, items: Vec<V>) -> V {
    let count = items.len();
    let h = rt.alloc_array_object(items);
    rt.set_object_member(h, "Count", V::Integer(count as i64));
    rt.register_object_native(h, "Item", |rt: &mut Rt, t, a: Vec<V>| {
        let h = this_of(rt, t, "Item")?;
        let i = arg(&a, 0)?.to_integer()? as usize;
        rt.array_elements(h)
            .and_then(|items| items.get(i).cloned())
            .ok_or_else(|| error("collection index"))
    });
    V::Object(h)
}
fn regexp(rt: &mut Rt, h: H, n: &str, set: bool, a: &[V]) -> Result<V> {
    if matches!(n, "pattern" | "ignorecase" | "multiline" | "global") {
        let key = format!("__re_{n}");
        if set {
            let x = arg(a, 0)?;
            let v = if n == "pattern" {
                V::String(x.to_tjs_string()?)
            } else {
                V::Integer(x.is_truthy().into())
            };
            rt.set_object_member(h, &key, v);
            return Ok(V::Void);
        }
        return Ok(match rt.object_member(h, &key) {
            V::Void if n == "pattern" => V::String(String::new()),
            V::Void => V::Integer(0),
            v => v,
        });
    }
    if set || !matches!(n, "test" | "execute" | "replace") {
        return Err(error("unknown RegExp member"));
    }
    let pattern = rt.object_member(h, "__re_pattern");
    let pattern = if let V::String(s) = pattern {
        s
    } else {
        String::new()
    };
    let text = arg(a, 0)?.to_tjs_string()?;
    if pattern.len() > 65536 || text.len() > 4 * 1024 * 1024 {
        return Err(error("regexp input limit"));
    }
    let re = fancy_regex::RegexBuilder::new(&pattern)
        .case_insensitive(rt.object_member(h, "__re_ignorecase").is_truthy())
        .multi_line(rt.object_member(h, "__re_multiline").is_truthy())
        .delegate_size_limit(2 * 1024 * 1024)
        .backtrack_limit(1_000_000)
        .build()
        .map_err(|e| error(&e.to_string()))?;
    if n == "test" {
        return Ok(V::Integer(re.is_match(&text).map_err(|e| error(&e.to_string()))?.into()));
    }
    let global = rt.object_member(h, "__re_global").is_truthy();
    let mut out = vec![];
    let mut replaced = String::new();
    let replacement = if n == "replace" {
        arg(a, 1)?.to_tjs_string()?
    } else {
        String::new()
    };
    let mut end = 0;
    let mut units = 0;
    let mut budget = 16 * 1024 * 1024usize;
    for (i, c) in re.captures_iter(&text).enumerate() {
        let c = c.map_err(|e| error(&e.to_string()))?;
        let m = c.get(0).unwrap();
        if i >= 65536 || c.len() > 256 {
            return Err(error("regexp match limit"));
        }
        if n == "replace" {
            replaced.push_str(&text[end..m.start()]);
            let mut chars = replacement.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '$'
                    && let Some(next) = chars.peek().copied()
                    && matches!(next, '$' | '&' | '1'..='9')
                {
                    chars.next();
                    if next == '$' {
                        replaced.push('$')
                    } else if let Some(part) = c.get(next.to_digit(10).unwrap_or(0) as usize) {
                        replaced.push_str(part.as_str())
                    }
                } else {
                    replaced.push(ch)
                }
                if replaced.len() > 16 * 1024 * 1024 {
                    return Err(error("regexp output limit"));
                }
            }
        } else {
            units += text[end..m.start()].encode_utf16().count();
            let len = m.as_str().encode_utf16().count();
            let mut subs = vec![];
            for (index, sub) in c.iter().enumerate() {
                let part = sub.map_or("", |s| s.as_str());
                budget = budget
                    .checked_sub(part.len() + 64)
                    .ok_or_else(|| error("regexp output limit"))?;
                if index > 0 {
                    subs.push(V::String(part.to_owned()))
                }
            }
            let sub = collection(rt, subs);
            let obj = rt.alloc_ordinary_object();
            rt.set_object_member(obj, "Value", V::String(m.as_str().into()));
            rt.set_object_member(obj, "FirstIndex", V::Integer(units as i64));
            rt.set_object_member(obj, "Length", V::Integer(len as i64));
            rt.set_object_member(obj, "SubMatches", sub);
            out.push(V::Object(obj));
            units += len;
        }
        end = m.end();
        if !global {
            break;
        }
    }
    if n == "replace" {
        replaced.push_str(&text[end..]);
        Ok(V::String(replaced))
    } else {
        Ok(collection(rt, out))
    }
}
