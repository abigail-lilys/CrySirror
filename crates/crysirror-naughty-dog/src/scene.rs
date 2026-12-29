// SPDX-License-Identifier: MPL-2.0
//! A package's prototype meshes as one glTF document for the shared world
//! renderer: one glTF mesh per prototype (a primitive per fragment with its
//! group's base-colour texture), placed once per native instance. Mesh
//! units follow [`mesh::unit_of_grid`]; instance matrices are in metres.
use crate::{
    mesh::{self, Mesh},
    package::Directory,
    texture::VramDesc,
};
use anyhow::{Context,Result};
use crysirror_asset::interchange::glb::{Document, Material, Node, Primitive};
use crysirror_core::service::AssetReader;
use std::collections::HashMap;

/// A level start camera from `CAMERA_TABLE_1`, in metres.
#[derive(Clone, Debug, PartialEq)]
pub struct StartCamera {
    pub name: String,
    pub position: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    /// Horizontal and vertical field of view in radians.
    pub fov: [f32; 2],
    pub near: f32,
    pub far: f32,
}

/// An entity spawner with an art group (`SPAWNER_GROUP`): position and
/// rotation (xyzw) in metres, as laid out in icemesh's
/// `pak-entries/spawner-group.h` at `3e3025c`.
#[derive(Clone, Debug, PartialEq)]
pub struct Spawner {
    pub name: String,
    pub art_group: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
}

/// Any `SPAWNER_GROUP` spawner with its process type (+0x30) and schema
/// properties (+0x44: `{property array, count, 0}`; a property is
/// `{StringId, value}` and a value `{u16 type, u16 size, data}` with types
/// 1 integer, 4 float, 5 string (data is a text pointer) and 0xd
/// `StringId`; other types are skipped).
#[derive(Clone, Debug, PartialEq)]
pub struct SpawnerRecord {
    pub name: String,
    pub art_group: Option<String>,
    pub process_type: u32,
    pub flags: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub properties: Vec<(u32, crate::ss::Property)>,
    /// The parent spawner (+0x40) whose frame placed this one.
    pub parent: Option<String>,
}

fn text_at(p: &mesh::Loaded, at: usize) -> String {
    let bytes = p.data.get(at..).unwrap_or_default();
    let end = bytes.iter().take(256).position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// A spawner's world placement: its locator composed with the parent
/// spawner's (+0x40) world placement, recursively.
fn spawner_world(p: &mesh::Loaded, s: usize, depth: u32) -> Result<Option<(glam::Vec3, glam::Quat)>> {
    let f = |k: usize| p.f32(s + 4 * k);
    let position = [f(0)?, f(1)?, f(2)?];
    let rotation = [f(4)?, f(5)?, f(6)?, f(7)?];
    if !position.iter().chain(&rotation).all(|v| v.is_finite()) {
        return Ok(None);
    }
    let (t, q) = (glam::Vec3::from_array(position), glam::Quat::from_array(rotation).normalize());
    match p.ptr(s + 0x40) {
        Ok(parent) if parent != s && depth < 16 => Ok(spawner_world(p, parent, depth + 1)?.map(|(pt, pq)| (pt + pq * t, (pq * q).normalize()))),
        _ => Ok(Some((t, q))),
    }
}

/// Every spawner of a `SPAWNER_GROUP` payload (`u32 0`, spawner pointer
/// table, count) with finite placement. Positions and rotations are in the
/// world: a spawner with a parent (+0x40) is placed in its parent's frame.
pub fn spawner_records(p: &mesh::Loaded, payload: usize) -> Result<Vec<SpawnerRecord>> {
    use crate::ss::Property;
    if p.ptr(payload + 4).is_err() && p.ptr(payload + 0x14).is_ok() {
        return uc1_spawner_records(p, payload);
    }
    let count = p.u32(payload + 8)? as usize;
    anyhow::ensure!(count <= 65536, "ND spawner count");
    let mut out = Vec::new();
    if count == 0 {
        return Ok(out);
    }
    let table = p.ptr(payload + 4)?;
    for i in 0..count {
        let s = p.ptr(table + 4 * i)?;
        let Some((t, q)) = spawner_world(p, s, 0)? else { continue };
        let (position, rotation) = (t.to_array(), q.to_array());
        let mut properties = Vec::new();
        if let Ok(schema) = p.ptr(s + 0x44) {
            let n = p.u32(schema + 4)? as usize;
            anyhow::ensure!(n <= 4096, "ND spawner property count");
            if let Ok(props) = p.ptr(schema) {
                for k in 0..n {
                    let id = p.u32(props + 8 * k)?;
                    let Ok(v) = p.ptr(props + 8 * k + 4) else { continue };
                    let Ok(data) = p.ptr(v + 4) else { continue };
                    let value = match p.u16(v)? {
                        1 => Property::Int(p.u32(data)? as i32),
                        4 => Property::Float(p.f32(data)?),
                        // The string value holds a pointer to the text.
                        5 => match p.ptr(data) {
                            Ok(t) => Property::Str(text_at(p, t)),
                            Err(_) => continue,
                        },
                        0xd => Property::Sid(p.u32(data)?),
                        8 => Property::Vec4([p.f32(data)?, p.f32(data + 4)?, p.f32(data + 8)?, p.f32(data + 12)?]),
                        _ => continue,
                    };
                    properties.push((id, value));
                }
            }
        }
        out.push(SpawnerRecord {
            name: p.ptr(s + 0x20).map(|a| text_at(p, a)).unwrap_or_default(),
            art_group: p.ptr(s + 0x34).ok().map(|a| text_at(p, a)),
            process_type: p.u32(s + 0x30)?,
            flags: p.u32(s + 0x38)?,
            position,
            rotation,
            properties,
            parent: p.ptr(s + 0x40).ok().filter(|a| *a != s).and_then(|a| p.ptr(a + 0x20).ok()).map(|a| text_at(p, a)),
        });
    }
    Ok(out)
}

/// UC1 `SPAWNER_GROUP`: four zero words, the spawner count (+0x10), a
/// pointer (+0x14) and the spawners inline from +0x18, 0x70 bytes each:
/// position (+0), rotation xyzw (+0x10), scale (+0x20), four 0x12345
/// words, a `StringId` (+0x44), properties (+0x50), name (+0x54), process
/// type (+0x58: the `StringId` of the actor name for placed actors) and the
/// group (+0x5c). Properties are `{count, [(StringId, value)]}`; a value is
/// `{StringId, u16 1, u16 type, u16 size, padding, data at +0x10}` with
/// types 4 float, 6 string (data is a text pointer) and 8 vector (12
/// bytes); other types are skipped. The original does not put the art
/// name on each spawner. 0xa2da4 → 0xd4c38 resolves the raw +0x58 type
/// against the local table at group +0x14; the matching 16-byte row is
/// {alias, factory class, art string, options}. Options are not mapped
/// to birth or visibility. UC1 has no direct parent field in this layout.
fn uc1_spawner_records(p: &mesh::Loaded, payload: usize) -> Result<Vec<SpawnerRecord>> {
    use crate::ss::Property;
    let count = p.u32(payload + 0x10)? as usize;
    anyhow::ensure!(count <= 65536, "ND UC1 spawner count");
    let defs = uc1_spawner_art_table(p, payload + 0x14)?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let s = payload + 0x18 + 0x70 * i;
        let f = |k: usize| p.f32(s + 4 * k);
        let position = [f(0)?, f(1)?, f(2)?];
        let q = glam::Quat::from_array([f(4)?, f(5)?, f(6)?, f(7)?]);
        if !position.iter().all(|v| v.is_finite()) || !q.is_finite() || q.length_squared() == 0. {
            continue;
        }
        let mut properties = Vec::new();
        if let Ok(list) = p.ptr(s + 0x50) {
            let n = p.u32(list)? as usize;
            anyhow::ensure!(n <= 4096, "ND UC1 spawner property count");
            for k in 0..n {
                let id = p.u32(list + 4 + 8 * k)?;
                let Ok(v) = p.ptr(list + 8 + 8 * k) else { continue };
                let data = v + 0x10;
                let value = match p.u16(v + 6)? {
                    4 => Property::Float(p.f32(data)?),
                    6 => match p.ptr(data) {
                        Ok(t) => Property::Str(text_at(p, t)),
                        Err(_) => continue,
                    },
                    8 => Property::Vec4([p.f32(data)?, p.f32(data + 4)?, p.f32(data + 8)?, 0.]),
                    _ => continue,
                };
                properties.push((id, value));
            }
        }
        let alias = p.u32(s + 0x58)?;
        // 0xd4c38 returns the first matching alias. Keeping the unknown
        // alias instead of constructing an actor when not found preserves
        // the locator record for diagnostics and script lookup.
        let (process_type, art_group) = defs.get(&alias)
            .map_or((alias, None), |(process, art)| (*process, art.clone()));
        if process_type == crate::dc::sid("PartSpawner") {
            // Original PartSpawner copies the locator pos/quat/scale block
            // into +0xa4, then 0x1160f0..0x116120 takes its scale member.
            let scale = [f(8)?,f(9)?,f(10)?];
            if scale.iter().all(|v|v.is_finite()) {
                properties.push((crate::uc1_particles::LOCATOR_SCALE,
                    Property::Vec4([scale[0],scale[1],scale[2],0.])));
            }
        }
        out.push(SpawnerRecord {
            name: p.ptr(s + 0x54).map(|a| text_at(p, a)).unwrap_or_default(),
            art_group,
            process_type,
            // The stock encounter tests bits 18–21 at the resident
            // source +0x68. Keep only that domain; other title flags
            // in SpawnerRecord must not inherit unknown UC1 meanings.
            flags: p.u32(s + 0x68)? & crate::uc1_encounter::GROUP_SPAWN_BLOCKED,
            position,
            rotation: q.normalize().to_array(),
            properties,
            parent: None,
        });
    }
    Ok(out)
}

fn uc1_spawner_art_table(
    p: &mesh::Loaded,
    slot: usize,
) -> Result<std::collections::HashMap<u32, (u32, Option<String>)>> {
    let table = p.ptr(slot)?;
    let count = p.u32(table + 4)? as usize;
    anyhow::ensure!(count <= 4096, "ND UC1 spawner type count");
    let end = table + 8 + 16 * count;
    anyhow::ensure!(end <= p.data.len(), "ND UC1 spawner type table bounds");
    let mut defs = std::collections::HashMap::with_capacity(count);
    for i in 0..count {
        let at = table + 8 + 16 * i;
        let alias = p.u32(at)?;
        let factory = p.u32(at + 4)?;
        let art = p.ptr(at + 8).ok().map(|a| text_at(p, a)).filter(|s| !s.is_empty());
        defs.entry(alias).or_insert((factory, art));
    }
    Ok(defs)
}

/// Spawners of a `SPAWNER_GROUP` payload that name an art group.
pub fn spawners(p: &mesh::Loaded, payload: usize) -> Result<Vec<Spawner>> {
    Ok(spawner_records(p, payload)?
        .into_iter()
        .filter_map(|s| Some(Spawner { art_group: s.art_group?, name: s.name, position: s.position, rotation: s.rotation }))
        .collect())
}

/// The level's directional light and ambient term from `LIGHT_TABLE_1`.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelLight {
    pub color: [f32; 3],
    /// Unit direction the light travels.
    pub direction: [f32; 3],
    pub intensity: f32,
    /// First RGB spherical-harmonic term of the table's probe record, when
    /// non-zero.
    pub ambient: Option<[f32; 3]>,
}

/// `LIGHT_TABLE_1`: the light record pointer at +0x28 holds colour,
/// position, direction, position, zero, range (`f32::MAX` for directional)
/// and intensity; the probe record at +0x30 holds a position followed by
/// RGB spherical-harmonic coefficients.
pub fn level_light(p: &mesh::Loaded, payload: usize) -> Result<Option<LevelLight>> {
    // Some installed tables (for example `museum-sewer-end`) carry no light
    // record.
    let Ok(record) = p.ptr(payload + 0x28) else { return Ok(None) };
    let f = |i: usize| p.f32(record + 4 * i);
    let color = [f(0)?, f(1)?, f(2)?];
    let direction = [f(6)?, f(7)?, f(8)?];
    let (range, intensity) = (f(13)?, f(14)?);
    let length = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
    if range < 1e30 || !(0.9..1.1).contains(&length) || !color.iter().chain([&intensity]).all(|v| v.is_finite() && *v >= 0.) {
        return Ok(None);
    }
    let ambient = match p.ptr(payload + 0x30) {
        Ok(probe) => {
            let sh = [p.f32(probe + 12)?, p.f32(probe + 16)?, p.f32(probe + 20)?];
            (sh.iter().all(|v| v.is_finite() && *v >= 0.) && sh.iter().any(|v| *v > 0.)).then_some(sh)
        }
        Err(_) => None,
    };
    Ok(Some(LevelLight { color, direction: direction.map(|v| v / length), intensity, ambient }))
}

