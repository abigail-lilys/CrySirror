// SPDX-License-Identifier: MPL-2.0
//! `JOINT_HIERARCHY` skeletons.
//!
//! The item payload is `{8, joint count, JH block, flip data, names, …}`;
//! names are `{StringId, string pointer}` pairs. The JH block (ICE joint
//! hierarchy, magic `0x4a480109` or `0x4a48010a`) holds its hierarchy hash at +4 (clips
//! name the hash they animate), the joint count (`u16` +0xc), the animated
//! joint count (`u16` +0x10) and block-relative offsets: +0x28 per-joint
//! records `{flags, parent, first child, next sibling}`, +0x2c the default
//! local pose of the animated joints (48 bytes: scale, quaternion x y z w,
//! translation; the animated joints come first) and +0x44 one 3 × 4
//! row-major inverse bind matrix per joint (`x' = R·x + t`, metres). On
//! `npc-normal-base` and the player rig in `actor27.psarc/proto.pak` these
//! give a human skeleton rooted at the feet (ankles 0.12 m, pelvis 1.06 m).
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};
use glam::{Affine3A, Mat4, Quat, Vec3};

pub(crate) const UC1_MAGIC: u32 = 0x4a48_0109;
pub const MAGIC: u32 = 0x4a48_010a;

#[derive(Clone, Debug)]
pub struct Skeleton {
    /// JOINT_HIERARCHY item +0x3c (payload +0x1c): original animation lookup bank.
    /// Separate from the ICE hierarchy hash; a matching joint layout alone
    /// does not make a controller clip available to this actor.
    pub animation_bank: u32,
    pub hash: u32,
    pub names: Vec<String>,
    /// Parent joint, `None` for roots (not necessarily a lower index).
    pub parents: Vec<Option<usize>>,
    /// Joints `0..animated` carry clip channels.
    pub animated: usize,
    /// glTF column-major inverse bind matrices.
    pub inverse_bind: Vec<[f32; 16]>,
    /// Animation-default local transforms (translation, rotation, scale).
    pub rest: Vec<(Vec3, Quat, Vec3)>,
    /// ICE joint-hierarchy programs (JH 1.10) on joint indices.
    pub rig: Option<std::sync::Arc<crysirror_asset::rig::JointRig>>,
}

/// Original UC1 scalar channel registration, independent of the joint
/// hierarchy's names. Keep data classes and target ids distinct:
/// the same rig can carry facial shapes AND material-normal controls.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Uc1ScalarChannel {
    pub name: String,
    pub target_kind: u32,
    pub target_key: u32,
    pub target_slot: u32,
    pub scale: f32,
}

pub(crate) fn uc1_scalar_channels(p: &Loaded) -> Result<Vec<Uc1ScalarChannel>> {
    let item = p.directory.items.iter().find(|item| item.kind == "JOINT_HIERARCHY")
        .context("UC1 scalar channel skeleton")?;
    let at = item.payload_offset as usize;
    let hierarchy = p.ptr(at + 8)?;
    ensure!(p.u32(hierarchy)? == UC1_MAGIC, "UC1 scalar channel layout");
    let count = usize::from(p.u16(hierarchy + 0x12)?);
    if count == 0 { return Ok(Vec::new()); }
    ensure!(count <= 256 && p.u32(at + 0x20)? as usize == count, "UC1 scalar binding count");
    let table = p.ptr(at + 0x24)?;
    (0..count).map(|index| {
        let record = table + 20 * index;
        let name = cstr(p, p.ptr(record)?);
        let scale = p.f32(record + 0x10)?;
        ensure!(!name.is_empty() && scale.is_finite(), "UC1 scalar binding");
        Ok(Uc1ScalarChannel {
            name,
            target_kind: p.u32(record + 4)?,
            target_key: p.u32(record + 8)?,
            target_slot: p.u32(record + 0xc)?,
            scale,
        })
    }).collect()
}

