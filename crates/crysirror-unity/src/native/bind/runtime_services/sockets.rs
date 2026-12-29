// SPDX-License-Identifier: MPL-2.0
//! Linux x64 Baselib socket ABI. As in registered_net_2019, the runtime
//! exposes only other endpoints of the same managed domain.
//! Contracts: UnityCsReference, External/baselib/baselib/CSharp/BindingsUnity/
//! Baselib_Socket.gen.binding.cs and the matching CoreModule declarations.
pub(super) mod domain;
#[cfg(test)]
mod tests;

use super::super::physics::{member, named};
use super::{Engine, R, Runtime, Shared, Value, on, pages_2019::ErrorSlot, put};
use domain::{ARG, Address, Domain, INVALID, LIMIT, SIZE};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const HANDLE: &str = "Unity.Baselib.LowLevel.Binding+Baselib_Socket_Handle";
const ROW: usize = 24;
const MAX_ROWS: usize = 4096;
const MAX_CALL_BYTES: usize = 16 * 1024 * 1024;
pub(super) type Net = (Mutex<Domain>, Condvar);
type Io<T> = domain::Result<T>;

fn read(vm: &mut Runtime, p: usize, n: usize) -> Io<Vec<u8>> {
    if n == 0 {
        return Ok(Vec::new());
    }
    vm.check_owned_guest_range(p, n).map_err(|_| ARG)?;
    vm.read_native(p, n).map_err(|_| ARG)
}
fn write(vm: &mut Runtime, p: usize, b: &[u8]) -> Io<()> {
    if b.is_empty() {
        return Ok(());
    }
    vm.check_owned_guest_range(p, b.len()).map_err(|_| ARG)?;
    vm.write_native(p, b).map_err(|_| ARG)
}
fn ptr(b: &[u8]) -> usize {
    u64::from_le_bytes(b[..8].try_into().unwrap()) as usize
}
fn number(v: &Value) -> Io<usize> {
    v.as_i32().map(|x| x as u32 as usize).map_err(|_| ARG)
}
fn pointer(v: &Value) -> Io<usize> {
    v.as_native_int().map(|v| v as usize).map_err(|_| ARG)
}
fn handle(vm: &mut Runtime, v: &Value) -> R<isize> {
    member(vm, v, "handle")?.as_native_int()
}
fn publish(e: &Engine, vm: &mut Runtime, out: &Value, h: isize) -> R<Option<Value>> {
    let value = named(e, vm, HANDLE, &[("handle", Value::NativeInt(h))])?;
    put(vm, out, value)?;
    Ok(None)
}
fn rows(vm: &mut Runtime, base: usize, count: usize) -> Io<Vec<u8>> {
    if base == 0 {
        return Err(ARG);
    }
    if count > MAX_ROWS {
        return Err(LIMIT);
    }
    read(vm, base, count * ROW)
}

