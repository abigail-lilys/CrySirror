// SPDX-License-Identifier: MPL-2.0
//! Unity 2017.4 legacy (RakNet) peer state, the EC `NetworkManager`
//! (4EE000..4FF420).
//!
//! The RakNet wire protocol is not implemented, so this peer never reaches
//! another one. Everything the player does locally is kept:
//! - `InitializeServer` makes this player the server (player 0) and sends
//!   `OnServerInitialized`; `Disconnect` from a server or client sends
//!   `OnDisconnectedFromServer(Disconnected)` and resets the peer (4F0B10).
//! - A connection attempt (by IP, IP list or GUID) is accepted, then fails
//!   on the next frame as an unreachable remote: `OnFailedToConnect(
//!   ConnectionFailed)`. Master server queries/registration and the
//!   connection tester fail the same way (`OnFailedToConnectToMasterServer`,
//!   `ConnectionTesterStatus.Error`), after the player's own argument
//!   checks.
//! - On the server, view IDs come from the player's pool, `Instantiate`
//!   clones the prefab locally and assigns its views, RPCs addressed to
//!   the server (Server, All, AllBuffered, or the server player) run
//!   locally, buffered RPCs are kept until removed, and `Destroy` removes
//!   the instance. No connection ever exists, so `connections` is empty,
//!   pings are -1 and no `OnSerializeNetworkView` stream is produced.
//! - Addresses are RakNet SystemAddresses: unset ones print "0.0.0.0";
//!   the defaults are the constructor's ports (facilitator 50005, tester
//!   10737, proxy 10746; master server 23466). The local IP is found the
//!   player's way (the source address of a UDP route to 83.221.146.11).
//! - Diagnostics are the player's strings. Not taken from the player: the
//!   master server port default, failure timing (one frame) and the RPC
//!   lookup, which matches by name and arity without checking `[RPC]`.
use super::{NETWORK, VIEW_ID, on, put, view_id};
use crate::native::{
    Engine, R, Shared, host, lock,
    math::{bool_arg, boolean},
    world::Kind,
};
use crysirror_dotnet::clr::{Runtime, Value};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

const PLAYER: &str = "UnityEngine.NetworkPlayer";
const VIEW: &str = "UnityEngine.NetworkView";
const MASTER: &str = "UnityEngine.MasterServer";
const STREAM: &str = "UnityEngine.BitStream";
const NET_PLAYER_ID: &str = "UnityEngine.NetworkPlayer";

// NetworkPeerType, NetworkConnectionError, NetworkDisconnection,
// ConnectionTesterStatus values.
const DISCONNECTED: i32 = 0;
const SERVER: i32 = 1;
const CLIENT: i32 = 2;
const CONNECTING: i32 = 3;
const CONNECTION_FAILED: i32 = 15;
const DISCONNECTION_DISCONNECTED: i32 = 19;
const TESTER_ERROR: i32 = -2;
const TESTER_UNDETERMINED: i32 = -1;

#[derive(Clone)]
struct Address {
    ip: Ipv4Addr,
    port: u16,
}

struct Buffered {
    sender: i32,
    view: [i32; 3],
    group: i32,
}

pub(crate) struct Peer {
    peer_type: i32,
    player: i32,
    max_connections: i32,
    use_nat: bool,
    level_prefix: i32,
    next_view: i32,
    owners: Vec<([i32; 3], i32)>,
    sending_disabled: u32,
    receiving_disabled: Vec<(i32, u32)>,
    sending_specific: Vec<(i32, u32)>,
    scopes: Vec<(i32, i32, bool)>,
    buffered: Vec<Buffered>,
    facilitator: Address,
    tester: Address,
    tester_status: i32,
    tester_pending: bool,
    master: Address,
    proxy: Address,
    host_list: bool,
    /// Events delivered on the next frame: (message, argument).
    pending: Vec<(&'static str, i32)>,
}

impl Default for Peer {
    fn default() -> Self {
        let unset = |port| Address { ip: Ipv4Addr::UNSPECIFIED, port };
        Self {
            peer_type: DISCONNECTED,
            player: -1,
            max_connections: 0,
            use_nat: false,
            level_prefix: 0,
            next_view: 0,
            owners: Vec::new(),
            sending_disabled: 0,
            receiving_disabled: Vec::new(),
            sending_specific: Vec::new(),
            scopes: Vec::new(),
            buffered: Vec::new(),
            facilitator: unset(50005),
            tester: unset(10737),
            tester_status: TESTER_UNDETERMINED,
            tester_pending: false,
            master: unset(23466),
            proxy: unset(10746),
            host_list: false,
            pending: Vec::new(),
        }
    }
}

pub(crate) type State = Arc<Mutex<Peer>>;

fn peer(s: &State) -> R<std::sync::MutexGuard<'_, Peer>> {
    lock(s, "legacy network peer")
}