/// The first camera of a `CAMERA_TABLE_1` payload: count, pointer to
/// records of a name pointer followed by position, forward, up, two field
/// of view angles, near and far.
pub fn start_camera(p: &mesh::Loaded, payload: usize) -> Result<Option<StartCamera>> {
    if p.u32(payload)? == 0 {
        return Ok(None);
    }
    let record = p.ptr(payload + 4)?;
    let name_at = p.ptr(record)?;
    let end = p.data[name_at..].iter().take(256).position(|b| *b == 0).unwrap_or(0);
    let f = |i: usize| p.f32(record + 4 + 4 * i);
    let c = StartCamera {
        name: String::from_utf8_lossy(&p.data[name_at..name_at + end]).into_owned(),
        position: [f(0)?, f(1)?, f(2)?],
        forward: [f(3)?, f(4)?, f(5)?],
        up: [f(6)?, f(7)?, f(8)?],
        fov: [f(9)?, f(10)?],
        near: f(11)?,
        far: f(12)?,
    };
    anyhow::ensure!(c.position.iter().chain(&c.forward).chain(&c.fov).all(|v| v.is_finite()), "ND camera values");
    Ok(Some(c))
}

/// Every render mesh of a package (collision collections excluded).
/// The prototype meshes of an already relocated package.
/// Resolve a named foreground drawable section, not its collision PM item or
/// the other outfits sharing its package. The shared pointer is the prototype
/// table, identical to the FOREGROUND_SECTION/PM pair used for distance LOD.
pub fn section_meshes(loaded:&mesh::Loaded,directory:&Directory,name:&str)->Result<Vec<Mesh>>{
    // UC3 sections point directly at one prototype, not the collection.
    // Other entries can be LODs or pieces of entirely different actors.
    if let Some(sec) = directory.items.iter().find(|i| i.kind == "FOREGROUND_SECTION_2" && i.name == name) {
        let handle = loaded.ptr(sec.payload_offset as usize)?;
        let mut out = Vec::new();
        for row in directory.items.iter().filter(|i| i.kind == "PM_FG_PROTOTYPES") {
            out.extend(mesh::fg_section(loaded, row.payload_offset as usize, handle)?);
        }
        anyhow::ensure!(!out.is_empty(), "ND unbound foreground section {name}");
        return Ok(out);
    }
    let sec=directory.items.iter().find(|i|i.kind=="FOREGROUND_SECTION" && i.name==name).context("ND missing foreground variant section")?;
    let handle=loaded.ptr(sec.payload_offset as usize)?;
    let mut out=Vec::new();
    for row in directory.items.iter().filter(|i|i.kind=="PM_COLLECTION_2" && !i.name.starts_with("mesh.collision.")){
        let a=row.payload_offset as usize;
        if loaded.ptr(a+4).ok()==Some(handle){out.extend(mesh::prototype_meshes(loaded,a)?);}
    }Ok(out)
}

pub fn meshes_of(loaded: &mesh::Loaded, directory: &Directory) -> Result<Vec<Mesh>> {
    // FOREGROUND_SECTION[0] and PM_COLLECTION_2[+4] point to the
    // same prototype table. Original names and skeleton family distinguish
    // parallel drawable sections from alternate distance representations.
    let mut families:std::collections::BTreeMap<(String,u32),Vec<(usize,f32,bool)>>=Default::default();
    for section in directory.items.iter().filter(|i|i.kind=="FOREGROUND_SECTION"){
        let a=section.payload_offset as usize;
        let suffix=section.name.rsplit_once("-lod").filter(|(_,n)|!n.is_empty() && n.bytes().all(|c|c.is_ascii_digit()));
        let name=suffix.map_or(section.name.as_str(),|(root,_)|root);
        let cut=loaded.f32(a+12)?;
        if cut.is_finite() && cut>=0. && let Ok(handle)=loaded.ptr(a) {
            families.entry((name.to_owned(),loaded.u32(a+8)?)).or_default().push((handle,cut,suffix.is_some()));
        }
    }
    let mut ranges=std::collections::HashMap::new();
    for mut v in families.into_values().filter(|v|v.len()>1 && v.iter().any(|t|t.2)){
        v.sort_by(|a,b|a.1.total_cmp(&b.1));
        if v[0].1!=0. || v.windows(2).any(|p|p[0].1>=p[1].1){continue}
        for(i,(handle,start,_))in v.iter().copied().enumerate(){ranges.insert(handle,[start,v.get(i+1).map_or(f32::MAX,|t|t.1)]);}
    }
    let mut meshes=Vec::new();
    for item in directory.items.iter().filter(|i|i.kind=="PM_COLLECTION_2") {
        let a=item.payload_offset as usize;let mut found=mesh::prototype_meshes(loaded,a)?;
        if loaded.u32(a)?==1 && let Some(range)=loaded.ptr(a+4).ok().and_then(|h|ranges.get(&h)){
            for m in &mut found {if m.instances.is_empty(){m.distance_lod=Some(*range);}}
        }
        meshes.extend(found);
    }
    // UC3 actors: FOREGROUND_SECTION_2 + PM_FG_PROTOTYPES.
    for item in directory.items.iter().filter(|i|i.kind=="PM_FG_PROTOTYPES") {
        meshes.extend(mesh::fg_prototype_meshes(loaded,item.payload_offset as usize)?);
    }
    Ok(meshes)
}

pub fn package_meshes(source: &dyn AssetReader, directory: &Directory, limit: u64) -> Result<Vec<Mesh>> {
    let collections: Vec<_> = directory.items.iter().filter(|i| matches!(i.kind.as_str(), "PM_COLLECTION_2" | "PM_FG_PROTOTYPES")).collect();
    if collections.is_empty() {
        return Ok(Vec::new());
    }
    let loaded = mesh::Loaded::read(source, limit)?;
    meshes_of(&loaded,directory)
}

/// Art-group (actor) meshes carry no instance records: each is placed once
/// in the spawner's frame with an identity instance and no culling sphere.
/// Their decoded positions are already in the model frame (the crate
/// stands on the floor, the hero's feet are at y = 0).
pub fn place_art_group(meshes: &mut [Mesh]) {
    const IDENTITY: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
    for m in meshes.iter_mut().filter(|m| m.instances.is_empty()) {
        m.instances.push(IDENTITY);
        m.spheres.clear();
    }
}

/// BCAS20097 0x47f6c recognizes this TAG_INT and copies its payload
/// to ArtGroup +0x538. 0x399ee0 resolves that StringId on the active
/// skeleton before choosing a matching native rigid-body binding.
pub(crate) fn parenting_joint(loaded: &mesh::Loaded, skeleton: &crate::skeleton::Skeleton) -> Option<usize> {
    let tag=loaded.directory.items.iter().find(|item|item.kind=="TAG_INT" && item.name=="parenting_joint_name")?;
    let name=loaded.u32(tag.payload_offset as usize).ok()?;
    skeleton.names.iter().position(|joint|crate::dc::sid(joint)==name)
}

/// The `vis_sphere` tag (`TAG_VEC4`) of an art-group package.
pub fn vis_sphere(loaded: &mesh::Loaded, directory: &Directory) -> Option<[f32; 4]> {
    let item = directory.items.iter().find(|i| i.kind == "TAG_VEC4" && i.name == "vis_sphere")?;
    let at = item.payload_offset as usize;
    let v: [f32; 4] = std::array::from_fn(|k| loaded.f32(at + 4 * k).unwrap_or(f32::NAN));
    v.iter().all(|x| x.is_finite()).then_some(v)
}

/// Axis-aligned bounds of all positions, in metres in the mesh frame.
pub fn bounds(meshes: &[Mesh]) -> Option<([f32; 3], [f32; 3])> {
    let mut points = meshes.iter().flat_map(|m| &m.fragments).flat_map(|f| &f.positions);
    let first = *points.next()?;
    Some(points.fold((first, first), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])))))
}

/// An instance's world matrix (row-major, metres). Decoded positions
/// already carry the prototype's fitted local origin.
pub fn placement(mesh: &Mesh, instance: usize) -> [f32; 16] {
    mesh.instances[instance]
}

/// World-space bounds in metres of every placed instance's mesh bounds.
pub fn placed_bounds(meshes: &[Mesh]) -> Option<([f32; 3], [f32; 3])> {
    let mut out: Option<([f32; 3], [f32; 3])> = None;
    for mesh in meshes {
        let Some(bind_bounds) = bounds(std::slice::from_ref(mesh)) else { continue };
        let mut local = std::collections::BTreeMap::from([(0, bind_bounds)]);
        for i in 0..mesh.instances.len() {
            let pose = mesh.placed_poses.id(i);
            let &(lo, hi) = &*local.entry(pose).or_insert_with(|| {
                let mut lo = [f32::INFINITY; 3];
                let mut hi = [f32::NEG_INFINITY; 3];
                for f in &mesh.fragments {
                    for (v, &point) in f.positions.iter().enumerate() {
                        let p = mesh.placed_poses.vector(pose, f, v, point, false);
                        for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); }
                    }
                }
                (lo, hi)
            });
            let m = placement(mesh, i);
            for corner in 0..8 {
                let p: [f32; 3] = std::array::from_fn(|k| if corner >> k & 1 == 0 { lo[k] } else { hi[k] });
                let w: [f32; 3] = std::array::from_fn(|c| p[0] * m[c] + p[1] * m[4 + c] + p[2] * m[8 + c] + m[12 + c]);
                out = Some(match out {
                    None => (w, w),
                    Some((a, b)) => (std::array::from_fn(|k| a[k].min(w[k])), std::array::from_fn(|k| b[k].max(w[k]))),
                });
            }
        }
    }
    out
}

/// Translation, rotation (xyzw) and scale of a row-major matrix.
fn trs(m: &[f32; 16]) -> ([f32; 3], [f32; 4], [f32; 3]) {
    // Row-major with row vectors equals glam's column-major layout.
    let (s, r, t) = glam::Mat4::from_cols_array(m).to_scale_rotation_translation();
    (t.to_array(), r.to_array(), s.to_array())
}

/// A skeleton and its decoded clips for skinned art groups.
pub struct Rig<'a> {
    pub skeleton: &'a crate::skeleton::Skeleton,
    pub clips: &'a [crate::anim::Clip],
}

/// Build the document. Textures decode from the package's VRAM data;
/// `max_texture` halves oversized base-colour images by box filtering.
pub fn document(name: &str, meshes: &[Mesh], source: &dyn AssetReader, directory: &Directory, max_texture: u32) -> Result<Document> {
    document_lit(name, meshes, source, directory, max_texture, None, None)
}

/// Up to four influences of a vertex, renormalised; joints outside the
/// skeleton are dropped.
pub(crate) fn influences(v: &[(u16, f32)], joints: usize) -> ([u16; 4], [f32; 4]) {
    let mut list: Vec<(u16, f32)> = v.iter().copied().filter(|(j, w)| usize::from(*j) < joints && *w > 0.).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    list.truncate(4);
    let total: f32 = list.iter().map(|x| x.1).sum();
    let (mut j, mut w) = ([0u16; 4], [0f32; 4]);
    for (k, (jj, ww)) in list.iter().enumerate() {
        j[k] = *jj;
        w[k] = if total > 0. { ww / total } else { 0. };
    }
    if total <= 0. {
        w[0] = 1.;
    }
    (j, w)
}

/// The lower-case source image name of a `VRAM_DESC` path: actor packages
/// append the build hash (`…/hero-head_color-injured.tga/DF42….ndb`), so
/// the component naming the image (`.tga`) is taken, else the last one
/// with an extension.
fn texture_file(name: &str) -> String {
    let parts: Vec<&str> = name.split('/').collect();
    let image = parts.iter().rev().find(|p| [".tga", ".dds", ".png", ".tif", ".psd"].iter().any(|e| p.to_ascii_lowercase().contains(e)));
    image.or_else(|| parts.iter().rev().find(|p| p.contains('.'))).map_or(name, |p| *p).to_ascii_lowercase()
}

/// Texture role from the source file name stored in `VRAM_DESC`
/// (`…/name-color.tga/….ndb`): 2 colour, 0 not a colour map (normal, mask,
/// blend, specular, reflection, translucency, lightmap, hair shift, missing texture),
/// 1 unknown.
fn texture_role(name: &str) -> u8 {
    let file = texture_file(name);
    let stem = file.split('.').next().unwrap_or("");
    if name.contains("missingtexture") || name.contains("indirect") || ["normal", "mask", "blend", "spec", "reflection", "trans", "lightmap", "gloss", "bump", "shift", "height"].iter().any(|r| stem.contains(r)) {
        0
    } else if ["color", "diffuse", "albedo"].iter().any(|r| stem.contains(r)) {
        2
    } else {
        1
    }
}

/// UC3's eye film and lashes bind their opacity map again as the only
/// sampler in the coverage pass. The colour pass alone (0x7280) lacks
/// STATE_BLEND. Lashes bind two different maps with the same basename.
fn eye_coverage(m: &crate::mesh::Material, textures: &HashMap<u32, VramDesc>) -> Option<u32> {
    m.parameter("g_transparencyScale")?;
    let &[id] = m.passes.get(2)?.as_slice() else { return None };
    if !m.samplers.contains(&id) { return None; }
    let file = texture_file(&textures.get(&id)?.name);
    (file.contains("eyeoverlay-trans") || file.contains("eyelashes-trans")).then_some(id)
}

