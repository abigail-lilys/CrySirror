// SPDX-License-Identifier: MPL-2.0
//! ContentLoadModule, 2022.3.62f3, 2023.2.22f1 and 6000.0–7 Linux Mono.
//! Ordered dependencies are copied before the caller frees its NativeArray.
//! Each frame or blocking wait integrates objects cooperatively on the VM
//! thread. Never hold the service lock across managed callbacks.
use super::*;
use crate::native::{
    anyhow_err,
    assets::{Source, key},
    bind::{core::scene_value, scenes},
    lifecycle, loader,
    math::{bool_arg, f32_arg},
    world::Kind,
};
use std::{
    collections::{BTreeSet, HashMap},
    time::Instant,
};

pub(super) const OWNER: &str = "Unity.Loading.ContentLoadInterface";
pub(super) const FILE: &str = "Unity.Loading.ContentFile";
pub(super) const SCENE: &str = "Unity.Loading.ContentSceneFile";

#[derive(Clone)]
enum Phase {
    Pending,
    Integrating,
    Ready,
    Failed,
    Waiting,
    Queued(i32),
    Unloading(i32),
}
#[derive(Clone)]
struct Scene {
    name: String,
    additive: bool,
    auto: bool,
}
struct Entry {
    ns: i64,
    path: String,
    dependencies: Vec<i64>,
    file: Option<usize>,
    next: usize,
    phase: Phase,
    scene: Option<Scene>,
}

pub(super) struct Loading {
    entries: BTreeMap<i64, Entry>,
    unloaded: BTreeSet<i64>,
    priority: i32,
    budget_ms: f32,
}

impl Default for Loading {
    fn default() -> Self {
        Self {
            entries: Default::default(),
            unloaded: Default::default(),
            priority: 2,
            budget_ms: 10.0,
        }
    }
}

impl Loading {
    pub(super) fn in_use(&self, ns: i64) -> bool {
        self.entries.values().any(|v| v.ns == ns)
    }
    fn entry(&self, id: i64, scene: bool) -> R<&Entry> {
        self.entries
            .get(&id)
            .filter(|v| v.scene.is_some() == scene)
            .ok_or_else(|| invalid("Invalid content file handle"))
    }
}

fn dependencies(vm: &mut Runtime, ptr: &Value, n: &Value) -> R<Vec<i64>> {
    let count = usize::try_from(n.as_i32()?)
        .ok()
        .filter(|n| *n <= crate::MAX_OBJECTS)
        .ok_or_else(|| invalid("Invalid ContentFile dependency count"))?;
    if count == 0 {
        return Ok(Vec::new());
    }
    let address = ptr.as_native_int()? as usize;
    vm.check_owned_guest_range(address, count * 8)?;
    Ok(vm
        .read_native(address, count * 8)?
        .chunks_exact(8)
        .map(|b| i64::from_le_bytes(b.try_into().unwrap()))
        .collect())
}

fn request(abi: &Abi, e: &Engine, vm: &mut Runtime, a: &[Value], scene: bool) -> R<Option<Value>> {
    let ns = id(vm, &a[0])?;
    let path = abi.input(vm, &a[1])?;
    let (scene, i) = if scene {
        let mode = get_field(vm, &a[3], "m_LoadSceneMode")?.as_i32()?;
        if !matches!(mode, 0 | 1) || get_field(vm, &a[3], "m_LocalPhysicsMode")?.as_i32()? != 0 {
            return Err(Error::Unsupported(
                "Content scene requires Single/Additive and default physics".into(),
            ));
        }
        (
            Some(Scene {
                name: abi.input(vm, &a[2])?,
                additive: mode == 1,
                auto: bool_arg(&get_field(vm, &a[3], "m_AutoIntegrate")?)?,
            }),
            4,
        )
    } else {
        if bool_arg(&a[5])? {
            return Err(Error::Unsupported("Unsafe content loading ABI".into()));
        }
        (None, 2)
    };
    let dependencies = dependencies(vm, &a[i], &a[i + 1])?;
    jobs::wait(e, vm, &a[i + 2])?;
    let mut g = lock(e)?;
    let s = &mut g.content;
    s.namespace(ns)?;
    for &dep in &dependencies {
        if dep != 1 {
            s.loading.entry(dep, false)?;
        }
    }
    let id = s.allocate()?;
    put_fields(vm, a.last().unwrap(), &[("Id", Value::I64(id))])?;
    s.loading.entries.insert(
        id,
        Entry {
            ns,
            path,
            dependencies,
            file: None,
            next: 0,
            phase: Phase::Pending,
            scene,
        },
    );
    Ok(None)
}

