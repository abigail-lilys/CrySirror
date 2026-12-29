// SPDX-License-Identifier: MPL-2.0
//! `ANIM` clips: ICE "CD" clip data (1.6 and 1.7).
//! In 1.6 the sample count is at +0xa, the descriptors are indirect,
//! the sample rate is at +0x20 and command arities are implicit. The
//! following header offsets describe 1.7 (magic `0x43440107`).
//!
//! The `ANIM` item holds the clip pointer at +8 and the skeleton's
//! hierarchy hash in the clip at +4. Clip header words: total size +8,
//! frame count (`u16` +0xe), frames per second (`f32` +0x1c), program block
//! and frame-data offsets in each 16-byte group descriptor (table +0x30,
//! count +0x0c). The joint and float validity blocks precede a command program whose opcodes are the
//! EBOOT's animation command table (`sub_2D7058` names them): each command
//! is `u8 argument count, u8 opcode, u16 arguments…`, and data offsets are
//! relative to the program (after the validity blocks). Commands write a joint-parameter buffer of 48
//! bytes per animated joint (scale +0, quaternion +0x10, translation
//! +0x20); outputs past the animated joints go to a scratch slot.
//!
//! Decoded here:
//! - constant channels (`Const3VecF16`: `u16` output list padded to 16
//!   bytes, then three halves per item; `Const3VecUncompressed`: three
//!   floats; `ConstQuatUncompressed`: four floats; `ConstQuat48SmallestThree`:
//!   48 bits `[a:16][b:15][c:15][index:2]`, components
//!   `(q / 2ⁿ⁻¹ − 1) / √2` stored as x y z with the reconstructed
//!   largest in w, then swapped with the `index` slot — all 5,565 sampled
//!   quaternions are valid with the reconstructed component largest, and
//!   where the index is not 3, 1,719 of 2,072 match the skeleton's default
//!   pose against 193 for inserting at the index);
//! - uniform keys (`CopyUniformDataToKeyCache`: a byte per item giving its
//!   bit size; frame records of `stride` bytes hold the items MSB first;
//!   key-cache slots are 32 bytes): `Dec3VecFloat16` items are three
//!   halves, `DecompressQuatSmallestThree` items use 4-byte descriptors
//!   `{bits a, bits b, a + b, bits c}` plus two index bits, components
//!   `(q − 2ⁿ⁻¹) / 2ⁿ⁻¹ / √2`, the largest stored in w and swapped with the
//!   index slot (smooth on every 30 fps clip sampled);
//! - `KeyCacheUniformLerp`/`Slerp` output lists (one `u16` offset per
//!   item, from the command's key-cache slot).
//!
//! - `Dec3VecRange` items: per-component widths from a `[a, b, a + b, c]`
//!   table after the 16-byte records, `minimum + q · step` (see
//!   [`range_record`]), plus the predictor the width flags select.
//!
//! - `PostDecompressQuatLog`/`LogPca`: the range vectors are half-angle
//!   logarithms turned into `e = (s(t)·v, c(t))`, `t = v·v`, with the
//!   decoder's cubic sine and cosine series, then `q = q0 ⊗ e` (Log) or
//!   `q = P ⊗ e ⊗ Q` (LogPca) with per-item quaternions from the
//!   parameter block (see [`log_params`]).
//!
//! The op handlers live in the `CalcInfluences` SPU job (loaded at LS
//! 0x4000; 62-entry handler table at listing 0xA850, op 27 at 0x30C0, op
//! 29 at 0x6C80, op 30 at 0x6E90); the formulas were checked by running
//! those handlers on controlled keys.
//!
//! Not decoded: the non-uniform key caches; those joints keep the rest
//! pose.
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};

const UC1_MAGIC: u32 = 0x4344_0106;
pub const MAGIC: u32 = 0x4344_0107;
const SLOT: usize = 32;

/// One joint's local channels per frame; `None` where the clip leaves the
/// channel to the rest pose.
#[derive(Clone, Debug, Default)]
pub struct JointTrack {
    pub translation: Option<Vec<Vec3>>,
    pub rotation: Option<Vec<Quat>>,
    pub scale: Option<Vec<Vec3>>,
}

#[derive(Clone, Debug)]
pub struct Clip {
    /// ANIM +4 bit 0, retained on mirrored clips too.
    pub looping: bool,
    /// ANIM +4 bit 1, the native additive flag (PPU 0x2ea370).
    pub additive: bool,
    pub name: String,
    pub hierarchy: u32,
    pub frames: usize,
    pub fps: f32,
    pub phase_per_frame: f32,
    /// Per animated joint.
    pub joints: Vec<JointTrack>,
    /// UC1 CD 1.6 scalar channels, indexed separately from the joints.
    /// The original JH binding table distinguishes blend shapes from
    /// shader parameters. No unverified host consumer is implied.
    pub scalars: Vec<Option<Vec<f32>>>,
    /// Horizontal root-motion speed (metres per second) of the `align`
    /// channel, 0 without one.
    pub root_speed: f32,
    /// Per-frame `align` (the character root) and `apReference` (the
    /// action-pack reference) transforms in clip space: translation,
    /// rotation. Empty without the channel.
    pub align: Vec<(Vec3, Quat)>,
    pub ap_reference: Vec<(Vec3, Quat)>,
    /// Paired lAnkle/rAnkle translations in actor space, in native key order.
    pub ankles: std::sync::Arc<[[Vec3; 2]]>,
    pub phase_frames: usize,
    /// Commands whose channels were skipped or decoded with an inferred rule.
    pub unsupported: Vec<&'static str>,
}

enum Value {
    Vec(Vec3),
    Quat(Quat),
}

/// IEEE half to single precision.
pub(crate) fn half(h: u16) -> f32 {
    let (sign, exp, man) = (u32::from(h >> 15), u32::from(h >> 10) & 0x1f, u32::from(h) & 0x3ff);
    let bits = match (exp, man) {
        (0, 0) => sign << 31,
        (0, _) => return if sign == 1 { -1. } else { 1. } * man as f32 * 2f32.powi(-24),
        (0x1f, _) => sign << 31 | 0xff << 23 | man << 13,
        _ => sign << 31 | (exp + 112) << 23 | man << 13,
    };
    f32::from_bits(bits)
}

fn s3_key(v: u64, a: u32, b: u32, c: u32) -> Quat {
    let field = |shift: u32, w: u32| -> f32 {
        if w == 0 {
            return 0.;
        }
        let q = ((v >> shift) & ((1u64 << w) - 1)) as f32;
        let half = (1u64 << (w - 1)) as f32;
        (q - half) / half * std::f32::consts::FRAC_1_SQRT_2
    };
    let x = [field(2 + c + b, a), field(2 + c, b), field(2, c)];
    let big = (1. - x.iter().map(|c| c * c).sum::<f32>()).max(0.).sqrt();
    let mut q = [x[0], x[1], x[2], big];
    let idx = (v & 3) as usize;
    if idx < 3 {
        q.swap(idx, 3);
    }
    Quat::from_array(q).normalize()
}