/// UC2 packs the direct glint settings together. UC3 splits them and
/// changes the names of all three other inputs. Keep the profiles atomic.
fn eye_effect(m: &crate::mesh::Material) -> Option<crysirror_scene::effect::ShaderEffect> {
    let (pupil_size, diffuse_scale, env_scale, highlight_scale, highlight_exponent) =
        if let Some(pupil) = m.parameter("g_fPupilSize") {
            let gloss = m.parameter("g_fSpecularScale_fSpecularExponentMax_fMetalness")?;
            (pupil[0], m.parameter("g_fDiffuseScale")?[0],
                m.parameter("g_fSpecularScaleEnvMap")?[0], gloss[0], gloss[1])
        } else {
            (m.parameter("g_pupilSize")?[0], m.parameter("g_colorBrightness1")?[0],
                m.parameter("g_specularEnvironmentStrength")?[0],
                m.parameter("g_specularBrightness")?[0], m.parameter("g_specularExponentMax")?[0])
        };
    Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection {
        pupil_size, diffuse_scale, env_scale, highlight_scale, highlight_exponent,
    })
}

/// The split-lobe actor programs use the specular map's red channel
/// for strength and blue for exponent interpolation. The head program
/// samples the base AO on unit 0.g separately from wrinkle AO on 3.g.
fn actor_probe_surface(m: &mesh::Material) -> Option<crysirror_scene::effect::ShaderEffect> {
    let scalar = |name: &str| m.parameter(name).map(|v| v[0]);
    let rgb = |v: [f32; 4]| [v[0], v[1], v[2]];
    let skin = m.parameter("g_cCheapSss");
    if skin.is_none() && m.parameter("g_clothLightRimExp").is_none() { return None; }
    let lobe = |strength, low, high| {
        let hi = scalar(high)?.max(1.);
        Some([scalar(strength)?, scalar(low).unwrap_or(hi).max(1.), hi])
    };
    let effect = crysirror_scene::effect::ShaderEffect::ProbeLitSurface {
        scatter: skin.map_or([0.; 3], rgb),
        occluded: m.parameter("g_ambientOcclusionTint").map_or([1.; 3], rgb),
        occlusion_gain: scalar("g_ambientOcclusionBrightness").unwrap_or(1.),
        primary: lobe("g_specularBrightness", "g_specularExponentMin", "g_specularExponentMax")?,
        secondary: lobe("g_specularSecondLobeBrightness", "g_specularSecondLobeExponentMin",
                        "g_specularSecondLobeExponent").unwrap_or([0., 1., 1.]),
        environment_gain: scalar("g_specularEnvironmentStrength").unwrap_or(0.),
    };
    Some(effect)
}

/// Albedo of the snow the `cliffwall-snow` fragment programs compute:
/// about 0.75 in the programs' gamma-space arithmetic (0.5 plus three
/// saturated terms), 0.55 linear (approximated).
const COMPUTED_SNOW: f32 = 0.55;

/// [`document`] with the level's baked probes: meshes placed once get
/// per-vertex irradiance in `_AUX` and the `baked_vertex_irradiance` effect.
pub fn document_lit(name: &str, meshes: &[Mesh], source: &dyn AssetReader, directory: &Directory, max_texture: u32, probes: Option<&crate::probes::ProbeField>, rig: Option<&Rig>) -> Result<Document> {
    document_layers(name, (meshes, source, directory), None, max_texture, probes, rig)
}

type Layer<'a> = (&'a [Mesh], &'a dyn AssetReader, &'a Directory);

