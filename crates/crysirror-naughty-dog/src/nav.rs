// SPDX-License-Identifier: MPL-2.0
//! Navigation data: `NAV_MESH_1` polygon meshes and their A* path search
//! (`NavControl::PathFindPs`, `sub_2AEF88`), `SPLINE_TABLE` splines
//! (`sub_39F60`, `sub_36960`) and the cover points the engine derives from
//! `FEATURE_DB_2` corners at level login (`sub_B6A98`, `sub_197F10`).
//!
//! Frames: `LEVEL_OFFSET_1` (level +0x20) is added to nav-mesh origins,
//! spline points, feature-database points and the level collision; the
//! callers here keep every level in its stored frame (zero offset on the
//! train-wreck and menu levels).
//!
//! Nav mesh header (0x50 bytes): origin (+0), samples (+0x10, count
//! +0x14), name (+0x1c), half extent (+0x20), `u16` polygon count (+0x30),
//! `u8` link count (+0x32), polygons (+0x34, 80 bytes), lookup grid
//! (+0x3c), links (+0x40, 16 bytes), name `StringId` (+0x48) and parent
//! spawner (+0x4c). A polygon holds up to four mesh-local vertices (+0x10,
//! +0x20, +0x30, +0x40; triangles repeat v0), its index (+0x1c), vertex
//! count (+0x1d), flags (+0x1e: 0x02 blocked, 0x20 link polygon), link index
//! (+0x1f), per-edge neighbours (+0x2c, 0xff none; edge k runs v_k →
//! v_k+1) and a cost multiplier (+4). Polygons wind clockwise in (x, z).
//! Links `{StringId, …, u8 link polygon (+0xc), u8 pre-link polygon (+0xd)}`
//! pair meshes by `StringId`; a link polygon is a copy of the partner's
//! pre-link polygon, so the search steps onto that polygon.
//!
//! UC3 meshes start with `"NavM"`, version 3 and a 0xd0-byte header:
//! name (+0xc), `StringId` (+0x10), parent spawner (+0x14, zero in the
//! surveyed levels), polygons (+0x20), samples (+0x24, count +0x2c), `u16`
//! polygon count (+0x28), `u16` link count (+0x2a), origin (+0x30) and half
//! extent (+0x40). The header grows by the links, which follow it inline
//! (+0xd0) in the UC2 16-byte layout; polygons keep the 80-byte layout
//! (surveyed over the 764 retail `*-ingame12.pak` levels).
//!
//! Spline record (48 bytes): name `StringId` (+0), parent spawner (+4),
//! flags (+0xc: 1 closed, 2 linear), properties (+0x10 count, +0x14
//! `{key, type, value}`), points (+0x18 count, +0x1c vec4), arc tables
//! (+0x24, 31 parameters per segment at `(k+1)/32` of its length) and
//! cumulative segment lengths (+0x28). Curved splines are uniform
//! Catmull-Rom with clamped (open) or wrapped (closed) end points.
use crate::collision::Edge;
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use std::collections::{BinaryHeap, HashMap, HashSet};

// Stage and Navigation also compile without the runtime registration feature.
pub(crate) mod local_contact;
mod object_face;
pub(crate) use object_face::{ObjectFaceProbe, ObjectFootprintProbe, OrdinaryNpcAttachment};

const POLY_BLOCKED: u8 = 0x02;
/// `"NavM"`: the UC3 mesh header.
pub(crate) const NAV_MAGIC: u32 = 0x4e61_764d;
const POLY_LINK: u8 = 0x20;
/// `FindPoly`'s vertical tolerance (all.c:464017).
const FIND_TOLERANCE: f32 = 2.;
/// The native open list's capacity.
const OPEN_MAX: usize = 300;
const NONE: u8 = 0xff;

#[derive(Clone, Debug, PartialEq)]
pub struct Poly {
    /// Mesh-local vertices (`count` used).
    pub vertices: [Vec3; 4],
    pub count: usize,
    pub flags: u8,
    pub link: u8,
    pub neighbours: [u8; 4],
    pub cost: f32,
}

impl Poly {
    pub fn centroid(&self) -> Vec3 {
        self.vertices[..self.count].iter().copied().sum::<Vec3>() / self.count as f32
    }

