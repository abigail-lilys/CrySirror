// SPDX-License-Identifier: MPL-2.0
//! Runs an IL2CPP standalone player by executing its own `GameAssembly.dll`
//! inside `crysirror-guest-x64` (Cranelift JIT) and connecting its managed
//! runtime bidirectionally to CrySirror's Unity native engine (`Session`).
use crate::{
    native::session::{Session, Setup},
    player::LegacyServices,
    player_bindings::{self, PlayerIdentity},
    player_init::Callback,
    player_scene::StartupScene,
};
use anyhow::{Result, anyhow};
use crysirror_dotnet::clr::{ResourceLimits, Runtime, RuntimeConfig, SharedRuntime};
use crysirror_guest_x64::{Machine, Out, Stop, il2cpp::Il2Cpp};
use std::{rc::Rc, sync::Arc};

mod burst;
mod engine_calls;
use crate::player_paths::guest_files;
mod metadata;
mod player_loop;
#[cfg(test)]
mod installed;
#[cfg(test)]
mod tests;

pub(crate) use engine_calls::{ActiveGuard, refresh_culling, yoga, run_registered_loop, expire_guest_temp, guest_memory, guest_object_id, guest_buffer_serial, invoke_value_action, restored_fields, publish_restore, restore_targets};
use engine_calls::GuestBridge;
use player_loop::PlayerLoop;

/// Worker-prepared, `Send` state for booting an IL2CPP player on the guest x64 JIT.
pub(crate) struct PreparedGuest {
    pub(crate) setup: Setup,
    pub(crate) identity: PlayerIdentity,
    pub(crate) scene: StartupScene,
    pub(crate) build_scenes: Vec<String>,
    pub(crate) callbacks: Vec<Callback>,
    pub(crate) image: Vec<u8>,
    pub(crate) samples: Vec<crate::native::trees::ScriptSample>,
    pub(crate) platform: i32,
}

/// Live IL2CPP guest bridge held by `Live` alongside Unity's `Session`.
pub(crate) struct GuestLive {
    bridge: Rc<GuestBridge>,
    connected_calls: usize,
    unbound_calls: usize,
    unconverted_calls: usize,
}

