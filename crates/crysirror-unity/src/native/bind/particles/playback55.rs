// SPDX-License-Identifier: MPL-2.0
//! Win64 5.5.6f1 Mono ParticleSystem member leaves. Preserve the original
//! managed delegate traversal, whose mutators return false to continue
//! visiting children. Other 3.5–5.6 releases share the same leaves.
use super::*;
use crate::native::bind::props::mono6::matches_call;

const MVID: [u8; 16] = [
    0xd2, 0xa1, 0x61, 0x50, 0xff, 0x0e, 0xa6, 0x40, 0xbe, 0x16, 0xa6, 0xc1, 0x75, 0x23, 0xd8, 0x09,
];

#[derive(Clone, Copy)]
enum Operation {
    Play,
    Stop,
    Pause,
    Clear,
    Alive,
}

const CALLS: &[(u32, &str, Operation)] = &[
    (0x0600_1159, "Internal_Play", Operation::Play),
    (0x0600_115A, "Internal_Stop", Operation::Stop),
    (0x0600_115B, "Internal_Pause", Operation::Pause),
    (0x0600_115C, "Internal_Clear", Operation::Clear),
    (0x0600_115D, "Internal_IsAlive", Operation::Alive),
];

pub(super) fn verified(vm: &Runtime, e: &Engine) -> bool {
    if e.unity_version != "5.5.6f1" || e.build_target != Some(19) {
        return false;
    }
    let Some((id, module)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine" && a.module_version_id == MVID)
    else {
        return false;
    };
    let (Ok(owner), Ok(behavior)) = (
        vm.find_type(id, PS),
        vm.find_type(id, "UnityEngine.ParticleSystemStopBehavior"),
    ) else {
        return false;
    };
    let common = [TypeSig::Class(owner.token)];
    let stop = [
        TypeSig::Class(owner.token),
        TypeSig::ValueType(behavior.token),
    ];
    CALLS.iter().all(|&(token, name, op)| {
        let params = if matches!(op, Operation::Stop) {
            &stop[..]
        } else {
            &common[..]
        };
        module.method(token).is_ok_and(|m| {
            m.owner == owner.token && m.name == name && matches_call(m, params, &TypeSig::Bool)
        })
    })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let version = crate::native::bind::generated_wrappers::release(&e.unity_version);
    if !verified(vm, e) && !(3..=5).contains(&version) {
        return;
    }
    // Through 5.2 these were void instance calls the managed side made on
    // each system in turn; 5.3 made them static traversal delegates.
    for &(_, name, op) in CALLS {
        on(vm, e, PS, &[name], 0, false, move |e, _, a| {
            let id = component(e, &a[0])?;
            Ok(run(e, id, op, false)?.then_some(Value::I32(1)).or(matches!(op, Operation::Alive).then_some(Value::I32(0))))
        });
        if matches!(op, Operation::Stop) {
            on(vm, e, PS, &[name], 1, true, move |e, _, a| {
                let id = component(e, &a[0])?;
                Ok(Some(Value::I32(i32::from(run(e, id, op, false)?))))
            });
        }
    }
    for (arity, is_static) in [(2, false), (3, true), (4, true)] {
        on(vm, e, PS, &["Internal_Simulate"], arity, is_static, move |e, _, a| {
            let id = component(e, &a[0])?;
            let t = f32_arg(&a[1])?;
            let restart = bool_arg(&a[2])?;
            let base = if restart { 0.0 } else { sim_time(e, id)? };
            set_playback(e, id, |p| {
                p.paused = true;
                p.paused_time = base + t;
                if restart {
                    p.restarts = p.restarts.wrapping_add(1);
                }
            })?;
            Ok(is_static.then_some(Value::I32(0)))
        });
    }
    for &(_, name, op) in CALLS {
        let arity = if matches!(op, Operation::Stop) { 2 } else { 1 };
        on(vm, e, PS, &[name], arity, true, move |e, _, a| {
            let id = component(e, &a[0])?;
            let discard = matches!(op, Operation::Stop) && a[1].as_i32()? == 0;
            Ok(Some(Value::I32(i32::from(run(e, id, op, discard)?))))
        });
    }
}

fn component(e: &Engine, this: &Value) -> R<i32> {
    let world = e.world()?;
    let id = world.id(this)?;
    if world.obj(id)?.class != 198 {
        return Err(host("expected a live ParticleSystem component"));
    }
    Ok(id)
}

/// Whether traversal ends at this system.
fn run(e: &Engine, id: i32, op: Operation, discard: bool) -> R<bool> {
    match op {
        Operation::Play => play(e, id)?,
        Operation::Stop => stop(e, id, discard)?,
        Operation::Pause => pause(e, id)?,
        Operation::Clear => clear(e, id)?,
        Operation::Alive => return alive(e, id),
    }
    Ok(false)
}

fn play(e: &Engine, id: i32) -> R<()> {
    {
        let world = e.world()?;
        if !world.active_in_hierarchy(world.owner(id)?) {
            return Ok(());
        }
    }
    let now = e.clock()?.time;
    let speed = props::get_num(e, id, "simulationSpeed", 1.0)?;
    set_playback(e, id, |p| {
        if p.paused || p.legacy55_resume {
            p.origin = if speed.is_finite() && speed > 0.0 {
                now - f64::from(p.paused_time) / speed
            } else {
                now
            };
        } else if !p.playing {
            p.origin = now;
            p.paused_time = 0.0;
        }
        p.playing = true;
        p.paused = false;
        p.emitting = true;
        p.legacy55_resume = false;
    })
}

fn stop(e: &Engine, id: i32, discard: bool) -> R<()> {
    let time = sim_time(e, id)?;
    let keeps_particles = !discard && !live(e, id)?.is_empty();
    set_playback(e, id, |p| {
        // Stop does not reset this clock. A later Play can restart it.
        p.paused_time = time;
        p.emitting = false;
        p.playing = keeps_particles && p.playing;
        p.paused &= keeps_particles;
        // Stock StopEmitting can leave a live system paused. After Clear
        // stops it, a fresh Play restarts rather than using that paused time.
        p.legacy55_resume = false;
        if discard {
            p.restarts = p.restarts.wrapping_add(1);
        }
    })
}

fn pause(e: &Engine, id: i32) -> R<()> {
    let time = sim_time(e, id)?;
    set_playback(e, id, |p| {
        // Stock can pause even a stopped/inactive system.
        p.playing = true;
        p.paused = true;
        p.paused_time = time;
        p.legacy55_resume = true;
    })
}

fn clear(e: &Engine, id: i32) -> R<()> {
    let time = sim_time(e, id)?;
    set_playback(e, id, |p| {
        if !p.emitting {
            p.paused_time = time;
            p.playing = false;
            p.paused = false;
        }
        p.restarts = p.restarts.wrapping_add(1);
    })
}

fn alive(e: &Engine, id: i32) -> R<bool> {
    let p = playback(e, id)?;
    if p.paused {
        return Ok(true);
    }
    if p.emitting
        && (props::get_num(e, id, "looping", 1.0)? != 0.0
            || elapsed(e, id)? < props::get_num(e, id, "lengthInSec", 5.0)?)
    {
        return Ok(true);
    }
    Ok(!live(e, id)?.is_empty())
}

#[cfg(test)]
#[path = "playback55_tests.rs"]
mod tests;
