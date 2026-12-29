// SPDX-License-Identifier: MPL-2.0
//! 2018.2 InputModule. The managed callback takes (mode, count, data).
//! 2017.4 and 2018.3 on have independent packet/callback ABIs.
use super::*;
mod legacy17;
mod legacy19;
mod devices;
const TY: &str = "UnityEngineInternal.Input.NativeInputSystem";
const HEADER: usize = 20;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default, Clone, Debug)]
pub(super) struct Events {
    legacy17: legacy17::Events,
    legacy19: legacy19::Events,
    device: u16,
    global: Option<usize>,
    devices: std::collections::BTreeMap<i32, (String, bool)>,
    interval: f64,
    next_poll: f64,
    samples: std::collections::BTreeMap<i32, [f32; 28]>,
    event: i32,
    mask: Option<i32>,
    discover: bool,
    active: bool,
    updating: bool,
    bytes: Vec<u8>,
    count: i32,
}

impl Events {
    fn device(&mut self) -> R<i32> {
        self.device = self
            .device
            .checked_add(1)
            .ok_or_else(|| host("input device ID space exhausted"))?;
        Ok(i32::from(self.device))
    }
    fn push(&mut self, vm: &mut Runtime, ptr: usize) -> R<()> {
        let header = vm.read_native(ptr, HEADER)?;
        let size = u16::from_le_bytes([header[4], header[5]]) as usize;
        if size < HEADER {
            return Err(host("NativeInputEvent shorter than header"));
        }
        let stride = size.next_multiple_of(4);
        if stride > MAX_BYTES - self.bytes.len() {
            return Err(host("native event queue capacity exceeded"));
        }
        let data = vm.read_native(ptr, size)?;
        self.enqueue(data)
    }
    fn enqueue(&mut self, mut data: Vec<u8>) -> R<()> {
        let stride = data.len().next_multiple_of(4);
        if stride > MAX_BYTES - self.bytes.len() {
            return Err(host("native event queue capacity exceeded"));
        }
        self.event = if self.event == i32::MAX {
            1
        } else {
            self.event + 1
        };
        data[8..12].copy_from_slice(&self.event.to_le_bytes());
        let end = self.bytes.len() + stride;
        self.bytes.extend_from_slice(&data);
        self.bytes.resize(end, 0);
        self.count += 1;
        Ok(())
    }
}

pub(crate) fn controller(e: &Engine, vm: &mut Runtime, name: &str) -> R<()> {
    if legacy17::enabled(e) {
        return legacy17::controller(e, name);
    }
    if legacy19::enabled(e) {
        return legacy19::controller(e, vm, name);
    }
    let id = {
        let mut input = e.input()?;
        if !input.events.discover {
            return Ok(());
        }
        let id = input.events.device()?;
        input.events.devices.insert(id, (name.to_owned(), true));
        id
    };
    let desc = serde_json::json!({"interface":"VRTestMock","type":"Joystick","product":name});
    let module = e.managed_type(vm, TY)?.assembly;
    let description = e.string(vm, &desc.to_string())?.unwrap_or(Value::Null);
    vm.invoke_static(
        module,
        TY,
        "NotifyDeviceDiscovered",
        &[Value::I32(id), description],
    )?;
    Ok(())
}

pub(crate) fn phase(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    if legacy17::enabled(e) {
        return legacy17::phase(e, vm, mode);
    }
    if legacy19::enabled(e) {
        return legacy19::phase(e, vm, mode);
    }
    if !e.unity_version.starts_with("2018.2.") {
        return Ok(());
    }
    {
        let mut input = e.input()?;
        let s = &mut input.events;
        if !s.active || s.mask.unwrap_or(1) & mode == 0 {
            return Ok(());
        }
        if s.updating {
            return Err(host("recursive native input update"));
        }
        s.updating = true;
    }
    let result = deliver(e, vm, mode);
    e.input()?.events.updating = false;
    result
}

