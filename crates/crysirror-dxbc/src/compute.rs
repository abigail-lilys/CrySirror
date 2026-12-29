// SPDX-License-Identifier: MPL-2.0
//! Bounded execution of SM5 buffers and typed 2D texture views.
//! Reject unsupported operations before publishing any scratch results.
mod atomic;
mod groups;
mod images;
use crate::decode::{Operand, Program, RegType as Reg, Stage};
use anyhow::{Context, Result, bail, ensure};
pub use images::{AddressMode, Encoding, Filter, Image, Images, Sampler};
use std::collections::BTreeMap;

type Vec4 = [u32; 4];

#[derive(Default)]
pub struct Bindings {
    /// Slot to packed 32-bit words. Constant registers have four lanes.
    pub constants: BTreeMap<u32, Vec<u32>>,
    pub inputs: BTreeMap<u32, Buffer>,
    pub outputs: BTreeMap<u32, Buffer>,
    pub counters: BTreeMap<u32, u32>,
}

pub struct Buffer {
    pub stride: usize,
    pub data: Vec<u32>,
}

struct TempArray {
    start: usize,
    len: usize,
    width: u32,
}

#[derive(Default)]
struct Layout {
    arrays: BTreeMap<u32, TempArray>,
    indexed: usize,
    plan: groups::Plan,
    immediate: Vec<Vec4>,
    images: images::Declarations,
    temps: usize,
    group: [u32; 3],
    // A stride of zero denotes a raw view.
    inputs: BTreeMap<u32, u32>,
    outputs: BTreeMap<u32, u32>,
}

