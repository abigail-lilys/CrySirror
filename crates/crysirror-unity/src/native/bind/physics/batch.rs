// SPDX-License-Identifier: MPL-2.0
//! Physics command batches: ray, sweep, overlap and closest-point structs in
//! guest memory. Field offsets come from the loaded release, which moved
//! fields in 2021.1 and 2022.2. Predecessor jobs finish first; results are
//! published only after validating every command and the whole destination,
//! and the returned job is already complete.
use super::*;
use glam::Quat;
use crate::native::bind::jobs;

const HIT: &str = "UnityEngine.RaycastHit";
const HANDLE: &str = "Unity.Jobs.JobHandle";

pub(super) fn word(s: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(s[offset..offset + 4].try_into().unwrap())
}
pub(super) fn scalar(s: &[u8], offset: usize) -> f32 {
    f32::from_bits(word(s, offset) as u32)
}
pub(super) fn vec(s: &[u8], offset: usize) -> Vec3 {
    Vec3::new(
        scalar(s, offset),
        scalar(s, offset + 4),
        scalar(s, offset + 8),
    )
}
/// Offset of `RaycastHit.m_Collider`.
const COLLIDER: usize = 40;

fn hit(dst: &mut [u8], id: i32, h: &SurfaceHit) {
    let (face, weights) = h.triangle.unwrap_or((u32::MAX, [1., 0., 0.]));
    for (base, v) in [(0, h.point), (12, h.normal)] {
        for (i, c) in v.to_array().into_iter().enumerate() {
            let p = base + i * 4;
            dst[p..p + 4].copy_from_slice(&c.to_le_bytes());
        }
    }
    dst[24..28].copy_from_slice(&face.to_le_bytes());
    dst[28..32].copy_from_slice(&h.distance.to_le_bytes());
    dst[32..36].copy_from_slice(&weights[1].to_le_bytes());
    dst[36..40].copy_from_slice(&weights[2].to_le_bytes());
    dst[COLLIDER..COLLIDER + 4].copy_from_slice(&id.to_le_bytes());
}
/// Byte size and named field offsets of a blittable command struct.
struct Record {
    size: usize,
    fields: Vec<(String, usize)>,
}

impl Record {
    fn of(e: &Engine, vm: &mut Runtime, name: &str) -> R<Self> {
        let ty = e.managed_type(vm, name)?;
        let size = vm.unmanaged_size(&ty)?.ok_or_else(|| host(format!("{name} is not blittable")))?;
        let (mut fields, mut at) = (Vec::new(), 0usize);
        for field in vm.instance_fields(&ty)? {
            let field_ty = vm.field_type(&field)?;
            let width = vm.unmanaged_size(&field_ty)?.ok_or_else(|| host(format!("{name} field layout")))?;
            // Every member is made of 32-bit words, or is one 64-bit id.
            at = at.next_multiple_of(if width == 8 && size % 8 == 0 { 8 } else { 4 });
            let declared = vm.assembly(field.assembly)?.field(field.token)?.name.clone();
            let plain = declared.strip_prefix('<').and_then(|n| n.split('>').next()).unwrap_or(&declared);
            fields.push((plain.to_owned(), at));
            at += width;
        }
        if at.next_multiple_of(4) != size {
            return Err(host(format!("unsupported {name} batch layout")));
        }
        Ok(Self { size, fields })
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, at)| *at)
    }

    fn at(&self, name: &str) -> R<usize> {
        self.find(name).ok_or_else(|| host(format!("physics command without {name}")))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ray,
    SphereCast,
    CapsuleCast,
    BoxCast,
    OverlapSphere,
    OverlapCapsule,
    OverlapBox,
}

struct Filter {
    mask: i32,
    triggers: bool,
    backfaces: bool,
}

/// The layer mask alone before 2022.2, `QueryParameters` (mask, multiple
/// faces, trigger interaction, back faces) since.
fn filter(record: &Record, cmd: &[u8], triggers: bool, backfaces: bool) -> R<Filter> {
    let Some(at) = record.find("queryParameters") else {
        return Ok(Filter { mask: word(cmd, record.at("layerMask")?), triggers, backfaces });
    };
    Ok(Filter {
        mask: word(cmd, at),
        triggers: match word(cmd, at + 8) {
            0 => triggers,
            1 => false,
            _ => true,
        },
        backfaces: cmd[at + 12] != 0,
    })
}

fn quat(cmd: &[u8], at: usize) -> Quat {
    Quat::from_xyzw(scalar(cmd, at), scalar(cmd, at + 4), scalar(cmd, at + 8), scalar(cmd, at + 12))
}