pub(crate) fn legacy_end_phase(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    if legacy17::enabled(e) {
        legacy17::phase(e, vm, mode)?;
    }
    Ok(())
}

fn deliver(e: &Engine, vm: &mut Runtime, mode: i32) -> R<()> {
    let now = e.clock()?.realtime;
    if mode == 1 {
        let mut input = e.input()?;
        let InputState {
            events, tracking, ..
        } = &mut *input;
        if events.interval > 0. && now >= events.next_poll {
            events.next_poll = now + events.interval;
            for (id, (name, enabled)) in events.devices.clone() {
                if !enabled {
                    continue;
                }
                let Some(pad) = tracking.names().iter().position(|n| n == &name) else {
                    continue;
                };
                let axes = std::array::from_fn(|k| tracking.axis(pad as i64 + 1, k as i64));
                if events.samples.get(&id) == Some(&axes) {
                    continue;
                }
                let mut data = vec![];
                data.extend_from_slice(b"STAT");
                data.extend_from_slice(&(136u16).to_le_bytes());
                data.extend_from_slice(&(id as u16).to_le_bytes());
                data.extend_from_slice(&0i32.to_le_bytes());
                data.extend_from_slice(&now.to_le_bytes());
                data.extend_from_slice(b"JOY ");
                for v in axes {
                    data.extend_from_slice(&v.to_le_bytes())
                }
                events.enqueue(data)?;
                events.samples.insert(id, axes);
            }
        }
    }
    let module = e.managed_type(vm, TY)?.assembly;
    vm.invoke_static(module, TY, "NotifyBeforeUpdate", &[Value::I32(mode)])?;
    // Events queued by BeforeUpdate belong to this batch. Reentrant
    // enqueue during NotifyUpdate writes into the next batch instead.
    let (count, bytes, address) = {
        let mut input = e.input()?;
        let s = &mut input.events;
        let ptr = if s.bytes.is_empty() {
            0
        } else {
            vm.allocate_domain_storage(s.bytes.len(), 8)?
        };
        (
            std::mem::take(&mut s.count),
            std::mem::take(&mut s.bytes),
            ptr,
        )
    };
    let result = (|| -> R<()> {
        if let Some(ptr) = e.input()?.events.global {
            vm.write_native(ptr, &count.to_le_bytes())?;
            vm.write_native(ptr + 4, &(bytes.len() as i32).to_le_bytes())?;
            vm.write_native(ptr + 8, &address.to_le_bytes())?;
        }
        if address != 0 {
            vm.write_native(address, &bytes)?;
        }
        vm.invoke_static(
            module,
            TY,
            "NotifyUpdate",
            &[
                Value::I32(mode),
                Value::I32(count),
                Value::NativeInt(address as isize),
            ],
        )?;
        Ok(())
    })();
    if let Some(ptr) = e.input()?.events.global {
        vm.write_native(ptr, &[0; 16])?;
    }
    if address != 0 {
        vm.release_domain_storage(address)?;
    }
    result
}

