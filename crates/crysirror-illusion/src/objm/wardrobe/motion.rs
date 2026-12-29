// SPDX-License-Identifier: MPL-2.0
//! B01 bindings for the shared mesh cloth solver. The VM owns all particles.
//! Mesh indices and joint positions here are in preview space, before orbit.
use anyhow::{Result, ensure};
use crysirror_physics::cloth::{Cloth, ClothCollider, ClothParams, ClothSphere, Coefficient};
use crysirror_scene::primitive_scene::{Primitive, Shape};
use glam::Vec3;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy)]
enum Layer {
    Skirt,
    Shirt,
    Hair,
}
impl Layer {
    // Weights are in B01 model units. Pin the waistband, shirt yoke,
    // sleeves and scalp. Let travel grow towards the ends of the panels.
    fn travel(self, p: Vec3) -> f32 {
        match self {
            Self::Skirt => 0.48 * ((12.1 - p.y) / 3.1).clamp(0., 1.),
            Self::Shirt if p.x.abs() < 1.78 => 0.16 * ((15.4 - p.y) / 2.2).clamp(0., 1.),
            Self::Shirt => 0.,
            Self::Hair => 0.42 * ((19.5 - p.y) / 4.).clamp(0., 1.),
        }
    }
}
struct Panel {
    meshes: Vec<usize>,
    // Split UVs at the seam must still share a single particle.
    corners: Vec<usize>,
    targets: Vec<Vec3>,
    coeff: Vec<Coefficient>,
    cloth: Cloth,
    backstops: Vec<Vec3>,
}
impl Panel {
    fn bind(layer: Layer, meshes: Vec<usize>, objects: &[Primitive]) -> Result<Option<Self>> {
        let mut ids = BTreeMap::new();
        let mut targets = Vec::new();
        let mut corners = Vec::new();
        let mut triangles = Vec::new();
        for &index in &meshes {
            let Shape::Mesh(tris) = &objects[index].shape else {
                anyhow::bail!("B01 panel is not a mesh")
            };
            ensure!(triangles.len() + tris.len() <= 32768, "oversized B01 panel");
            for tri in tris.iter() {
                let face = tri.map(|(pos, _)| {
                    let p = Vec3::from(pos);
                    let id = *ids
                        .entry(pos.map(|v| (v * 1000.).round() as i32))
                        .or_insert_with(|| {
                            targets.push(p);
                            targets.len() - 1
                        });
                    corners.push(id);
                    id as u32
                });
                triangles.push(face);
            }
        }
        ensure!(
            targets.len() <= 8192 && targets.iter().all(|p| p.is_finite()),
            "invalid B01 cloth vertices"
        );
        let coeff: Vec<_> = targets
            .iter()
            .map(|&p| Coefficient {
                max_distance: layer.travel(p),
                collision_sphere_distance: 0.,
            })
            .collect();
        if !coeff.iter().any(|c| c.max_distance > 0.) {
            return Ok(None);
        }
        let cloth = Cloth::new(&targets, &triangles, &coeff);
        let backstops = if matches!(layer, Layer::Shirt) {
            vec![Vec3::ZERO; targets.len()]
        } else {
            Vec::new()
        };
        Ok(Some(Self {
            backstops,
            meshes,
            corners,
            targets,
            coeff,
            cloth,
        }))
    }

