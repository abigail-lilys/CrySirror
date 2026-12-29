// SPDX-License-Identifier: MPL-2.0
//! CLR mirrors of guest reference objects, including C# iterator machines.
//! Engine wrappers continue to use their Unity instance IDs.
use super::*;

#[derive(Default)]
pub(super) struct Mirrors {
    objects: HashMap<ObjectRef, (u64, Handle)>,
    pointers: HashMap<u64, ObjectRef>,
    pub(super) restored: HashMap<ObjectRef, Vec<FieldHandle>>,
    collections: u64,
}

impl Mirrors {
    pub(super) fn handle(&self, object: ObjectRef) -> Option<Handle> {
        self.objects.get(&object).map(|pair| pair.1)
    }
}

// il2cpp_type_get_name spells nested types with dots on some players.
// Resolve only actual declaring-class chains and reject ambiguous spellings.
pub(super) fn nested_names(metadata: &MetadataMap) -> HashMap<String, Option<&str>> {
    let mut names = HashMap::new();
    for name in metadata.class_names.values().filter(|s| s.contains('+')) {
        let dotted = name.replace('+', ".");
        if metadata.name_to_class.contains_key(&dotted) {
            continue;
        }
        names
            .entry(dotted)
            .and_modify(|value| *value = None)
            .or_insert(Some(name.as_str()));
    }
    names
}

impl GuestBridge {
    // Keep IL2CPP exception names, inner exceptions and native stack text.
    // A mirror of System.Exception would lose the guest's stack frames.
    pub(in crate::player_il2cpp) fn log_exception(&self) -> Res<Out> {
        let detail = {
            let mut m = self.machine.borrow_mut();
            let exception = m.arg(0)?;
            if exception == 0 {
                return Err(Stop::Error("LogException: null exception".into()));
            }
            if self.trace_calls {
                eprintln!("unity guest exception {exception:#x} {}", m.backtrace());
            }
            self.guest.exception_text(&mut m, exception)?
        };
        clr(crate::native::bind::runtime::record_exception(&self.engine, &detail))?;
        Ok(Out::Ret(0))
    }

    pub(super) fn remember_managed(&self, m: &mut Machine, object: ObjectRef, ptr: u64) -> Res<()> {
        if ptr == 0 {
            return Err(Stop::Error("IL2CPP allocation returned null".into()));
        }
        let handle = self.guest.retain(m, ptr)?;
        let mut state = self.managed.borrow_mut();
        state.objects.insert(object, (ptr, handle));
        state.pointers.insert(ptr, object);
        Ok(())
    }

    pub(super) fn managed_reference(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
    ) -> Res<Value> {
        if raw == 0 {
            return Ok(Value::Null);
        }
        if let Some(o) = self.managed.borrow().pointers.get(&raw).copied()
            && vm.heap.is_live(o)
        {
            return Ok(Value::Object(o));
        }
        let class = self.guest.class_of(m, raw)?;
        let ty = self
            .metadata
            .type_for_class(vm, &self.guest, m, class)?
            .ok_or_else(|| Stop::Error(format!("unmapped guest object class {class:#x}")))?;
        if let Some(object_ty) = find(vm, "UnityEngine.Object")
            && clr(vm.type_assignable(&ty, &object_ty))?
        {
            return self.engine_object(m, vm, raw, &ty, &mut Vec::new());
        }
        let object = clr(vm.new_object(&ty))?;
        self.remember_managed(m, object, raw)?;
        Ok(Value::Object(object))
    }

    /// SendMessage and named coroutines take object, but the receiver may
    /// take a value type. Read the original box, including guest references
    /// inside user structs. A CLR mirror only tracks identity, not these fields.
    pub(super) fn forwarded_payload(
        &self, m: &mut Machine, vm: &mut Runtime, value: &Value, expected: &TypeHandle,
    ) -> Res<Option<Vec<u8>>> {
        let Value::Object(object) = value else { return Ok(None) };
        let Some(handle) = self.managed.borrow().handle(*object) else { return Ok(None) };
        let raw = self.guest.target(m, handle)?;
        let class = self.guest.class_of(m, raw)?;
        if self.metadata.type_for_class(vm, &self.guest, m, class)?.as_ref() != Some(expected)
            || !self.guest.class_is_valuetype(m, class)?
        {
            return Err(Stop::Error(format!(
                "boxed message argument does not match {}", clr(vm.type_name(expected))?
            )));
        }
        let (size, _) = self.guest.class_value_size(m, class)?;
        if size == 0 || size > 1 << 20 {
            return Err(Stop::Error(format!("invalid boxed message size {size}")));
        }
        let data = self.guest.unbox(m, raw)?;
        Ok(Some(m.read(data, size as usize)?.to_vec()))
    }