/// The decoder's `exp` of a half-angle log `v`: cubic series in `t = v·v`
/// for `cos|v|` and `sin|v| / |v|` (constants at `CalcInfluences` listing
/// 0xA7F0 and 0xA800). It is not renormalised.
fn quat_exp(v: Vec3) -> Quat {
    let t = v.length_squared();
    let c = 1. + t * (-0.5 + t * (0.041_523_72 + t * -0.001_271_407_7));
    let s = 1. + t * (-0.166_666_67 + t * (0.008_317_291 + t * -0.000_185_261_76));
    Quat::from_xyzw(v.x * s, v.y * s, v.z * s, c)
}

/// Per-item quaternions of a `PostDecompressQuatLog` (`pca` false: `q0`)
/// or `LogPca` (`(P, Q)`) parameter block, as `s16 / 32768`. Log blocks
/// are 16 bytes per item pair with interleaved halfwords
/// `[x0 x1 y0 y1 z0 z1 w0 w1]`; LogPca blocks are 16 bytes per item,
/// `[Px Qx Py Qy Pz Qz Pw Qw]`.
fn log_params(data: &[u8], at: usize, count: usize, pca: bool) -> Result<Vec<(Quat, Quat)>> {
    let h = |o: usize| -> Result<f32> { Ok(f32::from(i16::from_be_bytes(data.get(o..o + 2).context("ND log parameters")?.try_into()?)) / 32768.) };
    (0..count)
        .map(|i| {
            if pca {
                let b = at + 16 * i;
                let c = |k: usize| h(b + 4 * k);
                let d = |k: usize| h(b + 4 * k + 2);
                Ok((Quat::from_xyzw(c(0)?, c(1)?, c(2)?, c(3)?), Quat::from_xyzw(d(0)?, d(1)?, d(2)?, d(3)?)))
            } else {
                let b = at + 16 * (i / 2) + 2 * (i % 2);
                Ok((Quat::from_xyzw(h(b)?, h(b + 4)?, h(b + 8)?, h(b + 12)?), Quat::IDENTITY))
            }
        })
        .collect()
}

/// CalcInfluences command 27 (0x30c0): each half of the big-endian
/// range record holds x:22, y:21, z:21. Steps store float bits starting
/// at bit 30 (no sign); minima start at bit 31 (signed). The discarded
/// mantissa bits are zero in the expanded values.
fn range_record(record: u128) -> ([f32; 3], [f32; 3]) {
    let expand = |packed: u64, top_bits: u32| {
        let x = (packed >> 42) as u32;
        let y = ((packed >> 21) & 0x1f_ffff) as u32;
        let z = (packed & 0x1f_ffff) as u32;
        [
            f32::from_bits(x << (top_bits - 22)),
            f32::from_bits(y << (top_bits - 21)),
            f32::from_bits(z << (top_bits - 21)),
        ]
    };
    (expand((record >> 64) as u64, 31), expand(record as u64, 32))
}

/// Bit zero of the ANIM flags is copied to the playing state's looping
/// bit by `sub_2DCB18` and checked by the original seam validator.
pub(crate) fn looping(p: &Loaded, payload: usize) -> Result<bool> {
    Ok(p.u32(payload + 4)? & 1 != 0)
}

/// sub_2EAD8C multiplies the authored final sample index by its seconds
/// per frame; a closing duplicate key does not extend the period.
pub(crate) fn duration(p: &Loaded, payload: usize) -> Result<f32> {
    let data = p.ptr(payload + 8)?;
    let seconds = if p.u32(data)? == UC1_MAGIC {
        f32::from(p.u16(data + 10)?.saturating_sub(1)) * p.f32(data + 0x24)?
    } else {
        p.f32(data + 0x28)? * p.f32(data + 0x2c)?
    };
    ensure!(seconds.is_finite() && seconds >= 0., "invalid ND animation duration");
    Ok(seconds)
}

/// The `JOINT_HIERARCHY` hash an `ANIM` payload's clip animates.
pub fn hierarchy(p: &Loaded, payload: usize) -> Result<u32> {
    let cd = p.ptr(payload + 8)?;
    ensure!(matches!(p.u32(cd)?, MAGIC | UC1_MAGIC), "ND clip magic");
    p.u32(cd + 4)
}

/// Native actor animation lookup: 2D3C88 → 2EAC18 applies the actor's
/// logical aliases, then 2E95C8 filters registered entries by bank, requires
/// ANIM item +0x34 (payload +0x14) to match that bank, and compares the
/// compiled clip's +4 hierarchy to the receiver skeleton. This check applies
/// to controller actions, not directed cinematics with explicit retargeting.
pub fn controller_clip_binds(p: &Loaded, payload: usize, receiver: &crate::skeleton::Skeleton) -> Result<bool> {
    Ok(p.u32(payload+0x14)? == receiver.animation_bank && hierarchy(p, payload)? == receiver.hash)
}

/// A UC3 streamed clip: the CD block is only its 0x30-byte header; the
/// frame data is in `animstream4.psarc`.
pub fn streamed(p: &Loaded, payload: usize) -> bool {
    p.ptr(payload + 8).ok().filter(|cd| p.u32(*cd).ok() == Some(MAGIC)).and_then(|cd| p.u32(cd + 8).ok()) == Some(0x30)
}

/// Decode the clip of an `ANIM` payload for a skeleton with `animated`
/// animated joints.
pub fn decode(p: &Loaded, payload: usize, name: &str, animated: usize) -> Result<Clip> {
    let cd = p.ptr(payload + 8)?;
    let magic = p.u32(cd)?;
    ensure!(matches!(magic, MAGIC | UC1_MAGIC), "ND clip magic");
    let legacy = magic == UC1_MAGIC;
    // CD 1.6 has no clip-size field: +8 stores flags and sample count.
    // Its static programs and DMA sample segments each declare their extent.
    let size = if legacy {
        let bytes = p.data.get(cd..).context("ND clip outside package")?;
        let groups = legacy_joint_groups(bytes)?;
        groups.iter().map(|group| group.program_end.max(group.frame_end))
            .max().context("empty CD 1.6 clip")?
    } else { p.u32(cd + 8)? as usize };
    let data = p.data.get(cd..cd + size).context("ND clip outside package")?;
    let u16_at = |at: usize| -> Result<u16> { Ok(u16::from_be_bytes(data.get(at..at + 2).context("ND clip read")?.try_into()?)) };
    let u32_at = |at: usize| -> Result<u32> { Ok(u32::from_be_bytes(data.get(at..at + 4).context("ND clip read")?.try_into()?)) };
    let frames = usize::from(u16_at(if legacy { 0xa } else { 0xe })?).max(1);
    ensure!(frames <= 1 << 14, "ND clip frame count");
    let fps = f32::from_bits(u32_at(if legacy { 0x20 } else { 0x1c })?);
    let (joints, scalars, unsupported) = decode_joint_groups(data, animated, frames)?;
    let align = raw_channel(p, payload, crate::dc::sid("align")).unwrap_or_default();
    let ap_reference = raw_channel(p, payload, crate::dc::sid("apReference")).unwrap_or_default();
    let ankles = match (raw_channel(p, payload, crate::dc::sid("lAnkle")), raw_channel(p, payload, crate::dc::sid("rAnkle"))) {
        (Some(l), Some(r)) if l.len() == r.len() && l.len() < 500 =>
            l.iter().zip(r).map(|(l, r)| [l.0, r.0]).collect(),
        _ => std::sync::Arc::default(),
    };
    let root_speed = match (align.first(), align.last()) {
        (Some(a), Some(b)) if align.len() > 1 => {
            let d = b.0 - a.0;
            (d.x * d.x + d.z * d.z).sqrt() / ((align.len() - 1) as f32 / fps.max(1.))
        }
        _ => 0.,
    };
    // UC1 stores the delta bit in the CD header, e.g. idle-base
    // (1) and idle (3) both have the same ANIM flags (1).
    let additive = if legacy { u16_at(8)? & 2 != 0 } else { p.u32(payload + 4)? & 2 != 0 };
    Ok(Clip { looping: looping(p, payload)?, additive, name: name.to_owned(), hierarchy: u32_at(4)?, frames, fps, phase_per_frame: if legacy { if frames == 1 { 0. } else { f32::from_bits(u32_at(0x28)?) } } else { f32::from_bits(u32_at(0x24)?) }, joints, scalars, root_speed, align, ap_reference, ankles, phase_frames: if legacy { frames - 1 } else { usize::from(u16_at(0x22)?) }, unsupported })
}