fn layout(p: &Program, b: &Bindings, images: &Images) -> Result<Layout> {
    ensure!(
        p.stage == Stage::Compute && p.major == 5 && p.minor == 0,
        "requires cs_5_0"
    );
    let mut l = Layout::default();
    l.plan = groups::Plan::decode(p)?;
    for ins in &p.instructions {
        let o = &ins.operands;
        ensure!(
            (!ins.saturate
                || matches!(ins.opcode,0|14..=17|25|26|43|47|50..=52|54..=56|64..=68|72|75|77|86|88|129|156|190))
                && o.iter()
                    .all(|v| (!v.abs || float_op(ins.opcode) || ins.opcode == 72)
                        && v.indices
                            .iter()
                            .enumerate()
                            .all(|(n, i)| i.rel.as_deref().is_none_or(|r| {
                                ((n == 1
                                    && matches!(v.ty, Reg::IndexableTemp | Reg::ConstantBuffer))
                                    || (n == 0 && v.ty == Reg::ImmediateConstantBuffer))
                                    && r.ty == Reg::Temp
                                    && r.indices.len() == 1
                                    && r.indices[0].rel.is_none()
                                    && !r.abs
                                    && !r.neg
                                    && matches!(r.components, crate::decode::Components::Select(_))
                            }))
                        && v.swizzle().iter().all(|&x| x < 4)),
            "unsupported compute operand modifier"
        );
        let n = match ins.opcode {
            155 => {
                ensure!(l.group == [0; 3], "duplicate thread group");
                l.group = ins
                    .extra
                    .as_slice()
                    .try_into()
                    .context("thread group dimensions")?;
                0
            }
            104 => {
                l.temps = *ins.extra.first().context("temporary count")? as usize;
                ensure!(l.temps <= 4096 - l.indexed, "temporary count");
                0
            }
            105 => {
                let &[slot, count, width] = ins.extra.as_slice() else {
                    bail!("indexable temporary declaration")
                };
                ensure!(
                    count != 0
                        && count as usize <= 4096 - l.temps - l.indexed
                        && (1..=4).contains(&width),
                    "indexable temporary dimensions"
                );
                let array = TempArray {
                    start: l.indexed,
                    len: count as usize,
                    width,
                };
                ensure!(
                    l.arrays.insert(slot, array).is_none(),
                    "duplicate indexable temporary"
                );
                l.indexed += count as usize;
                0
            }
            53 => {
                ensure!(
                    ins.controls == 3
                        && l.immediate.is_empty()
                        && (4..=4096 * 4).contains(&ins.extra.len())
                        && ins.extra.len() % 4 == 0,
                    "invalid immediate constant buffer"
                );
                l.immediate
                    .extend(ins.extra.chunks_exact(4).map(|w| [w[0], w[1], w[2], w[3]]));
                0
            }
            106 => 0,
            89 => {
                let v = o.first().context("constant buffer declaration")?;
                ensure!(
                    v.ty == Reg::ConstantBuffer && b.constants.contains_key(&v.reg()),
                    "missing b{}",
                    v.reg()
                );
                1
            }
            95 => 1,
            88 | 156 => {
                l.images.declare(ins, b, images)?;
                1
            }
            90 => {
                let s = o.first().context("missing sampler register")?;
                ensure!(
                    s.ty == Reg::Sampler
                        && ins.controls == 0
                        && images.samplers.contains_key(&s.reg())
                        && l.images.samplers.insert(s.reg()),
                    "invalid, comparison or unbound sampler s{}",
                    s.reg()
                );
                1
            }
            72 => 5,
            109 => 4,
            45 | 163 | 164 => 3,
            157 | 158 | 161 | 162 => {
                let v = o.first().context("buffer declaration")?;
                let (slots, views, kind) = if ins.opcode <= 158 {
                    (&mut l.outputs, &b.outputs, Reg::Uav)
                } else {
                    (&mut l.inputs, &b.inputs, Reg::Resource)
                };
                let buf = views.get(&v.reg()).context("unbound buffer")?;
                let stride = if matches!(ins.opcode, 158 | 162) {
                    let s = *ins.extra.first().context("structured stride")?;
                    ensure!(
                        s > 0
                            && s % 4 == 0
                            && buf.stride == s as usize
                            && buf.data.len() % (s as usize / 4) == 0,
                        "structured stride mismatch"
                    );
                    s
                } else {
                    0
                };
                ensure!(
                    v.ty == kind && slots.insert(v.reg(), stride).is_none(),
                    "invalid buffer declaration"
                );
                1
            }
            2 | 7 | 10 | 18 | 21 | 22 | 23 | 48 | 62 | 190 => 0,
            3 | 6 | 8 | 31 | 63 | 76 | 159 | 160 => 1,
            25..=28 | 40 | 43 | 47 | 54 | 59 | 64..=68 | 75 | 86 | 129..=131 | 134..=137 | 141 => 2,
            0
            | 1
            | 14..=17
            | 24
            | 29
            | 30
            | 32..=34
            | 36
            | 37
            | 39
            | 41
            | 42
            | 49
            | 51
            | 52
            | 56
            | 57
            | 60
            | 77
            | 79
            | 80
            | 83..=85
            | 87
            | 165
            | 166 => 3,
            35 | 38 | 50 | 55 | 78 | 81 | 82 | 138 | 139 | 167 | 168 => 4,
            140 | 142 | 185 => 5,
            169..=171 | 173..=177 => 3,
            172 | 180..=184 | 186..=189 => 4,
            178 | 179 => 2,
            op => bail!("unsupported compute opcode {op}"),
        };
        ensure!(o.len() == n, "operand count for opcode {}", ins.opcode);
    }
    ensure!(
        p.instructions.last().is_some_and(|i| i.opcode == 62),
        "unterminated compute kernel"
    );
    let [x, y, z] = l.group;
    ensure!(
        x > 0 && y > 0 && z > 0 && x <= 1024 && y <= 1024 && z <= 64 && x * y * z <= 1024,
        "invalid SM5 group"
    );
    Ok(l)
}

struct Thread<'a> {
    id: Vec4,
    group: Vec4,
    local: Vec4,
    flat: u32,
    temps: &'a mut [Vec4],
    indexed: &'a mut [Vec4],
    arrays: &'a BTreeMap<u32, TempArray>,
    immediate: &'a [Vec4],
    cb: &'a BTreeMap<u32, Vec<u32>>,
}

