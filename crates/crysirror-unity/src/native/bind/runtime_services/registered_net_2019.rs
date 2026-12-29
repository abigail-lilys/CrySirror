// SPDX-License-Identifier: MPL-2.0
//! Baselib registered UDP exchanges packets in the player's socket domain.
//! Registration pins a logical range until deregistration or page release.
//! Endpoints are opaque to callers. Reserve 28 bytes as published in
//! Baselib_RegisteredNetwork.gen.binding.cs, with the edition's address
//! layout in the prefix. Buffers are checked again at processing time.
use super::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use super::super::physics::{member, named};
use super::pages_2019::{ErrorSlot, Pages};
use super::sockets::domain::Address;
use std::sync::Condvar;
use std::time::{Duration, Instant};

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const INVALID_ARGUMENT: i32 = 0x0100_0003;
const INVALID_BUFFER_SIZE: i32 = 0x0100_0004;
const INVALID_RANGE: i32 = 0x0100_0002;
const LIMIT: i32 = 0x0100_0001;
const MAX_QUEUE: usize = 4096;
const ENDPOINT_SIZE: usize = 28;
const REQUEST: usize = 56;
const RESULT: usize = 16;

#[derive(Clone, Copy)]
struct Slice {
    id: isize,
    data: usize,
    size: u32,
    offset: u32,
}
impl Slice {
    fn from_value(vm: &Runtime, v: &Value) -> R<Self> {
        Ok(Self {
            id: member(vm, v, "id")?.as_native_int()?,
            data: member(vm, v, "data")?.as_native_int()? as usize,
            size: member(vm, v, "size")?.as_i32()? as u32,
            offset: member(vm, v, "offset")?.as_i32()? as u32,
        })
    }
    fn raw(b: &[u8]) -> Self {
        Self {
            id: i64::from_le_bytes(b[..8].try_into().unwrap()) as isize,
            data: u64::from_le_bytes(b[8..16].try_into().unwrap()) as usize,
            size: u32::from_le_bytes(b[16..20].try_into().unwrap()),
            offset: u32::from_le_bytes(b[20..24].try_into().unwrap()),
        }
    }
    fn live(self, pages: &Pages) -> bool {
        pages.slice(self.id, self.offset, self.size) == Some(self.data)
    }
    fn empty(self) -> bool {
        self.id == 0 && self.data == 0 && self.size == 0 && self.offset == 0
    }
}
#[derive(Clone, Copy)]
struct Pending {
    payload: Slice,
    endpoint: Slice,
    userdata: isize,
}
impl Pending {
    fn valid(&self, pages: &Pages, recv: bool) -> bool {
        (self.payload.live(pages) || self.payload.empty())
            && ((recv && self.endpoint.empty())
                || (self.endpoint.live(pages) && self.endpoint.size as usize >= ENDPOINT_SIZE))
    }
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Pending>,
    done: VecDeque<(i32, u32, isize)>,
    capacity: usize,
}
impl Queue {
    fn available(&self) -> usize {
        self.capacity
            .saturating_sub(self.pending.len() + self.done.len())
    }
}
struct Socket {
    fd: isize,
    sends: Queue,
    recvs: Queue,
}
impl Socket {
    fn queue(&mut self, recv: bool) -> &mut Queue {
        if recv {
            &mut self.recvs
        } else {
            &mut self.sends
        }
    }
}
#[derive(Default)]
struct Net {
    next: isize,
    sockets: BTreeMap<isize, Socket>,
}
fn socket_handle(vm: &Runtime, v: &Value) -> R<isize> {
    member(vm, &crate::native::math::deref(vm, v)?, "handle")?.as_native_int()
}

