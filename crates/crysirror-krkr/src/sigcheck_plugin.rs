// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! sigcheck.dll facade (wamsoft/sigcheck
//! 69dd8b0c main.cpp): `Window.checkSignature(file, publickey, info)`,
//! `cancelCheckSignature(handler)` and `stopCheckSignature(handler)`.
//!
//! Each check hashes on an engine worker with the shared
//! `crysirror_resource::signature` RSA-PSS/SHA-256 verifier (salt length 32,
//! as the native's `rsa_verify_hash(..., HASH_SIZE, ...)`). Results arrive as
//! `onCheckSignatureProgress(handler, info, percent)` and
//! `onCheckSignatureDone(handler, info, result, errormsg)` on the window
//! with the native codes -2 error, -1 cancelled, 0 mismatch, 1 verified.
//!
//! The native reads through its storage stream on its own thread; here the
//! file and its signature are read through krkr storage when the check starts
//! (storage is whole-file) and handed to the worker. A KiriKiri executable
//! is recognised by the same 16-byte-aligned marks: the hash then skips the
//! `OPT_EMBED_AREA_` area up to an attached XP3 and the signature is read
//! 20 bytes after `RELEASE_SIG____`; any other file uses `<file>.sig`.
use crate::natives::{Rt, methods, this_of};
use crysirror_resource::signature::{RsaPssSha256Verifier, decode_base64_relaxed};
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

const ERROR: i64 = -2;
const CANCELED: i64 = -1;
const SIGN_MARK: &str = "-- SIGNATURE - SHA256/PSS/RSA --";
/// `sizeof(buf_asc) - 1` for the native's 10240-byte signature buffer.
const SIGNATURE_READ: usize = 10240 * 3 / 2 + 1;
const OPT_EMBED_AREA: &[u8] = b"XOPT_EMBED_AREA_";
const RELEASE_SIG: &[u8] = b"XRELEASE_SIG____";
const XP3_MARK: &[u8] = b"XP3\x0d\x0a\x20\x0a\x1a\x8b\x67\x01";

struct Shared {
    canceled: AtomicBool,
    /// Progress percentages not yet delivered, in posting order.
    progress: Mutex<Vec<i64>>,
}

struct Checker {
    info: Variant,
    shared: Arc<Shared>,
    task: Task<(i64, Option<String>)>,
}

#[derive(Default)]
pub(crate) struct State {
    pool: Option<TaskPool>,
    /// Window -> handler slots (the native `checkers` vector).
    windows: BTreeMap<usize, Vec<Option<Checker>>>,
}

impl State {
    pub(crate) fn gc_roots(&self, out: &mut Vec<ObjectHandle>) {
        for (window, slots) in &self.windows {
            if slots.iter().any(Option::is_some) {
                out.push(ObjectHandle(*window));
            }
            for checker in slots.iter().flatten() {
                match &checker.info {
                    Variant::Object(h) => out.push(*h),
                    Variant::Closure(c) => out.extend(std::iter::once(c.object).chain(c.this_obj)),
                    _ => {}
                }
            }
        }
    }
    /// A destroyed window stops its checks without events (`~WindowSigCheck`).
    pub(crate) fn invalidate(&mut self, handle: usize) {
        if let Some(slots) = self.windows.remove(&handle) {
            for checker in slots.into_iter().flatten() {
                checker.shared.canceled.store(true, Ordering::Release);
                checker.task.cancel();
            }
        }
    }
}

/// First 16-byte-aligned offset holding `mark`, or 0 (the native's
/// `CheckKrkrExecutable`, which cannot tell "absent" from offset 0).
fn mark_offset(data: &[u8], mark: &[u8]) -> usize {
    (0..data.len())
        .step_by(16)
        .find(|&i| data[i] == b'X' && data.get(i + 1..i + mark.len()) == Some(&mark[1..]))
        .unwrap_or(0)
}

/// Text read as the native does: at most `SIGNATURE_READ` bytes, cut at NUL.
fn c_string(bytes: &[u8]) -> &[u8] {
    let bytes = &bytes[..bytes.len().min(SIGNATURE_READ)];
    &bytes[..bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len())]
}

struct Job {
    key: Vec<u8>,
    signature: Vec<u8>,
    data: Vec<u8>,
    /// Hashed byte ranges in file order.
    ranges: Vec<(usize, usize)>,
}