impl Thread<'_> {
    fn read(&self, o: &Operand) -> Result<Vec4> {
        let bits = self.read_bits(o)?;
        Ok(if o.neg {
            bits.map(u32::wrapping_neg)
        } else {
            bits
        })
    }
    fn read_float_bits(&self, o: &Operand) -> Result<Vec4> {
        Ok(self.read_bits(o)?.map(|x| {
            let x = if o.abs { x & 0x7fff_ffff } else { x };
            if o.neg { x ^ 0x8000_0000 } else { x }
        }))
    }
    fn row(&self, o: &Operand) -> Result<u32> {
        let n = if o.ty == Reg::ImmediateConstantBuffer {
            0
        } else {
            1
        };
        ensure!(o.indices.len() == n + 1, "invalid register indices");
        let index = &o.indices[n];
        let base = match index.rel.as_deref() {
            Some(r) => self.read_bits(r)?[0],
            None => 0,
        };
        Ok(base.wrapping_add(index.imm))
    }
    fn array_index(&self, o: &Operand) -> Result<(usize, u32)> {
        let array = self
            .arrays
            .get(&o.reg())
            .context("undeclared indexable temporary")?;
        let row = self.row(o)? as usize;
        ensure!(row < array.len, "indexable temporary out of range");
        Ok((array.start + row, array.width))
    }
    fn read_bits(&self, o: &Operand) -> Result<Vec4> {
        let v = match o.ty {
            Reg::Immediate32 => match o.imm.as_slice() {
                [x] => [*x; 4],
                a => a.try_into().context("immediate")?,
            },
            Reg::Temp => *self.temps.get(o.reg() as usize).context("read temporary")?,
            Reg::IndexableTemp => self.indexed[self.array_index(o)?.0],
            Reg::ImmediateConstantBuffer => {
                ensure!(
                    !self.immediate.is_empty(),
                    "undeclared immediate constant buffer"
                );
                self.immediate
                    .get(self.row(o)? as usize)
                    .copied()
                    .unwrap_or_default()
            }
            Reg::InputThreadId => self.id,
            Reg::InputThreadGroupId => self.group,
            Reg::InputThreadIdInGroup => self.local,
            Reg::InputThreadIdInGroupFlattened => [self.flat; 4],
            Reg::ConstantBuffer => {
                let data = self.cb.get(&o.reg()).context("constant buffer")?;
                let row = self.row(o)? as u64 * 4;
                std::array::from_fn(|i| {
                    usize::try_from(row + i as u64)
                        .ok()
                        .and_then(|k| data.get(k))
                        .copied()
                        .unwrap_or(0)
                })
            }
            ty => bail!("compute source {ty:?}"),
        };
        Ok(o.swizzle().map(|i| v[i as usize]))
    }
    fn write(&mut self, d: &Operand, v: Vec4) -> Result<()> {
        if d.ty == Reg::Null {
            return Ok(());
        }
        let dst = match d.ty {
            Reg::Temp => self
                .temps
                .get_mut(d.reg() as usize)
                .context("write temporary")?,
            Reg::IndexableTemp => {
                let (index, width) = self.array_index(d)?;
                ensure!(d.mask() >> width == 0, "indexable temporary write mask");
                &mut self.indexed[index]
            }
            _ => bail!("invalid compute destination"),
        };
        for i in 0..4 {
            if d.mask() & (1 << i) != 0 {
                dst[i] = v[i];
            }
        }
        Ok(())
    }
}

fn float_op(op: u32) -> bool {
    matches!(op,0|14..=17|24..=29|47|49..=52|54..=57|64..=68|75|77|129|130)
}

