// SPDX-License-Identifier: MPL-2.0
//! `UnityEngine.LowLevel.PlayerLoop` over arrays in guest memory. The array
//! is the preorder walk of the tree; `numSubSystems` counts descendants.
use super::engine_calls::GuestBridge;
use crate::native::bind::playerloop::PHASES;
use crate::native::{
    R,
    bind::playerloop::{self, Entry},
    host,
};
use crysirror_dotnet::clr::Runtime;
#[cfg(test)]
use crysirror_dotnet::clr::RuntimeConfig;
use crysirror_guest_x64::{
    Machine, Out, Res,
    il2cpp::{Handle, Il2Cpp, Outcome},
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

const NAMESPACES: [(&str, &str); 2] = [
    ("UnityEngine.LowLevel", "UnityEngine.PlayerLoop"),
    (
        "UnityEngine.Experimental.LowLevel",
        "UnityEngine.Experimental.PlayerLoop",
    ),
];

struct Layout {
    class: u64,
    stride: u64,
    condition: u64,
    ty: u64,
    delegate: u64,
    function: u64,
    children: u64,
}

impl Layout {
    fn validate(&self) -> Res<()> {
        let mut fields = [
            (self.ty, 8),
            (self.delegate, 8),
            (self.function, 8),
            (self.condition, 8),
            (self.children, 4),
        ];
        fields.sort_unstable();
        let mut last_end = 0;
        for (offset, width) in fields {
            if offset < last_end
                || offset % width != 0
                || offset
                    .checked_add(width)
                    .is_none_or(|end| end > self.stride)
            {
                return crysirror_guest_x64::bad("invalid PlayerLoopSystemInternal layout");
            }
            last_end = offset + width;
        }
        Ok(())
    }
}

pub(super) struct PlayerLoop {
    api: &'static str,
    vm: Arc<Il2Cpp>,
    layout: Layout,
    phases: &'static str,
    /// Private root for the immutable schedule, replaced between frames.
    custom: RefCell<Option<(Handle, Rc<Schedule>)>>,
}

impl PlayerLoop {
    /// Stripped players can use the short icall spelling exclusively. Normalize
    /// these non-overloaded methods before the usual MethodDef and ABI checks.
    pub(super) fn expand_short(name: &[u8]) -> Option<&'static str> {
        macro_rules! spelling {
            ($api:literal) => {
                for signature in [
                    concat!($api, ".PlayerLoop::GetDefaultPlayerLoopInternal()"),
                    concat!($api, ".PlayerLoop::GetCurrentPlayerLoopInternal()"),
                    concat!(
                        $api,
                        ".PlayerLoop::SetPlayerLoopInternal(",
                        $api,
                        ".PlayerLoopSystemInternal[])"
                    ),
                ] {
                    if signature.as_bytes().get(name.len()) == Some(&b'(')
                        && signature.as_bytes().starts_with(name)
                    {
                        return Some(signature);
                    }
                }
            };
        }
        spelling!("UnityEngine.LowLevel");
        spelling!("UnityEngine.Experimental.LowLevel");
        None
    }

    /// Inspect the actual element class before selecting the guest ABI. The
    /// generic CLR array converter cannot transport System.Type or a delegate.
    pub(super) fn discover(vm: Arc<Il2Cpp>, m: &mut Machine) -> Res<Option<Rc<Self>>> {
        for (api, phases) in NAMESPACES {
            let Some(class) = vm.class(m, api, "PlayerLoopSystemInternal")? else {
                continue;
            };
            let (stride, _) = vm.class_value_size(m, class)?;
            let layout = Layout {
                class,
                stride: u64::from(stride),
                ty: vm.value_offset(m, class, "type")?,
                delegate: vm.value_offset(m, class, "updateDelegate")?,
                function: vm.value_offset(m, class, "updateFunction")?,
                condition: vm.value_offset(m, class, "loopConditionFunction")?,
                children: vm.value_offset(m, class, "numSubSystems")?,
            };
            layout.validate()?;
            return Ok(Some(Rc::new(Self {
                vm,
                layout,
                api,
                phases,
                custom: RefCell::new(None),
            })));
        }
        Ok(None)
    }

    pub(super) fn handler(
        self: &Rc<Self>,
        owner: &str,
        name: &str,
        params: &[String],
        result: &str,
    ) -> Option<super::engine_calls::CustomHandler> {
        if owner.strip_suffix(".PlayerLoop")? != self.api {
            return None;
        }
        let array_type = format!("{}.PlayerLoopSystemInternal[]", self.api);
        let this = self.clone();
        match name {
            "GetDefaultPlayerLoopInternal" if params.is_empty() && result == array_type => {
                Some(Rc::new(move |b| {
                    Ok(Out::Ret(this.default(&mut b.machine.borrow_mut())?))
                }))
            }
            "GetCurrentPlayerLoopInternal" if params.is_empty() && result == array_type => {
                Some(Rc::new(move |b| {
                    Ok(Out::Ret(this.current(&mut b.machine.borrow_mut())?))
                }))
            }
            "SetPlayerLoopInternal" if params == [array_type] && result == "System.Void" => {
                Some(Rc::new(move |b| {
                    let mut m = b.machine.borrow_mut();
                    let input = m.arg(0)?;
                    this.set(&mut m, input, b.trace_calls)?;
                    Ok(Out::Ret(0))
                }))
            }
            _ => None,
        }
    }

    fn current(&self, m: &mut Machine) -> Res<u64> {
        let Some((_, schedule)) = self.custom.borrow().clone() else {
            return self.default(m);
        };
        let (array, hold) = self.materialize(m, &schedule)?;
        self.vm.release(m, hold)?;
        Ok(array)
    }

    fn set(&self, m: &mut Machine, array: u64, trace: bool) -> Res<()> {
        let next = if array == 0 {
            None
        } else {
            // Never retain a caller-mutable container as the only owner of a
            // schedule's delegates. A later write could collect a live callback.
            let source = self.vm.retain(m, array)?;
            let result = (|| -> Res<_> {
                let schedule = self.read_schedule(m, array)?;
                if trace {
                    eprintln!(
                        "unity guest player loop: {:?}",
                        schedule
                            .entries
                            .iter()
                            .map(|n| n.name.as_str())
                            .collect::<Vec<_>>()
                    );
                }
                let (_, hold) = self.materialize(m, &schedule)?;
                Ok((hold, Rc::new(schedule)))
            })();
            self.vm.release(m, source)?;
            Some(result?)
        };
        if let Some((old, _)) = self.custom.replace(next) {
            self.vm.release(m, old)?;
        }
        Ok(())
    }

    fn materialize(&self, m: &mut Machine, schedule: &Schedule) -> Res<(u64, Handle)> {
        let array = self
            .vm
            .new_array(m, self.layout.class, schedule.entries.len() as u64)?;
        let held = self.vm.retain(m, array)?;
        let result = (|| -> Res<()> {
            let (data, length, size) = self.vm.array(m, array)?;
            if size != self.layout.stride || length != schedule.entries.len() as u64 {
                return crysirror_guest_x64::bad("unexpected PlayerLoop array dimensions");
            }
            for (i, en) in schedule.entries.iter().enumerate() {
                let at = data + size * i as u64;
                for (offset, value) in [
                    (self.layout.ty, schedule.types[i]),
                    (self.layout.delegate, schedule.delegates[i].0),
                ] {
                    if value != 0 {
                        self.vm.set_reference(m, array, at + offset, value)?;
                    }
                }
                m.w64(at + self.layout.function, en.update_fn as u64)?;
                m.w64(at + self.layout.condition, en.condition_fn as u64)?;
                m.w32(at + self.layout.children, en.children as u32)?;
            }
            Ok(())
        })();
        if let Err(err) = result {
            self.vm.release(m, held)?;
            return Err(err);
        }
        Ok((array, held))
    }

    fn default(&self, m: &mut Machine) -> Res<u64> {
        // (type, has a native step, descendants)
        let mut entries = vec![(0, false, 0)];
        for phase in PHASES {
            let Some(class) = self.vm.class(m, self.phases, phase)? else {
                continue;
            };
            let systems = self.vm.nested(m, class)?;
            entries.push((self.vm.type_object(m, class)?, false, systems.len() as u32));
            for (_, system) in systems {
                entries.push((self.vm.type_object(m, system)?, true, 0));
            }
        }
        entries[0].2 = entries.len() as u32 - 1;
        let array = self
            .vm
            .new_array(m, self.layout.class, entries.len() as u64)?;
        let held = self.vm.retain(m, array)?;
        let (data, _, size) = self.vm.array(m, array)?;
        for (i, (ty, native, children)) in entries.into_iter().enumerate() {
            let at = data + size * i as u64;
            if ty != 0 {
                self.vm.set_reference(m, array, at + self.layout.ty, ty)?;
            }
            m.w64(at + self.layout.function, native.into())?;
            m.w32(at + self.layout.children, children)?;
        }
        self.vm.release(m, held)?;
        Ok(array)
    }

    fn read_schedule(&self, m: &mut Machine, array: u64) -> Res<Schedule> {
        let class = self.vm.class_of(m, array)?;
        if self.vm.class_element_class(m, class)? != self.layout.class {
            return crysirror_guest_x64::bad("expected a PlayerLoopSystemInternal array");
        }
        let (data, length, size) = self.vm.array(m, array)?;
        if length > 65536 || length == 0 || size != self.layout.stride {
            return crysirror_guest_x64::bad("invalid player loop dimensions");
        }
        let mut types = Vec::with_capacity(length as usize);
        let mut entries = Vec::new();
        let mut delegates = Vec::with_capacity(length as usize);
        let mut methods = std::collections::HashMap::new();
        for i in 0..length {
            let at = data + i * size;
            let ty = m.r64(at + self.layout.ty)?;
            let name = if let Some(class) = self.vm.class_from_system_type(m, ty)? {
                self.vm.class_name(m, class)?
            } else {
                String::new()
            };
            let children = m.r32(at + self.layout.children)? as i32;
            let delegate = m.r64(at + self.layout.delegate)?;
            let update_fn = m.r64(at + self.layout.function)? as isize;
            types.push(ty);
            let invoke = if delegate == 0 {
                0
            } else {
                let class = self.vm.class_of(m, delegate)?;
                if let Some(method) = methods.get(&class) {
                    *method
                } else {
                    let Some(method) = self.vm.method_in_hierarchy(m, class, "Invoke", 0)? else {
                        return crysirror_guest_x64::bad(
                            "player loop callback without a parameterless Invoke",
                        );
                    };
                    methods.insert(class, method);
                    method
                }
            };
            delegates.push((delegate, invoke));
            entries.push(Entry {
                name,
                ty: None,
                delegate: None,
                update_fn,
                condition_fn: m.r64(at + self.layout.condition)? as isize,
                children,
            });
        }
        playerloop::validate(&entries)
            .map_err(|why| crysirror_guest_x64::Stop::Error(why.into()))?;
        Ok(Schedule {
            entries,
            types,
            delegates,
        })
    }

    pub(super) fn frame(&self, bridge: &Rc<GuestBridge>, vm: &mut Runtime) -> R<bool> {
        let Some((set, schedule)) = self.custom.borrow().clone() else {
            return Ok(false);
        };
        // A delegate can install a replacement loop. Keep the current
        // array (including every delegate) alive through this traversal.
        let held = {
            let mut m = bridge.machine.borrow_mut();
            let array = self.vm.target(&mut m, set).map_err(err)?;
            self.vm.retain(&mut m, array).map_err(err)?
        };
        let e = &*bridge.engine;
        let result = playerloop::run_entries(e, vm, &schedule.entries, &mut |i, vm| {
            let (delegate, method) = schedule.delegates[i];
            if delegate == 0 {
                return Ok(false);
            }
            let outcome = {
                let _guard = bridge.runtime_slot.park(vm).ok_or_else(|| host("nested guest loop"))?;
                bridge.invoke_guest_reentrant(method, delegate, &[])
            };
            if bridge.trace_calls {
                eprintln!(
                    "unity guest player loop callback {i} {}: {}",
                    schedule.entries[i].name,
                    match &outcome {
                        Ok(Outcome::Returned(_)) => "returned",
                        Ok(Outcome::Threw { .. }) => "threw",
                        Err(_) => "failed",
                    }
                );
            }
            if let Outcome::Threw { message, .. } = outcome.map_err(err)? {
                e.warn(format!("player loop system {i}: {message}"));
            }
            Ok(true)
        });
        self.vm
            .release(&mut bridge.machine.borrow_mut(), held)
            .map_err(err)?;
        result.map(|_| true)
    }
}

