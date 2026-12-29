// SPDX-License-Identifier: MPL-2.0
//! PhysicsCore2D access gates are separate from the mutex protecting Rust
//! storage. An access can span several storage borrows and managed callbacks.
//! The manager switch affects new acquisitions only, never an in-flight drop.
use super::*;
use crysirror_dotnet::clr::metadata::TypeSig;
use std::{
    cell::RefCell,
    sync::{Arc, RwLock},
};

pub(super) type Gate = Arc<RwLock<()>>;

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    // Linux 6000.7 manager +0x894 initialized at 0x14b60b7.
    api.bind(
        vm,
        e,
        "PhysicsGlobal_GetSafetyLocksEnabled",
        0,
        |e, _, _| Ok(boolean(store(e)?.dynamics.safety_enabled)),
    );
    api.bind(vm, e, "PhysicsGlobal_SetSafetyLocksEnabled", 1, |e, _, a| {
        let enabled = bool_arg(&a[0])?;
        store(e)?.dynamics.safety_enabled = enabled;
        if !enabled {
            e.warn("PhysicsCore2D safety locks disabled. Concurrent access must be synchronized by the caller.");
        }
        Ok(None)
    });
}

#[derive(Clone, Copy)]
enum Target {
    World,
    Member,
    Batch,
}

pub(super) struct Access {
    target: Target,
    write: bool,
}
impl Access {
    pub(super) fn for_call(
        vm: &Runtime,
        module: usize,
        method: &str,
        first: Option<&TypeSig>,
    ) -> Option<Self> {
        let (family, op) = method.split_once('_')?;
        if op.starts_with("Simulate") || op == "GetDefaultWorld_Injected" {
            // Simulate spans and automatic steps enter one world at a time.
            return None;
        }
        let TypeSig::ByRef(inner) = first? else {
            return None;
        };
        let TypeSig::ValueType(token) = **inner else {
            return None;
        };
        let ty = vm.assembly(module).ok()?.type_name(token).ok()?;
        let target = match ty.rsplit('.').next()? {
            "PhysicsWorld" => Target::World,
            "PhysicsBody"
            | "PhysicsShape"
            | "PhysicsChain"
            | "PhysicsJoint"
            | "PhysicsDistanceJoint"
            | "PhysicsFixedJoint"
            | "PhysicsHingeJoint"
            | "PhysicsRelativeJoint"
            | "PhysicsSliderJoint"
            | "PhysicsWheelJoint" => Target::Member,
            "ManagedSpanWrapper"
                if matches!(
                    family,
                    "PhysicsBody"
                        | "PhysicsJoint"
                        | "PhysicsShape"
                        | "PhysicsChain"
                        | "PhysicsWorld"
                ) =>
            {
                Target::Batch
            }
            _ => return None,
        };
        let write = ![
            "Get",
            "Is",
            "Read",
            "Calculate",
            "ClosestPoint",
            "Cast",
            "Overlap",
            "TestOverlap",
        ]
        .iter()
        .any(|prefix| op.starts_with(prefix));
        Some(Self { target, write })
    }

    pub(super) fn call<T>(
        &self,
        e: &Engine,
        vm: &mut Runtime,
        arg: &Value,
        f: impl FnOnce(&mut Runtime) -> R<T>,
    ) -> R<T> {
        // PhysicsJoint_GetWorld at 0x162c348 extracts bits 32..47. The
        // effective lock belongs to the live world, not the member slot.
        let gates = {
            let g = store(e)?;
            let s = &g.dynamics;
            if !s.safety_enabled {
                Gates::None
            } else {
                match self.target {
                    Target::World => s.gate(world_id(vm, arg)?),
                    Target::Member => s.member_gate(body_id(vm, arg)?),
                    // A span can mix world IDs. Use ordered acquisition even
                    // if a batch is empty, invalid or has duplicate handles.
                    Target::Batch => {
                        Gates::Many(s.worlds.values().map(|w| w.gate.clone()).collect())
                    }
                }
            }
        };
        gates.run(self.write, || {
            #[cfg(test)]
            if matches!(self.target, Target::Member) {
                MEMBER_SCOPES.with(|v| {
                    let flag = HELD.with(|h| match h.borrow().last() {
                        None => 1,
                        Some((_, false)) => 2,
                        Some((_, true)) => 4,
                    });
                    v.set(v.get() | flag);
                });
            }
            f(vm)
        })
    }
}

impl State {
    fn gate(&self, id: u32) -> Gates {
        if self.safety_enabled
            && let Some(w) = self.worlds.get(&id)
        {
            return Gates::One(w.gate.clone());
        }
        Gates::None
    }
    fn member_gate(&self, id: u64) -> Gates {
        let slot = ((id >> 32) & 0xffff) as u32 + 1;
        if let Some((&world, _)) = self.worlds.iter().find(|(k, _)| **k & 0xffff == slot) {
            return self.gate(world);
        }
        Gates::None
    }
}

