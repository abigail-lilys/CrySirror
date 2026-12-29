// SPDX-License-Identifier: MPL-2.0
//! NativeArray memory is dereferenced by guest machine code, including on
//! the stack. It cannot be backed by a CLR pin or a Rust process address.
use super::*;

#[derive(Default)]
pub(super) struct Buffers {
    blocks: std::collections::BTreeMap<u64, Block>,
    serial: u64,
    pins: HashSet<u64>,
}

struct Block {
    base: u64,
    label: i32,
    len: u64,
    serial: u64,
}

// A NativeSlice may begin inside a persistent allocation. The address alone
// cannot identify it across deferred command execution and allocator reuse.
pub(crate) fn guest_buffer_serial(
    engine: &crate::native::Engine,
    at: usize,
    len: usize,
) -> crate::native::R<Option<u64>> {
    let Some(b) = ACTIVE_BRIDGE.with(|s| s.borrow().clone()) else {
        return Ok(None);
    };
    if !std::ptr::eq(engine, b.engine.as_ref()) {
        return Ok(None);
    }
    let blocks = b.buffers.borrow();
    let at = at as u64;
    let Some((&start, block)) = blocks.blocks.range(..=at).next_back() else {
        return Err(crate::native::host("unknown IL2CPP NativeArray allocation"));
    };
    if (at - start)
        .checked_add(len as u64)
        .is_none_or(|end| end > block.len)
    {
        return Err(crate::native::host(
            "IL2CPP NativeArray destination out of range",
        ));
    }
    Ok(Some(block.serial))
}

fn err(message: &str) -> Stop {
    Stop::Error(format!("UnsafeUtility: {message}"))
}

pub(crate) fn expire_guest_temp(engine: &crate::native::Engine) {
    let Some(b) = ACTIVE_BRIDGE.with(|s| s.borrow().clone()) else {
        return;
    };
    if !std::ptr::eq(engine, b.engine.as_ref()) {
        return;
    }
    let mut m = b.machine.borrow_mut();
    b.buffers.borrow_mut().blocks.retain(|_, block| {
        if block.label == 2 {
            m.dealloc(block.base);
            false
        } else {
            true
        }
    });
}

impl Buffers {
    fn allocate(
        &mut self,
        m: &mut Machine,
        len: u64,
        alignment: i32,
        label: i32,
        domain: bool,
    ) -> Res<u64> {
        if !matches!(label, 2..=4) && !(domain && label == 6) {
            return Ok(0);
        }
        let align = u64::try_from(alignment)
            .map_err(|_| err("negative alignment"))?
            .max(16);
        if !align.is_power_of_two() {
            return Err(err("alignment is not a power of two"));
        }
        let size = len
            .max(1)
            .checked_add(align - 1)
            .filter(|&n| n <= i32::MAX as u64)
            .ok_or_else(|| err("allocation size overflow"))?;
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| err("allocation serial overflow"))?;
        let base = m.alloc(size)?;
        let address = (base + align - 1) & !(align - 1);
        self.blocks.insert(
            address,
            Block {
                base,
                label,
                len,
                serial: self.serial,
            },
        );
        Ok(address)
    }
    fn free(&mut self, m: &mut Machine, address: u64, label: i32) -> Res<()> {
        if address == 0 {
            return Ok(());
        }
        let &Block {
            base, label: owner, ..
        } = self
            .blocks
            .get(&address)
            .ok_or_else(|| err("unknown allocation"))?;
        if owner != label {
            return Err(err("allocator mismatch"));
        }
        if !m.dealloc(base) {
            return Err(err("guest allocation already released"));
        }
        self.blocks.remove(&address);
        Ok(())
    }
}

