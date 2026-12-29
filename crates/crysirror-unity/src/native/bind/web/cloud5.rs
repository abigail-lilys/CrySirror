// SPDX-License-Identifier: MPL-2.0
//! Local Unity 5.1–3 CloudService. No implicit endpoints: all I/O goes to
//! the client's Save mount or through the player's scoped HTTP jobs.
//! 5.3.8f2 Win64 CloudServiceHandler 694850/693790, SessionEventManager
//! 695600/6957d0/695b60/6960e0, DataDispatcher 6961f0/696210/696230.
//! The handler and dispatcher are independent and a paused handler still
//! accepts events. No 5.4+ native service is inferred from this ABI.
use super::*;
use crysirror_core::path::Mount;
use crysirror_dotnet::clr::{Error, heap::RootedObject};
use std::collections::VecDeque;

const TY: &str = "UnityEngine.Cloud.Service.CloudService";
const LIMIT: usize = 8 << 20;

#[derive(Default)]
pub(super) struct Cloud {
    analytics: Option<i32>,
    services: HashMap<isize, Service>,
}
#[derive(Default)]
struct Service {
    owners: usize,
    folder: String,
    handler: Mode,
    dispatcher: Mode,
    session: String,
    timeout: i32,
    flush_at: f64,
    max_events: usize,
    max_bytes: usize,
    bytes: usize,
    records: VecDeque<String>,
    files: Vec<Download>,
    settings: Config,
    sending: Option<(usize, Box<dyn HttpRequestJob>)>,
    retry: usize,
    next: f64,
}
#[derive(Default)]
struct Config {
    url: String,
    headers: Vec<(String, String)>,
    session_key: String,
    events_key: String,
    batch: usize,
    timeouts: Vec<i32>,
}
struct Download {
    name: String,
    url: String,
    headers: Vec<(String, String)>,
    dest: VfsPath,
    callback: Option<(RootedObject, String)>,
    job: Option<Box<dyn HttpRequestJob>>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Stopped,
    Running,
    Paused,
}
impl Mode {
    fn pause(&mut self) -> bool {
        if *self != Self::Running {
            return false;
        }
        *self = Self::Paused;
        true
    }
    fn stop(&mut self) -> bool {
        if *self == Self::Stopped {
            return false;
        }
        *self = Self::Stopped;
        true
    }
}