struct LegacyJointGroup {
    program: usize,
    program_end: usize,
    frame: usize,
    frame_end: usize,
    joints: usize,
    scalars: usize,
}

/// Original CD 1.6 keeps its static programs separate from the frame DMA
/// segments. In Elena's 68+62 joint outfit the second program writes joint
/// 0 relative to group 2, and reads its own 91-byte frame stride (group 1
/// reads 27). Additive clips can reserve a group with zero frame bytes.
fn legacy_joint_groups(data: &[u8]) -> Result<Vec<LegacyJointGroup>> {
    let short = |at: usize| -> Result<usize> {
        Ok(usize::from(u16::from_be_bytes(data.get(at..at + 2).context("CD 1.6 descriptor")?.try_into()?)))
    };
    let offset = |at: usize| -> Result<usize> {
        Ok(u32::from_be_bytes(data.get(at..at + 4).context("CD 1.6 descriptor")?.try_into()?) as usize)
    };
    let count = short(0xc)?;
    let segment_count = short(0xe)?;
    let descriptors = offset(0x18)?;
    let segments = offset(0x1c)?;
    let frames = short(0xa)?.max(1);
    ensure!(count > 0 && count <= 32 && count == segment_count,
        "unsupported CD 1.6 group layout");
    let table_end = segments + 8 * count;
    ensure!(descriptors >= 0x30 && descriptors + 16 * count <= segments && table_end <= data.len(),
        "CD 1.6 tables outside clip");
    let mut groups = Vec::with_capacity(count);
    let mut used_segments = vec![false; segment_count];
    for i in 0..count {
        let desc = descriptors + 16 * i;
        let block = offset(desc)?;
        let segment = short(desc + 4)?;
        ensure!(short(desc + 6)? == 1 && segment < segment_count && !used_segments[segment],
            "unsupported CD 1.6 segment grouping");
        used_segments[segment] = true;
        let stride = short(desc + 0xa)?;
        let joints = usize::from(data[desc + 14]);
        let floats = usize::from(data[desc + 15]);
        let program = block + 16 * (joints.div_ceil(128) + floats.div_ceil(128));
        // +8 counts the static program after—not including—the two
        // validity masks. The next descriptor's buffer can begin at this
        // exact boundary (e.g. Elena's first base-idle group).
        let program_end = program + short(desc + 8)?;
        let frame = offset(segments + 8 * segment)?;
        let frame_size = 16 * offset(segments + 8 * segment + 4)?;
        let frame_end = frame + frame_size;
        ensure!(joints > 0 && block >= table_end && program <= program_end
            && program_end <= frame && frame_end <= data.len() && stride * frames <= frame_size,
            "CD 1.6 group bounds");
        if program == program_end {
            // Stock groups with a zero validity mask may have only the
            // mask itself, no command bytes and no frame data.
            ensure!(stride == 0 && data[block..program_end].iter().all(|byte| *byte == 0),
                "CD 1.6 group has no program");
        }
        groups.push(LegacyJointGroup { program, program_end, frame, frame_end, joints, scalars: floats });
    }
    Ok(groups)
}