fn chunks(
    m: &mut Machine,
    dst: u64,
    src: u64,
    len: u64,
    fill: Option<u8>,
    compare: bool,
) -> Res<u64> {
    if len > i64::MAX as u64 || dst.checked_add(len).is_none() || src.checked_add(len).is_none() {
        return Err(err("invalid range"));
    }
    let backwards = !compare && fill.is_none() && dst > src && dst - src < len;
    let mut at = 0;
    while at < len {
        let n = (len - at).min(16384);
        let offset = if backwards { len - at - n } else { at };
        let data = match fill {
            Some(byte) => vec![byte; n as usize],
            None => m.read(src + offset, n as usize)?,
        };
        if compare {
            let a = m.read(dst + offset, n as usize)?;
            if let Some((x, y)) = a.iter().zip(&data).find(|(x, y)| x != y) {
                return Ok((i32::from(*x) - i32::from(*y)) as u32 as u64);
            }
        } else {
            m.write(dst + offset, &data)?;
        }
        at += n;
    }
    Ok(0)
}

fn strided(m: &mut Machine, d: u64, ds: i32, s: u64, ss: i32, width: i32, count: i32) -> Res<()> {
    if width < 0 || count < 0 {
        return Err(err("negative copy extent"));
    }
    if width == 0 || count == 0 {
        return Ok(());
    }
    let addr = |base: u64, stride: i32, i: i32| {
        base.checked_add_signed(i64::from(stride) * i64::from(i))
            .ok_or_else(|| err("strided pointer overflow"))
    };
    if ds == width && ss == width {
        chunks(m, d, s, width as u64 * count as u64, None, false)?;
    } else {
        for i in 0..count {
            chunks(
                m,
                addr(d, ds, i)?,
                addr(s, ss, i)?,
                width as u64,
                None,
                false,
            )?;
        }
    }
    Ok(())
}

