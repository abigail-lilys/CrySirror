// SPDX-License-Identifier: MPL-2.0
//! Unity 3/4 InteractiveCloth. Force arguments are world space. Attachment
//! points follow the collider transform rather than the cloth transform.
use super::*;
use crate::native::math::boolean;
use crate::native::bind::physics;
const IC: &str = "UnityEngine.InteractiveCloth";

struct Anchor {
    collider: i32,
    local: Vec3,
    tearable: bool,
    two_way: bool,
}
pub(super) struct Interaction {
    area: Vec<f32>,
    anchors: HashMap<usize, Anchor>,
    velocity: Vec<Vec3>,
    acceleration: Vec<Vec3>,
    torn: bool,
}
impl Interaction {
    pub(super) fn new(vertices: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        let mut area = vec![0.; vertices.len()];
        for &tri in triangles {
            let [a, b, c] = tri.map(|i| i as usize);
            if a.max(b).max(c) >= vertices.len() {
                continue;
            }
            let share = (vertices[b] - vertices[a])
                .cross(vertices[c] - vertices[a])
                .length()
                / 6.;
            for i in [a, b, c] {
                area[i] += share;
            }
        }
        Self {
            area,
            anchors: HashMap::new(),
            velocity: vec![Vec3::ZERO; vertices.len()],
            acceleration: vec![Vec3::ZERO; vertices.len()],
            torn: false,
        }
    }
    fn mass(&self, i: usize, density: f32) -> f32 {
        (density * self.area[i]).max(1e-6)
    }
    fn add(
        &mut self,
        positions: &[Vec3],
        world: Mat4,
        force: Vec3,
        point: Vec3,
        radius: f32,
        mode: i32,
        density: f32,
    ) {
        let local = world.inverse().transform_vector3(force);
        for (i, &p) in positions.iter().enumerate() {
            let distance = world.transform_point3(p).distance(point);
            if distance >= radius {
                continue;
            }
            let weighted = local * (1. - distance / radius);
            let mass = self.mass(i, density);
            match mode {
                1 => self.velocity[i] += weighted / mass,
                2 => self.velocity[i] += weighted,
                5 => self.acceleration[i] += weighted,
                _ => self.acceleration[i] += weighted / mass,
            }
        }
    }
    pub(super) fn advance(
        &mut self,
        sim: &mut Cloth,
        targets: &mut [Vec3],
        coeff: &mut [Coefficient],
        f: &Fields,
        world: Mat4,
        matrices: &HashMap<i32, Mat4>,
        dt: f32,
        frequency: f32,
        reactions: &mut Vec<(i32, Vec3, Vec3)>,
    ) {
        if dt <= 0. {
            return;
        }
        let density = num(f, "m_Density", 1.).max(1e-6);
        let response = num(f, "m_AttachmentResponse", 1.).clamp(0., 1.);
        let limit = num(f, "m_AttachmentTearFactor", 1.5).max(1.);
        let pressure = num(f, "m_Pressure", 0.);
        let inv = world.inverse();
        let substep = dt / (dt * frequency.max(1.)).ceil().clamp(1., 32.);
        if pressure != 0. {
            for t in &sim.triangles {
                let [a, b, c] = t.map(|i| sim.positions[i as usize]);
                let force = (b - a).cross(c - a) * (pressure / 6.);
                for &i in t {
                    let i = i as usize;
                    let mass = self.mass(i, density);
                    self.acceleration[i] += force / mass;
                }
            }
        }
        for (i, p) in sim.positions.iter_mut().enumerate() {
            let delta = self.velocity[i] + self.acceleration[i] * dt;
            self.velocity[i] = Vec3::ZERO;
            self.acceleration[i] = Vec3::ZERO;
            *p += delta * substep;
            targets[i] = *p;
            coeff[i] = Coefficient::default();
            let Some(anchor) = self.anchors.get(&i) else {
                continue;
            };
            let Some(matrix) = matrices.get(&anchor.collider) else {
                self.anchors.remove(&i);
                continue;
            };
            let point = matrix.transform_point3(anchor.local);
            let diff = inv.transform_point3(point) - *p;
            if anchor.tearable && diff.length() > (limit - 1.) * self.area[i].sqrt().max(0.001) {
                self.torn = true;
                self.anchors.remove(&i);
                continue;
            }
            targets[i] += diff * response;
            coeff[i].max_distance = 0.;
            if anchor.two_way {
                let impulse =
                    world.transform_vector3(diff) * (-self.mass(i, density) * response / dt);
                reactions.push((anchor.collider, impulse, point));
            }
        }
    }
}
fn matrix(e: &Engine, id: i32) -> R<Mat4> {
    let w = e.world()?;
    w.world_matrix(w.transform_of(w.owner(id)?)?)
}
pub(super) fn matrices(e: &Engine, k: Key) -> R<HashMap<i32, Mat4>> {
    let ids = with_states(|s| {
        s.get(&k).and_then(|st| st.interactive.as_ref()).map(|i| {
            i.anchors
                .values()
                .map(|a| a.collider)
                .collect::<std::collections::HashSet<_>>()
        })
    })?;
    let mut result = HashMap::new();
    if let Some(ids) = ids {
        for id in ids {
            if e.world()?.objects.contains_key(&id) {
                result.insert(id, matrix(e, id)?);
            }
        }
    }
    Ok(result)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !matches!(e.unity_version.split('.').next(), Some("3" | "4")) {
        return;
    }
    use props::P;
    props::table(
        vm,
        e,
        IC,
        &[
            ("friction", "m_Friction", P::Float(0.5)),
            ("density", "m_Density", P::Float(1.)),
            ("pressure", "m_Pressure", P::Float(0.)),
            ("collisionResponse", "m_CollisionResponse", P::Float(1.)),
            ("attachmentResponse", "m_AttachmentResponse", P::Float(1.)),
            (
                "attachmentTearFactor",
                "m_AttachmentTearFactor",
                P::Float(1.5),
            ),
            ("tearFactor", "m_TearFactor", P::Float(1.5)),
        ],
    );
    on(vm, e, IC, &["get_mesh"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        props::get_object(e, vm, id, "m_Mesh").map(Some)
    });
    on(vm, e, IC, &["set_mesh"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        props::set_object(e, id, "m_Mesh", &a[1])?;
        with_states(|s| s.remove(&key(e, id)))?;
        Ok(None)
    });
    on(vm, e, IC, &["get_isTeared"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(with_states(|s| {
            s.get(&key(e, id))
                .and_then(|st| st.interactive.as_ref())
                .is_some_and(|i| i.torn)
        })?))
    });
    on(
        vm,
        e,
        IC,
        &["INTERNAL_CALL_AddForceAtPosition"],
        5,
        true,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let force = e.layouts.vec3(vm, &a[1])?;
            let point = e.layouts.vec3(vm, &a[2])?;
            let radius = f32_arg(&a[3])?;
            let mode = a[4].as_i32()?;
            if !(force.is_finite() && point.is_finite() && radius.is_finite() && radius > 0.) {
                return Err(host("invalid InteractiveCloth force or radius"));
            }
            let world = matrix(e, id)?;
            let density = props::get_num(e, id, "m_Density", 1.)? as f32;
            read(e, vm, id, |s| {
                if let Some(i) = &mut s.interactive {
                    i.add(&s.sim.positions, world, force, point, radius, mode, density);
                }
            })?
            .ok_or_else(|| host("InteractiveCloth needs a mesh and ClothRenderer"))?;
            Ok(None)
        },
    );
    on(vm, e, IC, &["AttachToCollider"], 3, false, |e, vm, a| {
        let (id, c) = {
            let w = e.world()?;
            (w.id(&a[0])?, w.id(&a[1])?)
        };
        let tearable = bool_arg(&a[2])?;
        let two_way = bool_arg(&a[3])?;
        let shape = physics::geometry::placed(e, vm, c)?
            .ok_or_else(|| host("unsupported cloth collider"))?;
        let world = matrix(e, id)?;
        let inv = matrix(e, c)?.inverse();
        read(e, vm, id, |s| {
            if let Some(i) = &mut s.interactive {
                for (idx, &p) in s.sim.positions.iter().enumerate() {
                    let point = world.transform_point3(p);
                    if shape.closest_point(point).distance_squared(point) < 1e-8 {
                        i.anchors.insert(
                            idx,
                            Anchor {
                                collider: c,
                                local: inv.transform_point3(point),
                                tearable,
                                two_way,
                            },
                        );
                    }
                }
            }
        })?
        .ok_or_else(|| host("InteractiveCloth needs a mesh and ClothRenderer"))?;
        Ok(None)
    });
    on(vm, e, IC, &["DetachFromCollider"], 1, false, |e, _, a| {
        let (id, c) = {
            let w = e.world()?;
            (w.id(&a[0])?, w.id(&a[1])?)
        };
        with_states(|s| {
            if let Some(i) = s.get_mut(&key(e, id)).and_then(|s| s.interactive.as_mut()) {
                i.anchors.retain(|_, anchor| anchor.collider != c);
            }
        })?;
        Ok(None)
    });
}

