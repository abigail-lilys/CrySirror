// SPDX-License-Identifier: MPL-2.0
//! Experimental VFX uses a frame-wide request for Camera.main. This predates
//! the per-camera PrepareCamera / ProcessCameraCommand interface in 2019.3.
use super::spawner::manager;
use super::*;

#[derive(Default)]
pub(super) struct Buffers {
    main: Option<i32>,
    needed: i32,
    // Instance IDs, not strong references. The player retains each slot until
    // overwritten or cleared, independently of this frame's request bits.
    textures: [Option<i32>; 3],
}

impl Buffers {
    fn requested(&self, camera: i32) -> i32 {
        if self.main == Some(camera) {
            self.needed
        } else {
            0
        }
    }

    fn set(&mut self, camera: i32, kind: i32, texture: Option<i32>) -> Result<(), i32> {
        if self.main != Some(camera) {
            return Ok(());
        }
        let slot = match kind {
            1 => 0, // depth
            2 => 1, // color
            4 => 2, // normal
            other => return Err(other),
        };
        self.textures[slot] = texture;
        Ok(())
    }
}

// 2019.1.15f1 Win64 RVA 273f02: sample once before simulation, including
// effects with a paused clock. Later tag or property edits apply next frame.
pub(super) fn prepare(e: &Engine, vm: &mut Runtime, enabled: &[i32]) -> R<()> {
    let main = super::super::camera::main_id(e)?;
    let mut needed = 0;
    for &component in enabled {
        if let Some(asset) = props::object_id(e, vm, component, "m_Asset")? {
            needed |= props::with_fields(e, asset, |fields, _| {
                fields
                    .fields("m_Infos")?
                    .fields("m_Expressions")?
                    .int("m_NeededMainCameraBuffers")
            })?
            .unwrap_or_default() as i32;
        }
    }
    let mut state = manager(e)?;
    state.buffers.main = main;
    state.buffers.needed = needed;
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let ty = owner!(e, "VFXManager");
    on(vm, e, ty, &["IsCameraBufferNeeded"], 1, true, |e, _, a| {
        let camera = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(manager(e)?.buffers.requested(camera))))
    });
    on(vm, e, ty, &["SetCameraBuffer"], 7, true, |e, _, a| {
        let (camera, texture) = {
            let w = e.world()?;
            (w.id(&a[0])?, w.try_id(&a[2]))
        };
        // RVA 2736e0 stores only Texture.GetInstanceID(), not a crop of
        // the texture. Invalid flags produce a diagnostic without mutation.
        let result = manager(e)?.buffers.set(camera, a[1].as_i32()?, texture);
        if let Err(kind) = result {
            e.warn(format!(
                "Invalid value for bufferType: {kind:x}. One and only one type bit should be set"
            ));
        }
        Ok(None)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    #[test]
    fn buffers_accept_single_slots_and_preserve_unrelated_ids() {
        let mut state = Buffers {
            main: Some(16),
            needed: 5,
            ..Default::default()
        };
        assert_eq!(state.requested(16), 5);
        assert_eq!(state.requested(17), 0);
        for i in 0..3 {
            state.set(16, 1 << i, Some(161 + i)).unwrap();
        }
        for invalid in [0, 3, 5, 6, 7, 8, 9, -1, i32::MIN] {
            assert_eq!(state.set(16, invalid, None), Err(invalid));
            assert_eq!(state.set(17, invalid, None), Ok(()));
        }
        state.set(17, 1, None).unwrap();
        state.set(16, 2, None).unwrap();
        assert_eq!(state.textures, [Some(161), None, Some(163)]);
    }

    #[test]
    #[ignore = "requires Unity 2019.1 or 2019.2 Mono framework DLLs"]
    fn original_experimental_camera_buffers() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        assert!(experimental(&version));
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "mscorlib",
            "netstandard",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.CoreModule",
            "UnityEngine.VFXModule",
        ] {
            let file = dir.join(format!("{module}.dll"));
            if file.exists() {
                vm.load_assembly(&std::fs::read(file)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [640, 360], Some(19));
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Buffers", "Buffers.unity", 0);
        e.world()?.scene_mut(scene).unwrap().loaded = true;
        e.world()?.active_scene = scene;
        let camera = e.managed_type(&vm, "UnityEngine.Camera")?;
        let mut add_camera = |name| -> anyhow::Result<_> {
            let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
            let id = bind::core::add_component(&e, &mut vm, go, &camera)?;
            Ok((go, e.world()?.wrapper(id)?))
        };
        let (first, a) = add_camera("a")?;
        let (second, b) = add_camera("b")?;
        e.world()?.go_mut(first)?.tag = "MainCamera".into();

        let fx = owner!(e, "VisualEffect");
        let man = owner!(e, "VFXManager");
        let ty = e.managed_type(&vm, fx)?;
        let graph = e.managed_type(&vm, owner!(e, "VisualEffectAsset"))?;
        let mut effects = vec![];
        for mask in [5, 2] {
            let go = bind::core::create_game_object(&e, &mut vm, None, "fx", false)?;
            let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
            let obj = e.world()?.wrapper(id)?;
            let handle = vm.new_object(&graph)?;
            let _root = vm.root(handle)?;
            let expr = Fields(vec![("m_NeededMainCameraBuffers".into(), Field::Int(mask))]);
            let info = Fields(vec![("m_Expressions".into(), Field::Struct(expr))]);
            let fields = Fields(vec![("m_Infos".into(), Field::Struct(info))]);
            bind::material::new_asset(&e, &mut vm, handle, 2058629509, "fx", fields)?;
            let setter = vm.find_method(ty.assembly, fx, "set_visualEffectAsset", 1)?;
            vm.invoke(setter, &[obj.clone(), Value::Object(handle)])?;
            let pause = vm.find_method(ty.assembly, fx, "set_pause", 1)?;
            vm.invoke(pause, &[obj.clone(), Value::I32(1)])?;
            effects.push((go, obj));
        }
        // Exercise the original getter with the renderer publication
        // boundary isolated from GPU execution. The effects are paused.
        let culled = vm.find_method(ty.assembly, fx, "get_culled", 0)?;
        let read = |vm: &mut Runtime, i: usize| {
            vm.invoke(culled.clone(), std::slice::from_ref(&effects[i].1))
        };
        assert_eq!(read(&mut vm, 0)?, Some(Value::I32(1)));
        let renderer = e.managed_type(&vm, owner!(e, "VFXRenderer"))?;
        let rid = bind::core::add_component(&e, &mut vm, effects[0].0, &renderer)?;
        assert_eq!(e.world()?.obj(rid)?.class, 73398921);
        assert_eq!(read(&mut vm, 0)?, Some(Value::I32(1)));
        e.gfx()?.visible_world.insert(rid);
        assert_eq!(read(&mut vm, 0)?, Some(Value::I32(0)));
        assert_eq!(read(&mut vm, 1)?, Some(Value::I32(1)));
        let other = bind::core::add_component(&e, &mut vm, effects[1].0, &renderer)?;
        {
            let mut gfx = e.gfx()?;
            gfx.visible_world.remove(&rid);
            gfx.visible_world.insert(other);
        }
        assert_eq!(read(&mut vm, 0)?, Some(Value::I32(1)));
        assert_eq!(read(&mut vm, 1)?, Some(Value::I32(0)));
        e.gfx()?.visible_world.remove(&other);

        let request = |vm: &mut Runtime, cam: &Value| {
            vm.invoke_static(
                ty.assembly,
                man,
                "IsCameraBufferNeeded",
                std::slice::from_ref(cam),
            )
        };
        assert_eq!(request(&mut vm, &a)?, Some(Value::I32(0)));
        spawner::frame(&e, &mut vm)?;
        assert_eq!(request(&mut vm, &a)?, Some(Value::I32(7)));
        assert_eq!(request(&mut vm, &b)?, Some(Value::I32(0)));
        assert!(
            request(&mut vm, &Value::Null)
                .unwrap_err()
                .to_string()
                .contains("NullReferenceException")
        );
        let texture = e.managed_type(&vm, "UnityEngine.Texture2D")?;
        let tex = vm.new_object(&texture)?;
        let _root = vm.root(tex)?;
        bind::material::new_asset(&e, &mut vm, tex, 28, "color", Fields::default())?;
        let id = e.world()?.id(&Value::Object(tex))?;
        let set = |vm: &mut Runtime, cam: &Value, kind, tex| {
            vm.invoke_static(
                ty.assembly,
                man,
                "SetCameraBuffer",
                &[
                    cam.clone(),
                    Value::I32(kind),
                    tex,
                    Value::I32(10),
                    Value::I32(20),
                    Value::I32(30),
                    Value::I32(40),
                ],
            )
        };
        for bit in [1, 2, 4] {
            set(&mut vm, &a, bit, Value::Object(tex))?;
        }
        set(&mut vm, &b, 4, Value::Null)?;
        set(&mut vm, &a, 3, Value::Null)?;
        assert_eq!(manager(&e)?.buffers.textures, [Some(id); 3]);
        set(&mut vm, &a, 2, Value::Null)?;
        assert_eq!(manager(&e)?.buffers.textures, [Some(id), None, Some(id)]);
        let disable = vm.find_method(camera.assembly, "UnityEngine.Behaviour", "set_enabled", 1)?;
        vm.invoke(disable, &[effects[1].1.clone(), Value::I32(0)])?;
        e.world()?.go_mut(first)?.tag = "Untagged".into();
        e.world()?.go_mut(second)?.tag = "MainCamera".into();
        assert_eq!(request(&mut vm, &a)?, Some(Value::I32(7)));
        spawner::frame(&e, &mut vm)?;
        assert_eq!(request(&mut vm, &a)?, Some(Value::I32(0)));
        assert_eq!(request(&mut vm, &b)?, Some(Value::I32(5)));
        let inactive = vm.find_method(camera.assembly, "UnityEngine.GameObject", "SetActive", 1)?;
        let go = e.world()?.wrapper(effects[0].0)?;
        vm.invoke(inactive, &[go, Value::I32(0)])?;
        spawner::frame(&e, &mut vm)?;
        assert_eq!(request(&mut vm, &b)?, Some(Value::I32(0)));
        Ok(())
    }
}
