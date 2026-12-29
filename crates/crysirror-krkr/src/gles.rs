// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkrgles 84b98bf21d8be6899c8a8abc4f4acd17f5688463, GLES.cpp.
//! Capture records immutable frame inputs in the callback. Only the worker
//! touches destination pixels. Native GL entry points are never exposed.
mod effects;
use crate::natives::{Rt, object_arg, this_of};
use crysirror_image::texture_batch::{self, Blend, Command, Draw};
use crysirror_tasks::{Task, TaskPool};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{Closure, ObjectHandle as H, Variant as V},
};
use std::{collections::BTreeMap, sync::Arc};

type Texture = ([u32; 2], Arc<[u8]>);
enum Captured {
    Puppet(crysirror_puppet::cpu_snapshot::MeshSnapshot),
    Scene(
        crysirror_scene::primitive_scene::Scene,
        Vec<crysirror_scene::primitive_scene::Material>,
    ),
    /// Draws in place with the target group's stencil plane; gets the clip rectangle.
    Paint(Box<Painter>),
}
pub(crate) type Painter =
    dyn Fn(texture_batch::Paint, Option<[i32; 4]>) -> anyhow::Result<()> + Send + Sync;
struct Capture {
    owner: H,
    target: H,
    draws: Vec<Command>,
    stack: Vec<bool>,
    meshes: Vec<(usize, Captured, Option<[i32; 4]>)>,
    size: [u32; 2],
    clip: Option<[i32; 4]>,
    bytes: usize,
}
#[derive(Default)]
pub(crate) struct State {
    textures: BTreeMap<usize, Texture>,
    active: Option<Capture>,
    current: Option<H>,
    pool: Option<TaskPool>,
    pending: Option<(H, [u32; 2], Task<Vec<u8>>)>,
}
impl State {
    pub(crate) fn roots(&self, out: &mut Vec<H>) {
        if let Some((h, _, _)) = &self.pending {
            out.push(*h)
        }
        if let Some(c) = &self.active {
            out.extend([c.owner, c.target])
        }
    }
    pub(crate) fn invalidate(&mut self, h: H) {
        self.textures.remove(&h.0);
        if self.current == Some(h) {
            self.current = None
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|(target, _, _)| *target == h)
        {
            self.pending = None
        }
    }
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("GLESAdaptor: {e}"))
}
fn arg(a: &[V], i: usize) -> Result<&V> {
    a.get(i).ok_or_else(TjsError::bad_param_count)
}
fn object(a: &[V]) -> Result<H> {
    a.first()
        .and_then(object_arg)
        .ok_or_else(|| err("missing object"))
}
fn value(rt: &Rt, h: H, k: &str) -> Result<i64> {
    rt.object_member(h, k).to_integer()
}
fn size(rt: &Rt, h: H) -> Result<[u32; 2]> {
    let w = u32::try_from(value(rt, h, "__screenWidth")?).map_err(err)?;
    let height = u32::try_from(value(rt, h, "__screenHeight")?).map_err(err)?;
    crysirror_image::rgba_len(w, height).map_err(err)?;
    Ok([w, height])
}
fn record(rt: &mut Rt, h: H) -> Result<&mut Capture> {
    rt.host_mut()
        .gles
        .active
        .as_mut()
        .filter(|c| c.owner == h)
        .ok_or_else(|| err("drawing requires capture"))
}
fn blend(n: i64) -> Result<Blend> {
    Ok(match n {
        0 | 1 => Blend::Replace,
        2 => Blend::Alpha,
        3 => Blend::Add,
        4 => Blend::AddAlpha,
        5 => Blend::Subtract,
        6 => Blend::Multiply,
        7 => Blend::Min,
        8 => Blend::Max,
        9 => Blend::Screen,
        // ApplyBlendMode treats every other value as bmAlpha.
        _ => Blend::Alpha,
    })
}
fn draw(rt: &mut Rt, h: H, a: &[V], copy: bool) -> Result<V> {
    let src = object(a)?;
    let n = |i| -> Result<f32> { Ok(arg(a, i)?.to_real()? as f32) };
    // The plug-in maps x'=ax+by+tx and y'=cx+dy+ty.
    let matrix = if copy {
        [1., 0., 0., 1., n(1)?, n(2)?]
    } else {
        [n(1)?, n(3)?, n(2)?, n(4)?, n(5)?, n(6)?]
    };
    crysirror_image::vector_geometry::validate_affine(matrix).map_err(err)?;
    let opacity = if copy {
        255
    } else {
        a.get(7)
            .map(V::to_integer)
            .transpose()?
            .unwrap_or(255)
            .clamp(0, 255) as u8
    };
    let blend = blend(value(rt, h, "__blendMode")?)?;
    let (size, source) = if let Some(tex) = rt.host().gles.textures.get(&src.0) {
        tex.clone()
    } else {
        crate::province_ex::pixels(rt, src, "GLESAdaptor.drawLayer")?
    };
    let c = record(rt, h)?;
    if c.draws.len() >= 1024 || c.bytes + source.len() > 128 << 20 {
        return Err(err("capture input limit"));
    }
    c.bytes += source.len();
    c.draws.push(Command::Draw(Draw {
        size,
        source,
        matrix,
        blend,
        opacity,
        clip: c.clip,
    }));
    Ok(V::Void)
}
fn capture(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let owner = this_of(rt, t, "capture")?;
    let target = object(&a)?;
    rt.host().layer(target)?;
    let [w, h] = size(rt, owner)?;
    let arg2 = a.get(2).cloned().unwrap_or(V::Void);
    let [alpha, r, g, b] =
        (a.get(3).map(V::to_integer).transpose()?.unwrap_or(0) as u32).to_be_bytes();
    if !rt.host().can_suspend || rt.host().gles.active.is_some() || rt.host().gles.pending.is_some()
    {
        return Err(err("nested or non-resumable capture"));
    }
    let state = &mut rt.host_mut().gles;
    state.current = Some(owner);
    state.active = Some(Capture {
        owner,
        target,
        draws: vec![],
        stack: vec![],
        meshes: vec![],
        size: [w, h],
        clip: None,
        bytes: 0,
    });
    let prev = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let result = match a.get(1) {
        None | Some(V::Void | V::Null) => Ok(V::Void),
        Some(cb) => {
            let cb = match cb {
                V::Closure(c) if c.this_obj.is_none() => {
                    V::Closure(Closure::new(c.object, Some(owner)))
                }
                V::Object(f) => V::Closure(Closure::new(*f, Some(owner))),
                _ => cb.clone(),
            };
            rt.call_function(cb, vec![V::Integer(w.into()), V::Integer(h.into()), arg2])
        }
    };
    rt.host_mut().can_suspend = prev;
    let batch = rt
        .host_mut()
        .gles
        .active
        .take()
        .ok_or_else(|| err("capture cancelled"))?;
    result?;
    // unwindEffects discards groups left open by the callback.
    if !rt.object_valid(owner) || !rt.object_valid(target) {
        return Err(err("capture object invalidated"));
    }
    let straight = value(rt, owner, "__unpremultiply")? != 0;
    let state = &mut rt.host_mut().gles;
    if state.pool.is_none() {
        state.pool = Some(TaskPool::new("krkr.capture", 1, 1).map_err(err)?);
    }
    let permit = state.pool.as_ref().unwrap().reserve().map_err(err)?;
    let task = permit
        .spawn(move |cancel| {
            let mut draws = batch.draws;
            for (i, mesh, clip) in batch.meshes {
                let img = match mesh {
                    Captured::Puppet(mesh) => {
                        draws.insert(
                            i,
                            Command::Backdrop(Box::new(move |size, target, check| {
                                let img = mesh.render_over(size, target, check)?;
                                Ok(Draw {
                                    size,
                                    source: img.rgba.into(),
                                    matrix: [1., 0., 0., 1., 0., 0.],
                                    opacity: 255,
                                    blend: Blend::Alpha,
                                    clip,
                                })
                            })),
                        );
                        continue;
                    }
                    Captured::Paint(f) => {
                        draws.insert(i, Command::Paint(Box::new(move |p| f(p, clip))));
                        continue;
                    }
                    Captured::Scene(scene, materials) => {
                        scene.render_with_materials([w, h], &materials, &|| cancel.check())?
                    }
                };
                draws.insert(
                    i,
                    Command::Draw(Draw {
                        size: [w, h],
                        source: img.rgba.into(),
                        matrix: [1., 0., 0., 1., 0., 0.],
                        opacity: 255,
                        blend: Blend::Alpha,
                        clip,
                    }),
                );
            }
            texture_batch::render_commands([w, h], [r, g, b, alpha], &draws, straight, &|| {
                cancel.check()
            })
        })
        .map_err(err)?;
    state.pending = Some((target, [w, h], task));
    rt.request_suspend();
    Ok(V::Void)
}
pub(crate) fn poll(rt: &mut Rt) -> anyhow::Result<bool> {
    let Some((target, size, mut job)) = rt.host_mut().gles.pending.take() else {
        return Ok(true);
    };
    let Some(rgba) = job.try_take()? else {
        rt.host_mut().gles.pending = Some((target, size, job));
        return Ok(false);
    };
    crate::psbfile_plugin::defer_rgba(rt, target, size, rgba)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let l = rt
        .host_mut()
        .layer_mut(target)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    l.width = size[0].into();
    l.height = size[1].into();
    l.dirty = true;
    Ok(true)
}
fn adaptor(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let window = object(&a)?;
    if !rt.host().windows.contains_key(&window.0) {
        return Err(err("expected Window"));
    }
    let h = t
        .map(|h| rt.bound_this(h).unwrap_or(h))
        .filter(|h| *h != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(h, "GLESAdaptor");
    rt.set_object_member(h, "__window", V::Object(window));
    for (key, prop, default) in [
        ("__screenWidth", "screenWidth", 32),
        ("__screenHeight", "screenHeight", 32),
        ("__blendMode", "blendMode", 2),
        ("__unpremultiply", "unpremultiply", 0),
    ] {
        rt.set_object_member(h, key, V::Integer(default));
        rt.register_object_native_property(
            h,
            prop,
            move |rt, t| Ok(rt.object_member(this_of(rt, t, prop)?, key)),
            move |rt, t, v| {
                let h = this_of(rt, t, prop)?;
                let n = v.to_integer()?;
                match prop {
                    "blendMode" => {
                        blend(n)?;
                    }
                    "unpremultiply" => {}
                    _ => {
                        let mut dims = size(rt, h)?;
                        dims[usize::from(prop == "screenHeight")] =
                            u32::try_from(n).map_err(err)?;
                        crysirror_image::rgba_len(dims[0], dims[1]).map_err(err)?;
                    }
                }
                rt.set_object_member(h, key, V::Integer(n));
                Ok(())
            },
        );
    }
    rt.register_object_native(h, "capture", capture);
    effects::install(rt, h);
    for name in [
        "setScreenSize",
        "makeCurrent",
        "copyLayer",
        "drawLayer",
        "setClipRect",
        "clearClipRect",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, name)?;
            match name {
                "makeCurrent" => rt.host_mut().gles.current = Some(h),
                "setScreenSize" => {
                    let dim = |i| u32::try_from(arg(&a, i)?.to_integer()?).map_err(err);
                    let (w, height) = (dim(0)?, dim(1)?);
                    crysirror_image::rgba_len(w, height).map_err(err)?;
                    rt.set_object_member(h, "__screenWidth", V::Integer(w.into()));
                    rt.set_object_member(h, "__screenHeight", V::Integer(height.into()));
                }
                "clearClipRect" => record(rt, h)?.clip = None,
                "setClipRect" => {
                    let n = |i| i32::try_from(arg(&a, i)?.to_integer()?).map_err(err);
                    record(rt, h)?.clip = Some([n(0)?, n(1)?, n(2)?, n(3)?]);
                }
                _ => return draw(rt, h, &a, name == "copyLayer"),
            }
            Ok(V::Void)
        });
    }
    Ok(V::Object(h))
}
pub(crate) fn texture(rt: &mut Rt, t: Option<H>, _: Vec<V>) -> Result<V> {
    let h = t
        .map(|h| rt.bound_this(h).unwrap_or(h))
        .filter(|h| *h != rt.global_handle())
        .unwrap_or_else(|| rt.alloc_ordinary_object());
    rt.add_object_class_info(h, "GLESTexture");
    rt.register_object_native(h, "load", |rt: &mut Rt, t, a: Vec<V>| {
        let h = this_of(rt, t, "load")?;
        let tex = crate::province_ex::pixels(rt, object(&a)?, "GLESTexture.load")?;
        let textures = &mut rt.host_mut().gles.textures;
        let used = textures
            .iter()
            .filter(|(k, _)| **k != h.0)
            .map(|(_, (_, s))| s.len())
            .sum::<usize>();
        if used + tex.1.len() > 128 << 20 || (textures.len() >= 512 && !textures.contains_key(&h.0))
        {
            return Err(err("texture limit"));
        }
        textures.insert(h.0, tex);
        Ok(V::Void)
    });
    for (i, name) in ["width", "height"].into_iter().enumerate() {
        rt.register_object_native_property(
            h,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                Ok(V::Integer(
                    rt.host()
                        .gles
                        .textures
                        .get(&h.0)
                        .map_or(0, |(s, _)| s[i].into()),
                ))
            },
            |_, _, _| Err(err("read-only texture property")),
        );
    }
    Ok(V::Object(h))
}
pub(crate) fn install(rt: &mut Rt) {
    let ad = rt.alloc_native_constructor(adaptor);
    let tex = rt.alloc_native_constructor(texture);
    for (h, name) in [(ad, "GLESAdaptor"), (tex, "GLESTexture")] {
        rt.add_object_class_info(h, name);
        rt.set_global_member(name, V::Object(h));
    }
}