fn null() -> Error {
    Error::Managed {
        type_name: "System.NullReferenceException".into(),
        message: "Cloud service reference is null".into(),
        stack_trace: vec![],
    }
}
fn required(vm: &Runtime, v: &Value) -> R<String> {
    if v.is_null() {
        return Err(null());
    }
    text(vm, v)
}
fn leaf(s: &str) -> bool {
    !s.is_empty() && !matches!(s, "." | "..") && !s.contains(['/', '\\', ':', '\0'])
}
fn headers(vm: &Runtime, v: &Value) -> R<Vec<(String, String)>> {
    if v.is_null() {
        return Ok(vec![]);
    }
    let list = vm.array_values(v)?;
    if list.len() % 2 != 0 || list.len() > 512 {
        return Err(host("invalid CloudService headers"));
    }
    list.chunks_exact(2)
        .map(|p| Ok((required(vm, &p[0])?, required(vm, &p[1])?)))
        .collect()
}
fn endpoint(s: &str) -> bool {
    Url::parse(s).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
    })
}
fn request(url: &str, h: &[(String, String)], method: HttpMethod, body: Vec<u8>) -> HttpRequest {
    HttpRequest {
        url: url.to_owned(),
        method,
        headers: h.to_vec(),
        body,
        response_limit: LIMIT as u32,
        timeout_ms: 60000,
    }
}
impl Service {
    fn file(&self, name: &str) -> Option<VfsPath> {
        if self.folder.is_empty() || !leaf(name) {
            return None;
        }
        VfsPath::new(Mount::Save, &format!("{}/{name}", self.folder)).ok()
    }
    fn enqueue(&mut self, data: String, flags: i32) -> bool {
        if self.handler == Mode::Stopped
            || self.records.len() >= self.max_events
            || data.len() > self.max_bytes.saturating_sub(self.bytes)
        {
            return false;
        }
        if flags & 3 != 0 {
            self.flush_at = 0.;
        }
        self.bytes += data.len();
        // In-flight groups cannot be reordered.
        if flags & 1 != 0 {
            self.records
                .insert(self.sending.as_ref().map_or(0, |x| x.0), data);
        } else {
            self.records.push_back(data);
        }
        true
    }
    fn dispatch(&mut self, now: f64, begin: &mut BeginHttp<'_>) -> R<()> {
        if self.dispatcher != Mode::Running || self.records.is_empty() || now < self.next {
            return Ok(());
        }
        let c = &self.settings;
        if self.sending.is_none() {
            if self.records.len() < c.batch && now < self.flush_at {
                return Ok(());
            }
            let count = self.records.len().min(c.batch);
            let mut group = serde_json::Map::new();
            group.insert(c.session_key.clone(), json_data(&self.session));
            group.insert(
                c.events_key.clone(),
                serde_json::Value::Array(
                    self.records
                        .iter()
                        .take(count)
                        .map(|v| json_data(v))
                        .collect(),
                ),
            );
            let body = serde_json::to_vec(&group).map_err(|err| host(err.to_string()))?;
            if body.len() > LIMIT {
                return Err(host("cloud event group too large"));
            }
            if let Ok(job) = begin(request(&c.url, &c.headers, HttpMethod::Post, body)) {
                self.sending = Some((count, job));
            }
        }
        let mut delivered = false;
        if let Some((count, job)) = &mut self.sending {
            match job.poll() {
                Ok(HttpRequestState::Pending) => return Ok(()),
                Ok(HttpRequestState::Ready(data)) if (200..300).contains(&data.status) => {
                    for item in self.records.drain(..*count) {
                        self.bytes -= item.len();
                    }
                    delivered = true;
                }
                _ => {}
            }
        }
        self.sending = None;
        if delivered {
            self.flush_at = now + f64::from(self.timeout);
            self.retry = 0;
            self.next = 0.;
        } else {
            let delay = c
                .timeouts
                .get(self.retry)
                .or_else(|| c.timeouts.last())
                .copied()
                .unwrap_or(1);
            self.retry = self.retry.saturating_add(1);
            self.next = now + f64::from(delay.max(1));
        }
        Ok(())
    }
}
fn json_data(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|_| serde_json::Value::String(s.into()))
}
pub(super) fn poll(e: &Engine, vm: &mut Runtime, begin: &mut BeginHttp<'_>) -> R<()> {
    let mut done = Vec::new();
    {
        let mut store = state(e)?;
        if store.cloud.services.is_empty() {
            return Ok(());
        }
        let now = e.clock()?.realtime;
        for s in store.cloud.services.values_mut() {
            s.dispatch(now, begin)?;
            let mut i = 0;
            while i < s.files.len() {
                let d = &mut s.files[i];
                if d.job.is_none() {
                    d.job = begin(request(&d.url, &d.headers, HttpMethod::Get, vec![])).ok();
                }
                let result = d.job.as_mut().and_then(|job| job.poll().ok());
                if matches!(result, Some(HttpRequestState::Pending)) {
                    i += 1;
                    continue;
                }
                let mut d = s.files.remove(i);
                let mut status = 0;
                let mut tag = String::new();
                let mut changed = false;
                if let Some(HttpRequestState::Ready(data)) = result {
                    status = i32::from(data.status);
                    tag = header(&data.headers, "ETag").unwrap_or_default().into();
                    let previous = header(&d.headers, "If-None-Match");
                    changed =
                        (200..300).contains(&status) && (tag.is_empty() || previous != Some(&tag));
                    if changed
                        && (data.body.len() > LIMIT
                            || e.storage.write_atomic(&d.dest, &data.body).is_err())
                    {
                        status = 0;
                        changed = false;
                    }
                }
                if let Some(callback) = d.callback.take() {
                    done.push((callback, d.name, tag, changed, status));
                }
            }
        }
    }
    // 693490 invokes (string, string, bool, int) on the managed object.
    // Release the web lock before a callback can enqueue another request.
    for ((root, name), file, tag, changed, status) in done {
        let receiver = Value::Object(root.object());
        let ty = vm.runtime_type(&receiver)?;
        let method = vm.find_method(ty.assembly, &vm.type_name(&ty)?, &name, 4)?;
        let args = [
            receiver,
            Value::Object(vm.string(&file)?),
            Value::Object(vm.string(&tag)?),
            Value::I32(changed.into()),
            Value::I32(status),
        ];
        vm.invoke(method, &args)?;
    }
    Ok(())
}

