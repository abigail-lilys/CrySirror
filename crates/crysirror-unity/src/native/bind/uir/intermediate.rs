// SPDX-License-Identifier: MPL-2.0
//! UI Toolkit's camera render chain, Windows x64 2021.3.33f1.
//! UnityPlayer 217e80 -> c58a90 copies the caller's stack payload before
//! returning. c56e40 tests Add, Execute and Cleanup independently, and
//! truncates same-distance priority to 16 bits when building a draw node.
use super::{UTIL, uir};
use crate::native::{
    Engine, R, Shared,
    bind::{
        camera,
        player_buffer::{self, Buffer},
        props,
    },
    host,
    render::static_world,
};
use crysirror_dotnet::clr::{Runtime, Value, runtime::MethodKey};
use glam::{Mat4, Vec3};

pub(crate) struct Node {
    material: Option<i32>,
    transform: Mat4,
    bounds: (Vec3, Vec3),
    layer: i32,
    priority: i16,
    scene_mask: u64,
    flags: u32,
    payload: Vec<u8>,
}

pub(crate) struct Batch {
    assembly: usize,
    nodes: Vec<Node>,
}

const REGISTER: &str = "RegisterIntermediateRenderer_Injected";
const PARAMS: &[&str] = &[
    "UnityEngine.Camera",
    "UnityEngine.Material",
    "UnityEngine.Matrix4x4&",
    "UnityEngine.Bounds&",
    "System.Int32",
    "System.Int32",
    "System.Boolean",
    "System.Int32",
    "System.UInt64",
    "System.Int32",
    "System.IntPtr",
    "System.Int32",
];

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let e = e.clone();
    vm.bind(
        MethodKey::new(UTIL, REGISTER, PARAMS, true),
        move |vm, a| {
            let (camera, material) = {
                let w = e.world()?;
                let c = w.id(&a[0])?;
                let m = if a[1] == Value::Null {
                    None
                } else {
                    Some(w.id(&a[1])?)
                };
                if w.obj(c)?.class != camera::CLASS_CAMERA
                    || m.is_some_and(|id| {
                        !w.obj(id)
                            .is_ok_and(|o| o.class == crate::native::bind::material::CLASS_MATERIAL)
                    })
                {
                    return Err(host("UIR camera or material mismatch"));
                }
                (c, m)
            };
            if !uir(&e)?.registering.contains_key(&camera) {
                return Err(host("UIR registration outside the camera collection pass"));
            }
            if a[5].as_i32()? != 0 || a[6].as_i32()? != 0 {
                return Err(host("UIR intermediate shadow passes are unsupported"));
            }
            let layer = a[4].as_i32()?;
            let flags = a[9].as_i32()? as u32;
            if !(0..32).contains(&layer) || flags & !7 != 0 {
                return Err(host("invalid UIR layer or callback mask"));
            }
            let transform = e.layouts.mat4(vm, &a[2])?;
            let b = e.layouts.read(vm, "UnityEngine.Bounds", &a[3])?;
            if b.len() != 6 || !transform.is_finite() || b.iter().any(|v| !v.is_finite()) {
                return Err(host("invalid UIR transform or bounds"));
            }
            let bounds = (Vec3::from_slice(&b[..3]), Vec3::from_slice(&b[3..]));
            let at = a[10].as_native_int()? as usize;
            let size = super::count(&a[11])?;
            if size > 16 * 1024 * 1024 {
                return Err(host("oversized UIR renderer payload"));
            }
            let payload = if at == 0 {
                Vec::new()
            } else {
                player_buffer::read(&e, vm, at, size)?
            };
            let node = Node {
                material,
                transform,
                bounds,
                layer,
                priority: a[7].as_i32()? as i16,
                scene_mask: a[8].as_i64()? as u64,
                flags,
                payload,
            };
            uir(&e)?
                .registering
                .get_mut(&camera)
                .ok_or_else(|| host("UIR camera retired"))?
                .push(node);
            Ok(None)
        },
    );
}

pub(crate) fn collect(e: &Engine, vm: &mut Runtime, id: i32) -> R<Option<Batch>> {
    if !uir(e)?.device_events {
        return Ok(None);
    }
    let Some(ty) = e.managed_type_if_loaded(vm, UTIL)? else {
        return Ok(None);
    };
    let asm = ty.assembly;
    let Ok(raise) = vm.find_method(asm, UTIL, "RaiseRegisterIntermediateRenderers", 1) else {
        return Ok(None);
    };
    let wrapper = e.world()?.wrapper(id)?;
    {
        use std::collections::btree_map::Entry;
        let mut state = uir(e)?;
        let Entry::Vacant(slot) = state.registering.entry(id) else {
            return Err(host("recursive intermediate renderer registration"));
        };
        slot.insert(Vec::new());
    }
    let result = vm.invoke(raise, &[wrapper]);
    // Remove even on a managed exception. No callbacks under the UIR mutex.
    let mut nodes = uir(e)?
        .registering
        .remove(&id)
        .ok_or_else(|| host("lost UIR registration"))?;
    result?;
    if nodes.is_empty() {
        return Ok(None);
    }
    let (fields, _) = props::component_fields(e, id)?;
    let mask = static_world::mask_value(&fields, "m_CullingMask");
    let v = camera::view(e, id)?;
    let clip = camera::culling(&fields, &v);
    let scene = camera::scene_mask(e, &fields);
    nodes.retain(|n| n.visible(mask, scene, clip));
    // A panel is split by material, with consecutive priorities for
    // commands at the same depth. Keep insertion order for ties.
    nodes.sort_by(|a, b| {
        let z = |n: &Node| {
            v.world_to_camera
                .transform_point3(n.transform.transform_point3(n.bounds.0))
                .z
        };
        z(a).total_cmp(&z(b))
            .then_with(|| a.priority.cmp(&b.priority))
    });
    Ok(Some(Batch {
        assembly: asm,
        nodes,
    }))
}

