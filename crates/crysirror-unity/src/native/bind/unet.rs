// SPDX-License-Identifier: MPL-2.0
//! UNet LLAPI in a private, per-domain loopback namespace. No process sockets,
//! native pointers, or shared endpoints between different game sessions.
mod abi;
mod config;
#[cfg(test)]
mod tests;
mod transport;

use crate::native::{R, host, text};
use Kind::*;
use config::{Configs, Settings, Simulator, Topology};
use crysirror_dotnet::clr::{
    Runtime, Value,
    heap::RootedObject,
    value::{ManagedByRef, ObjectData},
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};
use transport::Switch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    NetworkTransport,
    ConnectionConfigInternal,
    GlobalConfigInternal,
    HostTopologyInternal,
    ConnectionSimulatorConfig,
    ConnectionSimulatorConfigInternal,
}
type Reply = R<Option<Value>>;
fn number(n: i32) -> Reply {
    Ok(Some(Value::I32(n)))
}
fn out(vm: &mut Runtime, arg: &Value, value: Value) -> R<()> {
    let Value::ByRef(slot) = arg else {
        return Err(host("UNet output is not a reference"));
    };
    vm.write_byref(slot, value)
}
fn put(vm: &mut Runtime, arg: &Value, n: i32) -> R<()> {
    out(vm, arg, Value::I32(n))
}
fn read(vm: &Runtime, array: &Value, size: i32) -> R<Vec<u8>> {
    if !(0..=65535).contains(&size) {
        return Err(host("UNet payload outside message limit"));
    }
    let array = array.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
        return Err(host("UNet expected a byte array"));
    };
    if size as usize > elements.len() {
        return Err(host("UNet short source array"));
    }
    (0..size as usize)
        .map(|i| {
            Ok(elements
                .get(i)
                .ok_or_else(|| host("missing byte"))?
                .as_i32()? as u8)
        })
        .collect()
}
fn write(vm: &mut Runtime, array: &Value, cap: i32, bytes: &[u8]) -> R<bool> {
    if bytes.is_empty() {
        return Ok(true);
    }
    let array = array.as_object()?;
    let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
        return Err(host("UNet expected a byte array"));
    };
    if cap < bytes.len() as i32 || elements.len() < bytes.len() {
        return Ok(false);
    }
    for (index, &v) in bytes.iter().enumerate() {
        vm.write_byref(
            &ManagedByRef::ArrayElement { array, index },
            Value::I32(v.into()),
        )?;
    }
    Ok(true)
}

#[derive(Default)]
struct Domain {
    last_io_us: i32,
    configs: Configs,
    net: Switch,
    event: Option<Arc<RootedObject>>,
    ready: Option<Arc<RootedObject>>,
}

pub(super) fn install(vm: &mut Runtime, version: &str) {
    let mask = match super::generated_wrappers::release(version) {
        5 => 1 | 8,
        2017 => 1,
        2018 => 2,
        2019..=2021 => 4,
        _ => return,
    };
    let domain = Arc::new(Mutex::new(Domain::default()));
    for &(bits, kind, name, arity, static_call) in abi::CALLS {
        if mask & bits == 0 {
            continue;
        }
        // Send and StartBroadcastDiscovery became managed wrappers.
        if (name == "Send" && !version.starts_with("5.1.")) ||
           (name == "StartBroadcastDiscovery" && !version.starts_with("5.1.") && !version.starts_with("5.2.")) ||
           (name == "InitIsAcksLong" && version.starts_with("5.6.")) {continue;}
        let domain = domain.clone();
        vm.bind_named(
            &format!("UnityEngine.Networking.{kind:?}"),
            name,
            arity,
            static_call,
            move |vm, a| {
                if a.len() != arity + usize::from(!static_call) {
                    return Err(host("UNet argument count"));
                }
                #[cfg(test)]
                tests::record(kind, name);
                let mut state = domain.lock().map_err(|_| host("UNet lock"))?;
                if kind != NetworkTransport {
                    return state.configs.call(vm, kind, name, a);
                }
                let start = Instant::now();
                let reply = state.call(vm, name, a);
                // Exclude user callbacks and statistic reads from transport time.
                if !name.starts_with("Get") {
                    state.last_io_us = start.elapsed().as_micros().min(i32::MAX as u128) as i32;
                }
                // Callback code can immediately call Receive or enqueue another message.
                let notices = std::mem::take(&mut state.net.notices);
                let (event, ready) = (state.event.clone(), state.ready.clone());
                drop(state);
                for (h, c) in notices {
                    let Some(callback) = (if c.is_some() { &ready } else { &event }) else {
                        continue;
                    };
                    let mut args = vec![Value::I32(h)];
                    if let Some(c) = c {
                        args.push(Value::I32(c))
                    }
                    vm.call_delegate(callback.object(), &args)?;
                }
                reply
            },
        );
    }
}