fn process(
    vm: &mut Runtime,
    wire: &mut sockets::domain::Domain,
    fd: isize,
    queue: &mut Queue,
    pages: &Pages,
    recv: bool,
    addr_len: usize,
) -> R<()> {
    while let Some(req) = queue.pending.front().copied() {
        let mut success = false;
        let mut transferred = 0;
        if req.valid(pages, recv) {
            if recv {
                let Ok(Some((source, packet))) = wire.udp_head(fd) else {
                    break;
                };
                let n = packet.len().min(req.payload.size as usize);
                if n != 0 {
                    vm.write_native(req.payload.data, &packet[..n])?;
                }
                if !req.endpoint.empty() {
                    vm.write_native(req.endpoint.data, &source.encode()[..addr_len])?;
                }
                transferred = n as u32;
                success = true;
                wire.udp_consume(fd);
            } else if req.payload.size <= 65527
                && let Ok(dest) = Address::decode(&vm.read_native(req.endpoint.data, addr_len)?)
            {
                let bytes = if req.payload.size == 0 {
                    vec![]
                } else {
                    vm.read_native(req.payload.data, req.payload.size as usize)?
                };
                match wire.udp_send(fd, dest, bytes) {
                    Ok(false) => break, // no space yet: keep this request queued
                    Ok(true) => {
                        success = true;
                        transferred = req.payload.size;
                    }
                    Err(_) => {}
                }
            }
        }
        queue.pending.pop_front();
        queue
            .done
            .push_back((i32::from(success), transferred, req.userdata));
    }
    Ok(())
}
fn name(code: i32) -> &'static str {
    match code {
        0 => "Success",
        -1 => "Unexpected error",
        0x0100_0000 => "Out of memory",
        0x0100_0001 => "Out of system resources",
        0x0100_0002 => "Invalid address range",
        0x0100_0003 => "Invalid argument",
        0x0100_0004 => "Invalid buffer size",
        0x0100_0005 => "Invalid state",
        0x0100_0006 => "Not supported",
        0x0100_0007 => "Time out",
        0x0200_0000 => "Unsupported alignment",
        0x0200_0001 => "Invalid page size",
        0x0200_0002 => "Invalid page count",
        0x0200_0003 => "Unsupported page state",
        0x0300_0000 => "Uninitialized thread config",
        0x0300_0001 => "Thread entry point function not set",
        0x0300_0002 => "Thread can not join it self",
        0x0400_0000 => "Network initialization error",
        0x0400_0001 => "Address in use",
        0x0400_0002 => "Address unreachable",
        0x0400_0003 => "Address family not supported",
        _ => "",
    }
}

pub(super) fn explanation(code: i32, detailed: bool) -> String {
    let mut s = String::new();
    if detailed && code != 0 {
        s.push_str("<stripped>: ");
    }
    s.push_str(name(code));
    s.push_str(&format!(" (0x{:08x})", code as u32));
    s
}

