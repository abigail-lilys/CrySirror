// SPDX-License-Identifier: MPL-2.0
//! Reference-class payloads consumed by managed Unity wrappers. These are
//! neither UnityEngine.Objects nor blittable structs. Use the reflected
//! reference offsets and the guest's write barrier, including in arrays.
use super::*;

pub(super) struct Layout {
    class: u64,
    ty: TypeHandle,
    fields: Vec<(FieldHandle, TypeHandle, u64, Option<usize>)>,
}

impl Layout {
    pub(super) fn shape(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        map: &MetadataMap,
        name: &str,
    ) -> Option<Shape> {
        let class_name = name.strip_suffix("[]").unwrap_or(name);
        let prototype_fields;
        let prototype_names;
        let names: &[&str] = match class_name {
            "UnityEngine.DetailPrototype" | "UnityEngine.TreePrototype" if name.ends_with("[]") => {
                // Prototype fields vary across releases. Transfer all serialized
                // parameters, including prefab and texture references.
                let ty = find(vm, class_name)?;
                prototype_fields = vm.instance_fields(&ty).ok()?.into_iter()
                    .map(|f| Some(vm.assembly(f.assembly).ok()?.field(f.token).ok()?.name.clone()))
                    .collect::<Option<Vec<_>>>()?;
                prototype_names = prototype_fields.iter().map(String::as_str).collect::<Vec<_>>();
                if !prototype_names.contains(&"m_Prefab") && !prototype_names.contains(&"m_Prototype") {
                    return None;
                }
                &prototype_names
            }
            // Retain object identity across camera/light attachment calls.
            // The scalar zero-pointer constructor still needs NativePtr adoption.
            "UnityEngine.Rendering.CommandBuffer" if name.ends_with("[]") => &["m_Ptr"],
            "UnityEngine.LightmapData" => &["m_Light", "m_Dir", "m_ShadowMask"],
            "UnityEngine.GUIContent" => &["m_Text", "m_Image", "m_Tooltip"],
            "UnityEngine.AnimationEvent" => &[
                "m_Time",
                "m_FunctionName",
                "m_StringParameter",
                "m_ObjectReferenceParameter",
                "m_FloatParameter",
                "m_IntParameter",
                "m_MessageOptions",
            ],
            "UnityEngine.AnimatorControllerParameter" => &[
                "m_Name",
                "m_Type",
                "m_DefaultFloat",
                "m_DefaultInt",
                "m_DefaultBool",
            ],
            _ => return None,
        };
        let ty = find(vm, class_name)?;
        let class = map.class_for_type(vm, g, m, &ty).ok()??;
        let this = Self::inspect(vm, g, m, class, ty, names)?;
        Some(Shape::ClassRecord(Rc::new(this), class_name != name))
    }

    fn inspect(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        class: u64,
        ty: TypeHandle,
        names: &[&str],
    ) -> Option<Self> {
        if g.class_is_valuetype(m, class).ok()? {
            return None;
        }
        let size = u64::from(g.class_instance_size(m, class).ok()?);
        let header = g.object_header_size(m).ok()?;
        let raw = g.fields(m, class).ok()?;
        let mut fields = Vec::new();
        for field in vm.instance_fields(&ty).ok()? {
            let name = &vm
                .assembly(field.assembly)
                .ok()?
                .field(field.token)
                .ok()?
                .name;
            if !names.contains(&name.as_str()) {
                continue;
            }
            let native = raw.iter().find(|f| f.flags & 16 == 0 && f.name == *name)?;
            let offset = u64::from(native.offset);
            let ft = vm.field_type(&field).ok()?;
            let width = if vm.value_type_handle(&ft).ok()? {
                Some(vm.unmanaged_size(&ft).ok()??)
            } else {
                if ft != vm.builtin("System.String")
                    && !vm
                        .type_assignable(&ft, &find(vm, "UnityEngine.Object")?)
                        .ok()?
                {
                    return None;
                }
                None
            };
            if offset < header || offset.checked_add(width.unwrap_or(8) as u64)? > size {
                return None;
            }
            fields.push((field, ft, offset, width));
        }
        (fields.len() == names.len()).then_some(Self { class, ty, fields })
    }

    fn one(&self, b: &GuestBridge, m: &mut Machine, vm: &mut Runtime, raw: u64) -> Res<Value> {
        if raw == 0 {
            return Ok(Value::Null);
        }
        let actual = b.guest.class_of(m, raw)?;
        if actual != self.class && !b.guest.class_is_assignable_from(m, self.class, actual)? {
            return Err(Stop::Error("incompatible Unity managed payload".into()));
        }
        let obj = b.managed_reference(m, vm, raw)?;
        let object = clr(obj.as_object())?;
        // A cached GUIContent instance may have been mutated since the last draw.
        for (f, ft, off, width) in &self.fields {
            let val = if let Some(n) = width {
                clr(vm.native_value_from_image(ft, &m.read(raw + off, *n)?))?
            } else {
                let r = m.r64(raw + off)?;
                b.guest_object_to_clr(m, vm, r, ft)?
            };
            clr(vm.write_byref(
                &ManagedByRef::Field {
                    object,
                    field: f.clone().into(),
                },
                val,
            ))?;
        }
        Ok(obj)
    }

