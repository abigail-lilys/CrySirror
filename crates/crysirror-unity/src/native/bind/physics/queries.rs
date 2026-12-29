// SPDX-License-Identifier: MPL-2.0
use super::*;

/// Unity 5.2 appended QueryTriggerInteraction to every query; earlier calls
/// always follow the project setting, which is its zero value.
fn on(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    names: &[&str],
    arity: usize,
    is_static: bool,
    f: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + Clone + 'static,
) {
    if names.iter().all(|n| n.starts_with("INTERNAL_CALL_")) {
        super::super::on_defaulted(vm, e, owner, names, arity, is_static, &[0], f);
    } else {
        super::super::on(vm, e, owner, names, arity, is_static, f);
    }
}

#[derive(Clone, Copy)]
enum Output {
    Test,
    First,
    All,
    Buffer,
}

fn scene_args<'a>(a: &'a [Value], vm: &Runtime, has_scene: bool) -> R<&'a [Value]> {
    if !has_scene {
        return Ok(a);
    }
    let id = super::scene_index(vm, &a[0])?;
    if id != 0 {
        return Err(host(format!("Unity local physics scene {id} unavailable")));
    }
    Ok(&a[1..])
}

#[derive(Clone, Copy)]
enum Abi {
    Legacy,
    Ray,
    Scene,
}
impl Abi {
    fn arity(self, count: usize) -> usize {
        count + usize::from(matches!(self, Self::Scene))
    }
}

fn bind_ray(vm: &mut Runtime, e: &Shared, owner: &str, name: &str, abi: Abi, output: Output) {
    let legacy = matches!(abi, Abi::Legacy);
    let arity = abi.arity(
        4 + usize::from(legacy) + usize::from(matches!(output, Output::First | Output::Buffer)),
    );
    on(vm, e, owner, &[name], arity, true, move |e, vm, params| {
        let a = scene_args(params, vm, matches!(abi, Abi::Scene))?;
        let (origin, direction) = if legacy {
            (e.layouts.vec3(vm, &a[0])?, e.layouts.vec3(vm, &a[1])?)
        } else {
            ray(e, vm, &a[0])?
        };
        let args = &a[1 + usize::from(legacy)..a.len() - 2];
        let (distance, out) = match output {
            Output::First if !legacy => (&args[0], args.get(1)),
            Output::Buffer | Output::First => (&args[1], args.first()),
            _ => (&args[0], None),
        };
        let distance = f32_arg(distance)?;
        let mask = a[a.len() - 2].as_i32()?;
        let include = triggers(e, vm, &a[a.len() - 1])?;
        let backfaces = auto::physics_flag(e, vm, "m_QueriesHitBackfaces", false)?;
        let mut hits = Vec::new();
        for id in geometry::eligible(e, mask, include)? {
            if let Some(hit) = geometry::placed(e, vm, id)?
                .and_then(|s| s.ray_from_outside(origin, direction, distance, backfaces))
            {
                if matches!(output, Output::Test) {
                    return Ok(boolean(true));
                }
                hits.push((id, hit));
            }
        }
        return_hits(e, vm, output, &hits, out)
    });
}

