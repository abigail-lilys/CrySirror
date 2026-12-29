// SPDX-License-Identifier: MPL-2.0
//! Motion and EmotePlayer value types, resource handles and portable layer
//! adaptors. Native contracts from krkr2-mp 7149e207, cpp/plugins/motionplayer.
use super::*;

fn object(a: &[Variant], i: usize) -> Result<ObjectHandle> {
    a.get(i)
        .and_then(object_arg)
        .ok_or_else(TjsError::invalid_param)
}
fn loaded(rt: &Rt, h: ObjectHandle, path: &str) -> Variant {
    let Some(m) = rt.host().motion.managers.get(&h.0) else {
        return Variant::Void;
    };
    m.get(path)
        .or_else(|| {
            m.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(path))
                .map(|(_, v)| v)
        })
        .map_or(Variant::Void, |l| Variant::Object(l.result))
}
fn last(rt: &mut Rt, t: Option<ObjectHandle>) -> Result<Variant> {
    let h = this_of(rt, t, "bufLayer")?;
    let path = rt.object_member(h, "__motionLastPath").to_tjs_string()?;
    Ok(loaded(rt, h, &path))
}
pub(super) fn manager(rt: &mut Rt, c: ObjectHandle) {
    // Class settings belong to this VM, never to a process-global singleton.
    for key in ["setEmotePSBDecryptSeed", "setEmotePSBDecryptFunc"] {
        rt.register_object_native(c, key, move |rt: &mut Rt, _, a: Vec<Variant>| {
            let [arg] = a.as_slice() else {
                return Err(TjsError::bad_param_count());
            };
            if key.ends_with("Seed") && !matches!(arg, Variant::Integer(_)) {
                return Err(TjsError::invalid_param());
            }
            if key.ends_with("Func")
                && !matches!(
                    arg,
                    Variant::Null | Variant::Void | Variant::Object(_) | Variant::Closure(_)
                )
            {
                return Err(TjsError::invalid_param());
            }
            rt.set_object_member(c, format!("__{key}"), arg.clone());
            Ok(Variant::Void)
        });
    }
    rt.register_object_native_property(c, "bufLayer", last, read_only);
    for op in ["findSource", "findMotion", "isExistMotion"] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let path = string(&a, 0, op)?;
            let result = loaded(rt, h, &path);
            if op == "isExistMotion" {
                return Ok(Variant::Integer(result.object_handle().is_some().into()));
            }
            Ok(result)
        });
    }
    methods(
        rt,
        c,
        &[
            ("loadSource", |rt, t, a| {
                load(
                    rt,
                    this_of(rt, t, "loadSource")?,
                    &string(&a, 0, "loadSource")?,
                )
            }),
            ("unloadAll", |rt, t, _| {
                let h = this_of(rt, t, "unloadAll")?;
                rt.host_mut()
                    .motion
                    .managers
                    .entry(h.0)
                    .or_default()
                    .clear();
                rt.set_object_member(h, "__motionLastPath", Variant::Void);
                rt.set_object_member(h, "__motionNextId", Variant::Integer(1));
                rt.set_object_member(h, "__motionIds", Variant::Void);
                Ok(Variant::Void)
            }),
            ("requireLayerId", |rt, t, _| {
                let h = this_of(rt, t, "requireLayerId")?;
                let id = rt.object_member(h, "__motionNextId").to_integer()?.max(1);
                let ids = rt
                    .object_member(h, "__motionIds")
                    .object_handle()
                    .unwrap_or_else(|| rt.alloc_dictionary_object());
                rt.set_object_member(h, "__motionIds", Variant::Object(ids));
                rt.set_object_member(ids, id.to_string(), Variant::Integer(1));
                rt.set_object_member(
                    h,
                    "__motionNextId",
                    Variant::Integer(id.checked_add(1).ok_or_else(|| err("layer id overflow"))?),
                );
                Ok(Variant::Integer(id))
            }),
            ("releaseLayerId", |rt, t, a| {
                let h = this_of(rt, t, "releaseLayerId")?;
                if let Some(ids) = rt.object_member(h, "__motionIds").object_handle() {
                    rt.delete_object_member(ids, &int(&a, 0, 0)?.to_string());
                }
                Ok(Variant::Void)
            }),
            ("random", |rt, _, _| {
                rt.call_object_method(
                    rt.global_member("Math")
                        .object_handle()
                        .ok_or_else(TjsError::invalid_param)?,
                    "random",
                    vec![],
                )
            }),
        ],
    );
}
fn attach_source(rt: &mut Rt, h: ObjectHandle, bitmap: Variant) -> Result<()> {
    let image = object_arg(&bitmap).ok_or_else(TjsError::invalid_param)?;
    let layer = rt.host().layer(image)?;
    let (w, height) = (layer.image_width, layer.image_height);
    for (k, v) in [
        ("width", w),
        ("height", height),
        ("originX", w / 2),
        ("originY", height / 2),
    ] {
        rt.set_object_member(h, k, Variant::Integer(v));
    }
    rt.set_object_member(h, "clip", bitmap);
    Ok(())
}

