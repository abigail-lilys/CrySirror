// SPDX-License-Identifier: MPL-2.0
//! Each lane runs to its next barrier on the dispatch's private storage.
//! A read, conditional update and original-value return are indivisible.
use super::*;

fn buffer_word(buffer: &mut Buffer, stride: u32, address: Vec4) -> Result<Option<&mut u32>> {
    let byte = if stride == 0 {
        u64::from(address[0])
    } else {
        ensure!(address[1] < stride, "atomic byte offset exceeds stride");
        u64::from(address[0]) * u64::from(stride) + u64::from(address[1])
    };
    ensure!(byte % 4 == 0, "unaligned atomic access");
    Ok(usize::try_from(byte / 4)
        .ok()
        .and_then(|i| buffer.data.get_mut(i)))
}

pub(super) fn execute(
    t: &mut Thread<'_>,
    op: u32,
    o: &[Operand],
    l: &Layout,
    outputs: &mut BTreeMap<u32, Buffer>,
    counters: &mut BTreeMap<u32, u32>,
    shared: &mut BTreeMap<u32, Buffer>,
    images: &mut Images,
) -> Result<()> {
    if matches!(op, 178 | 179) {
        let reg = &o[1];
        ensure!(
            reg.ty == Reg::Uav && l.outputs.get(&reg.reg()).is_some_and(|&stride| stride != 0),
            "expected structured UAV counter"
        );
        let counter = counters
            .get_mut(&reg.reg())
            .context("missing UAV counter")?;
        let index = if op == 178 {
            let prior = *counter;
            *counter = counter.wrapping_add(1);
            prior
        } else {
            *counter = counter.wrapping_sub(1);
            *counter
        };
        return t.write(&o[0], [index; 4]);
    }
    let returns = op >= 180;
    let args = &o[usize::from(returns)..];
    let dest = &args[0];
    let slot = dest.reg();
    let address = t.read(&args[1])?;
    let src = t.read(&args[2])?[0];
    let compare = if args.len() == 4 {
        t.read(&args[3])?[0]
    } else {
        0
    };
    let target = match dest.ty {
        Reg::ThreadGroupSharedMemory => {
            let stride = l.plan.stride(slot)?;
            let data = shared
                .get_mut(&slot)
                .context("unknown atomic group register")?;
            Some(buffer_word(data, stride, address)?.context("atomic group address out of range")?)
        }
        Reg::Uav => {
            if let Some(&stride) = l.outputs.get(&slot) {
                buffer_word(
                    outputs.get_mut(&slot).context("unknown atomic UAV")?,
                    stride,
                    address,
                )?
            } else {
                l.images.atomic(images, slot, address)?
            }
        }
        _ => bail!("atomic operation requires group memory or UAV"),
    };
    let old = if let Some(word) = target {
        let old = *word;
        *word = match op {
            169 | 181 => old & src,
            170 | 182 => old | src,
            171 | 183 => old ^ src,
            172 | 185 => {
                if old == src {
                    compare
                } else {
                    old
                }
            }
            173 | 180 => old.wrapping_add(src),
            174 | 186 => (old as i32).max(src as i32) as u32,
            175 | 187 => (old as i32).min(src as i32) as u32,
            176 | 188 => old.max(src),
            177 | 189 => old.min(src),
            184 => src,
            _ => bail!("invalid atomic opcode"),
        };
        old
    } else {
        0
    };
    if returns {
        t.write(&o[0], [old; 4])?;
    }
    Ok(())
}
