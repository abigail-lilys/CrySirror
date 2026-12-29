// SPDX-License-Identifier: MPL-2.0
//! Keywords, LOD levels, UI text settings and particle ranges contain managed
//! fields. Reference offsets are not implied by C# declaration order.
//! Read each field using its unboxed IL2CPP offset, and publish returned
//! array names through the guest GC's write barrier.
use super::*;

#[derive(Clone)]
enum Slot {
    Plain(TypeHandle, usize),
    Reference(TypeHandle),
    Managed(u64),
    EngineArray(TypeHandle, u64),
    ValueArray(TypeHandle, u64, usize),
    Embedded(Box<Record>),
    RecordArray(Box<Record>, u64),
    Wrapper(TypeHandle, String, u64),
}

#[derive(Clone)]
pub(super) struct Record {
    ty: TypeHandle,
    size: usize,
    fields: Vec<(FieldHandle, usize, Slot)>,
}

impl Record {
    pub(super) fn layout(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        map: &MetadataMap,
        ty: &TypeHandle,
    ) -> Option<Self> {
        let name = vm.type_name(ty).ok()?;
        if !matches!(
            name.as_str(),
            "UnityEngine.Rendering.LocalKeyword"
                | "UnityEngine.Rendering.GlobalKeyword"
                | "UnityEngine.LOD"
                | "UnityEngine.TextCore.LowLevel.FontReference"
        ) {
            return None;
        }
        Self::inspect(vm, g, m, map, ty)
    }

    pub(super) fn parameter(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        map: &MetadataMap,
        owner: &str,
        method: &str,
        name: &str,
    ) -> Option<Shape> {
        let raw = name.strip_suffix('&')?;
        let out = match (owner, method, raw) {
            // DisplayModule's out parameters contain a Mesh (occlusionMesh)
            // or RenderTexture (srcTex). Their old bytes are not input, even
            // when the provider fails and no record is published.
            (
                "UnityEngine.XR.XRDisplaySubsystem/XRRenderPass",
                "GetRenderParameter_Injected",
                "UnityEngine.XR.XRDisplaySubsystem/XRRenderParameter",
            )
            | (
                "UnityEngine.XR.XRDisplaySubsystem/XRMirrorViewBlitDesc",
                "GetBlitParameter_Injected",
                "UnityEngine.XR.XRDisplaySubsystem/XRBlitParams",
            ) => true,
            (
                "UnityEngine.Avatar",
                "get_humanDescription_Injected",
                "UnityEngine.HumanDescription",
            ) => true,
            (
                "UnityEngine.AI.NavMesh",
                "CalculateTriangulation_Injected",
                "UnityEngine.AI.NavMeshTriangulation",
            )
            | (
                "UnityEngine.TextCore.LowLevel.FontEngine",
                "GetFaceInfo_Internal",
                "UnityEngine.TextCore.FaceInfo",
            )
            | (
                "UnityEngine.TextCore.LowLevel.FontEngine",
                "TryGetSystemFontReference_Internal",
                "UnityEngine.TextCore.LowLevel.FontReference",
            ) => true,
            (
                "UnityEngine.Screen",
                "GetMainWindowDisplayInfo_Injected",
                "UnityEngine.DisplayInfo",
            ) => true,
            (
                "UnityEngine.Screen",
                "MoveMainWindowImpl_Injected",
                "UnityEngine.DisplayInfo",
            )
            | (
                "UnityEngine.Graphics",
                "Internal_DrawTexture",
                "UnityEngine.Internal_DrawTextureArguments",
            )
            | (
                "UnityEngine.UIElements.TextNative",
                _,
                "UnityEngine.UIElements.TextNativeSettings",
            ) => false,
            (
                "UnityEngine.ParticleSystem/MainModule"
                | "UnityEngine.ParticleSystem/EmissionModule",
                op,
                "UnityEngine.ParticleSystem/MinMaxCurve"
                | "UnityEngine.ParticleSystem/MinMaxGradient",
            ) if op.starts_with("set_") => false,
            // These getters write the entire managed curve. Never interpret
            // the incoming output bytes as references to live guest objects.
            (
                "UnityEngine.ParticleSystem/MainModule",
                "get_startSize_Injected",
                "UnityEngine.ParticleSystem/MinMaxCurve",
            )
            | (
                "UnityEngine.ParticleSystem/TextureSheetAnimationModule",
                "get_frameOverTime_Injected",
                "UnityEngine.ParticleSystem/MinMaxCurve",
            )
            | (
                "UnityEngine.ParticleSystem/VelocityOverLifetimeModule",
                "get_x_Injected" | "get_y_Injected" | "get_z_Injected",
                "UnityEngine.ParticleSystem/MinMaxCurve",
            )
            | (
                "UnityEngine.ParticleSystem/MainModule",
                "get_startColor_Injected",
                "UnityEngine.ParticleSystem/MinMaxGradient",
            ) => true,
            _ => return None,
        };
        let ty = find(vm, raw)?;
        let layout = Rc::new(Self::inspect(vm, g, m, map, &ty)?);
        Some(if out {
            Shape::RecordOut(layout)
        } else {
            Shape::RecordRef(layout)
        })
    }

