use super::*;
mod bar;
mod strings;
mod native_log;
/// 5D3DE0 (log\\ct): message text without tags. A token is one character
/// or a `[`..`]` run (5D3C98). Inside a tag, Copy(Trim(token), 2, len-2) is
/// split on ','; `lim,n,text` keeps the first n code points of text,
/// `pc,text` and `pr,text` keep text and `rb,base,ruby` keeps base. Other
/// tags produce nothing.
fn log_plain_text(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '[' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < chars.len() {
            i += 1;
            if chars[i - 1] == ']' {
                break;
            }
        }
        let token: String = chars[start..i].iter().collect();
        let length = i - start;
        let trimmed: Vec<char> = token.trim_matches(|c: char| c <= ' ').chars().collect();
        let inner: String = trimmed.iter().skip(1).take(length.saturating_sub(2)).collect();
        let parts = crate::program::split_native(&inner, ",", false, false);
        let name = parts.first().map(String::as_str).unwrap_or("");
        match (name, parts.len()) {
            ("lim", 3) => {
                let n = crate::expression::parse_integer(&parts[1]).unwrap_or(0).max(0) as usize;
                out.extend(parts[2].chars().take(n));
            }
            ("pc" | "pr", 2) | ("rb", 3) => out.push_str(&parts[1]),
            _ => {}
        }
    }
    out
}
pub(super) fn strings_text(object: &Object) -> String {
    strings::text(object)
}
pub(super) fn strings_install(object: &mut Object, text: &str) -> Result<()> {
    strings::install_text(object, text)
}
use crysirror_core::service::{
    AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, EngineQuery, MediaPhase,
    MediaRequest, PcmBus,
};
fn reindex(o: &mut Object) {
    o.table = o
        .lines
        .iter()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.to_owned()))
        .collect();
}
fn set_name_value(o: &mut Object, name: &str, value: &str) {
    // Native fast-table Add ignores an empty name (572EA4); placeholders
    // from a short split must not become executable callback labels.
    if name.is_empty() {
        return;
    }
    if let Some(line) = o.lines.iter_mut().find(|l| {
        l.split_once('=')
            .is_some_and(|p| p.0.eq_ignore_ascii_case(name))
    }) {
        *line = format!("{name}={value}");
    } else {
        o.lines.push(format!("{name}={value}"));
    }
    o.table.insert(name.to_ascii_lowercase(), value.into());
}
/// Object method arguments evaluated via native 6E9000 (raw `@@...` label
/// bypasses calculator tokenization): `timer \l` (arg 0), `sys` scene/reset/
/// request methods (`sr`, `srr`, `rsr`, `r`, `c`, `h`, `l`, `m`, `s`, `qs`,
/// `ql`, `rr`, `ee`, arg 0), and `sys \eve` (arg 1).
fn is_native_label_arg(kind: &str, op: &str, index: usize) -> bool {
    matches!(
        (kind, op, index),
        ("timer", "l", 0)
            | (
                "sys",
                "sr" | "srr" | "rsr" | "r" | "c" | "h" | "l" | "m" | "s" | "qs" | "ql" | "rr"
                    | "ee",
                0
            )
            | ("sys", "eve", 1)
    )
}
pub(super) fn native_key(code: i32) -> Result<u64> {
    use crysirror_core::service::buttons as B;
    match code & 0xffff {
        0xf0 => Ok(B::WHEEL_UP),
        0xf1 => Ok(B::WHEEL_DOWN),
        value => B::windows_virtual_key(value as u32)
            .with_context(|| format!("unsupported QLIE input key {code:#x}")),
    }
}
impl QlieVm {
    pub(super) fn copy_native_value_object(
        &mut self,
        _h: &mut dyn HostServices,
        m: &Machine,
        destination: &str,
        source: &str,
    ) -> Result<()> {
        let destination_kind = m
            .object_types
            .get(destination)
            .context("QLIE vget/vset destination object")?;
        let source_kind = m
            .object_types
            .get(source)
            .context("QLIE vget/vset source object")?;
        ensure!(
            destination_kind == source_kind && matches!(source_kind.as_str(), "list" | "table"),
            "unsupported QLIE vget/vset object copy {source_kind} to {destination_kind}"
        );
        let (lines, table, properties) = if let Some(source) = self.objects.get(source) {
            (
                source.lines.clone(),
                source.table.clone(),
                source.properties.clone(),
            )
        } else {
            (Vec::new(), BTreeMap::new(), BTreeMap::new())
        };
        if !self.objects.contains_key(destination) {
            let layer = self.next_layer;
            self.next_layer = self
                .next_layer
                .checked_add(1)
                .context("QLIE object layer identity")?;
            self.objects.insert(
                destination.into(),
                Object {
                    kind: destination_kind.clone(),
                    thread: if destination.starts_with("system/") {
                        ThreadKind::System
                    } else if destination.starts_with("object/") {
                        m.thread_kind()
                    } else {
                        ThreadKind::Game
                    },
                    layer,
                    gain: 1.,
                    ..Default::default()
                },
            );
        }
        let object = self.objects.get_mut(destination).unwrap();
        object.lines = lines;
        object.table = table;
        object.properties = properties;
        Ok(())
    }
    pub(super) fn collect_objects(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
    ) -> Result<()> {
        let mut live = BTreeSet::new();
        for value in m
            .global_object_roots()
            .chain(m.execution_frames().flat_map(|f| {
                f.locals
                    .values()
                    .chain(f.call_results.iter().flat_map(|values| values.values()))
            }))
        {
            if let Value::Text(id) = value {
                if m.object_types.contains_key(id) {
                    live.insert(id.clone());
                }
            }
        }
        for frame in m.execution_frames() {
            live.extend(frame.selection.iter().cloned());
        }
        live.extend(self.host_object_roots());
        live.insert(m.scope.clone());
        if let Some(game) = m.suspended_game() {
            live.insert(game.scope.clone());
        }
        // Contextual host objects remain roots while the other thread is paused.
        for name in ["sys", "eff", "inp", "skey", "cam", "camex", "rep", "path"] {
            live.insert(format!("system/{name}"));
        }
        let mut pending = live.iter().cloned().collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            if let Some(o) = self.objects.get(&id) {
                for text in o
                    .properties
                    .values()
                    .flatten()
                    .map(Value::text)
                    .chain(o.table.values().cloned())
                {
                    if m.object_types.contains_key(&text) && live.insert(text.clone()) {
                        pending.push(text);
                    }
                }
            }
        }
        let dead = m
            .object_types
            .keys()
            .filter(|id| !live.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        for id in dead {
            if let Some(o) = self.objects.remove(&id) {
                self.free_object(h, o)?;
            }
            m.object_types.remove(&id);
        }
        Ok(())
    }
    pub(super) fn delete(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        args: &[String],
    ) -> Result<()> {
        for name in args {
            // Native `\del,Array[index]` names the array (the index selects an
            // array binding, not one cell): deleting retires the base array and
            // every element. An index expression that refers to an undeclared
            // helper (seen in shipped teardown code as `_EventBgWait[n]`) must
            // not abort the reset, so the base name is resolved without
            // evaluating the bracket contents.
            let base = name.split('[').next().unwrap_or(name).trim();
            let key = m.key(base)?;
            let count = if m.frame.locals.contains_key(&key) {
                None
            } else {
                m.frame
                    .arrays
                    .get(&key)
                    .copied()
                    .or_else(|| m.global_array_extent(&key))
            };
            let local = m.frame.locals.contains_key(&key) || m.frame.arrays.contains_key(&key);
            for i in 0..count.unwrap_or(1) {
                let name = if count.is_some() {
                    format!("{key}[{i}]")
                } else {
                    key.clone()
                };
                if local {
                    m.frame.locals.remove(&name);
                } else {
                    m.remove_global_value(&name);
                }
            }
            if local {
                m.frame.arrays.remove(&key);
                m.frame.array_types.remove(&key);
                m.frame.array_shapes.remove(&key);
            } else {
                m.remove_global_array(&key);
            }
        }
        // Object variables are references. Deleting a temporary alias must not
        // remove a shared native sound channel or another live object's layer.
        self.collect_objects(h, m)
    }
    pub(super) fn free_object(&mut self, h: &mut dyn HostServices, o: Object) -> Result<()> {
        self.slot_override_batch
            .retain(|job| self.objects.contains_key(&job.object));
        super::render::release_draw_images(h, self.client, &o)?;
        for plane in o.hit_mask_sources.values() {
            super::render::release_hit_coverage(plane.coverage.len());
        }
        if o.kind == "bar" {
            for part in ["thumb", "track", "fill"] {
                if let Some(child) = o
                    .properties
                    .get(&format!("bar/{part}_id"))
                    .and_then(|v| v.first())
                    .map(Value::text)
                {
                    if let Some(child) = self.objects.remove(&child) {
                        self.free_object(h, child)?;
                    }
                }
            }
        }
        if matches!(o.kind.as_str(), "cam" | "camex") && o.properties.contains_key("col") {
            self.remove_layer_if_present(h, o.layer.wrapping_add(0x20000000))?;
        }
        if o.ui_registered {
            self.submit(h, json!({"ui":[{"op":"remove","id":o.layer}]}))?;
        }
        if o.created {
            self.remove_layer_if_present(h, o.layer)?;
        }
        if o.kind == "snd" && o.channel != 0 {
            h.submit_audio(
                self.client,
                AudioRequest::Stop {
                    channel: o.channel,
                    fade_ms: 0.,
                },
            )?;
        }
        if let Some(id) = o.media {
            h.media_request(self.client, MediaRequest::Remove { id })?;
            self.media_ids.remove(&id);
        }
        for (_, media) in o.embedded_media {
            let id = media.id;
            h.media_request(self.client, MediaRequest::Remove { id })?;
            self.media_ids.remove(&id);
        }
        for (ticket, _) in o.audio_tickets {
            h.release_audio(self.client, ticket)?;
        }
        for channel in o.audio_channels {
            h.submit_audio(
                self.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: 0.,
                },
            )?;
        }
        let mut released = BTreeSet::new();
        for sheet in o.message.iter().flat_map(|m| &m.pictures.sheets).filter(|s| s.live) {
            if let Some((path, _)) = &sheet.image {
                if released.insert(path.clone()) {
                    h.release_image_resource(self.client, path)?;
                }
            }
        }
        let owned_images: Vec<String> = o
            .images
            .into_iter()
            .flatten()
            .chain(o.originals.into_values())
            .map(|image| image.path.relative().to_owned())
            .collect();
        for path in owned_images {
            self.release_published_image(h, &path)?;
        }
        Ok(())
    }
    fn object(&mut self, m: &Machine) -> Result<String> {
        let selected = m.scope.clone();
        let kind = m
            .object_types
            .get(&selected)
            .context("QLIE method without object scope")?
            .clone();
        //6E1A00 deliberately reads the reader's +296 replacement controller;
        //a newly declared rep is another wrapper, not an independent manager.
        let id = if matches!(kind.as_str(), "rep" | "path") {
            Self::builtin(&kind, m.source_thread_kind())
        } else {
            selected
        };
        if !self.objects.contains_key(&id) {
            ensure!(self.objects.len() < 4096, "QLIE object budget");
            let layer = self.next_layer;
            self.next_layer += 1;
            self.objects.insert(
                id.clone(),
                Object {
                    thread: if id.starts_with("system/") {
                        crate::machine::ThreadKind::System
                    } else if id.starts_with("object/") {
                        m.thread_kind()
                    } else {
                        crate::machine::ThreadKind::Game
                    },
                    kind,
                    layer,
                    gain: 1.,
                    ..Default::default()
                },
            );
        }
        Ok(id)
    }
    pub(super) fn object_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        ins: &Instruction,
    ) -> Result<bool> {
        let id = self.object(m)?;
        // 6D1B24: dsnd channels share the snd sound-manager calls; cursor
        // images (csr/scsr) use the image dispatcher 6F1370.
        let kind = match self.objects[&id].kind.as_str() {
            "dsnd" => "snd".to_owned(),
            "csr" => "img".to_owned(),
            "scsr" => "simg".to_owned(),
            // The legacy DirectShow wrapper is a global builtin (`show`) even
            // when a title plays movies through the shared Theora object; its
            // only remaining use is the movie-free reset, which the video
            // dispatcher already implements.
            "show" => "theora".to_owned(),
            other => other.to_owned(),
        };
        m.disarm_result_clear();
        let a = ins
            .args
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if is_native_label_arg(&kind, ins.op.as_str(), i) {
                    m.eval_label(s).map(Value::Text)
                } else if kind == "misc"
                    && ins.op == "fsha"
                    && i == 0
                    && s.trim().eq_ignore_ascii_case("self")
                {
                    // Native 6F04DC compares the raw argument against "self"
                    // before expression evaluation so bare `self` denotes ParamStr(0).
                    Ok(Value::Text("self".into()))
                } else {
                    m.eval(s)
                }
            })
            .collect::<Result<Vec<_>>>()?;
        m.arm_result_clear();
        let result = self.dispatch_object_method(h, m, id, kind, ins, a);
        m.disarm_result_clear();
        result
    }
    fn dispatch_object_method(
        &mut self,
        h: &mut dyn HostServices,
        m: &mut Machine,
        id: String,
        kind: String,
        ins: &Instruction,
        a: Vec<Value>,
    ) -> Result<bool> {
        let op = ins.op.as_str();
        let n = |i: usize| {
            a.get(i)
                .map(Value::integer)
                .transpose()
                .map(|n| n.unwrap_or(0))
        };
        let s = |i: usize| a.get(i).map(Value::text).unwrap_or_default();
        if matches!(kind.as_str(), "file" | "path") {
            return self.file_method(h, m, &id, &kind, op, &a);
        }
        if matches!(kind.as_str(), "table" | "list") && matches!(op, "lff" | "stf") {
            return self.list_file_method(h, m, &id, op, &a);
        }
        if matches!(kind.as_str(), "table" | "list") {
            let object = self.objects.get_mut(&id).unwrap();
            match op {
                "i" => {
                    object.lines.clear();
                    object.table.clear();
                }
                "l" => {
                    let path = self.resolve(m, &s(0))?;
                    let text = self
                        .text
                        .get(&crate::program::canonical(&path)?)
                        .context("QLIE text resource not prepared")?
                        .clone();
                    let o = self.objects.get_mut(&id).unwrap();
                    strings::install_text(o, &text)?;
                }
                "?v" => {
                    ensure!((1..=2).contains(&a.len()), "QLIE named string query ABI");
                    let key = s(0).to_ascii_lowercase();
                    let value = object
                        .table
                        .get(&key)
                        .filter(|value| !value.is_empty())
                        .cloned()
                        .unwrap_or_else(|| s(1));
                    let default = a.get(1).and_then(|value| value.integer().ok()).unwrap_or(0);
                    m.result(
                        0,
                        Value::Int(crate::expression::parse_integer(&value).unwrap_or(default)),
                    );
                    m.result_text(0, value);
                }
                "v" => {
                    set_name_value(object, &s(0), &s(1));
                }
                // 6FE1D0 sw,i,j: TStrings.Exchange; an index outside the
                // list raises the native list-index error.
                "sw" => {
                    ensure!(a.len() == 2, "QLIE string exchange ABI");
                    let (i, j) = (usize::try_from(n(0)?), usize::try_from(n(1)?));
                    let (Ok(i), Ok(j)) = (i, j) else {
                        bail!("QLIE string list index out of bounds")
                    };
                    ensure!(
                        i < object.lines.len() && j < object.lines.len(),
                        "QLIE string list index out of bounds"
                    );
                    object.lines.swap(i, j);
                }
                "?c" => m.result(0, Value::Int(object.lines.len() as i32)),
                "?s" => {
                    ensure!(a.len() == 1, "QLIE indexed string query ABI");
                    let index = usize::try_from(n(0)?)?;
                    let line = object.lines.get(index).context("QLIE list index")?;
                    let value = if kind == "table" {
                        line.split_once('=').map(|p| p.1).unwrap_or("")
                    } else {
                        line
                    };
                    //Both original string containers return text and the low
                    //32 bits of Delphi StrToInt64Def's numeric observation.
                    m.result(
                        0,
                        Value::Int(value.trim().parse::<i64>().unwrap_or(0) as i32),
                    );
                    m.result_text(0, value);
                }
                "?n" => {
                    let index = usize::try_from(n(0)?)?;
                    let line = object.lines.get(index).context("QLIE table name index")?;
                    m.result_text(0, line.split_once('=').map(|p| p.0).unwrap_or(""));
                }
                "s" => {
                    ensure!(a.len() == 2, "QLIE indexed string replacement ABI");
                    let index = usize::try_from(n(0)?)?;
                    ensure!(index < object.lines.len(), "QLIE line replacement index");
                    object.lines[index] = if kind == "table" {
                        let name = object.lines[index]
                            .split_once('=')
                            .map(|p| p.0)
                            .unwrap_or("");
                        format!("{name}={}", s(1))
                    } else {
                        s(1)
                    };
                    reindex(object);
                }
                "txt" => {
                    if kind == "list" {
                        // Native TImoObjectDataStringList `\txt[,sep]` joins
                        // stored lines into ResultStr[0] without mutating the
                        // list, inserting `sep` only once output is non-empty.
                        ensure!(a.len() <= 1, "QLIE string list text ABI");
                        let separator = s(0);
                        let mut out = String::new();
                        for line in &object.lines {
                            if !out.is_empty() {
                                out.push_str(&separator);
                            }
                            out.push_str(line);
                        }
                        m.result_text(0, out);
                    } else {
                        ensure!((1..=2).contains(&a.len()), "QLIE string container text ABI");
                        let separator = s(1);
                        let text = if separator.is_empty() {
                            s(0)
                        } else {
                            s(0).replace(&separator, "\r\n")
                        };
                        strings::install_text(object, &text)?;
                    }
                }
                "?txt" => {
                    ensure!(a.len() <= 1, "QLIE string container text query ABI");
                    let text = strings::text(object);
                    let separator = s(0);
                    m.result_text(
                        0,
                        if separator.is_empty() {
                            text
                        } else {
                            text.replace("\r\n", &separator)
                        },
                    );
                }
                "ad" => {
                    let separator = s(0);
                    ensure!(!separator.is_empty(), "QLIE list delimiter");
                    let text = s(1);
                    if !text.is_empty() {
                        object.lines.extend(crate::program::split_native(
                            &text,
                            &separator,
                            n(2)? == 1,
                            n(3)? == 1,
                        ));
                        reindex(object);
                    }
                }
                "?i" => m.result(
                    0,
                    Value::Int(
                        object
                            .lines
                            .iter()
                            .position(|v| v == &s(0))
                            .map(|n| n as i32)
                            .unwrap_or(-1),
                    ),
                ),
                "dd" => {
                    ensure!(a.len() == 1, "QLIE line deletion ABI");
                    let index = usize::try_from(n(0)?)?;
                    ensure!(index < object.lines.len(), "QLIE line deletion index");
                    object.lines.remove(index);
                    reindex(object);
                }
                "d" => {
                    if kind == "table" {
                        ensure!(a.len() == 1, "QLIE line deletion ABI");
                        let key = s(0);
                        if let Some(index) = object.lines.iter().position(|line| {
                            line.split_once('=')
                                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(&key))
                        }) {
                            object.lines.remove(index);
                            reindex(object);
                        } else if matches!(a.first(), Some(Value::Int(_))) {
                            if let Ok(index) = usize::try_from(n(0)?) {
                                if index < object.lines.len() {
                                    object.lines.remove(index);
                                    reindex(object);
                                }
                            }
                        }
                    } else if a.is_empty() {
                        ensure!(!object.lines.is_empty(), "QLIE line deletion index");
                        object.lines.pop();
                        reindex(object);
                    } else {
                        ensure!(a.len() == 1, "QLIE line deletion ABI");
                        let index = usize::try_from(n(0)?)?;
                        ensure!(index < object.lines.len(), "QLIE line deletion index");
                        object.lines.remove(index);
                        reindex(object);
                    }
                }
                "c" => {
                    ensure!(a.len() == 1, "QLIE list resize ABI");
                    let count = usize::try_from(n(0)?)?;
                    ensure!(count <= 65536, "QLIE string container line budget");
                    object.lines.resize_with(count, String::new);
                    reindex(object);
                }
                "aa" => {
                    ensure!((1..=2).contains(&a.len()), "QLIE list insert ABI");
                    ensure!(object.lines.len() < 65536, "QLIE string container line budget");
                    let index = usize::try_from(n(0)?)?;
                    ensure!(index <= object.lines.len(), "QLIE list insert index");
                    let text = if a.len() >= 2 { s(1) } else { s(0) };
                    object.lines.insert(index, text);
                    reindex(object);
                }
                "a" => object.lines.push(s(0)),
                "asn" => {
                    let source = self
                        .objects
                        .get(&s(0))
                        .context("QLIE table/list assignment source")?;
                    ensure!(source.kind == kind, "QLIE table/list assignment type");
                    let (lines, table) = (source.lines.clone(), source.table.clone());
                    let target = self.objects.get_mut(&id).unwrap();
                    target.lines = lines;
                    target.table = table;
                }
                "sort" => {
                    strings::sort_lines(object);
                    reindex(object);
                }
                "bpos" => {
                    let text = s(0).to_lowercase();
                    let found = object.lines.iter().enumerate().rev().find_map(|(i, line)| {
                        let (key, value) = line.split_once('=')?;
                        (!key.is_empty() && text.contains(&key.to_lowercase()))
                            .then(|| (i, key.to_owned(), value.to_owned()))
                    });
                    m.result_text(0, "");
                    m.result_text(1, "");
                    m.result(0, Value::Int(0));
                    m.result(1, Value::Int(-1));
                    if let Some((i, key, value)) = found {
                        m.result_text(0, key);
                        m.result_text(1, value.clone());
                        m.result(
                            0,
                            Value::Int(crate::expression::parse_integer(&value).unwrap_or(0)),
                        );
                        m.result(1, Value::Int(i as i32));
                    }
                }
                "brep" => {
                    let text = strings::batch_replace(object, s(0))?;
                    m.result_text(0, text);
                }
                "idx" | "idxn" => {
                    ensure!(a.len() == 1, "QLIE string index query ABI");
                    let key = s(0);
                    let index = object
                        .lines
                        .iter()
                        .position(|line| {
                            if op == "idx" {
                                line.eq_ignore_ascii_case(&key)
                            } else {
                                line.split_once('=')
                                    .is_some_and(|(name, _)| name.eq_ignore_ascii_case(&key))
                            }
                        })
                        .map(|v| v as i32)
                        .unwrap_or(-1);
                    m.result(0, Value::Int(index));
                }

                "comb" => {
                    let other = self
                        .objects
                        .get(&s(0))
                        .context("QLIE table merge source")?
                        .table
                        .clone();
                    let object = self.objects.get_mut(&id).unwrap();
                    for (key, value) in other {
                        set_name_value(object, &key, &value);
                    }
                }
                _ => bail!("unsupported QLIE {kind} method \\{op}"),
            }
            return Ok(true);
        }
        if matches!(kind.as_str(), "ext" | "ppngpool" | "twitter") {
            if let Some(done) = self.minor_kind_method(h, &id, &kind, m, op, &a)? {
                return Ok(done);
            }
            bail!("unsupported QLIE {kind} method \\{op}");
        }
        if kind == "reg" {
            return self.reg_method(h, m, op, &a);
        }
        if kind == "clip" {
            return self.clip_method(h, m, op, &a);
        }
        if kind == "sdat" {
            return self.sdat_method(h, m, op, &a);
        }
        if kind == "dlgs" {
            return self.dialog_method(h, m, op, &a);
        }
        if kind == "cfg" {
            if !self.objects[&id]
                .properties
                .contains_key("native/config_loaded")
            {
                let settings = self.config_settings_map();
                let o = self.objects.get_mut(&id).unwrap();
                for (native, key, default) in [
                    ("fs", "fullscreen", 0),
                    ("il", "interlace", 0),
                    ("fps", "fpslimit", 60),
                    ("fdm", "fullscreendispmode", 0),
                    ("sb", "streamlength", 65536),
                    ("cs", "cachesize", 67108864),
                    ("blt", "bitbltmode", 0),
                    ("gim", "graphicintegermode", 0),
                    ("sfs", "scriptframeskip", 0),
                    ("ms", "messagespeed", 10),
                    ("mtw", "autoplaywaittime", 30),
                    ("mcw", "autoplayclicktime", 1500),
                    // Theora is this host's movie decoder; a shipped
                    // MovieDecoder of 0 only disables native playback.
                    ("md", "moviedecoder", 2),
                    // The host presents true colour; HighColor is a
                    // Windows-only display mode.
                    ("cm", "colormode", 1),
                    ("sm", "surfacemode", 0),
                ] {
                    let value = settings
                        .get(key)
                        .and_then(|v| crate::expression::parse_integer(v))
                        .unwrap_or(default);
                    // 505FE8 bounds CacheSize to 0..=0x10000000.
                    let value = if native == "cs" { value.clamp(0, 0x10000000) } else { value };
                    o.properties.insert(native.into(), vec![Value::Int(value)]);
                }
                super::cfg_settings::load(o, &settings);
                for index in 0..4 {
                    let key = if index == 0 {
                        "messagealpha".to_owned()
                    } else {
                        format!("messagealpha{index}")
                    };
                    let value = settings
                        .get(&key)
                        .and_then(|v| crate::expression::parse_integer(v))
                        .unwrap_or(255)
                        .clamp(0, 255);
                    o.properties
                        .insert(format!("ma/{index}"), vec![Value::Int(value)]);
                }
                for index in 0..16 {
                    for (suffix, native, default) in [
                        ("style", "fst2", 0),
                        ("stylecolor", "fsc2", 0),
                        ("aa", "faa2", 1),
                    ] {
                        let value = settings
                            .get(&format!("font[{index}].{suffix}"))
                            .and_then(|v| crate::expression::parse_integer(v))
                            .unwrap_or(default);
                        o.properties
                            .insert(format!("{native}/{index}"), vec![Value::Int(value)]);
                    }
                    if let Some(name) = settings.get(&format!("font[{index}].name")) {
                        o.properties
                            .insert(format!("fn2/{index}"), vec![Value::Text(name.clone())]);
                    }
                }
                o.properties
                    .insert("native/config_loaded".into(), vec![Value::Int(1)]);
            }
            if self.cfg_setting_method(h, m, &id, op, &a)? {
                return Ok(true);
            }
            match op {
                "?fdm" | "?fps" | "?sb" | "?cs" | "?blt" | "?gim" | "?sfs" | "?md" | "?cm"
                | "?sm" => {
                    ensure!(
                        a.is_empty(),
                        "QLIE configured presentation/buffer query ABI"
                    );
                    m.result(
                        0,
                        self.objects[&id].properties[op.trim_start_matches('?')][0].clone(),
                    );
                }
                "fs" | "smr" => {
                    //6EA71C updates the retained fullscreen setting; smr
                    //dispatches the pending settings to the physical owner.
                    let enabled = if op == "fs" {
                        ensure!(a.len() == 1, "QLIE fullscreen setting ABI");
                        n(0)? != 0
                    } else {
                        ensure!(a.is_empty(), "QLIE screen refresh ABI");
                        self.objects[&id]
                            .properties
                            .get("fs")
                            .and_then(|v| v.first())
                            .map(Value::integer)
                            .transpose()?
                            .map(|v| v != 0)
                            .unwrap_or(h.window_fullscreen(self.client)?.unwrap_or(false))
                    };
                    self.submit(h, json!({"ui":[{"op":"set_fullscreen","enabled":enabled}]}))?;
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("fs".into(), vec![Value::Int(i32::from(enabled))]);
                }
                "?fs" => {
                    ensure!(a.is_empty(), "QLIE fullscreen query ABI");
                    let observed = h.window_fullscreen(self.client)?;
                    let stored = self.objects[&id]
                        .properties
                        .get("fs")
                        .and_then(|v| v.first())
                        .map(Value::integer)
                        .transpose()?;
                    m.result(
                        0,
                        Value::Int(stored.unwrap_or(i32::from(observed.unwrap_or(false)))),
                    );
                }
                "il" => {
                    ensure!(a.len() == 1, "QLIE interlace hint ABI");
                    //6B9F44 pushes the quality hint to5688B8 arg0, and
                    //6B9F88 to568B84 arg8. Neither shipped presenter reads
                    //that argument: both modes use the same full redraw.
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("il".into(), vec![Value::Int(i32::from(n(0)? != 0))]);
                }
                "?il" => {
                    ensure!(a.is_empty(), "QLIE interlace query ABI");
                    m.result(
                        0,
                        self.objects[&id]
                            .properties
                            .get("il")
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(0)),
                    );
                }
                "ma" | "ma2" => {
                    //6EA71C ->705A7C ->6E2274 publishes four alpha slots.
                    //ABMP special tracks multiply these slots in the shared
                    //Layer projection; no private compositor is introduced.
                    if op == "ma2" {
                        ensure!(a.len() == 2, "QLIE indexed message alpha ABI");
                        let index = n(0)?.clamp(0, 3);
                        self.objects
                            .get_mut(&id)
                            .unwrap()
                            .properties
                            .insert(format!("ma/{index}"), vec![Value::Int(n(1)?)]);
                    } else {
                        ensure!(a.len() <= 4, "QLIE message alpha bank ABI");
                        for (index, value) in a.iter().enumerate() {
                            self.objects.get_mut(&id).unwrap().properties.insert(
                                format!("ma/{index}"),
                                vec![Value::Int(value.integer()?.clamp(0, 255))],
                            );
                        }
                    }
                }
                "?ma" | "?ma2" => {
                    if op == "?ma2" {
                        ensure!(a.len() == 1, "QLIE indexed message alpha query ABI");
                        let index = n(0)?.clamp(0, 3);
                        m.result(
                            0,
                            self.objects[&id]
                                .properties
                                .get(&format!("ma/{index}"))
                                .and_then(|v| v.first())
                                .cloned()
                                .unwrap_or(Value::Int(255)),
                        );
                    } else {
                        ensure!(a.is_empty(), "QLIE message alpha bank query ABI");
                        for index in 0..4 {
                            m.result(
                                index,
                                self.objects[&id]
                                    .properties
                                    .get(&format!("ma/{index}"))
                                    .and_then(|v| v.first())
                                    .cloned()
                                    .unwrap_or(Value::Int(255)),
                            );
                        }
                    }
                }
                "?vtv" | "?vtm" => {
                    ensure!(
                        a.len() == 1 && (0..32).contains(&n(0)?),
                        "QLIE audio mix group query ABI"
                    );
                    let current = h.audio_mix_group(self.client, &format!("qlie/{}", n(0)?))?;
                    let value = if op == "?vtm" {
                        i32::from(current.is_some_and(|v| v.settings.muted))
                    } else {
                        current
                            .map(|v| (v.settings.gain * 256.).round() as i32)
                            .unwrap_or(256)
                    };
                    m.result(0, Value::Int(value));
                }
                "vtv" => {
                    ensure!(
                        a.len() == 2 && (0..32).contains(&n(0)?),
                        "QLIE audio volume type"
                    );
                    let gain = n(1)? as f32 / 256.;
                    ensure!((0.0..=4.).contains(&gain), "QLIE audio volume range");
                    h.submit_audio(
                        self.client,
                        AudioRequest::SetMixGroupGain {
                            name: format!("qlie/{}", n(0)?),
                            gain,
                            fade_ms: 0.,
                        },
                    )?;
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(format!("vtv/{}", n(0)?), vec![Value::Int(n(1)?)]);
                }
                "vtm" => {
                    ensure!(
                        a.len() == 2 && (0..32).contains(&n(0)?),
                        "QLIE audio mute type"
                    );
                    let group = format!("qlie/{}", n(0)?);
                    let gain = self.objects[&id]
                        .properties
                        .get(&format!("vtv/{}", n(0)?))
                        .and_then(|v| v.first())
                        .map(Value::integer)
                        .transpose()?
                        .unwrap_or(256) as f32
                        / 256.;
                    h.submit_audio(
                        self.client,
                        AudioRequest::SetMixGroup {
                            name: group,
                            settings: crysirror_core::service::AudioMixGroupSettings {
                                muted: n(1)? != 0,
                                gain,
                                parent: None,
                            },
                            fade_ms: 0.,
                        },
                    )?;
                }
                // +4B8/+5B8/+7B8 per-voice volume, mute and the third bank.
                "?cv" | "?cvv" | "?cvm" | "?cvi" | "cvv" | "cvm" | "cvi" => {
                    let name = s(0).to_lowercase();
                    let source = self
                        .text
                        .get("system/voice/voicedata.txt")
                        .or_else(|| self.text.get("system/voice/voicedata.dat"))
                        .context("QLIE character voice catalog missing")?;
                    let mut aliases = BTreeMap::<usize, Vec<String>>::new();
                    for line in source
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.starts_with(';') && !l.starts_with("//"))
                    {
                        if let Some((key, value)) = line.split_once('=') {
                            if let Some(index) = key
                                .trim()
                                .to_ascii_lowercase()
                                .strip_prefix("act[")
                                .and_then(|s| s.strip_suffix(']'))
                                .and_then(|s| s.parse::<usize>().ok())
                                .filter(|i| *i < 64)
                            {
                                aliases.insert(
                                    index,
                                    value
                                        .split(',')
                                        .map(|s| s.trim().trim_matches('"').to_lowercase())
                                        .collect(),
                                );
                            }
                        }
                    }
                    // Native 6EA5F8 scans groups in index order and accepts
                    // either an exact alias or the group's wildcard entry.
                    let index = aliases
                        .iter()
                        .find(|(_, v)| v.iter().any(|s| s == &name || s == "*"))
                        .map(|(i, _)| *i);
                    if op == "?cv" {
                        m.result(0, Value::Int(index.map(|i| i as i32).unwrap_or(-1)));
                    } else {
                        let index = index.context("QLIE unknown character voice alias")?;
                        let key = format!("{}/{}", op.trim_start_matches('?'), index);
                        if op.starts_with('?') {
                            m.result(
                                0,
                                self.objects[&id]
                                    .properties
                                    .get(&key)
                                    .and_then(|v| v.first())
                                    .cloned()
                                    .unwrap_or(Value::Int(if op == "?cvv" { 256 } else { 0 })),
                            );
                        } else {
                            ensure!(a.len() == 2, "QLIE character voice setting ABI");
                            let value = n(1)?;
                            ensure!(
                                match op {
                                    "cvv" => (0..=256).contains(&value),
                                    "cvm" => (0..=1).contains(&value),
                                    _ => true,
                                },
                                "QLIE character voice setting range"
                            );
                            self.objects
                                .get_mut(&id)
                                .unwrap()
                                .properties
                                .insert(key, vec![Value::Int(value)]);
                        }
                    }
                }
                "ms" | "mtw" | "mcw" => {
                    ensure!(n(0)? >= 0 && n(0)? <= 60000, "QLIE message timing range");
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), a);
                }
                "?ms" | "?mtw" | "?mcw" => {
                    let key = op.trim_start_matches('?');
                    let default = match key {
                        "ms" => 30,
                        "mtw" => 40,
                        _ => 1200,
                    };
                    m.result(
                        0,
                        self.objects[&id]
                            .properties
                            .get(key)
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(default)),
                    );
                }
                "fn" | "fn2" => {
                    ensure!(
                        a.len() == 2 && (0..16).contains(&n(0)?),
                        "QLIE font slot setting ABI"
                    );
                    let fonts = h.font_library(self.client)?;
                    let alias = fonts
                        .resolve_alias(&s(1))?
                        .or(fonts.resolve_alias("default")?)
                        .context("QLIE configured font and fallback are unavailable")?;
                    let o = self.objects.get_mut(&id).unwrap();
                    o.properties
                        .insert(format!("font_alias/{}", n(0)?), vec![Value::Text(alias)]);
                    o.properties
                        .insert(format!("fn2/{}", n(0)?), a[1..].to_vec());
                }
                "fst" | "faa" | "fsc" | "fst2" | "faa2" | "fsc2" => {
                    ensure!(
                        a.len() == 2 && (0..16).contains(&n(0)?),
                        "QLIE font style slot setting ABI"
                    );
                    self.objects.get_mut(&id).unwrap().properties.insert(
                        format!("{}2/{}", op.trim_end_matches('2'), n(0)?),
                        vec![Value::Int(if op.starts_with("fsc") {
                            n(1)? & 0xffffff
                        } else {
                            n(1)?
                        })],
                    );
                }
                "?fn" | "?faa" | "?fst" | "?fsc" => {
                    ensure!(a.len() <= 1, "QLIE font slot query ABI");
                    let slots = if a.is_empty() {
                        (0..16).collect::<Vec<_>>()
                    } else {
                        let index = n(0)?;
                        ensure!((0..16).contains(&index), "QLIE font slot query index");
                        vec![index]
                    };
                    for (result, index) in slots.into_iter().enumerate() {
                        let key = format!("{}2/{index}", op.trim_start_matches('?'));
                        let value = self.objects[&id]
                            .properties
                            .get(&key)
                            .and_then(|v| v.first())
                            .cloned();
                        if op == "?fn" {
                            m.result_text(
                                result,
                                value.map(|v| v.text()).unwrap_or_else(|| "default".into()),
                            );
                        } else {
                            m.result(
                                result,
                                value.unwrap_or(Value::Int(match op {
                                    "?faa" => 1,
                                    _ => 0,
                                })),
                            );
                        }
                    }
                }
                // fnl,slot,list (6EDE35) assigns font slot `slot`'s candidate
                // list to a list object. 504BB0 builds the 16 lists from
                // system/font/fontdata(.dat|.txt) keys font[n].list[m] =
                // name[:charset] after the engine default font; the system,
                // system_fix, system_pro and system_ext entries enumerate the
                // installed families, which here are the host's font aliases.
                "fnl" => {
                    ensure!(a.len() == 2, "QLIE font list ABI");
                    let slot = n(0)?;
                    let target = s(1);
                    ensure!(
                        m.object_types.get(&target).is_some_and(|k| k == "list"),
                        "QLIE fnl target is not a list object: {target}"
                    );
                    if !(0..16).contains(&slot) {
                        return Ok(true);
                    }
                    let fonts = h.font_library(self.client)?;
                    let installed = fonts.aliases()?;
                    let mut names = vec![fonts.resolve_alias("default")?.unwrap_or_default()];
                    if let Some(text) = self.text.get("system/font/fontdata.txt")
                        .or_else(|| self.text.get("system/font/fontdata.dat")) {
                        let entries: BTreeMap<String, String> = text
                            .lines()
                            .filter_map(|l| l.split_once('='))
                            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                            .collect();
                        for i in 0..32 {
                            let Some(value) = entries.get(&format!("font[{slot}].list[{i}]")) else {
                                continue;
                            };
                            let name = value.split(':').next().unwrap_or_default().trim();
                            if name.is_empty() {
                                continue;
                            }
                            if matches!(
                                name.to_ascii_lowercase().as_str(),
                                "system" | "system_fix" | "system_pro" | "system_ext"
                            ) {
                                names.extend(installed.iter().cloned());
                            } else {
                                names.push(name.to_owned());
                            }
                        }
                    }
                    let mut seen = BTreeSet::new();
                    names.retain(|n| seen.insert(n.to_ascii_lowercase()));
                    let text = names.join("\r\n");
                    if !self.objects.contains_key(&target) {
                        let layer = self.next_layer;
                        self.next_layer = self.next_layer.checked_add(1).context("QLIE object layer identity")?;
                        self.objects.insert(
                            target.clone(),
                            Object { kind: "list".into(), thread: m.thread_kind(), layer, gain: 1., ..Default::default() },
                        );
                    }
                    strings_install(self.objects.get_mut(&target).unwrap(), &text)?;
                }
                _ => {
                    // A settings read cannot corrupt state: answer the native
                    // "not configured" zero and keep the story running. The
                    // gap stays visible in diagnostics and the engine log.
                    let Some(property) = op.strip_prefix('?') else {
                        bail!("unsupported QLIE cfg method \\{op}");
                    };
                    let gap = format!("cfg/{property}");
                    if self.unavailable.insert(gap) {
                        log::warn!("QLIE cfg setting \\{op} has no host value; answering 0");
                    }
                    m.result(0, Value::Int(0));
                }
            }
            return Ok(true);
        }
        if matches!(kind.as_str(), "log" | "llog" | "flog") {
            let o = self.objects.get_mut(&id).unwrap();
            if kind == "log" && native_log::method(o, m, op, &a)? {
                return Ok(true);
            }
            match op {
                "lk" => o.locked = n(0)? != 0,
                "?lk" => m.result(0, Value::Int(i32::from(o.locked))),
                "i" | "cc" => {
                    o.lines.clear();
                    o.table.clear();
                    o.properties.clear();
                }
                "a" => {
                    if !o.locked {
                        if kind == "log" {
                            // TImoObjectDataLog / 5D39A0 uses a 256-entry ring.
                            // Four strings and four integers are independent
                            // result banks, including omitted argument defaults.
                            ensure!(a.len() <= 8, "QLIE message log append ABI");
                            let mut entry = Vec::with_capacity(8);
                            for i in 0..4 {
                                entry.push(Value::Text(
                                    a.get(i).map(Value::text).unwrap_or_default(),
                                ));
                            }
                            for i in 4..8 {
                                entry.push(Value::Int(
                                    a.get(i).map(Value::integer).transpose()?.unwrap_or(0),
                                ));
                            }
                            if o.lines.len() == 256 {
                                o.lines.remove(0);
                            }
                            o.lines.push(serde_json::to_string(&entry)?);
                        } else {
                            ensure!(o.lines.len() < 8192, "QLIE native log limit");
                            o.lines.push(serde_json::to_string(&a)?);
                        }
                    }
                }
                "s" if kind == "log" => {
                    ensure!((1..=9).contains(&a.len()), "QLIE message log replace ABI");
                    // 6DF3A8 / 5D3C30: index zero is the newest entry;
                    // an index outside the ring leaves it unchanged.
                    if let Ok(index) = usize::try_from(n(0)?) {
                        if let Some(index) = o.lines.len().checked_sub(index.saturating_add(1)) {
                            let mut entry = Vec::with_capacity(8);
                            for i in 1..5 {
                                entry.push(Value::Text(
                                    a.get(i).map(Value::text).unwrap_or_default(),
                                ));
                            }
                            for i in 5..9 {
                                entry.push(Value::Int(
                                    a.get(i).map(Value::integer).transpose()?.unwrap_or(0),
                                ));
                            }
                            o.lines[index] = serde_json::to_string(&entry)?;
                        }
                    }
                }
                "?c" => m.result(0, Value::Int(o.lines.len() as i32)),
                "ct" if kind == "log" => {
                    ensure!(a.len() == 1, "QLIE log text conversion ABI");
                    m.result_text(0, log_plain_text(&s(0)));
                }
                "?g" if kind == "log" => {
                    let index = usize::try_from(n(0)?)?;
                    let entry = o
                        .lines
                        .len()
                        .checked_sub(index + 1)
                        .and_then(|i| o.lines.get(i))
                        .map(|s| serde_json::from_str::<Vec<Value>>(s))
                        .transpose()?
                        .unwrap_or_default();
                    for i in 0..4 {
                        m.result_text(i, entry.get(i).map(Value::text).unwrap_or_default());
                        m.result(
                            i,
                            Value::Int(
                                entry
                                    .get(i + 4)
                                    .map(Value::integer)
                                    .transpose()?
                                    .unwrap_or(0),
                            ),
                        );
                    }
                }
                "?g" | "g" if kind != "log" => {
                    let key = s(0).to_ascii_lowercase();
                    let value = o.table.get(&key).cloned().unwrap_or_default();
                    let int_value = crate::expression::parse_integer(&value).unwrap_or(0);
                    m.result(0, Value::Int(int_value));
                    m.result_text(0, value);
                }
                "s" if kind != "log" => {
                    o.table.insert(s(0).to_ascii_lowercase(), s(1));
                }
                // flog d,name (5D50F8) deletes one named entry.
                "d" if kind == "flog" => {
                    o.table.remove(&s(0).to_ascii_lowercase());
                }
                // ?k answers the raw 6E9520 read state, k its ==1 test.
                // The native query clears every result bank first (5519FC);
                // callers concatenate ResultStr[0] with the message body, so a
                // stale value from an earlier `?ver` would be prefixed to
                // every line.
                "?k" | "?k2" | "k2" | "k" if kind == "llog" => {
                    native_log::clear_results(m);
                    m.result(0, Value::Int(i32::from(self.last_read)))
                }
                _ => bail!("unsupported QLIE native {kind} method \\{op}"),
            }
            return Ok(true);
        }
        if matches!(kind.as_str(), "tdat" | "mdat") {
            // 6FD388 TImoObjectDataStackSave: named reader saves kept in
            // memory in insertion order; mdat is embedded by dat\s flag 1.
            let store = kind.clone();
            let name = || crate::program::canonical(&s(0));
            match op {
                "lim" => {
                    ensure!(
                        a.len() == 1 && (0..=256).contains(&n(0)?),
                        "QLIE checkpoint count limit"
                    );
                    let stack = self.stacks.entry(store).or_default();
                    stack.limit = Some(n(0)? as usize);
                    stack.trim();
                }
                "?lim" => {
                    let limit = self.stacks.get(&store).and_then(|s| s.limit).unwrap_or(16);
                    m.result(0, Value::Int(limit as i32));
                }
                "i" => {
                    self.stacks.entry(store).or_default().entries.clear();
                }
                "g" | "?g" => {
                    ensure!(a.len() == 1, "QLIE checkpoint lookup ABI");
                    let name = name()?;
                    if self.stacks.get(&store).and_then(|s| s.get(&name)).is_some() {
                        m.result(0, Value::Int(1));
                    }
                }
                "d" => {
                    ensure!(a.len() == 1, "QLIE checkpoint remove ABI");
                    let name = name()?;
                    let stack = self.stacks.entry(store).or_default();
                    let before = stack.entries.len();
                    stack.entries.retain(|e| e.name != name);
                    if stack.entries.len() != before {
                        m.result(0, Value::Int(1));
                    }
                }
                "s" => {
                    ensure!((1..=3).contains(&a.len()), "QLIE checkpoint save ABI");
                    let flags = if a.len() >= 2 { n(1)? } else { 0 };
                    let mode = if a.len() >= 3 { n(2)? } else { 2 };
                    return self.save_reader(
                        h,
                        m,
                        save_metadata::SaveTarget::Memory { store, name: name()? },
                        flags,
                        mode,
                    );
                }
                "l" => {
                    ensure!(a.len() == 1, "QLIE checkpoint load ABI");
                    return self.load_reader(
                        h,
                        m,
                        save_metadata::SaveTarget::Memory { store, name: name()? },
                    );
                }
                "c" => {
                    ensure!((1..=9).contains(&a.len()), "QLIE checkpoint metadata ABI");
                    let strings = a[1..].iter().map(Value::text).collect::<Vec<_>>();
                    let done = self.memory_set_metadata(&store, &name()?, &strings)?;
                    m.result(0, Value::Int(i32::from(done)));
                }
                "cp" => {
                    ensure!(a.len() == 2, "QLIE checkpoint copy ABI");
                    let source = name()?;
                    let destination = crate::program::canonical(&s(1))?;
                    let stack = self.stacks.entry(store).or_default();
                    if let Some(entry) = stack.get(&source).cloned() {
                        stack.put(save_state::StackEntry {
                            name: destination,
                            envelope: entry.envelope,
                        });
                        m.result(0, Value::Int(1));
                    }
                }
                "gd" | "?gd" => {
                    ensure!(a.len() == 1, "QLIE checkpoint metadata query ABI");
                    let meta = self.memory_metadata(&store, &name()?);
                    self.report_metadata(m, meta)?;
                }
                _ => bail!("unsupported QLIE native checkpoint method \\{op}"),
            }
            return Ok(true);
        }
        if kind == "timer" {
            // 6D3644 TImoObjectDataTimer; 6AA42C defaults, 6AA598 ticking.
            let o = self.objects.get_mut(&id).unwrap();
            let int = |o: &Object, key: &str, default: i32| {
                o.properties
                    .get(key)
                    .and_then(|v| v.first())
                    .and_then(|v| v.integer().ok())
                    .unwrap_or(default)
            };
            match op {
                "i" => {
                    o.properties.retain(|k, _| !k.starts_with("timer/"));
                }
                "l" => {
                    ensure!((1..=2).contains(&a.len()), "QLIE timer label ABI");
                    o.properties
                        .insert("timer/label".into(), vec![Value::Text(s(0))]);
                    o.properties
                        .insert("timer/file".into(), vec![Value::Text(s(1))]);
                }
                "?l" => {
                    for (i, key) in ["timer/label", "timer/file"].into_iter().enumerate() {
                        let value = o
                            .properties
                            .get(key)
                            .and_then(|v| v.first())
                            .map(Value::text)
                            .unwrap_or_default();
                        m.result_text(i, value);
                    }
                }
                "t" => {
                    ensure!(a.len() == 1, "QLIE timer interval ABI");
                    o.properties
                        .insert("timer/interval".into(), vec![Value::Int(n(0)?.max(0))]);
                }
                "?t" => m.result(0, Value::Int(int(o, "timer/interval", 0))),
                "e" => {
                    o.properties.insert("timer/enabled".into(), vec![Value::Int(1)]);
                }
                "d" => {
                    o.properties.remove("timer/enabled");
                    o.properties.remove("timer/acc");
                }
                "?e" => m.result(
                    0,
                    Value::Int(i32::from(o.properties.contains_key("timer/enabled"))),
                ),
                "tt" => {
                    ensure!(a.len() == 1, "QLIE timer clock ABI");
                    o.properties.insert("timer/tt".into(), vec![Value::Int(n(0)?)]);
                }
                "?tt" => m.result(0, Value::Int(int(o, "timer/tt", 0))),
                "in" => {
                    ensure!(a.len() == 1, "QLIE timer input mask ABI");
                    o.properties.insert("timer/in".into(), vec![Value::Int(n(0)?)]);
                }
                "?in" => m.result(0, Value::Int(int(o, "timer/in", 255))),
                // +29 output group mask (6AA42C default 0xFF).
                "out" => {
                    ensure!(a.len() == 1, "QLIE timer output mask ABI");
                    o.properties.insert("timer/out".into(), vec![Value::Int(n(0)?)]);
                }
                "?out" => m.result(0, Value::Int(int(o, "timer/out", 255))),
                _ => bail!("unsupported QLIE timer method \\{op}"),
            }
            return Ok(true);
        }
        if kind == "dat" {
            match op {
                "s" => {
                    ensure!((1..=3).contains(&a.len()), "QLIE original-save ABI");
                    let flags = if a.len() >= 2 { n(1)? } else { 0 };
                    let mode = if a.len() >= 3 { n(2)? } else { 2 };
                    let name = crate::program::canonical(&s(0))?;
                    return self.save_reader(
                        h,
                        m,
                        save_metadata::SaveTarget::File(name),
                        flags,
                        mode,
                    );
                }
                "l" => {
                    ensure!(a.len() == 1, "QLIE original-load ABI");
                    let name = crate::program::canonical(&s(0))?;
                    return self.load_reader(h, m, save_metadata::SaveTarget::File(name));
                }
                "d" => {
                    ensure!(a.len() == 1, "QLIE original-save delete ABI");
                    return self.mutate_save(h, m, &s(0), save_metadata::Mutation::Delete);
                }
                "cp" => {
                    ensure!(a.len() == 2, "QLIE original-save copy ABI");
                    let destination = crate::program::canonical(&s(1))?;
                    return self.mutate_save(
                        h,
                        m,
                        &s(0),
                        save_metadata::Mutation::Copy { destination },
                    );
                }
                "c" => {
                    ensure!(
                        (1..=9).contains(&a.len()),
                        "QLIE original-save metadata update ABI"
                    );
                    return self.mutate_save(
                        h,
                        m,
                        &s(0),
                        save_metadata::Mutation::SetMetadata {
                            strings: a[1..].iter().map(Value::text).collect(),
                        },
                    );
                }
                "g" | "?g" | "gd" | "?gd" => {
                    //6DB24C: g/?g validates slot presence; gd/?gd emits
                    //seven calendar integers and eight metadata strings.
                    ensure!(a.len() == 1, "QLIE save query ABI");
                    return self.query_save(h, m, &s(0), matches!(op, "gd" | "?gd"));
                }
                _ => bail!("unsupported QLIE original-save method \\{op}"),
            }
        }
        if kind == "rep" {
            if op == "?r" {
                ensure!(a.len() == 1, "QLIE replacement query ABI");
                m.result_text(0, self.rewrite_line(&s(0), &id)?);
                return Ok(true);
            }
            let o = self.objects.get_mut(&id).unwrap();
            match op {
                "lk" => o.locked = n(0)? != 0,
                "a" => {
                    // Native TImoObjectDataReplace reads omitted trailing
                    // arguments as "" / 0 and updates an existing rule in place
                    // without growing the table.
                    let find = s(0);
                    let existing = o.lines.contains(&find);
                    ensure!(
                        (1..=3).contains(&a.len()) && (existing || o.lines.len() < 4096),
                        "QLIE replacement rule ABI/budget"
                    );
                    let mode = n(2)?;
                    ensure!(
                        (0..=3).contains(&mode),
                        "unsupported QLIE replacement mode {mode}"
                    );
                    let pattern = if mode == 0 {
                        regex::escape(&find)
                    } else {
                        find.clone()
                    };
                    o.regex_rules.insert(
                        find.clone(),
                        regex::RegexBuilder::new(&pattern)
                            .case_insensitive(mode == 0)
                            .size_limit(1024 * 1024)
                            .build()?,
                    );
                    if !existing {
                        o.lines.push(find.clone());
                    }
                    // 6BCC44 replaces an existing rule in place; a new rule is
                    // appended and the list re-sorted with CompareStr (6BCF80),
                    // so 6BC3E0's last-to-first pass prefers longer prefixes.
                    o.lines.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                    o.table.insert(find.clone(), s(1));
                    o.properties
                        .insert(format!("rule:{find}"), vec![Value::Int(mode)]);
                }
                "d" => {
                    let find = s(0);
                    o.lines.retain(|name| name != &find);
                    o.table.remove(&find);
                    o.regex_rules.remove(&find);
                    o.properties.remove(&format!("rule:{find}"));
                }
                "i" => {
                    o.lines.clear();
                    o.table.clear();
                    o.properties.clear();
                    o.regex_rules.clear();
                    o.locked = false;
                }
                "et" | "nt" => {
                    o.properties.insert(op.into(), a);
                }
                "?c" => m.result(0, Value::Int(o.lines.len() as i32)),
                //Native exposes the enabled byte here, despite the name ?lk.
                "?lk" => m.result(0, Value::Int(i32::from(!o.locked))),
                "?g" => {
                    ensure!(a.len() == 1, "QLIE replacement entry query ABI");
                    let index = n(0)?;
                    m.result_text(0, "");
                    m.result_text(1, "");
                    m.result(0, Value::Int(0));
                    if let Some(find) = usize::try_from(index)
                        .ok()
                        .and_then(|index| o.lines.get(index))
                    {
                        m.result_text(0, find);
                        m.result_text(1, o.table.get(find).cloned().unwrap_or_default());
                        m.result(
                            0,
                            o.properties
                                .get(&format!("rule:{find}"))
                                .and_then(|values| values.first())
                                .cloned()
                                .unwrap_or(Value::Int(0)),
                        );
                    }
                }
                _ => bail!("unsupported QLIE replacement method \\{op}"),
            }
            return Ok(true);
        }
        if kind == "math" {
            return self.math_method(m, op, &a);
        }
        if kind == "misc" {
            if let Some(done) = self.misc_native_method(h, m, op, &a)? {
                return Ok(done);
            }
        }
        if kind == "misc" && op != "prm" {
            return self.misc_method(h, m, op, &a);
        }
        if kind == "misc" && op == "prm" {
            ensure!(a.is_empty(), "QLIE command-line parameter ABI");
            // Native 6EF018 / prm returns ParamCount and at most 16 strings.
            // Host renderer/input options are never exposed as game arguments.
            m.result(0, Value::Int(self.config.parameters.len() as i32));
            for i in 0..16 {
                m.result_text(
                    i,
                    self.config.parameters.get(i).cloned().unwrap_or_default(),
                );
            }
            return Ok(true);
        }
        if kind == "skey" {
            if self.gesture_guide_method(h, m, op, &a)? {
                return Ok(true);
            }
            let o = self.objects.get_mut(&id).unwrap();
            match op {
                "i" => {
                    o.properties.clear();
                    o.locked = false;
                }
                "lk" => o.locked = n(0)? != 0,
                "?lk" => m.result(0, Value::Int(i32::from(o.locked))),
                "a" => {
                    ensure!(
                        (2..=5).contains(&a.len()) && o.properties.len() < 512,
                        "QLIE key binding"
                    );
                    let code = n(0)?;
                    o.properties.insert(code.to_string(), a[1..].to_vec());
                    o.properties.insert(
                        format!("source/{code}"),
                        vec![Value::Text(m.reader_path().to_owned())],
                    );
                }
                // d,code (6CA898) removes one binding.
                "d" => {
                    let code = n(0)?;
                    o.properties.remove(&code.to_string());
                    o.properties.remove(&format!("source/{code}"));
                }
                // dc,n (+30): the sound channel of the key-click effect,
                // clamped to the manager's channel range (64 slots here).
                "dc" => {
                    let channel = n(0)?.clamp(0, 63);
                    o.properties.insert("native/dc".into(), vec![Value::Int(channel)]);
                }
                _ => bail!("unsupported QLIE system key method \\{op}"),
            };
            return Ok(true);
        }
        if kind == "sys" {
            if self.sys_native_method(h, m, &id, op, &a)? {
                return Ok(true);
            }
            let o = self.objects.get_mut(&id).unwrap();
            match op {
                "dskp" => {
                    m.result(0, Value::Int(i32::from(h.now_ms() < self.skip_until)));
                }
                // skp and ?skp both answer the skip flag (6D9434 LABEL_48).
                "?skp" | "skp" => {
                    let mode = o
                        .properties
                        .get("p")
                        .and_then(|v| v.first())
                        .map(Value::integer)
                        .transpose()?
                        .unwrap_or(0);
                    m.result(
                        0,
                        Value::Int(i32::from(
                            mode >= 3
                                || self.input.buttons_down & crysirror_core::service::buttons::CTRL
                                    != 0,
                        )),
                    );
                }
                "?mrd" => {
                    let frame = std::iter::once(&m.frame)
                        .chain(m.stack.iter().rev())
                        .find(|f| {
                            f.path.starts_with("script/") && !f.path.starts_with("script/title/")
                        })
                        .unwrap_or(&m.frame);
                    let label = m.programs[&frame.path]
                        .labels
                        .iter()
                        .filter(|(_, pc)| **pc <= frame.pc)
                        .max_by_key(|(_, pc)| **pc)
                        .map(|(s, _)| s.clone())
                        .unwrap_or_default();
                    m.result_text(0, frame.path.clone());
                    m.result_text(1, label);
                    m.result(0, Value::Int(i32::try_from(m.frame.pc)?));
                }
                "eve" => {
                    ensure!(a.len() == 2, "QLIE system event ABI");
                    ensure!(
                        s(0).eq_ignore_ascii_case("OnFrame"),
                        "unsupported QLIE system event {}",
                        s(0)
                    );
                    o.properties.insert(
                        format!("eve:{}", s(0).to_ascii_lowercase()),
                        vec![a[1].clone(), Value::Text(m.reader_path().to_owned())],
                    );
                }
                "ap" => {
                    o.properties.insert("ap".into(), a);
                }
                "?mt" => {
                    m.result(0, Value::Int(i32::try_from(self.tick_ms)?));
                }
                "?ap" => {
                    m.result(
                        0,
                        o.properties
                            .get("ap")
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(0)),
                    );
                }
                // 6D9434: n stores seven save-metadata strings with [...]
                // tags removed (6D9158); n2,i,s stores one raw (i <= 6).
                "n" => {
                    for i in 0..7 {
                        let mut depth = 0i32;
                        let plain: String = a
                            .get(i)
                            .map(Value::text)
                            .unwrap_or_default()
                            .chars()
                            .filter(|c| match c {
                                '[' => {
                                    depth += 1;
                                    false
                                }
                                ']' => {
                                    depth -= 1;
                                    false
                                }
                                _ => depth == 0,
                            })
                            .collect();
                        o.properties
                            .insert(format!("meta/{i}"), vec![Value::Text(plain)]);
                    }
                }
                "n2" => {
                    ensure!(a.len() == 2, "QLIE save metadata string ABI");
                    if let Ok(index) = u32::try_from(n(0)?) {
                        if index <= 6 {
                            o.properties
                                .insert(format!("meta/{index}"), vec![Value::Text(s(1))]);
                        }
                    }
                }
                "?n" => {
                    for i in 0..8 {
                        let value = o
                            .properties
                            .get(&format!("meta/{i}"))
                            .and_then(|v| v.first())
                            .map(Value::text)
                            .unwrap_or_default();
                        m.result_text(i, value);
                    }
                }
                "lk" | "lkc" | "p" | "tz" => {
                    o.properties.insert(op.into(), a);
                }
                // 6D9434: sr stores a raw @@label (6E9000) at system+28;
                // fcs stores the form-close save filename at system+32.
                "sr" | "fcs" => {
                    ensure!(a.len() == 1, "QLIE system string field ABI");
                    o.properties.insert(op.into(), vec![Value::Text(s(0))]);
                }
                "?sr" | "?fcs" => {
                    let value = o
                        .properties
                        .get(op.trim_start_matches('?'))
                        .and_then(|v| v.first())
                        .map(Value::text)
                        .unwrap_or_default();
                    m.result_text(0, value);
                }
                // tef: thumbnail effect mode/x/y at system+412..420, applied
                // by 6D5218 to the save thumbnail.
                "tef" => {
                    ensure!((1..=3).contains(&a.len()), "QLIE thumbnail effect ABI");
                    let values = (0..3)
                        .map(|i| a.get(i).map(Value::integer).transpose())
                        .collect::<Result<Vec<_>>>()?
                        .into_iter()
                        .map(|v| Value::Int(v.unwrap_or(0)))
                        .collect();
                    o.properties.insert("tef".into(), values);
                }
                "?tef" => {
                    let values = o.properties.get("tef").cloned().unwrap_or_default();
                    for i in 0..3 {
                        m.result(i, values.get(i).cloned().unwrap_or(Value::Int(0)));
                    }
                }
                // 6D9434 in/?in: the global input mask at system+364. The
                // constructor default is 0xFFFFFFF; an omitted argument 0xFFFFFF.
                "in" => {
                    let mask = if a.is_empty() { 0xFFFFFF } else { n(0)? };
                    o.properties.insert("in".into(), vec![Value::Int(mask)]);
                    let thread = o.thread;
                    self.thread_ui(h, thread, thread == self.input_thread())?;
                }
                "?in" => {
                    let mask = o
                        .properties
                        .get("in")
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or(Value::Int(0xFFFFFFF));
                    m.result(0, mask);
                }
                // ?ver returns the build string literal and 1 (6DB154).
                "?ver" => {
                    m.result_text(0, "Release");
                    m.result(0, Value::Int(1));
                }
                // ?gs returns the configured game screen width/height.
                "?gs" => {
                    m.result(0, Value::Int(i32::try_from(self.config.canvas[0])?));
                    m.result(1, Value::Int(i32::try_from(self.config.canvas[1])?));
                }
                "?lk" | "?lkc" | "?p" => {
                    m.result(
                        0,
                        o.properties
                            .get(op.trim_start_matches('?'))
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(0)),
                    );
                }
                _ => bail!("unsupported QLIE system method \\{op}"),
            }
            return Ok(true);
        }
        if matches!(kind.as_str(), "cam" | "camex") {
            return self.camera_method(h, m, &id, op, &a);
        }
        if matches!(kind.as_str(), "msg" | "btn" | "sbtn") {
            if let Some(done) = self.glyph_picture_method(h, m, &id, op, &a)? {
                return Ok(done);
            }
        }
        if matches!(kind.as_str(), "msg" | "btn" | "sbtn")
            && self.message_method(h, m, &id, ins, &a)?
        {
            return Ok(true);
        }
        if kind == "bar" {
            return self.bar_method(h, m, &id, op, &a);
        }
        if kind == "eff" {
            return self.effect(h, m, op, &a);
        }
        if kind == "inp" {
            if self.input_device_method(h, m, &id, op, &a)? {
                return Ok(true);
            }
            match op {
                // 6F98D0 ?mw: this frame's accumulated WheelDelta (+100),
                // +120 per notch away from the user. The host input frame
                // carries notch edges, at most one per direction per frame.
                "?mw" => {
                    use crysirror_core::service::buttons as B;
                    let up = i32::from(self.input.buttons_pressed & B::WHEEL_UP != 0);
                    let down = i32::from(self.input.buttons_pressed & B::WHEEL_DOWN != 0);
                    m.result(0, Value::Int(120 * (up - down)));
                }
                // swp,1 -> 5C7DA0 clears the swipe latch and velocity.
                "swp" => {
                    ensure!(a.len() == 1, "QLIE swipe reset ABI");
                    if n(0)? == 1 {
                        self.swipe.reset_latch();
                    }
                }
                // ?swp,masked -> 5C845C (shared pointer_swipe tracker).
                "?swp" => {
                    ensure!(a.len() <= 1, "QLIE swipe query ABI");
                    let r = self.swipe.report(n(0)? == 1);
                    let values = [
                        r.start[0], r.start[1], r.pointer[0], r.pointer[1], r.state,
                        r.direction, r.delta[0], r.delta[1],
                    ];
                    for (i, v) in values.into_iter().enumerate() {
                        m.result(i, Value::Int(v));
                    }
                }
                // ?mgp,flag (5C7F50): press xy, pointer xy, drag buttons
                // (drag-masked when flag is 1) and the eight-way gesture
                // direction (-1 within the drag threshold).
                "?mgp" => {
                    ensure!(a.len() <= 1, "QLIE gesture query ABI");
                    let g = self.swipe.gesture(n(0)? == 1, true);
                    let values = [
                        g.press[0], g.press[1], g.pointer[0], g.pointer[1], g.buttons, g.direction,
                    ];
                    for (i, v) in values.into_iter().enumerate() {
                        m.result(i, Value::Int(v));
                    }
                }
                "?mge" => m.result(
                    0,
                    self.objects[&id]
                        .properties
                        .get("mge")
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or(Value::Int(0)),
                ),
                "?mp" => {
                    m.result(0, Value::Int(self.input.pointer_x));
                    m.result(1, Value::Int(self.input.pointer_y));
                }
                "gbc" | "gsc" => {
                    ensure!(a.is_empty(), "QLIE native input receipt ABI");
                    m.result_obj(0, Value::Int(0));
                    let poll_thread = self.input_thread();
                    let selected = if op == "gbc" {
                        // Poll only ordinary `btn` subtrees: `sbtn` clicks dispatch
                        // through `button_callbacks`, and polling them here would
                        // steal choices or strand `input/pending_click` on visible
                        // system buttons.
                        let buttons = self
                            .objects
                            .iter()
                            .filter(|(_, o)| {
                                o.kind == "btn"
                                    && o.ui_registered
                                    && o.thread == poll_thread
                            })
                            .map(|(id, o)| (id.clone(), o.layer))
                            .collect::<Vec<_>>();
                        for (button, layer) in buttons {
                            let result =
                                h.query_engine(self.client, EngineQuery::UiSubtreeEvents(layer))?;
                            let events: Vec<serde_json::Value> = serde_json::from_slice(&result)?;
                            if events.iter().any(|e| e["kind"] == "activate") {
                                let o = self.objects.get_mut(&button).unwrap();
                                if o.visible && !o.locked {
                                    o.properties
                                        .insert("input/pending_click".into(), vec![Value::Int(1)]);
                                }
                            }
                        }
                        self.objects
                            .iter()
                            .find(|(_, o)| {
                                o.kind == "btn"
                                    && o.thread == poll_thread
                                    && o.properties.contains_key("input/pending_click")
                            })
                            .map(|(id, _)| id.clone())
                    } else {
                        self.objects
                            .iter()
                            .find(|(_, o)| {
                                o.kind == "bar"
                                    && o.thread == poll_thread
                                    && o.properties.contains_key("bar/pending_change")
                            })
                            .map(|(id, _)| id.clone())
                    };
                    if let Some(selected) = selected {
                        let o = self.objects.get_mut(&selected).unwrap();
                        o.properties.remove(if op == "gbc" {
                            "input/pending_click"
                        } else {
                            "bar/pending_change"
                        });
                        m.result_obj(0, Value::Text(selected));
                        for index in 0..4 {
                            m.result_text(
                                index,
                                o.properties
                                    .get("us")
                                    .and_then(|v| v.get(index))
                                    .map(Value::text)
                                    .unwrap_or_default(),
                            );
                            m.result(
                                index,
                                o.properties
                                    .get("ui")
                                    .and_then(|v| v.get(index))
                                    .cloned()
                                    .unwrap_or(Value::Int(0)),
                            );
                        }
                    }
                }
                // swe,mask[,inertia]: 6F98D0 stores +428/+432 (inertia
                // defaults to 1).
                "swe" => {
                    let inertia = if a.len() >= 2 { n(1)? } else { 1 };
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), vec![Value::Int(n(0)?), Value::Int(inertia)]);
                }
                // mge,v only stores +424 for ?mge; scripts poll ?mgp.
                "mge" => {
                    ensure!(a.len() == 1, "QLIE gesture enable ABI");
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), vec![Value::Int(n(0)?)]);
                }
                "sc" | "?sc" => {
                    use crysirror_core::service::buttons as B;
                    // Native input dispatch clears the screen-click latch when
                    // a click targets an active interactive widget, so scripts
                    // polling `inp\sc` before `inp\gbc` still deliver button clicks.
                    let (pending_widget, pointer_on_widget) =
                        self.active_widget_claims_click(h)?;
                    let mut clicked = !pending_widget
                        && (self.input.buttons_pressed & (B::ENTER | B::SPACE) != 0
                            || (!pointer_on_widget
                                && self.input.buttons_pressed & B::MOUSE_LEFT != 0));
                    if !pending_widget {
                        if let Some(keys) = self
                            .objects
                            .get(&Self::builtin("skey", self.objects[&id].thread))
                            .filter(|o| !o.locked)
                        {
                            for (key, binding) in &keys.properties {
                                let Ok(code) = key.parse::<i32>() else {
                                    continue;
                                };
                                if !binding.first().is_some_and(|v| {
                                    matches!(
                                        v.text().to_ascii_lowercase().as_str(),
                                        "click" | "keyclick"
                                    )
                                }) {
                                    continue;
                                }
                                if pointer_on_widget && (code & 0xFFF) == 1 {
                                    continue;
                                }
                                clicked |= self.native_key_active(code)?;
                            }
                        }
                    }
                    m.result(0, Value::Int(i32::from(clicked)));
                }
                // 6F95A0 k2,code...: every active code (at most 16) in
                // argument order; 6F9734 kl2,first,last scans a code range,
                // where codes the host cannot produce are never active.
                "k2" | "kl2" => {
                    let codes: Vec<i32> = if op == "k2" {
                        a.iter().map(Value::integer).collect::<Result<_>>()?
                    } else {
                        ensure!(a.len() == 2, "QLIE key range query ABI");
                        (n(0)?..=n(1)?).take(0x100000).collect()
                    };
                    let mut active = Vec::new();
                    for code in codes {
                        let on = if op == "kl2" {
                            self.native_key_active(code).unwrap_or(false)
                        } else {
                            self.native_key_active(code)?
                        };
                        if on && active.len() < 16 {
                            active.push(code);
                        }
                    }
                    if active.is_empty() {
                        m.result(0, Value::Int(0));
                    }
                    for (i, code) in active.into_iter().enumerate() {
                        m.result(i, Value::Int(code));
                    }
                }
                // Early QLIE kl[,mode...]: scans VK 0..=0xFF (skipping Shift/Ctrl/Alt
                // VKs 0x10..=0x12) per mode and stores up to 16 active codes.
                "kl" => {
                    let modes: Vec<i32> = if a.is_empty() {
                        vec![0]
                    } else {
                        a.iter().map(Value::integer).collect::<Result<_>>()?
                    };
                    let mut active = Vec::new();
                    'scan: for mode in modes {
                        for vk in 0..=0xFF {
                            if matches!(vk, 0x10 | 0x11 | 0x12) {
                                continue;
                            }
                            let code = (mode & !0xFF) | vk;
                            if self.native_key_active(code).unwrap_or(false) {
                                active.push(code);
                                if active.len() >= 16 {
                                    break 'scan;
                                }
                            }
                        }
                    }
                    for i in 0..16 {
                        m.result(i, Value::Int(active.get(i).copied().unwrap_or(0)));
                    }
                }
                _ => bail!("unsupported QLIE input method \\{op}"),
            }
            return Ok(true);
        }
        // Filter application is asynchronous: `image_filter` returns false
        // while its job runs, which must keep the instruction pending. The
        // generic `abmp || image` dispatch below treats false as "not handled"
        // and would then reject `flt` as an unsupported image method.
        if matches!(kind.as_str(), "img" | "btn" | "msg" | "simg" | "sbtn") && op == "flt" {
            ensure!((1..=2).contains(&a.len()), "QLIE filter ABI");
            let slot = usize::try_from(n(0)?).context("QLIE filter slot")?;
            ensure!(slot < 32, "QLIE filter slot");
            return self.image_filter(h, &id, slot, &s(1));
        }
        if matches!(kind.as_str(), "img" | "btn" | "msg" | "simg" | "sbtn")
            && (self.abmp_native_method(h, m, &id, op, &a)?
                || self.image_native_method(h, m, &id, op, &a)?)
        {
            return Ok(true);
        }
        if kind == "theora" && self.theora_native_method(h, m, &id, op, &a)? {
            return Ok(true);
        }
        if kind == "snd" && self.snd_native_method(h, m, &id, op, &a)? {
            return Ok(true);
        }
        if matches!(
            kind.as_str(),
            "img" | "btn" | "msg" | "simg" | "sbtn" | "theora" | "snd"
        ) {
            match op {
                "ck" if matches!(kind.as_str(), "btn" | "sbtn") => {
                    ensure!(a.len() == 1, "QLIE button checked-state ABI");
                    let checked = n(0)? != 0;
                    let o = self.objects.get_mut(&id).unwrap();
                    let was_checked = o
                        .properties
                        .get("ck")
                        .and_then(|v| v.first())
                        .and_then(|v| v.integer().ok())
                        .unwrap_or(0)
                        != 0;
                    o.properties
                        .insert("ck".into(), vec![Value::Int(i32::from(checked))]);
                    if !o.locked && (checked || was_checked) {
                        // 6A1D70/6A1D08 use dedicated enable/disable motions;
                        // when a button (like BIMAN1 SoundButton.b) defines
                        // `*OnCheck` without `*OnCheckDisable`/`*OffCheck`,
                        // unchecking must fall back to `*OffMouse` / `*Enable`
                        // so the button does not stay stuck on `*OnCheck`
                        // (which omits its Hit track and locks the button out).
                        // The chain is a compatibility guess, so
                        // apply_button_motion logs when nothing matches.
                        let names: &[&str] = if checked {
                            &["*OnCheckEnable", "*OnCheck", "*OnCheckOffMouse"]
                        } else {
                            &["*OnCheckDisable", "*OffCheck", "*OffMouse", "*Enable"]
                        };
                        apply_button_motion(o, names, h.now_ms());
                    }
                }
                "?ck" if matches!(kind.as_str(), "btn" | "sbtn") => {
                    ensure!(a.is_empty(), "QLIE button checked-state query ABI");
                    m.result(
                        0,
                        self.objects[&id]
                            .properties
                            .get("ck")
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(0)),
                    );
                }
                "?lk" => {
                    ensure!(a.is_empty(), "QLIE image lock query ABI");
                    m.result(0, Value::Int(i32::from(self.objects[&id].locked)));
                }
                "sc" if kind != "snd" => {
                    //The image dispatcher and5D03D0 bind the original snd[] slot, not the
                    //currently playing engine voice. A later snd reload must
                    //remain visible to the animation's wave observation.
                    ensure!(
                        a.len() == 1 && (-1..64).contains(&n(0)?),
                        "QLIE animation wave channel"
                    );
                    self.objects.get_mut(&id).unwrap().wave_channel = u32::try_from(n(0)?).ok();
                }
                "?sc" if kind != "snd" => {
                    ensure!(a.is_empty(), "QLIE animation wave channel query ABI");
                    m.result(
                        0,
                        Value::Int(
                            self.objects[&id]
                                .wave_channel
                                .map(|v| v as i32)
                                .unwrap_or(-1),
                        ),
                    );
                }
                "wim" if kind != "snd" => {
                    ensure!(a.len() == 1, "QLIE animation wave multiplier ABI");
                    let percent = n(0)?.max(0);
                    let o = self.objects.get_mut(&id).unwrap();
                    o.wave_multiplier = Some((f64::from(percent) / 100.) as f32);
                    o.properties.insert("wim".into(), vec![Value::Int(percent)]);
                }
                "?wim" if kind != "snd" => {
                    ensure!(a.is_empty(), "QLIE animation wave multiplier query ABI");
                    m.result(
                        0,
                        self.objects[&id]
                            .properties
                            .get("wim")
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(100)),
                    );
                }
                "i" => {
                    let old = self.objects.remove(&id).unwrap();
                    let layer = old.layer;
                    let kind = old.kind.clone();
                    let thread = old.thread;
                    self.free_object(h, old)?;
                    self.objects.insert(
                        id,
                        Object {
                            kind,
                            layer,
                            thread,
                            gain: 1.,
                            ..Default::default()
                        },
                    );
                }
                "l" => {
                    if s(0).is_empty() {
                        let mut old = self.objects.remove(&id).unwrap();
                        if kind == "snd" {
                            if old.channel != 0 {
                                h.submit_audio(
                                    self.client,
                                    AudioRequest::Stop {
                                        channel: old.channel,
                                        fade_ms: 0.,
                                    },
                                )?;
                            }
                            old.properties.remove("sk");
                        }
                        old.properties.retain(|k, _| {
                            !k.starts_with("save/replace/") && !k.starts_with("empty_slot/")
                        });
                        let mut message = old.message.take();
                        if let Some(message) = &mut message {
                            message.created = false;
                            message.bound_parent = None;
                        }
                        self.free_visual(h, &old)?;
                        self.objects.insert(
                            id,
                            Object {
                                kind: old.kind,
                                thread: old.thread,
                                layer: old.layer,
                                position: old.position,
                                properties: old.properties,
                                gain: old.gain,
                                message,
                                ..Default::default()
                            },
                        );
                        return Ok(true);
                    }
                    if !self.objects[&id].preparing {
                        self.objects
                            .get_mut(&id)
                            .unwrap()
                            .properties
                            .retain(|k, _| {
                                !k.starts_with("save/replace/") && !k.starts_with("empty_slot/")
                            });
                    }
                    if super::visual::is_game_thread_image_path(&s(0)) {
                        return self.load_game_thread_image(h, &id, &s(0));
                    }
                    let path = if kind == "theora" {
                        self.resolve_movie(m, &s(0))?
                    } else {
                        self.resolve(m, &s(0))?
                    };
                    if !matches!(kind.as_str(), "theora" | "snd")
                        && !super::visual::is_movie_path(&path)
                        && !path.starts_with("$$$")
                    {
                        // Native `\l,file,slot0,slot1,...` binds loose images
                        // to the animation's image slots. The container often
                        // carries only placeholder parts (Button.b ships the
                        // Start pair) while each menu button names its own
                        // Load/System/... pair here.
                        let mut slots = Vec::new();
                        for (index, value) in a.iter().skip(1).enumerate() {
                            let name = value.text();
                            if name.is_empty() {
                                continue;
                            }
                            let resolved = if name.starts_with("$$$") {
                                name
                            } else {
                                self.resolve(m, &name)?
                            };
                            slots.push((index, resolved));
                        }
                        slots.sort_by_key(|(index, _)| *index);
                        // Re-executing a pending `\l` must not reset slots that
                        // were already installed. The marker is separate from
                        // the pending `load/slot/*` keys so retries can resume.
                        let signature = slots
                            .iter()
                            .map(|(index, path)| format!("{index}:{path}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let same = self.objects[&id]
                            .properties
                            .get("load/slot-set")
                            .and_then(|v| v.first())
                            .is_some_and(|value| value.text() == signature);
                        if !same {
                            let object = self.objects.get_mut(&id).unwrap();
                            object
                                .properties
                                .retain(|key, _| !key.starts_with("load/slot/"));
                            object.properties.insert(
                                "load/slot-set".into(),
                                vec![Value::Text(signature.clone())],
                            );
                            for (index, slot_path) in &slots {
                                object.properties.insert(
                                    format!("load/slot/{index}"),
                                    vec![Value::Text(slot_path.clone())],
                                );
                            }
                            if !slots.is_empty() {
                                self.slot_overrides_dirty = true;
                            }
                        }
                        if !slots.is_empty() {
                            // A pending `\l` is re-executed every frame. Once
                            // the container is decoded, do not reload it: the
                            // reload would cancel the in-flight slot image job
                            // and the instruction would never finish.
                            let loaded = self.objects[&id].asset.as_deref() == Some(path.as_str())
                                && !self.objects[&id].preparing
                                && (self.objects[&id].bundle.is_some()
                                    || self.objects[&id].pending_blob.is_some());
                            if !loaded && !self.load_image(h, &id, &path)? {
                                return Ok(false);
                            }
                            // Only ABMP containers have image slots. A plain
                            // image with surplus `\l` arguments has nothing to
                            // wait for.
                            if self.objects[&id].bundle.is_none() {
                                return Ok(true);
                            }
                            // The render-side pass clears the dirty flag while
                            // the container bundle is still loading. This
                            // instruction owns the pending slots, so re-arm it
                            // before driving the replacement jobs to completion.
                            self.slot_overrides_dirty = true;
                            // Install every replacement before the instruction
                            // completes, so the object is never published with
                            // the container's placeholder slot images.
                            loop {
                                let pending = self.objects[&id]
                                    .properties
                                    .keys()
                                    .filter(|key| key.starts_with("load/slot/"))
                                    .count();
                                if pending == 0 {
                                    break;
                                }
                                self.update_slot_overrides_for(h, Some(&id))?;
                                let after = self.objects[&id]
                                    .properties
                                    .keys()
                                    .filter(|key| key.starts_with("load/slot/"))
                                    .count();
                                if after == pending {
                                    return Ok(false);
                                }
                            }
                            return Ok(true);
                        }
                    }
                    if kind == "theora" || kind == "snd" {
                        let o = self.objects.get_mut(&id).unwrap();
                        if kind == "snd" && o.asset.as_deref() != Some(&path) {
                            // Native 5C3F8C -> 582A88 -> 582858 closes the old
                            // decoder and starts the new source at zero. The
                            // previous source's seek is not a new-file offset.
                            if o.channel != 0 {
                                h.submit_audio(
                                    self.client,
                                    AudioRequest::Stop {
                                        channel: o.channel,
                                        fade_ms: 0.,
                                    },
                                )?;
                            }
                            o.channel = 0;
                            o.properties.remove("sk");
                        }
                        o.asset = Some(path);
                        return Ok(true);
                    }
                    return self.load_image(h, &id, &path);
                }
                "li" => {
                    let source = s(1);
                    let path = if source.is_empty() || source.starts_with("$$$") {
                        source
                    } else {
                        self.resolve(m, &source)?
                    };
                    // 5D2054 records the slot name for ?li (+144).
                    if let Ok(slot @ 0..32) = usize::try_from(n(0)?) {
                        self.objects.get_mut(&id).unwrap().properties.insert(format!("li/{slot}"), vec![Value::Text(s(1))]);
                    }
                    return self.replace_image(h, &id, usize::try_from(n(0)?)?, &path);
                }
                "ls" => {
                    let index = usize::try_from(n(0)?)?;
                    ensure!(index < 256, "QLIE animation sound slot limit");
                    let source = s(1);
                    // 5D220C records the slot name for ?ls (+536).
                    if index < 32 {
                        self.objects
                            .get_mut(&id)
                            .unwrap()
                            .properties
                            .insert(format!("ls/{index}"), vec![Value::Text(source.clone())]);
                    }
                    if source.is_empty() {
                        if let Some(bundle) = self.objects.get_mut(&id).unwrap().bundle.as_mut() {
                            if let Some(sound) = bundle.sounds.get_mut(index) {
                                sound.bytes = Arc::from([]);
                                sound.name.clear();
                            }
                        }
                        return Ok(true);
                    }
                    let path = self.resolve(m, &source)?;
                    let bytes = if let Some(cached) = self.blob_cache.get(&path) {
                        cached.clone()
                    } else {
                        if self
                            .load
                            .as_ref()
                            .is_some_and(|(expected, _)| expected != &path)
                        {
                            self.load = None;
                        }
                        if self.load.is_none() {
                            let storage = h.storage(self.client)?;
                            let source = path.clone();
                            let client = self.client;
                            self.load = Some((
                                path.clone(),
                                self.pool.spawn(move |cancel| {
                                    resources::load(storage, client, &source, &cancel)
                                })?,
                            ));
                        }
                        let (expected, job) = self.load.as_mut().unwrap();
                        ensure!(
                            expected == &path,
                            "QLIE replacement sound completion identity"
                        );
                        let loaded = match job.try_take() {
                            Ok(Some(loaded)) => loaded,
                            Ok(None) => return Ok(false),
                            Err(error) => {
                                self.load = None;
                                let owner = self
                                    .objects
                                    .get(&id)
                                    .and_then(|o| o.asset.clone())
                                    .unwrap_or_else(|| path.clone());
                                self.degrade_asset(
                                    "sound",
                                    &format!("{owner} ls/{index}"),
                                    format!("{error:#}"),
                                );
                                return Ok(true);
                            }
                        };
                        self.load = None;
                        let resources::Loaded::Blob(bytes) = loaded else {
                            let owner = self
                                .objects
                                .get(&id)
                                .and_then(|o| o.asset.clone())
                                .unwrap_or_else(|| path.clone());
                            self.degrade_asset(
                                "sound",
                                &format!("{owner} ls/{index}"),
                                "replacement is an animation bundle",
                            );
                            return Ok(true);
                        };
                        if !path.starts_with("$$$") {
                            self.remember_blob(&path, &bytes);
                        }
                        bytes
                    };
                    let Some(bundle) = self
                        .objects
                        .get_mut(&id)
                        .unwrap()
                        .bundle
                        .as_mut()
                    else {
                        // Some QLIE scripts replace a window sound before the
                        // object has an ABMP animation bundle. The command has
                        // no slot to attach to; keep the VM running and leave
                        // the requested path recorded in `ls/{index}`.
                        return Ok(true);
                    };
                    while bundle.sounds.len() <= index {
                        bundle.sounds.push(resources::Member {
                            name: String::new(),
                            bytes: Arc::from([]),
                            metadata: json!({}),
                            slot: usize::MAX,
                            nested: None,
                            model: None,
                            scene_model: None,
                        });
                    }
                    let sound = &mut bundle.sounds[index];
                    sound.bytes = bytes;
                    sound.name = path;
                }
                "s" if kind == "snd" => {
                    ensure!(a.len() <= 1, "QLIE sound stop ABI");
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .remove("save/sound_loops");
                    let channel = self.objects[&id].channel;
                    if channel != 0 {
                        h.submit_audio(
                            self.client,
                            AudioRequest::Stop {
                                channel,
                                fade_ms: (n(0)?.max(0) as f32).min(600_000.),
                            },
                        )?;
                    }
                }
                "p" | "p2" if kind == "snd" => {
                    if self.objects[&id].asset.is_none() {
                        return Ok(true);
                    }
                    let loops = if op == "p" && n(0)? != 0 { -1 } else { n(0)? };
                    if loops == -2 && self.objects[&id].channel != 0 {
                        h.submit_audio(
                            self.client,
                            AudioRequest::Resume {
                                channel: self.objects[&id].channel,
                                delay_ms: 0.,
                                fade_ms: 0.,
                            },
                        )?;
                        return Ok(true);
                    }
                    return self.play_sound(h, &id, loops);
                }
                // 6DC194 fo: per-channel filter stages (584CF4), applied by
                // the next playback through a prepared shared PCM chain.
                "fo" if kind == "snd" => {
                    ensure!(a.len() == 1, "QLIE sound filter ABI");
                    super::sound_filters::parse(&s(0))?;
                    let o = self.objects.get_mut(&id).unwrap();
                    if s(0).is_empty() {
                        o.properties.remove("fo");
                    } else {
                        o.properties.insert("fo".into(), vec![Value::Text(s(0))]);
                    }
                }
                "sk" if kind == "snd" => {
                    ensure!(a.len() == 1 && n(0)? >= 0, "QLIE sound seek ABI");
                    if let Some((owner, ticket)) = &self.audio_seek {
                        ensure!(owner == &id, "QLIE sound seek continuation owner");
                        let status = h.audio_seek_preparation(self.client, *ticket)?;
                        match status.phase {
                            AudioPreparePhase::Pending => return Ok(false),
                            AudioPreparePhase::Ready => {
                                h.release_audio_seek(self.client, *ticket)?;
                                self.audio_seek = None;
                            }
                            AudioPreparePhase::Failed => {
                                let error = status.error;
                                h.release_audio_seek(self.client, *ticket)?;
                                self.audio_seek = None;
                                bail!("QLIE sound seek failed: {error:?}");
                            }
                        }
                    } else {
                        let channel = self.objects[&id].channel;
                        if channel != 0 {
                            if let Some(info) = h.audio_info(self.client, channel)? {
                                let frame = (n(0)? as u64)
                                    .checked_mul(u64::from(info.source_rate))
                                    .context("QLIE sound seek frame overflow")?
                                    / 1000;
                                let ticket = h.begin_audio_seek(self.client, channel, frame)?;
                                self.audio_seek = Some((id.clone(), ticket));
                                return Ok(false);
                            }
                        }
                    }
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), a);
                }
                "pan" if kind == "snd" => {
                    let o = self.objects.get_mut(&id).unwrap();
                    let channel = o.channel;
                    o.properties.insert(op.into(), a.clone());
                    if channel != 0 {
                        h.submit_audio(
                            self.client,
                            AudioRequest::SetPan {
                                channel,
                                pan: (n(0)? as f32 / 512. + 0.5).clamp(0., 1.),
                                fade_ms: (n(1)?.max(0) as f32).min(600_000.),
                            },
                        )?;
                    }
                }
                // 6DC194 ?sk -> 5C4B2C: decoder stream position, rounded ms.
                "?sk" if kind == "snd" => {
                    let time = h
                        .audio_info(self.client, self.objects[&id].channel)?
                        .map(|i| {
                            (i.position_frames as f64 * 1000. / f64::from(i.source_rate.max(1)))
                                .round() as i64
                        })
                        .unwrap_or(0);
                    m.result(0, Value::Int(i32::try_from(time)?));
                }
                "?nt" | "?tt" if kind == "snd" => {
                    let info = h.audio_info(self.client, self.objects[&id].channel)?;
                    let time = info
                        .map(|i| {
                            if op == "?nt" {
                                i.position_frames.saturating_mul(1000)
                                    / u64::from(i.source_rate.max(1))
                            } else {
                                i.source_frames.unwrap_or(0).saturating_mul(1000)
                                    / u64::from(i.source_rate.max(1))
                            }
                        })
                        .unwrap_or(0);
                    m.result(0, Value::Int(i32::try_from(time)?));
                }
                "p" if kind == "theora" => {
                    if self.objects[&id].media.is_none() {
                        let value = (0..1024)
                            .find(|n| !self.media_ids.contains(n))
                            .context("QLIE media IDs exhausted")?;
                        self.media_ids.insert(value);
                        self.objects.get_mut(&id).unwrap().media = Some(value);
                    }
                    let o = &self.objects[&id];
                    let asset = o.asset.clone().context("QLIE movie not loaded")?;
                    let layer = o.media.unwrap();
                    let image = h.media_request(
                        self.client,
                        MediaRequest::Play {
                            id: layer,
                            asset,
                            looping: false,
                            audio: true,
                            gain: o.gain,
                        },
                    )?;
                    self.objects.get_mut(&id).unwrap().properties.insert(
                        "media_image".into(),
                        vec![Value::Text(image.relative().into())],
                    );
                    self.put_parent(h, &id)?;
                }
                "?tt" | "tt" if kind == "theora" => {
                    let info = h.media_info(
                        self.client,
                        self.objects[&id].media.context("QLIE movie not playing")?,
                    )?;
                    if matches!(info.phase, MediaPhase::Loading) {
                        return Ok(false);
                    }
                    let duration = info
                        .duration_ms
                        .context("QLIE movie decoder duration unavailable")?;
                    m.result(0, Value::Int(i32::try_from(duration)?));
                }
                "p4" => {
                    ensure!((11..=12).contains(&a.len()), "QLIE full image pose ABI");
                    let repeat = animation::repeat(&self.objects[&id], "pose_repeat", n(11)?);
                    self.objects.get_mut(&id).unwrap().position = [n(0)?, n(1)?, n(9)?];
                    self.position_repeated(h, &id, n(10)?.max(0) as u64, repeat)?;
                    let o = &self.objects[&id];
                    let layer = o.layer;
                    // Native mm=6 applies jitter to XY only. The remaining
                    // pose components use its base ease-out calculator.
                    let mode = o
                        .properties
                        .get("mm")
                        .and_then(|v| v.first())
                        .and_then(|v| v.integer().ok())
                        .unwrap_or(3);
                    let easing = animation::easing_with_strength(
                        if mode == 6 { 3 } else { mode },
                        o.properties
                            .get("mm")
                            .and_then(|v| v.get(1))
                            .and_then(|v| v.integer().ok())
                            .unwrap_or(100),
                    )?;
                    let mut commands = Vec::new();
                    for (i, property) in [
                        "z",
                        "scale_x",
                        "scale_y",
                        "scale_z",
                        "rotation_x",
                        "rotation_y",
                        "rotation_z",
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let index = i + 2;
                        let value = if index == 2 {
                            n(index)? as f32
                        } else if index < 6 {
                            n(index)? as f32 / 100.
                        } else {
                            (n(index)? as f32).to_radians()
                        };
                        commands.push(json!({"op":"begin_motion","id":layer,"track":{"property":property,"to":value,"duration":n(10)?.max(0),"repeat":repeat,"easing":easing}}));
                    }
                    self.submit(h, json!({"layers":commands}))?;
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("pose_repeat".into(), vec![Value::Int(repeat)]);
                }
                "alg" | "alg2" => {
                    let factor = if op == "alg2" { 1 } else { 50 };
                    self.objects.get_mut(&id).unwrap().properties.insert(
                        "alg".into(),
                        vec![Value::Int(n(0)? * factor), Value::Int(n(1)? * factor)],
                    );
                    self.put_parent(h, &id)?;
                    self.apply_alignment(h, &id)?;
                }
                "g2" => {
                    self.put_parent(h, &id)?;
                    self.generator_method(h, &id, op, &a)?;
                }
                // 6F1370 ost,on,start,length (5D1D64): sound-synchronised
                // timeline; ?ost returns them (6DF950 pushes the flag only when set).
                "ost" if kind != "snd" => {
                    ensure!(a.len() <= 3, "QLIE sound-timeline ABI");
                    let values = (0..3)
                        .map(|i| {
                            a.get(i)
                                .map(Value::integer)
                                .transpose()
                                .map(|v| v.unwrap_or(0))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let values = vec![
                        Value::Int(i32::from(values[0] == 1)),
                        Value::Int(values[1]),
                        Value::Int(values[2]),
                    ];
                    self.objects.get_mut(&id).unwrap().properties.insert("ost".into(), values);
                }
                // 6F1370 pri/?pri: wrapper +20 update group (see render).
                "pri" if kind != "snd" => {
                    ensure!(a.len() == 1, "QLIE update priority ABI");
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("pri".into(), vec![Value::Int(n(0)?)]);
                }
                "?pri" if kind != "snd" => {
                    let pri = self.objects[&id]
                        .properties
                        .get("pri")
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or(Value::Int(0));
                    m.result(0, pri);
                }
                // 6F1370 anc,obj: +132 anchor object reference (type 2);
                // any other argument type is the native type error.
                "anc" => {
                    ensure!(a.len() == 1, "QLIE anchor ABI");
                    let anchor = s(0);
                    ensure!(
                        anchor.is_empty() || m.object_types.contains_key(&anchor),
                        "QLIE anchor argument is not an object"
                    );
                    let o = self.objects.get_mut(&id).unwrap();
                    if anchor.is_empty() {
                        o.properties.remove("anc");
                    } else {
                        o.properties.insert("anc".into(), vec![Value::Text(anchor.clone())]);
                    }
                    if !anchor.is_empty() && !self.objects.contains_key(&anchor) {
                        let layer = self.allocate_layer()?;
                        let kind = m.object_types[&anchor].clone();
                        self.objects.insert(
                            anchor.clone(),
                            Object { thread: m.thread_kind(), kind, layer, gain: 1., ..Default::default() },
                        );
                    }
                    if self.objects[&id].created {
                        self.put_parent(h, &id)?;
                    }
                }
                // ?wh -> 5D12C0/5D1278: the image's canvas width and height.
                "?wh" if kind != "snd" => {
                    let [w, height] = super::render::image_extent(&self.objects[&id]);
                    m.result(0, Value::Int(w as i32));
                    m.result(1, Value::Int(height as i32));
                }
                // ?p4: the ten p4 pose values (x,y,z, scale x/y/z in percent,
                // rotation x/y/z in degrees, priority). Both ?p and ?p4 answer
                // from the adapter's per-frame pose record: canvas space, this
                // frame's time point, never the previously applied layer.
                "?p4" if kind != "snd" => {
                    let pose = super::render::ObjectPose::of(&self.objects[&id]);
                    for (i, v) in pose.p4_query().into_iter().enumerate() {
                        m.result(i, Value::Int(v));
                    }
                }
                // 6F1370 mi/?mi: +3044 input-blocking byte checked by 6B04B4
                // (vmt+40): a hit on this object stops lower objects' hit
                // tests. The shared UI dispatches to the topmost widget.
                // A bare `\mi` (BIMAN1 uppermenu/layout.s) is valid: the
                // native argument list returns "" for a missing field and
                // `mi` has no omitted-field branch, so the calculator's empty
                // result 0 is stored as `0 == 1` (not blocking).
                "mi" => {
                    ensure!(a.len() <= 1, "QLIE input block ABI");
                    let block = i32::from(n(0)? == 1);
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("mi".into(), vec![Value::Int(block)]);
                }
                "?mi" => {
                    let block = self.objects[&id]
                        .properties
                        .get("mi")
                        .and_then(|v| v.first())
                        .cloned()
                        .unwrap_or(Value::Int(0));
                    m.result(0, block);
                }
                // 6F1370 in: object input group at +3053 (omitted -> 255; movie -> 0xFFFFFFF).
                "in" => {
                    let default = if kind == "theora" { 0xFFFFFFF } else { 255 };
                    let mask = if a.is_empty() { default } else { n(0)? };
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("in".into(), vec![Value::Int(mask)]);
                    if self.objects[&id].created && self.objects[&id].ui_registered {
                        self.put_parent(h, &id)?;
                    }
                }
                // 6F1370 out: object display group (omitted -> 255; movie -> 0xFFFFFFF).
                "out" => {
                    let default = if kind == "theora" { 0xFFFFFFF } else { 255 };
                    let mask = if a.is_empty() { default } else { n(0)? };
                    let thread = self.objects[&id].thread;
                    let thread_mask = self.output_mask_for(thread);
                    let clock_now =
                        self.visual_time(thread, self.objects[&id].started, h.now_ms());
                    let o = self.objects.get_mut(&id).unwrap();
                    let was = o.visible && Self::output_mask_allows_with(o, thread_mask);
                    o.properties.insert("out".into(), vec![Value::Int(mask)]);
                    let now_vis = o.visible && Self::output_mask_allows_with(o, thread_mask);
                    Self::transition_object_clock_visibility(o, was, now_vis, clock_now);
                    if self.objects[&id].created {
                        self.put_parent(h, &id)?;
                    }
                }
                "dc" | "sc" => {
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), a);
                }
                "ps" => {
                    // Native image play-speed setter clamps into 0..=3000
                    // instead of aborting on out-of-range values.
                    let speed = n(0)?.clamp(0, 3000);
                    let thread = self.objects[&id].thread;
                    let effective_visible = self.is_object_output_visible(&self.objects[&id]);
                    let clock_now =
                        self.visual_time(thread, self.objects[&id].started, h.now_ms());
                    let o = self.objects.get_mut(&id).unwrap();
                    let old = o
                        .properties
                        .get("ps")
                        .and_then(|v| v.first())
                        .and_then(|v| v.integer().ok())
                        .unwrap_or(100)
                        .max(0) as u64;
                    if effective_visible && !o.properties.contains_key("tmp") {
                        o.offset = o.offset.saturating_add(
                            clock_now.saturating_sub(o.started).saturating_mul(old) / 100,
                        );
                    }
                    o.started = clock_now;
                    o.properties.insert(op.into(), vec![Value::Int(speed)]);
                }
                "?us" | "?ui" => {
                    let values = self.objects[&id]
                        .properties
                        .get(op.trim_start_matches('?'))
                        .cloned()
                        .unwrap_or_default();
                    for i in 0..4 {
                        if op == "?us" {
                            m.result_text(i, values.get(i).map(Value::text).unwrap_or_default());
                        } else {
                            m.result(i, values.get(i).cloned().unwrap_or(Value::Int(0)));
                        }
                    }
                }
                "?m" => {
                    let o = &self.objects[&id];
                    let name = o
                        .bundle
                        .as_ref()
                        .and_then(|b| b.animation.motions.get(o.motion))
                        .map(|v| v.name.clone())
                        .unwrap_or_default();
                    m.result_text(0, name);
                    m.result(0, Value::Int(o.motion as i32));
                }
                "midx" => {
                    let index = self.objects[&id]
                        .bundle
                        .as_ref()
                        .and_then(|b| b.animation.motions.iter().position(|v| v.name == s(0)))
                        .map(|v| v as i32)
                        .unwrap_or(-1);
                    m.result(0, Value::Int(index));
                }
                "?e" => {
                    m.result(0, Value::Int(i32::from(self.objects[&id].visible)));
                }
                "bm" => {
                    ensure!(a.len() == 1, "QLIE image blend ABI");
                    let native = n(0)? as u8;
                    self.put_parent(h, &id)?;
                    //55E8EC dispatches all native byte modes, including the
                    //defined fallback for selectors outside its table.
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("native_bm".into(), vec![Value::Int(i32::from(native))]);
                }
                "p" | "pp" => {
                    ensure!(a.len() <= 4, "QLIE image position ABI");
                    let o = self.objects.get_mut(&id).unwrap();
                    o.position = [n(0)?, n(1)?, n(2)?];
                    self.position(
                        h,
                        &id,
                        a.get(3)
                            .map(Value::integer)
                            .transpose()?
                            .unwrap_or(0)
                            .max(0) as u64,
                    )?;
                }
                "?p" if kind == "snd" => {
                    let playing = h
                        .audio_info(self.client, self.objects[&id].channel)?
                        .is_some_and(|s| s.source_playing);
                    m.result(0, Value::Int(i32::from(playing)));
                }
                // The game's movie stop handlers poll `?p` to learn whether
                // the movie is still on screen; a position answer would end
                // every movie after its first poll.
                "?p" if kind == "theora" => {
                    let playing = match self.objects[&id].media {
                        Some(media) => matches!(
                            h.media_info(self.client, media)?.phase,
                            MediaPhase::Loading | MediaPhase::Playing
                        ),
                        None => false,
                    };
                    m.result(0, Value::Int(i32::from(playing)));
                }
                "?p" => {
                    let pose = super::render::ObjectPose::of(&self.objects[&id]);
                    for (i, value) in pose.position_query().into_iter().enumerate() {
                        m.result(i, Value::Int(value));
                    }
                }
                "e" | "d" => {
                    let visible = op == "e";
                    let thread = self.objects[&id].thread;
                    let mask = self.output_mask_for(thread);
                    let clock_now =
                        self.visual_time(thread, self.objects[&id].started, h.now_ms());
                    let o = self.objects.get_mut(&id).unwrap();
                    let was = o.visible && Self::output_mask_allows_with(o, mask);
                    let now_vis = visible && Self::output_mask_allows_with(o, mask);
                    o.visible = visible;
                    if !visible && kind == "btn" {
                        o.properties.remove("input/pending_click");
                    }
                    Self::transition_object_clock_visibility(o, was, now_vis, clock_now);
                    self.put_parent(h, &id)?;
                }
                "m" => {
                    let motion = if let Some(Value::Text(name)) =
                        a.first().filter(|v| v.integer().is_err())
                    {
                        match self.objects[&id].bundle.as_ref().and_then(|b| {
                            b.animation
                                .motions
                                .iter()
                                .position(|v| v.name.eq_ignore_ascii_case(name))
                        }) {
                            Some(index) => index,
                            None => return Ok(true),
                        }
                    } else {
                        let requested = n(0)?;
                        if requested < 0 {
                            return Ok(true);
                        }
                        let index = usize::try_from(requested)?;
                        if self.objects[&id]
                            .bundle
                            .as_ref()
                            .is_some_and(|b| index >= b.animation.motions.len())
                        {
                            return Ok(true);
                        }
                        index
                    };
                    let o = self.objects.get_mut(&id).unwrap();
                    if o.motion == motion && n(1)? == 0 {
                        return Ok(true);
                    }
                    o.motion = motion;
                    o.offset = 0;
                    o.started = h.now_ms();
                    o.events.clear();
                    o.animation_clocks.clear();
                }
                "skp" => {
                    let o = self.objects.get_mut(&id).unwrap();
                    o.offset = n(0)?.max(0) as u64;
                    o.started = h.now_ms();
                    for clock in o.animation_clocks.values_mut() {
                        clock.seek(o.offset);
                    }
                }
                "lk" => {
                    let locked = n(0)? != 0;
                    let o = self.objects.get_mut(&id).unwrap();
                    let was_locked = o.locked;
                    o.locked = locked;
                    if locked && kind == "btn" {
                        o.properties.remove("input/pending_click");
                    }
                    if matches!(kind.as_str(), "btn" | "sbtn") && (locked || was_locked) {
                        let checked = o
                            .properties
                            .get("ck")
                            .and_then(|v| v.first())
                            .and_then(|v| v.integer().ok())
                            .unwrap_or(0)
                            != 0;
                        let names: &[&str] = if locked {
                            &["*OnLockEnable", "*OnLock"]
                        } else if checked {
                            &["*OnCheckEnable", "*OnCheck", "*OnCheckOffMouse", "*OffMouse", "*Enable"]
                        } else {
                            &["*OnLockDisable", "*OffLock", "*OffMouse", "*Enable"]
                        };
                        apply_button_motion(o, names, h.now_ms());
                    }
                    self.put_parent(h, &id)?;
                }
                "v" if kind == "snd" => {
                    let o = self.objects.get_mut(&id).unwrap();
                    o.gain = (n(0)? as f32 / 256.).clamp(0., 4.);
                    o.properties.insert("v".into(), a.clone());
                    if o.channel != 0 {
                        h.submit_audio(
                            self.client,
                            AudioRequest::SetGain {
                                channel: o.channel,
                                gain: o.gain,
                                fade_ms: (n(1)?.max(0) as f32).min(600_000.),
                            },
                        )?;
                    }
                }
                "?v" if kind == "snd" => {
                    let o = &self.objects[&id];
                    let gain = if o.channel == 0 {
                        o.gain
                    } else {
                        h.audio_info(self.client, o.channel)?
                            .map(|voice| voice.gain)
                            .unwrap_or(o.gain)
                    };
                    m.result(0, Value::Int((gain * 256.).round() as i32));
                }
                "exr" => {
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .retain(|k, _| !k.starts_with("exv/"));
                }
                "exv" | "?exv" => {
                    ensure!(
                        (0..32).contains(&n(0)?),
                        "QLIE animation external variable index"
                    );
                    let key = format!("exv/{}", n(0)?);
                    if op == "exv" {
                        self.objects
                            .get_mut(&id)
                            .unwrap()
                            .properties
                            .insert(key, vec![a.get(1).cloned().unwrap_or(Value::Int(0))]);
                    } else {
                        m.result(
                            0,
                            self.objects[&id]
                                .properties
                                .get(&key)
                                .and_then(|v| v.first())
                                .cloned()
                                .unwrap_or(Value::Int(0)),
                        );
                    }
                }
                "fo" => {
                    ensure!((0..32).contains(&n(0)?), "QLIE filter slot");
                    return self.image_filter(h, &id, n(0)? as usize, &s(1));
                }
                "g" => {
                    self.put_parent(h, &id)?;
                    self.generator_method(h, &id, op, &a)?;
                }
                "col" => {
                    ensure!((4..=5).contains(&a.len()), "QLIE image colour ABI");
                    let repeat = animation::repeat(&self.objects[&id], "colour_repeat", n(4)?);
                    self.put_parent(h, &id)?;
                    let layer = self.objects[&id].layer;
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), a.clone());
                    let duration = n(3)?.max(0);
                    // Native image colour animation (5D14A0) fixes the
                    // calculator to linear, independently of image mm/cm.
                    let easing = crysirror_scene::layer::Easing::Linear;
                    let mut commands = vec![
                        json!({"op":"begin_motion","id":layer,"track":{"property":"opacity","to":n(0)?.clamp(0,255),"duration":duration,"repeat":repeat,"easing":easing}}),
                    ];
                    if n(1)? != -1 {
                        let color = n(1)? as u32;
                        for (property, shift) in [
                            ("multiply_red", 16),
                            ("multiply_green", 8),
                            ("multiply_blue", 0),
                        ] {
                            commands.push(json!({"op":"begin_motion","id":layer,"track":{"property":property,"to":((color>>shift)&255) as f32/255.,"duration":duration,"repeat":repeat,"easing":easing}}));
                        }
                    }
                    self.submit(h, json!({"layers":commands}))?;
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert("colour_repeat".into(), vec![Value::Int(repeat)]);
                }
                "v" => {
                    self.objects.get_mut(&id).unwrap().gain = n(0)? as f32 / 256.;
                }
                "?dc" => {
                    m.result(
                        0,
                        self.objects[&id]
                            .properties
                            .get("dc")
                            .and_then(|v| v.first())
                            .cloned()
                            .unwrap_or(Value::Int(0)),
                    );
                }
                "ds" | "hs" => {
                    ensure!(
                        a.len() == 2 || a.len() == 4,
                        "QLIE drawing/hit rectangle ABI"
                    );
                    let rect = if a.len() == 2 {
                        [0, 0, n(0)?, n(1)?]
                    } else {
                        [
                            n(0)?,
                            n(1)?,
                            n(2)?.saturating_sub(n(0)?),
                            n(3)?.saturating_sub(n(1)?),
                        ]
                    };
                    ensure!(
                        rect[2] >= 0 && rect[3] >= 0,
                        "QLIE drawing/hit rectangle order"
                    );
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), rect.map(Value::Int).to_vec());
                    if op == "ds" && self.objects[&id].created {
                        self.put_parent(h, &id)?;
                    }
                }
                "ui" | "us" => {
                    let o = self.objects.get_mut(&id).unwrap();
                    if op == "us" {
                        o.properties.insert(
                            "callback_file".into(),
                            vec![Value::Text(m.reader_path().to_owned())],
                        );
                    }
                    o.properties.insert(op.into(), a);
                }
                "mm" => {
                    ensure!((1..=2).contains(&a.len()), "QLIE image movement-mode ABI");
                    // 5CFE78 stores the mode as a byte and clamps strength;
                    // 6F1370 supplies 100 when the second argument is omitted.
                    let mode = i32::from(n(0)? as u8);
                    let strength = if a.len() > 1 { n(1)? } else { 100 }.clamp(0, 200);
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), vec![Value::Int(mode), Value::Int(strength)]);
                }
                "sp" | "tf" | "tab" | "cm" | "vtn" => {
                    self.objects
                        .get_mut(&id)
                        .unwrap()
                        .properties
                        .insert(op.into(), a);
                }
                _ => bail!("unsupported QLIE {kind} method \\{op}"),
            }
            return Ok(true);
        }
        bail!("unsupported QLIE object {kind} method \\{op}")
    }
    pub(super) fn play_sound(&mut self, h: &mut dyn HostServices, id: &str, loops: i32) -> Result<bool> {
        if let Some((ticket, owner)) = self.audio_resource.clone() {
            ensure!(owner == id, "QLIE filtered sound continuation owner");
            let status = h.audio_resource_preparation(self.client, ticket)?;
            match status.phase {
                AudioPreparePhase::Pending => return Ok(false),
                AudioPreparePhase::Failed => {
                    let error = status
                        .error
                        .unwrap_or_else(|| "filtered audio preparation failed".into());
                    h.release_audio_resource_preparation(self.client, ticket)?;
                    self.audio_resource = None;
                    let asset = self.objects[id].asset.clone().unwrap_or_default();
                    self.degrade_asset("sound", &asset, error);
                    return Ok(true);
                }
                AudioPreparePhase::Ready => {
                    let resource = status.resource.context("QLIE filtered audio handle")?;
                    h.release_audio_resource_preparation(self.client, ticket)?;
                    self.audio_resource = None;
                    let (channel, parameters) = self.sound_parameters(h, id, loops)?;
                    let ticket = h.begin_audio(
                        self.client,
                        AudioRequest::PlayResource { channel, resource, parameters },
                    )?;
                    // Admitted work keeps its own decoder; the handle may go.
                    h.release_audio_resource(self.client, resource)?;
                    self.audio_ticket = Some(ticket);
                    return Ok(false);
                }
            }
        }
        if let Some(ticket) = self.audio_ticket {
            let status = h.audio_preparation(self.client, ticket).with_context(|| {
                let object = &self.objects[id];
                format!(
                    "QLIE sound {id} source {:?}, seek {:?}",
                    object.asset,
                    object.properties.get("sk")
                )
            })?;
            match status.phase {
                AudioPreparePhase::Pending => return Ok(false),
                AudioPreparePhase::Failed => {
                    let error = status
                        .error
                        .unwrap_or_else(|| "audio preparation failed".into());
                    h.release_audio(self.client, ticket)?;
                    self.audio_ticket = None;
                    let asset = self.objects[id].asset.clone().unwrap_or_default();
                    self.degrade_asset("sound", &asset, error);
                    return Ok(true);
                }
                AudioPreparePhase::Ready => {
                    h.release_audio(self.client, ticket)?;
                    self.audio_ticket = None;
                    let channel = self.objects[id].channel;
                    let secondary = super::snd_native::sound_secondary_gain(&self.objects[id]);
                    if channel != 0 && (secondary - 1.0).abs() > f32::EPSILON {
                        h.submit_audio(
                            self.client,
                            AudioRequest::SetStereoGain {
                                channel,
                                gains: [secondary, secondary],
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    return Ok(true);
                }
            }
        }
        let path = self.objects[id]
            .asset
            .clone()
            .context("QLIE audio not loaded")?;
        let o = self.objects.get_mut(id).unwrap();
        o.channel = o.layer;
        // Restoration evidence for a reader save: which loop request owns
        // this channel. One-shot voices/effects are not re-armed on load.
        o.properties
            .insert("save/sound_loops".into(), vec![Value::Int(loops)]);
        let filters = o
            .properties
            .get("fo")
            .and_then(|v| v.first())
            .map(Value::text)
            .map(|s| super::sound_filters::parse(&s))
            .transpose()?;
        let source = AudioAsset {
            path: VfsPath::new(Mount::Asset, &path)?,
            frame_limit: None,
        };
        if let Some(chain) = filters.filter(|c| !c.filters.is_empty()) {
            let begin = h.begin_transformed_audio_resource(
                self.client,
                source,
                crysirror_core::service::AudioResourceTransform::PcmFilters(chain.filters.into()),
            );
            let ticket = match begin {
                Ok(ticket) => ticket,
                Err(error) => {
                    let asset = self.objects[id].asset.clone().unwrap_or_default();
                    self.degrade_asset("sound", &asset, format!("{error:#}"));
                    return Ok(true);
                }
            };
            self.audio_resource = Some((ticket, id.to_owned()));
            return self.play_sound(h, id, loops);
        }
        let (channel, parameters) = self.sound_parameters(h, id, loops)?;
        let begin = h.begin_audio(
            self.client,
            AudioRequest::PlayAsset {
                channel,
                source,
                intro: None,
                parameters,
            },
        );
        let ticket = match begin {
            Ok(ticket) => ticket,
            Err(error) => {
                let asset = self.objects[id].asset.clone().unwrap_or_default();
                self.degrade_asset("sound", &asset, format!("{error:#}"));
                return Ok(true);
            }
        };
        self.audio_ticket = Some(ticket);
        Ok(false)
    }
    /// Shared voice parameters for a snd object (timescale is a rate).
    fn sound_parameters(
        &self,
        h: &mut dyn HostServices,
        id: &str,
        loops: i32,
    ) -> Result<(u32, AudioParameters)> {
        let o = &self.objects[id];
        let group = o
            .properties
            .get("vtn")
            .and_then(|v| v.first())
            .map(Value::integer)
            .transpose()?
            .unwrap_or(0);
        // QLIE exposes 32 volume tracks (`0..32`, default unity/unmuted), so a
        // sound mode or early playback can reference a track before `cfg\vtv`
        // or `cfg\vtm` has touched it. Ensure the mixer group exists without
        // clobbering any previously configured gain/mute.
        let mix_group = if (0..32).contains(&group) {
            Some(ensure_audio_mix_group(h, self.client, group)?)
        } else {
            None
        };
        let rate = o
            .properties
            .get("fo")
            .and_then(|v| v.first())
            .map(|s| super::sound_filters::parse(&s.text()))
            .transpose()?
            .map_or(1., |c| c.rate);
        let mut parameters = AudioParameters {
                    looping: loops != 0,
                    loop_passes: if loops > 0 {
                        Some(loops as u32 + 1)
                    } else {
                        None
                    },
                    pan: o
                        .properties
                        .get("pan")
                        .and_then(|v| v.first())
                        .and_then(|v| v.integer().ok())
                        .map(|v| (v as f32 / 512. + 0.5).clamp(0., 1.))
                        .unwrap_or(0.5),
                    start_ms: o
                        .properties
                        .get("sk")
                        .and_then(|v| v.first())
                        .and_then(|v| v.integer().ok())
                        .unwrap_or(0)
                        .max(0) as u64,
                    gain: o.gain,
                    fade_ms: (o
                        .properties
                        .get("v")
                        .and_then(|v| v.get(1))
                        .and_then(|v| v.integer().ok())
                        .unwrap_or(0)
                        .max(0) as f32)
                        .min(600_000.),
                    mix_group,
                    bus: if group == 0 {
                        PcmBus::Music
                    } else if group == 1 {
                        PcmBus::Voice
                    } else {
                        PcmBus::Sfx
                    },
                    ..Default::default()
                };
        parameters.rate = rate;
        Ok((o.channel, parameters))
    }
}

#[cfg(test)]
pub(super) mod cfg_query_tests {
    use super::*;

    pub(in crate::adapter) struct Host;
    impl crysirror_core::service::FileSystem for Host {
        fn read(&mut self, _client: ClientId, _path: &crysirror_core::path::VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _client: ClientId, _path: &crysirror_core::path::VfsPath, _data: &[u8]) -> crysirror_core::Result<()> {
            Err(Error::ReadOnly)
        }
    }
    impl HostServices for Host {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(
            &mut self,
            _client: ClientId,
            _commands: &[crysirror_core::state::Command],
        ) -> crysirror_core::Result<()> {
            Ok(())
        }
    }

    pub(in crate::adapter) fn vm() -> QlieVm {
        let script = "layout.s";
        let config = Config {
            script: script.into(),
            canvas: [640, 480],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let program = Program::parse_text(script, "").unwrap();
        let mut machine = Machine::new(
            BTreeMap::from([(program.path.clone(), Arc::new(program))]),
            script,
        )
        .unwrap();
        machine.scope = "cfg".into();
        machine.object_types.insert("cfg".into(), "cfg".into());
        vm.machine = Some(machine);
        vm
    }

    fn query(vm: &mut QlieVm, op: &str) -> i32 {
        let mut host = Host;
        let mut machine = vm.machine.take().unwrap();
        let instruction = Instruction {
            op: op.into(),
            args: Vec::new(),
            line: 0,
            end: None,
            alternate: None,
            preprocess: false,
        };
        vm.object_method(&mut host, &mut machine, &instruction)
            .unwrap();
        let value = machine.value("resultint[0]").unwrap().integer().unwrap();
        vm.machine = Some(machine);
        value
    }

    #[test]
    fn movie_decoder_and_colour_mode_queries_answer_native_defaults() {
        let mut vm = vm();
        assert_eq!(query(&mut vm, "?md"), 2);
        assert_eq!(query(&mut vm, "?cm"), 1);
    }

    #[test]
    fn llog_read_state_clears_previous_query_results() {
        let mut vm = vm();
        for read in [false, true] {
            vm.last_read = read;
            for op in ["k", "?k", "k2", "?k2"] {
                let machine = vm.machine.as_mut().unwrap();
                machine.scope = "llog".into();
                machine.object_types.insert("llog".into(), "llog".into());
                machine.result_text(0, "Release");
                machine.result(1, Value::Int(71));
                machine.thread_globals_mut().insert("resultobj[1]".into(), Value::Int(5));
                assert_eq!(query(&mut vm, op), i32::from(read), "{op}");
                let machine = vm.machine.as_ref().unwrap();
                assert_eq!(machine.value("resultstr[0]").unwrap().text(), "", "{op}");
                assert_eq!(machine.value("resultint[1]").unwrap().integer().unwrap(), 0, "{op}");
                assert_eq!(machine.value("resultobj[1]").unwrap().integer().unwrap(), 0, "{op}");
            }
        }
    }

    #[test]
    fn unknown_cfg_reads_answer_zero_and_stay_visible() {
        let mut vm = vm();
        assert_eq!(query(&mut vm, "?zz"), 0);
        assert!(vm.unavailable.contains("cfg/zz"));
    }

    #[test]
    fn query_commands_clear_stale_result_banks_while_preserving_inputs_and_non_queries() {
        let script = "\
@@top
\\gvar,table,cfg_tbl
\\scp,cfg_tbl
\\v,\"flag\",\"0\"
\\v,\"num\",\"123\"
\\?v,\"flag\"
\\cal,ResultInt[1]=42
\\scp,sys
\\?skp
";
        let program = Arc::new(crate::program::Program::parse("startup.s", script.as_bytes()).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program)]),
            "startup.s",
        )
        .unwrap();
        let mut vm1 = vm();
        let mut host = Host;
        while let Some(ins) = machine.current().unwrap() {
            if !machine.control(&ins).unwrap() {
                assert!(vm1.native(&mut host, &mut machine, &ins).unwrap());
                machine.frame.pc += 1;
            }
        }
        assert_eq!(machine.value("resultstr[0]").unwrap().text(), "");
        assert_eq!(machine.value("resultint[0]").unwrap().integer().unwrap(), 0);
        assert_eq!(machine.value("resultint[1]").unwrap().integer().unwrap(), 0);
        assert_eq!(machine.value("resultobj[0]").unwrap().integer().unwrap(), 0);

        // Table ?c clears stale ResultStr[0]; non-query \i preserves ResultStr[0];
        // \stid reads ResultStr[0] before clearing the string bank.
        let script2 = "\
@@top
\\gvar,table,tbl
\\gvar,int,after_i_ok,stid_val
\\scp,tbl
\\v,\"flag\",\"0\"
\\v,\"num\",\"123\"
\\?v,\"flag\"
\\?c
\\if,ResultStr[0]==\"\" && ResultInt[0]==2\\then
\\cal,after_i_ok=1
\\end
\\?v,\"num\"
\\i
\\if,ResultStr[0]==\"123\"\\then
\\cal,after_i_ok=after_i_ok+10
\\end
\\stid,ResultStr[0],99
\\cal,stid_val=ResultInt[0]
";
        let program2 = Arc::new(crate::program::Program::parse("startup.s", script2.as_bytes()).unwrap());
        let mut machine2 = Machine::new(
            BTreeMap::from([("startup.s".into(), program2)]),
            "startup.s",
        )
        .unwrap();
        let mut vm2 = vm();
        while let Some(ins) = machine2.current().unwrap() {
            if !machine2.control(&ins).unwrap() {
                assert!(vm2.native(&mut host, &mut machine2, &ins).unwrap());
                machine2.frame.pc += 1;
            }
        }
        assert_eq!(machine2.value("after_i_ok").unwrap().integer().unwrap(), 11);
        assert_eq!(machine2.value("stid_val").unwrap().integer().unwrap(), 123);
        assert_eq!(machine2.value("resultstr[0]").unwrap().text(), "");
    }

    #[test]
    fn blank_line_nt_query_clears_stale_table_string_before_if_resultstr_check() {
        let script = "\
@@top
\\gvar,table,settings
\\gvar,int,reached_after
\\scp,settings
\\v,\"mode\",\"0\"
\\scp,rep
\\nt,\"\\subp,@@!Flush\"
\\scp,sys
\\?sr

\\if,ResultStr[0]!=\"\"\\then
\\ret
\\end
\\cal,reached_after=1
\\jmp,@@!Done
@@!Flush
\\scp,settings
\\?v,\"mode\"
\\if,ResultInt[0]==0\\then
\\scp,sys
\\?skp
\\end
\\ret
@@!Done
";
        let program = Arc::new(crate::program::Program::parse("startup.s", script.as_bytes()).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program)]),
            "startup.s",
        )
        .unwrap();
        let mut vm = vm();
        let mut host = Host;
        for _ in 0..200 {
            match machine.current().unwrap() {
                Some(ins) => {
                    if !machine.control(&ins).unwrap() {
                        assert!(vm.native(&mut host, &mut machine, &ins).unwrap());
                        machine.frame.pc += 1;
                    }
                }
                None => {
                    if !machine.return_call().unwrap() {
                        break;
                    }
                }
            }
        }
        assert_eq!(machine.value("reached_after").unwrap().integer().unwrap(), 1);
    }
}