pub(super) fn install(
    vm: &mut Runtime,
    e: &Shared,
    transport: Arc<sockets::Net>,
    pages: Arc<Mutex<Pages>>,
) {
    if !e.since(2019, 1) {
        return;
    }
    on(
        vm,
        e,
        OWNER,
        &["Baselib_ErrorState_Explain"],
        4,
        true,
        |e, vm, a| {
            let state = a[0].as_native_int()?;
            let (buffer, len) = (
                a[1].as_native_int()? as usize,
                a[2].as_i32()? as u32 as usize,
            );
            let code = if state == 0 {
                0
            } else if e.build_target == Some(24) && e.since(2020, 1) {
                super::pages_2019::ErrorSlot::new(e, vm, &a[0])?.code(vm)?
            } else {
                i32::from_ne_bytes(vm.read_native(state as usize, 4)?.try_into().unwrap())
            };
            let text = explanation(code, a[3].as_i32()? == 1);
            if buffer != 0 && len > 0 {
                let n = text.len().min(len - 1);
                let mut bytes = text.as_bytes()[..n].to_vec();
                bytes.push(0);
                vm.write_native(buffer, &bytes)?;
            }
            Ok(Some(Value::I32(text.len() as i32 + 1)))
        },
    );

    let Some(asm) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
        .map(|(a, _)| a)
    else {
        return;
    };
    let layout = |vm: &mut Runtime, name: &str| {
        let ty = vm.find_type(asm, &format!("{OWNER}+Baselib_{name}")).ok()?;
        vm.unmanaged_size(&ty).ok().flatten()
    };
    let Some(addr_len @ (20 | 24)) = layout(vm, "NetworkAddress") else {
        return;
    };
    if layout(vm, "RegisteredNetwork_Request") != Some(REQUEST)
        || layout(vm, "RegisteredNetwork_CompletionResult") != Some(RESULT)
    {
        return;
    }
    let p = pages.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Buffer_Register_Injected"],
        3,
        true,
        move |e, vm, a| {
            let alloc = crate::native::math::deref(vm, &a[0])?;
            let ptr = member(vm, &alloc, "ptr")?.as_native_int()? as usize;
            let err = ErrorSlot::new(e, vm, &a[1])?;
            let failed = err.failed(vm)?;
            let size_of = |n: &str| -> R<u64> {
                Ok(match member(vm, &alloc, n)? {
                    Value::I64(v) => v as u64,
                    v => v.as_i32()? as u64,
                })
            };
            let id = if failed {
                0
            } else {
                let id = crate::native::lock(&p, "Baselib pages")?.register(
                    ptr,
                    size_of("pageSize")?,
                    size_of("pageCount")?,
                );
                if id.is_none() {
                    err.fail(vm, INVALID_RANGE)?;
                }
                id.unwrap_or_default()
            };
            let fields = [("id", Value::NativeInt(id)), ("allocation", alloc)];
            let value = named(
                e,
                vm,
                "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_Buffer",
                &fields,
            )?;
            put(vm, &a[2], value)?;
            Ok(None)
        },
    );
    let p = pages.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Buffer_Deregister_Injected"],
        1,
        true,
        move |_, vm, a| {
            let buffer = crate::native::math::deref(vm, &a[0])?;
            let id = member(vm, &buffer, "id")?.as_native_int()?;
            crate::native::lock(&p, "Baselib pages")?.deregister(id);
            Ok(None)
        },
    );
    let p = pages.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_BufferSlice_Create_Injected"],
        4,
        true,
        move |e, vm, a| {
            let buffer = crate::native::math::deref(vm, &a[0])?;
            let id = member(vm, &buffer, "id")?.as_native_int()?;
            let (offset, size) = (a[1].as_i32()? as u32, a[2].as_i32()? as u32);
            let data = crate::native::lock(&p, "Baselib pages")?.slice(id, offset, size);
            let fields = if let Some(data) = data {
                [
                    ("id", Value::NativeInt(id)),
                    ("data", Value::NativeInt(data as isize)),
                    ("size", Value::I32(size as i32)),
                    ("offset", Value::I32(offset as i32)),
                ]
            } else {
                [
                    ("id", Value::NativeInt(0)),
                    ("data", Value::NativeInt(0)),
                    ("size", Value::I32(0)),
                    ("offset", Value::I32(0)),
                ]
            };
            let value = named(
                e,
                vm,
                "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_BufferSlice",
                &fields,
            )?;
            put(vm, &a[3], value)?;
            Ok(None)
        },
    );
    for (method, ty) in [
        (
            "Baselib_RegisteredNetwork_BufferSlice_Empty_Injected",
            "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_BufferSlice",
        ),
        (
            "Baselib_RegisteredNetwork_Endpoint_Empty_Injected",
            "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_Endpoint",
        ),
    ] {
        on(vm, e, OWNER, &[method], 1, true, move |e, vm, a| {
            let ty = e.managed_type(vm, ty)?;
            let value = vm.default_value(&ty)?;
            put(vm, &a[0], value)?;
            Ok(None)
        });
    }
    let p = pages.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Endpoint_Create_Injected"],
        4,
        true,
        move |e, vm, a| {
            let src = a[0].as_native_int()? as usize;
            let dst = crate::native::math::deref(vm, &a[1])?;
            let slice = Slice::from_value(vm, &dst)?;
            let err = ErrorSlot::new(e, vm, &a[2])?;
            let ty = e.managed_type(
                vm,
                "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_Endpoint",
            )?;
            let value = if err.failed(vm)? {
                vm.default_value(&ty)?
            } else if !slice.live(&*crate::native::lock(&p, "Baselib pages")?) {
                err.fail(vm, INVALID_ARGUMENT)?;
                vm.default_value(&ty)?
            } else if (slice.size as usize) < ENDPOINT_SIZE {
                err.fail(vm, INVALID_BUFFER_SIZE)?;
                vm.default_value(&ty)?
            } else {
                let mut bytes = [0u8; ENDPOINT_SIZE];
                if src != 0 {
                    bytes[..addr_len].copy_from_slice(&vm.read_native(src, addr_len)?);
                }
                vm.write_native(slice.data, &bytes)?;
                named(
                    e,
                    vm,
                    "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_Endpoint",
                    &[("slice", dst)],
                )?
            };
            put(vm, &a[3], value)?;
            Ok(None)
        },
    );
    let p = pages.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Endpoint_GetNetworkAddress_Injected"],
        3,
        true,
        move |e, vm, a| {
            let endpoint = crate::native::math::deref(vm, &a[0])?;
            let s = Slice::from_value(vm, &member(vm, &endpoint, "slice")?)?;
            let dst = a[1].as_native_int()? as usize;
            let err = ErrorSlot::new(e, vm, &a[2])?;
            if err.failed(vm)? {
                return Ok(None);
            }
            if dst == 0
                || (s.size as usize) < ENDPOINT_SIZE
                || !s.live(&*crate::native::lock(&p, "Baselib pages")?)
            {
                err.fail(vm, INVALID_ARGUMENT)?;
            } else {
                let bytes = vm.read_native(s.data, addr_len)?;
                vm.write_native(dst, &bytes)?;
            }
            Ok(None)
        },
    );

    let net = Arc::new((Mutex::new(Net::default()), Condvar::new()));
    // Registered sockets wrap a regular UDP fd, not a second endpoint.
    // Mirror the normal socket options on the very same underlying fd.
    for (name, setter) in [
        ("Baselib_RegisteredNetwork_Socket_UDP_SetIPv4DontFragHeader_Injected", true),
        ("Baselib_RegisteredNetwork_Socket_UDP_GetIPv4DontFragHeader_Injected", false),
    ] {
        let argc = if setter { 3 } else { 2 };
        if vm.find_method(asm, OWNER, name, argc).is_err() {
            continue;
        }
        let table = net.clone();
        let wire = transport.clone();
        on(vm, e, OWNER, &[name], argc, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[argc - 1])?;
            let mut value = false;
            if !err.failed(vm)? {
                let handle = socket_handle(vm, &a[0])?;
                let set = if setter { Some(a[1].as_i32()? != 0) } else { None };
                let table = crate::native::lock(&table.0, "registered UDP")?;
                let mut domain = crate::native::lock(&wire.0, "Baselib sockets")?;
                match table.sockets.get(&handle).ok_or(INVALID_ARGUMENT)
                    .and_then(|socket| domain.dont_fragment(socket.fd, set))
                {
                    Ok(flag) => value = flag,
                    Err(code) => err.fail(vm, code)?,
                }
            }
            Ok((!setter).then_some(Value::I32(i32::from(value))))
        });
    }
    let n = net.clone();
    let wire = transport.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Socket_UDP_Create_Injected"],
        6,
        true,
        move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[4])?;
            let bind = a[0].as_native_int()? as usize;
            let reuse = a[1].as_i32()?;
            let send = a[2].as_i32()? as u32 as usize;
            let recv = a[3].as_i32()? as u32 as usize;
            let mut handle = 0;
            if !err.failed(vm)? {
                if bind == 0 || (send == 0 && recv == 0) || !matches!(reuse, 0 | 1) {
                    err.fail(vm, INVALID_ARGUMENT)?;
                } else if send > MAX_QUEUE || recv > MAX_QUEUE {
                    err.fail(vm, LIMIT)?;
                } else {
                    let raw = vm.read_native(bind, addr_len)?;
                    let mut table = crate::native::lock(&n.0, "registered UDP")?;
                    let mut state = crate::native::lock(&wire.0, "Baselib sockets")?;
                    let result = Address::decode(&raw).and_then(|addr| {
                        let next = table.next.checked_add(1).ok_or(LIMIT)?;
                        let fd = state.create(raw[18] as i32, 1)?;
                        if let Err(code) = state.bind(fd, addr, reuse == 1) {
                            state.close(fd);
                            return Err(code);
                        }
                        table.next = next;
                        table.sockets.insert(
                            next,
                            Socket {
                                fd,
                                sends: Queue {
                                    capacity: send,
                                    ..Default::default()
                                },
                                recvs: Queue {
                                    capacity: recv,
                                    ..Default::default()
                                },
                            },
                        );
                        Ok(next)
                    });
                    match result {
                        Ok(h) => handle = h,
                        Err(code) => err.fail(vm, code)?,
                    }
                }
            }
            let value = named(
                e,
                vm,
                "Unity.Baselib.LowLevel.Binding+Baselib_RegisteredNetwork_Socket_UDP",
                &[("handle", Value::NativeInt(handle))],
            )?;
            put(vm, &a[5], value)?;
            Ok(None)
        },
    );
    for (name, recv) in [
        (
            "Baselib_RegisteredNetwork_Socket_UDP_ScheduleRecv_Injected",
            true,
        ),
        (
            "Baselib_RegisteredNetwork_Socket_UDP_ScheduleSend_Injected",
            false,
        ),
    ] {
        let n = net.clone();
        on(vm, e, OWNER, &[name], 4, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[3])?;
            let h = socket_handle(vm, &a[0])?;
            let requests = a[1].as_native_int()? as usize;
            let count = a[2].as_i32()? as u32 as usize;
            if requests == 0 || count == 0 || err.failed(vm)? {
                return Ok(Some(Value::I32(0)));
            }
            let mut table = crate::native::lock(&n.0, "registered UDP")?;
            let Some(sock) = table.sockets.get_mut(&h) else {
                err.fail(vm, INVALID_ARGUMENT)?;
                return Ok(Some(Value::I32(0)));
            };
            let q = sock.queue(recv);
            let accepted = count.min(q.available());
            if accepted != 0 {
                let bytes = vm.read_native(requests, accepted * REQUEST)?;
                for r in bytes.chunks_exact(REQUEST) {
                    q.pending.push_back(Pending {
                        payload: Slice::raw(r),
                        endpoint: Slice::raw(&r[24..]),
                        userdata: i64::from_le_bytes(r[48..56].try_into().unwrap()) as isize,
                    });
                }
            }
            Ok(Some(Value::I32(accepted as i32)))
        });
    }
    for (name, recv) in [
        (
            "Baselib_RegisteredNetwork_Socket_UDP_ProcessRecv_Injected",
            true,
        ),
        (
            "Baselib_RegisteredNetwork_Socket_UDP_ProcessSend_Injected",
            false,
        ),
    ] {
        let n = net.clone();
        let wire = transport.clone();
        let p = pages.clone();
        on(vm, e, OWNER, &[name], 2, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[1])?;
            if err.failed(vm)? {
                return Ok(Some(Value::I32(0)));
            }
            let h = socket_handle(vm, &a[0])?;
            let mut table = crate::native::lock(&n.0, "registered UDP")?;
            if let Some(sock) = table.sockets.get_mut(&h) {
                let mut state = crate::native::lock(&wire.0, "Baselib sockets")?;
                let pages = crate::native::lock(&p, "Baselib pages")?;
                process(
                    vm,
                    &mut state,
                    sock.fd,
                    sock.queue(recv),
                    &pages,
                    recv,
                    addr_len,
                )?;
                n.1.notify_all();
                wire.1.notify_all();
            } else {
                err.fail(vm, INVALID_ARGUMENT)?;
            }
            // Drain all immediately executable requests. A blocked queue
            // has no more work until a peer sends or receives.
            Ok(Some(Value::I32(0)))
        });
    }
    for (name, recv) in [
        (
            "Baselib_RegisteredNetwork_Socket_UDP_WaitForCompletedRecv_Injected",
            true,
        ),
        (
            "Baselib_RegisteredNetwork_Socket_UDP_WaitForCompletedSend_Injected",
            false,
        ),
    ] {
        let n = net.clone();
        on(vm, e, OWNER, &[name], 3, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[2])?;
            if err.failed(vm)? {
                return Ok(Some(Value::I32(0)));
            }
            let h = socket_handle(vm, &a[0])?;
            let timeout = a[1].as_i32()? as u32;
            let start = Instant::now();
            let mut table = crate::native::lock(&n.0, "registered UDP")?;
            loop {
                let Some(sock) = table.sockets.get_mut(&h) else {
                    err.fail(vm, INVALID_ARGUMENT)?;
                    break;
                };
                if !sock.queue(recv).done.is_empty() {
                    return Ok(Some(Value::I32(1)));
                }
                if timeout > 1000 {
                    err.fail(vm, LIMIT)?;
                    break;
                }
                let Some(left) = Duration::from_millis(timeout.into()).checked_sub(start.elapsed())
                else {
                    break;
                };
                table =
                    n.1.wait_timeout(table, left)
                        .map_err(|_| host("registered UDP wait"))?
                        .0;
            }
            Ok(Some(Value::I32(0)))
        });
    }
    for (name, recv) in [
        (
            "Baselib_RegisteredNetwork_Socket_UDP_DequeueRecv_Injected",
            true,
        ),
        (
            "Baselib_RegisteredNetwork_Socket_UDP_DequeueSend_Injected",
            false,
        ),
    ] {
        let n = net.clone();
        on(vm, e, OWNER, &[name], 4, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[3])?;
            let h = socket_handle(vm, &a[0])?;
            let results = a[1].as_native_int()? as usize;
            let count = a[2].as_i32()? as u32 as usize;
            if results == 0 || count == 0 || err.failed(vm)? {
                return Ok(Some(Value::I32(0)));
            }
            let mut table = crate::native::lock(&n.0, "registered UDP")?;
            let Some(sock) = table.sockets.get_mut(&h) else {
                err.fail(vm, INVALID_ARGUMENT)?;
                return Ok(Some(Value::I32(0)));
            };
            let done = &mut sock.queue(recv).done;
            let k = done.len().min(count);
            if k != 0 {
                let mut bytes = Vec::with_capacity(k * RESULT);
                for (status, transferred, userdata) in done.iter().take(k) {
                    bytes.extend(status.to_le_bytes());
                    bytes.extend(transferred.to_le_bytes());
                    bytes.extend((*userdata as i64).to_le_bytes());
                }
                vm.write_native(results, &bytes)?;
                done.drain(..k);
            }
            Ok(Some(Value::I32(k as i32)))
        });
    }
    let n = net.clone();
    let wire = transport.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Socket_UDP_GetNetworkAddress_Injected"],
        3,
        true,
        move |e, vm, a| {
            let h = socket_handle(vm, &a[0])?;
            let dst = a[1].as_native_int()? as usize;
            let err = ErrorSlot::new(e, vm, &a[2])?;
            if err.failed(vm)? {
                return Ok(None);
            }
            let table = crate::native::lock(&n.0, "registered UDP")?;
            let state = crate::native::lock(&wire.0, "Baselib sockets")?;
            match table
                .sockets
                .get(&h)
                .and_then(|sock| state.address(sock.fd).ok())
            {
                Some(a) if dst != 0 => vm.write_native(dst, &a.encode()[..addr_len])?,
                _ => err.fail(vm, INVALID_ARGUMENT)?,
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["Baselib_RegisteredNetwork_Socket_UDP_Close_Injected"],
        1,
        true,
        move |_, vm, a| {
            let h = socket_handle(vm, &a[0])?;
            if let Some(sock) = crate::native::lock(&net.0, "registered UDP")?
                .sockets
                .remove(&h)
            {
                crate::native::lock(&transport.0, "Baselib sockets")?.close(sock.fd);
                net.1.notify_all();
                transport.1.notify_all();
            }
            Ok(None)
        },
    );
}
#[test]
fn explanation_matches_player_format() {
    assert_eq!(
        explanation(0x0200_0001, false),
        "Invalid page size (0x02000001)"
    );
    assert_eq!(
        explanation(0x0200_0001, true),
        "<stripped>: Invalid page size (0x02000001)"
    );
    assert_eq!(explanation(0, true), "Success (0x00000000)");
}
