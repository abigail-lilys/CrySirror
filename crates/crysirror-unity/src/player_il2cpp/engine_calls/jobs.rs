// SPDX-License-Identifier: MPL-2.0
//! IL2CPP producers own native pointers in the guest address space. Invoke
//! their original ExecuteJobFunction there, on a single synchronous worker.
//! Never pass JobDataPtr or StartEndIndex to the host CLR's memory manager.
use super::*;

#[derive(Clone, Copy)]
struct Producer {
    delegate: Handle,
    invoke: u64,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct Scheduler {
    producers: HashMap<u64, Producer>,
    active: Vec<u64>,
}

fn error(s: &str) -> Stop {
    Stop::Error(format!("IL2CPP Jobs: {s}"))
}

pub(super) fn handler(sig: &str) -> Option<CustomHandler> {
    let name = sig.strip_prefix("Unity.Jobs.LowLevel.Unsafe.JobsUtility::")?;
    Some(match name {
        "CreateJobReflectionData(System.Type,System.Type,System.Object,System.Object,System.Object)" => {
            Rc::new(register)
        }
        "ScheduleParallelFor_Injected(Unity.Jobs.LowLevel.Unsafe.JobsUtility/JobScheduleParameters&,System.Int32,System.Int32,Unity.Jobs.JobHandle&)" => {
            Rc::new(|b| schedule(b, true))
        }
        "Schedule_Injected(Unity.Jobs.LowLevel.Unsafe.JobsUtility/JobScheduleParameters&,Unity.Jobs.JobHandle&)" => {
            Rc::new(|b| schedule(b, false))
        }
        "GetWorkStealingRange(Unity.Jobs.LowLevel.Unsafe.JobRanges&,System.Int32,System.Int32&,System.Int32&)" => {
            Rc::new(steal)
        }
        "get_IsExecutingJob()" => {
            Rc::new(|b| Ok(Out::Ret(u64::from(!b.jobs.borrow().active.is_empty()))))
        }
        _ => return None,
    })
}

/// Validate the complete Win64 value layout before accepting the schedule ABI.
fn validate(g: &Il2Cpp, m: &mut Machine) -> Res<()> {
    let header = g.object_header_size(m)?;
    for (ty, size, fields) in [
        (
            "Unity.Jobs.LowLevel.Unsafe.JobsUtility/JobScheduleParameters",
            40,
            &[
                ("Dependency", 0),
                ("ScheduleMode", 16),
                ("ReflectionData", 24),
                ("JobDataPtr", 32),
            ][..],
        ),
        (
            "Unity.Jobs.LowLevel.Unsafe.JobRanges",
            32,
            &[
                ("BatchSize", 0),
                ("NumJobs", 4),
                ("TotalIterationCount", 8),
                ("NumPhases", 12),
                ("StartEndIndex", 16),
                ("PhaseData", 24),
            ][..],
        ),
        (
            "Unity.Jobs.JobHandle",
            16,
            &[("jobGroup", 0), ("version", 8)][..],
        ),
    ] {
        let c = guest_class_by_name(g, m, ty)?.ok_or_else(|| error(ty))?;
        let actual = g.fields(m, c)?;
        if g.class_value_size(m, c)?.0 != size
            || !fields.iter().all(|&(name, off)| {
                actual.iter().any(|f| {
                    f.name == name && f.flags & 16 == 0 && u64::from(f.offset) == header + off
                })
            })
        {
            return Err(error(&format!("unexpected {ty} layout")));
        }
    }
    Ok(())
}

fn register(b: &GuestBridge) -> Res<Out> {
    let mut m = b.machine.borrow_mut();
    let g = &b.guest;
    if b.jobs.borrow().producers.is_empty() {
        validate(g, &mut m)?;
    }
    let (ty, user, delegate) = (m.arg(0)?, m.arg(1)?, m.arg(2)?);
    if ty == 0 || user == 0 || delegate == 0 || m.arg(3)? != 0 || m.arg(4)? != 0 {
        return Err(error("expected one producer and concrete job types"));
    }
    let class = g
        .class_from_system_type(&mut m, ty)?
        .ok_or_else(|| error("job type"))?;
    if !g.class_is_valuetype(&mut m, class)? {
        return Err(error("expected value job data"));
    }
    let bytes = g.class_value_size(&mut m, class)?.0 as usize;
    let fun = g.class_of(&mut m, delegate)?;
    let invoke = g
        .method_in_hierarchy(&mut m, fun, "Invoke", 5)?
        .ok_or_else(|| error("producer must take job data, two pointers, ranges and index"))?;
    let handle = g.retain(&mut m, delegate)?;
    let key = match m.alloc(8) {
        Ok(p) => p,
        Err(e) => {
            g.release(&mut m, handle)?;
            return Err(e);
        }
    };
    b.jobs.borrow_mut().producers.insert(
        key,
        Producer {
            delegate: handle,
            invoke,
            bytes,
        },
    );
    Ok(Out::Ret(key))
}

fn prepare(m: &mut Machine, length: i32, batch: i32, data: u64, size: usize) -> Res<u64> {
    if length < 0 || batch < 0 || size == 0 || data == 0 {
        return Err(error("invalid job or range"));
    }
    let copy = m.read(data, size)?;
    let base = m.alloc(48 + size as u64)?;
    let result = (|| {
        m.w32(base, batch.max(1) as u32)?;
        m.w32(base + 4, 1)?;
        m.w32(base + 8, length as u32)?;
        m.w32(base + 12, 1)?;
        m.w64(base + 16, base + 32)?;
        m.w64(base + 24, 0)?;
        m.w32(base + 32, 0)?;
        m.w32(base + 36, length as u32)?;
        m.write(base + 48, &copy)?;
        Ok(base)
    })();
    if result.is_err() {
        m.dealloc(base);
    }
    result
}

fn schedule(b: &GuestBridge, parallel: bool) -> Res<Out> {
    let (p, delegate, base, out) = {
        let mut m = b.machine.borrow_mut();
        let params = m.arg(0)?;
        let (length, batch, out) = if parallel {
            (m.arg(1)? as i32, m.arg(2)? as i32, m.arg(3)?)
        } else {
            (1, 1, m.arg(1)?)
        };
        if m.r64(params)? != 0 {
            return Err(error("unresolved job dependency"));
        }
        let mode = m.r32(params + 16)?;
        if b.trace_calls && parallel {
            eprintln!("unity parallel job: mode={mode} length={length} batch={batch}");
        }
        if mode > 2 {
            return Err(error("unknown schedule mode"));
        }
        let key = m.r64(params + 24)?;
        let data = m.r64(params + 32)?;
        let p = *b
            .jobs
            .borrow()
            .producers
            .get(&key)
            .ok_or_else(|| error("unknown reflection data"))?;
        let delegate = b.guest.target(&mut m, p.delegate)?;
        let base = prepare(&mut m, length, batch, data, p.bytes)?;
        (p, delegate, base, out)
    };
    b.jobs.borrow_mut().active.push(base);
    // il2cpp_runtime_invoke expects pointers to storage for by-ref values.
    let result = b.invoke_guest_reentrant(
        p.invoke,
        delegate,
        &[
            InvokeArg::Object(base + 48),
            InvokeArg::Value(&[0; 8]),
            InvokeArg::Value(&[0; 8]),
            InvokeArg::Object(base),
            InvokeArg::Value(&[0; 4]),
        ],
    );
    b.jobs.borrow_mut().active.pop();
    let mut m = b.machine.borrow_mut();
    m.dealloc(base);
    match result? {
        Outcome::Threw { class, message } => Err(error(&format!("producer {class}: {message}"))),
        Outcome::Returned(_) => {
            m.write(out, &[0; 16])?;
            Ok(Out::Ret(0))
        }
    }
}

fn claim(m: &mut Machine, base: u64, ranges: u64, worker: u32, begin: u64, end: u64) -> Res<Out> {
    let pair = m.r64(ranges + 16)?;
    if worker != 0 || pair != base + 32 {
        return Err(error("foreign job range"));
    }
    let start = m.r32(pair)?;
    let limit = m.r32(pair + 4)?;
    if start >= limit {
        return Ok(Out::Ret(0));
    }
    m.w32(begin, start)?;
    m.w32(end, limit)?;
    m.w32(pair, limit)?;
    Ok(Out::Ret(1))
}

fn steal(b: &GuestBridge) -> Res<Out> {
    let base = *b
        .jobs
        .borrow()
        .active
        .last()
        .ok_or_else(|| error("range outside producer"))?;
    let mut m = b.machine.borrow_mut();
    let (ranges, worker, begin, end) = (m.arg(0)?, m.arg(1)? as u32, m.arg(2)?, m.arg(3)?);
    claim(&mut m, base, ranges, worker, begin, end)
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_producer(&self, receiver: u64) -> Res<()> {
        let (buffer, original, delegate) = {
            let mut m = self.machine.borrow_mut();
            let buffer = m.alloc(128)?;
            let data = buffer + 48;
            let out = buffer + 64;
            let key = buffer + 100;
            m.write(buffer, &[0; 128])?;
            m.w64(buffer + 24, key)?;
            m.w64(buffer + 32, data)?;
            m.w64(data, buffer + 88)?;
            m.w32(data + 8, 77)?;
            m.write(out, &[0xff; 16])?;
            assert!(prepare(&mut m, -1, 8, data, 16).is_err());
            for length in [0, 71] {
                let base = prepare(&mut m, length, 8, data, 16)?;
                assert!(claim(&mut m, base, base, 1, out, out + 4).is_err());
                assert!(
                    matches!(claim(&mut m,base,base,0,out,out+4)?,Out::Ret(r) if r == u64::from(length!=0))
                );
                assert!(matches!(
                    claim(&mut m, base, base, 0, out, out + 4)?,
                    Out::Ret(0)
                ));
                if length > 0 {
                    assert_eq!((m.r32(out)?, m.r32(out + 4)?), (0, 71));
                }
                m.dealloc(base);
            }
            // Guest runtime_invoke reads the native range and writes its
            // count through the pointer in the job copy, then mutates only
            // the copy's second field. The caller's job must not be aliased.
            let entry = m.region(4096)?;
            m.write(
                entry,
                &[
                    0x49, 0x8b, 0x40, 0x18, // mov rax,[r8+24]
                    0x8b, 0x48, 0x08, // mov ecx,[rax+8]
                    0x49, 0x8b, 0x00, // mov rax,[r8]
                    0x48, 0x8b, 0x10, // mov rdx,[rax]
                    0x89, 0x0a, // mov [rdx],ecx
                    0x89, 0x48, 0x08, // mov [rax+8],ecx
                    0x31, 0xc0, 0x49, 0x89, 0x01, 0xc3, // xor eax,eax / mov [r9],rax / ret
                ],
            )?;
            m.executable(entry, 4096)?;
            let original = m
                .exports
                .insert("il2cpp_runtime_invoke".into(), entry)
                .unwrap();
            let delegate = self.guest.retain(&mut m, receiver)?;
            self.jobs.borrow_mut().producers.insert(
                key,
                Producer {
                    delegate,
                    invoke: entry,
                    bytes: 16,
                },
            );
            for (reg, value) in [(10, buffer), (2, 123), (8, 8), (9, out)] {
                m.set(reg, value);
            }
            (buffer, original, delegate)
        };
        schedule(self, true)?;
        let mut m = self.machine.borrow_mut();
        m.exports.insert("il2cpp_runtime_invoke".into(), original);
        assert_eq!(m.r32(buffer + 88)?, 123);
        assert_eq!(m.r32(buffer + 56)?, 77);
        assert_eq!(m.read(buffer + 64, 16)?, [0; 16]);
        assert!(self.jobs.borrow().active.is_empty());
        self.jobs.borrow_mut().producers.remove(&(buffer + 100));
        self.guest.release(&mut m, delegate)?;
        m.dealloc(buffer);
        Ok(())
    }
}
