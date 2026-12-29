// SPDX-License-Identifier: MPL-2.0
//! Baselib endpoints share a private address space within a player. Addresses
//! and handles are guest values. No host interfaces or descriptors are exposed.
use std::collections::{BTreeMap, VecDeque};

pub(super) const ARG: i32 = 0x0100_0003;
pub(super) const SIZE: i32 = 0x0100_0004;
pub(super) const LIMIT: i32 = 0x0100_0001;
const IN_USE: i32 = 0x0400_0001;
const UNREACHABLE: i32 = 0x0400_0002;
const DISCONNECTED: i32 = 0x0400_0004;
const WRONG_TYPE: i32 = 0x0400_0005;
const WRONG_FAMILY: i32 = 0x0400_0006;
const UDP: i32 = 1;
const TCP: i32 = 2;
pub(super) const RX_BYTES: usize = 128 * 1024;
const MAX_PACKETS: usize = 256;
const MAX_HANDLES: usize = 256;
pub(super) const INVALID: isize = -1;
pub(in super::super) type Result<T> = std::result::Result<T, i32>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Address {
    ip: [u8; 16],
    port: u16,
    family: u8,
    scope: u32,
}
impl Address {
    pub fn decode(raw: &[u8]) -> Result<Self> {
        let mut ip = [0; 16];
        let family = raw[18];
        let n = match family {
            1 => 4,
            2 => 16,
            _ => return Err(ARG),
        };
        ip[..n].copy_from_slice(&raw[..n]);
        let scope = if family == 2 && raw.len() == 24 {
            u32::from_le_bytes(raw[20..24].try_into().unwrap())
        } else {
            0
        };
        Ok(Self {
            ip,
            port: u16::from_be_bytes([raw[16], raw[17]]),
            family,
            scope,
        })
    }
    pub fn encode(self) -> [u8; 24] {
        let mut out = [0; 24];
        out[..16].copy_from_slice(&self.ip);
        out[16..18].copy_from_slice(&self.port.to_be_bytes());
        out[18] = self.family;
        out[20..].copy_from_slice(&self.scope.to_le_bytes());
        out
    }
    fn any(family: u8) -> Self {
        Self {
            family,
            ip: [0; 16],
            port: 0,
            scope: 0,
        }
    }
    fn wildcard(&self) -> bool {
        self.ip == [0; 16]
    }
    fn local(mut self) -> Self {
        if self.wildcard() {
            if self.family == 1 {
                self.ip[..4].copy_from_slice(&[127, 0, 0, 1]);
            } else {
                self.ip[15] = 1;
            }
        }
        self
    }
    fn check(&self, family: u8) -> Result<()> {
        if self.family != family {
            return Err(ARG);
        }
        if self.scope != 0
            || !(self.wildcard()
                || match family {
                    1 => self.ip[0] == 127,
                    _ => self.ip == std::net::Ipv6Addr::LOCALHOST.octets(),
                })
        {
            return Err(UNREACHABLE);
        }
        Ok(())
    }
    fn overlaps(self, other: Self) -> bool {
        self.family == other.family
            && self.port == other.port
            && (self.wildcard() || other.wildcard() || self.ip == other.ip)
    }
}

#[derive(Default)]
struct Socket {
    family: u8,
    protocol: i32,
    bound: Option<Address>,
    reuse: bool,
    dont_frag: bool,
    listen: bool,
    pending: VecDeque<isize>,
    // An accepted descriptor shares the listener's local endpoint.
    accepted: bool,
    peer: Option<isize>,
    failed: bool,
    stream: VecDeque<u8>,
    messages: VecDeque<(Address, Vec<u8>)>,
    bytes: usize,
}

#[derive(Default)]
pub(in super::super) struct Domain {
    handles: BTreeMap<isize, Socket>,
    next: isize,
    ephemeral: u16,
}