    fn advance(
        &mut self,
        objects: &mut [Primitive],
        seconds: f32,
        colliders: &[ClothCollider],
        waist: Vec3,
    ) -> Result<()> {
        let mut ids = self.corners.iter();
        for &i in &self.meshes {
            let Shape::Mesh(faces) = &objects[i].shape else {
                anyhow::bail!("missing B01 panel")
            };
            for (pos, _) in faces.iter().flatten() {
                let Some(&id) = ids.next() else {
                    anyhow::bail!("B01 panel grew")
                };
                self.targets[id] = Vec3::from(*pos);
            }
        }
        ensure!(ids.len() == 0, "B01 panel shrank");
        let params = ClothParams {
            gravity: Vec3::new(0., -106., 0.),
            damping: 0.34,
            stretching_stiffness: 0.93,
            bending_stiffness: 0.31,
            stiffness_frequency: 36.,
            solver_frequency: 125.,
            friction: 0.38,
            ..Default::default()
        };
        // The shirt sits outside the waistband. Its backstop follows
        // the pelvis while still allowing tangential motion of the hem.
        for (n, target) in self.backstops.iter_mut().zip(&self.targets) {
            *n = (*target - waist) * Vec3::new(1., 0., 1.);
        }
        self.cloth.step(
            seconds,
            &params,
            &self.targets,
            &self.backstops,
            &self.coeff,
            colliders,
        );
        self.publish(objects)
    }
    fn publish(&self, objects: &mut [Primitive]) -> Result<()> {
        let mut ids = self.corners.iter();
        for &i in &self.meshes {
            if let Shape::Mesh(faces) = &mut objects[i].shape {
                for ((pos, _), &index) in Arc::make_mut(faces).iter_mut().flatten().zip(&mut ids) {
                    let p = self.cloth.positions[index];
                    ensure!(p.is_finite(), "invalid B01 cloth position");
                    *pos = p.to_array();
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Motion {
    panels: Vec<Panel>,
    last: Option<u64>,
}
impl Motion {
    pub(super) fn apply(
        &mut self,
        objects: &mut [Primitive],
        groups: [Vec<usize>; 3],
        bones: [Vec3; 6],
        tick: u64,
    ) -> Result<()> {
        // A camera redraw may sample the same pose more than once. Keep
        // particle positions and velocities until simulation time advances.
        if self.last == Some(tick) {
            for panel in &self.panels {
                panel.publish(objects)?;
            }
            return Ok(());
        }
        let elapsed = self
            .last
            .replace(tick)
            .map_or(0, |prev| tick.saturating_sub(prev));
        if elapsed == 0 || elapsed > 4 {
            // New appearance, newly visible model or suspended host. Start
            // at the current pose with zero velocity, never replay stale time.
            self.panels.clear();
            for (layer, group) in [Layer::Skirt, Layer::Shirt, Layer::Hair]
                .into_iter()
                .zip(groups)
            {
                if let Some(panel) = Panel::bind(layer, group, objects)? {
                    self.panels.push(panel);
                }
            }
            return Ok(());
        }
        let capsule = |a: usize, b: usize, r0, r1| {
            ClothCollider::Capsule(
                ClothSphere {
                    center: bones[a],
                    radius: r0,
                },
                ClothSphere {
                    center: bones[b],
                    radius: r1,
                },
            )
        };
        let colliders = [
            capsule(0, 1, 0.96, 0.69),
            capsule(2, 3, 0.96, 0.69),
            capsule(4, 5, 1.15, 0.98),
        ];
        for panel in &mut self.panels {
            panel.advance(objects, elapsed as f32 * 0.04, &colliders, bones[4])?;
        }
        Ok(())
    }
}

#[cfg(test)]
impl Motion {
    pub(crate) fn displacements(&self) -> Vec<f32> {
        self.panels
            .iter()
            .map(|panel| {
                let mut max = 0f32;
                let mut pinned = 0;
                for ((p, target), c) in panel
                    .cloth
                    .positions
                    .iter()
                    .zip(&panel.targets)
                    .zip(&panel.coeff)
                {
                    let d = p.distance(*target);
                    assert!(d <= c.max_distance + 0.0001);
                    if c.max_distance == 0. {
                        assert_eq!(d, 0.);
                        pinned += 1;
                    }
                    max = max.max(d);
                }
                assert!(pinned > 0);
                max
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn panel(x: f32) -> Vec<Primitive> {
        let a = ([x, 13., 0.], [0., 0.]);
        let b = ([x + 1., 13., 0.], [1., 0.]);
        let c = ([x, 9., 0.], [0., 1.]);
        let d = ([x + 1., 9., 0.], [1., 1.]);
        vec![Primitive {
            shape: Shape::Mesh(Arc::from([[a, b, c], [(c.0, [0.5, 0.5]), b, d]])),
            chain: vec![],
            color: [255; 3],
            opacity: 1.,
            lit: false,
            texture: None,
        }]
    }
    #[test]
    fn weld_collision_settle_resume() -> Result<()> {
        let mut state = Motion::default();
        let groups = || [vec![0], vec![], vec![]];
        let far = [Vec3::splat(100.); 6];
        let mut body = far;
        body[0] = Vec3::new(0., 11., -0.55);
        body[1] = Vec3::new(0., 8., -0.55);
        state.apply(&mut panel(0.), groups(), far, 0)?;
        assert_eq!(state.panels[0].cloth.positions.len(), 4);
        let mut mesh = panel(0.);
        state.apply(&mut mesh, groups(), body, 1)?;
        let Shape::Mesh(faces) = &mesh[0].shape else {
            panic!()
        };
        assert_eq!(faces[0][2].0, faces[1][0].0);
        assert_ne!(faces[0][2].1, faces[1][0].1);
        assert!(faces[0][2].0[2] > 0.1);
        let contact = state.displacements()[0];
        for frame in 2..100 {
            state.apply(&mut panel(0.), groups(), far, frame)?;
        }
        assert!(state.displacements()[0] < contact);
        state.apply(&mut panel(1.), groups(), body, 130)?;
        assert_eq!(state.displacements(), [0.]);
        Ok(())
    }
}