    /// The 4-edge XZ containment test (`sub_2B8368`).
    fn contains_xz(&self, p: Vec3) -> bool {
        (0..4).all(|k| {
            let (a, b) = (self.vertices[k], self.vertices[(k + 1) % 4]);
            a == b || (b.x - a.x) * (p.z - a.z) - (b.z - a.z) * (p.x - a.x) <= 1e-6
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: u32,
    pub poly: u8,
    pub pre_link: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NavMesh {
    pub name: String,
    pub id: u32,
    /// Parent spawner `StringId` (moving platforms; its frame is not
    /// composed here).
    pub parent: Option<u32>,
    pub origin: Vec3,
    pub polys: Vec<Poly>,
    pub links: Vec<Link>,
}

impl NavMesh {
    pub fn read(p: &Loaded, at: usize) -> Result<Self> {
        let v = |o: usize| -> Result<Vec3> { Ok(Vec3::new(p.f32(o)?, p.f32(o + 4)?, p.f32(o + 8)?)) };
        let byte = |o: usize| -> Result<u8> { p.data.get(o).copied().ok_or_else(|| anyhow::anyhow!("ND nav mesh outside package")) };
        let uc3 = p.u32(at)? == NAV_MAGIC;
        if uc3 {
            ensure!(p.u32(at + 4)? == 3 && p.u32(at + 8)? == 0xd0 + 16 * u32::from(p.u16(at + 0x2a)?), "ND nav mesh version");
        }
        let count = usize::from(p.u16(at + if uc3 { 0x28 } else { 0x30 })?);
        let links = if uc3 { usize::from(p.u16(at + 0x2a)?) } else { usize::from(byte(at + 0x32)?) };
        ensure!(count <= 255, "ND nav polygon count");
        let base = p.ptr(at + if uc3 { 0x20 } else { 0x34 })?;
        let polys = (0..count)
            .map(|i| {
                let a = base + 80 * i;
                ensure!(usize::from(byte(a + 0x1c)?) == i, "ND nav polygon index");
                let count = usize::from(byte(a + 0x1d)?);
                ensure!((3..=4).contains(&count), "ND nav polygon vertex count");
                Ok(Poly {
                    vertices: [v(a + 0x10)?, v(a + 0x20)?, v(a + 0x30)?, v(a + 0x40)?],
                    count,
                    flags: byte(a + 0x1e)?,
                    link: byte(a + 0x1f)?,
                    neighbours: [byte(a + 0x2c)?, byte(a + 0x2d)?, byte(a + 0x2e)?, byte(a + 0x2f)?],
                    cost: p.f32(a + 4)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let read_links = |base: usize| (0..links).map(|k| Ok(Link { id: p.u32(base + 16 * k)?, poly: byte(base + 16 * k + 12)?, pre_link: byte(base + 16 * k + 13)? })).collect::<Result<Vec<_>>>();
        if uc3 {
            let name = p.ptr(at + 0xc).ok().and_then(|n| {
                let b = p.data.get(n..)?;
                let e = b.iter().take(256).position(|c| *c == 0)?;
                Some(String::from_utf8_lossy(&b[..e]).into_owned())
            });
            let parent = p.u32(at + 0x14)?;
            return Ok(Self { name: name.unwrap_or_default(), id: p.u32(at + 0x10)?, parent: (parent != 0).then_some(parent), origin: v(at + 0x30)?, polys, links: read_links(at + 0xd0)? });
        }
        let links = match p.ptr(at + 0x40) {
            Ok(base) => read_links(base)?,
            Err(_) => Vec::new(),
        };
        let name = p.ptr(at + 0x1c).ok().and_then(|n| {
            let b = p.data.get(n..)?;
            let e = b.iter().take(256).position(|c| *c == 0)?;
            Some(String::from_utf8_lossy(&b[..e]).into_owned())
        });
        let parent = p.u32(at + 0x4c)?;
        Ok(Self { name: name.unwrap_or_default(), id: p.u32(at + 0x48)?, parent: (parent != 0).then_some(parent), origin: v(at)?, polys, links })
    }

    /// Retail UC1 fixed-frame NAV_MESH_1. 0x458390/0x4583d0 read
    /// the 16-bit polygon count (+0x20) and table (+0x24), stepping by
    /// 80 bytes. 0x454b08/0x455be8 use count +1/adjacency +2..+5.
    /// For original seam pairs 0x458428..0x45873c links 16-byte rows
    /// through +0x30 with SID and the authored +0xc/+0xd polygon bytes.
    fn read_uc1(p: &Loaded, at: usize, level_translation: Vec3) -> Result<Option<Self>> {
        let count = usize::from(p.u16(at + 0x20)?);
        let byte = |o: usize| p.data.get(o).copied().context("UC1 nav field outside package");
        if count == 0 { return Ok(None) }
        ensure!(count <= 255, "UC1 nav polygon count");
        let link_count = usize::from(byte(at + 0x22)?);
        let mut links = Vec::with_capacity(link_count);
        if link_count > 0 {
            let base = p.ptr(at + 0x30)?;
            let mut ids = HashSet::new();
            let mut used = HashSet::new();
            for i in 0..link_count {
                let a = base + 16 * i;
                let (id, poly, pre_link) = (p.u32(a)?, byte(a + 12)?, byte(a + 13)?);
                if id == 0 || !ids.insert(id) || poly == pre_link
                    || usize::from(poly) >= count || usize::from(pre_link) >= count
                    || !used.insert(poly) || !used.insert(pre_link)
                    || p.u32(a + 4)? != 0 || p.u32(a + 8)? != 0 || p.u16(a + 14)? != u16::MAX
                { return Ok(None); }
                links.push(Link { id, poly, pre_link });
            }
        } else if p.u32(at + 0x30)? != 0 {
            return Ok(None);
        }
        let base = p.ptr(at + 0x24)?;
        let vector = |o: usize| -> Result<Vec3> {
            let v = Vec3::new(p.f32(o)?, p.f32(o + 4)?, p.f32(o + 8)?);
            ensure!(v.is_finite(), "invalid UC1 nav coordinate");
            Ok(v)
        };
        let mut polys = Vec::with_capacity(count);
        for i in 0..count {
            let a = base + 80 * i;
            let (flags, link) = match p.data.get(a + 6..a + 12).context("UC1 nav polygon header")? {
                [0, NONE, 0, 0, 0, 0] if !links.iter().any(|l| usize::from(l.poly) == i || usize::from(l.pre_link) == i) => (0, NONE),
                [0, link, 0x20, 0, 0, 0]
                    if links.get(usize::from(*link)).is_some_and(|l| usize::from(l.poly) == i)
                    => (POLY_LINK, *link),
                // Pre-link stays a local traversable face before its
                // partner loads; it is not itself a redirect portal.
                [0, link, 0x40, 0, 0, 0]
                    if links.get(usize::from(*link)).is_some_and(|l| usize::from(l.pre_link) == i)
                    => (0, NONE),
                _ => return Ok(None),
            };
            ensure!(usize::from(byte(a)?) == i, "UC1 nav polygon index");
            let n = usize::from(byte(a + 1)?);
            ensure!((3..=4).contains(&n), "UC1 nav polygon vertex count");
            let neighbours = [byte(a + 2)?, byte(a + 3)?, byte(a + 4)?, byte(a + 5)?];
            ensure!(neighbours.iter().all(|&edge| edge == NONE || usize::from(edge) < count),
                "UC1 nav neighbour outside this mesh");
            let vertices = [vector(a + 0x10)?, vector(a + 0x20)?, vector(a + 0x30)?, vector(a + 0x40)?];
            ensure!(n == 4 || (vertices[3] == vertices[0] && neighbours[3] == NONE),
                "UC1 ordinary triangle padding");
            polys.push(Poly { vertices, count: n, flags, link, neighbours, cost: 1. });
        }
        let origin = vector(at)? + level_translation;
        ensure!(origin.is_finite(), "invalid UC1 nav origin");
        Ok(Some(Self { name: String::new(), id: 0, parent: None, origin, polys, links }))
    }

    /// The polygon holding `point` (level frame): not blocked, containing
    /// it in XZ, the least vertical distance outside its height range and
    /// within the tolerance (`sub_2B8748`; the lookup grid only narrows the
    /// candidates).
    pub fn find(&self, point: Vec3) -> Option<usize> {
        self.find_any(point, false)
    }

    fn find_any(&self, point: Vec3, blocked: bool) -> Option<usize> {
        let local = point - self.origin;
        let mut best = None;
        let mut distance = FIND_TOLERANCE;
        for (i, q) in self.polys.iter().enumerate() {
            if (!blocked && q.flags & POLY_BLOCKED != 0) || !q.contains_xz(local) {
                continue;
            }
            let (lo, hi) = q.vertices.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v.y), hi.max(v.y)));
            let d = (lo - local.y).max(local.y - hi).max(0.);
            if d < distance {
                best = Some(i);
                distance = d;
            }
        }
        best
    }
}

/// A polygon of a [`Navigation`]: mesh and polygon index.
pub type PolyRef = (usize, usize);

/// Weak polygon pointer held by one object (F4348). A reloaded resident
/// mesh with the same SID and slot must not inherit the previous mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObjectPolygonMark {
    mesh_index: usize,
    mesh: local_contact::ResidentContactMesh,
    polygon: usize,
}

/// The registered nav meshes of the loaded levels with their links.
#[derive(Debug, Default)]
pub struct Navigation {
    pub meshes: Vec<NavMesh>,
    /// `(mesh, link)` → the partner's pre-link polygon.
    partners: HashMap<(usize, usize), PolyRef>,
    uc1_link_meshes: HashSet<usize>,
    contact_residents: Vec<local_contact::ResidentContactMesh>,
    object_face_grids: HashMap<local_contact::ResidentContactMesh, object_face::ObjectFaceGrid>,
}

impl Clone for Navigation {
    fn clone(&self) -> Self {
        // A copy of a level is a different resident NAV instance even
        // when all mesh SIDs and floor polygons are identical.
        let contact_residents: Vec<_> = self.meshes.iter()
            .map(|mesh| local_contact::ResidentContactMesh::fresh(mesh.id)).collect();
        let object_face_grids = self.contact_residents.iter().zip(&contact_residents)
            .filter_map(|(old, new)| Some((*new, self.object_face_grids.get(old)?.clone())))
            .collect();
        Self { meshes: self.meshes.clone(), partners: self.partners.clone(), uc1_link_meshes: self.uc1_link_meshes.clone(),
            contact_residents, object_face_grids }
    }
}

#[derive(PartialEq)]
struct Open(f32, usize, PolyRef);
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Open {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}

fn closest_on_segment(a: Vec3, b: Vec3, p: Vec3) -> Vec3 {
    let d = b - a;
    let t = if d.length_squared() > 0. { ((p - a).dot(d) / d.length_squared()).clamp(0., 1.) } else { 0. };
    a + d * t
}

impl Navigation {
    pub fn add(&mut self, mesh: NavMesh) {
        self.contact_residents.push(local_contact::ResidentContactMesh::fresh(mesh.id));
        self.meshes.push(mesh);
        self.link();
    }

    /// Preserve the original NAV+3C cells when loading retail assets.
    /// Decode all ordinary host meshes before changing resident state,
    /// as the previous nav_meshes→add caller did. Unknown lookup
    /// formats do not stop the existing mesh/path consumers.
    pub(crate) fn add_package(&mut self, p: &Loaded, directory: &crate::package::Directory) -> Result<()> {
        let meshes = directory.items.iter().filter(|i| i.kind == "NAV_MESH_1")
            .map(|item| {
                let offset = item.payload_offset as usize;
                let mesh = NavMesh::read(p, offset)?;
                let grid = object_face::ObjectFaceGrid::read(p, offset, &mesh);
                Ok((mesh, grid))
            }).collect::<Result<Vec<_>>>()?;
        for (mesh, grid) in meshes {
            self.add(mesh);
            if let (Some(grid), Some(&resident)) = (grid, self.contact_residents.last()) {
                self.object_face_grids.insert(resident, grid);
            }
        }
        Ok(())
    }

    pub(crate) fn add_uc1_package(&mut self, p: &Loaded, level_translation: Vec3) -> Result<usize> {
        let meshes = p.directory.items.iter().filter(|i| i.kind == "NAV_MESH_1")
            .map(|item| NavMesh::read_uc1(p, item.payload_offset as usize, level_translation))
            .collect::<Result<Vec<_>>>()?;
        let skipped = meshes.iter().filter(|mesh| mesh.is_none()).count();
        for mesh in meshes.into_iter().flatten() {
            if !mesh.links.is_empty() { self.uc1_link_meshes.insert(self.meshes.len()); }
            self.add(mesh);
        }
        Ok(skipped)
    }

    pub(crate) fn contact_resident(&self, index: usize) -> Option<local_contact::ResidentContactMesh> {
        let mesh = self.meshes.get(index)?;
        let resident = *self.contact_residents.get(index)?;
        (self.meshes.len() == self.contact_residents.len() && resident.mesh == mesh.id)
            .then_some(resident)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Pair links of the same `StringId` (`NavMesh::Login`); the partner
    /// polygon must be a quad with a vertex within 5 cm of the link
    /// polygon's vertex 1 (`LoginLink`, `sub_2BBC30`).
    fn link(&mut self) {
        let mut by_id: HashMap<(bool, u32), Vec<(usize, usize)>> = HashMap::new();
        for (m, mesh) in self.meshes.iter().enumerate() {
            for (k, l) in mesh.links.iter().enumerate() {
                by_id.entry((self.uc1_link_meshes.contains(&m), l.id)).or_default().push((m, k));
            }
        }
        self.partners.clear();
        for (&(uc1, _), pair) in by_id.iter().filter(|(_, v)| v.len() == 2) {
            let validate = |(m,k): (usize, usize), (n,l): (usize, usize)| {
                let (a,b): (&NavMesh, &NavMesh) = (&self.meshes[m], &self.meshes[n]);
                let lp = a.polys.get(usize::from(a.links.get(k)?.poly))?;
                let target = usize::from(b.links.get(l)?.pre_link);
                let dp = b.polys.get(target)?;
                // UC1 native 0x457d90..0x457f84 tests the first source
                // vertex against the destination quad. 0x7a2858 is
                // 0.0001 square metres, not the sequel's 5 cm radius.
                let anchor = a.origin + lp.vertices[if uc1 { 0 } else { 1 }];
                let tolerance = if uc1 { f32::from_bits(0x38d1_b717) } else { 0.0025 };
                (dp.count == 4 && dp.vertices.iter().any(|v|
                    (b.origin + *v).distance_squared(anchor) < tolerance)).then_some((n, target))
            };
            let (a, b) = (pair[0], pair[1]);
            let (ab, ba) = (validate(a,b), validate(b,a));
            // UC1 Login tests both directions (0x458740/0x458754)
            // and tears down both registrations if either side fails.
            if uc1 && (a.0 == b.0 || ab.is_none() || ba.is_none()) { continue; }
            if let Some(target) = ab { self.partners.insert(a, target); }
            if let Some(target) = ba { self.partners.insert(b, target); }
        }
    }

    pub fn find(&self, point: Vec3) -> Option<PolyRef> {
        self.meshes.iter().enumerate().find_map(|(m, mesh)| mesh.find(point).map(|q| (m, q)))
    }

    /// Project a supported destination onto the actual nav polygon floor.
    /// A player/zone anchor can be airborne when a companion requests a
    /// world goal. Do not end an otherwise valid corridor in mid-air.
    pub fn floor_point(&self, point: Vec3) -> Option<Vec3> {
        let (m,p)=self.find(point)?;
        let mesh=&self.meshes[m];
        let poly=&mesh.polys[p];
        let point=point-mesh.origin;
        for j in 1..poly.count-1 {
            let (a,b,c)=(poly.vertices[0],poly.vertices[j],poly.vertices[j+1]);
            let (u,v,q)=(b-a,c-a,point-a);
            let det=u.x*v.z-v.x*u.z;
            if det.abs()<1e-8 {continue}
            let (i,k)=((q.x*v.z-q.z*v.x)/det,(u.x*q.z-u.z*q.x)/det);
            if i>=-1e-5 && k>=-1e-5 && i+k<=1.00001 {
                return Some(mesh.origin+Vec3::new(point.x,a.y+i*u.y+k*v.y,point.z))
            }
        }
        None
    }

    /// Set a polygon flag by coordinate, without taking an object lease.
    /// Scripted objects use the ownership-aware F4348 subset below.
    pub fn set_blocked(&mut self, point: Vec3, blocked: bool) -> bool {
        let Some((m, q)) = self.meshes.iter().enumerate().find_map(|(m, mesh)| mesh.find_any(point, true).map(|q| (m, q))) else { return false };
        let flags = &mut self.meshes[m].polys[q].flags;
        if blocked { *flags |= POLY_BLOCKED } else { *flags &= !POLY_BLOCKED }
        true
    }

    /// Keep the existing host polygon lookup for the explicit polygon
    /// operation. The separate F4348 level-context B603C selection is not
    /// replaced by this lease; it must not be used for F44D0 shapes.
    pub(crate) fn mark_polygon_for_object(&mut self, point: Vec3) -> Option<ObjectPolygonMark> {
        let (mesh_index, polygon) = self.meshes.iter().enumerate()
            .find_map(|(i, mesh)| mesh.find_any(point, true).map(|p| (i, p)))?;
        let mesh = self.contact_resident(mesh_index)?;
        self.meshes[mesh_index].polys[polygon].flags |= POLY_BLOCKED;
        Some(ObjectPolygonMark { mesh_index, mesh, polygon })
    }

    pub(crate) fn clear_object_polygon_mark(&mut self, mark: ObjectPolygonMark) {
        if self.contact_resident(mark.mesh_index) != Some(mark.mesh) {
            return;
        }
        if let Some(poly) = self.meshes[mark.mesh_index].polys.get_mut(mark.polygon) {
            // F4348 clears the pointed-to bit directly. It is not a
            // refcount, even when multiple objects pointed to that face.
            poly.flags &= !POLY_BLOCKED;
        }
    }

    /// A link polygon stands for the partner's pre-link polygon.
    fn resolve(&self, (m, q): PolyRef) -> Option<PolyRef> {
        let poly = &self.meshes[m].polys[q];
        if poly.flags & POLY_LINK != 0 && poly.link != NONE {
            return self.partners.get(&(m, usize::from(poly.link))).copied();
        }
        Some((m, q))
    }

    /// The corridor from `start` to `goal` (level frame) as world points:
    /// A* over polygons, a successor's node at the closest point of the
    /// shared edge to the current node, `g + |step|`, `h = |goal − p|`, at
    /// most 300 open nodes. `None` when either end is off the meshes or no
    /// path exists. Path smoothing is not reproduced.
    pub fn path(&self, start: Vec3, goal: Vec3) -> Option<Vec<Vec3>> {
        self.path_between(self.resolve(self.find(start)?)?, self.resolve(self.find(goal)?)?, start, goal)
    }

    /// Script movement uses the nearest admissible polygon, not just an XZ
    /// containment test. 0x1a6588 validates the goal with 0.10m horizontal,
    /// 2m vertical tolerance; 0x2aef88 can recover the start less than 1m
    /// outside its current mesh. We only infer that start mesh when the goal
    /// is on the same one; no straight-line fallback across unlinked islands.
    pub fn scripted_path(&self, start:Vec3, goal:Vec3)->Option<Vec<Vec3>> {
        if let Some(path)=self.path(start,goal){return Some(path)}
        let project=|at:Vec3, max_xz:f32, only:Option<usize>|->Option<(PolyRef,Vec3)> {
            let mut best=None::<(f32,PolyRef,Vec3)>;
            for (m,mesh) in self.meshes.iter().enumerate() {
                if only.is_some_and(|i|i!=m){continue}
                for (i,poly) in mesh.polys.iter().enumerate(){
                    if poly.flags & POLY_BLOCKED!=0{continue}
                    for k in 0..poly.count {
                        let v=mesh.origin+poly.vertices[k];let d=poly.vertices[(k+1)%poly.count]-poly.vertices[k];
                        let t=at-v;let dz2=d.x*d.x+d.z*d.z;
                        if dz2<1.0e-10{continue}
                        let q=v+d*((t.x*d.x+t.z*d.z)/dz2).clamp(0.,1.);
                        let r=q-at;let xz2=r.x*r.x+r.z*r.z;
                        if xz2>=max_xz*max_xz || r.y.abs()>FIND_TOLERANCE{continue}
                        let cost=xz2+r.y*r.y;
                        if best.as_ref().is_none_or(|a|cost<a.0){best=Some((cost,(m,i),q));}
                    }
                }
            }
            best.map(|(_,poly,q)|(poly,q))
        };
        let (g,q)=self.find(goal).map(|g|(g,goal)).or_else(||project(goal,0.1,None))?;
        // If its current polygon is known but disconnected, a script may
        // need a separate traversal action. Do not invent a new connection.
        let (s,p)=self.find(start).map(|s|(s,start)).or_else(||project(start,1.,Some(g.0)))?;
        self.path_between(self.resolve(s)?,self.resolve(g)?,p,q)
    }

    /// BCUS98103 3c08e0 -> 458f78 -> 457828 plus 4590e8.
    /// The 0.5 and 1.0 fields are *not* separate reach cutoffs:
    /// 45792c squares and sums them; 457a0c..457a48 compares
    /// horizontal displacement plus the vertical excess above the
    /// second field. Keep this separate from the sequel SSC projection.
    pub(crate) fn uc1_igc_projected_path(&self,start:Vec3,goal:Vec3)->Option<Vec<Vec3>>{
        if let Some(direct)=self.path(start,goal){return Some(direct)}
        let nearest=|at:Vec3|->Option<(PolyRef,Vec3)>{
            if let Some(face)=self.find(at){return Some((face,self.floor_point(at)?))}
            let mut best=None;
            let mut cost=0.5f32.mul_add(0.5,1.);
            for (m,mesh) in self.meshes.iter().enumerate(){
                for (i,poly) in mesh.polys.iter().enumerate(){
                    if poly.flags&POLY_BLOCKED!=0{continue}
                    for k in 0..poly.count{
                        let v=mesh.origin+poly.vertices[k];
                        let edge=poly.vertices[(k+1)%poly.count]-poly.vertices[k];
                        let r=at-v;
                        let horizontal=edge.x.mul_add(edge.x,edge.z*edge.z);
                        if horizontal<=1e-10{continue}
                        let q=v+edge*(r.x.mul_add(edge.x,r.z*edge.z)/horizontal).clamp(0.,1.);
                        let d=q-at;
                        let vertical=(d.y.abs()-1.).max(0.);
                        let weight=d.x.mul_add(d.x,d.z.mul_add(d.z,vertical*vertical));
                        if weight<cost{cost=weight;best=Some(((m,i),q));}
                    }
                }
            }
            best
        };
        let (start_poly,start)=nearest(start)?;
        let (goal_poly,goal)=nearest(goal)?;
        self.path_between(self.resolve(start_poly)?,self.resolve(goal_poly)?,start,goal)
    }

    fn path_between(&self,s:PolyRef,g:PolyRef,start:Vec3,goal:Vec3)->Option<Vec<Vec3>> {
        let mut node: HashMap<PolyRef, (Vec3, f32, Option<PolyRef>)> = HashMap::from([(s, (start, 0., None))]);
        let mut closed = std::collections::HashSet::new();
        let mut open = BinaryHeap::from([Open(start.distance(goal), 0, s)]);
        let mut sequence = 1;
        while let Some(Open(_, _, q)) = open.pop() {
            if !closed.insert(q) {
                continue;
            }
            if q == g {
                break;
            }
            let (pos, cost, _) = node[&q];
            let poly = &self.meshes[q.0].polys[q.1];
            let origin = self.meshes[q.0].origin;
            for k in 0..poly.count {
                let j = poly.neighbours[k];
                if j == NONE || usize::from(j) >= self.meshes[q.0].polys.len() {
                    continue;
                }
                let Some(r) = self.resolve((q.0, usize::from(j))) else { continue };
                if closed.contains(&r) || self.meshes[r.0].polys[r.1].flags & POLY_BLOCKED != 0 {
                    continue;
                }
                let p = closest_on_segment(origin + poly.vertices[k], origin + poly.vertices[(k + 1) % poly.count], pos);
                let ng = cost + pos.distance(p);
                if node.get(&r).is_none_or(|n| ng < n.1) {
                    node.insert(r, (p, ng, Some(q)));
                    if open.len() < OPEN_MAX {
                        open.push(Open(ng + p.distance(goal), sequence, r));
                        sequence += 1;
                    }
                }
            }
        }
        node.get(&g)?;
        let mut out = vec![goal];
        let mut at = Some(g);
        while let Some(q) = at {
            let (p, _, parent) = node[&q];
            out.push(p);
            at = parent;
        }
        out.reverse();
        Some(out)
    }
}

/// Every nav mesh of a package.
pub fn nav_meshes(p: &Loaded, directory: &crate::package::Directory) -> Result<Vec<NavMesh>> {
    directory.items.iter().filter(|i| i.kind == "NAV_MESH_1").map(|i| NavMesh::read(p, i.payload_offset as usize)).collect()
}

/// Catmull-Rom (tension ½) and its derivative.
fn catmull_rom(c: [Vec3; 4], u: f32) -> (Vec3, Vec3) {
    let [a, b, cc, d] = c;
    let (u2, u3) = (u * u, u * u * u);
    let p = 0.5 * (2. * b + (cc - a) * u + (2. * a - 5. * b + 4. * cc - d) * u2 + (3. * b - a - 3. * cc + d) * u3);
    let t = 0.5 * ((cc - a) + 2. * (2. * a - 5. * b + 4. * cc - d) * u + 3. * (3. * b - a - 3. * cc + d) * u2);
    (p, t)
}

/// Five-point Gauss–Legendre nodes and weights.
const GAUSS: [(f32, f32); 5] = [(-0.906_179_8, 0.236_926_88), (-0.538_469_3, 0.478_628_67), (0., 0.568_888_9), (0.538_469_3, 0.478_628_67), (0.906_179_8, 0.236_926_88)];
const ARC_SAMPLES: usize = 31;

/// Named zero-argument notification at a patrol knot.
/// +2C properties use per-knot arrays, not the route's scalar +14 tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Terminal {
    pub recipient: u32,
    pub event: u32,
    pub wait: f32,
}
/// Wait-only points do not send a zero-valued event (23BEA4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PatrolKnot {
    pub message: Option<(u32, u32)>,
    pub wait: f32,
}

impl PatrolKnot {
    pub(crate) fn notice(self) -> Option<Terminal> {
        let (event, recipient) = self.message?;
        Some(Terminal { event, recipient, wait: self.wait })
    }

    fn read(p: &Loaded, at: usize, count: usize) -> Option<Vec<Self>> {
        // 33A8C / 33B9C. Reject unknown or duplicate columns,
        // messages at knot zero, unnamed recipients and APs. A proven
        // alternate-event column has no runtime effect only if all
        // points are zero (23BBE4). A lone
        // delay column can address knot zero on the return leg;
        // walk_mode validates that route before starting it.
        if count < 2 || p.u32(at).ok()? as usize != count { return None; }
        let fields = p.u32(at + 4).ok()?;
        if !(1..=4).contains(&fields) { return None; }
        let props = p.ptr(at + 8).ok()?;
        let (mut events, mut recipients, mut delays) = (None, None, None);
        let mut absent_alternate_event=false;
        for i in 0..fields as usize {
            let column = props + 12 * i;
            let values = p.ptr(column + 8).ok()?;
            match (p.u32(column).ok()?, p.u32(column + 4).ok()?) {
                (0x0f49_8ff3, 3) if events.is_none() => events = Some(values),
                (0x6f68_8f0e, 3) if recipients.is_none() => recipients = Some(values),
                (0xaaf3_9867, 2) if delays.is_none() => delays = Some(values),
                (0x1cdd_fc91, 3) if !absent_alternate_event => {
                    for point in 0..count {
                        if p.u32(values+4*point).ok()? != 0 { return None; }
                    }
                    absent_alternate_event=true;
                }
                _ => return None,
            }
        }
        if events.is_some() != recipients.is_some() { return None; }
        let mut knots = Vec::with_capacity(count);
        for k in 0..count {
            let read = |base: Option<usize>| match base {
                None => Some(0),
                Some(offset) => p.u32(offset + 4*k).ok(),
            };
            let (event, recipient, wait) = (read(events)?, read(recipients)?, f32::from_bits(read(delays)?));
            if !wait.is_finite() || wait < 0. || (k == 0 && wait != 0. && events.is_some()) { return None; }
            let message = match (event, recipient) {
                (0, 0) => None,
                (0, _) | (_, 0 | 0xffb7_5566) => return None,
                _ if k != 0 => Some((event, recipient)),
                _ => return None,
            };
            knots.push(Self { message, wait });
        }
        Some(knots)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spline {
    pub id: u32,
    /// Parent spawner name (`StringId`).
    pub parent: Option<u32>,
    pub flags: u32,
    /// `{key, type, value}` properties. String values (type 3) are stored as StringIds.
    pub properties: Vec<(u32, u32, u32)>,
    /// +2C, per-point fields read by 33A8C and 33B9C (actions/delays).
    pub has_point_properties: bool,
    /// Retail ordinary WallShimmy spline point-schema receipt. This is
    /// separate from a waypoint action/delay table and never makes an
    /// unsupported path eligible for an ordinary scripted patrol.
    pub(crate) ordinary_wall_point_profile: bool,
    /// Supported arrival table, including empty slots; None means that
    /// this schema is not handled, not permission to ignore its effects.
    pub patrol_knots: Option<Vec<PatrolKnot>>,
    pub points: Vec<Vec3>,
    /// Cumulative segment end lengths.
    pub cumulative: Vec<f32>,
    /// Per curved segment, the parameters at `(k+1)/32` of its length.
    pub arc: Vec<[f32; ARC_SAMPLES]>,
}

impl Spline {
    pub(crate) fn fixed_pipe(&self) -> bool {
        let tag = |key: &str, value: &str| self.properties.contains(&(crate::dc::sid(key), 3, crate::dc::sid(value)));
        tag("type", "fixed-rope") && tag("sound-type", "pipe")
    }

    pub fn closed(&self) -> bool {
        self.flags & 1 != 0
    }

    /// Linear: flag 2, or two points (`sub_36960`).
    pub fn linear(&self) -> bool {
        self.flags & 2 != 0 || self.points.len() + usize::from(self.closed()) == 2
    }

    pub fn segments(&self) -> usize {
        (self.points.len() + usize::from(self.closed())).saturating_sub(1)
    }

    fn build_arc(&mut self) {
        let mut total = 0.;
        for s in 0..self.segments() {
            total += self.arc_length(s, 1.);
            self.cumulative.push(total);
        }
        if !self.linear() {
            self.arc = (0..self.segments()).map(|s| self.arc_table(s)).collect();
        }
    }

    pub fn length(&self) -> f32 {
        self.cumulative.last().copied().unwrap_or(0.)
    }

    /// Segment `i`'s control points (`sub_34528`).
    fn controls(&self, i: usize) -> [Vec3; 4] {
        let n = self.points.len();
        let idx = if self.closed() { [(i + n - 1) % n, i % n, (i + 1) % n, (i + 2) % n] } else { [i.saturating_sub(1), i, (i + 1).min(n - 1), (i + 2).min(n - 1)] };
        idx.map(|j| self.points[j])
    }

    pub(crate) fn eval(&self, i: usize, u: f32) -> (Vec3, Vec3) {
        let c = self.controls(i);
        if self.linear() { (c[1] + (c[2] - c[1]) * u, c[2] - c[1]) } else { catmull_rom(c, u) }
    }

    /// Arc length of segment `i` over `[0, u]` (`sub_90A3D0`).
    pub(crate) fn arc_length(&self, i: usize, u: f32) -> f32 {
        if self.linear() {
            let c = self.controls(i);
            return c[1].distance(c[2]) * u;
        }
        let steps = 8;
        (0..steps)
            .map(|k| {
                let (a, b) = (u * k as f32 / steps as f32, u * (k + 1) as f32 / steps as f32);
                GAUSS.iter().map(|(x, w)| w * 0.5 * (b - a) * self.eval(i, 0.5 * (a + b) + 0.5 * (b - a) * x).1.length()).sum::<f32>()
            })
            .sum()
    }

    /// The arc table of segment `i` (`sub_36480`, Newton steps).
    fn arc_table(&self, i: usize) -> [f32; ARC_SAMPLES] {
        let length = self.arc_length(i, 1.);
        std::array::from_fn(|k| {
            let target = (k + 1) as f32 / 32. * length;
            let mut u = target / length.max(1e-6);
            for _ in 0..7 {
                let speed = self.eval(i, u).1.length();
                let error = self.arc_length(i, u) - target;
                if speed <= 0. || error * error < 1e-14 {
                    break;
                }
                u = (u - error / speed).clamp(0., 1.);
            }
            u
        })
    }

    /// Segment and parameter at arc distance `s` (`sub_35768`, `sub_33268`):
    /// closed splines wrap, open ones clamp.
    pub(crate) fn locate(&self, s: f32) -> (usize, f32) {
        let length = self.length();
        let n = self.segments();
        if n == 0 || length <= 0. {
            return (0, 0.);
        }
        let s = if self.closed() { s.rem_euclid(length) } else { s };
        if s >= length {
            return (n - 1, 1.);
        }
        if s <= 0. {
            return (0, 0.);
        }
        let i = self.cumulative.iter().position(|c| s < *c).unwrap_or(n - 1);
        let base = if i > 0 { self.cumulative[i - 1] } else { 0. };
        let span = self.cumulative[i] - base;
        let f = if span > 0. { ((s - base) / span).clamp(0., 1.) } else { 0. };
        if self.linear() || f >= 1. {
            return (i, f);
        }
        let table = &self.arc[i];
        let j = (f * 32.).floor() as usize;
        let lo = if j == 0 { 0. } else { table[j - 1] };
        let hi = if j >= ARC_SAMPLES { 1. } else { table[j] };
        (i, if hi > lo { lo + (f - j as f32 / 32.) * 32. * (hi - lo) } else { lo })
    }

    /// Position and unit tangent at arc distance `s` (`sub_35A20`).
    pub fn at(&self, s: f32) -> (Vec3, Vec3) {
        if self.points.is_empty() {
            return (Vec3::ZERO, Vec3::Z);
        }
        let (i, u) = self.locate(s);
        let (p, t) = self.eval(i, u);
        (p, t.normalize_or(Vec3::Z))
    }

    /// Arc distance of the closest sampled point to `point` (the native
    /// closest-point search, `sub_35DB8`, is not decoded).
    pub fn closest_distance(&self, point: Vec3) -> f32 {
        if self.linear() {
            let mut best = (f32::MAX, 0.);
            for i in 0..self.segments() {
                let start = self.points[i];
                let span = self.points[(i + 1) % self.points.len()] - start;
                let t = ((point - start).dot(span) / span.length_squared().max(1e-12)).clamp(0., 1.);
                let d = (start + t * span).distance_squared(point);
                if d < best.0 {
                    let base = if i == 0 { 0. } else { self.cumulative[i - 1] };
                    best = (d, base + span.length() * t);
                }
            }
            return best.1;
        }
        let steps = 64;
        let mut best = (f32::MAX, 0.);
        for i in 0..self.segments() {
            let base = if i > 0 { self.cumulative[i - 1] } else { 0. };
            let span = self.cumulative[i] - base;
            for k in 0..=steps {
                let s = base + span * k as f32 / steps as f32;
                let d = self.at(s).0.distance(point);
                if d < best.0 {
                    best = (d, s);
                }
            }
        }
        best.1
    }
}

/// The plain BCAS25009 wall profiles retain a constant waypoint yaw
/// (EA68570B: 15C1A0, waypoint-facing, not the ground WallShimmy selector),
/// null alternate event and default point scale when the columns exist.
/// Accept the observed one/three-column schemas only; do not use this to
/// discard unknown values or to admit a path with nondefault node effects.
fn ordinary_wall_point_profile(p: &Loaded, at: usize, n: usize) -> bool {
    let parse = || -> Option<bool> {
        if n < 2 || p.u32(at).ok()? as usize != n {
            return Some(false);
        }
        let fields = p.u32(at + 4).ok()?;
        if !matches!(fields, 1 | 3) {
            return Some(false);
        }
        let columns = p.ptr(at + 8).ok()?;
        let mut seen = 0u8;
        for i in 0..fields as usize {
            let column = columns + 12 * i;
            let vals = p.ptr(column + 8).ok()?;
            let (flag, expected) = match (p.u32(column).ok()?, p.u32(column + 4).ok()?) {
                (0xea68_570b, 2) => {
                    let bits = p.u32(vals).ok()?;
                    if !f32::from_bits(bits).is_finite() {
                        return Some(false);
                    }
                    (1, bits)
                }
                (0xc3a0_a758, 0) => (2, 0),
                (0x1af5_251c, 2) => (4, 1.0f32.to_bits()),
                _ => return Some(false),
            };
            if seen & flag != 0 || (0..n).any(|k| p.u32(vals + 4 * k).ok() != Some(expected)) {
                return Some(false);
            }
            seen |= flag;
        }
        Some(seen == if fields == 1 { 1 } else { 7 })
    };
    parse().unwrap_or(false)
}

/// Every spline of a package's `SPLINE_TABLE` items (`u32` count, 48-byte
/// records); lengths and arc tables are computed as at login.
pub fn splines(p: &Loaded, directory: &crate::package::Directory) -> Result<Vec<Spline>> {
    let mut out = Vec::new();
    for item in directory.items.iter().filter(|i| i.kind == "SPLINE_TABLE") {
        let at = item.payload_offset as usize;
        let n = p.u32(at)? as usize;
        ensure!(n <= 4096, "ND spline count");
        for i in 0..n {
            let a = at + 4 + 48 * i;
            let parent = p.ptr(a + 4).ok().and_then(|s| p.ptr(s + 0x20).ok()).and_then(|t| {
                let b = p.data.get(t..)?;
                let e = b.iter().take(256).position(|c| *c == 0)?;
                Some(crate::dc::sid(&String::from_utf8_lossy(&b[..e])))
            });
            let count = p.u32(a + 0x18)? as usize;
            ensure!(count <= 4096, "ND spline point count");
            let points = match p.ptr(a + 0x1c) {
                Ok(base) => (0..count).map(|k| Ok(Vec3::new(p.f32(base + 16 * k)?, p.f32(base + 16 * k + 4)?, p.f32(base + 16 * k + 8)?))).collect::<Result<Vec<_>>>()?,
                Err(_) => Vec::new(),
            };
            let props = p.u32(a + 0x10)? as usize;
            ensure!(props <= 256, "ND spline property count");
            let properties = match p.ptr(a + 0x14) {
                Ok(base) => (0..props).map(|k| {
                    let prop = base + 12 * k;
                    let kind = p.u32(prop + 4)?;
                    let value = if kind == 3 {
                        let start = p.ptr(prop + 8)?;
                        let bytes = p.data.get(start..).context("ND spline string address")?;
                        let end = bytes.iter().position(|b| *b == 0).context("unterminated ND spline string")?;
                        crate::dc::sid_bytes(&bytes[..end])
                    } else { p.u32(prop + 8)? };
                    Ok((p.u32(prop)?, kind, value))
                }).collect::<Result<_>>()?,
                Err(_) => Vec::new(),
            };
            let mut spline = Spline { id: p.u32(a)?, parent, flags: p.u32(a + 0xc)?, properties, has_point_properties: p.ptr(a + 0x2c).is_ok(),
                ordinary_wall_point_profile: p.ptr(a + 0x2c).ok().is_some_and(|at| ordinary_wall_point_profile(p, at, count)),
                patrol_knots: p.ptr(a + 0x2c).ok().and_then(|t| PatrolKnot::read(p, t, count)), points, cumulative: Vec::new(), arc: Vec::new() };
            spline.build_arc();
            out.push(spline);
        }
    }
    Ok(out)
}

/// Retail UC1 SplineData records are 20 bytes and do not contain
/// UC2 parent/loop flags and precomputed arcs. 0x1a5100 reads the
/// node count and +4 control points and clamps at both ends. Admit
/// named ordinary paths only; typed/audio/rail-entry attributes are
/// not radial controls and need their own consumer.
pub(crate) fn uc1_named_splines(p: &Loaded, origin: Vec3) -> Result<(Vec<Spline>, usize)> {
    uc1_level_splines(p,origin,false)
}

/// Calendar's StateObject controls the original typed ladder registry
/// entry. Keep that entry typed; it isn't an ordinary NPC/rail route.
pub(crate) fn uc1_level_splines(p:&Loaded,origin:Vec3,calendar_ladder:bool)->Result<(Vec<Spline>,usize)> {
    let mut out = Vec::new();
    let mut skipped = 0;
    let mut ids = std::collections::HashSet::new();
    for item in p.directory.items.iter().filter(|i| i.kind == "SPLINE_TABLE") {
        let at = item.payload_offset as usize;
        let count = p.u32(at)? as usize;
        ensure!(count <= 4096, "UC1 spline count");
        for i in 0..count {
            let a = at + 4 + i * 20;
            let point_count = p.u32(a)? as usize;
            ensure!(point_count <= 4096, "UC1 spline point count");
            let id = p.u32(a + 8)?;
            let prop_count=p.u32(a+0xc)?;
            let typed_ladder=calendar_ladder && point_count==3 && prop_count==2 && id==crate::dc::sid("spline-675");
            if point_count < 3 || !(prop_count==1 || typed_ladder) {
                skipped+=1;
                continue;
            }
            let prop=p.ptr(a+0x10)?;
            let row=|p_at|->Result<Option<(u32,u32,u32)>>{
                if p.u32(p_at+4)?!=3{return Ok(None);}
                let text_ptr=p.ptr(p_at+8)?;
                let text=p.data.get(text_ptr..).context("UC1 spline field outside package")?;
                let end=text.iter().take(512).position(|&c|c==0).context("UC1 spline string not terminated")?;
                Ok(Some((p.u32(p_at)?,3,crate::dc::sid_bytes(&text[..end]))))
            };
            let Some(first_prop)=row(prop)? else{skipped+=1;continue;};
            let properties=if typed_ladder{
                let expected_type=(crate::dc::sid("type"),3,crate::dc::sid("ladder"));
                let expected_name=(crate::dc::sid("name"),3,id);
                if first_prop!=expected_type || row(prop+12)?!=Some(expected_name) {
                    skipped+=1;continue;
                }
                vec![first_prop,expected_name]
            }else{
                if first_prop.0!=crate::dc::sid("name"){skipped+=1;continue;}
                vec![first_prop]
            };
            // The retail manager (1ab900) registers the SplineData
            // record itself, then 1a49f8/1a4a50 compare its +8 stored ID.
            // The 'name' property is independent metadata. Renamed original
            // paths in temple-0a have different property hashes; rejecting
            // them used to discard all the package's ordinary splines.
            ensure!(ids.insert(id), "duplicate UC1 spline id {id:08x}");
            let first = p.ptr(a + 4)?;
            let points = (0..point_count).map(|n| {
                let q = first + n * 16;
                let v = Vec3::new(p.f32(q)?, p.f32(q + 4)?, p.f32(q + 8)?) + origin;
                ensure!(v.is_finite(), "invalid UC1 spline point");
                Ok(v)
            }).collect::<Result<Vec<_>>>()?;
            let mut spline = Spline { id, parent: None, flags: 0, properties,
                has_point_properties:false, ordinary_wall_point_profile:false, patrol_knots:None, points, cumulative:Vec::new(), arc:Vec::new() };
            spline.build_arc();
            out.push(spline);
        }
    }
    Ok((out, skipped))
}

/// A cover point (`sub_197F10`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cover {
    pub position: Vec3,
    /// Into the wall, horizontal.
    pub direction: Vec3,
    pub height: f32,
    /// 0 high-left, 1 high-right, 2 low-left, 3 low-right.
    pub kind: u8,
    /// Usable by the player (`CornerNoPlayer` clear).
    pub player: bool,
}

/// 2AE090 maps the requested character radius to a grid-clearance class.
pub fn npc_nav_clearance(radius: f32, grid: f32) -> Option<f32> {
    if !radius.is_finite() || radius <= 0. || !grid.is_finite() || grid <= 0. { return None; }
    // The PPU uses the stored single-precision table, not exact square roots.
    const SIZES: [f32; 9] = [0., 1., 1.414, 2., 2.236, 2.828, 3.162, 3.606, 4.123];
    let i = SIZES[1..].partition_point(|&threshold| radius / grid >= threshold);
    Some(grid * SIZES[i] + (f64::from(grid) * 0.707105) as f32)
}

impl Cover {
    /// Bound Navobj local -Z offset, used by 29B538 with 0 for ranking
    /// and by 2CBAB0 with the actor's nav+124 for the actual path goal.
    /// This is not a relocation of the render mesh, wall, or player edge.
    pub fn npc_goal(self, clearance: f32) -> Vec3 {
        self.position - self.direction * (0.1 + clearance)
    }
}

/// Corner flags (`sub_62EC50` prints them): `CornerHandPlaced` 0x1,
/// `CornerLowCover` 0x2, `CornerCanStepOut` 0x4, `CornerPeekLeft` 0x8,
/// `CornerPeekRight` 0x10, `CornerPeekOver` 0x20, `CornerNoPlayer` 0x40,
/// `CornerForeground` 0x2000, `CornerIsActive` 0x8000.
pub const CORNER_LOW_COVER: u16 = 0x2;
pub const CORNER_PEEK_LEFT: u16 = 0x8;
pub const CORNER_PEEK_RIGHT: u16 = 0x10;
pub const CORNER_PEEK_OVER: u16 = 0x20;
pub const CORNER_NO_PLAYER: u16 = 0x40;

/// The cover point of a `FEATURE_DB_2` corner: base `p0`, direction `−n0`
/// in XZ, height `p1.y − p0.y`; low when flagged low cover or peeked over,
/// the side by the peek flags. Corners without a peek are not cover.
pub fn cover(corner: &Edge) -> Option<Cover> {
    let height = corner.p1.y - corner.p0.y;
    let f = corner.flags;
    let low = f & (CORNER_LOW_COVER | CORNER_PEEK_OVER) != 0;
    let side = if f & CORNER_PEEK_LEFT != 0 {
        0
    } else if f & CORNER_PEEK_RIGHT != 0 || f & CORNER_PEEK_OVER != 0 {
        1
    } else {
        return None;
    };
    let kind = if low { 2 + side } else { side };
    let d = Vec3::new(-corner.n0.x, 0., -corner.n0.z);
    Some(Cover { position: corner.p0, direction: if d.length() > 1e-4 { d.normalize() } else { d }, height, kind, player: f & CORNER_NO_PLAYER == 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(x0: f32, x1: f32) -> Poly {
        // Clockwise in (x, z).
        Poly { vertices: [Vec3::new(x0, 0., 0.), Vec3::new(x0, 0., 1.), Vec3::new(x1, 0., 1.), Vec3::new(x1, 0., 0.)], count: 4, flags: 0, link: NONE, neighbours: [NONE; 4], cost: 1. }
    }

    #[test]
    fn corner_flags_select_cover_kinds() {
        let corner = |flags| Edge { p0: Vec3::ZERO, p1: Vec3::Y * 2., n0: Vec3::X, n1: Vec3::Z, prev: None, next: None, flags };
        assert_eq!(cover(&corner(CORNER_PEEK_LEFT)).unwrap().kind, 0);
        assert_eq!(cover(&corner(CORNER_PEEK_RIGHT)).unwrap().kind, 1);
        assert_eq!(cover(&corner(CORNER_PEEK_LEFT | CORNER_LOW_COVER)).unwrap().kind, 2);
        assert_eq!(cover(&corner(CORNER_PEEK_OVER)).unwrap().kind, 3);
        assert!(!cover(&corner(CORNER_PEEK_LEFT | CORNER_NO_PLAYER)).unwrap().player);
        assert!(cover(&corner(0x8000)).is_none());
    }

    #[test]
    fn retail_npc_cover_ranks_and_paths_at_distinct_offsets() {
        for (r,expected) in [(0.10,0.17677625),(0.25,0.42677623),(0.375,0.53027624),
            (0.5,0.67677623),(0.75,0.88377625),(2.,1.2075263)] {
            assert!((npc_nav_clearance(r,0.25).unwrap()-expected).abs()<1e-6);
        }
        let e=Edge { p0:Vec3::new(-99.44018,6.000259,52.77899),p1:Vec3::new(-99.44018,7.000259,52.77899),
            n0:Vec3::new(4.768372e-7,0.,1.),n1:Vec3::Y,prev:None,next:None,flags:0x62 };
        let c=cover(&e).unwrap();
        assert!((c.npc_goal(0.).z-52.87899).abs()<1e-5);
        assert!((c.npc_goal(npc_nav_clearance(0.375,0.25).unwrap()).z-53.409267).abs()<1e-5);
    }

    #[test]
    fn path_crosses_shared_edges() {
        let mut a = quad(0., 1.);
        let mut b = quad(1., 2.);
        a.neighbours[2] = 1;
        b.neighbours[0] = 0;
        let mut nav = Navigation::default();
        nav.add(NavMesh { name: String::new(), id: 0, parent: None, origin: Vec3::ZERO, polys: vec![a, b], links: vec![] });
        assert_eq!(nav.find(Vec3::new(0.5, 0.5, 0.5)), Some((0, 0)));
        let path = nav.path(Vec3::new(0.5, 0., 0.5), Vec3::new(1.5, 0., 0.5)).unwrap();
        assert_eq!(path.len(), 3);
        assert!((path[1].x - 1.).abs() < 1e-6);
    }

    #[test]
    fn catmull_rom_spline_ends_and_length() {
        let mut s = Spline { id: 0, parent: None, flags: 0, has_point_properties: false, ordinary_wall_point_profile: false, patrol_knots: None, properties: vec![], points: vec![Vec3::ZERO, Vec3::X, Vec3::new(2., 0., 0.)], cumulative: vec![], arc: vec![] };
        let mut total = 0.;
        for i in 0..s.segments() {
            total += s.arc_length(i, 1.);
            s.cumulative.push(total);
        }
        s.arc = (0..s.segments()).map(|i| s.arc_table(i)).collect();
        assert!((s.length() - 2.).abs() < 1e-3);
        assert!((s.at(1.).0 - Vec3::X).length() < 1e-3);
        assert!((s.at(5.).0 - Vec3::new(2., 0., 0.)).length() < 1e-4);
        assert!((s.closest_distance(Vec3::new(1.5, 1., 0.)) - 1.5).abs() < 0.05);
    }
}
