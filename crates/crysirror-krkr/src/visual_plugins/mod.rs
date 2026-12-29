// SPDX-License-Identifier: MPL-2.0
//! Client-local model loading and offscreen presentation. Jobs only receive
//! scoped storage and immutable parameters. The VM publishes the completed asset.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod clip;
pub(crate) mod efk;
pub(crate) mod live;
pub(crate) mod livliv;
pub(crate) mod three;
use crate::natives::{Rt, object_arg, this_of};
use anyhow::{Context, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use crysirror_puppet::{
    PuppetFrame,
    cpu_snapshot::{MeshSnapshot, SnapshotTexture},
};
use crysirror_tasks::{Task, TaskPool};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use std::{collections::BTreeMap, sync::Arc};

type Publish = Box<dyn FnOnce(&mut Rt, H) -> Result<()> + Send>;
#[derive(Default)]
pub(crate) struct State {
    pool: Option<TaskPool>,
    pending: Option<(H, Task<Publish>)>,
    #[cfg(not(target_arch = "wasm32"))]
    clips: BTreeMap<usize, clip::Open>,
    efk: efk::Effects,
    livliv: BTreeMap<usize, livliv::LivLiv>,
    live: BTreeMap<usize, live::Player>,
}
impl State {
    pub(crate) fn invalidate(&mut self, h: H) {
        #[cfg(not(target_arch = "wasm32"))]
        self.clips.remove(&h.0);
        self.efk.remove(h);
        self.livliv.remove(&h.0);
        self.live.remove(&h.0);
        if self.pending.as_ref().is_some_and(|p| p.0 == h) {
            self.pending = None;
        }
    }
    pub(crate) fn roots(&self, out: &mut Vec<H>) {
        if let Some((h, _)) = &self.pending {
            out.push(*h)
        }
    }
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn arg(a: &[V], i: usize) -> Result<&V> {
    a.get(i).ok_or_else(TjsError::bad_param_count)
}
fn num(a: &[V], i: usize) -> Result<f64> {
    let n = arg(a, i)?.to_real()?;
    if !n.is_finite() || n.abs() > 1e8 {
        return Err(err("non-finite or excessive numeric argument"));
    }
    Ok(n)
}
fn text(a: &[V], i: usize) -> Result<String> {
    arg(a, i)?.to_tjs_string()
}
fn obj(a: &[V], i: usize) -> Result<H> {
    object_arg(arg(a, i)?).ok_or_else(|| err("expected object"))
}
fn instance(rt: &mut Rt, t: Option<H>, name: &str) -> H {
    let h = t
        .map(|h| rt.bound_this(h).unwrap_or(h))
        .filter(|h| *h != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(h, name);
    h
}
fn dict(rt: &mut Rt, fields: &[(&str, V)]) -> V {
    let h = rt.alloc_dictionary_object();
    for (k, v) in fields {
        rt.set_object_member(h, *k, v.clone());
    }
    V::Object(h)
}
fn array(rt: &mut Rt, values: impl IntoIterator<Item = V>) -> V {
    V::Object(rt.alloc_array_object(values.into_iter().collect()))
}
fn scene_size(rt: &Rt, h: H) -> Result<[u32; 2]> {
    let (owner, size) =
        crate::gles::active(rt).ok_or_else(|| err("render requires GLESAdaptor.capture"))?;
    let device = rt
        .object_member(h, "__device")
        .object_handle()
        .ok_or_else(|| err("missing scene device"))?;
    if !rt.object_valid(device)
        || !rt.object_member(device, "__scene").is_truthy()
        || rt.object_member(device, "__context").object_handle() != Some(owner)
    {
        return Err(err("device scene is not active on this target"));
    }
    Ok(size)
}
fn device(rt: &mut Rt, h: H, a: &[V]) -> Result<()> {
    let ctx = obj(a, 0)?;
    rt.set_object_member(h, "__context", V::Object(ctx));
    rt.register_object_native(h, "onBeginScene", |rt: &mut Rt, t, a: Vec<V>| {
        let h = this_of(rt, t, "onBeginScene")?;
        let (owner, size) = crate::gles::active(rt).ok_or_else(|| err("scene requires capture"))?;
        if rt.object_member(h, "__context").object_handle() != Some(owner)
            || [num(&a, 0)? as u32, num(&a, 1)? as u32] != size
        {
            return Err(err("scene target mismatch"));
        }
        rt.host_mut().visuals.efk.reset_stats(h);
        rt.set_object_member(h, "__scene", V::Integer(1));
        for (k, n) in ["surfaceWidth", "surfaceHeight"].into_iter().zip(size) {
            rt.set_object_member(h, k, V::Integer(n.into()));
        }
        Ok(V::Void)
    });
    rt.register_object_native(h, "onEndScene", |rt: &mut Rt, t, _| {
        let h = this_of(rt, t, "onEndScene")?;
        rt.set_object_member(h, "__scene", V::Integer(0));
        Ok(V::Void)
    });
    Ok(())
}
fn submit(
    rt: &mut Rt,
    h: H,
    work: impl FnOnce(crysirror_tasks::Cancellation) -> anyhow::Result<Publish> + Send + 'static,
) -> Result<V> {
    if !rt.host().can_suspend || rt.host().visuals.pending.is_some() {
        return Err(err("model loading requires a resumable owner"));
    }
    let state = &mut rt.host_mut().visuals;
    if state.pool.is_none() {
        state.pool = Some(TaskPool::new("krkr.assets", 1, 1).map_err(err)?);
    }
    state.pending = Some((h, state.pool.as_ref().unwrap().spawn(work).map_err(err)?));
    rt.request_suspend();
    Ok(V::Void)
}
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    let Some((h, mut task)) = rt.host_mut().visuals.pending.take() else {
        return Ok(true);
    };
    let Some(apply) = task.try_take()? else {
        rt.host_mut().visuals.pending = Some((h, task));
        return Ok(false);
    };
    if rt.object_valid(h) {
        apply(rt, h).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    Ok(true)
}
struct Files {
    storage: Arc<dyn ClientStorage>,
    path: String,
    zip: Option<Vec<u8>>,
    budget: usize,
    cancel: crysirror_tasks::Cancellation,
}
impl Files {
    fn open(
        source: (Arc<dyn ClientStorage>, String),
        suffix: &str,
        cancel: crysirror_tasks::Cancellation,
    ) -> anyhow::Result<(Self, Vec<u8>)> {
        let (storage, path) = source;
        let mut f = Self {
            storage,
            path,
            zip: None,
            budget: 256 << 20,
            cancel,
        };
        let mut data = f.read_path(&f.path.clone())?;
        if crysirror_resource::zip::is_zip(&data) {
            let z = crysirror_resource::zip::Archive::parse(&data)?;
            let e = z
                .entries()
                .iter()
                .find(|e| e.name.to_ascii_lowercase().ends_with(suffix))
                .context("no model entry in package")?;
            f.path = e.name.clone();
            f.zip = Some(data);
            data = f.read_path(&f.path.clone())?;
        }
        Ok((f, data))
    }
    /// A package whose root is the folder of its shallowest `name` entry
    /// (a ZIP), or the folder of `name` itself.
    fn open_root(
        source: (Arc<dyn ClientStorage>, String),
        name: &str,
        cancel: crysirror_tasks::Cancellation,
    ) -> anyhow::Result<(Self, Vec<u8>)> {
        let (storage, path) = source;
        let mut f = Self { storage, path, zip: None, budget: 768 << 20, cancel };
        let data = f.read_path(&f.path.clone())?;
        if !crysirror_resource::zip::is_zip(&data) {
            return Ok((f, data));
        }
        let z = crysirror_resource::zip::Archive::parse(&data)?;
        let root = z
            .entries()
            .iter()
            .filter(|e| e.name.rsplit('/').next() == Some(name))
            .min_by_key(|e| e.name.len())
            .map(|e| e.name.clone())
            .with_context(|| format!("it has no {name}"))?;
        f.path = root;
        f.zip = Some(data);
        let json = f.read_path(&f.path.clone())?;
        Ok((f, json))
    }
    fn read_path(&mut self, path: &str) -> anyhow::Result<Vec<u8>> {
        self.cancel.check()?;
        let limit = self.budget.min(128 << 20);
        let bytes = if let Some(data) = &self.zip {
            let z = crysirror_resource::zip::Archive::parse(data)?;
            z.read(
                z.find_ignore_case(path)
                    .context("missing archived model resource")?,
                limit,
            )?
        } else {
            let key = VfsPath::new(Mount::Asset, path).map_err(|e| anyhow::anyhow!("{e}"))?;
            let stream = self
                .storage
                .open_read(&key)
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let len = usize::try_from(stream.len().map_err(|e| anyhow::anyhow!("{e}"))?)?;
            ensure!(len <= limit, "model resource byte limit");
            let mut out = vec![0; len];
            let mut at = 0;
            while at < len {
                self.cancel.check()?;
                let end = (at + 65536).min(len);
                let n = stream
                    .read_at(at as u64, &mut out[at..end])
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                ensure!(n > 0 && n <= end - at, "short model resource read");
                at += n;
            }
            out
        };
        self.budget = self
            .budget
            .checked_sub(bytes.len())
            .context("model byte limit")?;
        Ok(bytes)
    }
    fn read(&mut self, name: &str) -> anyhow::Result<Vec<u8>> {
        let relative = name.replace('\\', "/");
        ensure!(
            !relative.starts_with('/') && !relative.contains([':', '\0']) && relative.len() <= 2048,
            "invalid model relative path"
        );
        let mut parts: Vec<_> = self.path.split('/').collect();
        parts.pop();
        for piece in relative.split('/') {
            match piece {
                "" | "." => (),
                ".." => {
                    ensure!(parts.pop().is_some(), "model path escapes mount");
                }
                s => parts.push(s),
            }
        }
        let path = parts.join("/");
        self.read_path(&path)
    }
    fn texture(&mut self, name: &str) -> anyhow::Result<SnapshotTexture> {
        let image = crysirror_image::decode_standard(&self.read(name)?)?;
        self.budget = self
            .budget
            .checked_sub(image.rgba.len())
            .context("model texture budget")?;
        Ok(SnapshotTexture {
            size: [image.width, image.height],
            rgba: image.rgba.into(),
        })
    }
}
fn publish(rt: &mut Rt, frame: PuppetFrame, textures: Vec<SnapshotTexture>) -> Result<V> {
    let mesh = MeshSnapshot::new(frame, textures).map_err(err)?;
    crate::gles::mesh(rt, mesh)?;
    Ok(V::Void)
}