fn install_queue(vm: &mut Runtime, e: &Shared) {
    // Domain-local opaque identity. Export only guest addresses while a
    // delivery is in progress, never expose a host event queue or callback.
    on(
        vm,
        e,
        "UnityEngine.UnityEventQueueSystem",
        &["GetGlobalEventQueue"],
        0,
        true,
        |e, vm, _| {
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
        },
    );
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if legacy17::enabled(e) {
        legacy17::install(vm, e);
        return;
    }
    if matches!(e.unity_version.as_str(), "5.2.5f1" | "5.3.8f2" | "5.4.6f3" | "5.5.6f1") {
        legacy17::install_queue(vm, e);
        return;
    }
    if legacy19::enabled(e) {
        legacy19::install(vm, e);
        return;
    }
    // CoreModule's queue getter already returns IntPtr directly in 2018.1.
    // Do not assume its separate InputModule has the 2018.2 packet ABI.
    if e.unity_version.starts_with("2018.1.") || e.unity_version.starts_with("2018.2.") {
        install_queue(vm, e);
    }
    if !e.unity_version.starts_with("2018.2.") {
        return;
    }
    on(
        vm,
        e,
        TY,
        &["set_hasDeviceDiscoveredCallback"],
        1,
        true,
        |e, _, a| {
            let mut input = e.input()?;
            input.events.discover = bool_arg(&a[0])?;
            input.events.active = true;
            Ok(None)
        },
    );
    on(vm, e, TY, &["AllocateDeviceId"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.input()?.events.device()?)))
    });
    on(vm, e, TY, &["get_currentTime"], 0, true, |e, _, _| {
        Ok(Some(Value::F64(e.clock()?.realtime)))
    });
    // Both clocks use the same session epoch.
    on(
        vm,
        e,
        TY,
        &["get_currentTimeOffsetToRealtimeSinceStartup"],
        0,
        true,
        |_, _, _| Ok(Some(Value::F64(0.))),
    );
    on(vm, e, TY, &["SetUpdateMask"], 1, true, |e, _, a| {
        let mut input = e.input()?;
        input.events.mask = Some(a[0].as_i32()?);
        input.events.active = true;
        Ok(None)
    });
    on(vm, e, TY, &["SetPollingFrequency"], 1, true, |e, _, a| {
        let hz = f32_arg(&a[0])?;
        if !hz.is_finite() || hz <= 0. {
            return Err(host("invalid input polling frequency"));
        }
        let mut i = e.input()?;
        i.events.interval = 1. / f64::from(hz);
        i.events.next_poll = 0.;
        i.events.active = true;
        Ok(None)
    });
    on(vm, e, TY, &["IOCTL"], 4, true, |e, vm, a| {
        let id = a[0].as_i32()?;
        let code = a[1].as_i32()?.to_le_bytes();
        let ptr = a[2].as_native_int()? as usize;
        let len = a[3].as_i32()?;
        let mut i = e.input()?;
        let events = &mut i.events;
        let Some((_, enabled)) = events.devices.get_mut(&id) else {
            return Ok(Some(Value::I64(-1)));
        };
        let result = match &code {
            b"QENB" if len >= 1 => {
                vm.write_native(ptr, &[*enabled as u8])?;
                1
            }
            b"DSBL" | b"ENBL" => {
                *enabled = &code == b"ENBL";
                events.samples.remove(&id);
                1
            }
            b"SYNC" if *enabled => {
                events.samples.remove(&id);
                events.next_poll = 0.;
                if events.interval == 0. {
                    events.interval = 1. / 60.;
                }
                1
            }
            _ => -1,
        };
        Ok(Some(Value::I64(result)))
    });
    // Leave the generic ref T wrapper in managed IL.
    let engine = e.clone();
    vm.bind(
        crysirror_dotnet::clr::runtime::MethodKey::new(
            TY,
            "QueueInputEvent",
            &["System.IntPtr"],
            true,
        ),
        move |vm, a| {
            let e = &engine;
            let address = match &a[0] {
                Value::NativeInt(p) => *p as usize,
                v => return Err(host(format!("expected event pointer, received {v:?}"))),
            };
            let mut input = e.input()?;
            input.events.active = true;
            input.events.push(vm, address)?;
            Ok(None)
        },
    );
    on(vm, e, TY, &["Update"], 1, true, |e, vm, a| {
        e.input()?.events.active = true;
        phase(e, vm, a[0].as_i32()?)?;
        Ok(None)
    });
}

