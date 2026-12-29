// SPDX-License-Identifier: MPL-2.0
//! IL2CPP List<T> identity and output buffers. A list passed as System.Object
//! is a destination only for queries that replace the entire contents.
use super::*;
pub(super) mod trails;

pub(super) const EXTRACT: &str = "UnityEngine.NoAllocHelpers::ExtractArrayFromList(System.Object)";
pub(super) const RESIZE: &str =
    "UnityEngine.NoAllocHelpers::Internal_ResizeList(System.Object,System.Int32)";

// Input lists are reference-free here. Never copy a read-only argument back
// into the guest: callers can be enumerating it while they build the mesh.
pub(super) fn parameter(signature: &str, name: &str, index: usize) -> Option<Shape> {
    if name == "System.Object" {
        if signature == "UnityEngine.Rendering.ScriptableRenderContext::PrepareRendererListsAsync_Internal_Injected(UnityEngine.Rendering.ScriptableRenderContext&,System.Object)" {
            return Some(Shape::InputList);
        }
        if output(signature) {
            return Some(Shape::OutputList);
        }
        if let Some((method, args)) = signature
            .strip_prefix("UnityEngine.CanvasRenderer::")?
            .split_once('(')
        {
            let count = args.strip_suffix(')')?.split(',').count();
            let input = match (method, count) {
                ("SplitIndicesStreamsInternal", 2) | ("SplitUIVertexStreamsInternal", 9 | 10) => {
                    index == 0
                }
                ("CreateUIVertexStreamInternal", 10 | 11) => index != 0,
                _ => return None,
            };
            return Some(if input {
                Shape::InputList
            } else {
                Shape::OutputList
            });
        }
    }
    if !name.starts_with("System.Collections.Generic.List`1<") {
        return None;
    }
    match signature {
        "UnityEngine.ParticleSystemExtensionsImpl::GetCollisionEvents(UnityEngine.ParticleSystem,UnityEngine.GameObject,System.Collections.Generic.List`1<UnityEngine.ParticleCollisionEvent>)"
        | "UnityEngine.Mesh::GetVertexAttributesList(System.Collections.Generic.List`1<UnityEngine.Rendering.VertexAttributeDescriptor>)"
        | "UnityEngine.VFX.VisualEffect::GetSystemNames(System.Collections.Generic.List`1<System.String>)"
        | "UnityEngine.VFX.VisualEffect::GetSpawnSystemNames(System.Collections.Generic.List`1<System.String>)"
        | "UnityEngine.VFX.VisualEffect::GetParticleSystemNames(System.Collections.Generic.List`1<System.String>)"
        | "UnityEngine.VFX.VisualEffect::GetOutputEventNames(System.Collections.Generic.List`1<System.String>)"
        | "UnityEngine.VFX.VisualEffectAsset::GetEvents(System.Collections.Generic.List`1<System.String>)"
        | "UnityEngine.VFX.VisualEffectAsset::GetExposedProperties(System.Collections.Generic.List`1<UnityEngine.VFX.VFXExposedProperty>)"
        | "UnityEngine.Screen::GetDisplayLayoutImpl(System.Collections.Generic.List`1<UnityEngine.DisplayInfo>)"
        | "UnityEngine.Sprite::GetPhysicsShapeImpl(UnityEngine.Sprite,System.Int32,System.Collections.Generic.List`1<UnityEngine.Vector2>)"
        | "UnityEngine.PhysicsScene2D::RaycastList_Internal_Injected(UnityEngine.PhysicsScene2D&,UnityEngine.Vector2&,UnityEngine.Vector2&,System.Single,UnityEngine.ContactFilter2D&,System.Collections.Generic.List`1<UnityEngine.RaycastHit2D>)"
        | "UnityEngine.ParticleSystem::GetCustomParticleData(System.Collections.Generic.List`1<UnityEngine.Vector4>,UnityEngine.ParticleSystemCustomData)"
        | "UnityEngine.ParticleSystemRenderer::GetActiveVertexStreams(System.Collections.Generic.List`1<UnityEngine.ParticleSystemVertexStream>)" => {
            Some(Shape::OutputList)
        }
        "UnityEngine.ParticleSystem::TriggerSubEmitter(System.Int32,System.Collections.Generic.List`1<UnityEngine.ParticleSystem/Particle>)"
        | "UnityEngine.ParticleSystem::SetCustomParticleData(System.Collections.Generic.List`1<UnityEngine.Vector4>,UnityEngine.ParticleSystemCustomData)"
        | "UnityEngine.ParticleSystemRenderer::SetActiveVertexStreams(System.Collections.Generic.List`1<UnityEngine.ParticleSystemVertexStream>)" => {
            Some(Shape::InputList)
        }
        _ => None,
    }
}

