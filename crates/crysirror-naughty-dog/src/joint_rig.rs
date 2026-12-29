// SPDX-License-Identifier: MPL-2.0
//! ICE joint-hierarchy programs (JH 1.10 in UC2/UC3, JH 1.9 in UC1) as a
//! shared [`crysirror_asset::rig::JointRig`].
//!
//! A JH block lists command programs at +0x4c (`{size, offset}` per
//! program, count in the high byte of `u16` +0x16). Each command word is
//! `argc << 8 | op` followed by `argc` halfwords; every shipped command is
//! `(count, 12, record)` where 12 names the header of three buffers:
//! local joint SQT (48 bytes per joint: scale, quaternion, translation),
//! world matrices (64 bytes, entry 0 is the rig root) and float channels.
//! `u16` +0xe counts pivot joints after the skeleton's joints that only
//! the programs use. Record offsets are relative to the program. JH 1.9 command words are
//! the bare op (SdkRunSegs takes four arguments, the others three); its
//! records use the 1.10 layouts (the UC1 and UC2 `proto` programs have the
//! same commands at the same offsets). The UC1 handlers themselves were not
//! replayed. Programs run in order
//! after the sampled pose. Command numbering follows the ICE debug names in
//! the BCAS20097 EBOOT; formats and math were checked handler by handler
//! against its IceAnimation SPU job (`tools/replay_nd_joint_program.py`).
//!
//! - 0x29 SdkDriversRot: `n×{flags, joint rotation}`, `n` output channels,
//!   reference and post quaternions. Euler order from flags >> 12
//!   (3: xzy, 4: zyx); flag bits 0x40/0x20/0x10 select X/Y/Z for
//!   consecutive channel quads (lane 0 holds the value).
//! - 0x31 SdkRunSegs `(n, 12, record, segments)`: `n×{input, output}`,
//!   `segments + 1` key rows `[first, last, interior…]` and per curve
//!   `[d, c, b, y0]` per segment. Unused interior keys hold 0x7fff0000;
//!   output bit 1 adds to the channel.
//! - 0x2c SdkDrivenRot: `n×{flags, input}`, `n×{joint rotation, 0}`, pre
//!   and post quaternions; flag bits 0x40/0x20/0x10 mark undriven axes.
//! - 0x2d SdkDriven: `n×{flags, input, joint word, default}` and a table of
//!   default quads; flagged lanes take the default.
//! - 0x27 CreatePivotJoints: `4n×{joint field, source}`: a table quad
//!   (source bit 0) or the same field of another joint, in order.
//! - 0x28 Parenting: `4n×{world child, world parent | compensate}`.
//! - 0x33 ConstraintParentPos: `n×{world source, joint translation | 1}`
//!   and `n` offsets (entries without bit 0 are padding).
//! - 0x32 ConstraintPoint: `n×{world source, joint translation}`, weights.
//! - 0x34 ConstraintRot: `n×{world space, 0, joint rotation, destination}`,
//!   SoA offset quaternions, weights, then `{groups}`, `4·groups`
//!   destinations and SoA post quaternions.
use anyhow::{Context, Result, bail, ensure};
use crysirror_asset::rig::{
    Constant, Curve, Driver, DrivenRotation, DrivenVector, EulerOrder, Field, JointRig, Lane, Link, ParentPosition,
    PointTarget, RotationOutput, RotationTarget, Step,
};