fn floating(t: &mut Thread<'_>, i: &crate::decode::Instruction) -> Result<()> {
    let o = &i.operands;
    let mut args = [[0; 4]; 3];
    let src = if i.opcode == 77 { 2 } else { 1 };
    for (j, v) in o[src..].iter().enumerate() {
        args[j] = t.read_float_bits(v)?;
    }
    let [a, b, c] = args;
    if i.opcode == 77 {
        // Both results observe the same input even when it aliases a destination.
        // SM4/5 flushes subnormals while preserving the sign of zero.
        let pairs = a.map(|bits| {
            let x = f32::from_bits(bits);
            if x.is_subnormal() {
                (0.0_f32.copysign(x), 1.0)
            } else {
                x.sin_cos()
            }
        });
        let store = |x: f32| if i.saturate { x.max(0.).min(1.) } else { x }.to_bits();
        t.write(&o[0], pairs.map(|(sin, _)| store(sin)))?;
        return t.write(&o[1], pairs.map(|(_, cos)| store(cos)));
    }
    let out = std::array::from_fn(|j| {
        let (x, y, z) = (
            f32::from_bits(a[j]),
            f32::from_bits(b[j]),
            f32::from_bits(c[j]),
        );
        let n = match i.opcode {
            0 => x + y,
            14 => x / y,
            15..=17 => (0..(i.opcode - 13) as usize)
                .map(|lane| f32::from_bits(a[lane]) * f32::from_bits(b[lane]))
                .sum(),
            24 => return 0u32.wrapping_sub((x == y) as u32),
            25 => x.exp2(),
            26 => x - x.floor(),
            27 => return x as i32 as u32,
            28 => return x as u32,
            29 => return 0u32.wrapping_sub((x >= y) as u32),
            47 if x.abs() < f32::MIN_POSITIVE => f32::NEG_INFINITY,
            47 => x.log2(),
            57 => return 0u32.wrapping_sub((x != y) as u32),
            64 => x.round_ties_even(),
            65 => x.floor(),
            66 => x.ceil(),
            67 => x.trunc(),
            68 => x.sqrt().recip(),
            75 => x.sqrt(),
            129 => x.recip(),
            130 => return u32::from(half::f16::from_f32(x).to_bits()),
            49 => return 0u32.wrapping_sub((x < y) as u32),
            50 => x * y + z,
            51 => x.min(y),
            52 => x.max(y),
            54 => x,
            55 => {
                if a[j] != 0 {
                    y
                } else {
                    z
                }
            }
            56 => x * y,
            _ => unreachable!(),
        };
        if i.saturate {
            n.max(0.).min(1.).to_bits()
        } else {
            n.to_bits()
        }
    });
    t.write(&o[0], out)
}

