// SPDX-License-Identifier: MPL-2.0
//! Built-in camera messages. Script callbacks can render another camera
//! synchronously, so never hold a world/graphics lock across a managed call.
use super::*;
use crate::native::bind::{renderer, rendertexture, uir::intermediate};
use crate::native::{lifecycle, render::static_world};

#[derive(Default)]
pub(crate) struct Cameras {
    pub current: Option<i32>,
    pub(super) exact_surface_geometry: bool,
    pub(super) exact_physical_lens: bool,
    active: Vec<i32>,
    pub(crate) sort_2017: super::sorting_2017::History,
    pub(crate) culling_2017: super::culling_2017::CullingState,
}
impl Cameras {
    fn enter(&mut self, camera: i32) -> R<Option<i32>> {
        if self.active.contains(&camera) || self.active.len() >= 32 {
            return Err(host("Camera.Render: recursive camera pass"));
        }
        self.active.push(camera);
        Ok(self.current.replace(camera))
    }
    fn leave(&mut self, previous: Option<i32>) {
        self.active.pop();
        self.current = previous;
    }
}

pub(crate) struct Pass<'a> {
    e: &'a Engine,
    camera: i32,
    previous: Option<i32>,
    previous_target: Option<i32>,
    view_projection_2017: Option<Mat4>,
    ui_nodes: Option<intermediate::Batch>,
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        if let Ok(mut gfx) = self.e.gfx() {
            gfx.cameras.leave(self.previous);
            gfx.set_active_render_texture(self.previous_target);
        }
    }
}

impl<'a> Pass<'a> {
    pub(crate) fn begin(
        e: &'a Engine,
        vm: &mut Runtime,
        camera: i32,
        target: Option<i32>,
    ) -> R<Self> {
        let (previous, previous_target) = {
            let mut gfx = e.gfx()?;
            (gfx.cameras.enter(camera)?, gfx.active_render_texture)
        };
        let mut pass = Self {
            e,
            camera,
            previous,
            previous_target,
            view_projection_2017: None,
            ui_nodes: None,
        };
        rendertexture::bind_target(e, target)?;
        pass.message(vm, "OnPreCull")?;
        pass.ui_nodes = intermediate::collect(e, vm, camera)?;
        // Retail 34A238/34D75B sample the camera after pre-cull
        // and before rendering. This does not advance on query.
        if super::sorting_2017::active(e) {
            super::culling_2017::update_velocity(e, camera)?;
        }
        let listeners = lifecycle::receivers(e, vm, "OnWillRenderObject")?;
        if !listeners.is_empty() {
            let (fields, _) = props::component_fields(e, camera)?;
            let mask = static_world::mask_value(&fields, "m_CullingMask");
            let v = view(e, camera)?;
            let clip = culling(&fields, &v);
            for id in listeners {
                if !lifecycle::receives(e, id)? {
                    continue;
                }
                let renderer = {
                    let w = e.world()?;
                    let go = w.go(w.owner(id)?)?;
                    if !static_world::layer_matches(mask, go.layer) {
                        continue;
                    }
                    go.components.iter().copied().find(|r|w.objects.get(r).is_some_and(|o|{
                        matches!(o.class,23|137|212) && matches!(&o.kind,Kind::Component(c) if c.fields.bool("m_Enabled").unwrap_or(c.enabled) && c.fields.bool("m_ForceRenderingOff")!=Some(true))
                    }))
                };
                let Some(r) = renderer else { continue };
                let sprite = e.world()?.obj(r)?.class == 212;
                if !sprite && renderer::renderer_mesh(e, vm, r)?.is_none() {
                    continue;
                }
                if !static_world::lod::outside(clip, renderer::world_bounds(e, vm, r)?) {
                    lifecycle::send(e, vm, id, "OnWillRenderObject")?;
                }
            }
        }
        pass.message(vm, "OnPreRender")?;
        if super::sorting_2017::active(e) {
            let v = view(e, camera)?;
            pass.view_projection_2017 = Some(super::sorting_2017::projection(e, v.projection)? * v.world_to_camera);
        }
        Ok(pass)
    }

    fn message(&self, vm: &mut Runtime, name: &str) -> R<()> {
        let owner = self.e.world()?.owner(self.camera)?;
        for id in lifecycle::receivers(self.e, vm, name)? {
            if lifecycle::receives(self.e, id)?
                && (name == "OnRenderObject" || self.e.world()?.owner(id)? == owner)
            {
                lifecycle::send(self.e, vm, id, name)?;
            }
        }
        Ok(())
    }
    pub(crate) fn finish(self, vm: &mut Runtime) -> R<()> {
        if let Some(matrix) = self.view_projection_2017 {
            super::sorting_2017::rendered(self.e, self.camera, matrix)?;
        }
        if let Some(batch) = &self.ui_nodes {
            batch.draw(self.e, vm, self.camera)?;
        }
        self.message(vm, "OnRenderObject")?;
        self.message(vm, "OnPostRender")
    }
}