/// Original authored SKELETON_FLIPDATA program of the installed
/// UC1 hero. Raw command words are retained, not translated by the
/// legacy name-based mirroring heuristic. This proves the input
/// ownership and partition only, pending the original lane evaluator.
#[derive(Clone,Debug,PartialEq,Eq)]
#[allow(dead_code)]
pub(crate) struct Uc1HeroFlipSource {
    pub(crate) hierarchy:u32,
    pub(crate) pairs:Vec<([u16;2],u32,u32)>,
    pub(crate) centered:Vec<(u16,u32)>,
}

#[allow(dead_code)]
pub(crate) fn uc1_hero_flip_source(p:&Loaded)->Result<Uc1HeroFlipSource> {
    let mut hierarchy=p.directory.items.iter().filter(|item|item.kind=="JOINT_HIERARCHY");
    let header=hierarchy.next().context("original UC1 flip program hierarchy")?.payload_offset as usize;
    let mut layouts=p.directory.items.iter().filter(|item|item.kind=="SKELETON_FLIPDATA");
    let at=layouts.next().context("original UC1 flip program")?.payload_offset as usize;
    let jh=p.ptr(header+8)?;
    let hash=p.u32(jh+4)?;
    let animated=p.u16(jh+16)?;
    ensure!(hierarchy.next().is_none() && layouts.next().is_none()
        && p.ptr(header+12)?==at && p.u32(jh)?==UC1_MAGIC
        && hash==0x5d77_0f66 && animated==116,"unqualified UC1 hero flip owner");
    let legacy=p.ptr(at)?;
    let pairs=usize::try_from(p.u32(at+4)?)?;
    let limit=p.ptr(at+8)?;
    let partner=p.ptr(at+20)?;
    let commands=p.ptr(at+24)?;
    let centered=p.ptr(at+32)?;
    let center_commands=p.ptr(at+36)?;
    let singles=usize::try_from(p.u32(at+28)?)?;
    ensure!(pairs==36 && p.u32(at+16)?==36 && singles==12
        && p.u32(limit)?==83,"unexpected original UC1 flip operand census");
    let mut found=[false;84];
    let mut admit=|index:u16|->Result<()>{
        let slot=found.get_mut(usize::from(index)).context("original flip joint outside covered body prefix")?;
        ensure!(!*slot,"duplicated original flip joint");
        *slot=true;
        Ok(())
    };
    let mut paired=Vec::with_capacity(pairs);
    for i in 0..pairs {
        let a=p.u16(legacy+i*8)?;
        let b=p.u16(legacy+i*8+2)?;
        ensure!((a,b)==(p.u16(partner+i*4)?,p.u16(partner+i*4+2)?),
            "original paired flip layouts disagree");
        admit(a)?;
        admit(b)?;
        paired.push(([a,b],p.u32(legacy+i*8+4)?,p.u32(commands+i*4)?));
    }
    let mut single=Vec::with_capacity(singles);
    for i in 0..singles {
        let joint=p.u16(centered+i*2)?;
        admit(joint)?;
        single.push((joint,p.u32(center_commands+i*4)?));
    }
    ensure!(found.into_iter().all(|x|x),"original flip body partition incomplete");
    Ok(Uc1HeroFlipSource{hierarchy:hash,pairs:paired,centered:single})
}