/// Find the first matching motion index for a button state transition.
fn find_button_motion(motions: &[animation::Motion], names: &[&str]) -> Option<usize> {
    names.iter().find_map(|name| {
        motions
            .iter()
            .position(|v| v.name.eq_ignore_ascii_case(name))
    })
}

/// Switch a button object to the first matching state motion when different
/// from its current motion, resetting its playback clock and track events.
/// When no name matches, the button keeps its current motion; log it because
/// the fallback chain is a compatibility guess (BIMAN1 `SoundButton.b`
/// defines `*OnCheck` without its disable counterpart), and a stuck motion can
/// omit the Hit track and lock the button out.
fn apply_button_motion(o: &mut Object, names: &[&str], now_ms: u64) {
    let Some(bundle) = o.bundle.as_ref() else {
        return;
    };
    let found = find_button_motion(&bundle.animation.motions, names);
    let Some(motion) = found.filter(|&m| m != o.motion) else {
        if found.is_none() && !o.motion_fallback_warned {
            o.motion_fallback_warned = true;
            log::warn!(
                "QLIE button motion for {names:?} absent in bundle; keeping motion {}",
                o.motion
            );
        }
        return;
    };
    o.motion = motion;
    o.offset = 0;
    o.started = now_ms;
    o.events.clear();
    o.animation_clocks.clear();
}