pub(super) fn handler(signature: &str) -> Option<CustomHandler> {
    let method = signature.split_once("::")?.1;
    let op: fn(&GuestBridge, &mut Machine) -> Res<u64> = match method {
        "Malloc(System.Int64,System.Int32,Unity.Collections.Allocator)" => |b, m| {
            let (n, align, label) = (m.arg(0)?, m.arg(1)? as i32, m.arg(2)? as i32);
            b.buffers
                .borrow_mut()
                .allocate(m, n, align, label, b.engine.since(6000, 0))
        },
        "Free(System.Void*,Unity.Collections.Allocator)" => |b, m| {
            let (ptr, label) = (m.arg(0)?, m.arg(1)? as i32);
            b.buffers.borrow_mut().free(m, ptr, label)?;
            Ok(0)
        },
        "MemCpy(System.Void*,System.Void*,System.Int64)"
        | "MemMove(System.Void*,System.Void*,System.Int64)" => |_, m| {
            let (d, s, n) = (m.arg(0)?, m.arg(1)?, m.arg(2)?);
            chunks(m, d, s, n, None, false)
        },
        "MemSet(System.Void*,System.Byte,System.Int64)" => |_, m| {
            let (d, b, n) = (m.arg(0)?, m.arg(1)? as u8, m.arg(2)?);
            chunks(m, d, 0, n, Some(b), false)
        },
        "MemCmp(System.Void*,System.Void*,System.Int64)" => |_, m| {
            let (a, b, n) = (m.arg(0)?, m.arg(1)?, m.arg(2)?);
            chunks(m, a, b, n, None, true)
        },
        "MemCpyReplicate(System.Void*,System.Void*,System.Int32,System.Int32)" => |_, m| {
            let (d, s, w, n) = (m.arg(0)?, m.arg(1)?, m.arg(2)? as i32, m.arg(3)? as i32);
            strided(m, d, w, s, 0, w, n)?;
            Ok(0)
        },
        "MemCpyStride(System.Void*,System.Int32,System.Void*,System.Int32,System.Int32,System.Int32)" => {
            |_, m| {
                let (d, ds, s, ss, w, n) = (
                    m.arg(0)?,
                    m.arg(1)? as i32,
                    m.arg(2)?,
                    m.arg(3)? as i32,
                    m.arg(4)? as i32,
                    m.arg(5)? as i32,
                );
                strided(m, d, ds, s, ss, w, n)?;
                Ok(0)
            }
        }
        "PinSystemArrayAndGetAddress(System.Object,System.UInt64&)" => |b, m| {
            let (array, out) = (m.arg(0)?, m.arg(1)?);
            if array == 0 || out == 0 {
                return Err(err("missing array or pin target"));
            }
            let class = b.guest.class_of(m, array)?;
            if b.guest.class_element_class(m, class)? == 0 {
                return Err(err("pin target must be an array"));
            }
            let (data, _, _) = b.guest.array(m, array)?;
            let create = Il2Cpp::export_addr(m, "il2cpp_gchandle_new")?;
            let h = m.call(create, &[array, 1])?;
            if h == 0 {
                return Err(err("pin failed"));
            }
            if let Err(error) = m.w64(out, h) {
                let release = Il2Cpp::export_addr(m, "il2cpp_gchandle_free")?;
                m.call(release, &[h])?;
                return Err(error);
            }
            b.buffers.borrow_mut().pins.insert(h);
            Ok(data)
        },
        "ReleaseGCObject(System.UInt64)" => |b, m| {
            let handle = m.arg(0)?;
            if !b.buffers.borrow().pins.contains(&handle) {
                return Err(err("unknown pin"));
            }
            let release = Il2Cpp::export_addr(m, "il2cpp_gchandle_free")?;
            m.call(release, &[handle])?;
            b.buffers.borrow_mut().pins.remove(&handle);
            Ok(0)
        },
        _ => return None,
    };
    Some(Rc::new(move |b| {
        op(b, &mut b.machine.borrow_mut()).map(Out::Ret)
    }))
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_native_arrays(&self, array: u64) {
        let invoke = |method: &str, params: &[u64]| {
            let callback = handler(&format!(
                "Unity.Collections.LowLevel.Unsafe.UnsafeUtility::{method}"
            ))
            .unwrap();
            for (r, &value) in [10, 2, 8, 9].into_iter().zip(params) {
                self.machine.borrow_mut().set(r, value);
            }
            callback(self).map(|v| match v {
                Out::Ret(p) => p,
                _ => panic!("guest memory did not return"),
            })
        };
        let allocate = "Malloc(System.Int64,System.Int32,Unity.Collections.Allocator)";
        let free = "Free(System.Void*,Unity.Collections.Allocator)";
        let p = invoke(allocate, &[40000, 256, 4]).unwrap();
        assert_eq!(p % 256, 0);
        assert!(invoke(allocate, &[u64::MAX, 16, 4]).is_err());
        let q = invoke(allocate, &[16, 16, 2]).unwrap();
        invoke(
            "MemSet(System.Void*,System.Byte,System.Int64)",
            &[p, 0xaa, 40000],
        )
        .unwrap();
        self.machine
            .borrow_mut()
            .w32(p + 16382, 0x01234567)
            .unwrap();
        invoke(
            "MemMove(System.Void*,System.Void*,System.Int64)",
            &[p + 16, p, 35000],
        )
        .unwrap();
        assert_eq!(
            self.machine.borrow_mut().r32(p + 16398).unwrap(),
            0x01234567
        );
        invoke(
            "MemCpyReplicate(System.Void*,System.Void*,System.Int32,System.Int32)",
            &[q, p + 16398, 4, 4],
        )
        .unwrap();
        {
            let mut m = self.machine.borrow_mut();
            assert_eq!(m.r32(q + 12).unwrap(), 0x01234567);
            strided(&mut m, p, 2, q + 3, -1, 1, 4).unwrap();
            assert_eq!(
                m.read(p, 8).unwrap(),
                vec![1, 170, 35, 170, 69, 170, 103, 170]
            );
        }
        let pin = invoke(
            "PinSystemArrayAndGetAddress(System.Object,System.UInt64&)",
            &[array, q],
        )
        .unwrap();
        assert_eq!(pin, array + 32);
        let h = self.machine.borrow_mut().r64(q).unwrap();
        invoke("ReleaseGCObject(System.UInt64)", &[h]).unwrap();
        assert!(invoke("ReleaseGCObject(System.UInt64)", &[h]).is_err());
        expire_guest_temp(&self.engine);
        assert!(invoke(free, &[q, 2]).is_err());
        assert!(invoke(free, &[p, 2]).is_err());
        invoke(free, &[p, 4]).unwrap();
        assert!(self.buffers.borrow().blocks.is_empty());
    }
}
