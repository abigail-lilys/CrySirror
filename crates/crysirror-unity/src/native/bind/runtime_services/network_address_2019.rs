// SPDX-License-Identifier: MPL-2.0
//! Pure Baselib numeric IPv4/v6 conversion; there are no socket or DNS calls.
use super::{R, Runtime, Shared, Value, host, on};
use std::net::Ipv6Addr;

const OWNER: &str = "Unity.Baselib.LowLevel.Binding";
const INVALID: u32 = 0x0100_0003;
const OUT_OF_RANGE: u32 = 0x0100_0004;

fn ptr(v: &Value) -> R<usize> {
    usize::try_from(v.as_native_int()?).map_err(|_| host("negative Baselib pointer"))
}

fn read_state(e: &super::Engine, vm: &mut Runtime, state: usize) -> R<bool> {
    if e.build_target == Some(24) && e.since(2020, 1) {
        return super::pages_2019::ErrorSlot::new(e, vm, &Value::NativeInt(state as isize))?
            .failed(vm);
    }
    vm.check_owned_guest_range(state, 40)?;
    Ok(vm.read_native(state, 4)? != [0; 4])
}

fn error(e: &super::Engine, vm: &mut Runtime, state: usize, code: u32) -> R<()> {
    if e.build_target == Some(24) && e.since(2020, 1) {
        return super::pages_2019::ErrorSlot::new(e, vm, &Value::NativeInt(state as isize))?
            .fail(vm, code as i32);
    }
    vm.write_native(state, &code.to_le_bytes())?;
    vm.write_native(state + 4, &[0])?;
    vm.write_native(state + 8, &[0; 28])?;
    Ok(())
}

fn input(vm: &mut Runtime, address: usize) -> R<Vec<u8>> {
    let mut bytes = Vec::new();
    // The longest accepted numeric form has 45 characters (mixed IPv6/v4).
    // A 46th non-NUL byte suffices to rule out a valid address.
    for i in 0..46 {
        let byte = address
            .checked_add(i)
            .ok_or_else(|| host("address overflow"))?;
        vm.check_owned_guest_range(byte, 1)?;
        let b = vm.read_native(byte, 1)?[0];
        if b == 0 {
            break;
        }
        bytes.push(b);
    }
    Ok(bytes)
}

fn ipv4(s: &[u8], out: &mut [u8]) -> bool {
    // Retail writes each recognized octet before testing whether the next
    // separator ends the address correctly, including invalid partial writes.
    let mut rest = s;
    for (i, w) in out.iter_mut().enumerate() {
        let n = rest
            .iter()
            .take(3)
            .take_while(|c| c.is_ascii_digit())
            .count();
        if n == 0 || (n > 1 && rest[0] == b'0') {
            return false;
        }
        let part = rest[..n]
            .iter()
            .fold(0u16, |a, c| a * 10 + u16::from(*c - b'0'));
        let Ok(part) = u8::try_from(part) else {
            return false;
        };
        *w = part;
        rest = &rest[n..];
        if rest.is_empty() {
            return i == 3;
        }
        if rest[0] != b'.' || i == 3 {
            return false;
        }
        rest = &rest[1..];
    }
    false
}

fn v4_text(b: &[u8]) -> String {
    format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3])
}

