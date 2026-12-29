// SPDX-License-Identifier: MPL-2.0
//! Standalone player bootstrap. Build assets select scripts, assemblies and the first scene.
#[path = "player_camera.rs"]
mod camera;
#[path = "player_legacy12.rs"]
pub(crate) mod legacy12;
#[path = "player_legacy3.rs"]
pub(crate) mod legacy3;
#[path = "player_legacy5.rs"]
pub(crate) mod legacy5;
pub use legacy3::{probe_historical_standalone, probe_unity3_standalone, probe_unity3_win32};
use camera::DisplayClears;
use crate::{
    SerializedFile, class_id, classes,
    managed_runtime::load_player_domain,
    player_bindings::{self, FrameTime, PlayerClock, PlayerIdentity},
    player_init::{self, Callback},
    player_scene::{SceneScripts, StartupScene},
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_dotnet::clr::{MethodHandle, ResourceLimits, Runtime, RuntimeConfig, SharedRuntime};
use crysirror_il2cpp::LoadedModule;
use crysirror_tasks::{Cancellation, Task, TaskPool};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::Arc};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Backend {
    Mono,
    Il2cpp,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    data_dir: String,
    backend: Backend,
    #[serde(default)]
    canvas: Option<[u32; 2]>,
}

struct Prepared {
    native: Option<crate::native::session::Setup>,
    display: DisplayClears,
    canvas: [u32; 2],
    domain: SharedRuntime,
    identity: PlayerIdentity,
    scene: StartupScene,
    build_scenes: Vec<String>,
    callbacks: Vec<Callback>,
}

enum Boot {
    Mono(Prepared),
    #[cfg(feature = "il2cpp-guest")]
    Il2cppGuest {
        prepared: crate::player_il2cpp::PreparedGuest,
        display: DisplayClears,
    },
    Il2cpp {
        module: LoadedModule,
        scene: StartupScene,
        callbacks: Vec<Callback>,
        build_scenes: Vec<String>,
        identity: PlayerIdentity,
        canvas: [u32; 2],
    },
}

fn filename(name: &str) -> String {
    if name.ends_with(".dll") {
        name.to_owned()
    } else {
        format!("{name}.dll")
    }
}

pub(crate) fn original_main_data_engine(vm: &Runtime, version: &str) -> Option<usize> {
    legacy3::original_main_data_engine(vm, version)
        .or_else(|| legacy5::original_engine(vm, version))
        .or_else(|| vm.assemblies().find_map(|(id,a)| (legacy12::version(a)==Some(version)).then_some(id)))
}