fn cache_load(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "loadSource")?;
    let Some(name) = a.iter().find_map(|v| match v {
        Variant::String(s) => Some(s.clone()),
        _ => object_arg(v).and_then(|k| match rt.object_member(k, "name") {
            Variant::String(s) => Some(s),
            _ => None,
        }),
    }) else {
        return Ok(Variant::Void);
    };
    let cache = rt
        .object_member(h, "__motionCache")
        .object_handle()
        .ok_or_else(TjsError::invalid_param)?;
    let current = rt.object_member(cache, &name);
    if current.object_handle().is_some() {
        return Ok(current);
    }
    let manager = rt.object_member(h, "__motionManager").object_handle();
    let resources: Vec<_> = rt
        .host()
        .motion
        .managers
        .iter()
        .filter(|(k, _)| {
            manager.is_none_or(|m| m.0 == **k || !rt.host().motion.managers.contains_key(&m.0))
        })
        .flat_map(|(_, m)| m.values().map(|l| l.resource.clone()))
        .collect();
    let mut bitmap = Variant::Void;
    for r in resources {
        bitmap = query::source(rt, &r, &name)?;
        if bitmap.object_handle().is_some() {
            break;
        }
    }
    if bitmap.object_handle().is_none() {
        if rt.host().storage()?.resolve(&name).is_none() {
            return Ok(Variant::Void);
        }
        bitmap = rt.construct(rt.global_member("Bitmap"), vec![])?;
        rt.call_object_method(
            object_arg(&bitmap).unwrap(),
            "loadImages",
            vec![Variant::String(name.clone())],
        )?;
    }
    let motion = rt.global_member("Motion").object_handle().unwrap();
    let obj = rt.construct(rt.object_member(motion, "ObjSource"), vec![bitmap.clone()])?;
    rt.set_object_member(h, "bufLayer", bitmap);
    rt.set_object_member(cache, name, obj.clone());
    Ok(obj)
}