fn v6_text(b: &[u8]) -> String {
    let mapped = b[..10] == [0; 10] && b[10..12] == [255; 2];
    let groups = b[..if mapped { 12 } else { 16 }]
        .chunks_exact(2)
        .map(|w| format!("{:x}", u16::from_be_bytes(w.try_into().unwrap())))
        .collect::<Vec<_>>()
        .join(":");
    let mut text = if mapped {
        format!("{groups}:{}", v4_text(&b[12..]))
    } else {
        groups
    };
    // Retail compresses the longest *textual* run of '0' and ':' starting
    // at a group delimiter. Run length (not number of words) breaks a tie.
    let bytes = text.as_bytes();
    let mut best = (0, 3);
    for (i, byte) in bytes.iter().enumerate() {
        if i == 0 || *byte == b':' {
            let size = bytes[i..]
                .iter()
                .take_while(|c| matches!(**c, b':' | b'0'))
                .count();
            if size > best.1 {
                best = (i, size);
            }
        }
    }
    if best.1 > 3 {
        text.replace_range(best.0..best.0 + best.1, "::");
    }
    text
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2019, 1) {
        return;
    }
    let len = if e.build_target == Some(24) && e.since(2020, 1) {
        let ty = vm
            .assemblies()
            .find(|(_, a)| a.name == "UnityEngine.CoreModule")
            .and_then(|(asm, _)| {
                vm.find_type(asm, "Unity.Baselib.LowLevel.Binding+Baselib_NetworkAddress")
                    .ok()
            });
        let Some(len) = ty
            .and_then(|ty| vm.unmanaged_size(&ty).ok().flatten())
            .filter(|n| matches!(n, 20 | 24))
        else {
            return;
        };
        len
    } else {
        20
    };
    on(
        vm,
        e,
        OWNER,
        &["Baselib_NetworkAddress_Encode"],
        5,
        true,
        move |e, vm, a| {
            // Retail RVA e83290; x64 layout is 16 address bytes, 2 network-order
            // port bytes, one family byte and one zero padding byte.
            let dst = ptr(&a[0])?;
            let family = a[1].as_i32()?;
            let ip = ptr(&a[2])?;
            let port = a[3].as_i32()? as u16;
            let state = ptr(&a[4])?;
            if read_state(e, vm, state)? {
                return Ok(None);
            }
            if dst == 0 {
                error(e, vm, state, INVALID)?;
                return Ok(None);
            }
            vm.check_owned_guest_range(dst, len)?;
            let mut data = [0u8; 24];
            let ip = if ip == 0 || !matches!(family, 1 | 2) {
                Vec::new()
            } else {
                input(vm, ip)?
            };
            let valid = match family {
                1 => ipv4(&ip, &mut data[..4]),
                2 => std::str::from_utf8(&ip)
                    .ok()
                    .and_then(|s| s.parse::<Ipv6Addr>().ok())
                    .is_some_and(|v| {
                        data[..16].copy_from_slice(&v.octets());
                        true
                    }),
                _ => false,
            };
            if valid {
                data[16..18].copy_from_slice(&port.to_be_bytes());
                data[18] = family as u8;
            }
            vm.write_native(dst, &data[..len])?;
            if !valid {
                error(e, vm, state, INVALID)?;
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        OWNER,
        &["Baselib_NetworkAddress_Decode"],
        6,
        true,
        move |e, vm, a| {
            // Retail RVA e831a0. Port and family remain useful after string
            // output errors; a null or zero-length output skips formatting.
            let src = ptr(&a[0])?;
            let family_out = ptr(&a[1])?;
            let out = ptr(&a[2])?;
            let cap = a[3].as_i32()? as u32 as usize;
            let port_out = ptr(&a[4])?;
            let state = ptr(&a[5])?;
            if read_state(e, vm, state)? {
                return Ok(None);
            }
            if src == 0 {
                error(e, vm, state, INVALID)?;
                return Ok(None);
            }
            for (ptr, size) in [(out, cap), (port_out, 2), (family_out, 4)] {
                if ptr != 0 {
                    vm.check_owned_guest_range(ptr, size)?;
                }
            }
            vm.check_owned_guest_range(src, len)?;
            let data = vm.read_native(src, 20)?;
            let family = data[18] as u32;
            if out != 0 && cap > 0 {
                let (text, code) = match family {
                    0 => (None, INVALID),
                    1 => {
                        let mut v = v4_text(&data[..4]);
                        let code = if v.len() >= cap {
                            v.truncate(cap - 1);
                            OUT_OF_RANGE
                        } else {
                            0
                        };
                        (Some(v), code)
                    }
                    2 => {
                        let v = v6_text(&data[..16]);
                        if v.len() >= cap {
                            (None, OUT_OF_RANGE)
                        } else {
                            (Some(v), 0)
                        }
                    }
                    _ => (None, OUT_OF_RANGE),
                };
                if let Some(mut text) = text {
                    text.push('\0');
                    vm.write_native(out, text.as_bytes())?;
                }
                if code != 0 {
                    error(e, vm, state, code)?;
                }
            }
            if port_out != 0 {
                vm.write_native(port_out, &[data[17], data[16]])?;
            }
            if family_out != 0 {
                vm.write_native(family_out, &family.to_le_bytes())?;
            }
            Ok(None)
        },
    );
}

#[cfg(test)]
#[test]
#[ignore = "requires exact installed 2019 CoreModule declarations"]
fn installed_kks_2019_baselib_address_codec() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [32, 32]);
    crate::native::bind::install(&mut vm, &e);
    let dst = vm.allocate_domain_storage(20, 4)?;
    let ip = vm.allocate_domain_storage(64, 4)?;
    let tmp = vm.allocate_domain_storage(64, 4)?;
    let state = vm.allocate_domain_storage(40, 8)?;
    let port = vm.allocate_domain_storage(2, 2)?;
    let kind = vm.allocate_domain_storage(4, 4)?;
    let p = |a| Value::NativeInt(a as isize);
    let n = Value::I32;
    let encode = |vm: &mut Runtime, family: i32, ip: usize| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_NetworkAddress_Encode",
            &[p(dst), n(family), p(ip), n(391), p(state)],
        )
    };
    let decode = |vm: &mut Runtime, length| {
        vm.invoke_static(
            core,
            OWNER,
            "Baselib_NetworkAddress_Decode",
            &[p(dst), p(kind), p(tmp), n(length), p(port), p(state)],
        )
    };

    for (family, input, hex, display) in [
        (
            1,
            "192.0.2.128",
            "c000028000000000000000000000000001870100",
            Some("192.0.2.128"),
        ),
        (
            1,
            "192.0.002.128",
            "c000000000000000000000000000000000000000",
            None,
        ),
        (
            1,
            "255.2.256.4",
            "ff02000000000000000000000000000000000000",
            None,
        ),
        (1, "1.2.3", "0102030000000000000000000000000000000000", None),
        (
            2,
            "2001:0db8:0:0:1:0:0:1",
            "20010db800000000000100000000000101870200",
            Some("2001:db8::1:0:0:1"),
        ),
        (
            2,
            "::ffff:192.0.2.128",
            "00000000000000000000ffffc000028001870200",
            Some("::ffff:192.0.2.128"),
        ),
        (
            2,
            "::192.0.2.128",
            "000000000000000000000000c000028001870200",
            Some("::c000:280"),
        ),
        (
            2,
            "1:2:3:4:5:6:7::",
            "0001000200030004000500060007000001870200",
            Some("1:2:3:4:5:6:7:0"),
        ),
        (
            2,
            "2001::1%7",
            "0000000000000000000000000000000000000000",
            None,
        ),
    ] {
        vm.write_native(ip, format!("{input}\0").as_bytes())?;
        vm.fill_guest_memory(state, 0, 40)?;
        vm.fill_guest_memory(dst, 0xaa, 20)?;
        assert_eq!(encode(&mut vm, family, ip)?, None);
        let bytes = vm.read_native(dst, 20)?;
        let got: String = bytes.iter().map(|x| format!("{x:02x}")).collect();
        assert_eq!(got, hex, "{input}");
        let status = if display.is_some() { 0 } else { INVALID };
        assert_eq!(vm.read_native(state, 4)?, status.to_le_bytes(), "{input}");
        vm.fill_guest_memory(state, 0, 40)?;
        vm.fill_guest_memory(tmp, b'!', 64)?;
        assert_eq!(decode(&mut vm, 64)?, None);
        assert_eq!(vm.read_native(state, 4)?, status.to_le_bytes(), "{input}");
        if let Some(expect) = display {
            assert_eq!(
                vm.read_native(tmp, expect.len() + 1)?,
                format!("{expect}\0").as_bytes(),
                "{input}"
            );
            assert_eq!(vm.read_native(port, 2)?, 391u16.to_le_bytes());
            assert_eq!(vm.read_native(kind, 4)?, family.to_le_bytes());
        } else {
            assert_eq!(vm.read_native(tmp, 64)?, [b'!'; 64]);
            assert_eq!(vm.read_native(kind, 4)?, [0; 4]);
        }
    }
    for (family, input, expected) in [
        (1, "1.2.3.4", b"1.2\0".as_slice()),
        (2, "2001:db8::1", b"!!!!".as_slice()),
    ] {
        vm.write_native(ip, format!("{input}\0").as_bytes())?;
        vm.fill_guest_memory(state, 0, 40)?;
        encode(&mut vm, family, ip)?;
        vm.fill_guest_memory(tmp, b'!', 64)?;
        decode(&mut vm, 4)?;
        assert_eq!(vm.read_native(state, 4)?, OUT_OF_RANGE.to_le_bytes());
        assert_eq!(vm.read_native(tmp, 4)?, expected);
        assert_eq!(vm.read_native(port, 2)?, 391u16.to_le_bytes());
        assert_eq!(vm.read_native(kind, 4)?, family.to_le_bytes());

        vm.fill_guest_memory(dst, 0xaa, 20)?;
        encode(&mut vm, 1, 0)?; // a first error blocks secondary calls
        assert_eq!(vm.read_native(dst, 20)?, [0xaa; 20]);
    }
    vm.fill_guest_memory(state, 0, 40)?;
    vm.release_domain_storage(ip)?;
    assert!(encode(&mut vm, 1, ip).is_err(), "stale input pointer");
    for address in [dst, tmp, state, port, kind] {
        vm.release_domain_storage(address)?;
    }
    Ok(())
}