fn prepare(config: Config, storage: Arc<dyn ClientStorage>, cancel: Cancellation) -> Result<Boot> {
    let data_path = |name: &str| -> Result<VfsPath> {
        let relative = VfsPath::new(Mount::Asset, name)?;
        Ok(VfsPath::new(
            Mount::Asset,
            &format!("{}/{}", config.data_dir, relative.relative()),
        )?)
    };
    let open = |path: &VfsPath| {
        cancel.check()?;
        storage
            .open_asset(path)
            .with_context(|| format!("open {}", path.relative()))
    };
    let read = |path: &VfsPath, limit| {
        crysirror_resource::io::read_all_checked(open(path)?.as_ref(), limit, &|| cancel.check())
    };
    let serialized = |name: &str| {
        SerializedFile::open(open(&data_path(name)?)?)
            .with_context(|| format!("Unity asset {name}"))
    };
    if matches!(config.backend, Backend::Mono)
        && let Some(prepared) = legacy3::prepare(&config, storage.clone(), &cancel)?
    {
        return Ok(Boot::Mono(prepared));
    }
    let managers = serialized("globalgamemanagers")?;
    let build = managers
        .objects
        .iter()
        .find(|i| i.class_id == class_id::BUILD_SETTINGS)
        .context("Unity BuildSettings missing")?;
    let build_scenes = classes::build_levels(&managers.bytes(build)?)
        .context("read Unity BuildSettings scene list")?;
    let scene_name = build_scenes
        .first()
        .context("empty Unity build scene list")?;
    let level = serialized("level0")?;
    ensure!(
        level.unity_version == managers.unity_version,
        "Unity build and scene versions differ"
    );
    let scene =
        StartupScene::read(&level, serialized).with_context(|| format!("load {scene_name}"))?;
    let mut callbacks = player_init::load(&managers, || {
        read(&data_path("RuntimeInitializeOnLoads.json")?, 4 << 20)
    })
    .context("read Unity initialization callbacks")?;
    let shipped: BTreeSet<_> = player_init::assembly_names(&managers, || {
        read(&data_path("ScriptingAssemblies.json")?, 4 << 20)
    })
    .context("read Unity scripting assemblies")?
    .into_iter()
    .collect();
    // Generated lists can retain editor callbacks from assemblies stripped from the player.
    callbacks.retain(|c| shipped.contains(&filename(&c.assembly)));
    let identity = PlayerIdentity::from_app_info(
        &managers.unity_version,
        &read(&data_path("app.info")?, 16 << 10)?,
    )?;
    let canvas = match config.canvas {
        Some(canvas) => canvas,
        None => crate::player_settings::screen_size(&managers)?.unwrap_or([1280, 720]),
    };
    if matches!(config.backend, Backend::Il2cpp) {
        let image = read(&VfsPath::new(Mount::Asset, "GameAssembly.dll")?, 512 << 20)?;
        #[cfg(feature = "il2cpp-guest")]
        if crysirror_guest_x64::Machine::supports_image(&image) {
            let mut tree_log = Vec::new();
            let started = std::time::Instant::now();
            let mut samples = Vec::new();
            let registry = crate::native::trees::discover(
                &*storage,
                &config.data_dir,
                &|| Ok(cancel.check()?),
                &mut tree_log,
                Some(&mut samples),
            )?;
            tree_log.push(format!(
                "type tree discovery took {:.1} s",
                started.elapsed().as_secs_f32()
            ));
            for line in &tree_log {
                eprintln!("unity: {line}");
            }
            let display = DisplayClears::read(&level, &scene, &registry, canvas)?;
            let application = crate::player_settings::ApplicationInfo::read(
                &managers,
                &registry,
                &identity.product_name,
                &identity.company_name,
            );
            let setup = crate::native::session::Setup {
                host_font: None,
                script_aliases: Default::default(),
                catalog: Default::default(),
                storage,
                data_dir: config.data_dir.clone(),
                registry,
                build_scenes: build_scenes.clone(),
                unity_version: managers.unity_version.clone(),
                identity: application,
                canvas,
                log: tree_log,
            };
            return Ok(Boot::Il2cppGuest {
                prepared: crate::player_il2cpp::PreparedGuest {
                    setup,
                    identity,
                    scene,
                    build_scenes,
                    callbacks,
                    image,
                    samples,
                    platform: managers.platform,
                },
                display,
            });
        }
        let metadata = read(
            &data_path("il2cpp_data/Metadata/global-metadata.dat")?,
            256 << 20,
        )?;
        let mut module = LoadedModule::load(metadata, image)?;
        if identity.unity_version=="2021.3.33f1"
            && std::env::var_os("CRYSIRROR_V29_PLAYERLOOP_BRINGUP").is_some_and(|v| v=="1")
        {
            let player=read(&VfsPath::new(Mount::Asset,"UnityPlayer.dll")?,64 << 20)?;
            module.bind_original_player_loop_v29(&player)?;
            module.bind_original_v29_data_directory(&config.data_dir)?;
        }

        if crate::graphics_settings::supports(&managers) {
            let pipeline = crate::graphics_settings::active(&managers, serialized)?;
            module.set_render_pipeline(pipeline)?;
        }
        return Ok(Boot::Il2cpp {
            module,
            scene,
            callbacks,
            build_scenes,
            identity,
            canvas,
        });
    }
    let mut tree_log = Vec::new();
    let started = std::time::Instant::now();
    let registry = crate::native::trees::build(&*storage, &config.data_dir, &|| Ok(cancel.check()?), &mut tree_log)?;
    tree_log.push(format!("type tree discovery took {:.1} s", started.elapsed().as_secs_f32()));
    for line in &tree_log {
        eprintln!("unity: {line}");
    }
    let display = DisplayClears::read(&level, &scene, &registry, canvas)?;
    let resources = crate::player_resources::prepare(&managers, serialized)?;
    let mut roots: BTreeSet<_> = callbacks
        .iter()
        .map(|c| filename(&c.assembly))
        .chain(scene.behaviours.iter().map(|b| filename(&b.assembly)))
        .chain(
            resources
                .assemblies()
                .map(filename)
                .filter(|name| shipped.contains(name)),
        )
        .collect();
    // MonoManager lists scripts. Framework DLLs also supply the guest's
    // method bodies and the defining assemblies of serialized type names.
    for framework in ["mscorlib.dll", "System.Core.dll"].into_iter().chain(crate::managed_runtime::MANAGED_FACADES.iter().copied()) {
        if storage.exists(&data_path(&format!("Managed/{framework}"))?) {
            roots.insert(framework.to_owned());
        }
    }
    // The host drives Canvas lifecycle even when the first guest assembly has
    // no CIL reference to the UI module. Include it when the player shipped it.
    const UI_MODULE: &str = "UnityEngine.UIModule.dll";
    if shipped.contains(UI_MODULE) {
        roots.insert(UI_MODULE.to_owned());
    }
    // Projects whose scripts all sit in assembly definitions ship no
    // Assembly-CSharp; any script assembly can start the domain.
    let script = ["Assembly-CSharp.dll", "UnityEngine.CoreModule.dll"]
        .into_iter()
        .find(|name| shipped.contains(*name))
        .unwrap_or("UnityEngine.dll");
    let mut limits = ResourceLimits::default();
    limits.max_loaded_assemblies = Some(1024);
    limits.max_metadata_bytes = Some(512 << 20);
    // Payload byte admission walks the whole heap per store; the player
    // bounds object and array counts instead (see docs/MEMORY_MANAGEMENT.md).
    limits.heap.max_live_payload_bytes = None;
    limits.heap.max_object_payload_bytes = None;
    limits.max_native_buffer_bytes = Some(128 << 20);
    limits.max_native_allocation_bytes = Some(64 << 20);
    // Thumbnail loaders can keep a stopped Thread on every row. Bound the
    // managed handles separately from the workers holding native stacks.
    limits.max_guest_threads = Some(4096);
    limits.max_running_guest_threads = Some(32);
    limits.max_queued_pool_work = Some(256);
    limits.heap.max_array_elements = Some(16 << 20);
    let (mut vm, _) = load_player_domain(
        &data_path("Managed")?,
        script,
        &roots.into_iter().collect::<Vec<_>>(),
        RuntimeConfig {
            // Cumulative over the session: finite (guest threads require it), not a frame budget.
            max_steps: Some(1 << 62),
            ..Default::default()
        },
        limits,
        open,
    )?;
    // Core-library types the runtime does not implement run from the
    // player's own mscorlib IL.
    let corlib = vm.assemblies().find(|(_, a)| a.name == "mscorlib").map(|(id, _)| id);
    if let Some(corlib) = corlib {
        vm.select_core_library_types(corlib, crate::native::CORLIB_IL_TYPES)?;
    }
    // The game domain has a scoped storage provider and no network adapters.
    vm.set_game_network_interfaces(Vec::new())?;
    player_bindings::install_platform(&mut vm, managers.platform);
    crate::player_objects::install_legacy_constructor(&mut vm, &managers.unity_version)?;
    crate::player_objects::install_early_2017_constructor(
        &mut vm, &managers.unity_version, managers.platform,
    )?;
    crate::player_prefs::install(&mut vm, storage.clone(), &identity.company_name, &identity.product_name)?;
    let catalog = crate::player_paths::install(&mut vm, &config.data_dir, storage.clone());
    drop(resources);
    let application = crate::player_settings::ApplicationInfo::read(&managers, &registry, &identity.product_name, &identity.company_name);
    let native = crate::native::session::Setup {
        host_font: None,
        script_aliases: Default::default(),
        catalog,
        storage,
        data_dir: config.data_dir.clone(),
        registry,
        build_scenes: build_scenes.clone(),
        unity_version: managers.unity_version.clone(),
        identity: application,
        canvas,
        log: tree_log,
    };
    Ok(Boot::Mono(Prepared {
        native: Some(native),
        display,
        canvas,
        domain: vm.into_shared(),
        identity,
        scene,
        build_scenes,
        callbacks,
    }))
}

