// SPDX-License-Identifier: MPL-2.0
//! Linux x64 Baselib async file I/O, Unity 6000.7.0f1, 2c8ae60..2c8b6dd.
//! Async submission publishes a callback, not a completed read. The guest's
//! consumer invokes that callback (305bb50), which runs one operation in the
//! calling domain and posts a separate completion. No host pointer escapes.
use super::*;
use crysirror_core::service::{AssetReader, MemoryAssetReader};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const QUEUE: &str = "Unity.Baselib.LowLevel.Binding+Baselib_FileIO_EventQueue";
const ASYNC: &str = "Unity.Baselib.LowLevel.Binding+Baselib_FileIO_AsyncFile";
const CALLBACK: &str = "Unity.Baselib.LowLevel.Binding+EventQueueCallback";
const RECORD: usize = 72;
const REQUEST: usize = 24;

struct Event {
    kind: u32,
    tag: u64,
    result: Io<u64>,
}

impl Event {
    fn encode(&self) -> [u8; RECORD] {
        let mut bytes = [0; RECORD];
        bytes[..4].copy_from_slice(&self.kind.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.tag.to_le_bytes());
        match self.result {
            Ok(data) => bytes[64..].copy_from_slice(&data.to_le_bytes()),
            Err(code) => bytes[56..60].copy_from_slice(&code.to_le_bytes()),
        }
        bytes
    }
}

enum Work {
    Open(isize, Io<String>),
    Read {
        file: isize,
        tag: u64,
        offset: u64,
        dest: usize,
        len: u64,
    },
    Close(isize),
}

#[derive(Default)]
struct Queue {
    // None while active. Each shutdown semaphore permit wakes one dequeue.
    shutdown_permits: Option<u64>,
    ready: VecDeque<Event>,
    // The player drains open operations first, then high and normal priority.
    pending: [VecDeque<Work>; 3],
}

struct Stream {
    queue: isize,
    tag: u64,
    reader: Option<Arc<dyn AssetReader>>,
    outstanding: usize,
    closing: bool,
}

#[derive(Default)]
struct Domain {
    serial: isize,
    callback: Option<isize>,
    queues: BTreeMap<isize, Queue>,
    files: BTreeMap<isize, Stream>,
}

fn open(e: &Engine, vm: &mut Runtime, name: Io<String>) -> Io<Arc<dyn AssetReader>> {
    let path = File::open(e, name?, READ)?.source(e)?;
    match e.storage.open_read(&path) {
        Ok(reader) => Ok(reader),
        Err(crysirror_core::Error::Unsupported(_)) => {
            let bytes = read_image(&*e.storage, vm, &path).map_err(|_| IO)?;
            Ok(Arc::new(MemoryAssetReader(bytes.into())))
        }
        Err(_) => Err(IO),
    }
}

fn read(vm: &mut Runtime, stream: &Stream, offset: u64, dest: usize, len: u64) -> Io<u64> {
    let reader = stream.reader.as_ref().ok_or(ARG)?;
    if dest == 0 {
        return Err(ARG);
    }
    if offset > i64::MAX as u64 {
        return Err(IO);
    }
    let n = usize::try_from(len.min(reader.len().map_err(|_| IO)?.saturating_sub(offset)))
        .map_err(|_| MEMORY)?;
    if n == 0 {
        return Ok(0);
    }
    vm.check_owned_guest_range(dest, n).map_err(|_| ARG)?;
    let mut scratch = vec![0; n.min(64 * 1024)];
    let mut done = 0;
    while done < n {
        let count = (n - done).min(scratch.len());
        let got = reader
            .read_at(offset + done as u64, &mut scratch[..count])
            .map_err(|_| IO)?;
        if got == 0 {
            break;
        }
        vm.write_native(dest + done, &scratch[..got])
            .map_err(|_| ARG)?;
        done += got;
    }
    Ok(done as u64)
}

impl Queue {
    fn post(&mut self, queue: isize, callback: isize, priority: usize, work: Work) {
        self.pending[priority].push_back(work);
        self.ready.push_back(Event {
            kind: 1,
            tag: queue as u64,
            result: Ok(callback as u64),
        });
    }
}