/// CD descriptors are *per work group*: the reference output buffer and
/// its write-discard slot start over in every descriptor. The player rig
/// has 111+93 joints; index 111 in the first group is padding, not the
/// left lip corner (real joint 111 belongs to the second group).
type DecodedTracks = (Vec<JointTrack>, Vec<Option<Vec<f32>>>, Vec<&'static str>);

fn decode_joint_groups(data: &[u8], animated: usize, frames: usize) -> Result<DecodedTracks> {
    if data.starts_with(&UC1_MAGIC.to_be_bytes()) {
        let mut joints = Vec::with_capacity(animated);
        let mut scalars = Vec::new();
        let mut unsupported = Vec::new();
        for group in legacy_joint_groups(data)? {
            if group.program == group.program_end {
                joints.resize_with(joints.len() + group.joints, JointTrack::default);
                scalars.resize_with(scalars.len() + group.scalars, || None);
                continue;
            }
            let (tracks, float_tracks, skipped) = decode_joint_program(
                &data[..group.program_end.max(group.frame_end)],
                group.joints, frames, group.program, group.frame, Some(group.program_end), group.scalars,
            )?;
            joints.extend(tracks);
            scalars.extend(float_tracks);
            unsupported.extend(skipped);
        }
        ensure!(joints.len() == animated, "CD 1.6 joint count mismatch");
        unsupported.sort_unstable();
        unsupported.dedup();
        return Ok((joints, scalars, unsupported));
    }
    let group_count = usize::from(u16::from_be_bytes(data.get(0x0c..0x0e).context("ND group count")?.try_into()?));
    let descriptors = data.get(0x30..0x30+16*group_count).context("ND group table")?;
    let mut joints = vec![JointTrack::default(); animated];
    let mut unsupported = Vec::new();
    let mut scalars = Vec::new();
    let mut first_joint = 0usize;
    for d in descriptors.chunks_exact(16) {
        let block = u32::from_be_bytes(d[0..4].try_into()?) as usize;
        let joint_count = usize::from(d[6]);
        let float_count = usize::from(d[7]);
        let first_frame = u32::from_be_bytes(d[8..12].try_into()?) as usize;
        // The SPU checks one 128-bit validity block per group of joints
        // and one per group of float channels. Program-relative addresses
        // start *after* both, not universally at block + 0x10.
        let base = block + 16*(joint_count.div_ceil(128) + float_count.div_ceil(128));
        if (joint_count > 0 && first_joint < animated) || float_count > 0 {
            let (group, float_tracks, skipped) =
                decode_joint_program(data, joint_count, frames, base, first_frame, None, float_count)?;
            if let Some(tail) = joints.get_mut(first_joint..) {
                for (dest, src) in tail.iter_mut().zip(group) { *dest = src; }
            }
            scalars.extend(float_tracks);
            unsupported.extend(skipped);
        }
        first_joint += joint_count;
    }
    unsupported.sort_unstable();
    unsupported.dedup();
    Ok((joints, scalars, unsupported))
}

fn decode_joint_program(data: &[u8], animated: usize, frames: usize, base: usize, first_frame: usize,
    program_end: Option<usize>, scalar_count: usize) -> Result<DecodedTracks>
{
    let size = data.len();
    let static_data = &data[..program_end.unwrap_or(size)];
    let u16_at = |at: usize| -> Result<u16> { Ok(u16::from_be_bytes(data.get(at..at + 2).context("ND clip read")?.try_into()?)) };
    let u32_at = |at: usize| -> Result<u32> { Ok(u32::from_be_bytes(data.get(at..at + 4).context("ND clip read")?.try_into()?)) };
    // Per frame, per joint-parameter offset: the value written.
    let mut joints = vec![JointTrack::default(); animated];
    let set_vec = |o: usize, f: usize, v: Vec3, joints: &mut Vec<JointTrack>| {
        let (j, slot) = (o / 48, o % 48);
        if j >= animated {
            return;
        }
        let track = match slot {
            0 => &mut joints[j].scale,
            0x20 => &mut joints[j].translation,
            _ => return,
        };
        track.get_or_insert_with(|| vec![v; frames])[f] = v;
    };
    let set_quat = |o: usize, f: usize, q: Quat, joints: &mut Vec<JointTrack>| {
        let j = o / 48;
        if j >= animated || o % 48 != 0x10 {
            return;
        }
        joints[j].rotation.get_or_insert_with(|| vec![q; frames])[f] = q;
    };
    let write = |o, f, v: &Value, joints: &mut Vec<JointTrack>| match v {
        Value::Vec(v) => set_vec(o, f, *v, joints),
        Value::Quat(q) => set_quat(o, f, *q, joints),
    };
    let mut keys: Vec<Vec<Option<Value>>> = Vec::new();
    let mut scalars = vec![None; scalar_count];
    let mut scalar_cache: Option<(usize, usize, usize, usize)> = None;
    let mut unsupported = Vec::new();
    let mut sizes: Vec<u8> = Vec::new();
    let list = |off: usize, n: usize| -> Result<Vec<usize>> {
        ensure!(base + off + 2 * n <= static_data.len(), "ND output list outside group");
        (0..n).map(|i| Ok(usize::from(u16_at(base + off + 2 * i)?))).collect()
    };
    let mut at = base;
    let legacy = data.starts_with(&UC1_MAGIC.to_be_bytes());
    let mut item_bits: Vec<Vec<u128>> = Vec::new();
    loop {
        ensure!(program_end.is_none_or(|end| at + 2 <= end), "CD 1.6 program missing end command");
        let (n, op) = (*data.get(at).context("ND clip program")? as usize, *data.get(at + 1).context("ND clip program")?);
        if n == 0 && op == 0 {
            break;
        }
        // CD 1.6 uses a full 16-bit opcode with an implicit argument
        // count. All offsets below still refer to the unmodified bytes.
        let n = if legacy {
            ensure!(n == 0, "invalid CD 1.6 opcode");
            let argc = match op {
                11 | 12 => 6,
                15..=17 | 26..=30 => 4,
                21..=25 => 3,
                _ => anyhow::bail!("unsupported CD 1.6 command {op}"),
            };
            ensure!(program_end.is_some_and(|end| at + 2 + argc * 2 <= end), "CD 1.6 command overrun");
            argc
        } else { n };
        let args: Vec<usize> = (0..n).map(|i| u16_at(at + 2 + 2 * i).map(usize::from)).collect::<Result<_>>()?;
        at += 2 + 2 * n;
        let count = args.first().copied().unwrap_or(0) & 0xfff;
        match op {
            // Const3VecUncompressed / Float16 / ConstQuatUncompressed / Quat48.
            21..=24 => {
                let outs = list(args[2], count)?;
                let values = base + args[2] + (2 * count).div_ceil(16) * 16;
                // Lists are padded to a multiple of 8 with a repeated
                // output whose values may lie past the clip: stop there.
                for (i, o) in outs.into_iter().enumerate() {
                    let width = [12, 6, 16, 6][usize::from(op - 21)];
                    if values + width * (i + 1) > static_data.len() {
                        ensure!(!legacy || o / 48 >= animated, "CD 1.6 constant outside group");
                        break;
                    }
                    let v = match op {
                        21 => Value::Vec(Vec3::new(f32::from_bits(u32_at(values + 12 * i)?), f32::from_bits(u32_at(values + 12 * i + 4)?), f32::from_bits(u32_at(values + 12 * i + 8)?))),
                        22 => Value::Vec(Vec3::new(half(u16_at(values + 6 * i)?), half(u16_at(values + 6 * i + 2)?), half(u16_at(values + 6 * i + 4)?))),
                        23 => Value::Quat(Quat::from_array(std::array::from_fn(|k| f32::from_bits(u32_at(values + 16 * i + 4 * k).unwrap_or(0)))).normalize()),
                        _ => {
                            let raw = (u64::from(u16_at(values + 6 * i)?) << 32) | (u64::from(u16_at(values + 6 * i + 2)?) << 16) | u64::from(u16_at(values + 6 * i + 4)?);
                            Value::Quat(s3_key(raw, 16, 15, 15))
                        }
                    };
                    for f in 0..frames { write(o, f, &v, &mut joints); }
                }
            }
            // CopyUniformDataToKeyCache(count, buffer, sizes, cache, byte offset in frame, stride).
            11 => {
                sizes = static_data.get(base + args[2]..base + args[2] + count).context("ND clip sizes")?.to_vec();
                let stride = *args.get(5).context("ND uniform stride")?;
                ensure!(stride > 0 && first_frame + stride * frames <= size + if legacy { 0 } else { 16 },
                    "ND clip frames");
                // A program can refill the key cache several times for the
                // same sample. Each group starts at its own byte offset in
                // the interleaved frame, after padding the previous bitpack.
                let group_start = args[4];
                let group_bytes = sizes.iter().map(|&n| usize::from(n)).sum::<usize>().div_ceil(8);
                ensure!(group_start + group_bytes <= stride, "ND uniform group exceeds frame stride");
                item_bits = (0..frames)
                    .map(|f| {
                        let start = first_frame + stride * f + group_start;
                        let rec = data.get(start..(start + group_bytes).min(size)).unwrap_or_default();
                        let mut pos = 0usize;
                        sizes
                            .iter()
                            .map(|&s| {
                                let mut v = 0u128;
                                for _ in 0..s {
                                    let bit = rec.get(pos >> 3).map_or(0, |b| (b >> (7 - (pos & 7))) & 1);
                                    v = v << 1 | u128::from(bit);
                                    pos += 1;
                                }
                                v
                            })
                            .collect()
                    })
                    .collect();
                keys = (0..frames).map(|_| (0..count).map(|_| None).collect()).collect();
            }
            // Dec3VecFloat16(count, buffer, ?, key slot).
            26 => {
                let first = args[3] / SLOT;
                for (f, k) in keys.iter_mut().enumerate() {
                    for i in 0..count {
                        let v = item_bits[f].get(first + i).copied().unwrap_or(0) as u64;
                        let h = |s: u32| half(((v >> s) & 0xffff) as u16);
                        if let Some(slot) = k.get_mut(first + i) {
                            *slot = Some(Value::Vec(Vec3::new(h(32), h(16), h(0))));
                        }
                    }
                }
            }
            // DecompressQuatSmallestThree(count, buffer, descriptors, key slot).
            28 => {
                let first = args[3] / SLOT;
                for i in 0..count {
                    let d = static_data.get(base + args[2] + 4 * i..base + args[2] + 4 * i + 4).context("ND quat descriptor")?;
                    let (a, b, c) = (u32::from(d[0]), u32::from(d[1]), u32::from(d[3]));
                    if a + b + c + 2 != u32::from(sizes.get(first + i).copied().unwrap_or(0)) {
                        continue;
                    }
                    for (f, k) in keys.iter_mut().enumerate() {
                        let v = item_bits[f].get(first + i).copied().unwrap_or(0) as u64;
                        if let Some(slot) = k.get_mut(first + i) {
                            *slot = Some(Value::Quat(s3_key(v, a, b, c)));
                        }
                    }
                }
            }
            // Dec3VecRange(count, buffer, records, key slot).
            27 => {
                let first = args[3] / SLOT;
                let records = base + args[2];
                let widths = records + 16 * count;
                for i in 0..count {
                    let w = static_data.get(widths + 4 * i..widths + 4 * i + 4).context("ND range widths")?;
                    let (wa, wb, wc) = (u32::from(w[0] & 0x3f), u32::from(w[1] & 0x3f), u32::from(w[3] & 0x3f));
                    if wa + wb + wc != u32::from(sizes.get(first + i).copied().unwrap_or(0)) {
                        continue;
                    }
                    let r = u128::from_be_bytes(static_data.get(records + 16 * i..records + 16 * i + 16).context("ND range record")?.try_into()?);
                    let (step, min) = range_record(r);
                    let flags = [w[0] >> 6, w[1] >> 6, w[3] >> 6];
                    for (f, k) in keys.iter_mut().enumerate() {
                        let v = item_bits[f].get(first + i).copied().unwrap_or(0);
                        let q = [(v >> (wb + wc)) & ((1 << wa) - 1), (v >> wc) & ((1 << wb) - 1), v & ((1 << wc) - 1)];
                        let previous = match (i > 0).then(|| k.get(first + i - 1)).flatten() {
                            Some(Some(Value::Vec(p))) => *p,
                            _ => Vec3::ZERO,
                        };
                        let value = Vec3::from_array(std::array::from_fn(|c| {
                            let predicted = if flags[c] == 0 { 0. } else { previous[usize::from(flags[c]) - 1] };
                            min[c] + q[c] as f32 * step[c] + predicted
                        }));
                        if let Some(slot) = k.get_mut(first + i) {
                            *slot = Some(Value::Vec(value));
                        }
                    }
                }
            }
            // PostDecompressQuatLog / LogPca(count, buffer, parameters, key
            // slot): `q0 ⊗ exp(v)` / `P ⊗ exp(v) ⊗ Q` in place.
            29 | 30 => {
                let first = args[3] / SLOT;
                let params = log_params(static_data, base + args[2], count, op == 30)?;
                for k in keys.iter_mut() {
                    for (i, (p, q)) in params.iter().enumerate() {
                        if let Some(slot) = k.get_mut(first + i) {
                            if let Some(Value::Vec(v)) = slot {
                                let e = quat_exp(*v);
                                *slot = Some(Value::Quat(if op == 29 { *p * e } else { *p * e * *q }));
                            }
                        }
                    }
                }
            }
            // KeyCacheUniformLerp / Slerp(count, buffer, outputs, key slot).
            15 | 16 => {
                let first = args[3] / SLOT;
                for (i, o) in list(args[2], count)?.into_iter().enumerate() {
                    // Consume this generation of cache now. A later
                    // CopyUniformDataToKeyCache reuses the same slots.
                    for (f, frame) in keys.iter().enumerate() {
                        if let Some(Some(v)) = frame.get(first + i) { write(o, f, v, &mut joints); }
                    }
                }
            }
            // 1.6 and the supported UC3 CD group use the same
            // CopyUniformDataToScalarCache/Stow form: F32 descriptor,
            // sample offset/stride, and group-local byte output slots.
            // Original hero-e-atk-bk-bear-hug-enter group 2 has 75
            // joints, 23 floats; op12/17 writes eight of those floats.
            // Other modern command descriptors remain explicitly unknown.
            12 if legacy || (scalar_count>0 && args.len()==6) => {
                let d = static_data.get(base + args[2]..base + args[2] + 16)
                    .context("CD scalar cache descriptor")?;
                let (offset, stride) = (args[4], args[5]);
                let known=d[0] == 32 && d[1..].iter().all(|byte| *byte == 0)
                    && stride > 0 && offset + 4 * count <= stride
                    && first_frame + stride * frames <= size;
                if !known {
                    ensure!(!legacy,"unsupported CD 1.6 scalar format");
                    scalar_cache=None;
                    unsupported.push("non-uniform or float keys");
                    continue;
                }
                scalar_cache = Some((args[3], count, offset, stride));
            }
            17 if legacy || (scalar_cache.is_some() && args.len()==4) => {
                let (key, n, offset, stride) = scalar_cache.context("CD scalar cache missing")?;
                let outputs=list(args[2], count)?;
                let known=key==args[3] && n==count
                    && outputs.iter().all(|&output| output%4==0 && output<=16*(scalar_count*4).div_ceil(16));
                if !known {
                    ensure!(!legacy,"invalid CD 1.6 scalar index or output");
                    unsupported.push("non-uniform or float keys");
                    continue;
                }
                for (i, output) in outputs.into_iter().enumerate() {
                    if let Some(track) = scalars.get_mut(output / 4) {
                        let values: Vec<f32> = (0..frames).map(|f|
                            u32_at(first_frame + stride * f + offset + i * 4).map(f32::from_bits))
                            .collect::<Result<_>>()?;
                        ensure!(values.iter().all(|value| value.is_finite()), "CD scalar key");
                        *track = Some(values);
                    }
                }
            }
            25 if legacy => {
                let outs = list(args[2], count)?;
                let values = base + args[2] + (2 * count).div_ceil(16) * 16;
                for (i, output) in outs.into_iter().enumerate() {
                    ensure!(output % 4 == 0 && output <= 16 * (scalar_count * 4).div_ceil(16),
                        "CD 1.6 constant scalar output");
                    if let Some(track) = scalars.get_mut(output / 4) {
                        let at = values + 4 * i;
                        ensure!(at + 4 <= static_data.len(), "CD 1.6 constant scalar outside group");
                        let value = f32::from_bits(u32_at(at)?);
                        ensure!(value.is_finite(), "CD 1.6 constant scalar");
                        *track = Some(vec![value; frames]);
                    }
                }
            }
            12 | 13 | 14 | 17..=20 | 25 => unsupported.push("non-uniform or float keys"),
            _ => unsupported.push("other command"),
        }
    }
    unsupported.sort_unstable();
    unsupported.dedup();
    Ok((joints, scalars, unsupported))
}

/// `ANIM_RAWCHANNELS` (`ANIM` +0xc): `{count, fps, entry pointers}`, an
/// entry `{StringId, data}`. A channel's data holds the first and last
/// transforms (two 11-float `{quaternion, scale, translation, 0}` records)
/// and at +88 `{samples, u16 record bytes, u16 components, u16 flags, u16
/// count}`: one record per frame, containing only the varying scale (bit 0),
/// quaternion (bit 1) and translation (bit 2), in that order. `walk` advances
/// 0.0633 m per frame (1.9 m/s), `move` 4.0 m/s, `move^turn-180^move`
/// turns 180°, `jump-long` drops 3.25 m over 6.98 m.
pub(crate) fn raw_transforms(p: &Loaded, payload: usize, name: u32) -> Option<Vec<(Vec3, Quat, Vec3)>> {
    let raw = p.ptr(payload + 0xc).ok()?;
    if let (Ok(names), Ok(datas)) = (p.ptr(raw + 4), p.ptr(raw + 8)) {
        let count = (p.u32(raw).ok()? as usize).min(64);
        let i = (0..count).find(|i| p.u32(names + 4 * i).ok() == Some(name))?;
        return uc3_raw_transforms(p, p.ptr(datas + 4 * i).ok()?);
    }
    let count = p.u32(raw).ok()? as usize;
    if count > 64 {
        return None;
    }
    for i in 0..count {
        let entry = p.ptr(raw + 8 + 4 * i).ok()?;
        if p.u32(entry).ok()? != name {
            continue;
        }
        let data = p.ptr(entry + 4).ok()?;
        let stride = usize::from(p.u16(data + 92).ok()?);
        let components = p.u16(data + 94).ok()?;
        let frames = usize::from(p.u16(data + 98).ok()?);
        let scale_bytes = usize::from(components & 1 != 0) * 12;
        let rotation_bytes = usize::from(components & 2 != 0) * 16;
        let translation_bytes = usize::from(components & 4 != 0) * 12;
        if frames == 0 || frames > 1 << 14 || components > 7 || stride != scale_bytes + rotation_bytes + translation_bytes {
            return None;
        }
        let quaternion = |at| {
            let q = Quat::from_xyzw(p.f32(at).ok()?, p.f32(at + 4).ok()?, p.f32(at + 8).ok()?, p.f32(at + 12).ok()?);
            (q.is_finite() && q.length_squared() > 1e-8).then(|| q.normalize())
        };
        let position = |at| Some(Vec3::new(p.f32(at).ok()?, p.f32(at + 4).ok()?, p.f32(at + 8).ok()?));
        // The header is Q/S/T; each sample packs only the changing fields,
        // in S/Q/T order. Missing fields retain their header value.
        let default_q = quaternion(data)?;
        let default_s = position(data + 16)?;
        let default_t = position(data + 28)?;
        if stride == 0 {
            return Some(vec![(default_t, default_q, default_s); frames]);
        }
        let samples = p.ptr(data + 88).ok()?;
        return (0..frames)
            .map(|k| {
                let record = samples + stride * k;
                let rotation = if rotation_bytes == 0 { default_q } else { quaternion(record + scale_bytes)? };
                let translation = if translation_bytes == 0 { default_t } else { position(record + scale_bytes + rotation_bytes)? };
                let scale = if scale_bytes == 0 { default_s } else { position(record)? };
                Some((translation, rotation, scale))
            })
            .collect();
    }
    None
}

/// A UC3 raw channel: `{u16 frames, u16 flags, samples*}`. The samples
/// hold frame 0 `{rotation, tx, ty, tz, sx, sy, sz}` and then, for each
/// later frame, only the varying components in that order. Flag bit 0
/// stores the rotation as one angle about Y (heading π/2 − angle; the
/// 90° left start runs 1.57 → 0) instead of a quaternion; a clear bit 3
/// varies the rotation, bit 2 `tx`/`tz`, bit 4 `ty`. Clear bits 5..7
/// store independent scale components. In the UC3 camera bank, 0xc0
/// adds the focal length and 0x40 also adds a binary channel. Bit 8
/// selects big-endian floats in place of halves, including the prefix.
fn uc3_raw_transforms(p: &Loaded, data: usize) -> Option<Vec<(Vec3, Quat, Vec3)>> {
    let head = p.u32(data).ok()?;
    let (frames, flags) = ((head >> 16) as usize, head & 0xffff);
    if frames == 0 || frames > 1 << 14 || flags & 0xfe00 != 0 {
        return None;
    }
    let at = p.ptr(data + 4).ok()?;
    let angle = flags & 1 != 0;
    let rotation_width = if angle { 1 } else { 4 };
    let stride = if flags & 0x100 != 0 { 4 } else { 2 };
    let (vary_r, vary_xz, vary_y) = (flags & 8 == 0, flags & 4 == 0, flags & 0x10 == 0);
    let vary_scale = [0x20, 0x40, 0x80].map(|bit| flags & bit == 0);
    let per_frame = usize::from(vary_r) * rotation_width + usize::from(vary_xz) * 2
        + usize::from(vary_y) + vary_scale.iter().filter(|&&v| v).count();
    let prefix = rotation_width + 6;
    p.data.get(at..at + stride * (prefix + per_frame * (frames - 1)))?;
    let h = |k: usize| {
        let value = if stride == 4 { p.f32(at + 4 * k).ok()? } else { half(p.u16(at + 2 * k).ok()?) };
        value.is_finite().then_some(value)
    };
    let rotation = |k: usize| -> Option<Quat> {
        if angle {
            return Some(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2 - h(k)?));
        }
        let q = Quat::from_xyzw(h(k)?, h(k + 1)?, h(k + 2)?, h(k + 3)?);
        (q.is_finite() && q.length_squared() > 1e-4).then(|| q.normalize())
    };
    let first_r = rotation(0)?;
    let first_t = Vec3::new(h(rotation_width)?, h(rotation_width + 1)?, h(rotation_width + 2)?);
    let scale = Vec3::new(h(rotation_width + 3)?, h(rotation_width + 4)?, h(rotation_width + 5)?);
    let mut out = vec![(first_t, first_r, scale)];
    for f in 1..frames {
        let mut k = prefix + per_frame * (f - 1);
        let (mut t, mut r) = (first_t, first_r);
        if vary_r {
            r = rotation(k)?;
            k += rotation_width;
        }
        if vary_xz {
            t.x = h(k)?;
            k += 1;
        }
        if vary_y {
            t.y = h(k)?;
            k += 1;
        }
        if vary_xz {
            t.z = h(k)?;
            k += 1;
        }
        let mut s = scale;
        for (axis, varies) in vary_scale.iter().enumerate() {
            if *varies {
                s[axis] = h(k)?;
                k += 1;
            }
        }
        debug_assert_eq!(k, prefix + per_frame * f);
        out.push((t, r, s));
    }
    Some(out)
}