fn full_type(c: &Callback) -> String {
    if c.namespace.is_empty() {
        c.class.clone()
    } else {
        format!("{}.{}", c.namespace, c.class)
    }
}

fn initialize(vm: &mut Runtime, c: &Callback) -> Result<()> {
    let name = c.assembly.strip_suffix(".dll").unwrap_or(&c.assembly);
    let ty_name = full_type(c).replace('/', "+");
    let id = vm
        .assemblies()
        .find(|(_, a)| a.name == name)
        .map(|(id, _)| id)
        .with_context(|| format!("no such assembly {name}"))?;
    let ty = vm.find_type(id, &ty_name)?;
    let assembly = vm.assembly(id)?;
    let mut matches = assembly
        .type_def(ty.token)?
        .methods
        .iter()
        .map(|&token| assembly.method(token))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|m| {
            m.name == c.method
                && !m.signature.has_this
                && m.signature.params.is_empty()
                && m.signature.generic_arity == 0
                && m.signature.return_type.is_void()
        });
    let method = matches
        .next()
        .context("initializer must be static void with zero arguments")?;
    ensure!(matches.next().is_none(), "ambiguous Unity initializer");
    vm.invoke(MethodHandle::new(id, method.token), &[])?;
    Ok(())
}

struct Live {
    session: Option<crate::native::session::Session>,
    display: DisplayClears,
    native_module: Option<LoadedModule>,
    #[cfg(feature = "il2cpp-guest")]
    il2cpp_guest: Option<crate::player_il2cpp::GuestLive>,
    domain: SharedRuntime,
    scene_name: String,
    receiver_count: usize,
    startup_callbacks: usize,
    clock: PlayerClock,
    scripts: SceneScripts,
    graph: Option<std::sync::Arc<crate::player_objects::SceneGraph>>,
    started: u64,
    previous: u64,
    frame: i32,
}
impl Live {
    #[cfg(test)]
    fn start(boot: Boot, now: u64) -> Result<Self> {
        Self::start_with_services(boot, now, None)
    }