    pub(super) fn read(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
        array: bool,
    ) -> Res<Value> {
        if !array || raw == 0 {
            return self.one(b, m, vm, raw);
        }
        let class = b.guest.class_of(m, raw)?;
        let element = b.guest.class_element_class(m, class)?;
        if element != self.class {
            return Err(Stop::Error("unexpected payload array type".into()));
        }
        let (data, len, stride) = b.guest.array(m, raw)?;
        if stride != 8 {
            return Err(Stop::Error("wrong managed pointer stride".into()));
        }
        let mut values = Vec::new();
        for i in 0..len {
            let p = m.r64(data + 8 * i)?;
            values.push(self.one(b, m, vm, p)?);
        }
        Ok(Value::Object(clr(vm.new_array(self.ty.clone(), values))?))
    }

    fn put(&self, b: &GuestBridge, m: &mut Machine, vm: &mut Runtime, v: &Value) -> Res<u64> {
        if v.is_null() {
            return Ok(0);
        }
        if clr(vm.runtime_type(v))? != self.ty {
            return Err(Stop::Error("unexpected payload type".into()));
        }
        let object = clr(v.as_object())?;
        let raw = b.clr_object_to_guest(m, vm, v)?;
        for (f, ft, off, width) in &self.fields {
            let val = clr(vm.read_byref(&ManagedByRef::Field {
                object,
                field: f.clone().into(),
            }))?;
            if let Some(n) = width {
                let bytes = clr(vm.native_value_image(ft, &val))?;
                if bytes.len() != *n {
                    return Err(Stop::Error("wrong managed field width".into()));
                }
                m.write(raw + off, &bytes)?;
            } else {
                let r = b.clr_object_to_guest(m, vm, &val)?;
                b.guest.set_reference(m, raw, raw + off, r)?;
            }
        }
        Ok(raw)
    }

    pub(super) fn publish(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        v: &Value,
        array: bool,
    ) -> Res<u64> {
        if !array {
            return self.put(b, m, vm, v);
        }
        let values = clr(vm.array_values(v))?;
        let raw = b.guest.new_array(m, self.class, values.len() as u64)?;
        let held = b.guest.retain(m, raw)?;
        let result = (|| {
            let (data, len, stride) = b.guest.array(m, raw)?;
            if len != values.len() as u64 || stride != 8 {
                return Err(Stop::Error("invalid payload vector".into()));
            }
            for (i, item) in values.iter().enumerate() {
                let p = self.put(b, m, vm, item)?;
                b.guest.set_reference(m, raw, data + 8 * i as u64, p)?;
            }
            Ok(raw)
        })();
        b.guest.release(m, held)?;
        result
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_class_fields(
        &self,
        vm: &mut Runtime,
        ty: &TypeHandle,
    ) -> Res<()> {
        let mut m = self.machine.borrow_mut();
        let class = self.class_for(&mut m, vm, ty)?;
        let export = m.provide("il2cpp_class_instance_size", Arc::new(|_| Ok(Out::Ret(64))));
        m.exports
            .insert("il2cpp_class_instance_size".into(), export);
        let layout = Layout::inspect(
            vm,
            &self.guest,
            &mut m,
            class,
            ty.clone(),
            &["count", "caption"],
        )
        .unwrap();
        assert!(Layout::inspect(vm, &self.guest, &mut m, class, ty.clone(), &["absent"]).is_none());
        let raw = self.guest.new_object(&mut m, class)?;
        m.w32(raw + 16, 25)?;
        let s = self.guest.new_string(&mut m, "最初")?;
        m.w64(raw + 24, s)?;
        let v = layout.one(self, &mut m, vm, raw)?;
        let o = clr(v.as_object())?;
        assert_eq!(clr(vm.get_field(o, "count"))?, Value::I32(25));
        let text = clr(vm.get_field(o, "caption"))?;
        assert_eq!(
            String::from_utf16_lossy(&clr(vm.string_value(&text))?),
            "最初"
        );
        m.w32(raw + 16, 36)?;
        m.w64(raw + 24, 0)?;
        assert_eq!(layout.one(self, &mut m, vm, raw)?, v);
        assert!(clr(vm.get_field(o, "caption"))?.is_null());
        assert_eq!(clr(vm.get_field(o, "count"))?, Value::I32(36));
        let updated = clr(vm.string("二回目"))?;
        clr(vm.set_field(o, "caption", Value::Object(updated)))?;
        clr(vm.set_field(o, "count", Value::I32(-47)))?;
        assert_eq!(layout.put(self, &mut m, vm, &v)?, raw);
        assert_eq!(m.r32(raw + 16)? as i32, -47);
        let s = m.r64(raw + 24)?;
        assert_eq!(self.guest.string(&mut m, s)?, "二回目");
        Ok(())
    }
}
