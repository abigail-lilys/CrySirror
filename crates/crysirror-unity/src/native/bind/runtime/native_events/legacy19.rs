// SPDX-License-Identifier: MPL-2.0
//! Unity 2018.3–6000.x InputModule (NativeInputEventBuffer). The earlier Mono releases use
//! different packet layouts and callback signatures.
use super::{super::*, HEADER, MAX_BYTES, TY, devices};
use crysirror_dotnet::clr::value::{ManagedByRef, TypeHandle};
use std::collections::BTreeMap;

const BUFFER: usize = 20;
const MAX_PACKET: usize = 1024;
pub(super) const STATE: u32 = 0x5354_4154;
const DELTA: u32 = 0x444c_5441;

#[derive(Clone, Debug, Default)]
struct Queue {
    bytes: Vec<u8>,
    count: i32,
}

impl Queue {
    fn append(&mut self, packet: &[u8]) -> R<()> {
        let start = self.bytes.len().next_multiple_of(4);
        if start + packet.len() > MAX_BYTES {
            return Err(host("2019 native input queue capacity exceeded"));
        }
        self.bytes.resize(start, 0);
        self.bytes.extend_from_slice(packet);
        self.count += 1;
        Ok(())
    }

    fn check(&self) -> R<()> {
        let mut pos = 0usize;
        for i in 0..self.count {
            if pos + HEADER > self.bytes.len() {
                return Err(host(
                    "2019 native input callback returned a truncated packet header",
                ));
            }
            let length = size(&self.bytes[pos..]);
            if !(HEADER..=MAX_PACKET).contains(&length) || pos + length > self.bytes.len() {
                return Err(host(
                    "2019 native input callback returned an invalid packet size",
                ));
            }
            pos += length;
            if i + 1 < self.count {
                pos = pos.next_multiple_of(4);
            }
        }
        if pos != self.bytes.len() {
            return Err(host(
                "2019 native input callback disagrees on packet count and size",
            ));
        }
        Ok(())
    }