fn output(signature: &str) -> bool {
    matches!(
        signature,
        "UnityEngine.GameObject::GetComponentsInternal(System.Type,System.Boolean,System.Boolean,System.Boolean,System.Boolean,System.Object)"
            | "UnityEngine.Component::GetComponentsForListInternal(System.Type,System.Object)"
            | "UnityEngine.Material::GetTexturePropertyNameIDsInternal(System.Object)"
            | "UnityEngine.Material::GetTexturePropertyNamesInternal(System.Object)"
            | "UnityEngine.Rendering.ScriptableRenderContext::GetCameras_Internal_Injected(UnityEngine.Rendering.ScriptableRenderContext&,System.Type,System.Object)"
            | "UnityEngine.SceneManagement.Scene::GetRootGameObjectsInternal(System.Int32,System.Object)"
            | "UnityEngine.TextGenerator::GetVerticesInternal(System.Object)"
            | "UnityEngine.TextGenerator::GetCharactersInternal(System.Object)"
            | "UnityEngine.TextGenerator::GetLinesInternal(System.Object)"
            | "UnityEngine.Animator::GetAnimatorClipInfoInternal(System.Int32,System.Boolean,System.Object)"
    )
}

pub(super) struct Layout {
    object: u64,
    items: u64,
    size: u64,
    version: u64,
    element: u64,
}

// Closed generic classes have domain lifetime. Cache only their field
// offsets and element class. Never retain the list, backing array or
// _size between calls: a guest can replace all three independently.
#[derive(Clone, Copy)]
pub(super) struct Offsets {
    items: u32,
    size: u32,
    version: u32,
    element: u64,
}

impl Offsets {
    fn at(self, object: u64) -> Res<Layout> {
        let addr = |off: u32| object.checked_add(u64::from(off))
            .ok_or_else(|| Stop::Error("List<T> address overflow".into()));
        Ok(Layout {
            object,
            items: addr(self.items)?,
            size: addr(self.size)?,
            version: addr(self.version)?,
            element: self.element,
        })
    }
}

impl Layout {
    fn load(bridge: &GuestBridge, m: &mut Machine, object: u64) -> Res<Self> {
        let g = &bridge.guest;
        let class = g.class_of(m, object)?;
        if let Some(offsets) = bridge.list_layouts.borrow().get(&class) {
            return offsets.at(object);
        }
        if g.class_full_name(m, class)? != "System.Collections.Generic.List`1" {
            return Err(Stop::Error("expected a managed List<T>".into()));
        }
        let fields = g.fields(m, class)?;
        let field = |name: &str| {
            fields
                .iter()
                .find(|f| f.name == name && f.flags & 16 == 0)
                .ok_or_else(|| Stop::Error(format!("List<T> lacks {name}")))
        };
        let data = field("_items")?;
        let array_class = g.class_from_type(m, data.ty)?;
        let offsets = Offsets {
            items: data.offset,
            size: field("_size")?.offset,
            version: field("_version")?.offset,
            element: g.class_element_class(m, array_class)?,
        };
        let layout = offsets.at(object)?;
        bridge.list_layouts.borrow_mut().insert(class, offsets);
        Ok(layout)
    }