fn return_hits(
    e: &Engine,
    vm: &mut Runtime,
    output: Output,
    hits: &[(i32, SurfaceHit)],
    out: Option<&Value>,
) -> R<Option<Value>> {
    match output {
        Output::Test => Ok(boolean(false)),
        Output::First => {
            let first = hits
                .iter()
                .min_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
            let value = hit_value(e, vm, first.map(|(id, h)| (*id, h)))?;
            put(
                vm,
                out.ok_or_else(|| host("missing raycast destination"))?,
                value,
            )?;
            Ok(boolean(first.is_some()))
        }
        Output::All | Output::Buffer => {
            let values = hits
                .iter()
                .map(|(id, h)| hit_value(e, vm, Some((*id, h))))
                .collect::<R<Vec<_>>>()?;
            results(e, vm, HIT, values, out)
        }
    }
}
#[derive(Clone, Copy)]
enum Volume {
    Sphere,
    Capsule,
    Box,
}
fn overlap(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    name: &str,
    shape: Volume,
    with_scene: bool,
    buffer: bool,
    check: bool,
) {
    let size = match shape {
        Volume::Sphere => 2,
        Volume::Capsule | Volume::Box => 3,
    };
    on(
        vm,
        e,
        owner,
        &[name],
        size + 2 + usize::from(with_scene) + usize::from(buffer),
        true,
        move |e, vm, params| {
            let a = scene_args(params, vm, with_scene)?;
            let center = e.layouts.vec3(vm, &a[0])?;
            let query = match shape {
                Volume::Sphere => ShapeQuery::new(
                    &Shape::Ball {
                        radius: f32_arg(&a[1])?,
                    },
                    Pose::at(center),
                )
                .map_err(anyhow_err)?,
                Volume::Capsule => {
                    geometry::capsule(center, e.layouts.vec3(vm, &a[1])?, f32_arg(&a[2])?)?
                }
                Volume::Box => ShapeQuery::new(
                    &Shape::Cuboid {
                        half_extents: e.layouts.vec3(vm, &a[1])?,
                    },
                    Pose {
                        translation: center,
                        rotation: e.layouts.quat(vm, &a[2 + usize::from(buffer)])?,
                    },
                )
                .map_err(anyhow_err)?,
            };
            let mask = a[a.len() - 2].as_i32()?;
            let include = triggers(e, vm, &a[a.len() - 1])?;
            let mut values = Vec::new();
            for id in geometry::eligible(e, mask, include)? {
                if let Some(target) = geometry::placed(e, vm, id)? {
                    if query.intersects(&target).map_err(anyhow_err)? {
                        // Check* only asks whether anything overlaps.
                        if check {
                            return Ok(boolean(true));
                        }
                        values.push(e.world()?.wrapper_opt(Some(id)))
                    }
                }
            }
            if check {
                return Ok(boolean(false));
            }
            let out = buffer.then(|| {
                &a[if matches!(shape, Volume::Box) {
                    2
                } else {
                    size
                }]
            });
            results(e, vm, COL, values, out)
        },
    );
}