pub(crate) fn document_layers(name: &str, main: Layer<'_>, cloth: Option<Layer<'_>>, max_texture: u32,
    probes: Option<&crate::probes::ProbeField>, rig: Option<&Rig>) -> Result<Document> {
    let mut skinned_nodes = Vec::new();
    let mut palettes = HashMap::new();
    let mut doc = Document { generator: "CrySirror Naughty Dog background importer".into(), ..Default::default() };
    // Each package owns its texture offsets. Both batches share a single
    // hierarchy, animation controller and visibility state.
    let mut first = 0;
    for (meshes, source, directory) in std::iter::once(main).chain(cloth) {
    let mut textures = HashMap::new();
    for item in directory.items.iter().filter(|i| i.kind == "VRAM_DESC") {
        let desc = VramDesc::read(source, item.payload_offset)?;
        textures.insert(desc.id, desc);
    }
    let mut images: HashMap<u32, usize> = HashMap::new();
    // Placeholder textures hold one colour in every texel; textures are
    // decoded for this test only when they are base-colour candidates.
    let uniform: std::cell::RefCell<HashMap<u32, bool>> = Default::default();
    let mut cube_atlases = HashMap::new();
    for (index, mesh) in meshes.iter().enumerate() {
        let index = first + index;
        let mut primitives = Vec::new();
        let mut drawn_fragments = Vec::new();
        let mut drawn_light_indices = Vec::new();
        for group in &mesh.groups {
            let tiny = |id: u32| {
                if let Some(v) = uniform.borrow().get(&id) {
                    return *v;
                }
                let flat = match textures.get(&id) {
                    None => true,
                    // Baked lighting (`indirect.rgbmax`, `…rgbmaxdelta`).
                    Some(d) if d.name.contains("indirect") => true,
                    // Small textures are checked; larger ones are content.
                    Some(d) if d.width * d.height > 64 * 64 => false,
                    Some(d) => d.decode(source, directory.texture_base).map_or(true, |s| s.rgba.chunks_exact(4).all(|t| t == &s.rgba[..4])),
                };
                uniform.borrow_mut().insert(id, flat);
                flat
            };
            // A sampler named as a colour map wins; otherwise the first
            // sampler that is neither a non-colour map nor a placeholder.
            // Pass 0 of some snow materials binds no colour map; their
            // single-texture pass (5) holds it.
            let role = |id: u32| textures.get(&id).map_or(0, |d: &VramDesc| texture_role(&d.name));
            let colour = |samplers: &[u32]| {
                let mut named = samplers.iter().copied().filter(|id| role(*id) == 2);
                named.clone().find(|id| !tiny(*id)).or_else(|| named.find(|id| {
                    textures.get(id).is_some_and(|desc| !texture_file(&desc.name).starts_with("default-"))
                }))
            };
            let layers = group.material.layers;
            let sampler = |i: u8| group.material.samplers.get(usize::from(i)).copied().filter(|id| !tiny(*id));
            let chosen = match layers {
                Some(s) => sampler(s.side),
                None => colour(&group.material.samplers).or_else(|| group.material.base_color_with(|id| role(id) == 0 || tiny(id))),
            }
            .or_else(|| group.material.passes.iter().skip(1).find_map(|p| colour(p)));
            // Blended materials (eyelashes, the eye's wet film, hair alpha
            // pieces) take their opacity from a separate `…-trans` map's
            // green channel, like the particle sprites; the colour map
            // keeps the colour (white without one).
            let state = group.material.state;
            // The depth-equal colour pass has blending off even for hair cards.
            // Its coverage pass can also bind a constant white mask for solid hair.
            let hair = group.material.hair_coverage.filter(|(id, _)| !tiny(*id));
            // Elena's lash colour pass does not blend: its separate coverage
            // pass binds her authored eyelash-trans map. The reconstructed
            // one-pass surface needs that coverage, not a solid tint card.
            let lashes = group.material.passes.iter().flatten().filter_map(|id| textures.get(id))
                .any(|d| texture_file(&d.name).contains("eyelash-trans"));
            let eye_mask = eye_coverage(&group.material, &textures);
            let blended = state & crate::mesh::STATE_BLEND != 0 || hair.is_some() || lashes || eye_mask.is_some();
            let cutout = group.material.depth_cutout.filter(|(id, _)| textures.contains_key(id));
            let trans = cutout.map(|(id, _)| id).or_else(|| hair.map(|(id, _)| id)).or(eye_mask).or_else(|| blended
                .then(|| {
                    group.material.passes.iter().flatten().copied().find(|id| {
                        textures.get(id).is_some_and(|d: &VramDesc| {
                            let file = texture_file(&d.name);
                            (file.contains("-trans") || file.contains("_trans")) && !file.contains("normal")
                        })
                    })
                })
                .flatten());
            let mut composed = None;
            if let Some(desc) = trans.and_then(|id| textures.get(&id)) {
                let mask = desc.decode(source, directory.texture_base)?;
                let mut surface = match chosen.and_then(|id| textures.get(&id)) {
                    Some(c) => {
                        let color = c.decode(source, directory.texture_base)?;
                        // A uniform albedo still supplies the authored tint. Compose it at
                        // the opacity map's resolution so fine silhouettes survive.
                        if (color.width < mask.width || color.height < mask.height)
                            && color.rgba.chunks_exact(4).all(|pixel| pixel == &color.rgba[..4])
                        {
                            crysirror_image::ImageSurface::filled(mask.width, mask.height, color.rgba[..4].try_into()?)?
                        } else if hair.is_some() && color.width < mask.width && color.height < mask.height {
                            // Elena authors strand coverage at 512x1024 and
                            // albedo at 128x256. Do not quantize the fine alpha
                            // silhouette to the low-frequency albedo grid.
                            use crysirror_image::resize_byte::{ByteResizeSampling,ResizeByte128};
                            ResizeByte128 {size:[Some(mask.width),Some(mask.height)],sampling:ByteResizeSampling::Linear}
                                .apply(&color,&||Ok(()))?
                        } else {
                            color
                        }
                    }
                    None => crysirror_image::ImageSurface::filled(mask.width, mask.height, [255; 4])?,
                };
                let plane = crysirror_image::associated::CoveragePlane { width: mask.width, height: mask.height, bytes: mask.rgba.chunks_exact(4).map(|p| p[1]).collect() };
                let plane = plane.resize_nearest([surface.width, surface.height])?;
                let divisor = hair.map_or(1., |(_, divisor)| divisor);
                // The coverage pass computes MUL_SAT(mask.g, scale). Sullivan
                // uses 1.4 and 1.6, so saturate per texel, not on the scale.
                let scale = eye_mask.filter(|id| *id == desc.id)
                    .and_then(|_| group.material.parameter("g_transparencyScale"))
                    .map_or(1., |t| t[0]);
                let coverage = std::array::from_fn(|v| {
                    (v as f32 * scale / divisor).round().clamp(0., 255.) as u8
                });
                crysirror_image::associated::map_coverage_alpha(&mut surface.rgba, &plane.bytes, &coverage)?;
                while surface.width > max_texture.max(1) || surface.height > max_texture.max(1) {
                    surface = halve(&surface);
                }
                doc.images.push((crysirror_image::encode_png(&surface)?, "image/png"));
                composed = Some(doc.images.len() - 1);
            }
            // The slope-blend program reads the base layer on unit 3.
            // Several groups share the same albedo but use different gains.
            // Bake into a private copy because normalized material factors
            // cannot represent gains above one. This excludes the sand coat.
            if composed.is_none()
                && let Some(desc) = chosen.and_then(|id| textures.get(&id))
                && group.material.samplers.get(3).copied() == chosen
                && group.material.parameter("g_slopeParamIn_slopeParamOut").is_some()
                && group.material.parameter("g_colorBrightness2").is_some()
                && let Some(t) = group.material.parameter("g_colorTint1")
                && let Some(b) = group.material.parameter("g_colorBrightness1")
            {
                let mut surface = desc.decode(source, directory.texture_base)?;
                apply_layer_gain(&mut surface.rgba, std::array::from_fn(|i| t[i] * b[i]));
                while surface.width > max_texture.max(1) || surface.height > max_texture.max(1) {
                    surface = halve(&surface);
                }
                doc.images.push((crysirror_image::encode_png(&surface)?, "image/png"));
                composed = Some(doc.images.len() - 1);
            }
            let mut image_of = |id: Option<u32>| -> Result<Option<usize>> {
                let Some(desc) = id.and_then(|id| textures.get(&id)) else { return Ok(None) };
                if let Some(&i) = images.get(&desc.id) {
                    return Ok(Some(i));
                }
                let mut surface = desc.decode(source, directory.texture_base)?;
                while surface.width > max_texture.max(1) || surface.height > max_texture.max(1) {
                    surface = halve(&surface);
                }
                doc.images.push((crysirror_image::encode_png(&surface)?, "image/png"));
                images.insert(desc.id, doc.images.len() - 1);
                Ok(Some(doc.images.len() - 1))
            };
            let image = match composed { Some(i) => Some(i), None => image_of(chosen)? };

            // The upper layer: a sampler, or the light grey the
            // `cliffwall-snow` programs compute (0.5 plus lighting terms;
            // approximated); a height-mask blend
            // also binds its mask.
            let layer = match layers {
                Some(l) => {
                    let (top, tint) = match l.top {
                        crate::rsx::Top::Sampler(i) => {
                            let tint=if group.material.paint_mix { group.material.parameter("g_cDiffuse2").map_or([1.;3],|c|[c[0],c[1],c[2]]) }else{[1.;3]};
                            (image_of(sampler(i))?,tint)
                        },
                        // `g_cDiffuseIn`, the computed snow's colour (gamma
                        // space), when the material sets it.
                        crate::rsx::Top::Computed => (None, group.material.parameter("g_cDiffuseIn").map_or([COMPUTED_SNOW; 3], |c| [c[0], c[1], c[2]].map(|v| v.clamp(0., 1.).powf(2.2)))),
                    };
                    let mask = match l.weight {
                        // The material's `g_fBlendSoftness` replaces the
                        // program's inline default.
                        crate::rsx::Weight::Mask { sampler: m, softness } => Some((image_of(group.material.samplers.get(usize::from(m)).copied())?, group.material.parameter("g_fBlendSoftness_fBlendOffset").map_or(softness, |v| v[0].max(1e-3)))),
                        crate::rsx::Weight::Slope => None,
                    };
                    Some(crate::probes::Layer { top, tint, mask })
                }
                None => None,
            };
            // Baked lighting applies to meshes placed once (per-vertex data
            // cannot differ between instances of one glTF mesh).
            let bake = probes.filter(|p| !p.is_empty() && mesh.instances.len() == 1);
            let mut material = Material { name: group.material.name.clone(), base_color_texture: image, ..Default::default() };
            let has_placed_light = mesh.fragments[group.fragments.clone()].iter().all(|f| !f.placed_light.is_empty());
            let mut engine = if has_placed_light || bake.is_some() {
                crate::probes::baked_material(image, layer.as_ref())
            } else if let Some(l) = layer {
                // Without per-vertex data a height-mask blend falls back to
                // the slope layering.
                crysirror_asset::pbr::PbrMaterial {
                    base_color_texture: image,
                    emissive_texture: l.top,
                    effect: Some(crysirror_scene::effect::ShaderEffect::SlopeLayerBlend { tint: l.tint,slope_response:None }),
                    ..Default::default()
                }
            } else {
                crysirror_asset::pbr::PbrMaterial { base_color_texture: image, ..Default::default() }
            };
            // The computed boulder material is not a second colour texture.
            // FP 0x1f0/0x380/0x490 supplies the two slope endpoints; 0x360/0x420
            // supplies the independent directional tint. Do not apply either
            // remap to textured terrain paint/actor decals or ordinary slopes.
            if matches!(group.material.layers,Some(crate::rsx::LayerBlend{top:crate::rsx::Top::Computed,weight:crate::rsx::Weight::Slope,..}))
                && let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{slope_response,..}|crysirror_scene::effect::ShaderEffect::SlopeLayerBlend{slope_response,..})=&mut engine.effect
                && let (Some(s),Some(q),Some(c))=(group.material.parameter("g_fSlopeParamIn_fSlopeParamOut"),group.material.parameter("g_fReparameterDiffuseIn_fReparameterDiffuseOut"),group.material.parameter("g_cDiffuseOut"))
                && (s[0]-s[1]).abs()>1e-5 && (q[0]-q[1]).abs()>1e-5
            {
                *slope_response=Some(crysirror_scene::effect::SlopeResponse{angular_sheen:group.material.angular_snow,local_diffuse_only:group.material.angular_snow && group.material.screen_local_diffuse && std::env::var_os("ND_DIAG_SKIP_SNOW_LOCAL_DIFFUSE").is_none(),tint_out:[c[0],c[1],c[2]].map(|v|v.clamp(0.,1.).powf(2.2)),limits:[s[0],s[1],q[0],q[1]]});
            }
            let transmission=if group.material.baked_transmission && has_placed_light {
                group.material.parameter("g_cTranslucencyColor_fTranslucencyScale")
            } else {None};
            if let (Some(t),Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{resolved_diffuse,back_transmission,..})) =
                (transmission,&mut engine.effect) {
                *resolved_diffuse=true;*back_transmission=Some(t);
            }
            if has_placed_light && group.material.paint_mix
                && let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance {resolved_diffuse, ..}) = &mut engine.effect
            {
                *resolved_diffuse = true;
            }
            // Retail mask paints patch their Cg constants even though the
            // shared unpatched program embeds white and 1×. UV0 and the
            // secondary colour UV coincide in this verified unit-scale variant.
            if group.material.paint_mix
                && let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance{mask_layer:Some(m),..})=&mut engine.effect
                && let (Some(c),Some(k),uv2)=(group.material.parameter("g_cBlendColor"),group.material.parameter("g_fBlendUvScale"),group.material.parameter("g_fUvScale2").unwrap_or([1.;4]))
                && uv2[0]==1. && k[0]>0. {
                m.mix_tint=[c[0],c[1],c[2]];m.mask_uv_scale=k[0]/uv2[0];
            }
            // The native passes shade diffuse light (pre-pass and probes)
            // and add specular only through a `…-spec-mask` map: without
            // one the surface reflects nothing. The first `…-normal` map of
            // the passes perturbs the normal (DXT5 maps hold X in alpha and
            // Y in green).
            // `default-…` maps are the shared flat placeholders. Water
            // binds an environment reflection map (`…-env-reflection`) that
            // its program adds at 0.6 along the reflection vector: here a
            // smooth specular reflects the environment instead.
            let named = |role: &str| {
                group.material.passes.iter().flatten().copied().find(|id| {
                    textures.get(id).is_some_and(|d: &VramDesc| {
                        let file = texture_file(&d.name);
                        file.contains(role) && !file.starts_with("default-")
                    })
                })
            };
            let normal = named("-normal");
            let spec = named("spec");
            let reflective = named("env-reflection").is_some();
            // `g_fSpecularScale_fSpecularExponentMax_fMetalness` scales the
            // spec-mask highlight; the Blinn exponent maps to roughness
            // `√(2 / (n + 2))` (kept above 0.25: the mask modulates it).
            let specular = group.material.parameter("g_fSpecularScale_fSpecularExponentMax_fMetalness");
            // Character cloth and skin programs shade diffuse and masked
            // highlights separately. Their legacy specular metalness/tint
            // is not a PBR fraction of conducting surface: treating it
            // as one removes up to 90% of the shirt's diffuse response.
            let authored_cloth = group.material.parameter("g_fClothLightRimExp").is_some()
                || (group.material.parameter("g_fWetMaskStrength").is_some()
                    && group.material.name.split('/').any(|part| part.split('-').any(|word| word == "cloth")));
            let authored_skin = group.material.parameter("g_cCheapSssDiffuseBase").is_some();
            engine.metallic_factor = if mesh.skinned && (authored_cloth || authored_skin) { 0. }
                else { specular.map_or(0., |v| v[2].clamp(0., 1.)) };
            engine.roughness_factor = if reflective {
                0.12
            } else {
                match (spec, specular) {
                    (Some(_), Some(v)) => (2. / (v[1].max(1.) + 2.)).sqrt().max(0.25),
                    (Some(_), None) => 0.55,
                    _ => 1.,
                }
            };
            engine.specular_factor = match (spec.is_some() || reflective, specular) {
                (true, Some(v)) => v[0].clamp(0., 1.),
                (true, None) => 1.,
                _ => 0.,
            };
            engine.specular_texture = image_of(spec)?;
            let matched_blinn = !blended && has_placed_light
                && group.material.blinn_masks.is_some()
                && group.material.parameter("g_fBlendUvScale").is_some_and(|v| v[0] == 1.)
                && matches!(layers.map(|l| l.weight), Some(crate::rsx::Weight::Mask { .. }));
            if matched_blinn
                && let (Some([side, upper]), Some(scale), Some(blend)) = (group.material.blinn_masks, specular, group.material.parameter("g_fBlendSoftness_fBlendOffset"))
                && let (Some(&side), Some(&upper)) = (group.material.samplers.get(usize::from(side)), group.material.samplers.get(usize::from(upper)))
            {
                engine.effect = Some(crysirror_scene::effect::ShaderEffect::LayeredBlinn {
                    intensity: 1., softness: blend[0], mask_power: blend[1], specular_scale: scale[0], specular_exponent: scale[1],
                });
                engine.metallic_roughness_texture = image_of(Some(side))?;
                engine.opacity_texture = image_of(Some(upper))?;
                engine.specular_texture = None;
                engine.metallic_factor = 0.;
            }
            let dual_blinn = matches!(engine.effect, Some(crysirror_scene::effect::ShaderEffect::LayeredBlinn { .. }));
            let actor_rg = group.material.actor_bc1_rg_normal.filter(|id| mesh.skinned
                && textures.get(id).is_some_and(|d|d.format==crate::texture::Format::Dxt1 && d.faces==1));
            let normal = if dual_blinn { group.material.passes[3].first().copied() } else { actor_rg.or(normal) };
            if let Some(id) = normal {
                use crysirror_scene::material::NormalEncoding;
                engine.normal_encoding = if dual_blinn || actor_rg == Some(id) {
                    NormalEncoding::Rg
                } else if textures.get(&id).is_some_and(|d| d.format == crate::texture::Format::Dxt5) {
                    NormalEncoding::Ag
                } else {
                    NormalEncoding::Rgb
                };
                engine.normal_texture = image_of(Some(id))?;
            }
            // This UC1 optical profile is qualified by exact normal and
            // resolve programs. Reuse dormant slots on these opaque draws
            // only; do not move the surrounding baked/ambient color path.
            let mut temple_stone=None;
            if !mesh.skinned && !blended && cutout.is_none()
                && engine.metallic_roughness_texture.is_none() && engine.opacity_texture.is_none()
                && std::env::var_os("ND_DIAG_SKIP_TEMPLE_STONE_NORMAL").is_none()
                && let Some(profile)=group.material.uc1_temple_stone_light
                && mesh.fragments[group.fragments.clone()].iter().filter(|f|!f.triangles.is_empty()).all(|f|{
                    f.normals.len()==f.positions.len() && f.masks.len()==f.positions.len()
                        && f.tangents.len()==f.positions.len()
                        && f.tangents.iter().all(|t| t.iter().all(|x|x.is_finite())
                            && (t[3].abs()-1.).abs()<0.01
                            && glam::Vec3::new(t[0],t[1],t[2]).length_squared()>0.5)
                })
                && let (Some(mask),Some(base),Some(upper))=(image_of(Some(profile.normal_inputs[0]))?,
                    image_of(Some(profile.normal_inputs[1]))?,image_of(Some(profile.normal_inputs[2]))?)
            {
                engine.normal_texture=Some(base);
                engine.normal_encoding=crysirror_scene::material::NormalEncoding::Ag;
                engine.metallic_roughness_texture=Some(upper);
                engine.opacity_texture=Some(mask);
                engine.temple_stone_normal=Some([profile.softness,profile.uv_scale]);
                temple_stone=Some(profile);
            }

            // Pass state: blending and culling (`Material::state`).
            if let Some((_, reference)) = cutout {
                // WGSL discards < cutoff; the RSX pass keeps alpha > ref.
                let cutoff = f32::from_bits((f32::from(reference) / 255.).to_bits() + 1);
                engine.alpha_mode = crysirror_asset::pbr::AlphaMode::Mask;
                engine.alpha_cutoff = cutoff;
                material.alpha_mode = "MASK";
                material.alpha_cutoff = cutoff;
            } else if blended {
                material.alpha_mode = "BLEND";
                engine.alpha_mode = crysirror_asset::pbr::AlphaMode::Blend;
            }
            // Native skin fills an unconditional depth pass before the hair
            // passes. Without it the rear of Drake's head draws over his face
            // (same pixel: skin 2.572 m, rear strand 2.758 m).
            if mesh.skinned && authored_skin && group.material.solid_actor_depth
                && trans.is_none() && state & 0x0800 != 0 {
                engine.alpha_mode=crysirror_asset::pbr::AlphaMode::Opaque;
                material.alpha_mode="OPAQUE";
            }
            if state != 0 && state & crate::mesh::STATE_CULL == 0 {
                material.double_sided = true;
                engine.double_sided = true;
            }
            if eye_mask.is_some() && trans == eye_mask {
                if let Some(strength) = group.material.parameter("g_normalStrength1") {
                    engine.normal_scale = strength[0];
                    if normal.and_then(|id| textures.get(&id)).is_some_and(|d| d.format == crate::texture::Format::Dxt1) {
                        engine.normal_encoding = crysirror_scene::material::NormalEncoding::Rg;
                    }
                }
            }
            if lashes {
                // Chloe authors an RGB diffuse multiplier instead of the
                // scalar on the two other lash programs. This is not alpha.
                let tint = group.material.parameter("g_cDiffuse").or_else(|| group.material.parameter("g_fDiffuseScale"));
                if let Some(t) = tint {
                    engine.base_color_factor[..3].copy_from_slice(&t[..3]);
                    material.base_color[..3].copy_from_slice(&t[..3]);
                }
            }
            // Height and specular inputs (units 3..5) are not albedo.
            // The dune program modulates the tint by the sum of vertex
            // irradiance and sun. Use the shared diffuse resolve: otherwise
            // the generic sky reflection washes blue over the sand.
            // The height blend and secondary specular lobes remain separate.
            if chosen.is_none()
                && group.material.parameter("g_blendSoftness_blendOffset_linearBlendOffset").is_some()
                && group.material.parameter("g_colorTint4").is_some()
                && group.material.parameter("g_colorTint5").is_some()
                && let Some(crysirror_scene::effect::ShaderEffect::BakedVertexIrradiance {
                    resolved_diffuse, intensity, ..
                }) = &mut engine.effect
            {
                *resolved_diffuse = true;
                // The diagnostic level gain multiplies stored RGB directly.
                // Undo the irradiance importer's pi for this diffuse program.
                if has_placed_light && std::env::var_os("ND_DIAG_NATIVE_PARTICLE_COMPOSITE").is_some() {
                    *intensity = std::f32::consts::FRAC_1_PI;
                }
            }
            // UC3 eye cards apply layer 1 even to textured surfaces (the
            // lash colour is a bright constant with a 0.01 brightness).
            if (chosen.is_none() || eye_mask.is_some()) && let Some(t) = group.material.parameter("g_colorTint1") {
                let b = group.material.parameter("g_colorBrightness1").unwrap_or([1.; 4]);
                for k in 0..3 {
                    engine.base_color_factor[k] = t[k] * b[k];
                    material.base_color[k] = t[k] * b[k];
                }
            }
            // A diffuse-only actor pass can multiply the diffuse-light buffer
            // by an explicit constant. In particular the head's backing insert
            // has no albedo/specular texture: the native g_cDiffuse is black.
            // Light-buffer alpha encodes HDR, not surface transparency.
            if mesh.skinned && group.material.solid_actor_depth && group.material.uses_actor_light_buffers
                && state & crate::mesh::STATE_BLEND == 0 && hair.is_none() && trans.is_none()
                && normal.is_none() && specular.is_none() && layers.is_none()
                && group.material.parameter("g_cDiffuse").is_some_and(|v|v[..3]==[0.;3])
                && group.material.parameters.len()==1 {
                engine.base_color_factor=[0.,0.,0.,1.];
                engine.specular_factor=0.; engine.metallic_factor=0.;
                material.base_color=[0.,0.,0.,1.];
            }
            if mesh.skinned && !blended && cutout.is_none() && engine.effect.is_none()
                && let Some(surface) = actor_probe_surface(&group.material)
            {
                let authored_map = |suffix: &str| group.material.samplers.iter().copied().find(|id| {
                    textures.get(id).is_some_and(|d| texture_file(&d.name)
                        .split('.').next().is_some_and(|stem| stem.ends_with(suffix)))
                });
                engine.occlusion_texture = image_of(authored_map("-ao"))?;
                engine.specular_texture = image_of(authored_map("-spec-mask"))?;
                engine.metallic_factor = 0.;
                engine.specular_factor = 0.;
                if let (Some(t), Some(gain)) = (group.material.parameter("g_colorTint1"),
                    group.material.parameter("g_colorBrightness1"))
                {
                    for k in 0..3 {
                        engine.base_color_factor[k] = (t[k] * gain[k]).clamp(0., 1.);
                        material.base_color[k] = engine.base_color_factor[k];
                    }
                }
                engine.effect = Some(surface);
            }
            // Cast skin/cloth uses a green mask on finite light highlights.
            // A real material or global reflection binding excludes the draw,
            // even when other passes use identically named shader parameters.
            if mesh.skinned && (authored_skin || authored_cloth) && group.material.uses_actor_light_buffers
                && !group.material.samplers.iter().any(|id| textures.get(id).is_some_and(|d| d.faces == 6))
                && let Some(mask) = group.material.samplers.iter().copied().find(|id| textures.get(id).is_some_and(|d| {
                    let name = texture_file(&d.name);
                    !name.starts_with("default-") && name.contains("spec-mask")
                }))
                && let Some(gloss) = specular
                && gloss[1] >= 1.
            {
                let tint = group.material.parameter("g_cSpecularColor").unwrap_or([1.;4]);
                engine.effect = Some(crysirror_scene::effect::ShaderEffect::MaskedLocalGloss {
                    tint: [tint[0], tint[1], tint[2]], strength: gloss[0], exponent: gloss[1],
                    second_strength: group.material.parameter("g_fSpecular2Scale").map_or(0., |v| v[0]),
                    second_exponent: group.material.parameter("g_fSpecular2ExponentMax").map_or(1., |v| v[0].max(1.)),
                });
                engine.specular_texture = image_of(Some(mask))?;
                engine.specular_factor = 0.;
                engine.metallic_factor = 0.;
            }
            // The original no-normal leaf samples its color, specular mask
            // and screen light only (units 0/1/13). Its RGB highlight is
            // multiplied by the mask's green channel, not a sky reflection.
            if cutout.is_some() && !reflective && normal.is_none() && layers.is_none()
                && group.material.name.split('/').any(|c| c.ends_with("plant-leaf-no-normal"))
                && let (Some(tint), Some(gloss), Some(transmission), Some(mask)) =
                    (group.material.parameter("g_cSpecularColor"), specular,
                     group.material.parameter("g_cTranslucencyColor_fTranslucencyScale"), spec)
            {
                engine.effect = Some(crysirror_scene::effect::ShaderEffect::LeafBlinn {
                    specular_color: [tint[0], tint[1], tint[2]], strength: gloss[0], exponent: gloss[1],
                    translucency: transmission, vertex_light: has_placed_light || bake.is_some(),
                });
                engine.specular_texture = image_of(Some(mask))?;
                engine.specular_factor = 0.;
            }
            let cube_blinn_images=if let Some([a,_,m])=group.material.baked_cube_blinn {
                Some((image_of(group.material.samplers.get(a).copied())?,image_of(group.material.samplers.get(m).copied())?))
            }else{None};
            let pane_images=if let Some(([mi,ni,ci,_],_))=group.material.window_glass {
                let slots=&group.material.samplers;Some((image_of(slots.get(mi).copied())?,image_of(slots.get(ni).copied())?,image_of(slots.get(ci).copied())?))
            }else{None};
            if let Some(slot)=group.material.foreground_diffuse
                && let Some(ambient)=group.material.parameter("g_cAmbientOcclColor")
                && let Some(id)=group.material.samplers.get(slot) {
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::ForegroundDiffuse{occluded:[ambient[0],ambient[1],ambient[2]]});
                engine.base_color_texture=image_of(Some(*id))?;
                engine.specular_factor=0.;
                engine.metallic_factor=0.;
            }
            if group.material.screen_local_diffuse && engine.effect.is_none() &&
                std::env::var_os("ND_DIAG_SKIP_SCREEN_LOCAL_DIFFUSE").is_none() {
                let mut exponent=0.;
                if let Some([nid,cid])=group.material.local_normal
                    && let (Some(ni),Some(ci))=(image_of(Some(nid))?,image_of(Some(cid))?) {
                    engine.normal_encoding=crysirror_scene::material::NormalEncoding::Rg;
                    engine.normal_texture=Some(ni);
                    engine.opacity_texture=Some(ci);
                    exponent=8.;
                }
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::ScreenLocalDiffuse{normal_exponent:exponent});
            }
            if group.material.directional_probe_blinn && let Some(v)=specular {
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::DirectionalProbeBlinn{strength:v[0],exponent:v[1]});
                engine.specular_factor=0.;
            }
            // WetMaskSampler is drawable-specific. Only recognized player costume
            // cloth draws consume this slot-0 weather/contact history.
            let mut contact_uv = None;
            if mesh.skinned && matches!(group.material.name.as_str(),
                "objects/characters/hero/parka/hero-parka-cloth-frost/default" |
                "objects/characters/hero/main/hero-main-outfit-cloth-frost/cloth-injured-low")
                && let Some(crate::rsx::ActorFrost{slots:[slope_slot,normal_slot,base_slot],uv:frost_uv}) = group.material.actor_frost_slots
                && let (Some(&slope_id),Some(&normal_id),Some(&base_id)) = (group.material.samplers.get(slope_slot),group.material.samplers.get(normal_slot),group.material.samplers.get(base_slot))
                && let (Some(slope),Some(snow_in),Some(snow_out),Some(diffuse)) = (
                    group.material.parameter("g_fSlopeParamIn_fSlopeParamOut_fSlopeMapStrength_fSlopeMapScale"),
                    group.material.parameter("g_cSnowDiffuseIn"),group.material.parameter("g_cSnowDiffuseOut"),
                    group.material.parameter("g_fDiffuseStrength_fReparameterDiffuseIn_fReparameterDiffuseOut"))
                && let (Some(slope_map),Some(norm),Some(base)) = (image_of(Some(slope_id))?,image_of(Some(normal_id))?,image_of(Some(base_id))?)
            {
                let rgb=|x:[f32;4]| [x[0],x[1],x[2]];
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::ActorContactFrost{
                    slope,snow_in:rgb(snow_in),snow_out:rgb(snow_out),diffuse:rgb(diffuse),
                    per_model_ambient:frost_uv==crate::rsx::FrostUv::Diffuse && std::env::var_os("ND_DIAG_INLINE_ACTOR_AMBIENT").is_none(),
                });
                // Retail FP60 loads the injured base at +0x9f0 and multiplies it
                // by the full light at +0xa10. Its legacy metalness is used at
                // +0xc00/+0xc20 to tint only the separately masked highlight
                // (S *= 1 + metalness * (base - 1)), added at +0xcf0. Feeding
                // it into generic PBR instead suppresses half the diffuse blood
                // and cloth. Neither material is a conducting surface.
                engine.metallic_factor = 0.;
                engine.base_color_texture = Some(base);
                engine.normal_texture = Some(norm);
                engine.normal_encoding = crysirror_scene::material::NormalEncoding::Rg;
                engine.normal_scale = group.material.parameter("g_fBumpScale").map_or(1.,|v|v[0]);
                engine.occlusion_texture = Some(slope_map);
                engine.occlusion_strength = 0.;
                contact_uv = Some(frost_uv);
            }
            // The strand shade programs use an authored noise texture and
            // two shifted highlights. Elena additionally binds a small local
            // reflection cube; Drake's shader does not bind any cube.
            if mesh.skinned && let (Some(a),Some(b),Some(c1),Some(c2),Some(s1),Some(s2),Some(noise)) =
                (group.material.parameter("g_fAlphaTransValue_fAmbientScale_fNoiseRepeat_fHairShift1"),
                 group.material.parameter("g_fHairShift2_fHairShiftScalar_fHairSpecularExp1_fHairSpecularExp2"),
                 group.material.parameter("g_cHairSpecularColor1"),group.material.parameter("g_cHairSpecularColor2"),
                 group.material.parameter("g_fHairSpecularBrightness1"),group.material.parameter("g_fHairSpecularBrightness2"),
                 group.material.samplers.iter().copied().find(|id| textures.get(id).is_some_and(|d| texture_file(&d.name).contains("hair-noise"))))
            {
                let diffuse=group.material.parameter("g_fDiffuseScale").map_or(1., |v|v[0]);
                let tint=group.material.parameter("g_cDiffuse").unwrap_or([1.;4]);
                // Keep HDR gains out of the normalized base color field.
                // Current matched cast art has neutral/sub-unity diffuse tint.
                if (0..3).all(|k| (0. ..=1.).contains(&(diffuse*tint[k]))) {
                    for k in 0..3 {engine.base_color_factor[k]=diffuse*tint[k];}
                }
                engine.specular_factor=0.; engine.metallic_factor=0.;
                // The original subset shaded translucently still submits a
                // green-mask-tested shadow/depth pass. A regular blend is
                // otherwise excluded from the host's raster shadow casters.
                if hair.is_some() {
                    engine.raster_queue=Some(crysirror_scene::material::RasterQueue {order:3000,depth_write:false,cull_front:false});
                }
                engine.specular_texture=image_of(Some(noise))?;
                engine.normal_scale=group.material.parameter("g_fBumpScale").map_or(1., |v|v[0]);
                let cube=group.material.samplers.iter().find_map(|id|textures.get(id).filter(|d|d.faces==6 && texture_file(&d.name).contains("env-reflection")));
                let env_scale=match (cube,group.material.parameter("g_fEnvironmentSpecularScale")) {
                    (Some(cube),Some(scale))=>{
                        let atlas=if let Some(&idx)=cube_atlases.get(&cube.id) {idx} else {
                            let src=cube.cube_atlas(source,directory.texture_base)?;
                            doc.images.push((crysirror_image::encode_png(&src)?,"image/png"));
                            let idx=doc.images.len()-1;cube_atlases.insert(cube.id,idx);idx
                        };
                        engine.emissive_texture=Some(atlas);scale[0]
                    }, _=>0.
                };
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::HairStrands {
                    lobe1:[c1[0],c1[1],c1[2],s1[0]],lobe2:[c2[0],c2[1],c2[2],s2[0]],
                    shift:[a[3],b[0]],exponent:[b[2].max(1.),b[3].max(1.)],noise_repeat:a[2],noise_scale:b[1],
                    env_scale,spec_saturation:group.material.parameter("g_fHairSpecularDiffuseSaturation").map_or(1.,|v|v[0]),
                });
            }
            if let Some(effect) = eye_effect(&group.material)
                && let Some(cube) = named("env-reflection").and_then(|id| textures.get(&id)).filter(|d| d.faces == 6)
            {
                let atlas = if let Some(&image) = cube_atlases.get(&cube.id) { image } else {
                    let src = cube.cube_atlas(source, directory.texture_base)?;
                    doc.images.push((crysirror_image::encode_png(&src)?, "image/png"));
                    let image = doc.images.len() - 1;
                    cube_atlases.insert(cube.id, image);
                    image
                };
                engine.emissive_texture = Some(atlas);
                engine.effect = Some(effect);
                // The RSX eye program samples this authored cube. The shared
                // sky/reflection probes, SSR and GGX lobe are not eye inputs.
                // The effect adds the local reflection and a separate glint.
                engine.specular_factor = 0.;
            }
            if let Some(([_,_,_,ei],sun))=group.material.window_glass
                && let Some((Some(mask),Some(norm),Some(color)))=pane_images
                && let Some(cube)=group.material.samplers.get(ei).and_then(|id|textures.get(id)).filter(|d|d.faces==6)
                && let Some(gloss)=specular
                && let (Some(env),Some(exp),Some(lo),Some(hi),Some(a),Some(b))=(
                    group.material.parameter("g_fSpecularScaleEnvMap"),group.material.parameter("g_fFresnelExponent"),
                    group.material.parameter("g_fFresnelClampStart"),group.material.parameter("g_fFresnelClampEnd"),
                    group.material.parameter("g_fFresnelIncidenceAng0Amt"),group.material.parameter("g_fFresnelIncidenceAng90Amt")) {
                let atlas=if let Some(&idx)=cube_atlases.get(&cube.id){idx}else{
                    let src=cube.cube_atlas(source,directory.texture_base)?;
                    doc.images.push((crysirror_image::encode_png(&src)?,"image/png"));let idx=doc.images.len()-1;cube_atlases.insert(cube.id,idx);idx
                };
                engine.base_color_texture=Some(color);material.base_color_texture=engine.base_color_texture;
                engine.normal_texture=Some(norm);engine.normal_encoding=crysirror_scene::material::NormalEncoding::Ag;
                engine.normal_scale=group.material.parameter("g_fBumpScale").map_or(1.,|x|x[0]);
                engine.occlusion_texture=Some(mask);engine.emissive_texture=Some(atlas);
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::WindowGlass{env:env[0],gloss:[gloss[0],gloss[1]],exponent:exp[0],clamp:[lo[0],hi[0]],incidence:[a[0],b[0]],sun});
                engine.alpha_mode=crysirror_asset::pbr::AlphaMode::Blend;
                engine.raster_queue=Some(crysirror_scene::material::RasterQueue{order:3000,depth_write:false,cull_front:false});
                material.alpha_mode="BLEND";
            }
            if has_placed_light && !blended
                && let Some([_,slot,_])=group.material.baked_cube_blinn
                && let Some((Some(color),Some(mask)))=cube_blinn_images
                && let Some(cube)=group.material.samplers.get(slot).and_then(|id|textures.get(id)).filter(|d|d.faces==6)
                && let (Some(t),Some(e),Some(g))=(group.material.parameter("g_cSpecularColor"),group.material.parameter("g_fSpecularScaleEnvMap"),specular) {
                let atlas=if let Some(&idx)=cube_atlases.get(&cube.id){idx}else{
                    let surface=cube.cube_atlas(source,directory.texture_base)?;
                    doc.images.push((crysirror_image::encode_png(&surface)?,"image/png"));let idx=doc.images.len()-1;
                    cube_atlases.insert(cube.id,idx);idx
                };
                material.base_color_texture=Some(color);engine.base_color_texture=Some(color);
                engine.emissive_texture=Some(atlas);engine.metallic_roughness_texture=Some(mask);
                engine.normal_texture=None;engine.specular_texture=None;
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::PlacedCubeBlinn{
                    tint:[t[0],t[1],t[2]],scale:g[0],exponent:g[1],metalness:g[2],cube_scale:e[0]});
            }
            if group.material.planar_water {
                let scalar=|n:&str|group.material.parameter(n).map(|c|c[0]);
                let Some((brightness,exponent,low,high,normal,grazing))=(||Some((
                    scalar("g_fReflectionBrightness")?,scalar("g_fFresnelExponent")?,scalar("g_fFresnelClampStart")?,scalar("g_fFresnelClampEnd")?,
                    scalar("g_fFresnelIncidenceAng0Amt")?,scalar("g_fFresnelIncidenceAng90Amt")?)))() else {continue;};
                engine.effect=Some(crysirror_scene::effect::ShaderEffect::PlanarWater{brightness,exponent,clamp:[low,high],incidence:[normal,grazing]});
                engine.alpha_mode=crysirror_asset::pbr::AlphaMode::Blend;
                engine.raster_queue=Some(crysirror_scene::material::RasterQueue{order:3000,depth_write:false,cull_front:false});
                engine.double_sided=true;material.double_sided=true;material.alpha_mode="BLEND";
            }
            // A material template still contains a fully drawable colour program; the PM subset
            // selects whether it is a receiver or only an occluder. Keep this classification
            // narrow until other 0x0800 groups are independently identified.
            // The wreck also uses a distinct material on two subsets of one
            // prototype. The 0x5800 subset encloses the car; its 0x4000
            // neighbour is not marked. Do not hide every use of this material.
            engine.shadow_only = group.draw_flags & 0x0800 != 0 && matches!(group.material.name.as_str(),
                // Car B uses 0x4800 on its five double-sided proxy fragments.
                // The 0x7880 pass word describes the proxy's sidedness, not
                // a licence to submit it as an opaque colour receiver.
                "general/ik-only/shadowblocker" | "general/shadowblocker/shadowblocker" |
                "general/shadowblocker-double/shadowblocker")
                // UC3 moved the proxies to the utilities library: position
                // and normal only (no UV), enveloping characters and sealing
                // windows. Every use is a shadow caster.
                || matches!(group.material.name.as_str(),
                    "library/utilities/lib-shadowblocker/shadowblocker" |
                    "library/utilities/lib-shadowblocker-double/shadowblocker");
            engine.uv_mask_diffuse=group.material.player_wet_diffuse;
            if group.material.name.contains("trnwrk-snow-boulder-med") && std::env::var_os("ND_DIAG_BOULDER_DRAW").is_some() {
                // Diagnostic ID colour only: fixed geometry/depth/camera and no texture lookup.
                material.base_color=[1.,0.,1.,1.];material.base_color_texture=None;
                engine.base_color_factor=[1.,0.,1.,1.];engine.base_color_texture=None;engine.unlit=true;engine.effect=None;
            }
            material.engine = Some(engine);
            doc.materials.push(material);
            let material = doc.materials.len() - 1;
            for (fragment_index,f) in mesh.fragments[group.fragments.clone()].iter().enumerate() {
                if f.positions.is_empty() || f.triangles.is_empty() {
                    continue;
                }
                let normals = if f.normals.len() == f.positions.len() { f.normals.clone() } else { Vec::new() };
                let (joints, weights): (Vec<[u16; 4]>, Vec<[f32; 4]>) = match rig {
                    Some(r) if f.skin.len() == f.positions.len() => f.skin.iter().map(|v| influences(v, r.skeleton.names.len())).unzip(),
                    _ => (Vec::new(), Vec::new()),
                };
                let mut aux = if !f.placed_light.is_empty() && (has_placed_light || bake.is_some()) {
                    // Native TEX5.rgb directly multiplies albedo. Only the
                    // legacy host irradiance path pairs ×π in the importer
                    // with ÷π in the shader. The exact material lane must do neither.
                    let units = if transmission.is_some() || has_placed_light && group.material.paint_mix { 1.0 } else { std::f32::consts::PI };
                    f.placed_light.iter().map(|v| [v[0]*units, v[1]*units, v[2]*units, 1.]).collect()
                } else if let Some(field) = bake {
                    let pose = if rig.is_none() { mesh.placed_poses.id(0) } else { 0 };
                    let (placed_p, placed_n);
                    let (positions, normals) = if pose != 0 {
                        placed_p = f.positions.iter().enumerate().map(|(v,&p)|mesh.placed_poses.vector(pose,f,v,p,false)).collect::<Vec<_>>();
                        placed_n = normals.iter().enumerate().map(|(v,&n)|mesh.placed_poses.vector(pose,f,v,n,true)).collect::<Vec<_>>();
                        (&placed_p, &placed_n)
                    } else { (&f.positions, &normals) };
                    let mut aux = crate::probes::bake(field, &placement(mesh, 0), positions, normals, &f.triangles);
                    for vertex in &mut aux {
                        for c in &mut vertex[..3] {
                            *c *= crate::probes::INTENSITY;
                        }
                    }
                    aux
                } else {
                    Vec::new()
                };
                // A height-mask blend reads the vertex mask (attribute
                // 0x15 x) in `_AUX` w.
                if group.material.layers.is_some_and(|l| matches!(l.weight, crate::rsx::Weight::Mask { .. })) && f.masks.len() == aux.len() {
                    // The vertex program writes COL0.x = saturate(exp2(
                    // log2(v4.x) * g_fBlendSoftness_fBlendOffset.y)).
                    let exponent = group.material.parameter("g_fBlendSoftness_fBlendOffset").map_or(1., |v| v[1]);
                    for (a, m) in aux.iter_mut().zip(&f.masks) {
                        a[3] = if dual_blinn { m[0] } else { m[0].clamp(0., 1.).powf(exponent).clamp(0., 1.) };
                    }
                }
                if let Some(profile)=temple_stone {
                    aux.resize(f.positions.len(),[0.,0.,0.,1.]);
                    for (a,m) in aux.iter_mut().zip(&f.masks) {
                        a[3]=m[0].clamp(0.,1.).powf(profile.mask_power).clamp(0.,1.);
                    }
                }
                if group.material.foreground_diffuse.is_some() && f.masks.len()==f.positions.len() {
                    aux.resize(f.positions.len(),[0.,0.,0.,1.]);
                    // VP 6/15/20/23; exponent precedes interpolation.
                    for (a,m) in aux.iter_mut().zip(&f.masks) { a[3]=m[1].clamp(0.,1.).powf(2.2); }
                }
                if let Some(coordinates)=contact_uv.map(|set| match set {
                    crate::rsx::FrostUv::Diffuse=>&f.uvs,
                    crate::rsx::FrostUv::Secondary=>&f.secondary_uvs,
                }).filter(|u|u.len()==f.positions.len()) {
                    aux.resize(f.positions.len(),[0.,0.,0.,1.]);
                    for (a,uv) in aux.iter_mut().zip(coordinates) {a[..2].copy_from_slice(uv);}
                }
                drawn_fragments.push(f);
                drawn_light_indices.push(group.fragments.start+fragment_index);
                primitives.push(Primitive {
                    positions: f.positions.clone(),
                    normals,
                    // The verified layered normal prepass takes attribute 3,
                    // and constructs B = (T × N) * native.w, the opposite
                    // cross order to glTF. Do not guess for other permutations.
                    tangents: if (dual_blinn || group.material.local_normal.is_some() || temple_stone.is_some()) && std::env::var_os("ND_CAPTURE_GENERATED_TANGENTS").is_none() && f.tangents.len()==f.positions.len()
                        && f.tangents.iter().all(|t|t.iter().all(|x|x.is_finite()) &&
                            (t[3].abs()-1.).abs()<0.01 && glam::Vec3::new(t[0],t[1],t[2]).length_squared()>0.5) {
                        f.tangents.iter().map(|t|glam::Vec3::new(t[0],t[1],t[2]).normalize().extend(-t[3].signum()).to_array()).collect()
                    } else {Vec::new()},
                    uvs: if f.uvs.len() == f.positions.len() { f.uvs.clone() } else { Vec::new() },
                    indices: f.triangles.iter().flatten().map(|&i| u32::from(i)).collect(),
                    material: Some(material),
                    aux,
                    // The matched native VP passes v8.w unmodified in TEX5.w.
                    // Vertex layer coverage (v4.x -> COL0.x) is a different input.
                    baked_sun: if (dual_blinn || group.material.baked_cube_blinn.is_some() || group.material.baked_transmission || group.material.angular_snow) && f.placed_light.len()==f.positions.len() {
                        f.placed_light.iter().map(|v|[v[3]]).collect()
                    } else { Vec::new() },
                    joints,
                    weights,
                    ..Default::default()
                });
            }
        }
        if primitives.is_empty() || mesh.instances.is_empty() {
            continue;
        }
        // A fragment carries its own small palette even when the character
        // hierarchy has more joints than fit in one renderer skin.
        let wide = mesh.skinned && rig.is_some_and(|r| r.skeleton.names.len() > crysirror_asset::anim::MAX_JOINTS);
        let first_mesh = doc.meshes.len();
        let mut per_pose = std::collections::BTreeMap::new();
        // Background PM instances can contain a distinct *static* pose, even for
        // architecture. Bake each distinct original pose once; do not multiply
        // an instance's world transform into its vertices a second time.
        if (!mesh.placed_poses.palettes.is_empty() || !mesh.light_palettes.is_empty()) && rig.is_none() {
            let vertices = primitives.iter().map(|p|p.positions.len()).sum::<usize>();
            let variant=|i| (mesh.placed_poses.id(i),mesh.light_ids.get(i).copied());
            let copies: std::collections::BTreeSet<_> = (0..mesh.instances.len()).map(variant).collect();
            anyhow::ensure!(vertices.saturating_mul(copies.len())<=8*1024*1024,"ND placed vertex budget exceeded");
            for (pose,bake_id) in copies {
                let mut posed = primitives.clone();
                if let Some(id)=bake_id{
                    for (prim,&f) in posed.iter_mut().zip(&drawn_light_indices){
                        let light=&mesh.light_palettes[id][f];if light.is_empty(){continue;}
                        anyhow::ensure!(light.len()==prim.aux.len(),"ND per-placement lighting and primitive disagree");
                        for (dst,src) in prim.aux.iter_mut().zip(light){
                            // The shared baked shader multiplies by the area basis scalar
                            // and divides irradiance by pi. Keep AUX.w's separate material mask.
                            for k in 0..3 {dst[k]=src[k]*std::f32::consts::PI;}
                        }
                        prim.baked_sun=light.iter().map(|v|[v[3]]).collect();
                    }
                }
                if pose != 0 {
                    for (prim, frag) in posed.iter_mut().zip(&drawn_fragments) {
                        for (v,p) in prim.positions.iter_mut().enumerate() { *p=mesh.placed_poses.vector(pose,frag,v,*p,false); }
                        for (v,n) in prim.normals.iter_mut().enumerate() { *n=mesh.placed_poses.vector(pose,frag,v,*n,true); }
                        for (v,t) in prim.tangents.iter_mut().enumerate() {
                            let dir=mesh.placed_poses.vector(pose,frag,v,[t[0],t[1],t[2]],true);
                            t[..3].copy_from_slice(&dir);
                        }
                    }
                }
                per_pose.insert((pose,bake_id),doc.meshes.len());
                let variant_name=bake_id.map_or_else(||format!("{name}/{index}/pose-{pose}"),|b|format!("{name}/{index}/pose-{pose}-light-{b}"));
                doc.meshes.push((variant_name,posed));
            }
        } else if wide {
            for (fragment, mut primitive) in primitives.into_iter().enumerate() {
                let palette = compact_palette(&mut primitive)?;
                palettes.insert(doc.meshes.len(), palette);
                doc.meshes.push((format!("{name}/{index}/{fragment}"), vec![primitive]));
            }
        } else {
            doc.meshes.push((format!("{name}/{index}"), primitives));
        }
        for i in 0..mesh.instances.len() {
            let (translation, rotation, scale) = trs(&placement(mesh, i));
            let mut placed = Node::named(format!("{name}/{index}/{i}"));
            placed.translation = translation;
            placed.rotation = rotation;
            placed.scale = scale;
            let draw = per_pose.get(&(mesh.placed_poses.id(i),mesh.light_ids.get(i).copied())).map_or(first_mesh..doc.meshes.len(),|&n|n..n+1);
            for mesh_index in draw {
                let mut geometry = Node::named(if wide {
                    format!("{name}/{index}/{i}/geometry/{}", mesh_index - first_mesh)
                } else {
                    format!("{name}/{index}/{i}/geometry")
                });
                geometry.mesh = Some(mesh_index);
                if let Some(range)=mesh.distance_lod{doc.mesh_distance_lods.insert(mesh_index,range);}
                if rig.is_some() && mesh.skinned {
                    skinned_nodes.push(doc.nodes.len());
                }
                placed.children.push(doc.nodes.len());
                doc.nodes.push(geometry);
            }
            doc.roots.push(doc.nodes.len());
            doc.nodes.push(placed);
        }
    }
        first += meshes.len();
    }
    if let Some(rig) = rig.filter(|_| !skinned_nodes.is_empty()) {
        add_rig(&mut doc, rig, &skinned_nodes, None, &palettes);
    }
    Ok(doc)
}