    #[cfg(test)]
    pub(in crate::player_il2cpp) fn verify_boxed_return(
        &self, vm: &mut Runtime, class: u64, owner: u64,
    ) {
        let ty = &self.metadata.class_to_type[&class];
        assert_eq!(vm.unmanaged_size(ty).unwrap(), None);
        let mut m = self.machine.borrow_mut();
        let raw = self.guest.new_object(&mut m, class).unwrap();
        m.w64(raw + 16, owner).unwrap();
        let value = self.unbox_guest_return(&mut m, vm, raw, ty).unwrap();
        let object = value.as_object().unwrap();
        assert!(self.managed.borrow().handle(object).is_some());
        assert_eq!(self.clr_object_to_guest(&mut m, vm, &value).unwrap(), raw);
        assert_eq!(
            self.forwarded_payload(&mut m, vm, &value, ty).unwrap(),
            Some(owner.to_le_bytes().to_vec())
        );
        drop(m);
        vm.heap.collect(&[]).unwrap();
        self.retire_managed(vm).unwrap();
        assert!(self.managed.borrow().handle(object).is_none());
    }

    #[cfg(test)]
    pub(in crate::player_il2cpp) fn verify_message_argument(&self, vm: &mut Runtime, class: u64) {
        let mut m = self.machine.borrow_mut();
        let raw = self.guest.new_object(&mut m, class).unwrap();
        let ty = &self.metadata.class_to_type[&class];
        let payload: Vec<_> = [1.5_f32, -3.0, -0.0].into_iter().flat_map(f32::to_le_bytes).collect();
        m.write(raw + 16, &payload).unwrap();
        let value = self.managed_reference(&mut m, vm, raw).unwrap();
        assert_eq!(self.clr_object_to_guest(&mut m, vm, &value).unwrap(), raw);
        assert_eq!(self.forwarded_payload(&mut m, vm, &value, ty).unwrap(), Some(payload));
        let wrong = vm.builtin("System.Int32");
        assert!(self.forwarded_payload(&mut m, vm, &value, &wrong).is_err());
        assert_eq!(self.forwarded_payload(&mut m, vm, &Value::I32(7), &wrong).unwrap(), None);
        drop(m);
        vm.heap.collect(&[]).unwrap();
        self.retire_managed(vm).unwrap();
    }

    pub(in crate::player_il2cpp) fn retire_managed(&self, vm: &Runtime) -> Res<()> {
        self.retire_world_objects()?;
        let collections = vm.heap.stats().collections;
        let mut state = self.managed.borrow_mut();
        if state.collections == collections {
            return Ok(());
        }
        state.restored.retain(|&o, _| vm.heap.is_live(o));
        let dead: Vec<_> = state
            .objects
            .keys()
            .copied()
            .filter(|&key| !vm.heap.is_live(key))
            .collect();
        let mut m = self.machine.borrow_mut();
        for o in dead {
            let (ptr, handle) = state.objects[&o];
            self.guest.release(&mut m, handle)?;
            state.objects.remove(&o);
            if state.pointers.get(&ptr) == Some(&o) {
                state.pointers.remove(&ptr);
            }
        }
        state.collections = collections;
        Ok(())
    }

