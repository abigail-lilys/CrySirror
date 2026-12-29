// SPDX-License-Identifier: MPL-2.0
//! IP Helper in the offline guest. The guest has a dual-stack software
//! loopback and no physical adapters, DHCP leases, gateways or DNS servers.
//! All pointers are into the caller's guest buffer, never host addresses.
use super::*;

const HEADER: usize = 448; // sizeof(IP_ADAPTER_ADDRESSES_LH) on Win64
const NAME: &[u8] = b"{00000000-0000-0000-0000-000000000001}\0";

struct List {
    base: u64,
    bytes: Vec<u8>,
}
impl List {
    fn alloc(&mut self, length: usize) -> usize {
        let offset = self.bytes.len().next_multiple_of(8);
        self.bytes.resize(offset + length, 0);
        offset
    }
    fn number(&mut self, at: usize, n: u32) {
        self.bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    fn link(&mut self, at: usize, offset: usize) {
        self.bytes[at..at + 8].copy_from_slice(&(self.base + offset as u64).to_le_bytes());
    }
    fn string(&mut self, field: usize, text: &str) {
        let pos = self.alloc(0);
        self.link(field, pos);
        self.bytes
            .extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    fn addresses(&mut self, family: u32, prefix: bool) {
        let mut next = if prefix { 176 } else { 24 };
        for af in [2u32, 23] {
            if family != 0 && family != af {
                continue;
            }
            let size = if prefix { 40 } else { 64 };
            let pos = self.alloc(size);
            self.link(next, pos);
            next = pos + 8;
            self.number(pos, size as u32);
            let length = if af == 2 { 16 } else { 28 };
            let sock = self.alloc(length);
            self.link(pos + 16, sock);
            self.number(pos + 24, length as u32);
            self.number(sock, af);
            let bits = if af == 2 {
                self.bytes[sock + 4] = 127;
                self.bytes[sock + 7] = u8::from(!prefix);
                8
            } else {
                self.bytes[sock + 23] = 1;
                128
            };
            if prefix {
                self.number(pos + 32, bits);
            } else {
                self.number(pos + 32, 2); // IpPrefixOriginWellKnown
                self.number(pos + 36, 2); // IpSuffixOriginWellKnown
                self.number(pos + 40, 4); // IpDadStatePreferred
                for at in [44, 48, 52] {
                    self.number(pos + at, u32::MAX);
                }
                self.bytes[pos + 56] = bits as u8;
            }
        }
    }
}

pub(super) fn enumerate(
    m: &mut Machine,
    family: u32,
    flags: u32,
    reserved: u64,
    buffer: u64,
) -> Res<Out> {
    let size = m.arg(4)?;
    if size == 0 || reserved != 0 || !matches!(family, 0 | 2 | 23) || buffer > u64::MAX - 2048 {
        return Ok(Out::Ret(87));
    }
    let mut a = List {
        base: buffer,
        bytes: vec![0; HEADER],
    };
    a.number(0, HEADER as u32);
    a.number(4, 1);
    a.link(16, HEADER);
    a.bytes.extend_from_slice(NAME);
    a.string(56, "");
    a.string(64, "Software Loopback Interface 1");
    if flags & 0x20 == 0 {
        a.string(72, "Loopback Pseudo-Interface 1");
    }
    a.number(92, 0x180);
    a.number(96, u32::MAX);
    a.number(100, 24); // IF_TYPE_SOFTWARE_LOOPBACK
    a.number(104, 1); // IfOperStatusUp
    a.number(108, 1);
    a.number(224, 1 << 24); // NET_LUID index 1
    a.number(228, 24 << 16);
    a.number(268, 1); // NET_IF_CONNECTION_DEDICATED
    if flags & 1 == 0 {
        a.addresses(family, false);
    }
    if flags & 0x10 != 0 {
        a.addresses(family, true);
    }
    let capacity = m.r32(size)? as usize;
    if buffer == 0 || capacity < a.bytes.len() {
        m.w32(size, a.bytes.len() as u32)?;
        return Ok(Out::Ret(111)); // ERROR_BUFFER_OVERFLOW
    }
    m.write(buffer, &a.bytes)?;
    Ok(Out::Ret(0))
}

/// MIB_IFROW uses a 256-WCHAR internal name and 32-bit interface counters.
pub(super) fn entry(m: &mut Machine, ptr: u64) -> Res<Out> {
    if ptr == 0 || ptr > u64::MAX - 860 {
        return Ok(Out::Ret(87));
    }
    if m.r32(ptr + 512)? != 1 {
        return Ok(Out::Ret(2));
    }
    let mut row = List {
        base: ptr,
        bytes: vec![0; 860],
    };
    let name = format!(r"\DEVICE\TCPIP_{}", std::str::from_utf8(NAME).unwrap());
    for (pair, unit) in row.bytes[..512]
        .chunks_exact_mut(2)
        .zip(name.encode_utf16())
    {
        pair.copy_from_slice(&unit.to_le_bytes());
    }
    row.number(512, 1);
    row.number(516, 24);
    row.number(520, u32::MAX);
    row.number(540, 1); // administratively up
    row.number(544, 5); // operational
    let description = b"Software Loopback Interface 1";
    row.number(600, description.len() as u32);
    row.bytes[604..604 + description.len()].copy_from_slice(description);
    m.write(ptr, &row.bytes)?;
    Ok(Out::Ret(0))
}

/// The sandbox has the same host name as GetComputerNameW, empty DNS
/// suffix and resolver list, and no routing, proxy or NetBIOS name lookup.
pub(super) fn parameters(m: &mut Machine, ptr: u64, size: u64) -> Res<Out> {
    if size == 0 {
        return Ok(Out::Ret(87));
    }
    if ptr == 0 || m.r32(size)? < 600 {
        m.w32(size, 600)?;
        return Ok(Out::Ret(111));
    }
    let mut info = [0; 600];
    info[..6].copy_from_slice(b"player");
    info[320] = 8; // HYBRID_NODETYPE
    m.write(ptr, &info)?;
    Ok(Out::Ret(0))
}