/// An animation library: the rig's joint nodes and its clips, no meshes.
/// Entities bind its clips by joint name (`AnimationLayer::source`).
pub fn animation_library(rig: &Rig) -> Document {
    let mut doc = Document::default();
    add_rig(&mut doc, rig, &[], None, &HashMap::new());
    doc
}
pub(crate) fn tracked_animation_library(rig:&Rig,keep:Option<&[bool]>)->Document {
    let mut doc=Document::default();add_rig(&mut doc,rig,&[],keep,&HashMap::new());doc
}

#[derive(Clone)]
pub(crate) struct AnklePose {
    library: std::sync::Arc<(crysirror_asset::pbr::PbrModel, [usize; 2], [Option<usize>; 14])>,
    pub(crate) layers: std::sync::Arc<[crate::player::Layer]>,
}
impl AnklePose {
    pub(crate) fn sample(&self) -> Option<[glam::Vec3; 2]> {
        let (_, ankles, _) = self.library.as_ref();
        let pose = self.globals();
        Some(ankles.map(|i| pose[i].w_axis.truncate()))
    }
    /// Player target bindings 529B88–529C0C: names, not hard-coded
    /// skeleton indices. 1DA00 supplies identity local offsets for both.
    pub(crate) fn death_targets(&self) -> Option<[glam::Vec3; 2]> {
        let model = &self.library.0;
        let index = |name: &str| model.nodes.iter().position(|node| node.name == name);
        let indices = [index("pelvis")?, index("spineb")?];
        let pose = self.globals();
        Some(indices.map(|i| pose[i].w_axis.truncate()))
    }
    pub(crate) fn snow_joints(&self) -> [Option<glam::Vec3>; 14] {
        let (_, _, indices) = self.library.as_ref(); let pose = self.globals();
        std::array::from_fn(|j| indices[j].map(|i| {
            // Authored targHead offset in headb's local coordinates (0x466314).
            if j==13 {pose[i].transform_point3(glam::Vec3::Z*0.07)} else {pose[i].w_axis.truncate()}
        }))
    }
    fn globals(&self) -> Vec<glam::Mat4> {
        let (model, _, _) = self.library.as_ref();
        player_globals(model, &self.layers)
    }
}