#[test]
fn nested_pass_restores_setup_current_and_rejects_cycles() {
    let mut c = Cameras {
        current: Some(9),
        ..Default::default()
    };
    let old = c.enter(1).unwrap();
    let parent = c.enter(2).unwrap();
    assert!(c.enter(1).is_err());
    assert_eq!(c.current, Some(2));
    c.leave(parent);
    assert_eq!(c.current, Some(1));
    c.leave(old);
    assert_eq!(c.current, Some(9));
}

#[test]
#[ignore = "compile tests/fixtures/CameraPass.cs as CAMERA_PASS_HARNESS first"]
fn managed_camera_to_texture() -> anyhow::Result<()> {
    use crate::managed::Value as Field;
    use crate::native::{
        bind::{core, material},
        gfx::{MaterialData, MeshData, SubMesh},
        session,
        world::{Component, Script},
    };
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(std::env::var("CAMERA_PASS_HARNESS")?)?)?;
    let e = session::empty_engine("2018.2.21f1", [320, 200]);
    super::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Synthetic", "Synthetic.unity", 0);
    e.world()?.active_scene = scene;
    let go = core::create_game_object(&e, &mut vm, None, "Pass", false)?;
    let add = |vm: &mut Runtime, class, name: &str| -> R<_> {
        let ty = vm.find_type(asm, name)?;
        let obj = vm.new_object(&ty)?;
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let kind = if class == 114 {
            Kind::Script(Script {
                go: Some(go),
                started: true,
                awoken: true,
                enable_called: true,
                enabled: true,
                ..Default::default()
            })
        } else {
            Kind::Component(Component {
                go,
                enabled: true,
                file: None,
                fields: Default::default(),
            })
        };
        w.insert(vm, id, obj, class, ty, name.into(), kind)?;
        w.go_mut(go)?.components.push(id);
        Ok((id, Value::Object(obj)))
    };
    let (camera, wrapper) = add(&mut vm, 20, C)?;
    let (_, previous) = add(&mut vm, 20, C)?;
    let (filter, _) = add(&mut vm, 33, "UnityEngine.MeshFilter")?;
    let (rid, renderer_obj) = add(&mut vm, 23, "UnityEngine.MeshRenderer")?;
    let (_, script) = add(&mut vm, 114, "UnityEngine.Probe")?;
    let script = script.as_object()?;
    let asset = |vm: &mut Runtime, name: &str, class, fields| -> R<_> {
        let ty = vm.find_type(asm, name)?;
        let obj = vm.new_object(&ty)?;
        let id = material::new_asset(&e, vm, obj, class, name, fields)?;
        Ok((id, Value::Object(obj)))
    };
    let (target, rt) = asset(
        &mut vm,
        "UnityEngine.RenderTexture",
        84,
        rendertexture::defaults(32, 32),
    )?;
    let (mid, mesh) = asset(&mut vm, "UnityEngine.Mesh", 43, Default::default())?;
    let (mat, _) = asset(&mut vm, "UnityEngine.Material", 21, Default::default())?;
    props::set_object(&e, filter, "m_Mesh", &mesh)?;
    props::set_object(&e, camera, "m_TargetTexture", &rt)?;
    renderer::set_shared(&e, rid, &[Some(mat)])?;
    let mut data = MeshData {
        positions: vec![
            Vec3::new(-1., -1., 2.),
            Vec3::new(0., 1., 2.),
            Vec3::new(1., -1., 2.),
        ],
        submeshes: vec![SubMesh {
            indices: vec![0, 1, 2],
            ..Default::default()
        }],
        ..Default::default()
    };
    data.recalculate_bounds();
    e.gfx()?.store_mesh(mid, data);
    let mut m = MaterialData::default();
    m.colors.insert("_Color".into(), Vec4::new(1., 0., 0., 1.));
    e.gfx()?.materials.insert(mat, std::sync::Arc::new(m));
    let setup = vm.find_method(asm, C, "SetupCurrent", 1)?;
    let render = vm.find_method(asm, C, "Render", 0)?;
    let current = vm.find_method(asm, C, "get_current", 0)?;
    vm.invoke(setup, &[previous.clone()])?;
    for (mask, expected) in [(-1, 12345), (0, 1345)] {
        props::update_fields(&e, camera, |f| {
            props::set_field(f, "m_CullingMask", Field::Int(mask));
            props::set_field(f, "m_ClearFlags", Field::Int(2));
        })?;
        vm.invoke(render.clone(), &[wrapper.clone()])?;
        assert_eq!(vm.get_field(script, "order")?.as_i32()?, expected);
        assert_eq!(
            vm.get_field(script, "seen")?.as_object()?,
            wrapper.as_object()?
        );
        assert_eq!(
            vm.invoke(current.clone(), &[])?.unwrap().as_object()?,
            previous.as_object()?
        );
        let g = e.gfx()?;
        assert_eq!(g.active_render_texture, None);
        let rgba = &g.textures[&target].rgba;
        let i = 4 * (16 * 32 + 16);
        assert_eq!(&rgba[i..i + 4] == [255, 0, 0, 255], mask != 0);
    }
    // The same planar renderer straddles two adjacent probe volumes. Check
    // the actual managed List<ReflectionProbeBlendInfo>, including identity.
    renderer::install(&mut vm, &e);
    let mut probes = Vec::new();
    for x in [-0.5, 1.5] {
        let (pid, probe) = add(&mut vm, 215, "UnityEngine.ReflectionProbe")?;
        let (_, cube) = asset(&mut vm, "UnityEngine.Cubemap", 89, Default::default())?;
        props::update_fields(&e, pid, |f| {
            props::set_field(f, "m_Mode", Field::Int(2));
            props::set_field(f, "m_BoxOffset", Field::Floats(vec![x, 0., 2.]));
            props::set_field(f, "m_BoxSize", Field::Floats(vec![2., 4., 4.]));
        })?;
        props::set_object(&e, pid, "m_CustomBakedTexture", &cube)?;
        probes.push(probe);
    }
    let weight = vm.find_method(asm, "UnityEngine.Renderer", "Weight", 1)?;
    let result = vm
        .invoke(weight, &[renderer_obj, probes[0].clone()])?
        .unwrap();
    assert_eq!(result.as_f32()?, 0.75);
    Ok(())
}