impl GuestLive {
    /// Boots `GameAssembly.dll` in `crysirror-guest-x64`, reflects its types
    /// into metadata-only CLR assemblies, connects every bound Unity engine
    /// call, and starts the full Unity `Session` (startup callbacks + first scene).
    pub(crate) fn start(
        mut prepared: PreparedGuest,
        now: u64,
        services: Option<Arc<dyn LegacyServices>>,
    ) -> Result<(Session, SharedRuntime, Self)> {
        let guest_err = |e: Stop| anyhow!("GameAssembly.dll: {e}");
        let jit = !cfg!(target_os = "ios") && std::env::var_os("CRYSIRROR_NO_JIT").is_none();
        let mut machine = Machine::for_image(
            Box::new(guest_files::Assets::new(
                prepared.setup.storage.clone(),
                &prepared.setup.data_dir,
            )),
            jit,
            &prepared.image,
        )
        .map_err(guest_err)?;
        machine
            .load(&prepared.image, "GameAssembly.dll")
            .map_err(guest_err)?;
        let guest = Arc::new(
            Il2Cpp::start(&mut machine, &prepared.setup.data_dir).map_err(guest_err)?,
        );

        let mut limits = ResourceLimits::default();
        limits.max_loaded_assemblies = Some(1024);
        limits.max_metadata_bytes = Some(512 << 20);
        limits.heap.max_live_payload_bytes = None;
        limits.heap.max_object_payload_bytes = None;
        limits.max_native_buffer_bytes = Some(128 << 20);
        limits.max_native_allocation_bytes = Some(64 << 20);
        limits.max_guest_threads = Some(4096);
        limits.max_running_guest_threads = Some(32);
        limits.max_queued_pool_work = Some(256);
        limits.heap.max_array_elements = Some(16 << 20);

        let mut vm = Runtime::with_game_config(RuntimeConfig {
            max_steps: Some(1 << 62),
            ..Default::default()
        });
        vm.set_resource_limits(limits)?;

        let metadata = metadata::populate(&mut machine, &guest, &mut vm).map_err(guest_err)?;
        eprintln!(
            "unity il2cpp-guest: reflected {} assemblies, {} types, {} methods from GameAssembly.dll (jit={jit})",
            metadata.assembly_count, metadata.type_count, metadata.method_count
        );

        crate::managed_gen::guest::derive(
            &mut prepared.setup, &prepared.samples, &guest, &mut machine,
        )?;
        player_bindings::install_platform(&mut vm, prepared.platform);
        crate::player_prefs::install(
            &mut vm,
            prepared.setup.storage.clone(),
            &prepared.identity.company_name,
            &prepared.identity.product_name,
        )?;
        prepared.setup.catalog = crate::player_paths::install(
            &mut vm,
            &prepared.setup.data_dir,
            prepared.setup.storage.clone(),
        );
        crate::burst::install(&mut vm);
        crate::scene_utility::install(&mut vm, prepared.build_scenes.clone());

        // Filter out callbacks stripped from the IL2CPP build so Session startup
        // only invokes methods that exist in the reflected metadata.
        let active_callbacks: Vec<Callback> = prepared
            .callbacks
            .iter()
            .filter(|c| has_callback(&vm, c))
            .cloned()
            .collect();

        let data_dir = prepared.setup.data_dir.clone();
        let unity_version = prepared.identity.unity_version.clone();
        let image = prepared.image;

        let mut machine_opt = Some(machine);
        let mut metadata_opt = Some(metadata);
        let mut built: Option<(Rc<GuestBridge>, engine_calls::Coverage)> =
            None;

        let session = Session::start_with_hook(
            &mut vm,
            prepared.setup,
            &active_callbacks,
            now,
            services,
            |engine, vm| {
                let machine = machine_opt
                    .take()
                    .ok_or_else(|| anyhow!("IL2CPP guest machine already consumed"))?;
                let metadata = metadata_opt
                    .take()
                    .ok_or_else(|| anyhow!("IL2CPP metadata already consumed"))?;
                let (bridge, coverage) = GuestBridge::new(
                    machine,
                    guest.clone(),
                    engine.clone(),
                    metadata,
                    vm,
                    &image,
                )
                .map_err(guest_err)?;
                eprintln!(
                    "unity il2cpp-guest: connected {} engine calls ({} unbound, {} unconverted)",
                    coverage.connected,
                    coverage.unbound.len(),
                    coverage.unconverted.len()
                );
                install_host_overrides(&bridge, &data_dir, &unity_version).map_err(guest_err)?;
                burst::install(&bridge).map_err(guest_err)?;
                GuestBridge::install_clr_fallback(vm);
                let guard = ActiveGuard::enter(&bridge);
                if std::env::var_os("CRYSIRROR_IL2CPP_ICALL_REPORT").is_some() {
                    for (kind, signatures) in [
                        ("owner-not-found", &coverage.no_owner),
                        ("signature-not-found", &coverage.no_signature),
                        ("unbound", &coverage.unbound),
                        ("unconverted", &coverage.unconverted),
                    ] {
                        for signature in signatures {
                            eprintln!("unity il2cpp-icall {kind} {signature}");
                            if bridge.has_direct_handler(signature) {
                                eprintln!("unity il2cpp-direct {kind} {signature}");
                            }
                        }
                    }
                }
                built = Some((bridge, coverage));
                Ok(guard)
            },
        )?;

        let (bridge, coverage) =
            built.ok_or_else(|| anyhow!("IL2CPP guest hook did not initialize"))?;
        Ok((
            session,
            vm.into_shared(),
            Self {
                bridge,
                connected_calls: coverage.connected,
                unbound_calls: coverage.unbound.len(),
                unconverted_calls: coverage.unconverted.len(),
            },
        ))
    }