#[test]
fn point_force_and_moving_attachment() {
    let v = [Vec3::ZERO, Vec3::X, Vec3::Y];
    let mut c = [Coefficient::default(); 3];
    let mut mesh = Cloth::new(&v, &[[0, 1, 2]], &c);
    let mut i = Interaction::new(&v, &[[0, 1, 2]]);
    let mut targets = v;
    i.add(&v, Mat4::IDENTITY, Vec3::Z, Vec3::ZERO, 0.5, 1, 3.);
    i.anchors.insert(
        1,
        Anchor {
            collider: 7,
            local: Vec3::X,
            tearable: false,
            two_way: true,
        },
    );
    let mut reactions = vec![];
    let m = HashMap::from([(7, Mat4::from_translation(Vec3::Y))]);
    i.advance(
        &mut mesh,
        &mut targets,
        &mut c,
        &Fields::default(),
        Mat4::IDENTITY,
        &m,
        0.1,
        10.,
        &mut reactions,
    );
    assert!((mesh.positions[0].z - 0.2).abs() < 1e-5);
    assert_eq!(mesh.positions[2], v[2]);
    assert_eq!(targets[1], Vec3::X + Vec3::Y);
    assert_eq!(c[1].max_distance, 0.);
    assert!(reactions[0].1.y < 0.);
    i.advance(
        &mut mesh,
        &mut targets,
        &mut c,
        &Fields::default(),
        Mat4::IDENTITY,
        &HashMap::new(),
        0.1,
        10.,
        &mut reactions,
    );
    assert!(i.anchors.is_empty());
    assert_eq!(c[1], Coefficient::default());
}