    fn start_with_services(boot: Boot, now: u64, services: Option<Arc<dyn LegacyServices>>) -> Result<Self> {
        #[cfg(feature = "il2cpp-guest")]
        if let Boot::Il2cppGuest { prepared, display } = boot {
            let scene_name = prepared.build_scenes[0].clone();
            let receiver_count = prepared.scene.behaviours.len();
            let startup_callbacks = prepared.callbacks.len();
            let (session, domain, guest) =
                crate::player_il2cpp::GuestLive::start(prepared, now, services)?;
            return Ok(Self {
                session: Some(session),
                display,
                native_module: None,
                il2cpp_guest: Some(guest),
                domain,
                scene_name,
                receiver_count,
                startup_callbacks,
                clock: PlayerClock::default(),
                scripts: SceneScripts::empty(),
                graph: None,
                started: now,
                previous: now,
                frame: 0,
            });
        }
        let (p, aot_callbacks, native_module) = match boot {
            Boot::Mono(p) => (p, 0, None),
            #[cfg(feature = "il2cpp-guest")]
            Boot::Il2cppGuest { .. } => unreachable!(),
            Boot::Il2cpp {
                module: mut domain,
                scene,
                callbacks,
                build_scenes,
                identity,
                canvas,
            } => {
                let exact = identity.unity_version == "2021.3.33f1"
                    && std::env::var_os("CRYSIRROR_V29_PLAYERLOOP_BRINGUP").is_some_and(|v| v == "1");
                let run = |domain: &mut LoadedModule, c: &Callback| -> Result<bool> {
                    if exact && !domain.original_v29_manifest_has_image(&c.assembly)? {
                        #[cfg(test)]
                        eprintln!("IL2CPP native loader has no image for phase {} {}!{}::{}",
                            c.phase, c.assembly, full_type(c), c.method);
                        return Ok(false);
                    }
                    domain.initialize(&c.assembly, &c.namespace, &c.class, &c.method)
                        .with_context(|| format!(
                            "IL2CPP startup phase {} {}!{}::{}",
                            c.phase, c.assembly, full_type(c), c.method
                        ))?;
                    #[cfg(test)]
                    if exact {
                        eprintln!("IL2CPP returned phase {} {}!{}::{}",
                            c.phase, c.assembly, full_type(c), c.method);
                    }
                    Ok(true)
                };
                if exact {
                    domain.initialize_original_v29_boot_thread()?;
                }
                let mut returned = 0;
                for c in callbacks.iter().filter(|c| c.phase != 0) {
                    returned += usize::from(run(&mut domain, c)?);
                }
                if let Some(behaviour) = scene.behaviours.first() {
                    bail!(
                        "IL2CPP scene {}: instance construction for {}!{} is unsupported",
                        build_scenes[0],
                        behaviour.assembly,
                        behaviour.class_name
                    );
                }
                for c in callbacks.iter().filter(|c| c.phase == 0) {
                    returned += usize::from(run(&mut domain, c)?);
                }
                (
                    Prepared {
                        native: None,
                        display: DisplayClears::default(),
                        domain: domain.shared_runtime(),
                        identity,
                        canvas,
                        scene,
                        build_scenes,
                        callbacks: vec![],
                    },
                    returned,
                    Some(domain),
                )
            }
        };
        let mut vm = p.domain.lock()?;
        let scene_name = p.build_scenes[0].clone();
        if let Some(setup) = p.native {
            let historical_main_data = original_main_data_engine(&vm, &setup.unity_version).is_some();
            crate::burst::install(&mut vm);
            crate::scene_utility::install(&mut vm, p.build_scenes);
            let session = crate::native::session::Session::start_with_services(&mut vm, setup, &p.callbacks, now, services)?;
            let receiver_count = if historical_main_data {
                session
                    .engine
                    .world()?
                    .objects
                    .values()
                    .filter(|obj| matches!(obj.kind, crate::native::world::Kind::Script(_)))
                    .count()
            } else {
                p.scene.behaviours.len()
            };
            drop(vm);
            return Ok(Self {
                session: Some(session),
                display: p.display,
                native_module,
                #[cfg(feature = "il2cpp-guest")]
                il2cpp_guest: None,
                domain: p.domain,
                scene_name,
                receiver_count,
                startup_callbacks: p.callbacks.len(),
                clock: PlayerClock::default(),
                scripts: SceneScripts::empty(),
                graph: None,
                started: now,
                previous: now,
                frame: 0,
            });
        }
        player_bindings::install_screen(&mut vm, p.canvas)?;
        crate::burst::install(&mut vm);
        crate::scene_utility::install(&mut vm, p.build_scenes);
        let clock = player_bindings::install(&mut vm, p.identity);
        clock.publish(frame_time(0, 0, 0))?;
        let run = |vm: &mut Runtime, c: &Callback| {
            initialize(vm, c).with_context(|| {
                format!(
                    "Unity startup phase {} {}!{}::{}",
                    c.phase,
                    c.assembly,
                    full_type(c),
                    c.method
                )
            })
        };
        let graph = crate::player_objects::install_early(&mut vm)?;
        for c in p.callbacks.iter().filter(|c| c.phase != 0) {
            run(&mut vm, c)?;
        }
        if let Some(graph) = &graph {
            graph.load_scene(&mut vm, &p.scene)?;
        }
        let mut scripts = SceneScripts::instantiate_with_graph(&mut vm, &p.scene, graph.as_deref())
            .with_context(|| scene_name.clone())?;
        scripts.awake_and_enable(&mut vm)?;
        for c in p.callbacks.iter().filter(|c| c.phase == 0) {
            run(&mut vm, c)?;
        }
        drop(vm);
        Ok(Self {
            session: None,
            display: p.display,
            native_module,
            #[cfg(feature = "il2cpp-guest")]
            il2cpp_guest: None,
            domain: p.domain,
            scene_name,
            receiver_count: p.scene.behaviours.len(),
            startup_callbacks: p.callbacks.len() + aot_callbacks,
            clock,
            scripts,
            graph,
            started: now,
            previous: now,
            frame: 0,
        })
    }
    fn update(&mut self, now: u64) -> Result<String> {
        self.frame = self.frame.wrapping_add(1);
        self.clock.publish(frame_time(
            self.frame,
            now.saturating_sub(self.started),
            now.saturating_sub(self.previous),
        ))?;
        self.previous = now;
        #[cfg(feature = "il2cpp-guest")]
        let _guest_guard = self.il2cpp_guest.as_ref().map(|g| g.enter());
        let mut vm = self.domain.lock()?;
        if let Some(session) = &mut self.session {
            session.update(&mut vm, now)?;
            #[cfg(feature = "il2cpp-guest")]
            if let Some(guest) = &self.il2cpp_guest {
                guest.frame(&mut vm)?;
            }
            let mut out = vm.take_output();
            for line in session.take_log() {
                out.push_str(&line);
                out.push('\n');
            }
            return Ok(out);
        }
        self.scripts.start_and_update(&mut vm)?;
        if let Some(graph) = &self.graph {
            graph.dynamic_update(&mut vm, &mut self.scripts)?;
        }
        Ok(vm.take_output())
    }
}
fn frame_time(frame_count: i32, elapsed_ms: u64, delta_ms: u64) -> FrameTime {
    let time = elapsed_ms as f64 / 1000.;
    let delta_time = delta_ms as f32 / 1000.;
    FrameTime {
        frame_count,
        time,
        delta_time,
        unscaled_time: time,
        unscaled_delta_time: delta_time,
        time_since_level_load: time,
        in_fixed_time_step: false,
    }
}

