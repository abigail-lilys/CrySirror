// SPDX-License-Identifier: MPL-2.0
//! Unity 2017.4.24f1's legacy networking value and configuration calls.
//! These have no dependency on modern UNet's separate transport. The local
//! peer (server state, view ownership, local RPC delivery, failed remote
//! attempts) is `peer`; no RakNet wire protocol is implemented.
use super::on;
use crate::native::{
    R, Shared, host, lock,
    math::{bool_arg, boolean, deref, f32_arg, put},
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
mod clock;
mod configuration;
pub(crate) mod peer;
mod view;
mod view_id_registry;

const VIEW_ID: &str = "UnityEngine.NetworkViewID";
const NETWORK: &str = "UnityEngine.Network";
#[cfg(test)]
const VERSION: &str = "2017.4.24f1";

struct Configuration {
    send_rate: f32,
    queue_running: bool,
    settings: configuration::Settings,
}

impl Default for Configuration {
    fn default() -> Self {
        // Original manager writes at RVAs 4FA75A (+0x34) and 4EE268 (+0x30).
        Self {
            send_rate: 15.0,
            queue_running: true,
            settings: configuration::Settings::default(),
        }
    }
}

fn view_id(vm: &Runtime, v: &Value) -> R<[i32; 3]> {
    let Value::Struct(v) = deref(vm, v)? else {
        return Err(host("expected NetworkViewID value"));
    };
    if vm.find_type(v.ty.assembly, VIEW_ID)? != v.ty {
        return Err(host("wrong type for NetworkViewID"));
    }
    // Do not use the float-valued vector layout helpers here: the players
    // compare all 32 bits, including IDs not exactly representable as floats.
    let mut fields = [None; 3];
    for (f, value) in &v.fields {
        let index = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
            "a" => 0,
            "b" => 1,
            "c" => 2,
            _ => continue,
        };
        fields[index] = Some(value.as_i32()?);
    }
    match fields {
        [Some(a), Some(b), Some(c)] => Ok([a, b, c]),
        _ => Err(host("NetworkViewID requires native fields a, b and c")),
    }
}

