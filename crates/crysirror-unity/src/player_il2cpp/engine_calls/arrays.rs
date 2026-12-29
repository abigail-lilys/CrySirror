// SPDX-License-Identifier: MPL-2.0
//! System.Array arguments have no element type in the icall signature.
//! Resolve the concrete SZARRAY from its guest class, then reuse exactly
//! the same marshaler as a typed array with that element type.
use super::*;

impl GuestBridge {
    pub(super) fn input_array_shape(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        ptr: u64,
    ) -> Res<Shape> {
        let class = self.guest.class_of(m, ptr)?;
        let ty = self.guest.class_type(m, class)?;
        if self.guest.type_kind(m, ty)? & 255 != 0x1d {
            return Err(Stop::Error("expected a one-dimensional vector".into()));
        }
        let elem = self.guest.class_element_class(m, class)?;
        let ty = self
            .metadata
            .type_for_class(vm, &self.guest, m, elem)?
            .ok_or_else(|| Stop::Error("guest array element type is not loaded".into()))?;
        self.array_shape(vm, ty)
    }
    pub(super) fn array_shape(&self, vm: &mut Runtime, ty: TypeHandle) -> Res<Shape> {
        if clr(vm.value_type_handle(&ty))? {
            if let Some(size) = clr(vm.unmanaged_size(&ty))?
                && size != 0
            {
                return Ok(Shape::PlainArray(ty, size));
            }
        } else if clr(vm.type_name(&ty))? == "System.String" {
            return Ok(Shape::StringArray);
        } else if let Some(base) = find(vm, "UnityEngine.Object")
            && clr(vm.type_assignable(&ty, &base))?
        {
            return Ok(Shape::EngineArray(ty));
        }
        Err(Stop::Error(format!(
            "unsupported vector element {}",
            clr(vm.type_name(&ty))?
        )))
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_array_shapes(&self, vm: &mut Runtime) {
        let ty = vm.builtin("System.Int32");
        let values = Value::Object(vm.new_array(ty.clone(), vec![Value::I32(48)]).unwrap());
        let at = vm.runtime_type(&values).unwrap();
        let element = vm.array_element_type(&at).unwrap();
        assert!(matches!(self.array_shape(vm, element).unwrap(), Shape::PlainArray(t, 4) if t==ty));
        let go = find(vm, "UnityEngine.GameObject").unwrap();
        assert!(matches!(
            self.array_shape(vm, go).unwrap(),
            Shape::EngineArray(_)
        ));
        let object = vm.builtin("System.Object");
        assert!(self.array_shape(vm, object).is_err());
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_covariant_array(
        &self,
        vm: &mut Runtime,
        derived: u64,
        base: u64,
    ) -> Res<()> {
        let go = self.metadata.class_to_type[&derived].clone();
        let object = self.metadata.class_to_type[&base].clone();
        let array = clr(vm.new_array(go.clone(), vec![Value::Null]))?;
        let mut m = self.machine.borrow_mut();
        let ptr = self.result(&mut m, vm, &Shape::EngineArray(object.clone()), Some(Value::Object(array)), 0)?;
        // The mock allocator records the class argument, independent of data.
        assert_eq!(m.r64(ptr + 8)?, derived);
        let invalid = clr(vm.new_array(object, vec![Value::Null]))?;
        assert!(self.result(&mut m, vm, &Shape::EngineArray(go), Some(Value::Object(invalid)), 0).is_err());
        Ok(())
    }
}


impl GuestBridge {
    /// GetAllCamerasImpl, GetMeshes, SpriteAtlas and non-allocating physics
    /// queries fill a caller-owned array in place. Publish only replaced
    /// references, preserving a partially filled tail and input-only arrays.
    pub(super) fn publish_engine_elements(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        dst: u64,
        array: &Value,
        before: &[Value],
    ) -> Res<()> {
        let values = clr(vm.array_values(array))?;
        if values == before {
            return Ok(());
        }
        let (data, count, stride) = self.guest.array(m, dst)?;
        if stride != 8 || count != values.len() as u64 || values.len() != before.len() {
            return Err(Stop::Error("changed engine array layout".into()));
        }
        // A caller can supply a derived array for a base parameter. Validate
        // all assignments against the actual guest class before publishing.
        let class = self.guest.class_of(m, dst)?;
        let element = self.guest.class_element_class(m, class)?;
        let mut writes = Vec::new();
        for (i, (old, value)) in before.iter().zip(&values).enumerate() {
            if old == value {
                continue;
            }
            let ptr = if value.is_null() {
                0
            } else {
                let ty = clr(vm.runtime_type(value))?;
                let actual = self.class_for(m, vm, &ty)?;
                if element != actual && !self.guest.class_is_assignable_from(m, element, actual)? {
                    return Err(Stop::Error("incompatible output array element type".into()));
                }
                self.engine_value_to_guest(m, vm, value)?
            };
            writes.push((data + i as u64 * stride, ptr));
        }
        for (slot, ptr) in writes {
            self.guest.set_reference(m, dst, slot, ptr)?;
        }
        Ok(())
    }
}