/// `EffectCommand` lists compiled into effect stages (shared with
/// `Canvas.endEffect`).
pub(crate) fn effect_stages(rt: &Rt, a: &[V]) -> Result<Vec<crysirror_image::texture_batch::gl_effect::Stage>> {
    effects::commands(rt, a)
}
pub(crate) fn active(rt: &Rt) -> Option<(H, [u32; 2])> {
    rt.host().gles.active.as_ref().map(|c| (c.owner, c.size))
}
pub(crate) fn mesh(
    rt: &mut Rt,
    snapshot: crysirror_puppet::cpu_snapshot::MeshSnapshot,
) -> Result<()> {
    enqueue(rt, Captured::Puppet(snapshot))
}
/// A 2D mesh batch (`TVPGpuDrawMesh2D`) drawn at this point of the capture.
pub(crate) fn paint(rt: &mut Rt, f: Box<Painter>) -> Result<()> {
    enqueue(rt, Captured::Paint(f))
}
pub(crate) fn scene(
    rt: &mut Rt,
    scene: crysirror_scene::primitive_scene::Scene,
    materials: Vec<crysirror_scene::primitive_scene::Material>,
) -> Result<()> {
    enqueue(rt, Captured::Scene(scene, materials))
}
pub(crate) fn snapshot(rt: &Rt, h: H) -> Result<crysirror_puppet::cpu_snapshot::SnapshotTexture> {
    let (size, rgba) = rt
        .host()
        .gles
        .textures
        .get(&h.0)
        .cloned()
        .ok_or_else(|| err("texture not loaded"))?;
    Ok(crysirror_puppet::cpu_snapshot::SnapshotTexture { size, rgba })
}
fn enqueue(rt: &mut Rt, snapshot: Captured) -> Result<()> {
    let c = rt
        .host_mut()
        .gles
        .active
        .as_mut()
        .ok_or_else(|| err("no active capture"))?;
    let bytes = c.size[0] as usize * c.size[1] as usize * 4;
    let index = c.draws.len() + c.meshes.len();
    if index >= 1024 || c.meshes.len() >= 64 || c.bytes + bytes > 128 << 20 {
        return Err(err("mesh capture budget"));
    }
    c.bytes += bytes;
    c.meshes.push((index, snapshot, c.clip));
    Ok(())
}
