// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use Value::{I32 as n, NativeInt as p};

fn addr(ip: u8, port: u16) -> [u8; 24] {
    let mut b = [0; 24];
    b[..4].copy_from_slice(&[127, 0, 0, ip]);
    b[16..18].copy_from_slice(&port.to_be_bytes());
    b[18] = 1;
    b
}
fn message(address: usize, bytes: usize, count: u32) -> [u8; 24] {
    let mut v = [0; 24];
    v[..8].copy_from_slice(&(address as u64).to_le_bytes());
    v[8..16].copy_from_slice(&(bytes as u64).to_le_bytes());
    v[16..20].copy_from_slice(&count.to_le_bytes());
    v
}
fn pollfd(h: isize, flags: u32, err: usize) -> [u8; 24] {
    let mut v = [0; 24];
    v[..8].copy_from_slice(&(h as i64).to_le_bytes());
    v[8..12].copy_from_slice(&flags.to_le_bytes());
    v[12..16].fill(0xff);
    v[16..24].copy_from_slice(&(err as u64).to_le_bytes());
    v
}
#[test]
#[ignore = "requires original Linux x64 Mono CoreModule"]
fn original_baselib_socket_io() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [32, 32], Some(24));
    bind::install(&mut vm, &e);
    let addr_len = if version.starts_with("2020.") { 20 } else { 24 };
    let buf = vm.allocate_domain_storage(768, 8)?;
    let err = buf;
    let ip = buf + 64;
    let a = buf + 128;
    let b = buf + 160;
    let data = buf + 224;
    let out = buf + 256;
    let list = buf + 320;
    let poll_err = buf + 512;
    let pt = |x: usize| p(x as isize);
    let code = |vm: &mut Runtime, x: usize| -> R<i32> {
        Ok(i32::from_le_bytes(
            vm.read_native(x + 40, 4)?.try_into().unwrap(),
        ))
    };
    let check = |vm: &mut Runtime, want: i32| -> R<()> {
        assert_eq!(code(vm, err)?, want);
        vm.fill_guest_memory(err, 0, 48)
    };
    let op = |vm: &mut Runtime, key: &str, vals: &[Value]| -> anyhow::Result<Option<Value>> {
        let mut args = vals.to_vec();
        if key != "Close" {
            args.push(pt(err));
        }
        Ok(vm.invoke_static(asm, OWNER, &format!("Baselib_Socket_{key}"), &args)?)
    };
    let create = |vm: &mut Runtime, proto| -> anyhow::Result<Value> {
        let v = op(vm, "Create", &[n(1), n(proto)])?.unwrap();
        check(vm, 0)?;
        assert!(handle(vm, &v)? > 0);
        Ok(v)
    };
    vm.fill_guest_memory(buf, 0, 768)?;
    vm.fill_guest_memory(a, 0x55, 32)?;
    vm.write_native(ip, b"127.0.0.1\0")?;
    vm.invoke_static(
        asm,
        OWNER,
        "Baselib_NetworkAddress_Encode",
        &[pt(a), n(1), pt(ip), n(0), pt(err)],
    )?;
    assert_eq!(vm.read_native(a, addr_len)?, addr(1, 0)[..addr_len]);
    assert_eq!(vm.read_native(a + addr_len, 1)?, [0x55]);
    let server = create(&mut vm, 2)?;
    let client = create(&mut vm, 2)?;
    op(&mut vm, "Bind", &[server.clone(), pt(a), n(0)])?;
    op(&mut vm, "GetAddress", &[server.clone(), pt(a)])?;
    check(&mut vm, 0)?;
    let server_addr = vm.read_native(a, addr_len)?;
    assert_ne!(server_addr[16..18], [0, 0]);
    op(&mut vm, "TCP_Listen", &[server.clone()])?;
    let empty = op(&mut vm, "TCP_Accept", std::slice::from_ref(&server))?.unwrap();
    assert_eq!(handle(&mut vm, &empty)?, INVALID);
    check(&mut vm, 0)?;
    let other = create(&mut vm, 2)?;
    op(&mut vm, "Bind", &[other.clone(), pt(a), n(1)])?;
    // A prior error prevents any secondary calls or writes.
    op(&mut vm, "TCP_Connect", &[client.clone(), pt(a), n(0)])?;
    assert_eq!(code(&mut vm, err)?, 0x04000001);
    check(&mut vm, 0x04000001)?;
    op(&mut vm, "GetAddress", &[client.clone(), pt(b)])?;
    check(&mut vm, ARG)?;
    op(&mut vm, "TCP_Connect", &[client.clone(), pt(a), n(0)])?;
    check(&mut vm, 0)?;
    let ch = handle(&mut vm, &client)?;
    let sh = handle(&mut vm, &server)?;
    vm.write_native(list, &pollfd(ch, 4, err))?;
    vm.write_native(list + 24, &pollfd(sh, 1, err))?;
    op(&mut vm, "Poll", &[pt(list), n(2), n(0)])?;
    check(&mut vm, 0)?;
    assert_eq!(vm.read_native(list + 12, 4)?, 4u32.to_le_bytes());
    assert_eq!(vm.read_native(list + 36, 4)?, 1u32.to_le_bytes());
    let accepted = op(&mut vm, "TCP_Accept", std::slice::from_ref(&server))?.unwrap();
    assert_ne!(handle(&mut vm, &accepted)?, INVALID);
    let stream = |vm: &mut Runtime, name: &str, s: &Value, at, len| {
        op(vm, name, &[s.clone(), pt(at), n(len)])
    };
    assert_eq!(stream(&mut vm, "TCP_Recv", &accepted, out, 9)?, Some(n(0)));
    check(&mut vm, 0)?;
    vm.write_native(data, b"abcDEF")?;
    assert_eq!(stream(&mut vm, "TCP_Send", &client, data, 6)?, Some(n(6)));
    assert_eq!(stream(&mut vm, "TCP_Recv", &accepted, out, 2)?, Some(n(2)));
    op(&mut vm, "Close", std::slice::from_ref(&client))?;
    op(&mut vm, "Close", std::slice::from_ref(&client))?;
    assert_eq!(
        stream(&mut vm, "TCP_Recv", &accepted, out + 2, 9)?,
        Some(n(4))
    );
    assert_eq!(vm.read_native(out, 6)?, b"abcDEF");
    check(&mut vm, 0)?;
    assert_eq!(stream(&mut vm, "TCP_Recv", &accepted, out, 1)?, Some(n(0)));
    check(&mut vm, 0x04000004)?;
    vm.write_native(list, &pollfd(sh, 5, err))?;
    op(&mut vm, "Poll", &[pt(list), n(1), n(0)])?;
    check(&mut vm, ARG)?;
    op(&mut vm, "Close", std::slice::from_ref(&server))?;
    op(&mut vm, "TCP_Connect", &[other.clone(), pt(a), n(0)])?;
    let oh = handle(&mut vm, &other)?;
    vm.write_native(list, &pollfd(oh, 4, poll_err))?;
    op(&mut vm, "Poll", &[pt(list), n(1), n(0)])?;
    check(&mut vm, 0)?;
    assert_eq!(code(&mut vm, poll_err)?, 0x04000002);
    let udp = create(&mut vm, 1)?;
    let tx = create(&mut vm, 1)?;
    op(&mut vm, "Bind", &[udp.clone(), pt(a), n(0)])?;
    vm.write_native(list, &message(a, data, 3))?;
    vm.write_native(list + 24, &message(a, data + 3, 3))?;
    assert_eq!(stream(&mut vm, "UDP_Send", &tx, list, 2)?, Some(n(2)));
    let uh = handle(&mut vm, &udp)?;
    vm.write_native(list + 48, &pollfd(uh, 3, err))?;
    op(&mut vm, "Poll", &[pt(list + 48), n(1), n(0)])?;
    assert_eq!(vm.read_native(list + 60, 4)?, 3u32.to_le_bytes());
    vm.fill_guest_memory(out, 0xcc, 12)?;
    vm.write_native(list, &message(b, out, 2))?;
    vm.write_native(list + 24, &message(0, out + 4, 5))?;
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 2)?, Some(n(2)));
    assert_eq!(vm.read_native(out, 8)?, b"ab\xcc\xccDEF\xcc");
    assert_eq!(vm.read_native(b, 4)?, [127, 0, 0, 1]);
    assert_ne!(vm.read_native(b + 16, 2)?, [0; 2]);
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 2)?, Some(n(0)));
    check(&mut vm, 0)?;
    vm.write_native(list, &message(a, data, 3))?;
    vm.write_native(list + 24, &message(a, data, 70000))?;
    assert_eq!(stream(&mut vm, "UDP_Send", &tx, list, 2)?, Some(n(1)));
    check(&mut vm, SIZE)?;
    vm.write_native(list, &message(b, buf + 767, 3))?;
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 1)?, Some(n(0)));
    check(&mut vm, ARG)?;
    vm.write_native(list, &message(b, out, 3))?;
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 1)?, Some(n(1)));
    assert_eq!(vm.read_native(out, 3)?, b"abc");
    if vm
        .find_method(asm, OWNER, "Baselib_Socket_SetIPv4DontFragHeader", 3)
        .is_ok()
    {
        op(&mut vm, "SetIPv4DontFragHeader", &[udp.clone(), n(1)])?;
        assert_eq!(
            op(&mut vm, "GetIPv4DontFragHeader", &[udp.clone()])?,
            Some(n(1))
        );
        op(&mut vm, "SetIPv4DontFragHeader", &[udp.clone(), n(0)])?;
        assert_eq!(
            op(&mut vm, "GetIPv4DontFragHeader", &[udp.clone()])?,
            Some(n(0))
        );
        let v6 = op(&mut vm, "Create", &[n(2), n(1)])?.unwrap();
        check(&mut vm, 0)?;
        op(&mut vm, "GetIPv4DontFragHeader", &[v6])?;
        check(&mut vm, 0x04000006)?;
        op(&mut vm, "SetIPv4DontFragHeader", &[accepted, n(1)])?;
        check(&mut vm, 0x04000005)?;
    }
    // Real wrappers in the same CoreModule must share ports and packet queues.
    let reg = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        Ok(vm.invoke_static(
            asm,
            OWNER,
            &format!("Baselib_RegisteredNetwork_{name}"),
            args,
        )?)
    };
    let open = |vm: &mut Runtime, addr: usize| -> anyhow::Result<Value> {
        Ok(reg(
            vm,
            "Socket_UDP_Create",
            &[pt(addr), n(0), n(1), n(1), pt(err)],
        )?
        .unwrap())
    };
    let rejected = open(&mut vm, a)?;
    assert_eq!(handle(&mut vm, &rejected)?, 0);
    check(&mut vm, 0x04000001)?;
    vm.write_native(b, &addr(1, 0)[..addr_len])?;
    let sock = open(&mut vm, b)?;
    check(&mut vm, 0)?;
    assert_ne!(handle(&mut vm, &sock)?, 0);
    let call = |vm: &mut Runtime, name: &str, vals: &[Value]| -> anyhow::Result<Option<Value>> {
        let mut args = vec![sock.clone()];
        args.extend_from_slice(vals);
        if name != "Close" {
            args.push(pt(err));
        }
        reg(vm, &format!("Socket_UDP_{name}"), &args)
    };
    let has_df = vm.find_method(asm, OWNER, "Baselib_RegisteredNetwork_Socket_UDP_GetIPv4DontFragHeader", 2).is_ok();
    if has_df {
        // 6000.2 and 6000.4 expose only bool. Others have an int32
        // overload as well. Exercise every shipped public setter.
        let owner = vm.find_type(asm, OWNER)?;
        let module = vm.assembly(asm)?;
        let setters: Vec<_> = module.type_def(owner.token)?.methods.iter().copied().filter(|t| {
            module.method(*t).is_ok_and(|m| m.name == "Baselib_RegisteredNetwork_Socket_UDP_SetIPv4DontFragHeader")
        }).collect();
        assert!(!setters.is_empty());
        let set = |vm: &mut Runtime, setter, value| {
            vm.invoke(crysirror_dotnet::clr::MethodHandle::new(asm, setter), &[sock.clone(), n(value), pt(err)])
        };
        for &setter in &setters {
            for expected in [1, 0, 1] {
                set(&mut vm, setter, expected)?;
                check(&mut vm, 0)?;
                assert_eq!(call(&mut vm, "GetIPv4DontFragHeader", &[])?, Some(n(expected)));
                check(&mut vm, 0)?;
            }
        }
        let mut ipv6 = [0u8; 24];
        ipv6[15] = 1;
        ipv6[18] = 2;
        vm.write_native(list, &ipv6)?;
        let v6 = open(&mut vm, list)?;
        check(&mut vm, 0)?;
        reg(&mut vm, "Socket_UDP_GetIPv4DontFragHeader", &[v6.clone(), pt(err)])?;
        set(&mut vm, setters[0], 0)?;
        check(&mut vm, 0x04000006)?;
        assert_eq!(call(&mut vm, "GetIPv4DontFragHeader", &[])?, Some(n(1)));
        reg(&mut vm, "Socket_UDP_Close", &[v6])?;
    }
    call(&mut vm, "GetNetworkAddress", &[pt(b)])?;
    check(&mut vm, 0)?;
    let bound = vm.read_native(b, addr_len)?;
    assert_ne!(bound[16..18], [0, 0]);
    assert_ne!(bound, server_addr);
    let page = vm
        .invoke_static(
            asm,
            OWNER,
            "Baselib_Memory_AllocatePages",
            &[
                Value::I64(4096),
                Value::I64(1),
                Value::I64(1),
                n(4),
                pt(err),
            ],
        )?
        .unwrap();
    check(&mut vm, 0)?;
    let base = member(&vm, &page, "ptr")?.as_native_int()? as usize;
    let buffer = reg(&mut vm, "Buffer_Register", &[page.clone(), pt(err)])?.unwrap();
    check(&mut vm, 0)?;
    let slice = |vm: &mut Runtime, offset: i32, size: i32| -> anyhow::Result<Value> {
        Ok(reg(
            vm,
            "BufferSlice_Create",
            &[buffer.clone(), n(offset), n(size)],
        )?
        .unwrap())
    };
    let mut request = [0u8; 56];
    let put_slice = |vm: &mut Runtime, row: &mut [u8], s: &Value| -> R<()> {
        row[..8].copy_from_slice(&(member(vm, s, "id")?.as_native_int()? as i64).to_le_bytes());
        row[8..16].copy_from_slice(&(member(vm, s, "data")?.as_native_int()? as i64).to_le_bytes());
        row[16..20].copy_from_slice(&member(vm, s, "size")?.as_i32()?.to_le_bytes());
        row[20..24].copy_from_slice(&member(vm, s, "offset")?.as_i32()?.to_le_bytes());
        Ok(())
    };
    let short = slice(&mut vm, 128, 27)?;
    reg(&mut vm, "Endpoint_Create", &[pt(a), short, pt(err)])?;
    check(&mut vm, SIZE)?;
    let payload = slice(&mut vm, 32, 4)?;
    let endpoint = slice(&mut vm, 128, 28)?;
    let value = reg(
        &mut vm,
        "Endpoint_Create",
        &[pt(a), endpoint.clone(), pt(err)],
    )?
    .unwrap();
    check(&mut vm, 0)?;
    reg(
        &mut vm,
        "Endpoint_GetNetworkAddress",
        &[value, pt(ip), pt(err)],
    )?;
    assert_eq!(vm.read_native(ip, addr_len)?, server_addr);
    put_slice(&mut vm, &mut request, &payload)?;
    put_slice(&mut vm, &mut request[24..], &endpoint)?;
    request[48..56].copy_from_slice(&0x123456789a_i64.to_le_bytes());
    let req = buf + 576;
    let result = buf + 648;
    vm.write_native(req, &request)?;
    vm.write_native(base + 32, b"test")?;
    let submit = |vm: &mut Runtime, name: &str| call(vm, name, &[pt(req), n(1)]);
    let completion = |vm: &mut Runtime, name: &str| call(vm, name, &[pt(result), n(1)]);
    assert_eq!(submit(&mut vm, "ScheduleSend")?, Some(n(1)));
    assert_eq!(call(&mut vm, "ProcessSend", &[])?, Some(n(0)));
    assert_eq!(call(&mut vm, "WaitForCompletedSend", &[n(0)])?, Some(n(1)));
    assert_eq!(completion(&mut vm, "DequeueSend")?, Some(n(1)));
    assert_eq!(vm.read_native(result, 8)?, [1, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(vm.read_native(result + 8, 8)?, request[48..56]);
    vm.write_native(list, &message(b, out, 9))?;
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 1)?, Some(n(1)));
    assert_eq!(vm.read_native(out, 4)?, b"test");
    assert_eq!(vm.read_native(b, addr_len)?, bound);
    let empty = reg(&mut vm, "Endpoint_Create", &[pt(0), endpoint, pt(err)])?.unwrap();
    check(&mut vm, 0)?;
    assert_eq!(submit(&mut vm, "ScheduleRecv")?, Some(n(1)));
    assert_eq!(call(&mut vm, "ProcessRecv", &[])?, Some(n(0)));
    assert_eq!(call(&mut vm, "WaitForCompletedRecv", &[n(1)])?, Some(n(0)));
    vm.write_native(list, &message(b, data, 6))?;
    assert_eq!(stream(&mut vm, "UDP_Send", &udp, list, 1)?, Some(n(1)));
    assert_eq!(call(&mut vm, "ProcessRecv", &[])?, Some(n(0)));
    assert_eq!(completion(&mut vm, "DequeueRecv")?, Some(n(1)));
    assert_eq!(vm.read_native(result, 8)?, [1, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(vm.read_native(base + 32, 4)?, b"abcD");
    reg(
        &mut vm,
        "Endpoint_GetNetworkAddress",
        &[empty, pt(ip), pt(err)],
    )?;
    assert_eq!(vm.read_native(ip, addr_len)?, server_addr);
    assert_eq!(submit(&mut vm, "ScheduleSend")?, Some(n(1)));
    reg(&mut vm, "Buffer_Deregister", std::slice::from_ref(&buffer))?;
    vm.write_native(base + 32, b"new!")?;
    let stale = slice(&mut vm, 32, 4)?;
    assert_eq!(member(&vm, &stale, "id")?.as_native_int()?, 0);
    call(&mut vm, "ProcessSend", &[])?;
    assert_eq!(completion(&mut vm, "DequeueSend")?, Some(n(1)));
    assert_eq!(vm.read_native(result, 8)?, [0; 8]);
    assert_eq!(stream(&mut vm, "UDP_Recv", &udp, list, 1)?, Some(n(0)));
    check(&mut vm, 0)?;
    call(&mut vm, "Close", &[])?;
    if has_df {
        call(&mut vm, "GetIPv4DontFragHeader", &[])?;
        check(&mut vm, 0x01000003)?;
    }
    let reuse = create(&mut vm, 1)?;
    op(&mut vm, "Bind", &[reuse, pt(b), n(0)])?;
    check(&mut vm, 0)?;
    vm.invoke_static(asm, OWNER, "Baselib_Memory_ReleasePages", &[page, pt(err)])?;
    check(&mut vm, 0)?;
    vm.release_domain_storage(buf)?;
    Ok(())
}