fn raw_channel(p: &Loaded, payload: usize, name: u32) -> Option<Vec<(Vec3, Quat)>> {
    Some(raw_transforms(p,payload,name)?.into_iter().map(|(p,q,_)|(p,q)).collect())
}

/// The names of an `ANIM` payload's raw channels with their sample
/// layout `(stride, components, frames)`.
pub fn raw_channels(p: &Loaded, payload: usize) -> Vec<(u32, u16, u16, u16)> {
    let Ok(raw) = p.ptr(payload + 0xc) else { return Vec::new() };
    let count = p.u32(raw).map_or(0, |c| c as usize).min(64);
    (0..count)
        .filter_map(|i| {
            let entry = p.ptr(raw + 8 + 4 * i).ok()?;
            let data = p.ptr(entry + 4).ok()?;
            Some((p.u32(entry).ok()?, p.u16(data + 92).ok()?, p.u16(data + 94).ok()?, p.u16(data + 98).ok()?))
        })
        .collect()
}

/// The float samples of raw channel `name` (`stride / 4` floats each).
pub fn raw_samples(p: &Loaded, payload: usize, name: u32) -> Vec<Vec<f32>> {
    let found = || -> Option<Vec<Vec<f32>>> {
        let raw = p.ptr(payload + 0xc).ok()?;
        let count = (p.u32(raw).ok()? as usize).min(64);
        let entry = (0..count).filter_map(|i| p.ptr(raw + 8 + 4 * i).ok()).find(|e| p.u32(*e).ok() == Some(name))?;
        let data = p.ptr(entry + 4).ok()?;
        let samples = p.ptr(data + 88).ok()?;
        let (stride, frames) = (usize::from(p.u16(data + 92).ok()?), usize::from(p.u16(data + 98).ok()?));
        if stride == 0 || stride % 4 != 0 || frames > 1 << 14 {
            return None;
        }
        (0..frames).map(|k| (0..stride / 4).map(|j| p.f32(samples + stride * k + 4 * j).ok()).collect()).collect()
    };
    found().unwrap_or_default()
}