pub(super) fn install(rt: &mut Rt, motion: ObjectHandle) {
    rt.register_object_native(motion, "getD3DAvailable", |_: &mut Rt, _, _| {
        Ok(Variant::Integer(0))
    });
    let module = class(rt, motion, "D3DEmoteModule", |_, _, _| Ok(Variant::Void));
    rt.set_global_member("D3DEmoteModule", Variant::Object(module));
    for (key, v) in [
        ("TimelinePlayFlagParallel", 1),
        ("TimelinePlayFlagDifference", 2),
        ("TimelinePlayFlagSequential", 2),
        ("maskMode", 1),
        ("maskRegionClipping", 0),
        ("mipMapEnabled", 0),
        ("alphaOp", 0),
        ("protectTranslucentTextureColor", 0),
        ("pixelateDivision", 1),
    ] {
        rt.set_object_member(module, key, Variant::Integer(v));
    }
    rt.register_object_native(
        module,
        "setMaxTextureSize",
        move |rt: &mut Rt, _, a: Vec<Variant>| {
            rt.set_object_member(
                module,
                "maxTextureSize",
                Variant::Integer(int(&a, 0, 0)?.max(0)),
            );
            Ok(Variant::Void)
        },
    );
    let src = class(rt, motion, "ObjSource", |rt, t, a| {
        let h = this_of(rt, t, "ObjSource")?;
        if let Some(bitmap) = a.first() {
            attach_source(rt, h, bitmap.clone())?;
        }
        Ok(Variant::Void)
    });
    for (key, v) in [
        ("width", 32),
        ("height", 32),
        ("originX", 16),
        ("originY", 16),
    ] {
        rt.set_object_member(src, key, Variant::Integer(v));
    }
    rt.set_object_member(src, "clip", Variant::Void);
    rt.register_object_native(src, "drawLayer", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "drawLayer")?;
        let bitmap = rt.object_member(h, "clip");
        if bitmap.object_handle().is_some() {
            rt.call_object_method(object(&a, 0)?, "assignImages", vec![bitmap])?;
        }
        Ok(Variant::Void)
    });
    let cache = class(rt, motion, "SourceCache", |rt, t, a| {
        let h = this_of(rt, t, "SourceCache")?;
        let table = rt.alloc_dictionary_object();
        rt.set_object_member(h, "__motionCache", Variant::Object(table));
        rt.set_object_member(
            h,
            "__motionManager",
            a.first().cloned().unwrap_or(Variant::Void),
        );
        rt.set_object_member(h, "bufLayer", Variant::Void);
        Ok(Variant::Void)
    });
    methods(
        rt,
        cache,
        &[
            ("loadSource", cache_load),
            ("clearCache", |rt, t, _| {
                let h = this_of(rt, t, "clearCache")?;
                let table = rt.alloc_dictionary_object();
                rt.set_object_member(h, "__motionCache", Variant::Object(table));
                rt.set_object_member(h, "bufLayer", Variant::Void);
                Ok(Variant::Void)
            }),
        ],
    );
    for name in ["LayerGetter", "LayerSetter"] {
        let c = class(rt, motion, name, |_, _, _| Ok(Variant::Void));
        for key in [
            "type",
            "coord",
            "x",
            "y",
            "left",
            "top",
            "flipX",
            "flipY",
            "slantX",
            "slantY",
            "originX",
            "originY",
            "angleRad",
            "angleDeg",
            "opacity",
            "visible",
            "layerVisible",
            "branchVisible",
            "zoomX",
            "zoomY",
        ] {
            rt.set_object_member(c, key, Variant::Integer(key.starts_with("zoom").into()));
        }
        for key in ["label", "src"] {
            rt.set_object_member(c, key, Variant::String(String::new()));
        }
        for key in [
            "mtx",
            "vtx",
            "color",
            "shape",
            "motion",
            "particle",
            "bezierPatch",
        ] {
            rt.set_object_member(c, key, Variant::Void);
        }
        for (op, kx, ky) in [
            ("setFlip", "flipX", "flipY"),
            ("setZoom", "zoomX", "zoomY"),
            ("setSlant", "slantX", "slantY"),
        ] {
            rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
                let h = this_of(rt, t, op)?;
                let x = real(&a, 0, 0.)?;
                rt.set_object_member(h, kx, Variant::Real(x));
                rt.set_object_member(h, ky, Variant::Real(real(&a, 1, x)?));
                Ok(Variant::Void)
            });
        }
        rt.register_object_native(c, "setCoord", |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, "setCoord")?;
            for (i, k) in ["x", "y", "left", "top"].iter().enumerate() {
                rt.set_object_member(h, *k, Variant::Real(real(&a, i % 2, 0.)?));
            }
            Ok(Variant::Void)
        });
    }
}
pub(super) fn resize(rt: &mut Rt, h: ObjectHandle, a: &[Variant]) -> Result<()> {
    let (w, height) = (int(a, 0, 0)?, int(a, 1, 0)?);
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&height) || w * height > 16 * 1024 * 1024
    {
        return Err(err("invalid motion target size"));
    }
    rt.host_mut().reset_surface(h, w, height, [0; 4])?;
    let l = rt.host_mut().layer_mut(h)?;
    l.width = w;
    l.height = height;
    l.dirty = true;
    Ok(())
}
fn target(rt: &Rt, h: ObjectHandle) -> Option<ObjectHandle> {
    if rt.host().layers.contains_key(&h.0) {
        Some(h)
    } else {
        player(rt, h).ok()?.view.canvas
    }
}
fn surface(rt: &mut Rt, c: ObjectHandle) {
    for (op, field) in [
        ("setClearColor", "__lp_neutralColor"),
        ("setResizable", "resizable"),
        ("registerBg", "__motionBackground"),
        ("registerCaption", "__motionCaption"),
        ("removeAllBg", "__motionBackground"),
        ("removeAllCaption", "__motionCaption"),
    ] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let dest = h;
            let v = if op.starts_with("remove") {
                Variant::Void
            } else {
                a.first().cloned().ok_or_else(TjsError::bad_param_count)?
            };
            if op.starts_with("register") {
                let list = rt
                    .object_member(dest, field)
                    .object_handle()
                    .unwrap_or_else(|| rt.alloc_array_object(vec![]));
                rt.array_push(list, v);
                rt.set_object_member(dest, field, Variant::Object(list));
            } else {
                rt.set_object_member(dest, field, v);
            }
            Ok(Variant::Void)
        });
    }
    for op in ["removeAllTextures", "unloadUnusedTextures"] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, _| {
            let h = this_of(rt, t, op)?;
            if let Some(dest) = target(rt, h)
                && op == "removeAllTextures"
            {
                let state = &mut rt.host_mut().motion;
                state.drawing.remove(&dest.0);
                state.requested.remove(&dest.0);
                state.captures.remove(&dest.0);
            }
            rt.host_mut()
                .motion
                .unpublished
                .retain(|r| r.strong_count() != 0);
            Ok(Variant::Void)
        });
    }
    rt.register_object_native(c, "setSize", |rt: &mut Rt, t, a: Vec<Variant>| {
        let h = this_of(rt, t, "setSize")?;
        if let Some(dest) = target(rt, h) {
            resize(rt, dest, &a)?;
        }
        rt.set_object_member(h, "__motionWidth", Variant::Integer(int(&a, 0, 0)?));
        rt.set_object_member(h, "__motionHeight", Variant::Integer(int(&a, 1, 0)?));
        Ok(Variant::Void)
    });
}
pub(super) fn adaptor(rt: &mut Rt, h: ObjectHandle, owner: ObjectHandle) {
    surface(rt, h);
    for key in [
        "absolute",
        "alphaOpAdd",
        "canvasCaptureEnabled",
        "clearEnabled",
    ] {
        rt.set_object_member(h, key, Variant::Integer(0));
    }
    rt.register_object_native_property(
        h,
        "targetLayer",
        move |rt: &mut Rt, _| {
            let v = rt.object_member(h, "__motionTarget");
            Ok(if matches!(v, Variant::Void) {
                Variant::Object(owner)
            } else {
                v
            })
        },
        move |rt: &mut Rt, _, v: Variant| {
            if let Some(layer) = object_arg(&v) {
                rt.host().layer(layer)?;
            }
            rt.set_object_member(h, "__motionTarget", v);
            Ok(())
        },
    );
    rt.register_object_native(h, "layerTreeOwnerInterface", move |_: &mut Rt, _, _| {
        Ok(Variant::Object(owner))
    });
    rt.register_object_native(h, "setPos", move |rt: &mut Rt, _, a: Vec<Variant>| {
        let l = rt.host_mut().layer_mut(h)?;
        l.left = int(&a, 0, 0)?;
        l.top = int(&a, 1, 0)?;
        l.dirty = true;
        Ok(Variant::Void)
    });
    rt.register_object_native(
        h,
        "captureCanvas",
        move |rt: &mut Rt, _, a: Vec<Variant>| {
            if let Some(dst) = a.first().and_then(object_arg) {
                rt.call_object_method(dst, "assignImages", vec![Variant::Object(h)])?;
            }
            Ok(Variant::Object(h))
        },
    );
    rt.register_object_native(h, "assign", move |rt: &mut Rt, _, a: Vec<Variant>| {
        let src = object(&a, 0)?;
        if rt.host().layers.contains_key(&src.0) {
            rt.call_object_method(h, "assignImages", vec![Variant::Object(src)])?;
        }
        for k in ["absolute", "__motionTarget", "__lp_neutralColor"] {
            rt.set_object_member(h, k, rt.object_member(src, k));
        }
        Ok(Variant::Void)
    });
    rt.register_object_native(h, "clear", move |rt: &mut Rt, _, a: Vec<Variant>| {
        let l = rt.host().layer(h)?;
        let size = [l.image_width as f32, l.image_height as f32];
        let color = int(
            &a,
            0,
            rt.object_member(h, "__lp_neutralColor").to_integer()?,
        )?;
        let rect = [0, 0, l.width, l.height, color];
        crate::natives::layer_fill_rect(rt, Some(h), rect.map(Variant::Integer).to_vec())?;
        rt.host_mut().motion.clears.insert(h.0, size);
        Ok(Variant::Void)
    });
}

