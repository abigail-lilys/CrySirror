// SPDX-License-Identifier: MPL-2.0
use super::{
    DIRECTOR, bound_value,
    graph::{self, Content, Graph},
};
use crate::managed::Value as Field;
use crate::native::{
    Engine, R, Shared,
    assets::Source,
    bind::{on, props},
    host, lifecycle,
};

use crysirror_dotnet::clr::{Runtime, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub(in crate::native::bind::animation) struct Player {
    /// Time can be set before the graph exists.
    time: Option<f64>,
    graph: Option<Arc<Graph>>,
    playing: bool,
    bound: bool,
    deferred: bool,
    /// Captured on binding the track. Used by activation's Revert mode.
    initial: HashMap<(Source, i32), bool>,
    rest: HashMap<(Source, i32), Arc<Vec<Option<f32>>>>,
}

fn data(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Arc<Graph>>> {
    if let Some(graph) = e
        .animators()?
        .directors
        .get(&id)
        .and_then(|p| p.graph.clone())
    {
        return Ok(Some(graph));
    }
    let Some(asset) = props::object_id(e, vm, id, "m_PlayableAsset")? else {
        return Ok(None);
    };
    let src = {
        let loaded = e
            .loaded
            .lock()
            .map_err(|_| host("Unity loaded object lock"))?;
        loaded.iter().find_map(|(s, i)| (*i == asset).then_some(*s))
    }
    .ok_or_else(|| host("script-created PlayableAsset graph is unsupported"))?;
    let graph = Arc::new(graph::compile(e, src)?);
    e.animators()?.directors.entry(id).or_default().graph = Some(graph.clone());
    Ok(Some(graph))
}

fn time(e: &Engine, id: i32) -> R<f64> {
    let current = e.animators()?.directors.get(&id).and_then(|d| d.time);
    match current {
        Some(t) => Ok(t),
        None => props::get_num(e, id, "m_InitialTime", 0.),
    }
}

/// Match a serialized key directly. Bindings set from scripts keep the
/// runtime id of the same original object.
fn target(e: &Engine, vm: &mut Runtime, id: i32, key: Source) -> R<Option<i32>> {
    let (f, file) = props::component_fields(e, id)?;
    for row in f.array("m_SceneBindings").unwrap_or_default() {
        let Field::Struct(fields) = row else { continue };
        let p = fields.pptr("key").unwrap_or_default();
        if p.is_null() {
            continue;
        }
        let matches = if p.file_id == props::INSTANCE_FILE {
            e.loaded
                .lock()
                .map_err(|_| host("Unity loaded object lock"))?
                .get(&key)
                .is_some_and(|i| i64::from(*i) == p.path_id)
        } else if let Some(file) = file {
            super::resolve(&mut *e.files()?, file, p)? == Some(key)
        } else {
            false
        };
        if matches {
            let value = bound_value(e, vm, file, row)?;
            return Ok(e.world()?.try_id(&value));
        }
    }
    Ok(None)
}
pub(in crate::native::bind::animation) fn has_bound_animator(
    e: &Engine,
    vm: &mut Runtime,
    animator: i32,
) -> R<bool> {
    let graphs: Vec<_> = e
        .animators()?
        .directors
        .iter()
        .filter_map(|(id, p)| p.bound.then(|| p.graph.clone().map(|g| (*id, g))).flatten())
        .collect();
    for (id, g) in graphs {
        for track in &g.tracks {
            if matches!(track.content, Content::Animation { .. })
                && target(e, vm, id, track.key)? == Some(animator)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn event(e: &Engine, vm: &mut Runtime, id: i32, name: &str) -> R<()> {
    lifecycle::send(e, vm, id, name)?;
    Ok(())
}
fn evaluate(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    let Some(graph) = data(e, vm, id)? else {
        return Ok(());
    };
    e.animators()?.directors.entry(id).or_default().bound = true;
    let time = time(e, id)?;
    for track in &graph.tracks {
        let Some(target) = target(e, vm, id, track.key)? else {
            continue;
        };
        match &track.content {
            Content::Animation { .. } => {
                let root = e.world()?.owner(target)?;
                let base = e
                    .animators()?
                    .directors
                    .get(&id)
                    .and_then(|p| p.rest.get(&(track.key, target)).cloned());
                let base = if let Some(base) = base {
                    base
                } else {
                    let base = Arc::new(super::super::pose::rest(
                        e,
                        vm,
                        root,
                        &graph.scripts,
                        &track.channels,
                    )?);
                    e.animators()?
                        .directors
                        .entry(id)
                        .or_default()
                        .rest
                        .insert((track.key, target), base.clone());
                    base
                };
                let pose = track.sample(time, &base);
                super::super::pose::apply(e, vm, root, &graph.scripts, &pose)?;
            }
            Content::Activation { .. } => {
                let current = e.world()?.go(target)?.active_self;
                e.animators()?
                    .directors
                    .entry(id)
                    .or_default()
                    .initial
                    .entry((track.key, target))
                    .or_insert(current);
                crate::native::bind::core::set_active(e, vm, target, track.active(time))?;
            }
        }
    }
    Ok(())
}
pub(super) fn stop(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    crate::native::bind::playables::release_owned_graph(id)?;
    let Some(p) = e.animators()?.directors.remove(&id) else {
        return Ok(());
    };
    if let Some(graph) = p.graph.filter(|_| p.bound || p.playing) {
        event(e, vm, id, "SendOnPlayableDirectorStop")?;
        for track in &graph.tracks {
            let Content::Activation { after } = track.content else {
                continue;
            };
            for (&(key, go), &initial) in &p.initial {
                if key != track.key || !e.world()?.objects.contains_key(&go) {
                    continue;
                }
                let active = match after {
                    0 => true,
                    1 => false,
                    2 => initial,
                    3 => continue,
                    _ => return Err(host("invalid activation post-playback mode")),
                };
                crate::native::bind::core::set_active(e, vm, go, active)?;
            }
        }
    }
    Ok(())
}

fn play(e: &Engine, vm: &mut Runtime, id: i32) -> R<()> {
    if e.animators()?.directors.get(&id).is_some_and(|p| p.playing) {
        return Ok(());
    }
    if data(e, vm, id)?.is_some() {
        e.animators()?.directors.entry(id).or_default().playing = true;
        event(e, vm, id, "SendOnPlayableDirectorPlay")?;
        if e.animators()?.directors.get(&id).is_some_and(|p| p.playing) {
            evaluate(e, vm, id)?;
        }
    }
    Ok(())
}

pub(in crate::native::bind::animation) fn frame(e: &Engine, vm: &mut Runtime) -> R<()> {
    if crate::native::classes::early_component(&e.unity_version, 320).is_some() {
        return Ok(()); // Evaluated by the pre-Timeline DirectorPlayer.
    }
    let (ids, autoplay, disabled) = {
        let w = e.world()?;
        let mut state = e.animators()?;
        state.directors.retain(|id, _| w.objects.contains_key(id));
        state
            .enabled_directors
            .retain(|id| w.objects.contains_key(id));
        let mut autoplay = Vec::new();
        let mut disabled = Vec::new();
        let mut ids = Vec::new();
        for &id in &w.order {
            let Some(o) = w.objects.get(&id) else {
                continue;
            };
            if o.class != 320 {
                continue;
            }
            let crate::native::world::Kind::Component(c) = &o.kind else {
                continue;
            };
            if w.go(c.go)?.scene == crate::native::loader::ASSET_SCENE {
                continue;
            }
            if !c.enabled || !w.active_in_hierarchy(c.go) {
                if state.enabled_directors.remove(&id) {
                    disabled.push(id);
                }
                continue;
            }
            if state.enabled_directors.insert(id)
                && c.fields.int("m_InitialState").unwrap_or(1) == 1
            {
                autoplay.push(id);
            }
            if state
                .directors
                .get(&id)
                .is_some_and(|p| p.playing || p.deferred)
            {
                ids.push(id);
            }
        }
        (ids, autoplay, disabled)
    };
    for id in disabled {
        stop(e, vm, id)?;
    }
    for id in autoplay {
        match play(e, vm, id) {
            Err(crysirror_dotnet::clr::Error::Host(message))
                if message.starts_with("unsupported Playable")
                    || message.starts_with("unsupported animation track playable") =>
            {
                e.warn(format!("PlayableDirector {id}: {message}"));
            }
            result => result?,
        }
    }
    let clock = e.clock()?;
    for id in ids {
        let (running, deferred) = {
            let mut state = e.animators()?;
            let Some(p) = state.directors.get_mut(&id) else {
                continue;
            };
            (p.playing, std::mem::take(&mut p.deferred))
        };
        if deferred {
            evaluate(e, vm, id)?;
        }
        if !running {
            continue;
        }
        let (fields, _) = props::component_fields(e, id)?;
        let mode = fields.int("m_DirectorUpdateMode").unwrap_or(1);
        let dt = match mode {
            0 | 2 => clock.unscaled_delta,
            1 => clock.delta,
            3 => continue,
            _ => return Err(host("invalid director time mode")),
        };
        let Some(graph) = data(e, vm, id)? else {
            continue;
        };
        let mut next = time(e, id)? + f64::from(dt);
        let wrap = fields.int("m_WrapMode").unwrap_or(0);
        let end = next >= graph.duration;
        if end {
            next = match wrap {
                0 | 2 => graph.duration,
                1 if graph.duration > 0. => next.rem_euclid(graph.duration),
                1 => 0.,
                _ => return Err(host("invalid director wrap mode")),
            };
        }
        e.animators()?.directors.entry(id).or_default().time = Some(next);
        evaluate(e, vm, id)?;
        if end && wrap == 2 {
            stop(e, vm, id)?;
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, kind) in [
        ("Play", 0),
        ("Resume", 0),
        ("Pause", 1),
        ("Stop", 2),
        ("Evaluate", 3),
        ("EvaluateNextFrame", 4),
    ] {
        on(vm, e, DIRECTOR, &[name], 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            match kind {
                0 => play(e, vm, id)?,
                1 => {
                    let playing = e
                        .animators()?
                        .directors
                        .get_mut(&id)
                        .is_some_and(|p| std::mem::take(&mut p.playing));
                    if playing {
                        event(e, vm, id, "SendOnPlayableDirectorPause")?;
                    }
                }
                2 => stop(e, vm, id)?,
                3 => evaluate(e, vm, id)?,
                _ => e.animators()?.directors.entry(id).or_default().deferred = true,
            }
            Ok(None)
        });
    }
    // The graph is rebuilt from the asset; time and play state are kept.
    on(vm, e, DIRECTOR, &["RebuildGraph"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        if let Some(p) = e.animators()?.directors.get_mut(&id) {
            p.graph = None;
        }
        data(e, vm, id)?;
        Ok(None)
    });
    // Graph changes and output bindings are applied on every evaluation, so
    // nothing is pending; there is no accumulated frame timing to reset.
    on(vm, e, DIRECTOR, &["ProcessPendingGraphChanges", "RebindPlayableGraphOutputs"], 0, false, |e, _, a| {
        e.world()?.id(&a[0])?;
        Ok(None)
    });
    on(vm, e, DIRECTOR, &["ResetFrameTiming"], 0, true, |_, _, _| Ok(None));
    // A valid graph exists while the director is playing or has evaluated.
    on(vm, e, DIRECTOR, &["GetGraphHandle_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let live = e.animators()?.directors.get(&id).filter(|p| p.graph.is_some() && (p.bound || p.playing)).map(|p| p.playing);
        let h = match live {
            Some(playing) => crate::native::bind::playables::owned_graph(id, "PlayableDirector", playing)?,
            None => 0,
        };
        crate::native::bind::playables::put_handle_value(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, DIRECTOR, &["GetPlayState"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let playing = e.animators()?.directors.get(&id).is_some_and(|p| p.playing);
        Ok(Some(Value::I32(i32::from(playing))))
    });
    on(vm, e, DIRECTOR, &["get_time"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F64(time(e, id)?)))
    });
    on(vm, e, DIRECTOR, &["get_duration"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F64(
            data(e, vm, id)?.map_or(0., |g| g.duration),
        )))
    });
    on(
        vm,
        e,
        DIRECTOR,
        &["get_initialTime"],
        0,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::F64(props::get_num(
                e,
                id,
                "m_InitialTime",
                0.,
            )?)))
        },
    );
    on(vm, e, DIRECTOR, &["set_time"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let Value::F64(t) = a[1] else {
            return Err(host("Director.time requires Double"));
        };
        e.animators()?.directors.entry(id).or_default().time = Some(t);
        Ok(None)
    });
    on(
        vm,
        e,
        DIRECTOR,
        &["set_initialTime"],
        1,
        false,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let Value::F64(t) = a[1] else {
                return Err(host("Director.initialTime requires Double"));
            };
            props::update_fields(e, id, |f| {
                props::set_field(f, "m_InitialTime", Field::Float(t))
            })?;
            Ok(None)
        },
    );
    for (get, set, field, default) in [
        ("GetWrapMode", "SetWrapMode", "m_WrapMode", 0),
        ("GetPlayOnAwake", "SetPlayOnAwake", "m_InitialState", 1),
        (
            "get_timeUpdateMode",
            "set_timeUpdateMode",
            "m_DirectorUpdateMode",
            1,
        ),
    ] {
        on(vm, e, DIRECTOR, &[get], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(
                props::get_num(e, id, field, default as f64)? as i32,
            )))
        });
        on(vm, e, DIRECTOR, &[set], 1, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let value = a[1].as_i32()?;
            props::update_fields(e, id, |f| {
                props::set_field(f, field, Field::Int(i64::from(value)))
            })?;
            Ok(None)
        });
    }
}