#[test]
#[ignore = "2018.2 framework and tools/NativeEvents2018.cs"]
fn managed_event_queue() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.InputModule.dll"))?)?;
    let probe = vm.load_assembly(&fs::read(std::env::var_os("UNITY_EVENT_PROBE").unwrap())?)?;
    let e = session::empty_engine("2018.2.21f1", [640, 480]);
    bind::install(&mut vm, &e);
    let run = |vm: &mut Runtime, label: &str| -> anyhow::Result<i32> {
        Ok(vm
            .invoke_static(probe, "NativeEvents2018", label, &[])?
            .unwrap()
            .as_i32()?)
    };
    vm.invoke_static(probe, "NativeEvents2018", "Listen", &[])?;
    controller(&e, &mut vm, "QA Pad")?;
    let pad_id = run(&mut vm, "Device")?;
    assert!(pad_id > 0);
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
    let ptr = vm.allocate_domain_storage(24, 8)?;
    let mut event = [0u8; 24];
    event[..4].copy_from_slice(&0x54455854_u32.to_le_bytes());
    event[4..6].copy_from_slice(&24u16.to_le_bytes());
    let mut prev = pad_id;
    vm.write_native(ptr, &[0; HEADER])?;
    assert!(e.input()?.events.push(&mut vm, ptr).is_err());
    assert_eq!(e.input()?.events.count, 0);
    for code in [66i32, 0x3042] {
        let id = vm
            .invoke_static(module, TY, "AllocateDeviceId", &[])?
            .unwrap()
            .as_i32()?;
        assert!(id > prev);
        prev = id;
        event[6..8].copy_from_slice(&(id as u16).to_le_bytes());
        event[20..].copy_from_slice(&code.to_le_bytes());
        vm.write_native(ptr, &event)?;
        vm.invoke_static(
            probe,
            "NativeEvents2018",
            "Enqueue",
            &[Value::NativeInt(ptr as isize)],
        )?;
    }
    vm.release_domain_storage(ptr)?;
    phase(&e, &mut vm, 2)?;
    assert_eq!(run(&mut vm, "State")?, 0);
    phase(&e, &mut vm, 1)?;
    assert_eq!(run(&mut vm, "State")?, 1102);
    assert_eq!(run(&mut vm, "Sum")?, 66 + 0x3042);
    assert_eq!(run(&mut vm, "Sequence")?, 1);
    vm.invoke_static(module, TY, "Update", &[Value::I32(1)])?;
    assert_eq!(run(&mut vm, "State")?, 1100);
    let data = vm.allocate_domain_storage(1, 1)?;
    let command = |vm: &mut Runtime, key: [u8; 4]| {
        vm.invoke_static(
            module,
            TY,
            "IOCTL",
            &[
                Value::I32(pad_id),
                Value::I32(i32::from_le_bytes(key)),
                Value::NativeInt(data as isize),
                Value::I32(1),
            ],
        )
    };
    for (key, expected) in [(*b"DSBL", 0), (*b"ENBL", 1)] {
        assert_eq!(command(&mut vm, key)?, Some(Value::I64(1)));
        assert_eq!(command(&mut vm, *b"QENB")?, Some(Value::I64(1)));
        assert_eq!(vm.read_native(data, 1)?, [expected]);
    }
    assert_eq!(command(&mut vm, *b"????")?, Some(Value::I64(-1)));
    vm.release_domain_storage(data)?;
    vm.invoke_static(module, TY, "SetPollingFrequency", &[Value::F32(120.)])?;
    assert_eq!(e.input()?.events.interval, 1. / 120.);
    let queue = "UnityEngine.UnityEventQueueSystem";
    let core = e.managed_type(&vm, queue)?.assembly;
    let addr = vm
        .invoke_static(core, queue, "GetGlobalEventQueue", &[])?
        .unwrap();
    assert_eq!(
        vm.invoke_static(core, queue, "GetGlobalEventQueue", &[])?,
        Some(addr.clone())
    );
    phase(&e, &mut vm, 1)?;
    assert_eq!(vm.read_native(addr.as_native_int()? as usize, 16)?, [0; 16]);
    Ok(())
}