enum State {
    Dormant,
    Preparing(Task<Boot>),
    Prepared(Boot),
    Live(Live),
    Halted { frame: i32, requested_exit_code: i32 },
    Failed,
}
struct Player {
    services: Option<Arc<dyn LegacyServices>>,
    client: ClientId,
    config: Config,
    pool: TaskPool,
    state: State,
}
impl Player {
    fn tick(&mut self, host: &mut dyn HostServices, input: InputFrame) -> Result<VmYield> {
        match &mut self.state {
            State::Dormant => {
                let storage = host.storage(self.client)?;
                let config = self.config.clone();
                self.state =
                    State::Preparing(self.pool.spawn(move |c| prepare(config, storage, c))?);
            }
            State::Preparing(task) => {
                if let Some(prepared) = task.poll_owner()? {
                    self.state = State::Prepared(prepared);
                }
            }
            State::Prepared(_) | State::Live(_) => {
                let now = host.now_ms();
                if matches!(self.state, State::Prepared(_)) {
                    let State::Prepared(mut p) = std::mem::replace(&mut self.state, State::Failed)
                    else {
                        unreachable!()
                    };
                    if let Boot::Mono(prepared) = &mut p
                        && let Some(setup) = &mut prepared.native
                    {
                        setup.host_font = crate::native::bind::text::host_font(host, self.client);
                    }
                    #[cfg(feature = "il2cpp-guest")]
                    if let Boot::Il2cppGuest { prepared, .. } = &mut p {
                        prepared.setup.host_font =
                            crate::native::bind::text::host_font(host, self.client);
                    }
                    self.state = State::Live(Live::start_with_services(p, now, self.services.clone())?);
                }
                if let State::Live(live) = &mut self.state {
                    #[cfg(feature = "il2cpp-guest")]
                    let _guest_guard = live.il2cpp_guest.as_ref().map(|g| g.enter());
                    if let Some(session) = &mut live.session {
                        let size = crate::native::bind::core::screen_size(&session.engine);
                        session.engine.input()?.receive(input, size.y);
                        session.keyboard.poll(&session.engine, host, self.client)?;
                        session.sound.observe_transport(&session.engine, host, self.client)?;
                        let mut vm = live.domain.lock()?;
                        crate::native::bind::web::poll(&session.engine, &mut vm, &mut |request| host.begin_http(self.client, request), &self.pool)?;
                    }
                    let mut output = live.update(now)?;
                    if let Some(session) = &mut live.session {
                        let mut vm = live.domain.lock()?;
                        crate::native::bind::audio::clip_provider::feed_all(&session.engine, &mut vm)?;
                        crate::native::bind::dsp::mix(&session.engine, &mut vm)?;
                        session.sound.sync(&session.engine, host, self.client, &self.pool)?;
                        let batches = session.present(&mut vm, host, self.client)?;
                        drop(vm);
                        for batch in batches {
                            // The native session presents its own camera clears.
                            live.display.batch = None;
                            if std::env::var_os("CRYSIRROR_BATCH_TRACE").is_some() {
                                let head: String = String::from_utf8_lossy(&batch[..batch.len().min(0)]).into();
                                let v: serde_json::Value = serde_json::from_slice(&batch).unwrap_or_default();
                                let mut parts = Vec::new();
                                if let Some(o) = v.as_object() {
                                    for (k, x) in o {
                                        let n = serde_json::to_vec(x).map_or(0, |b| b.len());
                                        let kinds: std::collections::BTreeMap<String, usize> = x.as_array().map(|a| a.iter().filter_map(|i| i.as_object().and_then(|m| m.keys().next().cloned()).or_else(|| i.get("op").and_then(|t| t.as_str()).map(str::to_owned))).fold(std::collections::BTreeMap::<String, usize>::new(), |mut m, k| { *m.entry(k).or_default() += 1; m })).unwrap_or_default();
                                        parts.push(format!("{k}={n}B {kinds:?}"));
                                    }
                                }
                                eprintln!("batch {} bytes {head}{}", batch.len(), parts.join(" | "));
                            }
                            host.submit_engine(self.client, 1, &batch)?;
                        }
                    }
                    if let Some(batch) = &live.display.batch {
                        host.submit_engine(self.client, 1, batch)?;
                        live.display.batch = None;
                    }
                    let exit = if let Some(session) = &mut live.session
                        && session.quit_pending()?
                    {
                        let mut vm = live.domain.lock()?;
                        let exit = session.finish_quit(&mut vm)?;
                        output.push_str(&vm.take_output());
                        for line in session.take_log() {
                            output.push_str(&line);
                            output.push('\n');
                        }
                        drop(vm);
                        if exit.is_some() {
                            session.sound.sync(&session.engine, host, self.client, &self.pool)?;
                        }
                        exit
                    } else {
                        None
                    };
                    for line in output.lines() {
                        host.append_log(self.client, line)?;
                    }
                    if let Some(requested_exit_code) = exit {
                        let frame = live.frame;
                        self.state = State::Halted { frame, requested_exit_code };
                        return Ok(VmYield::Halted);
                    }
                }
            }
            State::Halted { .. } => return Ok(VmYield::Halted),
            State::Failed => bail!("Unity player startup failed"),
        }
        Ok(VmYield::BudgetExhausted)
    }
}
impl VmAdapter for Player {
    fn engine_id(&self) -> &'static str {
        "unity"
    }
    fn diagnostics(&self) -> Vec<u8> {
        if let State::Halted { frame, requested_exit_code } = self.state {
            return serde_json::to_vec(&serde_json::json!({
                "frame": frame,
                "requested_exit_code": requested_exit_code,
            })).unwrap_or_default();
        }
        let State::Live(live) = &self.state else {
            return Vec::new();
        };
        #[cfg(feature = "il2cpp-guest")]
        let guest_diag = live.il2cpp_guest.as_ref().map(|g| g.diagnostics());
        #[cfg(not(feature = "il2cpp-guest"))]
        let guest_diag: Option<serde_json::Value> = None;
        serde_json::to_vec(&serde_json::json!({
            "scene": live.scene_name, "scripts": live.receiver_count,
            "startup_callbacks": live.startup_callbacks, "frame": live.frame,
            "camera_solid_clears": live.display.count, "camera_skyboxes_pending": live.display.skyboxes,
            "compiled_native_methods": live.native_module.as_ref().map(LoadedModule::compiled_count),
            "il2cpp_guest": guest_diag,
        }))
        .unwrap_or_default()
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    fn preparation_pending(&self) -> bool {
        matches!(self.state, State::Dormant | State::Preparing(_))
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        _: u32,
    ) -> crysirror_core::Result<VmYield> {
        self.tick(host, input).map_err(|e| Error::Io(format!("{e:#}")))
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Unity player snapshots"))
    }
    fn restore(&mut self, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Unity player snapshots"))
    }
}
/// Optional trusted integration with the original standalone publisher
/// services. Supply a fresh capability for each authorized client. Never
/// source registration data from game files or script-controlled settings.
pub trait LegacyServices: Send + Sync + std::fmt::Debug {
    /// Check a Unity 2.0 curve-editing credential with its original authority.
    /// None means that no verifier is available. Never log or persist the key.
    fn verify_curve_key(&self, _key: &str) -> Option<bool> {
        None
    }
    /// Verify the complete original cache request including the signature,
    /// origin and expiration against trusted publisher policy. The four-argument
    /// ABI has no expiration. Only a verified request may receive a byte quota.
    /// Implementations must never use a guest-supplied trust root.
    fn verify_cache_request(
        &self,
        _name: &str,
        _domain: &str,
        _bytes: i64,
        _expiration: Option<i32>,
        _signature: &str,
    ) -> Option<bool> {
        None
    }