fn open(e: &Engine, id: i64) -> R<usize> {
    let (path, deps) = {
        let g = lock(e)?;
        let q = &g.content.loading;
        let entry = &q.entries[&id];
        let deps = entry
            .dependencies
            .iter()
            .map(|d| {
                if *d == 1 {
                    Ok(None)
                } else {
                    let dep = q.entry(*d, false)?;
                    if !matches!(dep.phase, Phase::Ready) {
                        return Err(invalid("ContentFile dependency failed"));
                    }
                    Ok(Some(
                        dep.file.ok_or_else(|| host("Missing content source"))?,
                    ))
                }
            })
            .collect::<R<Vec<_>>>()?;
        (entry.path.clone(), deps)
    };
    let source = super::super::async_reads::open(e, &path)?;
    let file = crate::SerializedFile::open(source).map_err(anyhow_err)?;
    if file.format != 22 || file.platform != 24 {
        return Err(Error::Unsupported(
            "Expected Linux Mono SerializedFile format 22".into(),
        ));
    }
    if deps.len() != file.externals.len() {
        return Err(invalid(
            "Content dependency count does not match external references",
        ));
    }
    let mut streams = HashMap::new();
    for suffix in [".resS", ".resource"] {
        let name = format!("{path}{suffix}");
        if let Ok(stream) = super::super::async_reads::open(e, &name) {
            streams.insert(key(name.rsplit('/').next().unwrap()), stream);
        }
    }
    Ok(e.files()?.register_content(path, file, deps, streams))
}

// One unit of cooperative integration. Errors leave a failed but valid
// handle, and any partially materialized objects remain owned until unload.
fn step(e: &Engine, vm: &mut Runtime, id: i64) -> R<Phase> {
    let (file, next, scene) = {
        let g = lock(e)?;
        let v = &g.content.loading.entries[&id];
        (v.file, v.next, v.scene.clone())
    };
    let Some(file) = file else {
        let file = open(e, id)?;
        lock(e)?.content.loading.entries.get_mut(&id).unwrap().file = Some(file);
        return Ok(Phase::Pending);
    };
    if let Some(scene) = scene {
        return if scene.auto {
            Ok(Phase::Queued(scenes::queue_content_scene(
                e,
                &scene.name,
                file,
                scene.additive,
            )?))
        } else {
            Ok(Phase::Waiting)
        };
    }
    let Some(path_id) = e.files()?.files[file]
        .file
        .objects
        .get(next)
        .map(|o| o.path_id)
    else {
        return Ok(Phase::Ready);
    };
    let source = Source { file, path_id };
    loader::load(e, vm, source)?
        .ok_or_else(|| host(format!("Unresolved content object {path_id}")))?;
    lock(e)?.content.loading.entries.get_mut(&id).unwrap().next += 1;
    Ok(Phase::Pending)
}

fn advance(e: &Engine, vm: &mut Runtime, through: i64, limit_ms: f64) -> R<bool> {
    let start = Instant::now();
    loop {
        let id = {
            let mut guard = lock(e)?;
            let mut entries = guard.content.loading.entries.range_mut(..=through);
            let Some((&id, entry)) =
                entries.find(|(_, v)| matches!(v.phase, Phase::Pending | Phase::Integrating))
            else {
                return Ok(true);
            };
            if matches!(entry.phase, Phase::Integrating) {
                return Err(invalid("Reentrant content wait"));
            }
            if limit_ms > 0. && start.elapsed().as_secs_f64() * 1000. >= limit_ms {
                return Ok(false);
            }
            entry.phase = Phase::Integrating;
            id
        };
        let next = match step(e, vm, id) {
            Ok(phase) => phase,
            Err(err) => {
                e.warn(format!("Content load {id} failed: {err}"));
                Phase::Failed
            }
        };
        lock(e)?.content.loading.entries.get_mut(&id).unwrap().phase = next;
    }
}

