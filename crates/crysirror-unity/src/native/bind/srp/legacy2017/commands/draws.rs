// SPDX-License-Identifier: MPL-2.0
//! Legacy 2017 opaque fixed-output draw subset. The 2017 mono API copies
//! drawing and filter settings; 0x4742e0 prepares selected renderer rows,
//! and 0x475c10 consumes them from Submit (never during DrawRenderers).
use super::super::super::{material, mesh, renderer, rendertexture, transform};
use super::{Engine, R, Runtime, Value, host, member, props};
use crate::native::math::deref;
use crysirror_image::clip_triangle::{self, Cull, Vertex};
use glam::{Mat4, Vec4};
use std::sync::Arc;

pub(super) struct Request {
    cull_result: isize,
    layer_mask: u32,
    low: i32,
    high: i32,
    passes: Vec<String>,
    states: Vec<(String, DepthState)>,
}

#[derive(Clone, Copy)]
struct DepthState {
    write: bool,
    compare: i32,
}

impl Default for DepthState {
    fn default() -> Self {
        Self {
            write: true,
            compare: 4,
        }
    }
}

impl DepthState {
    fn read(vm: &Runtime, state: &Value) -> R<Self> {
        match member(vm, state, "m_Mask")?.as_i32()? {
            0 => Ok(Self::default()),
            4 => {
                let depth = member(vm, state, "m_DepthState")?;
                let compare = member(vm, &depth, "m_CompareFunction")?.as_i32()?;
                let write = member(vm, &depth, "m_WriteEnabled")?.as_i32()?;
                if !(1..=8).contains(&compare) || !(0..=1).contains(&write) {
                    return Err(host("unsupported Unity 2017 depth override"));
                }
                Ok(Self {
                    write: write != 0,
                    compare,
                })
            }
            _ => Err(host("Unity 2017 draw overrides support depth only")),
        }
    }

    fn passes(self, z: f32, old: f32) -> bool {
        match self.compare {
            1 => false, // Never
            2 => z < old,
            3 => z == old,
            4 => z <= old,
            5 => z > old,
            6 => z != old,
            7 => z >= old,
            8 => true, // Always
            _ => unreachable!("state is validated before queue publication"),
        }
    }
}

pub(super) fn record_block(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let block = DepthState::read(vm, &a[4])?;
    queue(e, vm, a, vec![(String::new(), block)])
}

pub(super) fn record_map(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let count = usize::try_from(a[5].as_i32()?)
        .map_err(|_| host("invalid Unity 2017 render state count"))?;
    let data = vm.array_values(&a[4])?;
    let rows = data
        .get(..count)
        .ok_or_else(|| host("Unity 2017 render state map count exceeds backing array"))?;
    let mut states = Vec::with_capacity(count);
    for row in rows {
        let tag = material::render_type_tag(member(vm, row, "m_RenderTypeID")?.as_i32()?)?;
        let block = DepthState::read(vm, &member(vm, row, "m_StateBlock")?)?;
        states.push((tag, block));
    }
    queue(e, vm, a, states)
}

// Unity 5.6 places its cull handle, single pass and InputFilter inside
// DrawRendererSettings. Snapshot them now, just as for the later ABI.
pub(super) fn record56(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    super::valid(e, vm, &a[0])?;
    let s = deref(vm, &a[1])?;
    let cull_result = member(vm, &s, "_cullResults")?.as_native_int()?;
    let filter = member(vm, &s, "inputFilter")?;
    let pass = member(vm, &s, "shaderPassName")?;
    let id = member(vm, &pass, "nameIndex")?.as_i32()?;
    if member(vm, &member(vm, &s, "sorting")?, "flags")?.as_i32()? != 0
        || member(vm, &s, "rendererConfiguration")?.as_i32()? != 0
    {
        return Err(host(
            "unsupported Unity 5.6 draw sorting or per-object data",
        ));
    }
    let mut g = e.gfx()?;
    g.srp.legacy2017.cull(cull_result)?;
    if id < 0 || id as usize >= g.property_names.len() {
        return Err(host("invalid Unity 5.6 pass name"));
    }
    let request = Request {
        cull_result,
        passes: vec![g.property_name(id)],
        states: vec![],
        low: member(vm, &filter, "renderQueueMin")?.as_i32()?,
        high: member(vm, &filter, "renderQueueMax")?.as_i32()?,
        layer_mask: member(vm, &filter, "layerMask")?.as_i32()? as u32,
    };
    g.srp.legacy2017.pending.push(super::Pending::Draw(request));
    Ok(None)
}