impl Domain {
    fn id(&mut self) -> R<isize> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| host("Baselib handle overflow"))?;
        Ok(self.serial)
    }

    fn execute(&mut self, e: &Engine, vm: &mut Runtime, id: isize) -> R<Option<Value>> {
        let Some(q) = self.queues.get_mut(&id) else {
            return Err(host("expired Baselib file queue"));
        };
        let Some(work) = q.pending.iter_mut().find_map(VecDeque::pop_front) else {
            return Ok(None);
        };
        let (file, event) = match work {
            Work::Open(file, name) => {
                let stream = self
                    .files
                    .get_mut(&file)
                    .ok_or_else(|| host("expired async open"))?;
                let result = open(e, vm, name).and_then(|reader| {
                    let len = reader.len().map_err(|_| IO)?;
                    stream.reader = Some(reader);
                    Ok(len)
                });
                (
                    file,
                    Event {
                        kind: 2,
                        tag: stream.tag,
                        result,
                    },
                )
            }
            Work::Read {
                file,
                tag,
                offset,
                dest,
                len,
            } => {
                let stream = self
                    .files
                    .get(&file)
                    .ok_or_else(|| host("expired async read"))?;
                (
                    file,
                    Event {
                        kind: 3,
                        tag,
                        result: read(vm, stream, offset, dest, len),
                    },
                )
            }
            Work::Close(file) => {
                let stream = self
                    .files
                    .remove(&file)
                    .ok_or_else(|| host("expired async close"))?;
                let result = if stream.reader.is_some() {
                    Ok(0)
                } else {
                    Err(ARG)
                };
                (
                    file,
                    Event {
                        kind: 4,
                        tag: stream.tag,
                        result,
                    },
                )
            }
        };
        // Open releases its reference before publishing the completion.
        // A read publishes its result first (305c334), then releases it.
        let release_after = event.kind == 3;
        let mut close = false;
        if let Some(stream) = self.files.get_mut(&file) {
            stream.outstanding -= 1;
            close = stream.closing && stream.outstanding == 0;
        }
        if close && !release_after {
            q.post(id, self.callback.unwrap(), 2, Work::Close(file));
        }
        q.ready.push_back(event);
        if close && release_after {
            q.post(id, self.callback.unwrap(), 2, Work::Close(file));
        }
        vm.notify_domain_waiters();
        Ok(None)
    }
}

type Table = Arc<Mutex<Domain>>;
fn table(d: &Table) -> R<std::sync::MutexGuard<'_, Domain>> {
    crate::native::lock(d, "Baselib async file queues")
}
fn handle(vm: &Runtime, v: &Value) -> R<isize> {
    Ok(member(vm, v, "handle")?.as_native_int()?)
}
fn output(e: &Engine, vm: &mut Runtime, out: &Value, ty: &str, id: isize) -> R<Option<Value>> {
    let value = named(e, vm, ty, &[("handle", Value::NativeInt(id))])?;
    put(vm, out, value)?;
    Ok(None)
}

