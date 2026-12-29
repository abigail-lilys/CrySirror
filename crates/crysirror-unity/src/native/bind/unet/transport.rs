// SPDX-License-Identifier: MPL-2.0
use super::*;

type Net<T> = Result<T, i32>;
type Endpoint = (i32, i32);
const WRONG_HOST: i32 = 1;
const WRONG_CONNECTION: i32 = 2;
const WRONG_CHANNEL: i32 = 3;
const NO_RESOURCES: i32 = 4;
const BAD_MESSAGE: i32 = 5;
const TIMEOUT: i32 = 6;
const TOO_LONG: i32 = 7;
const WRONG_OPERATION: i32 = 8;
const VERSION_MISMATCH: i32 = 9;
const DNS_FAILURE: i32 = 11;
const USAGE: i32 = 12;
const MEMORY_LIMIT: usize = 16 << 20;
const MAX_EVENTS: usize = 8192;
const DATA: i32 = 0;
const CONNECT: i32 = 1;
const DISCONNECT: i32 = 2;
const NOTHING: i32 = 3;
const BROADCAST: i32 = 4;

#[derive(Clone)]
struct Packet {
    channel: i32,
    bytes: Arc<[u8]>,
}
struct Event {
    at: u64,
    endpoint: Endpoint,
    kind: i32,
    packet: Option<Packet>,
    notified: bool,
}
impl Event {
    fn size(&self) -> usize {
        self.packet.as_ref().map_or(0, |p| p.bytes.len())
    }
}
#[derive(Default, Clone, Copy)]
struct Counts {
    sent: u64,
    messages: u64,
    bytes: u64,
    received: u64,
    lost: u64,
    dropped: u64,
    overflow: u64,
}
#[derive(Default)]
struct Peer {
    remote: Endpoint,
    config: Arc<Settings>,
    sim: Simulator,
    direction: usize,
    queue: VecDeque<Packet>,
    counts: Counts,
    notify: Option<i32>,
    last_due: u64,
    ordered: BTreeMap<i32, u64>,
    tokens: u64,
    refreshed: u64,
    timeout: Option<u64>,
}
struct Host {
    port: i32,
    ws: bool,
    topology: Topology,
    peers: BTreeMap<i32, Peer>,
    counts: Counts,
    multicast: Option<Packet>,
    keys: Option<[i32; 3]>,
    discovery: Option<(i32, Arc<[u8]>)>,
    latency: (i32, i32),
}
struct Beacon {
    host: i32,
    port: i32,
    keys: [i32; 3],
    data: Arc<[u8]>,
    interval: u64,
    next: u64,
}
mod relay;
pub(super) struct Switch {
    relay: relay::Routes,
    clock: Instant,
    started: bool,
    global: Arc<Settings>,
    hosts: BTreeMap<i32, Host>,
    events: VecDeque<Event>,
    beacon: Option<Beacon>,
    next_scene: i32,
    counts: Counts,
    seed: u32,
    pub notices: Vec<(i32, Option<i32>)>,
}
impl Default for Switch {
    fn default() -> Self {
        Self {
            relay: Default::default(),
            clock: Instant::now(),
            started: false,
            global: Arc::default(),
            hosts: BTreeMap::new(),
            events: VecDeque::new(),
            beacon: None,
            next_scene: 1,
            counts: Counts::default(),
            seed: 1,
            notices: Vec::new(),
        }
    }
}
fn local_address(ip: &str) -> bool {
    ip.eq_ignore_ascii_case("localhost")
        || ip
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}
impl Switch {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis() as u64
    }
    fn random(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        self.seed
    }
    fn packet_limit(&self) -> i32 {
        self.global.int("MaxPacketSize", 2000)
    }
    fn host(&self, h: i32) -> Net<&Host> {
        self.hosts.get(&h).ok_or(WRONG_HOST)
    }
    fn host_mut(&mut self, h: i32) -> Net<&mut Host> {
        self.hosts.get_mut(&h).ok_or(WRONG_HOST)
    }
    fn peer(&self, (h, c): Endpoint) -> Net<&Peer> {
        self.host(h)?.peers.get(&c).ok_or(WRONG_CONNECTION)
    }
    fn peer_mut(&mut self, (h, c): Endpoint) -> Net<&mut Peer> {
        self.host_mut(h)?.peers.get_mut(&c).ok_or(WRONG_CONNECTION)
    }
    fn add_host(
        &mut self,
        topology: Topology,
        ip: &str,
        port: i32,
        ws: bool,
        latency: (i32, i32),
    ) -> Net<i32> {
        if !self.started
            || (!ip.is_empty() && !local_address(ip))
            || !(0..=65535).contains(&port)
            || latency.0 < 0
            || latency.0 > latency.1
        {
            return Err(USAGE);
        }
        if std::iter::once(&topology.standard)
            .chain(&topology.special)
            .any(|c| {
                c.packet() > self.packet_limit()
                    || c.packet() <= 0
                    || c.encrypted()
                    || c.int("UsePlatformSpecificProtocols", 0) != 0
            })
        {
            return Err(WRONG_OPERATION);
        }
        let free = |p: &i32| !self.hosts.values().any(|s| s.port == *p && s.ws == ws);
        let port = if port == 0 {
            (49152..=65535).find(free).ok_or(NO_RESOURCES)?
        } else if free(&port) {
            port
        } else {
            return Err(NO_RESOURCES);
        };
        let id = (0..self.global.int("MaxHosts", 16).min(256))
            .find(|i| !self.hosts.contains_key(i))
            .ok_or(NO_RESOURCES)?;
        self.hosts.insert(
            id,
            Host {
                port,
                ws,
                topology,
                peers: BTreeMap::new(),
                counts: Counts::default(),
                multicast: None,
                keys: None,
                discovery: None,
                latency,
            },
        );
        Ok(id)
    }
    fn reserve(&self, h: i32, special: i32) -> Net<(Endpoint, Arc<Settings>)> {
        let host = self.host(h)?;
        let free = |id: &i32| {
            !host.peers.contains_key(id) && !self.events.iter().any(|e| e.endpoint == (h, *id))
        };
        let t = &host.topology;
        if special != 0 {
            let config = t
                .special
                .get((special as usize).wrapping_sub(1))
                .ok_or(WRONG_CONNECTION)?;
            if !free(&special) {
                return Err(NO_RESOURCES);
            }
            return Ok(((h, special), config.clone()));
        }
        let offset = t.special.len() as i32;
        let id = (1..=t.max.clamp(0, 65534))
            .map(|i| offset + i)
            .find(free)
            .ok_or(NO_RESOURCES)?;
        Ok(((h, id), t.standard.clone()))
    }
    fn emit(&mut self, endpoint: Endpoint, kind: i32, packet: Option<Packet>, at: u64) {
        let ready = at <= self.now();
        self.events.push_back(Event {
            endpoint,
            kind,
            packet,
            at,
            notified: ready,
        });
        if ready {
            self.notices.push((endpoint.0, None))
        }
    }
    fn connect(
        &mut self,
        h: i32,
        address: &str,
        port: i32,
        special: i32,
        sim: Simulator,
    ) -> Net<i32> {
        let ws = self.host(h)?.ws;
        if !local_address(address) {
            return Err(DNS_FAILURE);
        }
        let dest = self
            .hosts
            .iter()
            .find(|(_, s)| s.port == port && s.ws == ws)
            .map(|(&id, _)| id)
            .ok_or(TIMEOUT)?;
        if dest == h {
            return Err(WRONG_OPERATION);
        }
        let (a, ca) = self.reserve(h, special)?;
        let (b, cb) = self.reserve(dest, 0)?;
        if ca.channels != cb.channels {
            return Err(VERSION_MISMATCH);
        }
        if self.events.len() + 2 > MAX_EVENTS
            || self.hosts.values().map(|s| s.peers.len()).sum::<usize>() >= 4096
        {
            return Err(NO_RESOURCES);
        }
        for (endpoint, remote, config, direction) in [(a, b, ca, 0), (b, a, cb, 1)] {
            self.host_mut(endpoint.0)?.peers.insert(
                endpoint.1,
                Peer {
                    remote,
                    tokens: config.burst(),
                    config,
                    sim,
                    direction,
                    ..Peer::default()
                },
            );
            self.emit(endpoint, CONNECT, None, 0)
        }
        Ok(a.1)
    }
    fn disconnect(&mut self, ep: Endpoint) -> Net<()> {
        let remote = self.peer(ep)?.remote;
        self.relay.drop_peer(ep,remote);
        for (h, c) in [ep, remote] {
            let peer = self.host_mut(h)?.peers.remove(&c).ok_or(WRONG_CONNECTION)?;
            self.emit((h, c), DISCONNECT, None, peer.last_due)
        }
        Ok(())
    }
    fn remove(&mut self, h: i32) -> Net<()> {
        let ids: Vec<_> = self.host(h)?.peers.keys().copied().collect();
        for id in ids {
            self.disconnect((h, id))?
        }
        self.relay.remove(h);
        self.hosts.remove(&h);
        self.events.retain(|e| e.endpoint.0 != h);
        self.notices.retain(|n| n.0 != h);
        if self.beacon.as_ref().is_some_and(|b| b.host == h) {
            self.beacon = None
        }
        Ok(())
    }
    fn space(&self, bytes: usize) -> bool {
        let mut count = self.events.len();
        let mut size = self.events.iter().map(Event::size).sum::<usize>();
        for s in self.hosts.values() {
            for p in s.peers.values() {
                count += p.queue.len();
                size += p.queue.iter().map(|m| m.bytes.len()).sum::<usize>();
            }
        }
        count < MAX_EVENTS && size.saturating_add(bytes) <= MEMORY_LIMIT
    }
    fn count(&mut self, ep: Endpoint, f: impl Fn(&mut Counts)) -> Net<()> {
        f(&mut self.peer_mut(ep)?.counts);
        f(&mut self.host_mut(ep.0)?.counts);
        f(&mut self.counts);
        Ok(())
    }
    fn send(&mut self, ep: Endpoint, msg: Packet, queue: bool) -> Net<()> {
        let peer = self.peer(ep)?;
        let cfg = peer.config.clone();
        let qos = *cfg
            .channels
            .get(msg.channel as usize)
            .ok_or(WRONG_CHANNEL)?;
        let len = msg.bytes.len();
        if len == 0 {
            return Err(BAD_MESSAGE);
        }
        if len > cfg.packet() as usize && !matches!(qos, 1 | 4 | 9 | 10) {
            return Err(TOO_LONG);
        }
        let fragment = if matches!(qos, 1 | 4 | 9 | 10) {
            cfg.int("FragmentSize", 500).clamp(1, cfg.packet()) as usize
        } else {
            cfg.packet() as usize
        };
        let fragments = len.div_ceil(fragment);
        // The QoS member documentation in the 2018.2 assembly specifies
        // 32 fragments. FragmentSize's generic description instead says 64.
        if fragments > 32 {
            return Err(TOO_LONG);
        }
        let latest = matches!(qos, 6 | 7);
        let replaces = queue && latest && peer.queue.iter().any(|p| p.channel == msg.channel);
        if !self.space(len)
            || (queue
                && !replaces
                && peer.queue.len() >= cfg.int("MaxSentMessageQueueSize", 512).max(0) as usize)
        {
            self.count(ep, |s| s.overflow += 1)?;
            return Err(NO_RESOURCES);
        }
        if queue {
            let pending = &mut self.peer_mut(ep)?.queue;
            if replaces {
                pending.retain(|p| p.channel != msg.channel);
            }
            pending.push_back(msg);
            return Ok(());
        }
        let remote = peer.remote;
        let sim = peer.sim;
        let (min, avg) = sim.delay[peer.direction];
        let (lo, hi) = self.host(ep.0)?.latency;
        let now = self.now();
        let sender = self.peer_mut(ep)?;
        let credit = now
            .saturating_sub(sender.refreshed)
            .saturating_mul(cfg.bandwidth())
            / 1000;
        let available = sender.tokens.saturating_add(credit).min(cfg.burst());
        let wait = (len as u64)
            .saturating_sub(available)
            .saturating_mul(1000)
            .div_ceil(cfg.bandwidth());
        sender.tokens = available.saturating_sub(len as u64);
        sender.refreshed = sender.refreshed.max(now).saturating_add(wait);
        let start = sender.refreshed;
        let reliable = matches!(qos, 3 | 4 | 5 | 7 | 8 | 10);
        let resend = if qos == 8 {
            cfg.int("AllCostTimeout", 20)
        } else {
            cfg.int("ResendTimeout", 1200)
        }
        .max(1) as u64;
        let deadline = start + cfg.int("DisconnectTimeout", 2000).max(1) as u64;
        let (mut sent, mut dropped, mut arrived, mut due) = (0, 0, 0, start);
        // Reassemble only when every fragment arrives. Resolve loss attempts
        // before enqueuing, with a bounded sample count per fragment.
        for _ in 0..fragments {
            let mut at = start;
            for _ in 0..64 {
                sent += 1;
                let delay = min as u64
                    + self.random() as u64 % (2 * (avg - min) as u64 + 1)
                    + lo as u64
                    + self.random() as u64 % ((hi - lo) as u64 + 1);
                if (self.random() as f64 / (u32::MAX as f64 + 1.0)) * 100.0 >= sim.loss as f64 {
                    due = due.max(at + delay);
                    arrived += 1;
                    break;
                }
                dropped += 1;
                at += resend;
                if !reliable || at >= deadline || sim.loss == 100.0 {
                    break;
                }
            }
        }
        self.count(ep, |s| {
            s.sent += sent;
            s.messages += 1;
            s.bytes += len as u64;
            s.lost += dropped
        })?;
        self.count(remote, |s| {
            s.dropped += dropped;
            s.received += arrived
        })?;
        if arrived != fragments as u64 {
            if reliable {
                self.peer_mut(ep)?.timeout.get_or_insert(deadline);
            }
            return Ok(());
        }
        let receiver = self.peer_mut(remote)?;
        let group = cfg.shared_order(msg.channel);
        if group.is_some() || matches!(qos, 2 | 5 | 9 | 10) {
            let last = receiver
                .ordered
                .entry(group.unwrap_or(msg.channel))
                .or_default();
            if due < *last && !reliable && group.is_none() {
                self.count(remote, |s| s.dropped += 1)?;
                return Ok(());
            }
            due = due.max(*last);
            *last = due;
        }
        receiver.last_due = receiver.last_due.max(due);
        if latest {
            self.events.retain(|e| {
                e.endpoint != remote || !e.packet.as_ref().is_some_and(|p| p.channel == msg.channel)
            });
        }
        self.emit(remote, DATA, Some(msg), due);
        Ok(())
    }
    fn flush(&mut self, ep: Endpoint) -> Net<()> {
        while let Some(msg) = self.peer_mut(ep)?.queue.pop_front() {
            if let Err(err) = self.send(ep, msg.clone(), false) {
                self.peer_mut(ep)?.queue.push_front(msg);
                return Err(err);
            }
        }
        if self.peer_mut(ep)?.notify.take().is_some() {
            self.notices.push((ep.0, Some(ep.1)))
        }
        Ok(())
    }
    fn poll(&mut self) {
        let now = self.now();
        let expired: Vec<_> = self
            .hosts
            .iter()
            .flat_map(|(&h, s)| {
                s.peers
                    .iter()
                    .filter_map(move |(&c, p)| p.timeout.filter(|&t| t <= now).map(|_| (h, c)))
            })
            .collect();
        for ep in expired {
            if self.peer(ep).is_ok() {
                let _ = self.disconnect(ep);
            }
        }
        for ev in &mut self.events {
            if !ev.notified && ev.at <= now {
                ev.notified = true;
                self.notices.push((ev.endpoint.0, None))
            }
        }
        let Some(b) = &mut self.beacon else { return };
        if now < b.next {
            return;
        }
        b.next = now + b.interval;
        let Some(port) = self.hosts.get(&b.host).map(|s| s.port) else {
            return;
        };
        let Some((&h, s)) = self
            .hosts
            .iter_mut()
            .find(|(i, s)| **i != b.host && s.port == b.port && !s.ws && s.keys == Some(b.keys))
        else {
            return;
        };
        s.discovery = Some((port, b.data.clone()));
        if self.events.len() < MAX_EVENTS
            && !self
                .events
                .iter()
                .any(|ev| ev.kind == BROADCAST && ev.endpoint.0 == h)
        {
            self.emit((h, 0), BROADCAST, None, 0)
        }
    }
}