    pub(super) fn inspect(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        map: &MetadataMap,
        ty: &TypeHandle,
    ) -> Option<Self> {
        Self::nested(vm, g, m, map, ty, &mut Vec::new())
    }

    // Arrays of value records such as HumanBone and SkeletonBone have
    // managed strings. Validate nested layouts against guest metadata too.
    fn nested(
        vm: &mut Runtime,
        g: &Il2Cpp,
        m: &mut Machine,
        map: &MetadataMap,
        ty: &TypeHandle,
        parents: &mut Vec<u64>,
    ) -> Option<Self> {
        let class = map.class_for_type(vm, g, m, ty).ok()??;
        if parents.contains(&class) || parents.len() >= 8 {
            return None;
        }
        parents.push(class);
        let size = *map.value_sizes.get(&class)?;
        let header = g.object_header_size(m).ok()? as usize;
        let raw = g.fields(m, class).ok()?;
        let mut fields = Vec::new();
        let mut occupied = Vec::new();
        let mut has_refs = false;
        for field in vm.instance_fields(ty).ok()? {
            let field_ty = vm.field_type(&field).ok()?;
            let name = &vm
                .assembly(field.assembly)
                .ok()?
                .field(field.token)
                .ok()?
                .name;
            let native = raw.iter().find(|f| f.flags & 16 == 0 && &f.name == name)?;
            let offset = (native.offset as usize).checked_sub(header)?;
            let value = if !vm.value_type_handle(&field_ty).ok()? {
                has_refs = true;
                if let Some(element) = vm.array_element_type(&field_ty) {
                    let class = map.class_for_type(vm, g, m, &element).ok()??;
                    if vm.value_type_handle(&element).ok()? {
                        if let Some(size) = vm.unmanaged_size(&element).ok()? {
                            if size == 0 || g.class_value_size(m, class).ok()?.0 as usize != size {
                                return None;
                            }
                            Slot::ValueArray(element, class, size)
                        } else {
                            let layout = Self::nested(vm, g, m, map, &element, parents)?;
                            Slot::RecordArray(Box::new(layout), class)
                        }
                    } else if vm
                        .type_assignable(&element, &find(vm, "UnityEngine.Object")?)
                        .ok()?
                    {
                        Slot::EngineArray(element, class)
                    } else {
                        return None;
                    }
                } else if field_ty == vm.builtin("System.String")
                    || vm.type_name(&field_ty).ok()? == "System.Type"
                    || vm
                        .type_assignable(&field_ty, &find(vm, "UnityEngine.Object")?)
                        .ok()?
                {
                    Slot::Reference(field_ty)
                } else if let Some(ptr) = native_ptr_field(vm, &field_ty) {
                    let wrapper = map.class_for_type(vm, g, m, &field_ty).ok()??;
                    let off = g.field_offset_opt(m, wrapper, &ptr).ok()??;
                    if off < header as u64 {
                        return None;
                    }
                    Slot::Wrapper(field_ty, ptr, off)
                } else {
                    // Classes restored by the serializer already have guest
                    // mirrors. Keep their identity and never fabricate a copy.
                    let class = map.class_for_type(vm, g, m, &field_ty).ok()??;
                    if g.class_is_valuetype(m, class).ok()? {
                        return None;
                    }
                    Slot::Managed(class)
                }
            } else if let Some(width) = vm.unmanaged_size(&field_ty).ok()? {
                if map
                    .type_to_class
                    .get(&field_ty)
                    .and_then(|c| map.value_sizes.get(c))
                    .is_some_and(|n| *n != width)
                {
                    return None;
                }
                Slot::Plain(field_ty, width)
            } else {
                // Nested value fields live inline, including their GC slots.
                // The enclosing object or array remains the barrier owner.
                let inner = Self::nested(vm, g, m, map, &field_ty, parents)?;
                has_refs = true;
                Slot::Embedded(Box::new(inner))
            };
            let end = offset.checked_add(match &value {
                Slot::Plain(_, w) => *w,
                Slot::Embedded(inner) => inner.size,
                _ => 8,
            })?;
            if end > size || occupied.iter().any(|&(a, b)| a < end && offset < b) {
                return None;
            }
            occupied.push((offset, end));
            fields.push((field, offset, value));
        }
        parents.pop();
        has_refs.then(|| Self {
            ty: ty.clone(),
            size,
            fields,
        })
    }