struct Program<'a> {
    bytes: &'a [u8],
    joints: usize,
    channels: usize,
}
impl Program<'_> {
    fn u16(&self, at: usize) -> Result<usize> {
        let b = self.bytes.get(at..at + 2).context("ND joint program record")?;
        Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
    }
    fn f32(&self, at: usize) -> Result<f32> {
        let b = self.bytes.get(at..at + 4).context("ND joint program record")?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn quad(&self, at: usize) -> Result<[f32; 4]> {
        Ok([self.f32(at)?, self.f32(at + 4)?, self.f32(at + 8)?, self.f32(at + 12)?])
    }
    /// Lane `lane` of quad `index` of a structure-of-arrays block.
    fn soa(&self, at: usize, index: usize) -> Result<[f32; 4]> {
        let base = at + 64 * (index / 4) + 4 * (index % 4);
        Ok([self.f32(base)?, self.f32(base + 16)?, self.f32(base + 32)?, self.f32(base + 48)?])
    }
    /// Local SQT byte offset → (joint, field).
    fn local(&self, offset: usize) -> Result<(usize, Field)> {
        let offset = offset & !15;
        let joint = offset / 48;
        ensure!(joint < self.joints, "ND joint program joint {joint} out of range");
        Ok((joint, match offset % 48 { 0 => Field::Scale, 16 => Field::Rotation, _ => Field::Translation }))
    }
    fn rotation(&self, offset: usize) -> Result<usize> {
        let (joint, field) = self.local(offset)?;
        ensure!(field == Field::Rotation, "ND joint program expects a rotation");
        Ok(joint)
    }
    /// World matrix byte offset → `None` for the root entry.
    fn world(&self, offset: usize) -> Result<Option<usize>> {
        ensure!(offset % 64 == 0 || offset % 64 == 1, "ND joint program world matrix offset");
        let index = offset / 64;
        ensure!(index <= self.joints, "ND joint program world matrix out of range");
        Ok(index.checked_sub(1))
    }
    /// Float-channel byte offset → channel index.
    fn channel(&mut self, offset: usize) -> Result<usize> {
        // Handlers store whole quads; only lane 0 carries the channel.
        ensure!(offset % 16 == 0, "ND joint program channel offset {offset:#x} is not a quad");
        let c = offset / 4;
        self.channels = self.channels.max(c + 1);
        Ok(c)
    }
}

fn order(flags: usize) -> Result<EulerOrder> {
    Ok(match flags >> 12 {
        3 => EulerOrder::Xzy,
        4 => EulerOrder::Zyx,
        other => bail!("ND joint program Euler order {other:#x}"),
    })
}
const AXES: [usize; 3] = [0x40, 0x20, 0x10];