fn alu(t: &mut Thread<'_>, ins: &crate::decode::Instruction, o: &[Operand]) -> Result<()> {
    let op = ins.opcode;
    let pair = matches!(op, 38 | 78 | 81 | 142);
    let args = &o[1 + usize::from(pair)..];
    let a = t.read(&args[0])?;
    let b = if args.len() > 1 {
        t.read(&args[1])?
    } else {
        [0; 4]
    };
    let c = if args.len() > 2 {
        t.read(&args[2])?
    } else {
        [0; 4]
    };
    let mut out = [0; 4];
    let d = if op == 140 { t.read(&args[3])? } else { [0; 4] };
    let mut lo = [0; 4];
    let mask = |x: bool| 0u32.wrapping_sub(x as u32);
    for i in 0..4 {
        let (x, y, z) = (a[i], b[i], c[i]);
        out[i] = match op {
            1 => x & y,
            30 => x.wrapping_add(y),
            32 => mask(x == y),
            33 => mask(x as i32 >= y as i32),
            34 => mask((x as i32) < y as i32),
            35 | 82 => x.wrapping_mul(y).wrapping_add(z),
            38 | 81 => {
                let n = if op == 38 {
                    ((x as i32 as i64) * (y as i32 as i64)) as u64
                } else {
                    x as u64 * y as u64
                };
                lo[i] = n as u32;
                (n >> 32) as u32
            }
            36 => (x as i32).max(y as i32) as u32,
            37 => (x as i32).min(y as i32) as u32,
            40 => x.wrapping_neg(),
            43 | 86 => {
                let f = if op == 43 { x as i32 as f32 } else { x as f32 };
                (if ins.saturate { f.clamp(0., 1.) } else { f }).to_bits()
            }
            59 => !x,
            131 => half::f16::from_bits(x as u16).to_f32().to_bits(),
            134 => x.count_ones(),
            135..=137 => {
                let bits = if op == 137 && (x as i32) < 0 { !x } else { x };
                if bits == 0 {
                    u32::MAX
                } else if op == 136 {
                    bits.trailing_zeros()
                } else {
                    bits.leading_zeros()
                }
            }
            138..=140 => {
                let offset = y & 31;
                let width = (x & 31).min(32 - offset);
                let mask = (1u32 << width) - 1;
                match op {
                    140 => (d[i] & !(mask << offset)) | ((z & mask) << offset),
                    139 if width != 0 => {
                        (((z >> offset) << (32 - width)) as i32 >> (32 - width)) as u32
                    }
                    _ => (z >> offset) & mask,
                }
            }
            141 => x.reverse_bits(),
            39 => mask(x != y),
            41 => x.wrapping_shl(y),
            42 => (x as i32).wrapping_shr(y) as u32,
            60 => x | y,
            78 => {
                lo[i] = x.checked_rem(y).unwrap_or(u32::MAX);
                x.checked_div(y).unwrap_or(u32::MAX)
            }
            79 => mask(x < y),
            80 => mask(x >= y),
            83 => x.max(y),
            84 => x.min(y),
            85 => x.wrapping_shr(y),
            87 => x ^ y,
            142 => {
                lo[i] = if x != 0 { y } else { z };
                if x != 0 { z } else { y }
            }
            _ => bail!("compute ALU {op}"),
        };
    }
    t.write(&o[0], out)?;
    if pair {
        t.write(&o[1], lo)?
    }
    Ok(())
}

/// D3D buffer access outside the view reads zero or discards the write.
/// Indexing beyond a structured element is undefined and is rejected.
fn access(
    t: &mut Thread<'_>,
    op: u32,
    o: &[Operand],
    l: &Layout,
    inputs: &BTreeMap<u32, Buffer>,
    out: &mut BTreeMap<u32, Buffer>,
    shared: &mut BTreeMap<u32, Buffer>,
) -> Result<()> {
    let store = matches!(op, 166 | 168);
    let view = if store { &o[0] } else { &o[o.len() - 1] };
    let slot = view.reg();
    let stride = if view.ty == Reg::ThreadGroupSharedMemory {
        l.plan.stride(slot)?
    } else {
        let strides = match view.ty {
            Reg::Resource if !store => &l.inputs,
            Reg::Uav => &l.outputs,
            _ => bail!("invalid buffer operand"),
        };
        *strides.get(&slot).context("undeclared buffer")?
    };
    ensure!((stride != 0) == (op >= 167), "raw/structured mismatch");
    let addr = t.read(&o[1])?[0];
    let (base, offset) = if stride != 0 {
        (addr as u64 * (stride / 4) as u64, t.read(&o[2])?[0])
    } else {
        (0, addr)
    };
    ensure!(offset % 4 == 0, "unaligned buffer access");
    let pos = |lane: usize| -> Result<Option<usize>> {
        let word = (offset / 4) as u64 + lane as u64;
        ensure!(
            stride == 0 || word < (stride / 4) as u64,
            "structured field outside stride"
        );
        Ok(usize::try_from(base + word).ok())
    };
    if store {
        let v = t.read(&o[o.len() - 1])?;
        let target = if view.ty == Reg::ThreadGroupSharedMemory {
            shared
        } else {
            out
        };
        let data = &mut target.get_mut(&slot).context("unbound UAV")?.data;
        for (i, x) in v.into_iter().enumerate() {
            if view.mask() & (1 << i) != 0 {
                if let Some(dst) = pos(i)?.and_then(|k| data.get_mut(k)) {
                    *dst = x;
                }
            }
        }
    } else {
        let data = &(if view.ty == Reg::ThreadGroupSharedMemory {
            shared.get(&slot)
        } else if view.ty == Reg::Uav {
            out.get(&slot)
        } else {
            inputs.get(&slot)
        })
        .context("unbound input")?
        .data;
        let mut v = [0; 4];
        for (i, lane) in view.swizzle().into_iter().enumerate() {
            if o[0].mask() & (1 << i) != 0 {
                v[i] = pos(lane as usize)?
                    .and_then(|k| data.get(k))
                    .copied()
                    .unwrap_or(0)
            }
        }
        t.write(&o[0], v)?;
    }
    Ok(())
}

