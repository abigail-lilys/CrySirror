// SPDX-License-Identifier: MPL-2.0
//! Delivery of physics event messages (`OnCollision*`, `OnTrigger*`,
//! `OnControllerColliderHit`) to scripts. Unlike frame messages they take an
//! optional argument and also reach disabled behaviours.
use super::{Engine, R};
use crate::native::{anyhow_err, host};
use crate::native::{lifecycle, world::Kind};
use crysirror_dotnet::clr::{MethodHandle, Runtime, TypeHandle, Value};
use crysirror_physics::ContactPhase;

pub(super) fn message(phase: ContactPhase, sensor: bool, planar: bool) -> &'static str {
    use ContactPhase::*;
    match (phase, sensor, planar) {
        (Enter, true, false) => "OnTriggerEnter",
        (Stay, true, false) => "OnTriggerStay",
        (Exit, true, false) => "OnTriggerExit",
        (Enter, false, false) => "OnCollisionEnter",
        (Stay, false, false) => "OnCollisionStay",
        (Exit, false, false) => "OnCollisionExit",
        (Enter, true, true) => "OnTriggerEnter2D",
        (Stay, true, true) => "OnTriggerStay2D",
        (Exit, true, true) => "OnTriggerExit2D",
        (Enter, false, true) => "OnCollisionEnter2D",
        (Stay, false, true) => "OnCollisionStay2D",
        (Exit, false, true) => "OnCollisionExit2D",
    }
}

/// The method receiving event `name` on scripts of `ty`, with its arity (0/1).
fn handler(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, name: &str) -> R<Option<(MethodHandle, usize)>> {
    let key = (ty.clone(), format!("{name}(event)"));
    let cached = e.messages.lock().map_err(|_| host("message lock"))?.get(&key).cloned();
    let method = match cached {
        Some(m) => m,
        None => {
            let m = crate::player_scene::event_message(vm, ty, name).map_err(anyhow_err)?;
            e.messages.lock().map_err(|_| host("message lock"))?.insert(key, m.clone());
            m
        }
    };
    let Some(m) = method else { return Ok(None) };
    let arity = vm.assembly(m.assembly)?.method(m.token)?.signature.params.len();
    Ok(Some((m, arity)))
}

fn scripts(e: &Engine, go: i32) -> R<Vec<(i32, TypeHandle)>> {
    let w = e.world()?;
    Ok(w.go(go)?
        .components
        .iter()
        .filter_map(|c| w.objects.get(c).filter(|o| matches!(o.kind, Kind::Script(_))).map(|o| (*c, o.ty.clone())))
        .collect())
}

/// Whether any live script class handles one of the events.
pub(super) fn listening(e: &Engine, vm: &mut Runtime, names: &[&str]) -> R<bool> {
    for name in names {
        let key = format!("{name}(event)");
        let membership = e.world()?.script_generation;
        let cached = e
            .broadcast_cache
            .lock()
            .map_err(|_| host("broadcast cache"))?
            .get(&key)
            .filter(|(m, _)| *m == membership)
            .map(|(_, ids)| !ids.is_empty());
        let found = match cached {
            Some(found) => found,
            None => {
                let mut first = Vec::new();
                for id in lifecycle::all_scripts(e)? {
                    let Some(ty) = e.world()?.objects.get(&id).map(|o| o.ty.clone()) else { continue };
                    if handler(e, vm, &ty, name)?.is_some() {
                        first.push(id);
                        break;
                    }
                }
                let found = !first.is_empty();
                e.broadcast_cache.lock().map_err(|_| host("broadcast cache"))?.insert(key, (membership, first));
                found
            }
        };
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a script on `go` handles the event.
pub(super) fn wanted(e: &Engine, vm: &mut Runtime, go: i32, name: &str) -> R<bool> {
    for (_, ty) in scripts(e, go)? {
        if handler(e, vm, &ty, name)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Send the event to the scripts on `go`. An iterator result runs as a
/// coroutine of its script.
pub(super) fn deliver(e: &Engine, vm: &mut Runtime, go: i32, name: &str, arg: &Value) -> R<()> {
    if !e.world()?.objects.contains_key(&go) {
        return Ok(());
    }
    for (id, ty) in scripts(e, go)? {
        let Some((method, arity)) = handler(e, vm, &ty, name)? else { continue };
        let script = {
            let w = e.world()?;
            match w.objects.get(&id) {
                Some(o) if matches!(&o.kind, Kind::Script(s) if s.awoken) && w.active_in_hierarchy(go) => o.wrapper.object(),
                _ => continue,
            }
        };
        let args = [Value::Object(script), arg.clone()];
        let result = lifecycle::guarded(e, vm, name, |vm| vm.invoke(method, &args[..=arity]))?;
        if let Some(Value::Object(iterator)) = result {
            lifecycle::start_coroutine(e, vm, id, iterator)?;
        }
    }
    Ok(())
}