/// Ensure a QLIE volume-track mix group (`qlie/{group}`) exists in the shared
/// mixer with default settings if the script has not yet configured it.
pub(super) fn ensure_audio_mix_group(
    h: &mut dyn HostServices,
    client: ClientId,
    group: i32,
) -> Result<String> {
    let name = format!("qlie/{group}");
    if h.audio_mix_group(client, &name)?.is_none() {
        h.submit_audio(
            client,
            AudioRequest::SetMixGroup {
                name: name.clone(),
                settings: crysirror_core::service::AudioMixGroupSettings::default(),
                fade_ms: 0.,
            },
        )?;
    }
    Ok(name)
}

#[cfg(test)]
mod mix_group_tests {
    use super::ensure_audio_mix_group;
    use crysirror_core::{
        Error, Result as CoreResult,
        path::VfsPath,
        service::{AudioMixGroupInfo, AudioMixGroupSettings, AudioRequest, FileSystem, HostServices},
        state::{ClientId, Command},
    };
    use std::collections::BTreeMap;

    use crysirror_core::service::{DesktopRequest, DesktopRequestJob, DesktopRequestState, DesktopResponse};
    struct LinkJob(bool);
    impl DesktopRequestJob for LinkJob {
        fn poll(&mut self) -> CoreResult<DesktopRequestState> {
            Ok(if std::mem::replace(&mut self.0, true) {
                DesktopRequestState::Ready(DesktopResponse::Opened)
            } else {
                DesktopRequestState::Pending
            })
        }
    }