/// The skeleton of a `JOINT_HIERARCHY` payload.
pub fn read(p: &Loaded, payload: usize) -> Result<Skeleton> {
    let jh = p.ptr(payload + 8)?;
    ensure!(matches!(p.u32(jh)?, UC1_MAGIC | MAGIC), "ND joint hierarchy magic");
    let hash = p.u32(jh + 4)?;
    let count = usize::from(p.u16(jh + 0xc)?);
    let animated = usize::from(p.u16(jh + 0x10)?);
    ensure!(count > 0 && count <= 1024 && animated <= count, "ND joint counts");
    let (records, inverse) = (jh + p.u32(jh + 0x28)? as usize, jh + p.u32(jh + 0x44)? as usize);
    let names_at = p.ptr(payload + 0x10)?;
    let mut names = Vec::with_capacity(count);
    let mut parents = Vec::with_capacity(count);
    let mut world = Vec::with_capacity(count);
    let mut inverse_bind = Vec::with_capacity(count);
    for j in 0..count {
        names.push(p.ptr(names_at + 8 * j + 4).ok().map(|a| cstr(p, a)).unwrap_or_else(|| format!("joint{j}")));
        let parent = p.u32(records + 16 * j + 4)? as i32;
        ensure!(parent < count as i32, "ND joint parent");
        parents.push((parent >= 0).then_some(parent as usize));
        let m: [f32; 12] = std::array::from_fn(|k| p.f32(inverse + 48 * j + 4 * k).unwrap_or(f32::NAN));
        ensure!(m.iter().all(|v| v.is_finite()), "ND inverse bind matrix");
        // Row-major 3 × 4 (`x' = R·x + t`) → column-major 4 × 4.
        let ib = [m[0], m[4], m[8], 0., m[1], m[5], m[9], 0., m[2], m[6], m[10], 0., m[3], m[7], m[11], 1.];
        inverse_bind.push(ib);
        let inv = Affine3A::from_mat3_translation(glam::Mat3::from_cols_array(&[m[0], m[4], m[8], m[1], m[5], m[9], m[2], m[6], m[10]]), Vec3::new(m[3], m[7], m[11]));
        world.push(inv.inverse());
    }
    let mut rest: Vec<_> = (0..count)
        .map(|j| {
            let local = match parents[j] {
                Some(pj) => world[pj].inverse() * world[j],
                None => world[j],
            };
            let (s, r, t) = Mat4::from(local).to_scale_rotation_translation();
            (t, r.normalize(), s)
        })
        .collect();
    // Inverse bind matrices locate the skin in model space. The ICE local
    // default poses initialize animation channels which a clip does not write.
    let defaults = p.u32(jh + 0x2c)? as usize;
    if defaults != 0 {
        for (j, local) in rest.iter_mut().take(animated).enumerate() {
            let at = jh + defaults + 48 * j;
            let vec3 = |offset| -> Result<Vec3> {
                Ok(Vec3::new(p.f32(offset)?, p.f32(offset + 4)?, p.f32(offset + 8)?))
            };
            let scale = vec3(at)?;
            let rotation = Quat::from_xyzw(p.f32(at + 16)?, p.f32(at + 20)?, p.f32(at + 24)?, p.f32(at + 28)?);
            let translation = vec3(at + 32)?;
            ensure!(scale.is_finite() && translation.is_finite() && rotation.is_finite() && rotation.length_squared() > 1e-8, "invalid ND joint default transform");
            *local = (translation, rotation.normalize(), scale);
        }
    }
    let rig = {
        let size = p.u32(jh + 8)? as usize;
        let block = p.data.get(jh..jh + size).context("ND joint hierarchy block")?;
        crate::joint_rig::from_hierarchy(block).context("ND joint hierarchy programs")?.map(std::sync::Arc::new)
    };
    let mut skeleton = Skeleton { animation_bank: p.u32(payload+0x1c)?, hash, names, parents, animated, inverse_bind, rest, rig };
    skeleton.bind_constraint_roots(p, jh, &world)?;
    for j in 0..count {
        let mut at = j;
        let mut steps = 0;
        while let Some(parent) = skeleton.parents[at] {
            at = parent;
            steps += 1;
            ensure!(steps <= count, "ND joint hierarchy cycle");
        }
    }
    Ok(skeleton)
}