    pub(super) fn read(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        ptr: u64,
    ) -> Res<Value> {
        let Value::Struct(mut out) = clr(vm.default_value(&self.ty))? else {
            return Err(Stop::Error("keyword is not an aggregate".into()));
        };
        for (field, offset, scalar) in &self.fields {
            let address = ptr + *offset as u64;
            let v = match scalar {
                Slot::Plain(ty, size) => {
                    clr(vm.native_value_from_image(ty, &m.read(address, *size)?))?
                }
                Slot::Embedded(record) => record.read(b, m, vm, address)?,
                Slot::RecordArray(record, class) => {
                    let array = m.r64(address)?;
                    if array == 0 {
                        Value::Null
                    } else {
                        let actual = b.guest.class_of(m, array)?;
                        if b.guest.class_element_class(m, actual)? != *class {
                            return Err(Stop::Error("invalid nested record array element".into()));
                        }
                        record.array(b, m, vm, array)?
                    }
                }
                Slot::ValueArray(ty, class, size) => {
                    let array = m.r64(address)?;
                    if array == 0 {
                        Value::Null
                    } else {
                        let klass = b.guest.class_of(m, array)?;
                        let elem = b.guest.class_element_class(m, klass)?;
                        let (data, len, stride) = b.guest.array(m, array)?;
                        if stride != *size as u64 || elem != *class {
                            return Err(Stop::Error("invalid value array field".into()));
                        }
                        let mut items = Vec::new();
                        for i in 0..len {
                            let bytes = m.read(data + i * stride, *size)?;
                            items.push(clr(vm.native_value_from_image(ty, &bytes))?);
                        }
                        Value::Object(clr(vm.new_array(ty.clone(), items))?)
                    }
                }
                Slot::EngineArray(ty, base) => {
                    let array = m.r64(address)?;
                    if array == 0 {
                        Value::Null
                    } else {
                        let klass = b.guest.class_of(m, array)?;
                        let elem = b.guest.class_element_class(m, klass)?;
                        let (data, len, stride) = b.guest.array(m, array)?;
                        if stride != 8
                            || (elem != *base
                                && !b.guest.class_is_assignable_from(m, *base, elem)?)
                        {
                            return Err(Stop::Error("invalid engine reference array field".into()));
                        }
                        let mut items = Vec::new();
                        for i in 0..len {
                            let ptr = m.r64(data + i * stride)?;
                            items.push(b.guest_object_to_clr(m, vm, ptr, ty)?);
                        }
                        Value::Object(clr(vm.new_array(ty.clone(), items))?)
                    }
                }
                Slot::Managed(class) => {
                    let raw = m.r64(address)?;
                    if raw == 0 {
                        Value::Null
                    } else {
                        let actual = b.guest.class_of(m, raw)?;
                        if actual != *class && !b.guest.class_is_assignable_from(m, *class, actual)? {
                            return Err(Stop::Error("invalid record reference type".into()));
                        }
                        b.managed_reference(m, vm, raw)?
                    }
                }
                Slot::Reference(ty) => {
                    let s = m.r64(address)?;
                    b.guest_object_to_clr(m, vm, s, ty)?
                }
                Slot::Wrapper(ty, field, offset) => {
                    let s = m.r64(address)?;
                    if s == 0 {
                        Value::Null
                    } else {
                        let ptr = m.r64(
                            s.checked_add(*offset)
                                .ok_or_else(|| Stop::Error("invalid wrapper".into()))?,
                        )?;
                        let obj = clr(vm.new_object(ty))?;
                        clr(vm.set_field(obj, field, Value::NativeInt(ptr as isize)))?;
                        Value::Object(obj)
                    }
                }
            };
            out.fields.insert(field.clone(), v);
        }
        Ok(Value::Struct(out))
    }