pub(super) fn simulate<T>(e: &Engine, id: u32, f: impl FnOnce() -> R<T>) -> R<T> {
    let gates = store(e)?.dynamics.gate(id);
    gates.run(true, f)
}

enum Gates {
    None,
    One(Gate),
    Many(Vec<Gate>),
}

thread_local! {
    // A contact callback may query its own simulation world. Player
    // 0x162c3c7 compares the thread-local active world before waiting.
    #[cfg(test)]
    pub(super) static MEMBER_SCOPES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static HELD: RefCell<Vec<(usize,bool)>> = const { RefCell::new(Vec::new()) };
}

struct Scope(usize);
impl Drop for Scope {
    fn drop(&mut self) {
        HELD.with(|held| held.borrow_mut().truncate(self.0));
    }
}

impl Gates {
    fn run<T>(&self, write: bool, f: impl FnOnce() -> R<T>) -> R<T> {
        let gates = match self {
            Self::None => return f(),
            Self::One(g) => std::slice::from_ref(g),
            Self::Many(gs) => gs.as_slice(),
        };
        // The common one-world path keeps its guard on the stack.
        if let [gate] = gates {
            let key = Arc::as_ptr(gate) as usize;
            if HELD.with(|h| h.borrow().is_empty()) {
                let _scope = Scope(0);
                let poison = |_| host("physics world access lock poisoned");
                if write {
                    let _writer = gate.write().map_err(poison)?;
                    HELD.with(|h| h.borrow_mut().push((key, true)));
                    return f();
                }
                let _reader = gate
                    .read()
                    .map_err(|_| host("physics world access lock poisoned"))?;
                HELD.with(|h| h.borrow_mut().push((key, false)));
                return f();
            }
        }
        let mut readers = Vec::new();
        let mut writers = Vec::new();
        let scope = Scope(HELD.with(|h| h.borrow().len()));
        for gate in gates {
            let key = Arc::as_ptr(gate) as usize;
            if let Some((_, exclusive)) =
                HELD.with(|h| h.borrow().iter().find(|(k, _)| *k == key).copied())
            {
                if write && !exclusive {
                    return Err(host("cannot upgrade a physics read lock"));
                }
                continue;
            }
            // Never wait in an inverted order across two callback threads.
            let busy = || host("conflicting nested physics world access");
            let poison = || host("physics world access lock poisoned");
            if write {
                writers.push(if scope.0 != 0 {
                    gate.try_write().map_err(|_| busy())?
                } else {
                    gate.write().map_err(|_| poison())?
                });
            } else {
                readers.push(if scope.0 != 0 {
                    gate.try_read().map_err(|_| busy())?
                } else {
                    gate.read().map_err(|_| poison())?
                });
            }
            HELD.with(|h| h.borrow_mut().push((key, write)));
        }
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_scopes_follow_world_generation_and_switch() -> R<()> {
        let mut state = State::default();
        let id = state.create_world(World::default())?;
        let handle = (1u64 << 48) | (1 << 32) | 27;
        let gate = state.worlds[&id].gate.clone();
        let other = state.worlds[&DEFAULT_WORLD].gate.clone();
        state.member_gate(handle).run(false, || {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    assert!(gate.try_read().is_ok());
                    assert!(gate.try_write().is_err());
                    assert!(other.try_write().is_ok());
                });
            });
            Ok(())
        })?;
        let result: R<()> = state.gate(id).run(true, || {
            std::thread::scope(|scope| {
                scope.spawn(|| assert!(gate.try_read().is_err()));
            });
            // Same-world callback and an exception unwinding the native call.
            state.member_gate(handle).run(false, || Ok(()))?;
            state.safety_enabled = false;
            assert!(gate.try_write().is_err());
            Err(host("test callback error"))
        });
        assert!(result.is_err());
        state.member_gate(handle).run(true, || {
            assert!(gate.try_write().is_ok());
            Ok(())
        })?;
        state.safety_enabled = true;
        assert!(state.destroy_world(id, 0));
        let next = state.create_world(World::default())?;
        assert_ne!(id, next);
        state.member_gate(handle).run(true, || {
            assert!(state.worlds[&next].gate.try_read().is_err());
            assert!(gate.try_write().is_ok());
            Ok(())
        })
    }

    #[test]
    fn batch_nested_access_unwinds_without_leaking_locks() -> R<()> {
        let a = Gate::default();
        let b = Gate::default();
        let batch = Gates::Many(vec![a.clone(), b.clone()]);
        batch.run(false, || {
            assert!(Gates::One(a.clone()).run(true, || Ok(())).is_err());
            assert!(b.try_write().is_err());
            Ok(())
        })?;
        batch.run(true, || {
            assert!(a.try_read().is_err() && b.try_read().is_err());
            Gates::One(b.clone()).run(false, || Ok(()))
        })?;
        assert!(a.try_write().is_ok() && b.try_write().is_ok());
        Ok(())
    }
}
