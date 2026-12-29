// SPDX-License-Identifier: MPL-2.0
//! The DSPGraph state behind the 2019.4 native graph (UnityPlayer
//! 144D50..14D2E0). A command block queues commands (14D1D0) that
//! `Complete` hands to the graph (148DD0) and the next `BeginMix` applies
//! in order (14BFB0). Node index 0 is the root: one inlet and one outlet of
//! the graph's channel count, mixed into the graph's root buffer, and
//! advancing the DSP clock by the read length when it runs (14BB00).
//! Main-thread work (job disposal, node events, update request callbacks)
//! is posted as events that `Update` drains (14BB20).
use super::{H, Handles};
use crysirror_dotnet::clr::{Runtime, heap::RootedObject};
use std::collections::{BTreeMap, HashMap, VecDeque};

pub(super) const ROOT: usize = 0;

#[derive(Clone, Copy)]
pub(super) struct Port {
    pub channels: u32,
    pub format: i32,
}

pub(super) struct Param {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub keys: Vec<(u64, f32)>,
}

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub id: i32,
    pub destroy: bool,
    pub ptr: usize,
}

pub(super) struct Node {
    pub handle: H,
    pub reflection: isize,
    pub job: usize,
    pub params: Vec<Param>,
    pub providers: Vec<Vec<Option<Slot>>>,
    /// Whether each provider item was declared as an array.
    pub arrays: Vec<bool>,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    /// The last block written to each outlet (interleaved).
    pub out_buffers: Vec<Vec<f32>>,
}

pub(super) struct Connection {
    pub handle: H,
    pub output: (usize, usize),
    pub input: (usize, usize),
    pub value: [f32; 4],
    pub keys: Vec<(u64, [f32; 4])>,
}

pub(super) enum Cmd {
    Create { node: H, reflection: isize, job: usize, params: Vec<[f32; 3]>, providers: Vec<(bool, i32)> },
    SetFloat { node: H, reflection: isize, index: u32, value: f32, length: u32 },
    Key { node: H, reflection: isize, index: u32, clock: u64, value: f32, sustain: bool },
    Update { node: H, request: Option<H>, update: usize, update_reflection: isize, reflection: isize },
    Connect { connection: H, output: H, output_port: i32, input: H, input_port: i32 },
    DisconnectHandle(H),
    Disconnect { output: H, output_port: i32, input: H, input_port: i32 },
    Attenuation { connection: H, value: [f32; 4], length: u32 },
    AttenuationKey { connection: H, clock: u64, value: [f32; 4], sustain: bool },
    Release(H),
    Port { node: H, channels: i32, format: i32, inlet: bool },
    Provider { node: H, item: i32, index: i32, id: i32, destroy: bool, insert: bool },
    RemoveProvider { node: H, item: i32, index: i32 },
}

/// Managed work an applied command needs, run after the graph is unlocked.
pub(super) enum Action {
    Init { reflection: isize, job: usize },
    Update { request: Option<H>, node: H, update: usize, update_reflection: isize, reflection: isize, job: usize, matches: bool },
    DestroyProvider(i32),
    FreeProviderPtr(usize),
}

pub(super) enum Event {
    Released { node: H, reflection: isize, job: usize },
    Node { node: H, hash: i64, bytes: Vec<u8> },
    Request { request: H, update: usize, error: bool },
}

pub(super) struct Request {
    pub fence: isize,
    pub node: H,
    pub callback: Option<RootedObject>,
    pub update: usize,
    pub error: bool,
}

pub(super) struct Graph {
    pub legacy: bool,
    pub handle: H,
    pub format: i32,
    pub channels: u32,
    pub buffer_size: u32,
    pub rate: u32,
    pub clock: u64,
    pub read_length: u32,
    pub nodes: Vec<Option<Node>>,
    pub connections: Vec<Option<Connection>>,
    pub blocks: HashMap<usize, Vec<Cmd>>,
    pub pending: VecDeque<Vec<Cmd>>,
    pub root: Vec<f32>,
    pub handlers: BTreeMap<u32, (i64, RootedObject)>,
    pub next_handler: u32,
    pub events: VecDeque<Event>,
    pub requests: HashMap<usize, Request>,
}