    pub(super) fn write(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        owner: u64,
        ptr: u64,
        value: &Value,
    ) -> Res<()> {
        let Value::Struct(s) = value else {
            return Err(Stop::Error("missing keyword value".into()));
        };
        if s.ty != self.ty {
            return Err(Stop::Error("wrong keyword type".into()));
        }
        for (field, offset, scalar) in &self.fields {
            let v = s
                .fields
                .get(field)
                .ok_or_else(|| Stop::Error("keyword field missing".into()))?;
            let address = ptr + *offset as u64;
            match scalar {
                Slot::Plain(ty, width) => {
                    let bytes = clr(vm.native_value_image(ty, v))?;
                    if bytes.len() != *width {
                        return Err(Stop::Error("wrong record field width".into()));
                    }
                    m.write(address, &bytes)?;
                }
                Slot::Embedded(record) => record.write(b, m, vm, owner, address, v)?,
                Slot::RecordArray(record, _) => {
                    let array = if v.is_null() {
                        0
                    } else {
                        record.publish(b, m, vm, v)?
                    };
                    b.guest.set_reference(m, owner, address, array)?;
                }
                Slot::EngineArray(element, _) | Slot::ValueArray(element, ..) => {
                    let array = if v.is_null() {
                        0
                    } else {
                        b.clr_array_to_guest(m, vm, v, element)?
                    };
                    b.guest.set_reference(m, owner, address, array)?;
                }
                Slot::Managed(class) => {
                    let raw = if v.is_null() {
                        0
                    } else {
                        let handle = b.managed.borrow().handle(clr(v.as_object())?)
                            .ok_or_else(|| Stop::Error("record reference has no guest mirror".into()))?;
                        let raw = b.guest.target(m, handle)?;
                        let actual = b.guest.class_of(m, raw)?;
                        if actual != *class && !b.guest.class_is_assignable_from(m, *class, actual)? {
                            return Err(Stop::Error("wrong record mirror type".into()));
                        }
                        raw
                    };
                    b.guest.set_reference(m, owner, address, raw)?;
                }
                Slot::Reference(_) | Slot::Wrapper(..) => {
                    let object = b.clr_object_to_guest(m, vm, v)?;
                    b.guest.set_reference(m, owner, address, object)?;
                }
            }
        }
        Ok(())
    }

    /// The destination may be an existing List<T> backing array. Clear
    /// reference fields of discarded elements through the guest GC too.
    pub(super) fn replace(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        array: u64,
        values: &[Value],
        old: u64,
    ) -> Res<()> {
        let (data, len, stride) = b.guest.array(m, array)?;
        let count = values.len() as u64;
        if stride != self.size as u64 || len < count.max(old) {
            return Err(Stop::Error("managed record array layout mismatch".into()));
        }
        for (i, value) in values.iter().enumerate() {
            self.write(b, m, vm, array, data + stride * i as u64, value)?;
        }
        if old > count {
            let blank = clr(vm.default_value(&self.ty))?;
            for i in count..old {
                self.write(b, m, vm, array, data + stride * i, &blank)?;
            }
        }
        Ok(())
    }

    pub(super) fn array(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
    ) -> Res<Value> {
        let (ptr, len, stride) = b.guest.array(m, raw)?;
        if stride != self.size as u64 {
            return Err(Stop::Error("guest record array stride".into()));
        }
        let values = (0..len)
            .map(|i| self.read(b, m, vm, ptr + i * stride))
            .collect::<Res<Vec<_>>>()?;
        Ok(Value::Object(clr(vm.new_array(self.ty.clone(), values))?))
    }

