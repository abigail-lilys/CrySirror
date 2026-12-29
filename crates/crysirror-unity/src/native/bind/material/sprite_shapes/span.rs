// SPDX-License-Identifier: MPL-2.0
//! The returned span borrows the outline until it changes or the sprite dies.
use super::{SP, ensure, path};
use crate::native::{
    Shared,
    bind::props::{self, mono6},
    host,
};
use crysirror_dotnet::clr::{Runtime, Value, metadata::TypeSig, runtime::MethodKey};

const GET: &str = "GetPhysicsOutlineSpanImpl_Injected";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Some(asm) = vm.assemblies().find_map(|(i, a)| {
        (a.name == "UnityEngine.CoreModule" && mono6::verified_linux_core(e, a.module_version_id))
            .then_some(i)
    }) else {
        return;
    };
    let Ok(sprite) = vm.find_type(asm, SP) else {
        return;
    };
    let Ok(method) = vm.find_method(asm, SP, GET, 3) else {
        return;
    };
    let Some(wrapper) = vm
        .assembly(asm)
        .and_then(|a| a.method(method.token))
        .ok()
        .and_then(|m| m.signature.params.get(2))
        .cloned()
    else {
        return;
    };
    let Some((param, span)) = crate::native::bind::managed_utf16::parameter(vm, asm, &wrapper)
    else {
        return;
    };
    let sig = [TypeSig::I, TypeSig::I4, param];
    if vm.has_any_binding(SP, GET, 3, true)
        || !vm
            .find_method(asm, SP, GET, 3)
            .and_then(|h| vm.assembly(asm)?.method(h.token))
            .is_ok_and(|d| d.owner == sprite.token && mono6::matches_call(d, &sig, &TypeSig::Void))
    {
        return;
    }
    let e = e.clone();
    vm.bind(
        MethodKey::new(
            SP,
            GET,
            &[
                "System.IntPtr",
                "System.Int32",
                "UnityEngine.Bindings.ManagedSpanWrapper&",
            ],
            true,
        ),
        move |vm, a| {
            let target = mono6::asset_receiver(&e, vm, &sprite, 213, &a[0])?;
            let id = e.world()?.id(&target)?;
            let index =
                usize::try_from(a[1].as_i32()?).map_err(|_| host("negative outline index"))?;
            let Value::ByRef(ref slot) = a[2] else {
                return Err(host("expected an outline span reference"));
            };
            let Value::Struct(mut out) = vm.read_byref(slot)? else {
                return Err(host("expected a span wrapper"));
            };
            if out.ty != span {
                return Err(host("unexpected outline span type"));
            }
            ensure(&e, id)?;
            let cached = e.gfx()?.sprites.outlines.get(&(id, index)).copied();
            let (ptr, n) = if let Some(view) = cached {
                view
            } else {
                let bytes = props::with_fields(&e, id, |f, _| {
                    let points = path(f, index)?;
                    let mut bytes = Vec::with_capacity(points.len() * 8);
                    for point in points {
                        let xy = props::floats(Some(point), 2)
                            .filter(|p| p.len() == 2)
                            .ok_or_else(|| host("invalid sprite physics vertex"))?;
                        for component in xy {
                            bytes.extend_from_slice(&component.to_le_bytes());
                        }
                    }
                    Ok::<_, crysirror_dotnet::clr::Error>(bytes)
                })??;
                if bytes.is_empty() {
                    (0, 0)
                } else {
                    let n = i32::try_from(bytes.len() / 8)
                        .map_err(|_| host("sprite outline too large"))?;
                    let ptr = vm.allocate_domain_storage(bytes.len(), 4)?;
                    if let Err(err) = vm.write_native(ptr, &bytes) {
                        vm.release_domain_storage(ptr)?;
                        return Err(err);
                    }
                    e.gfx()?.sprites.outlines.insert((id, index), (ptr, n));
                    (ptr, n)
                }
            };
            for (field, v) in out.fields.iter_mut() {
                let name = &vm.assembly(field.assembly)?.field(field.token)?.name;
                match (name.as_str(), v) {
                    ("begin", Value::NativeInt(p)) => *p = ptr as isize,
                    ("length", Value::I32(l)) => *l = n,
                    _ => return Err(host("unexpected outline span layout")),
                }
            }
            vm.write_byref(slot, Value::Struct(out))?;
            Ok(None)
        },
    );
}

#[test]
#[ignore = "requires 6000.7 original Mono assemblies"]
fn original_sprite_physics_outline_span() -> anyhow::Result<()> {
    use crate::managed::{Fields, Value as Field};
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let file = dir.join(name);
        if file.is_file() {
            vm.load_assembly(&fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, SP)?;
    let sprite = vm.new_object(&ty)?;
    let xy = [-2f32, 1., 4., 3., 0., -0.25];
    let data = Field::Array(
        xy.chunks_exact(2)
            .map(|p| Field::Floats(p.to_vec()))
            .collect(),
    );
    let fields = Fields(vec![(
        "m_PhysicsShape".to_owned(),
        Field::Array(vec![data]),
    )]);
    let id = bind::material::new_asset(&e, &mut vm, sprite, 213, "test", fields)?;
    let sprite = e.world()?.wrapper(id)?;
    let get = vm.find_method(asm, SP, "GetPhysicsOutline", 1)?;
    for _ in 0..2 {
        let value = vm
            .invoke(get.clone(), &[sprite.clone(), Value::I32(0)])?
            .unwrap();
        assert_eq!(
            vm.span_image(&value)?,
            xy.into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        );
        assert_eq!(e.gfx()?.sprites.outlines.len(), 1);
    }
    assert!(
        vm.invoke(get.clone(), &[sprite.clone(), Value::I32(1)])
            .is_err()
    );
    let set = vm.find_method(asm, SP, "OverridePhysicsOutlineCount", 1)?;
    vm.invoke(set, &[sprite.clone(), Value::I32(0)])?;
    assert!(e.gfx()?.sprites.outlines.is_empty());
    assert!(vm.invoke(get, &[sprite, Value::I32(0)]).is_err());
    Ok(())
}