pub(in crate::native::bind) fn integrate_content(e: &Engine, vm: &mut Runtime) -> R<()> {
    let (through, budget) = {
        let guard = lock(e)?;
        let s = &guard.content;
        if s.loading.entries.is_empty() {
            return Ok(());
        }
        (s.next, s.loading.budget_ms)
    };
    advance(e, vm, through, f64::from(budget))?;
    Ok(())
}

fn release(e: &Engine, vm: &mut Runtime, entry: Entry) -> R<()> {
    let Some(file) = entry.file else {
        return Ok(());
    };
    let mut ids = e
        .loaded
        .lock()
        .map_err(|_| host("loaded objects"))?
        .iter()
        .filter_map(|(src, &id)| (src.file == file).then_some(id))
        .collect::<Vec<_>>();
    // SceneManager destroys ordinary scene roots. Do not destroy objects
    // explicitly moved to another scene or DontDestroyOnLoad.
    let mut retained = false;
    ids.sort_unstable();
    for id in ids {
        let owned = {
            let w = e.world()?;
            let Some(obj) = w.objects.get(&id) else {
                continue;
            };
            match &obj.kind {
                Kind::Transform(_) => continue,
                Kind::GameObject(go) => go.scene == loader::ASSET_SCENE,
                Kind::Asset(_) => true,
                Kind::Script(s) if s.go.is_none() => true,
                _ => w
                    .owner(id)
                    .is_ok_and(|go| w.go(go).is_ok_and(|g| g.scene == loader::ASSET_SCENE)),
            }
        };
        if owned {
            lifecycle::destroy_now(e, vm, id)?;
        } else {
            retained = true;
        }
    }
    if !retained {
        e.loaded
            .lock()
            .map_err(|_| host("loaded objects"))?
            .retain(|src, _| src.file != file);
        e.files()?.release_content(file);
    }
    Ok(())
}

pub(in crate::native::bind) fn retire_content_scene(
    e: &Engine,
    vm: &mut Runtime,
    handle: i32,
) -> R<()> {
    let retired = {
        let mut g = lock(e)?;
        let map = &mut g.content.loading.entries;
        let found = map.iter().find_map(|(&id, v)| {
            matches!(v.phase,Phase::Queued(h)|Phase::Unloading(h) if h==handle).then_some(id)
        });
        found.and_then(|id| map.remove(&id))
    };
    if let Some(v) = retired {
        release(e, vm, v)?
    }
    Ok(())
}

fn unload(_: &Abi, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let key = id(vm, &a[0])?;
    let entry = {
        let mut g = lock(e)?;
        let q = &mut g.content.loading;
        if matches!(q.entry(key, false)?.phase, Phase::Integrating)
            || q.entries.values().any(|v| v.dependencies.contains(&key))
        {
            return Err(invalid("ContentFile is still in use"));
        }
        q.entries.remove(&key).unwrap()
    };
    release(e, vm, entry)?;
    // Only 2023.2 returns ContentFileUnloadHandle via an out parameter.
    // The other managed wrappers construct it from the original ContentFile.
    if let Some(out) = a.get(1) {
        let job = jobs::handle(e, vm, 0)?;
        put_fields(vm, out, &[("jobHandle", job)])?;
    } else {
        lock(e)?.content.loading.unloaded.insert(key);
    }
    Ok(None)
}