fn assign(rt: &mut Rt, h: ObjectHandle, src: ObjectHandle) -> Result<()> {
    let mut state = player(rt, src)?.clone();
    state.sequence = Arc::new(());
    state.view.canvas = None;
    rt.host_mut().motion.players.insert(h.0, state);
    for key in [
        "__motionModule",
        "__motionMetadata",
        "priorDraw",
        "bodyScale",
        "smoothing",
        "meshDivisionRatio",
        "modified",
        "drawvisible",
        "drawOpacity",
        "debugPrint",
        "directEdit",
        "cameraPosition",
        "cameraTarget",
        "cameraFOV",
        "cameraActive",
        "stereovisionActive",
        "__motionPlayCallback",
    ] {
        let v = rt.object_member(src, key);
        if !matches!(v, Variant::Void) {
            rt.set_object_member(h, key, v);
        }
    }
    Ok(())
}

pub(super) fn player_members(rt: &mut Rt, c: ObjectHandle) {
    surface(rt, c);
    for (key, n) in [
        ("selectorEnabled", 0),
        ("hasCamera", 0),
        ("cameraActive", 0),
        ("stereovisionActive", 0),
        ("independentLayerInherit", 0),
        ("zFactor", 1),
        ("cameraFOV", 45),
        ("cameraAlive", 0),
        ("canvasCaptureEnabled", 0),
        ("clearEnabled", 0),
        ("hitThreshold", 0),
        ("preview", 0),
        ("outsideFactor", 1),
        ("useD3D", 0),
        ("meshline", 0),
        ("transformOrder", 0),
        ("coordinate", 0),
        ("meshDivisionRatio", 1),
        ("priorDraw", 0),
        ("smoothing", 1),
        ("bodyScale", 1),
        ("modified", 0),
        ("drawvisible", 1),
        ("drawOpacity", 1),
        ("opengl", 0),
        ("directEdit", 0),
        ("debugPrint", 0),
        ("defaultSyncActive", 0),
        ("defaultTransformOrder", 0),
    ] {
        rt.set_object_member(c, key, Variant::Integer(n));
    }
    for k in [
        "cameraTarget",
        "__motionModule",
        "__motionMetadata",
    ] {
        rt.set_object_member(c, k, Variant::Void);
    }
    for op in ["bounds", "processedMeshVerticesNum"] {
        rt.register_object_native_property(
            c,
            op,
            move |rt: &mut Rt, t| geometry::measure(rt, this_of(rt, t, op)?, op, &[]),
            read_only,
        );
    }
    for op in ["hitTest", "contains"] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            geometry::measure(rt, this_of(rt, t, op)?, op, &a)
        });
    }
    for op in [
        "module",
        "metadata",
        "playCallback",
        "busy",
        "stealthChara",
        "cameraPosition",
        "left",
        "top",
    ] {
        rt.register_object_native_property(
            c,
            op,
            move |rt: &mut Rt, t| {
                let h = this_of(rt, t, op)?;
                let p = player(rt, h)?;
                Ok(match op {
                    "left" | "top" => {
                        Variant::Real(p.view.channels[usize::from(op == "top")].value().into())
                    }
                    "busy" => Variant::Integer(
                        (p.clock.playing
                            || p.control.player().is_animating()
                            || p.control.player().is_timeline_playing(""))
                        .into(),
                    ),
                    "stealthChara" => Variant::String(p.object.clone()),
                    "playCallback" => Variant::Integer(
                        rt.object_member(h, "__motionPlayCallback")
                            .is_truthy()
                            .into(),
                    ),
                    "cameraPosition" => camera(rt, h)?,
                    _ => {
                        let override_key = if op == "module" {
                            "__motionModule"
                        } else {
                            "__motionMetadata"
                        };
                        let v = rt.object_member(h, override_key);
                        if !matches!(v, Variant::Void) {
                            return Ok(v);
                        }
                        let module = rt.host().motion.managers.get(&p.manager).and_then(|m| {
                            m.values().find(|l| {
                                p.resource
                                    .as_ref()
                                    .is_some_and(|r| Arc::ptr_eq(r, &l.resource))
                            })
                        });
                        if let Some(l) = module {
                            if op == "module" {
                                Variant::Object(l.result)
                            } else {
                                rt.object_member(l.result, "metadata")
                            }
                        } else {
                            Variant::Void
                        }
                    }
                })
            },
            move |rt: &mut Rt, t, v: Variant| {
                let h = this_of(rt, t, op)?;
                match op {
                    "left" | "top" => {
                        player_mut(rt, h)?.view.channels[usize::from(op == "top")] =
                            crysirror_puppet_eluna::motion::MotionChannel::constant(need_real(
                                &[v],
                                0,
                                op,
                            )?)
                    }
                    "metadata" => rt.set_object_member(h, "__motionMetadata", v),
                    "stealthChara" => player_mut(rt, h)?.object = v.to_tjs_string()?,
                    "cameraPosition" => {
                        rt.call_object_method(h, "setCameraOffset", vec![v])?;
                    }
                    _ => return Err(TjsError::invalid_param()),
                }
                Ok(())
            },
        );
    }
    for (op, method) in [
        ("setRot", "setRotate"),
        ("setMirror", "setFlip"),
        ("drawNitro2D", "draw"),
        ("drawToIrrlicht", "draw"),
        ("setStereovisionCameraPosition", "setCameraOffset"),
    ] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            rt.call_object_method(this_of(rt, t, op)?, method, a)
        });
    }
    for op in ["adjustGamma", "copyRect"] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let Some(layer) = target(rt, h) else {
                return Ok(Variant::Void);
            };
            let args = a
                .first()
                .and_then(object_arg)
                .and_then(|obj| rt.array_elements(obj))
                .map(|l| l.to_vec())
                .unwrap_or(a);
            rt.call_object_method(layer, op, args)
        });
    }
    for op in [
        "getRot",
        "getScale",
        "getColor",
        "show",
        "hide",
        "setVisible",
        "setOpacity",
        "isPlaying",
        "alphaOpAdd",
        "isSelectorTarget",
        "deactivateSelectorTarget",
        "emoteEdit",
        "addPlayCallback",
        "create",
        "assignState",
        "calcViewParam",
    ] {
        rt.register_object_native(c, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = this_of(rt, t, op)?;
            let p = player_mut(rt, h)?;
            match op {
                "show" | "hide" => p.visible = op == "show",
                "setVisible" => p.visible = int(&a, 0, 1)? != 0,
                "setOpacity" => p.opacity = need_real(&a, 0, op)?.clamp(0., 1.),
                "getRot" | "getScale" => {
                    return Ok(Variant::Real(
                        p.view.channels[if op == "getRot" { 3 } else { 2 }]
                            .value()
                            .into(),
                    ));
                }
                "getColor" => return Ok(Variant::Integer(p.color.argb().into())),
                "isPlaying" => return Ok(Variant::Integer(p.clock.playing.into())),
                "alphaOpAdd" => {
                    let n = rt
                        .object_member(h, "__motionAlphaAdd")
                        .to_integer()?
                        .saturating_add(1);
                    rt.set_object_member(h, "__motionAlphaAdd", Variant::Integer(n));
                    return Ok(Variant::Integer(n));
                }
                "isSelectorTarget" => {
                    return Ok(Variant::Integer(
                        rt.object_member(h, "selectorEnabled").is_truthy().into(),
                    ));
                }
                "deactivateSelectorTarget" => {
                    rt.set_object_member(h, "selectorEnabled", Variant::Integer(0))
                }
                "emoteEdit" => {
                    rt.set_object_member(h, "directEdit", Variant::Integer(1));
                    rt.set_object_member(h, "tags", a.first().cloned().unwrap_or(Variant::Void));
                }
                "addPlayCallback" => {
                    rt.set_object_member(h, "__motionPlayCallback", Variant::Integer(1))
                }
                "create" => {
                    let manager = p.manager;
                    let emote = p.speed_ratio.is_some();
                    construct_player(
                        rt,
                        Some(h),
                        vec![Variant::Object(ObjectHandle(manager))],
                        emote,
                    )?;
                    rt.set_object_member(h, "__motionModule", Variant::Void);
                    rt.set_object_member(h, "__motionMetadata", Variant::Void);
                    rt.set_object_member(h, "modified", Variant::Integer(1));
                }
                "assignState" | "calcViewParam" => {
                    let m = p.view.affine(p.affine);
                    let view = rt.alloc_array_object(m.map(|v| Variant::Real(v.into())).to_vec());
                    rt.set_object_member(h, "__motionView", Variant::Object(view));
                    rt.set_object_member(h, "modified", Variant::Integer(1));
                }
                _ => unreachable!(),
            }
            Ok(Variant::Void)
        });
    }
    methods(
        rt,
        c,
        &[
            ("getD3DAvailable", |_, _, _| Ok(Variant::Integer(0))),
            ("getCameraOffset", |rt, t, _| {
                camera(rt, this_of(rt, t, "getCameraOffset")?)
            }),
            ("setTimeline", |rt, t, a| {
                rt.call_object_method(
                    this_of(rt, t, "setTimeline")?,
                    "playTimeline",
                    vec![Variant::String(string(&a, 0, "setTimeline")?)],
                )
            }),
            ("motionList", |rt, t, _| {
                let p = player(rt, this_of(rt, t, "motionList")?)?;
                let paths = rt
                    .host()
                    .motion
                    .managers
                    .get(&p.manager)
                    .into_iter()
                    .flat_map(|m| m.keys().cloned().map(Variant::String))
                    .collect();
                Ok(Variant::Object(rt.alloc_array_object(paths)))
            }),
            ("clone", |rt, t, _| {
                let src = this_of(rt, t, "clone")?;
                let c = rt
                    .object_super_class(src)
                    .ok_or_else(TjsError::invalid_param)?;
                let copy = rt.construct(Variant::Object(c), vec![])?;
                assign(
                    rt,
                    object_arg(&copy).ok_or_else(TjsError::invalid_param)?,
                    src,
                )?;
                Ok(copy)
            }),
            ("assign", |rt, t, a| {
                assign(rt, this_of(rt, t, "assign")?, object(&a, 0)?)?;
                Ok(Variant::Void)
            }),
            ("load", |rt, t, a| {
                let h = this_of(rt, t, "load")?;
                if let Some(src) = a.first().and_then(object_arg) {
                    let manager = rt
                        .host()
                        .motion
                        .managers
                        .iter()
                        .find(|(_, m)| m.values().any(|l| l.result == src))
                        .map(|(id, _)| *id)
                        .ok_or_else(TjsError::invalid_param)?;
                    player_mut(rt, h)?.manager = manager;
                    rt.set_object_member(h, "__motionModule", Variant::Object(src));
                    Ok(Variant::Void)
                } else {
                    let manager = player(rt, h)?.manager;
                    let dest = if manager == 0 {
                        player_mut(rt, h)?.manager = h.0;
                        h
                    } else {
                        ObjectHandle(manager)
                    };
                    let model = load(rt, dest, &string(&a, 0, "load")?)?;
                    rt.set_object_member(h, "__motionModule", model.clone());
                    Ok(model)
                }
            }),
        ],
    );
    for key in [
        "convergePendControl",
        "convergeHairControl",
        "convergePartsControl",
        "convergeBustControl",
        "convergeEyeControl",
        "convergeLoopControl",
        "convergeClampControl",
    ] {
        rt.register_object_native(c, key, move |rt: &mut Rt, _, a: Vec<Variant>| {
            let arg = a.first().ok_or_else(TjsError::bad_param_count)?;
            if matches!(key, "convergeLoopControl" | "convergeClampControl") {
                rt.set_object_member(c, format!("__{key}"), Variant::Real(arg.to_real()?));
                Ok(Variant::Void)
            } else {
                Err(TjsError::invalid_param())
            }
        });
    }
}