fn err(e: crysirror_guest_x64::Stop) -> crysirror_dotnet::clr::Error {
    host(format!("GameAssembly.dll player loop: {e}"))
}

struct Schedule {
    types: Vec<u64>,
    entries: Vec<Entry>,
    // The method belongs to the concrete delegate class, resolved once at Set.
    delegates: Vec<(u64, u64)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_names_use_their_own_assembly_namespace() {
        for (api, _) in NAMESPACES {
            for method in [
                "GetDefaultPlayerLoopInternal",
                "GetCurrentPlayerLoopInternal",
                "SetPlayerLoopInternal",
            ] {
                let short = format!("{api}.PlayerLoop::{method}");
                let param = if method.starts_with("Set") {
                    format!("{api}.PlayerLoopSystemInternal[]")
                } else {
                    String::new()
                };
                assert_eq!(
                    PlayerLoop::expand_short(short.as_bytes()).unwrap(),
                    format!("{short}({param})")
                );
            }
        }
        assert!(PlayerLoop::expand_short(b"Other::GetCurrentPlayerLoopInternal").is_none());
    }

    fn node(name: &str, children: i32) -> Entry {
        Entry {
            name: name.into(),
            ty: None,
            delegate: None,
            update_fn: 0,
            condition_fn: 0,
            children,
        }
    }