/// Send `name(arg)` to every enabled script that declares it.
fn broadcast(e: &Engine, vm: &mut Runtime, name: &str, arg: Value) -> R<()> {
    let mut gos = Vec::new();
    for id in crate::native::lifecycle::all_scripts(e)? {
        let w = e.world()?;
        if let Some(Kind::Script(s)) = w.objects.get(&id).map(|o| &o.kind)
            && let Some(go) = s.go
            && !gos.contains(&go)
        {
            gos.push(go);
        }
    }
    for go in gos {
        super::super::core::send_message(e, vm, go, name, &arg, false, false)?;
    }
    Ok(())
}

fn player_value(e: &Engine, vm: &mut Runtime, index: i32) -> R<Value> {
    super::super::physics::named(e, vm, PLAYER, &[("index", Value::I32(index))])
}

fn player_arg(vm: &Runtime, v: &Value) -> R<i32> {
    let p = crate::native::math::deref(vm, v)?;
    super::super::physics::member(vm, &p, "index")?.as_i32()
}

/// Deliver failures queued by connection attempts (one frame later).
pub(crate) fn pump(e: &Engine, vm: &mut Runtime, s: &State) -> R<()> {
    let events = std::mem::take(&mut peer(s)?.pending);
    for (name, arg) in events {
        if name == "OnFailedToConnect" {
            let mut p = peer(s)?;
            if p.peer_type != CONNECTING {
                continue;
            }
            p.peer_type = DISCONNECTED;
        }
        broadcast(e, vm, name, Value::I32(arg))?;
    }
    let mut p = peer(s)?;
    if p.tester_pending {
        p.tester_pending = false;
        p.tester_status = TESTER_ERROR;
    }
    Ok(())
}

/// Reset to Disconnected (4F0B10), notifying a server or client.
fn disconnect(e: &Engine, vm: &mut Runtime, s: &State) -> R<()> {
    let was = {
        let mut p = peer(s)?;
        let was = p.peer_type;
        p.peer_type = DISCONNECTED;
        p.player = -1;
        p.next_view = 0;
        p.owners.clear();
        p.buffered.clear();
        p.scopes.clear();
        p.pending.retain(|(n, _)| *n != "OnFailedToConnect");
        was
    };
    if was == SERVER || was == CLIENT {
        broadcast(e, vm, "OnDisconnectedFromServer", Value::I32(DISCONNECTION_DISCONNECTED))?;
    }
    Ok(())
}

fn parse_address(text: &str) -> Ipv4Addr {
    if let Ok(ip) = text.parse() {
        return ip;
    }
    use std::net::ToSocketAddrs;
    (text, 0)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.find_map(|a| match a.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            _ => None,
        }))
        .unwrap_or(Ipv4Addr::UNSPECIFIED)
}

/// The player's GetLocalIP (4F16C0): the source address of a UDP route.
fn local_ip() -> Ipv4Addr {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("83.221.146.11:80").map(|_| s))
        .and_then(|s| s.local_addr())
        .ok()
        .and_then(|a| match a.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            _ => None,
        })
        .unwrap_or(Ipv4Addr::UNSPECIFIED)
}

fn is_public(ip: Ipv4Addr) -> bool {
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
}

/// Run RPC `name` on the scripts of the view's GameObject (local delivery).
fn invoke_rpc(e: &Engine, vm: &mut Runtime, view: i32, name: &str, args: &[Value], sender: i32, view_value: [i32; 3]) -> R<bool> {
    let go = e.world()?.owner(view)?;
    let scripts = crate::native::lifecycle::scripts_of(e, &[go])?;
    let mut delivered = false;
    for s in scripts {
        let (wrapper, ty) = {
            let w = e.world()?;
            let o = w.obj(s)?;
            if !matches!(&o.kind, Kind::Script(x) if x.enabled) {
                continue;
            }
            (o.wrapper.object(), o.ty.clone())
        };
        let mut current = ty;
        for _ in 0..32 {
            if current.is_builtin() {
                break;
            }
            let assembly = vm.assembly(current.assembly)?;
            let def = assembly.type_def(current.token)?.clone();
            let found = def.methods.iter().copied().find_map(|t| {
                let m = assembly.method(t).ok()?;
                (m.name == name && m.signature.has_this && m.signature.generic_arity == 0
                    && (m.signature.params.len() == args.len() || m.signature.params.len() == args.len() + 1))
                    .then(|| (t, m.signature.params.len()))
            });
            if let Some((t, n)) = found {
                let mut h = crysirror_dotnet::clr::MethodHandle::new(current.assembly, t);
                h.type_args = current.generic_args.clone().into();
                let mut call = vec![Value::Object(wrapper)];
                call.extend(args.iter().cloned());
                if n == args.len() + 1 {
                    let time = e.clock()?.realtime;
                    let sender = player_value(e, vm, sender)?;
                    let id = id_value(e, vm, view_value)?;
                    let info = super::super::physics::named(e, vm, "UnityEngine.NetworkMessageInfo", &[("m_TimeStamp", Value::F64(time)), ("m_Sender", sender), ("m_ViewID", id)])?;
                    call.push(info);
                }
                crate::native::lifecycle::guarded(e, vm, name, |vm| vm.invoke(h, &call))?;
                delivered = true;
                break;
            }
            let Some(base) = def.extends else { break };
            current = vm.resolve_type(current.assembly, base, &current.generic_args, &[])?;
        }
    }
    Ok(delivered)
}

