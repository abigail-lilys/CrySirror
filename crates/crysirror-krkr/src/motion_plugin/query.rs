// SPDX-License-Identifier: MPL-2.0
//! krkr2-k2 7149e207 PlayerLayerQuery, PlayerResource and PlayerRender.
//! Resource data stays immutable. Layer setters edit only this player's next pose.
use super::*;
use eluna::emote::{EmoteLayerEdit, EmoteStepFrameLayerState};

fn clip<'a>(r: &'a Resource, object: &str, name: &str) -> Option<&'a PsbValue> {
    r.model
        .psb()
        .root
        .field("object")?
        .field(object)?
        .field("motion")?
        .field(name)
}
fn flatten<'a>(
    v: &'a PsbValue,
    parent: &str,
    out: &mut Vec<(&'a str, &'a PsbValue, String)>,
) -> Result<()> {
    if let Some(list) = v
        .field("children")
        .or_else(|| v.field("layer"))
        .and_then(PsbValue::as_list)
    {
        for (index, layer) in list.iter().enumerate() {
            if out.len() >= 16384 {
                return Err(err("motion layer query limit"));
            }
            let label = layer
                .field_str("label")
                .or_else(|| layer.field_str("name"))
                .unwrap_or_default();
            let path = if parent.is_empty() {
                index.to_string()
            } else {
                format!("{parent}/{index}")
            };
            out.push((label, layer, path.clone()));
            flatten(layer, &path, out)?;
        }
    }
    Ok(())
}
pub(super) fn source(rt: &mut Rt, r: &Resource, name: &str) -> Result<Variant> {
    let Some(sources) = r.model.psb().root.field("source") else {
        return Ok(Variant::Void);
    };
    let name = name.strip_prefix("src/").unwrap_or(name);
    let (group, icon) = name.split_once('/').unwrap_or((name, ""));
    let Some(s) = sources.field(group) else {
        return Ok(Variant::Void);
    };
    let tex = s.field("texture").or_else(|| s.field("icon")?.field(icon));
    let Some(index) = tex.and_then(|v| v.field_u32("pixel")) else {
        return Ok(Variant::Void);
    };
    let Some(image) = r.model.textures().iter().find(|t| t.resource == index) else {
        return Ok(Variant::Void);
    };
    let mut pixels = crysirror_image::ImageSurface {
        width: image.width,
        height: image.height,
        rgba: image.rgba.to_vec(),
    };
    if !icon.is_empty() && s.field("texture").is_some() {
        let Some(region) = s.field("icon").and_then(|v| v.field(icon)) else {
            return Ok(Variant::Void);
        };
        let left = region.field_u32("left").unwrap_or(0);
        let top = region.field_u32("top").unwrap_or(0);
        let width = region.field_u32("width").unwrap_or(image.width);
        let height = region.field_u32("height").unwrap_or(image.height);
        if width == 0
            || height == 0
            || left.checked_add(width).is_none_or(|x| x > image.width)
            || top.checked_add(height).is_none_or(|y| y > image.height)
        {
            return Err(err("motion icon outside atlas"));
        }
        pixels = pixels
            .apply_effect(&crysirror_image::effects::ImageEffect::ResizeRegion {
                source: [left, top, width, height].map(f64::from),
                width,
                height,
                bilinear: false,
                filter: None,
            })
            .map_err(err)?;
    }
    let b = rt.construct(rt.global_member("Bitmap"), vec![])?;
    let h = object_arg(&b).ok_or_else(|| err("Bitmap allocation failed"))?;
    crate::psbfile_plugin::defer_rgba(rt, h, [pixels.width, pixels.height], pixels.rgba)?;
    Ok(b)
}
fn commands(layers: &[(&str, &PsbValue, String)]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (_, l, _) in layers {
        for frame in l
            .field("frameList")
            .and_then(PsbValue::as_list)
            .unwrap_or_default()
        {
            if let Some(src) = frame.field("content").and_then(|v| v.field_str("src"))
                && !src.is_empty()
                && seen.insert(src)
            {
                out.push(src.to_owned())
            }
        }
    }
    out
}
fn getter(
    rt: &mut Rt,
    label: &str,
    layer: &PsbValue,
    state: Option<&EmoteStepFrameLayerState>,
    tick: f64,
    scene: Option<&EmoteStaticScene>,
) -> Variant {
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "LayerGetter");
    let local = layer
        .field("frameList")
        .and_then(PsbValue::as_list)
        .unwrap_or_default()
        .iter()
        .rev()
        .find(|f| {
            f.field("time")
                .and_then(PsbValue::as_f32)
                .unwrap_or_default() as f64
                <= tick
        })
        .and_then(|f| f.field("content"));
    let field = |k: &str, d: f32| {
        local
            .and_then(|v| v.field(k))
            .and_then(PsbValue::as_f32)
            .unwrap_or(d)
    };
    let (src, origin) = state.map(|s| s.source_and_origin()).unwrap_or_else(|| {
        (
            local.and_then(|v| v.field_str("src")).unwrap_or_default(),
            [field("ox", 0.), field("oy", 0.)],
        )
    });
    let [a, b, c, d, x, y] = state.map(|s| s.transform).unwrap_or_else(|| {
        let coord = local
            .and_then(|v| v.field("coord"))
            .and_then(PsbValue::as_list)
            .unwrap_or_default();
        let axis = |i: usize, key: &str| {
            coord
                .get(i)
                .and_then(PsbValue::as_f32)
                .unwrap_or_else(|| field(key, 0.))
        };
        let [a, b, c, d, x, y] = crysirror_puppet_eluna::motion::motion_affine(
            [1., 0., 0., 1., 0., 0.],
            [axis(0, "x"), axis(1, "y")],
            [field("zx", 1.), field("zy", 1.)],
            field("angle", 0.).to_radians(),
            field("sx", 0.),
            [0., 0.],
        );
        [a, c, b, d, x, y]
    });
    let angle = c.atan2(a);
    let opacity = state.map_or_else(|| field("opa", 255.) / 255., |s| s.opacity);
    let visible = state.map_or(opacity > 0., |s| s.visible);
    let ty = state.map_or_else(
        || layer.field("type").and_then(PsbValue::as_f32).unwrap_or(0.) as i64,
        |s| s.draw_frame_info.layer_type,
    );
    let coord = state
        .and_then(|s| s.draw_frame_info.coordinate)
        .unwrap_or(0);
    rt.set_object_member(h, "label", Variant::String(label.to_owned()));
    rt.set_object_member(h, "src", Variant::String(src.to_owned()));
    rt.set_object_member(h, "type", Variant::Integer(ty));
    rt.set_object_member(h, "coord", Variant::Integer(coord));
    for (k, v) in [
        ("visible", visible),
        ("branchVisible", visible),
        (
            "layerVisible",
            state.map_or(visible, |s| s.draw_frame_info.ready_to_draw),
        ),
        ("flipX", field("fx", 0.) != 0.),
        ("flipY", field("fy", 0.) != 0.),
    ] {
        rt.set_object_member(h, k, Variant::Integer(v.into()));
    }
    for (k, v) in [
        ("x", x),
        ("left", x),
        ("y", y),
        ("top", y),
        ("zoomX", a.hypot(c)),
        ("zoomY", b.hypot(d)),
        ("slantX", field("sx", 0.)),
        ("slantY", field("sy", 0.)),
        ("angleRad", angle),
        ("angleDeg", angle.to_degrees()),
        ("originX", origin[0]),
        ("originY", origin[1]),
        ("opacity", opacity),
    ] {
        rt.set_object_member(h, k, Variant::Real(v.into()));
    }
    for (key, short) in [
        ("bezierPatch", "bp"),
        ("shape", "shape"),
        ("motion", "motion"),
        ("particle", "particle"),
    ] {
        let v = local
            .and_then(|v| v.field(key).or_else(|| v.field(short)))
            .or_else(|| layer.field(key));
        let out = if key == "shape" {
            v.map(|shape| geometry::shape(rt, shape, x, y))
                .unwrap_or(Variant::Void)
        } else {
            v.map(|v| value(rt, v)).unwrap_or(Variant::Void)
        };
        rt.set_object_member(h, key, out);
    }
    let sprite = scene.and_then(|s| {
        s.sprites.iter().find(|sprite| {
            state.is_some_and(|st| {
                st.draw_frame_info.native_draw_key == sprite.draw_frame_info.native_draw_key
            })
        })
    });
    let corners = sprite
        .map(|s| {
            let (w, h) = s.mesh.map_or((1, 1), |m| {
                (m.division_x.max(1) as usize, m.division_y.max(1) as usize)
            });
            [(0, 0), (w, 0), (w, h), (0, h)].map(|(u, v)| s.mesh_vertex(u, v))
        })
        .unwrap_or([[x, y]; 4]);
    let vtx = rt.alloc_array_object(
        corners
            .into_iter()
            .flatten()
            .map(|n| Variant::Real(n.into()))
            .collect(),
    );
    rt.set_object_member(h, "vtx", Variant::Object(vtx));
    let colors = sprite.map_or([0x808080ff; 4], |s| s.corner_colors);
    let color = rt.alloc_array_object(colors.map(|n| Variant::Integer(n.into())).to_vec());
    rt.set_object_member(h, "color", Variant::Object(color));
    if let Some(patch) = sprite.and_then(|s| s.mesh) {
        let bp = rt.alloc_array_object(
            patch
                .control_points
                .into_iter()
                .flatten()
                .map(|n| Variant::Real(n.into()))
                .collect(),
        );
        rt.set_object_member(h, "bezierPatch", Variant::Object(bp));
    }
    let m = rt.alloc_array_object([a, b, c, d, x, y].map(|v| Variant::Real(v.into())).to_vec());
    rt.set_object_member(h, "mtx", Variant::Object(m));
    Variant::Object(h)
}
fn edit(e: &mut EmoteLayerEdit, key: &str, n: f32) {
    match key {
        "left" | "x" => e.position[0] = Some(n),
        "top" | "y" => e.position[1] = Some(n),
        "angleDeg" => e.angle_degrees = Some(n),
        "angleRad" => e.angle_degrees = Some(n.to_degrees()),
        "zoomX" | "zoomY" => e.zoom[key.ends_with('Y') as usize] = Some(n),
        "slantX" | "slantY" => e.shear[key.ends_with('Y') as usize] = Some(n),
        "flipX" | "flipY" => e.flip[key.ends_with('Y') as usize] = Some(n != 0.),
        "visible" => e.visible = Some(n != 0.),
        "branchVisible" => e.branch_visible = Some(n != 0.),
        "opacity" => e.opacity = Some(n.clamp(0., 1.) * 255.),
        _ => unreachable!(),
    }
}
fn channel(e: &EmoteLayerEdit, key: &str) -> Option<f32> {
    let flag = |b: bool| if b { 1. } else { 0. };
    match key {
        "left" | "x" => e.position[0],
        "top" | "y" => e.position[1],
        "angleDeg" => e.angle_degrees,
        "angleRad" => e.angle_degrees.map(f32::to_radians),
        "zoomX" | "zoomY" => e.zoom[key.ends_with('Y') as usize],
        "slantX" | "slantY" => e.shear[key.ends_with('Y') as usize],
        "flipX" | "flipY" => e.flip[key.ends_with('Y') as usize].map(flag),
        "visible" => e.visible.map(flag),
        "branchVisible" => e.branch_visible.map(flag),
        "opacity" => e.opacity.map(|v| v / 255.),
        _ => None,
    }
}
fn setter(rt: &mut Rt, owner: ObjectHandle, label: &str, initial: Variant) -> Result<Variant> {
    let generation = Arc::downgrade(&player(rt, owner)?.sequence);
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "LayerSetter");
    rt.set_object_member(h, "__motionOwner", Variant::Object(owner));
    let initial = initial.object_handle().unwrap();
    rt.set_object_member(h, "__motionInitial", Variant::Object(initial));
    for key in [
        "x",
        "y",
        "left",
        "top",
        "zoomX",
        "zoomY",
        "flipX",
        "flipY",
        "angleDeg",
        "angleRad",
        "slantX",
        "slantY",
        "visible",
        "branchVisible",
        "opacity",
    ] {
        let read = generation.clone();
        let write = generation.clone();
        let name = label.to_owned();
        let dest = name.clone();
        rt.register_object_native_property(
            h,
            key,
            move |rt: &mut Rt, _| {
                if !read.ptr_eq(&Arc::downgrade(&player(rt, owner)?.sequence)) {
                    return Err(err("expired layer setter"));
                }
                let e = player(rt, owner)?.edits.get(&name);
                Ok(e.and_then(|e| channel(e, key)).map_or_else(
                    || rt.object_member(initial, key),
                    |n| Variant::Real(n.into()),
                ))
            },
            move |rt: &mut Rt, _, v| {
                if !write.ptr_eq(&Arc::downgrade(&player(rt, owner)?.sequence)) {
                    return Err(err("expired layer setter"));
                }
                let n = need_real(&[v], 0, key)?;
                edit(
                    player_mut(rt, owner)?
                        .edits
                        .entry(dest.clone())
                        .or_default(),
                    key,
                    n,
                );
                Ok(())
            },
        );
    }
    for (op, kx, ky) in [
        ("setCoord", "x", "y"),
        ("setFlip", "flipX", "flipY"),
        ("setZoom", "zoomX", "zoomY"),
        ("setSlant", "slantX", "slantY"),
    ] {
        let write = generation.clone();
        let label = label.to_owned();
        rt.register_object_native(h, op, move |rt: &mut Rt, _, a: Vec<Variant>| {
            if !write.ptr_eq(&Arc::downgrade(&player(rt, owner)?.sequence)) {
                return Err(err("expired layer setter"));
            }
            let x = need_real(&a, 0, op)?;
            let y = need_real(&a, 1, op)?;
            let e = player_mut(rt, owner)?
                .edits
                .entry(label.clone())
                .or_default();
            edit(e, kx, x);
            edit(e, ky, y);
            Ok(Variant::Void)
        });
    }
    Ok(Variant::Object(h))
}
pub(super) fn install(rt: &mut Rt, c: ObjectHandle) {
    for key in ["syncWaiting", "syncActive"] {
        rt.register_object_native_property(
            c,
            key,
            move |rt: &mut Rt, t| {
                let p = player(rt, this_of(rt, t, key)?)?;
                Ok(Variant::Integer(if key == "syncWaiting" {
                    p.sync_waiting
                } else {
                    p.sync_active
                } as i64))
            },
            move |rt: &mut Rt, t, v| {
                let h = this_of(rt, t, key)?;
                let p = player_mut(rt, h)?;
                let flag = v.to_integer()? != 0;
                if key == "syncWaiting" {
                    p.sync_waiting = flag
                } else {
                    p.sync_active = flag
                }
                Ok(())
            },
        );
    }
    rt.register_object_native_property(
        c,
        "project",
        |rt: &mut Rt, t| {
            let h = this_of(rt, t, "project")?;
            Ok(rt.object_member(h, "__motionProject"))
        },
        |rt: &mut Rt, t, v| {
            let h = this_of(rt, t, "project")?;
            rt.set_object_member(h, "__motionProject", v);
            Ok(())
        },
    );
    rt.register_object_native(c, "modifyRoot", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "modifyRoot")?;
        rt.set_object_member(
            h,
            "__motionProject",
            a.first().cloned().ok_or_else(TjsError::bad_param_count)?,
        );
        Ok(Variant::Void)
    });
    rt.register_object_native(c, "releaseSyncWait", |rt: &mut Rt, t, _| {
        let h = this_of(rt, t, "releaseSyncWait")?;
        let p = player_mut(rt, h)?;
        p.sync_active = false;
        p.sync_waiting = false;
        Ok(Variant::Void)
    });
    // PlayerRender::unloadUnusedTextures has no cache to purge. TextureLease
    // queues each release automatically when the last draw owner drops it.
    rt.register_object_native(c, "unloadUnusedTextures", |rt: &mut Rt, t, _| {
        player(rt, this_of(rt, t, "unloadUnusedTextures")?)?;
        Ok(Variant::Void)
    });
    for op in ["findMotion", "isExistMotion"] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let p = player(rt, h)?;
            let name = string(&a, 0, op)?;
            let found = resolve_motion(rt, p.manager, &p.object, &name);
            if op == "isExistMotion" {
                return Ok(Variant::Integer(found.is_ok().into()));
            }
            let Ok(r) = found else {
                return Ok(Variant::Void);
            };
            select_motion(rt, h, name.clone())?;
            let p = player(rt, h)?;
            let Some(v) = clip(&r, &p.object, &name) else {
                return Ok(Variant::Void);
            };
            Ok(value(rt, v))
        });
    }
    for op in [
        "getLayerNames",
        "getLayerMotion",
        "getLayerGetter",
        "getLayerSetter",
        "getLayerGetterList",
        "getCommandList",
        "findSource",
    ] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let p = player(rt, h)?;
            let r = p.resource.clone();
            let tick = p.clock.tick;
            let mut scene = p.step.as_ref().map(|(_, s)| s.clone());
            if matches!(op, "getLayerGetter" | "getLayerGetterList" | "getLayerSetter")
                && scene.as_ref().is_none_or(|s| s.base_object.is_empty())
                && let Some(resource) = &r
            {
                let pose = resource.model.pose(&p.object, &p.animation, tick,
                    &p.sample_variables(), &p.edits, scene.as_deref()).map_err(err)?;
                scene = Some(Arc::new(pose));
            }
            let mut layers = vec![];
            if let Some(res) = &r
                && let Some(v) = clip(res, &p.object, &p.animation)
            {
                flatten(v, "", &mut layers)?;
            }
            if op == "getLayerNames" {
                let names = layers
                    .iter()
                    .map(|(k, _, _)| *k)
                    .filter(|k| !k.is_empty())
                    .collect::<BTreeSet<_>>();
                return Ok(strings(rt, names.into_iter().map(str::to_owned).collect()));
            }
            if op == "getCommandList" {
                return Ok(strings(rt, commands(&layers)));
            }
            let mut poses = BTreeMap::new();
            if let Some(scene) = &scene {
                for s in &scene.layer_states {
                    poses.entry(s.layer_index_path()).or_insert(s);
                }
            }
            if op == "getLayerGetterList" {
                let mut items = Vec::with_capacity(layers.len());
                for (key, l, path) in layers {
                    items.push(getter(
                        rt,
                        key,
                        l,
                        poses.get(path.as_str()).copied(),
                        tick,
                        scene.as_deref(),
                    ));
                }
                return Ok(Variant::Object(rt.alloc_array_object(items)));
            }
            let key = string(&a, 0, op)?;
            if op == "findSource" {
                return match r.as_ref() {
                    Some(r) => source(rt, r, &key),
                    None => Ok(Variant::Void),
                };
            }
            let Some((_, layer, path)) = layers.iter().rev().find(|(k, _, _)| *k == key) else {
                return Ok(Variant::Void);
            };
            if op == "getLayerMotion" {
                return Ok(value(rt, layer));
            }
            let state = poses.get(path.as_str()).copied();
            let initial = getter(rt, &key, layer, state, tick, scene.as_deref());
            if op == "getLayerSetter" {
                setter(rt, h, path, initial)
            } else {
                Ok(initial)
            }
        });
    }
}
