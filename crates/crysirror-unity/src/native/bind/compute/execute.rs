// SPDX-License-Identifier: MPL-2.0
//! Unity's serialized resource tables map property names to DXBC slots.
//! Work on private snapshots; missing bindings and unsupported instructions
//! cannot leak partially written results into a managed or mesh buffer.
use super::kernel::{name, platform, record, select, table};
use super::*;
use crate::managed::{Fields, Value as M};
use crysirror_dxbc::compute as cs;

pub(super) fn groups(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<[u32; 3]> {
    match a {
        [_, _, x, y, z] => Ok([index(x)? as u32, index(y)? as u32, index(z)? as u32]),
        [_, _, value, offset] => {
            let offset = index(offset)?;
            if offset % 4 != 0 {
                return Err(host("unaligned indirect dispatch arguments"));
            }
            let b = lookup(e, vm, value)?;
            let bytes = vm.read_native(range(b, offset, 12)?, 12)?;
            Ok(std::array::from_fn(|i| {
                u32::from_le_bytes(bytes.as_chunks::<4>().0[i])
            }))
        }
        _ => Err(host("invalid Dispatch arguments")),
    }
}

fn number(f: &Fields, key: &str) -> R<usize> {
    f.int(key)
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| host(format!("missing or invalid {key}")))
}
fn slot(f: &Fields) -> R<u32> {
    u32::try_from(number(f, "bindPoint")?).map_err(|_| host("invalid slot"))
}
fn label(f: &Fields) -> R<&str> {
    name(f).ok_or_else(|| host("missing resource name"))
}

fn sampler(filter: i64, u: i64, v: i64) -> R<cs::Sampler> {
    use cs::{AddressMode, Filter};
    let filter = match filter {
        0 => Filter::Point,
        1 => Filter::Bilinear,
        2 => Filter::Trilinear,
        _ => return Err(host("invalid compute texture filter")),
    };
    let address = |mode| match mode {
        0 => Ok(AddressMode::Repeat),
        1 => Ok(AddressMode::Clamp),
        2 => Ok(AddressMode::Mirror),
        3 => Ok(AddressMode::MirrorOnce),
        _ => Err(host("invalid compute texture address mode")),
    };
    Ok(cs::Sampler {
        filter,
        u: address(u)?,
        v: address(v)?,
    })
}

fn inline_sampler(bits: i64) -> R<cs::Sampler> {
    // Two-bit fields for filter, U, V and W. 0x55 is linear clamp.
    // Reject comparison/extended states rather than treating them as color.
    if !(0..=255).contains(&bits) {
        return Err(host("unsupported compute sampler flags"));
    }
    sampler(bits & 3, (bits >> 2) & 3, (bits >> 4) & 3)
}

struct Kernel {
    samplers: BTreeMap<u32, cs::Sampler>,
    texture_samplers: BTreeMap<u32, u32>,
    program: crysirror_dxbc::Program,
    cb: Vec<(u32, Fields)>,
    views: Vec<(bool, u32, String)>,
    images: Vec<(bool, u32, String, i64)>,
}