fn objects(abi: &Abi, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let file = {
        let g = lock(e)?;
        let entry = g.content.loading.entry(id(vm, &a[0])?, false)?;
        if !matches!(entry.phase, Phase::Ready) {
            return Err(invalid("ContentFile has not completed"));
        }
        entry.file.ok_or_else(|| host("Missing content file"))?
    };
    let loaded = e.loaded.lock().map_err(|_| host("loaded objects"))?;
    let lookup = |path_id| loaded.get(&Source { file, path_id }).copied();
    if let Some(v) = a.get(1) {
        let id = lookup(v.as_i64()?);
        let mut w = e.world()?;
        if abi.modern.is_some() {
            let ptr = match id.filter(|id| w.objects.contains_key(id)) {
                Some(id) => w.marshal_handle(vm, id)?,
                None => 0,
            };
            return Ok(Some(Value::NativeInt(ptr)));
        }
        return Ok(Some(w.wrapper_opt(id)));
    }
    let ty = e.managed_type(vm, "UnityEngine.Object")?;
    let files = e.files()?;
    let w = e.world()?;
    let values = files.files[file]
        .file
        .objects
        .iter()
        .map(|o| w.wrapper_opt(lookup(o.path_id)))
        .collect();
    Ok(Some(Value::Object(vm.new_array(ty, values)?)))
}