pub(super) fn record(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    queue(e, vm, a, Vec::new())
}

fn queue(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
    states: Vec<(String, DepthState)>,
) -> R<Option<Value>> {
    // INTERNAL_CALL passes its managed context by reference, not its IntPtr.
    super::valid(e, vm, &a[0])?;
    let ptr = member(vm, &a[1], "m_CullResults")?.as_native_int()?;
    e.gfx()?.srp.legacy2017.cull(ptr)?;
    let range = member(vm, &a[3], "m_RenderQueueRange")?;
    let low = member(vm, &range, "min")?.as_i32()?;
    let high = member(vm, &range, "max")?.as_i32()?;
    let layer_mask = member(vm, &a[3], "m_LayerMask")?.as_i32()? as u32;
    let settings = deref(vm, &a[2])?;
    let Value::Struct(s) = &settings else {
        return Err(host("expected Unity 2017 drawing settings"));
    };
    let ty = s.ty.clone();
    let size = 292;
    if vm.unmanaged_size(&ty)? != Some(size) {
        return Err(host("unexpected Unity 2017 drawing settings layout"));
    }
    let address = vm.allocate_domain_storage(size, 16)?;
    let raw = vm
        .native_typed_write(address, &ty, &settings)
        .and_then(|_| vm.read_native(address, size));
    vm.release_domain_storage(address)?;
    let raw = raw?;
    let i = |off| i32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
    if i(76) != 0 || i(276) != 0 || i(280) != 2 || i(284) != 0 || i(288) != 0 {
        return Err(host(
            "unsupported Unity 2017 drawing sort, override, flags or renderer configuration",
        ));
    }
    let mut passes = Vec::new();
    let mut terminated = false;
    {
        let g = e.gfx()?;
        for slot in 0..16 {
            let id = i(212 + slot * 4);
            if id == -1 {
                terminated = true;
                continue;
            }
            if terminated || id < 0 || id as usize >= g.property_names.len() {
                return Err(host("invalid Unity 2017 draw pass sequence"));
            }
            passes.push(g.property_name(id));
        }
    }
    if passes.is_empty() {
        return Err(host("Unity 2017 drawing requires a shader pass"));
    }
    e.gfx()?
        .srp
        .legacy2017
        .pending
        .push(super::Pending::Draw(Request {
            cull_result: ptr,
            low,
            high,
            layer_mask,
            passes,
            states,
        }));
    Ok(None)
}