fn camera(rt: &mut Rt, h: ObjectHandle) -> Result<Variant> {
    let [x, y] = player(rt, h)?.view.camera;
    let pos = rt.alloc_dictionary_object();
    rt.set_object_member(pos, "x", Variant::Real(x.into()));
    rt.set_object_member(pos, "y", Variant::Real(y.into()));
    Ok(Variant::Object(pos))
}

pub(super) fn view_parameters(
    rt: &Rt,
    h: ObjectHandle,
    p: &Player,
    matrix: Option<[f32; 6]>,
) -> Result<([f32; 6], f32)> {
    let number = |key: &str, default: f32| -> Result<f32> {
        let v = rt.object_member(h, key);
        finite(&[v], 0, default.into(), key)
    };
    let mut affine = p.view.affine(matrix.unwrap_or(p.affine));
    let scale = number("bodyScale", 1.)?;
    for n in &mut affine[..4] {
        *n *= scale;
    }
    if number("cameraActive", 0.)? != 0.
        && let Some(camera) = p.step.as_ref().and_then(|(_, s)| s.camera_runtime.as_ref())
    {
        affine[4] += camera.screen_offset[0];
        affine[5] += camera.screen_offset[1];
    }
    let opacity = if p.visible && number("drawvisible", 1.)? != 0. {
        p.opacity * number("drawOpacity", 1.)?.clamp(0., 1.)
    } else {
        0.
    };
    Ok((affine, opacity))
}