/// The parameter/attenuation interpolation of DSPParameterInterpolator:
/// linear between keys, the last key's value after it.
pub(super) fn generate(at: u64, clock: u64, current: f32, keys: &[(u64, f32)]) -> f32 {
    let (mut last_at, mut last) = (clock, current);
    for &(k, v) in keys {
        if at <= k {
            if last_at >= k {
                return v;
            }
            return last + (v - last) / (k - last_at) as f32 * (at - last_at) as f32;
        }
        (last_at, last) = (k, v);
    }
    last
}

impl Graph {
    pub fn new(handle: H, root: H, format: i32, channels: u32, buffer_size: u32, rate: u32) -> Self {
        let port = Port { channels, format };
        let root_node = Node {
            handle: root,
            reflection: 0,
            job: 0,
            params: Vec::new(),
            providers: Vec::new(),
            arrays: Vec::new(),
            inputs: vec![port],
            outputs: vec![port],
            out_buffers: vec![Vec::new()],
        };
        Self {
            legacy: false,
            handle,
            format,
            channels,
            buffer_size,
            rate,
            clock: 0,
            read_length: buffer_size,
            nodes: vec![Some(root_node)],
            connections: Vec::new(),
            blocks: HashMap::new(),
            pending: VecDeque::new(),
            root: vec![0.; (channels * buffer_size) as usize],
            handlers: BTreeMap::new(),
            next_handler: 0,
            events: VecDeque::new(),
            requests: HashMap::new(),
        }
    }

    fn node_index(&self, vm: &mut Runtime, h: H) -> Option<usize> {
        let id = super::live_id(vm, h).ok().flatten()?;
        let i = usize::try_from(id).ok()?;
        self.nodes.get(i)?.as_ref().filter(|n| n.handle == h).map(|_| i)
    }

    fn connection_index(&self, vm: &mut Runtime, h: H) -> Option<usize> {
        let id = super::live_id(vm, h).ok().flatten()?;
        let i = usize::try_from(id).ok()?;
        self.connections.get(i)?.as_ref().filter(|c| c.handle == h).map(|_| i)
    }

    /// The node a parameter command addresses, checked against the kernel
    /// reflection it was issued for (14BFB0 cases 1-3).
    fn kernel_node(&mut self, vm: &mut Runtime, h: H, reflection: isize, what: &str, log: &mut Vec<String>) -> Option<usize> {
        let Some(i) = self.node_index(vm, h) else {
            log.push(format!("Invalid DSP node handle when {what}"));
            return None;
        };
        if self.nodes[i].as_ref().is_some_and(|n| n.reflection != reflection) {
            log.push("Using incorrect DSPNode for given IAudioJob implementation.".into());
            return None;
        }
        Some(i)
    }

    fn remove_connection(&mut self, handles: &mut Handles, vm: &mut Runtime, i: usize) -> crate::native::R<()> {
        if let Some(c) = self.connections[i].take() {
            handles.flush(vm, c.handle)?;
        }
        Ok(())
    }

    /// Remove a node, its connections and providers (1495D0).
    fn release(&mut self, handles: &mut Handles, vm: &mut Runtime, i: usize, actions: &mut Vec<Action>) -> crate::native::R<()> {
        let Some(node) = self.nodes[i].take() else { return Ok(()) };
        for c in 0..self.connections.len() {
            if self.connections[c].as_ref().is_some_and(|x| x.output.0 == i || x.input.0 == i) {
                self.remove_connection(handles, vm, c)?;
            }
        }
        for slot in node.providers.iter().flatten().flatten() {
            actions.push(Action::FreeProviderPtr(slot.ptr));
            if slot.destroy {
                actions.push(Action::DestroyProvider(slot.id));
            }
        }
        self.events.push_back(Event::Released { node: node.handle, reflection: node.reflection, job: node.job });
        handles.flush(vm, node.handle)
    }