pub(super) fn play(e: &Engine, vm: &mut Runtime, request: Request) -> R<()> {
    let (rows, target, viewport, vp, invert) = {
        let g = e.gfx()?;
        let rows = g
            .srp
            .legacy2017
            .cull(request.cull_result)?
            .renderers
            .clone();
        // Projection stored by SetupCameraProperties/explicit overrides is
        // device z=[0,1] and Y-flipped for targets. The CPU clipper consumes
        // GL-style z=[-1,1] and unflipped Y, then produces top-down pixels.
        let cpu_clip = Mat4::from_cols(Vec4::X, -Vec4::Y, 2. * Vec4::Z, Vec4::W - Vec4::Z);
        (
            rows,
            g.active_render_texture,
            g.gl.viewport,
            cpu_clip * g.gl.projection * g.gl.model_view,
            g.gl.invert_culling,
        )
    };
    let screen = e.unity_version.starts_with("5.6.") && target.is_none();
    let mut accepted = Vec::new();
    let mut draws = Vec::new();
    for (id, layer) in rows {
        if request.layer_mask & layer == 0 || e.world()?.obj(id).is_err() {
            continue;
        }
        if e.world()?.obj(id)?.class != 23
            || e.gfx()?.property_blocks.keys().any(|(rid, _)| *rid == id)
        {
            return Err(host("Unity 2017 draws need a plain static MeshRenderer"));
        }
        let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
            continue;
        };
        let m = mesh::mesh(e, mid)?;
        let instances = e.gfx()?.renderer_instances.get(&id).cloned();
        let materials = match instances {
            Some(m) => m,
            None => renderer::shared_materials(e, vm, id)?,
        };
        if materials.len() > m.submeshes.len() {
            return Err(host(
                "Unity 2017 additional material passes are not supported",
            ));
        }
        let world = transform(e, id)?;
        let cull = if (world.determinant() < 0.) ^ invert {
            Cull::Clockwise
        } else {
            Cull::CounterClockwise
        };
        let mut included = 0;
        for (group, material_id) in materials.into_iter().enumerate() {
            let Some(material_id) = material_id else {
                continue;
            };
            let authored = material::material(e, vm, material_id)?;
            let Some(shader) = authored.shader else {
                return Err(host("Unity 2017 draw material requires an actual shader"));
            };
            let name = material::shader_name(e, shader)?;
            let unlit = name == "Unlit/Color";
            if !unlit || !authored.keywords.is_empty() {
                return Err(host(
                    "Unity 2017 DrawRenderers currently implements Unlit/Color only",
                ));
            }
            let queue = if authored.render_queue == -1 {
                2000
            } else {
                authored.render_queue
            };
            if queue < request.low
                || queue > request.high
                || !request.passes.iter().any(|p| p == "SRPDefaultUnlit")
            {
                continue;
            }
            if screen {
                included += 1;
                continue;
            }
            let color = authored.colors.get("_Color").copied().unwrap_or(Vec4::ONE);
            if !color.is_finite() || !world.is_finite() {
                return Err(host("nonfinite Unity 2017 unlit draw"));
            }
            // 0x476862 looks up the shader subshader tag, not the managed
            // material override. The only supported authored program is
            // the built-in Unlit/Color pass (RenderType=Opaque).
            let state = request
                .states
                .iter()
                .find(|(name, _)| name == "Opaque")
                .or_else(|| request.states.iter().find(|(name, _)| name.is_empty()))
                .map(|(_, state)| *state)
                .unwrap_or_default();
            draws.push((m.clone(), group, world, cull, color, state));
        }
        if included > 0 {
            if included != m.submeshes.len() {
                return Err(host("Unity 5.6 screen pass selects only part of a renderer"));
            }
            accepted.push(id);
        }
    }
    if screen {
        let mut g = e.gfx()?;
        let cam = g.srp.camera.ok_or_else(||host("DrawRenderers without camera setup"))?;
        g.srp.draws.order.entry(cam).or_default().extend(accepted);
        return Ok(());
    }
    if draws.is_empty() {
        return Ok(());
    }
    let target = target.ok_or_else(|| host("Unity 2017 draws require a live render target"))?;
    if e.settings()?.quality.color_space != 0
        || props::get_num(e, target, "m_Format", -1.)? != 0.
        || props::get_num(e, target, "m_Depth", 0.)? != 24.
        || props::get_num(e, target, "m_AntiAliasing", 0.)? != 1.
    {
        return Err(host(
            "Unity 2017 unlit draws require gamma ARGB32/D24, one sample",
        ));
    }
    rendertexture::ensure_pixels(e, target)?;
    let mut pixels = e
        .gfx()?
        .textures
        .get(&target)
        .cloned()
        .ok_or_else(|| host("Unity 2017 draw target has no color surface"))?;
    let (w, h) = (pixels.width as usize, pixels.height as usize);
    if viewport != [0., 0., w as f32, h as f32] || !vp.is_finite() {
        return Err(host(
            "Unity 2017 unlit draws require a full target viewport",
        ));
    }
    // Publish neither depth nor color until all selected geometry has been
    // validated and rendered. Other 2017 submits retain this same depth.
    let mut depth = e
        .gfx()?
        .offscreen_depth
        .get(&target)
        .cloned()
        .unwrap_or_else(|| vec![1.; w * h]);
    if depth.len() != w * h {
        return Err(host("Unity 2017 target depth extent mismatch"));
    }
    let rgba = Arc::make_mut(&mut pixels.rgba);
    for (mesh, group, world, cull, tint, state) in draws {
        let sub = &mesh.submeshes[group];
        if sub.topology != 0 || sub.indices.len() % 3 != 0 {
            return Err(host("Unity 2017 unlit draw requires triangle indices"));
        }
        let transform = vp * world;
        let color = tint
            .to_array()
            .map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
        let vertex = |i: u32| -> R<Vertex<0>> {
            let p = *i
                .checked_add(sub.base_vertex)
                .and_then(|i| mesh.positions.get(i as usize))
                .ok_or_else(|| host("Unity 2017 unlit mesh index out of range"))?;
            Ok(Vertex {
                clip: (transform * p.extend(1.)).to_array(),
                attributes: [],
            })
        };
        for tr in sub.indices.chunks_exact(3) {
            clip_triangle::rasterize(
                [vertex(tr[0])?, vertex(tr[1])?, vertex(tr[2])?],
                w,
                h,
                cull,
                |i, z, _, _, _| {
                    if state.passes(z, depth[i]) {
                        if state.write {
                            depth[i] = z;
                        }
                        rgba[i * 4..i * 4 + 4].copy_from_slice(&color);
                    }
                },
            );
        }
    }
    let mut g = e.gfx()?;
    pixels.revision = g.revision();
    g.offscreen_depth.insert(target, depth);
    g.textures.insert(target, pixels);
    g.texture_updated(target);
    Ok(())
}