/// Rigidbody.SweepTest: the body's colliders swept along `direction`
/// against every other collider on a layer its layer collides with.
fn body_sweep(e: &Engine, vm: &mut Runtime, body: i32, direction: Vec3, max: f32, triggers: bool) -> R<Vec<(i32, SurfaceHit)>> {
    let layer = { let w = e.world()?; w.go(w.owner(body)?)?.layer };
    let mask = super::body::collision_mask(e, layer.clamp(0, 31) as u32)? as i32;
    let all = geometry::eligible(e, -1, true)?;
    let mut own = Vec::new();
    for &c in &all {
        if super::body::body_of(e, c)? == Some(body) && let Some(q) = geometry::placed(e, vm, c)? {
            own.push(q);
        }
    }
    let mut hits: Vec<(i32, SurfaceHit)> = Vec::new();
    if max < 0.0 || direction.try_normalize().is_none() {
        return Ok(hits);
    }
    for id in geometry::eligible(e, mask, triggers)? {
        if super::body::body_of(e, id)? == Some(body) {
            continue;
        }
        let Some(target) = geometry::placed(e, vm, id)? else { continue };
        let mut best: Option<SurfaceHit> = None;
        for q in &own {
            if let Some(hit) = q.sweep(direction, max, &target).map_err(anyhow_err)?
                && best.as_ref().is_none_or(|b| hit.distance < b.distance)
            {
                best = Some(hit);
            }
        }
        if let Some(hit) = best {
            hits.push((id, hit));
        }
    }
    Ok(hits)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const RB: &str = "UnityEngine.Rigidbody";
    // (direction, maxDistance, qti, ref hasHit, out hit) and the legacy
    // static form (self, direction, out hit, maxDistance, qti).
    on(vm, e, RB, &["SweepTest_Injected"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let dir = e.layouts.vec3(vm, &a[1])?;
        let include = triggers(e, vm, &a[3])?;
        let hits = body_sweep(e, vm, id, dir, f32_arg(&a[2])?, include)?;
        let found = return_hits(e, vm, Output::First, &hits, Some(&a[5]))?;
        put(vm, &a[4], found.unwrap_or(Value::I32(0)))?;
        Ok(None)
    });
    on(vm, e, RB, &["INTERNAL_CALL_SweepTest"], 5, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let dir = e.layouts.vec3(vm, &a[1])?;
        let include = triggers(e, vm, &a[4])?;
        let hits = body_sweep(e, vm, id, dir, f32_arg(&a[3])?, include)?;
        return_hits(e, vm, Output::First, &hits, Some(&a[2]))
    });
    on(vm, e, RB, &["Internal_SweepTestAll_Injected"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let dir = e.layouts.vec3(vm, &a[1])?;
        let include = triggers(e, vm, &a[3])?;
        let hits = body_sweep(e, vm, id, dir, f32_arg(&a[2])?, include)?;
        return_hits(e, vm, Output::All, &hits, None)
    });
    on(vm, e, RB, &["INTERNAL_CALL_SweepTestAll"], 4, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let dir = e.layouts.vec3(vm, &a[1])?;
        let include = triggers(e, vm, &a[3])?;
        let hits = body_sweep(e, vm, id, dir, f32_arg(&a[2])?, include)?;
        return_hits(e, vm, Output::All, &hits, None)
    });

    for (o, name, abi, output) in [
        (
            PHYS,
            "INTERNAL_CALL_Internal_RaycastTest",
            Abi::Legacy,
            Output::Test,
        ),
        (
            PHYS,
            "INTERNAL_CALL_Internal_Raycast",
            Abi::Legacy,
            Output::First,
        ),
        (PHYS, "INTERNAL_CALL_RaycastAll", Abi::Legacy, Output::All),
        (
            PHYS,
            "INTERNAL_CALL_RaycastNonAlloc",
            Abi::Legacy,
            Output::Buffer,
        ),
        (PHYS, "Query_RaycastTest_Injected", Abi::Ray, Output::Test),
        (PHYS, "Internal_Raycast_Injected", Abi::Ray, Output::First),
        (PHYS, "Internal_RaycastAll_Injected", Abi::Ray, Output::All),
        (
            PHYS,
            "Internal_RaycastNonAlloc_Injected",
            Abi::Ray,
            Output::Buffer,
        ),
        (
            SCENE,
            "Internal_RaycastTest_Injected",
            Abi::Scene,
            Output::Test,
        ),
        (
            SCENE,
            "Internal_Raycast_Injected",
            Abi::Scene,
            Output::First,
        ),
        (
            PHYS,
            "Internal_RaycastAll_Injected",
            Abi::Scene,
            Output::All,
        ),
        (
            SCENE,
            "Internal_RaycastNonAlloc_Injected",
            Abi::Scene,
            Output::Buffer,
        ),
    ] {
        bind_ray(vm, e, o, name, abi, output);
    }
    bind_sweeps(vm, e);
    for (base, shape) in [
        ("OverlapSphere", Volume::Sphere),
        ("OverlapCapsule", Volume::Capsule),
        ("OverlapBox", Volume::Box),
    ] {
        for buffer in [false, true] {
            let method = format!("{base}{}", if buffer { "NonAlloc" } else { "" });
            overlap(vm, e, PHYS, &format!("INTERNAL_CALL_{method}"), shape, false, buffer, false);
            overlap(vm, e, PHYS, &format!("{method}_Injected"), shape, false, buffer, false);
            overlap(vm, e, PHYS, &format!("{method}_Internal_Injected"), shape, true, buffer, false);
            if buffer {
                overlap(vm, e, SCENE, &format!("{method}_Internal_Injected"), shape, true, buffer, false);
            }
        }
    }
    for (base, shape) in [("CheckSphere", Volume::Sphere), ("CheckCapsule", Volume::Capsule), ("CheckBox", Volume::Box)] {
        overlap(vm, e, PHYS, &format!("INTERNAL_CALL_{base}"), shape, false, false, true);
        overlap(vm, e, PHYS, &format!("{base}_Injected"), shape, false, false, true);
        overlap(vm, e, PHYS, &format!("{base}_Internal_Injected"), shape, true, false, true);
    }
}