impl Node {
    fn visible(&self, mask: u32, scene: u64, clip: Mat4) -> bool {
        static_world::layer_matches(mask, self.layer)
            && (self.scene_mask & scene) != 0
            && !static_world::lod::outside(clip * self.transform, self.bounds)
    }
}

impl Batch {
    pub(crate) fn draw(&self, e: &Engine, vm: &mut Runtime, camera: i32) -> R<()> {
        if self.nodes.is_empty() {
            return Ok(());
        }
        let view = camera::view(e, camera)?;
        let saved = e.gfx()?.gl.clone();
        let (block, scissor, stencil) = {
            let mut ui = uir(e)?;
            (
                std::mem::take(&mut ui.block),
                ui.scissor.take(),
                ui.stencil_ref.take(),
            )
        };
        let result = self.run(e, vm, &view);
        e.gfx()?.gl = saved;
        let mut ui = uir(e)?;
        ui.block = block;
        ui.scissor = scissor;
        ui.stencil_ref = stencil;
        result
    }

    fn run(&self, e: &Engine, vm: &mut Runtime, v: &camera::View) -> R<()> {
        let mut live = Vec::new();
        let mut result = Ok(());
        for n in &self.nodes {
            let payload = if n.payload.is_empty() {
                None
            } else {
                match Buffer::copy(e, vm, &n.payload) {
                    Ok(data) => Some(data),
                    Err(err) => {
                        result = Err(err);
                        break;
                    }
                }
            };
            let arg = Value::NativeInt(payload.as_ref().map_or(0, Buffer::address) as isize);
            live.push((n, payload, arg.clone()));
            if n.flags & 1 != 0
                && let Err(err) =
                    vm.invoke_static(self.assembly, UTIL, "RaiseRenderNodeAdd", &[arg])
            {
                result = Err(err);
                break;
            }
        }
        if result.is_ok() {
            result = (|| -> R<()> {
                for (n, _, arg) in &live {
                    if n.flags & 2 == 0 {
                        continue;
                    }
                    {
                        let mut gfx = e.gfx()?;
                        gfx.gl.model_view = v.world_to_camera * n.transform;
                        gfx.gl.projection = v.projection;
                        gfx.gl.viewport = v.pixel;
                        gfx.gl.pass_material = n.material;
                        gfx.gl.pass_texture = None;
                    }
                    vm.invoke_static(
                        self.assembly,
                        UTIL,
                        "RaiseRenderNodeExecute",
                        std::slice::from_ref(arg),
                    )?;
                }
                Ok(())
            })();
        }
        // Managed code can throw or render a nested camera. Always release
        // all payloads and report the first failure, even in cleanup.
        for (n, data, arg) in live {
            if n.flags & 4 != 0 {
                let cleanup =
                    vm.invoke_static(self.assembly, UTIL, "RaiseRenderNodeCleanup", &[arg]);
                result = result.and(cleanup.map(|_| ()));
            }
            if let Some(data) = data {
                result = result.and(data.release(e, vm));
            }
        }
        result
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires CameraPass.cs + CameraUIR2021.cs, compiled with mcs -unsafe -target:library -out:UnityEngine.CoreModule.dll"]
fn camera_uir_registers_draws_and_retires() -> anyhow::Result<()> {
    use crate::{
        managed::Value as Field,
        native::{
            bind::{self, core},
            session,
            world::{Component, Kind},
        },
    };
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(std::env::var("CAMERA_UIR_HARNESS")?)?)?;
    let e = session::empty_engine("2021.3.33f1", [320, 200]);
    camera::install(&mut vm, &e);
    super::install(&mut vm, &e);
    let scene = e.world()?.new_scene("UIR", "UIR.unity", 0);
    e.world()?.active_scene = scene;
    let go = core::create_game_object(&e, &mut vm, None, "Camera", false)?;
    let ty = vm.find_type(asm, "UnityEngine.Camera")?;
    let obj = vm.new_object(&ty)?;
    let camera = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        let kind = Kind::Component(Component {
            go,
            enabled: true,
            file: None,
            fields: Default::default(),
        });
        w.insert(
            &mut vm,
            id,
            obj,
            camera::CLASS_CAMERA,
            ty,
            "Camera".into(),
            kind,
        )?;
        w.go_mut(go)?.components.push(id);
        id
    };
    let mut vertices = Vec::<u8>::new();
    for (x, y) in [(-1f32, -1f32), (1., -1.), (0., 1.)] {
        let mut v = [0; 40];
        v[0..4].copy_from_slice(&x.to_le_bytes());
        v[4..8].copy_from_slice(&y.to_le_bytes());
        v[12..16].copy_from_slice(&[255, 0, 0, 255]);
        v[27] = 4;
        v[36..38].copy_from_slice(&[1, 4]);
        vertices.extend(v);
    }
    {
        let mut u = uir(&e)?;
        u.buffers
            .insert(1, std::sync::Arc::new(vec![0, 0, 1, 0, 2, 0]));
        u.buffers.insert(2, std::sync::Arc::new(vertices));
        u.next = 2;
    }
    vm.invoke_static(
        asm,
        UTIL,
        "Setup",
        &[Value::NativeInt(1), Value::NativeInt(2)],
    )?;
    let read = |vm: &mut Runtime| vm.invoke_static(asm, UTIL, "Calls", &[])?.unwrap().as_i32();
    let before = e.gfx()?.gl.model_view;
    for (mask, scenes, draw, invalid) in [
        (8, 1, true, false),
        (0, 1, false, false),
        (8, 2, false, false),
        (8, 1, true, true),
        (8, 1, true, false),
    ] {
        props::update_fields(&e, camera, |f| {
            props::set_field(f, "m_CullingMask", Field::Int(mask));
            props::set_field(f, "m_SceneCullingMask", Field::Int(scenes));
        })?;
        if invalid {
            vm.invoke_static(
                asm,
                UTIL,
                "Setup",
                &[Value::NativeInt(1234), Value::NativeInt(2)],
            )?;
        }
        let pass = camera::pass::Pass::begin(&e, &mut vm, camera, None)?;
        assert_eq!(read(&mut vm)?, 0);
        let result = pass.finish(&mut vm);
        assert_eq!(e.gfx()?.gl.model_view, before);
        assert!(e.gfx()?.cameras.current.is_none());
        assert!(uir(&e)?.registering.is_empty());
        if invalid {
            assert!(result.is_err());
            assert_eq!(read(&mut vm)?, 111);
            vm.invoke_static(
                asm,
                UTIL,
                "Setup",
                &[Value::NativeInt(1), Value::NativeInt(2)],
            )?;
        } else {
            result?;
            assert_eq!(read(&mut vm)?, if draw { 1121 } else { 0 });
        }
        if draw {
            let addr = vm
                .invoke_static(asm, UTIL, "Last", &[])?
                .unwrap()
                .as_native_int()? as usize;
            assert_ne!(addr, 0);
            assert!(vm.domain_storage_length(addr).is_none());
        }
        let screen = bind::uir::report(&e, glam::Vec2::new(320., 200.))?;
        if draw && !invalid {
            eprintln!("camera UIR {screen}");
            assert!(
                screen.starts_with("Solid ") && screen.contains("ff0000ff"),
                "{screen}"
            );
            let rect = screen
                .split_whitespace()
                .skip(1)
                .take(4)
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()?;
            assert!(
                (rect[0] + rect[2] - 320.).abs() < 0.1 && (rect[1] + rect[3] - 200.).abs() < 0.1
            );
            assert!(rect[2] - rect[0] > 40. && rect[2] - rect[0] < 160.);
        } else {
            assert!(screen.is_empty());
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "il2cpp-guest"))]
pub(crate) fn test_collect(e: &Engine, id: i32, begin: bool) -> R<()> {
    let mut u = uir(e)?;
    if begin {
        u.registering.insert(id, Vec::new());
    } else {
        let nodes = u.registering.remove(&id).unwrap();
        assert_eq!(nodes.len(), 1);
        let n = &nodes[0];
        assert_eq!(
            (n.material, n.layer, n.priority, n.scene_mask, n.flags),
            (None, 3, 42, 0x1_0000_0001, 7)
        );
        assert_eq!(n.payload, 0x1020304050607080u64.to_le_bytes());
        assert_eq!(n.transform, Mat4::from_translation(Vec3::Z * 4.));
        assert_eq!(n.bounds, (Vec3::ZERO, Vec3::X * 5.));
    }
    Ok(())
}

#[test]
fn intermediate_visibility_uses_both_masks_and_transformed_bounds() {
    let mut node = Node {
        material: None,
        transform: Mat4::IDENTITY,
        bounds: (Vec3::ZERO, Vec3::splat(0.25)),
        layer: 3,
        priority: 0,
        scene_mask: 1 << 55,
        flags: 2,
        payload: Vec::new(),
    };
    let scene = node.scene_mask;
    assert!(node.visible(8, scene, Mat4::IDENTITY));
    assert!(!node.visible(7, scene, Mat4::IDENTITY));
    assert!(!node.visible(8, !scene, Mat4::IDENTITY));
    node.transform = Mat4::from_translation(Vec3::X * 2.);
    assert!(!node.visible(8, scene, Mat4::IDENTITY));
    assert!(node.visible(8, scene, Mat4::from_translation(-Vec3::X)));
}