/// The clip name of a clip mirrored by [`mirror`].
pub const MIRROR_SUFFIX: &str = "@mirror";

/// The left/right partner of each joint by name (`l_…`/`r_…`, `…_l`/`…_r`);
/// central joints are their own partners.
pub fn joint_partners(names: &[String]) -> Vec<usize> {
    let swap = |n: &str| -> Option<String> {
        if let Some(rest) = n.strip_prefix("l_") {
            Some(format!("r_{rest}"))
        } else if let Some(rest) = n.strip_prefix("r_") {
            Some(format!("l_{rest}"))
        } else if let Some(stem) = n.strip_suffix("_l") {
            Some(format!("{stem}_r"))
        } else {
            n.strip_suffix("_r").map(|stem| format!("{stem}_l"))
        }
    };
    names.iter().enumerate().map(|(j, n)| swap(n).and_then(|m| names.iter().position(|x| *x == m)).unwrap_or(j)).collect()
}

/// A clip mirrored across the character's YZ plane (x is left): each
/// joint takes its partner's pose reflected, `W′ⱼ = R·W_p·R·Cⱼ` with `R`
/// the x reflection and `Cⱼ = (R·B_p·R)⁻¹·Bⱼ` from the bind pose, so the
/// bind pose maps onto itself whatever the joints' local axes. `align`
/// and `apReference` are reflected the same way. The mirrored states'
/// clips (`ledge-shimmy-left` plays `ledge-grab-shuffle-r-hurt`) are
/// built this way; the native `SKELETON_FLIPDATA` joint-pair programs are
/// not decoded.
pub fn mirror(clip: &Clip, skel: &crate::skeleton::Skeleton) -> Clip {
    use glam::Mat4;
    let n = skel.names.len();
    let partner = joint_partners(&skel.names);
    let order = skel.order();
    let r = Mat4::from_scale(Vec3::new(-1., 1., 1.));
    let world_of = |local: &dyn Fn(usize) -> (Vec3, Quat, Vec3)| {
        let mut w = vec![Mat4::IDENTITY; n];
        for &j in &order {
            let (t, q, sc) = local(j);
            let l = Mat4::from_scale_rotation_translation(sc, q, t);
            w[j] = skel.parents[j].map_or(l, |p| w[p] * l);
        }
        w
    };
    let bind = world_of(&|j| skel.rest[j]);
    let correction: Vec<Mat4> = (0..n).map(|j| (r * bind[partner[j]] * r).inverse() * bind[j]).collect();
    let frames = clip.frames.max(1);
    let track = |j: usize| clip.joints.get(j);
    let animated: Vec<bool> = (0..n).map(|j| [j, partner[j]].iter().any(|&k| track(k).is_some_and(|t| t.translation.is_some() || t.rotation.is_some() || t.scale.is_some()))).collect();
    let mut joints: Vec<JointTrack> = (0..clip.joints.len().max(n)).map(|_| JointTrack::default()).collect();
    for f in 0..frames {
        let local = |j: usize| {
            let (mut t, mut q, mut sc) = skel.rest[j];
            if let Some(tr) = track(j) {
                t = tr.translation.as_ref().and_then(|v| v.get(f.min(v.len().saturating_sub(1)))).copied().unwrap_or(t);
                q = tr.rotation.as_ref().and_then(|v| v.get(f.min(v.len().saturating_sub(1)))).copied().unwrap_or(q);
                sc = tr.scale.as_ref().and_then(|v| v.get(f.min(v.len().saturating_sub(1)))).copied().unwrap_or(sc);
            }
            (t, q, sc)
        };
        let world = world_of(&local);
        let mirrored: Vec<Mat4> = (0..n).map(|j| r * world[partner[j]] * r * correction[j]).collect();
        for j in (0..n).filter(|j| animated[*j]) {
            let l = skel.parents[j].map_or(mirrored[j], |p| mirrored[p].inverse() * mirrored[j]);
            let (sc, q, t) = l.to_scale_rotation_translation();
            let jt = &mut joints[j];
            jt.translation.get_or_insert_with(Vec::new).push(t);
            jt.rotation.get_or_insert_with(Vec::new).push(q.normalize());
            if track(j).is_some_and(|t| t.scale.is_some()) || track(partner[j]).is_some_and(|t| t.scale.is_some()) {
                jt.scale.get_or_insert_with(Vec::new).push(sc);
            }
        }
    }
    let reflect = |(t, q): (Vec3, Quat)| (Vec3::new(-t.x, t.y, t.z), Quat::from_xyzw(q.x, -q.y, -q.z, q.w));
    Clip {
        name: format!("{}{MIRROR_SUFFIX}", clip.name),
        joints,
        scalars: Vec::new(),
        align: clip.align.iter().copied().map(reflect).collect(),
        ankles: clip.ankles.iter().map(|[l, r]| [*r, *l].map(|v| Vec3::new(-v.x, v.y, v.z))).collect(),
        ap_reference: clip.ap_reference.iter().copied().map(reflect).collect(),
        ..clip.clone()
    }
}