fn sweep(
    vm: &mut Runtime,
    e: &Shared,
    owner: &str,
    name: &str,
    abi: Abi,
    volume: Volume,
    output: Output,
) {
    let sphere = matches!(volume, Volume::Sphere);
    let arity = abi.arity(7 - usize::from(sphere) + usize::from(!matches!(output, Output::All)));
    on(vm, e, owner, &[name], arity, true, move |e, vm, params| {
        let a = scene_args(params, vm, matches!(abi, Abi::Scene))?;
        let buffer = matches!(output, Output::Buffer);
        let first = matches!(output, Output::First);
        let legacy = matches!(abi, Abi::Legacy);
        let center = e.layouts.vec3(vm, &a[0])?;
        let (query, direction) = match volume {
            Volume::Sphere => (
                ShapeQuery::new(
                    &Shape::Ball {
                        radius: f32_arg(&a[1])?,
                    },
                    Pose::at(center),
                )
                .map_err(anyhow_err)?,
                e.layouts.vec3(vm, &a[2])?,
            ),
            Volume::Capsule => (
                geometry::capsule(center, e.layouts.vec3(vm, &a[1])?, f32_arg(&a[2])?)?,
                e.layouts.vec3(vm, &a[3])?,
            ),
            Volume::Box => {
                let (orientation, direction) = if legacy && first {
                    (2, 3)
                } else {
                    (3 + usize::from(buffer), 2)
                };
                (
                    ShapeQuery::new(
                        &Shape::Cuboid {
                            half_extents: e.layouts.vec3(vm, &a[1])?,
                        },
                        Pose {
                            translation: center,
                            rotation: e.layouts.quat(vm, &a[orientation])?,
                        },
                    )
                    .map_err(anyhow_err)?,
                    e.layouts.vec3(vm, &a[direction])?,
                )
            }
        };
        let max_index = a.len() - 3 - usize::from(first && !legacy);
        let max = f32_arg(&a[max_index])?;
        let mask = a[a.len() - 2].as_i32()?;
        let triggers = triggers(e, vm, &a[a.len() - 1])?;
        let out = match output {
            Output::First => Some(&a[if legacy { max_index - 1 } else { max_index + 1 }]),
            Output::Buffer => Some(
                &a[if matches!(volume, Volume::Box) {
                    3
                } else {
                    max_index - 1
                }],
            ),
            _ => None,
        };
        let mut hits = Vec::new();
        if max >= 0.0 && direction.try_normalize().is_some() {
            for id in geometry::eligible(e, mask, triggers)? {
                if let Some(target) = geometry::placed(e, vm, id)?
                    && let Some(hit) = query.sweep(direction, max, &target).map_err(anyhow_err)?
                {
                    hits.push((id, hit));
                }
            }
        }
        return_hits(e, vm, output, &hits, out)
    })
}

fn bind_sweeps(vm: &mut Runtime, e: &Shared) {
    for (stem, shape) in [
        ("SphereCast", Volume::Sphere),
        ("CapsuleCast", Volume::Capsule),
        ("BoxCast", Volume::Box),
    ] {
        let regular_all = if matches!(shape, Volume::Box) {
            "Internal"
        } else {
            "Query"
        };
        for (output, legacy, current) in [
            (
                Output::First,
                format!("INTERNAL_CALL_Internal_{stem}"),
                format!("Query_{stem}_Injected"),
            ),
            (
                Output::Buffer,
                format!("INTERNAL_CALL_{stem}NonAlloc"),
                format!("Internal_{stem}NonAlloc_Injected"),
            ),
            (
                Output::All,
                format!("INTERNAL_CALL_{stem}All"),
                format!("{regular_all}_{stem}All_Injected"),
            ),
        ] {
            sweep(vm, e, PHYS, &legacy, Abi::Legacy, shape, output);
            sweep(vm, e, PHYS, &current, Abi::Ray, shape, output);
            // 2018.3 declares every scene form on Physics.
            sweep(vm, e, PHYS, &current, Abi::Scene, shape, output);
            if !matches!(output, Output::All) {
                sweep(vm, e, SCENE, &current, Abi::Scene, shape, output);
            }
        }
    }
}
