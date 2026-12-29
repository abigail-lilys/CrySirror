// SPDX-License-Identifier: MPL-2.0
//! Prepare immutable visibility snapshots on a bounded render-loop worker.
//! Only indices leave the worker. Texture targets, camera state and the
//! shadow split still belong to the render thread at submission time.
use super::{Item, R, anyhow_err, context::DrawRequest, host};
use crysirror_tasks::{Task, TaskPool};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(super) enum Filter {
    Draw(DrawRequest),
    Shadow(usize),
}

impl Filter {
    pub(super) fn select(&self, objects: &[Item]) -> Vec<usize> {
        let mut visible = objects
            .iter()
            .enumerate()
            .filter_map(|(index, o)| {
                let draw = match self {
                    Self::Draw(r) => r.selects(o),
                    Self::Shadow(light) => o.casts && o.lights.contains(light),
                };
                draw.then_some(index)
            })
            .collect::<Vec<_>>();
        if let Self::Draw(r) = self {
            visible.sort_by(|&i, &j| {
                let (a, b) = (&objects[i], &objects[j]);
                let q = if r.flags & 2 != 0 {
                    a.queue.cmp(&b.queue)
                } else {
                    std::cmp::Ordering::Equal
                };
                let d = |o: &Item| o.center.distance_squared(r.origin);
                q.then_with(|| {
                    if r.flags & 4 != 0 {
                        d(b).total_cmp(&d(a))
                    } else if r.flags & 8 != 0 {
                        d(a).total_cmp(&d(b))
                    } else {
                        a.id.cmp(&b.id)
                    }
                })
            });
        }
        visible
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Pending(Task<Vec<usize>>),
    Ready(Arc<[usize]>),
}
#[derive(Clone, Default)]
pub(super) struct Preparation(Arc<Mutex<Stage>>);

impl Preparation {
    pub(super) fn start(&self, pool: &TaskPool, items: Arc<[Item]>, filter: Filter) -> R<()> {
        let mut stage = self
            .0
            .lock()
            .map_err(|_| host("renderer preparation lock"))?;
        if matches!(*stage, Stage::Idle) {
            let work = pool
                .spawn(move |cancel| {
                    cancel.check()?;
                    let result = filter.select(&items);
                    cancel.check()?;
                    Ok(result)
                })
                .map_err(anyhow_err)?;
            *stage = Stage::Pending(work);
        }
        Ok(())
    }
    fn poll(stage: &mut Stage) -> R<()> {
        if let Stage::Pending(task) = stage
            && let Some(rows) = task.try_take().map_err(anyhow_err)?
        {
            *stage = Stage::Ready(rows.into());
        }
        Ok(())
    }
    pub(super) fn status(&self) -> R<Option<i32>> {
        let mut stage = self
            .0
            .lock()
            .map_err(|_| host("renderer preparation lock"))?;
        Self::poll(&mut stage)?;
        Ok(match &*stage {
            Stage::Idle => None,
            Stage::Pending(_) => Some(-1),
            Stage::Ready(rows) => Some(i32::from(!rows.is_empty())),
        })
    }
    pub(super) fn submitted(&self, objects: &[Item], filter: &Filter) -> R<Arc<[usize]>> {
        let mut stage = self
            .0
            .lock()
            .map_err(|_| host("renderer preparation lock"))?;
        Self::poll(&mut stage)?;
        if let Stage::Ready(rows) = &*stage {
            return Ok(rows.clone());
        }
        // A caller can submit immediately after requesting preparation.
        // Do not block the owner or a browser worker on its own executor.
        if let Stage::Pending(task) = &*stage {
            task.cancel()
        }
        let rows: Arc<[usize]> = filter.select(objects).into();
        *stage = Stage::Ready(rows.clone());
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::bind::srp::context::RenderTypeKey;
    use glam::Vec3;
    #[test]
    fn prepare_visibility_retains_order_and_disjoint_shadow_sets() -> anyhow::Result<()> {
        let item = |id, layer, queue| Item {
            id,
            layer,
            render_mask: 1,
            center: Vec3::new(id as f32, 0., 0.),
            extents: Vec3::ONE,
            casts: id != 2,
            lights: vec![3],
            probes: vec![],
            queue,
        };
        let items: Arc<[Item]> = vec![
            item(2, 0, 2000),
            item(4, 1, 2000),
            item(3, 0, 2000),
            item(1, 0, 3000),
        ]
        .into();
        let draw = Filter::Draw(DrawRequest {
            handle: 1,
            flags: 6,
            origin: Vec3::ZERO,
            queues: (1999, 2001),
            layers: 1,
            render_mask: 1,
            override_id: 0,
            states: Default::default(),
            keyed: RenderTypeKey::Tag,
            modes: vec![],
        });
        let pool = TaskPool::new("srp-test", 1, 4)?;
        for (filter, want) in [
            (draw, vec![2, 0]),
            (Filter::Shadow(3), vec![1, 2, 3]),
            (Filter::Shadow(2), vec![]),
        ] {
            let prepared = Preparation::default();
            assert_eq!(prepared.status()?, None);
            prepared.start(&pool, items.clone(), filter.clone())?;
            prepared.start(&pool, items.clone(), filter.clone())?;
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while prepared.status()? == Some(-1) {
                assert!(std::time::Instant::now() < until);
                std::thread::yield_now();
            }
            assert_eq!(prepared.status()?, Some(i32::from(!want.is_empty())));
            let rows = prepared.submitted(&items, &filter)?;
            assert_eq!(&*rows, want.as_slice());
            assert!(Arc::ptr_eq(&rows, &prepared.submitted(&items, &filter)?));
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires original UnityEngine modules"]
fn original_renderer_list_preparation() -> anyhow::Result<()> {
    use super::{Cull, context::RenderTypeKey, modern::RendererList, named};
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::{Runtime, Value, value::ManagedByRef};
    use glam::{Mat4, Vec3};
    const CTX: &str = "UnityEngine.Rendering.ScriptableRenderContext";
    const ROW: &str = "UnityEngine.Rendering.RendererList";
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.is_file() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, CTX)?;
    let row = e.managed_type(&vm, ROW)?;
    let context = named(&e, &mut vm, CTX, &[("m_Ptr", Value::NativeInt(17))])?;
    let boxed = vm.box_value(context, &ty)?.as_object()?;
    let _root = vm.root(boxed)?;
    let ctx = Value::ByRef(ManagedByRef::Boxed(boxed));
    let mut lt = vm.builtin("System.Collections.Generic.List`1");
    lt.generic_args = vec![row].into();
    let mut handles = vec![];
    {
        let mut g = e.gfx()?;
        g.srp.epoch = 17;
        g.srp.running = true;
        let visible = Item {
            id: 9,
            layer: 0,
            queue: 2000,
            center: Vec3::ZERO,
            render_mask: 1,
            extents: Vec3::ONE,
            casts: false,
            lights: vec![],
            probes: vec![],
        };
        let key = g.srp.insert(Cull {
            camera: 1,
            vp: Mat4::IDENTITY,
            origin: Vec3::ZERO,
            far: 30.,
            lights: vec![],
            objects: vec![visible].into(),
            map: vec![],
            probes: vec![],
            probe_map: vec![],
        })?;
        for (index, layers) in [(0, 1), (1, 2)] {
            g.srp.lists.push(RendererList::Draw(
                DrawRequest {
                    handle: key,
                    flags: 0,
                    origin: Vec3::ZERO,
                    queues: (0, 3000),
                    layers,
                    render_mask: 1,
                    override_id: 0,
                    states: Default::default(),
                    keyed: RenderTypeKey::Tag,
                    modes: vec![],
                },
                Default::default(),
            ));
            handles.push(named(
                &e,
                &mut vm,
                ROW,
                &[
                    ("context", Value::NativeInt(17)),
                    ("frame", Value::I32(17)),
                    ("index", Value::I32(index)),
                ],
            )?);
        }
    }
    let prep = vm.find_method(ty.assembly, CTX, "PrepareRendererListsAsync", 1)?;
    let query = vm.find_method(ty.assembly, CTX, "QueryRendererListStatus", 1)?;
    let list = vm.new_list(&lt, handles.clone())?;
    vm.invoke(prep, &[ctx.clone(), Value::Object(list)])?;
    for (i, h) in handles.iter().enumerate() {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let v = vm
                .invoke(query.clone(), &[ctx.clone(), h.clone()])?
                .unwrap()
                .as_i32()?;
            if v != -1 {
                assert_eq!(v, 1 - i as i32);
                break;
            }
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        let g = e.gfx()?;
        let RendererList::Draw(_, job) = &g.srp.lists[i] else {
            unreachable!()
        };
        assert_eq!(job.status()?, Some(1 - i as i32));
    }
    e.gfx()?.srp.epoch += 1;
    assert_eq!(
        vm.invoke(query, &[ctx, handles.remove(0)])?
            .unwrap()
            .as_i32()?,
        -2
    );
    Ok(())
}