#[test]
#[ignore = "requires installed EC 2017 managed DrawRenderers oracle"]
fn installed_ec_2017_srp_unlit_uses_live_color_and_retained_depth() -> anyhow::Result<()> {
    run_draw_fixture(false)
}

#[test]
#[ignore = "requires installed EC 2017 managed DrawRenderers state overloads"]
fn installed_ec_2017_srp_draw_state_overrides_are_selected_and_consumed() -> anyhow::Result<()> {
    run_draw_fixture(true)
}

#[cfg(test)]
fn run_draw_fixture(states: bool) -> anyhow::Result<()> {
    use crate::native::{bind, math::f32_arg, session};
    use std::{fs, path::PathBuf};
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/LegacyDrawRenderer2017.cs");
    let out =
        std::env::temp_dir().join(format!("crys-draw2017-{states}-{}.dll", std::process::id()));
    anyhow::ensure!(
        std::process::Command::new("mcs")
            .args([
                "-sdk:4.5",
                "-target:library",
                &format!("-out:{}", out.display()),
                &format!("-r:{}", dir.join("UnityEngine.CoreModule.dll").display()),
                &format!("-r:{}", dir.join("UnityEngine.dll").display()),
            ])
            .arg(source)
            .status()?
            .success(),
        "managed draw fixture compile"
    );
    let bytes = fs::read(&out);
    fs::remove_file(&out)?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let fixture = vm.load_assembly(&bytes?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let sc = e.world()?.new_scene("DrawFixture", "DrawFixture.unity", 0);
    e.world()?.active_scene = sc;
    let go = bind::core::create_game_object(&e, &mut vm, None, "DrawCamera", false)?;
    let ct = vm.find_type(core, "UnityEngine.Camera")?;
    let camera = bind::core::add_component(&e, &mut vm, go, &ct)?;
    let cam = e.world()?.wrapper(camera)?;
    let shader_type = vm.find_type(core, "UnityEngine.Shader")?;
    let shader = vm.new_object(&shader_type)?;
    material::new_asset(&e, &mut vm, shader, 48, "Unlit/Color", Default::default())?;
    let out = vm
        .invoke_static(
            fixture,
            "CryLegacyDrawFixture",
            if states { "RunStates" } else { "Run" },
            &[cam, Value::Object(shader)],
        )?
        .unwrap();
    let pixels = vm
        .array_values(&out)?
        .iter()
        .map(f32_arg)
        .collect::<R<Vec<_>>>()?;
    if states {
        assert_eq!(pixels, vec![1., 0., 0., 1., 1., 0., 1., 1., 0., 0.]);
    } else {
        assert_eq!(pixels, vec![0., 0., 1., 0., 1., 0., 0., 1.]);
    }
    let v = vm
        .invoke_static(fixture, "CryLegacyDrawFixture", "GetTarget", &[])?
        .unwrap();
    let id = e.world()?.id(&v)?;
    let g = e.gfx()?;
    let d = &g.offscreen_depth[&id];
    assert!(d[16 * 64 + 25] < d[16 * 64 + 2] && d[16 * 64 + 39] < d[16 * 64 + 2]);
    assert_eq!(d[16 * 64 + 2], 1.);
    Ok(())
}