fn id_value(e: &Engine, vm: &mut Runtime, raw: [i32; 3]) -> R<Value> {
    super::super::physics::named(e, vm, VIEW_ID, &[("a", Value::I32(raw[0])), ("b", Value::I32(raw[1])), ("c", Value::I32(raw[2]))])
}

fn args_of(vm: &mut Runtime, v: &Value) -> R<Vec<Value>> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    Ok(vm.array_values(v)?)
}

/// Deliver an RPC for `mode` (RPCMode) or a target player (4F9000).
fn rpc(e: &Engine, vm: &mut Runtime, s: &State, view: &Value, name: &Value, target: Result<i32, i32>, args: &Value) -> R<()> {
    let name = crate::native::text(vm, name)?;
    let (peer_type, player) = {
        let p = peer(s)?;
        (p.peer_type, p.player)
    };
    if peer_type != SERVER && peer_type != CLIENT {
        e.warn("Can't send RPC function since no connection was started.");
        return Ok(());
    }
    let id = e.world()?.id(view)?;
    let raw = e.world()?.legacy_view_id(id)?;
    let group = crate::native::bind::props::with_fields(e, id, |f, _| match crate::native::bind::props::field(f, crate::native::world::legacy_views::GROUP) {
        Some(crate::managed::Value::Int(n)) => *n as i32,
        _ => 0,
    })?;
    if peer(s)?.sending_disabled & (1u32 << (group & 31)) != 0 {
        e.warn(format!("RPC {name} is ignored since the group of its network view is disabled."));
        return Ok(());
    }
    // RPCMode: Server 0, Others 1, All 2, OthersBuffered 5, AllBuffered 6.
    let local = match target {
        Ok(mode) => {
            if mode == 5 || mode == 6 {
                peer(s)?.buffered.push(Buffered { sender: player, view: raw, group });
            }
            matches!(mode, 2 | 6) || (mode == 0 && peer_type == SERVER)
        }
        Err(to) => to == player,
    };
    if local {
        let args = args_of(vm, args)?;
        if !invoke_rpc(e, vm, id, &name, &args, player, raw)? {
            let go = e.world()?.owner(id)?;
            let go_name = e.world()?.obj(go)?.name.clone();
            e.warn(format!("RPC call failed because the function '{name}' does not exist in any script attached to'{go_name}'"));
        }
    }
    Ok(())
}

/// Stream state behind BitStream.m_Ptr (created only for serialization).
#[derive(Default)]
pub(super) struct Streams {
    entries: std::collections::HashMap<isize, (bool, Vec<u8>, usize)>,
}