/// Keep the player contact, snow and skin palettes on the same local
/// composition. Sparse tracked rigs can omit a clip, so remap indices
/// only after matching it in this rig.
pub(crate) fn player_globals(
    model: &crysirror_asset::pbr::PbrModel, tracks: &[crate::player::Layer],
) -> Vec<glam::Mat4> {
    use crysirror_asset::anim::{PoseLayer, global_pose, local_pose_with_joint_deltas};
    let mut layers = Vec::with_capacity(tracks.len());
    let mut offsets = Vec::new();
    let mut last = None;
    for (i, l) in tracks.iter().enumerate() {
        let Some(clip) = model.animations.iter().find(|c| c.name == l.clip) else { continue };
        if crate::player::pipe_joint_delta(tracks, i) {
            if last != i.checked_sub(1) { continue; }
            offsets.push(layers.len());
        }
        layers.push(PoseLayer { clip, time: l.time, weight: l.weight, looping: l.looping, layer: u32::from(l.partial), additive: l.additive });
        last = Some(i);
    }
    let local = local_pose_with_joint_deltas(model, &layers, &offsets);
    global_pose(model, &local)
}

/// A CPU view of the exact same retail layers used by the renderer, retaining
/// only the contact joints' ancestry. The immutable clip library is shared for NPCs.
pub(crate) struct SensorRig {
    model: crysirror_asset::pbr::PbrModel,
    head: usize,
    shoulder: Option<usize>,
    socket: Option<usize>,
}
#[derive(Clone, Copy)]
pub(crate) struct SensorPose {
    pub(crate) head: glam::Mat4,
    pub(crate) shoulder: Option<glam::Vec3>,
    pub(crate) socket_axis: Option<glam::Vec3>,
}
impl SensorRig {
    pub(crate) fn from_rig(rig: &Rig) -> Result<Option<Self>> {
        if rig.clips.is_empty() { return Ok(None); }
        let Some(head)=rig.skeleton.names.iter().position(|s|s=="headb") else {return Ok(None)};
        // 1B56B4 registers the animated r_shoulder as targRShoulder
        // on npc-normal-base, cached separately from the head at +5376.
        let shoulder = (rig.skeleton.hash == 0x6077_142a)
            .then(||rig.skeleton.names.iter().position(|name| name == "r_shoulder")).flatten();
        // 86E148 -> 2A204 uses the previously posed child's forward
        // axis. Keep the full arm chain even when the head is still.
        let socket = shoulder.and_then(|_| rig.skeleton.names.iter().position(|n| n == "r_hand_prop_attachment"));
        let mut keep=vec![false;rig.skeleton.names.len()];
        for joint in [Some(head), shoulder, socket].into_iter().flatten() {
            let mut p=Some(joint);
            let mut remaining=keep.len();
            while let Some(i)=p {
                anyhow::ensure!(remaining > 0 && i < keep.len(), "invalid NPC sensor hierarchy");
                remaining -= 1;
                keep[i]=true;
                p=rig.skeleton.parents[i];
            }
        }
        let doc=tracked_animation_library(rig,Some(&keep));
        let model=crysirror_asset::pbr::load_pbr(&doc.to_glb()?, |_| anyhow::bail!("external resource in NPC eye library"))?;
        Ok(Some(Self{model,head,shoulder,socket}))
    }
    pub(crate) fn sample(&self,layers:&[crate::player::Layer])->glam::Mat4{
        self.sample_contacts(layers).head
    }
    #[cfg(test)]
    pub(crate) fn diagnostic_uc3_live_root(&self, published: &[crysirror_scene::components::AnimationLayer]) -> Result<glam::Mat4> {
        use crysirror_asset::anim::{PoseLayer, global_pose, local_pose_layered};
        let mut root = self.model.nodes.iter().enumerate().filter(|(_, n)| n.name == "root");
        let (index, _) = root.next().context("stock sensor skeleton has no unique root")?;
        anyhow::ensure!(index == 0 && root.next().is_none(), "not the mounted NPC root index");
        let mut pose = Vec::new();
        for l in published.iter().filter(|l| l.weight > 0.) {
            anyhow::ensure!(!l.joint_delta && l.crossfade_to.is_none(), "untested pose fold in original guard");
            let clip = self.model.animations.iter().find(|c| c.name == l.clip).with_context(|| format!("original guard clip {} unavailable", l.clip))?;
            pose.push(PoseLayer {clip, time:l.time, weight:l.weight, looping:l.looping, layer:l.blend_layer, additive:l.additive});
        }
        anyhow::ensure!(!pose.is_empty(), "guard had no published asset pose");
        Ok(global_pose(&self.model, &local_pose_layered(&self.model, &pose))[index])
    }
    pub(crate) fn uc3_standing_root(&self,label_layers:&[crate::player::Layer])->Option<glam::Mat4>{
        use crysirror_asset::anim::{PoseLayer,global_pose,local_pose_layered};
        let [l]=label_layers else{return None};
        if l.clip!="sol-p-patrol-idle" || l.additive || l.partial || l.weight!=1.
            || self.model.nodes.first()?.name!="root" { return None; }
        let clip=self.model.animations.iter().find(|c|c.name==l.clip)?;
        let layer=PoseLayer {clip,time:l.time,weight:l.weight,looping:l.looping,layer:0,additive:false};
        Some(global_pose(&self.model,&local_pose_layered(&self.model,&[layer]))[0])
    }
    pub(crate) fn sample_contacts(&self,layers:&[crate::player::Layer])->SensorPose{
        let layers:Vec<_>=layers.iter().filter_map(|l|{
            let clip=self.model.animations.iter().find(|c|c.name==l.clip)?;
            Some(crysirror_asset::anim::PoseLayer{clip,time:l.time,weight:l.weight,looping:l.looping,layer:u32::from(l.partial),additive:l.additive})
        }).collect();
        let trs=crysirror_asset::anim::local_pose_layered(&self.model,&layers);
        let globals = crysirror_asset::anim::global_pose(&self.model,&trs);
        SensorPose {
            head: globals[self.head],
            shoulder: self.shoulder.map(|i| globals[i].w_axis.truncate()),
            socket_axis: self.socket.and_then(|i| globals[i].z_axis.truncate().try_normalize()),
        }
    }
}

