// SPDX-License-Identifier: MPL-2.0
//! wamsoft/krkreffekseer cf554e427fb692d199c8ed6b0d2bce8402bd4e00.
//! Orthographic sprite/model batches. Effects that require a material shader,
//! depth sampling, distortion or sound need separate host services.
use super::*;
use crysirror_effekseer::{
    Effect,
    manager::{LoadedEffect, Manager},
    math::Mat43,
    render_common::AlphaBlend,
};
use crysirror_puppet::{FramePart, PartBlend};

struct Asset {
    effect: Arc<LoadedEffect>,
    textures: Vec<SnapshotTexture>,
    names: Vec<String>,
    filename: String,
    mag: f32,
}
struct Device {
    manager: Manager,
    updating: bool,
    capacity: usize,
    squares: usize,
    calls: usize,
    vertices: usize,
}
impl Device {
    fn new(capacity: usize, squares: usize) -> Self {
        Self {
            manager: Manager::new(capacity),
            capacity,
            squares,
            updating: false,
            calls: 0,
            vertices: 0,
        }
    }
    fn finish(&mut self) -> Result<()> {
        let sounds = self.manager.take_sounds();
        self.manager.take_sound_stops();
        if !sounds.is_empty() {
            return Err(err("Effekseer sound playback is unavailable"));
        }
        self.manager.check_finite().map_err(err)
    }
}
#[derive(Default)]
pub(super) struct Effects {
    devices: BTreeMap<usize, Device>,
    assets: BTreeMap<usize, Arc<Asset>>,
    playing: BTreeMap<usize, (usize, i32)>,
}
impl Effects {
    fn stop(&mut self, h: H) {
        if let Some((dev, id)) = self.playing.remove(&h.0)
            && let Some(d) = self.devices.get_mut(&dev)
        {
            d.manager.stop(id);
        }
    }
    pub(super) fn remove(&mut self, h: H) {
        self.stop(h);
        self.assets.remove(&h.0);
        if self.devices.remove(&h.0).is_some() {
            self.playing.retain(|_, (d, _)| *d != h.0);
        }
    }
    pub(super) fn reset_stats(&mut self, h: H) {
        if let Some(d) = self.devices.get_mut(&h.0) {
            d.calls = 0;
            d.vertices = 0;
        }
    }
    fn dev(&mut self, h: H) -> Result<&mut Device> {
        self.devices
            .get_mut(&h.0)
            .ok_or_else(|| err("EffekseerDevice is invalid"))
    }
    fn running(&self, h: H) -> Option<i32> {
        let (dev, id) = *self.playing.get(&h.0)?;
        self.devices.get(&dev)?.manager.exists(id).then_some(id)
    }
}
fn load(rt: &mut Rt, h: H, a: &[V]) -> Result<V> {
    let filename = text(a, 0)?;
    let mag = if matches!(a.get(1), None | Some(V::Void)) {
        1.
    } else {
        num(a, 1)? as f32
    };
    if mag <= 0. {
        return Err(err("invalid magnification"));
    }
    let entry = if matches!(a.get(2), None | Some(V::Void)) {
        ".efkefc".into()
    } else {
        text(a, 2)?.to_ascii_lowercase()
    };
    let source = rt.host().storage()?.model_source(&filename).map_err(err)?;
    submit(rt, h, move |cancel| {
        let (mut files, data) = Files::open(source, &entry, cancel)?;
        let mut effect = LoadedEffect::new(Effect::load(&data, mag)?);
        let paths = &effect.effect.paths;
        ensure!(
            paths.images.len() <= 128 && paths.models.len() <= 128 && paths.curves.len() <= 128,
            "effect resource budget"
        );
        ensure!(
            paths.sounds.is_empty(),
            "Effekseer sound resources are unavailable"
        );
        for (i, n) in paths.models.iter().enumerate() {
            effect.models[i] = Some(Arc::new(crysirror_effekseer::model::Model::load(
                &files.read(n)?,
            )?));
        }
        for (i, n) in paths.curves.iter().enumerate() {
            effect.curves[i] = Some(crysirror_effekseer::nurbs::Curve::load(&files.read(n)?)?);
        }
        let mut names = paths.images.clone();
        let mut textures = names
            .iter()
            .map(|n| files.texture(n))
            .collect::<anyhow::Result<Vec<_>>>()?;
        textures.push(SnapshotTexture {
            size: [1, 1],
            rgba: Arc::from([255u8; 4]),
        });
        names.push("__white".into());
        let asset = Arc::new(Asset {
            effect: Arc::new(effect),
            textures,
            names,
            filename,
            mag,
        });
        Ok(Box::new(move |rt: &mut Rt, h: H| {
            let e = &mut rt.host_mut().visuals.efk;
            if e.assets.len() >= 64 && !e.assets.contains_key(&h.0) {
                return Err(err("effect limit"));
            }
            e.stop(h);
            e.assets.insert(h.0, asset);
            rt.set_object_member(h, "__effect", V::Null);
            Ok(())
        }))
    })
}
fn device_id(rt: &Rt, h: H) -> Result<H> {
    rt.object_member(h, "__device")
        .object_handle()
        .ok_or_else(|| err("missing Effekseer device"))
}
fn delta(rt: &Rt, h: H, a: &[V]) -> Result<f32> {
    let fps = rt.object_member(h, "frameRate").to_real()?;
    let n = num(a, 0)? * fps / 1000.;
    if !(0.0..=6000.).contains(&n) {
        return Err(err("invalid Effekseer frame delta"));
    }
    Ok(n as f32)
}
fn get(rt: &Rt, h: H, n: &str) -> Result<f32> {
    Ok(rt.object_member(h, &format!("__{n}")).to_real()? as f32)
}
fn apply(rt: &mut Rt, h: H) -> Result<()> {
    let Some(id) = rt.host().visuals.efk.running(h) else {
        return Ok(());
    };
    let dev = device_id(rt, h)?;
    let v = |n| get(rt, h, n);
    let (sn, cs) = v("angle")?.to_radians().sin_cos();
    let (zx, zy, x, y, z) = (v("zoomX")?, v("zoomY")?, v("left")?, v("top")?, v("z")?);
    let scale = v("renderScale")?;
    let (a, b, c, d) = (
        v("m11")? * scale,
        v("m12")? * scale,
        v("m21")? * scale,
        v("m22")? * scale,
    );
    let m = Mat43 {
        m: [
            [zx * (a * cs + b * sn), -zx * (c * cs + d * sn), 0.],
            [zy * (a * sn - b * cs), zy * (-c * sn + d * cs), 0.],
            [0., 0., 1.],
            [a * x + b * y + v("m13")?, -(c * x + d * y + v("m23")?), z],
        ],
    };
    let m = Mat43::rotation_x(v("rx")?.to_radians())
        .mul(&Mat43::rotation_y(v("ry")?.to_radians()))
        .mul(&m);
    let (speed, paused, shown, disabled) = (
        v("speed")?,
        v("paused")? != 0.,
        v("shown")? != 0.,
        v("spawnDisabled")? != 0.,
    );
    let [alpha, r, g, b] = (rt.object_member(h, "__color").to_integer()? as u32).to_be_bytes();
    let mgr = &mut rt.host_mut().visuals.efk.dev(dev)?.manager;
    mgr.set_matrix(id, m);
    mgr.set_speed(id, speed);
    mgr.set_paused(id, paused);
    mgr.set_shown(id, shown);
    mgr.set_spawn_disabled(id, disabled);
    mgr.set_all_color(id, [r, g, b, alpha]);
    Ok(())
}
fn render(rt: &mut Rt, h: H, dev: H, id: i32) -> Result<V> {
    let [w, height] = scene_size(rt, h)?.map(|n| n as f32);
    let state = &mut rt.host_mut().visuals.efk;
    let asset = state
        .assets
        .get(&h.0)
        .cloned()
        .ok_or_else(|| err("missing effect"))?;
    let d = state.dev(dev)?;
    let mut frame = PuppetFrame {
        stored_rgb: true,
        size: [w, height],
        textures: asset.names.clone(),
        ..Default::default()
    };
    for b in d.manager.render(id) {
        if b.unsupported.any() || b.material.is_some() || b.lighting {
            return Err(err("unsupported Effekseer shader"));
        }
        if b.indices.is_empty() {
            continue;
        }
        d.vertices += b.vertices.len();
        d.calls += 1;
        if d.vertices > d.squares * 6 {
            return Err(err("particle vertex limit"));
        }
        let texture = match b.texture {
            Some(n) => asset
                .names
                .iter()
                .position(|k| k == &n)
                .ok_or_else(|| err("unknown particle texture"))?,
            None => asset.names.len() - 1,
        };
        let blend = match b.blend {
            AlphaBlend::Opacity | AlphaBlend::Blend => PartBlend::Normal,
            AlphaBlend::Add => PartBlend::Add,
            AlphaBlend::Sub => PartBlend::Subtract,
            AlphaBlend::Mul => PartBlend::Multiply,
        };
        frame.parts.push(FramePart {
            id: format!("particle-{}-{}", id, d.calls),
            texture: texture as u32,
            positions: b
                .vertices
                .iter()
                .map(|v| [w * 0.5 + v.position.x, height * 0.5 - v.position.y])
                .collect(),
            uvs: b.vertices.iter().map(|v| v.uv).collect(),
            indices: b.indices,
            colors: b
                .vertices
                .iter()
                .map(|v| {
                    let mut color = v.color.map(|n| n as f32 / 255.);
                    for c in &mut color[..3] {
                        *c *= b.emissive;
                    }
                    color
                })
                .collect(),
            screen: vec![],
            blend,
            masks: vec![],
            alpha_transfer: None,
            invert_mask: false,
            visible: true,
        });
    }
    if frame.parts.is_empty() {
        return Ok(V::Void);
    }
    publish(rt, frame, asset.textures.clone())
}
fn control(rt: &mut Rt, h: H, a: &[V], op: &str) -> Result<V> {
    let dev = device_id(rt, h)?;
    let active = rt.host().visuals.efk.running(h);
    match op {
        "load" => return load(rt, h, a),
        "clear" => {
            rt.host_mut().visuals.efk.remove(h);
            rt.set_object_member(h, "__effect", V::Null);
        }
        "loadEffect" => {
            let source = obj(a, 0)?;
            if device_id(rt, source)? != dev {
                return Err(err("effect device mismatch"));
            }
            let state = &mut rt.host_mut().visuals.efk;
            let asset = state
                .assets
                .get(&source.0)
                .cloned()
                .ok_or_else(|| err("effect not loaded"))?;
            state.stop(h);
            state.assets.insert(h.0, asset);
            rt.set_object_member(h, "__effect", V::Object(source));
        }
        "play" | "moveToFrame" => {
            let start = a.first().map(V::to_integer).transpose()?.unwrap_or(0);
            if !(0..=36000).contains(&start) {
                return Err(err("invalid start frame"));
            }
            let e = &mut rt.host_mut().visuals.efk;
            let asset = e
                .assets
                .get(&h.0)
                .cloned()
                .ok_or_else(|| err("effect not loaded"))?;
            e.stop(h);
            let mgr = &mut e.dev(dev)?.manager;
            let id = mgr.play(asset.effect.clone(), Default::default(), start as i32);
            if !mgr.exists(id) {
                return Err(err("effect instance limit"));
            }
            e.playing.insert(h.0, (dev.0, id));
            apply(rt, h)?;
        }
        "stop" => rt.host_mut().visuals.efk.stop(h),
        "setCoord" | "setZoom" | "setRotate" | "setRenderMatrix" | "setRenderScale"
        | "setAngleDeg" | "setAngleRad" | "setSpeed" => {
            let fields: &[&str] = match op {
                "setCoord" => &["left", "top"],
                "setZoom" => &["zoomX", "zoomY"],
                "setRotate" => &["rx", "ry", "angle"],
                "setRenderMatrix" => &["m11", "m12", "m13", "m21", "m22", "m23"],
                "setRenderScale" => &["renderScale"],
                "setSpeed" => &["speed"],
                _ => &["angle"],
            };
            for (i, k) in fields.iter().enumerate() {
                let n = num(a, i)?;
                let n = if op == "setAngleRad" {
                    n.to_degrees()
                } else {
                    n
                };
                rt.set_object_member(h, format!("__{k}"), V::Real(n));
            }
            apply(rt, h)?;
        }
        "getCoord" | "getZoom" | "getRotate" | "getRenderMatrix" => {
            let keys: &[&str] = match op {
                "getCoord" => &["left", "top", "z"],
                "getZoom" => &["zoomX", "zoomY"],
                "getRotate" => &["rx", "ry", "angle"],
                _ => &["m11", "m12", "m13", "m21", "m22", "m23"],
            };
            let fields = keys
                .iter()
                .enumerate()
                .map(|(i, &k)| {
                    (
                        if keys.len() == 6 {
                            k
                        } else {
                            ["x", "y", "z"][i]
                        },
                        rt.object_member(h, &format!("__{k}")),
                    )
                })
                .collect::<Vec<_>>();
            return Ok(dict(rt, &fields));
        }
        "getAngleDeg" | "getAngleRad" | "getRenderScale" | "getSpeed" => {
            let v = get(
                rt,
                h,
                match op {
                    "getSpeed" => "speed",
                    "getRenderScale" => "renderScale",
                    _ => "angle",
                },
            )?;
            return Ok(V::Real(if op == "getAngleRad" {
                v.to_radians()
            } else {
                v
            } as f64));
        }
        _ => {
            let Some(id) = active else { return Ok(V::Void) };
            if op == "render" {
                return render(rt, h, dev, id);
            }
            let dt = if op == "progress" {
                delta(rt, dev, a)?
            } else {
                0.
            };
            let d = rt.host_mut().visuals.efk.dev(dev)?;
            let mgr = &mut d.manager;
            let index = || -> Result<i32> { Ok(arg(a, 0)?.to_integer()? as i32) };
            match op {
                "stopRoot" => mgr.stop_root(id),
                "progress" => {
                    if !d.updating {
                        mgr.begin_update();
                    }
                    mgr.update_handle(id, dt);
                    if !d.updating {
                        mgr.finish_update();
                        d.finish()?;
                    }
                }
                "setTargetLocation" => mgr.set_target_location(
                    id,
                    [num(a, 0)? as f32, num(a, 1)? as f32, num(a, 2)? as f32].into(),
                ),
                "setRandomSeed" => mgr.set_random_seed(id, index()?),
                "setDynamicInput" => mgr.set_dynamic_input(id, index()?, num(a, 1)? as f32),
                "getDynamicInput" => return Ok(V::Real(mgr.dynamic_input(id, index()?).into())),
                "sendTrigger" => mgr.send_trigger(id, index()?),
                _ => return Err(err("unsupported effect method")),
            }
        }
    }
    Ok(V::Void)
}
fn setup(rt: &mut Rt, h: H, a: &[V]) -> Result<()> {
    device(rt, h, a)?;
    let devices = &mut rt.host_mut().visuals.efk.devices;
    if devices.len() >= 8 {
        return Err(err("effect device limit"));
    }
    devices.insert(h.0, Device::new(4000, 8192));
    rt.set_object_member(h, "frameRate", V::Real(60.));
    for op in [
        "beginUpdate",
        "endUpdate",
        "update",
        "stopAll",
        "setCapacity",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let dt = if op == "update" {
                delta(rt, h, &a)?
            } else {
                0.
            };
            let d = rt.host_mut().visuals.efk.dev(h)?;
            match op {
                "beginUpdate" if !d.updating => {
                    d.manager.begin_update();
                    d.updating = true;
                }
                "endUpdate" if d.updating => {
                    d.manager.finish_update();
                    d.updating = false;
                    d.finish()?;
                }
                "update" if !d.updating => {
                    d.manager.update(dt);
                    d.finish()?;
                }
                "stopAll" => d.manager.stop_all(),
                "setCapacity" if !d.updating && d.manager.handles().is_empty() => {
                    let n = num(&a, 0)? as usize;
                    let q = num(&a, 1)? as usize;
                    if !(1..=16384).contains(&n) || !(1..=65536).contains(&q) {
                        return Err(err("invalid particle capacity"));
                    }
                    *d = Device::new(n, q);
                }
                _ => return Err(err("invalid device update sequence")),
            }
            Ok(V::Void)
        });
    }
    for prop in [
        "instanceMax",
        "squareMaxCount",
        "totalInstanceCount",
        "drawCallCount",
        "drawVertexCount",
    ] {
        rt.register_object_native_property(
            h,
            prop,
            move |rt, t| {
                let h = this_of(rt, t, prop)?;
                let d = rt.host_mut().visuals.efk.dev(h)?;
                Ok(V::Integer(match prop {
                    "instanceMax" => d.capacity,
                    "squareMaxCount" => d.squares,
                    "totalInstanceCount" => d.manager.total_instance_count(),
                    "drawCallCount" => d.calls,
                    _ => d.vertices,
                } as i64))
            },
            |_, _, _| Err(err("read-only device property")),
        );
    }
    Ok(())
}
pub(crate) fn install(rt: &mut Rt) {
    for class in ["EffekseerDevice", "EffekseerEffect", "EffekseerPlayer"] {
        let ctor = rt.alloc_native_constructor(move |rt: &mut Rt, t: Option<H>, a: Vec<V>| {
            let h = instance(rt, t, class);
            if class == "EffekseerDevice" {
                setup(rt, h, &a)?;
                return Ok(V::Object(h));
            }
            let dev = obj(&a, 0)?;
            rt.host_mut().visuals.efk.dev(dev)?;
            rt.set_object_member(h, "__device", V::Object(dev));
            rt.set_object_member(h, "__effect", V::Null);
            let player = class == "EffekseerPlayer";
            for op in ["load", "clear"].into_iter().chain(
                [
                    "loadEffect",
                    "play",
                    "stop",
                    "stopRoot",
                    "progress",
                    "moveToFrame",
                    "render",
                    "setRenderMatrix",
                    "getRenderMatrix",
                    "setRenderScale",
                    "getRenderScale",
                    "setCoord",
                    "getCoord",
                    "setZoom",
                    "getZoom",
                    "setAngleDeg",
                    "getAngleDeg",
                    "setAngleRad",
                    "getAngleRad",
                    "setRotate",
                    "getRotate",
                    "setSpeed",
                    "getSpeed",
                    "setTargetLocation",
                    "setRandomSeed",
                    "setDynamicInput",
                    "getDynamicInput",
                    "sendTrigger",
                ]
                .into_iter()
                .filter(move |_| player),
            ) {
                rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
                    let h = this_of(rt, t, op)?;
                    control(rt, h, &a, op)
                });
            }
            for prop in ["loaded", "device", "filename", "magnification"]
                .into_iter()
                .chain(
                    ["effect", "playing", "instanceCount"]
                        .into_iter()
                        .filter(move |_| player),
                )
            {
                rt.register_object_native_property(
                    h,
                    prop,
                    move |rt, t| {
                        let h = this_of(rt, t, prop)?;
                        let e = &rt.host().visuals.efk;
                        let asset = e.assets.get(&h.0);
                        Ok(match prop {
                            "device" => rt.object_member(h, "__device"),
                            "effect" => rt.object_member(h, "__effect"),
                            "loaded" => V::Integer(asset.is_some().into()),
                            "playing" => V::Integer(e.running(h).is_some().into()),
                            "instanceCount" => V::Integer(
                                e.playing
                                    .get(&h.0)
                                    .and_then(|(d, id)| {
                                        e.devices.get(d).map(|d| d.manager.instance_count(*id))
                                    })
                                    .unwrap_or(0)
                                    .into(),
                            ),
                            "filename" => {
                                V::String(asset.map(|x| x.filename.clone()).unwrap_or_default())
                            }
                            _ => V::Real(asset.map_or(1., |x| x.mag as f64)),
                        })
                    },
                    |_, _, _| Err(err("read-only effect property")),
                );
            }
            if player {
                for k in ["m12", "m13", "m21", "m23", "rx", "ry"] {
                    rt.set_object_member(h, format!("__{k}"), V::Real(0.));
                }
                for k in ["m11", "m22"] {
                    rt.set_object_member(h, format!("__{k}"), V::Real(1.));
                }
                for (k, n) in [
                    ("left", 0i64),
                    ("top", 0),
                    ("z", 0),
                    ("angle", 0),
                    ("zoomX", 1),
                    ("zoomY", 1),
                    ("speed", 1),
                    ("renderScale", 1),
                    ("color", 0xffffffff),
                    ("paused", 0),
                    ("shown", 1),
                    ("spawnDisabled", 0),
                ] {
                    rt.set_object_member(h, format!("__{k}"), V::Integer(n));
                    rt.register_object_native_property(
                        h,
                        k,
                        move |rt, t| Ok(rt.object_member(this_of(rt, t, k)?, &format!("__{k}"))),
                        move |rt, t, v| {
                            let h = this_of(rt, t, k)?;
                            let v = match k {
                                "color" => V::Integer(v.to_integer()?),
                                "paused" | "shown" | "spawnDisabled" => {
                                    V::Integer(v.is_truthy().into())
                                }
                                _ => V::Real(num(&[v], 0)?),
                            };
                            rt.set_object_member(h, format!("__{k}"), v);
                            apply(rt, h)
                        },
                    );
                }
            }
            Ok(V::Object(h))
        });
        rt.add_object_class_info(ctor, class);
        rt.set_global_member(class, V::Object(ctor));
    }
}