    fn merge(&mut self, incoming: Self) -> R<()> {
        if incoming.count == 0 {
            return Ok(());
        }
        self.append(&incoming.bytes)?;
        self.count += incoming.count - 1;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Storage {
    ptr: usize,
    capacity: usize,
    owned: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Events {
    active: bool,
    updating: bool,
    discover: bool,
    next_device: u16,
    next_event: u64,
    id_before_time: bool,
    // Addr remains valid between callbacks until capacity changes. A
    // replacement buffer belongs to the guest, not to the engine.
    storage: Storage,
    queue: Queue,
    devices: BTreeMap<i32, (String, bool)>,
    samples: BTreeMap<i32, [f32; 28]>,
    builtin: BTreeMap<i32, devices::Kind>,
    sent: devices::Sent,
    creates_devices: bool,
    frequency: f32,
    next_poll: f64,
}

pub(super) fn enabled(e: &Engine) -> bool {
    let mut parts = e.unity_version.split('.').map(|n| n.parse().unwrap_or(0));
    let release = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    ((2018, 3)..=(6000, u32::MAX)).contains(&release)
}

fn size(bytes: &[u8]) -> usize {
    u16::from_le_bytes([bytes[4], bytes[5]]) as usize
}

impl Events {
    fn allocate_id(&mut self) -> R<i32> {
        self.next_device = self
            .next_device
            .checked_add(1)
            .ok_or_else(|| host("2019 input device IDs exhausted"))?;
        Ok(i32::from(self.next_device))
    }

    fn id_offset(&self) -> usize {
        if self.id_before_time { 8 } else { 16 }
    }

    fn stamp(&mut self, packet: &mut [u8]) {
        // 2019.1 Win64 RVA 2DD310 writes to +8. From 2019.2 the
        // timestamp precedes the ID, which moves to +16.
        let at = self.id_offset();
        packet[at..at + 4].copy_from_slice(&(self.next_event as i32).to_le_bytes());
        self.next_event = self.next_event.wrapping_add(1);
    }

    fn enqueue(&mut self, vm: &mut Runtime, ptr: usize) -> R<()> {
        let prefix = vm.read_native(ptr, 8)?;
        let n = size(&prefix);
        let event_type = u32::from_le_bytes(prefix[..4].try_into().unwrap());
        if n > MAX_PACKET && event_type == STATE {
            // Retail 2EEA98 emits Delta frames, each with up to 996 data bytes.
            // The original State is not assigned an event ID.
            let state = vm.read_native(ptr, n)?;
            let length = n - 24;
            let parts = length.div_ceil(MAX_PACKET - 28);
            let required = length + 28 * parts;
            if self.queue.bytes.len().next_multiple_of(4) + required > MAX_BYTES {
                return Err(host("2019 native input queue capacity exceeded"));
            }
            for (i, data) in state[24..].chunks(MAX_PACKET - 28).enumerate() {
                let mut delta = Vec::with_capacity(28 + data.len());
                delta.extend_from_slice(&DELTA.to_le_bytes());
                delta.extend_from_slice(&((28 + data.len()) as u16).to_le_bytes());
                // stamp replaces the ID and preserves the versioned timestamp.
                delta.extend_from_slice(&state[6..24]);
                delta.extend_from_slice(&((i * (MAX_PACKET - 28)) as u32).to_le_bytes());
                delta.extend_from_slice(data);
                self.stamp(&mut delta);
                self.queue.append(&delta)?;
            }
            return Ok(());
        }
        // The retail boundary accepts 8..1024 before stamping the full
        // header; reject malformed short headers rather than writing OOB.
        if !(HEADER..=MAX_PACKET).contains(&n) {
            return Ok(());
        }
        let mut packet = vm.read_native(ptr, n)?;
        if self.queue.bytes.len().next_multiple_of(4) + n > MAX_BYTES {
            return Err(host("2019 native input queue capacity exceeded"));
        }
        self.stamp(&mut packet);
        let at = self.id_offset();
        vm.write_native(ptr + at, &packet[at..at + 4])?;
        self.queue.append(&packet)
    }

    fn poll(&mut self, now: f64, tracking: &crate::native::bind::xr::Tracking) -> R<()> {
        if self.frequency <= 0. || !self.frequency.is_finite() || now < self.next_poll {
            return Ok(());
        }
        self.next_poll = now + 1. / f64::from(self.frequency);
        for (device, (name, on)) in self.devices.clone() {
            if !on {
                continue;
            }
            let Some(pad) = tracking.names().iter().position(|n| n == &name) else {
                continue;
            };
            let axes = std::array::from_fn(|k| tracking.axis(pad as i64 + 1, k as i64));
            if self.samples.get(&device) == Some(&axes) {
                continue;
            }
            // Existing CrySirror virtual joystick format, in the 2019 ABI.
            let mut data = b"JOY ".to_vec();
            for axis in axes {
                data.extend_from_slice(&axis.to_le_bytes());
            }
            self.send(STATE, device, now, &data)?;
            self.samples.insert(device, axes);
        }
        Ok(())
    }

    fn send(&mut self, event: u32, device: i32, now: f64, data: &[u8]) -> R<()> {
        let mut packet = Vec::with_capacity(HEADER + data.len());
        packet.extend_from_slice(&event.to_le_bytes());
        packet.extend_from_slice(&((HEADER + data.len()) as u16).to_le_bytes());
        packet.extend_from_slice(&(device as u16).to_le_bytes());
        packet.resize(HEADER, 0);
        let time = if self.id_before_time { 12 } else { 8 };
        packet[time..time + 8].copy_from_slice(&now.to_le_bytes());
        packet.extend_from_slice(data);
        self.stamp(&mut packet);
        self.queue.append(&packet)
    }

    fn grow(&mut self, vm: &mut Runtime) -> R<()> {
        let end = self.queue.bytes.len();
        if end <= self.storage.capacity {
            return Ok(());
        }
        let cap = end.next_multiple_of(MAX_PACKET);
        let ptr = vm.allocate_domain_storage(cap, 4)?;
        let old = std::mem::replace(
            &mut self.storage,
            Storage {
                ptr,
                capacity: cap,
                owned: true,
            },
        );
        if old.owned {
            vm.release_domain_storage(old.ptr)?;
        }
        Ok(())
    }
}

pub(super) fn controller(e: &Engine, vm: &mut Runtime, name: &str) -> R<()> {
    let id = {
        let mut input = e.input()?;
        let s = &mut input.events.legacy19;
        if !s.discover {
            return Ok(());
        }
        let id = s.allocate_id()?;
        s.devices.insert(id, (name.to_owned(), true));
        id
    };
    let json = serde_json::json!({"interface":"VRTestMock","type":"Joystick","product":name});
    let descriptor = e.string(vm, &json.to_string())?.unwrap_or(Value::Null);
    let module = e.managed_type(vm, TY)?.assembly;
    vm.invoke_static(
        module,
        TY,
        "NotifyDeviceDiscovered",
        &[Value::I32(id), descriptor],
    )?;
    Ok(())
}

/// Report the keyboard and mouse to a new discovery callback, then queue
/// what they did this frame.
fn builtin(e: &Engine, vm: &mut Runtime) -> R<()> {
    let found = {
        let mut input = e.input()?;
        let s = &mut input.events.legacy19;
        let mut found = Vec::new();
        if s.discover && s.builtin.is_empty() {
            for kind in devices::KINDS {
                let id = s.allocate_id()?;
                s.builtin.insert(id, kind);
                s.devices.insert(id, (String::new(), true));
                found.push((id, kind.descriptor().to_string()));
            }
        }
        found
    };
    for (id, descriptor) in found {
        let descriptor = e.string(vm, &descriptor)?.unwrap_or(Value::Null);
        let module = e.managed_type(vm, TY)?.assembly;
        vm.invoke_static(module, TY, "NotifyDeviceDiscovered", &[Value::I32(id), descriptor])?;
    }
    let (now, frame) = {
        let c = e.clock()?;
        (c.realtime, c.frame as u64)
    };
    let mut input = e.input()?;
    if input.events.legacy19.builtin.is_empty() || !input.events.legacy19.sent.enter(frame) {
        return Ok(());
    }
    let mut sent = std::mem::take(&mut input.events.legacy19.sent);
    let mut events = Vec::new();
    for (&id, &kind) in &input.events.legacy19.builtin {
        if input.events.legacy19.devices.get(&id).is_some_and(|d| d.1) {
            events.extend(sent.changes(kind, &input).into_iter().map(|(ty, data)| (id, ty, data)));
        }
    }
    let s = &mut input.events.legacy19;
    s.sent = sent;
    for (id, ty, data) in events {
        s.send(ty, id, now, &data)?;
    }
    Ok(())
}

fn allowed(e: &Engine, vm: &mut Runtime, module: usize, mode: i32) -> R<bool> {
    // 2018.3 and 2018.4 filter by the native mask alone.
    if vm.find_method(module, TY, "ShouldRunUpdate", 2).is_err() {
        return Ok(e.input()?.events.mask.unwrap_or(3) & mode != 0);
    }
    asked(vm, module, "ShouldRunUpdate", mode)
}

/// Unity 6.7 replaced `NotifyUpdate` and lets `NotifyBeforeUpdate` cancel.
fn processes_updates(vm: &mut Runtime, module: usize) -> bool {
    vm.find_method(module, TY, "ProcessInputUpdate", 2).is_ok()
}

/// Call `name(mode, out flag)`; the flag is an `int` from Unity 6.7.
fn asked(vm: &mut Runtime, module: usize, name: &str, mode: i32) -> R<bool> {
    let element = if processes_updates(vm, module) { 8 } else { 2 };
    let addr = vm.allocate_domain_storage(4, 4)?;
    let result = (|| -> R<bool> {
        vm.write_native(addr, &[0; 4])?;
        let arg = Value::ByRef(ManagedByRef::Native {
            address: addr,
            element: TypeHandle::builtin(element).into(),
            read_only: false,
        });
        vm.invoke_static(module, TY, name, &[Value::I32(mode), arg])?;
        Ok(vm.read_native(addr, 4)?.iter().any(|&b| b != 0))
    })();
    let cleanup = vm.release_domain_storage(addr);
    cleanup?;
    result
}

pub(super) fn phase(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    {
        let mut input = e.input()?;
        let s = &mut input.events.legacy19;
        if !s.active {
            return Ok(());
        }
        if s.updating {
            return Err(host("recursive 2019 native input update"));
        }
        s.updating = true;
    }
    let result = builtin(e, vm).and_then(|()| deliver(e, vm, mode));
    e.input()?.events.legacy19.updating = false;
    result
}

fn deliver(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    let module = e.managed_type(vm, TY)?.assembly;
    if !allowed(e, vm, module, mode)? {
        return Ok(());
    }
    if mode == 1 {
        let now = e.clock()?.realtime;
        let mut input = e.input()?;
        let InputState {
            events, tracking, ..
        } = &mut *input;
        events.legacy19.poll(now, tracking)?;
    }
    if !processes_updates(vm, module) {
        vm.invoke_static(module, TY, "NotifyBeforeUpdate", &[Value::I32(mode)])?;
    } else if !asked(vm, module, "NotifyBeforeUpdate", mode)? {
        return Ok(());
    }
    let (storage, sent) = {
        let mut input = e.input()?;
        let state = &mut input.events.legacy19;
        state.grow(vm)?;
        if !state.queue.bytes.is_empty() {
            vm.write_native(state.storage.ptr, &state.queue.bytes)?;
        }
        (state.storage, std::mem::take(&mut state.queue))
    };
    let result = transfer(vm, module, mode, storage, &sent);
    let mut input = e.input()?;
    let state = &mut input.events.legacy19;
    let (new_storage, retained) = match result {
        Ok(v) => v,
        Err(error) => {
            let mut restored = sent;
            restored.merge(std::mem::take(&mut state.queue))?;
            state.queue = restored;
            return Err(error);
        }
    };
    if storage.ptr != new_storage.ptr && storage.owned {
        vm.release_domain_storage(storage.ptr)?;
    }
    state.storage = new_storage;
    // Retail's 2EF7A0/2EF7A7 replace any count/size written by a nested
    // QueueInputEvent with the callback's own values. The nested producer's
    // ID stays stamped even though its event is outside the returned buffer.
    state.queue = retained;
    Ok(())
}

fn transfer(
    vm: &mut Runtime,
    module: usize,
    mode: i32,
    storage: Storage,
    sent: &Queue,
) -> R<(Storage, Queue)> {
    let addr = vm.allocate_domain_storage(BUFFER, 8)?;
    let result = (|| -> R<_> {
        let mut wire = [0u8; BUFFER];
        let original_ptr = if sent.count == 0 { 0 } else { storage.ptr };
        wire[..8].copy_from_slice(&(original_ptr as u64).to_le_bytes());
        wire[8..12].copy_from_slice(&sent.count.to_le_bytes());
        wire[12..16].copy_from_slice(&(sent.bytes.len() as i32).to_le_bytes());
        wire[16..20].copy_from_slice(&(storage.capacity as i32).to_le_bytes());
        vm.write_native(addr, &wire)?;
        let update = if processes_updates(vm, module) { "ProcessInputUpdate" } else { "NotifyUpdate" };
        vm.invoke_static(
            module,
            TY,
            update,
            &[Value::I32(mode), Value::NativeInt(addr as isize)],
        )?;
        let reply = vm.read_native(addr, BUFFER)?;
        let ptr = u64::from_le_bytes(reply[..8].try_into().unwrap()) as usize;
        let count = i32::from_le_bytes(reply[8..12].try_into().unwrap());
        let len = i32::from_le_bytes(reply[12..16].try_into().unwrap());
        let cap = i32::from_le_bytes(reply[16..20].try_into().unwrap());
        let new_storage = if ptr == original_ptr || ptr == storage.ptr && storage.owned {
            // Retail ignores edits to capacity when pointer identity is unchanged.
            storage
        } else {
            if (addr..addr + BUFFER).contains(&ptr)
                || storage.owned && (storage.ptr..storage.ptr + storage.capacity).contains(&ptr)
                || cap < 0
                || cap as usize > MAX_BYTES
                || ptr == 0 && cap != 0
            {
                return Err(host(
                    "2019 native input callback supplied an invalid replacement buffer",
                ));
            }
            if cap > 0 {
                vm.check_guest_range(ptr, cap as usize)?;
            }
            Storage {
                ptr,
                capacity: cap as usize,
                owned: false,
            }
        };
        if count < 0 || len < 0 || len as usize > new_storage.capacity || len > 0 && ptr == 0 {
            return Err(host(
                "2019 native input callback supplied invalid event count or size",
            ));
        }
        let bytes = if len == 0 {
            Vec::new()
        } else {
            vm.read_native(ptr, len as usize)?
        };
        let retained = Queue { bytes, count };
        retained.check()?;
        Ok((new_storage, retained))
    })();
    let cleanup = vm.release_domain_storage(addr);
    cleanup?;
    result
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if ["2018.3.", "2018.4.", "2019.1."].iter().any(|v| e.unity_version.starts_with(v)) {
        // Win64 constructor 2DC697/2DC6B5 starts with Dynamic | Fixed
        // and sequence 1. The managed delegate takes precedence over
        // ShouldUpdateFallback (2DDDE0). In 2019.2 SetUpdateMask is IL.
        if let Ok(mut input) = e.input() {
            let s = &mut input.events.legacy19;
            if !s.id_before_time {
                s.id_before_time = true;
                s.next_event = 1;
            }
        }
        on(vm, e, TY, &["SetUpdateMask"], 1, true, |e, _, a| {
            let mut input = e.input()?;
            input.events.mask = Some(a[0].as_i32()?);
            input.events.legacy19.active = true;
            Ok(None)
        });
        on(vm, e, TY, &["ShouldUpdateFallback"], 1, true, |e, vm, a| {
            let mask = e.input()?.events.mask.unwrap_or(3);
            let mode = a[0].as_i32()?;
            if mode == i32::MIN || mode & mask == 0 {
                return Ok(boolean(false));
            }
            if matches!(mode, 1 | 2 | 4) && mask >= 0 && !e.settings()?.run_in_background {
                let app = "UnityEngine.Application";
                let module = e.managed_type(vm, app)?.assembly;
                return vm.invoke_static(module, app, "get_isFocused", &[]);
            }
            Ok(boolean(true))
        });
    }
    // 97F370 returns the player's global queue pointer. Hand managed code a
    // stable domain-local identity; no host queue is exposed.
    on(vm, e, "UnityEngine.UnityEventQueueSystem", &["GetGlobalEventQueue"], 0, true, |e, vm, _| {
        let mut input = e.input()?;
        let ptr = match input.events.global {
            Some(p) => p,
            None => {
                let p = vm.allocate_domain_storage(16, 8)?;
                input.events.global = Some(p);
                p
            }
        };
        Ok(Some(Value::NativeInt(ptr as isize)))
    });
    on(
        vm,
        e,
        TY,
        &["set_hasDeviceDiscoveredCallback"],
        1,
        true,
        |e, _, a| {
            let mut input = e.input()?;
            let s = &mut input.events.legacy19;
            s.active = true;
            s.discover = bool_arg(&a[0])?;
            Ok(None)
        },
    );
    on(vm, e, TY, &["AllocateDeviceId"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.input()?.events.legacy19.allocate_id()?)))
    });
    on(vm, e, TY, &["get_currentTime"], 0, true, |e, _, _| {
        Ok(Some(Value::F64(e.clock()?.realtime)))
    });
    on(
        vm,
        e,
        TY,
        &["get_currentTimeOffsetToRealtimeSinceStartup"],
        0,
        true,
        |_, _, _| {
            // Both CrySirror native and managed time use the session epoch.
            Ok(Some(Value::F64(0.)))
        },
    );
    on(vm, e, TY, &["SetPollingFrequency"], 1, true, |e, _, a| {
        let hz = f32_arg(&a[0])?;
        e.input()?.events.legacy19.frequency = hz;
        Ok(None)
    });
    on(vm, e, TY, &["IOCTL"], 4, true, |e, vm, a| {
        let id = a[0].as_i32()?;
        let command = a[1].as_i32()? as u32;
        let mut input = e.input()?;
        let s = &mut input.events.legacy19;
        let Some((_, active)) = s.devices.get_mut(&id) else {
            return Ok(Some(Value::I64(-1)));
        };
        let result = match command {
            0x5145_4e42 if a[3].as_i32()? >= 1 => {
                // QENB
                vm.write_native(a[2].as_native_int()? as usize, &[*active as u8])?;
                1
            }
            0x4453_424c | 0x454e_424c => {
                // DSBL, ENBL
                *active = command == 0x454e_424c;
                s.samples.remove(&id);
                if let Some(&kind) = s.builtin.get(&id) {
                    s.sent.forget(kind);
                }
                1
            }
            0x5359_4e43 if *active => {
                // SYNC
                s.samples.remove(&id);
                if let Some(&kind) = s.builtin.get(&id) {
                    s.sent.forget(kind);
                }
                s.next_poll = 0.;
                1
            }
            _ => -1,
        };
        Ok(Some(Value::I64(result)))
    });
    // The generic by-ref overload continues through original managed IL.
    let engine = e.clone();
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new(
            TY,
            "QueueInputEvent",
            &["System.IntPtr"],
            true,
        ),
        move |vm, a| {
            let mut input = engine.input()?;
            let s = &mut input.events.legacy19;
            s.active = true;
            s.enqueue(vm, a[0].as_native_int()? as usize)?;
            Ok(None)
        },
    );
    on(vm, e, TY, &["GetBackgroundEventBufferSize"], 0, true, |e, _, _| {
        Ok(Some(Value::I64(e.input()?.events.legacy19.queue.bytes.len() as i64)))
    });
    on(vm, e, TY, &["get_allowInputDeviceCreationFromEvents"], 0, true, |e, _, _| {
        Ok(boolean(e.input()?.events.legacy19.creates_devices))
    });
    on(vm, e, TY, &["set_allowInputDeviceCreationFromEvents"], 1, true, |e, _, a| {
        e.input()?.events.legacy19.creates_devices = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, TY, &["GetPollingFrequency"], 0, true, |e, _, _| Ok(Some(Value::F32(e.input()?.events.legacy19.frequency))));
    // The managed side filters updates with the same mask.
    on(vm, e, TY, &["SetActiveUpdateMask"], 1, true, |e, _, a| {
        e.input()?.events.mask = Some(a[0].as_i32()?);
        Ok(None)
    });
    on(vm, e, TY, &["get_useImplicitMouseEventScriptCallbacks"], 0, true, |_, _, _| Ok(boolean(true)));
    on(vm, e, TY, &["get_normalizeScrollWheelDelta"], 0, true, |e, _, _| Ok(boolean(e.input()?.events.legacy19.sent.normalized)));
    on(vm, e, TY, &["set_normalizeScrollWheelDelta"], 1, true, |e, _, a| {
        e.input()?.events.legacy19.sent.normalized = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, TY, &["GetScrollWheelDeltaPerTick"], 0, true, |e, _, _| Ok(Some(Value::F32(e.input()?.events.legacy19.sent.wheel()))));
    on(vm, e, TY, &["Update"], 1, true, |e, vm, a| {
        e.input()?.events.legacy19.active = true;
        phase(e, vm, a[0].as_i32()?)?;
        Ok(None)
    });
}

#[test]
fn queue_alignment_and_large_state_2019() -> anyhow::Result<()> {
    let mut vm = Runtime::with_game_config(Default::default());
    let mut events = Events::default();
    let ptr = vm.allocate_domain_storage(1025, 4)?;
    let mut packet = vec![0; 1025];
    packet[..4].copy_from_slice(&STATE.to_le_bytes());
    packet[4..6].copy_from_slice(&1025_u16.to_le_bytes());
    packet[6..8].copy_from_slice(&41_u16.to_le_bytes());
    packet[8..16].copy_from_slice(&3.125_f64.to_le_bytes());
    packet[16..20].copy_from_slice(&203_i32.to_le_bytes());
    for (i, x) in packet[20..].iter_mut().enumerate() {
        *x = (i % 251) as u8;
    }
    vm.write_native(ptr, &packet)?;
    events.enqueue(&mut vm, ptr)?;
    assert_eq!(vm.read_native(ptr + 16, 4)?, 203_i32.to_le_bytes());
    assert_eq!((events.queue.count, events.queue.bytes.len()), (2, 1057));
    events.queue.check()?;
    let a = &events.queue.bytes[..1024];
    let b = &events.queue.bytes[1024..];
    for (at, delta, seq) in [(0, a, 0_i32), (996, b, 1_i32)] {
        assert_eq!(&delta[..4], &DELTA.to_le_bytes());
        assert_eq!(&delta[6..16], &packet[6..16]);
        assert_eq!(&delta[16..20], &seq.to_le_bytes());
        assert_eq!(&delta[20..24], &packet[20..24]);
        assert_eq!(&delta[24..28], &(at as u32).to_le_bytes());
        assert_eq!(&delta[28..], &packet[24 + at..24 + at + delta.len() - 28]);
    }
    Ok(())
}

#[test]
#[ignore = "retail KKS InputModule and tools/NativeEvents2019.cs"]
fn installed_kks_native_event_buffer_2019() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var_os("UNITY_MODULES_2019").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    for asm in [
        "UnityEngine.CoreModule.dll",
        "UnityEngine.SharedInternalsModule.dll",
    ] {
        vm.load_assembly(&fs::read(dir.join(asm))?)?;
    }
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.InputModule.dll"))?)?;
    let probe = vm.load_assembly(&fs::read(
        std::env::var_os("UNITY_EVENT_PROBE_2019").unwrap(),
    )?)?;
    let e = session::empty_engine(&std::env::var("UNITY_TEST_VERSION").unwrap_or_else(|_| "2019.4.9f1".into()), [640, 480]);
    bind::install(&mut vm, &e);
    let call =
        |vm: &mut Runtime, n: &str, a: &[Value]| vm.invoke_static(probe, "NativeEvents2019", n, a);
    let get = |vm: &mut Runtime, n: &str| -> anyhow::Result<i32> {
        Ok(call(vm, n, &[])?.unwrap().as_i32()?)
    };
    let early = e.unity_version.starts_with("2019.1.");
    let id = if early { 8 } else { 16 };
    let time = if early { 12 } else { 8 };
    if early {
        assert!(allowed(&e, &mut vm, module, 1)?);
        assert!(allowed(&e, &mut vm, module, 2)?);
        assert!(!allowed(&e, &mut vm, module, 4)?);
        vm.invoke_static(module, TY, "SetUpdateMask", &[Value::I32(i32::MIN | 4)])?;
        assert!(!allowed(&e, &mut vm, module, i32::MIN)?);
        assert!(allowed(&e, &mut vm, module, 4)?);
        assert!(!allowed(&e, &mut vm, module, 1)?);
    }
    call(&mut vm, "Begin", &[])?;
    controller(&e, &mut vm, "Fixture Pad")?;
    let device = get(&mut vm, "Device")?;
    assert!(device > 0);
    e.clock.lock().unwrap().realtime = 3.125;
    assert_eq!(
        vm.invoke_static(module, TY, "get_currentTime", &[])?,
        Some(Value::F64(3.125))
    );
    assert_eq!(
        vm.invoke_static(
            module,
            TY,
            "get_currentTimeOffsetToRealtimeSinceStartup",
            &[]
        )?,
        Some(Value::F64(0.))
    );
    let addr = vm.allocate_domain_storage(23, 4)?;
    let new = vm.allocate_domain_storage(512, 4)?;
    let queue = |vm: &mut Runtime, addr, n, data: u8| -> anyhow::Result<Vec<u8>> {
        let mut bytes = vec![0u8; n];
        bytes[..4].copy_from_slice(&0x5445_5854_u32.to_le_bytes());
        bytes[4..6].copy_from_slice(&(n as u16).to_le_bytes());
        bytes[6..8].copy_from_slice(&(device as u16).to_le_bytes());
        bytes[time..time + 8].copy_from_slice(&3.125_f64.to_le_bytes());
        bytes[id..id + 4].copy_from_slice(&(-42_i32).to_le_bytes());
        bytes[20] = data;
        vm.write_native(addr, &bytes)?;
        Ok(bytes)
    };
    let enqueue = |vm: &mut Runtime, addr| call(vm, "Enqueue", &[Value::NativeInt(addr as isize)]);
    let mut left = queue(&mut vm, addr, 21, 10)?;
    enqueue(&mut vm, addr)?;
    let first_id = i32::from_le_bytes(vm.read_native(addr + id, 4)?.try_into().unwrap());
    assert_ne!(first_id, -42);
    if early {
        assert_eq!(first_id, 1);
    }
    assert_eq!(vm.read_native(addr + time, 8)?, 3.125_f64.to_le_bytes());
    let mut right = queue(&mut vm, addr, 23, 20)?;
    enqueue(&mut vm, addr)?;
    let second_id = i32::from_le_bytes(vm.read_native(addr + id, 4)?.try_into().unwrap());
    assert_eq!(second_id, first_id + 1);
    left[id..id + 4].copy_from_slice(&7_i32.to_le_bytes());
    right[id..id + 4].copy_from_slice(&8_i32.to_le_bytes());
    vm.write_native(new, &left)?;
    vm.write_native(new + 24, &right)?;
    queue(&mut vm, addr, 23, 30)?;
    call(
        &mut vm,
        "Replace",
        &[
            Value::NativeInt(new as isize),
            Value::NativeInt(addr as isize),
        ],
    )?;
    phase(&e, &mut vm, 2)?;
    assert_eq!(
        get(&mut vm, "Result")?,
        1,
        "the ShouldRunUpdate veto must precede both callbacks"
    );
    vm.invoke_static(module, TY, "Update", &[Value::I32(1)])?;
    assert_eq!(get(&mut vm, "Result")?, 112);
    assert_eq!(get(&mut vm, "Layout")?, 1);
    // Two queued events plus the initial keyboard and mouse states.
    assert_eq!(get(&mut vm, "Pending")?, 4);
    assert_eq!(get(&mut vm, "Bytes")?, 142);
    assert_eq!(get(&mut vm, "FieldRef")?, 5);
    let short = vm.allocate_domain_storage(19, 8)?;
    assert!(
        call(
            &mut vm,
            "WriteCount",
            &[Value::NativeInt(short as isize), Value::I32(42)]
        )
        .is_err()
    );
    vm.release_domain_storage(short)?;
    let released = vm.allocate_domain_storage(20, 8)?;
    vm.release_domain_storage(released)?;
    assert!(
        call(
            &mut vm,
            "WriteCount",
            &[Value::NativeInt(released as isize), Value::I32(42)]
        )
        .is_err()
    );
    assert!(
        call(
            &mut vm,
            "WriteCount",
            &[Value::NativeInt(0), Value::I32(42)]
        )
        .is_err()
    );
    assert_eq!(
        e.input()?.events.legacy19.queue.count,
        2,
        "post-callback count overwrites nested enqueue just like retail"
    );
    assert_eq!(
        i32::from_le_bytes(vm.read_native(addr + id, 4)?.try_into().unwrap()),
        second_id + 3, // keyboard, mouse, then the nested enqueue
    );
    enqueue(&mut vm, addr)?;
    phase(&e, &mut vm, 1)?;
    assert_eq!(get(&mut vm, "Result")?, 223);
    assert_eq!(get(&mut vm, "Pending")?, 3);
    assert_eq!(get(&mut vm, "Bytes")?, 71);
    assert_eq!(get(&mut vm, "Wire")?, 1);
    enqueue(&mut vm, addr)?;
    call(&mut vm, "Unlisten", &[])?;
    phase(&e, &mut vm, 1)?;
    assert_eq!(
        e.input()?.events.legacy19.queue.count,
        0,
        "the original no-delegate path zeroes count"
    );
    assert_eq!(
        vm.invoke_static(
            module,
            TY,
            "IOCTL",
            &[
                Value::I32(32767),
                Value::I32(0),
                Value::NativeInt(0),
                Value::I32(0)
            ]
        )?,
        Some(Value::I64(-1))
    );
    assert_eq!(
        vm.read_native(new, 4)?,
        0x5445_5854_u32.to_le_bytes(),
        "guest storage is not released by the engine"
    );
    Ok(())
}