fn dequeue(d: &Table, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = handle(vm, &a[0])?;
    let out = a[1].as_native_int()? as usize;
    let max = a[2].as_i64()? as usize;
    let timeout = Duration::from_millis(a[3].as_i32()? as u32 as u64);
    let start = Instant::now();
    let zero = Some(Value::I64(0));
    if out == 0 || max == 0 {
        return Ok(zero);
    }
    loop {
        {
            let mut domain = table(d)?;
            let Some(q) = domain.queues.get_mut(&id) else {
                return Ok(zero);
            };
            if let Some(permits) = &mut q.shutdown_permits {
                // Linux 6000.7 2c8b060..073 -> 2c8b205: after acquiring
                // a permit the shutdown path returns capacity, leaving the
                // caller's rows untouched. Queued events also carry permits.
                if *permits != 0 {
                    *permits -= 1;
                    return Ok(Some(Value::I64(max as i64)));
                }
                if q.ready.pop_front().is_some() {
                    return Ok(Some(Value::I64(max as i64)));
                }
            }
            let count = max.min(q.ready.len());
            if count != 0 {
                vm.check_owned_guest_range(
                    out,
                    count
                        .checked_mul(RECORD)
                        .ok_or_else(|| host("Baselib result size overflow"))?,
                )?;
                for (i, event) in q.ready.iter().take(count).enumerate() {
                    vm.write_native(out + i * RECORD, &event.encode())?;
                }
                q.ready.drain(..count);
                return Ok(Some(Value::I64(count as i64)));
            }
        }
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Ok(zero);
        }
        vm.park_domain_thread(Some(left))?;
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let d = Arc::new(Mutex::new(Domain::default()));
    let queues = d.clone();
    let owner = Arc::downgrade(e);
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_EventQueue_Create_Injected"],
        1,
        true,
        move |e, vm, a| {
            let mut domain = table(&queues)?;
            if domain.callback.is_none() {
                let ty = e.managed_type(vm, CALLBACK)?;
                let engine = owner.clone();
                let tasks = queues.clone();
                domain.callback = Some(vm.register_game_callback(
                    &ty,
                    Arc::new(move |vm, args| {
                        let e = engine
                            .upgrade()
                            .ok_or_else(|| host("expired Baselib async domain"))?;
                        table(&tasks)?.execute(&e, vm, args[0].as_i64()? as isize)
                    }),
                )?);
            }
            let id = domain.id()?;
            output(e, vm, &a[0], QUEUE, id)?;
            domain.queues.insert(id, Queue::default());
            Ok(None)
        },
    );
    let queues = d.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_EventQueue_Dequeue_Injected"],
        4,
        true,
        move |_, vm, a| dequeue(&queues, vm, a),
    );
    let queues = d.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_EventQueue_Shutdown_Injected"],
        2,
        true,
        move |_, vm, a| {
            let id = handle(vm, &a[0])?;
            if let Some(q) = table(&queues)?.queues.get_mut(&id) {
                let permits = q.shutdown_permits.get_or_insert(0);
                *permits = permits.saturating_add(a[1].as_i32()? as u32 as u64);
            }
            if a[1].as_i32()? != 0 {
                vm.notify_domain_waiters();
            }
            Ok(None)
        },
    );
    let queues = d.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_EventQueue_Free_Injected"],
        1,
        true,
        move |_, vm, a| {
            let id = handle(vm, &a[0])?;
            let mut domain = table(&queues)?;
            domain.queues.remove(&id);
            domain.files.retain(|_, f| f.queue != id);
            vm.notify_domain_waiters();
            Ok(None)
        },
    );
    let queues = d.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_AsyncOpen_Injected"],
        5,
        true,
        move |e, vm, a| {
            let queue = handle(vm, &a[0])?;
            let addr = a[1].as_native_int()? as usize;
            let tag = a[2].as_i64()? as u64;
            let mut domain = table(&queues)?;
            if addr == 0 || !domain.queues.contains_key(&queue) {
                return output(e, vm, &a[4], ASYNC, 0);
            }
            let name = path(vm, addr);
            let id = domain.id()?;
            output(e, vm, &a[4], ASYNC, id)?;
            domain.files.insert(
                id,
                Stream {
                    queue,
                    tag,
                    reader: None,
                    outstanding: 1,
                    closing: false,
                },
            );
            let callback = domain.callback.unwrap();
            domain
                .queues
                .get_mut(&queue)
                .unwrap()
                .post(queue, callback, 0, Work::Open(id, name));
            vm.notify_domain_waiters();
            Ok(None)
        },
    );
    let queues = d.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_AsyncRead_Injected"],
        5,
        true,
        move |_, vm, a| {
            let id = handle(vm, &a[0])?;
            let addr = a[1].as_native_int()? as usize;
            let count = a[2].as_i64()? as usize;
            let tag = a[3].as_i64()? as u64;
            let priority = match a[4].as_i32()? {
                0 => 2,
                1 => 1,
                _ => return Err(host("invalid Baselib read priority")),
            };
            let mut domain = table(&queues)?;
            let Some(stream) = domain.files.get_mut(&id) else {
                return Ok(None);
            };
            if stream.closing || addr == 0 || count == 0 {
                return Ok(None);
            }
            let queue = stream.queue;
            let size = count
                .checked_mul(REQUEST)
                .ok_or_else(|| host("Baselib read batch overflow"))?;
            vm.check_owned_guest_range(addr, size)?;
            let requests = vm.read_native(addr, size)?;
            stream.outstanding = stream
                .outstanding
                .checked_add(count)
                .ok_or_else(|| host("Baselib read count overflow"))?;
            let callback = domain.callback.unwrap();
            let q = domain.queues.get_mut(&queue).unwrap();
            for request in requests.chunks_exact(REQUEST) {
                let field = |at| u64::from_le_bytes(request[at..at + 8].try_into().unwrap());
                q.post(
                    queue,
                    callback,
                    priority,
                    Work::Read {
                        file: id,
                        tag,
                        offset: field(0),
                        dest: field(8) as usize,
                        len: field(16),
                    },
                );
            }
            vm.notify_domain_waiters();
            Ok(None)
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["Baselib_FileIO_AsyncClose_Injected"],
        1,
        true,
        move |_, vm, a| {
            let id = handle(vm, &a[0])?;
            let mut domain = table(&d)?;
            let Some(stream) = domain.files.get_mut(&id) else {
                return Ok(None);
            };
            if !stream.closing {
                stream.closing = true;
                if stream.outstanding == 0 {
                    let queue = stream.queue;
                    let callback = domain.callback.unwrap();
                    domain.queues.get_mut(&queue).unwrap().post(
                        queue,
                        callback,
                        2,
                        Work::Close(id),
                    );
                    vm.notify_domain_waiters();
                }
            }
            Ok(None)
        },
    );
}