    #[derive(Default)]
    struct StubHost {
        links: Vec<(ClientId, String)>,
        groups: BTreeMap<String, AudioMixGroupSettings>,
        submits: usize,
    }
    impl FileSystem for StubHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> { Err(Error::NotFound) }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> { Ok(()) }
    }
    impl HostServices for StubHost {
        fn begin_desktop_request(&mut self, client: ClientId, request: DesktopRequest)
            -> CoreResult<Box<dyn DesktopRequestJob>>
        {
            let DesktopRequest::OpenUrl { url } = request else { panic!("unexpected request") };
            self.links.push((client, url));
            Ok(Box::new(LinkJob(false)))
        }
        fn now_ms(&self) -> u64 { 0 }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> { Ok(()) }
        fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> { Ok(()) }
        fn audio_mix_group(&self, _: ClientId, name: &str) -> CoreResult<Option<AudioMixGroupInfo>> {
            Ok(self.groups.get(name).cloned().map(|settings| AudioMixGroupInfo {
                gain: if settings.muted { 0. } else { settings.gain },
                effective_gain: if settings.muted { 0. } else { settings.gain },
                fade_frames: 0,
                output_rate: 48_000,
                settings,
            }))
        }
        fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> CoreResult<()> {
            self.submits += 1;
            if let AudioRequest::SetMixGroup { name, settings, .. } = request {
                self.groups.insert(name, settings);
            }
            Ok(())
        }
    }

    #[test]
    fn lazily_registers_missing_qlie_mix_group_without_overwriting_existing() {
        let mut host = StubHost::default();
        let client = ClientId(1);
        assert_eq!(ensure_audio_mix_group(&mut host, client, 5).unwrap(), "qlie/5");
        assert_eq!(host.submits, 1);
        assert_eq!(host.groups.get("qlie/5"), Some(&AudioMixGroupSettings::default()));

        // Existing custom gain/mute must not be overwritten.
        let custom = AudioMixGroupSettings { gain: 0.5, muted: true, parent: None };
        host.groups.insert("qlie/5".into(), custom.clone());
        assert_eq!(ensure_audio_mix_group(&mut host, client, 5).unwrap(), "qlie/5");
        assert_eq!(host.submits, 1);
        assert_eq!(host.groups.get("qlie/5"), Some(&custom));
    }

    #[test]
    fn button_uncheck_and_unlock_fall_back_to_off_mouse_when_no_off_check_exists() {
        use super::{animation::Motion, find_button_motion};
        let motion = |name: &str| Motion {
            name: name.into(),
            duration_ms: 0,
            layers: Vec::new(),
        };
        // Matches BIMAN1 SoundButton.b: has *OnCheck and *OnLock (neither with
        // a Hit track), but no *OffCheck/*OnCheckDisable/*OffLock.
        let sound_button = [
            motion("*Enable"),
            motion("*OffMouse"),
            motion("*OnMouse"),
            motion("*OnCheck"),
            motion("*OnLock"),
        ];
        assert_eq!(
            find_button_motion(&sound_button, &["*OnCheckEnable", "*OnCheck", "*OnCheckOffMouse"]),
            Some(3)
        );
        assert_eq!(
            find_button_motion(&sound_button, &["*OnCheckDisable", "*OffCheck", "*OffMouse", "*Enable"]),
            Some(1)
        );
        assert_eq!(
            find_button_motion(&sound_button, &["*OnLockDisable", "*OffLock", "*OffMouse", "*Enable"]),
            Some(1)
        );
        // Matches ControlButton_Loop.b: defines *OffCheck instead of *OffMouse.
        let loop_button = [motion("*OnCheck"), motion("*OffCheck")];
        assert_eq!(
            find_button_motion(&loop_button, &["*OnCheckDisable", "*OffCheck", "*OffMouse", "*Enable"]),
            Some(1)
        );
    }

    #[test]
    fn empty_ls_clears_animation_sound_slot_instead_of_failing() {
        use super::super::{animation::Animation, resources, Config, Machine, Object, QlieVm, Value};
        use crate::program::Program;
        use serde_json::json;
        use std::sync::Arc;

        let program = Arc::new(
            Program::parse("script/config/layout.s", b"@@top\n\t\\ls,1,\"\"\n").unwrap(),
        );
        let mut programs = BTreeMap::new();
        programs.insert("script/config/layout.s".into(), program.clone());
        let mut machine = Machine::new(programs, "script/config/layout.s").unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/config/layout.s".into(),
                canvas: [1920, 1080],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let member = |name: &str, bytes: &[u8]| resources::Member {
            name: name.into(),
            bytes: Arc::from(bytes),
            metadata: json!({}),
            slot: usize::MAX,
            nested: None,
            model: None,
            scene_model: None,
        };
        let mut with_bundle = Object {
            kind: "btn".into(),
            layer: 10,
            gain: 1.,
            bundle: Some(resources::Bundle {
                id: 1,
                animation: Arc::new(Animation {
                    size: [0, 0],
                    depth: 0,
                    motions: Vec::new(),
                    capture_both: false,
                    external: [0.; 32],
                    external_scale: [0.; 32],
                    external_aliases: Vec::new(),
                    memo: String::new(),
                }),
                images: Vec::new(),
                sounds: vec![
                    member("hover.wav", b"HOV"),
                    member("click.wav", b"CLK"),
                ],
            }),
            ..Default::default()
        };
        with_bundle.properties.insert(
            "ls/1".into(),
            vec![Value::Text("click.wav".into())],
        );
        vm.objects.insert("btn_with_bundle".into(), with_bundle);
        vm.objects.insert(
            "btn_without_bundle".into(),
            Object {
                kind: "btn".into(),
                layer: 11,
                gain: 1.,
                ..Default::default()
            },
        );

        let ins = &program.code[0];
        let mut host = StubHost::default();
        for target in ["btn_with_bundle", "btn_without_bundle"] {
            machine.object_types.insert(target.into(), "btn".into());
            machine.frame.selection = vec![target.into()];
            machine.scope = target.into();
            assert!(vm.object_method(&mut host, &mut machine, ins).unwrap());
            assert_eq!(
                vm.objects[target].properties.get("ls/1").and_then(|v| v.first()).map(Value::text).as_deref(),
                Some("")
            );
        }
        let bundle = vm.objects["btn_with_bundle"].bundle.as_ref().unwrap();
        assert_eq!(bundle.sounds[0].bytes.as_ref(), b"HOV");
        assert!(bundle.sounds[1].bytes.is_empty());
        assert!(bundle.sounds[1].name.is_empty());
    }

    #[test]
    fn script_l_clears_stale_save_replace_and_empty_slot_properties() {
        use super::super::{Config, Machine, Object, QlieVm, Value};
        use crate::program::Program;

        use std::sync::Arc;
        let empty_program =
            Arc::new(Program::parse("script/main.s", b"@@top\n\t\\l,\"\"\n").unwrap());
        let movie_program =
            Arc::new(Program::parse("script/main.s", b"@@top\n\t\\l,\"intro.ogv\"\n").unwrap());
        let mut programs = BTreeMap::new();
        programs.insert("script/main.s".into(), empty_program.clone());
        let mut machine = Machine::new(programs, "script/main.s").unwrap();
        let mut assets = BTreeMap::new();
        assets.insert("intro.ogv".into(), "intro.ogv".into());
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1920, 1080],
                assets,
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();

        let seed_stale = |o: &mut Object| {
            o.properties.insert(
                "save/replace/0".into(),
                vec![Value::Text("movie/op.ogv".into())],
            );
            o.properties
                .insert("empty_slot/2".into(), vec![Value::Int(1)]);
            o.properties.insert("keep".into(), vec![Value::Int(7)]);
        };

        let mut img = Object {
            kind: "img".into(),
            layer: 10,
            gain: 1.,
            ..Default::default()
        };
        seed_stale(&mut img);
        vm.objects.insert("obj_clear".into(), img);
        machine.object_types.insert("obj_clear".into(), "img".into());
        machine.frame.selection = vec!["obj_clear".into()];
        machine.scope = "obj_clear".into();
        assert!(vm
            .object_method(&mut StubHost::default(), &mut machine, &empty_program.code[0])
            .unwrap());
        assert!(!vm.objects["obj_clear"]
            .properties
            .contains_key("save/replace/0"));
        assert!(!vm.objects["obj_clear"]
            .properties
            .contains_key("empty_slot/2"));
        assert_eq!(
            vm.objects["obj_clear"]
                .properties
                .get("keep")
                .and_then(|v| v.first())
                .and_then(|v| v.integer().ok()),
            Some(7)
        );

        let mut theora = Object {
            kind: "theora".into(),
            layer: 11,
            gain: 1.,
            ..Default::default()
        };
        seed_stale(&mut theora);
        vm.objects.insert("obj_reload".into(), theora);
        machine
            .object_types
            .insert("obj_reload".into(), "theora".into());
        machine.frame.selection = vec!["obj_reload".into()];
        machine.scope = "obj_reload".into();
        assert!(vm
            .object_method(&mut StubHost::default(), &mut machine, &movie_program.code[0])
            .unwrap());
        assert!(!vm.objects["obj_reload"]
            .properties
            .contains_key("save/replace/0"));
        assert!(!vm.objects["obj_reload"]
            .properties
            .contains_key("empty_slot/2"));
        assert_eq!(
            vm.objects["obj_reload"].asset.as_deref(),
            Some("intro.ogv")
        );
    }

    #[test]
    fn list_and_table_methods_support_dd_c_aa_and_key_deletion_d() {
        use super::super::{Config, Machine, Object, QlieVm, Value};
        use crate::program::Program;
        use std::sync::Arc;

        let program = Arc::new(
            Program::parse(
                "script/main.s",
                b"@@top\n\t\\a,\"zero\"\n\t\\a,\"one\"\n\t\\a,\"two\"\n\t\\dd,1\n\t\\aa,1,\"mid\"\n\t\\c,5\n\t\\d\n\t\\c,2\n\t\\v,\"Alpha\",\"10\"\n\t\\v,\"Beta\",\"20\"\n\t\\d,\"alpha\"\n\t\\d,\"missing\"\n\t\\?v,\"Alpha\"\n\t\\?v,\"Beta\"\n",
            )
            .unwrap(),
        );
        let mut programs = BTreeMap::new();
        programs.insert("script/main.s".into(), program.clone());
        let mut machine = Machine::new(programs, "script/main.s").unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1024, 768],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();

        vm.objects.insert(
            "mylist".into(),
            Object {
                kind: "list".into(),
                layer: 1,
                gain: 1.,
                ..Default::default()
            },
        );
        vm.objects.insert(
            "mytable".into(),
            Object {
                kind: "table".into(),
                layer: 2,
                gain: 1.,
                ..Default::default()
            },
        );
        machine.object_types.insert("mylist".into(), "list".into());
        machine
            .object_types
            .insert("mytable".into(), "table".into());

        let mut host = StubHost::default();
        machine.frame.selection = vec!["mylist".into()];
        machine.scope = "mylist".into();
        for idx in 0..8 {
            assert!(vm
                .object_method(&mut host, &mut machine, &program.code[idx])
                .unwrap());
            if idx == 3 {
                assert_eq!(vm.objects["mylist"].lines, vec!["zero", "two"]);
            } else if idx == 4 {
                assert_eq!(vm.objects["mylist"].lines, vec!["zero", "mid", "two"]);
            } else if idx == 5 {
                assert_eq!(vm.objects["mylist"].lines.len(), 5);
            } else if idx == 6 {
                assert_eq!(vm.objects["mylist"].lines.len(), 4);
            }
        }
        assert_eq!(vm.objects["mylist"].lines, vec!["zero", "mid"]);

        machine.frame.selection = vec!["mytable".into()];
        machine.scope = "mytable".into();
        for idx in 8..14 {
            assert!(vm
                .object_method(&mut host, &mut machine, &program.code[idx])
                .unwrap());
            if idx == 12 {
                assert_eq!(
                    machine
                        .thread_globals()
                        .get("resultint[0]")
                        .and_then(|v| v.integer().ok()),
                    Some(0)
                );
                assert_eq!(
                    machine.thread_globals().get("resultstr[0]").map(Value::text),
                    Some(String::new())
                );
            } else if idx == 13 {
                assert_eq!(
                    machine
                        .thread_globals()
                        .get("resultint[0]")
                        .and_then(|v| v.integer().ok()),
                    Some(20)
                );
            }
        }
    }

    #[test]
    fn img_mem_tt_p_and_cfg_cm_md_and_misc_exct_match_native_abi() {
        use super::super::{
            animation::{Animation, Motion},
            resources, Config, Machine, Object, QlieVm,
        };
        use crate::program::Program;
        use std::sync::Arc;

        let program = Arc::new(
            Program::parse(
                "script/main.s",
                b"@@top\n\t\\mem,mylist\n\t\\?tt\n\t\\p\n\t\\?tt\n\t\\?cm\n\t\\cm,2\n\t\\?cm\n\t\\cm,0\n\t\\?cm\n\t\\?md\n\t\\md,3\n\t\\?md\n\t\\exct,\"http://example.invalid/\",\"\"\n",
            )
            .unwrap(),
        );
        let mut programs = BTreeMap::new();
        programs.insert("script/main.s".into(), program.clone());
        let mut machine = Machine::new(programs, "script/main.s").unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1024, 768],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();

        let empty_img = Object {
            kind: "img".into(),
            layer: 1,
            gain: 1.,
            position: [12, 34, 56],
            ..Default::default()
        };
        let anim_img = Object {
            kind: "img".into(),
            layer: 2,
            gain: 1.,
            motion: 1,
            bundle: Some(resources::Bundle {
                id: 7,
                animation: Arc::new(Animation {
                    size: [0, 0],
                    depth: 0,
                    motions: vec![
                        Motion {
                            name: "idle".into(),
                            duration_ms: 450,
                            layers: Vec::new(),
                        },
                        Motion {
                            name: "active".into(),
                            duration_ms: 920,
                            layers: Vec::new(),
                        },
                    ],
                    capture_both: false,
                    external: [0.; 32],
                    external_scale: [0.; 32],
                    external_aliases: Vec::new(),
                    memo: String::new(),
                }),
                images: Vec::new(),
                sounds: Vec::new(),
            }),
            ..Default::default()
        };
        let mut mylist = Object {
            kind: "list".into(),
            layer: 3,
            gain: 1.,
            ..Default::default()
        };
        mylist.lines = vec!["stale".into()];
        vm.objects.insert("emptyimg".into(), empty_img);
        vm.objects.insert("animimg".into(), anim_img);
        vm.objects.insert("mylist".into(), mylist);
        machine.object_types.insert("emptyimg".into(), "img".into());
        machine.object_types.insert("animimg".into(), "img".into());
        machine.object_types.insert("mylist".into(), "list".into());
        machine
            .frame
            .locals
            .insert("mylist".into(), super::super::Value::Text("mylist".into()));
        for builtin in ["cfg", "misc"] {
            let id = QlieVm::builtin(builtin, machine.source_thread_kind());
            machine.object_types.insert(id, builtin.into());
        }

        let mut host = StubHost::default();
        let int0 = |m: &Machine| {
            m.thread_globals()
                .get("resultint[0]")
                .and_then(|v| v.integer().ok())
        };

        // 1. \mem,mylist, \?tt (0-arg), and \p (0-arg) on img without animation
        machine.frame.selection = vec!["emptyimg".into()];
        machine.scope = "emptyimg".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert!(vm.objects["mylist"].lines.is_empty());

        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(int0(&machine), Some(0));

        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(vm.objects["emptyimg"].position, [0, 0, 0]);

        // 2. \?tt (0-arg) on animated img reads active motion duration
        machine.frame.selection = vec!["animimg".into()];
        machine.scope = "animimg".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert_eq!(int0(&machine), Some(920));

        // 3. cfg \?cm / \cm / \?md / \md
        let cfg_id = QlieVm::builtin("cfg", machine.source_thread_kind());
        machine.frame.selection = vec![cfg_id.clone()];
        machine.scope = cfg_id;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert_eq!(int0(&machine), Some(1));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[5]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[6]).unwrap());
        assert_eq!(int0(&machine), Some(1));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[7]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[8]).unwrap());
        assert_eq!(int0(&machine), Some(0));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[9]).unwrap());
        assert_eq!(int0(&machine), Some(2));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[10]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[11]).unwrap());
        assert_eq!(int0(&machine), Some(3));

        // 4. misc \exct dispatches one request across the wait and resume
        let misc_id = QlieVm::builtin("misc", machine.source_thread_kind());
        machine.frame.selection = vec![misc_id.clone()];
        machine.scope = misc_id;
        assert!(!vm.object_method(&mut host, &mut machine, &program.code[12]).unwrap());
        assert!(vm.url_request.is_some());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[12]).unwrap());
        assert!(vm.url_request.is_none());
        use crate::expression::Value;
        for target in ["file:///bad", "javascript:bad", "https://u@host", "https://", "http://bad name"] {
            assert!(vm.misc_native_method(&mut host, &mut machine, "exct", &[Value::Text(target.into())]).is_err());
        }
        assert!(vm.misc_native_method(&mut host, &mut machine, "exct", &[
            Value::Text("https://example.invalid".into()), Value::Text("args".into()),
        ]).is_err());
        assert_eq!(host.links, vec![(ClientId(1), "http://example.invalid/".to_owned())]);
    }

    #[test]
    fn cfg_sm_and_inp_kl_match_native_abi() {
        use super::super::{Config, Machine, QlieVm, Value};
        use std::sync::Arc;
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let src = b"@@top\n\t\\?sm\n\t\\sm,2\n\t\\?sm\n\t\\kl,$10000\n";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        for builtin in ["cfg", "inp"] {
            let id = QlieVm::builtin(builtin, machine.source_thread_kind());
            machine.object_types.insert(id, builtin.into());
        }
        let mut host = StubHost::default();
        let int_at = |m: &Machine, idx: usize| {
            m.thread_globals()
                .get(&format!("resultint[{idx}]"))
                .and_then(|v| v.integer().ok())
        };

        let cfg_id = QlieVm::builtin("cfg", machine.source_thread_kind());
        machine.frame.selection = vec![cfg_id.clone()];
        machine.scope = cfg_id;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(int_at(&machine, 0), Some(0));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(int_at(&machine, 0), Some(2));

        // Simulate ESC click-release ($1001B) and stale ResultInt[1]
        machine.result(1, Value::Int(999));
        vm.input.buttons_pressed = crysirror_core::service::buttons::ESCAPE;
        vm.keys.buttons.step(crysirror_core::service::buttons::ESCAPE, crysirror_core::service::buttons::ESCAPE, 1);
        vm.keys.buttons.step(0, 0, 2);
        let inp_id = QlieVm::builtin("inp", machine.source_thread_kind());
        machine.frame.selection = vec![inp_id.clone()];
        machine.scope = inp_id;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert_eq!(int_at(&machine, 0), Some(0x1001B));
        assert_eq!(int_at(&machine, 1), Some(0));
    }

    #[test]
    fn sys_out_and_object_out_masks_toggle_visibility_without_clearing_enable_flag() {
        use super::super::{Config, Machine, Object, QlieVm, ThreadKind, Value};
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::sync::Arc;

        #[derive(Default)]
        struct BatchHost {
            batches: Vec<serde_json::Value>,
        }
        impl FileSystem for BatchHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for BatchHost {
            fn now_ms(&self) -> u64 {
                100
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                self.batches.push(serde_json::from_slice(payload).unwrap());
                Ok(())
            }
        }

        let src = b"@@top\n\t\\out,$FFFF\n\t\\in,$FFFF\n\t\\e\n\t\\out,$10000\n\t\\in,$10000\n\t\\?e\n\t\\out\n";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.initialized = true;
        for (id, kind, layer, ui_registered, hit_bounds) in [
            ("sys", "sys", 2, false, None),
            ("grid_bg", "img", 10, false, None),
            ("grid_btn", "btn", 11, true, Some([10., 10., 80., 40.])),
            ("view_btn", "btn", 12, true, Some([100., 100., 40., 20.])),
        ] {
            machine.object_types.insert(id.into(), kind.into());
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: kind.into(),
                    layer,
                    gain: 1.0,
                    ui_registered,
                    hit_bounds,
                    ..Default::default()
                },
            );
        }
        let mut host = BatchHost::default();
        let run = |vm: &mut QlieVm, m: &mut Machine, h: &mut BatchHost, scope: &str, pc: usize| {
            m.frame.selection = vec![scope.into()];
            m.scope = scope.into();
            assert!(vm.object_method(h, m, &program.code[pc]).unwrap());
        };

        // Gallery mode ($FFFF): default out (0xFF) is visible; viewer ($10000) starts hidden.
        run(&mut vm, &mut machine, &mut host, "sys", 0);
        run(&mut vm, &mut machine, &mut host, "sys", 1);
        run(&mut vm, &mut machine, &mut host, "grid_bg", 2);
        run(&mut vm, &mut machine, &mut host, "grid_btn", 2);
        run(&mut vm, &mut machine, &mut host, "view_btn", 3);
        run(&mut vm, &mut machine, &mut host, "view_btn", 4);
        run(&mut vm, &mut machine, &mut host, "view_btn", 2);
        assert_eq!(vm.objects["grid_bg"].layer_visible, Some(true));
        assert_eq!(vm.objects["grid_btn"].layer_visible, Some(true));
        assert_eq!(vm.objects["grid_btn"].ui_visible, Some(true));
        assert_eq!(vm.objects["grid_btn"].ui_enabled, Some(true));
        assert_eq!(vm.objects["view_btn"].layer_visible, Some(false));
        assert_eq!(vm.objects["view_btn"].ui_visible, Some(false));
        assert_eq!(vm.objects["view_btn"].ui_enabled, Some(false));
        run(&mut vm, &mut machine, &mut host, "view_btn", 5);
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));

        // Switch to viewer mode ($10000): gallery hides immediately, viewer shows immediately.
        host.batches.clear();
        run(&mut vm, &mut machine, &mut host, "sys", 4);
        run(&mut vm, &mut machine, &mut host, "sys", 3);
        assert_eq!(vm.objects["grid_bg"].layer_visible, Some(false));
        assert_eq!(vm.objects["grid_btn"].layer_visible, Some(false));
        assert_eq!(vm.objects["grid_btn"].ui_visible, Some(false));
        assert_eq!(vm.objects["grid_btn"].ui_enabled, Some(false));
        assert_eq!(vm.objects["view_btn"].layer_visible, Some(true));
        assert_eq!(vm.objects["view_btn"].ui_visible, Some(true));
        assert_eq!(vm.objects["view_btn"].ui_enabled, Some(true));
        // Object's own ?e enable flag stays 1 while masked out by sys\out.
        run(&mut vm, &mut machine, &mut host, "grid_bg", 5);
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));

        // Switch back to gallery mode ($FFFF): gallery returns without re-calling \e.
        run(&mut vm, &mut machine, &mut host, "sys", 1);
        run(&mut vm, &mut machine, &mut host, "sys", 0);
        assert_eq!(vm.objects["grid_bg"].layer_visible, Some(true));
        assert_eq!(vm.objects["grid_btn"].layer_visible, Some(true));
        assert_eq!(vm.objects["grid_btn"].ui_enabled, Some(true));
        assert_eq!(vm.objects["view_btn"].layer_visible, Some(false));
        assert_eq!(vm.objects["view_btn"].ui_enabled, Some(false));

        // Omitted object \out resets to default 255 and updates layer visibility immediately.
        run(&mut vm, &mut machine, &mut host, "view_btn", 6);
        assert_eq!(vm.objects["view_btn"].layer_visible, Some(true));
    }

    #[test]
    fn sys_out_freezes_object_clocks_and_preserves_looping_buttons_on_return() {
        use super::super::{
            animation::{Animation, Motion, Track},
            animation_clock::RandomTable,
            resources::{Bundle, Member},
            Config, Machine, Object, QlieVm, ThreadKind, UploadedImage,
        };
        use crysirror_core::{
            path::{Mount, VfsPath},
            service::{EngineQuery, FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::sync::Arc;

        struct RenderHost {
            now: u64,
            layers: BTreeMap<u32, serde_json::Value>,
        }
        impl RenderHost {
            fn new(now: u64) -> Self {
                let mut layers = BTreeMap::new();
                layers.insert(
                    1,
                    serde_json::json!({"id":1,"parent":null,"rect":[0,0,1280,720],"transform":null,"visible":true}),
                );
                Self { now, layers }
            }
        }
        impl FileSystem for RenderHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for RenderHost {
            fn now_ms(&self) -> u64 {
                self.now
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                let batch: serde_json::Value = serde_json::from_slice(payload).unwrap();
                if let Some(ops) = batch["layers"].as_array() {
                    for op in ops {
                        match op["op"].as_str() {
                            Some("put") => {
                                let layer = op["layer"].clone();
                                let id = layer["id"].as_u64().unwrap() as u32;
                                self.layers.insert(id, layer);
                            }
                            Some("set_visible") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                if let Some(layer) = self.layers.get_mut(&id) {
                                    layer["visible"] = op["visible"].clone();
                                }
                            }
                            Some("set_parent") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                if let Some(layer) = self.layers.get_mut(&id) {
                                    layer["parent"] = op["parent"].clone();
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let val = match query {
                    EngineQuery::Layer(id) => self
                        .layers
                        .get(&id)
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    EngineQuery::UiInteraction(_) => serde_json::Value::Null,
                    _ => serde_json::Value::Null,
                };
                Ok(serde_json::to_vec(&val).unwrap())
            }
        }

        let make_key = |time: i32, kind: i32, sx: i32, sy: i32, event: i32| {
            let mut k = [0; 115];
            k[0] = time;
            k[1] = kind;
            k[36] = sx;
            k[37] = sy;
            k[48] = 0x00ff_ffff;
            k[49] = 255;
            k[52] = event;
            k
        };
        let make_bundle = |id: usize| Bundle {
            id,
            animation: Arc::new(Animation {
                size: [0, 0],
                depth: 0,
                motions: vec![Motion {
                    name: "*Enable".into(),
                    duration_ms: 3000,
                    layers: vec![
                        Track {
                            name: "img".into(),
                            enabled: true,
                            channel: 0,
                            frames: vec![
                                make_key(0, 4, 100, 100, 0),
                                make_key(1000, 0, 100, 100, 1),
                                make_key(2000, 0, 100, 100, 0),
                                make_key(3000, 0, 100, 100, 0),
                            ],
                        },
                        Track {
                            name: "hit".into(),
                            enabled: true,
                            channel: 0,
                            frames: vec![
                                make_key(0, 6, 160, 90, 0),
                                make_key(1000, 0, 100, 100, 1),
                                make_key(2000, 0, 100, 100, 0),
                                make_key(3000, 0, 100, 100, 0),
                            ],
                        },
                    ],
                }],
                capture_both: false,
                external: [0.; 32],
                external_scale: [1.; 32],
                external_aliases: Vec::new(),
                memo: String::new(),
            }),
            images: vec![Member {
                name: "thumb.png".into(),
                slot: 0,
                bytes: Arc::from([]),
                metadata: serde_json::json!({}),
                nested: None,
                model: None,
                scene_model: None,
            }],
            sounds: Vec::new(),
        };

        let src = b"@@top\n\t\\out,$FFFF\n\t\\out,$10000\n\t\\e\n\t\\d\n";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.initialized = true;
        vm.random = Some(RandomTable::new(9));
        machine.object_types.insert("sys".into(), "sys".into());
        vm.objects.insert(
            "sys".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "sys".into(),
                layer: 2,
                gain: 1.0,
                ..Default::default()
            },
        );
        for (idx, (id, layer, x)) in [
            ("thumb0", 10u32, 80i32),
            ("thumb1", 11, 280),
            ("thumb2", 12, 480),
            ("viewer_btn", 13, 1080),
        ]
        .into_iter()
        .enumerate()
        {
            machine.object_types.insert(id.into(), "btn".into());
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "btn".into(),
                    layer,
                    position: [x, 120, 110],
                    gain: 1.0,
                    bundle: Some(make_bundle(idx)),
                    images: vec![Some(UploadedImage {
                        path: VfsPath::new(Mount::Asset, &format!("img/{id}.png")).unwrap(),
                        size: [160, 90],
                        opaque: false,
                    })],
                    ..Default::default()
                },
            );
        }

        let mut host = RenderHost::new(100);
        let run = |vm: &mut QlieVm, m: &mut Machine, h: &mut RenderHost, scope: &str, pc: usize| {
            m.frame.selection = vec![scope.into()];
            m.scope = scope.into();
            assert!(vm.object_method(h, m, &program.code[pc]).unwrap());
        };

        run(&mut vm, &mut machine, &mut host, "sys", 0); // sys\out,$FFFF
        for id in ["thumb0", "thumb1", "thumb2"] {
            run(&mut vm, &mut machine, &mut host, id, 2); // \e
        }
        run(&mut vm, &mut machine, &mut host, "viewer_btn", 1); // \out,$10000
        run(&mut vm, &mut machine, &mut host, "viewer_btn", 2); // \e while masked out

        super::render::update(&mut vm, &mut host).unwrap();
        host.now = 500;
        super::render::update(&mut vm, &mut host).unwrap();

        // Enter viewer mode at t=600: gallery clocks freeze at 500 ms, viewer starts at 0 ms.
        host.now = 600;
        run(&mut vm, &mut machine, &mut host, "sys", 1); // sys\out,$10000
        assert_eq!(vm.objects["viewer_btn"].offset, 0);
        assert_eq!(vm.objects["viewer_btn"].started, 600);
        for id in ["thumb0", "thumb1", "thumb2"] {
            assert_eq!(vm.objects[id].offset, 500);
            assert_eq!(vm.objects[id].started, 600);
        }
        super::render::update(&mut vm, &mut host).unwrap();
        assert!(vm.objects["viewer_btn"].hit_bounds.is_some());

        // Toggling \d / \e on a masked-out object must not bank hidden elapsed time.
        host.now = 5_600;
        run(&mut vm, &mut machine, &mut host, "thumb2", 3); // \d while masked
        run(&mut vm, &mut machine, &mut host, "thumb2", 2); // \e while masked
        assert_eq!(vm.objects["thumb2"].offset, 500);

        // Return to gallery after 10 seconds in viewer mode: every button stays visible & clickable.
        host.now = 10_600;
        run(&mut vm, &mut machine, &mut host, "sys", 0); // sys\out,$FFFF
        super::render::update(&mut vm, &mut host).unwrap();
        host.now = 10_700;
        super::render::update(&mut vm, &mut host).unwrap();
        for id in ["thumb0", "thumb1", "thumb2"] {
            let o = &vm.objects[id];
            assert_eq!(o.layer_visible, Some(true), "{id} layer_visible");
            assert_eq!(o.ui_visible, Some(true), "{id} ui_visible");
            assert!(o.hit_bounds.is_some(), "{id} hit_bounds lost on return");
            assert!(
                !o.published_children.is_empty() && !o.published_children[0].is_null(),
                "{id} sprite child layer dropped on return"
            );
        }
    }

    #[test]
    fn inp_sc_suppresses_pointer_click_and_release_over_active_widget() {
        use super::super::{Config, Machine, Object, QlieVm, ThreadKind, Value};
        use crysirror_core::service::buttons as B;
        use std::sync::Arc;

        let src = b"@@top\n\t\\sc\n";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        for (id, kind) in [
            ("sys", "sys"),
            ("inp", "inp"),
            ("skey", "skey"),
            ("grid_btn", "btn"),
            ("view_cancel", "btn"),
        ] {
            machine.object_types.insert(id.into(), kind.into());
        }
        vm.objects.insert(
            "sys".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "sys".into(),
                layer: 2,
                gain: 1.0,
                properties: BTreeMap::from([
                    ("in".into(), vec![Value::Int(0x10000)]),
                    ("out".into(), vec![Value::Int(0x10000)]),
                ]),
                ..Default::default()
            },
        );
        vm.objects.insert(
            "skey".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "skey".into(),
                layer: 3,
                gain: 1.0,
                properties: BTreeMap::from([(
                    0x10001.to_string(),
                    vec![Value::Text("click".into())],
                )]),
                ..Default::default()
            },
        );
        // Masked-out background button covers (0..500, 0..500); must not block inp\sc.
        vm.objects.insert(
            "grid_btn".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "btn".into(),
                layer: 10,
                gain: 1.0,
                created: true,
                visible: true,
                hit_bounds: Some([0., 0., 500., 500.]),
                ..Default::default()
            },
        );
        // Active viewer button covers (100..140, 100..120).
        vm.objects.insert(
            "view_cancel".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "btn".into(),
                layer: 11,
                gain: 1.0,
                created: true,
                visible: true,
                hit_bounds: Some([100., 100., 40., 20.]),
                properties: BTreeMap::from([
                    ("in".into(), vec![Value::Int(0x10000)]),
                    ("out".into(), vec![Value::Int(0x10000)]),
                ]),
                ..Default::default()
            },
        );
        let mut host = StubHost::default();
        machine.frame.selection = vec!["inp".into()];
        machine.scope = "inp".into();
        let poll_sc = |vm: &mut QlieVm, m: &mut Machine, h: &mut StubHost| {
            assert!(vm.object_method(h, m, &program.code[0]).unwrap());
            m.value("resultint[0]").unwrap().integer().unwrap()
        };

        // Pointer down on active button: suppressed so inp\gbc receives the click.
        vm.input.pointer_x = 115;
        vm.input.pointer_y = 110;
        vm.input.buttons_pressed = B::MOUSE_LEFT;
        vm.keys.buttons.step(B::MOUSE_LEFT, B::MOUSE_LEFT, 1);
        assert_eq!(poll_sc(&mut vm, &mut machine, &mut host), 0);

        // Pointer release ($10001) on active button: also suppressed.
        vm.input.buttons_pressed = 0;
        vm.keys.buttons.step(0, 0, 2);
        assert_eq!(poll_sc(&mut vm, &mut machine, &mut host), 0);

        // Keyboard Enter still fires when no widget activation is pending.
        vm.input.buttons_pressed = B::ENTER;
        assert_eq!(poll_sc(&mut vm, &mut machine, &mut host), 1);

        // Pending widget click suppresses even keyboard click until inp\gbc drains it.
        vm.objects
            .get_mut("view_cancel")
            .unwrap()
            .properties
            .insert("input/pending_click".into(), vec![Value::Int(1)]);
        assert_eq!(poll_sc(&mut vm, &mut machine, &mut host), 0);
        vm.objects
            .get_mut("view_cancel")
            .unwrap()
            .properties
            .remove("input/pending_click");

        // Pointer down over masked-out gallery button (outside active viewer button): fires inp\sc.
        vm.input.pointer_x = 20;
        vm.input.pointer_y = 20;
        vm.input.buttons_pressed = B::MOUSE_LEFT;
        vm.keys.buttons.step(B::MOUSE_LEFT, B::MOUSE_LEFT, 3);
        assert_eq!(poll_sc(&mut vm, &mut machine, &mut host), 1);
    }

    #[test]
    fn ls_sound_replacement_reuses_blob_cache() {
        use super::super::{resources, Config, Machine, Object, QlieVm, ThreadKind};
        use crysirror_core::{
            path::{Mount, VfsPath},
            service::{ClientStorage, FileSystem, HostServices, StorageMetadata},
            state::{ClientId, Command},
            Error, Result as CoreResult,
        };
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        struct CountingStorage {
            reads: AtomicUsize,
        }
        impl ClientStorage for CountingStorage {
            fn read(&self, path: &VfsPath) -> CoreResult<Vec<u8>> {
                if path.relative() == "click.ogg" {
                    self.reads.fetch_add(1, Ordering::SeqCst);
                    Ok(b"OggS-test".to_vec())
                } else {
                    Err(Error::NotFound)
                }
            }
            fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Err(Error::ReadOnly)
            }
            fn remove(&self, _: &VfsPath) -> CoreResult<()> {
                Err(Error::ReadOnly)
            }
            fn list(&self, _: Mount, _: &str) -> CoreResult<Vec<String>> {
                Ok(Vec::new())
            }
            fn metadata(&self, _: Mount, _: &str) -> CoreResult<Option<StorageMetadata>> {
                Ok(None)
            }
        }
        struct StorageHost(Arc<CountingStorage>);
        impl FileSystem for StorageHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for StorageHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
            fn storage(&mut self, _: ClientId) -> CoreResult<Arc<dyn ClientStorage>> {
                Ok(self.0.clone())
            }
        }

        let src = b"@@top\n\t\\ls,0,\"click.ogg\"\n";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine =
            Machine::new(BTreeMap::from([("startup.s".into(), program.clone())]), "startup.s")
                .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([
                    ("startup.s".into(), "startup.s".into()),
                    ("click.ogg".into(), "click.ogg".into()),
                ]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let empty_bundle = || resources::Bundle {
            id: 1,
            animation: Arc::new(super::super::animation::Animation {
                size: [10, 10],
                depth: 0,
                motions: Vec::new(),
                capture_both: false,
                external: [0.; 32],
                external_scale: [1.; 32],
                external_aliases: Vec::new(),
                memo: String::new(),
            }),
            images: Vec::new(),
            sounds: Vec::new(),
        };
        for (id, layer) in [("b0", 10), ("b1", 11)] {
            machine.object_types.insert(id.into(), "btn".into());
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "btn".into(),
                    layer,
                    gain: 1.0,
                    bundle: Some(empty_bundle()),
                    ..Default::default()
                },
            );
        }
        let storage = Arc::new(CountingStorage {
            reads: AtomicUsize::new(0),
        });
        let mut host = StorageHost(storage.clone());

        machine.frame.selection = vec!["b0".into()];
        machine.scope = "b0".into();
        while !vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(storage.reads.load(Ordering::SeqCst), 1);

        // Second button hits blob_cache synchronously with zero additional reads.
        machine.frame.selection = vec!["b1".into()];
        machine.scope = "b1".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(storage.reads.load(Ordering::SeqCst), 1);
        assert_eq!(
            vm.objects["b1"].bundle.as_ref().unwrap().sounds[0].bytes.as_ref(),
            b"OggS-test"
        );
    }

    #[test]
    fn camera_layers_stay_visible_across_render_update_and_sys_out() {
        use super::super::{Config, Object, QlieVm, ThreadKind, Value};
        use crysirror_core::{
            path::VfsPath,
            service::{EngineQuery, FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::collections::BTreeMap;

        #[derive(Default)]
        struct VisibilityHost {
            visibility_ops: Vec<(u32, bool)>,
        }
        impl FileSystem for VisibilityHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for VisibilityHost {
            fn now_ms(&self) -> u64 {
                1000
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                let batch: serde_json::Value = serde_json::from_slice(payload).unwrap();
                if let Some(ops) = batch["layers"].as_array() {
                    for op in ops {
                        if op["op"].as_str() == Some("set_visible") {
                            self.visibility_ops.push((
                                op["id"].as_u64().unwrap() as u32,
                                op["visible"].as_bool().unwrap(),
                            ));
                        }
                    }
                }
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, _: EngineQuery) -> CoreResult<Vec<u8>> {
                Ok(serde_json::to_vec(&serde_json::Value::Null).unwrap())
            }
        }

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "sys".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "sys".into(),
                layer: 1,
                gain: 1.0,
                ..Default::default()
            },
        );
        // Simulate created camera parent layers whose Object.visible stays false.
        for (id, kind, layer) in [("cam", "cam", 2), ("camex", "camex", 3)] {
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: kind.into(),
                    layer,
                    gain: 1.0,
                    created: true,
                    visible: false,
                    layer_visible: None,
                    ..Default::default()
                },
            );
        }
        vm.objects.insert(
            "bg".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "img".into(),
                layer: 10,
                gain: 1.0,
                created: true,
                visible: true,
                position: [0, 0, 0],
                properties: BTreeMap::from([("out".into(), vec![Value::Int(0x1)])]),
                ..Default::default()
            },
        );

        let mut host = VisibilityHost::default();
        super::super::render::update(&mut vm, &mut host).unwrap();
        assert!(
            !host.visibility_ops.iter().any(|(id, _)| *id == 2 || *id == 3),
            "render::update must not toggle structural camera layers: {:?}",
            host.visibility_ops
        );
        assert!(host.visibility_ops.contains(&(10, true)));

        host.visibility_ops.clear();
        vm.objects
            .get_mut("sys")
            .unwrap()
            .properties
            .insert("out".into(), vec![Value::Int(0x10)]);
        vm.sync_thread_output_visibility(&mut host, ThreadKind::Game, 0xFFFFFFF)
            .unwrap();
        assert!(
            !host.visibility_ops.iter().any(|(id, _)| *id == 2 || *id == 3),
            "sys\\out sync must not toggle structural camera layers: {:?}",
            host.visibility_ops
        );
        assert_eq!(host.visibility_ops, vec![(10, false)]);

        host.visibility_ops.clear();
        vm.objects
            .get_mut("sys")
            .unwrap()
            .properties
            .insert("out".into(), vec![Value::Int(0xFFFFFFF)]);
        vm.sync_thread_output_visibility(&mut host, ThreadKind::Game, 0x10)
            .unwrap();
        assert_eq!(host.visibility_ops, vec![(10, true)]);
    }

    #[test]
    fn gbc_ignores_sbtn_events_and_does_not_wedge_screen_click() {
        use super::super::{Config, Machine, Object, QlieVm, ThreadKind, Value, Wait};
        use crysirror_core::{
            path::VfsPath,
            service::{buttons as B, EngineQuery, FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use serde_json::json;
        use std::{collections::BTreeMap, sync::Arc};

        #[derive(Default)]
        struct ButtonHost {
            events: BTreeMap<u32, Vec<serde_json::Value>>,
            interactions: BTreeMap<u32, serde_json::Value>,
            drained: Vec<u32>,
        }
        impl FileSystem for ButtonHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for ButtonHost {
            fn now_ms(&self) -> u64 {
                2000
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let val = match query {
                    EngineQuery::UiSubtreeEvents(layer) => {
                        self.drained.push(layer);
                        serde_json::Value::Array(self.events.remove(&layer).unwrap_or_default())
                    }
                    EngineQuery::UiInteraction(layer) => self
                        .interactions
                        .get(&layer)
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    _ => serde_json::Value::Null,
                };
                Ok(serde_json::to_vec(&val).unwrap())
            }
        }

        let program = Arc::new(
            crate::program::Program::parse(
                "startup.s",
                b"@@top\n\t\\gbc\n\t\\?sc\n\t\\d\n\t\\lk,1\n",
            )
            .unwrap(),
        );
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [800, 600],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        for (id, kind, layer) in [("sys", "sys", 1), ("inp", "inp", 2)] {
            machine.object_types.insert(id.into(), kind.into());
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: kind.into(),
                    layer,
                    gain: 1.0,
                    ..Default::default()
                },
            );
        }
        for (id, layer, bounds) in [
            ("sys_a", 20, [700., 10., 80., 30.]),
            ("sys_b", 21, [700., 50., 80., 30.]),
        ] {
            machine.object_types.insert(id.into(), "sbtn".into());
            vm.objects.insert(
                id.into(),
                Object {
                    thread: ThreadKind::Game,
                    kind: "sbtn".into(),
                    layer,
                    gain: 1.0,
                    created: true,
                    visible: true,
                    ui_registered: true,
                    hit_bounds: Some(bounds),
                    ..Default::default()
                },
            );
        }
        machine.object_types.insert("choice_0".into(), "btn".into());
        vm.objects.insert(
            "choice_0".into(),
            Object {
                thread: ThreadKind::Game,
                kind: "btn".into(),
                layer: 30,
                gain: 1.0,
                created: true,
                visible: true,
                ui_registered: true,
                hit_bounds: Some([200., 200., 200., 40.]),
                properties: BTreeMap::from([("ui".into(), vec![Value::Int(0)])]),
                ..Default::default()
            },
        );

        let mut host = ButtonHost::default();
        host.events.insert(20, vec![json!({"kind": "activate"})]);
        host.events.insert(21, vec![json!({"kind": "activate"})]);

        machine.frame.selection = vec!["inp".into()];
        machine.scope = "inp".into();
        // Stale sbtn activations must not answer inp\gbc or latch input/pending_click.
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(machine.value("resultobj[0]").unwrap(), Value::Int(0));
        assert!(!vm.objects["sys_a"].properties.contains_key("input/pending_click"));
        assert!(!vm.objects["sys_b"].properties.contains_key("input/pending_click"));

        // Even a legacy input/pending_click on an sbtn (e.g. loaded from an older save)
        // must not block off-button MOUSE_LEFT or ENTER in inp\?sc, while direct clicks
        // on the sbtn remain suppressed.
        vm.objects
            .get_mut("sys_b")
            .unwrap()
            .properties
            .insert("input/pending_click".into(), vec![Value::Int(1)]);
        vm.input.pointer_x = 100;
        vm.input.pointer_y = 100;
        vm.input.buttons_pressed = B::MOUSE_LEFT;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));

        vm.input.buttons_pressed = B::ENTER;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(1));

        vm.input.pointer_x = 720;
        vm.input.pointer_y = 60;
        vm.input.buttons_pressed = B::MOUSE_LEFT;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(machine.value("resultint[0]").unwrap(), Value::Int(0));

        // An active btn activation is still returned by inp\gbc and cleared on consume.
        host.events.insert(30, vec![json!({"kind": "activate"})]);
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(machine.value("resultobj[0]").unwrap().text(), "choice_0");
        assert!(!vm.objects["choice_0"].properties.contains_key("input/pending_click"));

        // Disabling (\d) and locking (\lk,1) a btn both clear leftover input/pending_click.
        vm.objects
            .get_mut("choice_0")
            .unwrap()
            .properties
            .insert("input/pending_click".into(), vec![Value::Int(1)]);
        machine.frame.selection = vec!["choice_0".into()];
        machine.scope = "choice_0".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert!(!vm.objects["choice_0"].properties.contains_key("input/pending_click"));

        vm.objects.get_mut("choice_0").unwrap().visible = true;
        vm.objects
            .get_mut("choice_0")
            .unwrap()
            .properties
            .insert("input/pending_click".into(), vec![Value::Int(1)]);
        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert!(!vm.objects["choice_0"].properties.contains_key("input/pending_click"));

        // render::update drains UiSubtreeEvents when routing an activation via activation_serial
        // (both for sbtn callbacks and for btn consumed by Wait::Button).
        vm.objects.get_mut("choice_0").unwrap().locked = false;
        vm.wait = Some(Wait::Button { deadline: None });
        host.drained.clear();
        host.events.insert(20, vec![json!({"kind": "activate"})]);
        host.events.insert(30, vec![json!({"kind": "activate"})]);
        host.interactions.insert(
            20,
            json!({"hovered": false, "focused": false, "pressed": false, "activated": true, "activation_serial": 1}),
        );
        host.interactions.insert(
            30,
            json!({"hovered": false, "focused": false, "pressed": false, "activated": true, "activation_serial": 1}),
        );
        super::super::render::update(&mut vm, &mut host).unwrap();
        assert!(host.drained.contains(&20));
        assert!(host.drained.contains(&30));
        assert!(!host.events.contains_key(&20));
        assert!(!host.events.contains_key(&30));
        assert_eq!(vm.button_clicked.as_deref(), Some("choice_0"));
        assert_eq!(vm.button_callbacks.front().map(String::as_str), Some("sys_a"));
        assert!(!vm.objects["choice_0"].properties.contains_key("input/pending_click"));
    }

    #[test]
    fn display_space_gates_visibility_without_clip_and_handles_touch_toggle() {
        use super::super::{Config, Object, QlieVm};
        use crate::expression::Value;
        use crate::machine::{Machine, ThreadKind};
        use crate::program::Program;
        use crysirror_core::{
            path::VfsPath,
            service::{buttons as B, EngineQuery, FileSystem, HostServices, InputFrame},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use serde_json::json;
        use std::{collections::BTreeMap, sync::Arc};

        struct RecordingHost {
            clip_ops: Vec<serde_json::Value>,
            ui_enabled: BTreeMap<u32, bool>,
            ui_visible: BTreeMap<u32, bool>,
            layer_visible: BTreeMap<u32, bool>,
        }
        impl FileSystem for RecordingHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for RecordingHost {
            fn now_ms(&self) -> u64 {
                100
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, payload: &[u8]) -> CoreResult<()> {
                let batch: serde_json::Value = serde_json::from_slice(payload).unwrap();
                if let Some(ops) = batch["layers"].as_array() {
                    for op in ops {
                        match op["op"].as_str() {
                            Some("set_clip" | "set_viewport_clip") => {
                                self.clip_ops.push(op.clone());
                            }
                            Some("put") => {
                                let id = op["layer"]["id"].as_u64().unwrap() as u32;
                                if let Some(v) = op["layer"]["visible"].as_bool() {
                                    self.layer_visible.insert(id, v);
                                }
                            }
                            Some("set_visible") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                self.layer_visible
                                    .insert(id, op["visible"].as_bool().unwrap());
                            }
                            _ => {}
                        }
                    }
                }
                if let Some(ops) = batch["ui"].as_array() {
                    for op in ops {
                        match op["op"].as_str() {
                            Some("put") => {
                                let id = op["widget"]["id"].as_u64().unwrap() as u32;
                                self.ui_visible
                                    .insert(id, op["widget"]["visible"].as_bool().unwrap());
                                self.ui_enabled
                                    .insert(id, op["widget"]["enabled"].as_bool().unwrap());
                            }
                            Some("set_visible") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                self.ui_visible
                                    .insert(id, op["visible"].as_bool().unwrap());
                            }
                            Some("set_enabled") => {
                                let id = op["id"].as_u64().unwrap() as u32;
                                self.ui_enabled
                                    .insert(id, op["enabled"].as_bool().unwrap());
                            }
                            _ => {}
                        }
                    }
                }
                Ok(())
            }
            fn query_engine(&mut self, _: ClientId, query: EngineQuery) -> CoreResult<Vec<u8>> {
                let value = match query {
                    EngineQuery::UiInteraction(_) => json!(null),
                    EngineQuery::UiSubtreeEvents(_) => json!([]),
                    _ => json!(null),
                };
                Ok(serde_json::to_vec(&value).unwrap())
            }
        }

        let program = Arc::new(
            Program::parse(
                "startup.s",
                b"@@top\n\t\\ds,0,0,1280,64\n\t\\ds,-1280,-100,2000,40\n\t\\?e\n\t\\?sc\n\t\\ds,0,0,0,0\n",
            )
            .unwrap(),
        );
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let mut host = RecordingHost {
            clip_ops: Vec::new(),
            ui_enabled: BTreeMap::new(),
            ui_visible: BTreeMap::new(),
            layer_visible: BTreeMap::new(),
        };

        for (name, kind, layer, pos, bounds) in [
            ("top_frame", "simg", 10u32, [0, 0, 3000], None),
            (
                "top_btn",
                "sbtn",
                11u32,
                [1200, 24, 3010],
                Some([1150.0, 8.0, 100.0, 32.0]),
            ),
            (
                "bottom_btn",
                "sbtn",
                12u32,
                [1150, 696, 1020],
                Some([1130.0, 680.0, 40.0, 32.0]),
            ),
        ] {
            machine.object_types.insert(name.into(), kind.into());
            vm.objects.insert(
                name.into(),
                Object {
                    kind: kind.into(),
                    layer,
                    position: pos,
                    visible: true,
                    created: true,
                    thread: ThreadKind::Game,
                    hit_bounds: bounds,
                    ui_registered: kind == "sbtn",
                    ui_visible: Some(true),
                    ui_enabled: Some(true),
                    layer_visible: Some(true),
                    ..Default::default()
                },
            );
        }

        // Apply \ds to top_frame and top_btn; bottom_btn has no \ds.
        machine.frame.selection = vec!["top_frame".into()];
        machine.scope = "top_frame".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        machine.frame.selection = vec!["top_btn".into()];
        machine.scope = "top_btn".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert!(host.clip_ops.is_empty(), "\\ds must not submit clip ops");

        // Legacy save migration strips a layer clip matching \ds and keeps others.
        let mut saved_matching = json!({"clip": [0.0, 0.0, 1280.0, 64.0], "opacity": 255});
        super::super::save_state::strip_legacy_ds_clip(&vm.objects["top_frame"], &mut saved_matching);
        assert!(saved_matching["clip"].is_null());
        let mut saved_other = json!({"clip": [10.0, 10.0, 50.0, 50.0], "opacity": 255});
        super::super::save_state::strip_legacy_ds_clip(&vm.objects["top_frame"], &mut saved_other);
        assert_eq!(saved_other["clip"], json!([10.0, 10.0, 50.0, 50.0]));

        let feed = |vm: &mut QlieVm, host: &mut RecordingHost, input: InputFrame| {
            vm.input = input;
            vm.filter_input(100, true);
            vm.update_display_space_input();
            super::super::render::update(vm, host).unwrap();
        };
        let query_sc = |vm: &mut QlieVm, host: &mut RecordingHost, machine: &mut Machine| -> i32 {
            machine.frame.selection = vec!["inp".into()];
            machine.scope = "inp".into();
            assert!(vm.object_method(host, machine, &program.code[3]).unwrap());
            machine.value("ResultInt[0]").unwrap().integer().unwrap()
        };

        // Cold start at (0, 0): \ds objects stay collapsed, bottom bar stays visible,
        // ?e and is_object_output_visible still report logical visibility.
        feed(&mut vm, &mut host, InputFrame::default());
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));
        assert!(!vm.is_object_visible(&vm.objects["top_btn"]));
        assert!(vm.is_object_output_visible(&vm.objects["top_frame"]));
        assert!(vm.is_object_visible(&vm.objects["bottom_btn"]));
        assert_eq!(host.layer_visible.get(&10), Some(&false));
        assert_eq!(host.ui_visible.get(&11), Some(&false));
        machine.frame.selection = vec!["top_frame".into()];
        machine.scope = "top_frame".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(1));

        // First touch press directly over collapsed top_btn: expands top bar,
        // swallows MOUSE_LEFT (no screen click), keeps top_btn disabled until release.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 1200,
                pointer_y: 24,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_frame"]));
        assert!(vm.is_object_visible(&vm.objects["top_btn"]));
        assert_eq!(vm.input.buttons_pressed & B::MOUSE_LEFT, 0);
        assert_eq!(vm.input.buttons_down & B::MOUSE_LEFT, 0);
        assert_eq!(query_sc(&mut vm, &mut host, &mut machine), 0);
        assert_eq!(host.ui_enabled.get(&11), Some(&false));

        // Same-press re-entry / finger jitter keeps suppressing without collapsing.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 1201,
                pointer_y: 25,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_btn"]));
        assert_eq!(vm.input.buttons_down & B::MOUSE_LEFT, 0);

        // Lifting finger keeps top bar expanded and re-enables top_btn.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 1201,
                pointer_y: 25,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_btn"]));
        assert_eq!(host.ui_enabled.get(&11), Some(&true));

        // Second tap on visible top_btn passes through without collapsing.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 1200,
                pointer_y: 24,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_btn"]));
        assert_ne!(vm.input.buttons_pressed & B::MOUSE_LEFT, 0);
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 1200,
                pointer_y: 24,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );

        // Tap empty space inside expanded top bar: manual collapse, swallow click,
        // stay collapsed despite touch jitter during drag/release.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 400,
                pointer_y: 20,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));
        assert!(!vm.is_object_visible(&vm.objects["top_btn"]));
        assert_eq!(query_sc(&mut vm, &mut host, &mut machine), 0);
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 402,
                pointer_y: 22,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: 0,
            },
        );
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 403,
                pointer_y: 21,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));

        // Re-tap empty space inside top bar: re-expands and swallows click.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 403,
                pointer_y: 21,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_frame"]));
        assert_eq!(query_sc(&mut vm, &mut host, &mut machine), 0);
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 403,
                pointer_y: 21,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );

        // Tap outside top bar (y = 64, exclusive bottom edge): collapses and advances click.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 400,
                pointer_y: 64,
                buttons_down: B::MOUSE_LEFT,
                buttons_pressed: B::MOUSE_LEFT,
            },
        );
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));
        assert!(!vm.is_object_visible(&vm.objects["top_btn"]));
        assert!(vm.is_object_visible(&vm.objects["bottom_btn"]));
        assert_eq!(query_sc(&mut vm, &mut host, &mut machine), 1);

        // Pure pointer hover into top bar expands without pressing.
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 200,
                pointer_y: 30,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );
        assert!(vm.is_object_visible(&vm.objects["top_frame"]));

        // Resetting display-space state (e.g. save load / sys\r) stays collapsed
        // while pointer remains stationary at the old top-edge coordinate.
        vm.reset_display_space_state();
        feed(
            &mut vm,
            &mut host,
            InputFrame {
                pointer_x: 200,
                pointer_y: 30,
                buttons_down: 0,
                buttons_pressed: 0,
            },
        );
        assert!(!vm.is_object_visible(&vm.objects["top_frame"]));

        // Clearing \ds with empty extents disables the gate permanently.
        machine.frame.selection = vec!["top_frame".into()];
        machine.scope = "top_frame".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert!(vm.is_object_visible(&vm.objects["top_frame"]));
        assert!(host.clip_ops.is_empty());
    }

    #[test]
    fn bar_load_accepts_omitted_trailing_direction_and_empty_parts() {
        use super::super::{Config, Object, QlieVm};
        use crate::expression::Value;
        use crate::machine::{Machine, ThreadKind};
        use crate::program::Program;
        use crysirror_core::{
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
            Result as CoreResult,
        };
        use std::{collections::BTreeMap, sync::Arc};

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                unreachable!()
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                unreachable!()
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
            fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }

        let program = Arc::new(
            Program::parse(
                "startup.s",
                b"@@top\n\t\\l,\"\",\"\",\n\t\\mv,5\n\t\\v,3\n\t\\?v\n\t\\l2,\"\",\"\",\"\",\n\t\\l,\"\",\"\",\"\"\n",
            )
            .unwrap(),
        );
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        machine.object_types.insert("sb".into(), "bar".into());
        machine.frame.selection = vec!["sb".into()];
        machine.scope = "sb".into();

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "startup.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::from([("startup.s".into(), "startup.s".into())]),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "sb".into(),
            Object {
                kind: "bar".into(),
                layer: 10,
                thread: ThreadKind::Game,
                ..Default::default()
            },
        );
        let mut host = NoopHost;

        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(vm.objects["sb"].properties.get("bar/vertical"), Some(&vec![Value::Int(0)]));
        assert!(!vm.objects["sb"].properties.contains_key("bar/thumb_id"));
        assert!(!vm.objects["sb"].properties.contains_key("bar/track_id"));
        assert!(vm.objects["sb"].created);

        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(3));

        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert_eq!(vm.objects["sb"].properties.get("bar/vertical"), Some(&vec![Value::Int(0)]));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[5]).unwrap());
        assert_eq!(vm.objects["sb"].properties.get("bar/vertical"), Some(&vec![Value::Int(0)]));
    }

    #[test]
    fn rep_add_accepts_omitted_replacement_and_updates_existing_at_budget() {
        use super::super::{Config, Object, QlieVm, ThreadKind};
        use crate::expression::Value;
        use crate::machine::Machine;
        use crate::program::Program;
        use crysirror_core::{
            Error, Result as CoreResult,
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
        }

        let program = Arc::new(
            Program::parse(
                "script/main.s",
                concat!(
                    "@@top\n",
                    "\t\\a,\"^tok\",\"expanded\",1\n",
                    "\t\\a,\"^tok\"\n",
                    "\t\\a,\"^fresh\",\n",
                    "\t\\?r,\"pre ^tok mid ^fresh post\"\n",
                    "\t\\a\n",
                    "\t\\a,\"k\",\"v\",0,1\n",
                    "\t\\a,\"^new_over\",\"x\"\n",
                )
                .as_bytes(),
            )
            .unwrap(),
        );
        let mut programs = BTreeMap::new();
        programs.insert("script/main.s".into(), program.clone());
        let mut machine = Machine::new(programs, "script/main.s").unwrap();
        machine.object_types.insert("rep".into(), "rep".into());
        machine.frame.selection = vec!["rep".into()];
        machine.scope = "rep".into();

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        vm.objects.insert(
            "rep".into(),
            Object {
                kind: "rep".into(),
                thread: ThreadKind::Game,
                ..Default::default()
            },
        );
        let mut host = NoopHost;

        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(vm.objects["rep"].table.get("^tok").map(String::as_str), Some("expanded"));
        assert_eq!(
            vm.objects["rep"].properties.get("rule:^tok"),
            Some(&vec![Value::Int(1)])
        );

        // Omitting replacement and mode updates the existing rule in place to "" / mode 0.
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(vm.objects["rep"].table.get("^tok").map(String::as_str), Some(""));
        assert_eq!(
            vm.objects["rep"].properties.get("rule:^tok"),
            Some(&vec![Value::Int(0)])
        );

        // Trailing comma with omitted replacement inserts an empty literal replacement.
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(vm.objects["rep"].table.get("^fresh").map(String::as_str), Some(""));
        assert_eq!(vm.objects["rep"].lines.len(), 2);

        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert_eq!(
            machine.value("ResultStr[0]").unwrap(),
            Value::Text("pre  mid  post".into())
        );

        // Zero or more than three arguments remain ABI errors.
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).is_err());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[5]).is_err());

        // At the 4096-rule budget, updating an existing key succeeds while inserting a new one fails.
        let rep = vm.objects.get_mut("rep").unwrap();
        let needed = 4096 - rep.lines.len();
        for i in 0..needed {
            let key = format!("^fill_{i}");
            rep.lines.push(key.clone());
            rep.table.insert(key, String::new());
        }
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(vm.objects["rep"].table.get("^tok").map(String::as_str), Some("expanded"));
        assert!(vm.object_method(&mut host, &mut machine, &program.code[6]).is_err());
    }

    #[test]
    fn list_txt_joins_lines_without_mutating_and_ps_clamps_to_native_range() {
        use super::super::{Config, Object, QlieVm, ThreadKind};
        use crate::expression::Value;
        use crate::machine::Machine;
        use crate::program::Program;
        use crysirror_core::{
            Error, Result as CoreResult,
            path::VfsPath,
            service::{FileSystem, HostServices},
            state::{ClientId, Command},
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;

        struct NoopHost;
        impl FileSystem for NoopHost {
            fn read(&mut self, _: ClientId, _: &VfsPath) -> CoreResult<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> CoreResult<()> {
                Ok(())
            }
        }
        impl HostServices for NoopHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(&mut self, _: ClientId, _: &[Command]) -> CoreResult<()> {
                Ok(())
            }
        }

        let program = Arc::new(
            Program::parse(
                "script/main.s",
                concat!(
                    "@@top\n",
                    "\t\\txt,\"\"\n",
                    "\t\\txt,\",\"\n",
                    "\t\\txt\n",
                    "\t\\txt,\"a\",\"b\"\n",
                    "\t\\ps,9999\n",
                    "\t\\?ps\n",
                    "\t\\ps,-50\n",
                    "\t\\?ps\n",
                )
                .as_bytes(),
            )
            .unwrap(),
        );
        let mut programs = BTreeMap::new();
        programs.insert("script/main.s".into(), program.clone());
        let mut machine = Machine::new(programs, "script/main.s").unwrap();
        machine.object_types.insert("sl".into(), "list".into());
        machine.object_types.insert("pic".into(), "img".into());
        machine.frame.selection = vec!["sl".into()];
        machine.scope = "sl".into();

        let mut vm = QlieVm::new(
            ClientId(1),
            Config {
                script: "script/main.s".into(),
                canvas: [1280, 720],
                assets: BTreeMap::new(),
                parameters: Vec::new(),
                executable: None,
                loose_overrides: Vec::new(),
                pc_system_data_path: None,
            },
        )
        .unwrap();
        let initial = vec![String::new(), "dir/".into(), "art".into(), String::new()];
        vm.objects.insert(
            "sl".into(),
            Object {
                kind: "list".into(),
                thread: ThreadKind::Game,
                lines: initial.clone(),
                ..Default::default()
            },
        );
        vm.objects.insert(
            "pic".into(),
            Object {
                kind: "img".into(),
                thread: ThreadKind::Game,
                layer: 10,
                ..Default::default()
            },
        );
        let mut host = NoopHost;

        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert_eq!(machine.value("ResultStr[0]").unwrap(), Value::Text("dir/art".into()));
        assert_eq!(vm.objects["sl"].lines, initial);

        // Separator is only inserted once accumulated output is non-empty.
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert_eq!(machine.value("ResultStr[0]").unwrap(), Value::Text("dir/,art,".into()));

        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert_eq!(machine.value("ResultStr[0]").unwrap(), Value::Text("dir/art".into()));

        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).is_err());

        machine.frame.selection = vec!["pic".into()];
        machine.scope = "pic".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[5]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(3000));

        assert!(vm.object_method(&mut host, &mut machine, &program.code[6]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[7]).unwrap());
        assert_eq!(machine.value("ResultInt[0]").unwrap(), Value::Int(0));
    }
}