/// The pose sampler needs the joints driving both ankle targets. Avoid a
/// second resident copy of animation tracks for the face, hands and props.
pub(crate) fn ankle_library(rig: &Rig) -> Result<Option<AnklePose>> {
    let skeleton = rig.skeleton;
    let index = |name| skeleton.names.iter().position(|n| n == name);
    let (Some(left), Some(right)) = (index("l_ankle"), index("r_ankle")) else { return Ok(None) };
    let mut keep = vec![false; skeleton.names.len()];
    let snow = crate::snow_contact::JOINTS.map(index);
    for foot in [left, right].into_iter().chain(snow.iter().flatten().copied()) {
        let mut joint = Some(foot);
        while let Some(i) = joint {
            if keep[i] { break; }
            keep[i] = true;
            joint = skeleton.parents[i];
        }
    }
    let mut doc = Document::default();
    add_rig(&mut doc, rig, &[], Some(&keep), &HashMap::new());
    let model = crysirror_asset::pbr::load_pbr(&doc.to_glb()?, |_| anyhow::bail!("external resource in ankle library"))?;
    Ok(Some(AnklePose { library: std::sync::Arc::new((model, [left, right], snow)), layers: Default::default() }))
}

fn compact_palette(primitive: &mut Primitive) -> Result<Vec<usize>> {
    let mut palette = Vec::new();
    let mut indices = HashMap::new();
    for (joints, weights) in primitive.joints.iter_mut().zip(&primitive.weights) {
        for (joint, &weight) in joints.iter_mut().zip(weights) {
            if weight == 0. { *joint = 0; continue; }
            let local = indices.entry(*joint).or_insert_with(|| {
                let local = palette.len() as u16;
                palette.push(usize::from(*joint));
                local
            });
            *joint = *local;
        }
    }
    anyhow::ensure!(palette.len() <= crysirror_asset::anim::MAX_JOINTS, "ND fragment references {} distinct joints", palette.len());
    Ok(palette)
}