#[test]
#[ignore = "compile tests/fixtures/CameraPass.cs as CAMERA_PASS_HARNESS first"]
fn managed_environment_republishes_cubemap_and_shader_inputs() -> anyhow::Result<()> {
    use crate::managed::Value as Field;
    use crate::native::{
        bind::{auto, extras, indirect, material, sh},
        gfx::{MaterialData, TexEnv},
        session,
    };
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(std::env::var("CAMERA_PASS_HARNESS")?)?)?;
    let e = session::empty_engine("2018.2.21f1", [320, 200]);
    material::install(&mut vm, &e);
    indirect::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Sky", "Sky.unity", 0);
    e.world()?.active_scene = scene;
    let cube = "UnityEngine.Cubemap";
    let t = vm.find_type(asm, cube)?;
    let obj = Value::Object(vm.new_object(&t)?);
    let create = vm.find_method(asm, cube, "Internal_Create", 5)?;
    vm.invoke(
        create,
        &[
            obj.clone(),
            Value::I32(1),
            Value::I32(4),
            Value::I32(0),
            Value::I32(0),
        ],
    )?;
    let id = e.world()?.id(&obj)?;
    let t = vm.find_type(asm, "UnityEngine.Material")?;
    let mat = vm.new_object(&t)?;
    let mid = material::new_asset(&e, &mut vm, mat, 21, "Sky", Default::default())?;
    let mut data = MaterialData::default();
    data.textures.insert(
        "_Tex".into(),
        TexEnv {
            texture: Some(id),
            scale: glam::Vec2::ONE,
            offset: glam::Vec2::ZERO,
        },
    );
    e.gfx()?.materials.insert(mid, std::sync::Arc::new(data));
    let rs = "UnityEngine.RenderSettings";
    auto::static_fields(&e, rs)?;
    auto::store(
        &e,
        rs,
        None,
        "m_SkyboxMaterial",
        Field::PPtr(crate::PPtr {
            file_id: props::INSTANCE_FILE,
            path_id: mid.into(),
        }),
    )?;
    let update = vm.find_method(asm, "UnityEngine.DynamicGI", "UpdateEnvironment", 0)?;
    let fill = vm.find_method(asm, cube, "Fill", 2)?;
    for (rev, color) in [(1, Vec3::X), (2, Vec3::Y)] {
        vm.invoke(
            fill.clone(),
            &[obj.clone(), Value::F32(color.x), Value::F32(color.y)],
        )?;
        assert_eq!(e.gfx()?.texture_updates.get(&id), Some(&rev));
        let old = extras::ambient_sh(&e)?;
        vm.invoke(update.clone(), &[])?;
        assert_eq!(extras::ambient_sh(&e)?, old);
        indirect::frame(&e)?;
        let new = extras::ambient_sh(&e)?;
        assert!(Vec3::from_array(sh::evaluate(&new, Vec3::X)).abs_diff_eq(color, 1e-4));
    }
    let t = vm.find_type(asm, "UnityEngine.RenderTexture")?;
    let rt = vm.new_object(&t)?;
    let target = material::new_asset(&e, &mut vm, rt, 84, "RT", rendertexture::defaults(32, 16))?;
    let feed = vm.find_method(asm, "UnityEngine.Shader", "Feed", 3)?;
    let rt_key = e.gfx()?.property_id("uReflection");
    let wave_key = e.gfx()?.property_id("uAmplitudes");
    vm.invoke(
        feed,
        &[Value::I32(rt_key), Value::Object(rt), Value::I32(wave_key)],
    )?;
    assert_eq!(e.gfx()?.global_textures.get("uReflection"), Some(&target));
    assert_eq!(e.gfx()?.global_arrays["uAmplitudes"], [4., 3.]);
    Ok(())
}