impl Skeleton {
    /// A full-weight parent-position and rotation constraint on the same
    /// root and source can be represented by a fixed relative transform.
    /// ICE CmdConstraintParentPos and CmdConstraintRot reference different
    /// buffers: world matrices have a leading identity, local SQT does not.
    fn bind_constraint_roots(&mut self, p: &Loaded, jh: usize, world: &[Affine3A]) -> Result<()> {
        let count = self.parents.len();
        let programs = usize::from(p.u16(jh + 0x16)? >> 8);
        let table = jh + p.u32(jh + 0x4c)? as usize;
        for i in 0..programs {
            let size = p.u32(table + i * 8)? as usize;
            let program = jh + p.u32(table + i * 8 + 4)? as usize;
            let bytes = p.data.get(program..program + size).context("ND joint command program")?;
            let word = |at: usize| -> Result<usize> {
                let b = bytes.get(at..at + 2).context("ND constraint argument")?;
                Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
            };
            let mut positions = vec![None; count];
            let mut rotations = vec![None; count];
            let mut pos = 0;
            while pos + 2 <= size {
                let command = word(pos)?;
                if command == 0 { break; }
                // JH 1.9 has fixed arities. The two matrix-list passes
                // (0x33, 0x34) encode the same destinations as 1.10.
                let argc = if p.u32(jh)? == UC1_MAGIC {
                    match command {
                        0x01 | 0x02 => 4,
                        0x27..=0x29 | 0x2d | 0x31 | 0x33 | 0x34 => 3,
                        _ => anyhow::bail!("unknown JH 1.9 constraint {command:#x}"),
                    }
                } else { command >> 8 };
                let op = command & 0xff;
                let end = pos + 2 * (argc + 1);
                ensure!(end <= size, "ND joint command length");
                if matches!(op, 51 | 52) && argc == 3 && word(pos + 4)? == 12 {
                    let records = word(pos + 6)?;
                    for k in 0..word(pos + 2)? {
                        if op == 51 {
                            let row = records + k * 4;
                            let (matrix, dest) = (word(row)?, word(row + 2)?);
                            if dest % 48 == 33 && matrix >= 64 && matrix % 64 == 0 && matrix / 64 <= count && dest / 48 < count {
                                positions[dest / 48] = Some(matrix / 64 - 1);
                            }
                        } else {
                            let row = records + k * 8;
                            let (parent, local, dest) = (word(row)?, word(row + 4)?, word(row + 6)?);
                            let source = local / 48;
                            if dest % 48 == 17 && dest / 48 < count && local % 48 == 16 && source < count &&
                                word(row + 2)? == 0 && parent == self.parents[source].map_or(0, |j| (j + 1) * 64) {
                                rotations[dest / 48] = Some(source);
                            }
                        }
                    }
                }
                pos = end;
            }
            for (j, source) in positions.into_iter().enumerate() {
                let Some(source) = source else { continue };
                if self.parents[j].is_some() || rotations[j] != Some(source) || source == j { continue; }
                let local = world[source].inverse() * world[j];
                let (s, r, t) = Mat4::from(local).to_scale_rotation_translation();
                self.parents[j] = Some(source);
                self.rest[j] = (t, r.normalize(), s);
            }
        }
        Ok(())
    }

    /// Joints ordered so that every parent precedes its children.
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.parents.len());
        let mut done = vec![false; self.parents.len()];
        fn visit(j: usize, parents: &[Option<usize>], done: &mut [bool], out: &mut Vec<usize>) {
            if done[j] {
                return;
            }
            if let Some(p) = parents[j] {
                visit(p, parents, done, out);
            }
            done[j] = true;
            out.push(j);
        }
        for j in 0..self.parents.len() {
            visit(j, &self.parents, &mut done, &mut out);
        }
        out
    }
}

fn cstr(p: &Loaded, at: usize) -> String {
    let bytes = p.data.get(at..).unwrap_or_default();
    let end = bytes.iter().take(256).position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// The first `JOINT_HIERARCHY` of a relocated package.
pub fn of_package(p: &Loaded) -> Result<Option<Skeleton>> {
    match p.directory.items.iter().find(|i| i.kind == "JOINT_HIERARCHY") {
        Some(item) => read(p, item.payload_offset as usize).map(Some).context("ND joint hierarchy"),
        None => Ok(None),
    }
}