fn serialize(e: &Engine, vm: &mut Runtime, streams: &Arc<Mutex<Streams>>, this: &Value, slot: &Value, size: usize, kind: u8) -> R<()> {
    let ptr = vm.get_field(this.as_object()?, "m_Ptr")?.as_native_int()?;
    let mut st = lock(streams, "legacy BitStream")?;
    let Some((reading, data, pos)) = st.entries.get_mut(&ptr) else {
        return Err(crate::native::world::null_reference());
    };
    let current = crate::native::math::deref(vm, slot)?;
    let ty = vm.runtime_type(&current)?;
    if *reading {
        let mut bytes = data.get(*pos..*pos + size).map(<[u8]>::to_vec).unwrap_or_else(|| vec![0; size]);
        *pos += size;
        if kind == b'b' {
            bytes = (u32::from(bytes[0] != 0)).to_le_bytes().to_vec();
        }
        let v = vm.native_value_from_image(&ty, &bytes)?;
        drop(st);
        crate::native::math::put(vm, slot, v)?;
    } else {
        let mut bytes = vm.native_value_image(&ty, &current)?;
        if kind == b'b' {
            bytes = vec![u8::from(bytes.iter().any(|&b| b != 0))];
        }
        data.extend_from_slice(&bytes[..size.min(bytes.len())]);
    }
    let _ = e;
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let s: State = Default::default();
    let streams: Arc<Mutex<Streams>> = Default::default();
    if let Ok(mut slot) = e.legacy_peer.lock() {
        *slot = Some(s.clone());
    }
    macro_rules! net {
        ($names:expr, $arity:expr, |$e:ident, $vm:ident, $a:ident, $p:ident| $body:expr) => {{
            let st = s.clone();
            on(vm, e, NETWORK, $names, $arity, true, move |$e, $vm, $a| {
                let $p = &st;
                $body
            });
        }};
    }
    net!(&["InitializeServer"], 3, |e, vm, a, p| {
        disconnect(e, vm, p)?;
        {
            let mut st = peer(p)?;
            st.max_connections = a[0].as_i32()?;
            st.use_nat = bool_arg(&a[2])?;
            st.peer_type = SERVER;
            st.player = 0;
            st.next_view = 0;
        }
        let server = player_value(e, vm, 0)?;
        broadcast(e, vm, "OnServerInitialized", server)?;
        Ok(Some(Value::I32(0)))
    });
    net!(&["Internal_InitializeServerDeprecated", "InitializeServer"], 2, |e, vm, a, p| {
        disconnect(e, vm, p)?;
        {
            let mut st = peer(p)?;
            st.max_connections = a[0].as_i32()?;
            st.peer_type = SERVER;
            st.player = 0;
        }
        let server = player_value(e, vm, 0)?;
        broadcast(e, vm, "OnServerInitialized", server)?;
        Ok(Some(Value::I32(0)))
    });
    net!(&["InitializeSecurity"], 0, |_e, _vm, _a, _p| Ok(None));
    for (name, arity) in [("Internal_ConnectToSingleIP", 4), ("Internal_ConnectToIPs", 4), ("Internal_ConnectToGuid", 2)] {
        let st = s.clone();
        on(vm, e, NETWORK, &[name], arity, true, move |e, vm, a| {
            if a[0].is_null() {
                return Err(crate::native::world::null_reference());
            }
            disconnect(e, vm, &st)?;
            let mut p = peer(&st)?;
            p.peer_type = CONNECTING;
            p.pending.push(("OnFailedToConnect", CONNECTION_FAILED));
            Ok(Some(Value::I32(0)))
        });
    }
    net!(&["Disconnect"], 1, |e, vm, _a, p| {
        disconnect(e, vm, p)?;
        Ok(None)
    });
    net!(&["INTERNAL_CALL_CloseConnection"], 2, |e, vm, a, _p| {
        // No remote player is ever connected.
        player_arg(vm, &a[0])?;
        e.warn("Couldn't close connection because the player is not connected.");
        Ok(None)
    });
    net!(&["get_connections"], 0, |e, vm, _a, _p| {
        let ty = e.managed_type(vm, PLAYER)?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    net!(&["Internal_GetPlayer"], 0, |_e, _vm, _a, p| Ok(Some(Value::I32(peer(p)?.player))));
    net!(&["get_isServer"], 0, |_e, _vm, _a, p| Ok(boolean(peer(p)?.peer_type == SERVER)));
    net!(&["get_isClient"], 0, |_e, _vm, _a, p| Ok(boolean(peer(p)?.peer_type == CLIENT)));
    net!(&["get_peerType"], 0, |_e, _vm, _a, p| Ok(Some(Value::I32(peer(p)?.peer_type))));
    net!(&["get_maxConnections"], 0, |_e, _vm, _a, p| Ok(Some(Value::I32(peer(p)?.max_connections))));
    // 4FD430: -1 means the current connection count (always 0 here).
    net!(&["set_maxConnections"], 1, |_e, _vm, a, p| {
        let n = a[0].as_i32()?;
        peer(p)?.max_connections = if n == -1 { 0 } else { n };
        Ok(None)
    });
    net!(&["get_useNat"], 0, |_e, _vm, _a, p| Ok(boolean(peer(p)?.use_nat)));
    net!(&["set_useNat"], 1, |_e, _vm, a, p| {
        peer(p)?.use_nat = bool_arg(&a[0])?;
        Ok(None)
    });
    for (field, get_ip, set_ip, get_port, set_port) in [
        ("f", "get_natFacilitatorIP", "set_natFacilitatorIP", "get_natFacilitatorPort", "set_natFacilitatorPort"),
        ("t", "get_connectionTesterIP", "set_connectionTesterIP", "get_connectionTesterPort", "set_connectionTesterPort"),
    ] {
        fn pick<'a>(p: &'a mut Peer, field: &str) -> &'a mut Address {
            if field == "f" { &mut p.facilitator } else { &mut p.tester }
        }
        let st = s.clone();
        on(vm, e, NETWORK, &[get_ip], 0, true, move |e, vm, _| {
            let ip = pick(&mut *peer(&st)?, field).ip;
            e.string(vm, &ip.to_string())
        });
        let st = s.clone();
        on(vm, e, NETWORK, &[set_ip], 1, true, move |_, vm, a| {
            let text = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
            let ip = parse_address(&text);
            pick(&mut *peer(&st)?, field).ip = ip;
            Ok(None)
        });
        let st = s.clone();
        on(vm, e, NETWORK, &[get_port], 0, true, move |_, _, _| Ok(Some(Value::I32(i32::from(pick(&mut *peer(&st)?, field).port)))));
        let st = s.clone();
        on(vm, e, NETWORK, &[set_port], 1, true, move |_, _, a| {
            let port = a[0].as_i32()? as u16;
            pick(&mut *peer(&st)?, field).port = port;
            Ok(None)
        });
    }
    for name in ["TestConnection", "TestConnectionNAT"] {
        let st = s.clone();
        on(vm, e, NETWORK, &[name], 1, true, move |_, _, a| {
            let mut p = peer(&st)?;
            if bool_arg(&a[0])? || (p.tester_status == TESTER_UNDETERMINED && !p.tester_pending) {
                p.tester_status = TESTER_UNDETERMINED;
                p.tester_pending = true;
            }
            Ok(Some(Value::I32(p.tester_status)))
        });
    }
    net!(&["HavePublicAddress"], 0, |_e, _vm, _a, _p| Ok(boolean(is_public(local_ip()))));
    net!(&["get_proxyIP"], 0, |e, vm, _a, p| {
        let ip = peer(p)?.proxy.ip;
        e.string(vm, &ip.to_string())
    });
    net!(&["set_proxyIP"], 1, |_e, vm, a, p| {
        let text = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        peer(p)?.proxy.ip = parse_address(&text);
        Ok(None)
    });
    net!(&["SetLevelPrefix"], 1, |_e, _vm, a, p| {
        peer(p)?.level_prefix = a[0].as_i32()?;
        Ok(None)
    });
    net!(&["INTERNAL_CALL_GetLastPing", "INTERNAL_CALL_GetAveragePing"], 1, |_e, vm, a, _p| {
        player_arg(vm, &a[0])?;
        Ok(Some(Value::I32(-1)))
    });
    net!(&["INTERNAL_CALL_SetReceivingEnabled"], 3, |e, vm, a, p| {
        let player = player_arg(vm, &a[0])?;
        if player != peer(p)?.player {
            e.warn("SetReceivingEnabled failed because the player is not connected.");
            return Ok(None);
        }
        let (group, enabled) = (a[1].as_i32()? & 31, bool_arg(&a[2])?);
        let mut st = peer(p)?;
        let entry = match st.receiving_disabled.iter_mut().find(|x| x.0 == player) {
            Some(x) => x,
            None => {
                st.receiving_disabled.push((player, 0));
                st.receiving_disabled.last_mut().unwrap()
            }
        };
        if enabled { entry.1 &= !(1 << group) } else { entry.1 |= 1 << group }
        Ok(None)
    });
    net!(&["Internal_SetSendingGlobal", "SetSendingEnabled"], 2, |_e, _vm, a, p| {
        let (group, enabled) = (a[0].as_i32()? & 31, bool_arg(&a[1])?);
        let mut st = peer(p)?;
        if enabled { st.sending_disabled &= !(1 << group) } else { st.sending_disabled |= 1 << group }
        Ok(None)
    });
    net!(&["INTERNAL_CALL_Internal_SetSendingSpecific"], 3, |e, vm, a, p| {
        let player = player_arg(vm, &a[0])?;
        if player != peer(p)?.player {
            e.warn("SetSendingEnabled failed because the player is not connected.");
            return Ok(None);
        }
        let (group, enabled) = (a[1].as_i32()? & 31, bool_arg(&a[2])?);
        let mut st = peer(p)?;
        st.sending_specific.retain(|x| x.0 != player || x.1 != group as u32);
        if !enabled {
            st.sending_specific.push((player, group as u32));
        }
        Ok(None)
    });
    net!(&["Internal_AllocateViewID"], 1, |e, vm, a, p| {
        let raw = {
            let mut st = peer(p)?;
            if st.peer_type != SERVER {
                drop(st);
                e.warn("Failed to allocate view id because no NetworkView's were available to allocate from. You should increase the minimum client NetworkViewID count.");
                [0, 0, 0]
            } else {
                st.next_view += 1;
                let raw = [0, st.next_view, 0];
                let player = st.player;
                st.owners.push((raw, player));
                raw
            }
        };
        let v = id_value(e, vm, raw)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    net!(&["INTERNAL_CALL_Instantiate"], 4, |e, vm, a, p| {
        if a[0].is_null() {
            return Err(crate::native::world::null_reference());
        }
        if peer(p)?.peer_type != SERVER {
            if peer(p)?.peer_type == CLIENT {
                return Err(host("legacy network client instantiation needs a server"));
            }
            e.warn("Failed Network.Instantiate because we are not connected.");
            return Ok(None);
        }
        let position = e.layouts.vec3(vm, &a[1])?;
        let rotation = e.layouts.quat(vm, &a[2])?;
        let group = a[3].as_i32()?;
        let clone = super::super::core::clone_object(e, vm, &a[0], None)?;
        let go = {
            let w = e.world()?;
            w.owner(w.id(&clone)?)?
        };
        {
            let mut w = e.world()?;
            let tr = w.transform_of(go)?;
            w.set_local_position(tr, position)?;
            w.tr_mut(tr)?.rotation = rotation;
            w.mark_changed(tr);
        }
        // Each NetworkView of the instance takes an allocated ID and the group.
        let views: Vec<i32> = {
            let w = e.world()?;
            w.hierarchy(go).into_iter().flat_map(|g| w.go(g).map(|x| x.components.clone()).unwrap_or_default()).filter(|c| w.objects.get(c).is_some_and(|o| o.class == crate::native::world::legacy_views::CLASS)).collect()
        };
        for v in views {
            let raw = {
                let mut st = peer(p)?;
                st.next_view += 1;
                let raw = [0, st.next_view, 0];
                st.owners.push((raw, 0));
                raw
            };
            e.world()?.set_legacy_view_id(v, raw)?;
            crate::native::bind::props::update_fields(e, v, |f| crate::native::bind::props::set_field(f, crate::native::world::legacy_views::GROUP, crate::managed::Value::Int(group.into())))?;
        }
        Ok(Some(clone))
    });
    net!(&["INTERNAL_CALL_Destroy"], 1, |e, vm, a, p| {
        let raw = view_id(vm, &a[0])?;
        if peer(p)?.peer_type == DISCONNECTED {
            e.warn("Couldn't destroy object because we are not connected.");
            return Ok(None);
        }
        let Some(view) = e.world()?.find_legacy_view(raw) else {
            e.warn("Couldn't destroy object because the associate network view was not found");
            return Ok(None);
        };
        let go = e.world()?.owner(view)?;
        e.world()?.retire_legacy_views(go);
        let at = e.clock()?.time;
        e.schedule()?.destroy.push((go, at));
        peer(p)?.buffered.retain(|b| b.view != raw);
        Ok(None)
    });
    net!(&["INTERNAL_CALL_DestroyPlayerObjects"], 1, |e, vm, a, p| {
        let player = player_arg(vm, &a[0])?;
        let owned: Vec<[i32; 3]> = peer(p)?.owners.iter().filter(|o| o.1 == player).map(|o| o.0).collect();
        for raw in owned {
            if let Some(view) = e.world()?.find_legacy_view(raw) {
                let go = e.world()?.owner(view)?;
                e.world()?.retire_legacy_views(go);
                let at = e.clock()?.time;
                e.schedule()?.destroy.push((go, at));
            }
        }
        Ok(None)
    });
    net!(&["INTERNAL_CALL_Internal_RemoveRPCs"], 3, |_e, vm, a, p| {
        let player = player_arg(vm, &a[0])?;
        let raw = view_id(vm, &a[1])?;
        let mask = a[2].as_i32()? as u32;
        let unassigned = raw == [0, 0, 0];
        peer(p)?.buffered.retain(|b| {
            let matches = (player == -1 || b.sender == player) && (unassigned || b.view == raw) && mask & (1u32 << (b.group & 31)) != 0;
            !matches
        });
        Ok(None)
    });

    // NetworkPlayer: this peer's own address data; no remote players exist.
    let st = s.clone();
    on(vm, e, NET_PLAYER_ID, &["Internal_GetIPAddress"], 1, true, move |e, vm, _| {
        drop(peer(&st)?);
        e.string(vm, "")
    });
    on(vm, e, NET_PLAYER_ID, &["Internal_GetPort"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, NET_PLAYER_ID, &["Internal_GetExternalIP"], 0, true, |e, vm, _| e.string(vm, "UNASSIGNED_SYSTEM_ADDRESS"));
    on(vm, e, NET_PLAYER_ID, &["Internal_GetExternalPort"], 0, true, |_, _, _| Ok(Some(Value::I32(65535))));
    on(vm, e, NET_PLAYER_ID, &["Internal_GetLocalIP"], 0, true, |e, vm, _| e.string(vm, &local_ip().to_string()));
    let st = s.clone();
    on(vm, e, NET_PLAYER_ID, &["Internal_GetLocalPort"], 0, true, move |_, _, _| {
        drop(peer(&st)?);
        Ok(Some(Value::I32(0)))
    });
    let st = s.clone();
    on(vm, e, NET_PLAYER_ID, &["Internal_GetPlayerIndex"], 0, true, move |_, _, _| Ok(Some(Value::I32(peer(&st)?.player))));
    on(vm, e, NET_PLAYER_ID, &["Internal_GetGUID"], 1, true, |e, vm, _| e.string(vm, ""));
    on(vm, e, NET_PLAYER_ID, &["Internal_GetLocalGUID"], 0, true, |e, vm, _| e.string(vm, ""));

    // NetworkView RPCs and scope.
    let st = s.clone();
    on(vm, e, VIEW, &["Internal_RPC"], 4, true, move |e, vm, a| {
        let mode = a[2].as_i32()?;
        rpc(e, vm, &st, &a[0], &a[1], Ok(mode), &a[3])?;
        Ok(None)
    });
    let st = s.clone();
    on(vm, e, VIEW, &["INTERNAL_CALL_Internal_RPC_Target"], 4, true, move |e, vm, a| {
        let target = player_arg(vm, &a[2])?;
        rpc(e, vm, &st, &a[0], &a[1], Err(target), &a[3])?;
        Ok(None)
    });
    let st = s.clone();
    on(vm, e, VIEW, &["INTERNAL_CALL_SetScope"], 3, true, move |e, vm, a| {
        let view = e.world()?.id(&a[0])?;
        let player = player_arg(vm, &a[1])?;
        let relevant = bool_arg(&a[2])?;
        let mut p = peer(&st)?;
        let previous = p.scopes.iter().find(|x| x.0 == view && x.1 == player).map_or(true, |x| x.2);
        p.scopes.retain(|x| !(x.0 == view && x.1 == player));
        p.scopes.push((view, player, relevant));
        Ok(boolean(previous))
    });
    // A view is mine when this peer owns it; scene views belong to the server.
    let st = s.clone();
    on(vm, e, VIEW_ID, &["INTERNAL_CALL_Internal_IsMine"], 1, true, move |_, vm, a| {
        let raw = view_id(vm, &a[0])?;
        let p = peer(&st)?;
        let owner = if raw[2] == 1 { 0 } else { p.owners.iter().find(|o| o.0 == raw).map_or(-1, |o| o.1) };
        Ok(boolean(p.player != -1 && owner == p.player))
    });
    let st = s.clone();
    on(vm, e, VIEW_ID, &["INTERNAL_CALL_Internal_GetOwner"], 2, true, move |e, vm, a| {
        let raw = view_id(vm, &a[0])?;
        let owner = {
            let p = peer(&st)?;
            if raw[2] == 1 { 0 } else { p.owners.iter().find(|o| o.0 == raw).map_or(-1, |o| o.1) }
        };
        let v = player_value(e, vm, owner)?;
        put(vm, &a[1], v)?;
        Ok(None)
    });

    // MasterServer: every query or registration fails to reach the server.
    let st = s.clone();
    on(vm, e, MASTER, &["get_ipAddress"], 0, true, move |e, vm, _| {
        let ip = peer(&st)?.master.ip;
        e.string(vm, &ip.to_string())
    });
    let st = s.clone();
    on(vm, e, MASTER, &["set_ipAddress"], 1, true, move |_, vm, a| {
        let text = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        peer(&st)?.master.ip = parse_address(&text);
        Ok(None)
    });
    let st = s.clone();
    on(vm, e, MASTER, &["RequestHostList"], 1, true, move |e, vm, a| {
        let game = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        if game.is_empty() {
            e.warn("Empty game type given in QueryHostList(), aborting query.");
            return Ok(None);
        }
        peer(&st)?.pending.push(("OnFailedToConnectToMasterServer", CONNECTION_FAILED));
        Ok(None)
    });
    let st = s.clone();
    on(vm, e, MASTER, &["PollHostList"], 0, true, move |e, vm, _| {
        drop(peer(&st)?);
        let ty = e.managed_type(vm, "UnityEngine.HostData")?;
        Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
    });
    let st = s.clone();
    on(vm, e, MASTER, &["RegisterHost"], 3, true, move |e, _, _| {
        let mut p = peer(&st)?;
        if p.peer_type != SERVER {
            drop(p);
            e.warn("It's not possible to register a host until it is running.");
            return Ok(None);
        }
        p.pending.push(("OnFailedToConnectToMasterServer", CONNECTION_FAILED));
        Ok(None)
    });
    on(vm, e, MASTER, &["UnregisterHost"], 0, true, |_, _, _| Ok(None));
    let st = s.clone();
    on(vm, e, MASTER, &["ClearHostList"], 0, true, move |_, _, _| {
        peer(&st)?.host_list = false;
        Ok(None)
    });

    // BitStream values over a native stream (BitStream.m_Ptr).
    for (name, size, kind, arity, is_static) in [
        ("Serializeb", 4usize, b'b', 1usize, false),
        ("Serializec", 2, b'c', 1, false),
        ("Serializes", 2, b's', 1, false),
        ("Serializei", 4, b'i', 1, false),
        ("Serializef", 4, b'f', 2, false),
        ("INTERNAL_CALL_Serializeq", 16, b'q', 3, true),
        ("INTERNAL_CALL_Serializev", 12, b'v', 3, true),
        ("INTERNAL_CALL_Serializen", 12, b'n', 2, true),
    ] {
        let streams = streams.clone();
        on(vm, e, STREAM, &[name], arity, is_static, move |e, vm, a| {
            let size = if kind == b'b' { 1 } else { size };
            serialize(e, vm, &streams, &a[0], &a[1], size, kind)?;
            Ok(None)
        });
    }
    let streams2 = streams.clone();
    on(vm, e, STREAM, &["Serialize"], 1, false, move |_, vm, a| {
        let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        let mut st = lock(&streams2, "legacy BitStream")?;
        let Some((reading, data, pos)) = st.entries.get_mut(&ptr) else {
            return Err(crate::native::world::null_reference());
        };
        if *reading {
            let len = data.get(*pos..*pos + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
            *pos += 4;
            let text = data.get(*pos..*pos + len).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            *pos += len;
            drop(st);
            let s = Value::Object(vm.string(&text)?);
            crate::native::math::put(vm, &a[1], s)?;
        } else {
            let current = crate::native::math::deref(vm, &a[1])?;
            let text = if current.is_null() { String::new() } else { crate::native::text(vm, &current)? };
            data.extend((text.len() as u32).to_le_bytes());
            data.extend(text.as_bytes());
        }
        Ok(None)
    });
    for (name, want) in [("get_isReading", true), ("get_isWriting", false)] {
        let streams = streams.clone();
        on(vm, e, STREAM, &[name], 0, false, move |_, vm, a| {
            let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
            let st = lock(&streams, "legacy BitStream")?;
            let Some((reading, ..)) = st.entries.get(&ptr) else {
                return Err(crate::native::world::null_reference());
            };
            Ok(boolean(*reading == want))
        });
    }
    let _ = (CLIENT, view_id as fn(&Runtime, &Value) -> R<[i32; 3]>);
}

#[cfg(test)]
#[test]
#[ignore = "requires installed EC 2017.4 CoreModule (UNITY_MODULES_2017)"]
fn installed_ec_2017_legacy_peer_server_and_failed_connect() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    let dir = std::path::PathBuf::from(std::env::var_os("UNITY_MODULES_2017").context("UNITY_MODULES_2017")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let call = |vm: &mut Runtime, ty: &str, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        let m = vm.find_method(core, ty, name, args.len())?;
        Ok(vm.invoke(m, args)?)
    };
    let int = |v: Option<Value>| -> anyhow::Result<i32> { Ok(v.context("value")?.as_i32()?) };
    assert_eq!(int(call(&mut vm, NETWORK, "get_peerType", &[])?)?, DISCONNECTED);
    // Constructor defaults: unset addresses and the stock ports.
    let ip = call(&mut vm, NETWORK, "get_natFacilitatorIP", &[])?.context("ip")?;
    assert_eq!(crate::native::text(&vm, &ip)?, "0.0.0.0");
    assert_eq!(int(call(&mut vm, NETWORK, "get_natFacilitatorPort", &[])?)?, 50005);
    assert_eq!(int(call(&mut vm, NETWORK, "get_connectionTesterPort", &[])?)?, 10737);
    // Server: player 0, sequential allocated view IDs owned by it.
    assert_eq!(int(call(&mut vm, NETWORK, "InitializeServer", &[Value::I32(4), Value::I32(25000), Value::I32(0)])?)?, 0);
    assert_eq!(int(call(&mut vm, NETWORK, "get_peerType", &[])?)?, SERVER);
    assert_eq!(int(call(&mut vm, NETWORK, "get_maxConnections", &[])?)?, 4);
    let id = call(&mut vm, NETWORK, "AllocateViewID", &[])?.context("view id")?;
    assert_eq!(view_id(&vm, &id)?, [0, 1, 0]);
    let m = vm.find_method(core, VIEW_ID, "get_isMine", 0)?;
    let ty = vm.find_type(core, VIEW_ID)?;
    let array = vm.new_array(ty, vec![id.clone()])?;
    let this = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: 0 });
    let mine = vm.invoke(m, &[this])?.context("isMine")?;
    assert_eq!(mine.as_i32()?, 1);
    let connections = call(&mut vm, NETWORK, "get_connections", &[])?.context("connections")?;
    assert!(vm.array_values(&connections)?.is_empty());
    // A client attempt is accepted, then fails on the next frame.
    let host = Value::Object(vm.string("192.0.2.1")?);
    let password = Value::Object(vm.string("")?);
    let error = call(&mut vm, NETWORK, "Internal_ConnectToSingleIP", &[host, Value::I32(25000), Value::I32(0), password])?.context("connect")?;
    assert_eq!(error.as_i32()?, 0);
    assert_eq!(int(call(&mut vm, NETWORK, "get_peerType", &[])?)?, CONNECTING);
    super::frame(&e, &mut vm)?;
    assert_eq!(int(call(&mut vm, NETWORK, "get_peerType", &[])?)?, DISCONNECTED);
    // Tester: undetermined while running, then the unreachable error.
    assert_eq!(int(call(&mut vm, NETWORK, "TestConnection", &[])?)?, TESTER_UNDETERMINED);
    super::frame(&e, &mut vm)?;
    assert_eq!(int(call(&mut vm, NETWORK, "TestConnection", &[])?)?, TESTER_ERROR);
    Ok(())
}