    // UnityPlayer 2021.3 x64 RVAs 0x8ad20 and 0x8b060. No reallocation,
    // version increment, or clearing when changing just the logical size.
    fn resize(&self, g: &Il2Cpp, m: &mut Machine, count: i32) -> Res<()> {
        let backing = m.r64(self.items)?;
        let capacity = if backing == 0 {
            0
        } else {
            g.array(m, backing)?.1
        };
        if count < 0 || count as u64 > capacity {
            return Err(Stop::Error(
                "NoAllocHelpers size exceeds backing storage".into(),
            ));
        }
        m.w32(self.size, count as u32)
    }

    fn read_values(
        &self,
        bridge: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        list: ObjectRef,
        elem: &TypeHandle,
    ) -> Res<()> {
        let count = m.r32(self.size)?;
        if count == 0 {
            return Ok(());
        }
        let array = m.r64(self.items)?;
        let (data, capacity, stride) = bridge.guest.array(m, array)?;
        if count as u64 > capacity || count > i32::MAX as u32 {
            return Err(Stop::Error("invalid List<T> size".into()));
        }
        let layout = clr(vm.packed_layout(elem))?
            .ok_or_else(|| Stop::Error("non-blittable list input".into()))?;
        if layout.size == 0 || stride != layout.size as u64 {
            return Err(Stop::Error("invalid list input stride".into()));
        }
        let size = layout
            .size
            .checked_mul(count as usize)
            .ok_or_else(|| Stop::Error("list input overflow".into()))?;
        let packed = m.read(data, size)?;
        clr(vm.list_assign_packed(list, &layout, &packed))
    }

    pub(super) fn publish(
        &self,
        b: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        list: ObjectRef,
        elem: &TypeHandle,
    ) -> Res<()> {
        let values = clr(vm.list_values(list))?;
        let count =
            i32::try_from(values.len()).map_err(|_| Stop::Error("List<T> too large".into()))?;
        let mut array = m.r64(self.items)?;
        let old = m.r32(self.size)? as u64;
        let capacity = if array == 0 {
            0
        } else {
            b.guest.array(m, array)?.1
        };
        if old > capacity {
            return Err(Stop::Error("invalid List<T> size".into()));
        }
        let grow = array == 0 || values.len() as u64 > capacity;
        if grow {
            let target = capacity
                .saturating_mul(2)
                .clamp(4, i32::MAX as u64)
                .max(count as u64);
            let target = if array == 0 { count as u64 } else { target };
            array = b.guest.new_array(m, self.element, target)?;
        }
        let held = if grow {
            Some(b.guest.retain(m, array)?)
        } else {
            None
        };
        let written = (|| {
            let name = clr(vm.type_name(elem))?;
            if matches!(name.as_str(), "UnityEngine.DisplayInfo" | "UnityEngine.VFX.VFXExposedProperty") {
                // Even an empty result must clear old reference slots via the guest GC.
                let layout = records::Record::inspect(vm, &b.guest, m, &b.metadata, elem)
                    .ok_or_else(|| Stop::Error(format!("unrecognized {name} layout")))?;
                layout.replace(b, m, vm, array, &values, old)?;
            } else {
                b.write_array_elements(m, vm, array, elem, &values, old)?;
            }
            if grow {
                b.guest.set_reference(m, self.object, self.items, array)?;
            }
            let version = m.r32(self.version)?;
            m.w32(self.version, version.wrapping_add(1))?;
            m.w32(self.size, count as u32)
        })();
        if let Some(handle) = held {
            b.guest.release(m, handle)?;
        }
        written
    }
}

impl GuestBridge {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn restore_list(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        owner: u64,
        slot: u64,
        field_ty: u64,
        object: ObjectRef,
        elem: &TypeHandle,
    ) -> Res<()> {
        let class = self.guest.class_from_type(m, field_ty)?;
        let list = self.guest.new_object(m, class)?;
        self.remember_managed(m, object, list)?;
        let layout = Layout::load(self, m, list)?;
        layout.publish(self, m, vm, object, elem)?;
        self.guest.set_reference(m, owner, slot, list)
    }

