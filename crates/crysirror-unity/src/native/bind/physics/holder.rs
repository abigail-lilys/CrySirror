// SPDX-License-Identifier: MPL-2.0
//! Collider.GetGeometry<T> uses a tagged union. 2023.2 through 6000.2
//! expose the tag separately. From 6000.3 it occupies the reserved word
//! of T (Linux 6000.7 PhysXGeometryHolderExtension at 0x22aa410).
use super::*;
use crate::native::world::Kind;

const HOLDER: &str = "UnityEngine.LowLevelPhysics.GeometryHolder";
const EXT: &str = "UnityEngine.LowLevelPhysics.PhysXGeometryHolderExtension";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2023, 2) {
        return;
    }
    let Ok(ty) = e.managed_type(vm, HOLDER) else {
        return;
    };
    let (owner, name, arity, is_static) = if e.since(6000, 3) {
        (EXT, "GetGeometryHolder", 1, true)
    } else {
        (COL, "get_GeometryHolder", 0, false)
    };
    #[cfg(test)]
    super::super::inventory::accessor(
        vm,
        ty.assembly,
        owner,
        if is_static {
            "GetGeometryHolder_Injected"
        } else {
            "get_GeometryHolder_Injected"
        },
        2,
        true,
        "primitive-geometry",
    );
    on(vm, e, owner, &[name], arity, is_static, move |e, vm, a| {
        let shape = {
            let w = e.world()?;
            let id = w.id(&a[0])?;
            let obj = w.obj(id)?;
            let Kind::Component(c) = &obj.kind else {
                return Err(host("Collider expected"));
            };
            if !c.fields.bool("m_Enabled").unwrap_or(c.enabled) || !w.active_in_hierarchy(c.go) {
                None
            } else if matches!(obj.class, 65 | 135 | 136 | 143) {
                let tr = w.transform_of(c.go)?;
                Some(
                    geometry::primitive_desc(
                        obj.class,
                        &c.fields,
                        w.world_matrix(tr)?,
                        w.world_rotation(tr)?,
                    )?
                    .0,
                )
            } else {
                return Err(host(format!(
                    "GeometryHolder: unsupported collider class {}",
                    obj.class
                )));
            }
        };
        let len = vm
            .unmanaged_size(&ty)?
            .ok_or_else(|| host("non-blittable GeometryHolder"))?;
        let mut bytes = vec![0u8; len];
        if bytes.len() < 16 {
            return Err(host("short GeometryHolder layout"));
        }
        let (tag, data) = match shape {
            None => (-1i32, Vec3::ZERO),
            Some(Shape::Cuboid { half_extents }) => (3, half_extents),
            Some(Shape::Ball { radius }) => (0, Vec3::new(radius, 0., 0.)),
            Some(Shape::Capsule {
                radius,
                half_height,
            }) => (2, Vec3::new(radius, half_height, 0.)),
            _ => return Err(host("unsupported GeometryHolder shape")),
        };
        bytes[..4].copy_from_slice(&tag.to_le_bytes());
        for (word, n) in bytes[4..16].chunks_exact_mut(4).zip(data.to_array()) {
            word.copy_from_slice(&n.to_le_bytes());
        }
        Ok(Some(vm.native_value_from_image(&ty, &bytes).map_err(
            |err| host(format!("GeometryHolder decode ({len} bytes): {err}")),
        )?))
    });
}

#[test]
#[ignore = "original Unity 2023.2+ Linux PhysicsModule"]
fn original_collider_geometry() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for lib in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{lib}.dll"));
        if path.exists() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let ph = vm.load_assembly(&fs::read(dir.join("UnityEngine.PhysicsModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [160, 90], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Colliders", "colliders.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "actor", false)?;
    let tr = e.world()?.transform_of(go)?;
    e.world()?.tr_mut(tr)?.scale = Vec3::new(2., 4., 1.);
    let modern = e.since(6000, 3);
    let getter = if modern {
        vm.find_method(ph, EXT, "GetGeometryHolder", 1)?
    } else {
        vm.find_method(ph, COL, "get_GeometryHolder", 0)?
    };
    let holder = vm.find_type(ph, HOLDER)?;
    for (name, tag, values) in [
        ("Box", 3i32, &[1f32, 2., 0.5][..]),
        ("Sphere", 0, &[2.][..]),
        ("Capsule", 2, &[1., 3.][..]),
    ] {
        let ty = vm.find_type(ph, &format!("UnityEngine.{name}Collider"))?;
        let id = bind::core::add_component(&e, &mut vm, go, &ty)
            .with_context(|| format!("attaching {name}"))?;
        let object = e.world()?.wrapper(id)?;
        let raw = vm
            .invoke(getter.clone(), std::slice::from_ref(&object))?
            .unwrap();
        let image = vm
            .native_value_image(&holder, &raw)
            .context("reading tagged geometry bytes")?;
        assert_eq!(&image[..4], &tag.to_le_bytes());
        let data: Vec<u8> = values.iter().flat_map(|n| n.to_le_bytes()).collect();
        assert_eq!(&image[4..4 + data.len()], data.as_slice(), "{name}");
        let mut get = vm.find_method(ph, COL, "GetGeometry", 0)?;
        let gt = vm.find_type(ph, &format!("UnityEngine.LowLevelPhysics.{name}Geometry"))?;
        get.method_args = vec![gt.clone()].into();
        let value = vm
            .invoke(get.clone(), std::slice::from_ref(&object))
            .with_context(|| format!("GetGeometry<{name}>"))?
            .unwrap();
        let bytes = vm
            .native_value_image(&gt, &value)
            .with_context(|| format!("reading GetGeometry<{name}> return {value:?}"))?;
        let start = if modern { 4 } else { 0 };
        assert_eq!(&bytes[start..start + data.len()], data.as_slice(), "{name}");
        let set = vm.find_method(ph, COL, "set_enabled", 1)?;
        vm.invoke(set, &[object.clone(), Value::I32(0)])
            .context("disabling shape")?;
        let raw = vm
            .invoke(getter.clone(), std::slice::from_ref(&object))?
            .unwrap();
        assert_eq!(
            &vm.native_value_image(&holder, &raw)?[..4],
            &(-1i32).to_le_bytes()
        );
        let err = vm.invoke(get, &[object]).unwrap_err().to_string();
        assert!(err.contains("InvalidOperationException"), "{err}");
    }
    Ok(())
}