fn load(f: &Fields, k: usize, local: &[String], global: &[String]) -> R<Kernel> {
    let p = platform(f).ok_or_else(|| host("compute platform"))?;
    let parent = table(f)
        .and_then(|a| a.get(k))
        .and_then(record)
        .ok_or_else(|| host("missing kernel"))?;
    let v = select(parent, local, global).ok_or_else(|| host("missing kernel variant"))?;
    let Some(M::Bytes(code)) = v.get("code") else {
        return Err(host("missing kernel code"));
    };
    let start = code
        .windows(4)
        .position(|x| x == b"DXBC")
        .ok_or_else(|| host("expected DXBC kernel"))?;
    let program = crysirror_dxbc::Shader::parse(&code[start..])
        .map_err(|err| host(err.to_string()))?
        .program;
    let mut samplers = BTreeMap::new();
    let mut texture_samplers = BTreeMap::new();
    for row in v.array("builtinSamplers").unwrap_or_default() {
        let r = record(row).ok_or_else(|| host("invalid compute sampler"))?;
        let state = inline_sampler(
            r.int("sampler")
                .ok_or_else(|| host("missing sampler state"))?,
        )?;
        if samplers.insert(slot(r)?, state).is_some() {
            return Err(host("duplicate inline sampler"));
        }
    }
    let mut views = vec![];
    let mut images = Vec::new();
    for (out, key) in [
        (false, "textures"),
        (false, "inBuffers"),
        (true, "outBuffers"),
    ] {
        for row in v.array(key).unwrap_or_default() {
            let r = record(row).ok_or_else(|| host("buffer binding"))?;
            // Unity serializes writable textures in outBuffers alongside
            // structured buffers. Check the DXBC declaration for that slot.
            let slot = slot(r)?;
            let typed = program.instructions.iter().any(|i| {
                i.opcode == if out { 156 } else { 88 }
                    && i.operands.first().is_some_and(|v| v.reg() == slot)
            });
            if typed && matches!(r.int("texDimension"), Some(2 | 5)) {
                if !out && let Some(index) = r.int("samplerBindPoint").filter(|&n| n >= 0) {
                    texture_samplers.insert(
                        slot,
                        u32::try_from(index).map_err(|_| host("invalid texture sampler slot"))?,
                    );
                }
                images.push((
                    out,
                    slot,
                    label(r)?.to_owned(),
                    r.int("texDimension").unwrap(),
                ));
            } else if key == "textures" {
                return Err(host("unsupported compute texture declaration"));
            } else {
                views.push((out, slot, label(r)?.to_owned()));
            }
        }
    }
    let mut cb = vec![];
    let desc = p.array("constantBuffers").unwrap_or_default();
    for (i, r) in v.array("cbs").unwrap_or_default().iter().enumerate() {
        let r = record(r).ok_or_else(|| host("constant binding"))?;
        let key = label(r)?;
        let layout = if let Some(indices) = v.array("cbVariantIndices").filter(|a| !a.is_empty()) {
            let Some(M::Int(index)) = indices.get(i) else {
                return Err(host("constant variant index"));
            };
            usize::try_from(*index)
                .ok()
                .and_then(|n| desc.get(n))
                .and_then(record)
                .filter(|x| name(x) == Some(key))
        } else {
            desc.iter()
                .filter_map(record)
                .find(|x| name(x) == Some(key))
        };
        cb.push((
            slot(r)?,
            layout
                .ok_or_else(|| host("missing constant layout"))?
                .clone(),
        ));
    }
    Ok(Kernel {
        samplers,
        texture_samplers,
        program,
        views,
        cb,
        images,
    })
}

fn constants(e: &Engine, vm: &mut Runtime, id: i32, f: &Fields) -> R<Vec<u32>> {
    let size = number(f, "byteSize")?;
    if size > 65536 || size % 4 != 0 {
        return Err(host("invalid constant buffer size"));
    }
    let mut g = e.gfx()?;
    let key = label(f)?;
    let pid = g.property_id(key);
    if let Some(mut r) = g
        .compute_constants
        .get(&(id, pid))
        .or_else(|| g.global_constants.get(key))
        .copied()
    {
        drop(g);
        if r.size == 0 || r.size > size {
            r.size = size
        }
        let mut data = words(e, vm, r)?.ok_or_else(|| host("released constant buffer"))?;
        data.resize(size / 4, 0);
        return Ok(data);
    }
    let mut data = vec![0; size / 4];
    for p in f.array("params").unwrap_or_default() {
        let p = record(p).ok_or_else(|| host("constant descriptor"))?;
        let prop = label(p)?;
        let key = g.property_id(prop).to_string();
        let offset = number(p, "offset")?;
        if offset % 4 != 0 {
            return Err(host("unaligned constant"));
        }
        let value = g.compute_params.get(&id).and_then(|m| m.get(&key));
        let vals: Vec<u32> = match value {
            Some(M::Int(n)) => vec![*n as u32],
            Some(M::Float(x)) => vec![(*x as f32).to_bits()],
            Some(M::Floats(v)) => v.iter().map(|x| x.to_bits()).collect(),
            Some(M::Bytes(v)) => v
                .as_chunks::<4>()
                .0
                .iter()
                .map(|w| u32::from_le_bytes(*w))
                .collect(),
            None if g.global_integers.contains_key(prop) => vec![g.global_integers[prop] as u32],
            None if g.global_floats.contains_key(prop) => vec![g.global_floats[prop].to_bits()],
            None if g.global_vectors.contains_key(prop) => {
                g.global_vectors[prop].to_array().map(f32::to_bits).to_vec()
            }
            None => continue,
            _ => return Err(host("invalid compute parameter")),
        };
        let rows = number(p, "rowCount")?;
        let cols = number(p, "colCount")?;
        if !(1..=4).contains(&rows) || !(1..=4).contains(&cols) {
            return Err(host("constant dimensions"));
        }
        let n = number(p, "arraySize")?.max(1).min(16384);
        for (i, word) in vals.into_iter().take(rows * cols * n).enumerate() {
            let dst = offset / 4 + 4 * (i / cols) + i % cols;
            *data
                .get_mut(dst)
                .ok_or_else(|| host("constant outside layout"))? = word;
        }
    }
    Ok(data)
}