impl Domain {
    fn socket(&self, h: isize, proto: i32) -> Result<&Socket> {
        self.handles
            .get(&h)
            .filter(|s| s.protocol == proto)
            .ok_or(ARG)
    }
    pub fn create(&mut self, family: i32, protocol: i32) -> Result<isize> {
        if !matches!(family, 1 | 2) || !matches!(protocol, TCP | UDP) {
            return Err(ARG);
        }
        if self.handles.len() >= MAX_HANDLES {
            return Err(LIMIT);
        }
        let h = self.next.max(1);
        self.next = h.checked_add(1).ok_or(LIMIT)?;
        self.handles.insert(
            h,
            Socket {
                family: family as u8,
                protocol,
                ..Default::default()
            },
        );
        Ok(h)
    }
    pub fn close(&mut self, h: isize) {
        if let Some(s) = self.handles.remove(&h) {
            for pending in s.pending {
                self.handles.remove(&pending);
            }
        }
    }
    pub fn address(&self, h: isize) -> Result<Address> {
        self.handles.get(&h).and_then(|s| s.bound).ok_or(ARG)
    }
    pub fn bind(&mut self, h: isize, mut addr: Address, reuse: bool) -> Result<()> {
        let socket = self.handles.get(&h).ok_or(ARG)?;
        if socket.bound.is_some() {
            return Err(ARG);
        }
        addr.check(socket.family)?;
        let free = |address| {
            !self.handles.values().any(|s| {
                !s.accepted
                    && s.protocol == socket.protocol
                    && s.bound.is_some_and(|b| b.overlaps(address))
                    && !(s.reuse && reuse)
            })
        };
        if addr.port == 0 {
            // At most one candidate can be excluded per live socket.
            for _ in 0..=self.handles.len() {
                addr.port = self.ephemeral.max(49152);
                self.ephemeral = addr.port.wrapping_add(1);
                if free(addr) {
                    break;
                }
            }
        }
        if !free(addr) {
            return Err(IN_USE);
        }
        let s = self.handles.get_mut(&h).unwrap();
        s.bound = Some(addr);
        s.reuse = reuse;
        Ok(())
    }
    fn autobind(&mut self, h: isize, reuse: bool) -> Result<()> {
        let s = self.handles.get(&h).ok_or(ARG)?;
        if s.bound.is_none() {
            self.bind(h, Address::any(s.family), reuse)?;
        }
        Ok(())
    }
    pub fn listen(&mut self, h: isize) -> Result<()> {
        let s = self.socket(h, TCP)?;
        if s.peer.is_some() || s.failed {
            return Err(ARG);
        }
        self.autobind(h, false)?;
        self.handles.get_mut(&h).unwrap().listen = true;
        Ok(())
    }
    fn destination(&self, addr: Address, proto: i32) -> Option<isize> {
        self.handles
            .iter()
            .filter(|(_, s)| {
                s.protocol == proto
                    && (proto == UDP || s.listen)
                    && s.bound.is_some_and(|b| b.overlaps(addr))
            })
            .min_by_key(|(_, s)| s.bound.unwrap().wildcard())
            .map(|(&id, _)| id)
    }
    pub fn connect(&mut self, h: isize, addr: Address, reuse: bool) -> Result<()> {
        let s = self.socket(h, TCP)?;
        if s.peer.is_some() || s.listen || s.failed {
            return Err(ARG);
        }
        addr.check(s.family)?;
        self.autobind(h, reuse)?;
        let addr = addr.local();
        let Some(listener) = self.destination(addr, TCP) else {
            // Nonblocking connect reports a refused local port on Poll.
            self.handles.get_mut(&h).unwrap().failed = true;
            return Ok(());
        };
        let accepted = self.create(addr.family.into(), TCP)?;
        let s = self.handles.get_mut(&accepted).unwrap();
        s.bound = Some(addr);
        s.accepted = true;
        s.peer = Some(h);
        let client = self.handles.get_mut(&h).unwrap();
        client.peer = Some(accepted);
        client.bound = client.bound.map(Address::local);
        self.handles
            .get_mut(&listener)
            .unwrap()
            .pending
            .push_back(accepted);
        Ok(())
    }
    pub fn accept(&mut self, h: isize) -> Result<isize> {
        let s = self.handles.get_mut(&h).ok_or(ARG)?;
        if !s.listen {
            return Err(ARG);
        }
        Ok(s.pending.pop_front().unwrap_or(INVALID))
    }
    pub fn tcp_send(&mut self, h: isize, data: &[u8]) -> Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let peer = self.socket(h, TCP)?.peer.ok_or(DISCONNECTED)?;
        let s = self.handles.get_mut(&peer).ok_or(DISCONNECTED)?;
        let n = (RX_BYTES - s.stream.len()).min(data.len());
        s.stream.extend(&data[..n]);
        Ok(n)
    }
    pub fn tcp_head(&self, h: isize, size: usize) -> Result<Vec<u8>> {
        let s = self.socket(h, TCP)?;
        if s.stream.is_empty() && !s.peer.is_some_and(|p| self.handles.contains_key(&p)) {
            return Err(DISCONNECTED);
        }
        Ok(s.stream.iter().take(size).copied().collect())
    }
    pub fn tcp_consume(&mut self, h: isize, n: usize) {
        self.handles.get_mut(&h).unwrap().stream.drain(..n);
    }
    pub fn udp_send(&mut self, h: isize, to: Address, data: Vec<u8>) -> Result<bool> {
        let family = self.socket(h, UDP)?.family;
        to.check(family)?;
        if data.len() > if family == 1 { 65507 } else { 65527 } {
            return Err(SIZE);
        }
        self.autobind(h, false)?;
        let source = self.address(h)?.local();
        if let Some(peer) = self.destination(to.local(), UDP) {
            let dst = self.handles.get_mut(&peer).unwrap();
            if dst.messages.len() == MAX_PACKETS || dst.bytes + data.len() > RX_BYTES {
                return Ok(false);
            }
            dst.bytes += data.len();
            dst.messages.push_back((source, data));
        }
        Ok(true)
    }
    pub fn udp_head(&self, h: isize) -> Result<Option<&(Address, Vec<u8>)>> {
        Ok(self.socket(h, UDP)?.messages.front())
    }
    pub fn udp_consume(&mut self, h: isize) {
        let s = self.handles.get_mut(&h).unwrap();
        s.bytes -= s.messages.pop_front().unwrap().1.len();
    }
    pub fn dont_fragment(&mut self, h: isize, set: Option<bool>) -> Result<bool> {
        let s = self.handles.get_mut(&h).ok_or(ARG)?;
        if s.protocol != UDP {
            return Err(WRONG_TYPE);
        }
        if s.family != 1 {
            return Err(WRONG_FAMILY);
        }
        if let Some(v) = set {
            s.dont_frag = v;
        }
        Ok(s.dont_frag)
    }
    pub fn poll(&self, h: isize, requested: u32) -> Result<(u32, i32)> {
        let s = self.handles.get(&h).ok_or(ARG)?;
        if requested > 4 || (requested == 4 && s.protocol != TCP) {
            return Err(ARG);
        }
        if s.failed {
            return Ok((0, UNREACHABLE));
        }
        let (ready, err) = if s.protocol == UDP {
            (u32::from(!s.messages.is_empty()) | 2, 0)
        } else if s.listen {
            (u32::from(!s.pending.is_empty()), 0)
        } else if let Some(peer) = s.peer {
            let read = u32::from(!s.stream.is_empty());
            if let Some(other) = self.handles.get(&peer) {
                (
                    read | (u32::from(other.stream.len() < RX_BYTES) << 1) | 4,
                    0,
                )
            } else {
                (read, if read == 0 { DISCONNECTED } else { 0 })
            }
        } else {
            (0, 0)
        };
        Ok((ready & requested, err))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn domains_do_not_share_endpoints_and_conflicting_binds_are_atomic() {
        let mut a = Domain::default();
        let mut b = Domain::default();
        let v6 = Address::any(2);
        let first = a.create(2, UDP).unwrap();
        let second = a.create(2, UDP).unwrap();
        a.bind(first, v6, true).unwrap();
        let addr = a.address(first).unwrap().local();
        assert_eq!(a.bind(second, addr, false), Err(IN_USE));
        assert_eq!(a.address(second), Err(ARG));
        a.bind(second, addr, true).unwrap();
        let sender = b.create(2, UDP).unwrap();
        b.udp_send(sender, addr, vec![1]).unwrap();
        assert!(a.udp_head(first).unwrap().is_none() && a.udp_head(second).unwrap().is_none());
        let tx = a.create(2, UDP).unwrap();
        a.udp_send(tx, addr, vec![2]).unwrap();
        assert_eq!(a.udp_head(second).unwrap().unwrap().1, [2]);
        assert!(a.udp_head(first).unwrap().is_none());
        let mut remote = addr;
        remote.ip[0] = 0x20;
        assert_eq!(a.udp_send(tx, remote, vec![3]), Err(UNREACHABLE));
        assert_eq!(a.udp_send(tx, Address::any(1), vec![3]), Err(ARG));
        assert_eq!(a.dont_fragment(tx, None), Err(WRONG_FAMILY));
    }

    #[test]
    fn partial_stream_send_backpressure_and_graceful_eof() {
        let mut a = Domain::default();
        let listener = a.create(1, TCP).unwrap();
        let client = a.create(1, TCP).unwrap();
        a.listen(listener).unwrap();
        a.connect(client, a.address(listener).unwrap().local(), false)
            .unwrap();
        let remote = a.accept(listener).unwrap();
        a.close(listener);
        assert_eq!(a.tcp_send(client, &vec![42; RX_BYTES + 1]), Ok(RX_BYTES));
        assert_eq!(a.tcp_send(client, &[99]), Ok(0));
        assert_eq!(a.poll(client, 2), Ok((0, 0)));
        assert_eq!(a.tcp_head(remote, 2).unwrap(), [42, 42]);
        a.tcp_consume(remote, 2);
        assert_eq!(a.poll(client, 2), Ok((2, 0)));
        assert_eq!(a.tcp_send(client, &[0, 1, 2]), Ok(2));
        a.close(client);
        let buf = a.tcp_head(remote, usize::MAX).unwrap();
        assert_eq!(&buf[RX_BYTES - 2..], &[0, 1]);
        a.tcp_consume(remote, buf.len());
        assert_eq!(a.poll(remote, 1), Ok((0, DISCONNECTED)));
        assert_eq!(a.tcp_head(remote, 1), Err(DISCONNECTED));
        assert_eq!(a.tcp_send(client, &[]), Ok(0));
        let new_handle = a.create(1, TCP).unwrap();
        assert_ne!(client, new_handle);
        assert_eq!(a.tcp_send(remote, &[1]), Err(DISCONNECTED));
    }
}
