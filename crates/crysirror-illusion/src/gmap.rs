// SPDX-License-Identifier: MPL-2.0
//! Gmap10 is the on-disk layout read by the x86 2004 build at VA 0x40e9aa.
//! A pair table stores complete precomputed paths, not an adjacency matrix.
use super::Reader;
use anyhow::{Result, ensure};
use crysirror_physics::{BodyDesc, BodyHandle, BodyKey, ColliderDesc, PhysicsWorld, Shape};
use glam::Vec3;
use std::sync::Arc;

const PARTS: usize = 10;
const STRIDE: usize = 255;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub position: Vec3,
    pub auxiliary: Vec3,
    pub tags: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub normal: Vec3,
    pub cross: Vec3,
    pub distance: f32,
}

#[derive(Debug)]
pub struct Mesh {
    pub part: u8,
    vertices: Arc<Vec<Vec3>>,
    triangles: Arc<Vec<[u32; 3]>>,
    pub planes: Vec<Plane>,
}

#[derive(Debug)]
pub struct GroundMap {
    pub meshes: Vec<Mesh>,
    nodes: Vec<Node>,
    paths: Vec<u8>,
    ends: Vec<usize>,
}

impl GroundMap {
    pub(crate) fn nearest(&self, point: Vec3) -> Result<usize> {
        ensure!(point.is_finite(), "invalid AI2 target");
        self.nodes
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                a.position
                    .distance_squared(point)
                    .total_cmp(&b.position.distance_squared(point))
            })
            .map(|(i, _)| i)
            .ok_or_else(|| anyhow::anyhow!("empty ground map"))
    }
    /// Bound input before any count-driven allocation. The length equation
    /// also distinguishes unrelated headerless .dat files from this layout.
    pub const MAX_BYTES: usize = 64 * 1024 * 1024;
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= Self::MAX_BYTES, "ILLUSION gmap size limit");
        let mut r = Reader(bytes);
        let count = r.word()? as usize;
        ensure!(
            (1..=STRIDE).contains(&count),
            "invalid ILLUSION gmap node count"
        );
        let mut indices = [0usize; PARTS];
        for n in &mut indices {
            *n = r.word()? as usize;
        }
        let mut vertices = [0usize; PARTS];
        for n in &mut vertices {
            *n = r.word()? as usize;
        }
        let mut size = (count * 27 + count * count * (STRIDE + 1)) as u64;
        for (&i, &v) in indices.iter().zip(&vertices) {
            ensure!(
                i % 3 == 0 && (v == 0) == (i == 0),
                "invalid ILLUSION mesh counts"
            );
            size += (v as u64) * 12 + (i as u64 / 3) * 76;
        }
        ensure!(size == r.0.len() as u64, "invalid ILLUSION gmap layout");

        let mut meshes = Vec::new();
        for part in 0..PARTS {
            if indices[part] == 0 {
                continue;
            }
            let points = (0..vertices[part])
                .map(|_| r.xyz())
                .collect::<Result<Vec<_>>>()?;
            let mut triangles = Vec::with_capacity(indices[part] / 3);
            for _ in 0..indices[part] / 3 {
                let tri = [r.word()?, r.word()?, r.word()?];
                ensure!(
                    tri.iter().all(|&i| (i as usize) < points.len()),
                    "ILLUSION mesh index outside part {part}"
                );
                triangles.push(tri);
            }
            let mut planes = Vec::with_capacity(triangles.len());
            for tri in &triangles {
                planes.push(Plane {
                    normal: r.xyz()?,
                    cross: r.xyz()?,
                    distance: r.scalar()?,
                });
                for &idx in tri {
                    ensure!(
                        r.xyz()? == points[idx as usize],
                        "ILLUSION triangle copy disagrees with mesh"
                    );
                }
            }
            meshes.push(Mesh {
                part: part as u8,
                vertices: Arc::new(points),
                triangles: Arc::new(triangles),
                planes,
            });
        }

        let mut nodes = Vec::with_capacity(count);
        for _ in 0..count {
            nodes.push(Node {
                position: r.xyz()?,
                auxiliary: r.xyz()?,
                tags: r.take(3)?.try_into()?,
            });
        }
        let pairs = count * count;
        let matrix = r.take(pairs * STRIDE)?;
        let lengths = r.take(pairs)?;
        let mut paths = Vec::new();
        let mut ends = Vec::with_capacity(pairs + 1);
        ends.push(0);
        for (i, (slot, &len)) in matrix.chunks_exact(STRIDE).zip(lengths).enumerate() {
            let path = &slot[..len as usize];
            if !path.is_empty() {
                ensure!(
                    path[0] as usize == i / count
                        && path[path.len() - 1] as usize == i % count
                        && path.iter().all(|&id| (id as usize) < count),
                    "invalid ILLUSION route at pair {i}"
                );
                paths.extend_from_slice(path);
            }
            ends.push(paths.len());
        }
        Ok(Self {
            meshes,
            nodes,
            paths,
            ends,
        })
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }
    pub fn route_count(&self) -> usize {
        self.ends.windows(2).filter(|x| x[1] != x[0]).count()
    }

    /// None means the original map supplied no route. Never invent a direct
    /// path for an inaccessible destination.
    pub fn route(&self, from: usize, to: usize) -> Result<Option<&[u8]>> {
        let count = self.nodes.len();
        ensure!(from < count && to < count, "ILLUSION node outside map");
        let i = from * count + to;
        let path = &self.paths[self.ends[i]..self.ends[i + 1]];
        Ok((!path.is_empty()).then_some(path))
    }

    /// Native part numbers become collider tags. The caller owns the shared
    /// physics world and the body key, including its generation.
    pub fn attach(&self, world: &mut PhysicsWorld, key: BodyKey) -> Result<BodyHandle> {
        let mut colliders = Vec::new();
        for mesh in &self.meshes {
            // Native maps can include collapsed faces. Preserve their IDs
            // and planes, filtering only the physics submission according
            // to the shared TriMesh minimum squared cross product.
            let mut valid = Vec::with_capacity(mesh.triangles.len());
            for tri in mesh.triangles.iter() {
                let [a, b, c] = tri.map(|id| mesh.vertices[id as usize]);
                let area = (b - a).cross(c - a).length_squared();
                ensure!(area.is_finite(), "ILLUSION triangle area overflow");
                if area > 1e-20 {
                    valid.push(*tri);
                }
            }
            if valid.is_empty() {
                continue;
            }
            let indices = if valid.len() == mesh.triangles.len() {
                mesh.triangles.clone()
            } else {
                Arc::new(valid)
            };
            colliders.push(ColliderDesc {
                shape: Shape::TriMesh {
                    vertices: mesh.vertices.clone(),
                    indices,
                },
                tag: mesh.part as u32 + 1,
                ..Default::default()
            });
        }
        ensure!(
            !colliders.is_empty(),
            "ILLUSION map has no collision surface"
        );
        world.upsert(key, &BodyDesc::default(), &colliders)
    }
}