    pub(super) fn publish(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        value: &Value,
    ) -> Res<u64> {
        let values = clr(vm.array_values(value))?;
        let class = b.class_for(m, vm, &self.ty)?;
        let array = b.guest.new_array(m, class, values.len() as u64)?;
        let held = b.guest.retain(m, array)?;
        let result = (|| {
            self.replace(b, m, vm, array, &values, 0)?;
            Ok(array)
        })();
        b.guest.release(m, held)?;
        result
    }
    // An out parameter can point at uninitialized stack storage. Build a
    // fresh value, then write just the reflected fields after the callback.
    pub(super) fn output(
        self: &Rc<Self>,
        vm: &mut Runtime,
        ptr: u64,
        after: &mut Vec<After>,
    ) -> Res<Value> {
        let v = clr(vm.default_value(&self.ty))?;
        let boxed = clr(clr(vm.box_value(v, &self.ty))?.as_object())?;
        let from = ManagedByRef::Boxed(boxed);
        after.push(After::Record(self.clone(), from.clone(), ptr));
        Ok(Value::ByRef(from))
    }
    pub(super) fn publish_out(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        ptr: u64,
        v: &Value,
    ) -> Res<()> {
        self.write(b, m, vm, 0, ptr, v)
    }

    pub(super) fn arg(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        raw: u64,
    ) -> Res<Value> {
        // Enable/disable/query only read the keyword. Keep guest identity and
        // any padding intact instead of replacing the embedded name on return.
        let value = self.read(b, m, vm, raw)?;
        let boxed = clr(clr(vm.box_value(value, &self.ty))?.as_object())?;
        Ok(Value::ByRef(ManagedByRef::Boxed(boxed)))
    }
}