/// The `CheckSignature` steps that need storage, in native order.
fn prepare(rt: &mut Rt, file: &str, key: &str) -> std::result::Result<Job, String> {
    if file.is_empty() {
        return Err("Specify target file".into());
    }
    if key.is_empty() {
        return Err("Specify public key".into());
    }
    // TVPGetPlacedPath(name) == "".
    let missing = |rt: &mut Rt, name: &str| match crate::media::exists(rt, name) {
        Some(found) => !found.unwrap_or(false),
        None => !rt.host().storage().is_ok_and(|s| s.resolve(name).is_some() || s.save_exists(name)),
    };
    if missing(rt, file) {
        return Err(format!("not exist:{file}"));
    }
    let data = rt.read_storage_binary(file, "").map_err(|_| format!("can't open file:{file}"))?;
    let size = data.len();
    let ignore_start = mark_offset(&data, OPT_EMBED_AREA);
    let sign_offset = mark_offset(&data, RELEASE_SIG);
    let xp3_offset = mark_offset(&data, XP3_MARK);
    let (ranges, signature) = if ignore_start != 0 && sign_offset != 0 {
        // The first loop stops at the 4096-byte read that crosses the
        // ignored area; the tail is hashed only when that read did not end
        // exactly at the area's end.
        let ignore_end = if xp3_offset != 0 { xp3_offset } else { size };
        let position = if ignore_start >= size { size } else { (ignore_start / 4096 + 1) * 4096 }.min(size);
        let mut ranges = vec![(0, ignore_start.min(size))];
        if position != ignore_end {
            ranges.push((ignore_end.min(size), size));
        }
        let at = (sign_offset + 16 + 4).min(size);
        (ranges, c_string(&data[at..]).to_vec())
    } else {
        // Key parsing precedes the signature read in the native.
        parse_key(key)?;
        let name = format!("{file}.sig");
        if missing(rt, &name) {
            return Err(format!("not exist:{name}"));
        }
        let blob = rt.read_storage_binary(&name, "").map_err(|_| "can't open signature file".to_string())?;
        (vec![(0, size)], c_string(&blob).to_vec())
    };
    Ok(Job { key: key.as_bytes().to_vec(), signature, data, ranges })
}

fn parse_key(key: &str) -> std::result::Result<Vec<u8>, String> {
    // The native start marker has four trailing dashes; the fifth is skipped
    // by the relaxed Base64 decoder.
    const START: &str = "-----BEGIN PUBLIC KEY----";
    const END: &str = "-----END PUBLIC KEY-----";
    let start = key.find(START).ok_or_else(|| format!("Cannot find \")\"{START}\" in the key string"))?;
    let end = key.find(END).ok_or_else(|| format!("Cannot find \")\"{END}\" in the key string"))?;
    let body = key.get(start + START.len()..end).unwrap_or("");
    decode_base64_relaxed(body.as_bytes()).ok_or_else(|| "Invalid input packet.".to_string())
}

fn run(job: Job, shared: &Shared) -> (i64, Option<String>) {
    let key = match std::str::from_utf8(&job.key).map_err(|_| "Invalid input packet.".to_string()).and_then(parse_key) {
        Ok(key) => key,
        Err(e) => return (ERROR, Some(e)),
    };
    let blob = job.signature;
    if !blob.starts_with(SIGN_MARK.as_bytes()) {
        return (ERROR, Some("Invalid signature file format".into()));
    }
    let Some(signature) = decode_base64_relaxed(&blob[SIGN_MARK.len()..]) else {
        return (ERROR, Some("Invalid input packet.".into()));
    };
    let post = |p: i64| shared.progress.lock().unwrap().push(p);
    post(0);
    let size = job.data.len().max(1) as u64;
    let segments: Vec<&[u8]> = job.ranges.iter().map(|&(a, b)| &job.data[a..b]).collect();
    // The verifier is checked after hashing, as `rsa_import` runs last.
    let probe = RsaPssSha256Verifier::from_spki_or_pkcs1_der(&key);
    let mut points = 0;
    let mut hash = |verifier: &RsaPssSha256Verifier| {
        verifier.verify_segments(&segments, &signature, |index, done| {
            if shared.canceled.load(Ordering::Acquire) {
                return false;
            }
            let offset = job.ranges[index].0 as u64 + done;
            let now = (offset * 100 / size) as i64;
            if now > points {
                points = now;
                post(now);
            }
            true
        })
    };
    let verified = match &probe {
        Ok(verifier) => {
            if signature.len() != verifier.signature_len() {
                // Hash first (progress and cancellation as the native), then
                // report the length error `rsa_verify_hash` returns.
                if hash(verifier).is_none() {
                    return (CANCELED, None);
                }
                return (ERROR, Some("Invalid input packet.".into()));
            }
            match hash(verifier) {
                Some(ok) => ok,
                None => return (CANCELED, None),
            }
        }
        Err(_) => {
            if shared.canceled.load(Ordering::Acquire) {
                return (CANCELED, None);
            }
            return (ERROR, Some("Invalid input packet.".into()));
        }
    };
    if shared.canceled.load(Ordering::Acquire) {
        return (CANCELED, None);
    }
    if points < 100 {
        post(100);
    }
    (i64::from(verified), None)
}

