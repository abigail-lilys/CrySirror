// SPDX-License-Identifier: MPL-2.0
//! Immutable render extraction DAG; owner simulation can advance while it runs.
use crate::{model::Scene3d, Runtime};
use anyhow::{ensure, Result};
use crysirror_core::{service::HostServices, state::ClientId};
use crysirror_tasks::{
    graph::{FrameGraph, NodeId},
    profile::Profiler,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// Active generated-model leases held by in-flight `PendingFrame` and retained
/// `RenderSnapshot` values so `release_model` waits until no queued or active
/// render snapshot references the asset.
#[derive(Clone, Default)]
pub(crate) struct ModelLeases {
    counts: Arc<Mutex<BTreeMap<(ClientId, String), usize>>>,
}

impl ModelLeases {
    pub(crate) fn acquire(&self, items: Vec<(ClientId, String)>) -> Option<ModelLease> {
        if items.is_empty() {
            return None;
        }
        if let Ok(mut map) = self.counts.lock() {
            for key in &items {
                *map.entry(key.clone()).or_default() += 1;
            }
        }
        Some(ModelLease {
            counts: self.counts.clone(),
            items,
        })
    }

    pub(crate) fn is_leased(&self, client: ClientId, path: &str) -> bool {
        self.counts
            .lock()
            .map(|map| map.get(&(client, path.to_owned())).copied().unwrap_or(0) > 0)
            .unwrap_or(false)
    }
}

pub(crate) struct ModelLease {
    counts: Arc<Mutex<BTreeMap<(ClientId, String), usize>>>,
    items: Vec<(ClientId, String)>,
}

impl Drop for ModelLease {
    fn drop(&mut self) {
        if let Ok(mut map) = self.counts.lock() {
            for key in &self.items {
                if let Some(count) = map.get_mut(key) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        map.remove(key);
                    }
                }
            }
        }
    }
}

fn generated_world_models(
    world: &crysirror_scene::world::World,
    vfx: &crysirror_vfx::FrameSnapshot,
) -> Vec<(ClientId, String)> {
    let mut out = Vec::new();
    for client_id in world.client_ids() {
        let client = ClientId(client_id);
        for (_, _, spec) in world.entities(client) {
            if let Some(
                crysirror_scene::Geometry::Scene { asset }
                | crysirror_scene::Geometry::Model { asset, .. },
            ) = &spec.geometry
                && asset.starts_with("__crysirror/")
            {
                out.push((client, asset.clone()));
            }
        }
    }
    if let Some((owner, env)) = &world.view.environment
        && let Some(hdr) = &env.hdr
        && hdr.starts_with("__crysirror/")
    {
        out.push((ClientId(*owner), hdr.clone()));
    }
    for (client_id, render) in vfx
        .emitters
        .iter()
        .map(|e| (e.client, &e.render))
        .chain(
            vfx.gpu_emitters
                .iter()
                .map(|e| (e.client, &e.emitter.spec.render)),
        )
    {
        if let crysirror_vfx::RenderSpec::Mesh {
            mesh: crysirror_vfx::MeshShape::Asset { path },
            ..
        } = render
            && path.starts_with("__crysirror/")
        {
            out.push((ClientId(client_id), path.clone()));
        }
    }
    out.sort();
    out.dedup();
    out
}