    /// Read the publisher's Panther status. This is opaque to the player.
    fn panther_status(&self) -> Result<bool>;
    /// Name reported by the original publisher service for this client.
    fn license_name(&self) -> Result<String>;
    /// Submit an interactive registration request. Success means accepted
    /// by the registration UI, not that a license has been issued.
    fn request_registration(&self) -> Result<()>;
    /// The update channel's $VERSION value, or None while unavailable.
    fn gooball_version(&self) -> Result<Option<String>>;
    /// Hand the original title's fixed update page to the host's URL policy.
    fn request_update_page(&self, url: &str) -> Result<()>;
}

type LegacyProvider = dyn Fn(ClientId) -> Option<Arc<dyn LegacyServices>> + Send + Sync;
struct Factory(Option<Arc<LegacyProvider>>);
impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        let config: Config = serde_json::from_value(spec.config.clone())?;
        ensure!(
            spec.program.is_empty(),
            "Unity player requires native build assets"
        );
        ensure!(
            VfsPath::new(Mount::Asset, &config.data_dir)?.relative() == config.data_dir,
            "invalid Unity player data directory"
        );
        Ok(Box::new(Player {
            services: self.0.as_ref().and_then(|provide| provide(client)),
            client,
            config,
            pool: TaskPool::new("unity-boot", 1, 1)?,
            state: State::Dormant,
        }))
    }
}
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register("unity", Arc::new(Factory(None)))
}