fn volume(kind: Kind, record: &Record, cmd: &[u8]) -> R<ShapeQuery> {
    let v = |name: &str| record.at(name).map(|at| vec(cmd, at));
    let f = |name: &str| record.at(name).map(|at| scalar(cmd, at));
    match kind {
        Kind::Ray => Err(host("a ray has no volume")),
        Kind::SphereCast | Kind::OverlapSphere => {
            let center = v(if kind == Kind::SphereCast { "origin" } else { "point" })?;
            ShapeQuery::new(&Shape::Ball { radius: f("radius")? }, Pose::at(center)).map_err(anyhow_err)
        }
        Kind::CapsuleCast => geometry::capsule(v("point1")?, v("point2")?, f("radius")?),
        Kind::OverlapCapsule => geometry::capsule(v("point0")?, v("point1")?, f("radius")?),
        Kind::BoxCast | Kind::OverlapBox => {
            let pose = Pose { translation: v("center")?, rotation: quat(cmd, record.at("orientation")?) };
            ShapeQuery::new(&Shape::Cuboid { half_extents: v("halfExtents")? }, pose).map_err(anyhow_err)
        }
    }
}

pub(super) fn length(v: &Value) -> R<usize> {
    usize::try_from(v.as_i32()?).ok().filter(|&n| n <= 1_048_576).ok_or_else(|| host("invalid physics batch length"))
}

/// `(parameters, commands, count, results, capacity, perJob, [maxHits], out job)`.
/// Each command owns `maxHits` result slots, nearest first; unused ones are
/// zero, whose collider is null.
fn run(e: &Engine, vm: &mut Runtime, a: &[Value], name: &str, kind: Kind) -> R<Option<Value>> {
    let n = length(&a[2])?;
    let capacity = length(&a[4])?;
    if length(&a[5])? == 0 {
        return Err(host("minCommandsPerJob must be positive"));
    }
    let overlap = matches!(kind, Kind::OverlapSphere | Kind::OverlapCapsule | Kind::OverlapBox);
    let record = Record::of(e, vm, name)?;
    let output = Record::of(e, vm, if overlap { "UnityEngine.ColliderHit" } else { HIT })?;
    if !overlap && output.at("m_Collider")? != COLLIDER {
        return Err(host("unsupported RaycastHit layout"));
    }
    let shared = if a.len() == 8 { Some(length(&a[6])?) } else { None };
    jobs::complete_all(e, vm)?;
    if n > 0 {
        let src = vm.read_native(a[1].as_native_int()? as usize, n * record.size)?;
        let slots = |cmd: &[u8]| -> R<usize> {
            let max = match shared {
                Some(max) => max,
                None => usize::try_from(word(cmd, record.at("maxHits")?)).unwrap_or(0),
            };
            let aimed = overlap || {
                vec(cmd, record.at("direction")?).is_finite() && !scalar(cmd, record.at("distance")?).is_nan()
            };
            if max == 0 || !aimed || kind == Kind::Ray && !vec(cmd, record.at("from")?).is_finite() {
                return Err(host(format!("invalid {name}")));
            }
            Ok(max)
        };
        let mut total = 0usize;
        for cmd in src.chunks_exact(record.size) {
            total = total.checked_add(slots(cmd)?).filter(|n| *n <= capacity).ok_or_else(|| host("physics result buffer too small"))?;
        }
        let dest = a[3].as_native_int()? as usize;
        vm.check_guest_range(dest, total * output.size)?;
        let mut bytes = vec![0; total * output.size];
        let triggers = auto::physics_flag(e, vm, "m_QueriesHitTriggers", true)?;
        let backfaces = auto::physics_flag(e, vm, "m_QueriesHitBackfaces", false)?;
        let mut rows = bytes.chunks_exact_mut(output.size);
        for cmd in src.chunks_exact(record.size) {
            let filter = filter(&record, cmd, triggers, backfaces)?;
            let max = slots(cmd)?;
            let mut out: Vec<&mut [u8]> = rows.by_ref().take(max).collect();
            let shape = if kind == Kind::Ray { None } else { Some(volume(kind, &record, cmd)?) };
            if overlap {
                let mut free = out.iter_mut();
                for id in geometry::eligible(e, filter.mask, filter.triggers)? {
                    if let Some(target) = geometry::placed(e, vm, id)?
                        && let Some(shape) = &shape
                        && shape.intersects(&target).map_err(anyhow_err)?
                    {
                        let Some(slot) = free.next() else { break };
                        slot[..4].copy_from_slice(&e.world()?.instance_id(id)?.to_le_bytes());
                    }
                }
                continue;
            }
            let direction = vec(cmd, record.at("direction")?);
            let distance = scalar(cmd, record.at("distance")?);
            let unit = direction.normalize_or_zero();
            if !(distance >= 0.) || unit == Vec3::ZERO {
                continue;
            }
            let mut found = vec![];
            for id in geometry::eligible(e, filter.mask, filter.triggers)? {
                let Some(target) = geometry::placed(e, vm, id)? else { continue };
                let hit = match &shape {
                    Some(shape) => shape.sweep(direction, distance, &target).map_err(anyhow_err)?,
                    None => target.ray_from_outside(vec(cmd, record.at("from")?), unit, distance, filter.backfaces),
                };
                found.extend(hit.map(|h| (id, h)));
            }
            found.sort_by(|a, b| a.1.distance.total_cmp(&b.1.distance).then(a.0.cmp(&b.0)));
            for (slot, (id, h)) in out.iter_mut().zip(found) {
                hit(slot, e.world()?.instance_id(id)?, &h);
            }
        }
        vm.write_native(dest, &bytes)?;
    }
    finished(e, vm, &a[a.len() - 1])
}