    #[test]
    fn registered_loop_keeps_nested_delegates_in_their_fixed_and_variable_phases() {
        let mut entries = vec![
            node("", 7),
            node("EarlyUpdate", 1),
            node("early", 0),
            node("FixedUpdate", 2),
            node("first", 0),
            node("second", 0),
            node("Update", 1),
            node("once", 0),
        ];
        playerloop::validate(&entries).unwrap();
        let engine =
            crate::native::session::empty_engine_for_target("2021.3.33f1", [640, 360], Some(19));
        let mut vm = Runtime::with_game_config(RuntimeConfig::default());
        {
            let mut c = engine.clock.lock().unwrap();
            c.time_scale = 1.;
            c.fixed_delta = 0.02;
            c.maximum_delta = 0.1;
            c.advance_frame(45, 45);
        }
        let mut events = Vec::new();
        playerloop::run_entries(&engine, &mut vm, &entries, &mut |i, _| {
            if entries[i].children == 0 {
                events.push((i, engine.clock()?.in_fixed));
            }
            Ok(true)
        })
        .unwrap();
        assert_eq!(
            events,
            [
                (2, false),
                (4, true),
                (5, true),
                (4, true),
                (5, true),
                (7, false)
            ]
        );
        entries[4].children = 2;
        assert!(playerloop::validate(&entries).is_err());
        entries[4].children = -1;
        assert!(playerloop::validate(&entries).is_err());
        entries[4].children = 0;
        entries[0].children = 2;
        assert!(playerloop::validate(&entries).is_err());
    }
}

#[cfg(test)]
mod installed;