    pub(super) fn extract_list(&self) -> Res<Out> {
        let mut m = self.machine.borrow_mut();
        let object = m.arg(0)?;
        if object == 0 {
            return Ok(Out::Ret(0));
        }
        let layout = Layout::load(self, &mut m, object)?;
        Ok(Out::Ret(m.r64(layout.items)?))
    }

    pub(super) fn resize_list(&self) -> Res<Out> {
        let mut m = self.machine.borrow_mut();
        let object = m.arg(0)?;
        let count = m.arg(1)? as i32;
        Layout::load(self, &mut m, object)?.resize(&self.guest, &mut m, count)?;
        Ok(Out::Ret(0))
    }

    pub(super) fn list_argument(
        &self,
        m: &mut Machine,
        vm: &mut Runtime,
        object: u64,
        input: bool,
        after: &mut Vec<After>,
    ) -> Res<Value> {
        let layout = Layout::load(self, m, object)?;
        let elem = self
            .metadata
            .type_for_class(vm, &self.guest, m, layout.element)?
            .ok_or_else(|| Stop::Error("unresolved list element".into()))?;
        let mut ty = vm.builtin("System.Collections.Generic.List`1");
        ty.generic_args = vec![elem.clone()].into();
        let list = clr(vm.new_list(&ty, Vec::new()))?;
        if input {
            layout.read_values(self, m, vm, list, &elem)?;
        } else {
            after.push(After::List(layout, list, elem));
        }
        Ok(Value::Object(list))
    }
}

#[cfg(test)]
impl GuestBridge {
    pub(in crate::player_il2cpp) fn verify_list_writes(&self, vm: &mut Runtime, array: u64) {
        let mut m = self.machine.borrow_mut();
        let object = m.alloc(32).unwrap();
        let layout = Layout {
            object,
            items: object + 16,
            size: object + 24,
            version: object + 28,
            element: 0,
        };
        m.w64(layout.items, array).unwrap();
        m.w32(layout.version, 41).unwrap();
        m.w32(layout.size, 1).unwrap();
        let original = m.r64(array + 32).unwrap();
        layout.resize(&self.guest, &mut m, 0).unwrap();
        assert_eq!(m.r32(layout.size).unwrap(), 0);
        layout.resize(&self.guest, &mut m, 1).unwrap();
        assert_eq!(m.r64(layout.items).unwrap(), array);
        assert_eq!(m.r32(layout.version).unwrap(), 41);
        assert_eq!(m.r64(array + 32).unwrap(), original);
        assert!(layout.resize(&self.guest, &mut m, -1).is_err());
        assert!(layout.resize(&self.guest, &mut m, 2).is_err());
        assert_eq!(m.r32(layout.size).unwrap(), 1);
        let elem = vm.builtin("System.Int64");
        let mut ty = vm.builtin("System.Collections.Generic.List`1");
        ty.generic_args = vec![elem.clone()].into();
        let list = vm.new_list(&ty, vec![]).unwrap();
        vm.list_assign(list, vec![Value::I64(-313)]).unwrap();
        layout.publish(self, &mut m, vm, list, &elem).unwrap();
        assert_eq!(m.r64(array + 32).unwrap() as i64, -313);
        let input = vm.new_list(&ty, vec![]).unwrap();
        layout.read_values(self, &mut m, vm, input, &elem).unwrap();
        assert!(matches!(
            vm.list_values(input).unwrap().as_slice(),
            [Value::I64(-313)]
        ));
        m.w32(layout.size, 2).unwrap();
        assert!(layout.read_values(self, &mut m, vm, input, &elem).is_err());
        m.w32(layout.size, 0).unwrap();
        let empty = vm.new_list(&ty, vec![]).unwrap();
        layout.read_values(self, &mut m, vm, empty, &elem).unwrap();
        assert!(vm.list_values(empty).unwrap().is_empty());
        assert_eq!(m.r32(layout.version).unwrap(), 42);
        m.w64(array + 32, original).unwrap();
        m.dealloc(object);
    }
}