pub(super) fn run(e: &Engine, vm: &mut Runtime, id: i32, k: i32, groups: [u32; 3]) -> R<()> {
    let (local, global) = {
        let g = e.gfx()?;
        (
            g.compute_keywords.get(&id).cloned().unwrap_or_default(),
            g.global_keywords.clone(),
        )
    };
    let kernel = props::with_fields(e, id, |f, _| load(f, k as usize, &local, &global))??;
    let mut bindings = cs::Bindings::default();
    for (slot, layout) in kernel.cb {
        bindings
            .constants
            .insert(slot, constants(e, vm, id, &layout)?);
    }
    let mut publish = BTreeMap::new();
    let mut used = BTreeMap::new();
    let mut budget = 128usize << 20;
    for (out, slot, key) in kernel.views {
        let handle = {
            let mut g = e.gfx()?;
            let pid = g.property_id(&key);
            match g
                .compute_params
                .get(&id)
                .and_then(|m| m.get(&format!("{k}.{pid}")))
            {
                Some(M::Int(n)) => *n as isize,
                _ => g.global_buffers.get(&key).copied().unwrap_or(0),
            }
        };
        let b = buffers(e)?
            .get(&handle)
            .copied()
            .ok_or_else(|| host(format!("unbound buffer {key}")))?;
        if used.insert(b.base, out).is_some_and(|prev| prev || out) {
            return Err(host("overlapping compute views"));
        }
        let size = b
            .count
            .checked_mul(b.stride)
            .ok_or_else(|| host("buffer size"))?;
        budget = budget
            .checked_sub(size)
            .ok_or_else(|| host("software dispatch scratch limit"))?;
        let data = vm.read_native(b.base, size)?;
        let buf = cs::Buffer {
            stride: b.stride,
            data: data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| u32::from_le_bytes(*v))
                .collect(),
        };
        let slots = if out {
            if b.counted {
                bindings.counters.insert(slot, b.counter);
            }
            publish.insert(slot, (handle, b));
            &mut bindings.outputs
        } else {
            &mut bindings.inputs
        };
        if slots.insert(slot, buf).is_some() {
            return Err(host("duplicate buffer slot"));
        }
    }
    let mut images = cs::Images {
        samplers: kernel.samplers,
        ..Default::default()
    };
    let mut destinations = BTreeMap::new();
    // A read-only SRV covers all mips. A typed UAV only covers its
    // selected mip, so one dispatch may generate several levels.
    let mut aliases = BTreeMap::<i32, (bool, std::collections::BTreeSet<i32>)>::new();
    for (out, slot, key, dim) in kernel.images {
        let view = textures::View::resolve(e, id, k, &key, dim, out)?;
        let (texture, mip) = view.resource();
        if !out && let Some(&index) = kernel.texture_samplers.get(&slot) {
            let prop = |key, default| props::get_num(e, texture, key, default).map(|n| n as i64);
            let state = sampler(
                prop("m_TextureSettings.m_FilterMode", 1.)?,
                prop("m_TextureSettings.m_WrapU", 0.)?,
                prop("m_TextureSettings.m_WrapV", 0.)?,
            )?;
            if images.samplers.insert(index, state).is_some() {
                return Err(host("conflicting compute sampler slot"));
            }
        }
        let (writable, levels) = aliases
            .entry(texture)
            .or_insert_with(|| (out, Default::default()));
        if *writable != out || (out && !levels.insert(mip)) {
            return Err(host("overlapping compute texture views"));
        }
        let data = view.snapshot(e, out, &mut budget)?;
        let map = if out {
            destinations.insert(slot, view);
            &mut images.outputs
        } else {
            &mut images.inputs
        };
        if map.insert(slot, data).is_some() {
            return Err(host("duplicate compute texture slot"));
        }
    }
    let results = cs::dispatch_resources(&kernel.program, groups, bindings, images)
        .map_err(|err| host(err.to_string()))?;
    for (slot, buf) in results.buffers {
        let (_, b) = publish[&slot];
        for (i, chunk) in buf.data.chunks(16384).enumerate() {
            let data = chunk
                .iter()
                .copied()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            vm.write_native(b.base + i * 65536, &data)?;
        }
        written(e, vm, b)?;
    }
    for (slot, counter) in results.counters {
        let (handle, _) = publish[&slot];
        buffers(e)?
            .get_mut(&handle)
            .ok_or_else(|| host("released counter UAV"))?
            .counter = counter;
    }
    for (slot, image) in results.images {
        destinations
            .remove(&slot)
            .ok_or_else(|| host("missing image destination"))?
            .publish(e, image)?;
    }
    Ok(())
}