#[cfg(test)]
pub(super) fn exercise(e: &Engine, vm: &mut Runtime, core: usize) -> anyhow::Result<()> {
    let invoke = |vm: &mut Runtime, name: &str, args: &[Value]| {
        vm.invoke_static(core, OWNER, &format!("Baselib_FileIO_{name}"), args)
    };
    let queue = invoke(vm, "EventQueue_Create", &[])?.unwrap();
    let queue_id = handle(vm, &queue)?;
    assert_ne!(queue_id, 0);
    let ptr = vm.allocate_domain_storage(1024, 8)?;
    let dest = ptr + 768;
    let result = ptr + 128;
    let addr = |n: usize| Value::NativeInt(n as isize);
    let dequeue = |vm: &mut Runtime, n: i64| -> R<i64> {
        Ok(invoke(
            vm,
            "EventQueue_Dequeue",
            &[queue.clone(), addr(result), Value::I64(n), Value::I32(0)],
        )?
        .unwrap()
        .as_i64()?)
    };
    let record = |vm: &mut Runtime, n: usize| -> R<(u32, u64, i32, u64)> {
        let row = vm.read_native(result + n * RECORD, RECORD)?;
        Ok((
            u32::from_le_bytes(row[..4].try_into().unwrap()),
            u64::from_le_bytes(row[8..16].try_into().unwrap()),
            i32::from_le_bytes(row[56..60].try_into().unwrap()),
            u64::from_le_bytes(row[64..72].try_into().unwrap()),
        ))
    };
    let run = |vm: &mut Runtime, n: usize| -> R<()> {
        let (kind, tag, error, callback) = record(vm, n)?;
        assert_eq!((kind, tag, error), (1, queue_id as u64, 0));
        let ty = e.managed_type(vm, CALLBACK)?;
        let delegate = vm.game_callback(callback as isize, &ty)?;
        vm.call_delegate(delegate, &[Value::I64(tag as i64)])?;
        Ok(())
    };
    assert_eq!(dequeue(vm, 4)?, 0);
    vm.write_native(ptr, b"C:/game/immutable.bin\0")?;
    let file = invoke(
        vm,
        "AsyncOpen",
        &[queue.clone(), addr(ptr), Value::I64(99), Value::I32(0)],
    )?
    .unwrap();
    assert_ne!(handle(vm, &file)?, 0);
    vm.fill_guest_memory(dest, 0xaa, 16)?;
    for (offset, cell, tag, priority) in [(2, dest, 33, 0), (0, dest + 8, 44, 1)] {
        let words = [offset, cell as u64, 5u64];
        vm.write_native(
            ptr,
            &words
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        invoke(
            vm,
            "AsyncRead",
            &[
                file.clone(),
                addr(ptr),
                Value::I64(1),
                Value::I64(tag),
                Value::I32(priority),
            ],
        )?;
    }
    // Submission copies each request. Neither reading nor closing can
    // complete before the consumer drives the published work callbacks.
    vm.fill_guest_memory(ptr, 0xcc, 24)?;
    invoke(vm, "AsyncClose", &[file.clone()])?;
    invoke(vm, "AsyncClose", &[file])?;
    assert_eq!(dequeue(vm, 0)?, 0);
    assert_eq!(dequeue(vm, 5)?, 3);
    assert_eq!(vm.read_native(dest, 16)?, vec![0xaa; 16]);
    run(vm, 0)?;
    run(vm, 1)?;
    assert_eq!(vm.read_native(dest, 1)?, [0xaa]);
    assert_eq!(vm.read_native(dest + 8, 5)?, b"keep\xaa");
    run(vm, 2)?;
    assert_eq!(vm.read_native(dest, 3)?, b"ep\xaa");
    assert_eq!(dequeue(vm, 6)?, 4);
    assert_eq!(record(vm, 0)?, (2, 99, 0, 4));
    assert_eq!(record(vm, 1)?, (3, 44, 0, 4));
    assert_eq!(record(vm, 2)?, (3, 33, 0, 2));
    run(vm, 3)?;
    assert_eq!(dequeue(vm, 2)?, 1);
    assert_eq!(record(vm, 0)?, (4, 99, 0, 0));
    // One submission can contain multiple read descriptors. The caller
    // can reclaim those descriptors immediately, but not the destinations.
    let tag = 0x1234_5678_9000_0001i64;
    vm.write_native(ptr, b"C:/game/immutable.bin\0")?;
    let batch = invoke(
        vm,
        "AsyncOpen",
        &[queue.clone(), addr(ptr), Value::I64(tag), Value::I32(0)],
    )?
    .unwrap();
    assert_eq!(dequeue(vm, 1)?, 1);
    run(vm, 0)?;
    assert_eq!(dequeue(vm, 1)?, 1);
    assert_eq!(record(vm, 0)?, (2, tag as u64, 0, 4));
    vm.fill_guest_memory(dest, 8, 8)?;
    let words = [1, dest as u64, 2, 5, dest as u64 + 4, 2];
    vm.write_native(
        ptr,
        &words
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect::<Vec<_>>(),
    )?;
    invoke(
        vm,
        "AsyncRead",
        &[
            batch.clone(),
            addr(ptr),
            Value::I64(2),
            Value::I64(tag + 1),
            Value::I32(0),
        ],
    )?;
    vm.fill_guest_memory(ptr, 0xcc, REQUEST * 2)?;
    assert_eq!(dequeue(vm, 2)?, 2);
    run(vm, 0)?;
    run(vm, 1)?;
    assert_eq!(dequeue(vm, 2)?, 2);
    assert_eq!(record(vm, 0)?, (3, tag as u64 + 1, 0, 2));
    assert_eq!(record(vm, 1)?, (3, tag as u64 + 1, 0, 0));
    assert_eq!(vm.read_native(dest, 8)?, [b'e', b'e', 8, 8, 8, 8, 8, 8]);
    invoke(vm, "AsyncClose", &[batch])?;
    assert_eq!(dequeue(vm, 1)?, 1);
    run(vm, 0)?;
    assert_eq!(dequeue(vm, 1)?, 1);
    assert_eq!(record(vm, 0)?, (4, tag as u64, 0, 0));
    vm.write_native(ptr, b"C:/game/missing.bin\0")?;
    let bad = invoke(
        vm,
        "AsyncOpen",
        &[queue.clone(), addr(ptr), Value::I64(123), Value::I32(0)],
    )?
    .unwrap();
    assert_eq!(dequeue(vm, 4)?, 1);
    run(vm, 0)?;
    assert_eq!(dequeue(vm, 4)?, 1);
    assert_eq!(record(vm, 0)?, (2, 123, PATH, 0));
    invoke(vm, "AsyncClose", &[bad])?;
    assert_eq!(dequeue(vm, 1)?, 1);
    run(vm, 0)?;
    assert_eq!(dequeue(vm, 1)?, 1);
    assert_eq!(record(vm, 0)?, (4, 123, ARG, 0));
    invoke(vm, "EventQueue_Shutdown", &[queue.clone(), Value::I32(1)])?;
    let previous = vm.read_native(result, 2 * RECORD)?;
    assert_eq!(dequeue(vm, 2)?, 2);
    assert_eq!(vm.read_native(result, 2 * RECORD)?, previous);
    assert_eq!(dequeue(vm, 2)?, 0);
    invoke(vm, "EventQueue_Free", &[queue])?;
    Ok(())
}