fn scene_action(e: &Engine, vm: &mut Runtime, a: &[Value], method: &str) -> R<Option<Value>> {
    let key = id(vm, &a[0])?;
    let mut g = lock(e)?;
    let q = &mut g.content.loading;
    let entry = q.entry(key, true)?;
    let (status, handle) = match entry.phase {
        Phase::Pending | Phase::Integrating => (0, 0),
        Phase::Waiting => (1, 0),
        Phase::Queued(h) | Phase::Unloading(h) => match e.world()?.scene(h) {
            Some(s) if s.loaded => (3, h),
            Some(_) => (2, h),
            None => (4, 0),
        },
        Phase::Failed => (4, 0),
        Phase::Ready => return Err(host("Content scene has file-only state")),
    };
    match method {
        "ContentSceneFile_GetScene_Injected" => {
            let scene = scene_value(e, vm, handle)?;
            put(vm, &a[1], scene)?;
        }
        "ContentSceneFile_GetStatus_Injected" => {
            // 6000.5 inserted NotLoaded = 0 before InProgress. All five
            // active states moved by one, unlike the ordinary file enum.
            return Ok(Some(Value::I32(status + i32::from(e.since(6000, 5)))));
        }
        "ContentSceneFile_IntegrateAtEndOfFrame_Injected" => {
            if status != 1 {
                return Err(invalid("Content scene is not waiting for integration"));
            }
            let params = entry.scene.as_ref().unwrap();
            let handle =
                scenes::queue_content_scene(e, &params.name, entry.file.unwrap(), params.additive)?;
            q.entries.get_mut(&key).unwrap().phase = Phase::Queued(handle);
        }
        "ContentSceneFile_UnloadAtEndOfFrame_Injected" => {
            if status == 4 || status == 1 {
                let v = q.entries.remove(&key).unwrap();
                drop(g);
                release(e, vm, v)?;
                return Ok(boolean(true));
            }
            if status != 3
                || matches!(entry.phase, Phase::Unloading(_))
                || !scenes::queue_content_unload(e, handle)?
            {
                return Ok(boolean(false));
            }
            q.entries.get_mut(&key).unwrap().phase = Phase::Unloading(handle);
            return Ok(boolean(true));
        }
        _ => return Err(host("unknown content scene query")),
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, mut abi: Abi) {
    // The object, array and span ABI stays modern from 2023.2 onwards.
    // Unity 6 retained that ABI but reverted unload and the integration
    // budget to ContentFile.Id and milliseconds respectively.
    let modern = abi.modern.is_some();
    let job_unload = e.unity_version == "2023.2.22f1";
    let expected = match e.unity_version.as_str() {
        "2022.3.62f3" => [
            0xeb, 0x99, 0x5d, 0x2b, 0x76, 0xd8, 0x7f, 0x49, 0x8a, 0xaa, 0x07, 0x4a, 0x95, 0x94,
            0x87, 0xd6,
        ],
        "2023.2.22f1" => [
            0xe7, 0x38, 0x93, 0x6d, 0x59, 0xd1, 0x5c, 0x4b, 0x83, 0xc9, 0x7d, 0x75, 0x8b, 0xba,
            0x91, 0x94,
        ],
        "6000.0.85f2" => [
            0x10, 0x7d, 0x54, 0x0c, 0xfc, 0xbd, 0x40, 0x47, 0xbd, 0xf7, 0x7d, 0x29, 0x36, 0x26,
            0xb1, 0xae,
        ],
        "6000.1.17f1" => [
            0xdc, 0xd5, 0xc1, 0x54, 0x9b, 0x02, 0xbd, 0x43, 0x96, 0xf1, 0xbf, 0x45, 0x26, 0x91,
            0xdf, 0xcc,
        ],
        "6000.2.15f1" => [
            0xc8, 0x42, 0x77, 0xa0, 0x50, 0xc3, 0xcc, 0x46, 0xbd, 0x8f, 0x59, 0x78, 0xdf, 0x90,
            0xfe, 0x96,
        ],
        "6000.3.30f1" => [
            0x5c, 0x57, 0x43, 0xa5, 0xa2, 0x06, 0x67, 0x42, 0xb8, 0xa9, 0xf5, 0x5a, 0xf6, 0x65,
            0xcb, 0xad,
        ],
        "6000.4.12f1" => [
            0x2a, 0x12, 0x6e, 0x84, 0x50, 0xf6, 0xb2, 0x42, 0xb9, 0xc4, 0x09, 0x07, 0xbb, 0xcc,
            0x99, 0xb4,
        ],
        "6000.5.11f1" => [
            0xe4, 0x7f, 0x4a, 0xf0, 0xa9, 0xe4, 0x14, 0x4b, 0x92, 0x7d, 0xf6, 0xfc, 0xc8, 0x71,
            0x09, 0xfd,
        ],
        "6000.6.12f1" => [
            0x8a, 0x60, 0x70, 0x26, 0xf1, 0xb8, 0xa8, 0x43, 0x9f, 0x8d, 0xd9, 0x97, 0x6b, 0xfc,
            0xa7, 0x3d,
        ],
        "6000.7.0f1" => [
            0xbf, 0x23, 0x22, 0xcb, 0x4e, 0x5c, 0xef, 0x4e, 0x9e, 0xad, 0x65, 0x5c, 0x56, 0xae,
            0x26, 0xb9,
        ],
        _ => return,
    };
    let Some(module) = vm.assemblies().find_map(|(i, m)| {
        (m.name == "UnityEngine.ContentLoadModule" && m.module_version_id == expected).then_some(i)
    }) else {
        return;
    };
    abi.module = module;
    if modern && !mono6::install_owned_handle_marshaller(vm, e) {
        return;
    }
    for scene in [false, true] {
        let (load, all, valid, wait, ty) = if scene {
            (
                "LoadSceneAsync_Injected",
                "GetSceneFiles_Injected",
                "ContentSceneFile_IsHandleValid_Injected",
                "ContentSceneFile_WaitForCompletion_Injected",
                SCENE,
            )
        } else {
            (
                "LoadContentFileAsync_Injected",
                "GetContentFiles_Injected",
                "ContentFile_IsHandleValid_Injected",
                "WaitForLoadCompletion_Injected",
                FILE,
            )
        };
        abi.bind(
            vm,
            e,
            OWNER,
            load,
            if scene { 8 } else { 7 },
            move |abi, e, vm, a| request(abi, e, vm, a, scene),
        );
        abi.bind(
            vm,
            e,
            OWNER,
            all,
            1 + usize::from(modern),
            move |abi, e, vm, a| {
                let ns = id(vm, &a[0])?;
                let keys = {
                    let g = lock(e)?;
                    g.content.namespace(ns)?;
                    g.content
                        .loading
                        .entries
                        .iter()
                        .filter_map(|(&k, v)| {
                            (v.ns == ns && v.scene.is_some() == scene).then_some(k)
                        })
                        .collect()
                };
                abi.handles(e, vm, a, ty, keys)
            },
        );
        abi.bind(vm, e, OWNER, valid, 1, move |_, e, vm, a| {
            Ok(boolean(
                lock(e)?
                    .content
                    .loading
                    .entry(id(vm, &a[0])?, scene)
                    .is_ok(),
            ))
        });
        abi.bind(vm, e, OWNER, wait, 2, move |_, e, vm, a| {
            let key = id(vm, &a[0])?;
            lock(e)?.content.loading.entry(key, scene)?;
            Ok(boolean(advance(e, vm, key, f64::from(a[1].as_i32()?))?))
        });
    }
    abi.bind(
        vm,
        e,
        OWNER,
        "ContentFile_GetLoadingStatus_Injected",
        1,
        |_, e, vm, a| {
            let g = lock(e)?;
            let v = g.content.loading.entry(id(vm, &a[0])?, false)?;
            Ok(Some(Value::I32(match v.phase {
                Phase::Ready => 1,
                Phase::Failed => 2,
                _ => 0,
            })))
        },
    );
    abi.bind(vm, e, OWNER, "ContentFile_GetObject_Injected", 2, objects);
    abi.bind(vm, e, OWNER, "ContentFile_GetObjects_Injected", 1, objects);
    abi.bind(
        vm,
        e,
        OWNER,
        "ContentFile_UnloadAsync_Injected",
        1 + usize::from(job_unload),
        unload,
    );
    for (name, n) in [
        ("ContentSceneFile_GetScene_Injected", 2),
        ("ContentSceneFile_GetStatus_Injected", 1),
        ("ContentSceneFile_IntegrateAtEndOfFrame_Injected", 1),
        ("ContentSceneFile_UnloadAtEndOfFrame_Injected", 1),
    ] {
        abi.bind(vm, e, OWNER, name, n, move |_, e, vm, a| {
            scene_action(e, vm, a, name)
        })
    }
    if job_unload {
        abi.bind(
            vm,
            e,
            OWNER,
            "WaitForJobCompletion_Injected",
            2,
            |_, e, vm, a| {
                let since = Instant::now();
                jobs::wait(e, vm, &a[0])?;
                let timeout = a[1].as_i32()?;
                Ok(boolean(
                    timeout <= 0 || since.elapsed().as_millis() < timeout as u128,
                ))
            },
        );
        abi.bind(vm, e, OWNER, "get_LoadingPriority", 0, |_, e, _, _| {
            Ok(Some(Value::I32(lock(e)?.content.loading.priority)))
        });
        abi.bind(vm, e, OWNER, "set_LoadingPriority", 1, |_, e, _, a| {
            let p = a[0].as_i32()?;
            // Reuse Unity's desktop background integration budgets.
            let ms = match p {
                0 => 2.,
                1 => 4.,
                2 => 10.,
                4 => 50.,
                _ => return Err(invalid("Unknown loading priority")),
            };
            let mut g = lock(e)?;
            g.content.loading.priority = p;
            g.content.loading.budget_ms = ms;
            Ok(None)
        });
    } else {
        for (method, n) in [
            ("WaitForUnloadCompletion_Injected", 2),
            ("ContentFile_IsUnloadComplete_Injected", 1),
        ] {
            abi.bind(vm, e, OWNER, method, n, |_, e, vm, a| {
                Ok(boolean(
                    lock(e)?.content.loading.unloaded.contains(&id(vm, &a[0])?),
                ))
            });
        }
        abi.bind(vm, e, OWNER, "get_IntegrationTimeMS", 0, |_, e, _, _| {
            Ok(Some(Value::F32(lock(e)?.content.loading.budget_ms)))
        });
        abi.bind(vm, e, OWNER, "set_IntegrationTimeMS", 1, |_, e, _, a| {
            let ms = f32_arg(&a[0])?;
            // SetIntegrationTimeMS validates non-positive values in IL.
            // 6000.7 Linux 0xf16f60 additionally gates the native store
            // with ucomiss / jbe: NaN leaves the old budget intact, +inf
            // requests unbounded integration. Keep the old ABI separate.
            if e.since(6000, 0) {
                if ms > 0. {
                    lock(e)?.content.loading.budget_ms = ms;
                }
            } else if !ms.is_finite() || ms <= 0. {
                return Err(invalid("Invalid integration time"));
            } else {
                lock(e)?.content.loading.budget_ms = ms;
            }
            Ok(None)
        });
    }
}