/// Bindings are owned by this call: discard all scratch writes on error.
/// Callers publish the returned UAVs only after the entire dispatch succeeds.
pub fn dispatch(p: &Program, groups: [u32; 3], b: Bindings) -> Result<BTreeMap<u32, Buffer>> {
    Ok(dispatch_resources(p, groups, b, Images::default())?.buffers)
}

pub struct Outputs {
    pub buffers: BTreeMap<u32, Buffer>,
    pub counters: BTreeMap<u32, u32>,
    pub images: BTreeMap<u32, Image>,
}

pub fn dispatch_resources(
    p: &Program,
    groups: [u32; 3],
    mut b: Bindings,
    mut images: Images,
) -> Result<Outputs> {
    let l = layout(p, &b, &images)?;
    ensure!(groups.iter().all(|&n| n <= 65535), "dispatch dimension");
    if groups.contains(&0) {
        return Ok(Outputs {
            buffers: b.outputs,
            counters: b.counters,
            images: images.outputs,
        });
    }
    let dims: [u32; 3] = std::array::from_fn(|i| groups[i] * l.group[i]);
    let work = dims.iter().fold(
        (p.instructions.len() + l.temps + l.indexed) as u64,
        |acc, &n| acc.saturating_mul(n as u64),
    );
    ensure!(work <= 128 * 1024 * 1024, "software dispatch work limit");
    groups::execute(p, groups, &l, &mut b, &mut images)?;
    Ok(Outputs {
        buffers: b.outputs,
        counters: b.counters,
        images: images.outputs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;
    fn fill() -> Program {
        // Two threads per group. Store group ID to the second word of
        // each structured element at dispatch-thread index x.
        let mut code = vec![
            0x50050u32,
            0,
            4 << 24 | 155,
            2,
            1,
            1,
            4 << 24 | 158,
            1 << 20 | 30 << 12 | 2,
            0,
            8,
            7 << 24 | 168,
            1 << 20 | 30 << 12 | 0x12,
            0,
            32 << 12 | 0xa,
            4 << 12 | 1,
            4,
            33 << 12 | 0xa,
            1 << 24 | 62,
        ];
        code[1] = code.len() as u32;
        decode(
            &code
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap()
    }
    fn bindings() -> Bindings {
        let mut b = Bindings::default();
        b.outputs.insert(
            0,
            Buffer {
                stride: 8,
                data: vec![99; 10],
            },
        );
        b
    }
    #[test]
    fn structured_index_offset_and_dispatch_dimensions() {
        assert_eq!(
            dispatch(&fill(), [3, 1, 1], bindings()).unwrap()[&0].data,
            [99, 0, 99, 0, 99, 1, 99, 1, 99, 2]
        );
        assert_eq!(
            dispatch(&fill(), [0, 1, 1], bindings()).unwrap()[&0].data,
            [99; 10]
        );
    }
    #[test]
    fn unsupported_or_malformed_programs_do_not_publish_a_result() {
        let mut p = fill();
        assert!(dispatch(&p, [65535; 3], bindings()).is_err());
        p.instructions[2].operands[2].imm[0] = 8;
        assert!(dispatch(&p, [1; 3], bindings()).is_err());
        p.instructions[2].opcode = 190;
        assert!(dispatch(&p, [1; 3], bindings()).is_err());
        p.instructions[2].opcode = 30;
        assert!(dispatch(&p, [1; 3], bindings()).is_err());
    }
}