fn finished(e: &Engine, vm: &mut Runtime, out: &Value) -> R<Option<Value>> {
    let ty = e.managed_type(vm, HANDLE)?;
    let done = vm.default_value(&ty)?;
    put(vm, out, done)?;
    Ok(None)
}

/// ClosestPointCommand: a point, a collider and the pose it is tested at.
fn closest(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    const NAME: &str = "UnityEngine.ClosestPointCommand";
    let n = length(&a[2])?;
    if length(&a[4])? < n {
        return Err(host("closest-point result buffer too small"));
    }
    let record = Record::of(e, vm, NAME)?;
    let collider = record.find("colliderInstanceID").or_else(|| record.find("colliderEntityId"));
    let collider = collider.ok_or_else(|| host("closest-point command without a collider"))?;
    jobs::complete_all(e, vm)?;
    if n > 0 {
        let src = vm.read_native(a[1].as_native_int()? as usize, n * record.size)?;
        let mut bytes = Vec::with_capacity(n * 12);
        for cmd in src.chunks_exact(record.size) {
            let point = vec(cmd, record.at("point")?);
            let id = e.world()?.generation_from_instance_id(word(cmd, collider));
            let pose = Pose { translation: vec(cmd, record.at("position")?), rotation: quat(cmd, record.at("rotation")?) };
            let scale = vec(cmd, record.at("scale")?);
            let target = match id {
                Some(id) => {
                    let own = {
                        let w = e.world()?;
                        let tr = w.transform_of(w.owner(id)?)?;
                        w.world_matrix(tr)?.to_scale_rotation_translation().0
                    };
                    // The query uses the collider's own scale.
                    if !own.abs().abs_diff_eq(scale.abs(), 1e-3 * own.abs().max_element().max(1.0)) {
                        return Err(host("closest-point command with a scale other than the collider's"));
                    }
                    geometry::at_pose(e, vm, id, Some(pose))?
                }
                None => None,
            };
            let nearest = target.map_or(point, |t| t.closest_point(point));
            bytes.extend(nearest.to_array().into_iter().flat_map(f32::to_le_bytes));
        }
        vm.write_native(a[3].as_native_int()? as usize, &bytes)?;
    }
    finished(e, vm, &a[6])
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, method, kind) in [
        ("UnityEngine.RaycastCommand", "ScheduleRaycastBatch_Injected", Kind::Ray),
        ("UnityEngine.SpherecastCommand", "ScheduleSpherecastBatch_Injected", Kind::SphereCast),
        ("UnityEngine.CapsulecastCommand", "ScheduleCapsulecastBatch_Injected", Kind::CapsuleCast),
        ("UnityEngine.BoxcastCommand", "ScheduleBoxcastBatch_Injected", Kind::BoxCast),
        ("UnityEngine.OverlapSphereCommand", "ScheduleOverlapSphereBatch_Injected", Kind::OverlapSphere),
        ("UnityEngine.OverlapCapsuleCommand", "ScheduleOverlapCapsuleBatch_Injected", Kind::OverlapCapsule),
        ("UnityEngine.OverlapBoxCommand", "ScheduleOverlapBoxBatch_Injected", Kind::OverlapBox),
    ] {
        // 2022.2 moved maxHits from the command to the schedule call.
        for arity in [7usize, 8] {
            on(vm, e, name, &[method], arity, true, move |e, vm, a| run(e, vm, a, name, kind));
        }
    }
    on(vm, e, "UnityEngine.ClosestPointCommand", &["ScheduleClosestPointCommandBatch_Injected"], 7, true, closest);
}
#[test]
fn hit_offsets() -> anyhow::Result<()> {
    let mut out = [0; COLLIDER + 4];
    hit(
        &mut out,
        27,
        &SurfaceHit {
            point: Vec3::X,
            normal: Vec3::Y,
            distance: 3.5,
            triangle: Some((17, [0.2, 0.5, 0.3])),
        },
    );
    assert_eq!(vec(&out, 0), Vec3::X);
    assert_eq!(vec(&out, 12), Vec3::Y);
    assert_eq!(word(&out, 24), 17);
    assert_eq!(scalar(&out, 28), 3.5);
    assert_eq!(scalar(&out, 36), 0.3);
    assert_eq!(word(&out, 40), 27);
    Ok(())
}
