// SPDX-License-Identifier: MPL-2.0
//! CLR -> guest managed callbacks taking one-dimensional blittable arrays.
use super::*;

pub(super) struct Buffer {
    array: ObjectRef,
    ty: TypeHandle,
    data: u64,
    size: usize,
}

impl Buffer {
    pub(super) fn send(
        bridge: &GuestBridge,
        m: &mut Machine,
        vm: &mut Runtime,
        value: &Value,
        ty: TypeHandle,
        size: usize,
    ) -> Res<(u64, Self)> {
        let array = clr(value.as_object())?;
        let handle = bridge.managed.borrow().handle(array);
        let raw = match handle {
            Some(handle) => bridge.guest.target(m, handle)?,
            None => {
                let class = bridge.class_for(m, vm, &ty)?;
                let (dims, _) = clr(vm.native_array_image(value, &ty))?;
                let [count] = dims else {
                    return Err(Stop::Error("vector argument has wrong rank".into()));
                };
                let raw = bridge.guest.new_array(m, class, *count as u64)?;
                // Share the same managed identity on all occurrences, including
                // when the guest keeps the array beyond the end of the call.
                bridge.remember_managed(m, array, raw)?;
                raw
            }
        };
        let (data, length, stride) = bridge.guest.array(m, raw)?;
        let (dims, image) = clr(vm.native_array_image(value, &ty))?;
        if dims != [length as usize] || stride != size as u64 || size == 0 {
            return Err(Stop::Error("callback array layout mismatch".into()));
        }
        if !image.is_empty() {
            m.write(data, &image)?;
        }
        Ok((
            raw,
            Self {
                array,
                ty,
                data,
                size,
            },
        ))
    }

    pub(super) fn publish(self, m: &mut Machine, vm: &mut Runtime) -> Res<()> {
        let Self {
            array,
            ty,
            data,
            size,
        } = self;
        let (_, original) = clr(vm.native_array_image(&Value::Object(array), &ty))?;
        if original.is_empty() {
            return Ok(());
        }
        let image = m.read(data, original.len())?;
        if image == *original {
            return Ok(());
        }
        drop(original);
        for (index, element) in image.chunks_exact(size).enumerate() {
            let value = clr(vm.native_value_from_image(&ty, element))?;
            clr(vm.write_byref(&ManagedByRef::ArrayElement { array, index }, value))?;
        }
        Ok(())
    }
}

#[test]
#[ignore = "requires Win64 2020.3 IL2CPP metadata and player"]
fn original_guest_win64_callback_arrays() -> Res<()> {
    let (mut vm, b, _) = crate::player_il2cpp::installed::boot()?;
    let _active = ActiveGuard::enter(&b);
    let math = find(&vm, "UnityEngine.Mathf").unwrap();
    let scalar = vm.builtin("System.Single");
    let input = Value::Object(clr(vm.new_array(
        scalar,
        vec![Value::F32(-3.5), Value::F32(9.), Value::F32(2.)],
    ))?);
    for (name, expected) in [("Min", -3.5), ("Max", 9.)] {
        let method = clr(vm.find_method(math.assembly, "UnityEngine.Mathf", name, 1))?;
        let out = clr(b.invoke_guest_from_clr(&mut vm, &method, std::slice::from_ref(&input)))?;
        assert_eq!(out, Some(Value::F32(expected)));
    }

    let utility = find(&vm, "UnityEngine.GeometryUtility").unwrap();
    let plane = find(&vm, "UnityEngine.Plane").unwrap();
    let matrix = find(&vm, "UnityEngine.Matrix4x4").unwrap();
    let array_type = clr(vm.sz_array_type(&plane))?;
    let method = clr(vm.find_method_by_signature(
        &utility,
        "CalculateFrustumPlanes",
        &[matrix, array_type],
    ))?;
    let matrix = clr(b.engine.layouts.new_mat4(&mut vm, glam::Mat4::IDENTITY))?;
    let empty = clr(vm.default_value(&plane))?;
    let output = Value::Object(clr(vm.new_array(plane.clone(), vec![empty.clone(); 6]))?);
    let args = [matrix.clone(), output.clone()];
    assert!(clr(b.invoke_guest_from_clr(&mut vm, &method, &args))?.is_none());
    let (_, bytes) = clr(vm.native_array_image(&output, &plane))?;
    assert_eq!(bytes.len(), 6 * 16);
    for (i, row) in bytes.chunks_exact(16).enumerate() {
        let mut expected = [0f32, 0., 0., 1.];
        expected[i / 2] = if i % 2 == 0 { 1. } else { -1. };
        let actual = std::array::from_fn::<_, 4, _>(|j| {
            f32::from_le_bytes(row[4 * j..4 * j + 4].try_into().unwrap())
        });
        assert_eq!(actual, expected, "plane {i}");
    }
    drop(bytes);
    let short = Value::Object(clr(vm.new_array(plane, vec![empty; 5]))?);
    let args = [matrix, short.clone()];
    let before = clr(vm.array_values(&short))?;
    let result = b.invoke_guest_from_clr(&mut vm, &method, &args);
    assert!(
        matches!(&result,Err(ClrError::Managed {type_name,..}) if type_name.ends_with("ArgumentException")),
        "{result:?}"
    );
    assert_eq!(clr(vm.array_values(&short))?, before);
    Ok(())
}