    pub fn apply(&mut self, handles: &mut Handles, vm: &mut Runtime, cmds: Vec<Cmd>, actions: &mut Vec<Action>, log: &mut Vec<String>) -> crate::native::R<()> {
        for cmd in cmds {
            match cmd {
                Cmd::Create { node, reflection, job, params, providers } => {
                    if super::valid(vm, node)?.is_none() {
                        log.push("Invalid DSP node handle when creating it".into());
                        continue;
                    }
                    let i = match self.nodes.iter().skip(1).position(Option::is_none) {
                        Some(p) => p + 1,
                        None => {
                            self.nodes.push(None);
                            self.nodes.len() - 1
                        }
                    };
                    super::set_id(vm, node, i as i32)?;
                    self.nodes[i] = Some(Node {
                        handle: node,
                        reflection,
                        job,
                        params: params.iter().map(|&[min, max, default]| Param { value: default, min, max, keys: Vec::new() }).collect(),
                        providers: providers.iter().map(|&(array, size)| if array { Vec::new() } else { vec![None; size.max(1) as usize] }).collect(),
                        arrays: providers.iter().map(|&(array, _)| array).collect(),
                        inputs: Vec::new(),
                        outputs: Vec::new(),
                        out_buffers: Vec::new(),
                    });
                    // 2019.1 registers Execute alone. It has no producer method index.
                    if !self.legacy {
                        actions.push(Action::Init { reflection, job });
                    }
                }
                Cmd::SetFloat { node, reflection, index, value, length } => {
                    let Some(i) = self.kernel_node(vm, node, reflection, "updating DSPNode parameter keys", log) else { continue };
                    let clock = self.clock;
                    let Some(p) = self.nodes[i].as_mut().and_then(|n| n.params.get_mut(index as usize)) else {
                        log.push(format!("Undefined parameter {index} in DSPCommandBlock.SetFloat"));
                        continue;
                    };
                    p.keys.clear();
                    if p.value != value {
                        if length > 0 {
                            p.keys.push(((clock + length as u64).max(1) - 1, value));
                        } else {
                            p.value = value;
                        }
                    }
                }
                Cmd::Key { node, reflection, index, clock, value, sustain } => {
                    let Some(i) = self.kernel_node(vm, node, reflection, "updating DSPNode parameter keys", log) else { continue };
                    let now = self.clock;
                    let Some(p) = self.nodes[i].as_mut().and_then(|n| n.params.get_mut(index as usize)) else {
                        log.push(format!("Undefined parameter {index} in DSPCommandBlock.AddFloatKey"));
                        continue;
                    };
                    if clock < now {
                        log.push("Scheduling float key for DSP clock in the past".into());
                    } else if p.keys.last().is_some_and(|k| k.0 >= clock) {
                        log.push("Adding non-consecutive change key to parameter, aborting.".into());
                    } else {
                        let v = if sustain { p.keys.last().map_or(p.value, |k| k.1) } else { value };
                        p.keys.push((clock, v));
                    }
                }
                Cmd::Update { node, request, update, update_reflection, reflection } => match self.node_index(vm, node) {
                    Some(i) => {
                        let n = self.nodes[i].as_ref().expect("live node");
                        let matches = n.reflection == reflection;
                        if !matches {
                            log.push("DSPNode passed to UpdateAudioJob does not match generic signature of method".into());
                        }
                        actions.push(Action::Update { request, node, update, update_reflection, reflection, job: n.job, matches });
                    }
                    None => {
                        log.push("Invalid DSP node handle when updating DSPNode job".into());
                        actions.push(Action::Update { request, node, update, update_reflection, reflection, job: 0, matches: false });
                    }
                },
                Cmd::Connect { connection, output, output_port, input, input_port } => {
                    let (Some(o), Some(n)) = (self.node_index(vm, output), self.node_index(vm, input)) else {
                        log.push("Invalid DSP node handle when connecting nodes".into());
                        continue;
                    };
                    let outs = self.nodes[o].as_ref().map_or(0, |x| x.outputs.len());
                    let ins = self.nodes[n].as_ref().map_or(0, |x| x.inputs.len());
                    if output_port < 0 || output_port as usize >= outs || input_port < 0 || input_port as usize >= ins {
                        log.push(format!("Invalid port when connecting DSP nodes (outlet {output_port} of {outs}, inlet {input_port} of {ins})"));
                        continue;
                    }
                    let i = match self.connections.iter().position(Option::is_none) {
                        Some(i) => i,
                        None => {
                            self.connections.push(None);
                            self.connections.len() - 1
                        }
                    };
                    super::set_id(vm, connection, i as i32)?;
                    self.connections[i] = Some(Connection {
                        handle: connection,
                        output: (o, output_port as usize),
                        input: (n, input_port as usize),
                        value: [1.; 4],
                        keys: Vec::new(),
                    });
                }
                Cmd::DisconnectHandle(connection) => match self.connection_index(vm, connection) {
                    Some(i) => self.remove_connection(handles, vm, i)?,
                    None => log.push("Invalid DSP connection handle when disconnecting".into()),
                },
                Cmd::Disconnect { output, output_port, input, input_port } => {
                    let (o, n) = (self.node_index(vm, output), self.node_index(vm, input));
                    let found = self.connections.iter().position(|c| {
                        c.as_ref().is_some_and(|c| Some(c.output.0) == o && c.output.1 as i32 == output_port && Some(c.input.0) == n && c.input.1 as i32 == input_port)
                    });
                    match found {
                        Some(i) => self.remove_connection(handles, vm, i)?,
                        None => log.push("DisconnectNodes failed to do disconnection".into()),
                    }
                }
                Cmd::Attenuation { connection, value, length } => {
                    let Some(i) = self.connection_index(vm, connection) else {
                        log.push("Invalid DSP connection handle when updating attenuation".into());
                        continue;
                    };
                    let clock = self.clock;
                    let c = self.connections[i].as_mut().expect("live connection");
                    c.keys.clear();
                    if c.value != value {
                        if length > 0 {
                            c.keys.push(((clock + length as u64).max(1) - 1, value));
                        } else {
                            c.value = value;
                        }
                    }
                }
                Cmd::AttenuationKey { connection, clock, value, sustain } => {
                    let Some(i) = self.connection_index(vm, connection) else {
                        log.push("Invalid DSP connection handle when updating attenuation keys".into());
                        continue;
                    };
                    let now = self.clock;
                    let c = self.connections[i].as_mut().expect("live connection");
                    if clock < now {
                        log.push("Scheduling float key for DSP clock in the past".into());
                    } else if c.keys.last().is_some_and(|k| k.0 >= clock) {
                        log.push("Adding non-consecutive change key to parameter, aborting.".into());
                    } else {
                        let v = if sustain { c.keys.last().map_or(c.value, |k| k.1) } else { value };
                        c.keys.push((clock, v));
                    }
                }
                Cmd::Release(node) => match self.node_index(vm, node) {
                    Some(i) => self.release(handles, vm, i, actions)?,
                    None => log.push("Invalid DSP node handle when trying to destroy it".into()),
                },
                Cmd::Port { node, channels, format, inlet } => {
                    let Some(i) = self.node_index(vm, node) else {
                        log.push("Invalid DSP node handle trying to add ports".into());
                        continue;
                    };
                    let n = self.nodes[i].as_mut().expect("live node");
                    let port = Port { channels: channels.max(0) as u32, format };
                    if inlet {
                        n.inputs.push(port);
                    } else {
                        n.outputs.push(port);
                        n.out_buffers.push(Vec::new());
                    }
                }
                Cmd::Provider { node, item, index, id, destroy, insert } => {
                    let Some(i) = self.node_index(vm, node) else {
                        log.push("Invalid DSP node handle when adding sample provider".into());
                        continue;
                    };
                    let ptr = super::provider_ptr(vm, id)?;
                    let slot = Slot { id, destroy, ptr };
                    let n = self.nodes[i].as_mut().expect("live node");
                    let Some(list) = usize::try_from(item).ok().and_then(|k| n.providers.get_mut(k)) else {
                        log.push(format!("Invalid sample provider item {item}"));
                        actions.push(Action::FreeProviderPtr(ptr));
                        continue;
                    };
                    let at = index.max(0) as usize;
                    if insert {
                        if at > list.len() {
                            log.push(format!("Invalid sample provider index {index}"));
                            actions.push(Action::FreeProviderPtr(ptr));
                            continue;
                        }
                        list.insert(at, Some(slot));
                    } else if at < list.len() {
                        let old = if id == 0 {
                            actions.push(Action::FreeProviderPtr(ptr));
                            list[at].take()
                        } else {
                            list[at].replace(slot)
                        };
                        if let Some(old) = old {
                            actions.push(Action::FreeProviderPtr(old.ptr));
                            if old.destroy {
                                actions.push(Action::DestroyProvider(old.id));
                            }
                        }
                    } else {
                        log.push(format!("Invalid sample provider index {index}"));
                        actions.push(Action::FreeProviderPtr(ptr));
                    }
                }
                Cmd::RemoveProvider { node, item, index } => {
                    let Some(i) = self.node_index(vm, node) else {
                        log.push("Invalid DSP sample provider handle when trying to destroy it".into());
                        continue;
                    };
                    let n = self.nodes[i].as_mut().expect("live node");
                    let Some(list) = usize::try_from(item).ok().and_then(|k| n.providers.get_mut(k)) else {
                        log.push(format!("Invalid sample provider item {item}"));
                        continue;
                    };
                    let at = index.max(0) as usize;
                    if at >= list.len() {
                        log.push(format!("Invalid sample provider index {index}"));
                        continue;
                    }
                    // Arrays shrink; fixed items keep an empty slot.
                    let old = if n.arrays[item as usize] { list.remove(at) } else { list[at].take() };
                    if let Some(old) = old {
                        actions.push(Action::FreeProviderPtr(old.ptr));
                        if old.destroy {
                            actions.push(Action::DestroyProvider(old.id));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Release every node but the root (command 14 of 14BFB0).
    pub fn clear(&mut self, handles: &mut Handles, vm: &mut Runtime, actions: &mut Vec<Action>, log: &mut Vec<String>) -> crate::native::R<()> {
        let mut n = 0;
        for i in 1..self.nodes.len() {
            if self.nodes[i].is_some() {
                n += 1;
                self.release(handles, vm, i, actions)?;
            }
        }
        if n > 0 {
            log.push(format!("Destroyed {n} DSPNodes that were not cleaned up. Memory leak may result."));
        }
        Ok(())
    }

    /// Node execution order: the root's upstream in post-order, preceded
    /// with `ExecuteNodesWithNoOutputs` by every node that has inputs but
    /// no outputs (1489B0/148B80).
    pub fn traversal(&self, with_unconnected: bool) -> Vec<usize> {
        let mut order = Vec::new();
        let mut seen = vec![false; self.nodes.len()];
        fn visit(g: &Graph, i: usize, seen: &mut [bool], order: &mut Vec<usize>) {
            if seen[i] {
                return;
            }
            seen[i] = true;
            for c in g.connections.iter().flatten() {
                if c.input.0 == i {
                    visit(g, c.output.0, seen, order);
                }
            }
            order.push(i);
        }
        if with_unconnected {
            for i in 1..self.nodes.len() {
                if self.nodes[i].is_some()
                    && !self.connections.iter().flatten().any(|c| c.output.0 == i)
                    && self.connections.iter().flatten().any(|c| c.input.0 == i)
                {
                    visit(self, i, &mut seen, &mut order);
                }
            }
        }
        visit(self, ROOT, &mut seen, &mut order);
        order
    }

    /// Mix the connections into each inlet of node `i` (142F40): the first
    /// connection writes, later ones add, each scaled by its (per-channel,
    /// interpolated) attenuation; inlets with no source are silent.
    pub fn gather_inputs(&mut self, i: usize) -> Vec<Vec<f32>> {
        let len = self.read_length as usize;
        let clock = self.clock;
        let ports: Vec<Port> = self.nodes[i].as_ref().map(|n| n.inputs.clone()).unwrap_or_default();
        let mut out: Vec<Vec<f32>> = ports.iter().map(|p| vec![0.; p.channels as usize * len]).collect();
        let end = clock + len.max(1) as u64 - 1;
        for c in self.connections.iter_mut().flatten().filter(|c| c.input.0 == i) {
            let Some(src) = self.nodes.get(c.output.0).and_then(Option::as_ref).and_then(|n| Some((n.outputs.get(c.output.1)?.channels as usize, n.out_buffers.get(c.output.1)?))) else { continue };
            let (src_channels, src) = src;
            if src.is_empty() {
                continue;
            }
            let ch = ports[c.input.1].channels as usize;
            let dst = &mut out[c.input.1];
            for lane in 0..ch {
                let comp = if ch <= 4 { lane } else { 0 };
                let keys: Vec<(u64, f32)> = c.keys.iter().map(|k| (k.0, k.1[comp])).collect();
                for s in 0..len {
                    let gain = if keys.is_empty() { c.value[comp] } else { generate(clock + s as u64, clock, c.value[comp], &keys) };
                    let x = if lane < src_channels { src.get(s * src_channels + lane).copied().unwrap_or(0.) } else { 0. };
                    dst[s * ch + lane] += x * gain;
                }
            }
            if !c.keys.is_empty() {
                let mut v = c.value;
                for (comp, slot) in v.iter_mut().enumerate() {
                    let keys: Vec<(u64, f32)> = c.keys.iter().map(|k| (k.0, k.1[comp])).collect();
                    *slot = generate(end, clock, *slot, &keys);
                }
                c.value = v;
                c.keys.retain(|k| k.0 > end);
            }
        }
        out
    }

    /// After a kernel ran: keep its outlets, take the parameter values the
    /// kernel wrapper wrote back and retire keys at or before the block
    /// start (142190).
    pub fn finish_node(&mut self, i: usize, outputs: Vec<Vec<f32>>, values: Vec<f32>) {
        // 2019.1 consumes native per-sample envelopes. Newer kernels receive
        // key records and update the scalar themselves.
        let clock = self.clock + if self.legacy { self.read_length.saturating_sub(1) as u64 } else { 0 };
        let Some(n) = self.nodes[i].as_mut() else { return };
        n.out_buffers = outputs;
        for (p, v) in n.params.iter_mut().zip(values) {
            p.value = v;
            p.keys.retain(|k| k.0 > clock);
        }
    }

    /// The root mixes its inlet into the graph buffer and advances the clock.
    pub fn run_root(&mut self) {
        let mut inputs = self.gather_inputs(ROOT);
        let len = (self.read_length * self.channels) as usize;
        let mixed = inputs.pop().unwrap_or_default();
        self.root[..len].copy_from_slice(&mixed[..len]);
        if let Some(r) = self.nodes[ROOT].as_mut() {
            r.out_buffers = vec![mixed];
        }
        self.clock += self.read_length as u64;
    }
}

#[test]
fn interpolation_follows_the_package_interpolator() {
    let keys = [(100, 1.0), (200, 0.0)];
    assert_eq!(generate(0, 0, 0., &keys), 0.);
    assert_eq!(generate(50, 0, 0., &keys), 0.5);
    assert_eq!(generate(100, 0, 0., &keys), 1.);
    assert_eq!(generate(150, 0, 0., &keys), 0.5);
    assert_eq!(generate(300, 0, 0., &keys), 0.);
}

#[cfg(test)]
fn source(handle: usize, outputs: Vec<f32>, channels: u32) -> Node {
    Node {
        handle: H { node: handle, version: 0 },
        reflection: 1,
        job: 0,
        params: Vec::new(),
        providers: Vec::new(),
        arrays: Vec::new(),
        inputs: Vec::new(),
        outputs: vec![Port { channels, format: 2 }],
        out_buffers: vec![outputs],
    }
}

#[test]
fn root_mixes_connections_with_attenuation_and_orders_upstream_first() {
    let mut g = Graph::new(H { node: 8, version: 0 }, H { node: 16, version: 0 }, 2, 2, 4, 48000);
    g.nodes.push(Some(source(24, vec![1.; 8], 2)));
    g.nodes.push(Some(source(32, vec![0.5; 8], 2)));
    let conn = |h, from| Connection { handle: H { node: h, version: 0 }, output: (from, 0), input: (ROOT, 0), value: [1.; 4], keys: Vec::new() };
    g.connections.push(Some(Connection { value: [0.5, 0.25, 0., 0.], ..conn(40, 1) }));
    g.connections.push(Some(Connection { keys: vec![(3, [0.; 4])], ..conn(48, 2) }));
    assert_eq!(g.traversal(false), vec![1, 2, ROOT]);
    g.run_root();
    // Node 1 at (0.5, 0.25); node 2 ramps 1 → 0 over samples 0..3.
    let ramp = [1., 2. / 3., 1. / 3., 0.];
    for s in 0..4 {
        assert!((g.root[s * 2] - (0.5 + 0.5 * ramp[s])).abs() < 1e-6);
        assert!((g.root[s * 2 + 1] - (0.25 + 0.5 * ramp[s])).abs() < 1e-6);
    }
    assert_eq!(g.clock, 4);
    // The key was reached: it is retired and its value kept.
    let c = g.connections[1].as_ref().unwrap();
    assert!(c.keys.is_empty() && c.value == [0.; 4]);
}

#[test]
fn unconnected_sinks_run_only_with_the_flag() {
    let mut g = Graph::new(H { node: 8, version: 0 }, H { node: 16, version: 0 }, 2, 2, 4, 48000);
    g.nodes.push(Some(source(24, vec![1.; 8], 2)));
    let mut sink = source(32, Vec::new(), 2);
    sink.inputs.push(Port { channels: 2, format: 2 });
    g.nodes.push(Some(sink));
    g.connections.push(Some(Connection { handle: H { node: 40, version: 0 }, output: (1, 0), input: (2, 0), value: [1.; 4], keys: Vec::new() }));
    assert_eq!(g.traversal(false), vec![ROOT]);
    assert_eq!(g.traversal(true), vec![1, 2, ROOT]);
}