fn udp(
    net: &mut Domain,
    vm: &mut Runtime,
    h: isize,
    base: usize,
    count: usize,
    addr_len: usize,
    send: bool,
    done: &mut i32,
) -> Io<()> {
    let table = rows(vm, base, count)?;
    let mut budget = MAX_CALL_BYTES;
    for row in table.chunks_exact(ROW) {
        let (peer, buf) = (ptr(row), ptr(&row[8..]));
        let n = u32::from_le_bytes(row[16..20].try_into().unwrap()) as usize;
        if send {
            let to = Address::decode(&read(vm, peer, addr_len)?)?;
            if n > 65527 {
                return Err(SIZE);
            }
            if n > budget {
                break;
            }
            budget -= n;
            if !net.udp_send(h, to, read(vm, buf, n)?)? {
                break;
            }
        } else {
            let Some((addr, bytes)) = net.udp_head(h)? else {
                break;
            };
            let size = n.min(bytes.len());
            if peer != 0 {
                vm.check_owned_guest_range(peer, addr_len)
                    .map_err(|_| ARG)?;
            }
            write(vm, buf, &bytes[..size])?;
            if peer != 0 {
                write(vm, peer, &addr.encode()[..addr_len])?;
            }
            // UDP returns a packet count. dataLen is the capacity on input.
            net.udp_consume(h);
        }
        *done += 1;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Op {
    Bind,
    Connect,
    Address,
    Listen,
    UdpSend,
    UdpRecv,
    TcpSend,
    TcpRecv,
    SetDf,
    GetDf,
}
impl Op {
    fn execute(
        self,
        net: &mut Domain,
        vm: &mut Runtime,
        h: isize,
        a: &[Value],
        addr_len: usize,
        out: &mut i32,
    ) -> Io<()> {
        match self {
            Self::Bind | Self::Connect => {
                let addr = Address::decode(&read(vm, pointer(&a[1])?, addr_len)?)?;
                let reuse = match number(&a[2])? {
                    0 => false,
                    1 => true,
                    _ => return Err(ARG),
                };
                if matches!(self, Self::Bind) {
                    net.bind(h, addr, reuse)?;
                } else {
                    net.connect(h, addr, reuse)?;
                }
            }
            Self::Address => write(vm, pointer(&a[1])?, &net.address(h)?.encode()[..addr_len])?,
            Self::Listen => net.listen(h)?,
            Self::UdpSend | Self::UdpRecv => udp(
                net,
                vm,
                h,
                pointer(&a[1])?,
                number(&a[2])?,
                addr_len,
                matches!(self, Self::UdpSend),
                out,
            )?,
            Self::TcpSend => {
                let n = number(&a[2])?.min(domain::RX_BYTES);
                *out = net.tcp_send(h, &read(vm, pointer(&a[1])?, n)?)? as i32;
            }
            Self::TcpRecv => {
                let bytes = net.tcp_head(h, number(&a[2])?)?;
                write(vm, pointer(&a[1])?, &bytes)?;
                net.tcp_consume(h, bytes.len());
                *out = bytes.len() as i32;
            }
            Self::SetDf => {
                net.dont_fragment(h, Some(number(&a[1])? != 0))?;
            }
            Self::GetDf => *out = i32::from(net.dont_fragment(h, None)?),
        }
        Ok(())
    }
}

fn poll(net: &Net, e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let outer = ErrorSlot::new(e, vm, &a[3])?;
    if outer.failed(vm)? {
        return Ok(None);
    }
    let base = a[0].as_native_int()? as usize;
    let count = a[1].as_i32()? as u32 as usize;
    let timeout = a[2].as_i32()? as u32;
    let bytes = match rows(vm, base, count) {
        Ok(v) => v,
        Err(code) => {
            outer.fail(vm, code)?;
            return Ok(None);
        }
    };
    let mut requests = Vec::with_capacity(count);
    for row in bytes.chunks_exact(ROW) {
        let slot = ErrorSlot::new(e, vm, &Value::NativeInt(ptr(&row[16..]) as isize))?;
        requests.push((
            ptr(row) as isize,
            u32::from_le_bytes(row[8..12].try_into().unwrap()),
            slot,
        ));
    }
    let start = Instant::now();
    let mut state = crate::native::lock(&net.0, "Baselib sockets")?;
    let mut results = Vec::with_capacity(count);
    loop {
        results.clear();
        for &(h, flags, _) in &requests {
            match state.poll(h, flags) {
                Ok(result) => results.push(result),
                Err(code) => {
                    outer.fail(vm, code)?;
                    return Ok(None);
                }
            }
        }
        if timeout == 0 || results.iter().any(|&x| x != (0, 0)) {
            break;
        }
        // Bound a synchronous guest wait. Never clamp a long wait and
        // silently report a timeout that did not occur.
        if timeout > 1000 {
            outer.fail(vm, LIMIT)?;
            return Ok(None);
        }
        let Some(left) = Duration::from_millis(timeout.into()).checked_sub(start.elapsed()) else {
            break;
        };
        state = net
            .1
            .wait_timeout(state, left)
            .map_err(|_| super::host("socket wait"))?
            .0;
    }
    drop(state);
    for (i, ((_, _, slot), (events, code))) in requests.into_iter().zip(results).enumerate() {
        vm.write_native(base + i * ROW + 12, &events.to_le_bytes())?;
        if code != 0 {
            slot.fail(vm, code)?;
        }
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) -> Arc<Net> {
    let net = Arc::new(Net::default());
    bind_sockets(vm, e, net.clone());
    net
}

fn bind_sockets(vm: &mut Runtime, e: &Shared, net: Arc<Net>) {
    if e.build_target != Some(24) || !e.since(2020, 1) || !cfg!(target_pointer_width = "64") {
        return;
    }
    let Some((asm, _)) = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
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
    if layout(vm, "Socket_Handle") != Some(8)
        || layout(vm, "Socket_Message") != Some(ROW)
        || layout(vm, "Socket_PollFd") != Some(ROW)
    {
        return;
    }
    for (name, n, create) in [
        ("Baselib_Socket_Create_Injected", 4, true),
        ("Baselib_Socket_TCP_Accept_Injected", 3, false),
    ] {
        let net = net.clone();
        on(vm, e, OWNER, &[name], n, true, move |e, vm, a| {
            let err = ErrorSlot::new(e, vm, &a[n - 2])?;
            let mut h = INVALID;
            if !err.failed(vm)? {
                let mut state = crate::native::lock(&net.0, "Baselib sockets")?;
                let result = if create {
                    state.create(a[0].as_i32()?, a[1].as_i32()?)
                } else {
                    state.accept(handle(vm, &a[0])?)
                };
                match result {
                    Ok(id) => h = id,
                    Err(code) => err.fail(vm, code)?,
                }
            }
            publish(e, vm, &a[n - 1], h)
        });
    }
    for (name, n, op) in [
        ("Bind", 4, Op::Bind),
        ("TCP_Connect", 4, Op::Connect),
        ("TCP_Listen", 2, Op::Listen),
        ("GetAddress", 3, Op::Address),
        ("TCP_Send", 4, Op::TcpSend),
        ("TCP_Recv", 4, Op::TcpRecv),
        ("UDP_Send", 4, Op::UdpSend),
        ("UDP_Recv", 4, Op::UdpRecv),
        ("SetIPv4DontFragHeader", 3, Op::SetDf),
        ("GetIPv4DontFragHeader", 2, Op::GetDf),
    ] {
        let net = net.clone();
        on(
            vm,
            e,
            OWNER,
            &[&format!("Baselib_Socket_{name}_Injected")],
            n,
            true,
            move |e, vm, a| {
                let err = ErrorSlot::new(e, vm, &a[n - 1])?;
                let mut out = 0;
                if !err.failed(vm)? {
                    let h = handle(vm, &a[0])?;
                    let mut state = crate::native::lock(&net.0, "Baselib sockets")?;
                    if let Err(code) = op.execute(&mut state, vm, h, a, addr_len, &mut out) {
                        err.fail(vm, code)?;
                    }
                    if matches!(op, Op::Connect | Op::TcpRecv | Op::TcpSend | Op::UdpSend) {
                        net.1.notify_all();
                    }
                }
                Ok(matches!(
                    op,
                    Op::TcpSend | Op::TcpRecv | Op::UdpSend | Op::UdpRecv | Op::GetDf
                )
                .then_some(Value::I32(out)))
            },
        );
    }
    let watch = net.clone();
    on(
        vm,
        e,
        OWNER,
        &["Baselib_Socket_Poll"],
        4,
        true,
        move |e, vm, a| poll(&watch, e, vm, a),
    );
    on(
        vm,
        e,
        OWNER,
        &["Baselib_Socket_Close_Injected"],
        1,
        true,
        move |_, vm, a| {
            crate::native::lock(&net.0, "Baselib sockets")?.close(handle(vm, &a[0])?);
            net.1.notify_all();
            Ok(None)
        },
    );
}