impl GuestBridge {
    pub(super) fn restore_record(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        owner: u64,
        ptr: u64,
        ty: &TypeHandle,
        value: &Value,
    ) -> Res<bool> {
        let Some(layout) = Record::inspect(vm, &self.guest, m, &self.metadata, ty) else {
            return Ok(false);
        };
        layout.write(self, m, vm, owner, ptr, value)?;
        Ok(true)
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_embedded_keyword(&self, vm: &mut Runtime) -> Res<()> {
        let mut m = self.machine.borrow_mut();
        let ty = find(vm, "UnityEngine.KeywordPair").unwrap();
        let layout = Record::inspect(vm, &self.guest, &mut m, &self.metadata, &ty).unwrap();
        let ptr = m.alloc(96)?;
        m.write(ptr, &[0; 96])?;
        m.w32(ptr, 16)?;
        let name = self.guest.new_string(&mut m, "sample")?;
        m.w64(ptr + 8, name)?;
        m.w32(ptr + 16, 0xABC)?;
        m.w32(ptr + 24, 59)?;
        let src = layout.read(self, &mut m, vm, ptr)?;
        m.w32(ptr + 52, 0x55)?;
        assert!(self.restore_record(&mut m, vm, ptr, ptr + 48, &ty, &src)?);
        assert_eq!(m.r32(ptr + 48)?, 16);
        assert_eq!(m.r32(ptr + 52)?, 0x55); // adjacent padding is not a field
        let out = m.r64(ptr + 56)?;
        assert_eq!(self.guest.string(&mut m, out)?, "sample");
        assert_eq!(m.r32(ptr + 64)?, 0xABC);
        assert_eq!(m.r32(ptr + 72)?, 59);
        let blank = clr(vm.default_value(&ty))?;
        layout.write(self, &mut m, vm, ptr, ptr + 48, &blank)?;
        assert_eq!(m.r64(ptr + 56)?, 0);
        assert_eq!(m.r32(ptr + 64)?, 0);
        m.dealloc(ptr);
        Ok(())
    }

    pub(in crate::player_il2cpp) fn verify_font_output(&self, vm: &mut Runtime) {
        let mut m = self.machine.borrow_mut();
        let Some(Shape::RecordOut(layout)) = Record::parameter(
            vm,
            &self.guest,
            &mut m,
            &self.metadata,
            "UnityEngine.TextCore.LowLevel.FontEngine",
            "TryGetSystemFontReference_Internal",
            "UnityEngine.TextCore.LowLevel.FontReference&",
        ) else {
            panic!("missing TextCore out record")
        };
        assert_eq!(layout.size, 32);
        let src = m.alloc(64).unwrap();
        let dst = src + 32;
        let names = [
            (0, "明朝"),
            (8, "Regular"),
            (24, "C:/Windows/Fonts/abc.ttc"),
        ];
        for (offset, name) in names {
            let ptr = self.guest.new_string(&mut m, name).unwrap();
            m.w64(src + offset, ptr).unwrap();
            m.w64(dst + offset, u64::MAX).unwrap();
        }
        m.w32(src + 16, 3).unwrap();
        let v = layout.read(self, &mut m, vm, src).unwrap();
        for found in [true, false] {
            let mut after = Vec::new();
            let Value::ByRef(output) = layout.output(vm, dst, &mut after).unwrap() else {
                panic!()
            };
            if found {
                vm.write_byref(&output, v.clone()).unwrap();
            }
            self.finish(&mut m, vm, after).unwrap();
            for (offset, name) in names {
                let raw = m.r64(dst + offset).unwrap();
                if found {
                    assert_eq!(self.guest.string(&mut m, raw).unwrap(), name);
                } else {
                    assert_eq!(raw, 0);
                }
            }
            assert_eq!(m.r32(dst + 16).unwrap(), if found { 3 } else { 0 });
        }
        m.dealloc(src);
    }

    pub(in crate::player_il2cpp) fn verify_keyword_layout(&self, vm: &mut Runtime) {
        let mut m = self.machine.borrow_mut();
        let name = "UnityEngine.Rendering.GlobalKeyword";
        let Some(Shape::RecordRef(layout)) =
            shape(vm, &self.guest, &mut m, &self.metadata, &format!("{name}&"))
        else {
            panic!("missing byref keyword layout")
        };
        assert!(matches!(
            shape(
                vm,
                &self.guest,
                &mut m,
                &self.metadata,
                &format!("{name}[]")
            ),
            Some(Shape::RecordArray(_))
        ));
        let ptr = m.alloc(48).unwrap();
        let string = self.guest.new_string(&mut m, "輪郭").unwrap();
        m.w64(ptr, string).unwrap();
        m.w32(ptr + 8, 39).unwrap();
        let v = layout.read(self, &mut m, vm, ptr).unwrap();
        layout.write(self, &mut m, vm, ptr, ptr + 16, &v).unwrap();
        let restored = m.r64(ptr + 16).unwrap();
        assert_eq!(self.guest.string(&mut m, restored).unwrap(), "輪郭");
        assert_eq!(m.r32(ptr + 24).unwrap(), 39);
        assert_eq!(m.r64(ptr).unwrap(), string);
        // Output destinations may contain arbitrary non-reference bits.
        m.w64(ptr + 16, u64::MAX).unwrap();
        let mut after = Vec::new();
        let Value::ByRef(out) = layout.output(vm, ptr + 16, &mut after).unwrap() else {
            panic!()
        };
        vm.write_byref(&out, v.clone()).unwrap();
        self.finish(&mut m, vm, after).unwrap();
        let restored = m.r64(ptr + 16).unwrap();
        assert_eq!(self.guest.string(&mut m, restored).unwrap(), "輪郭");
        assert_eq!(m.r32(ptr + 24).unwrap(), 39);
        m.w64(ptr + 16, 0).unwrap();
        m.w32(ptr + 24, 0).unwrap();
        assert!(
            self.restore_record(&mut m, vm, ptr, ptr + 16, &layout.ty, &v)
                .unwrap()
        );
        let name_ptr = m.r64(ptr + 16).unwrap();
        assert_eq!(self.guest.string(&mut m, name_ptr).unwrap(), "輪郭");
        assert_eq!(m.r32(ptr + 24).unwrap(), 39);
        let null = layout.read(self, &mut m, vm, ptr + 32).unwrap();
        layout
            .write(self, &mut m, vm, ptr, ptr + 16, &null)
            .unwrap();
        assert_eq!(m.r64(ptr + 16).unwrap(), 0);
        m.dealloc(ptr);
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_nested_references(
        &self,
        vm: &mut Runtime,
        receiver: &Value,
        raw: u64,
    ) -> Res<()> {
        let mut m = self.machine.borrow_mut();
        let ty = find(vm, "UnityEngine.RendererCollection").unwrap();
        let layout = Record::inspect(vm, &self.guest, &mut m, &self.metadata, &ty).unwrap();
        let length = m.provide(
            "il2cpp_array_length",
            Arc::new(|m| {
                let array = m.arg(0)?;
                Ok(Out::Ret(m.r64(array + 24)?))
            }),
        );
        m.exports.insert("il2cpp_array_length".into(), length);
        let actual = clr(vm.runtime_type(receiver))?;
        let game_object = self.class_for(&mut m, vm, &actual)?;
        let Some(Shape::RecordOut(description)) = Record::parameter(
            vm,
            &self.guest,
            &mut m,
            &self.metadata,
            "UnityEngine.Avatar",
            "get_humanDescription_Injected",
            "UnityEngine.HumanDescription&",
        ) else {
            panic!("missing human description")
        };
        let bones = self.guest.new_array(&mut m, 0x40f1, 2)?;
        let source = self.guest.new_string(&mut m, "右手")?;
        let mapped = self.guest.new_string(&mut m, "RightHand")?;
        m.w64(bones + 32, source)?;
        m.w64(bones + 40, mapped)?;
        m.w64(bones + 56, mapped)?;
        let slots = m.alloc(16)?;
        m.w64(slots, bones)?;
        let record = description.read(self, &mut m, vm, slots)?;
        let mut pending = Vec::new();
        let Value::ByRef(out) = description.output(vm, slots + 8, &mut pending)? else {
            panic!()
        };
        clr(vm.write_byref(&out, record))?;
        self.finish(&mut m, vm, pending)?;
        let copied = m.r64(slots + 8)?;
        assert_ne!(copied, bones);
        assert_eq!(m.r64(copied + 24)?, 2);
        for (offset, expected) in [(32, "右手"), (40, "RightHand"), (56, "RightHand")] {
            let s = m.r64(copied + offset)?;
            assert_eq!(self.guest.string(&mut m, s)?, expected);
        }
        assert_eq!(m.r64(copied + 48)?, 0);
        let wrong = self.guest.new_array(&mut m, game_object, 1)?;
        m.w64(slots, wrong)?;
        assert!(description.read(self, &mut m, vm, slots).is_err());
        m.dealloc(slots);
        let ptr = m.alloc(32)?;
        for count in [3, 0] {
            let input = self.guest.new_array(&mut m, game_object, count)?;
            if count != 0 {
                m.w64(input + 40, raw)?;
            }
            m.w64(ptr, input)?;
            m.w32(ptr + 8, 0.45f32.to_bits())?;
            let row = layout.read(self, &mut m, vm, ptr)?;
            layout.write(self, &mut m, vm, ptr, ptr + 16, &row)?;
            assert_eq!(m.r32(ptr + 24)?, 0.45f32.to_bits());
            let result = m.r64(ptr + 16)?;
            assert_ne!(result, 0);
            assert_ne!(result, input);
            assert_eq!(m.r64(result + 24)?, count);
            if count != 0 {
                assert_eq!(m.r64(result + 32)?, 0);
                assert_eq!(m.r64(result + 40)?, raw);
                assert_eq!(m.r64(result + 48)?, 0);
            }
        }
        m.w64(ptr, 0)?;
        let row = layout.read(self, &mut m, vm, ptr)?;
        layout.write(self, &mut m, vm, ptr, ptr + 16, &row)?;
        assert_eq!(m.r64(ptr + 16)?, 0);
        m.dealloc(ptr);
        Ok(())
    }
}

#[test]
#[ignore = "requires the installed Windows x64 IL2CPP player"]
fn original_guest_window_move() -> Res<()> {
    use crate::native::bind::{extras::get_field, physics::named};
    let (mut vm, bridge, _) = crate::player_il2cpp::installed::boot()?;
    let handlers = bridge.handlers.borrow();
    let read = &handlers["UnityEngine.Screen::GetMainWindowDisplayInfo_Injected(UnityEngine.DisplayInfo&)"];
    let movement = &handlers["UnityEngine.Screen::MoveMainWindowImpl_Injected(UnityEngine.DisplayInfo&,UnityEngine.Vector2Int&)"];
    let [Shape::RecordOut(output)] = read.shapes.as_slice() else { panic!("display out") };
    let [Shape::RecordRef(input), _] = movement.shapes.as_slice() else { panic!("display in") };
    let target = {
        let mut m = bridge.machine.borrow_mut();
        let ptr = m.alloc(output.size as u64)?;
        let data = output.output(&mut vm, ptr, &mut vec![])?;
        clr((read.handler)(&mut vm, std::slice::from_ref(&data)))?;
        let Value::ByRef(r) = data else { panic!("byref") };
        let value = clr(vm.read_byref(&r))?;
        output.publish_out(&bridge, &mut m, &mut vm, ptr, &value)?;
        let target = input.arg(&bridge, &mut m, &mut vm, ptr)?;
        m.dealloc(ptr);
        target
    };
    let name = clr(get_field(&vm, &target, "name"))?;
    assert_eq!(String::from_utf16_lossy(&clr(vm.string_value(&name))?), "Display");
    let pos = clr(named(&bridge.engine, &mut vm, "UnityEngine.Vector2Int", &[
        ("m_X", Value::I32(32)), ("m_Y", Value::I32(-1)),
    ]))?;
    let op = clr((movement.handler)(&mut vm, &[target, pos]))?.unwrap();
    let Value::NativeInt(id) = clr(vm.get_field(clr(op.as_object())?, "m_Ptr"))? else { panic!("missing handle") };
    drop(handlers);
    GuestBridge::install_clr_fallback(&mut vm);
    let _guard = ActiveGuard::enter(&bridge);
    assert!(!clr(bridge.engine.with_op(id, |op| op.done))?);
    clr(bridge.engine.complete_deferred(&mut vm))?;
    assert!(clr(bridge.engine.with_op(id, |op| op.done))?);
    assert_eq!(clr(bridge.engine.gfx())?.main_window, (0, [32, -1]));
    Ok(())
}


#[test]
#[ignore = "requires Win64 IL2CPP HDRP RenderPipelineSettings metadata"]
fn original_guest_pipeline_records() -> Res<()> {
    let (mut vm, b, _) = crate::player_il2cpp::installed::boot()?;
    let _guard = ActiveGuard::enter(&b);
    let mut m = b.machine.borrow_mut();
    let ty = find(&vm, "UnityEngine.Rendering.HighDefinition.RenderPipelineSettings").unwrap();
    let g = &b.guest;
    let class = b.metadata.class_for_type(&vm, g, &mut m, &ty)?.unwrap();
    let (size, _) = g.class_value_size(&mut m, class)?;
    let layout = Record::inspect(&mut vm, g, &mut m, &b.metadata, &ty);
    let layout = layout.expect("embedded HDRP records");
    assert_eq!(layout.size, size as usize);
    assert!(layout.fields.iter().any(|(_, _, s)| matches!(s, Slot::Embedded(_))));
    let asset = g.class(&mut m, "UnityEngine.Rendering.HighDefinition", "HDRenderPipelineAsset")?.unwrap();
    let owner = g.new_object(&mut m, asset)?;
    let held = g.retain(&mut m, owner)?;
    let at = owner + g.field_offset(&mut m, asset, "m_RenderPipelineSettings")?;
    let value = clr(vm.default_value(&ty))?;
    layout.write(&b, &mut m, &mut vm, owner, at, &value)?;
    assert_eq!(layout.read(&b, &mut m, &mut vm, at)?, value);

    // Use the native field offsets for this input. A null-only test cannot
    // detect a missed reference, wrong offset or loss of guest identity.
    let (_, outer_offset, Slot::Embedded(light)) = layout.fields.iter().find(|(f, _, _)|
        vm.assembly(f.assembly).unwrap().field(f.token).unwrap().name == "lightSettings"
    ).expect("embedded light settings") else { panic!("inline light settings") };
    let (_, offset, Slot::Managed(child_class)) = light.fields.iter().find(|(_,_,s)|
        matches!(s, Slot::Managed(_))
    ).expect("scalable light property") else { unreachable!() };
    let header = g.object_header_size(&mut m)?;
    assert_eq!(*outer_offset as u64, g.field_offset(&mut m, class, "lightSettings")? - header);
    let slot = at + *outer_offset as u64 + *offset as u64;
    let child = g.new_object(&mut m, *child_class)?;
    g.set_reference(&mut m, owner, slot, child)?;
    let restored = layout.read(&b, &mut m, &mut vm, at)?;
    layout.write(&b, &mut m, &mut vm, owner, at, &value)?;
    assert_eq!(m.r64(slot)?, 0);
    assert!(b.restore_record(&mut m, &mut vm, owner, at, &ty, &restored)?);
    assert_eq!(m.r64(slot)?, child);
    g.release(&mut m, held)?;
    Ok(())
}