/// Register the player with a client-scoped legacy publisher service.
/// Normal registration never launches external applications or supplies
/// registration state when this service is unavailable.
pub fn register_with_legacy_services(
    registry: &mut crysirror_runtime::AdapterRegistry,
    provide: impl Fn(ClientId) -> Option<Arc<dyn LegacyServices>> + Send + Sync + 'static,
) -> Result<()> {
    registry.register("unity", Arc::new(Factory(Some(Arc::new(provide)))))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "player_pcm_smoke.rs"]
mod player_pcm_smoke;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    #[ignore = "UNITY_MONO_DATA must point to the 2017.4 EC installation; UNITY_QA_STATE is isolated storage"]
    fn installed_ec_configuration_script_layouts_consume_original_objects() -> Result<()> {
        let (live, _) = super::installed_profiles::boot("ec-config-layout")?;
        let engine = &live.session.as_ref().context("Mono session")?.engine;
        ensure!(engine.unity_version == "2017.4.24f1", "requires EC's original settings scene");
        let mut files = engine.files()?;
        let file = files.player_file("level10")?;
        let mut failures = Vec::new();
        let mut checked = 0;
        let mut saw_group = false;
        for object in files.files[file].file.objects.iter().filter(|o| o.class_id == 114) {
            let src = crate::native::assets::Source { file, path_id: object.path_id };
            match files.decode(src) {
                Ok(fields) => {
                    if object.path_id == 1173 {
                        saw_group = true;
                        let padding = fields.fields("m_Padding").context("layout padding")?;
                        for side in ["m_Left", "m_Right", "m_Top", "m_Bottom"] {
                            ensure!(padding.int(side) == Some(0));
                        }
                        ensure!(fields.float("m_Spacing") == Some(17.));
                        ensure!(fields.bool("m_ChildControlHeight") == Some(true));
                    }
                    checked += 1;
                }
                Err(err) => failures.push(format!("{err:#}")),
            }
        }
        ensure!(failures.is_empty(), "{} layout errors: {}", failures.len(), failures.join("\n"));
        ensure!(saw_group, "missing original HorizontalLayoutGroup fixture");
        eprintln!("decoded {checked} original MonoBehaviour objects in EC settings");
        Ok(())
    }

    #[test]
    #[ignore = "requires original SAMABAKE_ROOT and isolated UNITY_QA_STATE; reports the first full IL2CPP startup error"]
    fn installed_samabake_il2cpp_bootstrap_through_three_updates() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("SAMABAKE_ROOT").context("SAMABAKE_ROOT")?);
        installed_il2cpp_bootstrap(root, "SamabakeScramble_Data")
    }

    #[test]
    #[ignore = "requires original ROOM_GIRL_ROOT and isolated UNITY_QA_STATE"]
    fn installed_room_girl_il2cpp_bootstrap_through_three_updates() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        installed_il2cpp_bootstrap(root, "RoomGirl_Data")
    }

    fn installed_il2cpp_bootstrap(root: PathBuf, data: &str) -> Result<()> {
        let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &scratch)?;
        let client = ClientId(1);
        vfs.register(client, "unity", data)?;
        let config = Config {
            data_dir: data.to_owned(),
            backend: Backend::Il2cpp,
            canvas: None,
        };
        let boot = prepare(config, vfs.storage(client)?, Cancellation::default())?;
        let (identity, build_scenes, callbacks, scene) = match &boot {
            Boot::Il2cpp { identity, build_scenes, callbacks, scene, .. } => {
                (identity, build_scenes, callbacks, scene)
            }
            #[cfg(feature = "il2cpp-guest")]
            Boot::Il2cppGuest { prepared, .. } => (
                &prepared.identity,
                &prepared.build_scenes,
                &prepared.callbacks,
                &prepared.scene,
            ),
            _ => bail!("expected IL2CPP boot"),
        };
        eprintln!("Original first scene: {}; callbacks: {}; Unity: {}", build_scenes[0], callbacks.len(), identity.unity_version);
        eprintln!("Original Init scene has {} GameObjects, {} script components ({} enabled)",
            scene.game_objects.len(),scene.behaviours.len(),scene.behaviours.iter().filter(|s|s.enabled).count());
        for component in &scene.behaviours {
            eprintln!("Original authored component {}!{} (#{} on #{}), {} serialized field bytes",
                component.assembly,component.class_name,component.id,component.game_object,component.fields.len());
        }
        let mut live = Live::start(boot, 0)?;
        for now in [0, 16, 32] {
            eprintln!("{}", live.update(now)?);
        }
        assert_eq!(live.frame, 3);
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_LEGACY5_STARTUP_FIXTURE and an isolated UNITY_QA_STATE directory"]
    fn original_legacy5_format15_executes_startup_callbacks() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("UNITY_LEGACY5_STARTUP_FIXTURE")
            .context("UNITY_LEGACY5_STARTUP_FIXTURE")?);
        let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &scratch)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "format15-startup")?;
        let boot = prepare(
            Config { data_dir: "CrySirrorLifecycleSmoke_Data".into(), backend: Backend::Mono, canvas: None },
            vfs.storage(client)?,
            Cancellation::default(),
        )?;
        let mut live = Live::start(boot, 0)?;
        let mut output = String::new();
        for now in [0, 16, 32] {
            output.push_str(&live.update(now)?);
        }
        let observed: Vec<_> = output.lines().filter_map(|line| line.split_once("CRYS5START:")
            .map(|(_, marker)| marker)).collect();
        assert_eq!(observed, ["before", "awake", "enable", "after", "start", "update"], "{output}");
        assert_eq!(live.frame, 3);
        assert_eq!(live.receiver_count, 1);
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_MONO_DATA to a Mono player's Data directory and UNITY_QA_STATE to a scratch directory"]
    fn installed_mono_bootstrap_through_three_updates() -> Result<()> {
        let data = PathBuf::from(std::env::var_os("UNITY_MONO_DATA").context("UNITY_MONO_DATA")?);
        let scratch = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
        let mut vfs =
            crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &scratch)?;
        let client = ClientId(1);
        vfs.register(client, "unity", "bootstrap")?;
        let config = Config {
            data_dir: data
                .file_name()
                .and_then(|n| n.to_str())
                .context("data directory name")?
                .to_owned(),
            backend: Backend::Mono,
            canvas: None,
        };
        let boot = prepare(config, vfs.storage(client)?, Cancellation::default())?;
        let mut live = Live::start(boot, 0)?;
        let mut output = String::new();
        for now in [0, 16, 32] {
            output.push_str(&live.update(now)?);
        }
        assert_eq!(live.frame, 3);
        println!("{}\n{}", live.scene_name, output);
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/scenes/installed.rs"]
mod installed_addressables_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/physics/installed.rs"]
mod installed_physics_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/animation/installed.rs"]
mod installed_animator_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/web/installed.rs"]
mod installed_web_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/mesh/installed.rs"]
mod installed_mesh_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/scenes/streamed_installed.rs"]
mod installed_streamed_scene_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/installed_profiles.rs"]
mod installed_profiles;

#[cfg(test)]
#[path = "native/bind/graphics/installed.rs"]
mod installed_graphics_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "native/bind/runtime_api_installed.rs"]
mod installed_runtime_api_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "player_lifecycle_smoke.rs"]
mod lifecycle_smoke_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "player_scene_activation.rs"]
mod scene_activation_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "player_quit_smoke.rs"]
mod quit_smoke_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "player_canvas_group_smoke.rs"]
mod canvas_group_smoke_tests;
#[cfg(test)]
#[path = "player_canvas_renderer_smoke.rs"]
mod canvas_renderer_smoke_tests;
#[cfg(test)]
#[path = "player_canvas_sort_smoke.rs"]
mod canvas_sort_smoke_tests;