fn status(vm: &mut Runtime, err: &Value, result: Net<i32>) -> Reply {
    put(vm, err, result.err().unwrap_or(0))?;
    number(result.unwrap_or(0))
}
fn key(a: &[Value]) -> R<[i32; 3]> {
    Ok([a[0].as_i32()?, a[1].as_i32()?, a[2].as_i32()?])
}
fn packet(vm: &Runtime, a: &[Value]) -> R<Packet> {
    Ok(Packet {
        channel: a[0].as_i32()?,
        bytes: read(vm, &a[1], a[2].as_i32()?)?.into(),
    })
}
impl Switch {
    fn receive(&mut self, vm: &mut Runtime, a: &[Value], specific: bool) -> Reply {
        let filter = if specific { Some(a[0].as_i32()?) } else { None };
        let now = self.now();
        let idx = self
            .events
            .iter()
            .position(|ev| ev.at <= now && filter.is_none_or(|h| ev.endpoint.0 == h));
        let ev = idx.and_then(|i| self.events.remove(i));
        let mut error = if filter.is_some_and(|h| !self.hosts.contains_key(&h)) {
            WRONG_HOST
        } else {
            0
        };
        if !specific {
            put(vm, &a[0], ev.as_ref().map_or(0, |e| e.endpoint.0))?
        }
        put(vm, &a[1], ev.as_ref().map_or(0, |e| e.endpoint.1))?;
        let msg = ev.as_ref().and_then(|e| e.packet.as_ref());
        put(vm, &a[2], msg.map_or(0, |m| m.channel))?;
        if let Some(msg) = msg {
            if !write(vm, &a[3], a[4].as_i32()?, &msg.bytes)? {
                error = TOO_LONG
            }
        }
        put(vm, &a[5], ev.as_ref().map_or(0, |e| e.size() as i32))?;
        put(vm, &a[6], error)?;
        number(ev.map_or(NOTHING, |e| e.kind))
    }
    fn statistic(&self, name: &str, h: i32, c: i32, arity: usize, time: i32) -> Net<i32> {
        let counts = match arity {
            0 => self.counts,
            2 => self.host(h)?.counts,
            _ => self.peer((h, c))?.counts,
        };
        let ratio = |part: u64, total: u64| (part.saturating_mul(100) / total.max(1)) as i32;
        let base = name
            .strip_suffix("ForConnection")
            .or_else(|| name.strip_suffix("ForHost"))
            .unwrap_or(name);
        Ok(match base {
            "GetIncomingMessageQueueSize" => self
                .events
                .iter()
                .filter(|e| e.endpoint.0 == h && e.notified)
                .count() as i32,
            "GetOutgoingMessageQueueSize" => self
                .host(h)?
                .peers
                .values()
                .map(|p| p.queue.len())
                .sum::<usize>() as i32,
            "GetCurrentIncomingMessageAmount" => self.events.len() as i32,
            "GetCurrentOutgoingMessageAmount" => self.hosts.values()
                .flat_map(|host| host.peers.values()).map(|peer| peer.queue.len()).sum::<usize>() as i32,
            "GetPacketReceivedRate" => (1000 * counts.received / self.now().max(1)) as i32,
            "GetRemotePacketReceivedRate" => {
                let remote = self.peer((h, c))?.remote;
                (1000 * self.peer(remote)?.counts.received / self.now().max(1)) as i32
            }
            "GetIncomingPacketCountForAllHosts" | "GetIncomingPacketCount" => {
                counts.received as i32
            }
            "GetIncomingPacketDropCountForAllHosts"
            | "GetIncomingPacketLossCount"
            | "GetNetworkLostPacketNum" => counts.dropped as i32,
            "GetOutgoingPacketCount" => counts.sent as i32,
            "GetOutgoingMessageCount" => counts.messages as i32,
            // In-process messages have no wire header or protocol traffic.
            "GetOutgoingFullBytesCount" | "GetOutgoingUserBytesCount" => counts.bytes as i32,
            "GetOutgoingSystemBytesCount" => 0,
            "GetOutgoingPacketNetworkLossPercent" => ratio(counts.lost, counts.sent),
            "GetOutgoingPacketOverflowLossPercent" => {
                ratio(counts.overflow, counts.sent + counts.overflow)
            }
            "GetPacketSentRate" => (1000 * counts.sent / self.now().max(1)) as i32,
            "GetAckBufferCount" => self.peer((h, c))?.config.int("AcksType", 1) * 32,
            "GetMaxAllowedBandwidth" => self.peer((h, c))?.config.bandwidth() as i32,
            "GetCurrentRTT" | "GetCurrentRtt" => {
                let p = self.peer((h, c))?;
                let mut ms = 0i64;
                for (lo, hi) in [self.host(h)?.latency, self.host(p.remote.0)?.latency] {
                    ms += (i64::from(lo) + i64::from(hi)) / 2
                }
                (ms + i64::from(p.sim.delay[0].1) + i64::from(p.sim.delay[1].1))
                    .min(i32::MAX as i64) as i32
            }
            "GetRemoteDelayTimeMS" => (self.now() as i32).wrapping_sub(time),
            _ => return Err(USAGE),
        })
    }
}
impl Domain {
    pub(super) fn call(&mut self, vm: &mut Runtime, name: &str, a: &[Value]) -> Reply {
        let s = &mut self.net;
        let arg = |i: usize| a[i].as_i32();
        let ep = || -> R<Endpoint> { Ok((arg(0)?, arg(1)?)) };
        let err = || a.last().expect("error slot of registered UNet method");
        s.poll();
        match name {
            "GetNetIOTimeuS" => number(self.last_io_us),
            "InitWithNoParameters"
            | "InitializeClass"
            | "InitWithParameters"
            | "InitializeClassWithConfig" => {
                let global = if a.is_empty() {
                    Arc::default()
                } else {
                    self.configs.global(vm, &a[0])?
                };
                if !s.started {
                    *s = Switch {
                        started: true,
                        global,
                        ..Switch::default()
                    }
                }
                Ok(None)
            }
            "Shutdown" | "Cleanup" => {
                // Config wrappers have a separate lifetime. Reusing a handle
                // here lets a late finalizer destroy the next session's config.
                *s = Switch::default();
                self.ready = None;
                self.event = None;
                Ok(None)
            }
            "IsStartedInternal" | "get_IsStarted" => number(s.started as i32),
            "AddSceneId" => {
                s.next_scene = s.next_scene.max(arg(0)?.saturating_add(1));
                Ok(None)
            }
            "GetNextSceneId" => {
                let id = s.next_scene;
                s.next_scene = id.wrapping_add(1);
                number(id)
            }
            "GetMaxPacketSize" => number(s.packet_limit()),
            "GetNetworkTimestamp" => number(s.now() as i32),
            "GetHostPort" => number(s.host(arg(0)?).map_or(-1, |h| h.port)),
            "SetNetworkEventAvailableCallback" | "SetConnectionReadyForSendCallback" => {
                let cb = if a[0].is_null() {
                    None
                } else {
                    Some(Arc::new(vm.root(a[0].as_object()?)?))
                };
                if name == "SetNetworkEventAvailableCallback" {
                    self.event = cb
                } else {
                    self.ready = cb
                }
                Ok(None)
            }
            "AddHostInternal"
            | "AddHostWrapper"
            | "AddHostWrapperWithoutIp"
            | "AddWsHostWrapper"
            | "AddWsHostWrapperWithoutIp"
            | "AddWsHostInternal" => {
                let topology = self.configs.topology(vm, &a[0])?;
                let ws = name.starts_with("AddWs");
                let idx = if name.ends_with("WithoutIp") { 1 } else { 2 };
                let ip = if idx == 1 || a[1].is_null() {
                    String::new()
                } else {
                    text(vm, &a[1])?
                };
                let latency = if ws {
                    (0, 0)
                } else {
                    (arg(idx + 1)?, arg(idx + 2)?)
                };
                number(
                    s.add_host(topology, &ip, arg(idx)?, ws, latency)
                        .unwrap_or(-1),
                )
            }
            "ConnectAsNetworkHost"|"ConnectToNetworkPeer"|"DisconnectNetworkHost"|"ReceiveRelayEventFromHost"|"Internal_ConnectEndPoint"|"SetPacketStat"=>s.relay_call(vm,name,a),
            // 2019.4 renamed the relay calls; the argument layouts are unchanged.
            "ConnectAsNetworkHostInternal" | "ConnectToNetworkPeerInternal" | "ReceiveRelayEventFromHostInternal" => {
                s.relay_call(vm, name.trim_end_matches("Internal"), a)
            }
            // 368A50 is empty: multicast locks are an Android Wi-Fi concept.
            "SetMulticastLock" => Ok(None),
            // C93DF0 LoadLibraryW's a game-supplied native plug-in. Native
            // plug-ins are never executed here, so the load takes the
            // original "Could not find supplied encryption library." path
            // and encryption stays inactive.
            "UnloadEncryptionLibraryInternal" => Ok(None),
            "IsEncryptionActiveInternal" => number(0),
            // C92AC0: without a plug-in the safe size is the requested size.
            "GetEncryptionSafeMaxPacketSizeInternal" => number(i32::from(arg(0)? as u16)),
            "RemoveHost" => number(s.remove(arg(0)?).is_ok() as i32),
            "Connect" | "ConnectWithSimulator" | "ConnectWithSimulatorInternal" => {
                let sim = if a.len() == 6 {
                    self.configs
                        .simulator(vm, &a[5], name.ends_with("Internal"))?
                } else {
                    Simulator::default()
                };
                let address = text(vm, &a[1])?;
                status(
                    vm,
                    &a[4],
                    s.connect(arg(0)?, &address, arg(2)?, arg(3)?, sim),
                )
            }
            "GetConnectionInfo" => {
                let port = s
                    .peer(ep()?)
                    .and_then(|p| s.host(p.remote.0))
                    .map(|h| h.port);
                put(vm, &a[2], port.unwrap_or(0))?;
                let (network,node)=s.relay.identity(ep()?);
                out(vm, &a[3], Value::I64(network))?;
                put(vm, &a[4], node)?;
                put(vm, &a[5], port.err().unwrap_or(0))?;
                Ok(Some(if port.is_ok() {
                    Value::Object(vm.string("127.0.0.1")?)
                } else {
                    Value::Null
                }))
            }
            "Disconnect" => status(vm, err(), s.disconnect(ep()?).map(|_| 1)),
            "Receive" | "ReceiveFromHost" | "PopData" | "PopDataFromHost" => {
                s.receive(vm, a, name.ends_with("FromHost"))
            }
            "Send" | "SendWrapper" | "QueueMessageForSendingWrapper" => {
                let msg = packet(vm, &a[2..])?;
                status(
                    vm,
                    err(),
                    s.send(ep()?, msg, name.starts_with("Queue")).map(|_| 1),
                )
            }
            "SendQueuedMessages" => status(vm, err(), s.flush(ep()?).map(|_| 1)),
            "NotifyConnectionSendable" | "NotifyWhenConnectionReadyForSend" => {
                let ep = ep()?;
                let level = if a.len() == 4 { arg(2)? } else { 0 };
                let result = s.peer_mut(ep).map(|p| {
                    let ready = p.queue.len() <= level.max(0) as usize;
                    p.notify = (!ready).then_some(level);
                    ready
                });
                if result == Ok(true) {
                    s.notices.push((ep.0, Some(ep.1)))
                }
                status(vm, err(), result.map(|_| 1))
            }
            "StartSendMulticast" | "StartSendMulticastInternal" => {
                let msg = packet(vm, &a[1..])?;
                let result = s.host_mut(arg(0)?).and_then(|h| {
                    if h.multicast.is_some() {
                        return Err(WRONG_OPERATION);
                    }
                    if msg.channel as usize >= h.topology.standard.channels.len() {
                        return Err(WRONG_CHANNEL);
                    }
                    h.multicast = Some(msg);
                    Ok(1)
                });
                status(vm, err(), result)
            }
            "SendMulticast" => {
                let ep = ep()?;
                let r = s
                    .host(ep.0)
                    .and_then(|h| h.multicast.clone().ok_or(WRONG_OPERATION))
                    .and_then(|msg| s.send(ep, msg, false));
                status(vm, err(), r.map(|_| 1))
            }
            "FinishSendMulticast" => status(
                vm,
                err(),
                s.host_mut(arg(0)?)
                    .and_then(|h| h.multicast.take().map(|_| 1).ok_or(WRONG_OPERATION)),
            ),
            "SetBroadcastCredentials" => {
                let keys = key(&a[1..])?;
                let result = s.host_mut(arg(0)?).map(|h| h.keys = Some(keys));
                put(vm, err(), result.err().unwrap_or(0))?;
                Ok(None)
            }
            "StartBroadcastDiscovery" | "StartBroadcastDiscoveryWithData" | "StartBroadcastDiscoveryWithoutData" => {
                let h = arg(0)?;
                let port = arg(1)?;
                let interval = arg(a.len() - 2)?;
                let data = if a.len() == 9 {
                    read(vm, &a[5], arg(6)?)?
                } else {
                    vec![]
                };
                let keys = key(&a[2..])?;
                let result = s.host(h).map(|_| ()).and_then(|_| {
                    if s.beacon.is_some() {
                        return Err(WRONG_OPERATION);
                    }
                    if !(1..=65535).contains(&port) || interval <= 0 {
                        return Err(USAGE);
                    }
                    s.beacon = Some(Beacon {
                        host: h,
                        port,
                        keys,
                        interval: interval as u64,
                        next: 0,
                        data: data.into(),
                    });
                    s.poll();
                    Ok(1)
                });
                status(vm, err(), result)
            }
            "IsBroadcastDiscoveryRunning" => number(s.beacon.is_some() as i32),
            "StopBroadcastDiscovery" => {
                s.beacon = None;
                Ok(None)
            }
            "GetBroadcastConnectionInfo"
            | "GetBroadcastConnectionMessageInternal"
            | "GetBroadcastConnectionMessage" => {
                let found = s
                    .host(arg(0)?)
                    .and_then(|h| h.discovery.as_ref().ok_or(WRONG_OPERATION));
                let mut code = found.err().unwrap_or(0);
                if a.len() == 3 {
                    put(vm, &a[1], found.map_or(0, |v| v.0))?;
                    put(vm, err(), code)?;
                    return Ok(Some(if found.is_ok() {
                        Value::Object(vm.string("127.0.0.1")?)
                    } else {
                        Value::Null
                    }));
                }
                if let Ok((_, data)) = found {
                    if !write(vm, &a[1], arg(2)?, data)? {
                        code = TOO_LONG
                    }
                }
                put(vm, &a[3], found.map_or(0, |v| v.1.len() as i32))?;
                put(vm, err(), code)?;
                Ok(None)
            }
            _ => {
                let r = s.statistic(
                    name,
                    if !a.is_empty() { arg(0)? } else { 0 },
                    if a.len() > 2 { arg(1)? } else { 0 },
                    a.len(),
                    if a.len() == 4 { arg(2)? } else { 0 },
                );
                if a.is_empty() {
                    number(r.map_err(|_| host(format!("unsupported UNet statistic {name}")))?)
                } else {
                    status(vm, err(), r)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(loss: f32) -> (Switch, Endpoint, Endpoint) {
        let mut s = Switch {
            started: true,
            ..Switch::default()
        };
        let mut cfg = Settings::default();
        cfg.channels = vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let t = Topology::new_for_test(cfg);
        let left = s
            .add_host(t.clone(), "127.0.0.1", 0, false, (0, 0))
            .unwrap();
        let right = s.add_host(t, "localhost", 0, false, (0, 0)).unwrap();
        let port = s.host(right).unwrap().port;
        let c = s
            .connect(
                left,
                "::1",
                port,
                0,
                Simulator {
                    loss,
                    ..Simulator::default()
                },
            )
            .unwrap();
        let ep = (left, c);
        let remote = s.peer(ep).unwrap().remote;
        s.events.clear();
        s.notices.clear();
        (s, ep, remote)
    }
    fn message(channel: i32, byte: u8, len: usize) -> Packet {
        Packet {
            channel,
            bytes: vec![byte; len].into(),
        }
    }
    #[test]
    fn legacy_queue_and_rates_follow_both_endpoints() {
        let (mut s, ep, to) = pair(0.);
        let queued = |s: &Switch| s.statistic("GetCurrentOutgoingMessageAmount",0,0,0,0).unwrap();
        assert_eq!(queued(&s),0);
        s.send(ep, message(0, 7, 8), true).unwrap();
        assert_eq!(queued(&s),1);
        s.flush(ep).unwrap();
        assert_eq!(queued(&s),0);
        let rate = |name, (h,c)| s.statistic(name,h,c,3,0).unwrap();
        assert!(rate("GetPacketReceivedRate",to)>0);
        assert!(rate("GetRemotePacketReceivedRate",ep)>0);
        assert_eq!(rate("GetPacketReceivedRate",ep),0);
        assert_eq!(rate("GetRemotePacketReceivedRate",to),0);
    }

    #[test]
    fn unet_reassembles_one_message_and_tracks_fragments() {
        let (mut s, ep, to) = pair(0.);
        assert_eq!(s.send(ep, message(0, 2, 1441), false), Err(TOO_LONG));
        s.send(ep, message(4, 3, 1501), false).unwrap();
        assert_eq!(s.peer(ep).unwrap().counts.sent, 4);
        assert_eq!(s.peer(to).unwrap().counts.received, 4);
        assert_eq!(s.counts.messages, 1);
        assert_eq!(s.events.len(), 1);
        assert_eq!(
            s.events[0].packet.as_ref().unwrap().bytes.as_ref(),
            &[3; 1501]
        );
        assert_eq!(s.send(ep, message(9, 2, 16001), false), Err(TOO_LONG));
    }
    #[test]
    fn unet_state_updates_coalesce_on_both_sides() {
        let (mut s, ep, to) = pair(0.);
        for ch in [6, 7] {
            for byte in 0..5 {
                s.send(ep, message(ch, byte, 1), true).unwrap();
            }
        }
        assert_eq!(s.peer(ep).unwrap().queue.len(), 2);
        s.flush(ep).unwrap();
        s.send(ep, message(7, 11, 1), false).unwrap();
        assert_eq!(s.events.len(), 2);
        for (event, byte) in s.events.iter().zip([4, 11]) {
            assert_eq!(event.endpoint, to);
            assert_eq!(event.packet.as_ref().unwrap().bytes[0], byte);
        }
    }
    #[test]
    fn unet_shared_order_waits_for_previous_channel() {
        let (mut s, ep, to) = pair(0.);
        let sender = s.peer_mut(ep).unwrap();
        Arc::make_mut(&mut sender.config).group(vec![0, 3]);
        sender.sim.delay[0] = (1000, 1000);
        s.send(ep, message(3, 1, 1), false).unwrap();
        s.peer_mut(ep).unwrap().sim.delay[0] = (0, 0);
        s.send(ep, message(0, 2, 1), false).unwrap();
        assert!(s.notices.is_empty());
        assert_eq!(s.events[0].at, s.events[1].at);
        s.clock -= std::time::Duration::from_secs(2);
        s.poll();
        assert_eq!(s.notices, [(to.0, None), (to.0, None)]);
    }
    #[test]
    fn unet_loss_only_times_out_reliable_connections() {
        let (mut s, ep, to) = pair(100.);
        s.send(ep, message(0, 1, 1), false).unwrap();
        assert!(s.peer(ep).unwrap().timeout.is_none());
        s.send(ep, message(5, 2, 1), false).unwrap();
        assert!(s.events.is_empty());
        assert!(s.peer(ep).unwrap().timeout.is_some());
        s.clock -= std::time::Duration::from_secs(3);
        s.poll();
        assert!(s.peer(ep).is_err() && s.peer(to).is_err());
        assert_eq!(s.events.len(), 2);
        assert!(s.events.iter().all(|ev| ev.kind == DISCONNECT));
    }
    #[test]
    fn unet_session_and_delay_are_isolated() {
        let (mut s, ep, to) = pair(0.);
        let (other, _, _) = pair(0.);
        s.peer_mut(ep).unwrap().sim.delay[0] = (3000, 3000);
        s.send(ep, message(2, 1, 1), false).unwrap();
        s.peer_mut(ep).unwrap().sim.delay[0] = (0, 0);
        s.send(ep, message(2, 2, 1), false).unwrap();
        assert_eq!(s.peer(to).unwrap().counts.dropped, 1);
        assert!(s.notices.is_empty());
        s.clock -= std::time::Duration::from_secs(4);
        s.poll();
        s.poll();
        assert_eq!(s.notices, [(to.0, None)]);
        assert!(other.events.is_empty());
    }
}