    pub(in crate::player_il2cpp) fn retire_world_objects(&self) -> Res<()> {
        let ids = {
            let mut world = clr(self.engine.world())?;
            let Some(queue) = world.retired_guest_objects.as_mut() else { return Ok(()) };
            if queue.is_empty() { return Ok(()); }
            std::mem::take(queue)
        };
        let mut m = self.machine.borrow_mut();
        let mut wrappers = self.wrappers.borrow_mut();
        let mut synced = self.synced_scripts.borrow_mut();
        for id in ids {
            synced.remove(&id);
            if let Some(entry) = wrappers.get(&id).copied().filter(|entry| entry.world_owned) {
                self.unlink_object(&mut m, entry)?;
                wrappers.remove(&id);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::player_il2cpp) fn verify_operation_yield(&self, vm: &mut Runtime) {
        let ty = find(vm, "UnityEngine.AsyncOperation").unwrap();
        let owner = vm.new_object(&ty).unwrap();
        vm.set_field(owner, "m_Ptr", Value::NativeInt(73)).unwrap();
        let mut m = self.machine.borrow_mut();
        let object = Value::Object(owner);
        let raw = self.native_ptr_value_to_guest(&mut m, vm, &object, &ty, "m_Ptr", 32).unwrap();
        assert_eq!(m.r64(raw + 32).unwrap(), 73);
        let current = self.managed_reference(&mut m, vm, raw).unwrap();
        assert_eq!(current, object);
        assert_eq!(vm.get_field(current.as_object().unwrap(), "m_Ptr").unwrap(), Value::NativeInt(73));
        assert_eq!(self.clr_object_to_guest(&mut m, vm, &current).unwrap(), raw);
        drop(m);
        vm.heap.collect(&[]).unwrap();
        self.retire_managed(vm).unwrap();
        assert!(!self.managed.borrow().pointers.contains_key(&raw));
    }

    #[cfg(test)]
    pub(in crate::player_il2cpp) fn verify_reference_identity(&self, vm: &mut Runtime, class: u64) {
        let mut m = self.machine.borrow_mut();
        let raw = self.guest.new_object(&mut m, class).unwrap();
        let first = self.managed_reference(&mut m, vm, raw).unwrap();
        m.w64(raw + 32, 42).unwrap();
        let again = self.managed_reference(&mut m, vm, raw).unwrap();
        assert_eq!(first, again);
        let returned = self.clr_object_to_guest(&mut m, vm, &first).unwrap();
        assert_eq!(raw, returned);
        assert_eq!(m.r64(returned + 32).unwrap(), 42);
        let other = self.guest.new_object(&mut m, class).unwrap();
        assert_ne!(first, self.managed_reference(&mut m, vm, other).unwrap());
        let root = vm.root(first.as_object().unwrap()).unwrap();
        drop(m);
        vm.heap.collect(&[]).unwrap();
        self.retire_managed(vm).unwrap();
        assert_eq!(self.managed.borrow().objects.len(), 1);
        drop(root);
        vm.heap.collect(&[]).unwrap();
        self.retire_managed(vm).unwrap();
        assert!(self.managed.borrow().objects.is_empty());
    }
}

#[test]
fn dotted_nested_names_require_an_unambiguous_declaring_type() {
    let mut map = MetadataMap::default();
    map.class_names.insert(1, "Engine.Web+Result".into());
    map.class_names.insert(2, "Engine.Foo+Bar".into());
    map.class_names.insert(3, "Engine+A+B".into());
    map.class_names.insert(4, "Engine.A+B".into());
    map.name_to_class.insert("Engine.Foo.Bar".into(), 5);
    let lookup = nested_names(&map);
    assert_eq!(lookup["Engine.Web.Result"], Some("Engine.Web+Result"));
    assert!(!lookup.contains_key("Engine.Foo.Bar"));
    assert_eq!(lookup["Engine.A.B"], None);
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_restore_without_callback(
        &self,
        vm: &mut Runtime,
        ty: &TypeHandle,
    ) {
        use crate::{
            managed::{Fields, Value as Field},
            native::serial,
        };
        let object = vm.new_object(ty).unwrap();
        let restore = |vm: &mut Runtime, values| {
            serial::restore(
                &self.engine,
                vm,
                object,
                ty,
                &Fields(values),
                serial::Context::Instances,
                0,
            )
            .unwrap();
        };
        restore(
            vm,
            vec![
                ("count".into(), Field::Int(8)),
                ("caption".into(), Field::String("tree".into())),
                (
                    "strings".into(),
                    Field::Array(vec![Field::String("leaf".into())]),
                ),
            ],
        );
        let handle = self.managed.borrow().handle(object).unwrap();
        let raw = {
            let mut m = self.machine.borrow_mut();
            let raw = self.guest.target(&mut m, handle).unwrap();
            assert_eq!(m.r32(raw + 16).unwrap(), 8);
            let caption = m.r64(raw + 24).unwrap();
            assert_eq!(self.guest.string(&mut m, caption).unwrap(), "tree");
            let list = m.r64(raw + 32).unwrap();
            assert_ne!(list, 0);
            assert_eq!(m.r32(list + 24).unwrap(), 1);
            let items = m.r64(list + 16).unwrap();
            let first = m.r64(items + 32).unwrap();
            assert_eq!(self.guest.string(&mut m, first).unwrap(), "leaf");
            raw
        };
        // A private field with stripped attributes must survive Instantiate.
        // The list itself must be independent, even on objects without Awake.
        let copy = vm.new_object(ty).unwrap();
        crate::native::loader::copy_fields(
            &self.engine, vm, object, copy, ty, &Default::default(), 0,
        ).unwrap();
        let copied = self.managed.borrow().handle(copy).unwrap();
        {
            let mut m = self.machine.borrow_mut();
            let cloned = self.guest.target(&mut m, copied).unwrap();
            assert_ne!(cloned, raw);
            assert_eq!(m.r32(cloned + 16).unwrap(), 8);
            let caption = m.r64(cloned + 24).unwrap();
            assert_eq!(self.guest.string(&mut m, caption).unwrap(), "tree");
            let list = m.r64(cloned + 32).unwrap();
            assert_ne!(list, m.r64(raw + 32).unwrap());
            assert_eq!(m.r32(list + 24).unwrap(), 1);
        }
        // A second restore must still publish zero, without re-entering the
        // player to enumerate every field on Derived and its closed base.
        let enumerations = |m: &Machine| {
            let index = m.names.iter().position(|s| s == "il2cpp_class_get_fields").unwrap();
            m.calls[index]
        };
        let before = enumerations(&self.machine.borrow());
        assert!(before > 0);
        restore(vm, vec![("count".into(), Field::Int(0))]);
        let mut m = self.machine.borrow_mut();
        assert_eq!(enumerations(&m), before);
        assert_eq!(m.r32(raw + 16).unwrap(), 0);
        assert_ne!(m.r64(raw + 24).unwrap(), 0);
    }
}

#[test]
#[ignore = "requires a Win64 IL2CPP player with the camera render-request entry point"]
fn original_guest_camera_request_identity() -> Res<()> {
    let (mut vm, bridge, coverage) = crate::player_il2cpp::installed::boot()?;
    let signature = "UnityEngine.Camera::SubmitRenderRequestsInternal(System.Object)";
    assert!(!coverage.unconverted.iter().any(|s| s == signature));
    let handlers = bridge.handlers.borrow();
    let call = handlers.get(signature).expect("guest camera request");
    assert!(matches!(call.shapes.as_slice(), [_, Shape::ManagedReference]));
    let g = &bridge.guest;
    let mut m = bridge.machine.borrow_mut();
    let manager = g.class(&mut m, "UnityEngine.Rendering", "RenderPipelineManager")?
        .expect("pipeline manager");
    let method = g.method_in_hierarchy(&mut m, manager, "DoRenderLoop_Internal", 3)?;
    assert!(method.is_some(), "manager with request parameter");
    // The callback receives the original object. Any script-private state
    // remains in guest memory, even when CLR metadata has no matching fields.
    let class = g.class(&mut m, "UnityEngine", "AnimationEvent")?.expect("payload class");
    let offset = g.field_offset(&mut m, class, "m_IntParameter")?;
    let raw = g.new_object(&mut m, class)?;
    m.w32(raw + offset, 41)?;
    let mirror = bridge.managed_reference(&mut m, &mut vm, raw)?;
    m.w32(raw + offset, 42)?;
    let result = bridge.clr_object_to_guest(&mut m, &mut vm, &mirror)?;
    assert_eq!(result, raw);
    assert_eq!(m.r32(result + offset)?, 42);
    Ok(())
}