/// Every `ANIM` item of a relocated package, by name.
pub fn items(p: &Loaded) -> impl Iterator<Item = (&str, usize)> {
    p.directory.items.iter().filter(|i| i.kind == "ANIM").map(|i| (i.name.as_str(), i.payload_offset as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skeleton::Skeleton;

    #[test]
    fn uc1_fixed_arity_program_addresses_follow_both_masks() -> Result<()> {
        let mut data = [0u8; 0xa0];
        for (at, word) in [(0, UC1_MAGIC), (0x18, 0x30), (0x1c, 0x40), (0x30, 0x50), (0x40, 0xa0)] {
            data[at..at+4].copy_from_slice(&word.to_be_bytes());
        }
        data[0xa..0x10].copy_from_slice(&[0, 2, 0, 1, 0, 1]);
        data[0x34..0x3e].copy_from_slice(&[0, 0, 0, 1, 0, 0x30, 0, 0, 0, 0]);
        data[0x3e..0x40].copy_from_slice(&[1, 1]);
        data[0x70..0x78].copy_from_slice(&[0, 22, 0, 1, 0, 12, 0, 16]);
        data[0x80..0x82].copy_from_slice(&32u16.to_be_bytes());
        data[0x90..0x96].copy_from_slice(&[0x3c, 0, 0xc0, 0, 0x38, 0]);
        let (joints, _, skipped) = decode_joint_groups(&data, 1, 2)?;
        assert!(skipped.is_empty());
        assert_eq!(joints[0].translation, Some(vec![Vec3::new(1., -2., 0.5); 2]));
        data[0x71] = 255;
        assert!(decode_joint_groups(&data, 1, 2).is_err());
        Ok(())
    }

    #[test]
    fn group_scratch_does_not_animate_the_following_groups_first_joint() -> Result<()> {
        let mut data = vec![0u8;0x150];
        data[0x0c..0x0e].copy_from_slice(&2u16.to_be_bytes());
        for (n, block) in [0x50usize, 0xc0].into_iter().enumerate() {
            let d = 0x30 + 16*n;
            data[d..d+4].copy_from_slice(&(block as u32).to_be_bytes());
            data[d+6] = 1;
            data[d+7] = n as u8; // second group includes a float validity mask
            let base = block + 16 + n*16;
            data[base..base+8].copy_from_slice(&[3,22,0,2,0,12,0,16]);
            data[base+16..base+20].copy_from_slice(&[0,32,0,48]);
            data[base+32..base+44].copy_from_slice(&[0x3c+n as u8*4,0,0,0,0,0,0xe0,0,0xe0,0,0xe0,0]);
        }
        let (j,_,_) = decode_joint_groups(&data, 2, 1)?;
        assert_eq!(j[0].translation.as_deref(),Some([Vec3::X].as_slice()));
        assert_eq!(j[1].translation.as_deref(),Some([2.*Vec3::X].as_slice()));
        assert!(j.iter().all(|t| t.scale.is_none()));
        Ok(())
    }

    #[test]
    fn interleaved_uniform_groups_consume_their_own_bytes_and_own_cache_generation() -> Result<()> {
        // Two joints, two samples. Both groups intentionally reuse cache slot
        // zero. The second starts at byte six of each 12-byte interleaved frame.
        let mut data = vec![0u8; 0x110];
        let mut at = 0x10;
        for group in 0..2u16 {
            for (op, args) in [
                (11u8, vec![1, 0, 0x70, 0, group * 6, 12]),
                (26, vec![1, 0, 0, 0]),
                (15, vec![1, 0, 0x72 + group * 2, 0]),
            ] {
                data[at..at + 2].copy_from_slice(&[args.len() as u8, op]);
                at += 2;
                for a in args { data[at..at + 2].copy_from_slice(&a.to_be_bytes()); at += 2; }
            }
        }
        data[0x80] = 48; // three half floats
        data[0x82..0x86].copy_from_slice(&[0, 32, 0, 80]); // translations of joints 0 and 1
        for (i, h) in [0x3c00u16,0,0, 0x4000,0,0, 0x4200,0,0, 0x4400,0,0].into_iter().enumerate() {
            data[0xe0 + 2*i..0xe2 + 2*i].copy_from_slice(&h.to_be_bytes());
        }
        let (joints, _, unsupported) = decode_joint_program(&data, 2, 2, 0x10, 0xe0, None, 0)?;
        assert!(unsupported.is_empty());
        assert_eq!(joints[0].translation.as_deref(), Some([Vec3::X, 3.*Vec3::X].as_slice()));
        assert_eq!(joints[1].translation.as_deref(), Some([2.*Vec3::X, 4.*Vec3::X].as_slice()));
        Ok(())
    }

    #[test]
    fn range_record_matches_spu_step_and_minimum_lanes() {
        let (step, minimum) = range_record(0x7329_3dcc_95ae_5ce3_be07_eef8_07d7_c92d);
        assert_eq!(step.map(f32::to_bits), [0x3994_9e00, 0x3992_b400, 0x3973_8c00]);
        assert_eq!(minimum.map(f32::to_bits), [0xbe07_ec00, 0xbe01_f000, 0xbe49_6800]);
    }

    #[test]
    fn constant_finger_quaternion_preserves_the_low_bit_of_the_first_component() {
        let actual = s3_key(0xaa59_7684_d6bb, 16, 15, 15);
        let expected = [0.23393996, -0.05239426, -0.11402442, 0.96411896];
        for (value, reference) in actual.to_array().into_iter().zip(expected) {
            assert!((value - reference).abs() < 1e-6);
        }
    }

    fn rig() -> Skeleton {
        // A root and two arms whose local axes are not mirror images.
        let rest = vec![
            (Vec3::ZERO, Quat::IDENTITY, Vec3::ONE),
            (Vec3::new(0.3, 1.4, 0.), Quat::from_rotation_z(0.4), Vec3::ONE),
            (Vec3::new(-0.3, 1.4, 0.), Quat::from_rotation_z(-0.4) * Quat::from_rotation_x(std::f32::consts::PI), Vec3::ONE),
        ];
        Skeleton { animation_bank: 0, hash: 1, names: vec!["root".into(), "l_arm".into(), "r_arm".into()], parents: vec![None, Some(0), Some(0)], animated: 3, inverse_bind: vec![[0.; 16]; 3], rest, rig: None }
    }

    fn clip(rotations: [Quat; 2]) -> Clip {
        Clip {
            looping: false,
            additive: false,
            name: "lift".into(),
            hierarchy: 1,
            frames: 2,
            fps: 30.,
            phase_per_frame: 1.,
            ankles: Default::default(),
            phase_frames: 2,
            scalars: Vec::new(),
            joints: vec![JointTrack::default(), JointTrack { rotation: Some(rotations.to_vec()), ..Default::default() }, JointTrack::default()],
            root_speed: 0.,
            align: vec![(Vec3::new(0.2, 0., 0.), Quat::from_rotation_y(0.3)); 2],
            ap_reference: Vec::new(),
            unsupported: Vec::new(),
        }
    }

    #[test]
    fn mirroring_keeps_the_bind_pose_and_inverts_itself() {
        let skel = rig();
        let lift = Quat::from_rotation_z(0.4) * Quat::from_rotation_y(0.8);
        let c = clip([skel.rest[1].1, lift]);
        let m = mirror(&c, &skel);
        assert_eq!(m.name, "lift@mirror");
        // Frame 0 is the bind pose: the right arm keeps its rest rotation.
        let r = m.joints[2].rotation.as_ref().expect("right arm track")[0];
        assert!(r.dot(skel.rest[2].1).abs() > 0.9999);
        // The left arm's motion moves to the right arm, and back again.
        assert!(m.joints[2].rotation.as_ref().unwrap()[1].dot(skel.rest[2].1).abs() < 0.999);
        let back = mirror(&Clip { name: "lift".into(), ..m.clone() }, &skel);
        assert!(back.joints[1].rotation.as_ref().unwrap()[1].dot(lift).abs() > 0.9999);
        assert!((m.align[0].0.x + 0.2).abs() < 1e-6);
    }
}