#[cfg(test)]
mod optional_argument_tests {
    use super::*;
    use crysirror_core::{
        path::VfsPath,
        service::{FileSystem, HostServices},
        state::Command,
        Error,
    };

    #[derive(Default)]
    struct Host;
    impl FileSystem for Host {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Ok(())
        }
    }
    impl HostServices for Host {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
            Ok(())
        }
        fn submit_engine(&mut self, _: ClientId, _: u32, _: &[u8]) -> crysirror_core::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn omitted_optional_arguments_do_not_abort() {
        let src = b"@@top
\t\\?mgp
\t\\?swp
\t\\ost,0
\t\\flt,0
\t\\p2,0,128,20,200,200
\t\\scp,show
\t\\i
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let mut host = Host;

        let inp = QlieVm::builtin("inp", machine.source_thread_kind());
        machine.object_types.insert(inp.clone(), "inp".into());
        machine.frame.selection = vec![inp.clone()];
        machine.scope = inp;
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());

        machine.object_types.insert("pic".into(), "img".into());
        machine.frame.selection = vec!["pic".into()];
        machine.scope = "pic".into();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[3]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[4]).unwrap());
        assert_eq!(
            vm.objects["pic"].properties.get("ost"),
            Some(&vec![Value::Int(0), Value::Int(0), Value::Int(0)])
        );
        assert_eq!(
            vm.objects["pic"].properties.get("pose2d"),
            Some(&vec![
                Value::Int(200),
                Value::Int(200),
                Value::Int(0),
                Value::Int(0)
            ])
        );
        assert!(vm.native(&mut host, &mut machine, &program.code[5]).unwrap());
        assert_eq!(machine.scope, "show");
        assert!(vm.object_method(&mut host, &mut machine, &program.code[6]).unwrap());
    }

    #[test]
    fn delete_array_with_unresolved_index_retires_the_whole_array() {
        let src = b"@@top
\t\\gvar,int,_EventBgWait[5]
\t\\cal,_EventBgWait[2]=7
\t\\del,_EventBgWait[n]
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let mut host = Host;

        assert!(machine.control(&program.code[0]).unwrap());
        assert!(machine.control(&program.code[1]).unwrap());
        assert_eq!(machine.value("_EventBgWait[2]").unwrap(), Value::Int(7));
        assert!(machine.global_array_extent("_eventbgwait").is_some());

        vm.delete(&mut host, &mut machine, &["_EventBgWait[n]".into()])
            .unwrap();
        assert!(machine.value("_EventBgWait[2]").is_err());
        assert!(machine.global_array_extent("_eventbgwait").is_none());
    }

    #[test]
    fn table_sort_orders_by_key_name_so_prefix_digit_keys_expand_before_shorter_keys() {
        let src = b"@@top
\t\\gvar,table,tpl
\t\\scp,tpl
\t\\v,\"$fade\",\"vol:0,dur:$t_base\"
\t\\v,\"$fade_long\",\"vol:0,dur:$t_long\"
\t\\v,\"$fade_long2500\",\"vol:0,dur:$t_long2500\"
\t\\v,\"$t_base\",\"1000\"
\t\\v,\"$t_long\",\"1500\"
\t\\v,\"$t_long2500\",\"2500\"
\t\\v,\"$ev\",\"pri:0\"
\t\\v,\"$ev2\",\"pri:910\"
\t\\sort
\t\\brep,\"0,$fade_long2500,$EV2\"
\t\\brep,ResultStr[0]
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        let mut host = Host;

        for stmt in &program.code {
            match stmt.op.as_str() {
                "gvar" => assert!(machine.control(stmt).unwrap()),
                "scp" => assert!(vm.native(&mut host, &mut machine, stmt).unwrap()),
                _ => assert!(vm.object_method(&mut host, &mut machine, stmt).unwrap()),
            }
        }
        assert_eq!(
            machine.eval("ResultStr[0]").unwrap(),
            Value::Text("0,vol:0,dur:2500,pri:910".into())
        );

        let table_id = machine.scope.clone();
        let keys: Vec<&str> = vm.objects[&table_id]
            .lines
            .iter()
            .filter_map(|l| l.split_once('=').map(|(k, _)| k))
            .collect();
        assert_eq!(
            keys,
            vec![
                "$ev",
                "$ev2",
                "$fade",
                "$fade_long",
                "$fade_long2500",
                "$t_base",
                "$t_long",
                "$t_long2500",
            ]
        );
    }

    #[test]
    fn table_brep_replaces_case_insensitively_and_once_when_value_contains_key() {
        let mut table = Object {
            kind: "table".into(),
            ..Default::default()
        };
        strings::install_text(&mut table, "$k=pre_$K_post\r\n$x=val\r\n").unwrap();
        strings::sort_lines(&mut table);
        assert_eq!(
            strings::batch_replace(&table, "$k $K $x $X".into()).unwrap(),
            "pre_$K_post $K val val"
        );
    }

    #[test]
    fn table_brep_enforces_budget_even_without_a_match() {
        let mut table = Object { kind: "table".into(), ..Default::default() };
        strings::install_text(&mut table, "x=y").unwrap();
        assert!(strings::batch_replace(&table, "a".repeat(1024 * 1024 + 1)).is_err());
    }

    #[test]
    fn sound_fade_durations_clamp_to_shared_mixer_limit() {
        #[derive(Default)]
        struct AudioCaptureHost {
            requests: Vec<AudioRequest>,
        }
        impl crysirror_core::service::FileSystem for AudioCaptureHost {
            fn read(
                &mut self,
                _: ClientId,
                _: &crysirror_core::path::VfsPath,
            ) -> crysirror_core::Result<Vec<u8>> {
                Err(Error::NotFound)
            }
            fn write_atomic(
                &mut self,
                _: ClientId,
                _: &crysirror_core::path::VfsPath,
                _: &[u8],
            ) -> crysirror_core::Result<()> {
                Ok(())
            }
        }
        impl HostServices for AudioCaptureHost {
            fn now_ms(&self) -> u64 {
                0
            }
            fn submit(
                &mut self,
                _: ClientId,
                _: &[crysirror_core::state::Command],
            ) -> crysirror_core::Result<()> {
                Ok(())
            }
            fn submit_audio(&mut self, _: ClientId, request: AudioRequest) -> crysirror_core::Result<()> {
                self.requests.push(request);
                Ok(())
            }
        }

        let src = b"@@top
\t\\v,256,15002500,0
\t\\pan,0,900000
\t\\s,900000
";
        let program = Arc::new(crate::program::Program::parse("startup.s", src).unwrap());
        let mut machine = Machine::new(
            BTreeMap::from([("startup.s".into(), program.clone())]),
            "startup.s",
        )
        .unwrap();
        let config = Config {
            script: "startup.s".into(),
            canvas: [800, 600],
            assets: BTreeMap::new(),
            parameters: Vec::new(),
            executable: None,
            loose_overrides: Vec::new(),
            pc_system_data_path: None,
        };
        let mut vm = QlieVm::new(ClientId(1), config).unwrap();
        vm.objects.insert(
            "s0".into(),
            Object {
                kind: "snd".into(),
                channel: 7,
                gain: 1.0,
                ..Default::default()
            },
        );
        machine.object_types.insert("s0".into(), "snd".into());
        machine.frame.selection = vec!["s0".into()];
        machine.scope = "s0".into();
        let mut host = AudioCaptureHost::default();
        assert!(vm.object_method(&mut host, &mut machine, &program.code[0]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[1]).unwrap());
        assert!(vm.object_method(&mut host, &mut machine, &program.code[2]).unwrap());

        assert!(matches!(
            host.requests.as_slice(),
            [
                AudioRequest::SetGain {
                    channel: 7,
                    fade_ms: 600_000.0,
                    ..
                },
                AudioRequest::SetPan {
                    channel: 7,
                    fade_ms: 600_000.0,
                    ..
                },
                AudioRequest::Stop {
                    channel: 7,
                    fade_ms: 600_000.0,
                }
            ]
        ));
    }
}