enum Part {
    Pbr(Option<crysirror_scene::view::PbrScene>),
    Simple(Option<Scene3d>),
    Layers(Vec<crysirror_scene::Primitive>),
}
/// Completed immutable scene data, never GPU/device pointers or mutable World.
pub struct RenderSnapshot {
    pub surfaces: crate::assets::SurfaceSnapshot,
    pub transition: Option<crysirror_scene::layer::TransitionFrame>,
    pub store: u64,
    pub restored: u64,
    pub frame: u64,
    pub clock_ms: u64,
    pub scene: crysirror_core::state::SceneState,
    pub pbr: Option<crysirror_scene::view::PbrScene>,
    pub simple: Option<Scene3d>,
    pub layers: Vec<crysirror_scene::Primitive>,
    _model_lease: Option<ModelLease>,
}
pub struct PendingFrame {
    surfaces: crate::assets::SurfaceSnapshot,
    transition: Option<crysirror_scene::layer::TransitionFrame>,
    restored: u64,
    graph: FrameGraph<Part>,
    nodes: [NodeId; 3],
    header: Option<(u64, u64, u64, crysirror_core::state::SceneState)>,
    model_lease: Option<ModelLease>,
}
impl PendingFrame {
    /// Returns None while workers are busy; no owner-thread join.
    pub fn poll(&mut self, runtime: &Runtime) -> Result<Option<RenderSnapshot>> {
        let assets = &runtime.assets;
        if !self.graph.poll(&assets.cpu_tasks())? {
            return Ok(None);
        }
        self.take(runtime)
    }
    fn take(&mut self, runtime: &Runtime) -> Result<Option<RenderSnapshot>> {
        let Some((store, frame, clock_ms, scene)) = self.header.take() else {
            return Ok(None);
        };
        ensure!(
            store == runtime.assets.store_id() && self.restored == runtime.restored,
            "render snapshot belongs to a replaced resource store"
        );
        let p = self.graph.get(self.nodes[0])?.unwrap();
        let s = self.graph.get(self.nodes[1])?.unwrap();
        let l = self.graph.get(self.nodes[2])?.unwrap();
        let (Part::Pbr(pbr), Part::Simple(simple), Part::Layers(layers)) =
            (p.as_ref(), s.as_ref(), l.as_ref())
        else {
            unreachable!()
        };
        Ok(Some(RenderSnapshot {
            surfaces: self.surfaces.clone(),
            transition: self.transition.take(),
            store,
            restored: self.restored,
            frame,
            clock_ms,
            scene,
            pbr: pbr.clone(),
            simple: simple.clone(),
            layers: layers.clone(),
            _model_lease: self.model_lease.take(),
        }))
    }
    pub fn wait(mut self, runtime: &Runtime) -> Result<RenderSnapshot> {
        self.graph.wait(&runtime.assets.cpu_tasks())?;
        Ok(self.take(runtime)?.unwrap())
    }
}
impl Runtime {
    pub fn schedule_render_snapshot(&mut self) -> Result<PendingFrame> {
        self.schedule_capture_snapshot(None)
    }
    /// Exclusion applies only to the frozen scene. The host's live layer,
    /// ordering and dirty state remain untouched during readback.
    pub fn schedule_capture_snapshot(&mut self, omit: Option<(ClientId,u32)>) -> Result<PendingFrame> {
        self.vfx.update(
            &self.host.engine.world,
            self.host.now_ms(),
            &self.assets.cpu_tasks(),
        )?;
        let frame = self.profiler.frame();
        let _span = self.profiler.span(frame, "snapshot.freeze");
        let transition = self.render_transition()?;
        let vfx = self.vfx.frame();
        let model_lease = self
            .model_leases
            .acquire(generated_world_models(&self.host.engine.world, &vfx));
        let mut frozen = self.host.engine.clone();
        if let Some((client,id))=omit && frozen.layers.get(client,id).is_some() {
            frozen.layers.set_visible(client,id,false)?;
        }
        let state = Arc::new(frozen);
        let base = self.project.scene3d.clone();
        let mut graph = FrameGraph::new(self.profiler.clone(), frame);
        let state1 = state.clone();
        let vfx_epoch = self.vfx.epoch();
        let vfx_visible = self.vfx.visible_systems();
        let base1 = base.clone();
        let p = graph.add("extract.pbr", &[], move |cancel, _| {
            cancel.check()?;
            let mut p = state1.world.pbr_scene(base1.as_ref())?;
            if let Some(p) = &mut p {
                p.vfx = Some(vfx);
                p.vfx_epoch = vfx_epoch;
                p.vfx_visible = Some(vfx_visible);
            }
            Ok(Part::Pbr(p))
        })?;
        let state2 = state.clone();
        let s = graph.add("extract.simple", &[], move |cancel, _| {
            cancel.check()?;
            Ok(Part::Simple(state2.world.render_scene(base.as_ref())?))
        })?;
        let canvas = self.project.canvas;
        let l = graph.add("extract.layers", &[], move |cancel, _| {
            cancel.check()?;
            Ok(Part::Layers(state.frame(canvas)?))
        })?;
        // FrameGraph completes only when all three results are available.
        // A fourth worker just to signal "ready" adds a poll to presentation.
        // Admit immediately so independent extraction overlaps subsequent owner work.
        graph.poll(&self.assets.cpu_tasks())?;
        Ok(PendingFrame {
            surfaces: self.assets.freeze_surfaces(),
            transition,
            restored: self.restored,
            graph,
            nodes: [p, s, l],
            header: Some((
                self.assets.store_id(),
                frame,
                self.host.now_ms(),
                self.host.scene.clone(),
            )),
            model_lease,
        })
    }
    pub fn profiler(&self) -> Profiler {
        self.profiler.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_leases_retain_until_all_snapshots_drop() {
        let leases = ModelLeases::default();
        let c = ClientId(1);
        let path = "__crysirror/649-test.glb".to_owned();
        let a = leases.acquire(vec![(c, path.clone())]).unwrap();
        let b = leases.acquire(vec![(c, path.clone())]).unwrap();
        assert!(leases.is_leased(c, &path));
        drop(a);
        assert!(leases.is_leased(c, &path));
        drop(b);
        assert!(!leases.is_leased(c, &path));
    }

    #[test]
    fn released_generated_model_stays_loaded_until_render_snapshot_drops() {
        let tmp = tempfile::tempdir().unwrap();
        let project =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/desktop/project.json");
        let mut rt = Runtime::load(&project, tmp.path()).unwrap();
        let client = ClientId(1);
        let glb_a = b"glTF\x02\x00\x00\x00\x0c\x00\x00\x00A";
        let glb_b = b"glTF\x02\x00\x00\x00\x0c\x00\x00\x00B";

        let path_a = rt.host.upload_model(client, 649, glb_a).unwrap();
        let cmd_a = serde_json::json!({
            "world": [{
                "op": "spawn",
                "entity": {
                    "id": 649,
                    "name": "sprite_studio",
                    "geometry": { "kind": "scene", "asset": path_a.relative() }
                }
            }]
        });
        rt.host
            .submit_engine(client, 1, cmd_a.to_string().as_bytes())
            .unwrap();
        rt.tick(16, Default::default()).unwrap();
        assert!(rt.assets.read_for(client, path_a.relative()).is_ok());

        // Queue a render snapshot referencing model A.
        let pending = rt.schedule_render_snapshot().unwrap();

        // Next simulation tick swaps entity 649 to model B and releases model A.
        let path_b = rt.host.upload_model(client, 649, glb_b).unwrap();
        let cmd_b = serde_json::json!({
            "world": [
                { "op": "despawn", "id": 649 },
                {
                    "op": "spawn",
                    "entity": {
                        "id": 649,
                        "name": "sprite_studio",
                        "geometry": { "kind": "scene", "asset": path_b.relative() }
                    }
                }
            ]
        });
        rt.host
            .submit_engine(client, 1, cmd_b.to_string().as_bytes())
            .unwrap();
        rt.host.release_model(client, &path_a).unwrap();
        rt.tick(16, Default::default()).unwrap();

        // Model A must still be readable while PendingFrame holds its lease.
        assert!(rt.assets.read_for(client, path_a.relative()).is_ok());

        // Moving the lease into RenderSnapshot continues protecting model A.
        let snapshot = pending.wait(&rt).unwrap();
        rt.tick(16, Default::default()).unwrap();
        assert!(rt.assets.read_for(client, path_a.relative()).is_ok());

        // Dropping RenderSnapshot allows the next tick to reclaim model A.
        drop(snapshot);
        rt.tick(16, Default::default()).unwrap();
        assert!(rt.assets.read_for(client, path_a.relative()).is_err());
        assert!(rt.assets.read_for(client, path_b.relative()).is_ok());
    }
}