/// The rig of a JH 1.10 block, `None` when it has no programs.
pub fn from_hierarchy(jh: &[u8]) -> Result<Option<JointRig>> {
    let u32_at = |at: usize| -> Result<usize> {
        let b = jh.get(at..at + 4).context("ND joint hierarchy header")?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let magic = u32_at(0)? as u32;
    ensure!(matches!(magic, crate::skeleton::MAGIC | crate::skeleton::UC1_MAGIC), "ND joint rig magic {magic:#x}");
    let fixed_arity = magic == crate::skeleton::UC1_MAGIC;
    let joints = u32_at(0xc)? >> 16;
    // +0xe: pivot joints that exist only in the programs' buffers.
    let internal = u32_at(0xc)? & 0xffff;
    let count = (u32_at(0x14)? & 0xffff) >> 8;
    let table = u32_at(0x4c)?;
    if count == 0 || table == 0 {
        return Ok(None);
    }
    let mut steps = Vec::new();
    let mut channels = 0;
    for i in 0..count {
        let (size, offset) = (u32_at(table + 8 * i)?, u32_at(table + 8 * i + 4)?);
        let bytes = jh.get(offset..offset + size).context("ND joint program")?;
        let mut p = Program { bytes, joints: joints + internal, channels };
        let mut pos = 0;
        while pos + 2 <= size {
            let word = p.u16(pos)?;
            if word == 0 {
                break;
            }
            // JH 1.9 (UC1) command words carry no argument count.
            let (argc, op) = if fixed_arity {
                ensure!(word >> 8 == 0, "ND JH 1.9 command word {word:#x}");
                (if word == 0x31 { 4 } else { 3 }, word)
            } else {
                (word >> 8, word & 0xff)
            };
            let args = (0..argc).map(|k| p.u16(pos + 2 + 2 * k)).collect::<Result<Vec<_>>>()?;
            pos += 2 * (argc + 1);
            ensure!(argc >= 3 && args[1] == 12, "ND joint command {op:#x} arguments {args:?}");
            let (n, rec) = (args[0], args[2]);
            steps.push(command(&mut p, op, n, rec, &args)?);
        }
        channels = p.channels;
    }
    let rig = JointRig { nodes: (0..joints).collect(), internal_joints: internal, channels, steps };
    rig.validate(joints)?;
    Ok(Some(rig))
}

fn command(p: &mut Program, op: usize, n: usize, rec: usize, args: &[usize]) -> Result<Step> {
    Ok(match op {
        0x29 => {
            let quats = (rec + 6 * n).div_ceil(16) * 16;
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                let flags = p.u16(rec + 4 * k)?;
                let joint = p.rotation(p.u16(rec + 4 * k + 2)?)?;
                let mut out = p.u16(rec + 4 * n + 2 * k)?;
                let mut outputs = [None; 3];
                // The handler stores every axis at the current slot and
                // advances only past selected ones: an unselected Z lands
                // one slot past the outputs, which later curves may read.
                for (axis, bit) in AXES.iter().enumerate() {
                    outputs[axis] = Some(p.channel(out)?);
                    if flags & bit != 0 {
                        out += 16;
                    }
                }
                v.push(Driver { joint, order: order(flags)?, reference: p.quad(quats + 16 * k)?, post: p.quad(quats + 16 * (n + k))?, outputs });
            }
            Step::Drivers(v)
        }
        0x31 => {
            let segments = *args.get(3).context("ND SdkRunSegs segment count")?;
            ensure!(segments >= 1, "ND SdkRunSegs without segments");
            let keys = rec + 4 * n;
            let coefficients = keys + 4 * n * (segments + 1);
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                let input = p.channel(p.u16(rec + 4 * k)?)?;
                // Output bit 1 accumulates (two drivers blended into one channel).
                let raw = p.u16(rec + 4 * k + 2)?;
                ensure!(matches!(raw & 15, 0 | 2), "ND SdkRunSegs output flags {raw:#x}");
                let output = p.channel(raw & !15)?;
                let key = |r: usize| p.f32(keys + 4 * (n * r + k));
                let mut starts = vec![key(0)?];
                for r in 2..=segments {
                    // 0x7fff0000 is the SPU's out-of-range key (an IEEE NaN).
                    let s = key(r)?;
                    if s.is_finite() { starts.push(s); }
                }
                let c = (0..starts.len()).map(|s| p.quad(coefficients + 16 * (k * segments + s))).collect::<Result<_>>()?;
                v.push(Curve { input, output, starts, end: key(1)?, coefficients: c, additive: raw & 2 != 0 });
            }
            Step::Curves(v)
        }
        0x2c => {
            let quats = (rec + 8 * n).div_ceil(16) * 16;
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                let flags = p.u16(rec + 4 * k)?;
                let mut input = p.u16(rec + 4 * k + 2)?;
                let joint = p.rotation(p.u16(rec + 4 * n + 4 * k)?)?;
                let mut inputs = [None; 3];
                for (axis, bit) in AXES.iter().enumerate() {
                    if flags & bit == 0 {
                        inputs[axis] = Some(p.channel(input)?);
                        input += 16;
                    }
                }
                v.push(DrivenRotation { joint, order: order(flags)?, inputs, pre: p.quad(quats + 16 * k)?, post: p.quad(quats + 16 * (n + k))? });
            }
            Step::DrivenRotations(v)
        }
        0x2d => {
            let table = rec + 8 * n;
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                let (flags, mut input) = (p.u16(rec + 8 * k)?, p.u16(rec + 8 * k + 2)?);
                let (joint, field) = p.local(4 * p.u16(rec + 8 * k + 4)?)?;
                ensure!(field != Field::Rotation, "ND SdkDriven targets a rotation");
                let default = p.quad(table + p.u16(rec + 8 * k + 6)?)?;
                let mut lanes = [Lane::Constant(0.); 3];
                for (axis, bit) in AXES.iter().enumerate() {
                    lanes[axis] = if flags & bit != 0 {
                        Lane::Constant(default[axis])
                    } else {
                        let c = p.channel(input)?;
                        input += 16;
                        Lane::Channel(c)
                    };
                }
                v.push(DrivenVector { joint, field, lanes });
            }
            Step::DrivenVectors(v)
        }
        0x27 => {
            let table = rec + 16 * n;
            let mut v = Vec::with_capacity(4 * n);
            for k in 0..4 * n {
                let (joint, field) = p.local(p.u16(rec + 4 * k)?)?;
                let source = p.u16(rec + 4 * k + 2)?;
                // Bit 0 names a table quad; otherwise a field of another joint.
                v.push(if source & 1 != 0 {
                    Constant { joint, field, value: p.quad(table + (source & !15))?, copy_from: None }
                } else {
                    let (from, from_field) = p.local(source)?;
                    ensure!(from_field == field, "ND CreatePivotJoints copies across fields");
                    Constant { joint, field, value: [0.; 4], copy_from: Some(from) }
                });
            }
            Step::Constants(v)
        }
        0x28 => {
            let mut v = Vec::with_capacity(4 * n);
            for k in 0..4 * n {
                let (child, parent) = (p.u16(rec + 4 * k)?, p.u16(rec + 4 * k + 2)?);
                // Parenting names world entries by index << 4.
                let joint = p.world(64 * (child >> 4))?.context("ND Parenting writes the root")?;
                v.push(Link { joint, parent: p.world(64 * (parent >> 4))?, compensate_scale: parent & 1 != 0 });
            }
            Step::Hierarchy(v)
        }
        0x33 => {
            let mut v = Vec::new();
            for k in 0..n {
                let (source, dest) = (p.u16(rec + 4 * k)?, p.u16(rec + 4 * k + 2)?);
                if dest & 1 == 0 { continue; }
                let (joint, field) = p.local(dest)?;
                ensure!(field == Field::Translation, "ND ConstraintParentPos destination");
                let o = p.quad(rec + 4 * n + 16 * k)?;
                v.push(ParentPosition { joint, source: p.world(source)?, offset: [o[0], o[1], o[2]] });
            }
            Step::ParentPositions(v)
        }
        0x32 => {
            let mut v = Vec::with_capacity(n);
            for k in 0..n {
                let (source, dest) = (p.u16(rec + 4 * k)?, p.u16(rec + 4 * k + 2)?);
                let (joint, field) = p.local(dest)?;
                ensure!(field == Field::Translation, "ND ConstraintPoint destination");
                v.push(PointTarget { joint, source: p.world(source)?, weight: p.f32(rec + 4 * n + 4 * k)? });
            }
            Step::Points(v)
        }
        0x34 => {
            let groups = n.div_ceil(4);
            let offsets = rec + 8 * n;
            let weights = offsets + 64 * groups;
            let tail = weights + 16 * groups;
            let mut targets = Vec::with_capacity(n);
            for k in 0..n {
                let space = p.world(p.u16(rec + 8 * k)?)?;
                ensure!(p.u16(rec + 8 * k + 2)? == 0, "ND ConstraintRot second operand");
                let source = p.rotation(p.u16(rec + 8 * k + 4)?)?;
                let joint = p.rotation(p.u16(rec + 8 * k + 6)?)?;
                targets.push(RotationTarget { joint, space, source, offset: p.soa(offsets, k)?, weight: p.f32(weights + 4 * k)? });
            }
            let out_groups = (p.u16(tail)? << 16) | p.u16(tail + 2)?;
            ensure!(out_groups <= groups, "ND ConstraintRot destination groups");
            let posts = tail + 16 + (8 * out_groups).div_ceil(16) * 16;
            let mut outputs = Vec::with_capacity(4 * out_groups);
            for i in 0..4 * out_groups {
                let joint = p.rotation(p.u16(tail + 16 + 2 * i)?)?;
                outputs.push(RotationOutput { joint, post: p.soa(posts, i)? });
            }
            ensure!(targets.iter().all(|t| outputs.iter().any(|o| o.joint == t.joint)), "ND ConstraintRot target without destination");
            Step::Rotations { targets, outputs }
        }
        other => bail!("unsupported ND joint command {other:#x} ({})", match other {
            0x2a => "SdkDrivers", 0x2b => "SdkCopyIn", 0x2e => "SdkCopyOut", 0x2f => "SdkCopy",
            0x30 => "SdkRunBaked", 0x35 => "ConstraintAim", 0x36 => "PatchConstraintData", _ => "unknown",
        }),
    })
}