pub(super) fn supported(e: &Engine) -> bool {
    matches!(e.unity_version.as_str(), "5.1.5f1" | "5.2.5f1" | "5.3.8f2")
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let old = e.unity_version == "5.1.5f1";
    if !supported(e) {
        return;
    }
    if old {
        on(
            vm,
            e,
            TY,
            &["GetAnalyticsCloudService"],
            0,
            true,
            |e, vm, _| {
                let mut storage = state(e)?;
                let c = &mut storage.cloud;
                if let Some(id) = c.analytics {
                    return Ok(Some(e.world()?.wrapper(id)?));
                }
                let ty = e.managed_type(vm, TY)?;
                let wrapper = vm.new_object(&ty)?;
                let id = super::super::material::new_asset(
                    e,
                    vm,
                    wrapper,
                    0,
                    "Analytics",
                    Default::default(),
                )?;
                c.analytics = Some(id);
                c.services.entry(1).or_default().owners = 1;
                Ok(Some(Value::Object(wrapper)))
            },
        );
    } else {
        on(vm, e, TY, &["InternalCreate"], 1, false, |e, vm, a| {
            let object = a[0].as_object()?;
            let key = a[1].as_i32()? as isize;
            if key != 1 && !(key == 2 && e.unity_version.starts_with("5.3.")) {
                return Err(host("unknown CloudService type"));
            }
            let mut store = state(e)?;
            if vm.get_field(object, "m_Ptr")?.as_native_int()? != 0 {
                return Err(host("CloudService already bound"));
            }
            vm.set_field(object, "m_Ptr", Value::NativeInt(key))?;
            store.cloud.services.entry(key).or_default().owners += 1;
            Ok(None)
        });
        on(vm, e, TY, &["InternalDestroy"], 0, false, |e, vm, a| {
            let object = a[0].as_object()?;
            let key = vm.get_field(object, "m_Ptr")?.as_native_int()?;
            if key == 0 {
                return Ok(None);
            }
            let mut store = state(e)?;
            let s = store.cloud.services.get_mut(&key).ok_or_else(null)?;
            vm.set_field(object, "m_Ptr", Value::NativeInt(0))?;
            s.owners -= 1;
            if s.owners == 0 {
                store.cloud.services.remove(&key);
            }
            Ok(None)
        });
    }
    for (name, n) in [
        ("Initialize", 1),
        ("Close", 0),
        ("StartEventHandler", 3),
        ("PauseEventHandler", 1),
        ("StopEventHandler", 0),
        ("InternalStartEventDispatcher", 2),
        ("PauseEventDispatcher", 0),
        ("StopEventDispatcher", 0),
        ("ResetNetworkRetryIndex", 0),
        ("QueueEvent", 2),
        ("SaveFile", 2),
        ("RestoreFile", 1),
        ("get_serviceFolderName", 0),
        ("InternalSaveFileFromServer", 5),
    ] {
        if (name == "Close" && !old) || (name == "ResetNetworkRetryIndex" && old) {
            continue;
        }
        on(vm, e, TY, &[name], n, false, move |e, vm, a| {
            let key = if old {
                1
            } else {
                vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?
            };
            let mut store = state(e)?;
            if old && store.cloud.analytics != Some(e.world()?.id(&a[0])?) {
                return Err(null());
            }
            let s = store.cloud.services.get_mut(&key).ok_or_else(null)?;
            let result = match name {
                "Initialize" => {
                    let project = required(vm, &a[1])?;
                    if !s.folder.is_empty() || !leaf(&project) {
                        return Ok(boolean(false));
                    }
                    let suffix = if key == 1 {
                        "Analytics"
                    } else {
                        "EditorAnalytics"
                    };
                    s.folder = format!("Unity/{project}/{suffix}");
                    true
                }
                "Close" => {
                    let active = !s.folder.is_empty();
                    *s = Service {
                        owners: s.owners,
                        ..Default::default()
                    };
                    active
                }
                "get_serviceFolderName" => {
                    return if s.folder.is_empty() {
                        e.string(vm, "")
                    } else {
                        e.string(vm, &format!("C:/save/{}", s.folder))
                    };
                }
                "SaveFile" => {
                    let Some(p) = s.file(&required(vm, &a[1])?) else {
                        return Ok(boolean(false));
                    };
                    let data = required(vm, &a[2])?;
                    drop(store);
                    data.len() <= LIMIT && e.storage.write_atomic(&p, data.as_bytes()).is_ok()
                }
                "RestoreFile" => {
                    let Some(p) = s.file(&required(vm, &a[1])?) else {
                        return Ok(Some(Value::Null));
                    };
                    drop(store);
                    let Ok(data) = e.storage.read(&p) else {
                        return Ok(Some(Value::Null));
                    };
                    if data.len() > LIMIT {
                        return Err(host("cloud file too large"));
                    }
                    return e.string(vm, &String::from_utf8_lossy(&data));
                }
                "StartEventHandler" => {
                    if s.folder.is_empty() {
                        return Ok(boolean(false));
                    }
                    if s.handler != Mode::Running {
                        s.session = required(vm, &a[1])?;
                        s.max_events = a[2].as_i32()?.clamp(1, 65536) as usize;
                        s.max_bytes = LIMIT;
                        s.timeout = a[3].as_i32()?.max(0);
                        s.flush_at = e.clock()?.realtime + f64::from(s.timeout);
                        s.handler = Mode::Running;
                    }
                    true
                }
                "PauseEventHandler" => {
                    let paused = s.handler.pause();
                    if paused && a[1].as_i32()? != 0 {
                        s.flush_at = 0.;
                    }
                    paused
                }
                "StopEventHandler" => {
                    s.flush_at = 0.;
                    s.handler.stop()
                }
                "QueueEvent" => s.enqueue(required(vm, &a[1])?, a[2].as_i32()?),
                "InternalStartEventDispatcher" => {
                    if s.folder.is_empty() {
                        return Ok(boolean(false));
                    }
                    if s.dispatcher == Mode::Running {
                        return Ok(boolean(true));
                    }
                    let config = a[1].as_object()?;
                    let mut string = |name| -> R<String> {
                        let v = vm.get_field(config, name)?;
                        required(vm, &v)
                    };
                    let url = string("m_EventsEndPoint")?;
                    if !endpoint(&url) {
                        return Ok(boolean(false));
                    }
                    let session_key = string("m_SessionHeaderName")?;
                    let events_key = string("m_EventsHeaderName")?;
                    let batch = vm
                        .get_field(config, "m_MaxNumberOfEventInGroup")?
                        .as_i32()?
                        .max(1) as usize;
                    let v = vm.get_field(config, "m_NetworkFailureRetryTimeoutInSec")?;
                    let timeouts = if v.is_null() {
                        vec![]
                    } else {
                        vm.array_values(&v)?
                            .iter()
                            .map(Value::as_i32)
                            .collect::<R<Vec<_>>>()?
                    };
                    s.settings = Config {
                        url,
                        session_key,
                        events_key,
                        batch,
                        timeouts,
                        headers: headers(vm, &a[2])?,
                    };
                    s.dispatcher = Mode::Running;
                    true
                }
                "PauseEventDispatcher" => s.dispatcher.pause(),
                "StopEventDispatcher" => {
                    s.sending = None;
                    s.dispatcher.stop()
                }
                "ResetNetworkRetryIndex" => {
                    s.retry = 0;
                    s.next = 0.;
                    return Ok(None);
                }
                "InternalSaveFileFromServer" => {
                    let name = required(vm, &a[1])?;
                    let Some(dest) = s.file(&name) else {
                        return Ok(boolean(false));
                    };
                    let url = required(vm, &a[2])?;
                    if !endpoint(&url) || s.files.len() >= MAX_ACTIVE {
                        return Ok(boolean(false));
                    }
                    let callback = if a[4].is_null() || a[5].is_null() {
                        None
                    } else {
                        let method = required(vm, &a[5])?;
                        if method.is_empty() {
                            None
                        } else {
                            Some((vm.root(a[4].as_object()?)?, method))
                        }
                    };
                    s.files.push(Download {
                        name,
                        dest,
                        url,
                        headers: headers(vm, &a[3])?,
                        callback,
                        job: None,
                    });
                    true
                }
                _ => return Err(host("unknown cloud operation")),
            };
            Ok(boolean(result))
        });
    }
}