impl GroundMap {
    /// The native route cost loop (VA 0x4474ac) sums segment lengths in
    /// the XZ plane, deliberately ignoring elevation (0x437cc0).
    pub fn route_distance(&self, from: usize, to: usize) -> Result<Option<f32>> {
        let Some(path) = self.route(from, to)? else {
            return Ok(None);
        };
        let mut total = 0.0;
        for ids in path.windows(2) {
            let d = self.nodes[ids[1] as usize].position - self.nodes[ids[0] as usize].position;
            total += (d.x * d.x + d.z * d.z).sqrt();
        }
        ensure!(total.is_finite(), "ILLUSION route distance overflow");
        Ok(Some(total))
    }
}

impl Mesh {
    pub fn vertices(&self) -> &[Vec3] {
        &self.vertices
    }
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// Scene geometry only. Gmap has no visible materials or UVs, so this
    /// shape represents the collision surface, never a substitute for art.
    pub fn collision_shape(&self) -> crysirror_scene::primitive_scene::Shape {
        use crysirror_scene::primitive_scene::Shape;
        Shape::Mesh(
            self.triangles
                .iter()
                .map(|tri| {
                    tri.map(|idx| {
                        let v = self.vertices[idx as usize];
                        ([v.x, v.y, -v.z], [0.; 2])
                    })
                })
                .collect(),
        )
    }
}