fn check_signature(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    const M: &str = "Window.checkSignature";
    if a.len() < 3 {
        return Err(TjsError::bad_param_count());
    }
    let window = this_of(rt, t, M)?;
    let file = a[0].to_tjs_string()?;
    let key = a[1].to_tjs_string()?;
    let info = a[2].clone();
    let job = prepare(rt, &file, &key);
    let shared = Arc::new(Shared { canceled: AtomicBool::new(false), progress: Mutex::new(Vec::new()) });
    let worker = shared.clone();
    let state = &mut rt.host_mut().sigcheck;
    if state.pool.is_none() {
        state.pool = Some(TaskPool::new("krkr.sigcheck", 1, 16).map_err(|e| TjsError::runtime(format!("{M}: {e}")))?);
    }
    let task = state.pool.as_ref().unwrap()
        .spawn(move |_| Ok(match job { Ok(job) => run(job, &worker), Err(e) => (ERROR, Some(e)) }))
        .map_err(|e| TjsError::runtime(format!("{M}: {e}")))?;
    let slots = state.windows.entry(window.0).or_default();
    let handler = slots.iter().position(Option::is_none).unwrap_or(slots.len());
    if handler == slots.len() {
        slots.push(None);
    }
    slots[handler] = Some(Checker { info, shared, task });
    Ok(Variant::Integer(handler as i64))
}

fn slot(rt: &mut Rt, t: Option<ObjectHandle>, a: &[Variant], what: &str) -> Result<Option<(usize, usize)>> {
    let window = this_of(rt, t, what)?;
    let handler = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
    Ok(usize::try_from(handler).ok().filter(|&h| {
        rt.host().sigcheck.windows.get(&window.0).is_some_and(|s| s.get(h).is_some_and(Option::is_some))
    }).map(|h| (window.0, h)))
}

pub(crate) fn install(rt: &mut Rt) {
    let Some(class) = rt.global_member("Window").object_handle() else { return };
    methods(rt, class, &[
        ("checkSignature", check_signature),
        ("cancelCheckSignature", |rt, t, a| {
            if let Some((w, h)) = slot(rt, t, &a, "Window.cancelCheckSignature")? {
                let c = rt.host().sigcheck.windows[&w][h].as_ref().unwrap();
                c.shared.canceled.store(true, Ordering::Release);
            }
            Ok(Variant::Void)
        }),
        ("stopCheckSignature", |rt, t, a| {
            if let Some((w, h)) = slot(rt, t, &a, "Window.stopCheckSignature")? {
                let c = rt.host_mut().sigcheck.windows.get_mut(&w).unwrap()[h].take().unwrap();
                c.shared.canceled.store(true, Ordering::Release);
                c.task.cancel();
            }
            Ok(Variant::Void)
        }),
    ]);
}

/// Queue delivered progress and completion as window events.
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<()> {
    let mut events = Vec::new();
    for (&window, slots) in rt.host_mut().sigcheck.windows.iter_mut() {
        for (handler, slot) in slots.iter_mut().enumerate() {
            let Some(checker) = slot else { continue };
            let id = Variant::Integer(handler as i64);
            for percent in std::mem::take(&mut *checker.shared.progress.lock().unwrap()) {
                events.push((window, "onCheckSignatureProgress", vec![id.clone(), checker.info.clone(), Variant::Integer(percent)]));
            }
            let done = match checker.task.try_take() {
                Ok(None) => continue,
                Ok(Some(done)) => done,
                Err(e) => (ERROR, Some(e.to_string())),
            };
            let checker = slot.take().unwrap();
            let message = done.1.map_or(Variant::Void, |m| Variant::String(m.into()));
            events.push((window, "onCheckSignatureDone", vec![id, checker.info, Variant::Integer(done.0), message]));
        }
    }
    let queue = &mut rt.host_mut().http.events;
    queue.extend(events.into_iter().map(|(w, m, a)| (ObjectHandle(w), m, a)));
    Ok(())
}