    /// Activates this guest bridge on the current thread for CLR -> Guest callbacks.
    pub(crate) fn enter(&self) -> ActiveGuard {
        ActiveGuard::enter(&self.bridge)
    }

    /// Managed delegates now run at their declared position inside Session::update.
    pub(crate) fn frame(&self, vm: &mut Runtime) -> Result<()> {
        // Native guest calls allocate CLR proxies without executing CIL
        // backedges. Reclaim temporary arguments before pruning guest roots.
        vm.host_gc_safepoint()?;
        self.bridge.retire_managed(vm).map_err(|e| anyhow!("IL2CPP references: {e}"))
    }

    pub(crate) fn diagnostics(&self) -> serde_json::Value {
        serde_json::json!({
            "assemblies": self.bridge.metadata.assembly_count,
            "types": self.bridge.metadata.type_count,
            "methods": self.bridge.metadata.method_count,
            "connected_engine_calls": self.connected_calls,
            "unbound_engine_calls": self.unbound_calls,
            "unconverted_engine_calls": self.unconverted_calls,
        })
    }
}

fn has_callback(vm: &Runtime, c: &Callback) -> bool {
    let name = c.assembly.strip_suffix(".dll").unwrap_or(&c.assembly);
    let class = c.class.replace('/', "+");
    let ty_name = if c.namespace.is_empty() {
        class
    } else {
        format!("{}.{class}", c.namespace)
    };
    let Some((id, _)) = vm.assemblies().find(|(_, a)| a.name == name) else {
        return false;
    };
    let Ok(ty) = vm.find_type(id, &ty_name) else {
        return false;
    };
    let Ok(asm) = vm.assembly(id) else {
        return false;
    };
    let Ok(def) = asm.type_def(ty.token) else {
        return false;
    };
    def.methods.iter().any(|&t| {
        asm.method(t).is_ok_and(|m| {
            m.name == c.method && !m.signature.has_this && m.signature.params.is_empty()
        })
    })
}

/// Ensures logging and core path/version calls always have direct guest handlers.
fn install_host_overrides(bridge: &Rc<GuestBridge>, data: &str, version: &str) -> Result<(), Stop> {
    for (name, text) in [
        ("get_unityVersion", version.to_owned()),
        ("get_dataPath", format!("C:/game/{data}")),
        (
            "get_streamingAssetsPath",
            format!("C:/game/{data}/StreamingAssets"),
        ),
        ("get_persistentDataPath", "C:/game/UserData".to_owned()),
    ] {
        for suffix in ["", "()"] {
            let text = text.clone();
            bridge.register_custom(
                &format!("UnityEngine.Application::{name}{suffix}"),
                Rc::new(move |b| {
                    let mut m = b.machine.borrow_mut();
                    Ok(Out::Ret(b.guest.new_string(&mut m, &text)?))
                }),
            )?;
        }
    }
    for suffix in ["", "()"] {
        bridge.register_custom(
            &format!("UnityEngine.Debug::get_isDebugBuild{suffix}"),
            Rc::new(|_| Ok(Out::Ret(0))),
        )?;
    }
    for sig in [
        "UnityEngine.DebugLogHandler::Internal_Log",
        "UnityEngine.DebugLogHandler::Internal_Log(UnityEngine.LogType,UnityEngine.LogOption,System.String,UnityEngine.Object)",
        "UnityEngine.DebugLogHandler::Internal_Log(UnityEngine.LogType,System.String,UnityEngine.Object)",
    ] {
        let arg_index = if sig.contains("LogOption") { 2 } else { 1 };
        bridge.register_custom(
            sig,
            Rc::new(move |b| {
                let text = {
                    let mut m = b.machine.borrow_mut();
                    let ptr = m.arg(arg_index)?;
                    if ptr != 0 {
                        Some(b.guest.string(&mut m, ptr)?)
                    } else {
                        None
                    }
                };
                if let Some(msg) = text {
                    b.engine.warn(msg);
                }
                Ok(Out::Ret(0))
            }),
        )?;
    }
    Ok(())
}