/// Deliver the legacy peer's queued network events (start of the frame).
pub(crate) fn frame(e: &crate::native::Engine, vm: &mut Runtime) -> R<()> {
    let state = e.legacy_peer.lock().ok().and_then(|s| s.clone());
    match state {
        Some(s) => peer::pump(e, vm, &s),
        None => Ok(()),
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    // The module kept one RakNet peer and one public surface from 2.0 until
    // its removal in 2018.2; only 2017.4 was compared with a retail player.
    if !(2..=2018).contains(&super::generated_wrappers::release(&e.unity_version)) {
        return;
    }

    view::install(vm, e);
    view_id_registry::install(vm, e);
    peer::install(vm, e);
    #[cfg(target_os = "macos")]
    clock::install(vm, e);

    // Retail 64DC50 writes the complete 12-byte unassigned ID, not a pointer.
    on(
        vm,
        e,
        VIEW_ID,
        &["INTERNAL_get_unassigned"],
        1,
        true,
        |e, vm, a| {
            let ty = e.managed_type(vm, VIEW_ID)?;
            let value = vm.default_value(&ty)?;
            put(vm, &a[0], value)?;
            Ok(None)
        },
    );
    // Retail 64DD70 → 4EEA20 is full 3×i32 equality; there is no owner lookup.
    on(
        vm,
        e,
        VIEW_ID,
        &["INTERNAL_CALL_Internal_Compare"],
        2,
        true,
        |_, vm, a| Ok(boolean(view_id(vm, &a[0])? == view_id(vm, &a[1])?)),
    );
    // Retail 64DCE0 → 4FE300 formats both values unsigned; only c==1 is scene.
    on(
        vm,
        e,
        VIEW_ID,
        &["INTERNAL_CALL_Internal_GetString"],
        1,
        true,
        |e, vm, a| {
            let [a, b, c] = view_id(vm, &a[0])?;
            let description = if c == 1 {
                format!("SceneID: {} Level Prefix: {}", b as u32, a as u32)
            } else {
                format!("AllocatedID: {}", b as u32)
            };
            e.string(vm, &description)
        },
    );

    // One mutable configuration per installed VM. Only the state accessors
    // are implemented; no game connection or queue processing is inferred.
    let config = Arc::new(Mutex::new(Configuration::default()));
    configuration::install(vm, e, &config);
    let state = config.clone();
    on(
        vm,
        e,
        NETWORK,
        &["get_sendRate"],
        0,
        true,
        move |_, _, _| {
            Ok(Some(Value::F32(
                lock(&state, "legacy network configuration")?.send_rate,
            )))
        },
    );
    let state = config.clone();
    on(
        vm,
        e,
        NETWORK,
        &["set_sendRate"],
        1,
        true,
        move |_, _, a| {
            lock(&state, "legacy network configuration")?.send_rate = f32_arg(&a[0])?;
            Ok(None)
        },
    );
    let state = config.clone();
    on(
        vm,
        e,
        NETWORK,
        &["get_isMessageQueueRunning"],
        0,
        true,
        move |_, _, _| {
            Ok(boolean(
                lock(&state, "legacy network configuration")?.queue_running,
            ))
        },
    );
    on(
        vm,
        e,
        NETWORK,
        &["set_isMessageQueueRunning"],
        1,
        true,
        move |_, _, a| {
            lock(&config, "legacy network configuration")?.queue_running = bool_arg(&a[0])?;
            Ok(None)
        },
    );
}

#[cfg(test)]
#[test]
#[ignore = "Requires retail UNITY_MODULES_2017 and UNITY_LEGACY_NETWORK_ORACLE output"]
fn ec2017_legacy_network_matches_retail_value_and_configuration() -> anyhow::Result<()> {
    use crate::native::{bind, session, text};
    use anyhow::Context;
    use std::{env, fs, path::PathBuf};

    let dir = PathBuf::from(env::var_os("UNITY_MODULES_2017").context("UNITY_MODULES_2017")?);
    let oracle = fs::read_to_string(
        env::var_os("UNITY_LEGACY_NETWORK_ORACLE").context("UNITY_LEGACY_NETWORK_ORACLE")?,
    )?;
    let dll = fs::read(dir.join("UnityEngine.CoreModule.dll"))?;
    let e = session::empty_engine(VERSION, [640, 480]);
    let make_vm = || -> anyhow::Result<(Runtime, usize)> {
        let mut vm = Runtime::with_game_config(Default::default());
        let core = vm.load_assembly(&dll)?;
        bind::install(&mut vm, &e);
        Ok((vm, core))
    };
    let (mut vm, core) = make_vm()?;
    let (mut other_vm, other_core) = make_vm()?;
    let ty = vm.find_type(core, VIEW_ID)?;
    let number = |x: &str| x.parse::<i32>();
    let hex = |x: &str| u32::from_str_radix(x, 16);
    let make_id = |vm: &mut Runtime, parts: &[&str]| -> anyhow::Result<Value> {
        let Value::Struct(mut value) = vm.default_value(&ty)? else {
            anyhow::bail!("NetworkViewID isn't a struct in the installed CoreModule");
        };
        for f in vm.instance_fields(&ty)? {
            let idx = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "a" => 0,
                "b" => 1,
                "c" => 2,
                _ => continue,
            };
            value.fields.insert(f, Value::I32(number(parts[idx])?));
        }
        Ok(Value::Struct(value))
    };
    let rate = |vm: &mut Runtime, asm: usize| -> anyhow::Result<u32> {
        match vm.invoke_static(asm, NETWORK, "get_sendRate", &[])? {
            Some(Value::F32(rate)) => Ok(rate.to_bits()),
            other => anyhow::bail!("expected sendRate f32, got {other:?}"),
        }
    };
    let queue = |vm: &mut Runtime, asm: usize| -> anyhow::Result<i32> {
        Ok(vm
            .invoke_static(asm, NETWORK, "get_isMessageQueueRunning", &[])?
            .context("queue value")?
            .as_i32()?)
    };

    let mut cases = 0;
    for line in oracle.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        match parts[0] {
            "D" => {
                assert_eq!(rate(&mut vm, core)?, hex(parts[1])?, "{line}");
                assert_eq!(queue(&mut vm, core)?, number(parts[2])?, "{line}");
            }
            "U" => {
                let id = vm
                    .invoke_static(core, VIEW_ID, "get_unassigned", &[])?
                    .context("ID")?;
                assert_eq!(
                    view_id(&vm, &id)?,
                    [number(parts[1])?, number(parts[2])?, number(parts[3])?],
                    "{line}"
                );
            }
            "R" => {
                vm.invoke_static(
                    core,
                    NETWORK,
                    "set_sendRate",
                    &[Value::F32(f32::from_bits(hex(parts[1])?))],
                )?;
                assert_eq!(rate(&mut vm, core)?, hex(parts[2])?, "{line}");
                assert_eq!(
                    rate(&mut other_vm, other_core)?,
                    15.0f32.to_bits(),
                    "other VM was mutated"
                );
            }
            "Q" => {
                vm.invoke_static(
                    core,
                    NETWORK,
                    "set_isMessageQueueRunning",
                    &[Value::I32(number(parts[1])?)],
                )?;
                assert_eq!(queue(&mut vm, core)?, number(parts[2])?, "{line}");
                assert_eq!(queue(&mut other_vm, other_core)?, 1, "other VM was mutated");
            }
            "S" => {
                let id = make_id(&mut vm, &parts[1..4])?;
                let result = vm
                    .invoke_static(core, VIEW_ID, "Internal_GetString", &[id])?
                    .context("description")?;
                assert_eq!(text(&vm, &result)?, parts[4..].join(" "), "{line}");
            }
            "E" => {
                let args = [
                    make_id(&mut vm, &parts[1..4])?,
                    make_id(&mut vm, &parts[4..7])?,
                ];
                let eq = number(parts[7])?;
                assert_eq!(
                    vm.invoke_static(core, VIEW_ID, "op_Equality", &args)?,
                    Some(Value::I32(eq)),
                    "{line}"
                );
                assert_eq!(
                    vm.invoke_static(core, VIEW_ID, "op_Inequality", &args)?,
                    Some(Value::I32(1 - eq)),
                    "{line}"
                );
            }
            other => anyhow::bail!("unknown oracle row kind {other:?}"),
        }
        cases += 1;
    }
    assert_eq!(cases, 103);
    Ok(())
}