/// Joint nodes in their rest pose, a skin for the skinned mesh nodes and
/// one glTF animation per clip (keys at the clip's frame times; channels a
/// clip leaves undefined keep the rest pose).
fn add_rig(doc: &mut Document, rig: &Rig, skinned: &[usize], tracked: Option<&[bool]>, palettes: &HashMap<usize, Vec<usize>>) {
    use crysirror_asset::interchange::glb::{Animation, Channel, Skin, Track};
    let skel = rig.skeleton;
    let base = doc.nodes.len();
    let mut named = std::collections::HashSet::new();
    for (j, name) in skel.names.iter().enumerate() {
        // Library clips are rebound by name. The original rig uses joint
        // indices and can give two distinct joints the same display name.
        let binding = if named.insert(name) {
            name.clone()
        } else {
            format!("{name}#joint{j}")
        };
        let (t, r, s) = skel.rest[j];
        let mut node = Node::named(binding);
        node.translation = t.to_array();
        node.rotation = r.to_array();
        node.scale = s.to_array();
        doc.nodes.push(node);
    }
    for (j, parent) in skel.parents.iter().enumerate() {
        match parent {
            Some(p) => doc.nodes[base + p].children.push(base + j),
            None => doc.roots.push(base + j),
        }
    }
    // The ICE programs compose these joints (helper drivers, constraints,
    // segment-scale compensation); one rig per document.
    if let Some(program) = &skel.rig && doc.joint_rig.is_none() {
        let mut rig = (**program).clone();
        rig.nodes = rig.nodes.iter().map(|j| base + j).collect();
        doc.joint_rig = Some(rig);
    }
    let mut skin_for = |indices: &[usize]| {
        let i = doc.skins.len();
        doc.skins.push(Skin {
            joints: indices.iter().map(|j| base + j).collect(),
            inverse_bind: indices.iter().map(|&j| skel.inverse_bind[j]).collect(),
            skeleton: None,
        });
        i
    };
    if palettes.is_empty() {
        // Clip-only libraries preserve inverse binds in original joint order;
        // collision uses the concatenated palettes and the hierarchy stays whole.
        let all: Vec<usize> = (0..skel.names.len()).collect();
        for chunk in all.chunks(crysirror_asset::anim::MAX_JOINTS) {
            let skin = skin_for(chunk);
            for &n in skinned { doc.nodes[n].skin = Some(skin); }
        }
    } else {
        let mut assigned = HashMap::new();
        for &n in skinned {
            let mesh = doc.nodes[n].mesh.expect("geometry node");
            if let Some(joints) = palettes.get(&mesh).filter(|j| !j.is_empty()) {
                let skin = *assigned.entry(mesh).or_insert_with(|| skin_for(joints));
                doc.nodes[n].skin = Some(skin);
            }
        }
    }
    for clip in rig.clips {
        let times: Vec<f32> = (0..clip.frames).map(|f| f as f32 / clip.fps.max(1.)).collect();
        let mut tracks = Vec::new();
        for (j, track) in clip.joints.iter().enumerate().filter(|(j, _)| *j < skel.names.len() && tracked.is_none_or(|keep| keep[*j])) {
            if let Some(v) = &track.translation {
                tracks.push(Track { node: base + j, times: times.clone(), values: Channel::Translation(v.iter().map(|x| x.to_array()).collect()), tangents: None });
            }
            if let Some(v) = &track.rotation {
                tracks.push(Track { node: base + j, times: times.clone(), values: Channel::Rotation(v.iter().map(|x| x.to_array()).collect()), tangents: None });
            }
            if let Some(v) = &track.scale {
                tracks.push(Track { node: base + j, times: times.clone(), values: Channel::Scale(v.iter().map(|x| x.to_array()).collect()), tangents: None });
            }
        }
        if !tracks.is_empty() {
            doc.animations.push(Animation { name: clip.name.clone(), tracks });
        }
    }
}

/// The sky image of a `sky-…` level package: sampler 0 of its mesh's
/// first material, when it is a 2:1 image. The sky's main-pass fragment
/// program (`sky-train-wreck` shader 0) samples that unit by view direction
/// with `u = atan2(z, x) / 2π` (an atan polynomial and quadrant fix-ups) and
/// `v = acos(y) · 2/π`, a hemispherical latitude–longitude map with the
/// horizon on the bottom row; it then blends two scrolling cloud layers
/// (units 1–4, not reproduced). `None` when the package holds no such
/// image (the mesh is then drawn as geometry).
pub fn sky_texture(meshes: &[Mesh], source: &dyn AssetReader, directory: &Directory) -> Result<Option<crysirror_image::ImageSurface>> {
    read_sky_texture(meshes, source, directory, false)
}

fn read_sky_texture(meshes: &[Mesh], source: &dyn AssetReader, directory: &Directory, square: bool) -> Result<Option<crysirror_image::ImageSurface>> {
    let Some(id) = meshes.first().and_then(|m| m.groups.first()).and_then(|g| g.material.samplers.first().copied()) else { return Ok(None) };
    for item in directory.items.iter().filter(|i| i.kind == "VRAM_DESC") {
        let desc = VramDesc::read(source, item.payload_offset)?;
        if desc.id == id {
            let hemisphere = desc.width == 2 * desc.height || (square && desc.width == desc.height);
            return Ok(hemisphere.then(|| desc.decode(source, directory.texture_base)).transpose()?);
        }
    }
    Ok(None)
}

/// The single-map sky program also uses hemisphere UVs with a square
/// texture. Pass 0 multiplies the sample by g_fSkyStrength (FP 54)
/// and the RGB g_fIntensityInGame (59). The extra sun term is separate.
pub(crate) fn sky_environment(
    meshes: &[Mesh], source: &dyn AssetReader, directory: &Directory,
    lighting: Option<crate::render_settings::LevelLighting>,
) -> Result<Option<crysirror_asset::pbr::HdrImage>> {
    let profile = lighting.and_then(|light| {
        let m = &meshes.first()?.groups.first()?.material;
        m.parameter("g_fSunIntensity")?;
        let strength = m.parameter("g_fSkyStrength")?[0];
        (m.samplers.len() == 1).then_some((light, strength))
    });
    let Some(image) = read_sky_texture(meshes, source, directory, profile.is_some())? else {
        return Ok(None);
    };
    let (u_offset, scale) = profile.map_or((0., 1.), |(l, s)| (l.sky_rotation_degrees / 360., s));
    let mut hdr = crysirror_asset::sky::ImageSky {
        width: image.width, height: image.height, rgba: &image.rgba,
        u_offset, zenith_span: std::f32::consts::FRAC_PI_2, scale,
    }.render(2048, 1024)?;
    if let Some((light, _)) = profile {
        for rgb in &mut hdr.rgb {
            for (c, gain) in rgb.iter_mut().zip(light.sky_radiance) {
                *c = (*c * gain).max(0.0001);
            }
        }
    }
    Ok(Some(hdr))
}

fn apply_layer_gain(rgba: &mut [u8], gain: [f32; 3]) {
    let srgb = crysirror_image::color::srgb8_transfer();
    let tables: [[u8; 256]; 3] = gain.map(|k| {
        std::array::from_fn(|i| srgb.encode(srgb.decode(i as u8) * k))
    });
    for px in rgba.chunks_exact_mut(4) {
        for i in 0..3 {
            px[i] = tables[i][px[i] as usize];
        }
    }
}

#[test]
fn layer_gain_is_linear_and_preserves_mask() {
    let mut px = [128, 128, 128, 39, 255, 0, 255, 0];
    apply_layer_gain(&mut px, [2., 1., 0.5]);
    assert_eq!(px, [176, 128, 92, 39, 255, 0, 188, 0]);
}

fn halve(s: &crysirror_image::ImageSurface) -> crysirror_image::ImageSurface {
    let (w, h) = ((s.width / 2).max(1), (s.height / 2).max(1));
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let mut sum = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((2 * x + dx).min(s.width - 1), (2 * y + dy).min(s.height - 1));
                    sum += u32::from(s.rgba[((sy * s.width + sx) * 4 + c) as usize]);
                }
                rgba[((y * w + x) * 4 + c) as usize] = ((sum + 2) / 4) as u8;
            }
        }
    }
    crysirror_image::ImageSurface { width: w, height: h, rgba }
}

#[cfg(test)]
mod eye_tests {
    use super::*;

    #[test]
    fn actor_lobes_require_a_skin_or_cloth_program() {
        let mut m = mesh::Material::default();
        m.parameters.push(("g_specularBrightness".into(), [0.25; 4]));
        m.parameters.push(("g_specularExponentMax".into(), [64.; 4]));
        assert!(actor_probe_surface(&m).is_none());
        m.parameters.push(("g_cCheapSss".into(), [0.25, 0.1, 0.05, 0.]));
        let effect = actor_probe_surface(&m).unwrap();
        effect.validate().unwrap();
        let (kind, p) = effect.uniforms();
        assert_eq!(kind, 26.);
        assert_eq!(p[0], [0.25, 0.1, 0.05, 0.]);
        assert_eq!(p[2], [0.25, 64., 64., 0.]);
        assert_eq!(p[3], [0., 1., 1., 0.]);
        m.parameters[0].1[0] = f32::NAN;
        assert!(actor_probe_surface(&m).unwrap().validate().is_err());
    }

    #[test]
    fn eye_program_requires_a_complete_parameter_family() {
        let mut m = mesh::Material::default();
        for (key, value) in [
            ("g_pupilSize", 0.27),
            ("g_colorBrightness1", 0.8),
            ("g_specularEnvironmentStrength", 2.),
            ("g_specularBrightness", 5.),
            ("g_fSpecularScale_fSpecularExponentMax_fMetalness", 1.),
        ] {
            m.parameters.push((key.to_owned(), [value; 4]));
        }
        assert!(eye_effect(&m).is_none());
        m.parameters.push(("g_specularExponentMax".into(), [800.; 4]));
        assert!(matches!(eye_effect(&m), Some(crysirror_scene::effect::ShaderEffect::AuthoredEyeReflection {
            pupil_size: 0.27, highlight_scale: 5., highlight_exponent: 800., ..
        })));
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    use glam::{Mat4, Quat, Vec3};

    #[test]
    fn wide_rig_preserves_native_joint_order_and_fragment_binding() {
        let skeleton = crate::skeleton::Skeleton {
            animation_bank: 0,
            hash: 7,
            names: (0..300).map(|i| format!("joint{i}")).collect(),
            parents: (0..300).map(|i| (i != 0).then_some(0)).collect(),
            animated: 300,
            inverse_bind: (0..300).map(|i| Mat4::from_translation(Vec3::X * i as f32).to_cols_array()).collect(),
            rest: vec![(Vec3::ZERO, Quat::IDENTITY, Vec3::ONE); 300],
            rig: None,
        };
        let rig = Rig { skeleton: &skeleton, clips: &[] };
        let library = animation_library(&rig);
        assert_eq!(library.skins.iter().map(|s| s.joints.len()).collect::<Vec<_>>(), [256, 44]);
        assert_eq!(library.skins[1].joints[43], 299);
        assert_eq!(library.skins[1].inverse_bind[43], skeleton.inverse_bind[299]);

        let mut primitive = Primitive {
            joints: vec![[299, 1, 0, 0], [1, 299, 77, 99]],
            weights: vec![[0.75, 0.25, 0., 0.], [0.8, 0.2, 0., 0.]],
            ..Default::default()
        };
        let palette = compact_palette(&mut primitive).unwrap();
        assert_eq!(palette, [299, 1]);
        assert_eq!(primitive.joints, [[0, 1, 0, 0], [1, 0, 0, 0]]);
        let mut doc = Document::default();
        let mut geometry = Node::named("mesh".to_string());
        geometry.mesh = Some(0);
        doc.nodes.push(geometry);
        add_rig(&mut doc, &rig, &[0], None, &HashMap::from([(0, palette)]));
        let skin = &doc.skins[doc.nodes[0].skin.unwrap()];
        assert_eq!(doc.nodes[skin.joints[0]].name, "joint299");
        assert_eq!(skin.inverse_bind[0], skeleton.inverse_bind[299]);
    }
}


/// Convert a static package to the opposite handedness without mirroring
/// texture coordinates, reversing front faces or changing tangent space.
pub(crate) fn reflect_static_x(doc: &mut Document) {
    for (_, primitives) in &mut doc.meshes {
        for p in primitives {
            for v in p.positions.iter_mut().chain(&mut p.normals) { v[0] *= -1.; }
            for t in &mut p.tangents {
                t[0] *= -1.;
                t[3] *= -1.;
            }
            for tri in p.indices.chunks_exact_mut(3) { tri.swap(1, 2); }
        }
    }
    for n in &mut doc.nodes {
        n.translation[0] *= -1.;
        n.rotation[1] *= -1.;
        n.rotation[2] *= -1.;
    }
}
