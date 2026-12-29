// SPDX-License-Identifier: MPL-2.0
//! ParticleSystem.Trails embeds managed lists in a byref value. The lists
//! belong to the caller. Grow their arrays through IL2CPP, never write CLR
//! references into the guest stack or replace the list wrappers.
use super::*;

pub(in crate::player_il2cpp::engine_calls) struct TrailLayout {
    ty: TypeHandle,
    fields: Vec<(FieldHandle, usize, Option<&'static str>)>,
}
pub(in crate::player_il2cpp::engine_calls) struct Output {
    ptr: u64,
    from: ManagedByRef,
    lists: Vec<(Layout, ObjectRef, TypeHandle)>,
    scalars: Vec<(FieldHandle, usize)>,
}

pub(in crate::player_il2cpp::engine_calls) fn parameter(
    vm: &mut Runtime,
    g: &Il2Cpp,
    m: &mut Machine,
    map: &MetadataMap,
    method: &str,
) -> Option<Shape> {
    let output = match method {
        "GetTrailDataInternal" => true,
        "SetTrails_Injected" => false,
        _ => return None,
    };
    let ty = find(vm, "UnityEngine.ParticleSystem/Trails")?;
    let class = map.class_for_type(vm, g, m, &ty).ok()??;
    let size = *map.value_sizes.get(&class)?;
    let header = g.object_header_size(m).ok()? as usize;
    let raw = g.fields(m, class).ok()?;
    let schema = [
        ("positions", Some("UnityEngine.Vector4")),
        ("frontPositions", Some("System.Int32")),
        ("backPositions", Some("System.Int32")),
        ("positionCounts", Some("System.Int32")),
        ("textureOffsets", Some("System.Single")),
        ("maxTrailCount", None),
        ("maxPositionsPerTrailCount", None),
    ];
    let members = vm.instance_fields(&ty).ok()?;
    let mut fields = Vec::new();
    let mut end = 0;
    for (name, elem) in schema {
        let Some(native) = raw.iter().find(|f| f.flags & 16 == 0 && f.name == name) else {
            if name == "textureOffsets" {
                continue;
            }
            return None;
        };
        let offset = (native.offset as usize).checked_sub(header)?;
        if offset != end {
            return None;
        }
        end += if elem.is_some() { 8 } else { 4 };
        let field = members
            .iter()
            .find(|f| {
                vm.assembly(f.assembly)
                    .and_then(|a| a.field(f.token))
                    .is_ok_and(|d| d.name == name)
            })?
            .clone();
        let field_class = g.class_from_type(m, native.ty).ok()?;
        let expected = if elem.is_some() {
            "System.Collections.Generic.List`1"
        } else {
            "System.Int32"
        };
        if g.class_full_name(m, field_class).ok()? != expected {
            return None;
        }
        fields.push((field, offset, elem));
    }
    if size != end || fields.len() != members.len() {
        return None;
    }
    Some(Shape::TrailRef(Rc::new(TrailLayout { ty, fields }), output))
}

impl TrailLayout {
    pub(in crate::player_il2cpp::engine_calls) fn argument(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
        output: bool,
        after: &mut Vec<After>,
    ) -> Res<Value> {
        if raw == 0 {
            return Err(Stop::Error("missing particle trail data".into()));
        }
        let Value::Struct(mut data) = clr(vm.default_value(&self.ty))? else {
            return Err(Stop::Error("expected Trails record".into()));
        };
        let mut lists = Vec::new();
        let mut scalars = Vec::new();
        for (field, offset, expected) in &self.fields {
            let addr = raw + *offset as u64;
            let value = if let Some(expected) = expected {
                let object = m.r64(addr)?;
                if object == 0 {
                    return Err(Stop::Error(
                        "ParticleSystem.TrailData has not been initialized".into(),
                    ));
                }
                let layout = Layout::load(b, m, object)?;
                let elem = b
                    .metadata
                    .type_for_class(vm, &b.guest, m, layout.element)?
                    .ok_or_else(|| Stop::Error("unknown trail element".into()))?;
                if clr(vm.type_name(&elem))? != *expected {
                    return Err(Stop::Error("particle trail element mismatch".into()));
                }
                let mut ty = vm.builtin("System.Collections.Generic.List`1");
                ty.generic_args = vec![elem.clone()].into();
                let list = clr(vm.new_list(&ty, Vec::new()))?;
                // Disabled modules preserve the in/out contents.
                layout.read_values(b, m, vm, list, &elem)?;
                lists.push((layout, list, elem));
                Value::Object(list)
            } else {
                scalars.push((field.clone(), *offset));
                Value::I32(m.r32(addr)? as i32)
            };
            data.fields.insert(field.clone(), value);
        }
        let boxed = clr(clr(vm.box_value(Value::Struct(data), &self.ty))?.as_object())?;
        let from = ManagedByRef::Boxed(boxed);
        if output {
            after.push(After::Trails(Output {
                ptr: raw,
                from: from.clone(),
                lists,
                scalars,
            }));
        }
        Ok(Value::ByRef(from))
    }
}
impl Output {
    pub(in crate::player_il2cpp::engine_calls) fn publish(
        self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
    ) -> Res<()> {
        let Value::Struct(value) = clr(vm.read_byref(&self.from))? else {
            return Err(Stop::Error("lost Trails record".into()));
        };
        for (layout, list, elem) in self.lists {
            // 2021.3.33f1 Win64 1cc350 writes count and storage directly.
            // It grows to the requested length and leaves _version intact.
            let items = clr(vm.list_values(list))?;
            let count = items.len() as u64;
            let mut array = m.r64(layout.items)?;
            let capacity = if array == 0 {
                0
            } else {
                b.guest.array(m, array)?.1
            };
            if count > capacity {
                array = b.guest.new_array(m, layout.element, count)?;
                let held = b.guest.retain(m, array)?;
                let result = b.guest.set_reference(m, layout.object, layout.items, array);
                b.guest.release(m, held)?;
                result?;
            }
            if count > 0 {
                b.write_array_elements(m, vm, array, &elem, &items, 0)?;
            }
            m.w32(layout.size, count as u32)?;
        }
        for (field, offset) in self.scalars {
            let n = value
                .fields
                .get(&field)
                .ok_or_else(|| Stop::Error("lost trail metadata".into()))?;
            m.w32(self.ptr + offset as u64, clr(n.as_i32())? as u32)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires original Windows IL2CPP Unity 2021.3.33f1"]
fn original_guest_trail_roundtrip() -> Res<()> {
    use crate::{
        managed::{Fields, Value as Field},
        native::bind::material::new_asset,
    };
    let (mut vm, b, coverage) = crate::player_il2cpp::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let ps = find(&vm, "UnityEngine.ParticleSystem").unwrap();
    let object = clr(vm.new_object(&ps))?;
    let _root = clr(vm.root(object))?;
    let fields = Fields(vec![(
        "TrailModule".into(),
        Field::Struct(Fields(vec![("enabled".into(), Field::Bool(true))])),
    )]);
    clr(new_asset(
        &b.engine,
        &mut vm,
        object,
        crate::particles::PARTICLE_SYSTEM,
        "Trail",
        fields,
    ))?;
    let layout_ty = find(&vm, "UnityEngine.ParticleSystem/Trails").unwrap();
    let mut lists = Vec::new();
    let points: [f32; 8] = [1., 2., 3., 0.25, 7., -2., -3., 0.75];
    let (owner, ptr) = {
        let mut m = b.machine.borrow_mut();
        let owner = b.engine_value_to_guest(&mut m, &mut vm, &Value::Object(object))?;
        let class = b.class_for(&mut m, &vm, &layout_ty)?;
        let fields = b.guest.fields(&mut m, class)?;
        let ptr = m.alloc(48)?;
        m.write(ptr, &[0; 48])?;
        for (i, name) in [
            "positions",
            "frontPositions",
            "backPositions",
            "positionCounts",
        ]
        .into_iter()
        .enumerate()
        {
            let field = fields.iter().find(|f| f.name == name).unwrap();
            let cls = b.guest.class_from_type(&mut m, field.ty)?;
            let obj = b.guest.new_object(&mut m, cls)?;
            let held = b.guest.retain(&mut m, obj)?;
            let layout = Layout::load(&b, &mut m, obj)?;
            let n = if i == 0 { 2 } else { 1 };
            let items = b.guest.new_array(&mut m, layout.element, n)?;
            b.guest.set_reference(&mut m, obj, layout.items, items)?;
            m.w32(layout.size, n as u32)?;
            m.w32(layout.version, 27)?;
            let (data, _, _) = b.guest.array(&mut m, items)?;
            if i == 0 {
                for (j, x) in points.iter().enumerate() {
                    m.w32(data + j as u64 * 4, x.to_bits())?;
                }
            } else {
                m.w32(data, [0, 1, 0, 2][i])?;
            }
            m.w64(ptr + 8 * i as u64, obj)?;
            lists.push((layout, held, items));
        }
        m.w32(ptr + 32, 1)?;
        m.w32(ptr + 36, 2)?;
        (owner, ptr)
    };
    let call = |vm: &mut Runtime, method: &str| -> Res<()> {
        let sig =
            format!("UnityEngine.ParticleSystem::{method}(UnityEngine.ParticleSystem/Trails&)");
        assert!(!coverage.unconverted.contains(&sig), "unconverted {sig}");
        let handlers = b.handlers.borrow();
        let h = handlers.get(&sig).expect("particle trail handler");
        {
            let mut m = b.machine.borrow_mut();
            m.set(10, owner);
            m.set(2, ptr);
        }
        let _parked = b.runtime_slot.park(vm).unwrap();
        b.dispatch_bound_call(&sig, &h.shapes, &h.result, &h.handler)?;
        Ok(())
    };
    call(&mut vm, "SetTrails_Injected")?;
    {
        let mut m = b.machine.borrow_mut();
        for (i, (layout, _, items)) in lists.iter().enumerate() {
            m.w32(layout.size, 0)?;
            if i == 0 {
                let smaller = b.guest.new_array(&mut m, layout.element, 1)?;
                b.guest
                    .set_reference(&mut m, layout.object, layout.items, smaller)?;
            } else {
                let (data, _, _) = b.guest.array(&mut m, *items)?;
                m.w32(data, 99)?;
            }
        }
        m.w64(ptr + 32, 0)?;
    }
    call(&mut vm, "GetTrailDataInternal")?;
    let mut m = b.machine.borrow_mut();
    assert_eq!(m.r32(ptr + 32)?, 1);
    assert_eq!(m.r32(ptr + 36)?, 2);
    for (i, (layout, held, items)) in lists.into_iter().enumerate() {
        assert_eq!(m.r64(ptr + i as u64 * 8)?, layout.object);
        assert_eq!(m.r32(layout.version)?, 27);
        assert_eq!(m.r32(layout.size)?, if i == 0 { 2 } else { 1 });
        let backing = m.r64(layout.items)?;
        let (data, n, _) = b.guest.array(&mut m, backing)?;
        if i == 0 {
            assert_eq!(n, 2);
            for (j, x) in points.iter().enumerate() {
                assert_eq!(m.r32(data + j as u64 * 4)?, x.to_bits());
            }
        } else {
            assert_eq!(backing, items);
            assert_eq!(m.r32(data)?, [0, 1, 0, 2][i]);
        }
        b.guest.release(&mut m, held)?;
    }
    m.dealloc(ptr);
    Ok(())
}
